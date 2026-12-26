//! Which windows each entity's notifications invalidate, kept up to date
//! after every draw by touching only the entities a window started or
//! stopped drawing.

use collections::FxHashSet;

use crate::{AnyWindowHandle, App, EntityId, WindowId, WindowInvalidator, WindowKind};

/// The popups that are open.
///
/// A popup often draws for the window it came from, as a menu that reaches past
/// that window's edge does, and reads its entities to do so. Upstream then made
/// the popup their current window, so that an event of theirs was handled in the
/// popup, and in no window at all once it had closed. Here an entity that has a
/// window keeps it while a popup draws it.
#[derive(Default)]
pub(crate) struct Popups(FxHashSet<WindowId>);

impl Popups {
    pub(crate) fn opened(&mut self, window: WindowId, kind: &WindowKind) {
        if matches!(kind, WindowKind::PopUp) {
            self.0.insert(window);
        }
    }

    pub(crate) fn closed(&mut self, window: WindowId) {
        self.0.remove(&window);
    }
}

/// Whether an entity belongs to another window than the popup that drew it.
fn has_window(cx: &App, entity: &EntityId, popup: WindowId) -> bool {
    cx.current_window_by_entity
        .get(entity)
        .is_some_and(|window| *window != popup && cx.window_handles.contains_key(window))
}

/// Records that the window drew `entities` and nothing else, as
/// [`App::record_entities_accessed`] does.
///
/// Upstream removed the window's invalidator from every entity it tracked
/// before, then inserted it again for every entity it drew: four map
/// operations and a reference count round trip per entity, every frame,
/// though most frames draw the entities the last one did. A window's
/// invalidator never changes and an entity's entry for the window exists
/// exactly while the window tracks it (only this function, the release of
/// the entity and the window's removal change either), so only entities that
/// left the set lose it, and only those that entered gain it. Each entity
/// drawn still makes the window its current window, as upstream's loop did,
/// unless the window is one of the [`Popups`].
pub(crate) fn record_entities_accessed(
    cx: &mut App,
    window_handle: AnyWindowHandle,
    invalidator: WindowInvalidator,
    entities: &FxHashSet<EntityId>,
) {
    let window_id = window_handle.id;
    let popup = cx.popups.0.contains(&window_id);
    let mut tracked_entities = std::mem::take(cx.tracked_entities.entry(window_id).or_default());
    for entity in tracked_entities.iter() {
        if !entities.contains(entity)
            && let Some(windows) = cx.window_invalidators_by_entity.get_mut(entity)
        {
            windows.remove(&window_id);
        }
    }
    for entity in entities.iter() {
        if !tracked_entities.contains(entity) {
            cx.window_invalidators_by_entity
                .entry(*entity)
                .or_default()
                .insert(window_id, invalidator.clone());
        }
        if !popup || !has_window(cx, entity, window_id) {
            cx.current_window_by_entity.insert(*entity, window_id);
        }
    }
    tracked_entities.clear();
    tracked_entities.extend(entities.iter().copied());
    cx.tracked_entities.insert(window_id, tracked_entities);
}
