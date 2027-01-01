//! The brushes of the cards on a settings page and of the switches and links on them, in every
//! state. They are WinUI's (Common_themeresources_any.xaml) as the Windows Community Toolkit's
//! SettingsCard and WinUI's ToggleSwitch and HyperlinkButton use them.

use super::{ACCENT, Theme};
use crate::motion::Look;
use gpui::{Rgba, rgb, rgba};

/// Nothing at all, for an edge or a fill a state leaves out.
const CLEAR: u32 = 0x00000000;

pub(crate) struct Card {
    pub fill: u32,
    pub edge: u32,
    /// The one side of the edge that catches the light while the pointer is on the card: the upper
    /// on a dark page, the lower on a light one.
    pub lit: u32,
    pub ink: Rgba,
    pub detail: Rgba,
}

pub(crate) struct Button {
    pub fill: Rgba,
    pub edge: Rgba,
    pub ink: Rgba,
}

pub(crate) struct Switch {
    pub track: Rgba,
    pub edge: Rgba,
    pub knob: Rgba,
}

/// What `layer`, written as WinUI writes it (`0xAARRGGBB`), comes to on a page of one colour. A
/// card's edge lies on the page and not on the card, so that a card has to know both.
fn over(page: u32, layer: u32) -> u32 {
    let alpha = layer >> 24;
    let channel = |shift: u32| {
        let (below, above) = ((page >> shift) & 255, (layer >> shift) & 255);
        ((below * (255 - alpha) + above * alpha + 127) / 255) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// The same notation as a colour that is laid over whatever is there.
fn ink(argb: u32) -> Rgba {
    rgba(argb.rotate_left(8))
}

impl Theme {
    pub(crate) fn card(self, look: Look, enabled: bool) -> Card {
        if self.contrast {
            // Windows gives a card the colours of a button in a contrast theme.
            let (fill, edge, words, detail) = match (enabled, look) {
                (false, _) => (self.window, self.window, self.disabled, self.disabled),
                (_, Look::Rest) => (
                    self.button_face,
                    self.button_ink,
                    self.button_ink,
                    self.text,
                ),
                (_, Look::Over) => (self.on_accent, self.accent, self.accent, self.accent),
                (_, Look::Held) => (self.on_accent, self.on_accent, self.accent, self.accent),
            };
            return Card {
                fill,
                edge,
                lit: edge,
                ink: rgb(words),
                detail: rgb(detail),
            };
        }
        // CardBackgroundFillColorDefault on CardStrokeColorDefault, then ControlFillColorSecondary,
        // Tertiary and Disabled on ControlStrokeColorDefault, with Secondary for the lit side.
        let (fill, edge, lit) = match (self.dark(), enabled, look) {
            (true, false, _) => (0x0BFFFFFF, 0x12FFFFFF, 0x12FFFFFF),
            (true, _, Look::Rest) => (0x0DFFFFFF, 0x19000000, 0x19000000),
            (true, _, Look::Over) => (0x15FFFFFF, 0x12FFFFFF, 0x18FFFFFF),
            (true, _, Look::Held) => (0x08FFFFFF, 0x12FFFFFF, 0x12FFFFFF),
            (false, false, _) => (0x4DF9F9F9, 0x0F000000, 0x0F000000),
            (false, _, Look::Rest) => (0xB3FFFFFF, 0x0F000000, 0x0F000000),
            (false, _, Look::Over) => (0x80F9F9F9, 0x0F000000, 0x29000000),
            (false, _, Look::Held) => (0x4DF9F9F9, 0x0F000000, 0x0F000000),
        };
        let (words, detail) = match (enabled, look) {
            (false, _) => (self.disabled_ink(), self.disabled_ink()),
            (_, Look::Held) => (self.second_ink(), self.second_ink()),
            _ => (rgb(self.text), self.second_ink()),
        };
        Card {
            fill: over(self.window, fill),
            edge: over(self.window, edge),
            lit: over(self.window, lit),
            ink: words,
            detail,
        }
    }

    /// A button that lies on a card.
    pub(crate) fn button(self, look: Look, enabled: bool) -> Button {
        let card = self.card(look, enabled);
        if self.contrast {
            return Button {
                fill: rgb(card.fill),
                edge: rgb(card.edge),
                ink: card.ink,
            };
        }
        // ControlFillColorDefault, Secondary, Tertiary and Disabled. The edge is
        // ControlStrokeColorDefault, or Secondary on a light page, where the card is as white.
        let (fill, edge) = match (self.dark(), enabled, look) {
            (true, false, _) => (0x0BFFFFFF, 0x12FFFFFF),
            (true, _, Look::Rest) => (0x0FFFFFFF, 0x18FFFFFF),
            (true, _, Look::Over) => (0x15FFFFFF, 0x18FFFFFF),
            (true, _, Look::Held) => (0x08FFFFFF, 0x12FFFFFF),
            (false, false, _) => (0x4DF9F9F9, 0x0F000000),
            (false, _, Look::Rest) => (0xB3FFFFFF, 0x29000000),
            (false, _, Look::Over) => (0x80F9F9F9, 0x29000000),
            (false, _, Look::Held) => (0x4DF9F9F9, 0x0F000000),
        };
        Button {
            fill: ink(fill),
            edge: ink(edge),
            ink: card.ink,
        }
    }

    /// TextFillColorDisabled.
    fn disabled_ink(self) -> Rgba {
        match (self.contrast, self.dark()) {
            (true, _) => rgb(self.disabled),
            (_, true) => ink(0x5DFFFFFF),
            (_, false) => ink(0x5C000000),
        }
    }

    pub(crate) fn switch(self, on: bool, look: Look, enabled: bool) -> Switch {
        if self.contrast {
            let at_rest = look == Look::Rest;
            let (track, edge, knob) = match (enabled, on) {
                (false, _) => (self.window, self.disabled, self.disabled),
                (_, true) if at_rest => (self.accent, self.accent, self.on_accent),
                (_, true) => (self.button_face, self.button_ink, self.button_ink),
                (_, false) if at_rest => (self.button_face, self.button_ink, self.button_ink),
                (_, false) => (self.on_accent, self.accent, self.accent),
            };
            return Switch {
                track: rgb(track),
                edge: rgb(edge),
                knob: rgb(knob),
            };
        }
        let dark = self.dark();
        let pick = |on_dark: u32, on_light: u32| ink(if dark { on_dark } else { on_light });
        match (enabled, on) {
            (true, true) => Switch {
                // AccentFillColorDefault, Secondary and Tertiary.
                track: Rgba {
                    a: match look {
                        Look::Rest => 1.,
                        Look::Over => 0.9,
                        Look::Held => 0.8,
                    },
                    ..rgb(self.field_accent())
                },
                edge: ink(CLEAR),
                knob: pick(0xFF000000, 0xFFFFFFFF),
            },
            (true, false) => Switch {
                // ControlAltFillColorSecondary, Tertiary and Quarternary.
                track: match look {
                    Look::Rest => pick(0x19000000, 0x06000000),
                    Look::Over => pick(0x0BFFFFFF, 0x0F000000),
                    Look::Held => pick(0x12FFFFFF, 0x18000000),
                },
                edge: pick(0x8BFFFFFF, 0x72000000),
                knob: self.second_ink(),
            },
            (false, true) => Switch {
                track: pick(0x28FFFFFF, 0x37000000),
                edge: ink(CLEAR),
                knob: pick(0x87FFFFFF, 0xFFFFFFFF),
            },
            (false, false) => Switch {
                track: ink(CLEAR),
                edge: pick(0x28FFFFFF, 0x37000000),
                knob: self.disabled_ink(),
            },
        }
    }

    /// AccentTextFillColorPrimary, Secondary and Tertiary.
    pub(crate) fn link(self, look: Look) -> Rgba {
        rgb(match (self.contrast, look) {
            (true, Look::Rest) => self.accent_tint,
            (true, _) => self.text,
            (_, Look::Rest) => self.accent_shade(0, 5),
            (_, Look::Over) => self.accent_shade(0, 6),
            (_, Look::Held) => self.accent_shade(1, 4),
        })
    }

    /// One of the seven shades Windows makes of the accent colour, from the third lighter one to
    /// the third darker: the first number on a dark page, the second on a light one.
    pub(super) fn accent_shade(self, dark: usize, light: usize) -> u32 {
        let shades = ACCENT.get().filter(|_| !self.contrast);
        shades.map_or(self.accent_tint, |shades| {
            let at = 4 * if self.dark() { dark } else { light };
            u32::from_be_bytes([0, shades[at], shades[at + 1], shades[at + 2]])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brushes_come_to_what_windows_shows() {
        // Of the Settings app: a card on a light page, then on a dark one, each with its edge.
        let rest = |theme: Theme| {
            let card = theme.card(Look::Rest, true);
            (card.fill, card.edge)
        };
        assert_eq!(rest(Theme::LIGHT), (0xFBFBFB, 0xE5E5E5));
        assert_eq!(rest(Theme::DARK), (0x2B2B2B, 0x1D1D1D));
        assert_eq!(over(0x123456, 0x00FFFFFF), 0x123456);
        assert_eq!(over(0x123456, 0xFFABCDEF), 0xABCDEF);
        assert_eq!(ink(0x5C000000), rgba(0x0000005C));
    }

    #[test]
    fn every_state_of_a_card_can_be_told_from_rest() {
        for theme in [Theme::LIGHT, Theme::DARK] {
            let rest = theme.card(Look::Rest, true);
            for (look, enabled) in [(Look::Over, true), (Look::Held, true), (Look::Rest, false)] {
                let card = theme.card(look, enabled);
                assert_ne!(card.fill, rest.fill, "{look:?} {enabled}");
                assert_ne!(card.fill, theme.window);
            }
            // Only the pointer lights the edge.
            assert_eq!(rest.edge, rest.lit);
            let over = theme.card(Look::Over, true);
            assert_ne!(over.edge, over.lit);
        }
    }
}
