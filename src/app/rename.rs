//! An edit owns a snapshot of its selection. Selection, sorting, filtering and
//! directory notifications can all change the row indices during the edit.
use super::{Command, RSExplorer};
use crate::listing::paths::{self, Key};
use crate::locale::{Text, tr};
use crate::{
    input::{InputEvent, TextInput},
    shell::{self, Request},
};
use gpui::{App, AppContext, Context, Entity, Pixels, Point, Subscription, Window};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

pub(crate) struct NameEditor {
    pub(crate) input: Entity<TextInput>,
    anchor: Option<crate::inline_editor::Anchor>,
    target: Target,
    restore: gpui::FocusHandle,
    /// Says which characters a file name cannot have, until something else is typed.
    balloon: Option<(crate::balloon::Balloon, gpui::Task<()>)>,
    _subscriptions: Vec<Subscription>,
}

/// A drive may be visible in two views at once. Exactly one of them may
/// mount the text field or receive focus when editing ends.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LabelSite {
    Tree,
    Page,
}

enum Target {
    Files {
        paths: Vec<PathBuf>,
        suffix: String,
        /// Whether the item whose name is being edited is a folder.
        folder: bool,
    },
    Label(shell::labels::Label, LabelSite),
}

/// The name Explorer hands Windows for several items at once. Windows counts on from it and
/// gives every file its own extension back, so one that was typed only marks where the number
/// goes. A folder has none to give back: what follows a dot in its name is lost, number and all.
fn batch_name(input: &str, folder: bool) -> String {
    let dot = input
        .rfind('.')
        .filter(|&at| !input[at..].contains(' '))
        .unwrap_or(input.len());
    let (base, extension) = input.split_at(dot);
    if folder && !extension.is_empty() {
        return input.to_owned();
    }
    // Start numbering from an explicitly typed "(n)" when present.
    let numbered = base
        .strip_suffix(')')
        .and_then(|name| name.rsplit_once(" ("))
        .is_some_and(|(stem, n)| {
            !stem.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
        });
    if numbered {
        input.to_owned()
    } else {
        format!("{base} (1){extension}")
    }
}

fn next_for_rename(
    count: usize,
    current: usize,
    reverse: bool,
    mut available: impl FnMut(usize) -> bool,
) -> Option<usize> {
    if current >= count {
        return None;
    }
    let mut row = current;
    for _ in 1..count {
        row = if reverse {
            row.checked_sub(1).unwrap_or(count - 1)
        } else if row + 1 == count {
            0
        } else {
            row + 1
        };
        if available(row) {
            return Some(row);
        }
    }
    None
}

impl RSExplorer {
    /// The rename editor, when it is editing this row: Explorer renames in place, in the row
    /// the name belongs to.
    pub(crate) fn rename_editor(&self, path: &Path) -> Option<&crate::inline_editor::Anchor> {
        self.editor
            .as_ref()
            .filter(|editor|matches!(&editor.target,Target::Files{paths,..} if paths.first().is_some_and(|target|target==path)))
            .and_then(|editor|editor.anchor.as_ref())
    }

    pub(crate) fn rename_overlay(&self) -> Option<gpui::AnyElement> {
        let editor = self.editor.as_ref()?;
        Some(editor.anchor.as_ref()?.host(editor.input.clone()))
    }

    pub(crate) fn drive_editor(&self) -> Option<(&Path, crate::inline_editor::Anchor)> {
        let editor = self.editor.as_ref()?;
        let Target::Label(label, LabelSite::Page) = &editor.target else {
            return None;
        };
        Some((label.path(), editor.anchor.clone()?))
    }

    pub(crate) fn place_editor(&self, site: LabelSite) -> Option<(&Path, Entity<TextInput>)> {
        let editor = self.editor.as_ref()?;
        if let Target::Label(label, origin) = &editor.target
            && *origin == site
        {
            Some((label.path(), editor.input.clone()))
        } else {
            None
        }
    }

    pub(crate) fn request_label(
        &mut self,
        path: PathBuf,
        site: LabelSite,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !shell::labels::supports(&path) || self.editor.is_some() {
            return;
        }
        self.cancel_click_rename();
        let ticket = self.rename_ticket;
        let focus = window.focused(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(label)) = super::on_worker("rsexplorer-label", move || {
                shell::labels::Label::read(&path)
            })
            .await
            else {
                return;
            };
            let _ = this.update_in(cx, |app, window, cx| {
                if app.rename_ticket == ticket && window.focused(cx) == focus {
                    app.begin_label(label, site, window, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn begin_label(
        &mut self,
        label: shell::labels::Label,
        site: LabelSite,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.is_some() {
            return;
        }
        if site == LabelSite::Page
            && self
                .page
                .as_ref()
                .and_then(|page| page.drive_label(cx))
                .as_deref()
                != Some(label.path())
        {
            return;
        }
        let name = label.text().to_owned();
        if site == LabelSite::Page
            && let Some(page) = &self.page
        {
            page.reveal_cursor(cx);
        }
        let selected = name.len();
        self.edit(name, selected, Target::Label(label, site), window, cx);
    }

    pub(super) fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_some() || self.operations.touch(&self.selected_paths()) {
            return;
        }
        if let Some(page) = &self.page {
            if let Some(path) = page.drive_label(cx) {
                self.request_label(path, LabelSite::Page, window, cx);
            }
            return;
        }
        if !self.can_edit_names() || self.selection_rights().is_some_and(|r| !r.renames()) {
            return;
        }
        let Some(index) = self
            .cursor
            .filter(|i| self.selected.contains(i))
            .or_else(|| self.selected.first().copied())
        else {
            return;
        };
        let entry = &self.entries[index];
        let mut paths = self.selected_paths();
        if let Some(focus) = paths.iter().position(|p| *p == entry.path) {
            paths.rotate_left(focus);
        }
        self.reveal = Some(index);
        if self.folder_view == crate::folder_views::FolderView::Details {
            // F2 follows the name field, even if the file icon is in a
            // different column or the name is currently off screen.
            let slot = self
                .columns()
                .position(|field| field == crate::listing::SortColumn::Name)
                .unwrap_or(0);
            let mut focus = self.item_focus;
            focus.field(
                slot,
                &self.horizontal,
                self.measured_columns(window.scale_factor())
                    .map(|(_, width)| width),
            );
        }
        let (name, selected, suffix) = entry.rename_parts(self.show_file_extensions);
        let folder = entry.is_dir;
        self.edit(
            name,
            selected,
            Target::Files {
                paths,
                suffix,
                folder,
            },
            window,
            cx,
        );
    }

    fn edit(
        &mut self,
        name: String,
        selected: usize,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        let restore = match &target {
            Target::Files { .. } | Target::Label(_, LabelSite::Page) => self.focus_handle(cx),
            Target::Label(_, LabelSite::Tree) => {
                window.focused(cx).unwrap_or_else(|| self.focus_handle(cx))
            }
        };
        use crate::inline_editor::Style;
        let mode = self.current_view(cx);
        let style = match target {
            Target::Label(_, LabelSite::Tree) => Style::Embedded,
            _ if mode.spreads() => Style::Centered,
            _ if mode == crate::folder_views::FolderView::Tiles => Style::Centered,
            _ => {
                let scrolled = self.details_scroll.scroll.max_offset().y > gpui::px(0.);
                let inset = if matches!(
                    mode,
                    crate::folder_views::FolderView::Content
                        | crate::folder_views::FolderView::List
                ) {
                    0.
                } else {
                    crate::details::PANE_PADDING
                };
                let gutter = if scrolled { crate::scrollbar::BAND } else { 0. };
                Style::Row {
                    trailing: (gutter + 1.5 - inset).max(0.),
                    table: mode == crate::folder_views::FolderView::Details,
                }
            }
        };
        let files = matches!(target, Target::Files { .. });
        let input = cx.new(|cx| {
            let input = TextInput::new(name, cx)
                .inline(style)
                .with_accessible_label(tr(Text::Rename));
            if files {
                input.refusing(shell::refused_in_names)
            } else {
                input
            }
        });
        let subscription =
            cx.subscribe_in(&input, window, |app, _, event: &InputEvent, window, cx| {
                let command = match event {
                    InputEvent::Submit => Command::SubmitEditor,
                    InputEvent::Cancel => Command::CancelEditor,
                };
                app.dispatch(command, window, cx);
            });
        let refused = cx.subscribe_in(
            &input,
            window,
            |app, input, _: &crate::input::Refused, window, cx| {
                app.show_name_balloon(input.clone(), window, cx);
            },
        );
        let edited = cx.subscribe(&input, |app, _, _: &crate::input::Edited, _| {
            if let Some(editor) = &mut app.editor {
                editor.balloon = None;
            }
        });
        input.update(cx, |input, cx| input.select_bytes(0..selected, cx));
        let focus = input.read(cx).focus_handle();
        self.editor = Some(NameEditor {
            input,
            anchor: (!matches!(target, Target::Label(_, LabelSite::Tree)))
                .then(|| crate::inline_editor::Anchor::new(window.scale_factor())),
            target,
            restore,
            balloon: None,
            _subscriptions: vec![subscription, refused, edited],
        });
        cx.notify();
        cx.on_next_frame(window, move |app, window, cx| {
            if app
                .editor
                .as_ref()
                .is_some_and(|editor| editor.input.read(cx).focus_handle() == focus)
            {
                window.focus(&focus, cx);
            }
        });
    }

    /// Hangs Windows' balloon under the box that refused a character.
    fn show_name_balloon(
        &mut self,
        input: Entity<TextInput>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        unsafe {
            use windows::Win32::{
                System::Diagnostics::Debug::MessageBeep, UI::WindowsAndMessaging::MB_OK,
            };
            let _ = MessageBeep(MB_OK);
        }
        // The box grows when part of what was pasted went in. Wait until it is drawn.
        cx.on_next_frame(window, move |app, window, cx| {
            let frame = input.read(cx).frame();
            let Some(editor) = app.editor.as_mut().filter(|editor| editor.input == input) else {
                return;
            };
            editor.balloon = frame
                .and_then(|frame| {
                    crate::balloon::Balloon::show(tr(Text::InvalidName), frame, window)
                })
                .map(|balloon| {
                    let expires = cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(crate::balloon::LASTS).await;
                        let _ = this.update(cx, |app, _| {
                            if let Some(editor) = &mut app.editor {
                                editor.balloon = None;
                            }
                        });
                    });
                    (balloon, expires)
                });
        });
        cx.notify();
    }

    /// Explorer renames an item when its name is clicked once more after it is already the one
    /// selected item, but only once the double-click time has passed with no second click: a
    /// second click inside it makes the pair an open. Every row click calls this or
    /// `cancel_click_rename`, so only the last click can start one.
    pub(crate) fn rename_after_pause(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.selected_entry(cx) else {
            return;
        };
        let focus = self.focus_handle(cx);
        self.rename_ticket += 1;
        let ticket = self.rename_ticket;
        let pause = crate::click::double_click_time();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(pause).await;
            let _ = this.update_in(cx, |app, window, cx| {
                let still = app.rename_ticket == ticket
                    && app.editor.is_none()
                    && focus.is_focused(window)
                    && app.focus_handle(cx) == focus
                    && app
                        .selected_entry(cx)
                        .is_some_and(|item| item.path == selected.path);
                if still {
                    app.dispatch(Command::Rename, window, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A click that is not a rename's: any waiting rename is called off.
    pub(crate) fn cancel_click_rename(&mut self) {
        self.rename_ticket += 1;
    }

    pub(super) fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.take() {
            window.focus(&editor.restore, cx);
        }
    }

    /// Explorer ends a rename when the pointer goes down anywhere but the field itself, keeping
    /// whatever has been typed. Called from the window's root, so every press the editor does
    /// not take for itself reaches it, including presses on the command bar and the pane's
    /// empty space, which the item's own row never hears.
    pub(crate) fn editor_press_outside(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inside = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.input.read(cx).contains(position));
        if inside || self.editor.is_none() {
            return;
        }
        self.submit_editor(window, cx);
    }

    pub(crate) fn editing_name(&self, window: &Window, cx: &App) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.input.read(cx).focus_handle().is_focused(window))
    }

    pub(crate) fn advance_editor(
        &mut self,
        reverse: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let Target::Files { paths, .. } = &editor.target else {
            self.finish_editor(None, window, cx);
            cx.notify();
            return;
        };
        // The operation can change both the order and the indices.
        let next = self
            .entries
            .iter()
            .position(|e| e.path == paths[0])
            .and_then(|current| {
                next_for_rename(self.entries.len(), current, reverse, |i| {
                    !self.grouping.is_hidden(i)
                        && !self.selected.contains(&i)
                        && self.entries[i]
                            .rights()
                            .is_none_or(|rights| rights.renames())
                })
            })
            .map(|i| self.entries[i].path.clone());
        self.finish_editor(next, window, cx);
        cx.notify();
    }

    pub(super) fn submit_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_editor(None, window, cx)
    }

    fn rename_label(
        &mut self,
        label: shell::labels::Label,
        value: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let owner = crate::owner_hwnd(window);
        let volumes = crate::volumes::Volumes::shared(cx);
        let task = self
            .operations
            .start(super::work::Task::on(vec![label.path().to_owned()]));
        self.error = None;
        cx.spawn(async move |this, cx| {
            let result = super::on_worker("rsexplorer-label", move || label.rename(&value, owner))
                .await
                .map_err(|e| e.to_string())
                .and_then(|result| result);
            volumes.update(cx, |volumes, cx| volumes.refresh(cx));
            let _ = this.update(cx, |app, cx| {
                app.operations.finish(task);
                match result {
                    Ok(()) => {}
                    Err(error) => app.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_editor(
        &mut self,
        next: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let value = editor.input.read(cx).value().to_string();
        let (paths, suffix, folder) = match &editor.target {
            Target::Files {
                paths,
                suffix,
                folder,
            } => (paths, suffix, *folder),
            Target::Label(label, _) => {
                let label = label.clone();
                self.close_editor(window, cx);
                if value != label.text() {
                    self.rename_label(label, value, window, cx);
                }
                return;
            }
        };
        let full_name = format!("{value}{suffix}");
        // Explorer takes an emptied name for a change of mind.
        if value.trim().is_empty()
            || paths[0]
                .file_name()
                .is_some_and(|original| original.to_string_lossy() == full_name)
            || crate::listing::names::of(&paths[0]).is_some_and(|label| label == full_name)
        {
            self.close_editor(window, cx);
            if let Some(path) = next
                && let Some(i) = paths::find(&self.entries, &path)
            {
                self.select(i, false, false, true);
                self.begin_rename(window, cx);
            }
            return;
        }
        let name = if paths.len() > 1 {
            batch_name(&value, folder)
        } else {
            full_name
        };
        let Some(NameEditor {
            target: Target::Files { paths, .. },
            restore,
            ..
        }) = self.editor.take()
        else {
            return;
        };
        window.focus(&restore, cx);
        self.run_shell_following(
            Request::Rename { paths, name },
            next,
            crate::owner_hwnd(window),
            cx,
        );
    }

    pub(super) fn restore_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.listing.is_some() {
            return;
        }
        let Some((paths, rename)) = self.pending_selection.take() else {
            return;
        };
        // Something else is being named by now.
        if self.page.is_some() || self.editor.is_some() {
            return;
        }
        let Some(primary) = paths.first() else {
            return;
        };
        let first = paths::find(&self.entries, primary);
        if paths.len() > 1 {
            let wanted: HashSet<_> = paths.iter().map(|p| Key(p)).collect();
            let selected = self
                .entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| {
                    (wanted.contains(&Key(&e.path)) && !self.grouping.is_hidden(i)).then_some(i)
                })
                .collect::<std::collections::BTreeSet<_>>();
            if !selected.is_empty() {
                self.cursor = first
                    .filter(|i| selected.contains(i))
                    .or_else(|| selected.first().copied());
                self.selected = selected.into();
                self.anchor = self.cursor;
                self.reveal = self.cursor;
            }
        } else if let Some(i) = first {
            self.select(i, false, false, true);
            if rename {
                self.begin_rename(window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{batch_name, next_for_rename};

    #[test]
    fn tab_wraps_and_skips_selected_hidden_and_non_file_rows() {
        let eligible = |i| matches!(i, 3 | 6 | 7);
        assert_eq!(next_for_rename(8, 3, true, eligible), Some(7));
        assert_eq!(next_for_rename(8, 7, false, eligible), Some(3));
        assert_eq!(next_for_rename(8, 3, false, eligible), Some(6));
        assert_eq!(next_for_rename(8, 7, true, eligible), Some(6));
        assert_eq!(next_for_rename(3, 0, true, |i| i == 0), None);
        assert_eq!(next_for_rename(0, 0, false, eligible), None);
    }
    #[test]
    fn batch_names_count_before_a_typed_extension() {
        for (typed, name) in [
            ("Pic", "Pic (1)"),
            ("Pic.txt", "Pic (1).txt"),
            ("Pic (5)", "Pic (5)"),
            ("Photos (20).JPG", "Photos (20).JPG"),
            ("旅行.2026.txt", "旅行.2026 (1).txt"),
            ("con", "con (1)"),
            (".abc", " (1).abc"),
            ("a.b c", "a.b c (1)"),
        ] {
            assert_eq!(batch_name(typed, false), name);
        }
        assert_eq!(batch_name("All", true), "All (1)");
        assert_eq!(batch_name("x.y", true), "x.y");
    }
}
