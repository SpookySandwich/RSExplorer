//! Read Explorer's saved folder layout without hosting a second Explorer
//! window. Column edits use the same view-state property bags. The registry's
//! TopViews list provides the default columns for a type.
use crate::shell::windows_error;
use windows::Win32::Foundation::{ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND};
mod columns;
mod types;
use super::{content, items};
pub(crate) use columns::SavedColumn;
use std::{path::Path, sync::OnceLock};
pub(crate) use types::Contents;
use windows::{
    Win32::{
        System::Com::StructuredStorage::IPropertyBag,
        UI::Shell::{
            FVM_CONTENT, FVM_DETAILS, FVM_ICON, FVM_LIST, FVM_SMALLICON, FVM_THUMBNAIL, FVM_TILE,
            PropertiesSystem::PSPropertyBag_ReadDWORD, SHGVSPB_NOAUTODEFAULTS, SHGVSPB_PERFOLDER,
            SHGVSPB_PERUSER, SHGetViewStatePropertyBag,
        },
    },
    core::{HSTRING, w},
};
use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mode {
    Icons(u16),
    Details,
    Tiles,
    List,
    Content,
}

#[derive(Clone, Debug)]
pub(crate) struct Field {
    pub name: String,
    pub characters: Option<u16>,
}

#[derive(Debug)]
struct Template {
    id: String,
    name: String,
    /// How it opens, unless that is in Details.
    default: Option<Mode>,
    fields: Vec<Field>,
    /// Those it only offers.
    offered: Vec<Field>,
    /// How it opens, for a folder that is not a directory.
    opening: Saved,
    /// One of the types a directory can have.
    directory: bool,
    results: Results,
}

/// How Windows shows what a search in a folder of some type finds.
#[derive(Debug, Default)]
pub(crate) struct Results {
    pub mode: Option<Mode>,
    pub columns: Vec<Field>,
    /// The columns shown and then those only offered, for the menus.
    pub offered: Vec<String>,
    /// What the results are sorted by, the first before the second, and whether descending.
    pub sort: Vec<(String, bool)>,
}

pub(crate) struct Settings {
    pub mode: Option<Mode>,
    pub columns: &'static [Field],
    pub saved_columns: Vec<SavedColumn>,
    pub column_bag: Option<String>,
    /// The folder type's own columns, as `listed` gives them.
    pub listed: Vec<(&'static Field, bool)>,
    pub sort: Option<Order>,
    pub group: Option<Order>,
}

/// A property and whether it goes from the highest to the lowest.
pub(crate) type Order = (String, bool);

/// How File Explorer last left a folder.
#[derive(Clone, Debug, Default)]
pub(crate) struct Saved {
    pub mode: Option<Mode>,
    pub columns: Vec<SavedColumn>,
    pub sort: Option<Order>,
    pub group: Option<Order>,
}

const GENERIC_FOLDER_TYPE: &str = "{5c4f28b5-f869-4e84-8e60-f11db97c5cc7}";

/// The columns marked with a digit: "0" for those shown at first, "1" for those only offered.
fn parse_columns(list: &str, mark: char) -> Vec<Field> {
    let Some(list) = list.strip_prefix("prop:") else {
        return vec![];
    };
    list.split(';')
        .take(80)
        .filter_map(|spec| {
            let mut name = spec.strip_prefix(mark)?;
            let characters = if let Some(width) = name.strip_prefix('(') {
                let (n, rest) = width.split_once(')')?;
                name = rest;
                Some(n.parse::<u16>().ok()?.clamp(4, 128))
            } else {
                None
            };
            if !name.starts_with("System.") || name.len() > 190 {
                return None;
            }
            Some(Field {
                name: name.to_owned(),
                characters,
            })
        })
        .collect()
}

/// What a folder without groups is grouped by.
const NO_GROUP: &str = "System.Null";

/// Every column a template has: those it shows and those it offers.
fn parse_offered(list: &str) -> Vec<String> {
    let list = list.strip_prefix("prop:").unwrap_or_default();
    let named = |shown: char| {
        list.split(';').take(80).filter_map(move |spec| {
            let name = spec.strip_prefix(shown)?;
            let name = name.split_once(')').map_or(name, |(_, name)| name);
            name.starts_with("System.").then(|| name.to_owned())
        })
    };
    named('0').chain(named('1')).collect()
}

/// "prop:-System.DateModified;System.ItemNameDisplay" sorts by the first and then the second.
fn parse_sort(list: &str) -> Vec<Order> {
    list.strip_prefix("prop:")
        .unwrap_or_default()
        .split(';')
        .filter(|spec| !spec.is_empty())
        .map(|spec| match spec.strip_prefix('-') {
            Some(name) => (name.to_owned(), true),
            None => (spec.trim_start_matches('+').to_owned(), false),
        })
        .collect()
}
fn icons(size: u32) -> Option<Mode> {
    (16..=256)
        .contains(&size)
        .then_some(Mode::Icons(size as u16))
}

fn templates() -> &'static [Template] {
    static TABLE: OnceLock<Vec<Template>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let Ok(types) = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\FolderTypes")
        else {
            return Vec::new();
        };
        let first_view = |ty: &RegKey| {
            let top = ty.open_subkey("TopViews").ok()?;
            top.enum_keys()
                .flatten()
                .filter_map(|s| top.open_subkey(s).ok())
                .min_by_key(|key| key.get_value::<u32, _>("Order").unwrap_or(u32::MAX))
        };
        let icon_mode = |view: &RegKey| icons(view.get_value("IconSize").unwrap_or(96));
        let columns = |view: &RegKey| {
            view.get_value::<String, _>("ColumnList")
                .unwrap_or_default()
        };
        let named: Vec<(String, RegKey, String)> = types
            .enum_keys()
            .flatten()
            .filter_map(|id| {
                let ty = types.open_subkey(&id).ok()?;
                let name = ty.get_value("CanonicalName").ok()?;
                Some((id, ty, name))
            })
            .collect();
        let mode = |view: &RegKey| match view.get_value::<u32, _>("LogicalViewMode") {
            Ok(1) => Some(Mode::Details),
            Ok(2) => Some(Mode::Tiles),
            Ok(3) => icon_mode(view),
            Ok(4) => Some(Mode::List),
            Ok(5) => Some(Mode::Content),
            _ => None,
        };
        let sorted = |view: &RegKey| {
            parse_sort(
                &view
                    .get_value::<String, _>("SortByList")
                    .unwrap_or_default(),
            )
        };
        named
            .iter()
            .filter_map(|(id, ty, name)| {
                let first = first_view(ty)?;
                let results = named
                    .iter()
                    .find(|(_, _, other)| other.strip_suffix(".SearchResults") == Some(name))
                    .and_then(|(_, ty, _)| first_view(ty))
                    .map(|view| Results {
                        mode: mode(&view).or(Some(Mode::Content)),
                        columns: parse_columns(&columns(&view), '0'),
                        offered: parse_offered(&columns(&view)),
                        sort: sorted(&view),
                    })
                    .unwrap_or_default();
                let opening = mode(&first);
                let list = columns(&first);
                Some(Template {
                    id: id.clone(),
                    name: name.clone(),
                    default: opening.filter(|mode| *mode != Mode::Details),
                    fields: parse_columns(&list, '0'),
                    offered: parse_columns(&list, '1'),
                    opening: Saved {
                        mode: opening,
                        columns: Vec::new(),
                        sort: sorted(&first).into_iter().next(),
                        group: first
                            .get_value::<String, _>("GroupBy")
                            .ok()
                            .filter(|name| name.starts_with("System.") && name != NO_GROUP)
                            .map(|name| {
                                (
                                    name,
                                    first.get_value::<u32, _>("GroupAscending").ok() == Some(0),
                                )
                            }),
                    },
                    directory: matches!(
                        name.strip_prefix(types::SYNCED).unwrap_or(name),
                        "Generic" | "Documents" | "Pictures" | "Videos" | "Music"
                    ) || matches!(name.as_str(), "Downloads" | "Contacts" | "Searches"),
                    results,
                })
            })
            .collect()
    })
}

impl Template {
    fn is(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name) || self.id.eq_ignore_ascii_case(name)
    }

    fn of_directory(name: &str) -> Option<&'static Self> {
        templates().iter().find(|ty| ty.directory && ty.is(name))
    }

    /// Whether it shows other columns than a plain folder does.
    fn has_own_columns(&self) -> bool {
        !matches!(
            self.name.strip_prefix(types::SYNCED).unwrap_or(&self.name),
            "Generic" | "Documents" | "Downloads"
        )
    }
}

/// The columns of one of Windows' folder types, those it shows and then those it offers.
pub(crate) fn listed(kind: &str) -> Vec<(&'static Field, bool)> {
    templates()
        .iter()
        .find(|ty| ty.is(kind))
        .into_iter()
        .flat_map(|ty| {
            let shown = ty.fields.iter().map(|field| (field, true));
            shown.chain(ty.offered.iter().map(|field| (field, false)))
        })
        .collect()
}

/// The canonical name of a folder type, such as Documents.
pub(crate) fn type_name(id: &str) -> Option<&'static str> {
    Some(&templates().iter().find(|ty| ty.is(id))?.name)
}

/// How File Explorer would open a folder that is not a directory: a compressed one, or a place
/// such as the Recycle Bin. `kind` is the folder type it has if Windows has not kept another.
/// `None` if nothing is kept about it, and then the folder itself decides. Reading claims none
/// of the 5000 places Windows keeps for this.
pub(crate) fn saved(path: &Path, kind: Option<&str>) -> Option<Saved> {
    let _apartment = super::Apartment::initialize().ok()?;
    let pidl = items::parse(path).ok()?;
    let hint = types::remembered(&pidl);
    let ty = hint
        .as_deref()
        .or(kind)
        .and_then(|name| templates().iter().find(|ty| ty.is(name)));
    let id = ty.map_or(GENERIC_FOLDER_TYPE, |ty| ty.id.as_str());
    let kept = bag(&pidl, &format!(r"Shell\{id}")).and_then(|state| {
        let mode = saved_mode(&state)?;
        let (sort, group) = columns::orders(&state);
        Some(Saved {
            mode: Some(mode),
            columns: columns::read(&state).unwrap_or_default(),
            sort,
            group: group.filter(|(name, _)| name != NO_GROUP),
        })
    });
    kept.or_else(|| {
        let ty = ty?;
        let columns = ty
            .fields
            .iter()
            .map(|field| SavedColumn {
                name: field.name.clone(),
                width: 0,
            })
            .collect();
        Some(Saved {
            columns,
            ..ty.opening.clone()
        })
    })
}

fn bag(pidl: &items::Pidl, name: &str) -> Option<IPropertyBag> {
    // NOAUTODEFAULTS avoids merging in defaults for unrelated folder types.
    let flags = SHGVSPB_NOAUTODEFAULTS | SHGVSPB_PERFOLDER | SHGVSPB_PERUSER;
    unsafe { SHGetViewStatePropertyBag(Some(pidl.0), &HSTRING::from(name), flags) }.ok()
}

fn saved_mode(state: &IPropertyBag) -> Option<Mode> {
    let mode = unsafe { PSPropertyBag_ReadDWORD(state, w!("Mode")) }.ok()? as i32;
    Some(match mode {
        n if n == FVM_DETAILS.0 => Mode::Details,
        n if n == FVM_LIST.0 => Mode::List,
        n if n == FVM_TILE.0 => Mode::Tiles,
        n if n == FVM_CONTENT.0 => Mode::Content,
        n if n == FVM_SMALLICON.0 => Mode::Icons(16),
        n if n == FVM_ICON.0 || n == FVM_THUMBNAIL.0 => {
            return icons(unsafe { PSPropertyBag_ReadDWORD(state, w!("IconSize")) }.ok()?);
        }
        _ => return None,
    })
}

pub(crate) fn save_columns(path: &Path, id: &str, fields: &[SavedColumn]) -> Result<(), String> {
    if !content::fixed_drive(path)
        || !std::fs::symlink_metadata(path)
            .is_ok_and(|meta| meta.is_dir() && content::readable(&meta))
    {
        return Err(windows_error(
            ERROR_NOT_SUPPORTED,
            "Explorer column sharing requires a local filesystem folder",
        ));
    }
    let _apartment = super::Apartment::initialize()?;
    let pidl = items::parse(path)?;
    let state = bag(&pidl, &format!(r"Shell\{id}")).ok_or_else(|| {
        windows_error(
            ERROR_PATH_NOT_FOUND,
            "Could not open Explorer's folder layout",
        )
    })?;
    let _ = columns::read(&state).ok_or_else(|| {
        windows_error(
            ERROR_PATH_NOT_FOUND,
            "Explorer's saved column layout is unavailable",
        )
    })?;
    columns::write(&state, fields).map_err(|err| err.to_string())
}

/// How the results of a search in this folder are shown.
pub(crate) fn results(path: &Path, contents: Contents) -> Option<&'static Results> {
    let _apartment = super::Apartment::initialize().ok()?;
    let meta = content::local_drive(path)
        .then(|| std::fs::symlink_metadata(path).ok())
        .flatten()
        .filter(content::readable);
    let kind = meta.and_then(|meta| {
        let pidl = items::parse(path).ok()?;
        if meta.is_dir() {
            Some(directory_type(path, &pidl, contents))
        } else {
            types::remembered(&pidl)
        }
    });
    let name = kind.as_deref().or(contents.kind).unwrap_or("Generic");
    // The types of synced folders and of libraries share the results of the plain one.
    let name = name.strip_prefix(types::SYNCED).unwrap_or(name);
    let name = name.split('.').next().unwrap_or(name);
    let find = |name: &str| {
        templates()
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name) || t.id.eq_ignore_ascii_case(name))
            .map(|t| &t.results)
            .filter(|results| !results.columns.is_empty())
    };
    find(name).or_else(|| find("Generic"))
}

fn directory_type(path: &Path, pidl: &items::Pidl, contents: Contents) -> String {
    types::of(path, pidl, contents, |name| {
        Template::of_directory(name).is_some()
    })
}

/// Invoked once on the listing worker when RSExplorer has no customization.
/// Neither a remote path nor a placeholder is opened to determine a layout.
pub(crate) fn read(path: &Path, contents: Contents) -> Option<Settings> {
    if !content::local_drive(path) || !content::readable(&std::fs::symlink_metadata(path).ok()?) {
        return None;
    }
    let _apartment = super::Apartment::initialize().ok()?;
    let pidl = items::parse(path).ok()?;
    let ty = Template::of_directory(&directory_type(path, &pidl, contents));
    if ty.is_some_and(|ty| Some(ty.name.as_str()) == contents.kind) {
        types::remember(path, &pidl, contents);
    }
    let id = ty.map_or(GENERIC_FOLDER_TYPE, |ty| ty.id.as_str());
    let state = bag(&pidl, &format!(r"Shell\{id}"));
    let saved_columns = state
        .as_ref()
        .and_then(columns::read)
        .filter(|columns| !columns.is_empty());
    let column_bag = saved_columns.is_some().then(|| id.to_owned());
    let columns = ty
        .filter(|ty| ty.has_own_columns())
        .map_or(&[][..], |ty| ty.fields.as_slice());
    let kept = state
        .as_ref()
        .and_then(|state| Some((saved_mode(state)?, columns::orders(state))));
    let (mode, (sort, group)) = match kept {
        Some((mode, orders)) => (Some(mode), orders),
        None => (
            ty.and_then(|ty| ty.default),
            ty.map(|ty| (ty.opening.sort.clone(), ty.opening.group.clone()))
                .unwrap_or_default(),
        ),
    };
    Some(Settings {
        mode,
        columns,
        saved_columns: saved_columns.unwrap_or_default(),
        column_bag,
        listed: listed(ty.map_or("Generic", |ty| &ty.name)),
        sort: sort.filter(|(name, _)| name != NO_GROUP),
        group: group.filter(|(name, _)| name != NO_GROUP),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_columns_respect_the_shell_order_and_width_overrides() {
        let list = parse_columns(
            "prop:0(34)System.ItemNameDisplay;0System.ItemDate;1System.DateCreated;0System.Size",
            '0',
        );
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].characters, Some(34));
        assert_eq!(list[1].name, "System.ItemDate");
        assert_eq!(list[1].characters, None);
        assert_eq!(list[2].name, "System.Size");
        assert!(parse_columns("prop:0(garbage)System.Size;1System.Rating", '0').is_empty());
    }

    #[test]
    fn a_library_opens_in_order_and_says_where_its_files_are() {
        let ty = |name: &str| templates().iter().find(|ty| ty.is(name)).unwrap();
        let library = ty("Documents.Library");
        assert!(!library.directory);
        assert_eq!(library.opening.mode, Some(Mode::Details));
        assert_eq!(
            library.opening.sort,
            Some(("System.ItemNameDisplay".into(), false))
        );
        assert_eq!(
            library.opening.group,
            Some((super::super::properties::LOCATION.into(), false))
        );
        assert!(ty("Generic").directory && ty("Generic").opening.group.is_none());
        assert_eq!(type_name(&ty("Documents").id), Some("Documents"));
    }

    #[test]
    fn a_results_template_keeps_its_offers_and_the_order_it_sorts_by() {
        assert_eq!(
            parse_offered(
                "prop:0(34)System.ItemNameDisplay;1System.Search.Rank;2System.Rating;0System.Size"
            ),
            [
                "System.ItemNameDisplay",
                "System.Size",
                "System.Search.Rank"
            ]
        );
        assert_eq!(
            parse_sort("prop:-System.Search.Rank;+System.ItemDate;System.ItemNameDisplay"),
            [
                ("System.Search.Rank".to_owned(), true),
                ("System.ItemDate".to_owned(), false),
                ("System.ItemNameDisplay".to_owned(), false)
            ]
        );
    }

    #[test]
    fn user_zooms_are_bounded() {
        assert_eq!(icons(48), Some(Mode::Icons(48)));
        assert_eq!(icons(0), None);
        assert_eq!(icons(u32::MAX), None);
    }
}
