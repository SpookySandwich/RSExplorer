//! Presentation and input for the tab strip and native window buttons.

use crate::locale::{Text, tr, trf};
use gpui::{
    AnimationExt as _, AnyElement, App, ClickEvent, Context, Div, ElementId, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Role, ScrollEvent, SharedString, SpringAnimation,
    SpringPlayback, Stateful, StatefulInteractiveElement, Styled, Window, WindowControlArea, div,
    img, point, prelude::FluentBuilder as _, px, rgb,
};

use crate::{
    dragdrop,
    fluent::Theme,
    focus,
    icons::{Icon, icon},
    motion::{self, Look},
    shell_icons::{IconKey, IconState, ShellIcons},
    tab_view::Part,
    text_mode::centred,
    view::tooltip,
    volumes::Volumes,
    windows_ui,
};

use super::{
    Tab, Workspace,
    strip::{self, Strip},
};

/// The magnifier of a search.
const SEARCH_ICON: &str = r"%SystemRoot%\System32\imageres.dll,-177";

struct TabLabel {
    title: SharedString,
    bitmap: Option<std::sync::Arc<gpui::RenderImage>>,
    settings: bool,
    progress: Option<AnyElement>,
}

impl TabLabel {
    fn contents(self, selected: bool, held: bool, theme: Theme) -> Div {
        // Selection adds one point of breathing room on both sides of the label.
        let weight = if selected {
            gpui::FontWeight::SEMIBOLD
        } else {
            gpui::FontWeight::NORMAL
        };
        let title = div()
            .flex_1()
            .min_w_0()
            .whitespace_nowrap()
            .overflow_hidden()
            .font_weight(weight)
            .text_color(match (selected, held) {
                (true, _) => rgb(theme.text),
                (false, false) => theme.second_ink(),
                (false, true) => theme.third_ink(),
            })
            .text_size(px(12.))
            .line_height(px(16.))
            .child(self.title);
        div()
            .flex()
            .flex_1()
            .items_center()
            .min_w_0()
            .h_full()
            .gap(px(if self.progress.is_some() { 8. } else { 10. }))
            .pl(px(if selected { 8. } else { 9. }))
            .pr(px(4.))
            .child(
                div()
                    .flex_none()
                    .size(px(16.))
                    .children(
                        self.bitmap
                            .filter(|_| self.progress.is_none())
                            .map(|image| img(image).size(px(16.))),
                    )
                    .children(self.progress)
                    .children(
                        self.settings
                            .then(|| icon(Icon::Settings, 16., rgb(theme.text))),
                    ),
            )
            .child(title)
    }
}

fn scroll_glyph(glyph: &'static str, size: f32, color: u32) -> Div {
    div()
        .font_family(crate::shell::artwork::symbol_font())
        .text_size(px(size))
        .line_height(px(size))
        .text_color(rgb(color))
        .child(glyph)
}

fn track_hover<T: Copy + PartialEq>(current: &mut Option<T>, item: T, hovered: bool) -> bool {
    let previous = *current;
    if hovered {
        *current = Some(item);
    } else if *current == Some(item) {
        *current = None;
    }
    *current != previous
}

impl Workspace {
    pub(super) fn welcome_caption(
        &mut self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.window_title != tr(Text::WelcomeTitle) {
            self.window_title = tr(Text::WelcomeTitle).into();
            window.set_window_title(&self.window_title);
        }
        div()
            .flex()
            .flex_none()
            .h(px(strip::CAPTION_HEIGHT))
            .child(drag_zone("welcome-drag", cx).flex_1().h_full())
            .child(window_controls(theme, self.hovered_caption, window, cx))
    }

    pub(super) fn tab_strip(
        &mut self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // A tab of another window has a place in the strip while it is held over it.
        let guests = usize::from(self.guest.is_some());
        let strip = Strip::new(
            window.viewport_size().width.into(),
            self.tabs.len() + guests,
            window.scale_factor(),
        );
        let count_changed = strip.count != self.strip.count;
        // The strip starts over when it begins to scroll. While it does, a resize leaves it
        // where it is.
        let starts = strip.overflow && !self.strip.overflow;
        if count_changed || starts || self.reveal_active {
            self.scroll = strip.reveal(self.active, self.scroll);
            self.reveal_active = false;
        } else {
            // Resize the viewport without treating it as a fresh tab selection.
            self.scroll = self.scroll.min(strip.max_scroll());
        }
        if let Some(part) = self.tab_view.focus_change(self.active, window)
            && let Some(index) = part.index()
        {
            self.scroll = strip.focus(
                index,
                matches!(part, Part::Close(_)),
                index == self.active,
                self.scroll,
            );
        }
        self.strip = strip;
        self.drag_scroll(window, cx);

        let tab_top = strip::tab_top(window);
        let strip_height = strip::height(window);
        let carried = self
            .tab_drag
            .as_ref()
            .map(|carry| carry.tab)
            .filter(|tab| tab.lifted());
        let guest = self.guest.and_then(|guest| guest.settled);
        let shift = |index: usize| match (carried, guest) {
            (Some(tab), _) => tab.shift(index) * strip.width,
            (None, Some(place)) if index >= place => strip.width,
            _ => 0.,
        };
        let moving = carried.is_some() || self.guest.is_some();
        let slide = |shift: f32| {
            SpringAnimation::new(strip::SLIDE)
                .to(px(shift))
                .from(px(0.))
                .with_epsilon(0.25)
                .playback(if moving {
                    SpringPlayback::Running
                } else {
                    SpringPlayback::Completed
                })
        };
        let volumes = Volumes::shared(cx);
        let title = self.tabs[self.active].title(volumes.read(cx), cx);
        if count_changed || self.window_title != title {
            self.window_title = title;
            let title = &self.window_title;
            let caption = match self.tabs.len() {
                1 => trf(Text::WindowTitle, &[&title]),
                2 => trf(Text::WindowTitleTwoTabs, &[&title]),
                n => trf(Text::WindowTitleTabs, &[&title, &(n - 1)]),
            };
            window.set_window_title(&caption);
        }

        // A hidden saved tab must not force a shell icon lookup for every
        // old network or removable path when restoring a session.
        let focus = self
            .tab_view
            .focused(self.active, window)
            .and_then(Part::index);
        let count = self.tabs.len();
        let slots = strip
            .slots(self.scroll, self.active, focus)
            .filter(move |&index| index < count);
        let raster = crate::shell_icons::IconSize::new(16., window.scale_factor());
        let keys: Vec<_> = slots
            .clone()
            .map(|index| &self.tabs[index])
            .filter(|tab| !tab.is_settings())
            .map(|tab| match tab {
                Tab::Folder(folder) if folder.magnified => IconKey::resource(SEARCH_ICON, raster),
                _ => IconKey::destination(tab.path(), raster),
            })
            .collect();
        let mut icons = ShellIcons::visible(&keys, window.window_handle(), cx).into_iter();
        let mut row = div().relative().size_full();
        for index in slots {
            let settings = self.tabs[index].is_settings();
            let bitmap = if settings {
                None
            } else {
                icons.next().and_then(IconState::ready)
            };
            // The place of a carried tab is empty. The card at the pointer shows it.
            if carried.is_some_and(|tab| tab.source == index) {
                continue;
            }
            let slot = div()
                .absolute()
                .top_0()
                .left(px(strip.tab_x(index, self.scroll) - strip.left))
                .w(px(strip.width))
                .h_full();
            let id = self.tabs[index].id();
            let progress = matches!(&self.tabs[index], Tab::Folder(tab) if tab.busy);
            let label = TabLabel {
                title: if index == self.active {
                    self.window_title.clone()
                } else {
                    self.tabs[index].title(volumes.read(cx), cx)
                },
                bitmap,
                settings,
                progress: progress.then(|| {
                    crate::progress_ring::small(rgb(theme.field_accent()), window, cx)
                        .into_any_element()
                }),
            };
            let ringed = index != self.active
                && window.last_input_was_keyboard()
                && self.tab_view.focused(self.active, window) == Some(Part::Tab(index));
            let tab = self.tab_item(index, label, theme, moving, ringed, cx);
            let child = div()
                .relative()
                .size_full()
                .when(carried.is_some(), |tab| tab.opacity(strip::ASIDE))
                .child(tab)
                .with_spring(
                    ElementId::NamedInteger("tab-gap".into(), id.as_u64()),
                    slide(shift(index)),
                    |child, shift| child.left(shift),
                );
            row = row.child(slot.child(child));
        }
        let tabs = div()
            .id("rsexplorer-tabs")
            .role(Role::TabList)
            .flex()
            .relative()
            .flex_none()
            .w(px(strip.viewport))
            .h(px(strip::TAB_HEIGHT))
            .overflow_hidden()
            .on_scroll(cx.listener(|workspace, event: &ScrollEvent, _, cx| {
                if !workspace.strip.overflow {
                    return;
                }
                let delta = event.delta.pixel_delta(px(workspace.strip.width / 3.));
                let step = if delta.x.abs() > delta.y.abs() {
                    delta.x
                } else {
                    delta.y
                };
                workspace.scroll_by(-f32::from(step), cx);
                cx.stop_propagation();
            }))
            .child(row);
        let add = motion::key("tab-button", "new-tab");
        let add_look = motion::look(cx, add);
        let plus = tab_button("new-tab", tr(Text::AddNewTab))
            .track_focus(&self.tab_view.add)
            .aria_keyshortcuts("Ctrl+T")
            .w(px(strip::NEW_TAB_WIDTH))
            .h(px(strip::CLOSE_HEIGHT))
            .ml(px(strip::NEW_TAB_GAP))
            .mt(px(strip::NEW_TAB_TOP))
            .focus_visible(focus::around(
                theme,
                focus::Slot {
                    width: strip::NEW_TAB_WIDTH,
                    height: strip::CLOSE_HEIGHT,
                    top: strip::NEW_TAB_TOP,
                    left: strip::NEW_TAB_GAP,
                    right: 0.,
                },
            ))
            .child(centred(icon(Icon::Add, 12., glyph_ink(add_look, theme))))
            .tooltip(|_, cx| tooltip(tr(Text::AddNewTabTip), "", cx))
            .on_hover(motion::tracker(add, cx.weak_entity()))
            .on_click(cx.listener(|workspace, _, window, cx| workspace.new_tab(window, cx)));

        let active_x = strip.tab_x(self.active, self.scroll);
        let visible = carried.is_none_or(|tab| tab.source != self.active)
            && active_x >= strip.left - 0.1
            && active_x + strip.width <= strip.left + strip.viewport + 0.1;
        let corners = visible.then(|| {
            div()
                .absolute()
                .size_full()
                .when(carried.is_some(), |feet| feet.opacity(strip::ASIDE))
                .child(strip::shoulders(
                    active_x,
                    strip.width,
                    theme.navigation_fill(),
                ))
                .with_spring(
                    ElementId::NamedInteger(
                        "tab-feet".into(),
                        self.tabs[self.active].id().as_u64(),
                    ),
                    slide(shift(self.active)),
                    |feet, shift| feet.left(shift),
                )
        });
        let outline = (visible && !moving)
            .then(|| {
                self.tab_view.selection_outline(
                    active_x,
                    tab_top,
                    strip.width,
                    strip::TAB_HEIGHT,
                    theme,
                    window,
                )
            })
            .flatten();
        let chrome = div()
            .id("rsexplorer-tab-strip")
            // GPUI otherwise moves focus on every mouse button before a
            // context menu can remember the pane to restore after Escape.
            .capture_any_mouse_down(|_, window, _| window.prevent_default())
            .relative()
            .track_focus(&self.tab_view.scope)
            .on_key_down(cx.listener(Self::strip_key))
            .tab_group()
            .flex()
            .flex_shrink_0()
            .items_start()
            .h(px(strip_height))
            .font(crate::text_mode::control_font())
            .text_size(px(12.))
            .text_color(rgb(theme.text))
            // Keep a draggable caption even when the overflowing strip uses
            // the entire row. The top gap matters most while maximized.
            .child(
                drag_zone("above-tabs", cx)
                    .absolute()
                    .top_0()
                    .left_0()
                    .right(px(strip::CAPTION_BUTTONS))
                    .h(px(tab_top)),
            )
            .child(
                drag_zone("below-caption-buttons", cx)
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .w(px(strip::CAPTION_BUTTONS))
                    .h(px((strip_height - strip::CAPTION_HEIGHT).max(0.))),
            )
            .child(
                drag_zone("before-tabs", cx)
                    .flex_none()
                    .w(px(strip::inset(window.scale_factor())))
                    .h_full(),
            )
            .child(
                div()
                    .id("rsexplorer-tab-strip-inner")
                    .flex()
                    .flex_none()
                    .items_start()
                    .pt(px(tab_top))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .when_some(strip.clip, |list, clip| list.w(px(clip)).overflow_hidden())
                            .children(strip.overflow.then(|| self.scroll_button(false, theme, cx)))
                            .child(tabs)
                            .children(strip.overflow.then(|| self.scroll_button(true, theme, cx))),
                    )
                    .child(motion::subtle(
                        motion::track_press(plus, add, cx),
                        add,
                        add_look,
                        theme,
                        false,
                    )),
            )
            .children(corners)
            .children(outline)
            .child(nowhere(drag_zone("titlebar-drag", cx)).flex_1().h_full())
            // The window's own buttons stay in their corner, over whatever a small window
            // leaves no room for.
            .child(div().w(px(strip::CAPTION_BUTTONS)).min_w_0())
            .child(
                nowhere(window_controls(theme, self.hovered_caption, window, cx))
                    .absolute()
                    .top_0()
                    .right_0(),
            );
        if windows_ui::mica_alt_enabled(window, cx) {
            chrome
        } else {
            chrome.bg(rgb(theme.window))
        }
    }

    /// What the pointer carries of a tab: the tab by itself, with all its corners round.
    pub(super) fn card(
        &self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyElement + use<> {
        let theme = Theme::navigation(window, cx);
        let tab = &self.tabs[index];
        let raster = crate::shell_icons::IconSize::new(16., window.scale_factor());
        let key = match tab {
            Tab::Folder(folder) if folder.magnified => IconKey::resource(SEARCH_ICON, raster),
            _ => IconKey::destination(tab.path(), raster),
        };
        let settings = tab.is_settings();
        let bitmap = (!settings)
            .then(|| ShellIcons::visible(&[key], window.window_handle(), cx).pop())
            .flatten()
            .and_then(IconState::ready);
        let title = tab.title(Volumes::shared(cx).read(cx), cx);
        let selected = index == self.active;
        move |_, _| {
            let label = TabLabel {
                title: title.clone(),
                bitmap: bitmap.clone(),
                settings,
                progress: None,
            };
            let close = icon(Icon::SearchClear, strip::DISMISS_SIZE, rgb(theme.text));
            crate::text_mode::grayscale_text(
                div()
                    .flex()
                    .items_center()
                    .size_full()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.carried_edge())
                    .bg(rgb(theme.carried_fill()))
                    .font(crate::text_mode::control_font())
                    .text_size(px(12.))
                    .text_color(rgb(theme.text))
                    .overflow_hidden()
                    .child(
                        label
                            .contents(selected, false, theme)
                            .pl(px(strip::CARD_START)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(px(strip::CLOSE_WIDTH))
                            .mr(px(strip::CARD_END))
                            .child(close),
                    ),
            )
            .into_any_element()
        }
    }

    fn tab_item(
        &self,
        index: usize,
        label: TabLabel,
        theme: Theme,
        dragging: bool,
        ringed: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let tab = &self.tabs[index];
        let id = tab.id();
        let selected = index == self.active;
        let hovered = self.hovered_tab == Some(id) && !dragging;
        let key = motion::key("tab", id);
        let held = hovered && motion::is_pressed(cx, key) && self.hovered_close != Some(id);
        // The tab under the pointer has no line on either side.
        let next_hovered = self
            .tabs
            .get(index + 1)
            .is_some_and(|next| self.hovered_tab == Some(next.id()) && !dragging);
        let divided = !selected && self.active != index + 1 && !hovered && !next_hovered;
        let tip: SharedString = if tab.path().is_absolute() {
            tab.path().to_string_lossy().into_owned().into()
        } else {
            label.title.clone()
        };
        let title = label.title.clone();
        let hit = div()
            .id("select-tab")
            .flex()
            .flex_1()
            .items_center()
            .h_full()
            .min_w_0()
            .child(label.contents(selected, held, theme));
        // Paint-only layers have no hitbox. A blocking border used to swallow
        // middle clicks and drags on most of the selected tab.
        let mut cell = div()
            .id(("folder-tab", id))
            .role(Role::Tab)
            .aria_label(title)
            .aria_selected(selected)
            .aria_description(tip.clone())
            .on_click(cx.listener(move |workspace, _, window, cx| {
                if let Some(index) = workspace.tabs.iter().position(|tab| tab.id() == id) {
                    if index == workspace.active {
                        workspace.tabs[index].focus(window, cx);
                    } else {
                        workspace.select(index, window, cx);
                    }
                }
            }))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .size_full()
            .rounded_tl(px(8.))
            .rounded_tr(px(8.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, event: &gpui::MouseDownEvent, window, cx| {
                    workspace.begin_tab_drag(id, event.position, event.modifiers, window, cx);
                }),
            )
            .on_aux_click(
                cx.listener(move |workspace, event: &ClickEvent, window, cx| {
                    if event.is_secondary() {
                        workspace.open_tab_menu(id, Ok(event.position()), window, cx);
                    } else if event.is_middle_click()
                        && let Some(index) = workspace.tabs.iter().position(|tab| tab.id() == id)
                    {
                        workspace.close(index, window, cx);
                    }
                    cx.stop_propagation();
                }),
            )
            .on_hover(cx.listener(move |workspace, hovered: &bool, _, cx| {
                if track_hover(&mut workspace.hovered_tab, id, *hovered) {
                    cx.notify();
                }
            }))
            .children(divided.then(|| {
                div()
                    .absolute()
                    .top(px(8.))
                    .right_0()
                    .w(px(1.))
                    .h(px(16.))
                    .bg(rgb(theme.tab_divider))
            }))
            .child(hit)
            .child({
                let key = motion::key("tab-close", id);
                let look = match (self.hovered_close == Some(id), motion::is_pressed(cx, key)) {
                    (true, true) => Look::Held,
                    (true, false) => Look::Over,
                    (false, _) => Look::Rest,
                };
                let button = tab_button("close-tab", tr(Text::CloseTabButton))
                    .tab_stop(false)
                    .aria_keyshortcuts("Ctrl+W")
                    .w(px(strip::CLOSE_WIDTH))
                    .h(px(strip::CLOSE_HEIGHT))
                    .mr(px(strip::CLOSE_MARGIN + f32::from(!selected)))
                    .focus_visible(focus::around(
                        theme,
                        focus::Slot {
                            width: strip::CLOSE_WIDTH,
                            height: strip::CLOSE_HEIGHT,
                            right: strip::CLOSE_MARGIN + f32::from(!selected),
                            ..Default::default()
                        },
                    ))
                    .child(centred(icon(
                        Icon::SearchClear,
                        strip::DISMISS_SIZE,
                        glyph_ink(look, theme),
                    )))
                    .tooltip(|_, cx| tooltip(tr(Text::CloseTabTip), "", cx))
                    .on_hover(cx.listener(move |workspace, hovered: &bool, _, cx| {
                        if track_hover(&mut workspace.hovered_close, id, *hovered) {
                            cx.notify();
                        }
                    }))
                    // A press on a background tab's close button must not select
                    // it, even if the pointer then moves away to cancel the click.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |workspace, _, window, cx| {
                        if let Some(index) = workspace.tabs.iter().position(|tab| tab.id() == id) {
                            workspace.close(index, window, cx);
                        }
                        cx.stop_propagation();
                    }));
                let button = motion::track_press(self.tab_view.dismiss(button, index), key, cx);
                motion::subtle(button, key, look, theme, false)
            });
        cell = self.tab_view.item(cell, index, selected);
        if !selected {
            let state = cx.weak_entity();
            // The ring is over the line beside the tab.
            let ring = ringed.then(|| {
                div()
                    .absolute()
                    .inset_0()
                    .left(px(1.))
                    .rounded_tl(px(focus::CORNER))
                    .rounded_tr(px(focus::CORNER))
                    .shadow(focus::inset_bands(theme))
            });
            cell = cell.children(ring).on_a11y_action(
                gpui::AccessibleAction::Focus,
                move |_, window, cx| {
                    let _ = state.update(cx, |workspace, cx| {
                        workspace.tab_view.visit(index, window, cx);
                        cx.notify();
                    });
                },
            );
        }
        if selected && theme.contrast() {
            cell = cell.child(
                div()
                    .absolute()
                    .inset_0()
                    .border_1()
                    .border_color(rgb(theme.tab_outline)),
            );
        }
        if self.tab_menu.is_none() && !dragging && !dragdrop::dragging(cx) {
            cell = cell.tooltip(move |_, cx| tooltip(&tip, "", cx));
        }
        let cell = motion::track_press(cell, key, cx);
        if selected {
            cell.bg(theme.navigation_fill())
        } else if hovered {
            cell.bg(theme.tab_over(held))
        } else {
            cell
        }
        .into_any_element()
    }

    fn strip_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if modifiers.alt
            && modifiers.shift
            && !modifiers.control
            && matches!(key, "left" | "right")
            && let Some(Part::Tab(index)) = self.tab_view.focused(self.active, window)
        {
            let to = if key == "left" {
                index.saturating_sub(1)
            } else {
                (index + 1).min(self.tabs.len() - 1)
            };
            self.move_tab(index, to, cx);
            cx.stop_propagation();
            return;
        }
        if key == "menu" || (key == "f10" && modifiers.shift) {
            let Some(index) = self
                .tab_view
                .focused(self.active, window)
                .and_then(Part::index)
            else {
                return;
            };
            self.scroll = self.strip.reveal(index, self.scroll);
            let x = self.strip.tab_x(index, self.scroll).max(self.strip.left);
            let tab = gpui::Bounds::new(
                point(px(x), px(strip::tab_top(window))),
                gpui::size(px(self.strip.width), px(strip::TAB_HEIGHT - 1.)),
            );
            self.open_tab_menu(self.tabs[index].id(), Err(tab), window, cx);
            cx.stop_propagation();
            return;
        }
        if !modifiers.modified()
            && self
                .tab_view
                .navigate(key, self.active, self.tabs.len(), window, cx)
                .is_some()
        {
            cx.notify();
            cx.stop_propagation();
        }
    }

    fn scroll_button(&self, forward: bool, theme: Theme, cx: &Context<Self>) -> Stateful<Div> {
        let (id, label, glyph, enabled) = if forward {
            (
                "scroll-tabs-right",
                tr(Text::ScrollTabsRight),
                "\u{EDDA}",
                self.scroll < self.strip.max_scroll(),
            )
        } else {
            (
                "scroll-tabs-left",
                tr(Text::ScrollTabsLeft),
                "\u{EDD9}",
                self.scroll > 0.,
            )
        };
        let button = tab_button(id, label)
            .tab_stop(false)
            .w(px(
                strip::SCROLLER + if forward { strip::TRAILING_GAP } else { 0. }
            ))
            .pr(px(1.))
            .pt(px(2.))
            .child(scroll_glyph(
                glyph,
                8.,
                if enabled {
                    theme.card_caption()
                } else {
                    theme.disabled
                },
            ));
        if enabled {
            button
                .hover(move |style| style.bg(rgb(theme.hover)))
                .tooltip(move |_, cx| tooltip(label, "", cx))
                .on_click(cx.listener(move |workspace, _, _, cx| {
                    let distance = if forward {
                        workspace.strip.width
                    } else {
                        -workspace.strip.width
                    };
                    workspace.scroll_by(distance, cx);
                }))
        } else {
            button.a11y_synthetic_children(|builder| builder.parent_node().set_disabled())
        }
    }
}

/// The caption beside the tabs takes no files. The rest of the strip gives them to the folder in
/// view, as the bars do.
fn nowhere<E: InteractiveElement>(caption: E) -> E {
    dragdrop::nowhere(caption, px(strip::CAPTION_HEIGHT + 1.))
}

/// Only empty areas are HTCAPTION. A parent drag area would eclipse the
/// child controls in the native hit test.
fn drag_zone(id: &'static str, cx: &Context<Workspace>) -> Stateful<Div> {
    div()
        .id(id)
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, event: &gpui::MouseDownEvent, window, cx| {
                if event.click_count == 2 {
                    windows_ui::toggle_maximize(window);
                    cx.stop_propagation();
                }
            }),
        )
}

/// Minimize, maximize and close, drawn inside the caption the way Explorer draws them.
fn window_controls(
    theme: Theme,
    hovered: Option<WindowControlArea>,
    window: &Window,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    let fullscreen = window.is_fullscreen();
    let maximized = fullscreen || window.is_maximized();
    // Explorer dims the caption glyphs while its window sits in the background. GPUI's own
    // activation flag is not refreshed for this window, so ask the platform.
    let glyph = if windows_ui::is_foreground(window) {
        theme.text
    } else {
        theme.caption_inactive
    };
    let buttons = [
        (
            "minimize-window",
            tr(Text::Minimize),
            WindowControlArea::Min,
            Icon::Minimize,
        ),
        (
            "maximize-window",
            if maximized {
                tr(Text::Restore)
            } else {
                tr(Text::Maximize)
            },
            WindowControlArea::Max,
            if maximized {
                Icon::WindowRestore
            } else {
                Icon::Maximize
            },
        ),
        (
            "close-window",
            tr(Text::Close),
            WindowControlArea::Close,
            Icon::TabDismiss,
        ),
    ];
    div()
        .id("window-controls")
        .role(Role::Toolbar)
        .flex()
        .flex_none()
        .items_start()
        .children(buttons.into_iter().map(|(id, label, area, symbol)| {
            let close = area == WindowControlArea::Close;
            let hot = hovered == Some(area);
            // Windows draws these symbols itself, and rounds their places in its own way.
            let nudge = match (area, window.scale_factor() <= 1.) {
                (WindowControlArea::Min, true) => (1., 1.),
                (_, true) => (0., 0.),
                (WindowControlArea::Min, false) => (-0.5, -0.5),
                (WindowControlArea::Max, false) => (-1., -1.),
                (_, false) => (-0.5, -1.),
            };
            let foreground = match (hot, close) {
                (true, true) if theme.contrast() => rgb(theme.on_accent),
                (true, true) => gpui::white().into(),
                (true, false) => rgb(theme.text),
                (false, _) => rgb(glyph),
            };
            let button = div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                // The system menu exposes the caption to keyboard users.
                // Skip these three non-client buttons during Tab traversal.
                .tab_stop(false)
                // Registering the control area is what makes the caption button work: the
                // platform answers HTMINBUTTON / HTMAXBUTTON / HTCLOSE for these hitboxes,
                // and runs ShowWindow / WM_CLOSE itself when the element does not handle the
                // press. Without it every point of the caption answers HTCAPTION and the
                // click is swallowed as a window drag.
                .window_control_area(area)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(strip::CAPTION_BUTTON))
                .h(px(strip::CAPTION_HEIGHT))
                .on_hover(cx.listener(move |workspace, hovered: &bool, _, cx| {
                    if track_hover(&mut workspace.hovered_caption, area, *hovered) {
                        cx.notify();
                    }
                }))
                .active(move |style| {
                    style.bg(rgb(if close {
                        if theme.contrast() {
                            theme.selected
                        } else {
                            theme.danger
                        }
                    } else {
                        theme.pressed
                    }))
                })
                .on_click(cx.listener(move |_, _, window, cx| {
                    match area {
                        WindowControlArea::Min => window.minimize_window(),
                        WindowControlArea::Max => windows_ui::toggle_maximize(window),
                        WindowControlArea::Close => window.remove_window(),
                        WindowControlArea::Drag => {}
                    }
                    cx.stop_propagation();
                }))
                // Native Segoe Fluent caption symbols at the system's 10-point size.
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(strip::CAPTION_HEIGHT))
                        .pb(px(1.))
                        .child(
                            div()
                                .relative()
                                .left(px(nudge.0))
                                .top(px(nudge.1))
                                .child(icon(symbol, 10., foreground)),
                        ),
                );
            motion::fade(
                button,
                motion::key("caption-button", id),
                hot,
                if close {
                    theme.close_hover
                } else {
                    theme.hover
                },
            )
        }))
}

/// The glyph of a button in the tab strip is dimmed while the button is held.
fn glyph_ink(look: Look, theme: Theme) -> gpui::Rgba {
    match look {
        Look::Held => theme.second_ink(),
        _ => rgb(theme.text),
    }
}

fn tab_button(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded(px(4.))
}
