//! A section heading owns its disclosure target and focus ring. The label
//! selects the section, including when its rows are currently hidden.
use crate::locale::{Text, tr};
use crate::{fluent::Theme, item_view::access, list_text, selection, theme_glyph::Glyph};
use gpui::{
    AnyElement, App, ClickEvent, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, Window, div, px,
};

fn em(scale: f32) -> f32 {
    if scale <= 1. { 15. } else { 12. }
}

pub(crate) fn height(scale: f32) -> f32 {
    if scale <= 1. {
        27.
    } else {
        list_text::line_height(scale) + 7.
    }
}
/// A heading with a second line under its name.
pub(crate) fn height_of(label: &str, scale: f32) -> f32 {
    height(scale)
        + if label.contains('\n') {
            list_text::line_height(scale) + 2.
        } else {
            0.
        }
}
pub(crate) fn width(label: &str, scale: f32) -> f32 {
    let (name, note) = label.split_once('\n').unwrap_or((label, ""));
    let note = if note.is_empty() {
        0.
    } else {
        list_text::measure(note, scale)
    };
    list_text::measure_em(name, em(scale), scale).max(note) + 26.
}

#[derive(Clone, Copy, Default)]
pub(crate) struct State {
    /// The keyboard is on it, and shows.
    pub focused: bool,
    /// It is closed, and chosen for what is in it.
    pub selected: bool,
    /// The list it is in is the thing being used.
    pub active: bool,
}

pub(crate) struct Header<'a> {
    pub index: usize,
    /// The name, and after a line break what is written small under it.
    pub label: &'a str,
    pub expanded: bool,
    pub state: State,
    pub list: bool,
    pub width: f32,
}

impl Header<'_> {
    pub fn render(
        self,
        window: &Window,
        theme: Theme,
        toggle: impl Fn(&mut Window, &mut App) + Clone + 'static,
        select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let Self {
            index,
            label,
            expanded,
            state,
            list,
            width,
        } = self;
        let (name, note) = label.split_once('\n').unwrap_or((label, ""));
        let label = gpui::SharedString::from(name.to_owned());
        // The name keeps its place at the top. The hit target spans both lines.
        let line = height(window.scale_factor()) - 2.;
        // A name with a line under it sits a little lower.
        let title = line + if note.is_empty() { 0. } else { 3. };
        let ink = theme.group_colors().0;
        let lead = if list { 6. } else { 21. };
        let mut header = div()
            .id(("section", index))
            .role(Role::Group)
            .aria_label(label.clone())
            .a11y_synthetic_children(|tree| {
                tree.parent_node()
                    .set_role_description(tr(Text::GroupHeader));
            })
            .aria_expanded(expanded)
            .aria_selected(state.selected)
            .relative()
            .flex()
            .items_start()
            .size_full()
            .overflow_hidden();
        if window.is_a11y_active() {
            let reveal = toggle.clone();
            let action = if expanded {
                gpui::AccessibleAction::Collapse
            } else {
                gpui::AccessibleAction::Expand
            };
            header = header.on_a11y_action(action, move |_, window, cx| reveal(window, cx));
        }
        let arrow = if list { 0. } else { lead };
        header = header.child(selection::heading(
            state.selected,
            state.focused,
            state.active,
            arrow,
        ));
        if state.focused {
            header = header.aria_active_descendant();
        }
        if list {
            header = header.pl(px(lead));
        } else {
            let over = gpui::SharedString::from(format!("disclose-{index}"));
            header = header.child(
                div()
                    .id("disclose")
                    .group(over.clone())
                    .relative()
                    .role(Role::Button)
                    .aria_label(if expanded {
                        tr(Text::CollapseGroup)
                    } else {
                        tr(Text::ExpandGroup)
                    })
                    .flex_none()
                    .w(px(lead))
                    .h(px(title))
                    .pl(px(5.))
                    .pr(px(3.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children([false, true].map(|hot| {
                        let glyph = div().child(Glyph::Group { expanded, hot });
                        if hot {
                            let glyph = glyph.absolute().inset_0().pl(px(5.)).pr(px(3.));
                            let glyph = glyph.flex().items_center().justify_center();
                            glyph.invisible().group_hover(over.clone(), |s| s.visible())
                        } else {
                            glyph.group_hover(over.clone(), |s| s.invisible())
                        }
                    }))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        toggle(window, cx)
                    }),
            );
        }
        header
            .child(
                access::property(div().id("name"), access::Property::name(window), &label)
                    .h(px(title))
                    .flex()
                    .items_center()
                    .child(
                        list_text::label(label, (width - lead - 2.).max(1.), ink, theme.surface)
                            .font_size(em(window.scale_factor())),
                    ),
            )
            .children((!note.is_empty()).then(|| {
                div()
                    .absolute()
                    .left(px(lead))
                    .top(px(line - 1.))
                    .child(list_text::label(
                        note.to_owned().into(),
                        (width - lead - 2.).max(1.),
                        theme.text,
                        theme.surface,
                    ))
            }))
            .on_click(select)
            .into_any_element()
    }
}
