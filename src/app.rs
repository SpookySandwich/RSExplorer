use crate::locale::{Text, tr};
use crate::log;
use crate::shell::rights::Rights;
mod arrivals;
mod catalog;
mod columns;
mod early;
pub(crate) mod work;
use crate::prefs::FolderSizes;
use crate::prefs::folders::{self, Columns};
use work::on_worker;
mod group_menu;
mod history;
pub(crate) mod infotip;
mod live_listings;
mod movement;
mod read;
use history::{Journal, Navigation, SavedSearch};
pub(crate) use read::Opening;
pub(crate) mod open;
pub(crate) mod position;
mod rename;
mod results;
pub(crate) use results::Shown;
mod selection;
mod status;
use crate::listing::groups::{self, Group, Grouping};
use crate::listing::paths::{self, same_path};
use crate::listing::roots::Root;
use crate::shell::{archive::Format, commands::Action as ShellCommand};
pub(crate) use catalog::Catalog;
pub(crate) use history::Stop;
use open::Destination;
pub(crate) use rename::LabelSite;
use rename::NameEditor;
pub(crate) use selection::Selected;

use std::{
    collections::{BTreeSet, HashSet},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::{App, AppContext, Context, Entity, FocusHandle, SharedString, Subscription, Window};

use crate::{
    context_menu::ContextMenu,
    details_pane::DetailsPane,
    folder_views::{FolderView, flow::Handle as ViewHandle},
    input::{InputEvent, TextInput},
    listing::{self, Entry, Location, SortColumn, SortSpec},
    native_actions::{self, Request as NativeRequest},
    owner_hwnd,
    page::Page,
    preview::Preview,
    search,
    shell::{self, NewType, Request},
    watch::{Change, DirectoryWatch},
};

/// Begins to read a place before the window that shows it is made. Home takes its rows from
/// Windows and shares them between tabs. Of the others only folders on this PC take long enough.
///
/// `size` is that of the pane the new one is made after, if there is one.
pub(crate) fn prepare_place(place: &Path, show_hidden: bool, size: Option<PaneSize>, cx: &mut App) {
    if place == Path::new(listing::HOME_PLACE) {
        Catalog::begin(cx);
        crate::home::begin(cx);
    } else {
        Opening::ahead(place, show_hidden, size, cx);
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Command {
    Back,
    Forward,
    /// Jumps several entries at once; the count comes from the Back or Forward dropdown.
    JumpHistory {
        back: bool,
        steps: usize,
    },
    Up,
    Refresh,
    StopLoading,
    Navigate(PathBuf),
    NavigateTo(PathBuf),
    FocusAddress,
    SubmitAddress,
    FocusList,
    FocusSearch,
    SubmitSearch,
    ClearSearch,
    /// Explorer's Search options: the span, kind and size a search keeps to, how far into the
    /// tree it reaches, and whether names or the files' own text are matched.
    SearchDate(Option<search::DateSpan>),
    SearchKind(Option<search::Kind>),
    SearchSize(Option<search::SizeBand>),
    SearchSubfolders(bool),
    /// Whether a search also finds system files.
    SearchSystem(bool),
    /// Whether a search also looks inside zipped (compressed) folders.
    SearchArchives(bool),
    /// Windows' own list of the folders it indexes.
    IndexedLocations,
    SearchContents(bool),
    Sort(SortColumn),
    SetSortColumn(SortColumn),
    SetPageSort(usize),
    /// The column of a place that its groups go by, or none.
    GroupPageBy(Option<usize>),
    /// What Windows can do with a drive, or with a place itself.
    Place(PathBuf, native_actions::PlaceVerb),
    SetSortDirection(bool),
    GroupBy(Option<SortSpec>),
    SetGroupDirection(bool),
    ChooseColumns,
    ToggleGroup(usize),
    SelectGroup {
        index: usize,
        ctrl: bool,
        shift: bool,
    },
    ToggleHidden,
    ToggleExtensions,
    ToggleNavigation,
    ToggleCompact,
    ToggleCheckboxes,
    TogglePreview,
    ToggleDetails,
    SetFolderView(FolderView),
    Select {
        index: usize,
        ctrl: bool,
        shift: bool,
    },
    Move {
        direction: crate::folder_views::flow::Travel,
        ctrl: bool,
        shift: bool,
    },
    Space {
        ctrl: bool,
        shift: bool,
    },
    /// A letter typed into the file list: Explorer selects the next item whose name starts
    /// with what has been typed.
    TypeToSelect(char),
    CancelInteraction,
    /// Empty space was pressed: drop the selection without touching a pending load.
    Deselect,
    SelectAll,
    OpenSelection,
    /// Makes one item of a type the New menu offers, in place.
    NewItem(NewType),
    NewFolder,
    Rename,
    SubmitEditor,
    CancelEditor,
    Copy,
    Cut,
    Paste,
    PasteShortcut,
    /// Larger or smaller icons, one step of Ctrl and the wheel.
    Zoom(bool),
    Recycle,
    DeletePermanently,
    OpenInTab,
    OpenTabAt(usize),
    NewWindowSelection,
    /// Explorer's "Open in new window": the item in a window of its own, which is brought to
    /// the front as Explorer brings its own new windows.
    OpenContainingFolder,
    OpenWith,
    Share,
    Properties,
    FolderProperties,
    /// The page of the folder's own Properties that chooses its picture and icon.
    CustomizeFolder,
    CopyPath,
    /// Explorer's ⋯ menu: selects every item not selected and drops the rest.
    InvertSelection,
    SetPinned {
        path: PathBuf,
        pinned: bool,
    },
    /// Pins folders that were dropped between two pins.
    PinBetween {
        folders: Vec<PathBuf>,
        gap: shell::pins::Gap,
    },
    /// Pins every selected folder, or takes them all off Quick access.
    PinFolders(bool),
    RemoveFromHome(crate::home::Removal),
    FavoriteSelection,
    Picture(native_actions::PictureAction),
    System(ShellCommand),
    History(ShellCommand, String),
    /// Explorer's Folder Options dialog.
    FolderOptions,
    OpenSettings,
    /// The New menu's Shortcut row: the Shell's Create Shortcut wizard in this folder.
    NewShortcut,
    /// The Recycle Bin's command bar offers to restore the item in view, after asking.
    PageRestoreSelected,
    /// Its other restore, for a bin with nothing in view: every item goes back where it came
    /// from.
    PageRestoreAll,
    /// A row of the menu the page's own command opens.
    ChooseOnPage(usize),
    AddPhonePhotos,
    /// Explorer's Empty Recycle Bin, which the Shell asks about before it deletes anything.
    EmptyRecycleBin,
    Transfer {
        paths: Vec<PathBuf>,
        destination: PathBuf,
        mode: shell::TransferMode,
    },
}

use crate::typeahead::{TYPING_PAUSE, matches_name, type_prefix};

/// How long a pause in the search box waits before its words are searched for, as Explorer
/// waits: long enough that typing a word is one search rather than one per letter.
const SEARCH_TYPING_PAUSE: Duration = Duration::from_millis(400);
/// How long Explorer waits before it turns Refresh into Stop and shows a ring in the tab.
const SLOW: Duration = Duration::from_secs(1);

struct SearchSession {
    /// Whether the tab has the icon of a search.
    magnified: bool,
    /// Settled when the first search of the session starts.
    template: Option<Arc<results::Template>>,
    /// Whether the user has picked what to sort by, in this session.
    picked: bool,
    pending_position: Option<position::Position>,
    query: String,
    highlights: search::Highlights,
    source_page: Option<Page>,
    view: FolderView,
    /// What Explorer's Search options have narrowed the search to.
    filters: search::Filters,
    dirty: bool,
    folder_entries: Arc<Vec<Entry>>,
    folder_grouping: Grouping,
    folder_columns: Columns,
    folder_filters: groups::Filters,
    folder_unfiltered: Option<Arc<Vec<Entry>>>,
    folder_scroll: ViewHandle,
    folder_horizontal: gpui::ScrollHandle,
    folder_selection: Selected,
    folder_cursor: Option<usize>,
    folder_focus: crate::folder_views::flow::Focus,
    folder_reveal: Option<usize>,
    folder_anchor: Option<usize>,
    folder_sort: SortSpec,
    folder_show_hidden: bool,
}

/// A place that would not open, until the user has been told.
struct Unavailable {
    path: PathBuf,
    error: io::Error,
    /// The tab was opened for it and has nothing else to show.
    first: bool,
    /// How to go there once Windows has given the right to.
    navigation: Navigation,
}

fn closed_folder(error: &io::Error) -> bool {
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    error.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32)
}

fn unavailable_location(error: &io::Error) -> bool {
    use windows::Win32::Foundation::{
        ERROR_BAD_NET_NAME, ERROR_BAD_NETPATH, ERROR_DIRECTORY, ERROR_INVALID_DRIVE,
        ERROR_NOT_READY,
    };
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    ) || error.raw_os_error().is_some_and(|code| {
        [
            ERROR_BAD_NET_NAME,
            ERROR_BAD_NETPATH,
            ERROR_DIRECTORY,
            ERROR_INVALID_DRIVE,
            ERROR_NOT_READY,
        ]
        .iter()
        .any(|error| error.0 == code as u32)
    })
}

/// What Explorer opens in place of a folder that is not there when a window or a tab begins with
/// it. It says nothing about it. What cannot be found inside an archive is another matter.
fn instead_of_missing(path: &Path) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::FOLDERID_Documents;
    if listing::sources::archive_root(path).is_some() {
        return None;
    }
    listing::known_folder(&FOLDERID_Documents).filter(|documents| !same_path(documents, path))
}

struct Snapshot {
    view: Option<folders::View>,
    /// How to show results, from the first search of a session.
    shown: Option<Box<Shown>>,
    source: listing::Source,
    order: Option<SortSpec>,
    unfiltered: Option<Arc<Vec<Entry>>>,
    /// The order before it was divided into groups.
    flat: Option<Arc<Vec<Entry>>>,
    entries: Arc<Vec<Entry>>,
    groups: Arc<[Group]>,
    first_icons: crate::shell_icons::FirstIcons,
    status: Option<Box<status::Pending>>,
    provider: Option<listing::ProviderFolder>,
    inherited: Option<folders::Inherited>,
    fields: listing::Fields,
    /// The folder's path as the disk has it, if it was typed.
    named: Option<PathBuf>,
}

enum Loaded {
    Directory(Box<Snapshot>),
    Typed(open::AddressTarget, Option<isize>),
}

struct PendingListing {
    root: Option<Root>,
    generation: u64,
    path: PathBuf,
    /// When the read was asked for, so a folder that answers slowly can say so.
    started: std::time::Instant,
    navigation: Navigation,
    address_before: SharedString,
    reveal: Option<PathBuf>,
    covers_directory_change: bool,
    covers_search_change: bool,
    /// What the read is to take into account.
    changes: Vec<Change>,
    cancel: Arc<AtomicBool>,
    /// The read that began before the window did, until its files are shown.
    early: std::rc::Rc<std::cell::Cell<Option<Opening>>>,
    /// Ending a search also releases the stream and its queued results.
    _stream: Option<gpui::Task<()>>,
}

impl Drop for PendingListing {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct Operation {
    task: work::Task,
    affected: Vec<PathBuf>,
    edit_created: bool,
    /// What was selected when it began, if its results are only for that selection.
    chosen: Option<Vec<PathBuf>>,
    pins_change: bool,
    /// The new names it has given, for the list to keep their places.
    renamed: Arc<std::sync::Mutex<Vec<Change>>>,
}

/// A newly mounted pane can prepare the visible rows before its own
/// first layout. Later measurements belong to that pane alone.
#[derive(Clone, Copy)]
pub(crate) struct PaneSize {
    area: (f32, f32),
    scale: f32,
}

pub(crate) struct RSExplorer {
    pub(crate) cwd: PathBuf,
    pub(crate) source: listing::Source,
    /// The special place the pane draws instead of a folder's items, if any.
    pub(crate) page: Option<Page>,
    page_changes: Option<Subscription>,
    leaving_page: Option<FocusHandle>,
    pub(crate) entries: Arc<Vec<Entry>>,
    pub(crate) has_status: bool,
    status_reader: work::Job,
    status_parent: Option<listing::ProviderFolder>,
    pub(crate) locations: Arc<Vec<Location>>,
    catalog: Entity<Catalog>,
    _catalog_changes: Subscription,
    pub(crate) places: Entity<crate::places_tree::PlacesTree>,
    _tree_changes: Subscription,
    _folder_sizes: Subscription,
    pub(crate) sort: SortSpec,
    pub(crate) grouping: Grouping,
    pub(crate) show_hidden: bool,
    pub(crate) show_file_extensions: bool,
    pub(crate) context_menu: ContextMenu,
    pub(crate) preview: Entity<Preview>,
    pub(crate) details: Entity<DetailsPane>,
    pub(crate) layout: crate::prefs::Layout,

    pub(crate) folder_view: FolderView,
    icon_scale: f32,
    pub(crate) item_area: std::rc::Rc<std::cell::Cell<Option<(f32, f32)>>>,
    column_bag: Option<String>,
    /// The columns the menus offer in a folder of this type, and whether it shows them at first.
    pub(crate) listed: Arc<[(SortColumn, bool)]>,
    /// Nobody has sorted since the groups were taken away: by name, with no arrow over it.
    pub(crate) unsorted: bool,
    /// The next listing was asked for with F5, which goes back to the top.
    refreshed: bool,
    pub(crate) selected: Selected,
    pub(crate) cursor: Option<usize>,
    pub(crate) item_focus: crate::folder_views::flow::Focus,
    pub(crate) list_cues: bool,
    pub(crate) list_focus: FocusHandle,
    pub(crate) sections: crate::view::pane_focus::Sections,
    pub(crate) details_scroll: ViewHandle,
    pub(crate) horizontal: gpui::ScrollHandle,
    pub(crate) columns: Columns,
    /// The columns of the folder in view, if it names its own.
    fields: listing::Fields,
    cells: columns::Cells,
    pub(crate) column_filters: groups::Filters,
    unfiltered: Option<Arc<Vec<Entry>>>,
    /// The order of the list before it was divided into groups.
    flat: Option<Arc<Vec<Entry>>>,
    pub(crate) rows_revision: u64,
    pub(crate) reveal: Option<usize>,
    pub(crate) address: Entity<TextInput>,
    pub(crate) address_edit_focus: FocusHandle,
    pub(crate) search_input: Entity<TextInput>,
    /// Dropping the previous delay cancels it, including on navigation.
    query_delay: Option<gpui::Task<()>>,
    pub(crate) editor: Option<NameEditor>,
    /// Bumped by every click on a row, so a rename waiting out the double-click time knows
    /// whether a second click came and made the pair an open instead.
    pub(crate) rename_ticket: u64,
    pub(crate) loading: bool,
    /// Whether what is loading has been doing so for a while.
    slow: bool,
    /// What was typed in the address bar, until it is known what it is.
    typed: Option<(String, gpui::AnyWindowHandle)>,
    /// A file operation is running, so another cannot start.
    pub(crate) operations: work::Operations,
    pub(crate) error: Option<String>,
    /// Whether the clipboard holds files, which is when Explorer enables Paste.
    pub(crate) clipboard_files: bool,
    /// Shortcuts can be made to the files on the clipboard.
    pub(crate) clipboard_links: bool,
    /// The clipboard that was asked for that.
    clipboard_sequence: Option<u32>,
    /// The item types the Shell registers for a new item, read once at start.
    pub(crate) new_types: Option<Arc<Vec<NewType>>>,
    /// Completed Shell paths to select after refresh and whether to activate the name editor.
    pending_selection: Option<(Vec<PathBuf>, bool)>,
    /// What has been typed into the file list to pick an item by name, and when the last
    /// letter came; see `type_to_select`.
    typed_name: Option<(String, Instant)>,
    clipboard_checked: Option<Instant>,
    /// Items a Cut has taken: Explorer fades their icons and names until the clipboard
    /// changes or the folder is read again.
    pub(crate) cut_paths: BTreeSet<PathBuf>,

    input_subscriptions: Vec<Subscription>,
    address_base: PathBuf,
    committed: bool,
    committed_user_navigation: bool,
    search: Option<SearchSession>,
    journal: Journal,
    anchor: Option<usize>,
    generation: u64,
    listing: Option<PendingListing>,
    unavailable: Option<Unavailable>,
    unavailable_open: bool,
    /// The first folder of the tab, while Windows asks about it. There is nothing else to name.
    asked_for: Option<PathBuf>,
    /// Where the trail of the folder in view begins, if not at This PC.
    root: Option<Root>,
    /// How often the archive in view could not be read again.
    archive_retries: u32,
    displayed_sort: SortSpec,
    displayed_show_hidden: bool,
    directory_dirty: bool,
    /// What has happened in the folder since it was last read.
    changes: Vec<Change>,
    watch: Option<(u64, DirectoryWatch)>,
}

impl RSExplorer {
    /// Attach a shell selection to the initial request, so later navigation can cancel it.
    pub(crate) fn reveal_on_load(&mut self, path: PathBuf) {
        if let Some(load) = &mut self.listing {
            load.reveal = Some(path);
        }
    }

    pub(crate) fn pane_size(&self) -> Option<PaneSize> {
        Some(PaneSize {
            area: self.item_area.get()?,
            scale: self.icon_scale,
        })
    }

    /// Construct the view with the window's settings. Applying the hidden
    /// files flag afterwards would cancel and restart the first listing.
    pub(crate) fn new(
        initial: Option<PathBuf>,
        display: crate::prefs::DisplaySettings,
        size: Option<PaneSize>,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = initial.unwrap_or_else(|| listing::start_place().into());
        let home = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| PathBuf::from(r"C:\"));
        let home = listing::exact_path(&home).into_owned();
        let address = cx.new(|cx| {
            TextInput::new(home.to_string_lossy().into_owned(), cx)
                .with_accessible_label(tr(Text::AddressBar))
                .address()
        });
        let search_input =
            cx.new(|cx| TextInput::new("", cx).with_accessible_label(tr(Text::Search)));
        // The Details pane draws the same decoded picture the preview pane loads, so the two
        // share one loader.
        let preview = cx.new(Preview::new);
        let rsexplorer = cx.entity().downgrade();
        // The pane's buttons run the selected item's own commands, so it is handed the window
        // it stands in.
        let details = cx.new(|cx| DetailsPane::new(preview.clone(), rsexplorer, cx));
        // The pane opens with the places the last run read, so its first frame is the list the
        // user left rather than the short one the Shell's own answer fills in a second later.
        let show_hidden = display.show_hidden;
        let catalog = Catalog::shared(cx);
        let layout = display.layout;
        let places = cx.new(|_| crate::places_tree::PlacesTree::new(show_hidden, layout.tree));
        let mut app = Self {
            address_base: home.clone(),
            cwd: home,
            source: listing::Source::Disk,
            page: None,
            page_changes: None,
            leaving_page: None,
            entries: Arc::default(),
            has_status: false,
            status_reader: work::Job::default(),
            status_parent: None,
            locations: catalog.read(cx).locations(),
            _catalog_changes: Catalog::subscribe(&catalog, cx),
            catalog: catalog.clone(),
            sort: display.sort,
            grouping: Grouping::default(),
            show_hidden,
            show_file_extensions: display.show_file_extensions,
            context_menu: ContextMenu::default(),
            preview,
            details,
            layout,
            _tree_changes: cx.observe(&places, |_, _, cx| cx.notify()),
            _folder_sizes: cx.observe_global::<FolderSizes>(|app, cx| {
                if app.page.is_none()
                    && app.source == listing::Source::Disk
                    && app.cwd.is_absolute()
                {
                    if app.search.is_some() {
                        app.directory_dirty = true;
                    } else {
                        app.refreshed = true;
                        app.restart_listing(cx);
                    }
                }
                cx.notify();
            }),
            places,
            folder_view: display.folder_view,
            column_bag: None,
            listed: Arc::default(),
            unsorted: false,
            refreshed: false,
            icon_scale: size.map_or_else(crate::shell_icons::initial_scale, |s| s.scale),
            item_area: std::rc::Rc::new(std::cell::Cell::new(size.map(|s| s.area))),
            selected: Selected::default(),
            cursor: None,
            item_focus: Default::default(),
            list_cues: false,
            list_focus: crate::focus::tab_stop(cx),
            sections: crate::view::pane_focus::Sections::new(cx),
            details_scroll: ViewHandle::opened_folder(),
            horizontal: gpui::ScrollHandle::default(),
            columns: Columns::default(),
            fields: listing::Fields::default(),
            cells: columns::Cells::default(),
            column_filters: groups::Filters::default(),
            unfiltered: None,
            flat: None,
            rows_revision: 0,
            reveal: None,
            address,
            address_edit_focus: cx.focus_handle().tab_stop(false),
            search_input,
            query_delay: None,
            editor: None,
            rename_ticket: 0,
            loading: false,
            slow: false,
            typed: None,
            operations: Default::default(),
            error: None,
            clipboard_files: false,
            clipboard_links: false,
            clipboard_sequence: None,
            new_types: catalog.read(cx).types(),
            pending_selection: None,
            typed_name: None,
            clipboard_checked: None,
            cut_paths: BTreeSet::new(),
            input_subscriptions: Vec::new(),
            committed: false,
            committed_user_navigation: false,
            search: None,
            journal: Journal::default(),
            anchor: None,
            generation: 0,
            listing: None,
            unavailable: None,
            unavailable_open: false,
            asked_for: None,
            root: None,
            archive_retries: 0,
            displayed_sort: display.sort,
            displayed_show_hidden: show_hidden,
            directory_dirty: false,
            changes: Vec::new(),
            watch: None,
        };
        if initial == Path::new(crate::settings_page::LOCATION) {
            app.cwd = initial;
            app.committed = true;
        } else {
            app.load(initial, Navigation::Initial, cx);
        }
        app
    }

    /// Commands that came while an item was given its name, or was put on the clipboard.
    fn run_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.listing.is_some() {
            return;
        }
        for held in self.operations.settled() {
            // A name that is being typed has the keyboard now.
            if self.editor.is_none() && held.fits(&self.cwd, &self.active_paths(cx)) {
                self.dispatch(held.command, window, cx);
            }
        }
    }

    pub(crate) fn detach_from_window(&mut self) {
        self.input_subscriptions.clear();
        self.rename_ticket = self.rename_ticket.wrapping_add(1);
    }

    pub(crate) fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_unavailable_location(window, cx);
        self.icon_scale = window.scale_factor();
        if let Some(previous) = self.leaving_page.take()
            && (previous.contains_focused(window, cx) || window.focused(cx).is_none())
        {
            window.focus(&self.list_focus, cx);
        }
        // Explorer names a new item where it sits: the folder has been read again by now, so
        // the item is there to select and put into its rename.
        self.restore_results(window, cx);
        self.run_waiting(window, cx);
        if !self.input_subscriptions.is_empty() {
            return;
        }
        self.list_cues |= crate::windows_ui::initial_focus_cues(window);
        let side = self.sections.side.clone();
        self.input_subscriptions
            .extend(Preview::follow_focus(&self.preview, &side, window, cx));
        self.input_subscriptions
            .push(cx.observe_window_activation(window, |app, window, cx| {
                if window.is_window_active() {
                    app.catalog.update(cx, |catalog, cx| catalog.activate(cx));
                    app.clipboard_checked = None;
                    app.refresh_clipboard();
                    cx.notify();
                }
            }));
        self.input_subscriptions.push(cx.on_focus(
            &self.sections.address,
            window,
            |app, window, cx| {
                app.focus_address(window, cx);
            },
        ));
        self.input_subscriptions.push(cx.subscribe_in(
            &self.address,
            window,
            |app, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submit => app.dispatch(Command::SubmitAddress, window, cx),
                InputEvent::Cancel => {
                    // One Escape cancels both the edit and any suggestion
                    // list. The address trail is the next keyboard target.
                    let target = app
                        .sections
                        .trail
                        .target(window)
                        .unwrap_or_else(|| app.focus_handle(cx));
                    window.focus(&target, cx);
                    cx.notify();
                }
            },
        ));
        self.input_subscriptions.push(cx.subscribe_in(
            &self.search_input,
            window,
            |app, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submit => app.dispatch(Command::SubmitSearch, window, cx),
                InputEvent::Cancel => {
                    // Escape leaves Explorer's search host in the tab
                    // order without an active editor or a focused list.
                    app.discard_query(cx);
                    window.focus(&app.sections.search, cx);
                    cx.notify();
                }
            },
        ));
        self.input_subscriptions.push(cx.subscribe(
            &self.search_input,
            |app, _, _: &crate::input::Edited, cx| app.search_typing(cx),
        ));
        cx.on_next_frame(window, |app, window, cx| {
            if window.focused(cx).is_none() {
                let focus = app.focus_handle(cx);
                window.focus(&focus, cx);
            }
        });
    }

    /// The focus a tab puts on the pane: the page's own when a special place is in view, and
    /// the item list otherwise.
    pub(crate) fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.page.as_ref() {
            Some(page) => page.focus_handle(cx),
            None => self.list_focus.clone(),
        }
    }

    /// Where Up goes. From a search it is the folder that was searched.
    pub(crate) fn up_target(&self) -> Option<&Path> {
        if self.search.is_some() {
            Some(&self.cwd)
        } else {
            self.parent().filter(|_| self.committed)
        }
    }

    pub(crate) fn can_up(&self) -> bool {
        self.search.is_some() || self.committed && self.parent().is_some()
    }

    pub(crate) fn loading_path(&self) -> Option<&Path> {
        self.listing
            .as_ref()
            .filter(|load| !load.navigation.is_search())
            .map(|load| load.path.as_path())
            .or_else(|| self.asked_for.as_deref().filter(|_| !self.committed))
    }

    /// Whether what is in view has taken long enough to come that Explorer offers to stop it.
    pub(crate) fn busy(&self) -> bool {
        self.unavailable.is_some() || self.unavailable_open || self.slow && self.listing.is_some()
    }

    /// Explorer has a magnifier for a search, but the tab keeps the icon of the folder the
    /// search began in until the search changes or takes long.
    pub(crate) fn magnified(&self) -> bool {
        self.search.as_ref().is_some_and(|search| search.magnified)
    }

    /// Where the trail begins of the folder in view, or of the first one while it loads.
    pub(crate) fn root(&self) -> Option<&Root> {
        if self.committed {
            self.root.as_ref()
        } else {
            self.listing.as_ref()?.root.as_ref()
        }
    }

    /// The name of a folder in the trail in view. The place the trail begins at has its own.
    pub(crate) fn place_name(
        &self,
        path: &Path,
        volumes: &crate::volumes::Volumes,
    ) -> SharedString {
        self.root()
            .filter(|root| root.is(path))
            .map_or_else(|| volumes.place_name(path), |root| root.name.clone().into())
    }

    /// Where the trail begins of a folder opened from the one in view.
    pub(crate) fn root_of_opened(&self, path: &Path) -> Option<Root> {
        if self.cwd == Path::new(listing::HOME_PLACE) {
            let name = listing::names::of(path)
                .or_else(|| Some(path.file_name()?.to_string_lossy().into_owned()))?;
            return Root::pinned(path, &name, &self.locations);
        }
        Root::next(path, &self.cwd, self.root.as_ref(), false, &self.locations)
    }

    fn root_for(&self, path: &Path, navigation: Navigation) -> Option<Root> {
        match navigation {
            Navigation::Back(_) | Navigation::Forward(_) => self.journal.root(navigation, path),
            Navigation::Address(_) => {
                Root::next(path, &self.cwd, self.root.as_ref(), true, &self.locations)
            }
            Navigation::Visit | Navigation::Tree => self.root_of_opened(path),
            // A folder given to a new window is below its drive.
            Navigation::Initial => None,
            _ => self.root.clone(),
        }
    }

    /// Says where the trail of the folder being opened begins, for who knows better.
    pub(crate) fn begin_at(&mut self, root: Option<Root>) {
        if let Some(load) = &mut self.listing {
            load.root = root;
        }
    }

    /// A folder that a tab was left at begins where Windows has it on the desktop.
    pub(crate) fn begin_at_place(&mut self) {
        if let Some(load) = &mut self.listing {
            load.root = Root::of(&load.path, &self.locations);
        }
    }

    /// The folder the navigation pane goes by. Until the first one is in, the one before it has
    /// never been shown.
    pub(crate) fn tree_location(&self) -> &Path {
        self.listing
            .as_ref()
            .filter(|_| !self.committed)
            .map_or(&self.cwd, |load| &load.path)
    }

    pub(crate) fn is_settings(&self) -> bool {
        self.cwd == Path::new(crate::settings_page::LOCATION)
    }

    pub(crate) fn committed_directory(&self) -> Option<&Path> {
        self.committed.then_some(self.cwd.as_path())
    }

    pub(crate) fn address_editing(&self, window: &Window, cx: &App) -> bool {
        self.address.read(cx).focus_handle().is_focused(window)
            || self.address_edit_focus.contains_focused(window, cx)
    }

    pub(crate) fn focus_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor = None;
        let initial = (!self.address_editing(window, cx)).then(|| {
            self.address_base.clone_from(&self.cwd);
            self.address_label()
        });
        self.address.update(cx, |input, cx| {
            if let Some(initial) = initial {
                input.set_value(initial, cx);
            }
            input.select_all(cx);
            window.focus(&input.focus_handle(), cx);
        });
        cx.notify();
    }

    pub(crate) fn has_committed_user_navigation(&self) -> bool {
        self.committed_user_navigation
    }

    /// What Explorer's Search options have narrowed the showing search to.
    pub(crate) fn search_filters(&self) -> search::Filters {
        self.search
            .as_ref()
            .map_or_else(search::Filters::default, |search| search.filters)
    }

    /// Narrows the showing search by one of Explorer's Search options and searches again, the
    /// way Explorer re-runs its search as soon as an option changes.
    fn narrow_search(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut search::Filters)) {
        let Some(search) = self.search.as_mut() else {
            return;
        };
        let mut filters = search.filters;
        change(&mut filters);
        if filters == search.filters {
            return;
        }
        filters.remember(search.filters);
        search.filters = filters;
        search.dirty = true;
        let path = self.cwd.clone();
        self.load(path, Navigation::Search, cx);
    }

    pub(crate) fn search_query(&self) -> Option<&str> {
        self.search.as_ref().map(|search| search.query.as_str())
    }
    pub(crate) fn match_spans(&self, text: &str) -> Vec<std::ops::Range<usize>> {
        self.search
            .as_ref()
            .map(|s| s.highlights.spans(text))
            .unwrap_or_default()
    }

    /// A search temporarily replaces an indexed namespace with the results list.
    /// Keep its original page alive, including focus, selection and scroll handles.
    pub(crate) fn source_page(&self) -> Option<&Page> {
        self.page
            .as_ref()
            .or_else(|| self.search.as_ref()?.source_page.as_ref())
    }

    pub(crate) fn in_library(&self) -> bool {
        self.page.is_none() && matches!(self.source, listing::Source::Library(_))
    }

    pub(crate) fn can_search(&self) -> bool {
        !self.is_settings()
            && self.committed
            && self
                .loading_path()
                .is_none_or(|path| same_path(path, &self.cwd))
    }

    pub(crate) fn search_loading(&self) -> bool {
        self.listing
            .as_ref()
            .is_some_and(|load| load.navigation.is_search())
    }

    pub(crate) fn selected_entry(&self, cx: &App) -> Option<Entry> {
        match &self.page {
            Some(page) => page.selected_item(cx),
            None => self.selected_item().cloned(),
        }
    }

    pub(crate) fn selected_picture(&self, cx: &App) -> Option<Entry> {
        self.selected_entry(cx).filter(|file| {
            !file.is_dir
                && file.archive().is_none()
                && file.path.is_absolute()
                && !matches!(self.page, Some(Page::RecycleBin(_)))
                && crate::preview::is_photo(&file.path)
        })
    }

    /// The pictures a picture command acts on: the ones in the selection.
    pub(crate) fn selected_pictures(&self, cx: &App) -> Vec<PathBuf> {
        if self.page.is_some() || self.selected.len() == 1 {
            return self
                .selected_picture(cx)
                .map(|file| file.path.clone())
                .into_iter()
                .collect();
        }
        if self.selection_in_archive() {
            return Vec::new();
        }
        self.paths_from_cursor()
            .into_iter()
            .filter(|path| crate::preview::is_photo(path))
            .collect()
    }

    /// Whether everything selected is a picture, which is when Explorer's command bar has the
    /// commands for them.
    pub(crate) fn only_pictures(&self, cx: &App) -> bool {
        if self.page.is_some() || self.selected.len() == 1 {
            return self.selected_picture(cx).is_some();
        }
        self.selection_files()
            && self.selected.iter().all(|&index| {
                self.entries
                    .get(index)
                    .is_some_and(|entry| crate::preview::is_photo(&entry.path))
            })
    }

    pub(crate) fn selected_folders(&self) -> Vec<PathBuf> {
        self.selected
            .iter()
            .filter_map(|&index| self.entries.get(index))
            .filter(|entry| entry.is_dir)
            .map(|entry| entry.path.clone())
            .collect()
    }

    /// The selection with the item the keyboard is on first. A menu is opened on that one, and
    /// Windows takes the commands from the first item it is given.
    pub(crate) fn paths_from_cursor(&self) -> Vec<PathBuf> {
        let mut paths = self.selected_paths();
        if let Some(at) = self
            .cursor
            .and_then(|cursor| self.selected.iter().position(|&index| index == cursor))
        {
            let primary = paths.remove(at);
            paths.insert(0, primary);
        }
        paths
    }

    pub(crate) fn selected_item(&self) -> Option<&Entry> {
        if self.selected.len() == 1 {
            self.selected
                .first()
                .and_then(|&index| self.entries.get(index))
        } else {
            None
        }
    }

    pub(crate) fn set_layout(&mut self, layout: crate::prefs::Layout, cx: &mut Context<Self>) {
        if self.layout != layout {
            if self.layout.compact != layout.compact {
                self.reveal = self.cursor;
            }
            self.layout = layout;
            cx.notify();
        }
    }

    pub(crate) fn set_display_settings(
        &mut self,
        sort: SortSpec,
        show_hidden: bool,
        show_file_extensions: bool,
        cx: &mut Context<Self>,
    ) {
        let sort_changed = self.sort != sort;
        let hidden_changed = self.show_hidden != show_hidden;
        if !sort_changed && !hidden_changed && self.show_file_extensions == show_file_extensions {
            return;
        }
        self.sort = sort;
        self.show_hidden = show_hidden;
        self.show_file_extensions = show_file_extensions;
        if hidden_changed {
            self.restart_listing(cx);
        } else if sort_changed {
            self.sort_visible_rows(cx);
        }
        cx.notify();
    }

    pub(crate) fn list_view(&self) -> FolderView {
        self.search
            .as_ref()
            .map_or(self.folder_view, |search| search.view)
    }

    pub(crate) fn current_view(&self, cx: &App) -> FolderView {
        self.page
            .as_ref()
            .map_or_else(|| self.list_view(), |page| page.folder_view(cx))
    }

    pub(crate) fn current_sort(&self, cx: &App) -> Option<SortSpec> {
        self.page
            .as_ref()
            .map_or(Some(self.sort), |page| page.sort(cx))
    }

    pub(crate) fn set_folder_view(&mut self, mode: FolderView, cx: &mut Context<Self>) {
        if self.folder_view == mode {
            return;
        }
        let last = std::mem::replace(&mut self.folder_view, mode);
        if let Some(search) = self.search.as_mut() {
            search.folder_scroll = search.folder_scroll.for_view(last, mode);
            search.folder_horizontal = gpui::ScrollHandle::default();
            search.folder_reveal = None;
        } else {
            // Explorer starts at the top in another layout, whatever is chosen, and stays where it is
            // among icons of another size.
            self.reveal = None;
            self.details_scroll = self.details_scroll.for_view(last, mode);
            self.horizontal = gpui::ScrollHandle::default();
        }
        cx.notify();
    }

    /// Paste follows the clipboard, which can change without this window hearing about it,
    /// so read it again now and then rather than on every frame.
    pub(crate) fn refresh_clipboard(&mut self) {
        const INTERVAL: Duration = Duration::from_millis(400);
        if self
            .clipboard_checked
            .is_some_and(|checked| checked.elapsed() < INTERVAL)
        {
            return;
        }
        self.clipboard_files = shell::clipboard_has_files();
        if !self.clipboard_files {
            self.clipboard_links = false;
            self.clipboard_sequence = None;
        } else if self.clipboard_sequence != Some(shell::clipboard_sequence())
            && let Some(links) = shell::clipboard_takes_links()
        {
            self.clipboard_links = links;
            // Asking can make the owner put the data there, which counts as a change.
            self.clipboard_sequence = Some(shell::clipboard_sequence());
        }
        self.clipboard_checked = Some(Instant::now());
    }

    /// Whether the folder in view takes a new item: Explorer's New is offered anywhere a
    /// paste is, and a search has no folder of its own to make one in.
    /// All commands that add children, including a drop on the background
    /// or a tab, must agree about the receiving directory.
    pub(crate) fn destination(&self) -> Option<&Path> {
        if self.search.is_some() || !self.can_edit_names() {
            return None;
        }
        self.source.destination(&self.cwd)
    }

    /// Where something new is made. Explorer offers it among the Linux distributions too, and
    /// lets Windows say that nothing can be made there.
    pub(crate) fn new_destination(&self) -> Option<&Path> {
        if matches!(self.page, Some(Page::Linux(_))) {
            return Some(Path::new(r"\\wsl.localhost"));
        }
        self.destination()
    }

    /// Where Paste and a drop on empty space go. A zip takes files, though nothing new can be
    /// made in one.
    pub(crate) fn drop_destination(&self) -> Option<&Path> {
        self.destination().or_else(|| {
            (self.archive_format().is_some_and(Format::takes_files)
                && self.search.is_none()
                && self.page.is_none())
            .then_some(self.committed_directory())
            .flatten()
        })
    }

    /// Where a drop on the tabs and the bars goes. Home and Gallery take nothing there. What
    /// another place does with it is for Windows to say.
    pub(crate) fn frame_destination(&self) -> Option<&Path> {
        self.drop_destination().or_else(|| {
            self.search
                .is_none()
                .then_some(self.cwd.as_path())
                .filter(|place| {
                    crate::listing::shell_namespace(place).is_some()
                        && ![listing::HOME_PLACE, listing::GALLERY_PLACE]
                            .iter()
                            .any(|own| *place == Path::new(own))
                })
        })
    }

    pub(crate) fn can_folder_properties(&self) -> bool {
        self.search.is_none() && self.can_edit_names()
    }

    pub(crate) fn can_edit_names(&self) -> bool {
        self.page.is_none() && !self.selection_in_archive() && self.can_search()
    }

    /// Whether what is selected, or the folder that is open, is inside a compressed folder. A
    /// search of an ordinary folder can find both files and what is in the archives there.
    pub(crate) fn selection_in_archive(&self) -> bool {
        self.source.archive().is_some()
            || self.page.is_none() && self.selected.contains_member(&self.entries)
    }

    /// Whether the folder in view is the one that holds every library.
    pub(crate) fn in_libraries(&self) -> bool {
        self.page.is_none()
            && self.search.is_none()
            && matches!(self.source, listing::Source::Libraries)
    }

    /// What can be done with every place and library that is selected, if there are any.
    pub(crate) fn selection_rights(&self) -> Option<Rights> {
        if self.page.is_some()
            || !matches!(
                self.source,
                listing::Source::Desktop(_) | listing::Source::Libraries
            )
        {
            return None;
        }
        self.selected
            .iter()
            .filter_map(|&index| self.entries.get(index)?.rights())
            .reduce(Rights::and)
    }

    /// A compressed folder's parsing names are valid for Shell actions only.
    /// All three entry points (bar, menus and keyboard) use this predicate.
    pub(crate) fn supports_file_command(&self, command: &Command) -> bool {
        if matches!(command, Command::FavoriteSelection) && !shell::items::has_favorites() {
            return false;
        }
        if let Some(rights) = self.selection_rights() {
            // Don't resolve a virtual desktop link into a file operation on
            // the folder it points at. This also applies to mixed selections.
            return match command {
                Command::Cut => rights.moves(),
                Command::Copy => rights.copies(),
                Command::Rename => rights.renames(),
                Command::Recycle | Command::DeletePermanently => rights.deletes(),
                Command::Properties => rights.has_properties(),
                Command::CopyPath => rights.is_file(),
                Command::OpenWith
                | Command::Share
                | Command::Picture(_)
                | Command::PinFolders(_)
                | Command::FavoriteSelection => false,
                Command::System(action) => {
                    use ShellCommand::{SevenZip, Tar, Wizard, Zip};
                    action.history()
                        || rights.is_file() && matches!(action, Zip | SevenZip | Tar | Wizard)
                }
                _ => true,
            };
        }
        if !self.selection_in_archive() {
            return true;
        }
        // The folder being searched is an ordinary one unless it is itself in an archive.
        let browsing = self.source.archive().is_some();
        let format = self.archive_format();
        match command {
            Command::Cut | Command::Recycle | Command::DeletePermanently => {
                format.is_some_and(Format::can_remove)
            }
            Command::Share => {
                format.is_some_and(Format::can_share)
                    && !self.selected.contains_directory(&self.entries)
            }
            Command::FavoriteSelection | Command::FolderProperties => browsing,
            Command::Properties => format.is_none_or(Format::has_properties),
            Command::Rename
            | Command::OpenWith
            | Command::PinFolders(_)
            | Command::RemoveFromHome(_)
            | Command::Picture(_) => false,
            Command::Paste
            | Command::PasteShortcut
            | Command::NewItem(_)
            | Command::NewFolder
            | Command::NewShortcut => !browsing,
            Command::SetPinned { path, .. } => {
                !browsing
                    && !self
                        .selected
                        .iter()
                        .filter_map(|&index| self.entries.get(index))
                        .any(|entry| entry.archive().is_some() && entry.path == *path)
            }
            Command::System(action) => {
                action.history()
                    || *action == ShellCommand::Extract
                        && format.is_some_and(Format::can_extract_all)
            }
            _ => true,
        }
    }

    /// The kind of archive being browsed.
    pub(crate) fn archive_format(&self) -> Option<Format> {
        self.source.archive().map(Format::of)
    }

    /// Files that can be handed to another app. What is in a compressed folder can be too.
    pub(crate) fn can_share(&self) -> bool {
        self.selection_files()
            || self.archive_format().is_some()
                && !self.selected.is_empty()
                && self.supports_file_command(&Command::Share)
    }

    /// The columns of the folder in view, if it names its own. A search has columns of its own.
    pub(crate) fn own_fields(&self) -> Option<&[listing::OwnField]> {
        (self.search.is_none() && self.page.is_none() && !self.fields.is_empty())
            .then_some(&*self.fields)
    }

    /// Whether a column's words stand at its right edge.
    pub(crate) fn right_aligned(&self, field: SortColumn) -> bool {
        self.own_fields()
            .and_then(|fields| fields.iter().find(|own| own.field == field))
            .map_or_else(|| field.right_aligned(), |own| own.right)
    }

    /// What the folder in view calls a column.
    pub(crate) fn field_label(&self, field: SortColumn) -> SharedString {
        self.own_fields()
            .and_then(|fields| fields.iter().find(|own| own.field == field))
            .map_or_else(|| field.label().into(), |own| own.label.clone())
    }

    /// Runs a command on items that may be inside compressed folders.
    fn archive_action(
        &mut self,
        items: Vec<shell::archive::Item>,
        action: shell::archive::Action,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !items.is_empty() {
            self.run_shell(Request::Archive { items, action }, window, cx);
        }
    }

    fn selected_items(&self) -> Vec<shell::archive::Item> {
        self.selected
            .iter()
            .filter_map(|&index| self.entries.get(index))
            .map(|entry| shell::archive::Item {
                archive: entry.archive().map(Path::to_owned),
                path: entry.path.clone(),
            })
            .collect()
    }

    pub(crate) fn dispatch(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_settings() {
            return;
        }
        if self.operations.holds(&command) {
            log::line(format_args!("{}: waits for what runs", log::name(&command)));
            let chosen = self.active_paths(cx);
            self.operations
                .wait(work::Waiting::new(command, self.cwd.clone(), chosen));
            return;
        }
        if !self.supports_file_command(&command) {
            log::line(format_args!("{}: not for these items", log::name(&command)));
            return;
        }
        // With nothing selected they are those of the place.
        let command = match command {
            Command::Properties
                if self
                    .page
                    .as_ref()
                    .is_some_and(|page| page.has_properties() && page.selection(cx).is_empty()) =>
            {
                Command::FolderProperties
            }
            command => command,
        };
        if let Some(page) = &self.page
            && matches!(
                &command,
                Command::SelectAll
                    | Command::CancelInteraction
                    | Command::Deselect
                    | Command::Space { .. }
                    | Command::InvertSelection
                    | Command::OpenSelection
                    | Command::Copy
                    | Command::Cut
                    | Command::CopyPath
                    | Command::Properties
                    | Command::OpenWith
                    | Command::Share
                    | Command::OpenInTab
                    | Command::Recycle
                    | Command::NewWindowSelection
                    | Command::FavoriteSelection
                    | Command::DeletePermanently
                    | Command::Sort(_)
                    | Command::SetSortColumn(_)
                    | Command::SetSortDirection(_)
                    | Command::SetPageSort(_)
                    | Command::GroupPageBy(_)
                    | Command::SetGroupDirection(_)
                    | Command::SetFolderView(_)
            )
        {
            if page.dispatch(&command, window, cx) {
                cx.notify();
            }
            return;
        }
        match command {
            Command::Back => self.jump(true, 1, window, cx),
            Command::Forward => self.jump(false, 1, window, cx),
            Command::JumpHistory { back, steps } => self.jump(back, steps, window, cx),
            Command::Up => {
                if self.search.is_some() {
                    self.leave_results(window, cx);
                } else if self.committed
                    && let Some(path) = self.parent().map(Path::to_path_buf)
                {
                    self.navigate(path, Navigation::Visit, window, cx);
                }
            }
            Command::Navigate(path) | Command::NavigateTo(path) => {
                self.navigate(path, Navigation::Visit, window, cx);
            }
            Command::Refresh => {
                self.places
                    .update(cx, |tree, cx| tree.refresh(&self.cwd, cx));
                self.catalog
                    .update(cx, |state, cx| state.refresh(false, cx));
                self.error = None;
                match &self.page {
                    Some(page) => page.reload(cx),
                    None => {
                        self.refreshed = true;
                        self.details_scroll.refresh_folder();
                        self.restart_listing(cx);
                    }
                }
            }
            Command::StopLoading => {
                if self
                    .listing
                    .as_ref()
                    .is_some_and(|load| load.navigation.is_search())
                {
                    // What the search has found so far stays.
                    self.listing = None;
                    self.loading = false;
                } else if self
                    .listing
                    .as_ref()
                    .is_some_and(|load| load.navigation.user())
                {
                    self.cancel_listing();
                    self.reset_address(cx);
                    self.refresh_or_apply_settings(cx);
                }
            }
            Command::PageRestoreSelected => {
                if let Some(Page::RecycleBin(page)) = &self.page {
                    page.update(cx, |page, cx| page.restore_selected(window, cx));
                }
            }
            Command::ChooseOnPage(row) => {
                if let Some(page) = &self.page {
                    page.choose(row, window, cx);
                }
            }
            Command::AddPhonePhotos => {
                crate::native_actions::open_link("ms-settings:mobile-devices", cx)
            }
            Command::PageRestoreAll => {
                if let Some(Page::RecycleBin(page)) = &self.page {
                    page.update(cx, |page, cx| page.restore_all(window, cx));
                }
            }
            Command::EmptyRecycleBin => {
                if let Some(Page::RecycleBin(page)) = &self.page {
                    page.update(cx, |page, cx| page.empty(window, cx));
                }
            }
            Command::FocusAddress => self.focus_address(window, cx),
            Command::SubmitAddress => {
                if !self.address_editing(window, cx) {
                    return;
                }
                let value = self.address.read(cx).value();
                self.open_address(&value, window, cx);
            }
            Command::FocusList => window.focus(&self.focus_handle(cx), cx),
            Command::FocusSearch => {
                self.editor = None;
                self.search_input.update(cx, |input, cx| {
                    input.select_all(cx);
                    window.focus(&input.focus_handle(), cx);
                });
            }
            Command::SubmitSearch => self.submit_search(window, cx),
            Command::ClearSearch => self.clear_search(window, cx),
            Command::SearchDate(date) => self.narrow_search(cx, |filters| filters.date = date),
            Command::SearchKind(kind) => self.narrow_search(cx, |filters| filters.kind = kind),
            Command::SearchSize(size) => self.narrow_search(cx, |filters| filters.size = size),
            Command::SearchSubfolders(all) => {
                self.narrow_search(cx, |filters| filters.subfolders = all)
            }
            Command::SearchSystem(system) => {
                self.narrow_search(cx, |filters| filters.system = system)
            }
            Command::SearchArchives(archives) => {
                self.narrow_search(cx, |filters| filters.archives = archives)
            }
            Command::SearchContents(contents) => {
                self.narrow_search(cx, |filters| filters.contents = contents)
            }
            Command::IndexedLocations => {
                self.error = crate::launch::open_indexing_options()
                    .err()
                    .map(|e| e.to_string());
            }
            // A column picked afresh starts in its own direction, as Explorer's header and
            // Sort rows do; choosing the one it is sorted by turns it round.
            Command::Sort(column) | Command::SetSortColumn(column) => self.set_sort(
                SortSpec {
                    column,
                    descending: if self.sort.column == column && !self.unsorted {
                        !self.sort.descending
                    } else {
                        column.starts_descending()
                    },
                },
                cx,
            ),
            Command::SetPageSort(_) | Command::GroupPageBy(_) => return,
            Command::Place(path, verb) => {
                self.run_native(NativeRequest::Place(path, verb), window, cx)
            }

            Command::SetSortDirection(descending) => self.set_sort(
                SortSpec {
                    descending,
                    ..self.sort
                },
                cx,
            ),
            // What the items are put into groups by is what they are sorted by from then on.
            Command::GroupBy(by) => self.set_grouping(by, by.unwrap_or_default(), window, cx),
            Command::SetGroupDirection(descending) => {
                if let Some(by) = self.grouping.by {
                    let turned = SortSpec { descending, ..by };
                    let sort = if self.sort.column == by.column {
                        turned
                    } else {
                        self.sort
                    };
                    self.set_grouping(Some(turned), sort, window, cx);
                }
            }
            Command::ChooseColumns => match &self.page {
                Some(page) => page.choose_columns(window, cx),
                None => self.choose_columns(window, cx),
            },
            Command::ToggleGroup(index) => {
                self.toggle_group(index);
                window.focus(&self.list_focus, cx);
            }
            Command::SelectGroup { index, ctrl, shift } => {
                self.focus_group(index, ctrl, shift, false);
                window.focus(&self.list_focus, cx);
            }
            Command::ToggleHidden => {
                self.error = None;
                self.set_display_settings(
                    self.sort,
                    !self.show_hidden,
                    self.show_file_extensions,
                    cx,
                );
            }
            Command::ToggleExtensions => {
                self.show_file_extensions = !self.show_file_extensions;
            }
            // Explorer keeps one side pane open at a time: asking for one puts the other
            // away, with no slide or fade between them.
            Command::ToggleNavigation => {
                self.layout.panes.hidden = !self.layout.panes.hidden;
                window.focus(&self.focus_handle(cx), cx);
            }
            Command::ToggleCompact => {
                self.layout.compact = !self.layout.compact;
                self.reveal = self.cursor;
            }
            Command::ToggleCheckboxes => self.layout.checkboxes = !self.layout.checkboxes,
            Command::TogglePreview => self.layout.toggle(crate::prefs::Side::Preview),
            Command::ToggleDetails => self.layout.toggle(crate::prefs::Side::Details),
            Command::SetFolderView(mode) => {
                self.item_focus.column = 0;
                if let Some(search) = &mut self.search {
                    if search.view != mode {
                        let last = std::mem::replace(&mut search.view, mode);
                        self.reveal = None;
                        self.details_scroll = self.details_scroll.for_view(last, mode);
                        self.horizontal = gpui::ScrollHandle::default();
                        self.remember_view(cx);
                    }
                } else {
                    self.set_folder_view(mode, cx);
                    self.remember_view(cx);
                }
                if self.editor.is_none() {
                    window.focus(&self.list_focus, cx);
                }
            }
            Command::Select { index, ctrl, shift } => {
                if index < self.entries.len() {
                    window.focus(&self.list_focus, cx);
                    self.select(index, ctrl, shift, false);
                }
            }
            Command::Move {
                direction,
                ctrl,
                shift,
            } => self.move_cursor(direction, ctrl, shift, window.scale_factor()),
            Command::Space { ctrl, shift } => {
                if let Some(i) = self.item_focus.heading {
                    if ctrl || shift {
                        self.focus_group(i, ctrl, shift, false);
                    }
                } else if let Some(index) = self.keyboard_cursor() {
                    crate::selection::Change::space(ctrl, shift).apply(
                        index,
                        &mut self.selected,
                        &mut self.cursor,
                        &mut self.anchor,
                        |i| !self.grouping.is_hidden(i),
                    );
                    self.reveal = Some(index);
                }
            }
            Command::TypeToSelect(letter) => self.type_to_select(letter),
            Command::CancelInteraction => {
                if crate::dragdrop::cancel_active(window, cx) {
                    return;
                }
                if self.search.is_some()
                    && self
                        .listing
                        .as_ref()
                        .is_none_or(|load| load.navigation.is_search())
                {
                    self.clear_search(window, cx);
                } else if self.listing.is_some() && !self.is_loading_visibility_setting() {
                    self.cancel_listing();
                    self.refresh_or_apply_settings(cx);
                }
                // Escape cancels an operation. In a settled listing it
                // leaves the selection and Shift anchor intact.
            }
            Command::Deselect => {
                self.item_focus.selected = false;
                self.item_focus.column = 0;
                // Clicking empty space clears the fill but preserves both
                // keyboard focus and the original start of a Shift range.
                self.selected.clear();
            }
            Command::SelectAll => {
                self.item_focus = Default::default();
                self.selected = (0..self.entries.len())
                    .filter(|i| !self.grouping.is_hidden(*i))
                    .collect();
                self.cursor = self.cursor.or_else(|| self.selected.first().copied());
                self.anchor = self.cursor;
            }
            Command::OpenSelection if self.item_focus.heading.is_some() => {
                self.toggle_group(self.item_focus.heading.unwrap())
            }
            Command::OpenSelection => self.open_selection(None, Destination::Current, window, cx),
            Command::NewItem(kind) => self.create_new(kind, window, cx),
            Command::NewFolder => self.create_new(NewType::Folder, window, cx),
            Command::Rename => self.begin_rename(window, cx),
            Command::SubmitEditor => self.submit_editor(window, cx),
            Command::CancelEditor => self.close_editor(window, cx),
            Command::Cut | Command::Copy | Command::Recycle | Command::DeletePermanently
                if self.selection_rights().is_some() =>
            {
                if self.supports_file_command(&command) {
                    let verb = match command {
                        Command::Cut => "cut",
                        Command::Copy => "copy",
                        _ => "delete",
                    };
                    self.cut_paths.clear();
                    self.run_native(
                        NativeRequest::Verb(self.selected_paths(), verb.into()),
                        window,
                        cx,
                    );
                }
            }
            Command::Copy => {
                self.cut_paths.clear();
                if self.selection_in_archive() {
                    self.archive_action(
                        self.selected_items(),
                        shell::archive::Action::Copy,
                        window,
                        cx,
                    );
                } else {
                    self.run_shell(Request::CopyToClipboard(self.selected_paths()), window, cx)
                }
            }
            Command::Cut => {
                self.cut_paths = self.selected_paths().into_iter().collect();
                if self.selection_in_archive() {
                    let items = self.selected_items();
                    self.archive_action(items, shell::archive::Action::Cut, window, cx);
                } else {
                    self.run_shell(Request::CutToClipboard(self.selected_paths()), window, cx)
                }
            }
            Command::Paste => {
                if let Some(destination) = self.drop_destination().map(Path::to_owned) {
                    self.cut_paths.clear();
                    self.run_shell(Request::PasteInto(destination), window, cx);
                }
            }
            Command::PasteShortcut => {
                if let Some(destination) = self.destination().map(Path::to_owned) {
                    self.run_shell(Request::PasteLinks(destination), window, cx);
                }
            }
            Command::Zoom(larger) => {
                let mode = self.current_view(cx).zoom(larger, window.scale_factor());
                self.dispatch(Command::SetFolderView(mode), window, cx);
            }
            Command::Recycle | Command::DeletePermanently if self.selection_in_archive() => {
                let items = self.selected_items();
                self.archive_action(items, shell::archive::Action::Delete, window, cx);
            }
            Command::Recycle => self.run_shell(
                Request::Delete(self.selected_paths(), shell::Disposal::Recycle),
                window,
                cx,
            ),
            Command::DeletePermanently => {
                if self.page.is_none() && self.can_edit_names() && self.editor.is_none() {
                    self.run_shell(
                        Request::Delete(self.selected_paths(), shell::Disposal::Permanent),
                        window,
                        cx,
                    );
                }
            }
            Command::OpenTabAt(index) => {
                self.open_selection(Some(index), Destination::Tab, window, cx)
            }
            Command::NewWindowSelection => {
                self.open_selection(None, Destination::Window, window, cx)
            }
            Command::OpenInTab => self.open_selection(None, Destination::Tab, window, cx),
            Command::OpenContainingFolder => self.open_containing_folder(window, cx),
            Command::OpenWith => {
                if let Some(entry) = self.selected_item().filter(|entry| !entry.is_dir) {
                    self.run_native(NativeRequest::OpenWith(entry.path.clone()), window, cx);
                }
            }
            Command::Share if self.selection_in_archive() => {
                let items = self.selected_items();
                self.archive_action(items, shell::archive::Action::Share, window, cx);
            }
            Command::Share => {
                if self.selection_files() {
                    self.run_native(NativeRequest::Share(self.selected_paths()), window, cx);
                }
            }
            Command::Properties => {
                if self.selection_in_archive() {
                    self.archive_action(
                        self.selected_items(),
                        shell::archive::Action::Properties,
                        window,
                        cx,
                    );
                } else if let Some(entry) = self.selected_item() {
                    self.run_native(NativeRequest::Properties(entry.path.clone()), window, cx);
                } else if !self.selected.is_empty() {
                    // Explorer shows one sheet for a whole selection.
                    let paths = self.selected_paths();
                    self.run_native(NativeRequest::PropertiesMany(paths), window, cx);
                }
            }
            Command::FolderProperties => {
                let place = self.page.as_ref().is_some_and(Page::has_properties);
                if self.can_folder_properties() || place || self.source.archive().is_some() {
                    self.run_native(NativeRequest::Properties(self.cwd.clone()), window, cx);
                }
            }
            Command::CustomizeFolder => {
                if self.can_folder_properties() {
                    self.run_native(NativeRequest::Customize(self.cwd.clone()), window, cx);
                }
            }
            Command::CopyPath => {
                let paths = self.selected_paths();
                if !paths.is_empty() {
                    self.run_native(NativeRequest::CopyPaths(paths), window, cx);
                }
            }
            Command::InvertSelection => {
                self.item_focus = Default::default();
                self.selected = (0..self.entries.len())
                    .filter(|index| {
                        !self.selected.contains(index) && !self.grouping.is_hidden(*index)
                    })
                    .collect();
                self.cursor = self.selected.first().copied().or(self.cursor);
                self.anchor = self.cursor;
            }
            Command::System(action) => self.run_system(action, window, cx),
            Command::History(action, label) => {
                self.run_system_target(action, None, Some(label), window, cx)
            }
            Command::FavoriteSelection => {
                // Home keeps files. Of what is in a compressed folder, that is the folder
                // itself. Explorer offers this by the item the menu was opened on, whatever
                // else is selected, and Windows adds what it can.
                let paths = match self.source.archive() {
                    Some(archive) => vec![archive.to_owned()],
                    None => self.paths_from_cursor(),
                };
                if !paths.is_empty() {
                    self.run_native(NativeRequest::Favorite(paths), window, cx);
                }
            }
            Command::PinFolders(pin) => {
                let folders = self.selected_folders();
                if !folders.is_empty() {
                    self.run_native(NativeRequest::PinFolders(folders, pin), window, cx);
                }
            }
            Command::RemoveFromHome(action) => {
                if self.home_removal(cx) == Some(action) {
                    self.run_native(
                        NativeRequest::RemoveFromHome(self.active_paths(cx), action),
                        window,
                        cx,
                    );
                }
            }
            Command::Picture(action) => {
                let pictures = self.selected_pictures(cx);
                if !pictures.is_empty() {
                    self.run_native(NativeRequest::Picture(pictures, action), window, cx);
                }
            }
            Command::SetPinned { path, pinned } => {
                if path.is_absolute() || shell::items::name(&path).is_some() {
                    let request = if pinned {
                        NativeRequest::PinToQuickAccess(path)
                    } else {
                        NativeRequest::UnpinFromQuickAccess(path)
                    };
                    self.run_native(request, window, cx);
                }
            }
            Command::PinBetween { folders, gap } => {
                self.run_native(NativeRequest::PinBetween(folders, gap), window, cx)
            }
            Command::FolderOptions => self.run_native(NativeRequest::FolderOptions, window, cx),
            Command::OpenSettings => {
                window.dispatch_action(Box::new(crate::tabs::OpenSettings), cx)
            }
            Command::NewShortcut => {
                if let Some(destination) = self.destination() {
                    self.run_native(
                        NativeRequest::NewShortcut(destination.to_owned()),
                        window,
                        cx,
                    );
                }
            }
            Command::Transfer {
                paths,
                destination,
                mode,
            } => {
                self.run_shell(
                    Request::Transfer {
                        paths,
                        destination,
                        mode,
                    },
                    window,
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn parent(&self) -> Option<&Path> {
        if self.cwd == Path::new(listing::DESKTOP_PLACE) {
            return None;
        }
        if listing::shell_namespace(&self.cwd).is_some()
            || matches!(self.source, listing::Source::Libraries)
        {
            return Some(Path::new(listing::DESKTOP_PLACE));
        }
        if paths::wsl_root(&self.cwd).is_some() {
            return Some(Path::new(listing::LINUX_PLACE));
        }
        if self.root.as_ref().is_some_and(|root| root.is(&self.cwd)) {
            return Some(Path::new(listing::DESKTOP_PLACE));
        }
        self.cwd
            .parent()
            .filter(|path| path.is_absolute())
            .or_else(|| {
                (self.page.is_none() && self.cwd.is_absolute())
                    .then_some(Path::new(crate::places_tree::THIS_PC_PLACE))
            })
    }

    fn set_grouping(
        &mut self,
        by: Option<SortSpec>,
        sort: SortSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page.is_none() && self.grouping.by != by {
            self.grouping.by = by;
            self.sort = sort;
            self.unsorted = by.is_none();
            if let Some(search) = self.search.as_mut() {
                search.picked = true;
            }
            self.item_focus = Default::default();
            self.remember_view(cx);
            self.grouping.collapsed.clear();
            self.sort_visible_rows(cx);
            window.focus(&self.list_focus, cx);
        }
    }

    fn set_sort(&mut self, sort: SortSpec, cx: &mut Context<Self>) {
        self.error = None;
        self.item_focus.column = 0;
        self.unsorted = false;
        // Groups go the way their own column is sorted.
        if let Some(by) = &mut self.grouping.by
            && by.column == sort.column
            && by.descending != sort.descending
        {
            by.descending = sort.descending;
            if self.sort == sort {
                self.sort_visible_rows(cx);
            }
        }
        if let Some(search) = self.search.as_mut().filter(|search| !search.picked) {
            search.picked = true;
            // Even the same column sorts otherwise once it has been picked.
            if self.sort == sort {
                self.sort_visible_rows(cx);
            }
        }
        self.set_display_settings(sort, self.show_hidden, self.show_file_extensions, cx);
        self.remember_view(cx);
    }

    fn submit_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.search_input.read(cx).value();
        let query = input.as_str();
        if query.trim().is_empty() {
            if self.search.is_some() {
                self.clear_search(window, cx);
            } else {
                window.focus(&self.search_input.read(cx).focus_handle(), cx);
            }
            return;
        }
        if !self.can_search() {
            return;
        }
        self.editor = None;
        self.query_delay = None;
        if self.search_query() != Some(query.trim()) {
            self.start_search(query.trim(), cx);
        }
        window.focus(&self.focus_handle(cx), cx);
    }

    /// One debounce timer per pane. Typing another character replaces it.
    fn search_typing(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.query_delay = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_TYPING_PAUSE).await;
            let _ = this.update(cx, |app, cx| app.search_after_typing(cx));
        }));
    }

    fn search_after_typing(&mut self, cx: &mut Context<Self>) {
        if !self.can_search() {
            return;
        }
        let typed = self.search_input.read(cx).value();
        let query = typed.trim().to_owned();
        if query.is_empty() {
            self.close_search_visit(cx);
            cx.notify();
            return;
        }
        if self.search_query() == Some(query.as_str()) {
            return;
        }
        self.start_search(&query, cx);
    }

    /// Starts the search over a query, the way both Enter and a pause in the typing do.
    fn start_search(&mut self, query: &str, cx: &mut Context<Self>) {
        if self.search.is_none() {
            self.record_visit(Navigation::Visit, cx);
        }
        self.begin_search(query, None, cx);
    }

    fn resume_search(&mut self, mut saved: SavedSearch, cx: &mut Context<Self>) {
        let query = std::mem::take(&mut saved.query);
        self.search_input
            .update(cx, |input, cx| input.set_value(query.clone(), cx));
        self.begin_search(&query, Some(saved), cx);
    }

    fn begin_search(&mut self, query: &str, saved: Option<SavedSearch>, cx: &mut Context<Self>) {
        self.error = None;
        // Search local Shell collections in place. Indexed namespaces keep their page
        // alive behind a normal results list, just as a directory keeps its scroll state.
        let local = self
            .page
            .as_ref()
            .is_some_and(|page| page.filter(query, cx));
        if self.search_query() != Some(query) {
            if let Some(search) = self.search.as_mut() {
                search.pending_position = None;
                search.query = query.to_owned();
                search.magnified = true;
                search.highlights = search::Highlights::new(query);
                search.dirty = false;
            } else {
                let source_page = if local { None } else { self.page.take() };
                if source_page.is_some() {
                    self.page_changes = None;
                }
                self.search = Some(SearchSession {
                    magnified: false,
                    template: None,
                    picked: false,
                    pending_position: None,
                    query: query.to_owned(),
                    highlights: search::Highlights::new(query),
                    source_page,
                    view: FolderView::Content,
                    filters: search::Filters::remembered(),
                    dirty: false,
                    folder_entries: Arc::clone(&self.entries),
                    folder_grouping: std::mem::take(&mut self.grouping),
                    folder_columns: std::mem::take(&mut self.columns),
                    folder_filters: std::mem::take(&mut self.column_filters),
                    folder_unfiltered: self.unfiltered.take(),
                    folder_scroll: self.details_scroll.clone(),
                    folder_horizontal: self.horizontal.clone(),
                    folder_selection: std::mem::take(&mut self.selected),
                    folder_cursor: self.cursor,
                    folder_focus: self.item_focus,
                    folder_reveal: self.reveal,
                    folder_anchor: self.anchor,
                    folder_sort: self.displayed_sort,
                    folder_show_hidden: self.displayed_show_hidden,
                });
            }
            self.unfiltered = None;
            self.flat = None;
            self.column_filters.clear(None);
            self.reset_rows(Arc::default());
            if let Some(saved) = saved
                && let Some(search) = self.search.as_mut()
            {
                search.filters = saved.filters;
                search.view = saved.view;
                search.template = saved.template;
                search.picked = saved.picked;
                self.sort = saved.sort;
                self.grouping.by = saved.group;
                self.column_filters = saved.column_filters;
                self.columns = saved.columns;
            }
        }
        if !local {
            self.load(self.cwd.clone(), Navigation::Search, cx);
        }
        cx.notify();
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_query(cx);
        window.focus(&self.focus_handle(cx), cx);
    }

    /// Up from results. The folder comes after them, so that Back returns to them.
    fn leave_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_delay = None;
        self.search_input
            .update(cx, |input, cx| input.set_value("", cx));
        self.record_visit(Navigation::Visit, cx);
        self.cancel_listing();
        self.restore_folder(cx);
        window.focus(&self.focus_handle(cx), cx);
    }

    fn discard_query(&mut self, cx: &mut Context<Self>) {
        self.query_delay = None;
        self.search_input
            .update(cx, |input, cx| input.set_value("", cx));
        self.close_search_visit(cx);
    }

    fn restore_folder(&mut self, cx: &mut Context<Self>) {
        let Some(search) = self.search.take() else {
            return;
        };
        self.editor = None;
        self.error = None;
        if self.search_loading() {
            self.cancel_listing();
        }
        self.reset_rows(search.folder_entries);
        self.grouping = search.folder_grouping;
        self.columns = search.folder_columns;
        self.unfiltered = search.folder_unfiltered;
        self.column_filters = search.folder_filters;
        self.sort = search.folder_sort;
        self.details_scroll = search.folder_scroll;
        self.horizontal = search.folder_horizontal;
        self.selected = search.folder_selection;
        self.cursor = search.folder_cursor;
        self.item_focus = search.folder_focus;
        self.reveal = search.folder_reveal;
        self.anchor = search.folder_anchor;
        self.displayed_sort = search.folder_sort;
        self.displayed_show_hidden = search.folder_show_hidden;
        if let Some(page) = search.source_page {
            self.page_changes = Some(page.observe_changes(cx));
            self.page = Some(page);
            self.source = listing::Source::Disk;
            self.reset_address(cx);
            return;
        }
        if let Some(page) = &self.page {
            page.filter("", cx);
            return;
        }
        if self.listing.is_none() {
            if self.directory_dirty
                || !self.committed
                || self.show_hidden != self.displayed_show_hidden
            {
                self.load(self.cwd.clone(), Navigation::Refresh, cx);
            } else if self.sort != self.displayed_sort {
                self.load(self.cwd.clone(), Navigation::Sort, cx);
            }
        }
    }

    fn open_containing_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .page
            .as_ref()
            .is_some_and(|page| !page.can_dispatch(&Command::OpenContainingFolder, cx))
        {
            return;
        }
        if let Some(entry) = self.selected_entry(cx) {
            self.reveal(entry.path.clone(), window, cx);
        }
    }

    /// Goes to the folder an item is in, and selects it there.
    pub(crate) fn reveal(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = path.parent().filter(|parent| parent.is_absolute()) {
            self.navigate(parent.to_path_buf(), Navigation::Visit, window, cx);
            if let Some(load) = self.listing.as_mut() {
                load.reveal = Some(path);
            }
        }
    }

    fn sort_visible_rows(&mut self, cx: &mut Context<Self>) {
        if self.listing.as_ref().is_some_and(|load| {
            !matches!(load.navigation, Navigation::Sort | Navigation::SearchSort)
        }) {
            self.restart_listing(cx);
        } else if let Some(search) = self.search.as_ref() {
            let navigation = if search.dirty || self.show_hidden != self.displayed_show_hidden {
                Navigation::Search
            } else {
                Navigation::SearchSort
            };
            self.load(self.cwd.clone(), navigation, cx);
        } else if !self.committed
            || self.directory_dirty
            || self.show_hidden != self.displayed_show_hidden
        {
            self.restart_listing(cx);
        } else {
            self.load(self.cwd.clone(), Navigation::Sort, cx);
        }
    }

    fn navigate(
        &mut self,
        path: PathBuf,
        navigation: Navigation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_preserving_focus(path, navigation, cx);
        // A page may itself be dispatching this navigation. Let its event finish before
        // looking up the destination's focus handle.
        cx.defer_in(window, |app, window, cx| {
            window.focus(&app.focus_handle(cx), cx)
        });
    }

    /// Opens a row of the navigation pane, which keeps the keyboard. Only Home and Gallery take it.
    pub(crate) fn navigate_from_tree(
        &mut self,
        row: &crate::places_tree::Row,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let takes_keys = [listing::HOME_PLACE, listing::GALLERY_PLACE]
            .iter()
            .any(|place| row.path == Path::new(place));
        if takes_keys {
            self.navigate(row.path.clone(), Navigation::Tree, window, cx);
        } else {
            self.navigate_preserving_focus(row.path.clone(), Navigation::Tree, cx);
        }
        // A device opens in a window of Windows' own.
        if self
            .loading_path()
            .is_some_and(|path| same_path(path, &row.path))
        {
            self.begin_at(row.trail_root(&self.locations));
        }
        cx.notify();
    }

    fn navigate_preserving_focus(
        &mut self,
        path: PathBuf,
        navigation: Navigation,
        cx: &mut Context<Self>,
    ) {
        if self.open_system_place(&path) {
            return;
        }
        self.editor = None;
        self.query_delay = None;
        self.error = None;
        if same_path(&path, &self.cwd) && self.search.is_none() {
            self.load(self.cwd.clone(), navigation, cx);
        } else if !self
            .listing
            .as_ref()
            .is_some_and(|load| same_path(&load.path, &path) && load.navigation == navigation)
        {
            self.load(path, navigation, cx);
        }
    }

    pub(crate) fn address_base(&self) -> &Path {
        &self.address_base
    }

    pub(crate) fn typed_path(&self, value: &str) -> PathBuf {
        use crate::view::navigation_bar::resolve_address;
        if value == self.address_label() {
            return self.address_base.clone();
        }
        // The resolver accepts Windows-style quoting for an all-whitespace name.
        if !value.is_empty() && value.trim().is_empty() {
            resolve_address(&format!("\"{value}\""), &self.address_base)
        } else {
            resolve_address(value, &self.address_base)
        }
    }

    /// Goes to what was typed in the address bar, or picked from the list under it.
    pub(crate) fn open_address(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.typed = Some((value.to_owned(), window.window_handle()));
        let owner = owner_hwnd(window);
        if crate::view::navigation_bar::shell_address(value).is_some() {
            self.open_elsewhere(owner, cx);
            window.focus(&self.focus_handle(cx), cx);
            return;
        }
        let path = self.typed_path(value);
        let known = crate::view::navigation_bar::known_address(value.trim()).is_some();
        self.navigate(path.clone(), Navigation::Address(owner), window, cx);
        if known {
            self.begin_at_name(&path);
        }
    }

    /// The user's folders are places of their own when they go by their names alone.
    fn begin_at_name(&mut self, path: &Path) {
        let own = listing::names::profile().is_some_and(|(own, _)| same_path(own, path));
        let root = Root::called(path, &self.locations);
        if own || root.is_some() {
            self.begin_at(root);
        }
    }

    /// An address that is no folder and no file may be a program, a page or the name of a place.
    /// Windows says so if it is none of them.
    fn open_elsewhere(&mut self, owner: Option<isize>, cx: &mut Context<Self>) {
        use shell::address::{self, Found};
        let Some((text, window)) = self.typed.take() else {
            return;
        };
        let here = self.address_base.clone();
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let found = on_worker("rsexplorer-address", move || {
                let found = address::open(&text, &here, owner);
                if let Some(Found::Windows(name)) = &found {
                    crate::launch::open_in_windows(name.into())?;
                }
                Ok::<_, io::Error>(found)
            })
            .await
            .and_then(|found| found);
            let _ = cx.update_window(window, |_, window, cx| {
                let _ = this.update(cx, |app, cx| {
                    if app.generation != generation {
                        return;
                    }
                    match found {
                        Ok(Some(Found::Folder(place))) => {
                            let to = Navigation::Address(owner);
                            app.navigate_preserving_focus(place.clone(), to, cx);
                            app.begin_at_name(&place);
                        }
                        // What RSExplorer has no page for has a window of Windows' own now, and as in
                        // Explorer the tab it was typed in closes, unless the user has turned to
                        // another one meanwhile.
                        Ok(Some(Found::Windows(_)))
                            if app.focus_handle(cx).contains_focused(window, cx) =>
                        {
                            window.dispatch_action(Box::new(crate::tabs::CloseTab), cx);
                        }
                        Ok(_) => {}
                        Err(error) => app.error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Explorer adds an address that opened to the list under the address bar.
    fn remember_address(&mut self, navigation: Navigation) {
        self.typed = None;
        if matches!(navigation, Navigation::Address(_)) {
            let address = self.address_label();
            let _ = work::start_worker("rsexplorer-typed", move || {
                shell::address::remember(&address);
            });
        }
    }

    fn address_label(&self) -> String {
        self.source_page().map_or_else(
            || {
                listing::namespace_name(&self.address_base)
                    .or_else(|| {
                        // The name of a place on the desktop is its whole address.
                        let root = self.root.as_ref()?;
                        root.is(&self.address_base).then_some(root.name.as_str())
                    })
                    .map(str::to_owned)
                    .unwrap_or_else(|| self.address_base.to_string_lossy().into_owned())
            },
            |page| page.title().to_string(),
        )
    }

    fn reset_address(&mut self, cx: &mut Context<Self>) {
        self.address_base.clone_from(&self.cwd);
        let value = self.address_label();
        self.address
            .update(cx, |input, cx| input.set_value(value, cx));
    }

    /// Opens a place in this pane, as a page's own items do: Explorer leaves the page for the
    /// folder in the tab the page was in.
    pub(crate) fn open_place(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate(path, Navigation::Visit, window, cx);
    }

    /// Draws a page where the folder's items were, as Explorer does when a place that is a
    /// namespace takes the tab a folder was in.
    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.cancel_listing();
        self.generation += 1;
        self.unfiltered = None;
        self.flat = None;
        self.column_filters.clear(None);
        self.reset_rows(Arc::default());
        self.grouping = Grouping::default();
        self.directory_dirty = false;
        self.leaving_page = None;
        self.fields = listing::Fields::default();
        self.source = listing::Source::Disk;
        self.cut_paths.clear();
        self.loading = false;
        self.error = None;
        self.watch = None;
        let place = page.place();
        let title = page.title();
        self.page_changes = Some(page.observe_changes(cx));
        self.page = Some(page);
        self.root = None;
        self.cwd = place;
        self.address_base.clone_from(&self.cwd);
        self.address
            .update(cx, |input, cx| input.set_value(title, cx));
        self.committed = true;
        cx.notify();
    }

    fn load(&mut self, path: PathBuf, navigation: Navigation, cx: &mut Context<Self>) {
        let address_before = self.address.read(cx).value();
        self.load_with_address(path, navigation, address_before, cx);
    }

    fn load_with_address(
        &mut self,
        path: PathBuf,
        navigation: Navigation,
        address_before: SharedString,
        cx: &mut Context<Self>,
    ) {
        // Settings has a tab identity, but never a filesystem listing.
        if self.is_settings() || path == Path::new(crate::settings_page::LOCATION) {
            return;
        }
        if navigation.user() {
            self.unavailable = None;
        }
        // Keep the current page until a folder actually opens. A failed or cancelled
        // request must leave its controls, selection, scroll position and history intact.
        if !navigation.is_search() && self.source_page().is_some() && same_path(&self.cwd, &path) {
            self.cancel_listing();
            if self.search.is_some() {
                self.search_input
                    .update(cx, |input, cx| input.set_value("", cx));
                self.close_search_visit(cx);
            }
            self.reset_address(cx);
            return;
        }
        // A place the Shell answers for with a page rather than a directory is drawn where the
        // folder's items would be, in the tab the load was aimed at: Explorer swaps only what
        // fills its chrome, and leaves everything round it as it was.
        if !navigation.is_search()
            && let Some(page) = Page::for_place(&path, cx)
        {
            self.committed_user_navigation |= navigation.user();
            let saved = self.record_visit(navigation, cx);
            if self.search.take().is_some() {
                self.search_input
                    .update(cx, |input, cx| input.set_value("", cx));
            }
            // Up from a disk ends at This PC with that disk selected, as in any folder.
            let below = (self.committed && self.parent() == Some(page.place().as_path()))
                .then(|| self.cwd.clone());
            self.show_page(page, cx);
            self.remember_address(navigation);
            if let Some(saved) = saved {
                self.restore_visit(saved, cx);
            } else if let Some((page, below)) = self.page.as_ref().zip(below) {
                page.arrive_from(&below, cx);
            }
            return;
        }
        let path = listing::exact_path(&path).into_owned();
        self.cancel_listing();
        self.generation += 1;
        let generation = self.generation;
        let covers_search_change = navigation == Navigation::Search
            && self
                .search
                .as_mut()
                .is_some_and(|search| std::mem::take(&mut search.dirty));
        let covers_directory_change = !navigation.is_search()
            && navigation != Navigation::Sort
            && same_path(&path, &self.cwd)
            && std::mem::take(&mut self.directory_dirty);
        let changes = if covers_directory_change || navigation == Navigation::Refresh {
            std::mem::take(&mut self.changes)
        } else {
            Vec::new()
        };
        // An open list keeps its order while things change in it. F5 sorts it again.
        let kept = (navigation == Navigation::Refresh
            && self.committed
            && self.search.is_none()
            && !self.refreshed
            && same_path(&path, &self.cwd)
            && self.sort == self.displayed_sort
            && self.show_hidden == self.displayed_show_hidden
            && self.source.archive().is_none())
        .then(|| arrivals::Kept {
            rows: self.flat.clone().unwrap_or_else(|| self.all_rows()),
            changes: changes.clone(),
        });
        // Keep the current header and sort intact until navigation succeeds.
        let (view, inherit) = if !navigation.is_search()
            && (!self.committed || !same_path(&path, &self.cwd) || self.search.is_some())
        {
            let (view, inherit) = folders::initial(&path, cx);
            (Some(view), inherit)
        } else {
            (None, false)
        };
        let icon_scale = self.icon_scale;
        let known_icons = view
            .as_ref()
            .map(|_| crate::shell_icons::ShellIcons::known_for_listing(&path, cx));
        let sort = view.as_ref().map_or(self.sort, |v| v.sort);
        let group_by = view.as_ref().map_or(self.grouping.by, |v| v.group);
        let show_hidden = self.show_hidden;
        let session = navigation
            .is_search()
            .then(|| self.results_session(cx))
            .flatten();
        let query = if navigation == Navigation::Search {
            self.search_query().map(str::to_owned)
        } else {
            None
        };
        let filters = if navigation == Navigation::Search {
            Some(self.search_filters())
        } else {
            None
        };
        let column_filters = if view.is_some() {
            self.journal.folder_filters(navigation, &path)
        } else {
            self.column_filters.clone()
        };
        let current_source = self.source.clone();
        let desktop_order = navigation == Navigation::Sort
            && path == Path::new(listing::DESKTOP_PLACE)
            && sort.column == SortColumn::Name;
        let cached = (matches!(navigation, Navigation::Sort | Navigation::SearchSort)
            && !desktop_order)
            .then(|| self.all_rows());
        let folder_sizes = cx.global::<FolderSizes>().0;
        let prior = if folder_sizes
            && navigation == Navigation::Refresh
            && self.search.is_none()
            && same_path(&path, &self.cwd)
        {
            // Small folders are not in LiveListings. Reuse their current rows too.
            Some(listing::Previous {
                entries: self.all_rows(),
                order: None,
            })
        } else if cached.is_none() && query.is_none() {
            cx.try_global::<live_listings::LiveListings>()
                .and_then(|views| views.find(&path))
        } else {
            None
        };
        // Explorer fills a search's results page while it is still walking the tree, so the
        // matches are handed to the screen as they are found rather than all at the end.
        // A filter change or refresh retains the last stable result until the new
        // query completes. Only stream batches into an empty result list.
        let live = (query.is_some() && self.entries.is_empty() && column_filters.empty())
            .then(|| Arc::new(search::Live::default()));
        let stream = live.clone().map(|live| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let shown = live.shown.lock().unwrap_or_else(|e| e.into_inner()).take();
                    let batch = live.take();
                    if (shown.is_some() || !batch.is_empty())
                        && !this
                            .update(cx, |app, cx| {
                                app.add_search_batch(generation, shown, batch, cx)
                            })
                            .unwrap_or(false)
                    {
                        break;
                    }
                }
            })
        });
        let status = status::Viewport::for_listing(self, navigation, &path, cx);
        let mut request = read::Request {
            path: path.clone(),
            view,
            inherit,
            sort,
            group_by,
            session,
            show_hidden,
            folder_sizes,
            icon_scale,
            viewport: self.item_area.get(),
        };
        let opening = if navigation == Navigation::Initial && column_filters.empty() {
            Opening::take(&request, cx)
        } else {
            None
        };
        let cancel = opening
            .as_ref()
            .map(|first| first.cancel.clone())
            .unwrap_or_default();
        let early = opening.is_some();
        let opening = std::rc::Rc::new(std::cell::Cell::new(opening));
        let root = self.root_for(&path, navigation);
        self.listing = Some(PendingListing {
            root,
            generation,
            path: path.clone(),
            started: std::time::Instant::now(),
            navigation,
            address_before,
            reveal: None,
            covers_directory_change,
            covers_search_change,
            changes,
            cancel: Arc::clone(&cancel),
            early: opening.clone(),
            _stream: stream,
        });
        self.loading = true;
        self.slow = false;
        if navigation.user() || matches!(navigation, Navigation::Search | Navigation::Initial) {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SLOW).await;
                let _ = this.update(cx, |app, cx| {
                    if app
                        .listing
                        .as_ref()
                        .is_some_and(|load| load.generation == generation)
                    {
                        app.slow = true;
                        if let Some(search) = &mut app.search {
                            search.magnified = true;
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.spawn(async move |this, cx| {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let mut result = if early {
                let Some(first) = opening.take() else {
                    return;
                };
                let first = first.receive().await;
                first.map(|snapshot| Loaded::Directory(Box::new(snapshot)))
            } else {
                let input = if let Some(cached) = cached {
                    read::Input::Sort(cached, current_source)
                } else if let Some(query) = query {
                    read::Input::Search {
                        query,
                        source: current_source,
                        filters: filters.unwrap_or_default(),
                        live,
                    }
                } else {
                    read::Input::Folder(prior, status)
                };
                on_worker("rsexplorer-listing", move || {
                    let typed = matches!(navigation, Navigation::Address(_));
                    if typed {
                        request.path = paths::as_named(&request.path);
                    }
                    let named = typed.then(|| request.path.clone());
                    match request.read(input, kept, known_icons, column_filters, &cancel) {
                        Ok(snapshot) => {
                            Ok(Loaded::Directory(Box::new(Snapshot { named, ..snapshot })))
                        }
                        Err(error) => {
                            if let Navigation::Address(owner) = navigation
                                && !cancel.load(Ordering::Relaxed)
                            {
                                let file = open::typed_file(&path);
                                let nowhere = unavailable_location(&error) || !path.is_absolute();
                                if let Some(item) =
                                    file.or(nowhere.then_some(open::AddressTarget::Unknown))
                                {
                                    return Ok(Loaded::Typed(item, owner));
                                }
                            }
                            Err(error)
                        }
                    }
                })
                .await
                .and_then(|result| result)
            };
            if let Ok(Loaded::Directory(snapshot)) = &mut result
                && let Some(status) = &mut snapshot.status
            {
                status.first_frame(cx.background_executor()).await;
            }
            let _ = this.update(cx, |app, cx| app.finish_listing(generation, result, cx));
        })
        .detach();
    }

    /// Shows the files that were read while the window was made, so that its first picture has
    /// them. Those that take longer come as in any other folder.
    pub(crate) fn land_early(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(load) = &self.listing else {
            return false;
        };
        let Some(mut opening) = load.early.take() else {
            return false;
        };
        let Some(read) = opening.ready() else {
            load.early.set(Some(opening));
            return false;
        };
        let read = read.map(|snapshot| Loaded::Directory(Box::new(snapshot)));
        self.finish_listing(load.generation, read, cx);
        true
    }

    fn is_loading_visibility_setting(&self) -> bool {
        self.show_hidden != self.displayed_show_hidden
            && self
                .loading_path()
                .is_some_and(|path| same_path(path, &self.cwd))
    }

    fn cancel_listing(&mut self) {
        if let Some(load) = self.listing.take() {
            self.restore_claimed_changes(&load);
        }
        self.loading = false;
    }

    fn restore_claimed_changes(&mut self, load: &PendingListing) {
        self.directory_dirty |= load.covers_directory_change;
        self.changes.splice(0..0, load.changes.iter().cloned());
        if let Some(search) = self.search.as_mut() {
            search.dirty |= load.covers_search_change;
        }
    }

    fn restart_listing(&mut self, cx: &mut Context<Self>) {
        if self.listing.is_none()
            && let Some(page) = &self.page
        {
            page.refresh(cx);
            return;
        }
        if let Some(load) = &self.listing {
            let navigation = match load.navigation {
                Navigation::Sort => Navigation::Refresh,
                Navigation::SearchSort => Navigation::Search,
                other => other,
            };
            let reveal = load.reveal.clone();
            self.load_with_address(
                load.path.clone(),
                navigation,
                load.address_before.clone(),
                cx,
            );
            if let Some(load) = &mut self.listing {
                load.reveal = reveal;
            }
        } else {
            let navigation = if self.search.is_some() {
                Navigation::Search
            } else {
                Navigation::Refresh
            };
            self.load(self.cwd.clone(), navigation, cx);
        }
    }

    /// Adds the matches a search has just found, the way Explorer fills its results page while
    /// it is still walking the tree. Answers whether the search that found them is the one on
    /// screen, so the screen stops asking once another search has started.
    fn add_search_batch(
        &mut self,
        generation: u64,
        shown: Option<Shown>,
        batch: Vec<Entry>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self
            .listing
            .as_ref()
            .is_some_and(|load| load.generation == generation)
        {
            return false;
        }
        if let Some(shown) = shown {
            self.show_results_as(shown);
            cx.notify();
        }
        if batch.is_empty() {
            return true;
        }
        // Append in arrival order to keep each result under the pointer until
        // the worker publishes the sorted snapshot. Preserve selection by path.
        Arc::make_mut(&mut self.entries).extend(batch);
        self.rows_revision += 1;
        cx.notify();
        true
    }

    fn finish_listing(
        &mut self,
        generation: u64,
        result: io::Result<Loaded>,
        cx: &mut Context<Self>,
    ) {
        if !self
            .listing
            .as_ref()
            .is_some_and(|load| load.generation == generation)
        {
            return;
        }
        let mut load = self
            .listing
            .take()
            .expect("generation matches an active listing");
        self.loading = false;
        match result {
            Ok(Loaded::Typed(item, owner)) => {
                self.restore_claimed_changes(&load);
                if self.address.read(cx).value() == load.address_before {
                    self.reset_address(cx);
                }
                match item {
                    open::AddressTarget::Folder(folder) => {
                        self.navigate_preserving_focus(folder, Navigation::Visit, cx)
                    }
                    open::AddressTarget::Unknown => {
                        self.refresh_or_apply_settings(cx);
                        self.open_elsewhere(owner, cx);
                    }
                    open::AddressTarget::Document(file) => {
                        self.run_shell_following(Request::Open(vec![file]), None, owner, cx);
                        self.refresh_or_apply_settings(cx);
                    }
                }
            }
            Ok(Loaded::Directory(snapshot)) if load.navigation.is_search() => {
                let Snapshot {
                    entries,
                    groups,
                    unfiltered,
                    flat,
                    shown,
                    ..
                } = *snapshot;
                self.unfiltered = unfiltered;
                self.flat = flat;
                if let Some(shown) = shown {
                    self.show_results_as(*shown);
                }
                if let Some(search) = self.search.as_mut() {
                    let position = search.pending_position.take();
                    self.commit_sort_and_visibility();
                    self.replace_entries(entries, groups, load.navigation, &load.changes);
                    if self.cursor.is_none()
                        && self.selected.is_empty()
                        && self.details_scroll.scroll.offset() == Default::default()
                        && let Some(position) = position
                    {
                        self.restore_position(position);
                    }
                    self.ensure_item_focus();
                    self.refresh_if_dirty(cx);
                }
            }
            Ok(Loaded::Directory(snapshot)) => {
                let Snapshot {
                    view,
                    source,
                    order,
                    entries,
                    groups,
                    unfiltered,
                    flat,
                    first_icons,
                    status,
                    provider,
                    inherited,
                    fields,
                    named,
                    ..
                } = *snapshot;
                if let Some(named) = named {
                    load.path = named;
                }
                crate::shell_icons::ShellIcons::install_first(first_icons, cx);
                if source == listing::Source::Disk {
                    crate::window_cache::get::<live_listings::LiveListings>(cx).remember(
                        &load.path,
                        unfiltered.as_ref().unwrap_or(&entries),
                        order,
                    );
                }
                let previous = self.cwd.clone();
                let path_changed = !same_path(&load.path, &self.cwd);
                let saved = if path_changed || self.search.is_some() || !load.navigation.visit() {
                    self.record_visit(load.navigation, cx)
                } else {
                    None
                };
                if source != self.source {
                    self.watch = None;
                }
                self.source = source;
                self.archive_retries = 0;
                if load.navigation != Navigation::Sort {
                    self.status_parent = provider;
                    self.fields = fields;
                }
                self.unfiltered = unfiltered;
                self.flat = flat;
                if let Some(previous) = self.page.take() {
                    self.leaving_page = Some(previous.focus_handle(cx));
                    self.page_changes = None;
                }
                self.committed = true;
                self.root.clone_from(&load.root);
                self.committed_user_navigation |= load.navigation.user();
                // Explorer outlines nothing in a folder until the keyboard is used in it.
                if load.navigation.user() {
                    self.list_cues = false;
                }
                if let Some(view) = &view {
                    let (bag, listed) =
                        inherited.map_or_else(Default::default, |found| (found.bag, found.listed));
                    self.column_bag = bag;
                    self.listed = listed;
                    self.unsorted = false;
                    self.column_filters = saved
                        .as_ref()
                        .map(|visit| visit.folder_filters.clone())
                        .unwrap_or_default();
                    self.sort = view.sort;
                    self.columns = view.columns.clone();
                    self.folder_view = view.mode;
                    self.grouping = Grouping {
                        by: view.group,
                        ..Default::default()
                    };
                }
                self.commit_sort_and_visibility();
                if path_changed {
                    self.cut_paths.clear();
                    self.cwd.clone_from(&load.path);
                    // The navigation pane opens its tree down to the folder the view has moved
                    // to, as Explorer's does, so the row in force is there to be seen.
                    self.directory_dirty = false;
                    self.changes.clear();
                    self.watch = None;
                }
                let was_searching = self.search.take().is_some();
                if was_searching {
                    self.search_input
                        .update(cx, |input, cx| input.set_value("", cx));
                }
                if path_changed || was_searching || view.is_some() {
                    self.reset_rows(entries);
                    self.grouping.replace(groups);
                } else {
                    self.replace_entries(entries, groups, load.navigation, &load.changes);
                }
                self.ensure_item_focus();
                if let Some(status) = status
                    && self.needs_status()
                {
                    status.attach(self, cx);
                }
                let to_reveal = load.reveal.as_ref().or((path_changed
                    && saved.is_none()
                    && load.navigation != Navigation::Initial)
                    .then_some(&previous));
                if let Some(path) = to_reveal
                    && let Some(index) = paths::find(&self.entries, path)
                {
                    self.select(index, false, false, true);
                }
                if (path_changed || was_searching)
                    && self.address.read(cx).value() == load.address_before
                {
                    self.reset_address(cx);
                }
                self.watch_current_directory(cx);
                self.remember_address(load.navigation);
                if let Some(saved) = saved {
                    self.restore_visit(saved, cx);
                }
                self.refresh_if_dirty(cx);
            }
            Err(error) if load.navigation.is_search() => {
                self.error = Some(shell::io_message(&error));
                self.retry_after_failed_listing(&load, cx);
            }
            Err(_)
                if load.navigation == Navigation::Refresh
                    && self.source.archive().is_some_and(Path::is_file) =>
            {
                self.restore_claimed_changes(&load);
                self.directory_dirty = false;
                self.read_archive_again(cx);
            }
            Err(error)
                if load.navigation == Navigation::Refresh
                    && self.committed
                    && !self.refreshed
                    && error.kind() == io::ErrorKind::NotFound
                    && same_path(&load.path, &self.cwd) =>
            {
                // Somebody deleted the folder in view, or gave it or one above it another name.
                // Explorer goes on showing everything it was not told is gone. It says that the
                // folder is not there when it is asked to go there or to read it again.
                self.directory_dirty = false;
                let changes =
                    [load.changes.as_slice(), &std::mem::take(&mut self.changes)].concat();
                self.error = None;
                self.drop_removed(&changes);
            }
            Err(error)
                if load.navigation == Navigation::Refresh
                    && self.committed
                    && self.refreshed
                    && unavailable_location(&error)
                    && same_path(&load.path, &self.cwd) =>
            {
                self.directory_dirty = false;
                self.changes.clear();
                self.error = None;
                self.show_nothing();
                self.unavailable = Some(Unavailable {
                    path: load.path.clone(),
                    error,
                    first: false,
                    navigation: load.navigation,
                });
            }
            Err(error)
                if load.navigation == Navigation::Initial
                    && unavailable_location(&error)
                    && let Some(documents) = instead_of_missing(&load.path) =>
            {
                self.load(documents.clone(), Navigation::Initial, cx);
                self.begin_at_name(&documents);
            }
            Err(error) => {
                let first = load.navigation == Navigation::Initial;
                let archive = (first || load.navigation.user())
                    && listing::sources::archive_root(&load.path).is_some();
                if archive
                    || load.navigation.user() && unavailable_location(&error)
                    || (first || load.navigation.user()) && closed_folder(&error)
                {
                    self.asked_for = first.then(|| load.path.clone());
                    self.unavailable = Some(Unavailable {
                        path: load.path.clone(),
                        error,
                        first,
                        navigation: load.navigation,
                    });
                } else {
                    self.error = Some(shell::io_message(&error));
                }
                if !matches!(load.navigation, Navigation::Refresh | Navigation::Sort)
                    && self.address.read(cx).value() == load.address_before
                {
                    self.reset_address(cx);
                }
                if self.unavailable.is_some() {
                    self.restore_claimed_changes(&load);
                } else if load.navigation == Navigation::Initial
                    && !same_path(&load.path, &self.cwd)
                {
                    self.load(self.cwd.clone(), Navigation::Refresh, cx);
                } else if same_path(&load.path, &self.cwd) {
                    self.retry_after_failed_listing(&load, cx);
                } else {
                    self.refresh_or_apply_settings(cx);
                }
            }
        }
        cx.notify();
    }

    /// Nobody can read an archive while Windows adds to it or takes from it. Keep what is
    /// shown, and look again for a while. A change after that is noticed as any other.
    fn read_archive_again(&mut self, cx: &mut Context<Self>) {
        const MOST: u32 = 6;
        if self.archive_retries >= MOST {
            self.archive_retries = 0;
            return;
        }
        let wait = std::time::Duration::from_millis(200 << self.archive_retries);
        self.archive_retries += 1;
        let generation = self.generation;
        cx.spawn(async move |pane, cx| {
            cx.background_executor().timer(wait).await;
            let _ = pane.update(cx, |app, cx| {
                if app.generation == generation && app.listing.is_none() {
                    app.load(app.cwd.clone(), Navigation::Refresh, cx);
                }
            });
        })
        .detach();
    }

    fn show_unavailable_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Unavailable {
            path,
            error,
            first,
            navigation,
        }) = self.unavailable.take()
        else {
            return;
        };
        let owner = owner_hwnd(window);
        self.unavailable_open = true;
        let generation = self.generation;
        // Let the window paint the attempted navigation before showing its modal dialog.
        cx.on_next_frame(window, move |app, window, cx| {
            if app.generation != generation {
                app.unavailable_open = false;
                cx.notify();
                return;
            }
            let missing = unavailable_location(&error);
            let closed = closed_folder(&error);
            cx.spawn_in(window, async move |pane, cx| {
                let target = path.clone();
                let (shown, granted) = match owner {
                    Some(owner) => on_worker("rsexplorer-location-dialog", move || {
                        if shell::archive::explain(owner, &path) {
                            return (true, false);
                        }
                        if closed && let Some(granted) = shell::folder::ask_for_access(owner, &path)
                        {
                            return (true, granted);
                        }
                        let shown = missing && shell::confirm::location_unavailable(owner, &path);
                        (shown, false)
                    })
                    .await
                    .unwrap_or_default(),
                    None => (false, false),
                };
                let _ = pane.update_in(cx, |app, window, cx| {
                    app.unavailable_open = false;
                    app.asked_for = None;
                    if app.generation == generation && granted {
                        app.load(target, navigation, cx);
                    } else if app.generation == generation {
                        if !shown {
                            app.error = Some(shell::io_message(&error));
                        }
                        if !first {
                            app.refresh_or_apply_settings(cx);
                        } else if shown {
                            // Explorer does not keep a window that has nothing to show.
                            window.dispatch_action(Box::new(crate::tabs::CloseTab), cx);
                        } else {
                            app.load(app.cwd.clone(), Navigation::Refresh, cx);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        });
    }

    fn commit_sort_and_visibility(&mut self) {
        self.displayed_sort = self.sort;
        self.displayed_show_hidden = self.show_hidden;
    }

    fn retry_after_failed_listing(&mut self, load: &PendingListing, cx: &mut Context<Self>) {
        // Retry once for a change received during the failed scan. Keep the original
        // invalidation for the next refresh, without repeatedly retrying a failing path.
        let newer_change = if load.navigation.is_search() {
            self.search.as_ref().is_some_and(|search| search.dirty)
        } else {
            self.directory_dirty
        };
        self.restore_claimed_changes(load);
        if newer_change {
            self.refresh_if_dirty(cx);
        }
    }

    fn refresh_or_apply_settings(&mut self, cx: &mut Context<Self>) {
        self.refresh_if_dirty(cx);
        if self.listing.is_none() && self.committed {
            if self.show_hidden != self.displayed_show_hidden {
                self.restart_listing(cx);
            } else if self.sort != self.displayed_sort {
                self.sort_visible_rows(cx);
            }
        }
    }

    fn refresh_if_dirty(&mut self, cx: &mut Context<Self>) {
        if self.unavailable.is_some() || self.unavailable_open {
            return;
        }
        if let Some(search) = self.search.as_ref() {
            if search.dirty {
                self.load(self.cwd.clone(), Navigation::Search, cx);
            }
        } else if self.directory_dirty {
            self.load(self.cwd.clone(), Navigation::Refresh, cx);
        }
    }

    fn reset_rows(&mut self, entries: Arc<Vec<Entry>>) {
        self.status_reader.cancel();
        self.cells = columns::Cells::default();
        self.has_status = self
            .source
            .has_status(self.unfiltered.as_deref().unwrap_or(&entries));
        self.entries = entries;
        self.grouping.groups = Arc::default();
        self.item_focus = Default::default();
        self.rows_revision += 1;
        // Rows of pictures keep their full slots in a folder, but not in results.
        self.details_scroll = if self.search.is_some() {
            ViewHandle::default()
        } else {
            ViewHandle::opened_folder()
        };
        self.horizontal = gpui::ScrollHandle::default();
        self.reveal = None;
        self.refreshed = false;
        self.selected.clear();
        self.cursor = None;
        self.anchor = None;
    }

    /// The folder in view is gone, and what was in it with it.
    fn show_nothing(&mut self) {
        self.unfiltered = None;
        self.flat = None;
        self.reset_rows(Arc::default());
    }

    /// Takes out what is known to be gone from a folder that cannot be read any more.
    fn drop_removed(&mut self, changes: &[Change]) {
        let left = |rows: &Arc<Vec<Entry>>| arrivals::without_removed(rows, changes);
        let entries = left(&self.entries);
        if entries.len() == self.entries.len() {
            return;
        }
        self.unfiltered = self.unfiltered.as_ref().map(|rows| Arc::new(left(rows)));
        self.flat = self.flat.as_ref().map(|rows| Arc::new(left(rows)));
        let (entries, groups) = groups::partition(
            entries,
            self.grouping.by,
            self.source.roots(),
            &AtomicBool::new(false),
        );
        self.replace_entries(Arc::new(entries), groups, Navigation::Refresh, changes);
    }

    fn watch_current_directory(&mut self, cx: &mut Context<Self>) {
        use crate::watch::Target;
        if self.watch.is_some() {
            return;
        }
        let targets = match &self.source {
            listing::Source::Disk | listing::Source::Libraries => {
                vec![Target::Directory(self.cwd.clone())]
            }
            listing::Source::Desktop(folders) => folders
                .roots
                .iter()
                .cloned()
                .map(Target::Directory)
                .collect(),
            listing::Source::Library(library) => std::iter::once(Target::File(self.cwd.clone()))
                .chain(library.roots.iter().cloned().map(Target::Directory))
                .collect(),
            listing::Source::Archive(path) => vec![Target::File(path.clone())],
        };
        if let Ok(watch) = DirectoryWatch::start(targets) {
            self.watch = Some((self.generation, watch));
            self.wait_for_directory_change(cx);
        }
    }

    fn wait_for_directory_change(&self, cx: &mut Context<Self>) {
        let Some(&(generation, ref watch)) = self.watch.as_ref() else {
            return;
        };
        let change = watch.changed();
        let folder = (self.source == listing::Source::Disk).then(|| self.cwd.clone());
        cx.spawn(async move |this, cx| {
            let changed = change.await;
            // Nobody tells of every file when a large folder is deleted.
            let gone = match folder.filter(|_| !changed) {
                Some(folder) => on_worker("rsexplorer-directory-gone", move || {
                    folder.ancestors().last().is_some_and(Path::exists)
                        && folder.try_exists().is_ok_and(|exists| !exists)
                })
                .await
                .unwrap_or_default(),
                None => false,
            };
            let _ = this.update(cx, |app, cx| {
                if app
                    .watch
                    .as_ref()
                    .is_none_or(|(active, _)| *active != generation)
                {
                    return;
                }
                if changed {
                    if let Some((_, watch)) = &app.watch {
                        app.changes.extend(watch.take());
                    }
                    // Let a pending navigation or same-directory listing finish first.
                    app.places.update(cx, |tree, cx| tree.refresh(&app.cwd, cx));
                    app.directory_dirty = true;
                    if let Some(search) = app.search.as_mut() {
                        search.dirty = true;
                    }
                    if app.listing.is_none() {
                        app.refresh_if_dirty(cx);
                        cx.notify();
                    }
                    app.wait_for_directory_change(cx);
                } else {
                    app.watch = None;
                    if gone && app.search.is_none() && app.listing.is_none() {
                        app.show_nothing();
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// A folder always has a keyboard destination when it has visible
    /// content. Focus belongs to the listing, independently of selection.
    /// Resolve it after restoring any explicit destination, never while
    /// replacing rows (search history still needs its empty-position test).
    fn ensure_item_focus(&mut self) {
        if self.cursor.is_none() && self.selected.is_empty() && self.item_focus.heading.is_none() {
            if self.grouping.groups.is_empty() {
                self.cursor = self.grouping.first_visible(self.entries.len());
            } else {
                self.item_focus = crate::folder_views::flow::Focus::group(0, false);
            }
        }
    }

    fn replace_entries(
        &mut self,
        entries: Arc<Vec<Entry>>,
        groups: Arc<[Group]>,
        navigation: Navigation,
        changes: &[Change],
    ) {
        let focus = position::Bookmark::save(self.item_focus, &self.grouping, self.columns());
        self.grouping.replace(groups);
        let several = self.selected.len() > 1;
        let marks = [self.cursor, self.anchor];
        let (selected, [cursor, anchor]) =
            if matches!(navigation, Navigation::Sort | Navigation::SearchSort) {
                self.selected
                    .remap(&self.entries, &entries, marks, &self.grouping, Arc::as_ptr)
            } else {
                let renamed =
                    arrivals::renamed(changes, |path| paths::find(&self.entries, path).is_some());
                self.selected
                    .remap(&self.entries, &entries, marks, &self.grouping, |entry| {
                        let path = entry.path.as_path();
                        renamed.get(path).copied().unwrap_or(path)
                    })
            };
        // Losing an item to a filter or refresh can move the keyboard
        // outline, but must never select a replacement for a file action.
        self.cursor = cursor.or_else(|| {
            let index = self.cursor?.min(entries.len().checked_sub(1)?);
            (!self.grouping.is_hidden(index)).then_some(index)
        });
        self.anchor = anchor;
        self.selected = selected;
        // Explorer lets go of several chosen items as soon as any item leaves the folder, chosen
        // or not. One stays chosen.
        if several
            && navigation == Navigation::Refresh
            && arrivals::any_left(&self.entries, &entries, changes)
        {
            self.selected.clear();
        }
        let sorted = matches!(navigation, Navigation::Sort | Navigation::SearchSort);
        self.reveal = if std::mem::take(&mut self.refreshed) || sorted {
            // Explorer goes back to the top, and then on to what is chosen.
            self.details_scroll.scroll.set_offset(Default::default());
            self.cursor.filter(|index| self.selected.contains(index))
        } else {
            (navigation != Navigation::Refresh)
                .then_some(self.cursor)
                .flatten()
        };
        self.status_reader.cancel();
        self.cells = columns::Cells::default();
        self.has_status = self
            .source
            .has_status(self.unfiltered.as_deref().unwrap_or(&entries));
        let resolved = focus.resolve(&self.grouping, cursor, self.columns());
        self.item_focus = resolved;
        self.entries = entries;
        self.rows_revision += 1;
    }

    fn keyboard_cursor(&self) -> Option<usize> {
        self.cursor
            .or_else(|| self.grouping.first_visible(self.entries.len()))
    }

    pub(crate) fn select_marquee(
        &mut self,
        selected: BTreeSet<usize>,
        anchor: Option<usize>,
        pressed: Option<usize>,
    ) {
        self.item_focus = Default::default();
        self.selected = selected.into();
        self.anchor = anchor;
        self.cursor = pressed.or_else(|| self.keyboard_cursor());
    }

    fn select(&mut self, index: usize, ctrl: bool, shift: bool, keyboard: bool) {
        self.change_selection(
            index,
            crate::selection::Change::select(ctrl, shift, keyboard),
            keyboard,
        );
    }

    pub(crate) fn change_selection(
        &mut self,
        index: usize,
        change: crate::selection::Change,
        keyboard: bool,
    ) {
        if index >= self.entries.len() {
            return;
        }
        self.item_focus.item(keyboard);
        if self.grouping.is_hidden(index) {
            self.grouping.expand_item(index);
            self.rows_revision = self.rows_revision.wrapping_add(1);
        }
        change.apply(
            index,
            &mut self.selected,
            &mut self.cursor,
            &mut self.anchor,
            |i| !self.grouping.is_hidden(i),
        );
        if keyboard {
            self.reveal = Some(index);
        }
    }

    /// Whether a name is being typed into the file list, so a space belongs to it.
    pub(crate) fn typing_name(&self) -> bool {
        self.typed_name
            .as_ref()
            .is_some_and(|(_, last)| last.elapsed() < TYPING_PAUSE)
    }

    /// Explorer's type-to-select. Letters typed within a second of each other spell the start
    /// of a name, and the item so named from the focused one on is selected. A first letter,
    /// or the same letter typed again and again, steps to the next name starting with it,
    /// wrapping round the folder.
    fn type_to_select(&mut self, letter: char) {
        let (prefix, stepping) = type_prefix(&mut self.typed_name, letter, Instant::now());
        let count = self.entries.len();
        let start = match self.cursor {
            Some(cursor) if stepping => cursor + 1,
            Some(cursor) => cursor,
            None => 0,
        };
        let found = (0..count)
            .map(|offset| (start + offset) % count)
            .find(|&index| {
                !self.grouping.is_hidden(index)
                    && matches_name(
                        &self.entries[index].display_name(self.show_file_extensions),
                        &prefix,
                    )
            });
        if let Some(index) = found {
            self.select(index, false, false, true);
        }
    }

    pub(crate) fn selection_files(&self) -> bool {
        !self.selection_in_archive()
            && !self.selected.is_empty()
            && !self.selected.contains_directory(&self.entries)
            && self.selection_rights().is_none()
    }

    pub(crate) fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected
            .iter()
            .map(|&index| self.entries[index].path.clone())
            .collect()
    }

    pub(crate) fn active_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.page
            .as_ref()
            .map_or_else(|| self.selected_paths(), |page| page.selected_paths(cx))
    }

    pub(crate) fn active_selection<'a>(&'a self, cx: &'a App) -> &'a Selected {
        self.page
            .as_ref()
            .map_or(&self.selected, |page| page.selection(cx))
    }

    pub(crate) fn home_removal(&self, cx: &App) -> Option<crate::home::Removal> {
        match &self.page {
            Some(Page::Home(home)) => home.read(cx).removal(),
            _ => None,
        }
    }

    fn create_new(&mut self, kind: NewType, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = self.new_destination().map(Path::to_owned) else {
            return;
        };
        // A folder here would not be a library.
        let kind = if self.in_libraries() {
            NewType::Library
        } else {
            kind
        };
        window.focus(&self.list_focus, cx);
        self.run_shell(Request::NewItem { parent, kind }, window, cx);
    }

    pub(crate) fn run_shell(&mut self, request: Request, window: &Window, cx: &mut Context<Self>) {
        self.run_shell_following(request, None, owner_hwnd(window), cx);
    }

    fn run_shell_following(
        &mut self,
        request: Request,
        next: Option<PathBuf>,
        owner: Option<isize>,
        cx: &mut Context<Self>,
    ) {
        let task = work::Task::of(&request);
        if self.operations.touch(&task.sources) {
            return;
        }
        let mut affected = Vec::new();
        match &request {
            Request::Open(_)
            | Request::Archive { .. }
            | Request::NewItem { .. }
            | Request::PasteInto(_)
            | Request::PasteLinks(_)
            | Request::Rename { .. } => {}
            Request::CopyToClipboard(paths)
            | Request::CutToClipboard(paths)
            | Request::Delete(paths, _)
            | Request::Transfer { paths, .. } => {
                if paths.is_empty() {
                    return;
                }
            }
        }
        match &request {
            Request::Rename { paths, .. } => {
                affected.extend(
                    paths
                        .iter()
                        .filter_map(|p| p.parent())
                        .collect::<HashSet<_>>()
                        .into_iter()
                        .map(Path::to_path_buf),
                );
            }
            Request::NewItem { parent, .. } => {
                affected.push(parent.clone());
            }
            Request::PasteInto(destination) | Request::PasteLinks(destination) => {
                affected.push(destination.clone())
            }
            Request::Delete(paths, _) => {
                affected.extend(
                    paths
                        .iter()
                        .filter_map(|path| path.parent().map(Path::to_path_buf)),
                );
            }
            Request::Transfer {
                paths,
                destination,
                mode,
            } => {
                if *mode != shell::TransferMode::Open {
                    affected.push(destination.clone());
                }
                if *mode == shell::TransferMode::Move {
                    affected.extend(
                        paths
                            .iter()
                            .filter_map(|path| path.parent().map(Path::to_path_buf)),
                    );
                }
            }
            Request::Open(_)
            | Request::Archive { .. }
            | Request::CopyToClipboard(_)
            | Request::CutToClipboard(_) => {}
        }
        let edit_created = next.is_some() || matches!(request, Request::NewItem { .. });
        // Explorer selects what came of it, unless something else was chosen meanwhile.
        let chosen = (!edit_created).then(|| self.selected_paths());
        let renaming = match &request {
            Request::Rename { paths, .. } => paths.clone(),
            _ => Vec::new(),
        };
        let renamed = Arc::<std::sync::Mutex<Vec<Change>>>::default();
        self.run_operation(
            Operation {
                task,
                affected,
                edit_created,
                chosen,
                pins_change: false,
                renamed: renamed.clone(),
            },
            move || {
                let result = shell::execute(request, owner);
                if let Ok(names) = &result
                    && names.len() == renaming.len()
                {
                    let pairs = renaming.into_iter().zip(names.iter().cloned());
                    renamed
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .extend(pairs.map(|(old, new)| Change::Renamed(old, new)));
                }
                match (next, result) {
                    // Tab goes on to the next name, also when Windows' question about this one
                    // was answered with No.
                    (Some(target), Ok(_)) => Ok(vec![target]),
                    (Some(target), Err(error)) if error.is_empty() => Ok(vec![target]),
                    (_, result) => result,
                }
            },
            cx,
        );
    }

    pub(crate) fn history<'a>(&self, cx: &'a App) -> &'a shell::commands::History {
        &self.catalog.read(cx).history
    }

    pub(crate) fn can_archive(&self, cx: &App) -> bool {
        if self.selection_in_archive() || self.editor.is_some() {
            return false;
        }
        match &self.page {
            Some(Page::RecycleBin(_)) => false,
            Some(page @ Page::Linux(_)) => page.can_dispatch(&Command::Copy, cx),
            Some(page) => {
                page.can_dispatch(&Command::CopyPath, cx)
                    && page
                        .selected_item(cx)
                        .is_none_or(|item| item.path.parent().is_some())
            }
            None => {
                !self.selected.is_empty() && self.selection_rights().is_none_or(Rights::is_file)
            }
        }
    }

    /// A navigation-pane popup acts on its own target even if the active
    /// folder has a selection. A new item is revealed in that target.
    pub(crate) fn run_at(
        &mut self,
        command: Command,
        target: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.is_some() {
            return;
        }
        if matches!(command, Command::Properties) {
            self.run_native(NativeRequest::Properties(target), window, cx);
            cx.notify();
            return;
        }
        if !target.is_absolute() {
            return;
        }
        match command {
            Command::NewItem(kind) => {
                if self.cwd != target || self.search.is_some() {
                    self.navigate(target.clone(), Navigation::Visit, window, cx);
                }
                self.run_shell(
                    Request::NewItem {
                        parent: target,
                        kind,
                    },
                    window,
                    cx,
                );
            }
            Command::NewShortcut => self.run_native(NativeRequest::NewShortcut(target), window, cx),
            Command::System(action) if !action.history() => {
                self.run_system_target(action, Some(target), None, window, cx)
            }
            Command::CopyPath => {
                self.run_native(NativeRequest::CopyPaths(vec![target]), window, cx)
            }
            Command::Copy | Command::Paste => {
                self.cut_paths.clear();
                let request = if matches!(command, Command::Paste) {
                    Request::PasteInto(target)
                } else {
                    Request::CopyToClipboard(vec![target])
                };
                self.run_shell(request, window, cx);
            }
            _ => return,
        }
        cx.notify();
    }

    fn run_system(&mut self, action: ShellCommand, window: &Window, cx: &mut Context<Self>) {
        let root = (action == ShellCommand::Extract)
            .then(|| self.source.archive().map(Path::to_owned))
            .flatten();
        let expected = self.history(cx).description(action).map(str::to_owned);
        self.run_system_target(action, root, expected, window, cx);
    }

    fn run_system_target(
        &mut self,
        action: ShellCommand,
        target: Option<PathBuf>,
        expected: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.is_some() || action.history() && self.operations.settling() {
            return;
        }
        if let Some(Page::RecycleBin(page)) = &self.page
            && target.is_none()
            && !action.history()
        {
            page.update(cx, |page, cx| page.run(action, window, cx));
            return;
        }
        let mut affected = Vec::new();
        let paths = if action.history() {
            affected.push(self.cwd.clone());
            Vec::new()
        } else {
            let paths = if let Some(target) = target {
                vec![target]
            } else {
                if !self.can_archive(cx) {
                    return;
                }
                self.active_paths(cx)
            };
            if action != ShellCommand::Phone
                && let Some(parent) = paths.first().and_then(|path| path.parent())
            {
                affected.push(parent.to_owned());
            }
            paths
        };
        let owner = owner_hwnd(window);
        // Explorer selects a new archive and lets it be named.
        let chosen = paths.clone();
        self.run_operation(
            Operation {
                task: work::Task::brief(action.history()),
                affected,
                edit_created: true,
                chosen: Some(chosen),
                pins_change: false,
                renamed: Arc::default(),
            },
            move || {
                let _apartment = shell::Apartment::ole()?;
                let archives = shell::commands::Archives::beside(&paths, action);
                action.execute(&paths, expected.as_deref(), owner)?;
                let made = archives.and_then(shell::commands::Archives::added);
                Ok(made.into_iter().collect())
            },
            cx,
        );
    }

    pub(crate) fn run_native(
        &mut self,
        request: NativeRequest,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // A pin changes the navigation pane, so it is read again once the Shell has the pin.
        let pins_change = matches!(
            request,
            NativeRequest::PinToQuickAccess(_)
                | NativeRequest::PinBetween(..)
                | NativeRequest::UnpinFromQuickAccess(_)
                | NativeRequest::RemoveFromQuickAccess(_)
                | NativeRequest::PinFolders(..)
                | NativeRequest::Favorite(_)
                | NativeRequest::RemoveFromHome(..)
        );
        let affected = match &request {
            NativeRequest::Picture(paths, action)
                if *action != native_actions::PictureAction::Wallpaper =>
            {
                paths
                    .first()
                    .and_then(|path| path.parent())
                    .map(Path::to_path_buf)
                    .into_iter()
                    .collect()
            }
            NativeRequest::NewShortcut(folder) => vec![folder.clone()],
            NativeRequest::Verb(_, verb) if verb == "delete" => vec![self.cwd.clone()],
            _ => Vec::new(),
        };
        let owner = owner_hwnd(window);
        self.run_operation(
            Operation {
                task: work::Task::brief(request.uses_clipboard()),
                affected,
                edit_created: false,
                chosen: None,
                pins_change,
                renamed: Arc::default(),
            },
            move || native_actions::execute(request, owner).map(|_| Vec::new()),
            cx,
        );
    }

    /// Whether the folder being read has taken long enough to be worth saying so. A local folder
    /// answers within a frame or two, and a line that appears for one frame and then goes is a
    /// placeholder rather than a state; a slow folder or a search is worth a word.
    pub(crate) fn reading_slowly(&self) -> bool {
        self.listing
            .as_ref()
            .is_some_and(|load| load.started.elapsed() >= std::time::Duration::from_millis(400))
    }

    /// The name of the folder kept in sync that this one is in, such as OneDrive.
    pub(crate) fn synced_root(&self, path: &Path) -> Option<&str> {
        self.locations
            .iter()
            .filter(|location| location.section == listing::Section::Tree)
            .find(|location| {
                !same_path(&location.path, path) && listing::paths::within(path, &location.path)
            })
            .map(|location| location.label.as_str())
    }

    pub(crate) fn pinned(&self, path: &Path) -> bool {
        self.locations.iter().any(|location| {
            location.section == listing::Section::QuickAccess { pinned: true }
                && same_path(&location.path, path)
        })
    }

    fn run_operation(
        &mut self,
        operation: Operation,
        work: impl FnOnce() -> Result<Vec<PathBuf>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Operation {
            task,
            affected,
            edit_created,
            chosen,
            pins_change,
            renamed,
        } = operation;

        let catalog = self.catalog.clone();
        let task = self.operations.start(task);
        self.error = None;
        cx.spawn(async move |this, cx| {
            let result = on_worker("rsexplorer-shell", work)
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            if !affected.is_empty() {
                catalog.update(cx, |state, cx| state.refresh_history(cx));
            }
            if pins_change && result.is_ok() {
                catalog.update(cx, |state, cx| state.refresh(true, cx));
            }
            let _ = this.update(cx, |app, cx| {
                let mut renamed = renamed.lock().unwrap_or_else(|error| error.into_inner());
                app.operations.renamed(&renamed);
                app.operations.finish(task);
                app.changes.append(&mut renamed);
                drop(renamed);
                match result {
                    Ok(created) => {
                        if let Some(path) = created.first()
                            && (app.search.is_some()
                                || path.parent().is_some_and(|p| {
                                    paths::looks_same(p, &app.cwd)
                                        || app
                                            .source
                                            .roots()
                                            .iter()
                                            .any(|root| paths::looks_same(root, p))
                                        || app.listing.as_ref().is_some_and(|listing| {
                                            paths::looks_same(p, &listing.path)
                                        })
                                }))
                        {
                            let naming = matches!(app.pending_selection, Some((_, true)));
                            let stayed = chosen.is_none_or(|paths| paths == app.selected_paths());
                            if stayed && (edit_created || !naming) {
                                app.pending_selection = Some((created, edit_created));
                            }
                        }
                    }
                    // Nothing to say: the user cancelled.
                    Err(error) if error.is_empty() => {}
                    Err(error) => app.error = Some(error),
                }
                // A failed or cancelled multi-item operation may have changed some items.
                app.refresh_mutated_directories(&affected, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_mutated_directories(&mut self, directories: &[PathBuf], cx: &mut Context<Self>) {
        if let Some(page) = self.source_page()
            && !directories.is_empty()
        {
            page.refresh(cx);
        }
        for path in directories.iter().collect::<HashSet<_>>() {
            self.places.update(cx, |tree, cx| tree.refresh(path, cx));
        }
        let root_changed = self
            .source
            .roots()
            .iter()
            .any(|root| directories.iter().any(|path| paths::within(path, root)));
        let current_affected =
            root_changed || directories.iter().any(|path| same_path(path, &self.cwd));
        self.directory_dirty |= current_affected;
        if let Some(search) = self.search.as_mut()
            && (root_changed
                || !directories.is_empty() && search.source_page.is_some()
                || directories
                    .iter()
                    .any(|path| paths::within(path, &self.cwd)))
        {
            search.dirty = true;
        }
        let listing_affected = self.listing.as_ref().is_some_and(|load| {
            if load.navigation.is_search() {
                self.search.as_ref().is_some_and(|search| search.dirty)
            } else {
                directories.iter().any(|path| same_path(path, &load.path))
            }
        });
        if listing_affected {
            self.restart_listing(cx);
        } else if self.listing.is_none() {
            self.refresh_if_dirty(cx);
        }
    }
}
