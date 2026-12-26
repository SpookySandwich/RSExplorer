//! Window icons belong to an HWND until Windows is given a replacement.
//! Each monitor gets native-sized resources from RSExplorer's multi-size ICO.

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        WindowsAndMessaging::{
            CreateIconFromResourceEx, DestroyIcon, HICON, ICON_BIG, ICON_SMALL, SM_CXICON,
            SM_CXSMICON, SendMessageW, WM_SETICON,
        },
    },
};

/// Static PNG frames shared by the taskbar, welcome screen and Settings.
const ICON: &[u8] = include_bytes!("../assets/rsexplorer.ico");

/// Reuse the same multi-resolution artwork as the taskbar at the current DPI.
pub(crate) fn artwork(points: f32, scale: f32) -> Option<gpui::Img> {
    use gpui::Styled;
    let entry = closest_entry((points * scale).round() as i32)?;
    let bytes = &ICON[entry.offset..entry.offset + entry.length as usize];
    let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes.to_vec());
    Some(gpui::img(std::sync::Arc::new(image)).size(gpui::px(points)))
}

struct OwnedIcon(HICON);

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        // CreateIconFromResourceEx without LR_SHARED gives us an owned icon.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

/// WM_SETICON keeps the supplied handles. Hold only the current pair for each
/// window, replacing the previous pair after both new icons are installed.
pub(crate) struct WindowIcons {
    dpi: u32,
    _big: OwnedIcon,
    _small: OwnedIcon,
}

impl WindowIcons {
    pub(crate) fn refresh(hwnd: HWND, previous: Option<&Self>) -> Option<Self> {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi == 0 || previous.is_some_and(|pair| pair.dpi == dpi) {
            return None;
        }
        let big = icon_for(unsafe { GetSystemMetricsForDpi(SM_CXICON, dpi) })?;
        let small = icon_for(unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) })?;
        for (kind, icon) in [(ICON_BIG, &big), (ICON_SMALL, &small)] {
            let HICON(handle) = icon.0;
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(kind as usize)),
                    Some(LPARAM(handle as isize)),
                );
            }
        }
        Some(Self {
            dpi,
            _big: big,
            _small: small,
        })
    }
}

fn icon_for(size: i32) -> Option<OwnedIcon> {
    if size <= 0 {
        return None;
    }
    let entry = closest_entry(size)?;
    let data = &ICON[entry.offset..entry.offset + entry.length as usize];
    unsafe { CreateIconFromResourceEx(data, true, 0x0003_0000, size, size, Default::default()) }
        .ok()
        .map(OwnedIcon)
}

struct Entry {
    offset: usize,
    length: u32,
    size: i32,
}

/// The ICO directory entry whose picture is closest to the wanted size; a 256-pixel entry is
/// written as 0 in the directory.
fn closest_entry(wanted: i32) -> Option<Entry> {
    if ICON.len() < 6 || read16(2) != 1 {
        return None;
    }
    let count = read16(4) as usize;
    let mut best: Option<Entry> = None;
    for index in 0..count {
        let at = 6 + index * 16;
        if at + 16 > ICON.len() {
            return None;
        }
        let side = match ICON[at] {
            0 => 256,
            other => other as i32,
        };
        let length = read32(at + 8);
        let offset = read32(at + 12) as usize;
        if offset + length as usize > ICON.len() {
            return None;
        }
        let candidate = Entry {
            offset,
            length,
            size: side,
        };
        best = match best {
            Some(current)
                if ((current.size - wanted).abs(), current.size < wanted)
                    <= ((side - wanted).abs(), side < wanted) =>
            {
                Some(current)
            }
            _ => Some(candidate),
        };
    }
    best
}

fn read16(at: usize) -> u16 {
    u16::from_le_bytes([ICON[at], ICON[at + 1]])
}

fn read32(at: usize) -> u32 {
    u32::from_le_bytes([ICON[at], ICON[at + 1], ICON[at + 2], ICON[at + 3]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_icon_variants_decode_at_desktop_scale_factors() {
        for size in [16, 20, 24, 28, 32, 40, 48, 56, 64, 80, 96, 128, 256] {
            assert!(icon_for(size).is_some(), "no icon for {size}px");
        }
        assert!(icon_for(0).is_none());
        assert_eq!(closest_entry(16).unwrap().size, 16);
        assert_eq!(closest_entry(256).unwrap().size, 256);
    }
}
