//! Connect native OLE drags to the same GPUI hit boxes as local drags.
//! No duplicate layout geometry, no coordinate approximation at high DPI.

use crate::shell::drag::{self, Event, Onto};
use gpui::{App, AsyncApp, FileDropEvent, Global, PlatformInput, Window, point, px};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(test)]
mod tests;

#[derive(Default)]
struct Probe {
    probing: bool,
    /// What the innermost thing under the pointer said, which can be that it takes nothing.
    hit: Option<Option<Onto>>,
    highlighted: Option<Arc<Path>>,
}
impl Global for Probe {}

/// Whether Windows is asking what is under a drag of its own.
pub(super) fn probing(cx: &App) -> bool {
    cx.try_global::<Probe>().is_some_and(|probe| probe.probing)
}

/// Answers what is under the pointer, if Windows is asking.
pub(super) fn found(onto: impl FnOnce() -> Option<Onto>, cx: &mut App) -> bool {
    if !probing(cx) {
        return false;
    }
    // Mouse events bubble from the innermost hit to the background. Don't
    // replace the folder under the pointer with its enclosing list.
    cx.default_global::<Probe>().hit.get_or_insert_with(onto);
    true
}

pub(super) fn candidate(folder: &super::FolderTarget, cx: &mut App) {
    let onto =
        (folder.available() && folder.path.is_absolute()).then(|| Onto::Item(folder.path.clone()));
    found(|| onto, cx);
}

pub(super) fn highlighted(path: &Path, cx: &App) -> bool {
    cx.try_global::<Probe>()
        .is_some_and(|probe| probe.highlighted.as_deref() == Some(path))
}

pub(crate) fn install(window: &Window, cx: &App) {
    let Some(hwnd) = crate::owner_hwnd(window) else {
        return;
    };
    let context = window.to_async(cx);
    // AsyncWindowContext uses a fallible app borrow. Reject a reentrant hit
    // while another message is rendering instead of guessing a destination.
    if let Err(error) = drag::register(hwnd, move |event| {
        context
            .clone()
            .update(|window, cx| receive(event, window, cx))
            .ok()
            .flatten()
    }) {
        eprintln!("RSExplorer could not register this window for Shell drops. {error}");
    }
}

fn receive(event: Event, window: &mut Window, cx: &mut App) -> Option<Onto> {
    match event {
        Event::Hit { x, y, enter } => {
            let scale = window.scale_factor();
            let position = point(px(x as f32 / scale), px(y as f32 / scale));
            let event = if enter || !cx.has_active_drag() {
                *cx.default_global::<super::Hovering>() = Default::default();
                FileDropEvent::Entered {
                    position,
                    paths: Default::default(),
                }
            } else {
                FileDropEvent::Pending { position }
            };
            let probe = cx.default_global::<Probe>();
            probe.probing = true;
            probe.hit = None;
            cx.default_global::<super::Hovering>().in_tree = false;
            window.dispatch_event(PlatformInput::FileDrop(event), cx);
            let hover = cx.default_global::<super::Hovering>();
            if !hover.in_tree && hover.tree.take().is_some() {
                window.refresh();
            }
            let probe = cx.default_global::<Probe>();
            probe.probing = false;
            return probe.hit.take().flatten();
        }
        Event::Pin(folders, gap) => {
            if let Some(pane) = cx.default_global::<super::Hovering>().pane.take() {
                let _ = pane.update(cx, |app, cx| {
                    app.dispatch(crate::app::Command::PinBetween { folders, gap }, window, cx);
                });
            }
        }
        Event::Highlight(path) => {
            cx.default_global::<Probe>().highlighted = path;
            window.refresh();
        }
        Event::Exit => {
            *cx.default_global::<Probe>() = Probe::default();
            *cx.default_global::<super::Hovering>() = Default::default();
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Exited), cx);
        }
    }
    None
}

pub(super) fn handoff(
    window: &mut Window,
    cx: &mut App,
    paths: Arc<[PathBuf]>,
    right: bool,
    access: drag::Access,
) -> bool {
    let Some(owner) = crate::owner_hwnd(window) else {
        return false;
    };
    if paths.is_empty()
        || !paths
            .iter()
            .all(|path| path.is_absolute() && path.file_name().is_some())
        || !drag::captured(owner, right)
    {
        return false;
    }
    if right {
        *cx.default_global::<super::Hovering>() = Default::default();
    } else if !super::cancel_active(window, cx) {
        return false;
    }
    cx.spawn(async move |_: &mut AsyncApp| {
        drag::start(owner, &paths, right, access);
    })
    .detach();
    true
}
