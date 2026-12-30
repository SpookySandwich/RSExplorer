use crate::locale::{Text, tr, trf};
use std::{
    cell::{OnceCell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AccessibleAction, AnyElement, AppContext, Bounds, Context, Deferred, Div, ElementId, Entity,
    FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels,
    Role, SharedString, Stateful, StatefulInteractiveElement, Styled, Subscription, Window,
    anchored, canvas, deferred, div, px, rgb,
};

use crate::{
    app::{Command, RSExplorer},
    breadcrumb_bar::{self, Action, Pair, Part},
    fluent::Theme,
    flyout::Desktop,
    focus,
    icons::{Icon, command_icon, icon},
    listing::{self, Section},
    motion::{self, Look},
    places_tree::THIS_PC_PLACE,
    volumes::Volumes,
};

use super::super::tooltip;
use super::{
    activate_path, address_frame,
    picker::{self, Kind, Panel, Picker},
};

/// Where the overflow button records its painted bounds among the chevrons'.
const OVERFLOW_SLOT: usize = 0;
const PLACES_SLOT: usize = 1;

/// What a chevron of the trail lists when it is opened: whatever lies one level below the
/// segment on its left.
#[derive(Clone, PartialEq)]
enum Branch {
    /// The chevron after the trail's leading glyph: the places at the top of the tree.
    Places,
    /// The chevron after This PC: its drives.
    Drives,
    /// The chevron after a folder: the folders inside it.
    Folder(PathBuf),
    /// The overflow button: the segments it hides, nearest first.
    Hidden(Vec<MenuRow>),
}

type MenuRow = (SharedString, PathBuf);

/// The open chevron list, kept beside the pane in the window like the history dropdowns.
pub(super) struct ChevronMenus {
    open: Option<ChevronMenu>,
    focus: FocusHandle,
    /// Where each chevron of the trail was last painted, by its place in the trail, so its
    /// list hangs from it.
    rects: Rc<RefCell<Vec<Option<Bounds<Pixels>>>>>,
}

struct ChevronMenu {
    chevron: usize,
    restore: FocusHandle,
    /// Cancelling the menu cancels a pending asynchronous reply, even if the same
    /// chevron is opened and closed several times before its first read returns.
    _read: Option<gpui::Task<()>>,
    width: OnceCell<Pixels>,
    /// The rows, or none while a folder's are still being read.
    rows: Option<Arc<Vec<MenuRow>>>,
    picker: Picker,
    desktop: Desktop,
    _blur: Subscription,
    _activation: Subscription,
    _bounds: Subscription,
}

fn chevron_menus(window: &mut Window, cx: &mut Context<RSExplorer>) -> Entity<ChevronMenus> {
    window.use_keyed_state(("breadcrumb-chevrons", cx.entity_id()), cx, |_, cx| {
        ChevronMenus {
            open: None,
            focus: cx.focus_handle(),
            rects: Rc::default(),
        }
    })
}

/// The address field keeps the namespace's monochrome mark while switching to edit mode.
pub(super) fn place_mark(path: Option<&Path>, theme: Theme) -> Div {
    let place = match path.and_then(Path::to_str) {
        _ if path.and_then(listing::paths::wsl_distribution).is_some() => Icon::PlaceNetwork,
        Some(listing::HOME_PLACE) => Icon::PlaceHome,
        Some(listing::GALLERY_PLACE) => Icon::PlaceGallery,
        Some(listing::NETWORK_PLACE) => Icon::PlaceNetwork,
        _ => Icon::PlaceDesktop,
    };
    div()
        .flex_none()
        .size(px(breadcrumb_bar::MARK))
        .child(command_icon(place, breadcrumb_bar::MARK, true, theme))
}

/// The blank part of the bar opens the same text editor and menu as the path itself.
fn trail_frame(id: &'static str, theme: Theme, cx: &mut Context<RSExplorer>) -> Stateful<Div> {
    let frame = address_frame(id, theme, theme.control);
    let frame = if theme.contrast() {
        frame
    } else {
        frame.border_0().px(px(breadcrumb_bar::START))
    };
    frame
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _, window, cx| {
                cx.stop_propagation();
                app.dispatch(Command::FocusAddress, window, cx);
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|app, event: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                app.dispatch(Command::FocusAddress, window, cx);
                app.address.update(cx, |input, cx| {
                    input.open_edit_menu(Some(event.position), window, cx)
                });
            }),
        )
}

struct Trail<'a> {
    row: &'a focus::Row,
    menus: Entity<ChevronMenus>,
    /// Above the glyph of an arrow.
    arrow_top: f32,
    /// Every name shows, and no dots.
    whole: bool,
    theme: Theme,
}

fn arrow_top(window: &Window) -> f32 {
    let scale = window.scale_factor();
    breadcrumb_bar::arrow_top(super::Heights::new(scale).over(), scale)
}

impl Trail<'_> {
    fn part(
        &self,
        position: usize,
        label: SharedString,
        path: Option<PathBuf>,
        disclosure: Option<(usize, Branch)>,
        cx: &Context<RSExplorer>,
    ) -> Stateful<Div> {
        let menus = self.menus.clone();
        let workspace = cx.entity();
        let part = match &disclosure {
            Some((_, Branch::Places)) => Part::Root,
            Some((_, Branch::Hidden(_))) => Part::Overflow,
            _ => Part::Segment,
        };
        breadcrumb_bar::item(
            self.row,
            position,
            part,
            self.whole,
            label,
            self.theme,
            move |action, window, cx| {
                workspace.update(cx, |app, cx| {
                    if action == Action::Activate
                        && let Some(path) = &path
                    {
                        app.dispatch(Command::NavigateTo(path.clone()), window, cx);
                    } else if action == Action::Expand
                        && let Some((slot, branch)) = &disclosure
                    {
                        toggle_chevron(app, &menus, *slot, branch.clone(), window, cx);
                    }
                });
            },
        )
    }

    fn places(
        &self,
        name: SharedString,
        path: Option<&Path>,
        cx: &Context<RSExplorer>,
    ) -> Stateful<Div> {
        self.part(0, name, None, Some((PLACES_SLOT, Branch::Places)), cx)
            .pl(px(breadcrumb_bar::MARK_BEFORE[0]))
            .child(
                place_mark(path, self.theme)
                    .ml(px(breadcrumb_bar::MARK_BEFORE[1]))
                    .mr(px(breadcrumb_bar::MARK_AFTER)),
            )
            .child(chevron_button(
                PLACES_SLOT,
                Branch::Places,
                &self.menus,
                self.arrow_top,
                self.theme,
                cx,
            ))
    }
}

/// Search results replace the trail with one label after the This PC mark.
pub(super) fn render_search(
    row: &focus::Row,
    place: SharedString,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Stateful<Div> {
    let menus = chevron_menus(window, cx);
    menus.read(cx).rects.borrow_mut().resize(2, None);
    row.layout(1, 0, cx);
    let trail = Trail {
        row,
        menus,
        arrow_top: arrow_top(window),
        whole: true,
        theme,
    };
    let results = SharedString::from(trf(Text::SearchResultsIn, &[&place]));
    trail_frame("address-search", theme, cx).child(
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .h(px(32.))
            .overflow_hidden()
            // Explorer's address text is 14 points, larger than the chrome's 12.
            .font(crate::text_mode::control_font())
            .text_size(px(14.))
            .child(trail.places(results.clone(), None, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(26.))
                    .pl(px(breadcrumb_bar::BEFORE))
                    .pr(px(breadcrumb_bar::AFTER))
                    .pb(px(1.))
                    .flex()
                    .items_center()
                    .text_color(rgb(theme.text))
                    .child(div().min_w_0().truncate().child(results)),
            ),
    )
}

/// Keep the current folder visible. Collapse only as many ancestors as the field requires.
pub(super) fn render(
    app: &RSExplorer,
    has_folders: bool,
    width: Pixels,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Stateful<Div> {
    let path = app.committed_directory().or_else(|| app.loading_path());
    let mut trail = Trail {
        row: &app.sections.trail,
        menus: chevron_menus(window, cx),
        arrow_top: arrow_top(window),
        whole: true,
        theme,
    };
    let volumes = Volumes::shared(cx);
    let volumes = volumes.read(cx);
    let namespace = path.filter(|path| listing::namespace_name(path).is_some());
    let root = path.and_then(|path| {
        app.root()
            .filter(|root| listing::paths::within(path, &root.path))
    });
    let mut segments = if let Some(folder) = path.filter(|p| {
        listing::sources::in_libraries(p)
            || p.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("Libraries"))
                && Some(*p) == listing::sources::libraries_root()
    }) {
        let root = listing::sources::libraries_root().unwrap_or(folder);
        let mut parts = vec![(tr(Text::Libraries).into(), root.to_owned())];
        if folder != root {
            parts.push((volumes.place_name(folder), folder.to_owned()));
        }
        parts
    } else if let (Some(root), Some(path)) = (root, path) {
        let mut parts = vec![(SharedString::from(root.name.clone()), root.path.clone())];
        let mut current = root.path.clone();
        for component in path.components().skip(root.path.components().count()) {
            current.push(component);
            parts.push((volumes.place_name(&current), current.clone()));
        }
        parts
    } else if let Some(place) = namespace {
        vec![(volumes.place_name(place), place.to_path_buf())]
    } else {
        let parent = if path.and_then(listing::paths::wsl_distribution).is_some() {
            listing::LINUX_PLACE
        } else {
            THIS_PC_PLACE
        };
        let mut parts = vec![(volumes.place_name(Path::new(parent)), PathBuf::from(parent))];
        if let Some(path) = path {
            let mut ancestors: Vec<_> = path
                .ancestors()
                .take_while(|part| part.is_absolute())
                .collect();
            ancestors.reverse();
            parts.extend(
                ancestors
                    .into_iter()
                    .map(|part| (volumes.place_name(part), part.to_path_buf())),
            );
        }
        parts
    };
    let last = segments.len() - 1;
    let trailing = path == Some(Path::new(listing::LINUX_PLACE))
        || path == Some(Path::new(listing::DESKTOP_PLACE))
        || path.is_some() && path == listing::sources::libraries_root()
        || namespace.is_none() && (path == Some(Path::new(THIS_PC_PLACE)) || has_folders);
    let first = first_visible(&segments, trailing, width, window);
    trail.whole = first == 0;
    let visible = segments.len() - first;
    let count = 1 + usize::from(first > 0) + visible;
    trail.row.layout(count, 0, cx);
    trail
        .menus
        .read(cx)
        .rects
        .borrow_mut()
        .resize(2 + visible, None);
    let mut parts = Vec::with_capacity(count);
    parts.push(
        trail
            .places(segments[0].0.clone(), path, cx)
            .into_any_element(),
    );
    if first > 0 {
        let hidden: Vec<_> = segments.drain(..first).rev().collect();
        let overflow = trail
            .part(
                1,
                tr(Text::More).into(),
                None,
                Some((OVERFLOW_SLOT, Branch::Hidden(hidden.clone()))),
                cx,
            )
            .flex_none()
            .child(overflow_button(hidden, &trail.menus, theme, cx));
        parts.push(overflow.into_any_element());
    }
    for (index, (label, path)) in segments.into_iter().enumerate() {
        let slot = index + 2;
        let index = first + index;
        let current = index == last;
        let branch = (!current || trailing).then(|| {
            if path == Path::new(THIS_PC_PLACE) {
                Branch::Drives
            } else {
                Branch::Folder(path.clone())
            }
        });
        let id = if root.is_some() {
            ElementId::NamedInteger("breadcrumb-sync".into(), index as u64)
        } else if namespace.is_some() {
            ElementId::Name("breadcrumb-namespace".into())
        } else {
            match index {
                0 => ElementId::Name("breadcrumb-this-pc".into()),
                1 => ElementId::Name("breadcrumb-root".into()),
                _ => ElementId::NamedInteger("breadcrumb".into(), (index - 1) as u64),
            }
        };
        let mut part = trail
            .part(
                parts.len(),
                label.clone(),
                Some(path.clone()),
                branch.clone().map(|b| (slot, b)),
                cx,
            )
            .child(segment_button(
                id,
                label,
                path,
                branch.is_some().then_some(slot),
                theme,
                window,
                cx,
            ));
        if let Some(branch) = branch {
            part = part.child(chevron_button(
                slot,
                branch,
                &trail.menus,
                trail.arrow_top,
                theme,
                cx,
            ));
        }
        parts.push(part.into_any_element());
    }

    // Explorer's address capsule has no stroke, so the frame's border matches its fill.
    // A press anywhere on the bar that is not a segment of the trail turns it into an
    // editable path, which is what Explorer's empty address area does.
    trail_frame("address-breadcrumbs", theme, cx)
        .pr(px(0.))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .h(px(32.))
                .overflow_hidden()
                // Explorer's address text is 14 points, larger than the chrome's 12.
                .font(crate::text_mode::control_font())
                .text_size(px(14.))
                .mr(px(breadcrumb_bar::EDIT_INSET))
                .children(parts),
        )
}

/// A press and an assistive technology's Expand and Collapse do the same.
trait Expands {
    fn expands(
        self,
        cx: &Context<RSExplorer>,
        toggle: impl Fn(&RSExplorer, &mut Window, &mut Context<RSExplorer>) + 'static,
    ) -> Self;
}

impl Expands for Stateful<Div> {
    fn expands(
        self,
        cx: &Context<RSExplorer>,
        toggle: impl Fn(&RSExplorer, &mut Window, &mut Context<RSExplorer>) + 'static,
    ) -> Self {
        let app = cx.weak_entity();
        let toggle = Rc::new(move |window: &mut Window, cx: &mut gpui::App| {
            let _ = app.update(cx, |app, cx| toggle(app, window, cx));
        });
        let (expand, collapse) = (toggle.clone(), toggle.clone());
        self.on_click(move |_, window, cx| toggle(window, cx))
            .on_a11y_action(AccessibleAction::Expand, move |_, window, cx| {
                expand(window, cx)
            })
            .on_a11y_action(AccessibleAction::Collapse, move |_, window, cx| {
                collapse(window, cx)
            })
    }
}

/// A segment keeps its press to itself: the bar under it turns a press into an editable path,
/// which would take the trail away before the segment heard its release.
fn keep_press(segment: Stateful<Div>) -> Stateful<Div> {
    segment.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn name_width(name: &str, window: &Window) -> f32 {
    crate::text_mode::control_width(name, 14., window)
}

/// Measure just the suffix that fits, reserving room for the ellipsis when needed.
fn first_visible(rows: &[MenuRow], trailing: bool, width: Pixels, window: &Window) -> usize {
    use breadcrumb_bar::{AFTER, ARROW, BEFORE, EDIT_INSET, PARENTS, ROOT, START};
    let scale = window.scale_factor();
    let laid = |lengths: &[f32]| crate::text_mode::laid_sum(lengths, scale);
    let mut remaining = width - px(laid(&[START, EDIT_INSET]) + laid(&ROOT));
    let mut first = rows.len() - 1;
    for (index, (name, _)) in rows.iter().enumerate().rev() {
        let after = if trailing || index + 1 < rows.len() {
            ARROW
        } else {
            0.
        };
        remaining -= px(name_width(name, window) + laid(&[BEFORE, AFTER, after]));
        // Both sides are sums of whole pixels, but for their last bits.
        let dots = if index == 0 {
            0.
        } else {
            laid(&[BEFORE, PARENTS, AFTER])
        };
        if remaining + px(0.01) < px(dots) {
            break;
        }
        first = index;
    }
    first
}

fn chevron_button(
    index: usize,
    branch: Branch,
    menus: &Entity<ChevronMenus>,
    top: f32,
    theme: Theme,
    cx: &Context<RSExplorer>,
) -> AnyElement {
    let open = menus
        .read(cx)
        .open
        .as_ref()
        .is_some_and(|menu| menu.chevron == index);
    let rects = menus.read(cx).rects.clone();
    let menus = menus.clone();
    let root = index == PLACES_SLOT;
    let key = arrow_key(index);
    let pair = Pair {
        name: if root {
            Look::Rest
        } else {
            motion::look(cx, name_key(index))
        },
        arrow: motion::look(cx, key),
        open,
    };
    let button = keep_press(pair.arrow(
        div().id(("breadcrumb-chevron", index)).relative(),
        root,
        top,
        theme,
    ))
    .role(Role::Button)
    .aria_label(tr(Text::ShowFolders))
    .aria_expanded(open)
    .on_hover(motion::tracker(key, cx.entity().downgrade()))
    .child(icon(
        if open {
            Icon::ChevronDownMedium
        } else {
            Icon::ChevronRightMedium
        },
        breadcrumb_bar::ARROW_GLYPH,
        pair.ink(theme),
    ))
    .child(
        canvas(
            move |bounds, _, _| {
                if let Some(slot) = rects.borrow_mut().get_mut(index) {
                    *slot = Some(bounds);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .size_full(),
    )
    .expands(cx, move |app, window, cx| {
        toggle_chevron(app, &menus, index, branch.clone(), window, cx);
    });
    motion::track_press(button, key, cx).into_any_element()
}

/// A name and the arrow after it take each other's looks into account.
fn name_key(slot: usize) -> u64 {
    motion::key("breadcrumb-name", slot)
}

fn arrow_key(slot: usize) -> u64 {
    motion::key("breadcrumb-chevron", slot)
}

/// Opens a chevron's list, or closes it when it is the one open. A folder's list is read off
/// the frame, as Explorer fills its own a moment after the press.
fn toggle_chevron(
    app: &RSExplorer,
    menus: &Entity<ChevronMenus>,
    index: usize,
    branch: Branch,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    if menus
        .read(cx)
        .open
        .as_ref()
        .is_some_and(|menu| menu.chevron == index)
    {
        close_chevron_menu(menus, cx);
        window.focus(&app.focus_handle(cx), cx);
        return;
    }
    // A folder opened with Down immediately focuses its first child.
    // A pointer opening keeps the default target without a focus ring.
    let picker = match &branch {
        Branch::Folder(_) => Picker::first(window.last_input_was_keyboard()),
        Branch::Hidden(_) => Picker::first(false),
        Branch::Places | Branch::Drives => Picker::default(),
    };
    let rows = match &branch {
        Branch::Places | Branch::Folder(_) => None,
        Branch::Drives => {
            let volumes = Volumes::shared(cx);
            let volumes = volumes.read(cx);
            Some(
                app.locations
                    .iter()
                    .filter(|location| location.section == Section::Drive)
                    .map(|drive| (volumes.label(&drive.path), drive.path.clone()))
                    .collect(),
            )
        }
        Branch::Hidden(segments) => Some(segments.clone()),
    };
    if rows.as_ref().is_some_and(Vec::is_empty) {
        close_chevron_menu(menus, cx);
        window.focus(&app.focus_handle(cx), cx);
        return;
    }
    let restore = app
        .sections
        .trail
        .target(window)
        .filter(|handle| handle.is_focused(window))
        .unwrap_or_else(|| app.focus_handle(cx));
    let show_hidden = app.show_hidden;
    menus.update(cx, |menus, cx| {
        let focus = menus.focus.clone();
        let blur = cx.on_blur(&focus, window, |menus, _, cx| {
            if menus.open.take().is_some() {
                cx.notify();
            }
        });
        let activation = cx.observe_window_activation(window, |menus, window, cx| {
            if !window.is_window_active() && menus.open.take().is_some() {
                cx.notify();
            }
        });
        let bounds = cx.observe_window_bounds(window, |menus, _, cx| {
            if menus.open.take().is_some() {
                cx.notify();
            }
        });
        let button = menus.rects.borrow().get(index).copied().flatten();
        let desktop = Desktop::new(
            window,
            button.unwrap_or_default().center(),
            crate::shell::capture::client_work_area(),
            cx,
        );
        let read = if rows.is_none() {
            let restore = restore.clone();
            let task = cx.background_spawn(async move {
                let folders = match branch {
                    Branch::Places => listing::sources::desktop_folders(show_hidden),
                    Branch::Folder(path) if path == Path::new(listing::DESKTOP_PLACE) => {
                        listing::sources::desktop_folders(show_hidden)
                    }
                    Branch::Folder(path) if path == Path::new(listing::LINUX_PLACE) => {
                        crate::network::tree_children(crate::network::Place::Linux)
                            .into_iter()
                            .map(|child| (child.name, child.path))
                            .collect()
                    }
                    Branch::Folder(path) => listing::folder_names(&path),
                    Branch::Hidden(_) | Branch::Drives => unreachable!(),
                };
                Arc::new(
                    folders
                        .into_iter()
                        .map(|(name, path)| (SharedString::from(name), path))
                        .collect::<Vec<_>>(),
                )
            });
            Some(cx.spawn_in(window, async move |this, cx| {
                let folders = task.await;
                let _ = this.update_in(cx, |menus, window, cx| {
                    let Some(menu) = menus.open.as_mut() else {
                        return;
                    };
                    if folders.is_empty() {
                        menus.open = None;
                        if menus.focus.is_focused(window) {
                            window.focus(&restore, cx);
                        }
                    } else {
                        menu.rows = Some(folders);
                    }
                    cx.notify();
                });
            }))
        } else {
            None
        };
        window.focus(&focus, cx);
        menus.open = Some(ChevronMenu {
            chevron: index,
            restore,
            _read: read,
            width: OnceCell::new(),
            rows: rows.map(Arc::new),
            picker,
            desktop,
            _blur: blur,
            _activation: activation,
            _bounds: bounds,
        });
        cx.notify();
    });
}

fn close_chevron_menu(menus: &Entity<ChevronMenus>, cx: &mut gpui::App) {
    menus.update(cx, |menus, cx| {
        if menus.open.take().is_some() {
            cx.notify();
        }
    });
}

/// Measure a bounded number of labels once the folder answers. A large directory
/// still opens in the space of a single viewport without laying out every child.
fn list_width(rows: &[MenuRow], overflow: bool, window: &Window) -> Pixels {
    let style = window.text_style();
    let mut width = px(96.);
    for (name, _) in rows.iter().take(128) {
        let mut run = style.to_run(name.len());
        run.font = crate::text_mode::control_font();
        let line = window
            .text_system()
            .shape_line(name.clone(), px(14.), &[run], None);
        // WinUI gives the words whole pixels.
        let scale = window.scale_factor();
        let words = px((f32::from(line.width()) * scale).ceil() / scale);
        width = width.max(words + px(if overflow { 32. } else { 31. }));
    }
    if rows.len() > 128 {
        width = width.max(px(300.));
    }
    width
}

pub(super) fn chevron_menu(window: &mut Window, cx: &mut Context<RSExplorer>) -> Option<Deferred> {
    let menus = chevron_menus(window, cx);
    chevron_list(menus, window, cx)
}

/// Draws the open list, in the window of the trail or in one of its own.
fn chevron_list(
    menus: Entity<ChevronMenus>,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Option<Deferred> {
    let state = menus.read(cx);
    let menu = state.open.as_ref()?;
    let index = menu.chevron;
    let overflow = index == OVERFLOW_SLOT;
    let restore = menu.restore.clone();
    let focus = state.focus.clone();
    let rect = state.rects.borrow().get(index).copied().flatten();
    let desktop = menu.desktop.clone();
    let owned = window.window_handle() == desktop.owner;
    let Some(rect) = rect.filter(|_| !owned || focus.is_focused(window)) else {
        close_chevron_menu(&menus, cx);
        return None;
    };
    let workspace = cx.entity();
    // The same chevron's release is its own toggle.
    let dismiss = {
        let (menus, workspace) = (menus.clone(), workspace.clone());
        move |window: &mut Window, cx: &mut gpui::App| {
            close_chevron_menu(&menus, cx);
            window.focus(&workspace.read(cx).focus_handle(cx), cx);
        }
    };
    let proxy = {
        let (desktop, focus, dismiss) = (desktop.clone(), focus.clone(), dismiss.clone());
        move |cx: &mut gpui::App| {
            desktop.proxy(&focus, picker::KEYS, cx, move |window, cx| {
                if !rect.contains(&window.mouse_position()) {
                    dismiss(window, cx);
                }
            })
        }
    };
    if desktop.away(window) {
        return Some(proxy(cx));
    }
    let room = desktop.room(window);
    let menu = menus.read(cx).open.as_ref()?;
    let width = menu
        .rows
        .as_ref()
        .map_or(px(150.), |rows| {
            *menu
                .width
                .get_or_init(|| list_width(rows, overflow, window))
        })
        .min(room.width);
    let rows = menu.rows.clone().unwrap_or_default();
    let theme = Theme::for_window(window);
    let kind = if overflow { Kind::Parents } else { Kind::Menu };
    let count = rows.len();
    let active = menu.picker.highlighted();
    let mouse = menus.clone();
    let pointer_workspace = workspace.clone();
    let picker = menu.picker.clone();
    let spec = Panel {
        kind,
        id: "breadcrumb-menu",
        label: tr(Text::Folders),
        width,
        room,
        count: count.max(1),
    };
    let at = breadcrumb_bar::menu_place(
        match index {
            OVERFLOW_SLOT => Part::Overflow,
            PLACES_SLOT => Part::Root,
            _ => Part::Segment,
        },
        rect,
        spec.size(cx),
        &desktop,
        window,
    );
    let pointer = desktop.clone();
    let panel = picker.panel(spec, window, cx, move |range, _| {
        if rows.is_empty() {
            return vec![
                picker::row(
                    "breadcrumb-reading",
                    kind,
                    None,
                    tr(Text::Loading).into(),
                    false,
                    theme,
                )
                .text_color(rgb(theme.muted))
                .a11y_synthetic_children(|builder| builder.parent_node().set_disabled()),
            ];
        }
        range
            .map(|row| {
                let (name, destination) = &rows[row];
                let path = destination.clone();
                let menus = mouse.clone();
                let workspace = pointer_workspace.clone();
                let choose = Rc::new(pointer.dispatch(
                    move |event: gpui::ClickEvent, window, cx| {
                        if event.standard_click() || event.is_middle_click() {
                            close_chevron_menu(&menus, cx);
                            activate_path(&workspace, &path, &event, window, cx);
                        }
                    },
                ));
                let other = choose.clone();
                picker::row(
                    ("breadcrumb-folder", row),
                    kind,
                    None,
                    name.clone(),
                    active == Some(row),
                    theme,
                )
                .on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    choose(event.clone(), window, cx)
                })
                .on_aux_click(move |event, window, cx| {
                    cx.stop_propagation();
                    other(event.clone(), window, cx)
                })
            })
            .collect()
    });
    let keys = menus.clone();
    let outside = desktop.dispatch(move |(), window, cx| dismiss(window, cx));
    let escape = desktop.dispatch({
        let menus = menus.clone();
        move |(), window, cx| {
            close_chevron_menu(&menus, cx);
            window.focus(&restore, cx);
        }
    });
    let open = desktop.dispatch({
        let menus = menus.clone();
        move |path: PathBuf, window, cx| {
            close_chevron_menu(&menus, cx);
            workspace.update(cx, |app, cx| {
                app.dispatch(Command::Navigate(path), window, cx)
            });
        }
    });
    let panel = panel
        .track_focus(desktop.key_target(window, &focus))
        .on_mouse_down_out(move |event, window, cx| {
            if !owned || !rect.contains(&event.position) {
                outside((), window, cx);
            }
        })
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            let key = match &event.keystroke {
                key if overflow
                    && key.key == "tab"
                    && key.modifiers == gpui::Modifiers::shift() =>
                {
                    "shift-tab"
                }
                key if key.modifiers.modified() => return,
                key => key.key.as_str(),
            };
            match key {
                "escape" => escape((), window, cx),
                "enter" | "space" => {
                    let target = keys.read(cx).open.as_ref().and_then(|menu| {
                        menu.rows
                            .as_ref()?
                            .get(menu.picker.active?)
                            .map(|(_, path)| path.clone())
                    });
                    if let Some(path) = target {
                        open(path, window, cx);
                    }
                }
                key => {
                    let handled = keys.update(cx, |menus, cx| {
                        let Some(menu) = menus.open.as_mut() else {
                            return false;
                        };
                        let Some(rows) = &menu.rows else { return false };
                        if !menu.picker.menu_key(key, rows.len(), kind)
                            && !menu.picker.type_to_select(key, rows, |row| row.0.as_ref())
                        {
                            return false;
                        }
                        cx.notify();
                        true
                    });
                    if !handled {
                        return;
                    }
                }
            }
            cx.stop_propagation();
        });
    let panel = motion::popup(panel, ("breadcrumb-flyout", index).into(), false);
    let content = deferred(anchored().position(at).child(crate::native_view::over(
        crate::text_mode::grayscale_text(panel),
        8.,
    )))
    .with_priority(2);
    let (view, menus) = (cx.weak_entity(), menus.downgrade());
    let draw = move |window: &mut Window, cx: &mut gpui::App| {
        let menus = menus.upgrade()?;
        view.update(cx, |_, cx| chevron_list(menus, window, cx))
            .ok()
            .flatten()
    };
    Some(desktop.settle(content, window, cx, true, draw, proxy))
}

fn segment_button(
    id: impl Into<ElementId>,
    label: SharedString,
    path: PathBuf,
    // Where its arrow is, if it has one.
    slot: Option<usize>,
    theme: Theme,
    window: &Window,
    cx: &Context<RSExplorer>,
) -> AnyElement {
    let key = slot.map_or_else(|| motion::key("breadcrumb", &path), name_key);
    let pair = Pair {
        name: motion::look(cx, key),
        arrow: slot.map_or(Look::Rest, |slot| motion::look(cx, arrow_key(slot))),
        open: false,
    };
    let full_path = if path == Path::new(THIS_PC_PLACE) || listing::namespace_name(&path).is_some()
    {
        label.clone()
    } else {
        SharedString::from(path.to_string_lossy().into_owned())
    };
    let workspace = cx.entity();
    let choose = move |event: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
        activate_path(&workspace, &path, event, window, cx);
    };
    let segment = keep_press(pair.name(div().id(id).relative(), slot.is_none(), theme))
        .role(Role::Button)
        .aria_label(label.clone())
        .aria_description(full_path.clone())
        .flex()
        .items_start()
        .min_w_0()
        .pl(px(breadcrumb_bar::BEFORE))
        .pr(px(breadcrumb_bar::AFTER))
        .pt(px(breadcrumb_bar::NAME_TOP))
        .line_height(px(breadcrumb_bar::NAME_LINE))
        .on_hover(motion::tracker(key, cx.entity().downgrade()))
        .tooltip(move |_, cx| tooltip(full_path.as_ref(), "", cx))
        // Explorer opens the folder a segment names; the current folder's own segment reads
        // it again rather than turning the trail into a path to edit.
        .on_click(choose.clone())
        .on_aux_click(choose)
        .child(
            div()
                .w(px(name_width(&label, window)))
                .min_w_0()
                .whitespace_nowrap()
                .overflow_hidden()
                .child(label),
        );
    motion::track_press(segment, key, cx).into_any_element()
}

/// One button standing in for every ancestor the trail has no room for. Like the ellipsis of
/// Explorer's breadcrumb bar it opens a list of the segments it hides, the nearest first.
fn overflow_button(
    hidden: Vec<MenuRow>,
    menus: &Entity<ChevronMenus>,
    theme: Theme,
    cx: &Context<RSExplorer>,
) -> AnyElement {
    let open = menus
        .read(cx)
        .open
        .as_ref()
        .is_some_and(|menu| menu.chevron == OVERFLOW_SLOT);
    let rects = menus.read(cx).rects.clone();
    let menus = menus.clone();
    let key = motion::key("breadcrumb", "overflow");
    let look = motion::look(cx, key);
    let button = keep_press(div().id("breadcrumb-overflow"))
        .role(Role::Button)
        .aria_label(tr(Text::ShowFolders))
        .aria_expanded(open)
        .flex()
        .flex_none()
        .items_start()
        .relative()
        .h(px(24.))
        .pl(px(breadcrumb_bar::BEFORE))
        .pr(px(breadcrumb_bar::AFTER))
        .pt(px(breadcrumb_bar::PARENTS_TOP[0]))
        .rounded(px(4.))
        .on_hover(motion::tracker(key, cx.entity().downgrade()))
        .child(
            div()
                .flex_none()
                .mt(px(breadcrumb_bar::PARENTS_TOP[1]))
                .child(icon(
                    Icon::AddressMore,
                    breadcrumb_bar::PARENTS,
                    match look {
                        Look::Held => theme.second_ink(),
                        _ => rgb(theme.text),
                    },
                )),
        )
        .child(
            canvas(
                move |bounds, _, _| {
                    if let Some(slot) = rects.borrow_mut().get_mut(OVERFLOW_SLOT) {
                        *slot = Some(bounds);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .expands(cx, move |app, window, cx| {
            toggle_chevron(
                app,
                &menus,
                OVERFLOW_SLOT,
                Branch::Hidden(hidden.clone()),
                window,
                cx,
            );
        });
    let shown = if open { Look::Held } else { look };
    let button = motion::track_press(button, key, cx);
    motion::subtle(button, key, shown, theme, false)
}
