//! Dragging items inside RSExplorer.
//!
//! Explorer's drag holds the item's own picture, a little faded, with a badge counting a
//! selection, and a tip under it naming what letting go does: "Move to Alpha folder". The
//! folder under the pointer takes a highlight, however long it is held there: only a branch of
//! the navigation pane opens under a drag. Escape puts the drag down where it started.
//!
//! What a drop does follows the Shell: one volume moves, two volumes copy, Ctrl copies, Shift
//! moves. Alt and Ctrl+Shift create a shortcut using the Windows Shell.

use crate::locale::{Text, tr, trf};
mod frame;
mod native;
pub(crate) use frame::{frame, nowhere, over_tree, tree};
mod receiver;
use receiver::Receiver;
pub(crate) use receiver::takes_files;
mod scroll;
pub(crate) use native::install;
pub(crate) use scroll::edge_scroll;

use crate::listing::paths::{self, same_volume};
use crate::shell::TransferMode;
use crate::shell::drag::{Access, Held};
use std::{
    cell::OnceCell,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use gpui::{
    AnyElement, App, AppContext, AsyncApp, Context, Deferred, DispatchPhase, ExternalPaths,
    FontWeight, Global, InteractiveElement, IntoElement, KeyDownEvent, Modifiers, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, StyledImage, WeakEntity, Window,
    WindowAppearance, anchored, deferred, div, img, point, px, rgb,
};

use crate::{
    app::{Command, RSExplorer},
    fluent::Theme,
    shell_icons::{IconKey, IconState, ShellIcons},
};

/// What a drag carries: the paths it will transfer and whether the first of them is a folder,
/// for the picture the pointer holds.
#[derive(Default)]
pub(crate) struct DragPaths {
    // GPUI registers the typed value during paint and calls the constructor at the drag threshold.
    carried: OnceCell<(Arc<[PathBuf]>, bool, Access)>,
}

impl DragPaths {
    fn paths(&self) -> &[PathBuf] {
        self.carried
            .get()
            .map(|(paths, ..)| paths.as_ref())
            .unwrap_or_default()
    }
    fn access(&self) -> Access {
        self.carried
            .get()
            .map(|carried| carried.2)
            .unwrap_or_default()
    }
}

/// Capture selection when a real row starts dragging, without cloning paths during list paint.
pub(crate) fn source<E: StatefulInteractiveElement>(
    element: E,
    index: usize,
    rows_revision: u64,
    expected_path: Arc<Path>,
    receiver: WeakEntity<RSExplorer>,
) -> E {
    source_paths(element, move |cx| {
        receiver
            .upgrade()
            .map(|receiver| snapshot(receiver.read(cx), index, rows_revision, &expected_path))
            .unwrap_or_default()
    })
}

/// Defer the path snapshot until the drag threshold has been crossed.
/// Each surface checks its own current selection and listing identity.
pub(crate) fn source_paths<E: StatefulInteractiveElement>(
    element: E,
    paths: impl Fn(&App) -> (Vec<PathBuf>, bool, Access) + 'static,
) -> E {
    element.on_drag(DragPaths::default(), move |drag, offset, _, cx| {
        let carried = drag.carried.get_or_init(|| {
            let (paths, folder, access) = paths(cx);
            (paths.into(), folder, access)
        });
        *cx.default_global::<Hovering>() = Hovering {
            source: Some(Arc::downgrade(&carried.0)),
            access: carried.2,
            ..Default::default()
        };
        cx.new(|_| DragLabel {
            paths: carried.0.clone(),
            folder: carried.1,
            offset,
        })
    })
}

pub(crate) fn snapshot(
    app: &RSExplorer,
    index: usize,
    rows_revision: u64,
    expected_path: &Path,
) -> (Vec<PathBuf>, bool, Access) {
    if app.rows_revision != rows_revision {
        return Default::default();
    }
    let Some(entry) = app
        .entries
        .get(index)
        .filter(|entry| entry.path == expected_path)
    else {
        return Default::default();
    };
    let selected = app.selected.contains(&index);
    if entry.is_place() || selected && app.selection_rights().is_some() {
        return Default::default();
    }
    let access = if entry.archive().is_some() || selected && app.selection_in_archive() {
        Access::Shell
    } else {
        Access::Transfer
    };
    if !selected {
        return (vec![entry.path.clone()], entry.is_dir, access);
    }
    let paths = std::iter::once(entry.path.clone())
        .chain(
            app.selected
                .iter()
                .filter(|&&other| other != index)
                .filter_map(|&other| app.entries.get(other))
                .map(|entry| entry.path.clone()),
        )
        .collect();
    (paths, entry.is_dir, access)
}

/// The folder under the pointer during a drag, as the row under it last saw it: what a drop
/// would do.
#[derive(Default)]
struct Hovering {
    access: Access,
    target: Option<Hovered>,
    // The drag owns the snapshot. Leaving the pointer outside a target
    // or closing a window must not keep a large selection alive.
    source: Option<std::sync::Weak<[PathBuf]>>,
    right: bool,
    tree: Option<frame::OverTree>,
    in_tree: bool,
    pane: Option<WeakEntity<RSExplorer>>,
    edge: Option<(gpui::EntityId, Instant)>,
    claimed: bool,
    candidate: Option<(FolderTarget, Option<DropPlan>)>,
}

struct Hovered {
    zone: Zone,
    path: Arc<Path>,
    label: SharedString,
    /// What a drop here would do: the keys, or what the volumes make of it when they say nothing.
    mode: TransferMode,
}

impl Hovering {
    fn tip(&self) -> Option<SharedString> {
        let held = self.target.as_ref()?;
        Some(held.mode.tip(&held.label))
    }
}

impl Global for Hovering {}

/// A drag held with the right button: Explorer shows the same picture, and Windows asks what
/// letting go does in a menu at the pointer instead of moving or copying the items at once.
#[derive(Default)]
struct RightDrag(Option<RightHeld>);

impl Global for RightDrag {}

// A drag owns all the pending edge and folder activations. Discard the
// whole session together so no old timer can act on a later gesture.
pub(crate) fn cancel_active(window: &mut Window, cx: &mut App) -> bool {
    if !cx.stop_active_drag(window) {
        return false;
    }
    *cx.default_global::<Hovering>() = Hovering::default();
    true
}

pub(crate) fn dragging(cx: &App) -> bool {
    cx.has_active_drag()
        || cx
            .try_global::<RightDrag>()
            .is_some_and(|drag| drag.0.is_some())
}

/// Whether a menu asks what to do with something that was let go.
pub(crate) fn asking(cx: &App) -> bool {
    cx.try_global::<RightDrag>()
        .and_then(|drag| drag.0.as_ref())
        .is_some_and(|held| held.dropped.is_some())
}

struct RightHeld {
    view: gpui::EntityId,
    paths: Arc<[PathBuf]>,
    folder: bool,
    /// What it was let go on, while the menu asks.
    dropped: Option<(Zone, Arc<Path>)>,
}

/// The appearance the window last drew with. The rows colour themselves for a drop while their
/// own tree is built, before a window can be asked for it.
#[derive(Default)]
struct Appearance(Option<WindowAppearance>);

impl Global for Appearance {}

/// Everything a drag hangs over the window: the picture a right drag holds, and the tip under it
/// naming the folder the pointer is over.
///
/// The tip cannot live in the picture: a picture is a retained tree that only a notification of
/// its own view rebuilds, while a drag lays the window out again on every mouse move. So it hangs
/// in the window's own overlay, which every frame rebuilds, and reads the folder the rows' own
/// drop feedback wrote during the frame before.
pub(crate) fn overlay(
    view: &WeakEntity<RSExplorer>,
    window: &Window,
    cx: &mut Context<RSExplorer>,
) -> Vec<Deferred> {
    // The rows colour themselves for a drop while their own tree is built, before any window can
    // be asked for the appearance.
    cx.default_global::<Appearance>().0 = Some(window.appearance());
    let theme = Theme::for_appearance(window.appearance());
    let picture = cx
        .try_global::<RightDrag>()
        .and_then(|drag| drag.0.as_ref())
        .filter(|held| held.view == view.entity_id() && held.dropped.is_none())
        .map(|held| (held.paths.clone(), held.folder));
    let mut layers = Vec::new();
    if let Some((paths, folder)) = picture {
        // A right drag holds its own picture, at the pointer's own corner as the left drag's.
        layers.push(
            deferred(
                anchored()
                    .position(window.mouse_position() + point(px(10.), px(10.)))
                    .child(crate::native_view::over(
                        drag_picture(&paths, folder, theme, window, cx),
                        0.,
                    )),
            )
            .with_priority(1),
        );
    }
    if (cx
        .try_global::<RightDrag>()
        .is_some_and(|drag| drag.0.is_some())
        || cx.has_active_drag())
        && let Some(text) = cx
            .try_global::<Hovering>()
            .and_then(|hovering| hovering.tip())
    {
        // The picture stands 48 points tall, so the pointer's corner and a little air put the
        // tip under its left edge.
        layers.push(
            deferred(
                anchored()
                    .position(window.mouse_position() + point(px(10.), px(60.)))
                    .snap_to_window_with_margin(px(6.))
                    .child(crate::view::tooltip_body(text, theme)),
            )
            .with_priority(1),
        );
    }
    layers
}

/// Asks for a frame from outside a paint, where a notification of the view is what reaches the
/// window.
fn repaint(view: &WeakEntity<RSExplorer>, cx: &mut App) {
    let _ = view.update(cx, |_, cx| cx.notify());
}

impl TransferMode {
    fn tip(self, destination: &str) -> SharedString {
        let text = match self {
            Self::Copy => Text::CopyToFolder,
            Self::Move => Text::MoveToFolder,
            Self::Link => Text::LinkInFolder,
            // Windows has no words of its own for a script, so its plain ones show.
            Self::Open if destination.is_empty() => return tr(Text::Copy).into(),
            Self::Open => Text::OpenWithProgram,
        };
        trf(text, &[&destination]).into()
    }
}

fn can_move(paths: &[PathBuf], destination: &Path) -> bool {
    paths.iter().any(|p| {
        p.parent()
            .is_none_or(|parent| !paths::looks_same(parent, destination))
    })
}

#[derive(Clone, Copy)]
struct DropPlan {
    can_move: bool,
    same_volume: bool,
    /// A zip keeps copies. There is no shortcut to make in one.
    link: TransferMode,
    /// A program is started with the files, whatever keys are held.
    opens: bool,
}

impl DropPlan {
    // This may inspect many paths. Compute it once when the pointer enters
    // a different folder, then only re-evaluate the modifier keys.
    fn for_target(paths: &[PathBuf], dest: &Path, access: Access) -> Option<Self> {
        let archive = crate::listing::sources::archive_root(dest).is_some();
        accepts(paths, dest).then(|| Self {
            can_move: access == Access::Transfer && can_move(paths, dest),
            same_volume: access == Access::Transfer
                && !archive
                && paths.iter().all(|path| same_volume(path, dest)),
            link: if archive {
                TransferMode::Copy
            } else {
                TransferMode::Link
            },
            opens: false,
        })
    }
    fn mode(self, modifiers: Modifiers) -> Option<TransferMode> {
        if modifiers.platform {
            return None;
        }
        if self.opens {
            return Some(TransferMode::Open);
        }
        if modifiers.alt || modifiers.control && modifiers.shift {
            return Some(self.link);
        }
        if modifiers.control {
            return Some(TransferMode::Copy);
        }
        if modifiers.shift || self.same_volume {
            return self.can_move.then_some(TransferMode::Move);
        }
        Some(TransferMode::Copy)
    }
}
#[cfg(test)]
fn mode_for(
    paths: &[PathBuf],
    dest: &Path,
    access: Access,
    modifiers: Modifiers,
) -> Option<TransferMode> {
    DropPlan::for_target(paths, dest, access)?.mode(modifiers)
}

#[cfg(test)]
mod effect_tests {
    use super::*;

    #[test]
    fn recent_documents_do_not_inherit_same_drive_moves_from_disk() {
        let files = [PathBuf::from(r"D:\Samples\File.png")];
        let target = Path::new(r"D:\Other");
        let mode = |access, mods| mode_for(&files, target, access, mods);
        let recent = Access::CopyOrLink;
        assert!(matches!(
            mode(Access::Transfer, Modifiers::default()),
            Some(TransferMode::Move)
        ));
        assert!(matches!(
            mode(recent, Modifiers::default()),
            Some(TransferMode::Copy)
        ));
        assert!(
            mode(
                recent,
                Modifiers {
                    shift: true,
                    ..Default::default()
                }
            )
            .is_none()
        );
        assert!(matches!(
            mode(
                recent,
                Modifiers {
                    alt: true,
                    ..Default::default()
                }
            ),
            Some(TransferMode::Link)
        ));
    }
}

/// The folder's own name for the tip: a name, or the path itself for a drive.
fn place_name(path: &Path) -> SharedString {
    match path.file_name() {
        Some(name) => SharedString::from(name.to_string_lossy().into_owned()),
        None => SharedString::from(path.display().to_string()),
    }
}

#[derive(Clone)]
struct FolderTarget {
    zone: Zone,
    path: Arc<Path>,
    receiver: WeakEntity<RSExplorer>,
}

/// Accept RSExplorer selections and native filesystem drops with folder hover feedback.
pub(crate) fn target<E: InteractiveElement + Styled>(
    element: E,
    destination: PathBuf,
    receiver: WeakEntity<RSExplorer>,
    cx: &App,
) -> E {
    let element = chosen(element, &destination, Zone::Folder, cx);
    folder_target(element, destination, receiver, Zone::Folder)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Zone {
    Background,
    Folder,
    /// A program, a script or a shortcut in the list.
    Item,
}

impl Zone {
    /// A file in a list opens what is dropped on it or passes it on.
    fn of_row(folder: bool) -> Self {
        if folder { Self::Folder } else { Self::Item }
    }
}

/// A row of a list that takes files. The row itself shows what is held over it.
pub(crate) fn row_target<E: InteractiveElement>(
    element: E,
    path: PathBuf,
    folder: bool,
    receiver: WeakEntity<RSExplorer>,
) -> E {
    take_drops(element, path, receiver, Zone::of_row(folder))
}

/// Whether letting go now would put files into this row's folder or program, or the menu that asks
/// about it is still open.
pub(crate) fn held_over(path: &Path, folder: bool, cx: &App) -> bool {
    let is = |zone: Zone, over: &Path| zone == Zone::of_row(folder) && over == path;
    let right = cx
        .try_global::<RightDrag>()
        .and_then(|drag| drag.0.as_ref());
    if let Some((zone, over)) = right.and_then(|held| held.dropped.as_ref()) {
        return is(*zone, over);
    }
    native::highlighted(path, cx)
        || (right.is_some() || cx.has_active_drag())
            && cx
                .try_global::<Hovering>()
                .and_then(|hover| hover.target.as_ref())
                .is_some_and(|held| is(held.zone, &held.path))
}

/// Accept pane background drops while leaving drag feedback to folder rows.
/// GPUI styles hovered ancestors independently of the child that consumes the drop.
pub(crate) fn background_target<E: InteractiveElement>(
    element: E,
    destination: PathBuf,
    receiver: WeakEntity<RSExplorer>,
) -> E {
    take_drops(element, destination, receiver, Zone::Background)
}

fn folder_target<E: InteractiveElement>(
    element: E,
    destination: PathBuf,
    receiver: WeakEntity<RSExplorer>,
    zone: Zone,
) -> E {
    let internal = FolderTarget {
        zone,
        path: Arc::from(destination.as_path()),
        receiver: receiver.clone(),
    };
    let external = internal.clone();
    take_drops(element, destination, receiver, zone)
        .drag_over::<DragPaths>(move |style, _, window, cx| {
            let valid = cx
                .try_global::<Hovering>()
                .and_then(|hover| hover.target.as_ref())
                .is_some_and(|target| target.zone == internal.zone && target.path == internal.path);
            internal.highlight(style, valid, window)
        })
        .drag_over::<ExternalPaths>(move |style, drag, window, cx| {
            let valid =
                native::highlighted(&external.path, cx) || accepts(drag.paths(), &external.path);
            external.highlight(style, valid, window)
        })
}

fn take_drops<E: InteractiveElement>(
    element: E,
    destination: PathBuf,
    receiver: WeakEntity<RSExplorer>,
    zone: Zone,
) -> E {
    let folder = FolderTarget {
        zone,
        path: Arc::from(destination),
        receiver,
    };
    let hit = folder.clone();
    let element = element.on_mouse_move(move |_, window, cx| {
        if cx.has_active_drag() {
            native::candidate(&hit, cx);
        }
        let Some(hover) = cx.try_global::<Hovering>() else {
            return;
        };
        if hover.claimed || (!hover.right && !cx.has_active_drag()) {
            return;
        }

        if let Some(paths) = hover.source.as_ref().and_then(|weak| weak.upgrade()) {
            let hover = cx.default_global::<Hovering>();
            hover.claimed = true;
            let plan = hover
                .candidate
                .as_ref()
                .filter(|(current, _)| current.path == hit.path)
                .map(|(_, plan)| *plan)
                .unwrap_or_else(|| hit.plan(&paths, hover.access));
            hover.candidate = Some((hit.clone(), plan));
            hit.note(plan, window, cx);
        }
    });
    let internal_drop = folder.clone();

    element
        .capture_any_mouse_up(|event, window, cx| {
            // GPUI's generic drop listener also runs for non-primary mouse releases.
            if event.button != MouseButton::Left && cancel_active(window, cx) {
                cx.stop_propagation();
            }
        })
        .on_drop::<DragPaths>(move |drag, window, cx| {
            if let Some(mode) = internal_drop
                .plan(drag.paths(), drag.access())
                .and_then(|plan| plan.mode(window.modifiers()))
            {
                internal_drop.submit(drag.paths(), mode, window, cx);
            }
        })
        .on_drop::<ExternalPaths>(move |drag, window, cx| {
            // Fallback if Windows left GPUI’s original CF_HDROP handler registered.
            folder.submit(drag.paths(), TransferMode::Copy, window, cx);
        })
}

impl FolderTarget {
    fn plan(&self, paths: &[PathBuf], access: Access) -> Option<DropPlan> {
        if self.zone != Zone::Item {
            return DropPlan::for_target(paths, &self.path, access);
        }
        match Receiver::of(&self.path)? {
            Receiver::Folder(folder) => DropPlan::for_target(paths, &folder, access),
            Receiver::Program(_) => accepts(paths, &self.path).then_some(DropPlan {
                can_move: false,
                same_volume: false,
                link: TransferMode::Open,
                opens: true,
            }),
        }
    }

    /// What is named at the pointer.
    fn label(&self) -> SharedString {
        if self.zone == Zone::Item {
            match Receiver::of(&self.path) {
                Some(Receiver::Folder(folder)) => return place_name(&folder),
                Some(Receiver::Program(name)) => return name.unwrap_or_default().into(),
                None => {}
            }
        }
        place_name(&self.path)
    }

    fn available(&self) -> bool {
        self.receiver.upgrade().is_some()
    }

    fn note(&self, plan: Option<DropPlan>, window: &mut Window, cx: &mut App) {
        let right = cx.default_global::<Hovering>().right;
        let mode = plan
            .and_then(|plan| {
                plan.mode(window.modifiers()).or_else(|| {
                    // The menu also asks about a folder's own files.
                    right.then_some(if plan.same_volume {
                        TransferMode::Move
                    } else {
                        TransferMode::Copy
                    })
                })
            })
            .filter(|_| self.available());
        if !right {
            feedback_cursor(mode, window, cx);
        }
        let Some(mode) = mode else {
            if cx.default_global::<Hovering>().target.take().is_some() {
                window.refresh();
            }
            return;
        };
        let hover = cx.default_global::<Hovering>();
        if let Some(held) = hover
            .target
            .as_mut()
            .filter(|held| held.path == self.path && held.zone == self.zone)
        {
            held.mode = mode;
            return;
        }
        hover.target = Some(Hovered {
            zone: self.zone,
            path: self.path.clone(),
            label: self.label(),
            mode,
        });
        // The row is drawn for it.
        window.refresh();
    }

    fn highlight(&self, style: StyleRefinement, valid: bool, window: &Window) -> StyleRefinement {
        if valid && self.available() {
            let theme = Theme::for_window(window);
            style
                .bg(rgb(theme.selected))
                .border_color(rgb(theme.accent))
        } else {
            style
        }
    }

    fn submit(&self, paths: &[PathBuf], mode: TransferMode, window: &mut Window, cx: &mut App) {
        let (destination, mode) = if self.zone == Zone::Item {
            match Receiver::of(&self.path) {
                Some(Receiver::Folder(folder)) => (folder, mode),
                Some(Receiver::Program(_)) => (self.path.to_path_buf(), TransferMode::Open),
                None => return,
            }
        } else {
            (self.path.to_path_buf(), mode)
        };
        if !self.available()
            || !accepts(paths, &destination)
            || mode == TransferMode::Move && !can_move(paths, &destination)
        {
            return;
        }
        *cx.default_global::<Hovering>() = Hovering::default();
        let _ = self.receiver.update(cx, |app, cx| {
            app.dispatch(
                Command::Transfer {
                    paths: paths.to_vec(),
                    destination,
                    mode,
                },
                window,
                cx,
            );
        });
    }
}

fn accepts(paths: &[PathBuf], destination: &Path) -> bool {
    // Reject obvious no-ops and drops onto or inside a source without doing filesystem I/O.
    // Windows Shell resolves aliases, reparse points, and collisions on the worker.
    !paths.is_empty()
        && destination.is_absolute()
        && paths.iter().all(|path| {
            path.is_absolute() && path.file_name().is_some() && !paths::within(destination, path)
        })
}

fn feedback_cursor(mode: Option<TransferMode>, window: &mut Window, cx: &mut App) {
    use gpui::CursorStyle;
    let style = match mode {
        Some(TransferMode::Move) => CursorStyle::Arrow,
        Some(TransferMode::Copy | TransferMode::Open) => CursorStyle::DragCopy,
        Some(TransferMode::Link) => CursorStyle::DragLink,
        None => CursorStyle::OperationNotAllowed,
    };
    if cx.active_drag_cursor_style() != Some(style) {
        cx.set_active_drag_cursor_style(style, window);
    }
}

/// The listener stays mounted while a drag passes from a page to its destination
/// folder, including when the destination is empty and has no marquee layer.
pub(crate) fn listener(view: WeakEntity<RSExplorer>) -> impl IntoElement {
    gpui::canvas(|_, _, _| (), move |_, _, window, _| listen(view, window))
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

fn listen(view: WeakEntity<RSExplorer>, window: &mut Window) {
    let escape = view.clone();
    window.on_key_event(move |event: &KeyDownEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture || event.is_held || event.keystroke.key != "escape" {
            return;
        }
        // Explorer's Escape puts down whatever the pointer is holding, leaving everything else as
        // it was.
        if cx.default_global::<RightDrag>().0.take().is_some() {
            *cx.default_global::<Hovering>() = Hovering::default();
            repaint(&escape, cx);
            cx.stop_propagation();
            return;
        }
        if cancel_active(window, cx) {
            let _ = escape.update(cx, |_, cx| cx.notify());
            cx.stop_propagation();
        }
    });
    let pointer = view.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        let right = event.pressed_button == Some(MouseButton::Right);
        if right {
            if !start_right(&pointer, event.position, cx) {
                return;
            }
        } else if !cx.has_active_drag() {
            return;
        }
        let Some((paths, access)) = cx
            .try_global::<Hovering>()
            .filter(|hover| hover.right == right)
            .and_then(|hover| Some((hover.source.as_ref()?.upgrade()?, hover.access)))
        else {
            return;
        };
        if event.pressed_button.is_some()
            && (access == Access::Shell
                || !gpui::Bounds::new(Point::default(), window.viewport_size())
                    .contains(&event.position))
            && native::handoff(window, cx, paths, right, access)
        {
            if right {
                cx.default_global::<RightDrag>().0 = None;
            }
            repaint(&pointer, cx);
            cx.stop_propagation();
            return;
        }
        repaint(&pointer, cx);
        cx.default_global::<Hovering>().claimed = false;
        window.defer(cx, move |window, cx| {
            let hover = cx.default_global::<Hovering>();
            if !hover.claimed {
                hover.target = None;
                hover.candidate = None;
                if !right {
                    feedback_cursor(None, window, cx);
                }
            }
        });
    });
    let modifiers = view.clone();
    window.on_modifiers_changed(move |_, window, cx| {
        let Some(hover) = cx.try_global::<Hovering>() else {
            return;
        };
        if !cx.has_active_drag() && !hover.right {
            return;
        }
        if let Some((target, plan)) = hover.candidate.clone() {
            target.note(plan, window, cx);
            repaint(&modifiers, cx);
        }
    });
    {
        let view = view.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if event.button == MouseButton::Right && phase == DispatchPhase::Bubble {
                right_release(&view, event.position, window, cx);
            }
            // The target may stop propagation after accepting the drop. Schedule
            // cleanup in capture so it also runs on empty space and rejected drops.
            if phase == DispatchPhase::Capture
                && event.button == MouseButton::Left
                && cx
                    .try_global::<Hovering>()
                    .is_some_and(|hover| !hover.right && hover.source.is_some())
            {
                let view = view.clone();
                window.defer(cx, move |_, cx| {
                    if !dragging(cx) {
                        *cx.default_global::<Hovering>() = Hovering::default();
                        repaint(&view, cx);
                    }
                });
            }
        });
    }
}

/// The picture the pointer holds during a left drag: the item's own Shell icon, faded, and a
/// badge counting a selection. The words for what letting go does hang below it in the window's
/// own overlay, where a moving pointer keeps them current (see `overlay`).
struct DragLabel {
    paths: Arc<[PathBuf]>,
    folder: bool,
    offset: Point<Pixels>,
}

impl Render for DragLabel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        div()
            .relative()
            .left(self.offset.x + px(10.))
            .top(self.offset.y + px(10.))
            .child(drag_picture(&self.paths, self.folder, theme, window, cx))
    }
}

/// Colours the folder a right drag would drop into, which keeps Explorer's fill while the menu
/// that letting go put up asks what to do.
fn chosen<E: Styled>(element: E, destination: &Path, zone: Zone, cx: &App) -> E {
    let target = cx
        .try_global::<RightDrag>()
        .and_then(|drag| drag.0.as_ref())
        .and_then(|held| {
            held.dropped
                .as_ref()
                .map(|(zone, path)| (*zone, path.as_ref()))
                .or_else(|| {
                    cx.try_global::<Hovering>()
                        .and_then(|hover| hover.target.as_ref())
                        .map(|hit| (hit.zone, hit.path.as_ref()))
                })
        });
    if target != Some((zone, destination)) {
        return element;
    }
    let appearance = cx
        .try_global::<Appearance>()
        .and_then(|appearance| appearance.0)
        .unwrap_or(WindowAppearance::Dark);
    let theme = Theme::for_appearance(appearance);
    element
        .bg(rgb(theme.selected))
        .border_color(rgb(theme.accent))
}

fn start_right(view: &WeakEntity<RSExplorer>, at: Point<Pixels>, cx: &mut App) -> bool {
    if let Some(held) = cx
        .try_global::<RightDrag>()
        .and_then(|drag| drag.0.as_ref())
    {
        return held.view == view.entity_id() && held.dropped.is_none();
    }
    let Ok(Some((paths, folder, access))) = view.update(cx, |app, cx| {
        crate::context_menu::ContextMenu::begin_drag(app, at, cx)
    }) else {
        return false;
    };
    if paths.is_empty() {
        return false;
    }
    let paths = Arc::<[PathBuf]>::from(paths);
    *cx.default_global::<Hovering>() = Hovering {
        source: Some(Arc::downgrade(&paths)),
        right: true,
        access,
        ..Default::default()
    };
    cx.default_global::<RightDrag>().0 = Some(RightHeld {
        view: view.entity_id(),
        paths,
        folder,
        dropped: None,
    });
    true
}

fn right_release(
    view: &WeakEntity<RSExplorer>,
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    if !cx
        .try_global::<RightDrag>()
        .is_some_and(|drag| drag.0.is_some())
    {
        let _ = view.update(cx, |app, cx| {
            crate::context_menu::release(app, at, window, cx)
        });
        return;
    }
    let active = cx.default_global::<RightDrag>();
    if !active
        .0
        .as_ref()
        .is_some_and(|held| held.view == view.entity_id() && held.dropped.is_none())
    {
        return;
    }
    let Some(held) = active.0.take() else { return };
    let hover = std::mem::take(cx.default_global::<Hovering>());
    let target = hover.target.map(|target| (target.zone, target.path));
    let target = target.filter(|(_, folder)| accepts(&held.paths, folder));
    let (Some((zone, destination)), Some(owner)) = (target, crate::owner_hwnd(window)) else {
        repaint(view, cx);
        return;
    };
    let paths = held.paths;
    cx.default_global::<RightDrag>().0 = Some(RightHeld {
        view: view.entity_id(),
        paths: paths.clone(),
        folder: held.folder,
        dropped: Some((zone, destination.clone())),
    });
    repaint(view, cx);
    let scale = window.scale_factor();
    let pixels = |at: Pixels| (at / px(1.) * scale).round() as i32;
    let at = (pixels(at.x), pixels(at.y));
    let modifiers = window.modifiers();
    let keys = Held {
        control: modifiers.control,
        shift: modifiers.shift,
        alt: modifiers.alt,
    };
    let access = hover.access;
    let view = view.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        if access == Access::Transfer {
            // The preview pane may be showing one of these. Its handler lets go first.
            let paths = paths.clone();
            cx.background_executor()
                .spawn(async move { crate::shell::preview::client::release(&paths) })
                .await;
        }
        crate::shell::drag::drop_right(owner, &paths, access, &destination, at, keys);
        cx.update(|cx| {
            cx.default_global::<RightDrag>().0 = None;
            repaint(&view, cx);
        });
    })
    .detach();
}

fn drag_picture(
    paths: &[PathBuf],
    folder: bool,
    theme: Theme,
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    let scale = window.scale_factor();
    let Some(first) = paths.first() else {
        return div().into_any_element();
    };
    let key = IconKey::for_path(first, folder, None, 48., scale);
    let image = ShellIcons::visible(&[key], window.window_handle(), cx)
        .pop()
        .and_then(IconState::ready);
    let count = paths.len();
    div()
        .relative()
        .opacity(0.7)
        .child(match image {
            Some(image) => img(image)
                .object_fit(gpui::ObjectFit::Contain)
                .size(px(48.))
                .into_any_element(),
            None => div().size(px(48.)).into_any_element(),
        })
        .children((count > 1).then(|| {
            div()
                .absolute()
                .right(px(-6.))
                .bottom(px(-6.))
                .min_w(px(16.))
                .h(px(16.))
                .px(px(3.))
                .rounded(px(8.))
                .bg(rgb(theme.accent))
                .text_color(rgb(theme.on_accent))
                .font_family("Segoe UI")
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .flex()
                .items_center()
                .justify_center()
                .child(SharedString::from(count.to_string()))
        }))
        .into_any_element()
}
