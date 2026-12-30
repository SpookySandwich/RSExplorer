//! The navigation pane is a single keyboard stop with one marked row. The keys move the mark, and
//! only Enter, Space or a click opens its place, so the mark can differ from what is in view.
use crate::locale::{Text, tr};
use crate::{
    app::{Command, LabelSite, RSExplorer},
    context_menu, dragdrop,
    fluent::Theme,
    icons::{Icon, icon},
    listing::{HOME_PLACE, Section},
    motion,
    places_tree::{InView, Kind, PlacesTree, Row, Rows},
    scrollbar, selection,
    shell::{drag::Onto, pins::Gap},
    shell_icons::{IconKey, IconState, ShellIcons},
    tree_view::{HEIGHT, Spot, TOP},
    typeahead::{TYPING_PAUSE, matches_name, type_prefix},
    virtual_panel,
    volumes::Volumes,
};
use accesskit::Action as AccessibleAction;
use gpui::{
    App, Bounds, ClickEvent, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Role, ScrollHandle, Stateful, StatefulInteractiveElement, Styled,
    WeakEntity, Window, div, img, point, px, rgb, size,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use crate::tree_view::row as metrics;

struct PlacesScroll {
    handle: ScrollHandle,
    focus: FocusHandle,
    rows: Arc<Rows>,
    mark: Option<usize>,
    /// Whether the mark is on the place in view, or where the user has put it since.
    settled: bool,
    location: PathBuf,
    root: Option<PathBuf>,
    typed: Option<(String, Instant)>,
    needs_reveal: bool,
    wheel: f32,
}

impl PlacesScroll {
    fn update_rows(&mut self, rows: Arc<Rows>, location: &Path, root: Option<&Path>) {
        let moved = self.location != location || self.root.as_deref() != root;
        let fresh = !Arc::ptr_eq(&rows, &self.rows);
        if !fresh && !moved {
            return;
        }
        let previous = self.mark.and_then(|index| self.rows.data.get(index));
        let kept = previous.and_then(|old| rows.data.iter().position(|row| row.same_position(old)));
        // Opening a branch leaves the mark alone. Rows that arrive after the place in view, as at
        // the start, can still be the ones it is looked for among.
        let found = (moved || !self.settled || rows.reveal.is_some())
            .then(|| rows.selected(location, root, kept))
            .flatten();
        let mark = found
            .or(kept)
            .or_else(|| previous.and_then(|old| rows.nearest(old)))
            .or_else(|| (!rows.data.is_empty()).then_some(0));
        let same = previous
            .zip(mark.and_then(|index| rows.data.get(index)))
            .is_some_and(|(old, new)| old.same_position(new));
        // Quick access, drives and cloud providers complete independently. Follow a visible item
        // if another batch inserts rows above it. Leave a manually scrolled-away item alone.
        let shifted = same
            && self.mark.zip(mark).is_some_and(|(old, new)| {
                self.rows.layout.top(old) != rows.layout.top(new)
                    && self.rows.layout.in_view(&self.handle, old)
            });
        if let Some((first, last)) = rows
            .expansion
            .filter(|_| fresh && !moved && rows.reveal.is_none())
        {
            rows.layout.reveal_branch(&self.handle, first, last);
            self.needs_reveal = false;
        } else if shifted || !same || rows.reveal.is_some() || moved && found.is_some() {
            self.needs_reveal = true;
        }
        self.settled = found.is_some() || self.settled && !moved;
        self.mark = mark;
        self.location = location.into();
        self.root = root.map(Path::to_path_buf);
        self.rows = rows;
    }

    fn place(&mut self, height: gpui::Pixels) {
        if height <= px(0.) {
            return;
        }
        if let Some(index) = self.mark {
            self.rows.layout.reveal_in(&self.handle, index, height);
        }
        self.needs_reveal = false;
    }
    fn focus(&mut self, index: usize, keyboard: bool, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
        self.mark = Some(index);
        self.settled = true;
        if !keyboard {
            self.typed = None;
        }
        self.rows.layout.reveal(&self.handle, index);
        window.refresh();
    }
    fn typed_target(
        &mut self,
        letter: char,
        index: usize,
        cx: &App,
        volumes: &Entity<Volumes>,
    ) -> Option<usize> {
        let (prefix, step) = type_prefix(&mut self.typed, letter, Instant::now());
        let rows = &self.rows.data;
        let start = index + usize::from(step);
        (0..rows.len())
            .map(|i| (i + start) % rows.len())
            .find(|&i| {
                if rows[i].kind == Kind::Drive {
                    matches_name(&volumes.read(cx).label(&rows[i].path), &prefix)
                } else {
                    matches_name(&rows[i].label, &prefix)
                }
            })
    }
}

/// Where a drop on the pane goes. A gap between pins takes folders, except above the first one,
/// and the gap under an open branch is the branch itself. The others take nothing.
fn dropped_on(rows: &[Row], spot: Spot) -> Option<Onto> {
    let item = |row: &Row| {
        (!crate::listing::sources::library_file(&row.path))
            .then(|| Onto::Item(Arc::from(row.path.as_path())))
    };
    let after_pin = |index: usize| {
        let row = rows.get(index).filter(|row| row.pinned())?;
        Some(Onto::Pins(Gap::After(Arc::from(row.path.as_path()))))
    };
    match spot {
        Spot::On(index) if rows.get(index)?.path == Path::new(HOME_PLACE) => {
            Some(Onto::Pins(Gap::Last))
        }
        Spot::On(index) => item(rows.get(index)?),
        Spot::Below(index) if rows.get(index)?.open => item(&rows[index]),
        Spot::Below(index) => after_pin(index),
        // The gap under the last pin is above the first of the folders used lately.
        Spot::Above(index) if matches!(rows.get(index)?.section, Section::QuickAccess { .. }) => {
            after_pin(index.checked_sub(1)?)
        }
        Spot::Above(_) => None,
    }
}

pub(super) fn places(
    app: &RSExplorer,
    width: f32,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Stateful<Div> {
    let theme = Theme::for_window(window);
    let tree = app.places.clone();
    let volumes = Volumes::shared(cx);
    let devices = volumes.read(cx).listed();
    let rows = tree.update(cx, |tree, cx| {
        tree.rows(
            &app.locations,
            &devices,
            InView {
                folder: &app.cwd,
                root: app.root().map(|root| root.path.as_path()),
            },
            app.show_hidden,
            app.layout.tree,
            cx,
        )
    });
    let focus = app.sections.tree.clone();
    let state = window.use_keyed_state(("places-scroll-state", cx.entity_id()), cx, move |_, _| {
        PlacesScroll {
            handle: ScrollHandle::new(),
            focus,
            rows: Arc::default(),
            mark: None,
            settled: false,
            location: PathBuf::new(),
            root: None,
            typed: None,
            needs_reveal: false,
            wheel: 0.,
        }
    });
    state.update(cx, |state, _| {
        let root = app.root().map(|root| root.path.as_path());
        state.update_rows(rows.clone(), app.tree_location(), root)
    });
    let keys = state.clone();
    let wheel = state.clone();
    let receiver = cx.entity().downgrade();
    let paint_state = state.clone();
    let edit = app
        .place_editor(LabelSite::Tree)
        .map(|(path, input)| (path.to_owned(), input));
    let scroll_id = state.entity_id();
    let handle = state.read(cx).handle.clone();
    let viewport = virtual_panel::measured(move |bounds, _, cx| {
        // Only an actual navigation may reveal the destination. A resize
        // changes the clipping rectangle and preserves the user's scroll.
        if paint_state.read(cx).needs_reveal {
            paint_state.update(cx, |state, _| state.place(bounds.size.height));
        }
        let height = rows.layout.height();
        let range = rows.layout.range(bounds.size.height);
        let scrolls = range.last() > 0;
        let bottom =
            (bounds.size.height + px(range.offset(range.last())) - height - px(TOP)).max(px(0.));
        let slots = rows.clone();
        let (spots, onto, branches, open_tree) =
            (rows.clone(), rows.clone(), rows.clone(), tree.clone());
        let pane_of = receiver.clone();
        let held_over = handle.clone();
        let band = if scrolls { px(scrollbar::BAND) } else { px(0.) };
        let pane_width = (bounds.size.width - band).max(px(0.));
        let pane =
            virtual_panel::visible(pane_width, rows.layout.height(), move |clip, window, cx| {
                let slots = rows.layout.visible(clip);
                let indices = slots
                    .clone()
                    .filter_map(|s| rows.layout.item(s))
                    .collect::<Vec<_>>();
                tree.update(cx, |tree, cx| {
                    tree.probe_visible(indices.iter().map(|i| &rows.data[*i]), cx)
                });
                let raster =
                    crate::shell_icons::IconSize::new(metrics::ICON, window.scale_factor());
                let mut keys = indices
                    .iter()
                    .map(|&i| place_icon_key(&rows.data[i], raster))
                    .collect::<Vec<_>>();
                let has_marker = indices.iter().any(|&i| rows.data[i].pinned());
                if has_marker {
                    keys.push(IconKey::pinned(raster));
                }
                let mut images = ShellIcons::visible(&keys, window.window_handle(), cx);
                let pin = if has_marker { images.pop() } else { None };
                let mut images = images.into_iter();
                let over = dragdrop::over_tree(scroll_id, cx);
                let state = paint_state.read(cx);
                let mut pane = Vec::with_capacity(slots.len() + 1);
                for slot in slots {
                    let rect = Bounds::new(
                        point(px(0.), px(slot as f32 * HEIGHT)),
                        size(pane_width, px(HEIGHT)),
                    );
                    let Some(index) = rows.layout.item(slot) else {
                        pane.push((
                            rect,
                            metrics::separator(pane_width, window.scale_factor(), theme),
                        ));
                        continue;
                    };
                    let mut item = rows.data[index].clone();
                    item.caret = tree.read(cx).expandable(&item);
                    let row = &item;
                    let path = row.path.clone();
                    let label = if matches!(row.kind, Kind::Drive | Kind::ThisPc) {
                        volumes.read(cx).place_name(&path)
                    } else {
                        row.label.clone()
                    };
                    let editing = edit.as_ref().filter(|(key, _)| {
                        key == &path
                            && matches!(row.kind, Kind::Drive | Kind::Device | Kind::ThisPc)
                    });
                    let current = state.mark == Some(index);
                    let pinned = row.pinned();
                    let hover = motion::key("rail", (receiver.entity_id(), index, &path));
                    let glyph = match images.next().and_then(IconState::ready) {
                        Some(image) => img(image)
                            .opacity(if row.hidden { 0.4 } else { 1. })
                            .size_full()
                            .into_any_element(),
                        None => div().size_full().into_any_element(),
                    };
                    let marker = pinned.then(|| match &pin {
                        Some(IconState::Ready(image)) => {
                            img(image.clone()).size_full().into_any_element()
                        }
                        Some(IconState::Absent) => {
                            icon(Icon::PinFilled, metrics::MARKER, rgb(theme.muted))
                                .into_any_element()
                        }
                        _ => div().size_full().into_any_element(),
                    });
                    let focused =
                        window.is_window_active() && state.focus.is_focused(window) && current;
                    let cell = metrics::Item {
                        index,
                        depth: row.depth,
                        width: pane_width,
                        label: label.clone(),
                        glyph,
                        marker,
                        selected: current,
                        focused,
                        held: over.map(|spot| spot == Spot::On(index)),
                        expanded: row.caret.then_some(row.open),
                        key: hover,
                        editor: editing.map(|(_, input)| input.clone().into_any_element()),
                    }
                    .render(&receiver, window, cx);
                    let show_tip = editing.is_none() && (row.kind == Kind::Drive || cell.truncated);
                    let button = row_actions(
                        cell.row,
                        row,
                        index,
                        tree.downgrade(),
                        paint_state.downgrade(),
                        cell.hit,
                        receiver.clone(),
                    );
                    // A right press on a row opens Explorer's own menu for the place it stands for.
                    let button = context_menu::place_row(button, receiver.clone(), row);
                    let row = if show_tip {
                        button.tooltip(move |_, cx| super::tooltip(&label, "", cx))
                    } else {
                        button
                    };
                    let row = row.into_any_element();
                    pane.push((rect, row));
                }
                if let Some(top) = over.and_then(|spot| rows.layout.line(spot)) {
                    let pixel = selection::hairline(window);
                    let rect = Bounds::new(
                        point(px(0.), top - px(TOP) - pixel * metrics::LINE_TOP),
                        size(pane_width, pixel * metrics::LINE_HEIGHT),
                    );
                    pane.push((rect, metrics::line(pane_width, theme, window)));
                }

                pane
            });
        let body = div()
            .id("places-scroll")
            .role(Role::Tree)
            .aria_label(tr(Text::Folders))
            .on_mouse_move(dragdrop::edge_scroll(scroll_id, &handle, false, None))
            .size_full()
            .flex()
            .flex_col()
            .relative()
            .overflow_y_scroll()
            .track_scroll(&handle)
            .scrollbar_width(px(0.))
            .pr(band)
            .pt(px(TOP))
            .pb(bottom)
            .child(pane);
        let pane = div()
            .id("places-pane")
            .w(bounds.size.width)
            .h(bounds.size.height)
            .relative();
        dragdrop::tree(
            pane,
            scroll_id,
            pane_of,
            held_over,
            move |y| spots.layout.spot(y, |index| spots.data[index].depth == 0),
            move |spot| dropped_on(&onto.data, spot),
            move |index, cx| {
                let Some(row) = branches.data.get(index).filter(|row| !row.open) else {
                    return;
                };
                open_tree.update(cx, |tree, cx| {
                    if tree.expandable(row) {
                        tree.expand(&row.root, &row.path, cx);
                    }
                });
            },
        )
        .child(body)
        .children(scrolls.then(|| {
            div()
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .w(band)
                .bg(rgb(theme.rail_band))
                .child(scrollbar::rows(&handle, range, move |first, n| {
                    slots.layout.advance(first, n)
                }))
        }))
        .into_any_element()
    });
    let state = state.read(cx);
    div()
        .id("places")
        .track_focus(&state.focus)
        .key_context("RSExplorerTree")
        // The row's release chooses focus. A press in the disclosure gutter
        // changes expansion alone and keeps the previous keyboard target.
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
        .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
            rail_keys(app, event, &keys, window, cx)
        }))
        .role(Role::Navigation)
        .aria_label(tr(Text::NavigationPane))
        .flex()
        .flex_col()
        .flex_none()
        .w(px(width))
        .min_h_0()
        .bg(rgb(theme.panel))
        // Explorer's pane opens with a two-point strip darker than the pane itself.
        .border_l_2()
        .border_color(rgb(theme.rail_edge))
        .relative()
        // A right press on the pane's own empty space opens Explorer's menu for it, as a press on
        // a row opens that row's.
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(|app, event: &gpui::MouseDownEvent, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                context_menu::place_pane_menu(app, event);
            }),
        )
        .child(tree_wheel(wheel))
        .child(viewport)
}

fn tree_wheel(state: Entity<PlacesScroll>) -> impl IntoElement {
    gpui::canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |_, hit, window, _| {
            window.on_mouse_event(move |e: &gpui::ScrollEvent, phase, window, cx| {
                if phase != gpui::DispatchPhase::Capture || !hit.is_hovered_at(e.position, window) {
                    return;
                }
                // Wheel notches follow selectable rows, including the separator
                // gaps between sections. Leave pixel input to the scroll view.
                let gpui::ScrollDelta::Lines(lines) = e.delta else {
                    return;
                };
                if lines.y == 0. {
                    return;
                }
                state.update(cx, |state, _| {
                    if state.wheel.signum() != lines.y.signum() {
                        state.wheel = 0.;
                    }
                    state.wheel += lines.y;
                    let steps = state.wheel.trunc() as isize;
                    state.wheel -= steps as f32;
                    if steps != 0 {
                        state.rows.layout.scroll(&state.handle, -steps);
                    }
                });
                cx.stop_propagation();
                window.refresh();
            });
        },
    )
    .absolute()
    .inset_0()
}

fn row_actions(
    row: Stateful<Div>,
    place: &Row,
    index: usize,
    tree: WeakEntity<PlacesTree>,
    state: WeakEntity<PlacesScroll>,
    hit: metrics::HitRegion,
    view: WeakEntity<RSExplorer>,
) -> Stateful<Div> {
    let caret = place.caret;
    let open = place.open;
    let path = &place.path;
    let opened = place.clone();
    let middle = path.clone();
    let target = path.clone();
    let click_tree = tree.clone();
    let root = place.root.clone();
    let click_state = state.clone();
    let mut row = row
        .on_aux_click(move |event, window, cx| {
            if event.is_middle_click() {
                cx.stop_propagation();
                open_elsewhere(&middle, false, window, cx);
            }
        })
        .on_click(move |event: &ClickEvent, window, cx| {
            cx.stop_propagation();
            let gutter = caret && hit.disclosure(event);
            let modifiers = event.modifiers();
            if !gutter && (modifiers.control || modifiers.shift) && !modifiers.alt {
                open_elsewhere(&target, modifiers.shift, window, cx);
                return;
            }
            if gutter {
                if event.click_count() == 1 {
                    let _ = click_tree.update(cx, |tree, cx| tree.toggle(&root, &target, cx));
                }
                return;
            }
            let _ = click_state.update(cx, |state, cx| state.focus(index, false, window, cx));
            if caret && event.click_count() == 2 {
                let _ = click_tree.update(cx, |tree, cx| tree.toggle(&root, &target, cx));
            } else if event.click_count() == 1 {
                let _ = view.update(cx, |app, cx| app.navigate_from_tree(&opened, window, cx));
            }
        })
        .on_a11y_action(AccessibleAction::Focus, move |_, window, cx| {
            let _ = state.update(cx, |state, cx| state.focus(index, true, window, cx));
        });
    if caret {
        let expand_tree = tree.clone();
        let expand_root = place.root.clone();
        let collapse_root = place.root.clone();
        let expand_path = path.to_path_buf();
        let collapse_tree = tree.clone();
        let collapse_path = path.to_path_buf();
        row = row
            .aria_expanded(open)
            .on_a11y_action(AccessibleAction::Expand, move |_, window, cx| {
                let _ =
                    expand_tree.update(cx, |tree, cx| tree.expand(&expand_root, &expand_path, cx));
                window.refresh();
            })
            .on_a11y_action(AccessibleAction::Collapse, move |_, window, cx| {
                let _ = collapse_tree.update(cx, |tree, cx| {
                    tree.collapse(&collapse_root, &collapse_path, cx)
                });
                window.refresh();
            });
    }
    row
}

/// Explorer's keys in the pane: the arrows walk the tree, opening and closing branches as they
/// go, a typed letter goes to a row by name, and only Enter or Space opens the row in the view.
fn rail_keys(
    app: &mut RSExplorer,
    event: &KeyDownEvent,
    state: &Entity<PlacesScroll>,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    let key = event.keystroke.key.as_str();
    let modifiers = event.keystroke.modifiers;
    let tree = app.places.clone();
    let scroll = state.read(cx);
    if !scroll.focus.is_focused(window) {
        return;
    }
    let rows = scroll.rows.clone();
    let index = scroll.mark.unwrap_or(0);
    let Some(row) = rows.data.get(index) else {
        return;
    };
    // A branch may have focus while the folder pane is still showing the
    // previous directory. Resolve the destination once, against the row.
    if !modifiers.platform && !modifiers.function {
        let command = match (key, modifiers.control, modifiers.shift, modifiers.alt) {
            ("c", true, false, false) => Some(Command::Copy),
            ("c", true, true, false) => Some(Command::CopyPath),
            ("v", true, false, false) => Some(Command::Paste),
            ("n", true, true, false) => Some(Command::NewItem(crate::shell::NewType::Folder)),
            ("enter", false, false, true) => Some(Command::Properties),
            _ => None,
        };
        if let Some(command) = command {
            if !event.is_held
                && (matches!(
                    command,
                    Command::Properties | Command::Copy | Command::CopyPath
                ) || !crate::places_tree::is_library(&row.path))
            {
                app.run_at(command, row.path.clone(), window, cx);
            }
            cx.stop_propagation();
            return;
        }
    }
    if key == "f2"
        && !event.is_held
        && !modifiers.modified()
        && matches!(row.kind, Kind::Drive | Kind::Device | Kind::ThisPc)
    {
        app.request_label(row.path.clone(), LabelSite::Tree, window, cx);
        cx.stop_propagation();
        return;
    }
    if key == "enter" && (modifiers.control || modifiers.shift) && !modifiers.alt {
        open_elsewhere(&row.path, modifiers.shift, window, cx);
        cx.stop_propagation();
        return;
    }
    let height = scroll.handle.bounds().size.height;
    if modifiers.alt || modifiers.platform || modifiers.function {
        return;
    }
    if modifiers.control {
        let range = rows.layout.range(height);
        let by = match key {
            "up" => -1,
            "down" => 1,
            "pageup" => -(range.jump() as isize),
            "pagedown" => range.jump() as isize,
            "home" => -(range.count as isize),
            "end" => range.count as isize,
            _ => return,
        };
        rows.layout.scroll(&scroll.handle, by);
        window.refresh();
        cx.stop_propagation();
        return;
    }
    let next = match key {
        "left" if row.open => {
            tree.update(cx, |tree, cx| tree.collapse(&row.root, &row.path, cx));
            None
        }
        "left" => rows.data[..index]
            .iter()
            .rposition(|parent| parent.depth < row.depth),
        "right" if row.open => rows
            .data
            .get(index + 1)
            .filter(|child| child.depth > row.depth)
            .map(|_| index + 1),
        "right" => {
            if tree.read(cx).expandable(row) {
                tree.update(cx, |tree, cx| tree.expand(&row.root, &row.path, cx));
            }
            None
        }
        "enter" => Some(index),
        "space"
            if !scroll
                .typed
                .as_ref()
                .is_some_and(|(_, last)| last.elapsed() < TYPING_PAUSE) =>
        {
            Some(index)
        }
        "f10" | "menu" if modifiers.shift || key == "menu" => {
            // The cursor can be outside the viewport after a resize or a
            // Ctrl+arrow scroll. Anchor the keyboard menu to a visible row.
            rows.layout.reveal(&scroll.handle, index);
            window.refresh();
            let at = point(
                scroll.handle.bounds().left()
                    + px(metrics::words(row.depth, window.scale_factor())),
                scroll.handle.bounds().top()
                    + scroll.handle.offset().y
                    + rows.layout.top(index)
                    + px(HEIGHT / 2.),
            );
            let mut row = row.clone();
            row.caret = tree.read(cx).expandable(&row);
            context_menu::place_keyboard(app, &row, at, modifiers.shift, window, cx);
            cx.stop_propagation();
            return;
        }
        _ => {
            if let Some(next) = rows.layout.step(key, index, height) {
                state.update(cx, |state, _| state.typed = None);
                Some(next)
            } else {
                let letter = if key == "space" {
                    Some(' ')
                } else {
                    event.keystroke.key_char.as_deref().and_then(|text| {
                        let mut chars = text.chars();
                        chars
                            .next()
                            .filter(|ch| !ch.is_control() && chars.next().is_none())
                    })
                };
                let Some(letter) = letter else {
                    return;
                };
                let volumes = Volumes::shared(cx);
                state.update(cx, |state, cx| {
                    state.typed_target(letter, index, cx, &volumes)
                })
            }
        }
    };
    if let Some(next) = next {
        state.update(cx, |state, cx| state.focus(next, true, window, cx));
        if next == index && matches!(key, "enter" | "space") {
            app.navigate_from_tree(&rows.data[next], window, cx);
        }
    } else {
        state.update(cx, |state, cx| state.focus(index, true, window, cx));
    }
    cx.stop_propagation();
}
fn open_elsewhere(path: &Path, new_window: bool, window: &mut Window, cx: &mut App) {
    if new_window {
        let _ = crate::windows_ui::new_window(Some(path.to_path_buf()), cx);
    } else {
        window.dispatch_action(Box::new(crate::tabs::OpenInTab(path.to_path_buf())), cx);
    }
}

/// Only a known-folder pin needs a declared icon override. Ordinary descendants
/// named Documents or Downloads keep their own folder icon.
fn place_icon_key(row: &Row, raster: crate::shell_icons::IconSize) -> IconKey {
    if row.kind == Kind::Pin {
        IconKey::pin(&row.path, &row.label, raster)
    } else {
        IconKey::destination(&row.path, raster)
    }
}

#[cfg(test)]
mod drop_tests {
    use super::*;

    /// What File Explorer does with a drop on each part of its pane.
    #[test]
    fn a_drop_on_the_pane_goes_where_it_does_in_file_explorer() {
        let row = |path: &str, section, open, depth| Row {
            root: Path::new(path).into(),
            path: path.into(),
            label: path.to_owned().into(),
            kind: Kind::Root,
            section,
            depth,
            caret: true,
            open,
            hidden: false,
        };
        let pin = Section::QuickAccess { pinned: true };
        let recent = Section::QuickAccess { pinned: false };
        let rows = [
            row(HOME_PLACE, Section::Lead, false, 0),
            row(crate::listing::GALLERY_PLACE, Section::Lead, false, 0),
            row(r"C:\first", pin, false, 0),
            row(r"C:\second", pin, false, 0),
            row(r"C:\recent", recent, false, 0),
            row(r"C:\last", recent, false, 0),
            row(r"C:\cloud", Section::Tree, true, 0),
            row(r"C:\cloud\in", Section::Tree, false, 1),
        ];
        let to = |path: &str| Some(Onto::Item(Path::new(path).into()));
        let after = |path: &str| Some(Onto::Pins(Gap::After(Path::new(path).into())));
        for (spot, onto) in [
            (Spot::Above(0), None),
            (Spot::On(0), Some(Onto::Pins(Gap::Last))),
            (Spot::Below(0), None),
            (Spot::On(1), to(crate::listing::GALLERY_PLACE)),
            (Spot::Above(2), None),
            (Spot::On(2), to(r"C:\first")),
            (Spot::Below(2), after(r"C:\first")),
            (Spot::Above(3), after(r"C:\first")),
            (Spot::Below(3), after(r"C:\second")),
            (Spot::Above(4), after(r"C:\second")),
            (Spot::On(4), to(r"C:\recent")),
            (Spot::Below(4), None),
            (Spot::Above(5), None),
            (Spot::Above(6), None),
            (Spot::On(6), to(r"C:\cloud")),
            (Spot::Below(6), to(r"C:\cloud")),
            (Spot::On(7), to(r"C:\cloud\in")),
        ] {
            assert_eq!(dropped_on(&rows, spot), onto, "{spot:?}");
        }
    }
}
