//! Data shared by the open windows. A default file manager can outlive
//! its last window, but the places watchers, images, Shell catalogs and
//! text layouts should not. Keep the actual values in GPUI's typed store.
use gpui::{App, Global};

#[derive(Default)]
struct Entries(Vec<fn(&mut App)>);
impl Global for Entries {}

#[cfg(test)]
pub(crate) fn is_empty(cx: &App) -> bool {
    !cx.has_global::<Entries>()
}

pub(crate) fn set<T: Global>(cx: &mut App, value: T) {
    if !cx.has_global::<T>() {
        cx.default_global::<Entries>().0.push(|cx| {
            if cx.has_global::<T>() {
                cx.remove_global::<T>();
            }
        });
    }
    cx.set_global(value);
}

pub(crate) fn get<T: Global + Default>(cx: &mut App) -> &mut T {
    if !cx.has_global::<T>() {
        set(cx, T::default());
    }
    cx.global_mut::<T>()
}

/// The last renderer has already gone away, including its texture atlas.
/// Releasing the owners also cancels the work tied to those entities.
pub(crate) fn clear(cx: &mut App) {
    if cx.has_global::<Entries>() {
        for release in cx.remove_global::<Entries>().0 {
            release(cx);
        }
    }
}
