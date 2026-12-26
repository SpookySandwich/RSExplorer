//! Things held over what is around the file list. The tabs and the bars take nothing themselves:
//! wherever nothing else does, a drop goes to the folder in view. The navigation pane lights the
//! row under the pointer or draws a line between two, whether or not a drop there does anything.
//!
//! Windows has the drag from the moment it leaves the list, as it does everywhere in File Explorer.
use super::{Hovering, RightDrag, native};
use crate::{
    app::RSExplorer,
    shell::drag::Onto,
    tree_view::{Layout, Spot},
};
use gpui::{
    App, EntityId, InteractiveElement, MouseButton, MouseMoveEvent, Pixels, ScrollHandle,
    WeakEntity, Window,
};
use std::{
    path::Path,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// How long something is held over a closed branch of the pane before it opens.
const OPEN_DELAY: Duration = Duration::from_secs(1);

/// What a drag is held over in a navigation pane.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct OverTree {
    owner: EntityId,
    spot: Spot,
    since: Instant,
}

/// Tells Windows what is under a drag it has, or gives it the one the pointer has brought here.
fn over(
    event: &MouseMoveEvent,
    onto: impl FnOnce() -> Option<Onto>,
    window: &mut Window,
    cx: &mut App,
) {
    if native::found(onto, cx) || !cx.has_active_drag() && !super::dragging(cx) {
        return;
    }
    let right = event.pressed_button == Some(MouseButton::Right);
    let Some((paths, access)) = cx
        .try_global::<Hovering>()
        .filter(|hover| hover.right == right && event.pressed_button.is_some())
        .and_then(|hover| Some((hover.source.as_ref()?.upgrade()?, hover.access)))
    else {
        return;
    };
    if native::handoff(window, cx, paths, right, access) {
        if right {
            cx.default_global::<RightDrag>().0 = None;
        }
        window.refresh();
        cx.stop_propagation();
    }
}

/// Takes what is dropped on an element, unless something inside it does, for the folder in view.
pub(crate) fn frame<E: InteractiveElement>(element: E, folder: Option<Arc<Path>>) -> E {
    element.on_mouse_move(move |event, window, cx| {
        over(event, || folder.clone().map(Onto::Item), window, cx);
    })
}

/// Takes nothing above this height, and leaves what is under it to the frame.
pub(crate) fn nowhere<E: InteractiveElement>(element: E, height: Pixels) -> E {
    element.on_mouse_move(move |event, window, cx| {
        if event.position.y < height {
            over(event, || None, window, cx);
        }
    })
}

/// What a drag is held over in a pane.
pub(crate) fn over_tree(owner: EntityId, cx: &App) -> Option<Spot> {
    cx.try_global::<Hovering>()?
        .tree
        .filter(|tree| tree.owner == owner)
        .map(|tree| tree.spot)
}

#[allow(clippy::too_many_arguments)]
/// A navigation pane. `at` says where a point of it is, `onto` what a drop there goes to, and
/// `open` opens a branch.
pub(crate) fn tree<E: InteractiveElement>(
    element: E,
    owner: EntityId,
    pane: WeakEntity<RSExplorer>,
    handle: ScrollHandle,
    at: impl Fn(Pixels) -> Option<Spot> + 'static,
    onto: impl Fn(Spot) -> Option<Onto> + 'static,
    open: impl Fn(usize, &mut App) + 'static,
) -> E {
    let open = Rc::new(open);
    element.on_mouse_move(move |event, window, cx| {
        let spot = at(Layout::from_top(&handle, event.position.y));
        over(event, || spot.and_then(&onto), window, cx);
        if !native::probing(cx) {
            return;
        }
        let hover = cx.default_global::<Hovering>();
        hover.in_tree = true;
        hover.pane = Some(pane.clone());
        if hover.tree.map(|tree| (tree.owner, tree.spot)) == spot.map(|spot| (owner, spot)) {
            return;
        }
        let since = Instant::now();
        let held = spot.map(|spot| OverTree { owner, spot, since });
        hover.tree = held;
        window.refresh();
        let Some(Spot::On(index)) = spot else {
            return;
        };
        let open = open.clone();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(OPEN_DELAY).await;
            cx.update(|cx| {
                if cx
                    .try_global::<Hovering>()
                    .is_some_and(|hover| hover.tree == held)
                {
                    open(index, cx);
                }
            });
        })
        .detach();
    })
}
