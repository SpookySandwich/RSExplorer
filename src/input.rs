use std::{borrow::Cow, ops::Range, time::Duration};

use gpui::{
    AccessibleAction, Action, App, Bounds, ClipboardItem, Context, CursorStyle, DispatchPhase,
    ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, Focusable, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Role, ShapedLine, SharedString,
    Subscription, Task, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div,
    fill, point, prelude::*, px, rgb, rgba, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::{fluent::Theme, inline_editor};

mod edit_menu;
mod history;
mod layout;
mod words;
use history::{History, Sequence};
use layout::TextLayout;

const KEY_CONTEXT: &str = "RSExplorerInput";

#[derive(Clone, Copy, Debug)]
pub enum InputEvent {
    Submit,
    Cancel,
}

/// A committed user edit, including paste, undo, accessibility input and IME commit.
/// Selection changes, preedit text and data supplied by the owner do not start a search.
pub(crate) struct Edited;

/// Something was typed or pasted that the box does not take. It has been left out.
pub(crate) struct Refused;

#[derive(Clone, Copy, PartialEq)]
enum Boundary {
    PreviousGrapheme,
    PreviousLine,
    NextLine,
    DocumentStart,
    DocumentEnd,
    NextGrapheme,
    PreviousWord,
    NextWord,
    Start,
    End,
}

#[derive(Clone, Copy, PartialEq)]
enum EditKind {
    Move(Boundary, bool),
    Delete(Boundary),
    SelectAll,
    Copy,
    Cut,
    Paste,
    Undo,
    Redo,
    Menu,
    MenuStep(bool),
    Submit,
    Cancel,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = rsexplorer_input, no_json)]
pub(crate) struct Edit(EditKind);

pub fn bind_keys(cx: &mut App) {
    use Boundary::*;
    use EditKind::*;

    cx.bind_keys(
        [
            ("left", Move(PreviousGrapheme, false)),
            ("right", Move(NextGrapheme, false)),
            ("shift-left", Move(PreviousGrapheme, true)),
            ("shift-right", Move(NextGrapheme, true)),
            ("ctrl-left", Move(PreviousWord, false)),
            ("ctrl-right", Move(NextWord, false)),
            ("ctrl-shift-left", Move(PreviousWord, true)),
            ("ctrl-shift-right", Move(NextWord, true)),
            ("home", Move(Start, false)),
            ("end", Move(End, false)),
            ("shift-home", Move(Start, true)),
            ("shift-end", Move(End, true)),
            ("ctrl-home", Move(DocumentStart, false)),
            ("ctrl-end", Move(DocumentEnd, false)),
            ("ctrl-shift-home", Move(DocumentStart, true)),
            ("ctrl-shift-end", Move(DocumentEnd, true)),
            ("backspace", Delete(PreviousGrapheme)),
            ("delete", Delete(NextGrapheme)),
            ("ctrl-backspace", Delete(PreviousWord)),
            ("ctrl-delete", Delete(NextWord)),
            ("ctrl-a", SelectAll),
            ("ctrl-c", Copy),
            ("ctrl-x", Cut),
            ("ctrl-v", Paste),
            ("ctrl-insert", Copy),
            ("shift-delete", Cut),
            ("shift-insert", Paste),
            ("ctrl-z", Undo),
            ("ctrl-y", Redo),
            ("ctrl-shift-z", Redo),
            ("shift-f10", Menu),
            ("menu", Menu),
            ("enter", Submit),
            ("escape", Cancel),
        ]
        .map(|(key, edit)| KeyBinding::new(key, Edit(edit), Some(KEY_CONTEXT))),
    );
    cx.bind_keys(
        [
            ("up", Move(PreviousLine, false)),
            ("down", Move(NextLine, false)),
            ("shift-up", Move(PreviousLine, true)),
            ("shift-down", Move(NextLine, true)),
        ]
        .map(|(key, edit)| {
            KeyBinding::new(
                key,
                Edit(edit),
                Some("RSExplorerEditor && !RSExplorerTextMenu"),
            )
        }),
    );
    cx.bind_keys(
        [
            ("up", MenuStep(true)),
            ("down", MenuStep(false)),
            ("shift-tab", MenuStep(true)),
            ("tab", MenuStep(false)),
            ("space", Submit),
        ]
        .map(|(key, edit)| KeyBinding::new(key, Edit(edit), Some("RSExplorerTextMenu"))),
    );
}

/// Selection offsets are UTF-8 byte boundaries. Keeping both ends preserves direction.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Selection {
    anchor: usize,
    caret: usize,
}

impl Selection {
    fn caret(offset: usize) -> Self {
        Self {
            anchor: offset,
            caret: offset,
        }
    }

    fn range(self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }
}

#[derive(Clone)]
struct Snapshot {
    content: SharedString,
    selection: Selection,
}

struct Composition {
    range: Range<usize>,
    before: Snapshot,
}

pub struct TextInput {
    inline: Option<inline_editor::Style>,
    refuses: Option<fn(char) -> bool>,
    address: bool,
    focus: FocusHandle,
    label: SharedString,
    text: Snapshot,
    composition: Option<Composition>,
    history: History,
    last_layout: Option<TextLayout>,
    dragging: bool,
    blur_subscription: Option<(gpui::WindowId, Subscription)>,
    pending_platform_update: bool,
    menu: Option<edit_menu::Menu>,
    edited: bool,
    caret_hidden: bool,
    blink: Option<Task<()>>,
}

impl TextInput {
    pub fn new(value: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let content = single_line_value(value.into());
        Self {
            inline: None,
            refuses: None,
            address: false,
            focus: crate::focus::tab_stop(cx),
            label: SharedString::default(),
            text: Snapshot {
                selection: Selection::caret(content.len()),
                content,
            },
            composition: None,
            history: History::default(),
            last_layout: None,
            dragging: false,
            blur_subscription: None,
            pending_platform_update: false,
            menu: None,
            edited: false,
            caret_hidden: false,
            blink: None,
        }
    }

    pub fn with_accessible_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    pub(crate) fn set_accessible_label(&mut self, label: SharedString) {
        self.label = label;
    }

    pub(crate) fn address(mut self) -> Self {
        self.address = true;
        self
    }

    fn selection_colors(&self, theme: Theme) -> (u32, u32) {
        if self.inline.is_some() {
            let palette = theme.edit_palette();
            (palette.highlight, palette.on_highlight)
        } else if self.address {
            theme.address_selection()
        } else {
            (theme.field_accent(), theme.on_accent)
        }
    }

    pub(crate) fn inline(mut self, style: inline_editor::Style) -> Self {
        self.inline = Some(style);
        self
    }

    /// Characters that never get into the box, however they are entered.
    pub(crate) fn refusing(mut self, refuses: fn(char) -> bool) -> Self {
        self.refuses = Some(refuses);
        self
    }

    /// Text on its way in, on one line and without what the box refuses. Nothing is left when
    /// all of it was refused, and what is selected then stays.
    fn accept(&self, text: &str) -> Option<(String, bool)> {
        let line = single_line(text);
        let Some(refuses) = self.refuses else {
            return Some((line.into_owned(), false));
        };
        let taken: String = line.chars().filter(|&ch| !refuses(ch)).collect();
        let refused = taken.len() != line.len();
        (!refused || !taken.is_empty()).then_some((taken, refused))
    }

    /// Where the box was last drawn in the window, with its edge.
    pub(crate) fn frame(&self) -> Option<Bounds<Pixels>> {
        self.last_layout
            .as_ref()
            .map(|layout| layout.bounds.dilate(px(1.)))
    }

    /// The words the box holds selected, from its anchor to its caret. An address box that
    /// has just opened holds its whole path, which is how a caller tells a path being typed
    /// from one that was selected to be replaced.
    pub fn selection(&self) -> std::ops::Range<usize> {
        self.text.selection.range()
    }

    pub fn value(&self) -> SharedString {
        self.text.content.clone()
    }

    pub fn set_value(&mut self, value: impl Into<SharedString>, cx: &mut Context<Self>) {
        let content = single_line_value(value.into());
        self.menu = None;
        self.edited = false;
        self.reset_caret();
        let selection = Selection::caret(content.len());
        self.text = Snapshot { content, selection };
        self.composition = None;
        self.history = History::default();
        self.pending_platform_update = true;
        cx.notify();
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub(crate) fn edited(&self) -> bool {
        self.edited
    }

    pub(crate) fn composing(&self) -> bool {
        self.composition.is_some()
    }

    /// Preview a choice without replacing the user's undo stack or committing a search.
    /// Stepping through several choices contributes a single undo point.
    pub(crate) fn complete(&mut self, value: SharedString, first: bool, cx: &mut Context<Self>) {
        if first {
            self.history.begin_preview(&self.text);
        }
        self.text.content = single_line_value(value);
        let end = self.text.content.len();
        self.select_bytes(end..end, cx);
    }

    fn cancel_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(before) = self.history.cancel_preview() {
            self.text = before;
            self.reset_caret();
            self.pending_platform_update = true;
            cx.notify();
        }
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.select_bytes(0..self.text.content.len(), cx);
    }

    /// Selects a byte range, which is how a rename leaves the extension out.
    pub fn select_bytes(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) {
        self.history.pause();
        let end = self.text.content.floor_char_boundary(range.end);
        let anchor = self.text.content.floor_char_boundary(range.start.min(end));
        self.text.selection = Selection { anchor, caret: end };
        self.pending_platform_update = true;
        self.reset_caret();
        cx.notify();
    }

    fn change_selection(&mut self, selection: Selection, window: &Window, cx: &mut Context<Self>) {
        if self.text.selection != selection {
            self.history.pause();
            self.text.selection = selection;
            self.reset_caret();
            window.notify_text_selection_changed(&self.focus);
            cx.notify();
        }
    }

    fn contents_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.reset_caret();
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn committed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.edited = true;
        self.contents_changed(window, cx);
        cx.emit(Edited);
    }

    fn reset_caret(&mut self) {
        self.blink = None;
        self.caret_hidden = false;
    }

    fn needs_caret(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
            && window.is_window_active()
            && self.menu.is_none()
            && (self.inline.is_some() || self.selection().is_empty())
    }

    /// Sleep between changes instead of driving a repeating frame animation while idle.
    fn sync_caret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.needs_caret(window) {
            self.reset_caret();
            return;
        }
        if self.blink.is_some() {
            return;
        }
        let millis = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCaretBlinkTime() };
        if millis == 0 || millis == u32::MAX {
            return;
        }
        let interval = Duration::from_millis(u64::from(millis));
        self.blink = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                // Inactive tabs no longer render. Check ownership here too so their
                // last frame cannot leave a timer invalidating the whole window.
                let keep_going = this.update_in(cx, |input, window, cx| {
                    if !input.needs_caret(window) {
                        input.reset_caret();
                        return false;
                    }
                    input.caret_hidden = !input.caret_hidden;
                    cx.notify();
                    true
                });
                if !keep_going.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    fn boundary(&self, boundary: Boundary) -> usize {
        let content: &str = &self.text.content;
        let caret = self.text.selection.caret;
        let wrapped = self.inline.is_some_and(|style| style.wraps(content));
        match boundary {
            Boundary::PreviousLine | Boundary::NextLine => {
                let up = boundary == Boundary::PreviousLine;
                if wrapped {
                    self.current_layout()
                        .map_or(caret, |layout| layout.vertical(caret, up))
                } else {
                    self.boundary(if up {
                        Boundary::PreviousGrapheme
                    } else {
                        Boundary::NextGrapheme
                    })
                }
            }
            Boundary::Start | Boundary::End if wrapped => {
                self.current_layout().map_or(caret, |layout| {
                    layout.edge(caret, boundary == Boundary::End)
                })
            }
            Boundary::PreviousGrapheme => content
                .grapheme_indices(true)
                .rev()
                .find_map(|(index, _)| (index < caret).then_some(index))
                .unwrap_or(0),
            Boundary::NextGrapheme => content
                .grapheme_indices(true)
                .find_map(|(index, _)| (index > caret).then_some(index))
                .unwrap_or(content.len()),
            Boundary::PreviousWord if self.inline.is_some() => words::at(content, caret).start,
            Boundary::NextWord if self.inline.is_some() => words::next(content, caret),
            Boundary::PreviousWord => words::field_stops(content)
                .take_while(|&index| index < caret)
                .last()
                .unwrap_or(0),
            Boundary::NextWord => words::field_stops(content)
                .find(|&index| index > caret)
                .unwrap_or(content.len()),
            Boundary::Start | Boundary::DocumentStart => 0,
            Boundary::End | Boundary::DocumentEnd => content.len(),
        }
    }

    fn move_caret(
        &mut self,
        boundary: Boundary,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let selected = self.text.selection.range();
        let selection = if extend {
            Selection {
                anchor: self.text.selection.anchor,
                caret: self.boundary(boundary),
            }
        } else {
            Selection::caret(match boundary {
                Boundary::PreviousGrapheme if !selected.is_empty() => selected.start,
                Boundary::NextGrapheme if !selected.is_empty() => selected.end,
                _ => self.boundary(boundary),
            })
        };
        self.change_selection(selection, window, cx);
    }

    fn replace(&mut self, range: Range<usize>, text: &str) {
        let mut content = String::with_capacity(self.text.content.len() - range.len() + text.len());
        content.push_str(&self.text.content[..range.start]);
        content.push_str(text);
        content.push_str(&self.text.content[range.end..]);
        self.text.content = content.into();
        self.text.selection = Selection::caret(range.start + text.len());
    }

    fn replace_committed(
        &mut self,
        range: Range<usize>,
        text: &str,
        group: Option<Sequence>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if range.is_empty() && text.is_empty() {
            return;
        }
        let before = self
            .composition
            .take()
            .map_or_else(|| self.text.clone(), |marked| marked.before);
        self.replace(range, text);
        self.history.record(before, &self.text, group);
        self.committed(window, cx);
    }

    fn enter(
        &mut self,
        range: Range<usize>,
        text: &str,
        group: Option<Sequence>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let entered = self.accept(text);
        let refused = entered.as_ref().is_none_or(|(_, refused)| *refused);
        if let Some((text, _)) = entered {
            self.replace_committed(range, &text, group, window, cx);
        }
        if refused {
            cx.emit(Refused);
        }
    }

    fn copy_selection(&self, cx: &mut Context<Self>) {
        let selection = self.text.selection.range();
        if !selection.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.text.content[selection].to_owned(),
            ));
        }
    }

    fn edit(&mut self, action: &Edit, window: &mut Window, cx: &mut Context<Self>) {
        // Native IMEs get the first chance to handle editing and navigation keys. If a
        // key also arrives here during composition, keep it from submitting the field.
        if self.composition.is_some() {
            if action.0 == EditKind::Cancel {
                self.cancel_composition(window, cx);
            }
            return;
        }

        if self.menu.is_some() && self.menu_key(action.0, window, cx) {
            return;
        }
        let selection = self.text.selection.range();
        match action.0 {
            EditKind::Menu => self.open_edit_menu(None, window, cx),
            EditKind::MenuStep(_) => {}
            EditKind::Move(boundary, extend) => self.move_caret(boundary, extend, window, cx),
            EditKind::Delete(boundary) => {
                let group = match (selection.is_empty(), boundary) {
                    (true, Boundary::PreviousGrapheme) => Some(Sequence::Backspace),
                    (true, Boundary::NextGrapheme) => Some(Sequence::Delete),
                    _ => None,
                };
                let range = if selection.is_empty() {
                    let other = self.boundary(boundary);
                    selection.start.min(other)..selection.start.max(other)
                } else {
                    selection
                };
                self.replace_committed(range, "", group, window, cx);
            }
            EditKind::SelectAll => self.change_selection(
                Selection {
                    anchor: 0,
                    caret: self.text.content.len(),
                },
                window,
                cx,
            ),
            EditKind::Copy => self.copy_selection(cx),
            EditKind::Cut => {
                self.copy_selection(cx);
                self.replace_committed(selection, "", None, window, cx);
            }
            EditKind::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.enter(selection, &text, None, window, cx);
                }
            }
            EditKind::Undo | EditKind::Redo => {
                if self
                    .history
                    .restore(action.0 == EditKind::Undo, &mut self.text)
                {
                    self.committed(window, cx);
                }
            }
            EditKind::Submit => cx.emit(InputEvent::Submit),
            EditKind::Cancel => {
                self.cancel_preview(cx);
                cx.emit(InputEvent::Cancel);
            }
        }
    }

    /// Whether a point falls on the text this box last drew. A press anywhere else is the
    /// window's, and the caller uses this to tell "still editing" from "the user has moved on".
    pub fn contains(&self, position: Point<Pixels>) -> bool {
        self.last_layout.as_ref().is_some_and(|layout| {
            let inset = if self.inline == Some(inline_editor::Style::Centered) {
                px(3.)
            } else if self.inline.is_some() {
                px(2.)
            } else {
                px(0.)
            };
            layout.bounds.dilate(inset).contains(&position)
        }) || self
            .menu
            .as_ref()
            .is_some_and(|menu| menu.contains(position))
    }

    fn mouse_index(&self, position: Point<Pixels>) -> usize {
        let Some(layout) = &self.last_layout else {
            return self.text.content.len();
        };
        let index = layout.index_at(position);
        if self.text.content.is_ascii() {
            return index.min(self.text.content.len());
        }
        self.text
            .content
            .grapheme_indices(true)
            .map(|(boundary, _)| boundary)
            .chain(std::iter::once(self.text.content.len()))
            .min_by_key(|boundary| boundary.abs_diff(index))
            .unwrap_or(0)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        window.request_virtual_keyboard();
        cx.stop_propagation();
        if self.composition.is_some() {
            return;
        }

        let caret = self.mouse_index(event.position);
        let selection = if event.modifiers.shift {
            Selection {
                anchor: self.text.selection.anchor,
                caret,
            }
        } else if event.click_count >= 3 {
            Selection {
                anchor: 0,
                caret: self.text.content.len(),
            }
        } else if event.click_count == 2 && self.inline.is_some() {
            let range = words::at(&self.text.content, caret);
            Selection {
                anchor: range.start,
                caret: range.end,
            }
        } else if event.click_count == 2 {
            let index = self
                .last_layout
                .as_ref()
                .and_then(|layout| layout.word_at(event.position))
                .unwrap_or(caret);
            self.text
                .content
                .split_word_bound_indices()
                .find_map(|(start, word)| {
                    let end = start + word.len();
                    (start <= index && index < end).then_some(Selection {
                        anchor: start,
                        caret: end,
                    })
                })
                .unwrap_or_else(|| Selection::caret(caret))
        } else {
            Selection::caret(caret)
        };
        self.dragging = event.click_count == 1;
        self.change_selection(selection, window, cx);
    }

    fn blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dragging = false;
        self.history.pause();
        self.menu = None;
        self.reset_caret();
        self.unmark_text(window, cx);
        cx.notify();
    }

    fn replacement_range(&self, range_utf16: Option<Range<usize>>) -> Range<usize> {
        range_utf16
            .map(|range| range_from_utf16(&self.text.content, range))
            .or_else(|| self.composition.as_ref().map(|marked| marked.range.clone()))
            .unwrap_or_else(|| self.text.selection.range())
    }

    fn cancel_composition(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(marked) = self.composition.take() {
            self.text = marked.before;
            self.contents_changed(window, cx);
        }
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle()
    }
}

impl EventEmitter<InputEvent> for TextInput {}
impl EventEmitter<Edited> for TextInput {}
impl EventEmitter<Refused> for TextInput {}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let window_id = window.window_handle().window_id();
        if self.blur_subscription.as_ref().map(|(id, _)| *id) != Some(window_id) {
            self.reset_caret();
            self.blur_subscription = Some((window_id, cx.on_blur(&self.focus, window, Self::blur)));
        }
        if !window.is_window_active() {
            self.menu = None;
        }
        self.sync_caret(window, cx);
        if std::mem::take(&mut self.pending_platform_update) {
            let focus = self.focus.clone();
            window.defer(cx, move |window, _| {
                window.notify_text_input_changed(&focus);
                window.notify_text_selection_changed(&focus);
            });
        }

        let theme = Theme::for_window(window);
        let input = cx.entity();
        let prepaint_input = input.clone();
        let a11y_input = input.downgrade();
        let input_box = div()
            .id("rsexplorer-text-input")
            .track_focus(&self.focus)
            .key_context(if self.menu.is_some() {
                "RSExplorerInput RSExplorerTextMenu"
            } else {
                KEY_CONTEXT
            })
            .role(Role::TextInput)
            .aria_label(self.label.clone())
            .aria_value(self.text.content.clone())
            .on_a11y_action(AccessibleAction::SetValue, move |data, window, cx| {
                if let Some(accesskit::ActionData::Value(value)) = data {
                    let _ = a11y_input.update(cx, |input, cx| {
                        input.enter(0..input.text.content.len(), value, None, window, cx);
                    });
                }
            })
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::edit))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_click))
            .children(self.edit_menu(window, cx))
            .child(
                canvas(
                    move |bounds, window, cx| prepaint_input.read(cx).layout(bounds, window),
                    move |bounds, layout, window, cx| {
                        let view = input.read(cx);
                        let focus = view.focus.clone();
                        let selection = view.text.selection;
                        let show_caret = view.needs_caret(window) && !view.caret_hidden;
                        let focused = focus.is_focused(window) && window.is_window_active();
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, input.clone()),
                            cx,
                        );

                        if !selection.range().is_empty() {
                            let selection_bounds = layout.ranges(selection.range());
                            let color = if focused {
                                rgb(view.selection_colors(theme).0)
                            } else {
                                rgba((theme.muted << 8) | 0x55)
                            };
                            for mut rect in selection_bounds {
                                // EDIT fills one device pixel beyond the last
                                // selected advance, even between caret blinks.
                                if view.inline.is_some() {
                                    rect.size.width += px(window.scale_factor().recip());
                                }
                                window.paint_quad(fill(rect, color));
                            }
                        }
                        let selection = selection.range();
                        let caret_color = if show_caret && view.inline.is_some() {
                            let colors = theme.edit_palette();
                            let background = if selection.is_empty() {
                                colors.fill
                            } else {
                                colors.highlight
                            };
                            background ^ 0xFFFFFF
                        } else {
                            theme.text
                        };
                        layout.paint(focused.then_some(selection), window, cx);
                        if show_caret {
                            window.paint_quad(fill(layout.caret_bounds(), rgb(caret_color)));
                        }
                        input.update(cx, |view, _| view.last_layout = Some(layout));

                        // Div's mouse-move listener only receives hovered events. Listen in
                        // the window capture phase so a drag can extend beyond either edge.
                        let drag_input = input.downgrade();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture && event.dragging() {
                                let _ = drag_input.update(cx, |input, cx| {
                                    if input.dragging && input.focus.is_focused(window) {
                                        let selection = Selection {
                                            anchor: input.text.selection.anchor,
                                            caret: input.mouse_index(event.position),
                                        };
                                        input.change_selection(selection, window, cx);
                                    }
                                });
                            }
                        });
                        let drag_input = input.downgrade();
                        window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture && event.button == MouseButton::Left
                            {
                                let _ = drag_input.update(cx, |input, _| input.dragging = false);
                            }
                        });
                    },
                )
                .size_full(),
            );
        if let Some(style) = self.inline {
            style
                .frame(
                    input_box,
                    self.text.content.clone(),
                    theme,
                    window.content_mask(),
                    window.scale_factor(),
                )
                .into_any_element()
        } else {
            input_box.into_any_element()
        }
    }
}

// Adapted from the pinned GPUI Fast single-line input example (Apache-2.0).
impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = range_from_utf16(&self.text.content, range);
        *actual = Some(range_to_utf16(&self.text.content, range.clone()));
        Some(self.text.content[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: range_to_utf16(&self.text.content, self.text.selection.range()),
            reversed: self.text.selection.caret < self.text.selection.anchor,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_from_utf16(&self.text.content, range);
        self.change_selection(
            Selection {
                anchor: range.start,
                caret: range.end,
            },
            window,
            cx,
        );
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.composition
            .as_ref()
            .map(|marked| range_to_utf16(&self.text.content, marked.range.clone()))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(marked) = self.composition.take() {
            self.history.record(marked.before, &self.text, None);
            self.committed(window, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // On Windows, an empty implicit replacement is the IME cancellation message.
        // Keyboard deletion uses an explicit byte range through the editing action.
        if range.is_none() && text.is_empty() {
            self.cancel_composition(window, cx);
            return;
        }
        let group = (range.is_none()
            && self.composition.is_none()
            && text.graphemes(true).nth(1).is_none())
        .then_some(Sequence::Typing);
        self.enter(self.replacement_range(range), text, group, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            self.cancel_composition(window, cx);
            return;
        }
        let replacement = self.replacement_range(range);
        let start = replacement.start;
        let text = single_line(text);
        let before = self
            .composition
            .take()
            .map_or_else(|| self.text.clone(), |marked| marked.before);
        self.replace(replacement, &text);
        self.composition = Some(Composition {
            range: start..start + text.len(),
            before,
        });
        if let Some(selection) = selection {
            // Native offsets are relative to the inserted composition, in UTF-16 code units.
            let selection = range_from_utf16(&text, selection);
            self.text.selection = Selection {
                anchor: start + selection.start,
                caret: start + selection.end,
            };
        }
        self.contents_changed(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let rects = self.platform_ranges(range, bounds, window);
        rects.into_iter().reduce(|a, b| a.union(&b))
    }

    fn selection_bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.platform_ranges(range, bounds, window)
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let layout = self.last_layout.as_ref()?;
        layout.bounds.localize(&point)?;
        if layout.text != self.text.content {
            return None;
        }
        let index = layout.index_at(point);
        Some(self.text.content.get(..index)?.encode_utf16().count())
    }
}

fn single_line_value(value: SharedString) -> SharedString {
    match single_line(&value) {
        Cow::Borrowed(_) => value,
        Cow::Owned(line) => line.into(),
    }
}

fn single_line(text: &str) -> Cow<'_, str> {
    fn is_separator(ch: char) -> bool {
        ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}')
    }
    if text.contains(is_separator) {
        // Each replaced character is one UTF-16 unit, preserving native selection offsets.
        Cow::Owned(
            text.chars()
                .map(|ch| if is_separator(ch) { ' ' } else { ch })
                .collect(),
        )
    } else {
        Cow::Borrowed(text)
    }
}

fn range_to_utf16(text: &str, range: Range<usize>) -> Range<usize> {
    let start = text[..range.start].encode_utf16().count();
    start..start + text[range].encode_utf16().count()
}

fn range_from_utf16(text: &str, range: Range<usize>) -> Range<usize> {
    let start = byte_offset(text, range.start, false);
    let end = if range.end <= range.start {
        start
    } else {
        byte_offset(text, range.end, true)
    };
    start..end
}

fn byte_offset(text: &str, target: usize, round_up: bool) -> usize {
    let mut offset = 0;
    for (byte, ch) in text.char_indices() {
        if offset == target {
            return byte;
        }
        offset += ch.len_utf16();
        if offset > target {
            return if round_up { byte + ch.len_utf8() } else { byte };
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_offsets_never_split_a_surrogate_pair() {
        let text = "a🗂文";
        assert_eq!(range_from_utf16(text, 2..2), 1..1);
        assert_eq!(range_from_utf16(text, 2..3), 1..5);
        assert_eq!(range_from_utf16(text, 1..2), 1..5);
        assert_eq!(range_from_utf16(text, 9..18), text.len()..text.len());
        for range in [0..1, 1..5, 5..8, 0..8] {
            assert_eq!(
                range_from_utf16(text, range_to_utf16(text, range.clone())),
                range
            );
        }
    }

    #[test]
    fn single_line_preserves_native_offsets_and_borrows_unmodified_text() {
        let content = "a🚀\r\nb\t文\u{2028}";
        let flat = single_line(content);
        assert_eq!(flat, "a🚀  b 文 ");
        assert_eq!(flat.encode_utf16().count(), content.encode_utf16().count());
        assert!(matches!(single_line(r"D:\Pictures\旅行"), Cow::Borrowed(_)));
    }
}
