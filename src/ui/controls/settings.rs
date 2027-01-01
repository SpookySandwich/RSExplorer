//! The controls of a settings page: a column of cards under headings, as in Windows' Settings.
//!
//! [`Card`] is the SettingsCard of the Windows Community Toolkit and [`Page::expander`] its
//! SettingsExpander. Their measures come from the Toolkit's SettingsCard.xaml and
//! SettingsExpander.xaml, those of the switch and the link from WinUI's ToggleSwitch and
//! HyperlinkButton, and the page is laid out like the one in WinUI Gallery.
use crate::locale::{Text, tr};
use crate::{
    fluent::Theme,
    focus,
    icons::{Icon, icon},
    motion::{self, Look},
    scroll_focus,
    text_mode::{control_font, grayscale_text, heading_font},
};
use gpui::{
    AccessibleAction, AnyElement, App, Bounds, Context, Div, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, KeyUpEvent, ParentElement, Pixels, Render, Rgba, Role, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Toggled, Window, canvas, div,
    prelude::FluentBuilder as _, px, rgb,
};
use std::{cell::Cell, rc::Rc, time::Instant};

/// The widest a column of cards gets, and what is free on its sides in a window that has room and
/// in one that has not.
const COLUMN: f32 = 1000.;
const WELCOME_COLUMN: f32 = 640.;
const MARGIN: f32 = 36.;
const NARROW_MARGIN: f32 = 16.;
const NARROW: f32 = 536.;
/// Over the title, over a heading and under it, and between two cards.
const ABOVE_TITLE: f32 = 24.;
const ABOVE_HEADING: f32 = 30.;
const BELOW_HEADING: f32 = 6.;
const BETWEEN: f32 = 4.;

/// WinUI's type ramp: the size of the words and the height of their line.
const TITLE: (f32, f32) = (28., 36.);
const BODY: (f32, f32) = (14., 20.);
const CAPTION: (f32, f32) = (12., 16.);

const CORNER: f32 = 4.;
const EDGE: f32 = 1.;
const CARD_HEIGHT: f32 = 68.;
const PADDING: f32 = 16.;
/// The icon, and what is free before it and after it.
const ICON: f32 = 20.;
const ICON_ROOM: (f32, f32) = (2., 20.);
/// From the words to what is beside them, or below them.
const BESIDE: f32 = 24.;
const BELOW: f32 = 8.;
/// The glyph of a card that opens something.
const ACTION: f32 = 13.;
const ACTION_GAP: f32 = 14.;
/// A card narrower than this has its content below its words, and one narrower than that has no
/// icon either. A few links need more room to stand beside the words in every language.
// Allow the description to wrap before moving a compact switch to its own row.
const CONTROL_WRAP: f32 = 432.;
const NOTE_WRAP: f32 = 476.;
const LINKS_WRAP: f32 = 680.;
const DROPS_ICON: f32 = 286.;

/// An expander's header ends in a chevron in the middle of a square.
const CHEVRON: f32 = 12.;
const CHEVRON_BOX: f32 = 32.;
const CHEVRON_ROOM: (f32, f32) = (4., 8.);
/// Its rows begin where the words of the header do, and end where its content does.
const ROW_HEIGHT: f32 = 52.;
const ROW_PADDING: f32 = 8.;
const ROW_LEFT: f32 = PADDING + ICON_ROOM.0 + ICON + ICON_ROOM.1;
const ROW_RIGHT: f32 = CHEVRON_ROOM.0 + CHEVRON_BOX + CHEVRON_ROOM.1;

/// A switch, its knob at rest, under the pointer and held, and the word beside it.
const TRACK: (f32, f32) = (40., 20.);
const KNOB: [(f32, f32); 3] = [(12., 12.), (14., 14.), (17., 14.)];
const KNOB_MARGIN: f32 = 3.;
const SWITCH_HEIGHT: f32 = 26.;
const SWITCH_MARGIN: f32 = 5.;
const SWITCH_GAP: f32 = 12.;
const SWITCH_RING: (f32, f32) = (7., focus::BAND);

const BUTTON_HEIGHT: f32 = 32.;
const BUTTON_PADDING: f32 = 11.;

const LINK_HEIGHT: f32 = 32.;
const LINK_PADDING: f32 = 12.;

/// A heading and the cards under it.
pub(crate) fn group(title: &'static str) -> Div {
    div()
        .flex_none()
        .mt(px(ABOVE_HEADING))
        .flex()
        .flex_col()
        .gap(px(BETWEEN))
        .child(
            div()
                .id(title)
                .role(Role::Heading)
                .aria_level(2)
                .aria_label(title)
                .ml(px(EDGE))
                .mb(px(BELOW_HEADING))
                .font(heading_font(title, false))
                .child(title),
        )
}

enum Mark {
    Glyph(Icon),
    Picture(AnyElement),
}

enum Content {
    Note(SharedString),
    Control(AnyElement),
    Links(Vec<AnyElement>),
}

impl Content {
    /// Whether it goes below the words in a card with this much room.
    fn wraps(&self, room: f32) -> bool {
        room < match self {
            Self::Control(_) => CONTROL_WRAP,
            Self::Note(_) => NOTE_WRAP,
            Self::Links(_) => LINKS_WRAP,
        }
    }
}

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

struct Press {
    role: Role,
    run: Run,
}

/// An icon, a name with a line about it, and what can be set or opened there.
pub(crate) struct Card {
    id: &'static str,
    title: &'static str,
    detail: Option<SharedString>,
    mark: Option<Mark>,
    content: Option<Content>,
    press: Option<Press>,
    enabled: bool,
}

impl Card {
    pub(crate) fn new(id: &'static str, title: &'static str) -> Self {
        Self {
            id,
            title,
            detail: None,
            mark: None,
            content: None,
            press: None,
            enabled: true,
        }
    }

    pub(crate) fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub(crate) fn glyph(mut self, glyph: Icon) -> Self {
        self.mark = Some(Mark::Glyph(glyph));
        self
    }

    /// A picture in colours of its own, as large as [`Self::PICTURE`].
    pub(crate) fn picture(mut self, picture: Option<impl IntoElement>) -> Self {
        self.mark = picture.map(|picture| Mark::Picture(picture.into_any_element()));
        self
    }

    pub(crate) const PICTURE: f32 = ICON;

    /// A few words at the end of the card, such as a version.
    pub(crate) fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.content = Some(Content::Note(note.into()));
        self
    }

    /// A control at the end of the card.
    pub(crate) fn control(mut self, control: impl IntoElement) -> Self {
        self.content = Some(Content::Control(control.into_any_element()));
        self
    }

    /// Some of [`Page::link`], the words of which begin or end where a control would.
    pub(crate) fn links(mut self, links: impl IntoIterator<Item = AnyElement>) -> Self {
        self.content = Some(Content::Links(links.into_iter().collect()));
        self
    }

    /// The whole card is a button or a link to somewhere outside of the page.
    pub(crate) fn opens(
        mut self,
        role: Role,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.press = Some(Press {
            role,
            run: Rc::new(run),
        });
        self
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// Where a card is, which decides its edges, its corners and its room.
enum Place {
    Alone,
    /// The card an expander shows its rows under. It says where it is, for its ring to be drawn
    /// over the rows.
    Header {
        open: bool,
        bounds: Rc<Cell<Bounds<Pixels>>>,
    },
    Row {
        first: bool,
        last: bool,
    },
}

/// Whether an expander is open, and since when.
pub(crate) struct Expansion {
    open: bool,
    since: Option<Instant>,
}

impl Expansion {
    pub(crate) fn new(open: bool) -> Self {
        Self { open, since: None }
    }

    pub(crate) fn toggle(&mut self) {
        self.open = !self.open;
        self.since = Some(Instant::now());
    }

    /// How much of the rows is behind the header, and whether they are on their way. There are
    /// none once a closed expander has taken them back.
    fn rows(&self, now: Instant, still: bool) -> Option<(f32, bool)> {
        let hidden = self
            .since
            .filter(|_| !still)
            .and_then(|since| motion::unrolled(now.saturating_duration_since(since), self.open));
        hidden
            .map(|hidden| (hidden, true))
            .or(self.open.then_some((0., false)))
    }
}

/// Everything on a page shares one viewport and one way through it with the keyboard.
pub(crate) struct Page<'a, E> {
    theme: Theme,
    focus: scroll_focus::Frame<'a>,
    window: &'a Window,
    cx: &'a Context<'a, E>,
    margin: f32,
    column: f32,
}

impl<'a, E: Render + 'static> Page<'a, E> {
    pub(crate) fn new(
        navigation: &'a scroll_focus::ScrollFocus,
        window: &'a Window,
        cx: &'a Context<'a, E>,
    ) -> Self {
        Self::with_column(COLUMN, navigation, window, cx)
    }

    pub(crate) fn for_welcome(
        navigation: &'a scroll_focus::ScrollFocus,
        window: &'a Window,
        cx: &'a Context<'a, E>,
    ) -> Self {
        Self::with_column(WELCOME_COLUMN, navigation, window, cx)
    }

    fn with_column(
        widest: f32,
        navigation: &'a scroll_focus::ScrollFocus,
        window: &'a Window,
        cx: &'a Context<'a, E>,
    ) -> Self {
        let room = f32::from(window.viewport_size().width);
        let margin = if room < NARROW { NARROW_MARGIN } else { MARGIN };
        Self {
            theme: Theme::for_window(window),
            focus: navigation.frame(window, cx),
            window,
            cx,
            margin,
            column: widest.min(room - 2. * margin),
        }
    }

    /// What all of a page's words have in common.
    fn sheet(&self, id: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .relative()
            .size_full()
            .font(control_font())
            .text_size(px(BODY.0))
            .line_height(px(BODY.1))
            .text_color(rgb(self.theme.text))
    }

    pub(crate) fn render(&self, title: &'static str, body: Div) -> Stateful<Div> {
        let scroll = self.focus.scroll();
        let content = div()
            .w_full()
            .max_w(px(COLUMN + 2. * self.margin))
            .mx_auto()
            .px(px(self.margin))
            .pt(px(ABOVE_TITLE))
            .pb(px(MARGIN))
            .flex()
            .flex_col()
            .child(
                self.title("settings-title", title)
                    .text_size(px(TITLE.0))
                    .line_height(px(TITLE.1)),
            )
            .child(body);
        let page = self
            .sheet("settings-page")
            .bg(rgb(self.theme.window))
            .child(grayscale_text(
                div()
                    .id("settings-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .child(content),
            ))
            .children(crate::scrollbar::thumb(scroll));
        scroll_focus::bind_page_keys(page, scroll)
    }

    fn title(&self, id: &'static str, title: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .role(Role::Heading)
            .aria_level(1)
            .aria_label(title)
            .font(heading_font(title, true))
            .child(title)
    }

    /// The key a control keeps its look under, and the look.
    fn look(&self, id: &'static str, enabled: bool) -> (u64, Look) {
        let key = motion::key("settings", (self.cx.entity_id(), id));
        let keyed = self.focus.holds(id) && motion::is_pressed(self.cx, self.keys(id));
        let look = if !enabled {
            Look::Rest
        } else if keyed || motion::is_pressed(self.cx, key) {
            // The pointer keeps what it holds. GPUI says it has left as soon as it moves then.
            Look::Held
        } else {
            motion::look(self.cx, key)
        };
        (key, look)
    }

    /// The one it is held under by Enter or Space.
    fn keys(&self, id: &'static str) -> u64 {
        motion::key("settings-keys", (self.cx.entity_id(), id))
    }

    /// Everything that makes something a control: a stop for the keyboard, the looks that follow
    /// the pointer and the keys, and the press itself.
    fn interactive(
        &self,
        control: Stateful<Div>,
        id: &'static str,
        enabled: bool,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        // One that is disabled for a while keeps its focus, for whoever pressed it with a key.
        let control = self.focus.bind(id, control);
        if !enabled {
            return control.a11y_synthetic_children(|builder| builder.parent_node().set_disabled());
        }
        let (key, _) = self.look(id, enabled);
        let keys = self.keys(id);
        let presses = |name: &str| matches!(name, "enter" | "space");
        // GPUI pairs keyboard presses and releases with the focused control.
        // Handling Enter on key down too can toggle a switch twice.
        let control = control
            .on_hover(motion::tracker(key, self.cx.weak_entity()))
            .on_key_down(self.cx.listener(move |_, event: &KeyDownEvent, _, cx| {
                let stroke = &event.keystroke;
                if presses(&stroke.key)
                    && !stroke.modifiers.modified()
                    && motion::set_pressed(cx, keys, true)
                {
                    cx.notify();
                }
            }))
            .on_key_up(self.cx.listener(move |_, event: &KeyUpEvent, _, cx| {
                if presses(&event.keystroke.key) && motion::set_pressed(cx, keys, false) {
                    cx.notify();
                }
            }))
            .on_click(move |_, window, cx| run(window, cx));
        motion::track_press(control, key, self.cx)
    }

    /// The keyboard's ring round a control, drawn over it and past its bounds.
    fn ring(&self, id: &'static str, radius: f32, reach: (f32, f32)) -> Option<AnyElement> {
        let theme = self.theme;
        self.focus.rings(id).then(|| {
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| focus::paint_ring(bounds, radius, reach, theme, window),
            )
            .absolute()
            .inset_0()
            .into_any_element()
        })
    }

    pub(crate) fn card(&self, card: Card) -> AnyElement {
        self.face(card, Place::Alone)
    }

    fn face(&self, card: Card, place: Place) -> AnyElement {
        let theme = self.theme;
        let Card {
            id,
            title,
            detail,
            mark,
            content,
            press,
            enabled,
        } = card;
        let header = matches!(place, Place::Header { .. });
        let (key, look) = self.look(id, enabled && press.is_some());
        let colors = theme.card(look, enabled);
        let room = self.column - if header { ROW_RIGHT } else { 0. };
        // The rows of an expander go by the same width as its header, to stay in line with it.
        let icons = self.column >= DROPS_ICON;
        let mark = mark.filter(|_| icons).map(|mark| {
            div()
                .flex_none()
                .size(px(ICON))
                .ml(px(ICON_ROOM.0))
                .mr(px(ICON_ROOM.1))
                .child(match mark {
                    Mark::Glyph(glyph) => icon(glyph, ICON, colors.ink),
                    // WinUI's opacity for a picture that is disabled.
                    Mark::Picture(picture) => div()
                        .when(!enabled, |picture| picture.opacity(0.4))
                        .child(picture)
                        .into_any_element(),
                })
        });
        let indent = mark
            .as_ref()
            .map_or(0., |_| ICON_ROOM.0 + ICON + ICON_ROOM.1);
        let wraps = content.as_ref().is_some_and(|content| content.wraps(room));
        let content = content.map(|content| match content {
            Content::Control(control) => control,
            Content::Note(note) => div()
                .id("note")
                .role(Role::Label)
                .aria_value(note.clone())
                .text_color(colors.detail)
                .child(note)
                .into_any_element(),
            Content::Links(links) => div()
                .mx(px(-LINK_PADDING))
                .flex()
                .flex_wrap()
                .children(links)
                .into_any_element(),
        });
        let words = div()
            .flex_1()
            .min_w_0()
            .when(!wraps, |words| words.mr(px(BESIDE)))
            .flex()
            .flex_col()
            .child(title)
            .children(detail.clone().map(|detail| {
                div()
                    .text_size(px(CAPTION.0))
                    .line_height(px(CAPTION.1))
                    .text_color(colors.detail)
                    .child(detail)
            }));
        let line = div().flex().items_center().children(mark).child(words);
        let body = div().flex_1().min_w_0().flex().flex_col();
        let body = match content {
            Some(content) if wraps => body.gap(px(BELOW)).child(line).child(
                div()
                    .ml(px(indent))
                    .flex()
                    .justify_start()
                    .child(div().min_w_0().child(content)),
            ),
            content => {
                body.child(line.children(content.map(|content| div().flex_none().child(content))))
            }
        };

        let plate = div()
            .id(id)
            .aria_label(title)
            .when_some(detail, |plate, detail| plate.aria_description(detail))
            .relative()
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .border_color(rgb(colors.edge))
            .text_color(colors.ink)
            .child(body);
        let plate = match &place {
            Place::Row { first, last } => plate
                .min_h(px(if *first {
                    ROW_HEIGHT - EDGE
                } else {
                    ROW_HEIGHT
                }))
                .py(px(ROW_PADDING))
                .pl(px(if icons { ROW_LEFT } else { PADDING }))
                .pr(px(if press.is_some() { PADDING } else { ROW_RIGHT }))
                // The edge of the header is the line over the first row.
                .when(!first, |plate| plate.border_t_1())
                .when(*last, |plate| plate.rounded_b(px(CORNER - EDGE)))
                .children(self.ring(id, CORNER, (0., 0.))),
            Place::Alone => plate
                .min_h(px(CARD_HEIGHT))
                .p(px(PADDING))
                .border_1()
                .rounded(px(CORNER))
                .children(self.ring(id, CORNER + focus::BAND, OUTSIDE)),
            Place::Header { open, bounds } => {
                let bounds = bounds.clone();
                plate
                    .min_h(px(CARD_HEIGHT))
                    .p(px(PADDING))
                    .pr(px(CHEVRON_ROOM.0))
                    .border_1()
                    .rounded(px(CORNER))
                    .when(*open, |plate| plate.rounded_b(px(0.)))
                    .child(
                        canvas(move |at, _, _| bounds.set(at), |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    )
                    .child(
                        div()
                            .flex_none()
                            .size(px(CHEVRON_BOX))
                            .mr(px(CHEVRON_ROOM.1))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(
                                if *open {
                                    Icon::SectionUp
                                } else {
                                    Icon::SectionOpen
                                },
                                CHEVRON,
                                colors.ink,
                            )),
                    )
            }
        };
        let plate = plate
            .when(press.is_some() && !header, |plate| {
                plate.child(div().flex_none().ml(px(ACTION_GAP)).child(icon(
                    Icon::ExternalLink,
                    ACTION,
                    colors.ink,
                )))
            })
            .when(!matches!(place, Place::Row { .. }), |plate| {
                let light = div()
                    .absolute()
                    .left(px(CORNER - EDGE))
                    .right(px(CORNER - EDGE))
                    .h(px(EDGE))
                    .bg(rgb(colors.lit));
                plate.child(if theme.dark() {
                    light.top(px(-EDGE))
                } else {
                    light.bottom(px(-EDGE))
                })
            });
        let plate = match (press, &place) {
            (None, _) => plate.role(Role::Group),
            (Some(Press { role, run }), Place::Header { open, .. }) => {
                // Windows asks only for the one that is not so yet.
                let (expand, collapse) = (run.clone(), run.clone());
                let plate = plate
                    .role(role)
                    .aria_expanded(*open)
                    .on_a11y_action(AccessibleAction::Expand, move |_, window, cx| {
                        expand(window, cx)
                    })
                    .on_a11y_action(AccessibleAction::Collapse, move |_, window, cx| {
                        collapse(window, cx)
                    });
                self.interactive(plate, id, enabled, move |window, cx| run(window, cx))
            }
            (Some(Press { role, run }), _) => {
                self.interactive(plate.role(role), id, enabled, move |window, cx| {
                    run(window, cx)
                })
            }
        };
        let fills =
            [Look::Rest, Look::Over, Look::Held].map(|look| rgb(theme.card(look, enabled).fill));
        motion::between_looks(plate, key, look, move |plate, at| {
            plate.bg(motion::mix(fills, at))
        })
    }

    /// A card that shows more of them under itself.
    pub(crate) fn expander(
        &self,
        header: Card,
        expansion: &Expansion,
        rows: impl IntoIterator<Item = Card>,
        toggle: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Div {
        let id = header.id;
        let open = expansion.open;
        let bounds = Rc::new(Cell::default());
        let place = Place::Header {
            open,
            bounds: bounds.clone(),
        };
        let theme = self.theme;
        let header = self.face(header.opens(Role::Button, toggle), place);
        let rows =
            expansion
                .rows(Instant::now(), self.cx.reduce_motion())
                .map(|(hidden, moving)| {
                    if moving {
                        self.window.request_animation_frame();
                    }
                    let rows: Vec<_> = rows.into_iter().collect();
                    let last = rows.len().saturating_sub(1);
                    let rows = rows.into_iter().enumerate().map(|(index, row)| {
                        self.face(
                            row,
                            Place::Row {
                                first: index == 0,
                                last: index == last,
                            },
                        )
                    });
                    motion::unroll(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .border_1()
                            .border_t_0()
                            .border_color(rgb(theme.card(Look::Rest, true).edge))
                            .rounded_b(px(CORNER))
                            .children(rows),
                        hidden,
                    )
                });
        div()
            .relative()
            .flex_none()
            .flex()
            .flex_col()
            .child(header)
            .children(rows)
            .children(self.focus.rings(id).then(|| {
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let radius = CORNER + focus::BAND;
                        focus::paint_ring(bounds.get(), radius, OUTSIDE, theme, window)
                    },
                )
                .absolute()
                .inset_0()
            }))
    }

    /// A switch with the word for how it stands before it.
    pub(crate) fn switch(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        enabled: bool,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let theme = self.theme;
        let (key, look) = self.look(id, enabled);
        let colors = theme.switch(on, look, enabled);
        let tracks =
            [Look::Rest, Look::Over, Look::Held].map(|look| theme.switch(on, look, enabled).track);
        let control = div()
            .id(id)
            .role(Role::Switch)
            .aria_label(label)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(SWITCH_GAP))
            .h(px(SWITCH_HEIGHT))
            .my(px(SWITCH_MARGIN))
            .text_color(theme.card(Look::Rest, enabled).ink)
            .child(if on { tr(Text::On) } else { tr(Text::Off) })
            .children(self.ring(id, CORNER + focus::BAND, SWITCH_RING));
        let control = self.interactive(control, id, enabled, run);
        motion::between_looks(control, key, look, move |control, at| {
            let (width, height) = knob(at);
            let left = if on {
                TRACK.0 - KNOB_MARGIN - width
            } else {
                KNOB_MARGIN
            };
            control.child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(TRACK.0))
                    .h(px(TRACK.1))
                    .rounded(px(TRACK.1 / 2.))
                    .border_1()
                    .border_color(colors.edge)
                    .bg(motion::mix(tracks, at))
                    .child(
                        div()
                            .absolute()
                            .left(px(left - EDGE))
                            .top(px((TRACK.1 - height) / 2. - EDGE))
                            .w(px(width))
                            .h(px(height))
                            .rounded(px(height / 2.))
                            .bg(colors.knob),
                    ),
            )
        })
    }

    /// WinUI's standard button.
    pub(crate) fn button(
        &self,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let theme = self.theme;
        let (key, look) = self.look(id, enabled);
        let colors = theme.button(look, enabled);
        let fills =
            [Look::Rest, Look::Over, Look::Held].map(|look| theme.button(look, enabled).fill);
        let control = div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(BUTTON_HEIGHT))
            .px(px(BUTTON_PADDING))
            .rounded(px(CORNER))
            .border_1()
            .border_color(colors.edge)
            .text_color(colors.ink)
            .child(label)
            .children(self.ring(id, CORNER + focus::BAND, OUTSIDE));
        let control = self.interactive(control, id, enabled, run);
        motion::between_looks(control, key, look, move |control, at| {
            control.bg(motion::mix(fills, at))
        })
    }

    pub(crate) fn link(
        &self,
        id: &'static str,
        label: &'static str,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let theme = self.theme;
        let (key, look) = self.look(id, true);
        // A contrast theme shows the pointer in the colour of the words alone.
        let strength = if theme.contrast() { 0. } else { 1. };
        let fills = [(false, 0.), (false, strength), (true, strength)].map(|(held, strength)| {
            let fill = theme.subtle(held);
            Rgba {
                a: fill.a * strength,
                ..fill
            }
        });
        let control = div()
            .id(id)
            .role(Role::Link)
            .aria_label(label)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .max_w_full()
            .min_h(px(LINK_HEIGHT))
            .px(px(LINK_PADDING))
            .rounded(px(CORNER))
            .text_color(theme.link(look))
            .child(label)
            .children(self.ring(id, CORNER + focus::BAND, (focus::BAND, focus::BAND)));
        let control = self.interactive(control, id, true, run);
        motion::between_looks(control, key, look, move |control, at| {
            control.bg(motion::mix(fills, at))
        })
    }

    /// What went wrong with the card above it.
    pub(crate) fn problem(&self, message: impl Into<SharedString>) -> AnyElement {
        let theme = self.theme;
        div()
            .id("settings-problem")
            .role(Role::Alert)
            .flex_none()
            .px(px(PADDING))
            .py(px(PADDING - ROW_PADDING / 2.))
            .rounded(px(CORNER))
            .border_1()
            .border_color(rgb(theme.card(Look::Rest, true).edge))
            .bg(rgb(theme.error_fill))
            .text_color(rgb(theme.error_text))
            .child(message.into())
            .into_any_element()
    }

    /// Keep a single primary action visible even when the options pane
    /// needs to scroll on a small display or with larger Windows text.
    pub(crate) fn welcome(
        &self,
        artwork: impl FnOnce(f32) -> Option<gpui::Img>,
        heading: &'static str,
        options: impl IntoIterator<Item = AnyElement>,
        hint: &'static str,
        primary: (&'static str, impl Fn(&mut Window, &mut App) + 'static),
    ) -> Stateful<Div> {
        let theme = self.theme;
        let scroll = self.focus.scroll();
        let compact = self.window.viewport_size().height < px(530.);
        let (button, proceed) = primary;
        let submit = self.accent_button("welcome-continue", button, proceed);
        let side = if compact { 36. } else { 80. };
        let intro = div().flex_none().flex().items_center().gap(px(12.));
        let intro = if compact {
            intro.justify_center().mb(px(12.))
        } else {
            intro.flex_col().mb(px(24.))
        };
        // In a window too narrow for one line the heading wraps, and the artwork keeps its size.
        let artwork = artwork(side).map(|image| image.flex_none());
        let intro = intro.children(artwork).child(
            self.title("welcome-title", heading)
                .min_w_0()
                .when(!compact, |title| title.max_w_full().text_center())
                .text_size(px(if compact { 23. } else { TITLE.0 }))
                .line_height(px(if compact { 30. } else { TITLE.1 })),
        );
        // Beside the button there has to be room for the hint. If not it scrolls with the options.
        let narrow = self.window.viewport_size().width < px(NARROW);
        let hint = div()
            .min_w_0()
            .text_size(px(CAPTION.0))
            .line_height(px(CAPTION.1))
            .text_color(theme.second_ink())
            .child(hint);
        let (below, beside) = if narrow {
            (Some(hint.flex_none().pt(px(BELOW))), None)
        } else {
            (None, Some(hint.flex_1()))
        };
        let body = div()
            .id("welcome-options")
            .flex()
            .flex_col()
            .gap(px(BETWEEN))
            .w_full()
            .min_h_0()
            .py(px(4.))
            .px(px(self.margin))
            .overflow_y_scroll()
            .track_scroll(scroll)
            .child(intro)
            .children(options)
            .children(below);
        let footer = div()
            .flex_none()
            .w_full()
            .px(px(self.margin))
            .pt(px(if compact { 8. } else { 16. }))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(16.))
            .children(beside)
            .child(submit);
        let page = self
            .sheet("welcome-page")
            .aria_label(heading)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .pb(px(if compact { 8. } else { 32. }))
            .child(grayscale_text(
                div()
                    .w_full()
                    .max_w(px(WELCOME_COLUMN + 2. * self.margin))
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .child(body)
                            .children(crate::scrollbar::thumb(scroll)),
                    )
                    .child(footer),
            ));
        scroll_focus::bind_page_keys(page, scroll)
    }

    /// The one button that goes on. It has the colours of a switch that is on.
    fn accent_button(
        &self,
        id: &'static str,
        label: &'static str,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let (key, look) = self.look(id, true);
        let colors = self.theme.switch(true, look, true);
        let theme = self.theme;
        let fills =
            [Look::Rest, Look::Over, Look::Held].map(|look| theme.switch(true, look, true).track);
        let control = div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .min_w(px(156.))
            .h(px(36.))
            .px(px(PADDING))
            .rounded(px(CORNER))
            .border_1()
            .border_color(colors.edge)
            .text_color(colors.knob)
            .font_weight(FontWeight::SEMIBOLD)
            .child(label)
            .child(icon(Icon::Forward, 14., colors.knob))
            .children(self.ring(id, CORNER + focus::BAND, OUTSIDE));
        let control = self.interactive(control, id, true, run);
        motion::between_looks(control, key, look, move |control, at| {
            control.bg(motion::mix(fills, at))
        })
    }
}

/// How far a ring goes past the inside of an edge.
const OUTSIDE: (f32, f32) = (focus::BAND + EDGE, focus::BAND + EDGE);

/// The knob of a switch on its way from one look to another.
fn knob(at: f32) -> (f32, f32) {
    let step = (at as usize).min(1);
    let (from, to, t) = (KNOB[step], KNOB[step + 1], (at - step as f32).clamp(0., 1.));
    (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn content_goes_below_the_words_as_a_card_narrows() {
        let note = Content::Note("Version 1".into());
        assert!(!note.wraps(476.) && note.wraps(475.));
        let links = Content::Links(Vec::new());
        assert!(!links.wraps(680.) && links.wraps(679.));
        // The words of the rows stand under those of the header.
        assert_eq!((ROW_LEFT, ROW_RIGHT), (58., 44.));
    }

    #[test]
    fn rows_stay_until_a_closing_expander_has_taken_them_back() {
        let mut expansion = Expansion::new(true);
        let now = Instant::now();
        assert_eq!(expansion.rows(now, false), Some((0., false)));
        expansion.toggle();
        let closed = expansion.since.unwrap();
        let after = |ms| closed + Duration::from_millis(ms);
        assert!(matches!(expansion.rows(after(80), false), Some((hidden, true)) if hidden > 0.5));
        assert_eq!(expansion.rows(after(200), false), None);
        expansion.toggle();
        let opened = expansion.since.unwrap();
        assert_eq!(expansion.rows(opened, false), Some((1., true)));
        assert_eq!(
            expansion.rows(opened + Duration::from_millis(400), false),
            Some((0., false))
        );
        // With animations off in Windows they are there, or gone, at once.
        assert_eq!(expansion.rows(opened, true), Some((0., false)));
        expansion.toggle();
        assert_eq!(expansion.rows(expansion.since.unwrap(), true), None);
    }

    #[test]
    fn a_knob_grows_under_the_pointer_and_widens_when_held() {
        assert_eq!(knob(0.), (12., 12.));
        assert_eq!(knob(0.5), (13., 13.));
        assert_eq!(knob(1.), (14., 14.));
        assert_eq!(knob(2.), (17., 14.));
        assert_eq!(knob(2.1), (17., 14.));
    }
}
