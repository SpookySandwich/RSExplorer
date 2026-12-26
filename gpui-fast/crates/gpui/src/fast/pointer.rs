//! Whether the pointer is in the window, for hit testing.
//!
//! `MouseExited` carries the exit position, which lies on the window edge and
//! so is still inside hitboxes flush with that edge (such as maximized title
//! bar buttons on X11). Hit testing ignores the last position from the exit
//! until the next pointer event, so those hitboxes stop showing as hovered.

use crate::{DispatchPhase, FileDropEvent, Frame, HitTest, MouseExitEvent, PlatformInput, Window};

/// Win32 can route wheel messages to an HWND the pointer has never
/// entered. An untracked HWND starts outside until the first entry.
/// Other backends supply their own initial pointer position.
pub(crate) fn initially_outside(platform: &dyn crate::PlatformWindow, hovered: bool) -> bool {
    cfg!(target_os = "windows")
        && !hovered
        && platform.window_handle().is_ok_and(|handle| {
            matches!(
                handle.as_raw(),
                raw_window_handle::RawWindowHandle::Win32(_)
            )
        })
}

/// Modifier taps are dispatched on release. A pointer chord such as Alt+drag
/// must not also activate the Alt binding. On Windows a bare Alt release is
/// keyboard navigation, even when the preceding input came from a mouse.
///
/// Files dragged over the window are pointer input too. The system tells of
/// them in no other event, so a key pressed before the drag would otherwise
/// keep every element from being hovered, and so from taking the drop.
pub(crate) fn note_input<T>(
    outside: &mut bool,
    event: &PlatformInput,
    previous: crate::Modifiers,
    used: &mut bool,
    modality: &mut T,
    keyboard: T,
    mouse: T,
) {
    if let PlatformInput::FileDrop(
        FileDropEvent::Entered { .. }
        | FileDropEvent::Pending { .. }
        | FileDropEvent::Submit { .. },
    ) = event
    {
        *modality = mouse;
    }

    match event {
        PlatformInput::MouseDown(_)
        | PlatformInput::MouseUp(_)
        | PlatformInput::Scroll(_)
        | PlatformInput::Touch(_)
        | PlatformInput::Pinch(_)
        | PlatformInput::FileDrop(_) => *used = true,
        PlatformInput::ModifiersChanged(change)
            if cfg!(target_os = "windows")
                && !*used
                && previous.alt
                && previous.number_of_modifiers() == 1
                && change.modifiers.number_of_modifiers() == 0 =>
        {
            *modality = keyboard;
        }
        _ => {}
    }

    match event {
        PlatformInput::MouseExited(_) => *outside = true,
        PlatformInput::Scroll(_) if cfg!(target_os = "windows") => {}
        PlatformInput::KeyDown(_)
        | PlatformInput::KeyUp(_)
        | PlatformInput::ModifiersChanged(_)
        | PlatformInput::MousePressure(_)
        | PlatformInput::FileDrop(FileDropEvent::Exited | FileDropEvent::Ended) => {}
        _ => *outside = false,
    }
}

/// A wheel event's position still targets a scrollable pane when the
/// pointer is outside. It does not establish the hover for future frames.
pub(crate) fn input_hit_test(window: &Window, event: &dyn std::any::Any) -> HitTest {
    if window.fast_pointer_outside && event.is::<crate::ScrollEvent>() {
        // Keep the scroll recipients, but let no hover read (including
        // one during event dispatch or prepaint) see them as hovered.
        let mut targets = window.rendered_frame.hit_test(window.mouse_position);
        targets.hover_hitbox_count = 0;
        targets
    } else {
        hit_test(window, &window.rendered_frame)
    }
}

/// Hit tests `frame` at the pointer, or nothing while the pointer is outside.
pub(crate) fn hit_test(window: &Window, frame: &Frame) -> HitTest {
    if window.fast_pointer_outside {
        HitTest::default()
    } else {
        frame.hit_test(window.mouse_position)
    }
}

/// A window can lose the pointer without receiving a move outside the
/// tooltip's origin. Drop both a pending delay and already visible content.
/// This is also used by text, which shares the div's tooltip machinery.
pub(crate) fn dismiss_on_exit(
    tooltip: &std::rc::Rc<std::cell::RefCell<Option<crate::ActiveTooltip>>>,
    window: &mut Window,
) {
    let tooltip = tooltip.clone();
    window.on_mouse_event(move |_: &MouseExitEvent, phase, window, _| {
        if phase == DispatchPhase::Capture {
            crate::clear_active_tooltip(&tooltip, window);
        }
    });
}

/// Records the hover state an element paints with, so the next mouse move compares against
/// what is on screen. An element can become hovered without a mouse move (an occluding overlay
/// closes under a still pointer); if the move that leaves it compared against a stale `false`,
/// nothing would be redrawn and the hover style would stay (gpui-kit#4072).
///
/// The pointer can also leave the window straight from a hovered element, with no mouse move
/// outside it first (macOS only sends `MouseExited`). Upstream only updates hover styles on
/// mouse moves, so `hover` and `group_hover` stayed on; clear them on the exit too
/// (gpui-kit#3552).
pub(crate) fn note_painted_hover(
    state: &Option<std::rc::Rc<std::cell::RefCell<crate::ElementHoverState>>>,
    group: bool,
    hitbox: &crate::HitboxId,
    window: &mut Window,
) {
    let Some(state) = state else {
        return;
    };
    let hovered = !window.last_input_was_touch() && hitbox.is_hovered(window);
    {
        let mut state = state.borrow_mut();
        if group {
            state.group = hovered;
        } else {
            state.element = hovered;
        }
    }

    let state = state.clone();
    let current_view = window.current_view();
    let subtrees = crate::fast::retained::enclosing_retained_subtrees(window);
    window.on_mouse_event(move |_: &MouseExitEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        let was_hovered = {
            let mut state = state.borrow_mut();
            let hovered = if group {
                &mut state.group
            } else {
                &mut state.element
            };
            std::mem::replace(hovered, false)
        };
        if was_hovered {
            crate::fast::retained::invalidate_retained_subtrees(window, &subtrees);
            cx.notify(current_view);
        }
    });
}
