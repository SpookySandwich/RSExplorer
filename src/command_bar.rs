use crate::locale::{Text, tr};
use std::{cell::RefCell, ffi::OsStr, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, Context, Deferred, Div, Entity, FocusHandle, InteractiveElement,
    IntoElement, ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, img, prelude::FluentBuilder as _, px, rgb,
};

use crate::{
    app::{Command, RSExplorer},
    fluent::Theme,
    folder_views::FolderView,
    icons::{Icon, command_icon, icon},
    search::{DateSpan, Kind, SizeBand},
    shell::NewType,
    shell_icons::{IconKey, ShellIcons},
};

use crate::{button::Press, motion};

use super::bar_button;

#[path = "command_bar/menus.rs"]
mod menus;
#[path = "command_bar/overflow.rs"]
mod overflow;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Disclosure {
    New,
    Sort,
    View,
    /// What the page in view adds: Home's Filter and Gallery's Collection.
    Page(Text),
    /// Explorer's Search options, which only a search shows.
    Search,
    More,
}

impl Disclosure {
    const ALL: [Self; 6] = [
        Self::New,
        Self::Sort,
        Self::View,
        Self::Page(Text::Filter),
        Self::Search,
        Self::More,
    ];

    fn text(self) -> Text {
        match self {
            Self::Page(text) => text,
            Self::New => Text::New,
            Self::Sort => Text::Sort,
            Self::View => Text::View,
            Self::Search => Text::SearchOptions,
            Self::More => Text::MoreOptions,
        }
    }
    fn label(self) -> &'static str {
        tr(self.text())
    }
}

impl Disclosure {
    /// The slot a disclosure's trigger records its painted bounds in.
    fn slot(self) -> usize {
        match self {
            Self::New => 3,
            Self::Sort => 0,
            Self::View => 1,
            Self::More => 2,
            Self::Search => 4,
            Self::Page(_) => 5,
        }
    }
}

type TriggerRects = [Option<Bounds<Pixels>>; 6];

/// Background Shell notifications must never insert a command under an
/// open menu's pointer. Capture availability and the exact undo labels.
#[derive(Default)]
struct MoreState {
    history: crate::shell::commands::History,
}

struct DisclosureState {
    open: Option<Disclosure>,
    plan: RefCell<overflow::Plan>,
    options: Rc<MoreState>,
    /// Keep the overflow panel mounted while it slides out.
    closing: Option<(Disclosure, u64)>,
    /// Invalidate the previous close timer when the panel is reopened and closed again.
    close_generation: u64,
    controller: crate::flyout::Controller,
    desktop: Option<crate::flyout::Desktop>,
    _leaving: Option<[gpui::Subscription; 2]>,
    rects: Rc<RefCell<TriggerRects>>,
    new: FocusHandle,
    sort: FocusHandle,
    view: FocusHandle,
    page: FocusHandle,
    search: FocusHandle,
    more: FocusHandle,
    menu_focus: FocusHandle,
}

impl DisclosureState {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            open: None,
            plan: Default::default(),
            options: Default::default(),
            closing: None,
            close_generation: 0,
            controller: crate::flyout::Controller::default(),
            desktop: None,
            _leaving: None,
            rects: Rc::new(RefCell::new([None; 6])),
            new: crate::focus::tab_stop(cx),
            sort: crate::focus::tab_stop(cx),
            view: crate::focus::tab_stop(cx),
            page: crate::focus::tab_stop(cx),
            search: crate::focus::tab_stop(cx),
            more: crate::focus::tab_stop(cx),
            menu_focus: cx.focus_handle(),
        }
    }

    fn trigger(&self, disclosure: Disclosure) -> &FocusHandle {
        if !self.plan.borrow().on_bar(disclosure) {
            return &self.more;
        }
        match disclosure {
            Disclosure::New => &self.new,
            Disclosure::Sort => &self.sort,
            Disclosure::View => &self.view,
            Disclosure::Page(_) => &self.page,
            Disclosure::Search => &self.search,
            Disclosure::More => &self.more,
        }
    }

    fn toggle(
        &mut self,
        next: Disclosure,
        press: Press,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let last = press == Press::Last;
        if self.open == Some(next) && press != Press::Toggle {
            // From the button back among the rows.
            self.controller.open_from_keyboard(true, last);
            window.focus(&self.menu_focus, cx);
        } else if self.open == Some(next) {
            self.close(cx);
            window.focus(self.trigger(next), cx);
        } else {
            self.controller
                .open_from_keyboard(window.last_input_was_keyboard(), last);
            self.closing = None;
            self.open = Some(next);
            let slot = if self.plan.borrow().on_bar(next) {
                next.slot()
            } else {
                Disclosure::More.slot()
            };
            let button = self.rects.borrow()[slot].unwrap_or_default();
            self.desktop = Some(crate::flyout::Desktop::new(
                window,
                button.center(),
                crate::shell::capture::client_work_area(),
                cx,
            ));
            // A menu closes when its window moves or another one is used.
            self._leaving = Some([
                cx.observe_window_bounds(window, |state, _, cx| state.leave(cx)),
                cx.observe_window_activation(window, |state, window, cx| {
                    if !window.is_window_active() {
                        state.leave(cx);
                    }
                }),
            ]);
            window.focus(&self.menu_focus, cx);
        }
        cx.notify();
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        if self.open.is_some() {
            self.close(cx);
            cx.notify();
        }
    }

    /// Only the overflow panel slides back up. Other flyouts vanish on dismissal.
    fn close(&mut self, cx: &mut Context<Self>) {
        self.controller.reset(false);
        self._leaving = None;
        let Some(open) = self.open.take() else { return };
        if open != Disclosure::More || cx.reduce_motion() {
            self.desktop = None;
            return;
        }
        self.close_generation = self.close_generation.wrapping_add(1);
        let fade = self.close_generation;
        self.closing = Some((open, fade));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::POPUP_OUT).await;
            let _ = this.update(cx, |state, cx| {
                if state.closing.map(|(_, generation)| generation) == Some(fade) {
                    state.closing = None;
                    state.desktop = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// The key context of an open menu, which has the keys to itself.
const MENU_KEYS: &str = "RSExplorerFlyout";

fn disclosure_state(window: &mut Window, cx: &mut Context<RSExplorer>) -> Entity<DisclosureState> {
    window.use_keyed_state(("folder-disclosure", cx.entity_id()), cx, |_, cx| {
        DisclosureState::new(cx)
    })
}

pub(super) const HEIGHT: f32 = 47.;

/// The bar has what the tabs and the address row leave of the frame, which is rounded as a whole.
pub(super) fn height(scale: f32) -> f32 {
    use crate::text_mode::laid_out;
    laid_out(crate::tabs::TOP_HEIGHT, scale)
        - crate::tabs::strip_height(scale)
        - laid_out(crate::view::navigation_bar::HEIGHT, scale)
}

pub(super) fn folder_header(
    app: &RSExplorer,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Div {
    let theme = Theme::for_window(window);
    let scale = window.scale_factor();
    let state = disclosure_state(window, cx);
    let before = state.read(cx).plan.borrow().clone();
    let plan = overflow::Plan::for_window(app, &before, window, cx);
    for which in Disclosure::ALL {
        if !plan.on_bar(which) {
            state.read(cx).rects.borrow_mut()[which.slot()] = None;
        }
    }
    let files = overflow::file_items(app);
    let commands: Vec<_> = plan
        .visible()
        .iter()
        .map(|&slot| command(app, slot, &files, &state, theme, window, cx))
        .collect();
    *state.read(cx).plan.borrow_mut() = plan;
    let more = disclosure_trigger(
        Disclosure::More,
        tr(Text::MoreOptions),
        icon(Icon::AddressMore, 20., rgb(theme.text)).into_any_element(),
        true,
        &state,
        theme,
        window,
        cx,
    );

    div()
        .flex()
        .flex_col()
        .flex_none()
        .min_w_0()
        .pl(px(crate::command_bar::START))
        .pr(px(overflow::END))
        .font(crate::text_mode::control_font())
        .text_size(px(crate::text_mode::CAPTION_SIZE))
        .bg(rgb(theme.surface))
        .border_b_1()
        .border_color(rgb(theme.border))
        .child(
            app.sections
                .commands
                .bind(
                    div()
                        .flex()
                        .min_w_0()
                        .h(px(height(scale) - crate::text_mode::laid_out(1., scale)))
                        .items_start()
                        .pl(px(crate::command_bar::START))
                        .gap(px(0.))
                        .id("folder-commands")
                        .role(Role::Toolbar)
                        .key_context("RSExplorerCommands"),
                )
                .children(commands)
                .child(more)
                // Explorer keeps its Details toggle at the far right of the command bar, with
                // no rule before it.
                .child(div().flex_1())
                .child(details_toggle(app, theme, window, cx)),
        )
}

/// What stands in one slot of the bar.
fn command(
    app: &RSExplorer,
    slot: overflow::Slot,
    files: &[overflow::FileItem],
    state: &Entity<DisclosureState>,
    theme: Theme,
    window: &Window,
    cx: &Context<RSExplorer>,
) -> AnyElement {
    use overflow::Slot;
    match slot {
        Slot::Rule(after) => command_rule(after, theme).into_any_element(),
        Slot::New => {
            let enabled = can_make_new(app);
            disclosure_trigger(
                Disclosure::New,
                tr(Text::NewTip),
                menu_glyph(Icon::MenuNew, enabled, theme),
                enabled,
                state,
                theme,
                window,
                cx,
            )
        }
        Slot::File(index) => {
            let item = &files[index];
            bar_button(
                item.id,
                item.name,
                item.key,
                item.icon,
                crate::command_bar::ICON,
                crate::command_bar::GLYPH,
                item.available(app, cx),
                item.command.clone(),
                theme,
                cx,
            )
        }
        Slot::Sort => {
            let enabled = app.current_sort(cx).is_some();
            disclosure_trigger(
                Disclosure::Sort,
                tr(Text::SortTip),
                menu_glyph(Icon::Sort, enabled, theme),
                enabled,
                state,
                theme,
                window,
                cx,
            )
        }
        Slot::View => disclosure_trigger(
            Disclosure::View,
            tr(Text::ViewTip),
            menu_glyph(app.current_view(cx).symbol(), true, theme),
            true,
            state,
            theme,
            window,
            cx,
        ),
        Slot::Page(index) if app.page.as_ref().is_some_and(|p| p.bar(cx)[index].menu) => {
            let Some((text, glyph)) = crate::page::menu_command(app, cx) else {
                return div().into_any_element();
            };
            disclosure_trigger(
                Disclosure::Page(text),
                tr(text),
                command_icon(glyph, 16., true, theme),
                true,
                state,
                theme,
                window,
                cx,
            )
        }
        Slot::Page(index) => crate::page::command(app, index, theme, window, cx),
        Slot::SearchOptions => disclosure_trigger(
            Disclosure::Search,
            tr(Text::SearchOptionsTip),
            command_icon(Icon::SearchOptions, 16., true, theme),
            true,
            state,
            theme,
            window,
            cx,
        ),
        Slot::CloseSearch => crate::button::Bar::named(
            "close-search",
            tr(Text::CloseSearch),
            crate::command_bar::label_width(tr(Text::CloseSearch), window),
            crate::command_bar::FAR,
        )
        .tip(tr(Text::CloseSearchTip))
        .render(
            command_icon(Icon::CloseSearch, 16., true, theme),
            true,
            theme,
            cx,
            cx.listener(|app, _, window, cx| app.dispatch(Command::ClearSearch, window, cx)),
        ),
        Slot::Extra(item) => crate::button::Bar::named(
            item.id,
            item.action.label(),
            crate::command_bar::label_width(item.action.label(), window),
            crate::command_bar::FAR,
        )
        .render(
            menu_glyph(item.icon, true, theme),
            true,
            theme,
            cx,
            cx.listener(move |app, _, window, cx| app.dispatch(item.action.command(), window, cx)),
        ),
    }
}

fn can_make_new(app: &RSExplorer) -> bool {
    app.new_destination().is_some()
}

struct PaneToggle {
    text: Text,
    tip: Text,
    shortcut: &'static str,
    glyph: Icon,
    command: Command,
}

/// The last pane requested in View is the one the command bar toggles.
fn pane_toggle(app: &RSExplorer) -> PaneToggle {
    if app.layout.preview_button() {
        PaneToggle {
            text: Text::Preview,
            tip: Text::PreviewPaneTip,
            shortcut: "Alt+P",
            glyph: Icon::MenuPreviewPane,
            command: Command::TogglePreview,
        }
    } else {
        PaneToggle {
            text: Text::Details,
            tip: Text::DetailsPaneTip,
            shortcut: "Alt+Shift+P",
            glyph: Icon::MenuDetailsPane,
            command: Command::ToggleDetails,
        }
    }
}

fn details_toggle(
    app: &RSExplorer,
    theme: Theme,
    window: &Window,
    cx: &Context<RSExplorer>,
) -> AnyElement {
    let toggle = pane_toggle(app);
    crate::button::Bar::named(
        "details-pane-toggle",
        tr(toggle.text),
        crate::command_bar::label_width(tr(toggle.text), window),
        0.,
    )
    .track_focus(&app.sections.commands.trailing)
    .toggle(
        app.layout.side != crate::prefs::Side::Closed,
        tr(toggle.tip),
        toggle.shortcut,
    )
    .render(
        menu_glyph(toggle.glyph, true, theme),
        true,
        theme,
        cx,
        cx.listener(move |app, _, window, cx| app.dispatch(toggle.command.clone(), window, cx)),
    )
}

const DATE_CHOICES: [(DateSpan, Text); 8] = [
    (DateSpan::Today, Text::Today),
    (DateSpan::Yesterday, Text::Yesterday),
    (DateSpan::ThisWeek, Text::ThisWeek),
    (DateSpan::LastWeek, Text::LastWeek),
    (DateSpan::ThisMonth, Text::ThisMonth),
    (DateSpan::LastMonth, Text::LastMonth),
    (DateSpan::ThisYear, Text::ThisYear),
    (DateSpan::LastYear, Text::LastYear),
];

/// Explorer's Kind list, in its order.
const KIND_CHOICES: [(Kind, Text); 23] = [
    (Kind::Calendar, Text::Calendar),
    (Kind::Communication, Text::Communication),
    (Kind::Contact, Text::Contact),
    (Kind::Document, Text::Document),
    (Kind::Email, Text::Email),
    (Kind::Feed, Text::Feed),
    (Kind::Folder, Text::Folder),
    (Kind::Game, Text::Game),
    (Kind::InstantMessage, Text::InstantMessage),
    (Kind::Journal, Text::Journal),
    (Kind::Link, Text::Link),
    (Kind::Movie, Text::Movie),
    (Kind::Music, Text::Music),
    (Kind::Note, Text::Note),
    (Kind::Picture, Text::Picture),
    (Kind::Playlist, Text::Playlist),
    (Kind::Program, Text::Program),
    (Kind::RecordedTv, Text::RecordedTv),
    (Kind::SearchFolder, Text::SavedSearch),
    (Kind::Task, Text::Task),
    (Kind::Video, Text::Video),
    (Kind::WebHistory, Text::WebHistory),
    (Kind::Other, Text::UnknownKind),
];

#[allow(clippy::too_many_arguments)]
fn disclosure_trigger(
    disclosure: Disclosure,
    description: impl Into<SharedString>,
    glyph: AnyElement,
    enabled: bool,
    state: &Entity<DisclosureState>,
    theme: Theme,
    window: &Window,
    cx: &Context<RSExplorer>,
) -> AnyElement {
    use crate::command_bar::{FAR, NEAR, label_width};
    let (id, margin) = match disclosure {
        Disclosure::New => ("new-folder", NEAR),
        Disclosure::Sort => ("sort", NEAR),
        Disclosure::View => ("view", NEAR),
        Disclosure::Page(_) => ("page-menu", NEAR),
        Disclosure::Search => ("search-options", FAR),
        Disclosure::More => ("more-commands", 0.),
    };
    let open = state.read(cx).open == Some(disclosure);
    let button = crate::button::DropButton {
        id,
        label: if open && disclosure == Disclosure::More {
            tr(Text::LessAppBar)
        } else {
            disclosure.label()
        },
        show_label: disclosure != Disclosure::More,
        description: description.into(),
        margin,
        word: label_width(disclosure.label(), window),
        shortcut: if disclosure == Disclosure::New {
            "Ctrl+Shift+N"
        } else {
            ""
        },
    };
    let rects = state.read(cx).rects.clone();
    let current = state.read(cx);
    let focus = current.trigger(disclosure);
    let state = state.clone();
    let source = cx.weak_entity();
    let trigger = button.render(
        glyph,
        enabled,
        open,
        focus,
        theme,
        cx,
        move |press, window, cx| {
            state.update(cx, |state, cx| {
                if disclosure == Disclosure::More
                    && state.open != Some(Disclosure::More)
                    && let Some(app) = source.upgrade()
                {
                    state.options = Rc::new(MoreState {
                        history: app.read(cx).history(cx).clone(),
                    });
                }
                state.toggle(disclosure, press, window, cx)
            })
        },
    );
    div()
        .flex_none()
        // The keyboard can be on the button while its menu shows. The keys are the menu's then.
        .when(open, |button| button.key_context(MENU_KEYS))
        .on_children_prepainted(move |bounds, _, _| {
            rects.borrow_mut()[disclosure.slot()] = bounds.first().copied();
        })
        .child(trigger)
        .into_any_element()
}

fn menu_glyph(symbol: Icon, enabled: bool, theme: Theme) -> AnyElement {
    command_icon(symbol, 16., enabled, theme)
}

pub(super) fn disclosure_popup(
    app: &RSExplorer,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Option<Deferred> {
    let state = disclosure_state(window, cx);
    disclosure_menu(app, state, window, cx)
}

/// Draws the open menu, in the window of the command bar or in one of its own.
fn disclosure_menu(
    app: &RSExplorer,
    state: Entity<DisclosureState>,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Option<Deferred> {
    use crate::flyout::{Dismiss, Placement};
    let theme = Theme::for_window(window);
    let current = state.read(cx);
    let (open, fade) = match (current.open, current.closing) {
        (Some(open), _) => (open, None),
        (None, Some((closing, generation))) => (closing, Some(generation)),
        (None, None) => return None,
    };
    let plan = current.plan.borrow().clone();
    let slot = if plan.on_bar(open) {
        open.slot()
    } else {
        Disclosure::More.slot()
    };
    let rects = *current.rects.borrow();
    let mut trigger = rects[slot]?;
    // The menu is a whole number of points under the bar, whatever the slot is rounded to.
    trigger.size.height = px(crate::command_bar::SLOT_HEIGHT);
    if open == Disclosure::New {
        // From the edge of the button, not of the room round it.
        trigger.origin.x += px(crate::text_mode::laid_out(
            crate::command_bar::NEAR,
            window.scale_factor(),
        ));
    }
    let desktop = current.desktop.clone()?;
    let focus = current.menu_focus.clone();
    let controller = current.controller.clone();
    let placement = if slot == Disclosure::More.slot() {
        Placement::BelowEnd
    } else if open == Disclosure::New {
        Placement::BelowLeft
    } else {
        Placement::Below
    };
    let animation = match fade {
        Some(id) => gpui::ElementId::NamedInteger("flyout-out".into(), id),
        None => gpui::ElementId::NamedInteger("flyout-in".into(), open.slot() as u64),
    };
    let options = current.options.clone();
    let view = cx.weak_entity();
    let menu_focus = focus.clone();
    let choosing = state.clone();
    let choose = move |result, window: &mut Window, cx: &mut App| {
        let state = &choosing;
        if state.read(cx).open != Some(open) {
            return;
        }
        let trigger = state.read(cx).trigger(open).clone();
        if matches!(&result, Err(Dismiss::Button)) {
            window.focus(&trigger, cx);
            return;
        }
        state.update(cx, |state, cx| {
            state.close(cx);
            cx.notify();
        });
        // Tab closes the menu too, and stays on the button.
        if matches!(&result, Err(Dismiss::Tab(_) | Dismiss::Keyboard)) {
            window.focus(&trigger, cx);
        } else {
            let _ = view.update(cx, |app, cx| {
                if focus.is_focused(window) {
                    window.focus(&app.focus_handle(cx), cx);
                }
                if let Ok(action) = result {
                    app.dispatch(action, window, cx);
                }
            });
        }
    };
    let choose = Rc::new(choose);
    let proxy = {
        let (desktop, menu_focus, choose) = (desktop.clone(), menu_focus.clone(), choose.clone());
        move |cx: &mut App| {
            if fade.is_some() {
                return desktop.watch(cx, |_, _| {});
            }
            desktop.proxy(&menu_focus, MENU_KEYS, cx, move |window, cx| {
                // A press on a button of the bar is that button's own.
                let pointer = window.mouse_position();
                if !rects.iter().flatten().any(|rect| rect.contains(&pointer)) {
                    choose(Err(Dismiss::Outside), window, cx);
                }
            })
        }
    };
    if desktop.away(window) {
        return Some(proxy(cx));
    }
    let menu = menus::model(open, app, &plan, &options, theme, window, cx)?.on_desktop(&desktop);
    let content = controller.show(
        menu,
        trigger,
        placement,
        desktop.key_target(window, &menu_focus),
        MENU_KEYS,
        animation,
        fade.is_some(),
        rects.into_iter().flatten().collect(),
        window,
        cx,
        desktop.dispatch(move |result, window, cx| choose(result, window, cx)),
    );
    let (view, state) = (cx.weak_entity(), state.downgrade());
    let draw = move |window: &mut Window, cx: &mut App| {
        let state = state.upgrade()?;
        view.update(cx, |app, cx| disclosure_menu(app, state, window, cx))
            .ok()
            .flatten()
    };
    Some(desktop.settle(content, window, cx, controller.hovering(), draw, proxy))
}

pub(crate) fn new_item_types(app: &RSExplorer) -> Vec<NewType> {
    if app.in_libraries() {
        return vec![NewType::Library];
    }
    std::iter::once(NewType::Folder)
        .chain(app.new_types.iter().flat_map(|types| types.iter().cloned()))
        .collect()
}

/// The icon the Shell draws for one item type, which the New menu asks for by extension at
/// the menu's 16 points. A registration that names an icon of its own, as Shortcut's does, is
/// drawn with that one.
pub(crate) fn new_type_icon(kind: &NewType, scale: f32) -> IconKey {
    let size = crate::shell_icons::IconSize::new(16., scale);
    match (kind.icon(), kind.extension()) {
        (Some(resource), _) => IconKey::resource(resource, size),
        (None, Some(extension)) => IconKey::for_extension(OsStr::new(extension), size),
        (None, None) => IconKey::folder(size),
    }
}

/// The rule Explorer draws between command groups, in the middle of a slot of its own.
fn command_rule(after: f32, theme: Theme) -> Div {
    use crate::command_bar::{RULE, RULE_HEIGHT, RULE_MARGIN, RULE_TOP};
    div()
        .flex_none()
        .w(px(RULE))
        .h(px(RULE_HEIGHT))
        .mt(px(RULE_TOP))
        .ml(px(RULE_MARGIN))
        .mr(px(after))
        .rounded(px(RULE / 2.))
        .bg(rgb(theme.divider))
}
