//! Let the Shell serialize the link into memory first. Saving directly to a
//! path with IPersistFile would replace an existing shortcut on collision.
use crate::locale::{Text, trf};
use crate::shell::windows_error;
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use windows::Win32::Foundation::{ERROR_BAD_PATHNAME, ERROR_INVALID_NAME};
use windows::{
    Win32::{
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistStream},
        UI::Shell::{
            IShellLinkW, IStream_Read, IStream_Reset, IStream_Size, SHCreateMemStream, ShellLink,
        },
    },
    core::{Interface, PCWSTR},
};

/// Other kinds of shortcut receive the system arrow as well. Only .lnk files
/// can be read as persisted IShellLink objects.
pub(crate) fn is_link(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
}

/// Read the stored target without invoking the shortcut, searching for an
/// absent item or rewriting the link. Leave programs and special Shell links
/// to their normal handler. The caller owns the worker's COM apartment.
pub(crate) fn folder_target(path: &Path) -> Option<PathBuf> {
    stored_target(path, false).filter(|p| p.is_dir())
}

/// What a shortcut leads to, whatever arguments it passes and whether or not it is there.
pub(crate) fn target(path: &Path) -> Option<PathBuf> {
    read_target(path, true, true)
}

/// Read exactly what the shortcut stores for incidental icon work. A raw
/// path skips link tracking and must be checked before touching its target.
pub(crate) fn stored_target(path: &Path, raw_path: bool) -> Option<PathBuf> {
    read_target(path, raw_path, false)
}

fn read_target(path: &Path, raw_path: bool, arguments: bool) -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::Win32::System::Com::{IPersistFile, STGM_READ};
    if !is_link(path) {
        return None;
    }
    let name = super::shell_path(path).ok()?;
    let mut raw = vec![0u16; 32768];
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>()
            .ok()?
            .Load(PCWSTR(name.as_ptr()), STGM_READ)
            .ok()?;
        link.GetArguments(&mut raw).ok()?;
        if raw[0] != 0 && !arguments {
            return None;
        }
        let flags = if raw_path {
            windows::Win32::UI::Shell::SLGP_RAWPATH.0 as u32
        } else {
            0
        };
        link.GetPath(&mut raw, std::ptr::null_mut(), flags).ok()?;
    }
    let end = raw.iter().position(|c| *c == 0)?;
    let target = PathBuf::from(OsString::from_wide(&raw[..end]));
    target.is_absolute().then_some(target)
}

pub(super) fn create(paths: &[PathBuf], folder: &Path) -> Result<Vec<PathBuf>, String> {
    super::require_items(paths)?;
    if !folder.is_absolute() {
        return Err(windows_error(
            ERROR_BAD_PATHNAME,
            "Choose a destination folder",
        ));
    }
    let mut created = Vec::with_capacity(paths.len());
    for path in paths {
        let file = path
            .file_name()
            .ok_or_else(|| windows_error(ERROR_INVALID_NAME, "This item has no file name"))?;
        let name = trf(Text::ShortcutTo, &[&file.to_string_lossy()]) + ".lnk";
        let target = super::shell_path(path)?;
        let parent = path.parent().map(super::shell_path).transpose()?;
        let data = serialize(&target, parent.as_deref())
            .map_err(|err| super::shell_error("Could not create a shortcut", err))?;
        created.push(super::create::exclusive(folder, &name, |out| {
            out.write_all(&data)
        })?);
    }
    Ok(created)
}

fn serialize(target: &[u16], parent: Option<&[u16]>) -> windows::core::Result<Vec<u8>> {
    // The caller owns the COM apartment and both buffers are NUL-terminated.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(target.as_ptr()))?;
        if let Some(directory) = parent {
            link.SetWorkingDirectory(PCWSTR(directory.as_ptr()))?;
        }
        let stream = SHCreateMemStream(None).ok_or_else(windows::core::Error::from_thread)?;
        link.cast::<IPersistStream>()?.Save(&stream, true)?;
        let len = IStream_Size(&stream)?;
        if len == 0 || len > 16 * 1024 * 1024 {
            return Err(windows::Win32::Foundation::E_UNEXPECTED.into());
        }
        IStream_Reset(&stream)?;
        let mut bytes = vec![0; len as usize];
        IStream_Read(&stream, bytes.as_mut_ptr().cast(), bytes.len() as u32)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, fs, os::windows::ffi::OsStringExt};
    use windows::Win32::System::Com::{IPersistFile, STGM_READ};
    #[test]
    fn shell_can_read_both_numbered_shortcuts_without_launching_them() {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        let folder = std::env::temp_dir().join(format!("rsexplorer-link-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let file = folder.join("Sample Ω.txt");
        fs::write(&file, "contents").unwrap();
        create(&[file.clone(), file.clone()], &folder).unwrap();
        let shortcut = trf(Text::ShortcutTo, &[&"Sample Ω.txt"]);
        for name in [format!("{shortcut}.lnk"), format!("{shortcut} (2).lnk")] {
            let path = crate::shell::shell_path(&folder.join(name)).unwrap();
            let mut raw = vec![0u16; 32768];
            unsafe {
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                link.cast::<IPersistFile>()
                    .unwrap()
                    .Load(PCWSTR(path.as_ptr()), STGM_READ)
                    .unwrap();
                link.GetPath(&mut raw, std::ptr::null_mut(), 0).unwrap();
            }
            let end = raw.iter().position(|&c| c == 0).unwrap();
            assert_eq!(PathBuf::from(OsString::from_wide(&raw[..end])), file);
        }
        assert_eq!(fs::read(&file).unwrap(), b"contents");
        assert!(folder_target(&folder.join(format!("{shortcut}.lnk"))).is_none());
        let destination = folder.join("Fólder Ω");
        fs::create_dir(&destination).unwrap();
        create(std::slice::from_ref(&destination), &folder).unwrap();
        let link = folder.join(trf(Text::ShortcutTo, &[&"Fólder Ω"]) + ".lnk");
        assert_eq!(folder_target(&link), Some(destination.clone()));
        fs::remove_dir(&destination).unwrap();
        assert!(folder_target(&link).is_none());
        fs::remove_dir_all(&folder).unwrap();
    }
}
