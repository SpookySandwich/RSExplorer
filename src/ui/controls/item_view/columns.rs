//! Column cell layout and the corresponding drag hit regions.
use super::{
    Caption, Theme,
    access::{self, Property},
};
use crate::{check_box, list_text};
use gpui::{
    AnyElement, Div, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    Styled, div, px, rgb,
};

const NAME_LEAD: f32 = 12.;
const NAME_SPACING: f32 = 4.;
const COLUMN_LEAD: f32 = 5.;
// One point for the cell border and eight at the trailing edge.
const TRAILING: f32 = 1. + 8.;
const COLUMN_INSETS: f32 = COLUMN_LEAD + TRAILING;
pub(crate) fn insets(first: bool, checks: bool) -> f32 {
    if first {
        NAME_LEAD + ICON + NAME_SPACING + TRAILING + check_box::inset(checks)
    } else {
        COLUMN_INSETS
    }
}
pub(crate) fn name_space(width: f32, checks: bool) -> f32 {
    (width - insets(true, checks)).max(0.)
}
pub(crate) const ICON: f32 = 16.;

// Row and subitem focus begin six points and nine points respectively
// below the native header, independent of the header's measured height.
pub(super) use crate::column_header::row_offset as offset;

/// The icon is centered on the selection rectangle. The text cell has
/// its own baseline, which stays put when the header is one point shorter.
pub(crate) fn icon(glyph: AnyElement, scale: f32) -> AnyElement {
    icon_sized(glyph, ICON, scale)
}

/// Explorer's Status artwork is 12 points, starts one point before the
/// column's text and sits half a point below the row's center.
pub(crate) const STATUS_ICON: f32 = 12.;
pub(crate) fn status_icon(glyph: AnyElement, scale: f32) -> AnyElement {
    div()
        .flex_none()
        .ml(px(-1.))
        .mt(px(1.))
        .size(px(STATUS_ICON))
        .child(icon_sized(glyph, STATUS_ICON, scale))
        .into_any_element()
}

fn icon_sized(glyph: AnyElement, size: f32, scale: f32) -> AnyElement {
    let lift = 1. - offset(scale);
    if lift == 0. {
        return glyph;
    }
    div()
        .flex_none()
        .relative()
        .top(px(-lift))
        .size(px(size))
        .child(glyph)
        .into_any_element()
}

/// Text rounds towards the top on odd-height rows. The status symbol
/// and the focus rectangle stay centered on the entire row.
pub(crate) fn align_text(cell: Stateful<Div>, height: f32, scale: f32) -> Stateful<Div> {
    if (height * scale).round() as u32 % 2 == 1 {
        cell.pb(px(1. / scale))
    } else {
        cell
    }
}

fn cell(width: f32) -> Div {
    div()
        .h_full()
        .min_w_0()
        .flex_none()
        .w(px(width))
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(4.))
        .pt(px(2.))
        .overflow_hidden()
}

pub(crate) fn name(
    said: Option<Property>,
    width: f32,
    checks: bool,
    caption: Caption,
    glyph: AnyElement,
    theme: Theme,
) -> Stateful<Div> {
    filename(0, said, width, checks, caption, Some(glyph), theme)
}

fn text_after_icon(checks: bool) -> f32 {
    NAME_LEAD + check_box::inset(checks) + ICON + NAME_SPACING - 1.
}

/// The filename's edit target follows its column. The file icon belongs
/// to the leading cell, even when that cell contains a different field.
pub(crate) fn filename(
    index: usize,
    said: Option<Property>,
    width: f32,
    checks: bool,
    caption: Caption,
    glyph: Option<AnyElement>,
    theme: Theme,
) -> Stateful<Div> {
    let first = index == 0;
    let offset = if caption.editor.is_some() {
        crate::inline_editor::LABEL_INSET
    } else {
        0.
    };
    let label = caption
        .label(width - insets(first, checks), theme.text, theme)
        .table();
    let said = if first {
        said.map(|said| said.behind_icon(text_after_icon(checks)))
    } else {
        said
    };
    access::property(cell(width).id(index), said, &caption.text)
        .gap(px(NAME_SPACING - offset))
        .pl(px(if first {
            NAME_LEAD + check_box::inset(checks)
        } else {
            COLUMN_LEAD - offset
        }))
        .children(glyph)
        // The whole column after the icon is the name for a slow second click.
        .child(
            crate::click::caption()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .child(caption.render(label)),
        )
}

pub(crate) fn field(
    index: usize,
    said: Option<Property>,
    width: f32,
    label: &SharedString,
    end: bool,
) -> Stateful<Div> {
    let cell = cell(width);
    let cell = if end {
        cell.pr(px(TRAILING)).justify_end()
    } else {
        cell.pl(px(COLUMN_LEAD))
    };
    access::property(cell.id(index), said, label)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn leading_field(
    said: Option<Property>,
    width: f32,
    checks: bool,
    glyph: AnyElement,
    label: SharedString,
    end: bool,
    status: Option<AnyElement>,
    theme: Theme,
) -> Stateful<Div> {
    let mut content = div().flex().flex_1().min_w_0().items_center();
    if end {
        content = content.justify_end();
    }
    content = if let Some(status) = status {
        content.child(status)
    } else {
        content.child(
            list_text::label(
                label.clone(),
                name_space(width, checks),
                theme.secondary_text,
                theme.list_paper,
            )
            .table(),
        )
    };
    let said = said.map(|said| said.behind_icon(text_after_icon(checks)));
    access::property(cell(width).id(0usize), said, &label)
        .gap(px(NAME_SPACING))
        .pl(px(NAME_LEAD + check_box::inset(checks)))
        .pr(px(TRAILING))
        .child(glyph)
        .child(content)
}

pub(crate) fn metadata(
    index: usize,
    said: Option<Property>,
    width: f32,
    label: SharedString,
    end: bool,
    theme: Theme,
) -> Stateful<Div> {
    marked(index, said, width, label, end, &[], theme)
}

/// A field with some of its letters marked, as those of a name can be.
pub(crate) fn marked(
    index: usize,
    said: Option<Property>,
    width: f32,
    label: SharedString,
    end: bool,
    matches: &[std::ops::Range<usize>],
    theme: Theme,
) -> Stateful<Div> {
    // ListText already fits the label to the column. Only clip at the
    // cell boundary. A second clip at the line box cuts off ClearType
    // overhang and the descenders shifted by the table's baseline.
    field(index, said, width, &label, end)
        .text_color(rgb(theme.secondary_text))
        .child(
            list_text::label(
                label,
                width - COLUMN_INSETS,
                theme.secondary_text,
                theme.list_paper,
            )
            .highlight(matches, theme.match_colors())
            .table(),
        )
}

/// A press takes hold of a file by the line its text is on. Above and below that it begins a band,
/// except in compact view, which has no room for it. `y` is from the top of the row.
pub(crate) fn grabs_line(y: f32, compact: bool, scale: f32) -> bool {
    let mark = super::drawn_edges(crate::folder_views::FolderView::Details, false, scale).top;
    compact || (mark + 3. ..mark + 22.).contains(&y)
}

/// Half a point past the last letter still counts as the text.
pub(crate) const INK_END: f32 = 0.5;

/// Explorer's columns begin a point before the text cells here, at the row's own border. `x` is
/// from there.
pub(crate) fn grabs_name(x: f32, checks: bool, label: &str, scale: f32) -> bool {
    let icon = 1. + NAME_LEAD + check_box::inset(checks);
    let text = icon + ICON + NAME_SPACING;
    x >= icon && x < text + list_text::measure(label, scale) + INK_END
}

/// The room before the text belongs to it as well, and a little of that after a number.
pub(crate) fn grabs_field(x: f32, width: f32, label: &str, end: bool, scale: f32) -> bool {
    if label.is_empty() {
        return false;
    }
    let span = list_text::measure(label, scale).min(width - COLUMN_INSETS);
    if end {
        let right = 1. + width - TRAILING;
        (right - span - INK_END..right + 2.5).contains(&x)
    } else {
        x < 1. + COLUMN_LEAD + span + INK_END
    }
}

pub(crate) fn grabs_glyph(x: f32) -> bool {
    x < 1. + COLUMN_LEAD + ICON
}

pub(crate) fn focus(
    column: usize,
    selected: bool,
    widths: impl Iterator<Item = (f32, bool)>,
    window: &gpui::Window,
) -> Option<Div> {
    let mut start = 0.;
    for (i, (width, glyph)) in widths.enumerate() {
        if column == i {
            let dy = offset(window.scale_factor());
            let mark =
                crate::selection::outline(selected, crate::selection::Corners::Point, window)
                    .left(px(start - 1.));
            // A glyph property focuses just its icon slot, while text
            // properties use the full column including blank space.
            return Some(if glyph {
                mark.top(gpui::relative(0.5))
                    .mt(px(1. - STATUS_ICON * 0.5))
                    .w(px(width.min(COLUMN_LEAD + STATUS_ICON)))
                    .h(px(STATUS_ICON))
            } else {
                mark.top(px(4. + dy)).bottom(px(3. - dy)).w(px(width))
            });
        }
        start += width;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    /// As recorded from Explorer at 200%.
    #[test]
    fn a_press_takes_hold_of_the_line_of_text() {
        let line = |y| grabs_line(y, false, 2.);
        assert!(!line(5.9) && line(6.) && line(24.9) && !line(25.));
        assert!(grabs_line(1., true, 2.));
        let name = |x| grabs_name(x, false, "item 7.txt", 2.);
        assert!(!name(11.5) && name(13.) && name(82.5) && !name(83.5));
        let text = |x| grabs_field(x, 135., "Text Document", false, 2.);
        assert!(text(0.5) && text(86.5) && !text(88.5));
        let number = |x| grabs_field(x, 90., "10.2 KB", true, 2.);
        assert!(!number(30.) && number(44.) && number(84.) && !number(86.));
        assert!(!grabs_field(10., 90., "", false, 2.));
    }
}
