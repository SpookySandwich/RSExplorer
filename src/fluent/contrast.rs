//! Contrast themes can contain any pair of foreground/background colors.
//! Sample the user's brushes on settings changes, never during a row paint.
use super::Theme;
use std::cell::Cell;
use windows::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT,
    COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor,
};

thread_local! {
    static CURRENT: Cell<Option<Theme>> = const {Cell::new(None)};
}

fn tint(paper: u32, ink: u32, percent: u32) -> u32 {
    let blend = |shift: u32| {
        (((paper >> shift) & 255) * (100 - percent) + ((ink >> shift) & 255) * percent) / 100
    };
    blend(16) << 16 | blend(8) << 8 | blend(0)
}

/// The colours a contrast theme gives Windows, and all there are in it.
#[derive(Clone, Copy)]
pub(super) struct System {
    pub window: u32,
    pub text: u32,
    pub highlight: u32,
    pub on_highlight: u32,
    pub gray: u32,
    pub link: u32,
    pub face: u32,
    pub button: u32,
}

impl Theme {
    pub(crate) fn update_contrast(active: bool) -> bool {
        let theme = active.then(|| {
            let color = |index| unsafe { GetSysColor(index) }.swap_bytes() >> 8;
            Self::from_system(System {
                window: color(COLOR_WINDOW),
                text: color(COLOR_WINDOWTEXT),
                highlight: color(COLOR_HIGHLIGHT),
                on_highlight: color(COLOR_HIGHLIGHTTEXT),
                gray: color(COLOR_GRAYTEXT),
                link: color(COLOR_HOTLIGHT),
                face: color(COLOR_BTNFACE),
                button: color(COLOR_BTNTEXT),
            })
        });
        CURRENT.replace(theme) != theme
    }
    pub(super) fn system_contrast() -> Option<Self> {
        CURRENT.get()
    }

    pub(super) fn from_system(system: System) -> Self {
        let System {
            window: paper,
            text: ink,
            highlight: selection,
            on_highlight: on_selection,
            gray: disabled,
            link,
            face,
            button,
        } = system;
        let hover = tint(paper, ink, 14);
        let pressed = tint(paper, ink, 22);
        let rule = tint(paper, ink, 57);
        Self {
            contrast: true,
            mica_navigation: false,
            window: paper,
            surface: paper,
            panel: paper,
            control: paper,
            text: ink,
            list_paper: paper,
            list_ink: ink,
            property_label: ink,
            muted: ink,
            secondary_text: ink,
            placeholder: ink,
            disabled,
            command_off: disabled,
            caption_inactive: disabled,
            accent: selection,
            on_accent: on_selection,
            accent_tint: link,
            selected: selection,
            inactive_selected: hover,
            hover,
            pressed,
            button_face: face,
            button_ink: button,
            toolbar: paper,
            bar_hover: hover,
            field_hover: hover,
            tab_selected: paper,
            tab_outline: ink,
            tab_divider: rule,
            close_hover: selection,
            border: ink,
            divider: rule,
            menu_fill: paper,
            menu_rule: rule,
            status: paper,
            status_rule: rule,
            scroll_thumb: ink,
            rail_edge: rule,
            rail_band: paper,
            switch_border: ink,
            switch_fill: hover,
            switch_over_border: ink,
            switch_over_fill: hover,
            column_rule: button,
            focus_band: ink,
            focus_line: paper,
            error_text: ink,
            error_fill: paper,
            danger: ink,
        }
    }
    pub(crate) fn contrast(self) -> bool {
        self.contrast
    }

    pub(crate) fn selection_ink(self, chosen: bool) -> u32 {
        if self.contrast && chosen {
            self.on_accent
        } else {
            self.list_ink
        }
    }
}
