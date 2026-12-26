//! Command buttons, outlined secondary actions and single-choice filters.
//!
//! The look and every state it has belong here rather than to the pane that draws it: a call
//! site says what the button says, what glyph leads it, and what a press does. The height, the
//! fills, the corner and the press spring are settled once, so a second outline button anywhere
//! in the app inherits them instead of a copy of these numbers.

#[path = "button/filter.rs"]
pub(crate) mod filter;

use gpui::{
    App, ClickEvent, Context, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
    Render, Role, Stateful, StatefulInteractiveElement, Styled, Window, div, px, rgb,
};

use crate::{
    command_bar,
    fluent::Theme,
    focus,
    icons::{Icon, icon},
    motion::{self, Look},
    text_mode::{centred, half_up},
};

/// Explorer's height for the button, the inset either side of its contents, its corner, and the
/// room between its glyph and its word.
pub(crate) const HEIGHT: f32 = 29.;
const INSET: f32 = 11.;
const CORNER: f32 = 4.;
const GAP: f32 = 8.;
/// The plain push button's edge and corner, and the room round its word, in
/// pixels. Windows draws these alike at every scale. Only the inset grows a
/// little, by the points after it.
const PUSH_BORDER: f32 = 1.;
const PUSH_CORNER: f32 = 4.;
const PUSH_ABOVE: f32 = 10.;
const PUSH_INSET: (f32, f32) = (9., 3.);
/// Its fills on a dark pane and its edge there, as Explorer draws them.
const PUSH_FILL: u32 = 0x333333;
const PUSH_HOVER: u32 = 0x454545;
const PUSH_PRESSED: u32 = 0x666666;
const PUSH_EDGE: u32 = 0x9B9B9B;
/// Explorer's label size in a button of this shape.
const TEXT: f32 = crate::text_mode::CAPTION_SIZE;

/// The button's fill and its edge at rest, which catches a little light along its top. The ring a
/// keyboard focus paints lays down the fill, so a focused button keeps the colour it has at rest
/// rather than showing the pane through it.
pub(crate) const FILL: u32 = 0x272727;
const EDGE: u32 = 0x292929;
const LIT_EDGE: u32 = 0x2F2F2F;
/// The step XAML lifts the fill to under the pointer. The edge stays as it is.
const HOVER_FILL: u32 = 0x2C2C2C;

/// One outlined button: a glyph, then the word for what it does. A press runs `on_click`; the
/// button carries Explorer's hover, press and keyboard states on its own.
///
/// `cx` is the entity that owns the button, which is what the hover fill follows: the fill is
/// kept per control rather than per call site so two buttons never share one.
pub(crate) fn secondary<E: Render + 'static>(
    id: impl Into<ElementId>,
    label: &'static str,
    glyph: impl IntoElement,
    theme: Theme,
    cx: &Context<E>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let key = motion::key("secondary", (cx.entity_id(), label));
    let held = motion::is_pressed(cx, key);
    let (fill, edge, hover_fill, hover_edge) = if theme.contrast() {
        (theme.control, theme.border, theme.hover, theme.border)
    } else if theme.dark() {
        (FILL, EDGE, HOVER_FILL, EDGE)
    } else {
        (theme.control, theme.divider, theme.hover, theme.border)
    };
    let button: Stateful<Div> = div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(GAP))
        .h(px(HEIGHT))
        .px(px(INSET))
        // The inset above the contents is a point less than the one below them.
        .pb(px(1.))
        .rounded(px(CORNER))
        .relative()
        .border_1()
        .border_color(rgb(edge))
        .bg(rgb(fill))
        .text_size(px(TEXT))
        .text_color(rgb(theme.text))
        // A press fills the button beneath its contents, over the hover fill it may have, and
        // gives the fill back over a spring once the pointer lets go.
        .child(motion::press_fill(key, held, theme.pressed, CORNER))
        .children((theme.dark() && !theme.contrast()).then(|| {
            div()
                .absolute()
                .top(px(-1.))
                .left(px(CORNER - 1.))
                .right(px(CORNER - 1.))
                .h(px(1.))
                .bg(rgb(LIT_EDGE))
        }))
        .child(glyph)
        // Explorer sets a button's label a point below the centre line of the glyph beside it.
        .child(div().flex_none().pt(px(1.)).child(label))
        .on_hover(motion::tracker(key, cx.entity().downgrade()))
        .hover(move |style| style.bg(rgb(hover_fill)).border_color(rgb(hover_edge)))
        .focus_visible(focus::ring(theme, fill))
        .on_click(on_click);
    motion::track_press(button, key, cx)
}

/// The plain push button Windows' own dialogs and panes use: a word in a box.
pub(crate) fn push(
    id: impl Into<ElementId>,
    label: &'static str,
    theme: Theme,
    window: &mut Window,
    cx: &mut App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = id.into();
    let scale = window.scale_factor();
    let state = window.use_keyed_state(id.clone(), cx, |_, _| Push::Rest);
    let (fill, edge) = match (theme.dark() && !theme.contrast(), *state.read(cx)) {
        (true, Push::Rest) => (PUSH_FILL, PUSH_EDGE),
        (true, Push::Hover) => (PUSH_HOVER, PUSH_EDGE),
        (true, Push::Pressed) => (PUSH_PRESSED, PUSH_EDGE),
        (false, Push::Rest) => (theme.control, theme.border),
        (false, Push::Hover) => (theme.hover, theme.border),
        (false, Push::Pressed) => (theme.pressed, theme.border),
    };
    let become_ = |next: Push| {
        let state = state.clone();
        move |cx: &mut App| {
            state.update(cx, |state, cx| {
                if *state != next {
                    *state = next;
                    cx.notify();
                }
            });
        }
    };
    let (enter, leave, press, release) = (
        become_(Push::Hover),
        become_(Push::Rest),
        become_(Push::Pressed),
        become_(Push::Hover),
    );
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(
            crate::list_text::line_height(scale) + 2. * (PUSH_ABOVE + PUSH_BORDER) / scale
        ))
        .px(px(PUSH_INSET.0 / scale + PUSH_INSET.1))
        .rounded(px(PUSH_CORNER / scale))
        .border(px(PUSH_BORDER / scale))
        .border_color(rgb(edge))
        .bg(rgb(fill))
        .child(crate::list_text::label(
            label.into(),
            f32::MAX,
            theme.text,
            fill,
        ))
        .on_hover(move |inside, _, cx| if *inside { enter(cx) } else { leave(cx) })
        .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| press(cx))
        .on_mouse_up(gpui::MouseButton::Left, move |_, _, cx| release(cx))
        .focus_visible(focus::ring_inset(theme))
        .on_click(on_click)
}

#[derive(Clone, Copy, PartialEq)]
enum Push {
    Rest,
    Hover,
    Pressed,
}

/// How strong a glyph is a step below the text, and two.
const SECOND: f32 = 197. / 255.;
const THIRD: f32 = 135. / 255.;

/// Command surfaces with and without labels share their hit target, press and
/// hover transitions, keyboard affordances, and accessibility metadata.
pub(crate) struct Bar {
    id: &'static str,
    label: gpui::SharedString,
    shortcut: &'static str,
    tip: gpui::SharedString,
    /// The side of a button that shows its glyph alone, or the width of the word.
    width: f32,
    /// Outside a named button, which has a surface of its own size.
    margin: Option<f32>,
    toggled: Option<bool>,
    focus: Option<gpui::FocusHandle>,
    kind: BarKind,
}

enum BarKind {
    Command,
    Navigation,
    Field(FieldAction),
}

/// The two buttons a text field may have at its end.
#[derive(Clone, Copy)]
pub(crate) enum FieldAction {
    /// Its glyph is as strong as the text until the pointer comes. The field says where in the
    /// surface that is, for it is measured from the field's own edges.
    Search { left: f32, top: f32 },
    /// Its glyph is a step below.
    Clear,
}

impl FieldAction {
    /// The surface of each.
    pub(crate) const fn surface(self) -> (f32, f32) {
        match self {
            Self::Search { .. } => (30., 22.),
            Self::Clear => (32., 24.),
        }
    }
}

pub(crate) const COMMAND_HEIGHT: f32 = 42.;
/// What a command shows of that while the pointer is on it.
const SURFACE_HEIGHT: f32 = 36.;

/// The ring of a command is three points outside of its surface, which stands this far inside of
/// its sides. It is as high as the command already.
fn command_focus(
    theme: Theme,
    width: f32,
    (left, right): (f32, f32),
    side: f32,
) -> impl FnOnce(gpui::StyleRefinement) -> gpui::StyleRefinement {
    let slot = focus::Slot {
        width,
        left,
        right,
        ..Default::default()
    };
    focus::beside(theme, slot, focus::BAND - side)
}

impl Bar {
    pub(crate) fn icon(
        id: &'static str,
        label: impl Into<gpui::SharedString>,
        shortcut: &'static str,
        side: f32,
    ) -> Self {
        let label = label.into();
        Self {
            id,
            tip: label.clone(),
            label,
            shortcut,
            width: side,
            margin: None,
            toggled: None,
            focus: None,
            kind: BarKind::Command,
        }
    }

    pub(crate) fn track_focus(mut self, handle: &gpui::FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    /// Text field actions share the keyboard stop of the editor.
    pub(crate) fn field_action(mut self, action: FieldAction) -> Self {
        self.kind = BarKind::Field(action);
        self
    }

    pub(crate) fn navigation(mut self) -> Self {
        self.kind = BarKind::Navigation;
        self
    }

    /// `word` is how wide [`command_bar::label_width`] says the label is.
    pub(crate) fn named(id: &'static str, label: &'static str, word: f32, margin: f32) -> Self {
        Self {
            margin: Some(margin),
            ..Self::icon(id, label, "", word)
        }
    }

    /// Explorer explains some buttons in a sentence rather than repeating their word.
    pub(crate) fn tip(mut self, tip: impl Into<gpui::SharedString>) -> Self {
        self.tip = tip.into();
        self
    }

    pub(crate) fn toggle(mut self, value: bool, tip: &'static str, shortcut: &'static str) -> Self {
        self.toggled = Some(value);
        self.tip = tip.into();
        self.shortcut = shortcut;
        self
    }

    pub(crate) fn render<E: Render + 'static>(
        self,
        glyph: impl IntoElement,
        enabled: bool,
        theme: Theme,
        cx: &Context<E>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> gpui::AnyElement {
        let key = motion::key("bar", (cx.entity_id(), self.id));
        let look = if enabled {
            motion::look(cx, key)
        } else {
            Look::Rest
        };
        // The command pitch includes the surrounding space. Keep the glyph
        // centered while the visible surface and keyboard outline share bounds.
        let (width, height) = match self.kind {
            BarKind::Command if self.margin.is_some() => {
                (command_bar::named(self.width), COMMAND_HEIGHT)
            }
            BarKind::Command => (COMMAND_HEIGHT, COMMAND_HEIGHT),
            BarKind::Navigation => (self.width, self.width),
            BarKind::Field(action) => (self.width.min(action.surface().0), action.surface().1),
        };
        // The colours of a command's own picture stay. A glyph of the icon font is dimmed.
        let dim = match (&self.kind, look) {
            (BarKind::Navigation, Look::Held) => SECOND,
            (BarKind::Field(FieldAction::Search { .. }), Look::Over) => SECOND,
            (BarKind::Field(FieldAction::Search { .. }), Look::Held) => THIRD,
            (BarKind::Field(FieldAction::Clear), Look::Held) => THIRD / SECOND,
            _ => 1.,
        };
        let glyph = match self.kind {
            BarKind::Command => div().flex_none().child(glyph),
            BarKind::Field(FieldAction::Search { left, top }) => div()
                .flex_none()
                .absolute()
                .left(px(left))
                .top(px(top))
                .child(glyph),
            BarKind::Navigation | BarKind::Field(FieldAction::Clear) => centred(glyph),
        };
        let named = self.margin.is_some();
        // A command that is only a glyph stands in the middle of its slot.
        let alone = matches!(self.kind, BarKind::Command) && !named;
        let margin = self.margin.unwrap_or(if alone {
            0.
        } else {
            (self.width - width) * 0.5
        });
        let side = named.then_some(NAMED_SIDE);
        let pitch = self.width;
        let command = matches!(self.kind, BarKind::Command);
        let slot = move |button: gpui::AnyElement| {
            if alone {
                command_slot().w(px(pitch)).child(button).into_any_element()
            } else if command {
                command_slot().child(button).into_any_element()
            } else {
                button
            }
        };
        let mut button = div()
            .id(self.id)
            .role(Role::Button)
            .aria_label(self.label.clone())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(width))
            .h(px(height))
            .mx(px(margin))
            .rounded(px(CORNER))
            .relative()
            .text_color(match (enabled, look) {
                (false, _) => rgb(theme.command_off),
                (true, Look::Held) => theme.second_ink(),
                (true, _) => rgb(theme.text),
            })
            .children(
                matches!(self.kind, BarKind::Command)
                    .then(|| surface(key, look, theme, side, true)),
            )
            .child(glyph.opacity(dim))
            .tooltip({
                let tip = self.tip.clone();
                move |_, cx| crate::tooltip::tooltip(&tip, "", cx)
            });
        if self.margin.is_some() {
            button = button
                .gap(px(command_bar::GAP))
                .child(word(self.label, self.width));
        }
        if !self.shortcut.is_empty() {
            button = button.aria_keyshortcuts(self.shortcut);
        }
        if let Some(on) = self.toggled {
            button = button.aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            });
        }
        if !enabled {
            return slot(
                button
                    .a11y_synthetic_children(|builder| builder.parent_node().set_disabled())
                    .into_any_element(),
            );
        }
        button = match self.focus {
            Some(handle) => button.track_focus(&handle),
            None => button
                .tab_index(0)
                .tab_stop(!matches!(self.kind, BarKind::Field(_))),
        };
        button = match self.kind {
            BarKind::Navigation => button.focus_visible(focus::around(
                theme,
                focus::Slot {
                    width,
                    height,
                    left: margin,
                    right: margin,
                    ..Default::default()
                },
            )),
            BarKind::Command => {
                let side = side.unwrap_or(focus::BAND);
                button.focus_visible(command_focus(theme, width, (margin, margin), side))
            }
            BarKind::Field(_) => button,
        };
        let button = button
            .on_hover(motion::tracker(key, cx.weak_entity()))
            .on_click(on_click);
        let button = motion::track_press(button, key, cx);
        match self.kind {
            BarKind::Command => slot(button.into_any_element()),
            BarKind::Navigation => motion::subtle(button, key, look, theme, true),
            BarKind::Field(_) => motion::subtle(button, key, look, theme, false),
        }
    }
}

/// The slot of a command. A flyout is placed by it rather than by the surface in it.
fn command_slot() -> Div {
    div()
        .flex()
        .flex_none()
        .items_start()
        .justify_center()
        .h(px(command_bar::SLOT_HEIGHT))
        .pt(px(command_bar::TOP))
}

/// From the sides of a command with a word to its surface.
const NAMED_SIDE: f32 = 2.;

/// What a command shows under the pointer, in the middle of it: as far from its sides as `side`
/// says, or else as wide as it is high. The command's own bounds are those of its focus ring.
fn surface(key: u64, look: Look, theme: Theme, side: Option<f32>, fades: bool) -> gpui::AnyElement {
    let surface = div()
        .id("surface")
        .absolute()
        .h(px(SURFACE_HEIGHT))
        .rounded(px(CORNER));
    motion::subtle(
        match side {
            Some(side) => surface.left(px(side)).right(px(side)),
            None => surface.w(px(SURFACE_HEIGHT)),
        },
        key,
        look,
        theme,
        fades,
    )
}

/// How a button with a menu was pressed: by a press, which opens the menu or closes it, or by
/// Down or Up, which go into the menu from its first row or its last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    Toggle,
    First,
    Last,
}

/// A single focus target owns the label, glyph and expansion state.
pub(crate) struct DropButton {
    pub id: &'static str,
    pub label: &'static str,
    /// Icon-only triggers retain their accessible label and omit the chevron.
    pub show_label: bool,
    pub description: gpui::SharedString,
    pub shortcut: &'static str,
    /// Outside the surface, on both sides.
    pub margin: f32,
    /// How wide [`command_bar::label_width`] says the label is.
    pub word: f32,
}

/// See more draws its dots in the middle of a surface that stands nearer to the command before
/// it than to the end of its slot.
const MORE_LEAD: f32 = 2.;
const MORE_WIDTH: f32 = 40.;

/// A label has a line as high as the glyph beside it, so both begin at one height.
fn word(label: impl Into<gpui::SharedString>, width: f32) -> Div {
    div()
        .flex_none()
        .w(px(width))
        .line_height(px(command_bar::ICON))
        .whitespace_nowrap()
        .child(label.into())
}

impl DropButton {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render<E: Render + 'static>(
        self,
        glyph: gpui::AnyElement,
        enabled: bool,
        expanded: bool,
        focus: &gpui::FocusHandle,
        theme: Theme,
        cx: &Context<E>,
        toggle: impl Fn(Press, &mut Window, &mut App) + Clone + 'static,
    ) -> gpui::AnyElement {
        let key = motion::key("drop", (cx.entity_id(), self.id));
        let slot = command_slot();
        let look = if enabled {
            motion::look(cx, key)
        } else {
            Look::Rest
        };
        let mut button = div()
            .id(self.id)
            .role(Role::Button)
            .aria_label(self.label)
            .aria_description(self.description.clone())
            .aria_expanded(expanded)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(COMMAND_HEIGHT))
            .rounded(px(CORNER))
            .text_color(match look {
                Look::Held => theme.second_ink(),
                _ => rgb(theme.text),
            })
            // Opening a flyout hands keyboard focus to its first command. Only
            // the pointer keeps the trigger's fill alive.
            .child(surface(
                key,
                look,
                theme,
                Some(if self.show_label { NAMED_SIDE } else { 0. }),
                self.show_label,
            ));
        button = if self.show_label {
            let arrow = div().flex_none().ml(px(command_bar::ARROW_GAP)).child(icon(
                Icon::ChevronDownMedium,
                command_bar::ARROW,
                match (enabled, look) {
                    (false, _) => rgb(theme.disabled),
                    (true, Look::Held) => theme.third_ink(),
                    (true, _) => rgb(theme.secondary_text),
                },
            ));
            button
                .w(px(command_bar::menu(self.word)))
                .mx(px(self.margin))
                .pl(px(command_bar::INSET))
                .child(glyph)
                .child(word(self.label, self.word).ml(px(command_bar::GAP)))
                .child(arrow)
        } else {
            button
                .justify_center()
                .w(px(MORE_WIDTH))
                .ml(px(MORE_LEAD))
                .mr(px(command_bar::MORE - MORE_LEAD - MORE_WIDTH))
                .child(
                    div()
                        .flex_none()
                        .relative()
                        .left(half_up())
                        .opacity(if look == Look::Held { SECOND } else { 1. })
                        .child(glyph),
                )
        };
        if !self.shortcut.is_empty() {
            button = button.aria_keyshortcuts(self.shortcut);
        }
        if !enabled {
            return slot
                .child(
                    button
                        .text_color(rgb(theme.disabled))
                        .a11y_synthetic_children(|b| b.parent_node().set_disabled()),
                )
                .into_any_element();
        }
        if !expanded {
            button = button.child(crate::tooltip::KeyTip {
                label: self.description.clone(),
                shortcut: "",
                focus: Some(focus.clone()),
            });
            button =
                button.tooltip(move |_, cx| crate::tooltip::tooltip(&self.description, "", cx));
        }
        let (named, margin, width) = (self.show_label, self.margin, command_bar::menu(self.word));
        let press = toggle.clone();
        let (expand, collapse) = (toggle.clone(), toggle.clone());
        let button = button
            .on_a11y_action(gpui::AccessibleAction::Expand, move |_, window, cx| {
                expand(Press::Toggle, window, cx)
            })
            .on_a11y_action(gpui::AccessibleAction::Collapse, move |_, window, cx| {
                collapse(Press::Toggle, window, cx)
            })
            .track_focus(focus)
            .focus_visible(move |style| {
                if named {
                    // The word is set from the left, so it is moved back by what the box grew.
                    let side = focus::BAND - NAMED_SIDE;
                    command_focus(theme, width, (margin, margin), NAMED_SIDE)(style)
                        .pl(px(command_bar::INSET + side))
                } else {
                    let after = command_bar::MORE - MORE_LEAD - MORE_WIDTH;
                    command_focus(theme, MORE_WIDTH, (MORE_LEAD, after), 0.)(style)
                }
            })
            .on_hover(motion::tracker(key, cx.weak_entity()))
            .on_key_down(move |event, window, cx| {
                let key = event.keystroke.key.as_str();
                let modifiers = event.keystroke.modifiers;
                let pressed = match key {
                    "tab" if expanded && !modifiers.control && !modifiers.alt => {
                        modifiers.shift.then_some(Press::Toggle)
                    }
                    _ if modifiers.modified() => return,
                    // The keyboard goes into a menu that opens. It stays here when one closes,
                    // where the button hears the key as a press already.
                    "space" | "enter" if !expanded => Some(Press::Toggle),
                    "escape" if expanded => Some(Press::Toggle),
                    // Only the button without a word goes into its menu with the arrows.
                    "down" => (!named).then_some(Press::First),
                    "up" => (!named).then_some(Press::Last),
                    _ => return,
                };
                cx.stop_propagation();
                if let Some(pressed) = pressed {
                    press(pressed, window, cx);
                }
            })
            .on_click(move |_, window, cx| toggle(Press::Toggle, window, cx));
        slot.child(motion::track_press(button, key, cx))
            .into_any_element()
    }
}
