//! Explorer gives Quick access, its grid, the filter strip and the
//! file list separate keyboard boundaries. Only items own a selection.
use super::*;
use gpui::KeyDownEvent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Heading,
    Item(usize),
    Filters,
}

#[derive(Clone, Copy, Debug)]
struct Groups {
    count: usize,
    pins: usize,
    columns: usize,
}

impl Groups {
    fn first_pin(self) -> Stop {
        if self.pins > 0 {
            Stop::Item(0)
        } else {
            Stop::Heading
        }
    }

    fn first_file(self) -> Stop {
        if self.pins < self.count {
            Stop::Item(self.pins)
        } else {
            Stop::Filters
        }
    }

    fn next(self, from: Stop, key: &str) -> Option<Stop> {
        use Stop::*;
        Some(match (from, key) {
            (Heading, "down") if self.pins == 0 => Filters,
            (Heading, "down") => Item(0),
            (Heading, "home" | "up" | "pageup") => Heading,
            (Heading, "pagedown") | (Filters, "down") => self.first_file(),
            (Item(i), "pagedown") if i < self.pins => {
                if i == self.pins - 1 {
                    Filters
                } else {
                    Item(self.pins - 1)
                }
            }
            (Item(i), "pageup") if i < self.pins => {
                if i == 0 {
                    Heading
                } else {
                    Item(0)
                }
            }
            (Heading, "end") if self.count > self.pins => Item(self.count - 1),
            (Item(i), "end") if i >= self.pins => Item(self.count - 1),
            (Heading, "end") => Filters,
            (Item(i), "up") if i < self.pins && i < self.columns => Heading,
            (Item(i), "down")
                if i < self.pins && i / self.columns == (self.pins - 1) / self.columns =>
            {
                Filters
            }
            (Item(i), "up" | "pageup") if i == self.pins => Filters,
            (Item(i), "home") if i >= self.pins => Heading,
            (Filters, "up" | "pageup") => self.first_pin(),
            _ => return None,
        })
    }
}

impl HomePage {
    pub(super) fn leave_items(&mut self) {
        self.view.reset_input();
        self.view.selection.clear();
        self.view.selection.cursor = None;
        self.pending_reveal.set(None);
    }

    fn page_target(&self, from: Stop, key: &str) -> Option<Stop> {
        let forward = match key {
            "pagedown" => true,
            "pageup" => false,
            _ => return None,
        };
        let rows = self.file_rows();
        let index = match from {
            Stop::Filters if forward => None,
            Stop::Item(i) if i >= rows.first => Some(i),
            _ => return None,
        };
        let view = self.scroll.bounds();
        let top = self.scroll.bounds_for_item(self.file_slot())?.top() + self.scroll.offset().y
            - view.top();
        Some(
            rows.page(top, view.size.height, index, forward)
                .map_or(Stop::Filters, Stop::Item),
        )
    }

    fn activate(
        &mut self,
        target: Stop,
        focus_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let in_filters = self
            .filters
            .target(window)
            .is_some_and(|tab| tab.is_focused(window));
        let on_heading = self.view.focus.is_focused(window) && self.view.selection.cursor.is_none();
        if target == Stop::Filters || (focus_only && matches!(target, Stop::Item(_))) {
            // Moving focus onto the filter strip or to the last file with End
            // preserves the previous selection, its commands and its status.
            self.view.reset_input();
            self.pending_reveal.set(None);
        } else {
            self.leave_items();
        }
        match target {
            Stop::Heading => {
                self.view.focus.focus(window, cx);
                if on_heading {
                    self.scroll.set_offset(gpui::point(px(0.), px(0.)));
                } else {
                    self.scroll.scroll_to_item(0);
                }
            }
            Stop::Item(i) => {
                self.view.focus.focus(window, cx);
                self.view.selection.select(i, focus_only, false, true);
                if in_filters && i < self.pin_count() {
                    // Keep one focus clearance for the title and one for the first card.
                    if let Some(first) = self.scroll.bounds_for_item(1) {
                        crate::scroll_focus::reveal(
                            &self.scroll,
                            first,
                            px(2. * card::CLEARANCE + 3.),
                        );
                    } else {
                        self.scroll.scroll_to_item(0);
                    }
                } else {
                    self.reveal(i);
                }
            }
            Stop::Filters => {
                if let Some(tab) = self.filters.target(window) {
                    tab.focus(window, cx);
                }
                let slot = self.file_slot() - 2;
                if let Some(mut rect) = self.scroll.bounds_for_item(slot) {
                    // The focus ring encloses the centered filter, not its outer strip.
                    let inset = px(crate::button::filter::INSET_Y);
                    rect.origin.y += inset;
                    rect.size.height -= inset;
                    if self.file_rows().count > 0 {
                        rect.size.height += px(32.);
                    }
                    crate::scroll_focus::reveal(&self.scroll, rect, px(card::CLEARANCE));
                } else {
                    self.scroll.scroll_to_item(slot);
                }
            }
        }
        self.changed(cx);
    }

    pub(super) fn toggle_pins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.collapsed = !self.settings.collapsed;
        self.rebuild(None);
        self.activate(Stop::Heading, false, window, cx);
    }

    pub(super) fn toggle_files(&mut self, cx: &mut Context<Self>) {
        self.leave_items();
        self.settings.files_collapsed = !self.settings.files_collapsed;
        self.rebuild(None);
        cx.notify();
    }

    /// Opens or closes one part of Home, or both.
    pub(crate) fn fold(&mut self, files: Option<bool>, closed: bool, cx: &mut Context<Self>) {
        self.leave_items();
        if files != Some(true) {
            self.settings.collapsed = closed;
        }
        if files != Some(false) {
            self.settings.files_collapsed = closed;
        }
        self.rebuild(None);
        cx.notify();
    }

    /// A right press on a heading. The menu opens when the button comes up.
    pub(super) fn heading_press(
        files: bool,
        cx: &Context<Self>,
    ) -> impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static {
        cx.listener(move |page, event: &gpui::MouseDownEvent, _, cx| {
            cx.stop_propagation();
            let closed = page.closed(files);
            let _ = page.view.pane.update(cx, |app, _| {
                crate::context_menu::section_press(app, files, closed, event)
            });
        })
    }

    fn closed(&self, files: bool) -> bool {
        if files {
            self.settings.files_collapsed
        } else {
            self.settings.collapsed
        }
    }

    pub(super) fn keyboard(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let current = if self.view.focus.is_focused(window) {
            self.view.selection.cursor.map_or(Stop::Heading, Stop::Item)
        } else if self
            .filters
            .target(window)
            .is_some_and(|tab| tab.is_focused(window))
        {
            Stop::Filters
        } else {
            return;
        };
        if matches!(
            key,
            "home" | "end" | "up" | "down" | "pageup" | "pagedown" | "left" | "right"
        ) {
            self.last_navigation = Some(std::time::Instant::now());
        }
        let held = &event.keystroke.modifiers;
        let menu = key == "menu" || key == "f10" && held.shift;
        if menu && !held.control && !held.alt {
            let files = match current {
                Stop::Heading => Some(false),
                Stop::Filters => Some(true),
                _ => None,
            };
            if let Some(files) = files {
                let closed = self.closed(files);
                let at = self.scroll.bounds().origin + gpui::point(px(40.), px(40.));
                let pane = self.view.pane.clone();
                window.defer(cx, move |window, cx| {
                    let _ = pane.update(cx, |app, cx| {
                        crate::context_menu::section_keyboard(app, files, closed, at, window, cx)
                    });
                });
                cx.stop_propagation();
                return;
            }
        }
        if !event.keystroke.modifiers.modified() {
            if current == Stop::Heading && matches!(key, "left" | "right" | "enter" | "space") {
                if !event.is_held
                    && match key {
                        "left" => !self.settings.collapsed,
                        "right" => self.settings.collapsed,
                        _ => true,
                    }
                {
                    self.toggle_pins(window, cx);
                }
                cx.stop_propagation();
                return;
            }
            let groups = Groups {
                count: self.len(),
                pins: self.pin_count(),
                columns: self.columns,
            };
            if let Some(next) = self
                .page_target(current, key)
                .or_else(|| groups.next(current, key))
            {
                self.activate(next, key == "end", window, cx);
                cx.stop_propagation();
                return;
            }
        }
        // Keep Ctrl, Shift, activation, type-ahead and context commands
        // in the same path as all other item collections.
        items::keyboard(self, event, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Groups, Stop::*};
    #[test]
    fn directional_keys_cross_the_headers_without_selecting_a_neighbor() {
        let groups = Groups {
            count: 9,
            pins: 7,
            columns: 3,
        };
        assert_eq!(groups.next(Heading, "down"), Some(Item(0)));
        assert_eq!(groups.next(Item(2), "up"), Some(Heading));
        assert_eq!(groups.next(Item(5), "down"), None);
        assert_eq!(groups.next(Item(6), "down"), Some(Filters));
        assert_eq!(groups.next(Item(0), "pagedown"), Some(Item(6)));
        assert_eq!(groups.next(Item(6), "pagedown"), Some(Filters));
        assert_eq!(groups.next(Item(6), "pageup"), Some(Item(0)));
        assert_eq!(groups.next(Filters, "down"), Some(Item(7)));
        assert_eq!(groups.next(Filters, "end"), None);
        assert_eq!(groups.next(Heading, "end"), Some(Item(8)));
        assert_eq!(groups.next(Item(7), "up"), Some(Filters));
        assert_eq!(groups.next(Filters, "up"), Some(Item(0)));
        assert_eq!(groups.next(Item(8), "home"), Some(Heading));
    }
    #[test]
    fn hidden_and_empty_groups_never_fabricate_an_item() {
        let groups = Groups {
            count: 0,
            pins: 0,
            columns: 1,
        };
        assert_eq!(groups.next(Heading, "down"), Some(Filters));
        assert_eq!(groups.next(Filters, "down"), Some(Filters));
        assert_eq!(groups.next(Filters, "up"), Some(Heading));
        let files = Groups { count: 1, ..groups };
        assert_eq!(files.next(Filters, "down"), Some(Item(0)));
        assert_eq!(files.next(Item(0), "up"), Some(Filters));
    }
}
