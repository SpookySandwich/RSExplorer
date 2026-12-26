//! Semantic colors for RSExplorer's Fluent workspace.

mod cards;
mod contrast;
use gpui::{App, Rgba, Window, WindowAppearance, rgb, rgba};

pub(crate) mod capacity {
    pub const USED: u32 = 0x0070CB;
    pub const FREE: u32 = 0xE6E6E6;
    pub const EDGE: u32 = 0xBCBCBC;
    pub const LOW: u32 = 0xC42B1C;
    pub const HEIGHT: f32 = 13.;
}

/// Filename edits use the system text-selection brushes, independent of
/// the accent tint of the navigation and search controls.
pub(crate) struct EditPalette {
    pub fill: u32,
    pub edge: u32,
    pub highlight: u32,
    pub on_highlight: u32,
}

impl Theme {
    pub(crate) fn edit_palette(self) -> EditPalette {
        if self.contrast {
            return EditPalette {
                fill: self.surface,
                edge: self.text,
                highlight: self.selected,
                on_highlight: self.on_accent,
            };
        }
        use windows::Win32::Graphics::Gdi::{COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, GetSysColor};
        let color = |index| unsafe { GetSysColor(index) }.swap_bytes() >> 8;
        EditPalette {
            fill: if self.dark() { 0x212121 } else { self.surface },
            edge: self.text,
            highlight: color(COLOR_HIGHLIGHT),
            on_highlight: color(COLOR_HIGHLIGHTTEXT),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Checklist {
    pub paper: u32,
    pub edge: u32,
    pub selected: u32,
    pub outline: u32,
    pub hover: u32,
    pub ink: u32,
}

/// Opaque sRGB colors in `0xRRGGBB` form for `gpui::rgb`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Theme {
    contrast: bool,
    /// Only the active tab and navigation strip sit on the exposed DWM backdrop.
    mica_navigation: bool,
    /// Solid window chrome and the fallback behind the tab strip.
    pub(crate) window: u32,
    /// Main content and floating surfaces.
    pub(crate) surface: u32,
    /// Secondary surfaces such as the Places rail and preview pane.
    pub(crate) panel: u32,
    /// Fill for controls with an explicit background, including text fields.
    pub(crate) control: u32,
    /// Primary text and icons.
    pub(crate) text: u32,
    /// Secondary text and icons, including metadata and placeholders.
    pub(crate) muted: u32,
    /// A list's metadata values: the primary text colour at 87%, the step dimmer that
    /// Explorer gives the columns beside a file's name.
    pub(crate) secondary_text: u32,
    /// Hinted text in a Shell-style item view. In light mode the value
    /// ink is black and a property label uses the gray text brush.
    pub(crate) list_ink: u32,
    pub(crate) list_paper: u32,
    pub(crate) property_label: u32,
    /// Foreground for unavailable controls.
    pub(crate) disabled: u32,
    /// Boundary of controls and other elements that need a visible outline.
    pub(crate) border: u32,
    /// Quiet separator between adjacent regions.
    pub(crate) divider: u32,
    /// Emphasis fill, selection marker, or keyboard focus outline on neutral surfaces.
    pub(crate) accent: u32,
    /// Text, icons, and inset focus outlines on accent fills.
    pub(crate) on_accent: u32,
    /// Hover fill for neutral surfaces.
    pub(crate) hover: u32,
    /// Pressed fill for neutral controls.
    pub(crate) pressed: u32,
    /// Windows' colours for the face of a button and the words on it. In a contrast theme they
    /// draw the edges of rows and headings too.
    pub(crate) button_face: u32,
    pub(crate) button_ink: u32,
    /// Selection fill with primary text.
    pub(crate) selected: u32,
    /// Selection fill without window or pane focus, with primary text.
    pub(crate) inactive_selected: u32,
    /// Error message text and glyphs.
    pub(crate) error_text: u32,
    /// Error message surface paired with `error_text`.
    pub(crate) error_fill: u32,
    /// Foreground for destructive actions on neutral surfaces.
    pub(crate) danger: u32,
    /// Fill behind the address row and the command bar, a step above the window's own.
    pub(crate) toolbar: u32,
    /// Hover fill of a flat button resting on the toolbar.
    pub(crate) bar_hover: u32,
    /// Hover fill of a button sitting inside a text field.
    pub(crate) field_hover: u32,
    /// Text of a field's placeholder while the field is empty.
    pub(crate) placeholder: u32,
    /// Fill of the tab in front.
    pub(crate) tab_selected: u32,
    /// The one-point outline round the tab in front.
    pub(crate) tab_outline: u32,
    /// Hairline between two tabs in the background.
    pub(crate) tab_divider: u32,
    /// The blue Explorer tints one part of a command icon with.
    pub(crate) accent_tint: u32,
    /// Foreground of an unavailable command icon.
    pub(crate) command_off: u32,
    /// Caption glyphs while the window sits in the background.
    pub(crate) caption_inactive: u32,
    /// Idle scrollbar thumb in the scrollable regions of a pane.
    pub(crate) scroll_thumb: u32,
    pub(crate) menu_fill: u32,
    pub(crate) menu_rule: u32,
    pub(crate) status: u32,
    pub(crate) status_rule: u32,
    pub(crate) switch_border: u32,
    pub(crate) switch_fill: u32,
    pub(crate) switch_over_border: u32,
    pub(crate) switch_over_fill: u32,
    pub(crate) column_rule: u32,
    pub(crate) rail_edge: u32,
    pub(crate) rail_band: u32,
    /// The close caption button under the pointer.
    pub(crate) close_hover: u32,
    /// The band of a keyboard focus ring, outside the line that hugs the control.
    pub(crate) focus_band: u32,
    /// The line a keyboard focus ring hugs its control with.
    pub(crate) focus_line: u32,
}

impl Theme {
    /// Alpha of the installed multicolor assets on the command surface.
    /// Keep disabled commands distinguishable in high contrast, too.
    pub(crate) fn command_opacity(self) -> f32 {
        if self.contrast {
            0.6
        } else if self.dark() {
            0.36
        } else {
            0.4
        }
    }

    pub(crate) fn dark(self) -> bool {
        let brightness = |v: u32| (v >> 16) * 299 + ((v >> 8) & 255) * 587 + (v & 255) * 114;
        if self.contrast {
            brightness(self.surface) < 128000
        } else {
            self.surface == Self::DARK.surface
        }
    }
    pub(crate) fn always_show_scrollbars(cx: &App) -> bool {
        crate::windows_ui::always_show_scrollbars(cx)
    }

    /// Disabled text is composited over the menu's own background.
    pub(crate) fn menu_disabled(self) -> u32 {
        if self.dark() && !self.contrast() {
            0x797979
        } else {
            self.disabled
        }
    }

    /// Menu indicators, shortcut hints and submenu arrows share the same ink.
    pub(crate) fn menu_secondary(self) -> u32 {
        if self.contrast() {
            self.text
        } else if self.dark() {
            0xCFCFCF
        } else {
            self.muted
        }
    }
    pub(crate) fn access_key_colors(self) -> (u32, u32) {
        if self.contrast() {
            (self.text, self.surface)
        } else {
            (0x767676, 0xFFFFFF)
        }
    }
    pub(crate) fn group_colors(self) -> (u32, u32) {
        if self.contrast {
            return (self.button_ink, self.text);
        }
        if self.dark() {
            (self.text, self.secondary_text)
        } else {
            (0x1E3287, 0x737373)
        }
    }
    pub(crate) fn pin_colors(self, selected: bool) -> (u32, u32) {
        if self.contrast {
            return (self.text, self.text);
        }
        if self.dark() {
            if selected {
                (0xCECECE, 0xEDEDED)
            } else {
                (0x757575, 0xA4A4A4)
            }
        } else {
            (0x989898, 0x636363)
        }
    }
    pub(crate) fn card_fill(self) -> u32 {
        if self.contrast {
            self.selected
        } else if self.dark() {
            0x272727
        } else {
            0xF1F1F1
        }
    }
    pub(crate) fn card_caption(self) -> u32 {
        if self.contrast {
            return self.text;
        }
        if self.dark() { 0xCBCBCB } else { self.muted }
    }

    pub(crate) fn tree_rule(self) -> u32 {
        if self.dark() && !self.contrast() {
            0x383838
        } else {
            self.border
        }
    }

    pub(crate) fn content_divider(self) -> u32 {
        if self.contrast {
            self.text
        } else if self.dark() {
            0x2B2B2B
        } else {
            self.divider
        }
    }

    /// What a list says when there is nothing in it.
    pub(crate) fn empty_text(self) -> u32 {
        if self.contrast {
            self.disabled
        } else if self.dark() {
            self.text
        } else {
            self.property_label
        }
    }

    /// The first pixel of a scroll bar's track, beside the list.
    pub(crate) fn rail_lining(self) -> u32 {
        if self.dark() || self.contrast {
            self.rail_band
        } else {
            self.surface
        }
    }

    pub(crate) fn column_hover(self) -> u32 {
        if self.contrast {
            self.button_ink
        } else if self.dark() {
            0x434343
        } else {
            0xd9ebf9
        }
    }
    pub(crate) fn column_pressed(self) -> u32 {
        if self.contrast {
            self.button_ink
        } else if self.dark() {
            0x838383
        } else {
            0xbcdcf4
        }
    }
    pub(crate) fn checklist(self) -> Checklist {
        if self.contrast {
            return Checklist {
                paper: self.panel,
                edge: self.text,
                selected: self.selected,
                outline: self.text,
                hover: self.hover,
                ink: self.text,
            };
        }
        // Explorer's list of filters is light in dark mode as well.
        Checklist {
            paper: 0xf9f9f9,
            edge: 0x646464,
            selected: 0xc7e3fa,
            outline: 0x0078d4,
            hover: 0xe5f3ff,
            ink: 0x000000,
        }
    }
    pub(crate) fn column_ink(self) -> u32 {
        if self.dark() || self.contrast {
            self.secondary_text
        } else {
            0x4C607A
        }
    }

    pub(crate) fn for_item(mut self, selected: bool, focused: bool, active: bool) -> Self {
        self.text = self.selection_ink(selected);
        if self.contrast {
            self.list_ink = self.text;
            self.secondary_text = self.text;
            self.property_label = self.text;
        } else if !self.dark() {
            self.secondary_text = if selected && active {
                0x232323
            } else {
                self.property_label
            };
            self.property_label = self.secondary_text;
        }
        if selected {
            self.list_paper = crate::selection::colors(self, focused, active).0;
        }
        self
    }
    /// Search result match fill and the physical hairline around it.
    pub(crate) fn match_colors(self) -> (u32, u32) {
        if self.contrast {
            // On a chosen item the two colours of the choice change places.
            return if self.list_paper == self.surface {
                (self.surface, self.selected)
            } else {
                (self.selected, self.on_accent)
            };
        }
        if self.dark() {
            (0x5e5e11, 0xfffd00)
        } else {
            (0xfff59b, 0xd5af00)
        }
    }

    /// Resolve the palette from the native window appearance when rendering a view.
    pub(crate) fn for_window(window: &Window) -> Self {
        Self::for_appearance(window.appearance())
    }

    pub(crate) fn test_palette() -> Option<Self> {
        // The isolated capture worker can exercise both palettes without
        // changing the user's Windows appearance.
        static TEST_THEME: std::sync::OnceLock<Option<Theme>> = std::sync::OnceLock::new();
        *TEST_THEME.get_or_init(|| {
            if !std::env::args_os()
                .nth(1)
                .is_some_and(|arg| arg == "--no-activate")
            {
                return None;
            }
            match std::env::var("RSEXPLORER_TEST_THEME").as_deref() {
                Ok("light") => Some(Self::LIGHT),
                Ok("dark") => Some(Self::DARK),
                // The colours of Windows' Night sky and Desert.
                Ok("contrast-dark") => Some(Self::from_system(contrast::System {
                    window: 0x000000,
                    text: 0xffffff,
                    highlight: 0xd6b4fd,
                    on_highlight: 0x2b2b2b,
                    gray: 0xa6a6a6,
                    link: 0x8080ff,
                    face: 0x000000,
                    button: 0xffee32,
                })),
                Ok("contrast-light") => Some(Self::from_system(contrast::System {
                    window: 0xfffaef,
                    text: 0x3d3d3d,
                    highlight: 0x903909,
                    on_highlight: 0xfff5e3,
                    gray: 0x676767,
                    link: 0x1c5e75,
                    face: 0xfffaef,
                    button: 0x202020,
                })),
                _ => None,
            }
        })
    }

    pub(crate) fn for_appearance(appearance: WindowAppearance) -> Self {
        if let Some(theme) = Self::test_palette().or_else(Self::system_contrast) {
            return theme;
        }
        match appearance {
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::LIGHT,
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::DARK,
        }
    }

    /// The active tab and the address strip are a continuous layer. Keep opaque values
    /// for hover and focus outlines, with a shared compositing brush for the fill.
    pub(crate) fn navigation(window: &Window, cx: &App) -> Self {
        let mut theme = Self::for_window(window);
        if !theme.contrast && theme.surface == Self::DARK.surface {
            theme.mica_navigation = crate::windows_ui::mica_alt_enabled(window, cx);
            if theme.mica_navigation {
                theme.toolbar = 0x202024;
                theme.tab_selected = theme.toolbar;
                theme.control = 0x2D2D31;
                theme.bar_hover = theme.control;
                theme.field_hover = 0x38383C;
            }
            theme.command_off = 0x696969;
        }
        theme
    }

    pub(crate) fn navigation_fill(self) -> Rgba {
        if self.mica_navigation {
            rgba(0x3A3A3A73)
        } else {
            rgb(self.toolbar)
        }
    }

    /// What WinUI lays over the ground of a flat control under the pointer, and while it is held.
    pub(crate) fn subtle(self, held: bool) -> Rgba {
        match (self.contrast, self.dark(), held) {
            (true, _, false) => rgb(self.hover),
            (true, _, true) => rgb(self.pressed),
            (_, true, false) => rgba(0xFFFFFF0F),
            (_, true, true) => rgba(0xFFFFFF0A),
            (_, false, false) => rgba(0x00000009),
            (_, false, true) => rgba(0x00000006),
        }
    }

    /// The same for a tab behind the one in front.
    /// The card a carried tab is.
    pub(crate) fn carried_fill(self) -> u32 {
        if self.contrast() {
            self.window
        } else if self.dark() {
            0x282828
        } else {
            0xF9F9F9
        }
    }

    pub(crate) fn carried_edge(self) -> gpui::Rgba {
        if self.contrast() {
            gpui::rgb(self.text)
        } else if self.dark() {
            gpui::rgba(0x00000019)
        } else {
            gpui::rgba(0x0000000F)
        }
    }

    pub(crate) fn tab_over(self, held: bool) -> Rgba {
        match (self.contrast, self.dark(), held) {
            (true, ..) => self.subtle(held),
            (_, true, false) => rgba(0xFFFFFF0F),
            (_, true, true) => rgba(0x3A3A3A73),
            (_, false, false) => rgba(0x0000000A),
            (_, false, true) => rgba(0xFFFFFFB3),
        }
    }

    /// Words and glyphs a step below the text, as those of a flat control are while it is held.
    pub(crate) fn second_ink(self) -> Rgba {
        match (self.contrast, self.dark()) {
            (true, _) => rgb(self.text),
            (_, true) => rgba(0xFFFFFFC5),
            (_, false) => rgba(0x0000009E),
        }
    }

    /// And a step below that.
    pub(crate) fn third_ink(self) -> Rgba {
        match (self.contrast, self.dark()) {
            (true, _) => rgb(self.text),
            (_, true) => rgba(0xFFFFFF87),
            (_, false) => rgba(0x00000072),
        }
    }

    /// The search field under the pointer.
    pub(crate) fn navigation_field_over(self) -> Rgba {
        match (self.contrast, self.dark(), self.mica_navigation) {
            (true, ..) => self.navigation_field(),
            (_, _, true) => rgba(0xFFFFFF15),
            (_, true, _) => rgb(0x3D3D3D),
            (_, false, _) => rgba(0xF9F9F980),
        }
    }

    pub(crate) fn address_selection(self) -> (u32, u32) {
        if self.dark() && !self.contrast() {
            let accent = ACCENT
                .get()
                .map_or(0x606060, |c| u32::from_be_bytes([0, c[12], c[13], c[14]]));
            (accent, self.text)
        } else {
            (self.field_accent(), self.on_accent)
        }
    }

    pub(crate) fn address_edit_fill(self) -> Rgba {
        if self.dark() && !self.contrast() {
            rgba(0x202020D9)
        } else {
            rgb(self.window)
        }
    }

    pub(crate) fn filter_menu_fill(self) -> u32 {
        if self.dark() && !self.contrast() {
            0x3A3A3A
        } else {
            self.menu_fill
        }
    }

    pub(crate) fn address_menu_fill(self) -> u32 {
        if self.dark() && !self.contrast() {
            0x2E2E2E
        } else {
            self.menu_fill
        }
    }

    pub(crate) fn suggestion_fill(self) -> u32 {
        if self.contrast() {
            self.selected
        } else if self.dark() {
            0x3A3A3A
        } else {
            self.bar_hover
        }
    }

    pub(crate) fn navigation_field(self) -> Rgba {
        if self.mica_navigation {
            rgba(0xFFFFFF0E)
        } else {
            rgb(self.control)
        }
    }

    const LIGHT: Self = Self {
        contrast: false,
        mica_navigation: false,
        window: 0xF3F3F3,
        surface: 0xFFFFFF,
        panel: 0xFFFFFF,
        control: 0xFFFFFF,
        text: 0x1A1A1A,
        muted: 0x606060,
        secondary_text: 0x404040,
        list_ink: 0x000000,
        property_label: 0x6D6D6D,
        list_paper: 0xFFFFFF,
        disabled: 0x999999,
        border: 0xDDDDDD,
        divider: 0xE5E5E5,
        accent: 0x245EA7,
        on_accent: 0xFFFFFF,
        hover: 0xF0F0F0,
        pressed: 0xE9E9E9,
        button_face: 0xFFFFFF,
        button_ink: 0x1A1A1A,
        selected: 0xCCE8FF,
        inactive_selected: 0xE6E6E6,
        error_text: 0x8D341E,
        error_fill: 0xFBECE6,
        danger: 0xA52E43,
        toolbar: 0xF9F9F9,
        bar_hover: 0xECECEC,
        field_hover: 0xF3F3F3,
        placeholder: 0x606060,
        tab_selected: 0xF9F9F9,
        tab_outline: 0xDFDFDF,
        tab_divider: 0xD5D5D5,
        accent_tint: 0x005A9E,
        command_off: 0x8A8A8A,
        caption_inactive: 0x647083,
        scroll_thumb: 0x858585,
        menu_fill: 0xF9F9F9,
        menu_rule: 0xE5E5E5,
        status: 0xFAFAFA,
        status_rule: 0xA4A4A4,
        switch_border: 0x0078D4,
        switch_fill: 0xE1EFF7,
        switch_over_border: 0x000000,
        switch_over_fill: 0xC7E4F2,
        column_rule: 0xE5E5E5,
        rail_edge: 0xF5F5F5,
        rail_band: 0xF0F0F0,
        close_hover: 0xC42B1C,
        focus_band: 0x000000,
        focus_line: 0xFFFFFF,
    };

    const DARK: Self = Self {
        contrast: false,
        mica_navigation: false,
        window: 0x202020,
        surface: 0x191919,
        panel: 0x191919,
        control: 0x383838,
        text: 0xFFFFFF,
        muted: 0xB4B4B4,
        secondary_text: 0xDEDEDE,
        list_ink: 0xFFFFFF,
        property_label: 0xDEDEDE,
        list_paper: 0x191919,
        disabled: 0x6E6E6E,
        border: 0x3A3A3A,
        divider: 0x2C2C2C,
        accent: 0xE8E8E8,
        on_accent: 0x1C1C1C,
        hover: 0x2C2C2C,
        pressed: 0x333333,
        button_face: 0x383838,
        button_ink: 0xFFFFFF,
        selected: 0x2C2C2C,
        inactive_selected: 0x333333,
        error_text: 0xFFC0AC,
        error_fill: 0x492D29,
        danger: 0xFF9BA9,
        toolbar: 0x2C2C2C,
        bar_hover: 0x383838,
        field_hover: 0x424242,
        placeholder: 0xD2D2D2,
        tab_selected: 0x2C2C2C,
        tab_outline: 0x1D1D1D,
        tab_divider: 0x333333,
        accent_tint: 0x4CC2FF,
        command_off: 0x616060,
        caption_inactive: 0x797979,
        scroll_thumb: 0x959595,
        menu_fill: 0x2B2B2B,
        menu_rule: 0x3D3D3D,
        status: 0x1C1C1C,
        status_rule: 0xF7F7F7,
        switch_border: 0x636363,
        switch_fill: 0x4D4D4D,
        switch_over_border: 0xC3C3C3,
        switch_over_fill: 0x666666,
        column_rule: 0x636363,
        rail_edge: 0x131313,
        rail_band: 0x171717,
        close_hover: 0xC42B1C,
        focus_band: 0xFFFFFF,
        focus_line: 0x0D0D0D,
    };
}

thread_local! {
    static ACCENT:std::cell::Cell<Option<[u8;32]>>=const{std::cell::Cell::new(None)};
}

impl Theme {
    pub(crate) fn refresh_accent() {
        use windows::{Win32::System::Registry::*, core::w};
        ACCENT.set({
            let mut bytes = [0u8; 32];
            let mut len = bytes.len() as u32;
            let result = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent"),
                    w!("AccentPalette"),
                    RRF_RT_REG_BINARY,
                    None,
                    Some(bytes.as_mut_ptr().cast()),
                    Some(&mut len),
                )
            };
            (result.is_ok() && len == 32).then_some(bytes)
        });
    }

    /// WinUI uses the second light accent on dark surfaces and the first dark
    /// accent on light surfaces.
    pub(crate) fn field_accent(self) -> u32 {
        self.accent_shade(1, 4)
    }
}
