//! Shared row labels and image cells. The caller owns the file or place,
//! its actions and its selection. Layout, text and selection ink live here.
use crate::{
    fluent::Theme,
    folder_views::{self, FolderView, captions::Wrap, flow::TileKind},
    selection,
};
use gpui::{
    AnyElement, App, Div, Edges, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, Stateful, StatefulInteractiveElement, Styled, WeakEntity, Window, div,
    prelude::FluentBuilder, px, relative, rgb,
};

#[path = "item_view/access.rs"]
pub(crate) mod access;
#[path = "item_view/card.rs"]
pub(crate) mod card;
#[path = "item_view/columns.rs"]
pub(crate) mod columns;
#[path = "item_view/content.rs"]
pub(crate) mod content;
#[path = "item_view/panel.rs"]
pub(crate) mod panel;

pub(crate) struct ContentField {
    pub slot: usize,
    /// What the property is called, whether or not the view shows that.
    pub name: SharedString,
    pub label: SharedString,
    pub value: SharedString,
}

impl ContentField {
    pub fn new(slot: usize, label: &str, value: impl Into<SharedString>) -> Self {
        let (name, label) = if label.is_empty() {
            Default::default()
        } else {
            (label.to_owned().into(), format!("{label}:").into())
        };
        Self {
            slot,
            name,
            label,
            value: value.into(),
        }
    }

    /// The view does not show what this is called. A screen reader still says it.
    pub fn untitled(slot: usize, name: &str, value: impl Into<SharedString>) -> Self {
        Self {
            slot,
            name: name.to_owned().into(),
            label: SharedString::default(),
            value: value.into(),
        }
    }

    fn said(&self, window: &Window) -> Option<access::Property> {
        (!self.name.is_empty())
            .then(|| access::Property::new(self.name.clone(), "", window))
            .flatten()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Meter {
    pub fraction: f32,
    pub low: bool,
}

impl Meter {
    fn render(self, scale: f32, theme: Theme) -> Div {
        use crate::fluent::capacity::*;
        let (color, free, edge) = if theme.contrast() {
            (theme.list_ink, theme.list_paper, theme.list_ink)
        } else {
            (if self.low { LOW } else { USED }, FREE, EDGE)
        };
        div()
            .h(px(HEIGHT))
            .w_full()
            .flex_none()
            .overflow_hidden()
            .bg(rgb(free))
            .border(px(1. / scale))
            .border_color(rgb(edge))
            .child(
                div()
                    .h_full()
                    .w(relative(self.fraction.clamp(0., 1.)))
                    .bg(rgb(color)),
            )
    }
}

/// All layouts share the same hit target and inline editor. Only the resting
/// label changes between a Details cell, a tile and a centered icon caption.
pub(crate) struct Caption {
    pub status: Option<std::sync::Arc<gpui::RenderImage>>,
    pub matches: Vec<std::ops::Range<usize>>,
    pub text: SharedString,
    pub editor: Option<crate::inline_editor::Anchor>,
}

impl Caption {
    /// Matching text uses the same measured advances, wrapping and
    /// ellipsis as every other label in this view.
    fn label(&self, width: f32, ink: u32, theme: Theme) -> crate::list_text::ListText {
        crate::list_text::label(self.text.clone(), width, ink, theme.list_paper)
            .caption()
            .highlight(&self.matches, theme.match_colors())
    }

    fn line(&self, range: std::ops::Range<usize>, width: f32, height: f32, theme: Theme) -> Div {
        let text = if range.start == 0 && range.end == self.text.len() {
            self.text.clone()
        } else {
            SharedString::from(&self.text[range.clone()])
        };
        let mut ink = crate::list_text::label(text, width, theme.text, theme.list_paper).caption();
        if !self.matches.is_empty() {
            let spans = self
                .matches
                .iter()
                .filter_map(|span| {
                    let begin = range.start.max(span.start);
                    let end = range.end.min(span.end);
                    (begin < end).then(|| begin - range.start..end - range.start)
                })
                .collect::<Vec<_>>();
            ink = ink.highlight(&spans, theme.match_colors());
        }
        div().flex_none().max_w_full().h(px(height)).child(ink)
    }
    // List, Small icons and Content already reserve a leading gutter.
    // A delayed sync result must never move the file icon or its caption.
    fn leading_status(&mut self, left: f32, offset: f32) -> Option<Div> {
        let status = self.status.take()?;
        Some(
            div()
                .absolute()
                .top(px(offset))
                .bottom(px(-offset))
                .left(px(left))
                .flex()
                .items_center()
                .child(gpui::img(status).size(px(columns::STATUS_ICON))),
        )
    }

    /// The label in a cell that speaks for itself.
    pub fn render(&self, label: impl IntoElement) -> AnyElement {
        match &self.editor {
            Some(editor) => editor.slot().into_any_element(),
            None => Self::frame(label).into_any_element(),
        }
    }

    fn frame(label: impl IntoElement) -> Div {
        crate::click::caption().min_w_0().max_w_full().child(label)
    }

    /// The label where nothing else around it is the name.
    // List and centered icon captions end at their measured width.
    // Keep ClearType overhang inside that box. A column or a tile
    // has its own wider clip, and the edit slot sizes itself.
    fn spoken(&self, label: impl IntoElement, measured: bool, window: &Window) -> AnyElement {
        if let Some(editor) = &self.editor {
            return editor.slot().into_any_element();
        }
        let cell = Self::frame(label).when(measured, |cell| cell.overflow_x_hidden());
        self.say(cell, window).into_any_element()
    }

    fn say(&self, cell: Div, window: &Window) -> Stateful<Div> {
        access::property(
            cell.id("caption"),
            access::Property::name(window),
            &self.text,
        )
    }
}

pub(crate) struct RowState {
    pub mode: FolderView,
    pub compact: bool,
    pub selected: bool,
    pub cursor: bool,
    pub active: bool,
    pub last: bool,
    /// Something is held over it that it takes.
    pub held: bool,
}

/// How far an item's mark is from each side of its row, inside the row's border. All ink is
/// aligned with it. The full-pitch interaction area remains available for gestures, including the
/// space between rows.
fn mark_edges(mode: FolderView, compact: bool, scale: f32) -> Edges<f32> {
    let edges = |top, bottom, left, right| Edges {
        top,
        right,
        bottom,
        left,
    };
    let top = columns::offset(scale);
    match mode {
        // The rows touch, and each one's mark reaches a point into the next.
        FolderView::Details if compact => edges(top - 1., -2. - top, 8., 3.),
        FolderView::Details => edges(1. + top, 1. - top, 8., 3.),
        FolderView::Content => edges(-1., -2., -1., -1.),
        _ => edges(-1., -1., -1., -1.),
    }
}

/// The same from the outside of the row's border: what accessibility tools are told of a row is
/// what is drawn of it, not all that takes a click.
pub(crate) fn drawn_edges(mode: FolderView, compact: bool, scale: f32) -> Edges<f32> {
    mark_edges(mode, compact, scale).map(|edge| edge + 1.)
}

fn layer(mode: FolderView, compact: bool, mark: Div, scale: f32) -> Div {
    let edges = mark_edges(mode, compact, scale);
    mark.top(px(edges.top))
        .bottom(px(edges.bottom))
        .left(px(edges.left))
        .right(px(edges.right))
}

impl RowState {
    pub fn apply<E: Render + 'static>(
        self,
        row: Stateful<Div>,
        owner: WeakEntity<E>,
        gesture: crate::click::Row,
        theme: Theme,
        window: &Window,
        cx: &App,
    ) -> (Stateful<Div>, Theme) {
        use crate::{check_box::ROW, motion};
        let Self {
            mode,
            compact,
            selected,
            cursor,
            active,
            last,
            held,
        } = self;
        // Adjacent Content rows share a separator. Draw it underneath
        // both rows' ink so hovering, focus and selection cover it even
        // during a transition, without the caller inspecting its neighbor.
        let row = if mode == FolderView::Content && !last {
            row.child(content::separator(theme))
        } else {
            row
        };
        let scale = window.scale_factor();
        let hover = selection::item_hover(theme);
        let key = motion::key("item-row", (gesture.0, gesture.1, gesture.2));
        // Track leave even on selected rows. Otherwise clearing selection
        // can expose a stale hover where the pointer used to be.
        let row = row.group(ROW).on_hover(motion::tracker(key, owner));
        let hot = motion::state(cx, key);
        // Under the pointer a chosen item looks as the one the keyboard is on, and so it does when
        // something is held over it. Another item looks chosen then, but its words stay as they are.
        let lifted = cursor || hot || held;
        let active = held || selection::looks_used(selected, active, hot);
        let mut theme = theme.for_item(
            selected || held && theme.contrast(),
            lifted && selected,
            active,
        );
        let lifted = if selected { lifted } else { cursor && !held };
        let selected = selected || held;
        if selected {
            theme.list_paper = selection::colors(theme, lifted, active).0;
        }
        let (fill, ring) = selection::item(selected, lifted, active, hot, window);
        let fill = layer(mode, compact, fill, scale).id("row-fill");
        let fill = if selected {
            motion::hold(fill, key)
        } else if hot && ring.is_some() {
            // The ring has a fill of its own then.
            theme.list_paper = selection::ringed_hover(theme);
            motion::hold(fill, key)
        } else {
            if hot {
                theme.list_paper = hover;
            }
            motion::row_hover(fill, key, hot, hover, window, cx)
        };
        let row = row
            .child(fill)
            .children(ring.map(|m| layer(mode, compact, m, scale)));
        (row, theme)
    }
}

/// The item data for every view that does not use a column strip.
pub(crate) struct Item<'a> {
    pub caption: Caption,
    pub glyph: AnyElement,
    pub width: f32,
    pub height: f32,
    pub wrap: Option<Wrap>,
    pub field_kind: TileKind,
    pub description: SharedString,
    pub fields: &'a [ContentField],
    pub checks: bool,
    pub status_slot: bool,
    pub meter: Option<Meter>,
}

impl Item<'_> {
    pub fn render(
        self,
        row: Stateful<Div>,
        mode: FolderView,
        theme: Theme,
        window: &Window,
    ) -> Stateful<Div> {
        let scale = window.scale_factor();
        match mode {
            FolderView::List | FolderView::Small | FolderView::Zoomed(..=32) => {
                let mut caption = self.caption;
                let list = mode == FolderView::List;
                let (left, shift) = if list { (9., -1.) } else { (3., 0.) };
                let row = row.children(
                    caption.leading_status(left + crate::check_box::inset(self.checks), shift),
                );
                let editing = caption.editor.is_some();
                let available = if list {
                    self.width - folder_views::list_insets(self.checks)
                } else {
                    folder_views::small_label(mode, scale, self.checks)
                };
                let ink = caption.label(available, theme.text, theme);
                row.child(folder_views::name_cell(
                    self.glyph,
                    caption.spoken(ink, list, window),
                    list,
                    editing,
                    self.checks,
                ))
            }
            FolderView::Tiles => self.tile(row, theme, window),
            FolderView::Content => content::render(row, self, window, theme),
            FolderView::Details => unreachable!("Details rows require a column strip"),
            _ => icon_cell(
                row,
                self.caption,
                self.glyph,
                mode,
                self.wrap,
                window,
                theme,
            ),
        }
    }

    fn tile(self, tile: Stateful<Div>, theme: Theme, window: &Window) -> Stateful<Div> {
        let scale = window.scale_factor();
        let Self {
            fields,
            description,
            height: tall,
            wrap,
            mut caption,
            glyph: name_icon,
            checks: checkboxes,
            status_slot,
            field_kind,
            meter,
            ..
        } = self;
        let description = if fields.is_empty() {
            description
        } else {
            fields
                .iter()
                .map(|field| field.value.as_ref())
                .collect::<Vec<&str>>()
                .join(", ")
                .into()
        };
        let height = folder_views::captions::line_height(scale);
        let width = folder_views::tile_label_width(checkboxes, status_slot);
        // A status column belongs to the entire view. Keep the space for
        // rows with no glyph and while the provider is still responding.
        let status = status_slot.then(|| {
            let edge = columns::STATUS_ICON;
            div()
                .flex_none()
                .w(px(
                    folder_views::TILE_STATUS_SLOT - folder_views::TILE_GAP_TO_CAPTION
                ))
                .h(px(edge))
                .children(
                    caption
                        .status
                        .take()
                        .map(|image| gpui::img(image).size(px(edge))),
                )
        });
        let rows = field_kind == TileKind::Name;
        let lines = if meter.is_some() {
            1
        } else {
            wrap.map_or(1, |w| w.lines())
        };
        // Properties sit a little lower than the lines of a name do.
        let shown = field_kind.shown(lines);
        let rise = if meter.is_some() || shown == 0 {
            0.
        } else {
            (scale.round() - 1.) / scale
        };
        let mut title = crate::click::caption()
            .relative()
            .top(px(-rise))
            .flex()
            .flex_col()
            .items_start()
            .min_w_0()
            .max_w_full()
            .h(px(height * lines as f32));
        if caption.editor.is_none() {
            if let Some(wrap) = wrap.filter(|_| meter.is_none()) {
                for range in wrap.ranges(&caption.text) {
                    title = title.child(caption.line(range, width, height, theme));
                }
            } else {
                title = title.child(caption.line(0..caption.text.len(), width, height, theme));
            }
        }
        let title = caption.say(title, window);
        let metadata = |field: &ContentField| {
            let line = div()
                .id(("property", field.slot))
                .flex_none()
                .max_w_full()
                .h(px(height))
                .truncate()
                .child(crate::list_text::label(
                    field.value.clone(),
                    width,
                    theme.secondary_text,
                    theme.list_paper,
                ));
            access::property(line, field.said(window), &field.value)
        };
        let column = if let Some(meter) = meter {
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .flex_1()
                .gap(px(1.))
                .line_height(px(height))
                .child(title)
                .child(
                    div()
                        .pt(px(1.))
                        .ml(px(-1.5))
                        .mr(px(-1.5))
                        .child(meter.render(scale, theme)),
                )
                .children(fields.last().map(|field| metadata(field).mb(px(1.))))
        } else {
            // Keep the baseline still while secondary properties arrive.
            div()
                .self_start()
                .mt(px(
                    folder_views::tile_top(tall, lines, shown, scale) + rise - 1.
                ))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(1.))
                .line_height(px(height))
                .child(title)
                .children((0..shown).map(|i| match fields.get(i) {
                    Some(field) => metadata(field),
                    None => div().id(("room", i)).flex_none().h(px(height)),
                }))
        };
        let tile = tile
            .aria_description(description)
            .items_center()
            .gap(px(folder_views::TILE_GAP_TO_CAPTION))
            .pl(px(folder_views::tile_lead(checkboxes)))
            .pr(px(5.))
            .children(status)
            .child(name_icon)
            .child(column);
        if let Some(editor) = caption.editor {
            tile.child(
                div()
                    .absolute()
                    .inset_0()
                    .pt(px(if rows { 9. } else { 1. }))
                    .child(editor.slot()),
            )
        } else {
            tile
        }
    }
}

/// The measured line ranges also determine the visual selection and hit box.
fn icon_cell(
    cell: Stateful<Div>,
    caption: Caption,
    name_icon: AnyElement,
    mode: FolderView,
    wrap: Option<folder_views::captions::Wrap>,
    window: &Window,
    theme: Theme,
) -> Stateful<Div> {
    // Flow assigns the tallest framed image in this row to every cell.
    // Align smaller pictures at its bottom, just above the shared caption.
    let glyph = div()
        .w_full()
        .min_h_0()
        .flex_1()
        .mt(px(1.))
        .flex()
        .items_end()
        .justify_center()
        .child(name_icon);
    let name = caption.text.clone();
    let scale = window.scale_factor();
    let line_height = folder_views::captions::line_height(scale);
    let (label_width, inset) = folder_views::captions::centered_box(wrap, mode, scale);
    let synced = wrap.is_some_and(|wrap| wrap.sync_slot);
    let inset = if synced { 0. } else { inset };
    let mut lines = div()
        .w(px(label_width + inset))
        .pl(px(inset))
        .min_w_0()
        .flex()
        .flex_col()
        .when(!synced, |lines| lines.items_center())
        .pb(px(2.))
        .text_size(px(12.))
        .line_height(px(line_height))
        .text_color(rgb(theme.text));
    // A wrapped label has one width for the entire block. Clipping
    // each line individually would trim glyphs on the shorter lines.
    let line = |range| caption.line(range, label_width, line_height, theme);
    if let Some(wrap) = wrap.filter(|w| w.lines() > 1 || w.sync_slot) {
        lines = lines.children(wrap.ranges(&name).map(line));
    } else {
        lines = lines.child(line(0..name.len()).overflow_x_hidden());
    }
    if synced {
        // The glyph and left-aligned text form a single centered block.
        // Reserve the leading column even while the glyph is in flight.
        let edge = columns::STATUS_ICON;
        let status = div()
            .flex_none()
            .w(px(edge))
            .h(px(line_height))
            .pt(px(1. / scale))
            .flex()
            .items_center()
            .children(
                caption
                    .status
                    .as_ref()
                    .map(|image| gpui::img(image.clone()).size(px(edge))),
            );
        lines = div()
            .flex()
            .gap(px(3.))
            .pr(px(2.))
            .child(status)
            .child(lines.flex_none());
    }
    cell.aria_description(name)
        .flex_col()
        .items_center()
        .justify_start()
        .child(glyph)
        .child(
            div()
                .flex()
                .flex_none()
                .justify_center()
                .w_full()
                .min_w_0()
                .h(px(2. + line_height * wrap.map_or(1, |w| w.lines()) as f32))
                .child(caption.spoken(lines, false, window)),
        )
}
