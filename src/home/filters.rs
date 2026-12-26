//! The file groups stay in their original order when the pane narrows.
//! The overflow is another trigger for the same choices.
use super::*;
use crate::button::filter;
use crate::locale::{Text, tr};

/// `extra` is how much wider each tab is than its English label.
pub(super) fn visible(width: f32, extra: [f32; 3]) -> usize {
    if width >= 424. + extra.iter().sum::<f32>() {
        3
    } else if width >= 365. + extra[0] + extra[1] {
        2
    } else {
        1
    }
}

/// A tab's label is larger than the command bar's, which `growth` measures.
fn extra(cx: &App) -> [f32; 3] {
    HomeList::ALL.map(|(_, label, _)| {
        crate::text_mode::growth(label, cx) * 14. / crate::text_mode::CAPTION_SIZE
    })
}

const MORE: Text = Text::MoreOptions;
const WIDTHS: [f32; 3] = [90., 103., 91.];

impl Host for HomePage {
    fn picker(&self) -> &Picker {
        &self.more
    }
    fn picker_mut(&mut self) -> &mut Picker {
        &mut self.more
    }
    fn choices(&self) -> Vec<SharedString> {
        HomeList::ALL[self.shown..]
            .iter()
            .map(|&(_, label, _)| tr(label).into())
            .collect()
    }
    fn symbol(&self, index: usize) -> &'static str {
        HomeList::ALL[self.shown + index].2
    }
    fn chosen(&self) -> Option<usize> {
        HomeList::ALL[self.shown..]
            .iter()
            .position(|choice| choice.0 == self.settings.list)
    }
    fn return_to(&self, window: &Window) -> FocusHandle {
        self.filters
            .handle(self.shown + 1)
            .or_else(|| self.filters.target(window))
            .unwrap_or_else(|| self.focus_handle())
    }
    fn choose(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(&(which, _, _)) = HomeList::ALL.get(self.shown + index) {
            self.show_list(which, cx);
        }
    }
}

impl HomePage {
    pub(super) fn arrange_filters(
        &mut self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = visible(width, extra(cx));
        let focused = (1..=HomeList::ALL.len()).find(|&i| self.filters.focused(i, window));
        let overflow = count < HomeList::ALL.len();
        let slots = 1 + count + usize::from(overflow);
        self.filters.layout(slots, 1, cx);
        if count != self.shown {
            let restore = focused.is_some() || self.more.is_open();
            self.more.close();
            self.shown = count;
            if restore
                && let Some(next) = self
                    .filters
                    .handle(focused.unwrap_or(count + 1).min(slots - 1))
            {
                next.focus(window, cx);
            }
        }
    }

    fn show_list(&mut self, which: HomeList, cx: &mut Context<Self>) {
        self.leave_items();
        self.settings.list = which;
        self.settings.files_collapsed = false;
        self.rebuild(None);
        self.scroll.scroll_to_item(self.file_slot() - 2);
        cx.notify();
    }

    pub(super) fn tabs(&self, theme: Theme, scale: f32, cx: &Context<Self>) -> AnyElement {
        // XAML starts the row between two pixels at 96 DPI, and takes the lower one.
        let drop = if scale <= 1. { 1. } else { 0. };
        let chevron = if self.settings.files_collapsed {
            Icon::SectionClosed
        } else {
            Icon::SectionOpen
        };
        let extra = extra(cx);
        let tabs = HomeList::ALL.into_iter().take(self.shown).enumerate().map(
            |(index, (which, label, glyph))| {
                let tab = div()
                    .id(("home-tab", index))
                    .when(index > 0, |tab| tab.ml(px(8.)))
                    .w(px(WIDTHS[index] + extra[index]))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.show_list(which, cx);
                    }));
                filter::Filter {
                    label: tr(label).into(),
                    glyph,
                    checked: self.settings.list == which,
                }
                .tab(self.filters.arrow_item(tab, index + 1), theme, cx)
            },
        );
        let group = div()
            .id("home-file-group")
            .role(Role::Button)
            .aria_label(tr(Text::Files))
            .aria_expanded(!self.settings.files_collapsed)
            .size(px(32.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .mr(px(8.))
            .rounded(px(4.))
            .hover(move |s| s.bg(rgb(theme.hover)))
            .focus_visible(focus::ring_inset(theme))
            .capture_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, window, cx| {
                if !event.keystroke.modifiers.modified()
                    && page.filters.focused(0, window)
                    && !page.settings.files_collapsed
                    && event.keystroke.key.as_str() == "left"
                {
                    if !event.is_held {
                        page.toggle_files(cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(gpui::MouseButton::Right, Self::heading_press(true, cx))
            .on_click(cx.listener(|page, _, _, cx| {
                cx.stop_propagation();
                page.toggle_files(cx);
            }))
            .child(
                div()
                    .mb(px(drop))
                    .child(icon(chevron, 16., rgb(theme.text))),
            );
        div()
            .id("home-tabs")
            .role(Role::Toolbar)
            .relative()
            .child(self.view.surface.measure(None))
            .flex()
            .flex_none()
            .items_center()
            .h(px(filter::STRIP_HEIGHT))
            .mt(px(if self.settings.collapsed { 7. } else { 12. } + drop))
            .mb(px(3. - drop))
            .pl(px(14.))
            .child(self.filters.arrow_item(group, 0))
            .children(tabs)
            .when(self.shown < HomeList::ALL.len(), |tabs| {
                let more = div()
                    .id("home-more")
                    .aria_label(tr(MORE))
                    .aria_expanded(self.more.is_open())
                    .ml(px(4.))
                    .tooltip(|_, cx| view::tooltip(tr(MORE), "", cx))
                    .on_click(cx.listener(|page, _, window, cx| {
                        cx.stop_propagation();
                        Host::toggle_picker(page, window, cx);
                    }));
                tabs.child(
                    self.more.anchor(
                        self.filters
                            .arrow_item(filter::more(more, theme), self.shown + 1),
                    ),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn labels_stay_whole_with_one_fallback_button() {
        for (width, count) in [
            (205., 1),
            (364., 1),
            (365., 2),
            (423., 2),
            (424., 3),
            (803., 3),
        ] {
            assert_eq!(super::visible(width, [0.; 3]), count);
        }
    }
}
