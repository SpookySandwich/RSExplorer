//! The native menu owns provider commands. View commands, inline rename and
//! navigation return to the pane that opened it, with its selection checked again.
use super::{
    Command, Place, PlaceAction, RSExplorer, RowAction, Submenu, place_action, submenu_rows,
};
use crate::locale::{Text, tr};
use crate::{
    app::LabelSite,
    classic_menu::{self, Mark, Model, Row, Target},
};
use gpui::{App, Context, Pixels, Point, Window};
use std::path::PathBuf;

enum Choice {
    Run(Command),
    Place(PlaceAction),
    Label(PathBuf, LabelSite),
}

#[derive(Default)]
struct Client {
    model: Model,
    choices: Vec<Choice>,
    targets: Option<super::files::Files>,
}
impl Client {
    fn bind(&mut self, choice: Choice, names: &[&'static str]) -> usize {
        let index = self.choices.len();
        self.choices.push(choice);
        self.model
            .aliases
            .extend(names.iter().map(|&name| (name, index)));
        index
    }
    /// A row with the access key Windows gives it.
    fn add(
        &mut self,
        key: Option<char>,
        label: &str,
        choice: Choice,
        enabled: bool,
        names: &[&'static str],
    ) {
        let index = self.bind(choice, names);
        self.model.rows.push(Row::Action {
            label: label.into(),
            index,
            enabled,
            mark: Mark::None,
            key,
        });
    }
    fn branch(&mut self, app: &RSExplorer, title: &str, key: char, menu: Submenu, cx: &App) {
        let mut group = None;
        let mut choices = Vec::new();
        for row in submenu_rows(app, menu, 1., cx) {
            let key = row.action.access_key(None);
            let RowAction::Command(command) = row.action else {
                continue;
            };
            if group.is_some_and(|g| g != row.group) {
                choices.push(Row::Separator);
            }
            group = Some(row.group);
            let index = self.bind(Choice::Run(command), &[]);
            let label = if row.shortcut.is_empty() {
                row.label.to_string()
            } else {
                format!("{}\t{}", row.label, row.shortcut)
            };
            choices.push(Row::Action {
                label,
                index,
                enabled: row.enabled,
                mark: if row.checked { Mark::Radio } else { Mark::None },
                key,
            });
        }
        self.model.rows.push(Row::Branch {
            label: title.to_owned(),
            key: Some(key),
            rows: choices,
        });
    }

    fn background(&mut self, app: &RSExplorer, cx: &App) -> Target {
        self.branch(app, tr(Text::View), 'V', Submenu::View, cx);
        let fixed = app.current_sort(cx).is_none();
        for (title, key, menu) in [
            (tr(Text::SortBy), 'O', Submenu::SortBy),
            (tr(Text::GroupBy), 'P', Submenu::GroupBy),
        ] {
            if fixed {
                self.model.rows.push(Row::Branch {
                    label: title.to_owned(),
                    key: Some(key),
                    rows: Vec::new(),
                });
            } else {
                self.branch(app, title, key, menu, cx);
            }
        }
        let refresh = Choice::Run(Command::Refresh);
        self.add(Some('E'), tr(Text::Refresh), refresh, true, &[]);
        // It says Paste even where nothing can be put.
        if app.search_query().is_none() {
            self.model.joined = true;
            self.model.rows.push(Row::Separator);
            if app.source == crate::listing::Source::Disk && app.cwd.parent().is_some() {
                self.add(
                    Some('F'),
                    tr(Text::CustomizeFolder),
                    Choice::Run(Command::CustomizeFolder),
                    app.can_folder_properties(),
                    &[],
                );
                self.model.rows.push(Row::Separator);
            }
            self.add(
                Some('P'),
                tr(Text::Paste),
                Choice::Run(Command::Paste),
                app.clipboard_files && app.drop_destination().is_some(),
                &[],
            );
            if app.clipboard_links && app.destination().is_some() {
                self.add(
                    Some('S'),
                    tr(Text::PasteShortcut),
                    Choice::Run(Command::PasteShortcut),
                    true,
                    &[],
                );
            }
            use crate::shell::commands::Action;
            for (action, key, shortcut) in
                [(Action::Undo, 'U', "Ctrl+Z"), (Action::Redo, 'R', "Ctrl+Y")]
            {
                if let Some(description) = app.history(cx).description(action) {
                    let label = format!("{}\t{shortcut}", action.concise(description));
                    self.add(
                        Some(key),
                        &label,
                        Choice::Run(Command::History(action, description.to_owned())),
                        true,
                        &[],
                    );
                }
            }
        }
        if app.search_query().is_some() {
            Target::View
        } else {
            Target::Folder(app.cwd.clone())
        }
    }
    fn locations(&mut self, place: bool, tab: bool) {
        if tab {
            self.tab_location(place);
        }
        self.window_location(place);
    }
    fn tab_location(&mut self, place: bool) {
        let tab = if place {
            Choice::Place(PlaceAction::OpenInTab)
        } else {
            Choice::Run(Command::OpenInTab)
        };
        self.add(
            Some('b'),
            tr(Text::OpenInNewTab),
            tab,
            true,
            &["opennewtab"],
        );
    }
    fn window_location(&mut self, place: bool) {
        let window = if place {
            Choice::Place(PlaceAction::OpenInWindow)
        } else {
            Choice::Run(Command::NewWindowSelection)
        };
        self.add(
            Some('e'),
            tr(Text::OpenInNewWindow),
            window,
            true,
            &["opennewwindow"],
        );
    }
    fn files(&mut self, app: &RSExplorer, cx: &App) -> Option<Target> {
        let selected = app.active_selection(cx);
        let index = *selected.first()?;
        let set = super::files::Files::capture(app, index, cx)?;
        if app.source.archive().is_some() {
            // Its own folder makes the whole menu. The commands it shares with the pane run
            // here, where a file being opened can outlive the menu.
            for (command, names) in [
                (Command::OpenSelection, &["open", "explore"][..]),
                (Command::Cut, &["cut"]),
                (Command::Copy, &["copy"]),
                (Command::Recycle, &["delete"]),
                (Command::Properties, &["properties"]),
            ] {
                self.bind(Choice::Run(command), names);
            }
            self.targets = Some(set);
            return Some(Target::Items(app.active_paths(cx)));
        }
        if set.folders {
            self.bind(Choice::Run(Command::OpenSelection), &["open", "explore"]);
            // Several folders of a list open in windows alone.
            self.locations(false, app.page.is_some() || set.count() == 1);
        } else if app.page.is_none() && crate::shell::shortcut::is_link(&set.primary.path) {
            // A folder it leads to opens in this window. Whether it does is found out on the
            // menu's own thread.
            self.bind(Choice::Run(Command::OpenSelection), &["open", "explore"]);
            let start = self.model.rows.len();
            self.locations(false, true);
            let rows = self.model.rows.split_off(start);
            self.model.linked = Some((set.primary.path.clone(), rows));
        }
        if app.page.is_none() {
            if app.can_edit_names() && app.supports_file_command(&Command::Rename) {
                self.bind(Choice::Run(Command::Rename), &["rename"]);
            }
            let library = matches!(app.source, crate::listing::Source::Library(_));
            if (app.search_query().is_some() || library) && selected.len() == 1 {
                self.add(
                    Some('i'),
                    if set.primary.is_dir {
                        tr(Text::OpenFolderLocation)
                    } else {
                        tr(Text::OpenFileLocation)
                    },
                    Choice::Run(Command::OpenContainingFolder),
                    true,
                    &["opencontaining"],
                );
            }
        }
        self.targets = Some(set);
        // Windows takes the commands from the first item, the one the menu was opened on.
        Some(Target::Items(if app.page.is_some() {
            app.active_paths(cx)
        } else {
            app.paths_from_cursor()
        }))
    }
    fn place(&mut self, place: &Place) -> Option<Target> {
        let Place::Row { path, site, .. } = place else {
            return None;
        };
        self.bind(
            Choice::Run(Command::Navigate(path.clone())),
            &["open", "explore"],
        );
        self.locations(true, true);
        if crate::shell::labels::supports(path) {
            self.bind(Choice::Label(path.clone(), *site), &["rename"]);
        }
        Some(Target::Items(vec![path.clone()]))
    }
}

pub(super) fn show(
    app: &mut RSExplorer,
    on_files: bool,
    place: Option<Place>,
    at: Point<Pixels>,
    extended: bool,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    let Some(owner) = crate::owner_hwnd(window) else {
        return;
    };
    let mut client = Client::default();
    let target = if let Some(place) = &place {
        let Some(target) = client.place(place) else {
            return;
        };
        target
    } else if on_files {
        let Some(target) = client.files(app, cx) else {
            return;
        };
        target
    } else {
        client.background(app, cx)
    };
    let focus = app.focus_handle(cx);
    let path = app.cwd.clone();
    let query = app.search_query().map(str::to_owned);
    let Ok(result) = classic_menu::request(
        owner,
        at,
        window.scale_factor(),
        target,
        extended,
        client.model,
    ) else {
        return;
    };
    cx.spawn_in(window, async move |this, cx| {
        let result = crate::page::shell::receive(result).await;
        let _ = this.update_in(cx, |app, window, cx| {
            if app.cwd != path
                || app.focus_handle(cx) != focus
                || app.editor.is_some()
                || app.context_menu.popup.is_some()
                || query.as_deref() != app.search_query()
                || client
                    .targets
                    .as_ref()
                    .is_some_and(|targets| !targets.current(app, cx))
            {
                return;
            }
            let index = match result {
                Ok(None) => return,
                Err(error) => {
                    app.error = Some(error);
                    cx.notify();
                    return;
                }
                Ok(Some(i)) => i,
            };
            let Some(choice) = client.choices.into_iter().nth(index) else {
                return;
            };
            match choice {
                Choice::Run(command) => app.dispatch(command, window, cx),
                Choice::Place(action) => {
                    if let Some(place) = place {
                        place_action(app, action, &place, window, cx);
                    }
                }
                Choice::Label(path, site) => app.request_label(path, site, window, cx),
            }
        });
    })
    .detach();
}
