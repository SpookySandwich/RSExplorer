//! What the AI actions row of Explorer's menu lists for a picture. Programs declare in their
//! package what they can do with one, mostly as a link that opens them on it.
//!
//! Windows has a catalog of these actions too, but it answers only to programs that are
//! packages themselves. The declarations are open to everyone.
use crate::shell::{strings, windows_error};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows::{
    ApplicationModel::AppExtensions::{AppExtension, AppExtensionCatalog},
    Foundation::{Collections::IPropertySet, IPropertyValue},
    Win32::Foundation::ERROR_NOT_SUPPORTED,
    core::{Interface, Result, h},
};

/// The types Explorer shows the row for.
const PICTURES: [&str; 3] = ["png", "jpg", "jpeg"];

/// How long the declarations are kept. Programs are rarely installed between two menus.
const FRESH: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AiAction {
    pub label: String,
    pub icon: Option<String>,
    /// Opens the program, with places left for what is known of the picture.
    link: String,
    searches: bool,
}

impl AiAction {
    /// The link for one picture. A place RSExplorer has nothing for makes it unusable.
    pub(crate) fn link_for(&self, path: &Path) -> std::result::Result<String, String> {
        let path = path.to_string_lossy();
        let link = self
            .link
            .replace(
                "${Photo.Path}",
                &utf8_percent_encode(&path, NON_ALPHANUMERIC).to_string(),
            )
            .replace("${Photo.IsTemporaryPath}", "false");
        if link.contains("${") {
            return Err(windows_error(
                ERROR_NOT_SUPPORTED,
                "The action asks for something unknown about the picture",
            ));
        }
        Ok(link)
    }
}

/// Conditions are only met when they are understood: a picture in a folder is not a temporary
/// copy, and nothing else is known about it.
fn met(conditions: &Value, input: &str) -> bool {
    let Some(conditions) = conditions.as_array() else {
        return conditions.is_null();
    };
    conditions.iter().all(|condition| {
        condition.as_str().is_some_and(|text| {
            let text: String = text.split_whitespace().collect();
            text.eq_ignore_ascii_case(&format!("${{{input}.IsTemporaryPath}}==false"))
        })
    })
}

/// Reads one package's declarations. Both versions of the format are in use, which differ in
/// what they call the inputs. `text` and `icon` find the package's own strings and pictures.
fn parse(
    json: &str,
    text: impl Fn(&str) -> Option<String>,
    icon: impl Fn(&str) -> Option<String>,
) -> Vec<AiAction> {
    let Ok(file) = serde_json::from_str::<Value>(json.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let either = |action: &Value, names: [&str; 2]| {
        names
            .into_iter()
            .find_map(|name| action[name].as_array().cloned())
            .unwrap_or_default()
    };
    let actions = file["actions"].as_array().into_iter().flatten();
    actions
        .filter_map(|action| {
            let invocation = &action["invocation"];
            let opens = invocation["type"]
                .as_str()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("uri"));
            if !opens || action["isAvailable"] == Value::Bool(false) {
                return None;
            }
            let inputs = either(action, ["inputTypes", "inputs"]);
            let [input] = inputs.as_slice() else {
                return None;
            };
            let kind = input["type"].as_str().or(input["kind"].as_str())?;
            let name = input["name"].as_str()?;
            let ways = either(action, ["instantiations", "inputCombinations"]);
            let usable = met(&action["where"], name)
                && (ways.is_empty() || ways.iter().any(|way| met(&way["where"], name)));
            if !usable || !kind.eq_ignore_ascii_case("photo") {
                return None;
            }
            Some(AiAction {
                label: text(action["description"].as_str()?)?,
                icon: action["icon"].as_str().and_then(&icon),
                link: invocation["uri"]
                    .as_str()?
                    .replace(&format!("${{{name}."), "${Photo."),
                searches: action["kind"]
                    .as_str()
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("search")),
            })
        })
        .collect()
}

/// A package names its strings and pictures without saying whose they are.
fn resource(source: &str, name: &str, full_name: &str) -> Option<String> {
    let path = source.strip_prefix("ms-resource:")?;
    let path = path.trim_start_matches('/');
    let own = ["Resources/", "Files/"]
        .iter()
        .any(|map| path.starts_with(map));
    let path = match path.contains('/') {
        true if own => format!("{name}/{path}"),
        true => path.to_owned(),
        false => format!("{name}/Resources/{path}"),
    };
    Some(format!("@{{{full_name}?ms-resource://{path}}}"))
}

fn declared(extension: &AppExtension) -> Result<Vec<AiAction>> {
    let properties = extension.GetExtensionPropertiesAsync()?.join()?;
    let file = properties
        .Lookup(h!("Registration"))?
        .cast::<IPropertySet>()?
        .Lookup(h!("#text"))?
        .cast::<IPropertyValue>()?
        .GetString()?
        .to_string();
    let package = extension.Package()?.Id()?;
    let (name, full_name) = (package.Name()?.to_string(), package.FullName()?.to_string());
    let path = PathBuf::from(extension.GetPublicPath()?.to_string()).join(file.trim());
    let Ok(json) = std::fs::read_to_string(path) else {
        return Ok(Vec::new());
    };
    Ok(parse(
        &json,
        |text| match resource(text, &name, &full_name) {
            Some(source) => strings::indirect(&source),
            None => Some(text.to_owned()),
        },
        |icon| resource(icon, &name, &full_name),
    ))
}

fn installed() -> Arc<[AiAction]> {
    type Kept = Option<(Instant, Arc<[AiAction]>)>;
    static KEPT: Mutex<Kept> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((read, actions)) = &*kept
        && read.elapsed() < FRESH
    {
        return Arc::clone(actions);
    }
    let extensions = AppExtensionCatalog::Open(h!("com.microsoft.windows.ai.actions"))
        .and_then(|catalog| catalog.FindAllAsync()?.join());
    let mut actions: Vec<AiAction> = extensions
        .into_iter()
        .flatten()
        .filter_map(|extension| declared(&extension).ok())
        .flatten()
        .collect();
    // Explorer puts looking the picture up before changing it.
    actions.sort_by_cached_key(|action| (!action.searches, action.label.to_lowercase()));
    let actions: Arc<[AiAction]> = actions.into();
    *kept = Some((Instant::now(), Arc::clone(&actions)));
    actions
}

/// The actions for one picture, or none for anything else. The caller owns the worker's COM
/// apartment.
pub(crate) fn list(paths: &[PathBuf]) -> Vec<AiAction> {
    let [path] = paths else {
        return Vec::new();
    };
    let picture = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| PICTURES.iter().any(|kind| kind.eq_ignore_ascii_case(ext)));
    if picture {
        installed().to_vec()
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_single_picture_is_asked_about() {
        assert!(list(&["a.txt".into()]).is_empty());
        assert!(list(&["a.png".into(), "b.png".into()]).is_empty());
        assert!(list(&[]).is_empty());
    }

    #[test]
    fn declarations_of_both_versions_are_read_and_unknown_conditions_refused() {
        let json = r#"{"actions": [
            {"description": "Erase", "icon": "e", "inputTypes": [{"name": "Photo", "type": "Photo"}],
             "instantiations": [{"where": ["${Photo.IsTemporaryPath} == false"]}],
             "invocation": {"type": "Uri", "uri": "app:erase?t=${Photo.IsTemporaryPath}&f=${Photo.Path}"}},
            {"description": "Copy only", "inputTypes": [{"name": "Photo", "type": "Photo"}],
             "instantiations": [{"where": ["${Photo.IsTemporaryPath} == true"]}],
             "invocation": {"type": "Uri", "uri": "app:copy"}},
            {"description": "Look up", "kind": "Search", "inputs": [{"name": "Image", "kind": "Photo"}],
             "inputCombinations": [{"inputs": ["Image"]}],
             "invocation": {"type": "Uri", "uri": "app:find?f=${Image.Path}"}},
            {"description": "Off", "isAvailable": false, "inputs": [{"name": "P", "kind": "Photo"}],
             "invocation": {"type": "Uri", "uri": "app:off"}},
            {"description": "Server", "inputs": [{"name": "P", "kind": "Photo"}],
             "invocation": {"type": "COM", "clsid": "x"}},
            {"description": "Chat", "inputs": [{"name": "c", "kind": "Contact"}],
             "invocation": {"type": "Uri", "uri": "app:chat"}},
            {"description": "Large", "inputs": [{"name": "P", "kind": "Photo"}],
             "where": ["${P.Size} > 5"], "invocation": {"type": "Uri", "uri": "app:large"}}
        ]}"#;
        let actions = parse(json, |s| Some(s.to_owned()), |s| Some(s.to_owned()));
        let labels: Vec<_> = actions.iter().map(|action| action.label.as_str()).collect();
        assert_eq!(labels, ["Erase", "Look up"]);
        assert!(actions[1].searches && !actions[0].searches);
        let path = Path::new(r"C:\My pictures\a&b.png");
        assert_eq!(
            actions[0].link_for(path).unwrap(),
            "app:erase?t=false&f=C%3A%5CMy%20pictures%5Ca%26b%2Epng"
        );
        assert_eq!(
            actions[1].link_for(path).unwrap(),
            "app:find?f=C%3A%5CMy%20pictures%5Ca%26b%2Epng"
        );
        assert!(parse("not json", |_| None, |_| None).is_empty());
    }

    #[test]
    fn a_package_owns_the_resources_it_does_not_attribute() {
        let full = |source| resource(source, "Me", "Me_1").unwrap();
        assert_eq!(
            full("ms-resource://Resources/A"),
            "@{Me_1?ms-resource://Me/Resources/A}"
        );
        assert_eq!(
            full("ms-resource://Other/Files/a.png"),
            "@{Me_1?ms-resource://Other/Files/a.png}"
        );
        assert_eq!(
            full("ms-resource:A"),
            "@{Me_1?ms-resource://Me/Resources/A}"
        );
        assert_eq!(resource("Plain words", "Me", "Me_1"), None);
    }

    #[test]
    #[ignore = "lists what this PC's programs declare for pictures without running any of it"]
    fn inspect_declarations() {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        for action in list(&["a.png".into()]) {
            println!("{action:?}");
        }
    }
}
