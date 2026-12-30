//! The commands Explorer's short menu takes from the type of the item it was opened on.
//!
//! Explorer reads them from the item's own menu and lets through the names in `ORDER`, in that
//! order. They are read from the registry here, since building the item's menu would load every
//! program's extension to show the user none of them. What the rules are was measured with
//! file types made for it: a default command with a name of its own stands alone on top, Print
//! takes that place for a type without Open, and Edit, Play and Preview never show.
use super::Verb;
use crate::locale::{Text, plain_label, tr};
use crate::shell::{new_item, shortcut};
use std::path::{Path, PathBuf};
use windows::{
    Win32::UI::Shell::{ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_PROGID, AssocQueryStringW},
    core::{HSTRING, PWSTR},
};
use winreg::{HKCR, RegKey};

/// Where a command stands between Share with and Add to Favorites.
const ORDER: [&str; 15] = [
    "add",
    "runas",
    "windows.powershell.run",
    "install",
    "setdesktopwallpaper",
    "rotate90",
    "rotate270",
    "opencontaining",
    "format",
    "eject",
    "undelete",
    "extract",
    "pintohome",
    "remove",
    "pintostartscreen",
];

/// The types Windows runs rather than opens, which it offers no other program for.
const PROGRAMS: [&str; 6] = ["exe", "com", "bat", "cmd", "scr", "pif"];

pub(crate) fn rank(verb: &str) -> usize {
    ORDER
        .iter()
        .position(|name| name.eq_ignore_ascii_case(verb))
        .unwrap_or(ORDER.len())
}

/// The most items a command line is started for one by one. Explorer's short menu still has the
/// command for more, and then runs it for the first alone.
const EACH: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Offer {
    pub verb: String,
    pub label: String,
    pub access: Option<char>,
    /// There are so many files that it only runs for the first.
    pub lone: bool,
}

/// How many files a command takes at once. A type can say it for each of its commands, and
/// Windows leaves out a command that has more files than that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Model {
    Single,
    /// A window for each, so no more than fifteen.
    Document,
    /// One window for all of them.
    Player,
}

impl Model {
    fn takes(self, count: usize) -> bool {
        match self {
            Self::Single => count <= 1,
            Self::Document => count <= 15,
            Self::Player => true,
        }
    }
}

/// The files the menu was opened for, the one under the pointer first.
#[derive(Clone, Copy)]
pub(crate) struct Chosen<'a> {
    pub paths: &'a [PathBuf],
    /// Whether there are folders among them.
    pub folders: bool,
}

/// What a shortcut leads to. Its menu is that of its target, with a way to go there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    Folder,
    /// A file, or an archive Windows calls a folder.
    File {
        container: bool,
    },
    /// A page on the web, which no other program opens and Home does not keep.
    Web,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Offers {
    pub open: bool,
    /// Open only runs for the first file, as an offer that is `lone` does.
    pub open_lone: bool,
    /// The command a double-click runs when that is not Open.
    pub first: Option<Offer>,
    pub rows: Vec<Offer>,
    pub open_with: bool,
    pub link: Option<Link>,
    /// The file whose type decides, which for a shortcut is its target.
    pub subject: PathBuf,
}

impl Offers {
    /// What is known of an item before its type has been read.
    pub(crate) fn unread(path: &Path) -> Self {
        Self {
            open: true,
            open_lone: false,
            first: None,
            rows: Vec::new(),
            open_with: !is_program(path),
            link: None,
            subject: path.to_owned(),
        }
    }
}

pub(crate) fn is_program(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| PROGRAMS.iter().any(|name| name.eq_ignore_ascii_case(ext)))
}

pub(crate) fn progid(extension: &str) -> Option<String> {
    let mut text = [0u16; 256];
    let mut length = text.len() as u32;
    unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_IGNOREUNKNOWN,
            ASSOCSTR_PROGID,
            &HSTRING::from(format!(".{extension}")),
            None,
            Some(PWSTR(text.as_mut_ptr())),
            &mut length,
        )
    }
    .ok()
    .ok()?;
    let end = text.iter().position(|&unit| unit == 0)?;
    (end > 0).then(|| String::from_utf16_lossy(&text[..end]))
}

/// The registry keys that give a type its commands, the chosen program's first.
fn classes(extension: &str) -> Vec<String> {
    // Without a program in effect, Windows leaves out what the kind of file would offer too.
    let Some(program) = progid(extension) else {
        return vec![format!(".{extension}")];
    };
    let mut classes = Vec::with_capacity(4);
    classes.push(program);
    classes.push(format!(r"SystemFileAssociations\.{extension}"));
    if let Ok(key) = HKCR.open_subkey(format!(".{extension}"))
        && let Some(kind) = new_item::value(&key, "PerceivedType")
        && !kind.contains(['\\', '/'])
    {
        classes.push(format!(r"SystemFileAssociations\{kind}"));
    }
    classes
}

struct Command {
    verb: String,
    label: Option<String>,
    /// A command line, which is started for each file. Others are handed all of them at once.
    line: bool,
    model: Model,
}

fn command(shell: &RegKey, verb: String) -> Option<Command> {
    let key = shell.open_subkey(&verb).ok()?;
    let has = |name| key.get_raw_value(name).is_ok();
    if has("LegacyDisable") || has("ProgrammaticAccessOnly") || has("Extended") {
        return None;
    }
    let label = new_item::value(&key, "MUIVerb").or_else(|| new_item::value(&key, ""));
    let handed = has("ExplorerCommandHandler")
        || key.open_subkey("DropTarget").is_ok()
        || key
            .open_subkey("command")
            .is_ok_and(|command| command.get_raw_value("DelegateExecute").is_ok());
    let model = match new_item::value(&key, "MultiSelectModel") {
        Some(name) if name.eq_ignore_ascii_case("Single") => Model::Single,
        Some(name) if name.eq_ignore_ascii_case("Document") => Model::Document,
        Some(name) if name.eq_ignore_ascii_case("Player") => Model::Player,
        _ if handed => Model::Player,
        _ => Model::Document,
    };
    Some(Command {
        verb,
        label,
        line: !handed,
        model,
    })
}

impl Command {
    fn offer(self) -> Offer {
        let own = |text: Text, access| (tr(text).to_owned(), Some(access));
        let (label, access) = match self.label {
            Some(label) => plain_label(&label),
            None if self.verb.eq_ignore_ascii_case("runas") => own(Text::RunAsAdministrator, 'A'),
            None if self.verb.eq_ignore_ascii_case("print") => own(Text::Print, 'P'),
            None => (self.verb.clone(), None),
        };
        Offer {
            verb: self.verb,
            label,
            access,
            lone: false,
        }
    }
}

/// The commands of a type, from its keys in the order Windows consults them, and the name of
/// the one a double-click runs where the type says so.
fn read(classes: &[String]) -> (Vec<Command>, Option<String>) {
    let mut commands: Vec<Command> = Vec::new();
    let mut default = None;
    for class in classes {
        let Ok(shell) = HKCR.open_subkey(format!(r"{class}\shell")) else {
            continue;
        };
        if default.is_none() {
            // The value can list several, best first.
            default = new_item::value(&shell, "")
                .and_then(|names| names.split([',', ' ']).next().map(str::to_owned))
                .filter(|name| !name.is_empty());
        }
        for verb in shell.enum_keys().flatten() {
            if !commands
                .iter()
                .any(|known| known.verb.eq_ignore_ascii_case(&verb))
                && let Some(command) = command(&shell, verb)
            {
                commands.push(command);
            }
        }
    }
    (commands, default)
}

/// Whether a command is there for a selection. `shared` says whether the other files have a
/// command line of that name too: Windows does not start one for some of them.
fn available(command: &Command, count: usize, shared: impl Fn(&str) -> bool) -> bool {
    command.model.takes(count) && (count <= 1 || !command.line || shared(&command.verb))
}

struct Choice {
    open: Option<Offer>,
    first: Option<Offer>,
    rows: Vec<Offer>,
}

fn choose(
    commands: Vec<Command>,
    default: Option<&str>,
    count: usize,
    shared: impl Fn(&str) -> bool,
) -> Choice {
    let named = |verb: &str| {
        commands
            .iter()
            .position(|command| command.verb.eq_ignore_ascii_case(verb))
    };
    let open = named("open").is_some();
    let first = default
        .filter(|verb| !verb.eq_ignore_ascii_case("open"))
        .and_then(named)
        .or_else(|| (!open).then(|| named("print")).flatten());
    let mut choice = Choice {
        open: None,
        first: None,
        rows: Vec::new(),
    };
    for (index, command) in commands.into_iter().enumerate() {
        if !available(&command, count, &shared) {
            continue;
        }
        let lone = command.line && count > EACH;
        let offer = Offer {
            lone,
            ..command.offer()
        };
        if Some(index) == first {
            choice.first = Some(offer);
        } else if offer.verb.eq_ignore_ascii_case("open") {
            choice.open = Some(offer);
        } else if rank(&offer.verb) < ORDER.len() {
            choice.rows.push(offer);
        }
    }
    choice.rows.sort_by_key(|offer| rank(&offer.verb));
    choice
}

fn extension_of(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| !ext.is_empty() && !ext.contains(['\\', '/']))
        .map(str::to_ascii_lowercase)
}

/// The command lines the other types of a selection have, by type. A shortcut has those of what
/// it leads to.
fn other_lines(chosen: Chosen, own: &str) -> Vec<Vec<String>> {
    let mut types: Vec<Option<String>> = Vec::new();
    for path in chosen.paths.iter().skip(1) {
        let extension = if shortcut::is_link(path) {
            shortcut::target(path).as_deref().and_then(extension_of)
        } else {
            extension_of(path)
        };
        if extension.as_deref() != Some(own) && !types.contains(&extension) {
            types.push(extension);
        }
    }
    let lines = |extension: Option<String>| {
        let commands = extension.map(|ext| read(&classes(&ext)).0);
        let lines = commands.into_iter().flatten().filter(|c| c.line);
        lines.map(|c| c.verb.to_ascii_lowercase()).collect()
    };
    types.into_iter().map(lines).collect()
}

/// What the menu offers for these files. The first is the one the menu was opened on, whose
/// type decides for all of them. The caller owns the worker's COM apartment.
pub(crate) fn read_files(chosen: Chosen) -> Option<Offers> {
    let paths = chosen.paths;
    let mut offers = read_types(chosen)?;
    if paths.len() == 1
        && offers.link != Some(Link::Folder)
        && let Some(extension) = extension_of(&offers.subject)
        && classes(&extension).iter().any(|class| starts(class))
    {
        offers.rows.extend(start(&paths[0]));
    }
    Some(offers)
}

/// The same from the registry alone, which is quick enough to ask before the menu shows.
pub(crate) fn read_types(chosen: Chosen) -> Option<Offers> {
    let paths = chosen.paths;
    let path = paths.first()?;
    let mut offers = Offers::unread(path);
    let links = paths.iter().all(|path| shortcut::is_link(path));
    if shortcut::is_link(path) && links {
        if let Some(target) = shortcut::target(path) {
            offers.link = Some(if target.is_dir() {
                Link::Folder
            } else {
                Link::File {
                    container: crate::listing::sources::is_container(&target),
                }
            });
            offers.open_with = offers.link != Some(Link::Folder) && !is_program(&target);
            offers.subject = target;
        }
        if offers.link == Some(Link::Folder) {
            return Some(offers);
        }
    }
    let Some(extension) = extension_of(&offers.subject) else {
        offers.open = false;
        return Some(offers);
    };
    let (commands, default) = read(&classes(&extension));
    // Most types have no command line to compare, or no other type beside them.
    let others = std::cell::OnceCell::new();
    let choice = choose(commands, default.as_deref(), paths.len(), |verb| {
        let others = others.get_or_init(|| other_lines(chosen, &extension));
        let verb = verb.to_ascii_lowercase();
        !chosen.folders && others.iter().all(|lines| lines.contains(&verb))
    });
    offers.open = choice.open.is_some();
    offers.open_lone = choice.open.is_some_and(|open| open.lone);
    (offers.first, offers.rows) = (choice.first, choice.rows);
    if offers.link.is_none() && extension == "url" {
        offers.link = Some(Link::Web);
        offers.open_with = false;
    }
    // Windows opens a shortcut whose target it cannot tell the type of by itself.
    if offers.link.is_none() && shortcut::is_link(path) {
        offers.open = true;
        offers.open_with = false;
    }
    Some(offers)
}

/// Whether a type can go on Start. Its handler is Windows' own.
fn starts(class: &str) -> bool {
    HKCR.open_subkey(format!(r"{class}\shellex\ContextMenuHandlers"))
        .is_ok_and(|handlers| {
            handlers.enum_keys().flatten().any(|name| {
                let id = handlers
                    .open_subkey(&name)
                    .ok()
                    .and_then(|key| new_item::value(&key, ""));
                [Some(name), id]
                    .into_iter()
                    .flatten()
                    .any(|id| super::states::is_start(&id))
            })
        })
}

fn start(path: &Path) -> Option<Offer> {
    let mut verbs: Vec<Verb> = Vec::new();
    super::states::start(&super::array(&[path.to_owned()]).ok()?, &mut verbs)?;
    let verb = verbs.into_iter().find(|verb| verb.enabled)?;
    let (label, access) = if verb.name.eq_ignore_ascii_case("PinToStartScreen") {
        (tr(Text::PinToStart), 'P')
    } else {
        (tr(Text::UnpinFromStart), 'P')
    };
    Some(Offer {
        verb: verb.name,
        label: label.to_owned(),
        access: Some(access),
        lone: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(verbs: &[&str]) -> Vec<Command> {
        verbs
            .iter()
            .map(|&verb| Command {
                verb: verb.into(),
                label: Some(format!("Label of {verb}")),
                line: true,
                model: Model::Document,
            })
            .collect()
    }

    /// Asked of the Shell's own menu and of Explorer with types made for it.
    #[test]
    fn the_model_of_a_command_decides_how_many_files_it_takes() {
        let there = |line, model, count| {
            let command = Command {
                verb: "open".into(),
                label: None,
                line,
                model,
            };
            available(&command, count, |_| true)
        };
        for line in [true, false] {
            assert!(there(line, Model::Single, 1) && !there(line, Model::Single, 2));
            assert!(there(line, Model::Document, 15) && !there(line, Model::Document, 16));
            assert!(there(line, Model::Player, 130));
        }
    }

    #[test]
    fn a_command_line_needs_the_other_files_to_have_it() {
        let command = |line| Command {
            verb: "print".into(),
            label: None,
            line,
            model: Model::Player,
        };
        assert!(!available(&command(true), 2, |_| false));
        assert!(available(&command(true), 2, |verb| verb == "print"));
        assert!(available(&command(true), 1, |_| false));
        // One that is handed the files gets whatever is selected.
        assert!(available(&command(false), 2, |_| false));
    }

    #[test]
    fn past_a_hundred_a_command_line_runs_for_the_first_alone() {
        let rows = |line, count| {
            let command = Command {
                verb: "open".into(),
                label: None,
                line,
                model: Model::Player,
            };
            choose(vec![command], None, count, |_| true)
                .open
                .map(|open| open.lone)
        };
        assert_eq!(rows(true, 100), Some(false));
        assert_eq!(rows(true, 101), Some(true));
        assert_eq!(rows(false, 101), Some(false));
    }

    fn shown(verbs: &[&str], default: Option<&str>) -> (bool, Option<String>, Vec<String>) {
        let choice = choose(commands(verbs), default, 1, |_| true);
        (
            choice.open.is_some(),
            choice.first.map(|offer| offer.verb),
            choice.rows.into_iter().map(|offer| offer.verb).collect(),
        )
    }

    /// Each line is what Explorer's menu showed for a type with exactly these commands.
    #[test]
    fn types_offer_what_explorer_offers_for_them() {
        let nothing = Vec::<String>::new;
        assert_eq!(shown(&["edit"], None), (false, None, nothing()));
        assert_eq!(shown(&["play"], None), (false, None, nothing()));
        assert_eq!(shown(&["preview"], None), (false, None, nothing()));
        assert_eq!(
            shown(&["edit", "print"], None),
            (false, Some("print".into()), nothing())
        );
        assert_eq!(
            shown(&["open", "preview", "print"], None),
            (true, None, nothing())
        );
        assert_eq!(
            shown(&["frob", "open"], Some("frob")),
            (true, Some("frob".into()), nothing())
        );
        assert_eq!(
            shown(&["frob", "print"], Some("frob")),
            (false, Some("frob".into()), nothing())
        );
        assert_eq!(
            shown(
                &[
                    "install",
                    "installAllUsers",
                    "mount",
                    "Open",
                    "RunAs",
                    "Windows.PowerShell.Run"
                ],
                None
            ),
            (
                true,
                None,
                vec![
                    "RunAs".into(),
                    "Windows.PowerShell.Run".into(),
                    "install".into()
                ]
            )
        );
    }

    #[test]
    fn a_name_without_a_type_has_no_program_to_open_it() {
        let offers = read_files(Chosen {
            paths: &["README".into()],
            folders: false,
        })
        .unwrap();
        assert!(!offers.open && offers.open_with && offers.rows.is_empty());
    }

    #[test]
    fn a_program_runs_only_with_other_programs() {
        let run = |others: &[&str]| {
            let paths: Vec<_> = others.iter().map(PathBuf::from).collect();
            let folders = false;
            read_files(Chosen {
                paths: &paths,
                folders,
            })
            .unwrap()
        };
        let one = run(&["a.exe", "b.exe"]);
        assert!(one.open && !one.open_with);
        assert!(one.rows.iter().any(|offer| offer.verb == "runas"));
        // Windows 11 opens text in an app of its own, which has no command line. The Notepad of
        // Windows Server has one, as a program does.
        if crate::shell::on_windows_server() {
            println!("Skipped: a program beside a text file. Windows Server has the old Notepad.");
        } else {
            let mixed = run(&["a.exe", "b.txt"]);
            assert!(!mixed.open && mixed.rows.is_empty());
        }
        assert!(run(&["b.txt", "a.exe"]).open);
    }
}
