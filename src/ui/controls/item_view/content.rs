//! The two lines in Content view negotiate space independently. An image
//! whose dimensions won't fit can still show its type, and a name can use
//! the entire first line while Size occupies the end of the second.
use super::{
    ContentField, Item, Theme,
    access::{self, Property as Said},
    columns::INK_END,
};
use crate::{folder_views::GRID_LEFT, inline_editor, list_text};
use gpui::{
    Div, InteractiveElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Window, div, px, rgb,
};

const TITLE: f32 = 11. * 96. / 72.;
const ICON: f32 = 32.;
// The icon is centered between the two lines. Extra height from
// rounding the second line belongs below the icon, even at high DPI.
const ICON_BAND: f32 = ICON + 2. * (PAD - 1.);
const EDGE: f32 = 80.;
const CHECK_GUTTER: f32 = 25.;
fn gutter(checks: bool) -> f32 {
    if checks { CHECK_GUTTER } else { 0. }
}
const PAD: f32 = 7.;
const END: f32 = 5.;
/// A name leaves two pixels more than the other properties, at any scale.
fn title_end(scale: f32) -> f32 {
    END + 2. / scale
}
const COLUMN: f32 = 300.;
// Ninety points including the value's two internal two-point margins.
const MIN_VALUE: f32 = 86.;
const TOP: f32 = 5.;
const SECOND: f32 = 27.;

#[derive(Clone, Copy, Debug)]
struct Slots {
    total: f32,
    last: f32,
}

#[derive(Clone, Copy)]
struct Slot {
    start: f32,
    end: f32,
}

impl Slots {
    fn new(width: f32, scale: f32) -> Self {
        // The outer margins are independent of the number of fields. A
        // scrollable pane supplies the width *after* its scrollbar.
        let total = (width - EDGE - 4.).clamp(0., COLUMN * 3.);
        // With two slots Explorer rounds down the leading 60%. Once
        // the middle column can participate, it rounds down the trailing
        // 40% instead. Both decisions are made on the device pixel grid.
        const THREE_SLOTS: f32 = 630.;
        let last = if total < THREE_SLOTS {
            (total * scale * 3. / 5.).floor() / scale
        } else {
            total - ((total * scale * 2. / 5.).floor() / scale).min(COLUMN)
        };
        Self { total, last }
    }
    fn right(self) -> Option<Slot> {
        (self.total >= 281.).then_some(Slot {
            start: self.last,
            end: self.total,
        })
    }
    fn middle(self) -> Option<Slot> {
        (self.last > COLUMN).then_some(Slot {
            start: COLUMN,
            end: self.last,
        })
    }
    fn first(self, end: f32) -> Slot {
        Slot { start: 0., end }
    }
}

/// All coordinates are relative to the tile's outside edge. Use the same
/// line segments for rendering, pointer hit tests and truncation.
struct Property {
    slot: usize,
    name: SharedString,
    tag: SharedString,
    value: SharedString,
    tag_start: f32,
    value_start: f32,
    top: f32,
    width: f32,
}

impl Property {
    fn new(
        slot: Slot,
        tag: SharedString,
        value: SharedString,
        second: bool,
        scale: f32,
    ) -> Option<Self> {
        if value.is_empty() {
            return None;
        }
        let label = if tag.is_empty() {
            0.
        } else {
            list_text::nominal_width(&tag, scale) + 4.
        };
        let remaining = (slot.end - slot.start - PAD - label - END - 2.).max(0.);
        // The first column is always present. Explorer stops showing
        // additional columns as soon as their remaining value won't fit.
        if slot.start > 0. {
            if tag.is_empty() {
                if slot.end - slot.start < 90. {
                    return None;
                }
            } else if remaining < MIN_VALUE && remaining < list_text::nominal_width(&value, scale) {
                return None;
            }
        }
        let tag_start = EDGE - GRID_LEFT + slot.start + PAD;
        let top = if second {
            SECOND
        } else {
            25. - list_text::line_height(scale)
        };
        Some(Self {
            slot: 0,
            name: SharedString::default(),
            tag,
            value,
            tag_start,
            value_start: tag_start + label,
            top,
            width: remaining,
        })
    }
    fn render(self, theme: Theme, offset: f32, window: &Window) -> Stateful<Div> {
        let said = (!self.name.is_empty())
            .then(|| Said::new(self.name, "", window))
            .flatten();
        let field = div().id(("property", self.slot));
        let mut field = access::property(field, said, &self.value)
            .absolute()
            .left(px(offset + self.tag_start - 1.))
            .top(px(self.top - 1.))
            .flex()
            .items_start()
            .min_w_0();
        if !self.tag.is_empty() {
            let span = self.value_start - self.tag_start;
            field = field.child(
                div().flex_none().w(px(span)).child(
                    list_text::label(self.tag, span, theme.property_label, theme.list_paper)
                        .property_tag(),
                ),
            );
        }
        field.child(
            div()
                .w(px(self.width))
                .flex_none()
                .overflow_hidden()
                .child(list_text::label(
                    self.value,
                    self.width,
                    theme.list_ink,
                    theme.list_paper,
                )),
        )
    }
    fn hit(&self, x: f32, y: f32, scale: f32) -> bool {
        let line = self.top..self.top + list_text::line_height(scale) + 1.;
        if !line.contains(&y) || x < self.tag_start - 2. {
            return false;
        }
        x < self.value_start + list_text::measure(&self.value, scale).min(self.width) + INK_END
    }
}

struct Layout {
    title: f32,
    fields: Vec<Property>,
}

impl Layout {
    fn new(metadata: &[ContentField], width: f32, scale: f32) -> Self {
        let slots = Slots::new(width, scale);
        let mut ends = [slots.total; 2];
        let mut fields = Vec::with_capacity(metadata.len());
        // Decide visibility against *unexpanded* slots, back to front.
        // A field that fits can then grow into an unoccupied slot.
        for field in metadata.iter().rev() {
            let row = field.slot % 2;
            let slot = match field.slot {
                1 => slots.first(ends[row]),
                2 | 3 => {
                    if let Some(slot) = slots.middle() {
                        slot
                    } else {
                        continue;
                    }
                }
                4 | 5 => {
                    if let Some(slot) = slots.right() {
                        slot
                    } else {
                        continue;
                    }
                }
                _ => continue,
            };
            if let Some(mut property) = Property::new(
                slot,
                field.label.clone(),
                field.value.clone(),
                row == 1,
                scale,
            ) {
                property.slot = field.slot;
                property.name = field.name.clone();
                property.width += ends[row] - slot.end;
                ends[row] = slot.start;
                fields.push(property);
            }
        }
        Self {
            title: (ends[0] - PAD - title_end(scale)).max(0.),
            fields,
        }
    }

    fn hit(&self, name: &str, x: f32, y: f32, scale: f32) -> bool {
        let icon = EDGE - GRID_LEFT - ICON;
        let title = EDGE - GRID_LEFT + PAD;
        if x >= icon - 4. && x < icon + ICON && (6. ..39.).contains(&y) {
            return true;
        }
        if (TOP..SECOND).contains(&y)
            && x >= title - PAD
            && x < title + list_text::measure_em(name, TITLE, scale).min(self.title) + INK_END
        {
            return true;
        }
        self.fields.iter().any(|field| field.hit(x, y, scale))
    }
}

pub(crate) fn grabs(
    name: &str,
    info: &[ContentField],
    width: f32,
    checks: bool,
    scale: f32,
    at: (f32, f32),
) -> bool {
    let offset = gutter(checks);
    Layout::new(info, width - offset, scale).hit(name, at.0 - offset, at.1, scale)
}

pub(super) fn separator(theme: Theme) -> Div {
    div()
        .absolute()
        .left(px(3.))
        .right(px(8.))
        .bottom(px(-2.))
        .h(px(1.))
        .bg(rgb(theme.content_divider()))
}

pub(super) fn render(
    cell: Stateful<Div>,
    item: Item<'_>,
    window: &Window,
    theme: Theme,
) -> Stateful<Div> {
    let scale = window.scale_factor();
    let Item {
        mut caption,
        glyph: name_icon,
        description,
        fields: info,
        meter,
        width,
        ..
    } = item;
    let offset = gutter(item.checks);
    let layout = Layout::new(info, width + GRID_LEFT - offset, scale);
    let editing = caption.editor.is_some();
    let title = caption
        .label(layout.title, theme.list_ink, theme)
        .font_size(TITLE);
    let inset = if editing {
        inline_editor::LABEL_INSET
    } else {
        0.
    };
    let mut cell = cell
        .aria_description(description)
        .items_start()
        .pl(px(offset + EDGE - GRID_LEFT - ICON - 1.))
        .children(caption.leading_status(offset - 1., 1.))
        .child(
            div()
                .flex_none()
                .h(px(ICON_BAND))
                .max_h_full()
                .flex()
                .items_center()
                .child(name_icon),
        )
        // The name takes a slow second click as far as its line goes, not only on its letters.
        .child(
            crate::click::caption()
                .absolute()
                .left(px(offset + EDGE - GRID_LEFT + PAD - 1. - inset))
                .top(px(if editing { 2. } else { TOP - 1. }))
                .w(px(layout.title + inset))
                .flex()
                .min_w_0()
                .child(caption.spoken(title, false, window)),
        )
        .children(
            layout
                .fields
                .into_iter()
                .map(|field| field.render(theme, offset, window)),
        );
    if let Some(meter) = meter {
        cell = cell.child(
            div()
                .absolute()
                .top(px(SECOND + 0.5))
                .left(px(offset + EDGE - GRID_LEFT + PAD - 2.))
                .w(px(layout.title + 3.))
                .child(meter.render(scale, theme)),
        );
    }
    cell
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indivisible_pixels_follow_the_columns_on_either_side_of_the_break() {
        for (width, leading) in [
            (585., 300.),
            (590., 303.),
            (641., 334.),
            (713., 377.),
            (714., 378.),
            (715., 379.),
            (723., 384.),
            (834., 450.),
            (835., 451.),
        ] {
            assert_eq!(Slots::new(width, 1.).last, leading, "pane {width}");
        }
    }

    #[test]
    fn narrow_search_keeps_first_line_and_expands_into_unused_slots() {
        let fields = [
            ContentField::new(1, "Date modified", "12/9/2026 1:20 AM"),
            ContentField::new(2, "", r"D:\RSExplorerRef"),
        ];
        let narrow = Layout::new(&fields, 200., 2.);
        assert_eq!(narrow.fields.len(), 1);
        assert!(narrow.fields[0].width < MIN_VALUE);
        let below = Layout::new(&fields, 733., 2.);
        assert_eq!(below.fields.len(), 1);
        let above = Layout::new(&fields, 733.5, 2.);
        assert_eq!(above.fields.len(), 2);
        assert!(above.fields[0].width > 300.);
        assert!(above.title < below.title);
        assert_eq!(above.title, COLUMN - PAD - title_end(2.));
    }

    #[test]
    fn fields_drop_independently_when_space_runs_out() {
        for (scale, kind, resolution, date, size) in [
            (2., 1474., 1615., 1081., 730.),
            (1., 736., 800., 537., 365.),
        ] {
            let shown = |w: f32, tag: &'static str, value: &'static str, mid| {
                let slots = Slots::new(w / scale, scale);
                let slot = if mid { slots.middle() } else { slots.right() };
                slot.and_then(|span| Property::new(span, tag.into(), value.into(), false, scale))
                    .is_some()
            };
            for (limit, tag, value, mid) in [
                (kind, "Type:", "PNG File", true),
                (resolution, "Dimensions:", "640 x 400", true),
                (date, "Date modified:", "12/9/2026 1:20 AM", false),
                (size, "Size:", "3.07 KB", false),
            ] {
                assert!(shown(limit, tag, value, mid), "{scale} {tag} {limit}");
                assert!(!shown(limit - 1., tag, value, mid), "{scale} {tag} {limit}");
            }
        }
    }
}
