//! A flyout's look, owned in one place: the fill every menu sits in, the rule between its
//! sections, and the fills one of its rows takes under the pointer and while it is held.
//!
//! A menu is drawn on a surface that is already lighter than the window behind it, so its rows
//! cannot take the greys a list row takes over `#191919`: those land on the menu's own fill and
//! a row under the pointer reads as nothing at all.

use gpui::{Div, InteractiveElement, Stateful, StatefulInteractiveElement, Styled, rgb};

/// The flyout's edge: black at a fifth, drawn over whatever is behind the flyout.
pub(crate) fn edge(theme: crate::fluent::Theme) -> gpui::Rgba {
    if theme.contrast() {
        rgb(theme.border)
    } else {
        gpui::rgba(0x00000033)
    }
}
pub(crate) fn context_edge(theme: crate::fluent::Theme) -> gpui::Rgba {
    if theme.dark() {
        rgb(theme.border)
    } else {
        edge(theme)
    }
}
pub(crate) fn row_states_for(row: Stateful<Div>, theme: crate::fluent::Theme) -> Stateful<Div> {
    row.hover(move |style| style.bg(rgb(theme.bar_hover)))
        .active(move |style| style.bg(rgb(theme.pressed)))
}

/// Preserve the Windows menu show delay when switching between cascades.
pub(crate) fn submenu_delay() -> std::time::Duration {
    use std::{sync::OnceLock, time::Duration};
    use windows::Win32::UI::WindowsAndMessaging::{SPI_GETMENUSHOWDELAY, SystemParametersInfoW};
    static DELAY: OnceLock<Duration> = OnceLock::new();
    *DELAY.get_or_init(|| {
        let mut millis = 400u32;
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETMENUSHOWDELAY,
                0,
                Some((&mut millis as *mut u32).cast()),
                Default::default(),
            );
        }
        Duration::from_millis(u64::from(millis.min(2000)))
    })
}
