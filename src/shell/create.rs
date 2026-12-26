//! Name selection belongs on the worker, next to the operation which claims
//! the name. File templates, shortcut bytes and ShellNew data all use the
//! same exclusive creation path.
use super::{
    NewType, file_operation, item_name, mutation::Created, new_item::Source, perform, quiet,
    shell_error, shell_item, validate_name,
};
use crate::shell::windows_error;
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows::Win32::Foundation::ERROR_FILE_EXISTS;
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND},
        Storage::FileSystem::{
            DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_DISPOSITION_INFO, FILE_GENERIC_WRITE,
            FileDispositionInfo, SetFileInformationByHandle,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{
            FOF_RENAMEONCOLLISION, FOLDERID_Libraries, IShellLibrary, LSF_MAKEUNIQUENAME,
            ShellLibrary,
        },
    },
    core::{HSTRING, PCWSTR},
};

fn candidates(name: &str) -> impl Iterator<Item = String> + '_ {
    let split = name.rfind('.').filter(|&at| at > 0).unwrap_or(name.len());
    let (stem, extension) = name.split_at(split);
    std::iter::once(name.to_owned())
        .chain((2..=u32::MAX).map(move |n| format!("{stem} ({n}){extension}")))
}

pub(crate) fn exclusive(
    folder: &Path,
    name: &str,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<PathBuf, String> {
    validate_name(name)?;
    for name in candidates(name) {
        validate_name(&name)?;
        let path = folder.join(&name);
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .access_mode(FILE_GENERIC_WRITE.0 | DELETE.0)
            .share_mode(0)
            .open(&path)
        {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied && path.is_dir() => continue,
            Err(err) => {
                return Err(crate::shell::failed(
                    &format!("Could not create: {name}"),
                    err,
                ));
            }
        };
        if let Err(err) = write(&mut file).and_then(|_| file.flush()) {
            // Dispose of this exact open file even if the parent is renamed.
            // Never use a path-based deletion after dropping the exclusive handle.
            let info = FILE_DISPOSITION_INFO { DeleteFile: true };
            let cleanup = unsafe {
                SetFileInformationByHandle(
                    HANDLE(file.as_raw_handle()),
                    FileDispositionInfo,
                    (&info as *const FILE_DISPOSITION_INFO).cast(),
                    size_of::<FILE_DISPOSITION_INFO>() as u32,
                )
            };
            return Err(if cleanup.is_ok() {
                crate::shell::failed(&format!("Could not write: {name}"), err)
            } else {
                crate::shell::failed(
                    &format!("Could not finish writing. A partial file may remain: {name}"),
                    err,
                )
            });
        }
        return Ok(path);
    }
    Err(windows_error(
        ERROR_FILE_EXISTS,
        "The folder has no available name for that item",
    ))
}

pub(super) fn item(
    folder: &Path,
    kind: &NewType,
    owner: Option<HWND>,
) -> Result<Option<PathBuf>, String> {
    let name = kind.default_name();
    match kind {
        NewType::Library => {
            let failed = |error| shell_error("Could not make a library", error);
            let library: IShellLibrary =
                unsafe { CoCreateInstance(&ShellLibrary, None, CLSCTX_INPROC_SERVER) }
                    .map_err(failed)?;
            let made = unsafe {
                library.SaveInKnownFolder(
                    &FOLDERID_Libraries,
                    &HSTRING::from(name),
                    LSF_MAKEUNIQUENAME,
                )
            }
            .map_err(failed)?;
            Ok(super::folder::filesystem_path(&made))
        }
        NewType::Folder => {
            // Request Explorer's numbered name for ordinary collisions. Let
            // the Shell handle races and report the actual output via COM.
            let name = candidates(&name)
                .find(|name| !folder.join(name).exists())
                .ok_or_else(|| windows_error(ERROR_FILE_EXISTS, "No available folder name"))?;
            let wide = item_name(&name)?;
            let parent = shell_item(folder)?;
            let quiet = quiet::when(quiet::adds(folder));
            let operation = file_operation(owner, FOF_RENAMEONCOLLISION | quiet)?;
            let created = Created::default();
            unsafe {
                operation.NewItem(
                    &parent,
                    FILE_ATTRIBUTE_DIRECTORY.0,
                    PCWSTR(wide.as_ptr()),
                    PCWSTR::null(),
                    &created.sink(),
                )
            }
            .map_err(|err| shell_error("Could not queue folder creation", err))?;
            perform(&operation, "Could not create the folder")?;
            Ok(created.path())
        }
        NewType::File {
            source: Source::Registered(verb),
            ..
        } => {
            super::items::invoke_new(folder, verb, owner)?;
            Ok(None)
        }
        NewType::File { source, .. } => {
            let template = match source {
                Source::Template(path) => Some(File::open(path).map_err(|err| {
                    crate::shell::failed("Could not open the file template", err)
                })?),
                _ => None,
            };
            exclusive(folder, &name, |output| {
                if let Some(mut input) = template {
                    io::copy(&mut input, output)?;
                } else if let Source::Bytes(data) = source {
                    output.write_all(data)?;
                }
                Ok(())
            })
            .map(Some)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale::{Text, tr, trf};
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static SERIAL: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "rsexplorer-create-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn transfers_report_outputs_even_when_windows_changes_the_name() {
        use crate::shell::{Request, TransferMode, execute};
        use std::fs;
        let scratch = Scratch::new();
        let target = scratch.0.join("destination");
        let outside = scratch.0.join("different name.txt");
        let existing = target.join("report Ω.txt");
        let sub = scratch.0.join("Tree");
        fs::create_dir(&target).unwrap();
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("data.bin"), [8u8, 9]).unwrap();
        fs::write(&outside, "outside").unwrap();
        fs::write(&existing, "same folder").unwrap();
        let transfer = |paths: Vec<PathBuf>, mode| {
            execute(
                Request::Transfer {
                    paths,
                    destination: target.clone(),
                    mode,
                },
                None,
            )
            .unwrap()
        };
        let copies = transfer(
            vec![existing.clone(), outside.clone(), sub.clone()],
            TransferMode::Copy,
        );
        assert_eq!(copies.len(), 3, "{copies:?}");
        let numbered = copies
            .iter()
            .find(|p| p != &&existing && p.file_name() != outside.file_name() && p.is_file())
            .unwrap();
        assert_eq!(numbered.extension().unwrap(), "txt");
        assert_eq!(fs::read_to_string(numbered).unwrap(), "same folder");
        assert_eq!(fs::read_to_string(&existing).unwrap(), "same folder");
        assert!(copies.contains(&target.join("different name.txt")));
        assert!(copies.contains(&target.join("Tree")));
        assert_eq!(fs::read(target.join(r"Tree\data.bin")).unwrap(), [8u8, 9]);
        let moved = scratch.0.join("move.txt");
        fs::write(&moved, "move").unwrap();
        assert_eq!(
            transfer(vec![existing.clone(), moved.clone()], TransferMode::Move),
            [target.join("move.txt")]
        );
        assert!(!moved.exists());
        assert_eq!(fs::read_to_string(&existing).unwrap(), "same folder");
        let links = transfer(vec![outside.clone()], TransferMode::Link);
        let link = trf(Text::ShortcutTo, &[&"different name.txt"]) + ".lnk";
        assert_eq!(links, [target.join(link)]);
        assert!(links[0].is_file());
    }

    #[test]
    fn multiple_renames_preserve_each_type_and_report_only_the_new_paths() {
        use crate::shell::{Request, execute};
        let scratch = Scratch::new();
        let folder = &scratch.0;
        let paths = [
            "first.txt",
            "second.txt",
            "cover.png",
            "README",
            "old folder",
        ]
        .map(|p| folder.join(p));
        for (i, p) in paths[..4].iter().enumerate() {
            std::fs::write(p, [i as u8]).unwrap();
        }
        std::fs::create_dir(&paths[4]).unwrap();
        let existing = folder.join("Tést.2026 (1).txt");
        std::fs::write(&existing, "leave intact").unwrap();

        let renamed = execute(
            Request::Rename {
                paths: paths.to_vec(),
                name: "Tést.2026 (1)".into(),
            },
            None,
        )
        .unwrap();
        assert_eq!(std::fs::read(&existing).unwrap(), b"leave intact");
        assert!(paths.iter().all(|p| !p.exists()));
        let unique = renamed.iter().collect::<std::collections::HashSet<_>>();
        assert_eq!(unique.len(), 5, "{renamed:?}");
        assert!(
            renamed
                .iter()
                .all(|path| path.exists() && path != &existing)
        );
        for name in [
            "Tést.2026 (1)",
            "Tést.2026 (2)",
            "Tést.2026 (1).png",
            "Tést.2026 (2).txt",
            "Tést.2026 (3).txt",
        ] {
            assert!(unique.contains(&folder.join(name)), "{renamed:?}");
        }
        assert_eq!(
            std::fs::read(folder.join("Tést.2026 (1).png")).unwrap(),
            [2]
        );
    }

    #[test]
    fn numbered_names_preserve_only_the_final_extension() {
        assert_eq!(candidates("New folder").nth(1).unwrap(), "New folder (2)");
        assert_eq!(candidates(".env").nth(2).unwrap(), ".env (3)");
        assert_eq!(
            candidates("new.file.txt").nth(1).unwrap(),
            "new.file (2).txt"
        );
    }

    #[test]
    fn concurrent_creation_never_overwrites_an_item() {
        let scratch = Scratch::new();
        let folder = &scratch.0;
        std::fs::write(folder.join("Test.txt"), "original").unwrap();
        let paths = std::thread::scope(|scope| {
            (0..12u8)
                .map(|id| {
                    scope.spawn(move || {
                        exclusive(folder, "Test.txt", |f| f.write_all(&[id])).unwrap()
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|job| job.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(std::fs::read(folder.join("Test.txt")).unwrap(), b"original");
        for (index, path) in paths.iter().enumerate() {
            assert_eq!(std::fs::read(path).unwrap(), [index as u8]);
        }
        assert!(folder.join("Test (13).txt").exists());
    }

    #[test]
    fn shell_reports_the_exact_created_and_renamed_directory() {
        use crate::shell::{Request, execute};
        let scratch = Scratch::new();
        let name = tr(Text::NewFolder);
        let first = scratch.0.join(name);
        std::fs::create_dir(&first).unwrap();
        let created = execute(
            Request::NewItem {
                parent: scratch.0.clone(),
                kind: NewType::Folder,
            },
            None,
        )
        .unwrap()
        .pop()
        .unwrap();
        assert_eq!(created, scratch.0.join(format!("{name} (2)")));
        assert!(created.is_dir());
        let renamed = execute(
            Request::Rename {
                paths: vec![created.clone()],
                name: "Tést (3)".into(),
            },
            None,
        )
        .unwrap()
        .pop()
        .unwrap();
        assert_eq!(renamed, scratch.0.join("Tést (3)"));
        assert!(renamed.is_dir() && first.is_dir() && !created.exists());
    }

    #[test]
    fn a_failed_write_removes_only_its_own_output() {
        let scratch = Scratch::new();
        let path = scratch.0.join("sample.txt");
        std::fs::write(&path, "existing").unwrap();
        assert!(
            exclusive(&scratch.0, "sample.txt", |file| {
                file.write_all(b"incomplete")?;
                Err(io::Error::other("test failure"))
            })
            .is_err()
        );
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 1);
        assert_eq!(std::fs::read(path).unwrap(), b"existing");
        assert!(exclusive(&scratch.0, r"..\sample.txt", |_| Ok(())).is_err());
    }
}
