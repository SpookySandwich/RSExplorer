//! A folder request must never be interpreted as a switch. The registry always passes
//! a separate --shell-open argument. Win+E follows Explorer's start-folder preference.
use crate::shell::windows_error;
use windows::Win32::Foundation::ERROR_BAD_ARGUMENTS;
mod identity;
pub(crate) use identity::image;
pub(crate) mod relay;
use std::{
    ffi::OsString,
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::Command,
};

use crate::{
    listing,
    setup::Step,
    view::navigation_bar::{known_address, namespace_path},
};

fn start_folder(launch_to: Option<u32>) -> PathBuf {
    match launch_to {
        Some(1) => crate::places_tree::THIS_PC_PLACE.into(),
        Some(3) => listing::known_folder(&windows::Win32::UI::Shell::FOLDERID_Downloads)
            .unwrap_or_else(|| listing::HOME_PLACE.into()),
        _ => listing::HOME_PLACE.into(),
    }
}

/// A new Explorer window follows Folder Options. Explicit Home requests and
/// a normal RSExplorer session restore are distinct launch actions.
fn explorer_start() -> PathBuf {
    let preference = winreg::HKCU
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced")
        .and_then(|key| key.get_value::<u32, _>("LaunchTo"))
        .ok();
    start_folder(preference)
}

#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    Browse {
        initial: Option<PathBuf>,
        selected: Option<PathBuf>,
        activate: bool,
    },
    Explorer(OsString),
    Restore,
    Uninstall,
    DefaultManager,
    Setup(Step),
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        windows_error(
            ERROR_BAD_ARGUMENTS,
            "Expected one folder or a single item to select",
        ),
    )
}

/// What the setup program asks for: a step and, if Windows may ask the user something, the window to ask over.
fn setup(first: &str, rest: &[OsString]) -> Option<Step> {
    let window = |rest: &[OsString]| match rest {
        [] => Some(None),
        [window] => window.to_str()?.parse().ok().map(Some),
        _ => None,
    };
    match (first, rest) {
        ("--close", [folder, rest @ ..]) if Path::new(folder).is_absolute() => {
            let idle = match rest {
                [] => false,
                [idle] if idle == "--idle" => true,
                _ => return None,
            };
            Some(Step::Close {
                folder: folder.into(),
                idle,
            })
        }
        ("--update-service", rest) => window(rest).map(Step::UpdateService),
        ("--uninstall", [quiet, rest @ ..]) if quiet == "--quiet" => {
            window(rest).map(Step::Uninstall)
        }
        _ => None,
    }
}

/// The two pipes to a window, for a process that is to host its preview handlers.
pub(crate) fn preview_host(mut args: impl Iterator<Item = OsString>) -> Option<(usize, usize)> {
    use crate::shell::preview::worker::{WORKER, pipes};
    if args.next()? != WORKER {
        return None;
    }
    let mut text = || args.next()?.into_string().ok();
    let (input, output) = (text(), text());
    pipes(input.as_deref(), output.as_deref()).filter(|_| args.next().is_none())
}

pub(crate) fn parse(args: impl Iterator<Item = OsString>) -> io::Result<Action> {
    let mut args = args.peekable();
    let activate = args.next_if(|v| v == "--no-activate").is_none();
    let browse = |initial, selected| {
        Ok(Action::Browse {
            initial,
            selected,
            activate,
        })
    };
    let Some(first) = args.next() else {
        return browse(None, None);
    };
    let mut select = false;
    let mut shell = false;
    let target = match first.to_str() {
        Some("--restore-defaults") if activate && args.peek().is_none() => {
            return Ok(Action::Restore);
        }
        Some("--uninstall") if activate && args.peek().is_none() => {
            return Ok(Action::Uninstall);
        }
        Some("--default-file-manager") if activate && args.peek().is_none() => {
            return Ok(Action::DefaultManager);
        }
        Some(step @ ("--close" | "--update-service" | "--uninstall")) if activate => {
            let rest: Vec<_> = args.collect();
            return setup(step, &rest).map(Action::Setup).ok_or_else(invalid);
        }
        Some("--home") if args.peek().is_none() => {
            return browse(Some(listing::HOME_PLACE.into()), None);
        }
        Some("--win-e") if args.peek().is_none() => {
            return browse(Some(explorer_start()), None);
        }
        Some("--shell-open") => {
            shell = true;
            args.next().ok_or_else(invalid)?
        }
        Some("--select") => {
            select = true;
            args.next().ok_or_else(invalid)?
        }
        Some("--") => args.next().ok_or_else(invalid)?,
        _ => {
            // Explorer accepts /select,"path" and /select, "path". Work in UTF-16
            // so paths with unpaired surrogate code units also round-trip.
            let mut units: Vec<_> = first.encode_wide().collect();
            for (flag, selecting) in [("/select,", true), ("/e,", false)] {
                if units.len() >= flag.len()
                    && units[..flag.len()]
                        .iter()
                        .zip(flag.bytes())
                        .all(|(&unit, byte)| {
                            unit <= 127 && (unit as u8).eq_ignore_ascii_case(&byte)
                        })
                {
                    select = selecting;
                    units.drain(..flag.len());
                    break;
                }
            }
            if units.is_empty() {
                args.next().ok_or_else(invalid)?
            } else {
                OsString::from_wide(&units)
            }
        }
    };
    if target.is_empty() || args.next().is_some() {
        return Err(invalid());
    }

    // Windows parses the final slash of the quoted substitution "D:\" as an escape
    // for the closing quote. A double quote can never end a Windows filename.
    let target = if target.as_encoded_bytes().last() == Some(&b'"') {
        let mut units: Vec<_> = target.encode_wide().collect();
        *units.last_mut().unwrap() = b'\\' as u16;
        OsString::from_wide(&units)
    } else {
        target
    };
    let path = Path::new(&target);
    if !path.is_absolute() && !select {
        let name = target.to_string_lossy();
        let is_namespace = name.starts_with("::")
            || name
                .get(..6)
                .is_some_and(|s| s.eq_ignore_ascii_case("shell:"));
        if is_namespace && let Some(place) = namespace_path(&name) {
            return browse(Some(place.into()), None);
        }
        if is_namespace && let Some(path) = known_address(&name) {
            return browse(Some(path), None);
        }
        // Other virtual folders must still be able to reach their original handler.
        if is_namespace {
            return Ok(Action::Explorer(target));
        }
        if shell {
            return Err(invalid());
        }
    }
    let path = listing::exact_directory_path(path)?.into_owned();
    if select && let Some(parent) = path.parent().filter(|parent| parent.is_absolute()) {
        return browse(Some(parent.to_path_buf()), Some(path));
    }
    browse(Some(path), None)
}

/// Bypass the registered verb, without cmd.exe or a second round of shell expansion.
/// Windows' Indexing Options, where Explorer's "Change indexed locations" goes.
pub(crate) fn open_indexing_options() -> io::Result<()> {
    crate::shell::capture::allow_operation("Change indexed locations").map_err(io::Error::other)?;
    let control = crate::shell::windows_directory()?.join(r"System32\control.exe");
    std::process::Command::new(control)
        .args(["/name", "Microsoft.IndexingOptions"])
        .spawn()
        .map(drop)
}

/// Opens a place that only Windows can show. `None` if RSExplorer shows it itself.
pub(crate) fn outside(path: &Path) -> Option<io::Result<()>> {
    crate::listing::shown_by_windows(path).map(|name| open_in_windows(name.into()))
}

pub(crate) fn open_in_windows(target: OsString) -> io::Result<()> {
    crate::shell::capture::allow_operation("Open Windows Explorer").map_err(io::Error::other)?;
    let exe = crate::shell::windows_directory()?.join("explorer.exe");
    Command::new(exe).arg(target).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch(args: &[&str]) -> Action {
        parse(args.iter().map(OsString::from)).unwrap()
    }

    #[test]
    fn a_preview_host_is_told_from_a_folder() {
        let host = |args: &[&str]| preview_host(args.iter().map(OsString::from));
        assert_eq!(host(&["--preview-host", "12", "340"]), Some((12, 340)));
        assert_eq!(host(&["--preview-host", "12"]), None);
        assert_eq!(host(&["--preview-host", "12", "340", "5"]), None);
        assert_eq!(host(&["--no-activate", r"C:\Windows"]), None);
        assert_eq!(host(&[]), None);
    }

    #[test]
    fn win_e_is_distinct_from_restoring_a_session() {
        assert_eq!(
            start_folder(Some(1)),
            Path::new(crate::places_tree::THIS_PC_PLACE)
        );
        assert_eq!(start_folder(Some(2)), Path::new(listing::HOME_PLACE));
        assert_eq!(start_folder(None), Path::new(listing::HOME_PLACE));
        assert_eq!(
            launch(&["--win-e"]),
            Action::Browse {
                initial: Some(explorer_start()),
                selected: None,
                activate: true
            }
        );
        if let Some(downloads) = known_address("shell:Downloads") {
            assert_eq!(start_folder(Some(3)), downloads);
            assert_eq!(
                launch(&["--shell-open", "shell:Downloads"]),
                Action::Browse {
                    initial: Some(downloads),
                    selected: None,
                    activate: true,
                }
            );
        }
        assert_eq!(launch(&["--default-file-manager"]), Action::DefaultManager);
        assert_eq!(launch(&["--uninstall"]), Action::Uninstall);
        let title = format!("shell:{}", crate::locale::tr(crate::locale::Text::Home));
        assert_eq!(launch(&["--home"]), launch(&[&title]));
        assert_ne!(launch(&["--home"]), launch(&[]));
        assert_eq!(
            launch(&["--shell-open", "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"]),
            launch(&["::thispc"])
        );
        assert!(matches!(
            launch(&["--shell-open", "shell:ControlPanelFolder"]),
            Action::Explorer(_)
        ));
    }

    #[test]
    fn setup_gets_what_it_asks_for_or_nothing() {
        let folder = r"C:\Program files\RSExplorer";
        for (args, idle) in [
            (&["--close", folder][..], false),
            (&["--close", folder, "--idle"], true),
        ] {
            let folder = folder.into();
            assert_eq!(launch(args), Action::Setup(Step::Close { folder, idle }));
        }
        assert_eq!(
            launch(&["--update-service", "66052"]),
            Action::Setup(Step::UpdateService(Some(66052)))
        );
        assert_eq!(
            launch(&["--uninstall", "--quiet"]),
            Action::Setup(Step::Uninstall(None))
        );
        assert_eq!(
            launch(&["--uninstall", "--quiet", "66052"]),
            Action::Setup(Step::Uninstall(Some(66052)))
        );
        for wrong in [
            &["--close"][..],
            &["--close", "RSExplorer"],
            &["--close", folder, folder],
            &["--update-service", "a window"],
            &["--uninstall", "quiet"],
            &["--uninstall", "--quiet", "1", "2"],
            &["--shell-open", "--update-service"],
        ] {
            let args = wrong.iter().map(OsString::from);
            assert!(parse(args).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn quoted_roots_and_unc_and_spaced_paths() {
        assert_eq!(launch(&["--shell-open", "D:\""]), launch(&[r"D:\"]));
        for path in [r"\\server\share\folder", r"D:\a b\名字 & %TEMP%"] {
            assert_eq!(launch(&["--shell-open", path]), launch(&[path]));
        }
        assert!(
            parse(
                ["--shell-open", "--restore-defaults"]
                    .map(OsString::from)
                    .into_iter()
            )
            .is_err()
        );
        assert!(
            parse(
                ["--shell-open", "--uninstall"]
                    .map(OsString::from)
                    .into_iter()
            )
            .is_err()
        );
    }

    #[test]
    fn select_a_single_item_without_opening_it() {
        let item = r"C:\a b\c,d.txt";
        let expected = Action::Browse {
            initial: Some(r"C:\a b".into()),
            selected: Some(item.into()),
            activate: true,
        };
        assert_eq!(launch(&["--select", item]), expected);
        assert_eq!(launch(&["/SELECT,", item]), expected);
        assert_eq!(launch(&[r"/select,C:\a b\c,d.txt"]), expected);
        assert_eq!(launch(&[r"/e,C:\a b"]), launch(&[r"C:\a b"]));
        assert!(parse(["--select"].map(OsString::from).into_iter()).is_err());
    }
}
