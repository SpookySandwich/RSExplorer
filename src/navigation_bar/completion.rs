//! The address editor's transient list. Never enumerate a folder on the render thread.

use crate::locale::{Text, tr};
use std::{cell::Cell, ops::Range, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use gpui::{
    App, AppContext, Bounds, Context, Deferred, Div, Entity, InteractiveElement, KeyDownEvent,
    ParentElement, Pixels, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, anchored, canvas, deferred, point, px,
};

use crate::{
    app::{Command, RSExplorer},
    fluent::Theme,
    flyout::{Desktop, Placement},
    input::TextInput,
    page::shell::{receive, shell_worker},
    shell::address,
    text_mode::grayscale_text,
    view::Shortcut,
};

use super::{
    activate_path,
    picker::{self, Kind, Panel, Picker},
};

/// Where the field of bars that are out of view ends, for the list under it.
const UNSEEN_FIELD: f32 = 16.;
const READ_DELAY: Duration = Duration::from_millis(45);
type Choices = Arc<Vec<SharedString>>;

#[derive(Default)]
struct Suggestions {
    rect: Rc<Cell<Option<Bounds<Pixels>>>>,
    field: Option<Field>,
    /// The text up to the last separator, and the folder it is relative to.
    directory: Option<(String, PathBuf)>,
    choices: Choices,
    visible: Arc<Vec<usize>>,
    fragment: String,
    picker: Picker,
    loading: Option<Task<()>>,
    filtering: Option<Task<()>>,
    waiting_step: Option<bool>,
    preview: Option<Field>,
    /// The text the user left when stepping through the list began.
    typed: SharedString,
    /// While the list is showing.
    desktop: Option<Desktop>,
    _moved: Option<Subscription>,
}

/// The editor owns text, selection and IME state. The contents of the
/// list follow from those values, regardless of which key focused it.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    History,
    Folder,
    Composing,
}

#[derive(PartialEq)]
struct Field {
    value: SharedString,
    selected: Range<usize>,
    source: Source,
}

impl Field {
    fn read(editor: &TextInput) -> Self {
        let value = editor.value();
        let source = if editor.composing() {
            Source::Composing
        } else if !editor.edited() || value.is_empty() {
            Source::History
        } else {
            Source::Folder
        };
        Self {
            value,
            selected: editor.selection(),
            source,
        }
    }
}

/// The part of the text whose children the list has. Edits to what comes after it use the same
/// list again.
fn typed_folder(typed: &str) -> &str {
    typed
        .rfind(['\\', '/'])
        .map_or("", |separator| &typed[..=separator])
}

fn matching(choices: &[SharedString], typed: &str) -> Arc<Vec<usize>> {
    Arc::new(
        choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| typed.is_empty() || picker::starts_with_folded(choice, typed))
            .map(|(index, _)| index)
            .collect(),
    )
}

impl Suggestions {
    fn sync(&mut self, app: &RSExplorer, cx: &mut Context<Self>) {
        let field = Field::read(app.address.read(cx));
        if self.field.as_ref() == Some(&field) || self.preview.as_ref() == Some(&field) {
            return;
        }
        self.preview = None;
        self.visible = Arc::default();
        self.picker = Picker::default();
        self.waiting_step = None;
        self.filtering = None;
        self.field = Some(field);
        let field = self.field.as_ref().unwrap();
        if field.source == Source::History {
            self.directory = None;
            self.loading = None;
            self.fragment.clear();
            self.choices = Arc::new(address::history().into_iter().map(Into::into).collect());
            self.visible = matching(&self.choices, "");
            return;
        }
        if field.source != Source::Folder || field.selected == (0..field.value.len()) {
            self.loading = None;
            self.directory = None;
            self.choices = Arc::default();
            return;
        }
        self.fragment = field.value.chars().flat_map(char::to_lowercase).collect();
        let directory = (
            typed_folder(&field.value).to_owned(),
            app.address_base().to_owned(),
        );
        if self.directory.as_ref() == Some(&directory) {
            if self.loading.is_none() {
                self.filter(&app.address, cx);
            }
            return;
        }
        self.directory = Some(directory.clone());
        self.choices = Arc::default();
        let editor = app.address.clone();
        // Replacing this task drops its reply as well. Partial paths pasted or typed in
        // quick succession don't queue a worker for each intermediate directory.
        self.loading = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READ_DELAY).await;
            // Windows' list belongs to the thread that made it.
            let (folder, here) = directory;
            let read = shell_worker(move || {
                Ok(address::completions(&folder, &here)
                    .into_iter()
                    .map(Into::into)
                    .collect())
            });
            let choices = Arc::new(receive(read).await.unwrap_or_default());
            let _ = this.update(cx, |state, cx| {
                state.loading = None;
                state.choices = choices;
                state.filter(&editor, cx);
                cx.notify();
            });
        }));
    }

    fn filter(&mut self, editor: &Entity<TextInput>, cx: &mut Context<Self>) {
        if self.choices.len() <= 256 {
            self.visible = matching(&self.choices, &self.fragment);
            self.resume(editor, cx);
            return;
        }
        let entries = self.choices.clone();
        let fragment = self.fragment.clone();
        let editor = editor.clone();
        let task = cx.background_spawn(async move { matching(&entries, &fragment) });
        self.filtering = Some(cx.spawn(async move |this, cx| {
            let visible = task.await;
            let _ = this.update(cx, |state, cx| {
                state.filtering = None;
                state.visible = visible;
                state.resume(&editor, cx);
                cx.notify();
            });
        }));
    }

    /// The list has a surface to itself for as long as there is something to show. It is made
    /// again where the window goes.
    fn surface(&mut self, hidden: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self
            .rect
            .get()
            .filter(|_| !hidden && !self.visible.is_empty())
        else {
            self.desktop = None;
            self._moved = None;
            return;
        };
        if self.desktop.is_none() {
            self.desktop = Some(Desktop::new(
                window,
                field.center(),
                crate::shell::capture::client_work_area(),
                cx,
            ));
            self._moved = Some(cx.observe_window_bounds(window, |state, _, cx| {
                state.desktop = None;
                cx.notify();
            }));
        }
    }

    fn resume(&mut self, editor: &Entity<TextInput>, cx: &mut Context<Self>) {
        if let Some(step) = self.waiting_step.take()
            && self.field.as_ref() == Some(&Field::read(editor.read(cx)))
        {
            self.step(step, editor, cx);
        }
    }

    /// Up and Down go round through the rows and the text they were left from.
    fn step(&mut self, back: bool, editor: &Entity<TextInput>, cx: &mut Context<Self>) {
        if self.loading.is_some() || self.filtering.is_some() {
            self.waiting_step = Some(back);
            return;
        }
        if self.visible.is_empty() {
            return;
        }
        let first = self.preview.is_none();
        if first {
            self.typed = editor.read(cx).value();
        }
        let value = match self.picker.round(back, self.visible.len()) {
            Some(row) => self.choices[self.visible[row]].clone(),
            None => self.typed.clone(),
        };
        editor.update(cx, |input, cx| input.complete(value, first, cx));
        self.preview = Some(Field::read(editor.read(cx)));
        cx.notify();
    }
}

/// Add completion to the editor without taking focus away from the native text handler.
pub(super) fn attach(
    frame: Stateful<Div>,
    app: &RSExplorer,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> (Stateful<Div>, Option<Deferred>) {
    let list = window.use_keyed_state(("address-list", cx.entity_id()), cx, |_, _| {
        Suggestions::default()
    });
    list.update(cx, |state, cx| state.sync(app, cx));
    let hidden = app.address.read(cx).menu_open();
    list.update(cx, |state, cx| state.surface(hidden, window, cx));
    let menu = popup(&list, window, cx);
    let rect = list.read(cx).rect.clone();
    let weak = list.downgrade();
    let frame = frame
        .capture_action(cx.listener(|app, action: &Shortcut, _, cx| {
            let input = app.address.read(cx);
            // While editing, these shortcuts preserve the text and the
            // current preview. Ctrl+A selects it. Tab and Alt+Up keep
            // their ordinary focus and parent-folder behavior.
            if matches!(action, Shortcut::Address | Shortcut::AddressList)
                || matches!(action, Shortcut::Up | Shortcut::Tab(_))
                    && (input.composing() || input.menu_open())
            {
                cx.stop_propagation();
            }
        }))
        .on_key_down(cx.listener(move |app, event: &KeyDownEvent, _, cx| {
            let input = app.address.read(cx);
            if input.composing() || input.menu_open() {
                return;
            }
            let key = event.keystroke.key.as_str();
            let modifiers = event.keystroke.modifiers;
            let alt_down = modifiers == gpui::Modifiers::alt() && key == "down";
            if (modifiers.modified() && !alt_down) || !matches!(key, "up" | "down") {
                return;
            }
            cx.stop_propagation();
            list.update(cx, |state, cx| {
                state.sync(app, cx);
                state.step(key == "up", &app.address, cx);
            });
        }))
        .child(
            canvas(
                move |bounds, window, _| {
                    if rect.replace(Some(bounds)) != Some(bounds) {
                        window.on_next_frame(move |_, cx| {
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        });
                    }
                },
                |_, _, _, _| {},
            )
            // Align to the same edge as the accent line. Centering a
            // full-height anchor inside the field's asymmetric border
            // rounds differently at different display scales.
            .absolute()
            .bottom_0()
            // The list begins a point inside the field's border.
            .left(px(1.))
            .size_full(),
        );
    (frame, menu)
}

fn popup(
    list: &Entity<Suggestions>,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Option<Deferred> {
    let state = list.read(cx);
    let desktop = state.desktop.clone()?;
    if state.visible.is_empty() {
        return None;
    }
    let rect = state.rect.get()?;
    let outside = {
        let workspace = cx.entity();
        move |window: &mut Window, cx: &mut App| {
            workspace.update(cx, |app, cx| app.dispatch(Command::FocusList, window, cx));
        }
    };
    let proxy = {
        let (desktop, outside) = (desktop.clone(), outside.clone());
        move |cx: &mut App| {
            desktop.watch(cx, move |window, cx| {
                if !rect.contains(&window.mouse_position()) {
                    outside(window, cx);
                }
            })
        }
    };
    if desktop.away(window) {
        return Some(proxy(cx));
    }
    let owned = window.window_handle() == desktop.owner;
    let theme = Theme::for_window(window);
    let state = list.read(cx);
    let choices = state.choices.clone();
    let visible = state.visible.clone();
    let active = state.picker.active;
    let workspace = cx.entity();
    let list_picker = state.picker.clone();
    let mut room = desktop.room(window);
    if !desktop.leaves() {
        room.height = (room.height - rect.bottom()).max(px(Kind::Suggestions.height()));
    }
    let spec = Panel {
        id: "address-suggestions",
        label: tr(Text::AddressBar),
        width: rect.size.width,
        room,
        kind: Kind::Suggestions,
        count: visible.len(),
    };
    let mut field = Bounds::new(point(rect.left() - px(1.), rect.top()), rect.size);
    if window.is_fullscreen() && field.bottom() <= px(0.) {
        // The bars are out of view, but what is typed in them still has its list.
        field.origin.y = px(UNSEEN_FIELD) - field.size.height;
    }
    let at = desktop
        .spot(window, field, spec.size(cx), Placement::Attached)
        .origin;
    let pointer = desktop.clone();
    let panel = list_picker.panel(spec, window, cx, move |range, _| {
        range
            .map(|row| {
                let choice = choices[visible[row]].clone();
                let text = choice.clone();
                let workspace = workspace.clone();
                let choose = Rc::new(pointer.dispatch(
                    move |event: gpui::ClickEvent, window, cx| {
                        if event.standard_click() && !event.modifiers().modified() {
                            workspace.update(cx, |app, cx| app.open_address(&text, window, cx));
                        } else {
                            let path = workspace.read(cx).typed_path(&text);
                            activate_path(&workspace, &path, &event, window, cx);
                        }
                    },
                ));
                let other = choose.clone();
                picker::suggestion(
                    ("address-suggestion", row),
                    choice,
                    active == Some(row),
                    theme,
                )
                .on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    choose(event.clone(), window, cx)
                })
                .on_aux_click(move |event, window, cx| {
                    cx.stop_propagation();
                    other(event.clone(), window, cx)
                })
            })
            .collect()
    });
    let outside = desktop.dispatch(move |(), window, cx| outside(window, cx));
    let panel = panel.on_mouse_down_out(move |event, window, cx| {
        if !owned || !rect.contains(&event.position) {
            outside((), window, cx);
        }
    });
    let panel = crate::motion::popup(panel, "address-completions".into(), false);
    let content = deferred(
        anchored()
            .position(at)
            .child(crate::native_view::over(grayscale_text(panel), 8.)),
    )
    .with_priority(2);
    let (view, list) = (cx.weak_entity(), list.downgrade());
    let draw = move |window: &mut Window, cx: &mut App| {
        let list = list.upgrade()?;
        view.update(cx, |_, cx| popup(&list, window, cx))
            .ok()
            .flatten()
    };
    Some(desktop.settle(content, window, cx, true, draw, proxy))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_belongs_to_the_text_before_the_last_separator() {
        for (typed, folder) in [
            (r"D:\Data\", r"D:\Data\"),
            (r"D:\Data\sa", r"D:\Data\"),
            ("C:/w", "C:/"),
            (r"..\Sa", r"..\"),
            ("D:", ""),
            ("sibling", ""),
        ] {
            assert_eq!(typed_folder(typed), folder);
        }
    }

    #[test]
    fn choices_keep_their_order_and_match_in_any_case() {
        let rows: Vec<SharedString> = (0..30).map(|i| format!("A{i}").into()).collect();
        assert_eq!(&*matching(&rows, "a"), &(0..30).collect::<Vec<usize>>());
        assert_eq!(
            &*matching(&rows, "a2"),
            &[2, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29]
        );
    }
}
