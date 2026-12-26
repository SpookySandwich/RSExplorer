//! Cache installed UxTheme parts at monitor DPI. Indicators have a transparent
//! surround. The scroll bar provides its own opaque track and end caps.
use crate::{
    fluent::Theme,
    icons::{Icon, icon},
};
use gpui::{App, Global, IntoElement, RenderImage, RenderOnce, Styled, Window, img, px, rgb};
use image::{Frame, RgbaImage};
use std::{collections::VecDeque, sync::Arc};
use windows::{
    Win32::{
        Foundation::{RECT, SIZE},
        Graphics::Gdi::*,
        UI::{Controls::*, HiDpi::OpenThemeDataForDpi},
    },
    core::{PCWSTR, w},
};

#[path = "theme_glyph/item.rs"]
pub(crate) mod item;
#[path = "theme_glyph/scroll.rs"]
pub(crate) mod scroll;

#[derive(Clone, Copy, Debug, PartialEq, Eq, IntoElement)]
pub(crate) enum Glyph {
    Tree { expanded: bool, hot: bool },
    Group { expanded: bool, hot: bool },
    Sort { descending: bool },
    Dropdown { filtered: bool, hot: bool },
    Check { checked: bool, state: Interaction },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Interaction {
    Rest,
    Hot,
    Pressed,
}

impl Glyph {
    fn resource(self, dark: bool) -> (PCWSTR, i32, i32) {
        match self {
            Self::Tree { expanded, hot } => (
                if dark {
                    w!("DarkMode_Explorer::TreeView")
                } else {
                    w!("Explorer::TreeView")
                },
                if hot { TVP_HOTGLYPH } else { TVP_GLYPH }.0,
                if expanded { GLPS_OPENED } else { GLPS_CLOSED }.0,
            ),
            Self::Group { expanded, hot } => (
                if dark {
                    w!("DarkMode_ItemsView::ListView")
                } else {
                    w!("ItemsView::ListView")
                },
                if expanded {
                    LVP_COLLAPSEBUTTON
                } else {
                    LVP_EXPANDBUTTON
                }
                .0,
                if hot { LVEB_HOVER } else { LVEB_NORMAL }.0,
            ),
            Self::Sort { descending } => (
                if dark {
                    w!("DarkMode_ItemsView::Header")
                } else {
                    w!("ItemsView::Header")
                },
                HP_HEADERSORTARROW.0,
                if descending {
                    HSAS_SORTEDDOWN
                } else {
                    HSAS_SORTEDUP
                }
                .0,
            ),
            // The dark header style supplies no checkmark artwork.
            Self::Dropdown {
                filtered: true,
                hot,
            } => (
                w!("Explorer::Header"),
                HP_HEADERDROPDOWNFILTER.0,
                if hot { HDDFS_HOT } else { HDDFS_NORMAL }.0,
            ),
            Self::Dropdown {
                filtered: false,
                hot,
            } => (
                if dark {
                    w!("DarkMode_ItemsView::Header")
                } else {
                    w!("ItemsView::Header")
                },
                HP_HEADERDROPDOWN.0,
                if hot { HDDS_HOT } else { HDDS_SOFTHOT }.0,
            ),
            Self::Check { checked, state } => (
                // The class of Explorer's file list. Windows has no dark drawing for it, so the
                // boxes are white in dark mode too.
                w!("ItemsView::Button"),
                BP_CHECKBOX.0,
                match (checked, state) {
                    (false, Interaction::Rest) => CBS_UNCHECKEDNORMAL,
                    (false, Interaction::Hot) => CBS_UNCHECKEDHOT,
                    (false, Interaction::Pressed) => CBS_UNCHECKEDPRESSED,
                    (true, Interaction::Rest) => CBS_CHECKEDNORMAL,
                    (true, Interaction::Hot) => CBS_CHECKEDHOT,
                    (true, Interaction::Pressed) => CBS_CHECKEDPRESSED,
                }
                .0,
            ),
        }
    }
    fn fallback(self, theme: Theme) -> gpui::AnyElement {
        let (symbol, em, ink) = match self {
            Self::Check { checked, .. } => {
                use gpui::ParentElement;
                let fill = if theme.contrast() {
                    theme.selected
                } else {
                    theme.accent_tint
                };
                let border = if checked { fill } else { theme.muted };
                let face = if checked { fill } else { theme.surface };
                return gpui::div()
                    .size(px(13.))
                    .rounded(px(2.))
                    .border_1()
                    .border_color(rgb(border))
                    .bg(rgb(face))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(checked.then(|| icon(Icon::Check, 11., rgb(theme.on_accent))))
                    .into_any_element();
            }
            Self::Dropdown { filtered, .. } => (
                if filtered {
                    Icon::Check
                } else {
                    Icon::SectionOpen
                },
                10.,
                if theme.contrast() {
                    theme.button_ink
                } else {
                    theme.secondary_text
                },
            ),
            Self::Sort { descending } => (
                if descending {
                    Icon::SectionOpen
                } else {
                    Icon::SectionUp
                },
                8.,
                if theme.contrast() {
                    theme.on_accent
                } else {
                    theme.muted
                },
            ),
            Self::Tree { expanded, .. } => (
                if expanded {
                    Icon::SectionOpen
                } else {
                    Icon::SectionClosed
                },
                15.,
                theme.text,
            ),
            Self::Group { expanded, .. } => (
                if expanded {
                    Icon::SectionOpen
                } else {
                    Icon::SectionClosed
                },
                9.,
                theme.group_colors().1,
            ),
        };
        icon(symbol, em, rgb(ink)).into_any_element()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Glyph(Glyph),
    Scroll(scroll::Part),
    Item(item::Part, u16),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    part: Part,
    dpi: u32,
    dark: bool,
}
type Image = Arc<RenderImage>;
#[derive(Default)]
struct Cache(VecDeque<(Key, Option<Image>)>);
impl Global for Cache {}

impl Part {
    fn image(self, scale: f32, theme: Theme, cx: &mut App) -> Option<Image> {
        if theme.contrast() {
            return None;
        }
        let key = Key {
            part: self,
            dpi: (96. * scale).round() as u32,
            dark: theme.dark(),
        };
        let cache = &mut crate::window_cache::get::<Cache>(cx).0;
        if let Some((_, image)) = cache.iter().find(|(id, _)| *id == key) {
            image.clone()
        } else {
            let bitmap = raster(key).map(|buf| Arc::new(RenderImage::new([Frame::new(buf)])));
            cache.push_back((key, bitmap.clone()));
            if cache.len() > 96
                && let Some((_, Some(old))) = cache.pop_front()
            {
                cx.defer(|cx| cx.drop_image(old, None));
            }
            bitmap
        }
    }
}

impl RenderOnce for Glyph {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scale = window.scale_factor();
        let theme = Theme::for_window(window);
        let Some(image) = Part::Glyph(self).image(scale, theme, cx) else {
            return self.fallback(theme);
        };
        let size = image.size(0);
        img(image)
            .flex_none()
            .w(px(size.width.0 as f32 / scale))
            .h(px(size.height.0 as f32 / scale))
            .into_any_element()
    }
}

struct Surface {
    theme: HTHEME,
    dc: HDC,
    bitmap: HBITMAP,
}
impl Drop for Surface {
    fn drop(&mut self) {
        // Deleting the memory DC releases the selected DIB before it is freed.
        unsafe {
            if !self.dc.is_invalid() {
                let _ = DeleteDC(self.dc);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            let _ = CloseThemeData(self.theme);
        }
    }
}

fn raster(key: Key) -> Option<RgbaImage> {
    let (class, part, state) = match key.part {
        Part::Glyph(glyph) => glyph.resource(key.dark),
        Part::Scroll(part) => part.resource(key.dark),
        Part::Item(part, _) => part.resource(key.dark),
    };
    // SAFETY: the DC, DIB and theme belong to this call. The DIB is top-down
    // with a four-byte stride per pixel. GDI completes all writes before copy.
    unsafe {
        let theme = OpenThemeDataForDpi(None, class, key.dpi);
        if theme.is_invalid() {
            return None;
        }
        let dc = CreateCompatibleDC(None);
        let mut surface = Surface {
            theme,
            dc,
            bitmap: HBITMAP::default(),
        };
        if dc.is_invalid() {
            return None;
        }
        let SIZE { cx: w, cy: h } = match key.part {
            Part::Glyph(Glyph::Dropdown { .. }) => SIZE {
                cx: ((16 * key.dpi + 48) / 96) as i32,
                cy: ((26 * key.dpi + 48) / 96) as i32,
            },
            Part::Glyph(_) => GetThemePartSize(theme, Some(dc), part, state, None, TS_TRUE).ok()?,
            Part::Scroll(part) => part.size(key.dpi),
            Part::Item(_, height) => item::Part::size(height),
        };
        // Tall selections use a narrow strip. Keep the existing area
        // limit on every DIB, including those for unusually large icons.
        let height_limit = if matches!(key.part, Part::Item(..)) {
            1024
        } else {
            192
        };
        if !(1..=192).contains(&w) || !(1..=height_limit).contains(&h) || w * h > 192 * 192 {
            return None;
        }
        let rect = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        surface.bitmap =
            CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() || SelectObject(dc, surface.bitmap.into()).is_invalid() {
            return None;
        }
        let bytes = (w * h * 4) as usize;
        let pixels = bits.cast::<u8>();
        pixels.write_bytes(0, bytes);
        DrawThemeBackground(theme, dc, part, state, &rect, None).ok()?;
        GdiFlush().ok().ok()?;
        let mut data = std::slice::from_raw_parts(pixels, bytes).to_vec();
        let mut visible = false;
        for pixel in data.as_chunks_mut::<4>().0 {
            let alpha = u32::from(pixel[3]);
            if alpha == 0 {
                continue;
            }
            visible = true;
            for c in &mut pixel[..3] {
                *c = ((u32::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
        if !visible {
            return None;
        }
        RgbaImage::from_raw(w as u32, h as u32, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_background_is_baked_into_a_themed_indicator() {
        for dark in [false, true] {
            for dpi in [96, 120, 144, 192, 240, 288] {
                for glyph in [
                    Glyph::Tree {
                        expanded: true,
                        hot: false,
                    },
                    Glyph::Tree {
                        expanded: false,
                        hot: true,
                    },
                    Glyph::Check {
                        checked: true,
                        state: Interaction::Hot,
                    },
                    Glyph::Check {
                        checked: false,
                        state: Interaction::Rest,
                    },
                    Glyph::Dropdown {
                        filtered: true,
                        hot: false,
                    },
                    Glyph::Dropdown {
                        filtered: false,
                        hot: true,
                    },
                    Glyph::Sort { descending: false },
                    Glyph::Group {
                        expanded: false,
                        hot: false,
                    },
                ] {
                    // High contrast and stripped Windows installations can lack these classes.
                    let Some(ink) = raster(Key {
                        part: Part::Glyph(glyph),
                        dpi,
                        dark,
                    }) else {
                        continue;
                    };
                    assert!(ink.pixels().any(|p| p[3] > 0));
                    assert!(ink.pixels().any(|p| p[3] == 0));
                }
            }
        }
    }
}
