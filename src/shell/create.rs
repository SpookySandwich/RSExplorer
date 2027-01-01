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
                return Err(crate::shell::failed("Could not create the item", err));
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
                crate::shell::failed("Could not write the item", err)
            } else {
                crate::shell::failed("Could not finish writing. A partial file may remain", err)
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
