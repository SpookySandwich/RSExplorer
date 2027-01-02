use crate::locale::{Text, tr};
use crate::log;
mod classic;
mod files;
mod header;
mod recent;
use gpui::{
    Action, AnyElement, App, Bounds, Context, Deferred, Div, ElementId, FocusHandle,
    InteractiveElement, IntoElement, KeyBinding, MouseButton, ParentElement, Pixels, Point,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window,
    div, img, point, px,
};
pub(crate) use header::{PageColumnAction, PageFilter, columns, filter, page_fields, page_filter};
use std::{cell::Cell, path::PathBuf, rc::Rc, sync::Arc};

use crate::{
    app::{Command, LabelSite, RSExplorer},
    fluent::Theme,
    flyout,
    folder_views::FolderView,
    icons::{Icon, command_icon},
    listing,
    native_actions::{self, PlaceVerb, Request as NativeRequest},
    places_tree::{Kind, Row},
    prefs::TreeOption,
    shell::{
        ai_actions::{self, AiAction},
        archive::Format,
        capture::MenuProbe,
        extensions,
        items::offers::{Chosen, Offer},
    },
    shell_icons::{IconKey, IconState, ShellIcons},
    tabs::OpenInTab,
    view::command_bar::{new_item_types, new_type_icon},
    windows_ui,
};

const MENU_CONTEXT: &str = "RSExplorerContextMenu";

#[derive(Action, Clone, Debug, PartialEq)]
#[action(namespace = rsexplorer, no_json, no_register)]
enum MenuKey {
    Open,
    Classic,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    Modern,
    Classic,
    Extended,
}

type IconAnchor = (usize, Point<Pixels>);

#[derive(Default)]
pub(crate) struct ContextMenu {
    pane: Cell<Bounds<Pixels>>,
    icon: Rc<Cell<Option<IconAnchor>>>,
    press: Option<Press>,
    next_id: u64,
    popup: Option<Popup>,
    commands: ShellRows,
    recent: std::collections::VecDeque<recent::Recent>,
}

/// Owned display data only. Native interfaces and handles stay on the STA.
#[derive(Default)]
struct ShellRows {
    associations: native_actions::Associations,
    verbs: Option<Vec<crate::shell::items::Verb>>,
    apps: Vec<extensions::Entry>,
    phone: bool,
    ai: Vec<AiAction>,
    /// The programs Explorer's Share with lists for the files.
    share: Vec<extensions::Entry>,
}

/// Keep the pending gesture in its own tab. A right press can commit once,
/// either as a transfer after crossing the threshold or as a menu on release.
struct Press {
    target: Subject,
    at: Point<Pixels>,
    extended: bool,
}
enum Subject {
    Page(PagePress),
    Item {
        index: usize,
        revision: u64,
        path: PathBuf,
    },
    Background,
    Place(Place),
}
struct PagePress {
    selection: std::rc::Rc<std::collections::BTreeSet<usize>>,
    focus: FocusHandle,
}
impl PagePress {
    fn current(&self, app: &RSExplorer, cx: &App) -> bool {
        app.page.is_some()
            && app.focus_handle(cx) == self.focus
            && app.active_selection(cx).unchanged(&self.selection)
    }
}
impl Press {
    fn moved(&self, at: Point<Pixels>) -> bool {
        (at - self.at).magnitude() >= 4.
    }
}

impl ContextMenu {
    /// Record only the selection that owns the Apps key. Measuring its painted
    /// slot also handles thumbnail heights, scroll offsets and reordered columns.
    pub(crate) fn anchor_icon(
        &self,
        index: usize,
        icon: AnyElement,
        offset: Point<Pixels>,
    ) -> AnyElement {
        let anchor = self.icon.clone();
        div()
            .flex_none()
            .child(icon)
            .on_children_prepainted(move |children, _, _| {
                anchor.set(
                    children
                        .first()
                        .map(|bounds| (index, bounds.center() + offset)),
                );
            })
            .into_any_element()
    }

    pub(crate) fn begin_pane(&self, bounds: Bounds<Pixels>) {
        self.pane.set(bounds);
        self.icon.set(None);
    }

    fn keyboard_position(&self, row: Option<usize>) -> Point<Pixels> {
        let pane = self.pane.get();
        if let Some((index, center)) = self.icon.get()
            && Some(index) == row
        {
            return point(
                center.x.clamp(pane.left(), pane.right()),
                center.y.clamp(pane.top(), pane.bottom()),
            );
        }
        pane.origin
    }

    pub fn cancel_press(&mut self) {
        self.press = None;
    }

    fn press(&mut self, target: Subject, event: &gpui::MouseDownEvent) {
        self.press = Some(Press {
            target,
            at: event.position,
            extended: event.modifiers.shift,
        });
    }

    pub(crate) fn press_page(
        &mut self,
        focus: FocusHandle,
        selection: &crate::app::Selected,
        event: &gpui::MouseDownEvent,
    ) {
        self.press(
            Subject::Page(PagePress {
                selection: selection.snapshot(),
                focus,
            }),
            event,
        );
    }

    pub(crate) fn begin_drag(
        app: &mut RSExplorer,
        at: Point<Pixels>,
        cx: &App,
    ) -> Option<(Vec<PathBuf>, bool, crate::shell::drag::Access)> {
        if !app.context_menu.press.as_ref()?.moved(at) {
            return None;
        }
        match app.context_menu.press.take()?.target {
            Subject::Item {
                index,
                revision,
                path,
            } => Some(crate::dragdrop::snapshot(app, index, revision, &path)),
            Subject::Page(press) if press.current(app, cx) => {
                let page = app.page.as_ref()?;
                page.selected_files(cx)
                    .then(|| (page.selected_paths(cx), false, page.drag_access(cx)))
            }
            _ => None,
        }
    }
    fn offers(&self, command: &str) -> bool {
        self.commands.verbs.as_ref().is_none_or(|verbs| {
            verbs
                .iter()
                .any(|verb| verb.enabled && verb.name.eq_ignore_ascii_case(command))
        })
    }

    fn start_verb(&self) -> PlaceVerb {
        if self.commands.verbs.is_some() && self.offers("UnpinFromStart") {
            PlaceVerb::UnpinStart
        } else {
            PlaceVerb::PinStart
        }
    }

    fn verb(&self, path: &std::path::Path, verb: PlaceVerb) -> RowAction {
        if verb.name().is_some_and(|name| !self.offers(name)) {
            RowAction::Unavailable
        } else {
            RowAction::Verb(path.to_owned(), verb)
        }
    }
}

/// Build association lists and inspect optional verbs on a Shell worker.
/// Discard the result if a different popup has since taken its place.
fn query_handlers(
    app: &RSExplorer,
    id: u64,
    probe: Option<Rc<MenuProbe>>,
    cx: &mut Context<RSExplorer>,
) {
    let Some(popup) = app.context_menu.popup.as_ref() else {
        return;
    };
    let recycled = matches!(app.page, Some(crate::page::Page::RecycleBin(_)));
    if popup.place.is_none() && (app.selection_in_archive() || recycled) {
        return;
    }
    let (paths, open_with, verbs) = match (&popup.place, &popup.files) {
        (Some(Place::Row { path, .. }), _) => (vec![path.clone()], false, true),
        (None, None)
            if matches!(
                app.page,
                Some(crate::page::Page::ThisPc(_) | crate::page::Page::Network(_))
            ) =>
        {
            (vec![app.cwd.clone()], false, true)
        }
        (None, Some(files)) if files.count() == 1 => {
            let item = &files.primary;
            (
                vec![item.path.clone()],
                !item.is_dir,
                item.is_dir || item.sync.is_some() || app.page.is_some(),
            )
        }
        (None, Some(files)) => {
            // A multi-selection has one Open glyph, from the item the
            // menu was invoked on. Only the cloud verbs use all paths.
            let primary = &files.primary;
            let verbs = files.count() <= 512
                && (app.page.is_some()
                    || app
                        .selected
                        .iter()
                        .all(|&i| app.entries.get(i).is_some_and(|entry| entry.sync.is_some())));
            let open = !primary.is_dir;
            if !verbs && !open && !primary.is_dir {
                return;
            }
            (
                if verbs {
                    app.active_paths(cx)
                } else {
                    Vec::new()
                },
                open,
                verbs,
            )
        }
        _ => return,
    };
    let folder = popup
        .files
        .as_ref()
        .is_some_and(|files| files.primary.is_dir);
    use crate::shell::items::VerbSet;
    let requested = if popup.files.is_some()
        && paths
            .iter()
            .all(|path| path.is_absolute() && path.parent().is_some())
    {
        VerbSet::Selection { folder }
    } else {
        VerbSet::All
    };
    // The item the menu was opened on comes first. Its type decides.
    let association = popup
        .files
        .as_ref()
        .filter(|_| open_with)
        .map(|files| files.chosen(app, cx));
    let alive = Arc::downgrade(&popup.alive);
    // Read the label first. Third-party context handlers can spend seconds
    // checking a volume, and must never delay the standard Rename command.
    let editor = if matches!(
        popup.place,
        Some(Place::Row {
            kind: Kind::ThisPc | Kind::Drive,
            ..
        })
    ) {
        let (send, receive) = futures_channel::oneshot::channel();
        let editor_probe = probe.clone();
        cx.spawn(async move |this, cx| {
            let _probe = editor_probe;
            let Ok(Some(editable)) = receive.await else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                let Some(popup) = app.context_menu.popup.as_mut().filter(|p| p.id == id) else {
                    return;
                };
                popup.editable = Some(editable);
                cx.notify();
            });
        })
        .detach();
        Some(send)
    } else {
        None
    };
    let result = crate::page::shell::shell_worker(move || {
        if let Some(editor) = editor {
            let _ = editor.send(crate::shell::labels::Label::read(&paths[0]));
        }
        let opener = (folder && alive.strong_count() > 0).then(native_actions::folder_application);
        let names = association
            .as_ref()
            .filter(|_| alive.strong_count() > 0)
            .map(|(paths, folders)| {
                native_actions::file_associations(Chosen {
                    paths,
                    folders: *folders,
                })
            })
            .unwrap_or_default();
        let verbs = (verbs && alive.strong_count() > 0)
            .then(|| crate::shell::items::menu_verbs(&paths, requested));
        Ok((names, verbs, opener))
    });
    cx.spawn(async move |this, cx| {
        let _probe = probe;
        let (names, verbs, opener) = crate::page::shell::receive(result)
            .await
            .unwrap_or_default();
        let _ = this.update(cx, |app, cx| {
            let Some(popup) = app.context_menu.popup.as_mut().filter(|p| p.id == id) else {
                return;
            };
            popup.handlers_ready = true;
            if let Some(opener) = opener {
                ShellIcons::set_folder_application(opener, cx);
            }
            app.context_menu.commands.associations = names;
            app.context_menu.commands.verbs = verbs;
            cx.notify();
        });
    })
    .detach();
}

/// Enumerate registered app commands independently of the Open with list.
/// Closing the popup cancels enumeration before the next COM call.
fn query_apps(
    app: &mut RSExplorer,
    id: u64,
    probe: Option<Rc<MenuProbe>>,
    cx: &mut Context<RSExplorer>,
) {
    let Some(popup) = app.context_menu.popup.as_ref() else {
        return;
    };
    if popup.place.is_none() && app.selection_in_archive() {
        return;
    }
    let mut target = extensions::Target::default();
    // Explorer sends a recycled file to a phone, and has no other program work on it.
    let recycled = matches!(app.page, Some(crate::page::Page::RecycleBin(_)));
    let files = popup.files.as_ref().is_some_and(|files| files.documents);
    match (&popup.place, &popup.files) {
        (Some(Place::Row { path, .. }), _)
            if path.is_absolute() && !crate::places_tree::is_library(path) =>
        {
            target.add(path, true)
        }
        // What is not a file has nothing for another program to work on.
        (None, Some(_))
            if app
                .selection_rights()
                .is_some_and(|rights| !rights.is_file()) =>
        {
            return;
        }
        (None, Some(set)) => {
            if let Some(page) = &app.page {
                let mut paths = page.selected_paths(cx);
                paths.sort_by_key(|path| *path != set.primary.path);
                for path in paths.into_iter().take(extensions::ASKED) {
                    target.add(&path, !set.documents);
                }
                if recycled {
                    for entry in page.selection(cx).iter().filter_map(|&i| page.entry(i, cx)) {
                        target.add(&entry.path, entry.is_dir);
                    }
                }
            } else {
                let entries = app.selected.iter().map(|&index| app.entries.get(index));
                let Some(mut entries) = entries.collect::<Option<Vec<_>>>() else {
                    return;
                };
                entries.sort_by_key(|entry| entry.path != set.primary.path);
                for entry in entries.into_iter().take(extensions::ASKED) {
                    target.add(&entry.path, entry.is_dir);
                }
            }
        }
        (None, None) if app.search_query().is_none() && app.cwd.is_absolute() => {
            target = extensions::Target::background(&app.cwd)
        }
        _ => return,
    }
    let alive = Arc::downgrade(&popup.alive);
    let estimate = if recycled {
        (0, 0)
    } else {
        app.context_menu.expected_apps(popup.files.as_ref())
    };
    if let Some(popup) = &mut app.context_menu.popup {
        popup.pending_apps = estimate;
    }
    let result = crate::page::shell::shell_worker(move || {
        let phone = files && target.offers_phone();
        let ai = crate::shell::Apartment::ole()
            .ok()
            .filter(|_| files && !recycled)
            .map(|_apartment| ai_actions::list(target.paths()))
            .unwrap_or_default();
        let apps = if recycled {
            Vec::new()
        } else {
            target.list(alive)
        };
        Ok((phone, ai, apps))
    });
    cx.spawn(async move |this, cx| {
        let _probe = probe;
        let result = crate::page::shell::receive(result).await;
        let _ = this.update(cx, |app, cx| {
            let Some(popup) = app.context_menu.popup.as_mut().filter(|p| p.id == id) else {
                return;
            };
            // Empty results must also replace an earlier presentation.
            popup.pending_apps = (0, 0);
            popup.apps_ready = result.is_ok();
            let (phone, ai, rows) = result.unwrap_or_default();
            let commands = &mut app.context_menu.commands;
            commands.apps = rows;
            commands.phone = phone;
            commands.ai = ai;
            cx.notify();
        });
    })
    .detach();
}

/// The programs that take the files, which Windows needs a moment to gather. They fill a list of
/// their own, so nothing in the menu waits for them.
fn query_share(app: &RSExplorer, id: u64, cx: &mut Context<RSExplorer>) {
    let Some(popup) = app.context_menu.popup.as_ref() else {
        return;
    };
    let Some(files) = popup
        .files
        .as_ref()
        .filter(|files| files.documents && files.count() <= files::SHARED_FROM_MENU)
    else {
        return;
    };
    if app.selection_in_archive() || !files.primary.path.is_absolute() {
        return;
    }
    let paths = app.active_paths(cx);
    let alive = Arc::downgrade(&popup.alive);
    let result = crate::page::shell::shell_worker(move || {
        let _apartment = crate::shell::Apartment::ole()?;
        Ok(extensions::share_with(&paths, alive))
    });
    cx.spawn(async move |this, cx| {
        let rows = crate::page::shell::receive(result)
            .await
            .unwrap_or_default();
        let _ = this.update(cx, |app, cx| {
            if app
                .context_menu
                .popup
                .as_ref()
                .is_some_and(|popup| popup.id == id)
            {
                app.context_menu.commands.share = rows;
                cx.notify();
            }
        });
    })
    .detach();
}

fn application_icon(source: &str, scale: f32) -> IconKey {
    let points = crate::shell_icons::IconSize::new(16., scale);
    if source.starts_with("shell:") {
        IconKey::place(source, points)
    } else {
        IconKey::resource(source, points)
    }
}

// Reserve the same slot while the Shell is still loading the application's icon.
fn shell_glyph(image: Option<IconState>) -> AnyElement {
    match image {
        Some(IconState::Ready(image)) => img(image).size(px(16.)).into_any_element(),
        _ => div().size(px(16.)).into_any_element(),
    }
}

fn app_items(
    rows: &[extensions::Entry],
    controller: &flyout::Controller,
    depth: usize,
    window: &Window,
    cx: &mut Context<RSExplorer>,
) -> Vec<flyout::Item<RowAction>> {
    let scale = window.scale_factor();
    let keys = rows
        .iter()
        .filter_map(|row| row.icon.as_deref().map(|s| application_icon(s, scale)))
        .collect::<Vec<_>>();
    let mut images = ShellIcons::visible(&keys, window.window_handle(), cx).into_iter();
    rows.iter()
        .map(|row| {
            let mut item = if let Some(action) = &row.action {
                flyout::Item::action(row.label.clone(), RowAction::Extension(action.clone()))
            } else {
                controller
                    .branch(depth, row.label.clone(), || {
                        flyout::Menu::new(
                            row.label.clone(),
                            0.,
                            app_items(&row.children, controller, depth + 1, window, cx),
                        )
                        .cascade()
                    })
                    .enabled(!row.children.is_empty())
            }
            .access_key(row.access_key)
            .enabled(row.enabled);
            if row.separated {
                item = item.section();
            }
            if let Some(value) = row.checked {
                item = item.check(value);
            }
            if row.icon.is_some() {
                item = item.glyph(shell_glyph(images.next()));
            }
            item
        })
        .collect()
}

struct Popup {
    history: crate::shell::commands::History,
    editable: Option<crate::shell::labels::Label>,
    header: Option<Box<header::Filter>>,
    alive: Arc<()>,
    apps_ready: bool,
    pending_apps: (usize, usize),
    handlers_ready: bool,
    previous_focus: Option<FocusHandle>,
    id: u64,
    focus: FocusHandle,
    position: Point<Pixels>,
    directory: PathBuf,
    search: Option<String>,
    files: Option<files::Files>,
    place: Option<Place>,
    controller: flyout::Controller,
    desktop: flyout::Desktop,
    /// The menu is not dismissed on the frames before its focus lands.
    settled: bool,
    _blur: Subscription,
    _activation: Subscription,
    _bounds: Subscription,
}

/// The lists Explorer opens beside a row with a chevron.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Submenu {
    Share,
    Ai,
    Compress,
    OpenWith,
    View,
    SortBy,
    GroupBy,
    New,
}

/// The navigation pane's row whose menu is open, in the terms the menu needs: Explorer gives a
/// place rows of its own, and each of them acts on the place the pane row stands for.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Place {
    Row {
        root: Arc<std::path::Path>,
        path: PathBuf,
        label: SharedString,
        kind: Kind,
        site: LabelSite,
        /// The Quick access row reads "Unpin from Quick access" for a folder it holds.
        pinned: bool,
        /// Quick access holds it for having been used lately.
        lately: bool,
        /// A branch that is open offers Collapse rather than Expand.
        open: bool,
        /// The row draws a disclosure chevron at all, so its menu offers Expand or Collapse.
        caret: bool,
    },
    /// The pane's own empty space, whose menu is about what the pane shows.
    Pane,
    /// The heading of one of Home's two parts: Quick access, or the files under it.
    Section { files: bool, closed: bool },
}

/// What a row does when it is chosen.
#[derive(Clone, Debug)]
enum RowAction {
    Availability(native_actions::Availability),
    Extension(extensions::Choice),
    /// A command the files' own type has.
    Offer(Offer),
    Ai(AiAction),
    /// Goes to where a shortcut leads and selects it there.
    Reveal(PathBuf),
    Verb(PathBuf, PlaceVerb),
    Command(Command),
    /// Opens the list beside the row. The rows of the list are built as it opens, so they
    /// follow the folder as it changes.
    Submenu(Submenu),
    /// A row of the navigation pane's menu, which acts on the place the menu opened on.
    Place(PlaceAction),
    /// A row Explorer shows for something this app cannot do yet: it is drawn, and cannot be
    /// chosen.
    Unavailable,
    /// The Shell's own classic menu, the one behind Shift+F10.
    Classic,
    /// Opens the file with one of the programs its type's Open with list names.
    OpenWith(String),
    SearchStore(String),
}

impl RowAction {
    fn name(&self) -> String {
        match self {
            Self::Command(command) => log::name(command),
            action => log::name(action),
        }
    }

    /// Native access letters are independent of the caption and of the
    /// shortcuts printed at the right edge of a menu.
    fn access_key(&self, place: Option<&Place>) -> Option<char> {
        use crate::{
            listing::SortColumn,
            shell::{NewType, commands::Action},
        };
        use Command as C;
        use PlaceAction as P;
        use Submenu as S;
        Some(match self {
            Self::Offer(offer) => return offer.access,
            Self::Reveal(_) => 'I',
            Self::Submenu(S::Ai) => 'N',
            Self::Command(C::PinFolders(_)) => 'Q',
            Self::Command(C::System(Action::Extract)) => 'T',
            Self::Command(C::Cut) => 'T',
            Self::Command(C::Copy) => 'C',
            Self::Command(C::Paste) => 'P',
            Self::Command(C::Rename) => 'M',
            Self::Command(C::Share) => 'S',
            Self::Command(C::Recycle) => 'D',
            Self::Command(C::OpenSelection) | Self::Place(P::Open) | Self::Submenu(S::SortBy) => {
                'O'
            }
            Self::Command(C::OpenInTab) | Self::Place(P::OpenInTab) => 'B',
            Self::Command(C::NewWindowSelection) | Self::Place(P::OpenInWindow) => 'E',
            Self::Place(P::Forget) => 'V',
            Self::Command(C::SetPinned { .. }) if place.is_some() => return None,
            Self::Command(C::SetPinned { .. }) | Self::Place(P::Pin | P::Unpin)
                if !matches!(
                    place,
                    Some(Place::Row {
                        kind: Kind::Drive,
                        ..
                    })
                ) =>
            {
                'Q'
            }
            Self::Place(P::ToggleBranch | P::CopyPath) | Self::Command(C::CopyPath) => 'A',
            Self::Verb(_, PlaceVerb::PinStart | PlaceVerb::UnpinStart) => 'P',
            Self::Verb(_, PlaceVerb::Format) => 'A',
            Self::Verb(_, PlaceVerb::EmptyBin) => 'B',
            Self::Verb(_, PlaceVerb::AddNetworkLocation) => 'L',
            Self::Verb(_, PlaceVerb::MapDrive) => 'N',
            Self::Verb(_, PlaceVerb::DisconnectDrive) => 'C',
            Self::Submenu(S::OpenWith) => 'H',
            Self::Command(C::OpenWith) => 'C',
            Self::SearchStore(_) => 'S',
            Self::Command(C::System(Action::Phone)) => 'N',
            Self::Submenu(S::Share)
            | Self::Place(P::Properties)
            | Self::Command(C::Properties | C::FolderProperties) => 'R',
            Self::Command(C::FavoriteSelection) => 'F',
            Self::Command(C::Picture(action)) => match action {
                native_actions::PictureAction::Wallpaper => 'B',
                native_actions::PictureAction::RotateRight => 'T',
                native_actions::PictureAction::RotateLeft => 'L',
            },
            Self::Classic | Self::Submenu(S::New) => 'W',
            Self::Submenu(S::View) => 'V',
            Self::Submenu(S::GroupBy) => 'P',
            Self::Command(C::History(Action::Undo, _)) => 'U',
            Self::Command(C::NewItem(NewType::Folder)) => 'F',
            Self::Command(C::NewShortcut) => 'S',
            Self::Command(C::SetFolderView(view)) => match view {
                FolderView::ExtraLarge => 'X',
                FolderView::Large => 'R',
                FolderView::Medium => 'M',
                FolderView::Small => 'N',
                FolderView::List => 'L',
                FolderView::Details => 'D',
                FolderView::Tiles => 'S',
                FolderView::Content => 'T',
                FolderView::Zoomed(_) => return None,
            },
            Self::Command(
                C::SetSortColumn(column) | C::GroupBy(Some(listing::SortSpec { column, .. })),
            ) => match column {
                SortColumn::Name => 'N',
                SortColumn::Modified => 'M',
                _ => return None,
            },
            Self::Command(C::SetPageSort(0) | C::GroupPageBy(Some(0))) => 'N',
            Self::Command(C::GroupBy(None) | C::GroupPageBy(None)) => 'N',
            Self::Command(C::ChooseColumns) => 'M',
            Self::Command(C::SetSortDirection(descending) | C::SetGroupDirection(descending)) => {
                if *descending {
                    'D'
                } else {
                    'A'
                }
            }
            _ => return None,
        })
    }
}

/// What a row of the navigation pane's menu does to the place it belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PlaceAction {
    Toggle(TreeOption),
    Open,
    OpenInTab,
    OpenInWindow,
    /// Opens or closes the row's branch, as its own chevron does.
    ToggleBranch,
    Pin,
    Unpin,
    Forget,
    Properties,
    CopyPath,
    /// Closes the part of Home the menu is for, or opens it.
    Fold,
    FoldAll(bool),
}

/// The picture at the start of a row: one of the app's own glyphs, or the Shell's own icon for
/// an item type the registry names.
#[derive(Clone)]
enum Glyph {
    Icon(Icon),
    Shell(IconKey),
}

impl Popup {
    fn matches_view(&self, app: &RSExplorer, cx: &App) -> bool {
        // A place's menu belongs to the pane, which the file list moving under it does not change.
        if let Some(place) = &self.place {
            let current = match place {
                Place::Row {
                    site: LabelSite::Page,
                    ..
                } => {
                    self.directory == app.cwd
                        && matches!(app.page, Some(crate::page::Page::ThisPc(_)))
                }
                _ => true,
            };
            return current && app.editor.is_none();
        }
        app.cwd == self.directory
            && self
                .header
                .as_ref()
                .is_none_or(|header| header.matches(app, cx))
            && app.search_query() == self.search.as_deref()
            && self.files.as_ref().is_none_or(|set| set.current(app, cx))
            && app.editor.is_none()
    }
}

/// A row of the menu itself.
struct Item {
    label: SharedString,
    /// The key Explorer prints at the row's end, or empty when it prints none.
    shortcut: &'static str,
    action: RowAction,
    group: u8,
    icon: Option<Icon>,
    enabled: bool,
}

/// A row of a list beside the menu: a point shorter than the menu's own rows, in a list set
/// five points in, with a column for the mark of the option in force and the glyphs Explorer
/// gives the list it belongs to.
struct SubRow {
    label: SharedString,
    shortcut: &'static str,
    action: RowAction,
    group: u8,
    glyph: Option<Glyph>,
    checked: bool,
    enabled: bool,
}

/// Explorer's item menu is as wide as its five icon commands, and the menu on empty space as
/// wide as its longest row.
const ITEM_WIDTH: f32 = 328.;
const BACKGROUND_WIDTH: f32 = 268.;
/// The keys Explorer prints beside the eight layouts of its View list.
const VIEW_KEYS: [&str; 8] = [
    "Ctrl+Shift+1",
    "Ctrl+Shift+2",
    "Ctrl+Shift+3",
    "Ctrl+Shift+4",
    "Ctrl+Shift+5",
    "Ctrl+Shift+6",
    "Ctrl+Shift+7",
    "Ctrl+Shift+8",
];

impl Item {
    /// The command the row runs, or none when it opens a list instead.
    fn command(&self) -> Option<&Command> {
        if let RowAction::Command(command) = &self.action {
            Some(command)
        } else {
            None
        }
    }
}

pub(crate) fn bind_keys(cx: &mut App) {
    const LIST: Option<&str> =
        Some("RSExplorerList && !RSExplorerInput && !RSExplorerColumn && !RSExplorerContextMenu");
    cx.bind_keys([
        KeyBinding::new("shift-f10", MenuKey::Classic, LIST),
        KeyBinding::new("menu", MenuKey::Open, LIST),
        KeyBinding::new("shift-menu", MenuKey::Classic, LIST),
    ]);
}

pub(crate) fn listen(root: Stateful<Div>, cx: &Context<RSExplorer>) -> Stateful<Div> {
    root.on_action(cx.listener(|app, key: &MenuKey, window, cx| {
        if !app.list_focus.is_focused(window) {
            return;
        }
        let row = keyboard_row(app);
        let position = app.context_menu.keyboard_position(row);
        // The Apps key opens the modern menu. Shift requests the classic one, and being held
        // down also asks for the commands Windows otherwise keeps to itself.
        app.cancel_click_rename();
        let native = row.is_some() && only_classic(app);
        if matches!(key, MenuKey::Open) && !native {
            present(app, MenuTarget::Files(row), position, true, window, cx);
        } else {
            classic::show(app, row.is_some(), None, position, true, window, cx);
        }
    }))
}

/// A right press belongs to this row until it becomes a drag or a menu.
pub(crate) fn row(
    element: Stateful<Div>,
    view: WeakEntity<RSExplorer>,
    index: usize,
    rows_revision: u64,
) -> Stateful<Div> {
    element.on_mouse_down(MouseButton::Right, move |event, window, cx| {
        // Consume a stale row hit as well. It must never open the background menu.
        cx.stop_propagation();
        let _ = view.update(cx, |app, cx| {
            if app.rows_revision != rows_revision
                || index >= app.entries.len()
                || app.editor.is_some()
            {
                return;
            }
            if !app.selected.contains(&index) {
                app.dispatch(
                    Command::Select {
                        index,
                        ctrl: false,
                        shift: false,
                    },
                    window,
                    cx,
                );
            }
            app.context_menu.press(
                Subject::Item {
                    index,
                    revision: rows_revision,
                    path: app.entries[index].path.clone(),
                },
                event,
            );
        });
    })
}

pub(crate) fn release(
    app: &mut RSExplorer,
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    let Some(press) = app.context_menu.press.take() else {
        return;
    };
    if press.moved(at) || app.editor.is_some() {
        return;
    }
    let (row, place) = match press.target {
        Subject::Page(target) if target.current(app, cx) => {
            if let Some(page) = &app.page {
                page.pointer_menu(
                    at,
                    if press.extended {
                        Style::Extended
                    } else {
                        Style::Modern
                    },
                    window,
                    cx,
                );
            }
            return;
        }
        // The list can have been read again since the press, as after a rename it ended.
        Subject::Item { path, .. } => match listing::paths::find(&app.entries, &path)
            .filter(|index| app.selected.contains(index))
        {
            Some(index) => (Some(index), None),
            None => return,
        },
        Subject::Place(place) => (None, Some(place)),
        Subject::Background => (None, None),
        _ => return,
    };
    // A phone has the menu Windows gives it, in the pane as in This PC.
    let device = matches!(
        &place,
        Some(Place::Row {
            kind: Kind::Device,
            ..
        })
    );
    let native = device || row.is_some() && only_classic(app);
    let small = matches!(place, Some(Place::Pane | Place::Section { .. }));
    if (press.extended || native) && !small {
        classic::show(app, row.is_some(), place, at, press.extended, window, cx);
        return;
    }
    let target = place.map_or(MenuTarget::Files(row), MenuTarget::Place);
    present(app, target, at, false, window, cx);
}

/// What is in a compressed folder has only the menu its own kind of folder gives it. So have
/// these places on the desktop.
fn only_classic(app: &RSExplorer) -> bool {
    let places = [
        listing::HOME_PLACE,
        listing::GALLERY_PLACE,
        listing::LINUX_PLACE,
    ];
    app.source.archive().is_some()
        || app.selection_rights().is_some()
            && app
                .selected
                .iter()
                .filter_map(|&index| app.entries.get(index))
                .any(|entry| {
                    places
                        .iter()
                        .any(|place| entry.path == std::path::Path::new(place))
                })
}

pub(crate) fn background(pane: Stateful<Div>, cx: &Context<RSExplorer>) -> Stateful<Div> {
    pane.on_mouse_down(
        MouseButton::Right,
        cx.listener(|app, event: &gpui::MouseDownEvent, window, cx| {
            cx.stop_propagation();
            // Explorer drops the selection before it offers the folder's own menu.
            app.dispatch(Command::Deselect, window, cx);
            app.context_menu.press(Subject::Background, event);
        }),
    )
    // A modified click on empty space must leave the range anchor intact.
    .on_click(cx.listener(|app, event: &gpui::ClickEvent, window, cx| {
        window.focus(&app.list_focus, cx);
        let modifiers = event.modifiers();
        if !modifiers.control && !modifiers.shift {
            app.dispatch(Command::Deselect, window, cx);
        }
    }))
}

pub(crate) fn keyboard_row(app: &RSExplorer) -> Option<usize> {
    app.cursor
        .filter(|index| app.selected.contains(index))
        .or_else(|| app.selected.first().copied())
}

pub(crate) fn page_menu(
    app: &mut RSExplorer,
    index: Option<usize>,
    position: Point<Pixels>,
    keyboard: bool,
    style: Style,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    if style == Style::Modern {
        present(
            app,
            MenuTarget::Files(index),
            position,
            keyboard,
            window,
            cx,
        );
    } else {
        classic::show(
            app,
            index.is_some(),
            None,
            position,
            style == Style::Extended,
            window,
            cx,
        );
    }
}

/// Resolve the gesture to one surface before inspecting any selection.
enum MenuTarget {
    Files(Option<usize>),
    Place(Place),
    Filter(Box<header::Filter>),
}

fn present(
    app: &mut RSExplorer,
    target: MenuTarget,
    position: Point<Pixels>,
    keyboard: bool,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    if app.editor.is_some() {
        return;
    }
    let (row, place, header) = match target {
        MenuTarget::Files(row) => (row, None, None),
        MenuTarget::Place(place) => (None, Some(place), None),
        MenuTarget::Filter(filter) => (None, None, Some(filter)),
    };
    let file_menu = header.is_none();
    let files = row.and_then(|i| files::Files::capture(app, i, cx));
    if row.is_some() && files.is_none() {
        return;
    }
    let reusable = recent::eligible(app);
    app.context_menu
        .prepare_commands(files.as_ref().filter(|_| reusable));
    if app.context_menu.commands.associations.offers.is_none() {
        let offers = files.as_ref().and_then(|files| files.offers(app, cx));
        app.context_menu.commands.associations.offers = offers;
    }
    let id = app.context_menu.next_id;
    app.context_menu.next_id = id.wrapping_add(1);
    let focus = cx.focus_handle();
    let blur = cx.on_blur(&focus, window, move |app, window, cx| {
        dismiss(app, id, window, cx);
    });
    let activation = cx.observe_window_activation(window, move |app, window, cx| {
        if !window.is_window_active() {
            dismiss(app, id, window, cx);
        }
    });
    let bounds =
        cx.observe_window_bounds(window, move |app, window, cx| dismiss(app, id, window, cx));
    let previous_focus = window.focused(cx);
    window.focus(&focus, cx);
    let controller = flyout::Controller::default();
    controller.reset(keyboard);
    app.context_menu.popup = Some(Popup {
        history: if file_menu && row.is_none() && place.is_none() {
            app.history(cx).clone()
        } else {
            Default::default()
        },
        header,
        alive: Arc::new(()),
        apps_ready: false,
        pending_apps: (0, 0),
        handlers_ready: false,
        editable: None,
        previous_focus,
        id,
        focus,
        position,
        directory: app.cwd.clone(),
        search: app.search_query().map(str::to_owned),
        files,
        place,
        controller,
        desktop: flyout::Desktop::new(
            window,
            position,
            crate::shell::capture::client_work_area(),
            cx,
        ),
        settled: false,
        _blur: blur,
        _activation: activation,
        _bounds: bounds,
    });
    if file_menu && let Some(popup) = &app.context_menu.popup {
        let probe = MenuProbe::begin(&popup.alive);
        query_handlers(app, id, probe.clone(), cx);
        query_apps(app, id, probe, cx);
        query_share(app, id, cx);
    }
    cx.notify();
}

fn background_items(app: &RSExplorer, cx: &App) -> Vec<Item> {
    let searching = app.search_query().is_some();
    let mut items = Vec::new();
    let mut add = |group, label: &'static str, shortcut, action, icon| {
        items.push(Item {
            enabled: !matches!(action, RowAction::Unavailable),
            label: label.into(),
            shortcut,
            action,
            group,
            icon,
        })
    };

    // The View and Sort branches follow the active page as well as real folders.
    add(
        0,
        tr(Text::View),
        "",
        RowAction::Submenu(Submenu::View),
        Some(Icon::ViewSmall),
    );
    add(
        0,
        tr(Text::SortBy),
        "",
        RowAction::Submenu(Submenu::SortBy),
        Some(Icon::Sort),
    );
    add(
        0,
        tr(Text::GroupBy),
        "",
        RowAction::Submenu(Submenu::GroupBy),
        Some(Icon::MenuGroupBy),
    );
    if let Some(page) = &app.page {
        use crate::page::Page;
        if matches!(page, Page::RecycleBin(_)) {
            add(
                1,
                tr(Text::EmptyRecycleBin),
                "",
                RowAction::Command(Command::EmptyRecycleBin),
                Some(Icon::RecycleBin),
            );
        }
        if matches!(page, Page::ThisPc(_)) {
            let verb = PlaceVerb::AddNetworkLocation;
            add(
                1,
                verb.label(),
                "",
                app.context_menu.verb(&app.cwd, verb),
                Some(Icon::MenuNetworkLocation),
            );
        }
        if matches!(page, Page::ThisPc(_) | Page::RecycleBin(_)) {
            add(
                1,
                tr(Text::Properties),
                "Alt+Enter",
                RowAction::Command(Command::FolderProperties),
                Some(Icon::MenuProperties),
            );
        }
    }
    if app.archive_format().is_some_and(Format::can_extract_all) {
        add(
            1,
            tr(Text::ExtractAllMenu),
            "",
            RowAction::Command(Command::System(crate::shell::commands::Action::Extract)),
            Some(Icon::Extract),
        );
    }
    if !searching && app.clipboard_files && app.drop_destination().is_some() {
        add(
            1,
            tr(Text::Paste),
            "Ctrl+V",
            RowAction::Command(Command::Paste),
            Some(Icon::Paste),
        );
        if app.clipboard_links {
            add(
                1,
                tr(Text::PasteShortcut),
                "",
                RowAction::Command(Command::PasteShortcut),
                Some(Icon::PasteShortcut),
            );
        }
    }
    if !searching && app.destination().is_some() {
        add(
            1,
            tr(Text::New),
            "",
            RowAction::Submenu(Submenu::New),
            Some(Icon::MenuNew),
        );
    }
    if app.committed_directory().is_some() && !searching && app.can_folder_properties() {
        add(
            1,
            tr(Text::Properties),
            "Alt+Enter",
            RowAction::Command(Command::FolderProperties),
            Some(Icon::MenuProperties),
        );
    }
    add(
        2,
        tr(Text::ShowMoreOptions),
        "",
        RowAction::Classic,
        Some(Icon::MenuMore),
    );
    // Home and Gallery have one order. Explorer keeps the rows and turns them off.
    for item in &mut items {
        item.enabled &= match item.action {
            RowAction::Submenu(Submenu::SortBy) => app.current_sort(cx).is_some(),
            RowAction::Submenu(Submenu::GroupBy) => app.can_group(cx),
            RowAction::Command(Command::EmptyRecycleBin) => matches!(
                &app.page,
                Some(crate::page::Page::RecycleBin(bin)) if bin.read(cx).can_empty()
            ),
            _ => true,
        };
    }
    items.retain(|item| {
        item.command()
            .is_none_or(|cmd| app.supports_file_command(cmd))
    });
    items
}

/// A place has its own target, independently of the selected files.
fn place_items(app: &RSExplorer, place: &Place) -> Vec<Item> {
    let mut items = Vec::new();
    let mut add = |group, label: &'static str, shortcut, action, icon| {
        items.push(Item {
            enabled: !matches!(action, RowAction::Unavailable),
            label: label.into(),
            shortcut,
            action,
            group,
            icon,
        });
    };
    if let Place::Section { closed, .. } = place {
        let turn = if *closed {
            Text::Expand
        } else {
            Text::Collapse
        };
        for (label, action) in [
            (tr(turn), PlaceAction::Fold),
            (tr(Text::ExpandAll), PlaceAction::FoldAll(false)),
            (tr(Text::CollapseAll), PlaceAction::FoldAll(true)),
        ] {
            add(0, label, "", RowAction::Place(action), None);
        }
        return items;
    }
    let Place::Row {
        path,
        kind,
        pinned,
        lately,
        open,
        caret,
        site,
        ..
    } = place
    else {
        for (label, option) in [
            (tr(Text::ShowThisPc), TreeOption::ThisPc),
            (tr(Text::ShowNetwork), TreeOption::Network),
            (tr(Text::ShowLibraries), TreeOption::Libraries),
            (tr(Text::ShowAllFolders), TreeOption::All),
            (tr(Text::ExpandToCurrent), TreeOption::Expand),
        ] {
            add(
                0,
                label,
                "",
                RowAction::Place(PlaceAction::Toggle(option)),
                app.layout
                    .tree
                    .shows(option, &app.locations)
                    .then_some(Icon::Check),
            );
        }
        return items;
    };
    let folder = path.is_absolute() && !crate::places_tree::is_library(path);
    let drive = *kind == Kind::Drive;
    let is = |place: &str| path == std::path::Path::new(place);
    let network = is(listing::NETWORK_PLACE) || *kind == Kind::ThisPc;
    let (home, linux) = (is(listing::HOME_PLACE), is(listing::LINUX_PLACE));
    let bare = home || is(listing::GALLERY_PLACE);
    let pins = folder || network || linux || bare || is(listing::RECYCLE_PLACE);
    if *caret {
        let (label, icon) = if *open {
            (tr(Text::Collapse), Icon::MenuCollapse)
        } else {
            (tr(Text::Expand), Icon::MenuExpand)
        };
        add(
            0,
            label,
            "",
            RowAction::Place(PlaceAction::ToggleBranch),
            Some(icon),
        );
    }
    // The same drive in This PC is an item, and in the pane a place.
    let listed = matches!(site, LabelSite::Page);
    if listed {
        add(
            1,
            tr(Text::Open),
            "Enter",
            RowAction::Place(PlaceAction::Open),
            Some(Icon::MenuOpenFolder),
        );
    }
    {
        add(
            1,
            tr(Text::OpenInNewTab),
            "",
            RowAction::Place(PlaceAction::OpenInTab),
            Some(Icon::MenuOpenTab),
        );
        add(
            1,
            tr(Text::OpenInNewWindow),
            "",
            RowAction::Place(PlaceAction::OpenInWindow),
            Some(Icon::WindowNew),
        );
    }
    let mut verb = |verb: PlaceVerb, icon| {
        let action = app.context_menu.verb(path, verb);
        add(1, verb.label(), "", action, Some(icon));
    };
    if *kind == Kind::ThisPc {
        verb(PlaceVerb::AddNetworkLocation, Icon::MenuNetworkLocation);
    }
    if network {
        verb(PlaceVerb::MapDrive, Icon::MenuMapDrive);
        verb(PlaceVerb::DisconnectDrive, Icon::MenuDisconnectDrive);
    }
    if drive {
        verb(PlaceVerb::Format, Icon::MenuFormat);
    }
    if is(listing::RECYCLE_PLACE) {
        verb(PlaceVerb::EmptyBin, Icon::RecycleBin);
    }
    if home {
        // It is about the folder in view.
        add(
            1,
            tr(Text::PinCurrentFolder),
            "",
            if app.pinned(&app.cwd) {
                RowAction::Unavailable
            } else {
                RowAction::Command(Command::SetPinned {
                    path: app.cwd.clone(),
                    pinned: true,
                })
            },
            Some(Icon::MenuPin),
        );
    } else if *pinned || app.pinned(path) {
        add(
            1,
            tr(Text::UnpinFromQuickAccess),
            "",
            RowAction::Place(PlaceAction::Unpin),
            Some(Icon::MenuUnpin),
        );
    } else if pins {
        add(
            1,
            tr(Text::PinToQuickAccess),
            "",
            RowAction::Place(PlaceAction::Pin),
            Some(Icon::MenuPin),
        );
    }
    if *lately {
        add(
            1,
            tr(Text::RemoveFromQuickAccess),
            "",
            RowAction::Place(PlaceAction::Forget),
            Some(Icon::MenuRemove),
        );
    }
    if pins {
        let verb = app.context_menu.start_verb();
        add(
            1,
            verb.label(),
            "",
            app.context_menu.verb(path, verb),
            Some(Icon::MenuPinStart),
        );
    }
    if folder {
        if !drive {
            add(
                1,
                tr(Text::CompressToPlace),
                "",
                RowAction::Submenu(Submenu::Compress),
                Some(Icon::MenuCompress),
            );
            add(
                1,
                tr(Text::CopyAsPath),
                "Ctrl+Shift+C",
                RowAction::Place(PlaceAction::CopyPath),
                Some(Icon::MenuCopyPath),
            );
        }
        if !listed {
            add(
                1,
                tr(Text::New),
                "",
                RowAction::Submenu(Submenu::New),
                Some(Icon::MenuNew),
            );
        }
    }
    if !bare {
        add(
            1,
            tr(Text::Properties),
            "Alt+Enter",
            RowAction::Place(PlaceAction::Properties),
            Some(Icon::MenuProperties),
        );
    }
    add(
        3,
        tr(Text::ShowMoreOptions),
        "",
        RowAction::Classic,
        Some(Icon::MenuMore),
    );
    if folder || linux {
        add(
            4,
            tr(Text::Copy),
            "Ctrl+C",
            RowAction::Command(Command::Copy),
            Some(Icon::Copy),
        );
        if folder && !drive && app.clipboard_files {
            add(
                4,
                tr(Text::Paste),
                "Ctrl+V",
                RowAction::Command(Command::Paste),
                Some(Icon::Paste),
            );
        }
    }
    if app
        .context_menu
        .popup
        .as_ref()
        .is_some_and(|p| p.editable.is_some())
    {
        add(
            4,
            tr(Text::Rename),
            "F2",
            RowAction::Command(Command::Rename),
            Some(Icon::Rename),
        );
    }
    if network && app.context_menu.commands.verbs.is_some() && app.context_menu.offers("delete") {
        add(
            4,
            tr(Text::Delete),
            "Delete",
            RowAction::Command(Command::Recycle),
            Some(Icon::Delete),
        );
    }
    for item in &mut items {
        if matches!(item.action, RowAction::Place(PlaceAction::Properties)) {
            item.enabled &= app.context_menu.offers("properties");
        }
    }
    items
}

/// The rows the menu shows: the folder's or the item's own, or the pane's place.
fn items_for(app: &RSExplorer, popup: &Popup, cx: &App) -> Vec<Item> {
    let mut items = match (&popup.place, &popup.files) {
        (Some(place), _) => place_items(app, place),
        (_, Some(files)) => files.items(app, cx),
        _ => background_items(app, cx),
    };
    if let Some(verbs) = &app.context_menu.commands.verbs
        && let Some(slot) = items
            .iter()
            .position(|item| matches!(item.action, RowAction::Classic))
    {
        use native_actions::Availability::{Free, Keep};
        for (command, symbol) in [(Free, Icon::FreeSpace), (Keep, Icon::KeepOffline)] {
            if let Some(verb) = verbs
                .iter()
                .find(|verb| verb.name.eq_ignore_ascii_case(command.verb()))
            {
                items.insert(
                    slot,
                    Item {
                        label: command.label().into(),
                        icon: Some(symbol),
                        group: 2,
                        enabled: verb.enabled,
                        action: if verb.enabled {
                            RowAction::Availability(command)
                        } else {
                            RowAction::Unavailable
                        },
                        shortcut: "",
                    },
                );
            }
        }
    }
    items
}

/// Runs a row of the pane's menu. Explorer's own Shell verbs do the work where the Shell owns it,
/// so pinning, the properties sheet and the clipboard hold for the place itself.
fn place_action(
    app: &mut RSExplorer,
    action: PlaceAction,
    place: &Place,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    if let PlaceAction::Toggle(option) = action {
        app.layout.tree.toggle(option, &app.locations);
        cx.notify();
        return;
    }
    if let (Place::Section { files, closed }, Some(crate::page::Page::Home(home))) =
        (place, &app.page)
    {
        let (files, closed) = match action {
            PlaceAction::FoldAll(closed) => (None, closed),
            _ => (Some(*files), !closed),
        };
        home.update(cx, |home, cx| home.fold(files, closed, cx));
        return;
    }
    let Place::Row { root, path, .. } = place else {
        return;
    };
    match action {
        PlaceAction::Toggle(_) | PlaceAction::Fold | PlaceAction::FoldAll(_) => {}
        PlaceAction::Open => app.dispatch(Command::Navigate(path.clone()), window, cx),
        PlaceAction::OpenInTab => {
            window.focus(&app.focus_handle(cx), cx);
            window.dispatch_action(Box::new(OpenInTab(path.clone())), cx);
        }
        PlaceAction::OpenInWindow => {
            let _ = windows_ui::new_window(Some(path.clone()), cx);
        }
        PlaceAction::ToggleBranch => {
            app.places
                .update(cx, |tree, cx| tree.toggle(root, path, cx));
        }
        PlaceAction::Pin => {
            app.run_native(NativeRequest::PinToQuickAccess(path.clone()), window, cx);
        }
        PlaceAction::Unpin => {
            app.run_native(
                NativeRequest::UnpinFromQuickAccess(path.clone()),
                window,
                cx,
            );
        }
        PlaceAction::Forget => {
            app.run_native(
                NativeRequest::RemoveFromQuickAccess(path.clone()),
                window,
                cx,
            );
        }
        PlaceAction::Properties => app.run_at(Command::Properties, path.clone(), window, cx),
        PlaceAction::CopyPath => app.run_at(Command::CopyPath, path.clone(), window, cx),
    }
    // A pin, a properties sheet or a branch changes what the pane draws.
    cx.notify();
}

/// Explorer opens a row's menu for the place it stands for, without opening the place itself.
fn place_for_row(row: &Row) -> Place {
    Place::Row {
        root: row.root.clone(),
        path: row.path.clone(),
        label: row.label.clone(),
        kind: row.kind,
        site: LabelSite::Tree,
        pinned: row.pinned(),
        lately: row.section == listing::Section::QuickAccess { pinned: false },
        open: row.open,
        caret: row.caret,
    }
}

/// Something in the list of This PC, which has the menu of its row in the pane.
fn in_this_pc(path: PathBuf, label: SharedString, kind: Kind) -> Place {
    Place::Row {
        root: std::path::Path::new(crate::places_tree::THIS_PC_PLACE).into(),
        path,
        label,
        kind,
        site: LabelSite::Page,
        pinned: false,
        lately: false,
        open: false,
        caret: false,
    }
}

/// The menu of a phone in This PC.
pub(crate) fn device_menu(
    app: &mut RSExplorer,
    path: PathBuf,
    label: SharedString,
    at: Point<Pixels>,
    extended: bool,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    let place = in_this_pc(path, label, Kind::Device);
    classic::show(app, false, Some(place), at, extended, window, cx);
}

pub(crate) fn drive_menu(
    app: &mut RSExplorer,
    path: PathBuf,
    label: SharedString,
    position: Point<Pixels>,
    keyboard: bool,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    if app
        .page
        .as_ref()
        .and_then(|page| page.drive_label(cx))
        .as_deref()
        != Some(&path)
    {
        return;
    }
    let place = in_this_pc(path, label, Kind::Drive);
    present(
        app,
        MenuTarget::Place(place),
        position,
        keyboard,
        window,
        cx,
    );
}

pub(crate) fn place_keyboard(
    app: &mut RSExplorer,
    row: &Row,
    position: Point<Pixels>,
    classic: bool,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    let place = place_for_row(row);
    if classic || row.kind == Kind::Device {
        classic::show(app, false, Some(place), position, false, window, cx);
        return;
    }
    present(app, MenuTarget::Place(place), position, true, window, cx);
}

pub(crate) fn place_row(
    element: Stateful<Div>,
    view: WeakEntity<RSExplorer>,
    row: &Row,
) -> Stateful<Div> {
    let place = place_for_row(row);
    element.on_mouse_down(MouseButton::Right, move |event, window, cx| {
        cx.stop_propagation();
        let place = place.clone();
        window.prevent_default();
        let _ = view.update(cx, |app, _| {
            app.context_menu.press(Subject::Place(place), event);
        });
    })
}

/// The pane's own empty space, which Explorer gives a menu about the pane rather than a place.
/// The menu of a heading in Home, for a press on it.
pub(crate) fn section_press(
    app: &mut RSExplorer,
    files: bool,
    closed: bool,
    event: &gpui::MouseDownEvent,
) {
    let place = Place::Section { files, closed };
    app.context_menu.press(Subject::Place(place), event);
}

/// The same for the keyboard.
pub(crate) fn section_keyboard(
    app: &mut RSExplorer,
    files: bool,
    closed: bool,
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    let place = Place::Section { files, closed };
    present(app, MenuTarget::Place(place), at, true, window, cx);
}

pub(crate) fn place_pane_menu(app: &mut RSExplorer, event: &gpui::MouseDownEvent) {
    app.context_menu.press(Subject::Place(Place::Pane), event);
}

/// The rows of the list a row of the menu opens beside itself, built as it opens so that they
/// follow the folder as it changes.
fn submenu_rows(app: &RSExplorer, menu: Submenu, scale: f32, cx: &App) -> Vec<SubRow> {
    let mut rows = Vec::new();
    let mut add = |group, label: SharedString, shortcut, action, glyph, checked, enabled| {
        rows.push(SubRow {
            label,
            shortcut,
            action,
            group,
            glyph,
            checked,
            enabled,
        })
    };
    match menu {
        // Explorer's View list: the eight layouts, the one in force marked, and the key that
        // chooses each at the row's end.
        Submenu::Share => {
            // Windows names the programs, and ends with its own More options.
            for entry in &app.context_menu.commands.share {
                let Some(action) = &entry.action else {
                    continue;
                };

                add(
                    0,
                    entry.label.clone().into(),
                    "",
                    RowAction::Extension(action.clone()),
                    entry
                        .icon
                        .as_deref()
                        .map(|icon| Glyph::Shell(application_icon(icon, scale))),
                    false,
                    entry.enabled,
                );
            }
            add(
                0,
                tr(Text::MoreOptions).into(),
                "",
                RowAction::Command(Command::Share),
                None,
                false,
                true,
            );
        }
        Submenu::Ai => {
            for action in &app.context_menu.commands.ai {
                add(
                    0,
                    action.label.clone().into(),
                    "",
                    RowAction::Ai(action.clone()),
                    action
                        .icon
                        .as_deref()
                        .map(|icon| Glyph::Shell(application_icon(icon, scale))),
                    false,
                    true,
                );
            }
        }
        Submenu::Compress => {
            use crate::shell::commands::Action;
            for action in Action::ARCHIVES
                .into_iter()
                .filter(|action| action.exists())
            {
                add(
                    u8::from(action == Action::Wizard),
                    action.label().into(),
                    "",
                    RowAction::Command(Command::System(action)),
                    Some(Glyph::Icon(Icon::MenuCompress)),
                    false,
                    true,
                );
            }
        }
        Submenu::View => {
            let current = app.current_view(cx).preset();
            let layouts = FolderView::ALL;
            for (index, layout) in layouts.into_iter().enumerate() {
                if app.page.as_ref().is_some_and(|page| !page.offers(layout)) {
                    continue;
                }
                add(
                    0,
                    layout.label().into(),
                    VIEW_KEYS[index],
                    RowAction::Command(Command::SetFolderView(layout)),
                    Some(Glyph::Icon(layout.symbol())),
                    layout == current,
                    app.page
                        .as_ref()
                        .is_none_or(|page| page.can_dispatch(&Command::SetFolderView(layout), cx)),
                );
            }
        }
        // Explorer's Sort by list: the four columns, then the two directions, set apart.
        Submenu::SortBy => {
            let current = app.current_sort(cx);
            if let Some(page) = &app.page {
                for (label, command, checked) in page.sort_choices(true, cx) {
                    let enabled = page.can_dispatch(&command, cx);
                    add(
                        0,
                        label,
                        "",
                        RowAction::Command(command),
                        None,
                        checked,
                        enabled,
                    );
                }
            } else {
                for column in app.columns() {
                    add(
                        0,
                        app.field_label(column),
                        "",
                        RowAction::Command(Command::SetSortColumn(column)),
                        None,
                        app.sort.column == column && !app.unsorted,
                        true,
                    );
                }
            }
            for (label, descending) in [(tr(Text::Ascending), false), (tr(Text::Descending), true)]
            {
                add(
                    1,
                    label.into(),
                    "",
                    RowAction::Command(Command::SetSortDirection(descending)),
                    None,
                    current.is_some_and(|sort| sort.descending == descending),
                    current.is_some(),
                );
            }
        }
        Submenu::GroupBy => {
            let mut section = 0;
            for choice in app.context_groups(cx) {
                if choice.section {
                    section += 1;
                }
                add(
                    section,
                    choice.label,
                    "",
                    RowAction::Command(choice.command),
                    None,
                    choice.checked,
                    choice.enabled,
                );
            }
        }
        // Explorer's New list: a folder, a shortcut, then the item types the Shell registers,
        // each with the Shell's own icon for it.
        Submenu::New => {
            for kind in new_item_types(app) {
                let command = if kind.extension() == Some("lnk") {
                    Command::NewShortcut
                } else {
                    Command::NewItem(kind.clone())
                };
                add(
                    0,
                    kind.label().into(),
                    "",
                    RowAction::Command(command),
                    Some(Glyph::Shell(new_type_icon(&kind, scale))),
                    false,
                    true,
                );
            }
        }
        // Explorer's Open with list: the programs the Shell offers for the item's type, then the
        // chooser that stands in for the rest.
        Submenu::OpenWith => {
            let handlers = &app.context_menu.commands.associations;
            for program in &handlers.programs {
                add(
                    0,
                    program.name.clone().into(),
                    "",
                    RowAction::OpenWith(program.key.clone()),
                    program
                        .icon
                        .as_deref()
                        .map(|s| Glyph::Shell(application_icon(s, scale))),
                    false,
                    true,
                );
            }
            if let Some(url) = &handlers.store {
                add(
                    0,
                    tr(Text::SearchStore).into(),
                    "",
                    RowAction::SearchStore(url.clone()),
                    Some(Glyph::Shell(application_icon(
                        r"shell:AppsFolder\Microsoft.WindowsStore_8wekyb3d8bbwe!App",
                        scale,
                    ))),
                    false,
                    true,
                );
            }
            add(
                0,
                tr(Text::ChooseAnotherApp).into(),
                "",
                RowAction::Command(Command::OpenWith),
                None,
                false,
                true,
            );
        }
    }
    rows
}

fn dismiss(app: &mut RSExplorer, id: u64, window: &mut Window, cx: &mut Context<RSExplorer>) {
    let Some(popup) = app
        .context_menu
        .popup
        .as_ref()
        .filter(|popup| popup.id == id)
    else {
        return;
    };
    if popup.focus.is_focused(window) {
        let focus = popup
            .previous_focus
            .clone()
            .unwrap_or_else(|| app.focus_handle(cx));
        window.focus(&focus, cx);
    }
    app.context_menu.popup = None;
    app.context_menu.commands = ShellRows::default();
    cx.notify();
}

/// The icon commands Explorer's Windows 11 file menu puts in its top row, in its order, with
/// the key each tooltip shows.
fn quick_command(command: &Command) -> Option<(&'static str, Icon, &'static str)> {
    match command {
        Command::Cut => Some((tr(Text::Cut), Icon::Cut, "Ctrl+X")),
        Command::Copy => Some((tr(Text::Copy), Icon::Copy, "Ctrl+C")),
        Command::Paste => Some((tr(Text::Paste), Icon::Paste, "Ctrl+V")),
        Command::Rename => Some((tr(Text::Rename), Icon::Rename, "F2")),
        Command::Share => Some((tr(Text::Share), Icon::Share, "")),
        Command::Recycle => Some((tr(Text::Delete), Icon::Delete, "Delete")),
        _ => None,
    }
}

fn choose(
    app: &mut RSExplorer,
    id: u64,
    result: Result<RowAction, flyout::Dismiss>,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    let Some(popup) = app
        .context_menu
        .popup
        .as_ref()
        .filter(|popup| popup.id == id)
    else {
        if let Ok(action) = &result {
            log::line(format_args!("{}: its menu was closed", action.name()));
        }
        return;
    };
    let (current, focused) = (popup.matches_view(app, cx), popup.focus.is_focused(window));
    let matches = current && focused;
    if !matches && let Ok(action) = &result {
        log::line(format_args!(
            "{}: its menu no longer applied, view current {current}, focused {focused}",
            action.name()
        ));
    }
    let is_header = popup.header.is_some();
    let editable = popup.editable.clone();
    let place = popup.place.clone();
    let on_files = popup.files.is_some();
    // A shortcut is opened with a program by what it leads to.
    let subject = app
        .context_menu
        .commands
        .associations
        .offers
        .as_ref()
        .map(|offers| offers.subject.clone());
    let open_lone = app
        .context_menu
        .commands
        .associations
        .offers
        .as_ref()
        .is_some_and(|offers| offers.open_lone);
    let at = popup.position;
    if matches
        && matches!(
            result,
            Err(flyout::Dismiss::Keyboard | flyout::Dismiss::Outside)
        )
        && recent::eligible(app)
    {
        app.context_menu.remember_commands(cx);
    }
    dismiss(app, id, window, cx);
    if !matches {
        return;
    }
    let action = match result {
        Err(flyout::Dismiss::Tab(reverse)) => {
            if reverse {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            return;
        }
        Err(flyout::Dismiss::Classic) if !is_header => RowAction::Classic,
        Err(_) => return,
        Ok(action) => action,
    };
    match action {
        RowAction::Command(Command::OpenWith) if subject.is_some() && app.page.is_none() => {
            if let Some(path) = subject {
                app.run_native(NativeRequest::OpenWith(path), window, cx);
            }
        }
        RowAction::Command(Command::OpenSelection) if open_lone && place.is_none() => {
            let paths = app.paths_from_cursor().into_iter().take(1).collect();
            app.run_shell(crate::shell::Request::Open(paths), window, cx);
        }
        RowAction::Offer(offer) => {
            let mut paths = app.paths_from_cursor();
            if offer.lone {
                paths.truncate(1);
            }
            app.run_native(NativeRequest::Verb(paths, offer.verb.into()), window, cx);
        }
        RowAction::Ai(action) => {
            if let Some(entry) = app.selected_entry(cx) {
                app.run_native(
                    NativeRequest::AiAction(entry.path.clone(), action),
                    window,
                    cx,
                );
            }
        }
        RowAction::Reveal(path) => app.reveal(path, window, cx),
        RowAction::Command(command) => match place {
            None if matches!(command, Command::Paste) && on_files => {
                if let Some(entry) = app.selected_entry(cx).filter(|e| e.is_dir) {
                    app.run_at(command, entry.path.clone(), window, cx);
                }
            }
            Some(Place::Row { site, .. }) if matches!(command, Command::Rename) => {
                if let Some(label) = editable {
                    app.begin_label(label, site, window, cx);
                }
            }
            Some(Place::Row {
                kind: Kind::ThisPc, ..
            }) if matches!(command, Command::Recycle) => {
                app.run_native(NativeRequest::RemovePcIcon, window, cx);
            }
            // Other places know themselves what copying or deleting them means.
            Some(Place::Row { path, .. })
                if !path.is_absolute() && matches!(command, Command::Copy | Command::Recycle) =>
            {
                let verb = if matches!(command, Command::Copy) {
                    "copy"
                } else {
                    "delete"
                };
                app.run_native(NativeRequest::Verb(vec![path], verb.into()), window, cx);
            }
            Some(Place::Row { path, .. }) => app.run_at(command, path, window, cx),
            _ => app.dispatch(command, window, cx),
        },
        RowAction::Availability(choice) => {
            let paths = match place {
                Some(Place::Row { path, .. }) => vec![path],
                None if on_files => app.active_paths(cx),
                _ => return,
            };
            app.run_native(NativeRequest::Availability(paths, choice), window, cx);
        }

        RowAction::Extension(command) => {
            let command = if on_files {
                command.on(app.active_paths(cx))
            } else {
                command
            };
            app.run_native(NativeRequest::Extension(command), window, cx)
        }
        RowAction::Verb(path, verb) => app.run_native(NativeRequest::Place(path, verb), window, cx),
        RowAction::Place(action) => {
            if let Some(place) = place {
                place_action(app, action, &place, window, cx);
            }
        }
        RowAction::SearchStore(url) => native_actions::open_link(&url, cx),
        RowAction::OpenWith(name) => {
            if let Some(entry) = app.selected_entry(cx).filter(|entry| !entry.is_dir) {
                app.run_native(
                    NativeRequest::OpenWithProgram {
                        path: subject.unwrap_or_else(|| entry.path.clone()),
                        name,
                    },
                    window,
                    cx,
                );
            }
        }
        RowAction::Classic => {
            if on_files && let Some(page) = &app.page {
                page.pointer_menu(at, Style::Classic, window, cx);
                return;
            }
            classic::show(app, on_files, place, at, false, window, cx);
        }
        RowAction::Submenu(_) | RowAction::Unavailable => {}
    }
}

fn submenu(
    app: &RSExplorer,
    title: SharedString,
    which: Submenu,
    window: &Window,
    cx: &mut Context<RSExplorer>,
) -> flyout::Menu<RowAction> {
    let theme = Theme::for_window(window);
    let rows = submenu_rows(app, which, window.scale_factor(), cx);
    let marks = rows.iter().any(|row| row.checked);
    let mut keys = Vec::new();
    for row in &rows {
        if let Some(Glyph::Shell(key)) = &row.glyph {
            keys.push(key.clone());
        }
    }
    let mut images = ShellIcons::visible(&keys, window.window_handle(), cx).into_iter();
    let mut previous = None;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let access = row.action.access_key(None);
        let mut item = flyout::Item::action(row.label, row.action)
            .access_key(access)
            .shortcut(row.shortcut)
            .enabled(row.enabled);
        if which == Submenu::View && !row.shortcut.is_empty() {
            item = item.tip(row.shortcut);
        }
        if previous.is_some_and(|g| g != row.group) {
            item = item.section();
        }
        previous = Some(row.group);
        if marks {
            item = item.dot(row.checked);
        }
        match row.glyph {
            Some(Glyph::Icon(icon)) => {
                item = item.glyph(command_icon(icon, 16., row.enabled, theme))
            }
            Some(Glyph::Shell(_)) => item = item.glyph(shell_glyph(images.next())),
            None => {}
        }
        items.push(item);
    }
    flyout::Menu::new(title, 0., items).cascade()
}

pub(crate) fn render(
    app: &mut RSExplorer,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Option<Deferred> {
    let popup = app.context_menu.popup.as_ref()?;
    let id = popup.id;
    if !popup.matches_view(app, cx) || popup.settled && !popup.focus.is_focused(window) {
        dismiss(app, id, window, cx);
        return None;
    }
    app.context_menu.popup.as_mut()?.settled = true;
    let popup = app.context_menu.popup.as_ref()?;
    let theme = Theme::for_window(window);
    if let Some(header) = &popup.header {
        return Some(header.render(popup, window, cx));
    }
    if popup.desktop.detached() {
        return Some(dismiss_layer(popup, cx));
    }
    render_commands(app, id, theme, window, cx)
}

fn dismiss_layer(popup: &Popup, cx: &mut Context<RSExplorer>) -> Deferred {
    let id = popup.id;
    let receiver = cx.weak_entity();
    popup
        .desktop
        .proxy(&popup.focus, MENU_CONTEXT, cx, move |window, cx| {
            let _ = receiver.update(cx, |app, cx| {
                choose(app, id, Err(flyout::Dismiss::Outside), window, cx)
            });
        })
}

fn render_commands(
    app: &mut RSExplorer,
    id: u64,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> Option<Deferred> {
    let popup = app.context_menu.popup.as_ref().filter(|p| p.id == id)?;
    let items = items_for(app, popup, cx);
    let waiting_for_provider = !popup.handlers_ready
        && app.context_menu.commands.verbs.is_none()
        && popup
            .files
            .as_ref()
            .is_some_and(|set| set.count() == 1 && set.primary.sync.is_some());
    let (title, width) = match &popup.place {
        // As wide as its words need.
        Some(_) => ("", 0.),
        None if popup.files.as_ref().is_some_and(|set| {
            set.count() == 1 && !set.primary.is_dir && crate::preview::is_photo(&set.primary.path)
        }) =>
        {
            ("", 331.)
        }
        None if popup.files.as_ref().is_some_and(|set| set.primary.is_dir)
            && !app.clipboard_files =>
        {
            let availability = items
                .iter()
                .any(|row| matches!(row.icon, Some(Icon::KeepOffline | Icon::FreeSpace)));
            (
                "",
                if availability || waiting_for_provider {
                    328.5
                } else {
                    316.5
                },
            )
        }
        None if popup.files.is_some() => ("", ITEM_WIDTH),
        None => ("", BACKGROUND_WIDTH),
    };
    let mut entries = Vec::new();
    let mut previous = None;
    let mut undone = false;
    for row in items {
        // What only this place has comes before Undo.
        let own = matches!(
            row.action,
            RowAction::Verb(_, PlaceVerb::AddNetworkLocation)
                | RowAction::Command(
                    Command::EmptyRecycleBin
                        | Command::System(crate::shell::commands::Action::Extract)
                )
        );
        if popup.files.is_none()
            && popup.place.is_none()
            && row.group != 0
            && !own
            && !undone
            && app.search_query().is_none()
        {
            undone = true;
            use crate::shell::commands::Action;
            for (action, symbol, key) in [
                (Action::Undo, Icon::Undo, "Ctrl+Z"),
                (Action::Redo, Icon::Redo, "Ctrl+Y"),
            ] {
                if let Some(description) = popup.history.description(action) {
                    let label = action.concise(description);
                    let invoke =
                        RowAction::Command(Command::History(action, description.to_owned()));
                    let access = invoke.access_key(None);
                    let mut history = flyout::Item::action(label, invoke)
                        .access_key(access)
                        .shortcut(key)
                        .tip(description.to_owned())
                        .glyph(command_icon(symbol, 16., true, theme));
                    if previous != Some(1) {
                        history = history.section();
                    }
                    entries.push(history);
                    previous = Some(1);
                }
            }
        }
        let apps = &app.context_menu.commands.apps;
        if matches!(row.action, RowAction::Classic) && !apps.is_empty() {
            for (index, item) in app_items(apps, &popup.controller, 0, window, cx)
                .into_iter()
                .enumerate()
            {
                entries.push(if index == 0 { item.section() } else { item });
            }
            previous = None;
        }
        let access = row.action.access_key(popup.place.as_ref());
        // Share is also a row, in place of the list, when there are many files.
        let row_of_its_own = row.group == 0 && matches!(row.command(), Some(Command::Share));
        let quick = row
            .command()
            .filter(|_| !row_of_its_own)
            .and_then(quick_command);
        let open_selection = matches!(row.command(), Some(Command::OpenSelection));
        let mut item = match row.action {
            RowAction::Submenu(which) => popup.controller.branch(0, row.label.clone(), || {
                submenu(app, row.label.clone(), which, window, cx)
            }),
            action => flyout::Item::action(row.label.clone(), action),
        }
        .access_key(access)
        .shortcut(row.shortcut)
        .enabled(row.enabled);
        if quick.is_some() {
            item = item.quick();
        } else {
            if previous.is_some_and(|g| g != row.group) || row.label == tr(Text::ShowMoreOptions) {
                item = item.section();
            }
            previous = Some(row.group);
        }
        if let Some(icon) = quick.map(|(_, symbol, _)| symbol).or(row.icon) {
            let shell = if open_selection && matches!(icon, Icon::MenuOpenFolder) {
                ShellIcons::folder_application(
                    crate::shell_icons::IconSize::new(16., window.scale_factor()),
                    cx,
                )
            } else if open_selection {
                app.context_menu
                    .commands
                    .associations
                    .programs
                    .iter()
                    .find(|program| program.default)
                    .and_then(|p| p.icon.as_deref())
                    .map(|s| application_icon(s, window.scale_factor()))
                    .or_else(|| {
                        popup
                            .files
                            .as_ref()
                            .map(|set| IconKey::new(&set.primary, 16., window.scale_factor()))
                    })
            } else {
                None
            };
            if let Some(key) = shell {
                if let Some(IconState::Ready(image)) =
                    ShellIcons::visible(&[key], window.window_handle(), cx).pop()
                {
                    item = item.glyph(img(image).size(px(16.)).into_any_element());
                } else if matches!(icon, Icon::MenuOpenFolder) {
                    item = item.glyph(command_icon(icon, 16., row.enabled, theme));
                }
            } else {
                let side = if matches!(icon, Icon::Check) {
                    12.
                } else {
                    16.
                };
                item = item.glyph(command_icon(icon, side, row.enabled, theme));
            }
        }
        entries.push(item);
    }
    let (apps, sections) = popup.pending_apps;
    let menu = flyout::Menu::new(title, width, entries);
    let mut menu = if matches!(popup.place, Some(Place::Section { .. })) {
        // Three words in a list as wide as they are.
        menu.cascade()
    } else {
        menu.context().pending_rows(apps, sections)
    };
    // For a directory Explorer plans for one additional command slot.
    // Reserve it during placement only, even when clipboard verbs are absent.
    let folder = match &popup.place {
        Some(Place::Row { path, kind, .. }) => path.is_absolute() && *kind != Kind::Drive,
        _ => popup.files.as_ref().is_some_and(|set| set.primary.is_dir),
    };
    if folder {
        menu = menu.reserve_for_placement(1, 0);
    }
    if waiting_for_provider {
        menu = menu.pending_rows(2, 1);
    }
    let origin = Bounds::new(popup.position, gpui::size(px(0.), px(0.)));
    let receiver = cx.weak_entity();
    let chooser = popup.desktop.dispatch(move |choice, window, cx| {
        let _ = receiver.update(cx, |app, cx| choose(app, id, choice, window, cx));
    });
    let content = popup.controller.show(
        menu.on_desktop(&popup.desktop),
        origin,
        flyout::Placement::Context,
        popup.desktop.key_target(window, &popup.focus),
        MENU_CONTEXT,
        ElementId::NamedInteger("file-context".into(), id),
        false,
        Vec::new(),
        window,
        cx,
        chooser,
    );
    let receiver = cx.weak_entity();
    popup.desktop.place(
        window,
        cx,
        popup.controller.hovering(),
        move |window, cx| {
            receiver
                .update(cx, |app, cx| {
                    render_commands(app, id, Theme::for_window(window), window, cx)
                })
                .ok()
                .flatten()
        },
    );
    if window.window_handle() == popup.desktop.owner && popup.desktop.detached() {
        Some(dismiss_layer(popup, cx))
    } else {
        Some(content)
    }
}
