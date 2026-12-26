//! Carrying a tab. It goes to another place in its strip, into the strip of another window, or
//! into a window of its own when it is let go anywhere else. The tab in front stays in front,
//! whichever is carried, and nothing is changed before the button comes up.
use super::{Tab, Workspace, strip, strip::TabDrag};
use crate::{
    app::RSExplorer,
    carried::{Carried, on_screen},
    prefs::DisplaySettings,
    windows_ui,
};
use gpui::{
    AppContext, Context, Entity, EntityId, Modifiers, Pixels, Point, Window, WindowHandle, point,
    px, size,
};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::POINT;

/// How long the pointer rests over another place before the tabs there make room.
const REST: Duration = Duration::from_millis(200);

pub(super) struct Carry {
    pub(super) tab: TabDrag,
    card: Option<Carried>,
    /// The other window whose strip the tab is over.
    guest_of: Option<WindowHandle<Workspace>>,
    since: Instant,
}

/// A tab of another window over this one's strip.
#[derive(Clone, Copy)]
pub(super) struct Guest {
    over: usize,
    pub(super) settled: Option<usize>,
    since: Instant,
}

impl Workspace {
    /// A press only takes hold of a tab. The click chooses it, or the press itself with Ctrl.
    pub(super) fn begin_tab_drag(
        &mut self,
        id: EntityId,
        pointer: Point<Pixels>,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id() == id) else {
            return;
        };
        let top = strip::tab_top(window);
        let tab = TabDrag::new(index, pointer, self.strip, self.scroll, top);
        if modifiers.control {
            self.select(index, window, cx);
        }
        self.tab_drag = Some(Carry {
            tab,
            card: None,
            guest_of: None,
            since: Instant::now(),
        });
    }

    /// Whether a tab is being carried, and not only held.
    pub(super) fn carrying(&self) -> bool {
        self.tab_drag
            .as_ref()
            .is_some_and(|carry| carry.tab.lifted())
    }

    /// Follows the pointer. Answers whether it carries a tab.
    pub(super) fn carry_tab(
        &mut self,
        pointer: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(carry) = self.tab_drag.as_mut() else {
            return false;
        };
        let begun = carry.tab.lifted();
        if !carry.tab.track(pointer) {
            return false;
        }
        if !begun {
            let (source, grip) = (carry.tab.source, carry.tab.grip);
            let card = size(px(self.strip.width), px(strip::TAB_HEIGHT));
            let draw = self.card(source, window, cx);
            let card = Carried::lift(window, pointer, grip, card, draw, cx);
            if let Some(carry) = self.tab_drag.as_mut() {
                carry.card = card;
            }
            // Escape has to reach the window.
            if window.focused(cx).is_none() {
                window.focus(&self.focus, cx);
                self.focus_after_mount = true;
            }
            cx.notify();
        }
        let Some(carry) = self.tab_drag.as_mut() else {
            return false;
        };
        if let Some(card) = &carry.card {
            card.follow(window, pointer);
        }
        let at = on_screen(window, pointer);
        let under = at.and_then(|at| windows_ui::workspace_at(at, window, cx));
        let here =
            under.is_some_and(|under| under.window_id() == window.window_handle().window_id());
        let top = strip::tab_top(window);
        let over = here
            .then(|| carry.tab.slot(self.strip, self.scroll, top))
            .flatten();
        if over != carry.tab.over {
            carry.tab.over = over;
            carry.since = Instant::now();
            if over.is_none() {
                carry.tab.settled = None;
            } else {
                Self::settle_later(cx);
            }
            cx.notify();
        }
        let previous = carry.guest_of;
        let host = under.filter(|_| !here).zip(at).and_then(|(host, at)| {
            let takes = host.update(cx, |host, window, cx| host.offer_place(at, window, cx));
            takes.unwrap_or(false).then_some(host)
        });
        if let Some(left) = previous.filter(|left| Some(*left) != host) {
            let _ = left.update(cx, |left, _, cx| left.withdraw_place(cx));
        }
        if let Some(carry) = self.tab_drag.as_mut() {
            carry.guest_of = host;
        }
        true
    }

    /// The tabs make room where the pointer still is when it has rested.
    fn settle_later(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update(cx, |workspace, cx| {
                let rested = |since: Instant| since.elapsed() >= REST;
                if let Some(carry) = workspace.tab_drag.as_mut().filter(|c| rested(c.since)) {
                    carry.tab.settled = carry.tab.over;
                }
                if let Some(guest) = workspace.guest.as_mut().filter(|guest| rested(guest.since)) {
                    guest.settled = Some(guest.over);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether a tab of another window has a place here, at a point of the screen.
    fn offer_place(&mut self, at: POINT, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(origin) = on_screen(window, Point::default()) else {
            return false;
        };
        let scale = window.scale_factor();
        let pointer = point(
            px((at.x - origin.x) as f32 / scale),
            px((at.y - origin.y) as f32 / scale),
        );
        let before = self.guest.map_or(self.tabs.len(), |guest| guest.over);
        let top = strip::tab_top(window);
        let over = (!self.welcome)
            .then(|| self.strip.insertion(pointer, self.scroll, top, before))
            .flatten()
            .map(|over| over.min(self.tabs.len()));
        let Some(over) = over else {
            self.withdraw_place(cx);
            return false;
        };
        if self.guest.is_none_or(|guest| guest.over != over) {
            self.guest = Some(Guest {
                over,
                settled: self.guest.and_then(|guest| guest.settled),
                since: Instant::now(),
            });
            Self::settle_later(cx);
            cx.notify();
        }
        true
    }

    fn withdraw_place(&mut self, cx: &mut Context<Self>) {
        if self.guest.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn drop_tab(
        &mut self,
        pointer: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.carry_tab(pointer, window, cx) {
            self.tab_drag = None;
            return false;
        }
        let Some(carry) = self.tab_drag.take() else {
            return false;
        };
        let source = carry.tab.source;
        if let Some(target) = carry.tab.over {
            self.move_tab(source, target, cx);
        } else if let Some(host) = carry.guest_of {
            self.give_tab(source, host, window, cx);
        } else if self.tabs.len() > 1 {
            self.move_to_new_window(source, window, cx);
        }
        cx.notify();
        true
    }

    pub(crate) fn cancel_tab_drag(&mut self, cx: &mut Context<Self>) {
        let Some(carry) = self.tab_drag.take() else {
            return;
        };
        if let Some(host) = carry.guest_of {
            let _ = host.update(cx, |host, _, cx| host.withdraw_place(cx));
        }
        if carry.tab.lifted() {
            cx.notify();
        }
    }

    /// Puts a tab in another place of the strip. The same tab stays in front, and the keyboard
    /// stays on the tab it was on.
    pub(super) fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = strip::moved(self.active, from, to);
        self.tab_view.moved(from, to);
        self.tabs_changed(cx);
    }

    pub(super) fn can_leave(&self, index: usize, cx: &gpui::App) -> bool {
        match &self.tabs[index] {
            Tab::Saved { .. } => true,
            Tab::Folder(tab) => {
                let pane = tab.pane.read(cx);
                pane.editor.is_none() && !pane.operations.any()
            }
        }
    }

    /// The pane of a tab that goes to another window. A tab that was not shown yet has none.
    pub(super) fn pane_to_give(
        &self,
        index: usize,
        display: DisplaySettings,
        cx: &mut Context<Self>,
    ) -> Entity<RSExplorer> {
        match &self.tabs[index] {
            Tab::Folder(tab) => tab.pane.clone(),
            Tab::Saved { path, .. } => {
                let size = self.pane_size(cx);
                cx.new(|cx| RSExplorer::new(Some(path.clone()), display, size, cx))
            }
        }
    }

    /// Hands a tab with all it holds to another window. The last one takes its own window along.
    fn give_tab(
        &mut self,
        index: usize,
        host: WindowHandle<Self>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_leave(index, cx) {
            let _ = host.update(cx, |host, _, cx| host.withdraw_place(cx));
            return;
        }
        let display = self.display_for(index, cx);
        let pane = self.pane_to_give(index, display, cx);
        let taken = host.update(cx, |host, window, cx| {
            let at = host
                .guest
                .take()
                .map_or(host.tabs.len(), |guest| guest.over);
            pane.update(cx, |pane, _| pane.detach_from_window());
            let tab = Self::attach(pane, display, None, cx);
            host.insert_tab(at, Tab::Folder(tab), window, cx);
            window.activate_window();
        });
        if taken.is_err() {
            return;
        }
        if self.tabs.len() == 1 {
            window.remove_window();
            return;
        }
        self.remove_tab(index, cx);
        self.tabs_changed(cx);
    }
}
