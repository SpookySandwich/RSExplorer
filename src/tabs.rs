//! A window owns its tab identities, live panes, and restorable paths. The
//! tab strip, caption controls, and context menu all act on this one model.

use crate::locale::{Text, tr, trf};
mod carry;
mod chrome;
mod flyout;
mod strip;

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use gpui::{
    Action, App, AppContext, Context, Entity, EntityId, FocusHandle, InteractiveElement,
    IntoElement, KeyBinding, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, Render,
    Reservation, SharedString, Styled, Subscription, Window, WindowControlArea, canvas, div, rgb,
};

use crate::{
    app::{PaneSize, RSExplorer},
    fluent::Theme,
    folder_views::FolderView,
    listing::roots::Root,
    prefs::{self, DisplaySettings, Preferences},
    tab_view::{Part, TabView},
    volumes::Volumes,
    windows_ui,
};
use carry::{Carry, Guest};
use flyout::TabMenu;
use strip::Strip;

pub(crate) use strip::whole_height as strip_height;

pub(crate) const TOP_HEIGHT: f32 = strip::HEIGHT + crate::view::TOOLBAR_HEIGHT;

#[derive(Action, Clone, Debug, PartialEq)]
#[action(namespace = rsexplorer, no_json, no_register)]
pub(crate) struct OpenInTab(pub PathBuf);

/// Closes the tab in view, and the window with its last one.
#[derive(Action, Clone, Debug, PartialEq)]
#[action(namespace = rsexplorer, no_json, no_register)]
pub(crate) struct CloseTab;

#[derive(Action, Clone, Debug, PartialEq)]
#[action(namespace = rsexplorer, no_json, no_register)]
pub(crate) struct OpenSettings;

#[derive(Action, Clone, Debug, PartialEq)]
#[action(namespace = rsexplorer, no_json, no_register)]
enum TabShortcut {
    New,
    NewWindow,
    Close,
    Next,
    Previous,
    Number(usize),
    Traverse(bool),
    CyclePane(bool),
    Commands,
    FullScreen,
}

/// Frame commands remain available with focus on a tab, the address
/// field, the search field, or any content pane. A modal menu and the
/// inline rename editor each own their key sequence until dismissed.
/// Navigation pickers keep the arrow keys but allow frame shortcuts.
pub(crate) const BROWSING: Option<&str> = Some(
    "((RSExplorerWorkspace && !RSExplorerFlyout) || RSExplorerNavigationMenu) && !RSExplorerEditor && !RSExplorerContextMenu && !RSExplorerTabMenu && !RSExplorerTextMenu",
);
pub(crate) fn bind_keys(cx: &mut App) {
    const OUTSIDE_FOLDER: Option<&str> =
        Some("RSExplorerWorkspace && !RSExplorer && !RSExplorerTabMenu");
    cx.bind_keys([
        KeyBinding::new("f6", TabShortcut::CyclePane(false), BROWSING),
        KeyBinding::new("alt", TabShortcut::Commands, BROWSING),
        KeyBinding::new("f10", TabShortcut::Commands, BROWSING),
        KeyBinding::new("f11", TabShortcut::FullScreen, BROWSING),
        KeyBinding::new(
            "escape",
            TabShortcut::Commands,
            Some("RSExplorerCommands && !RSExplorerFlyout"),
        ),
        KeyBinding::new("shift-f6", TabShortcut::CyclePane(true), BROWSING),
        KeyBinding::new("ctrl-t", TabShortcut::New, BROWSING),
        KeyBinding::new("ctrl-n", TabShortcut::NewWindow, BROWSING),
        KeyBinding::new("ctrl-w", TabShortcut::Close, BROWSING),
        KeyBinding::new("ctrl-f4", TabShortcut::Close, BROWSING),
        KeyBinding::new("ctrl-tab", TabShortcut::Next, BROWSING),
        KeyBinding::new("ctrl-shift-tab", TabShortcut::Previous, BROWSING),
        KeyBinding::new("tab", TabShortcut::Traverse(false), OUTSIDE_FOLDER),
        KeyBinding::new("shift-tab", TabShortcut::Traverse(true), OUTSIDE_FOLDER),
    ]);
    cx.bind_keys(
        [
            "ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8",
            "ctrl-9",
        ]
        .into_iter()
        .enumerate()
        .map(|(index, key)| crate::numeric_binding(cx, key, TabShortcut::Number(index), BROWSING))
        .collect::<Vec<_>>(),
    );
}

struct FolderTab {
    pane: Entity<RSExplorer>,
    location: FolderLocation,
    observed_query: (SharedString, bool),
    busy: bool,
    magnified: bool,
    folder_view: FolderView,
    _observation: Subscription,
}

/// The tab can show an opening location before it becomes a valid drop
/// target. A temporary fallback must not overwrite a restored location.
#[derive(Default)]
struct FolderLocation {
    path: PathBuf,
    committed: bool,
    restored: Option<PathBuf>,
}

impl FolderLocation {
    fn observe(&mut self, pane: &RSExplorer) -> bool {
        let committed = pane.committed_directory();
        let path = committed
            .or_else(|| pane.loading_path())
            .unwrap_or(&pane.cwd);
        self.update(
            path,
            committed.is_some(),
            pane.has_committed_user_navigation(),
        )
    }

    fn update(&mut self, path: &Path, committed: bool, user_committed: bool) -> bool {
        // Pane notifications also include ordinary selection and scrolling.
        // Reuse the path buffer and copy only when the location changes.
        let moved = self.path.as_os_str() != path.as_os_str();
        if moved {
            path.clone_into(&mut self.path);
        }
        let changed = moved || self.committed != committed;
        self.committed = committed;
        if committed
            && self
                .restored
                .as_deref()
                .is_some_and(|target| target == path || user_committed)
        {
            self.restored = None;
            return true;
        }
        changed
    }

    fn open_path(&self) -> Option<&Path> {
        self.committed.then_some(self.path.as_path())
    }

    fn session_path(&self) -> Option<&Path> {
        self.restored.as_deref().or_else(|| self.open_path())
    }
}

/// Special places and folders share one navigation history and one pane. A saved
/// background tab needs only a path and its stable identity until it is selected.
/// In particular, restoring a window need not start a watcher or enumerate a slow
/// share for every saved location before the user has even seen the active tab.
enum Tab {
    Folder(FolderTab),
    Saved {
        path: PathBuf,
        slot: Reservation<RSExplorer>,
    },
}

impl Tab {
    fn id(&self) -> EntityId {
        match self {
            Self::Folder(tab) => tab.pane.entity_id(),
            Self::Saved { slot, .. } => slot.entity_id(),
        }
    }

    fn path(&self) -> &Path {
        match self {
            Self::Folder(tab) => &tab.location.path,
            Self::Saved { path, .. } => path,
        }
    }

    fn session_path(&self) -> Option<&Path> {
        match self {
            Self::Folder(tab) => tab.location.session_path(),
            Self::Saved { path, .. } => Some(path),
        }
    }

    fn is_settings(&self) -> bool {
        self.path() == Path::new(crate::settings_page::LOCATION)
    }

    fn title(&self, volumes: &Volumes, cx: &App) -> SharedString {
        if self.is_settings() {
            return tr(Text::RSExplorerSettings).into();
        }
        if let Self::Folder(tab) = self {
            let pane = tab.pane.read(cx);
            let typed = pane.search_input.read(cx).value();
            let query = typed.trim();
            if !query.is_empty() {
                let scope = pane
                    .source_page()
                    .map_or_else(|| pane.place_name(&pane.cwd, volumes), |page| page.title());
                return if pane.search_query().is_some() {
                    format!("{query} - {}", trf(Text::SearchResultsIn, &[&scope])).into()
                } else {
                    format!("{query} - {scope}").into()
                };
            }
            if let Some(page) = &pane.page {
                return page.title();
            }
            return pane.place_name(self.path(), volumes);
        }
        if self.path() == Path::new(crate::places_tree::THIS_PC_PLACE) {
            return tr(Text::ThisPc).into();
        }
        volumes.place_name(self.path())
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Self::Folder(tab) = self {
            let pane = tab.pane.read(cx);
            let focus = pane.editor.as_ref().map_or_else(
                || pane.focus_handle(cx),
                |editor| editor.input.read(cx).focus_handle(),
            );
            window.focus(&focus, cx);
        }
    }
}

impl DisplaySettings {
    fn apply(self, pane: &Entity<RSExplorer>, cx: &mut Context<Workspace>) {
        pane.update(cx, |pane, cx| {
            if pane.is_settings() {
                return;
            }
            pane.set_layout(self.layout, cx);
            pane.set_display_settings(self.sort, self.show_hidden, self.show_file_extensions, cx);
            pane.set_folder_view(self.folder_view, cx);
        });
    }
}

enum Session {
    Disabled,
    /// Explicit shell opens inherit view preferences but never replace the
    /// list of tabs belonging to the user's normal session.
    DisplayOnly,
    Ready {
        paths: Vec<PathBuf>,
        active: usize,
    },
}

pub(crate) struct Workspace {
    tabs: Vec<Tab>,
    active: usize,
    focus: FocusHandle,
    tab_view: TabView,
    focus_after_mount: bool,
    welcome: bool,
    strip: Strip,
    scroll: f32,
    scroll_frame: Option<Instant>,
    reveal_active: bool,
    hovered_tab: Option<EntityId>,
    hovered_close: Option<EntityId>,
    hovered_caption: Option<WindowControlArea>,
    display: DisplaySettings,
    session: Session,
    window_title: SharedString,
    /// The menu a right press on a tab opened, until it is dismissed or a row is chosen.
    tab_menu: Option<TabMenu>,
    /// The tabs whose menu was open before.
    tab_menus_seen: std::collections::HashSet<EntityId>,
    /// The tab a press holds, until the button comes up.
    tab_drag: Option<Carry>,
    /// A tab of another window that is held over the strip.
    guest: Option<Guest>,
    top_edge: crate::auto_hide::TopEdge,
}

impl Workspace {
    /// Choose the real initial pane before the first draw. A throwaway Home
    /// pane would enumerate Quick access and Recent, then disappear as soon as
    /// the saved path became known.
    pub(crate) fn new(
        initial: Option<PathBuf>,
        mut preferences: Option<Preferences>,
        restore_session: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        prefs::folders::install(preferences.as_mut(), cx);
        let display = match &preferences {
            Some(prefs) => DisplaySettings::from(prefs),
            None => DisplaySettings::from(&Preferences::default()),
        };
        let session = match preferences {
            Some(prefs) if restore_session && initial.is_none() => Session::Ready {
                active: prefs.active_tab.min(prefs.tabs.len().saturating_sub(1)),
                paths: prefs.tabs,
            },
            Some(_) => Session::DisplayOnly,
            None => Session::Disabled,
        };
        let mut workspace = Self::empty(display, session, cx);
        workspace.welcome = prefs::take_welcome(matches!(workspace.session, Session::Ready { .. }));
        if let Session::Ready { paths, active } = &workspace.session
            && !paths.is_empty()
        {
            workspace.tabs = paths
                .iter()
                .map(|path| Tab::Saved {
                    path: path.clone(),
                    slot: cx.reserve_entity(),
                })
                .collect();
            workspace.mount(*active, cx);
        } else {
            workspace
                .tabs
                .push(Tab::Folder(workspace.folder_tab(initial, display, cx)));
        }
        workspace.persist_tabs();
        workspace
    }

    fn with_tab(tab: FolderTab, display: DisplaySettings, cx: &mut Context<Self>) -> Self {
        let mut workspace = Self::empty(display, Session::DisplayOnly, cx);
        workspace.tabs.push(Tab::Folder(tab));
        workspace
    }

    fn empty(display: DisplaySettings, session: Session, cx: &mut Context<Self>) -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            focus: cx.focus_handle().tab_stop(false),
            tab_view: TabView::new(cx),
            focus_after_mount: false,
            welcome: false,
            strip: Strip::new(0., 1, 1.),
            scroll: 0.,
            scroll_frame: None,
            reveal_active: true,
            hovered_tab: None,
            hovered_close: None,
            hovered_caption: None,
            display,
            session,
            window_title: SharedString::default(),
            tab_menu: None,
            tab_menus_seen: Default::default(),
            tab_drag: None,
            guest: None,
            top_edge: Default::default(),
        }
    }

    /// The folder of a window opened from another one is where Windows has it on the desktop.
    pub(crate) fn begin_at_place(&self, cx: &mut Context<Self>) {
        if let Tab::Folder(tab) = &self.tabs[self.active] {
            tab.pane.update(cx, |pane, _| pane.begin_at_place());
        }
    }

    pub(crate) fn reveal_on_load(&self, path: PathBuf, cx: &mut Context<Self>) {
        if let Tab::Folder(tab) = &self.tabs[self.active] {
            tab.pane.update(cx, |pane, _| pane.reveal_on_load(path));
        }
    }

    /// Before the first picture of a window, after everything the tab was told about its folder.
    pub(crate) fn land_early(&mut self, cx: &mut Context<Self>) {
        let Some(Tab::Folder(tab)) = self.tabs.get(self.active) else {
            return;
        };
        let pane = tab.pane.clone();
        if pane.update(cx, |pane, cx| pane.land_early(cx)) {
            self.folder_changed(pane, cx);
        }
    }

    fn pane_size(&self, cx: &App) -> Option<PaneSize> {
        let Tab::Folder(tab) = self.tabs.get(self.active)? else {
            return None;
        };
        tab.pane.read(cx).pane_size()
    }

    fn folder_tab(
        &self,
        initial: Option<PathBuf>,
        display: DisplaySettings,
        cx: &mut Context<Self>,
    ) -> FolderTab {
        let size = self.pane_size(cx);
        let pane = cx.new(|cx| RSExplorer::new(initial, display, size, cx));
        Self::attach(pane, display, None, cx)
    }

    fn attach(
        pane: Entity<RSExplorer>,
        display: DisplaySettings,
        restored: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> FolderTab {
        display.apply(&pane, cx);
        let mut location = FolderLocation {
            restored,
            ..Default::default()
        };
        location.observe(pane.read(cx));
        let observed_query = (
            pane.read(cx).search_input.read(cx).value(),
            pane.read(cx).search_query().is_some(),
        );
        let busy = pane.read(cx).busy();
        let magnified = pane.read(cx).magnified();
        let observation = cx.observe(&pane, Self::folder_changed);
        FolderTab {
            pane,
            location,
            observed_query,
            busy,
            magnified,
            folder_view: display.folder_view,
            _observation: observation,
        }
    }

    fn mount(&mut self, index: usize, cx: &mut Context<Self>) {
        if index != self.active
            && let Some(Tab::Folder(tab)) = self.tabs.get(self.active)
        {
            let preview = tab.pane.read(cx).preview.clone();
            let details = tab.pane.read(cx).details.clone();
            preview.update(cx, |preview, cx| preview.suspend(cx));
            details.update(cx, |details, _| details.suspend());
        }
        if matches!(self.tabs[index], Tab::Saved { .. }) {
            let size = self.pane_size(cx);
            let Tab::Saved { path, slot } = self.tabs.remove(index) else {
                unreachable!()
            };
            let pane = cx.insert_entity(slot, |cx| {
                RSExplorer::new(Some(path.clone()), self.display, size, cx)
            });
            pane.update(cx, |pane, _| pane.begin_at_place());
            let tab = Self::attach(pane, self.display, Some(path), cx);
            self.tabs.insert(index, Tab::Folder(tab));
            self.active = index;
            return;
        }
        self.active = index;
        if let Tab::Folder(tab) = &self.tabs[index] {
            // Sort and view mode belong to each folder. The pane layout and
            // visibility preferences follow the user across the window.
            let pane = tab.pane.read(cx);
            if pane.is_settings() {
                return;
            }
            self.display.sort = pane.sort;
            self.display.folder_view = pane.folder_view;
            self.display.apply(&tab.pane, cx);
        }
    }

    fn folder_changed(&mut self, pane: Entity<RSExplorer>, cx: &mut Context<Self>) {
        let is_active = pane.entity_id() == self.tabs[self.active].id();
        let Some(Tab::Folder(tab)) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id() == pane.entity_id())
        else {
            return;
        };
        let pane = pane.read(cx);
        let view_changed = tab.folder_view != pane.folder_view;
        tab.folder_view = pane.folder_view;
        // Searching a namespace and clearing the search both keep the
        // committed path. Refresh its tab and window caption independently.
        let query = (
            pane.search_input.read(cx).value(),
            pane.search_query().is_some(),
        );
        let query_changed = tab.observed_query != query;
        if query_changed {
            tab.observed_query = query;
        }
        let busy = (pane.busy(), pane.magnified());
        let busy_changed = std::mem::replace(&mut tab.busy, busy.0) != busy.0
            || std::mem::replace(&mut tab.magnified, busy.1) != busy.1;
        let location_changed = tab.location.observe(pane);
        if is_active && !pane.is_settings() {
            self.observe_display_settings(pane, view_changed);
        }
        if location_changed {
            self.persist_tabs();
        }
        if location_changed || query_changed || busy_changed {
            cx.notify();
        }
    }

    fn observe_display_settings(&mut self, pane: &RSExplorer, view_changed: bool) {
        let layout_changed = self.display.layout != pane.layout;
        let hidden_changed = self.display.show_hidden != pane.show_hidden;
        let extensions_changed = self.display.show_file_extensions != pane.show_file_extensions;
        self.display.layout = pane.layout;
        self.display.sort = pane.sort;
        self.display.show_hidden = pane.show_hidden;
        self.display.show_file_extensions = pane.show_file_extensions;
        if view_changed {
            self.display.folder_view = pane.folder_view;
        }
        if matches!(self.session, Session::Disabled) {
            return;
        }
        if layout_changed {
            prefs::save_layout(self.display.layout);
        }
        if hidden_changed {
            prefs::save_show_hidden(self.display.show_hidden);
        }
        if extensions_changed {
            prefs::save_show_file_extensions(self.display.show_file_extensions);
        }
    }

    fn persist_tabs(&mut self) {
        let Session::Ready { paths, active } = &mut self.session else {
            return;
        };
        if let Some((current_paths, current_active)) = session_tabs(&self.tabs, self.active)
            && (*paths != current_paths || *active != current_active)
        {
            prefs::save_tabs(current_paths.clone(), current_active);
            *paths = current_paths;
            *active = current_active;
        }
    }

    /// Where the trail of a tab begins.
    fn root(&self, index: usize, cx: &App) -> Option<Root> {
        match &self.tabs[index] {
            Tab::Folder(tab) => tab.pane.read(cx).root().cloned(),
            Tab::Saved { .. } => None,
        }
    }

    fn insert_folder(
        &mut self,
        index: usize,
        path: Option<PathBuf>,
        root: Option<Root>,
        display: DisplaySettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.folder_tab(path, display, cx);
        pane.pane.update(cx, |pane, _| pane.begin_at(root));
        self.insert_tab(index, Tab::Folder(pane), window, cx);
    }

    fn insert_tab(&mut self, index: usize, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let index = index.min(self.tabs.len());
        self.tabs.insert(index, tab);
        // The tab formerly occupying this index just moved right. Comparing the
        // new index to the old one would leave focus on the hidden pane.
        if index <= self.active {
            self.active += 1;
        }
        self.select(index, window, cx);
    }

    fn open_folder(&mut self, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let root = match (&self.tabs[self.active], &path) {
            (Tab::Folder(tab), Some(path)) => tab.pane.read(cx).root_of_opened(path),
            _ => None,
        };
        self.insert_folder(self.tabs.len(), path, root, self.display, window, cx);
    }

    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_folder(None, window, cx);
    }

    fn new_window(&mut self, window: &Window, cx: &mut Context<Self>) {
        let initial = Some(self.tabs[self.active].path().to_owned());
        let root = self.root(self.active, cx);
        let display = self.display_for(self.active, cx);
        if let Some(path) = &initial {
            let size = self.pane_size(cx);
            crate::app::prepare_place(path, display.show_hidden, size, cx);
        }
        let error = windows_ui::build_window(cx, true, Some(window), |cx| {
            let tab = self.folder_tab(initial, display, cx);
            tab.pane.update(cx, |pane, _| pane.begin_at(root));
            Self::with_tab(tab, display, cx)
        })
        .err();
        if let Some(error) = error {
            windows_ui::report_error(window, self.window_title.clone(), error.to_string(), cx);
        }
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        if index == self.active {
            self.scroll_by(self.strip.reveal(index, self.scroll) - self.scroll, cx);
            return;
        }
        self.mount(index, cx);
        window.focus(&self.focus, cx);
        self.focus_after_mount = true;
        self.tabs_changed(cx);
    }

    // Track releases at window level. After the pointer leaves the strip its
    // hitbox can no longer receive movement or a release, even with capture.
    fn drag_events(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workspace = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                if window.is_fullscreen() {
                    let edge = workspace.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase.capture() && event.pressed_button.is_none() {
                            let _ = edge.update(cx, |view, cx| {
                                if view
                                    .top_edge
                                    .track(Some(event.position.y.into()), TOP_HEIGHT)
                                {
                                    cx.notify();
                                }
                            });
                        }
                    });
                    let edge = workspace.clone();
                    window.on_mouse_event(move |_: &gpui::MouseExitEvent, phase, _, cx| {
                        if phase.capture() {
                            let _ = edge.update(cx, |view, cx| {
                                if view.top_edge.track(None, TOP_HEIGHT) {
                                    cx.notify();
                                }
                            });
                        }
                    });
                }
                let on_move = workspace.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if !phase.capture() {
                        return;
                    }
                    let Some(view) = on_move.upgrade() else {
                        return;
                    };
                    if view.read(cx).tab_drag.is_none() {
                        return;
                    }
                    view.update(cx, |workspace, cx| {
                        if event.pressed_button != Some(MouseButton::Left) {
                            workspace.cancel_tab_drag(cx);
                        } else if workspace.carry_tab(event.position, window, cx) {
                            // The file list and close buttons must not take the
                            // pointer while it is carrying a tab.
                            cx.stop_propagation();
                        }
                    });
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if !phase.capture() || event.button != MouseButton::Left {
                        return;
                    }
                    let Some(view) = workspace.upgrade() else {
                        return;
                    };
                    if view.read(cx).tab_drag.is_none() {
                        return;
                    }
                    view.update(cx, |workspace, cx| {
                        if workspace.drop_tab(event.position, window, cx) {
                            cx.stop_propagation();
                        }
                    });
                });
            },
        )
        .absolute()
    }

    fn scroll_by(&mut self, distance: f32, cx: &mut Context<Self>) {
        let scroll = (self.scroll + distance).clamp(0., self.strip.max_scroll());
        if self.scroll != scroll {
            self.scroll = scroll;
            cx.notify();
        }
    }

    fn drag_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let speed = self
            .tab_drag
            .as_ref()
            .map_or(0., |carry| carry.tab.scroll_speed(self.strip, self.scroll));
        if speed == 0. {
            self.scroll_frame = None;
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.scroll_frame.replace(now) {
            // Do not jump across several tabs after a long frame.
            let elapsed = now.duration_since(last).as_secs_f32().min(0.05);
            self.scroll = (self.scroll + speed * elapsed).clamp(0., self.strip.max_scroll());
        }
        window.request_animation_frame();
        cx.on_next_frame(window, |workspace, _, cx| {
            if workspace.tab_drag.is_some() {
                cx.notify();
            }
        });
    }

    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // Explorer closes the window along with its last tab.
        if self.tabs.len() == 1 {
            window.remove_window();
            return;
        }
        let previous_active = self.active;
        self.remove_tab(index, cx);
        if index != previous_active && self.tab_view.scope.contains_focused(window, cx) {
            window.focus(&self.tab_view.selected, cx);
        } else if index == previous_active {
            window.focus(&self.focus, cx);
            self.focus_after_mount = true;
        }
        self.tabs_changed(cx);
    }

    fn display_for(&self, index: usize, cx: &App) -> DisplaySettings {
        let mut display = self.display;
        if let Tab::Folder(tab) = &self.tabs[index] {
            let pane = tab.pane.read(cx);
            if pane.is_settings() {
                return display;
            }
            display.folder_view = pane.folder_view;
            display.sort = pane.sort;
        }
        display
    }

    fn remove_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.tabs.remove(index);
        if index == self.active {
            self.mount(after_closing(index), cx);
        } else if index < self.active {
            self.active -= 1;
        }
    }

    fn tabs_changed(&mut self, cx: &mut Context<Self>) {
        self.tab_drag = None;
        self.reveal_active = true;
        self.persist_tabs();
        cx.notify();
    }

    fn run_shortcut(&mut self, action: &TabShortcut, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(action, TabShortcut::CyclePane(_) | TabShortcut::Traverse(_))
            && let Tab::Folder(tab) = &self.tabs[self.active]
        {
            tab.pane.update(cx, |app, _| app.list_cues = true);
        }
        match *action {
            TabShortcut::New => self.new_tab(window, cx),
            TabShortcut::NewWindow => self.new_window(window, cx),
            TabShortcut::Close => self.close(self.active, window, cx),
            TabShortcut::Next => self.select((self.active + 1) % self.tabs.len(), window, cx),
            TabShortcut::Previous => {
                let index = self.active.checked_sub(1).unwrap_or(self.tabs.len() - 1);
                self.select(index, window, cx);
            }
            TabShortcut::Number(index) => self.select(index, window, cx),
            TabShortcut::FullScreen => window.toggle_fullscreen(),
            TabShortcut::Commands => {
                if let Tab::Folder(tab) = &self.tabs[self.active] {
                    if tab.pane.read(cx).is_settings() {
                        return;
                    }
                    tab.pane.update(cx, |app, cx| {
                        app.sections.commands.toggle(
                            &self.focus,
                            &app.focus_handle(cx),
                            window,
                            cx,
                        );
                    });
                }
            }
            TabShortcut::CyclePane(backwards) => {
                if let Tab::Folder(tab) = &self.tabs[self.active] {
                    if tab.pane.read(cx).is_settings() {
                        if self.tab_view.scope.contains_focused(window, cx) {
                            self.tabs[self.active].focus(window, cx);
                        } else {
                            window.focus(&self.tab_view.selected, cx);
                        }
                        return;
                    }
                    let target = crate::view::pane_focus::target(
                        tab.pane.read(cx),
                        &self.tab_view.selected,
                        backwards,
                        window,
                        cx,
                    );
                    target.focus(window, cx);
                }
            }
            TabShortcut::Traverse(backwards) => {
                let part = self.tab_view.focused(self.active, window);
                if part.is_some_and(|part| part.index().is_some_and(|i| i != self.active))
                    && let Tab::Folder(tab) = &self.tabs[self.active]
                    && !tab.pane.read(cx).is_settings()
                {
                    // Leaving a background tab steps out of the tab view.
                    let target = crate::view::pane_focus::target(
                        tab.pane.read(cx),
                        &self.tab_view.selected,
                        backwards,
                        window,
                        cx,
                    );
                    target.focus(window, cx);
                } else if matches!(part, Some(Part::Close(_))) {
                    window.focus(
                        if backwards {
                            &self.tab_view.selected
                        } else {
                            &self.tab_view.add
                        },
                        cx,
                    );
                } else if backwards {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
            }
        }
    }

    /// Explorer's Duplicate tab puts the copy right after the tab it copies, and shows it.
    fn duplicate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.tabs[index].path().to_owned();
        self.insert_folder(
            index + 1,
            Some(path),
            self.root(index, cx),
            self.display_for(index, cx),
            window,
            cx,
        );
    }

    fn can_detach(&self, index: usize, cx: &App) -> bool {
        self.tabs.len() > 1 && self.can_leave(index, cx)
    }

    /// The new window takes the live entity, keeping history, selection, scroll,
    /// search results, and any in-flight listing. A failed open leaves it here.
    fn move_to_new_window(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_detach(index, cx) {
            return;
        }
        let display = self.display_for(index, cx);
        let pane = self.pane_to_give(index, display, cx);
        let result = windows_ui::build_window(cx, true, Some(window), |cx| {
            pane.update(cx, |pane, _| pane.detach_from_window());
            let tab = Self::attach(pane, display, None, cx);
            Self::with_tab(tab, display, cx)
        });
        if let Err(error) = result {
            windows_ui::report_error(window, self.window_title.clone(), error.to_string(), cx);
            cx.notify();
            return;
        }
        self.remove_tab(index, cx);
        window.focus(&self.focus, cx);
        self.focus_after_mount = true;
        self.tabs_changed(cx);
    }

    /// Once there is a window to browse in, Windows can ask the user to approve the search service.
    pub(crate) fn offer_search_service(&self, window: &Window) {
        if !self.welcome {
            crate::shell::search_service::offer(crate::owner_hwnd(window));
        }
    }

    pub(crate) fn start_browsing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.welcome) {
            return;
        }
        self.window_title = SharedString::default();
        self.offer_search_service(window);
        // An upgraded profile can have Settings selected before its first
        // welcome. Keep those tabs, and resume browsing in a folder.
        if self.tabs[self.active].is_settings() {
            if let Some(index) = self.tabs.iter().rposition(|tab| !tab.is_settings()) {
                self.select(index, window, cx);
            } else {
                self.new_tab(window, cx);
            }
            return;
        }
        self.focus_after_mount = true;
        window.focus(&self.focus, cx);
        cx.notify();
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        if self.welcome {
            // The active tab is intentionally unmounted. The folder key map,
            // clipboard actions and drop targets cannot receive setup input.
            if !self.focus.contains_focused(window, cx) {
                window.focus(&self.focus, cx);
            }
            return div()
                .id("rsexplorer-welcome")
                .key_context("RSExplorerWelcome")
                .track_focus(&self.focus)
                .tab_group()
                .size_full()
                .flex()
                .flex_col()
                .bg(rgb(theme.window))
                .child(self.welcome_caption(theme, window, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(crate::settings_page::welcome(window, cx)),
                )
                .on_key_down(
                    cx.listener(|workspace, event: &gpui::KeyDownEvent, window, cx| {
                        let key = &event.keystroke;
                        let modifiers = key.modifiers;
                        match key.key.as_str() {
                            "tab"
                                if !modifiers.control && !modifiers.alt && !modifiers.platform =>
                            {
                                if modifiers.shift {
                                    window.focus_prev(cx);
                                } else {
                                    window.focus_next(cx);
                                }
                            }
                            "escape" if !modifiers.modified() => {
                                workspace.start_browsing(window, cx)
                            }
                            "enter"
                                if !modifiers.modified() && workspace.focus.is_focused(window) =>
                            {
                                workspace.start_browsing(window, cx)
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                    }),
                );
        }
        let navigation = Theme::navigation(window, cx);
        let id = self.tabs[self.active].id();
        let Tab::Folder(active) = &self.tabs[self.active] else {
            unreachable!("selected tab was mounted")
        };
        let pane = active.pane.clone();
        let app = pane.read(cx);
        let held = window.is_fullscreen()
            && (self.carrying()
                || self.guest.is_some()
                || self.tab_menu.is_some()
                || self.tab_view.scope.contains_focused(window, cx)
                || app.sections.toolbar.contains_focused(window, cx)
                || app.address_editing(window, cx)
                || app.search_input.read(cx).focus_handle().is_focused(window));
        let placement = self
            .top_edge
            .layout(TOP_HEIGHT, held, !cx.reduce_motion(), window);
        app.sections
            .placement
            .set(placement.below(strip::height(window)));
        let folder = app.frame_destination().map(std::sync::Arc::from);
        if std::mem::take(&mut self.focus_after_mount) {
            let previous_focus = window.focused(cx);
            // Callbacks run before a frame, so queue from the render mounting the new pane.
            cx.on_next_frame(window, move |workspace, window, cx| {
                if workspace.tabs[workspace.active].id() == id && !workspace.focus_after_mount {
                    let focused = window.focused(cx);
                    if focused.is_none() || focused == previous_focus {
                        workspace.tabs[workspace.active].focus(window, cx);
                    }
                }
            });
        }
        let frame = div()
            .id("rsexplorer-workspace")
            .key_context("RSExplorerWorkspace")
            .track_focus(&self.focus)
            .relative()
            .tab_group()
            .capture_key_down(cx.listener(|workspace, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && workspace.carrying() {
                    workspace.cancel_tab_drag(cx);
                    cx.stop_propagation();
                }
            }))
            // The file list has Escape as an action, which would come before the key.
            .capture_action(
                cx.listener(|workspace, action: &crate::view::Shortcut, _, cx| {
                    if matches!(action, crate::view::Shortcut::CancelInteraction)
                        && workspace.carrying()
                    {
                        workspace.cancel_tab_drag(cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .on_action(cx.listener(Self::run_shortcut))
            .on_action(
                cx.listener(|workspace, action: &crate::view::Shortcut, window, cx| {
                    if let Tab::Folder(tab) = &workspace.tabs[workspace.active] {
                        if matches!(action, crate::view::Shortcut::Tab(false))
                            && tab.pane.read(cx).sections.search.is_focused(window)
                        {
                            window.focus(&workspace.tab_view.selected, cx);
                            return;
                        }
                        tab.pane.update(cx, |app, cx| {
                            crate::view::run_shortcut(app, action, window, cx)
                        });
                    }
                }),
            )
            .on_action(cx.listener(|workspace, _: &CloseTab, window, cx| {
                workspace.close(workspace.active, window, cx)
            }))
            .on_action(cx.listener(|workspace, _: &OpenSettings, window, cx| {
                if let Some(index) = workspace.tabs.iter().position(Tab::is_settings) {
                    workspace.select(index, window, cx);
                } else {
                    workspace.open_folder(Some(crate::settings_page::LOCATION.into()), window, cx);
                }
            }))
            .on_action(cx.listener(|workspace, action: &OpenInTab, window, cx| {
                match crate::launch::outside(&action.0) {
                    None => workspace.open_folder(Some(action.0.clone()), window, cx),
                    Some(Ok(())) => {}
                    Some(Err(error)) => {
                        crate::shell::failed("Could not open the place", error);
                    }
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            // The tab strip is XAML chrome in Explorer, so its text is grayscale.
            .child(placement.wrap(crate::text_mode::grayscale_text(
                self.tab_strip(navigation, window, cx),
            )))
            .child(
                div()
                    .id(("rsexplorer-tab-pane", id))
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    // The pane paints its content and navigation row separately.
                    // Its translucent address strip must see the same Mica as the tab.
                    .child(pane),
            )
            .children(self.tab_menu_overlay(window, cx))
            .child(crate::tooltip::layer())
            .child(self.drag_events(cx));
        crate::dragdrop::frame(frame, folder)
    }
}

/// The tab Explorer shows once the one in view has closed: the one before it, whichever was in
/// view earlier.
fn after_closing(index: usize) -> usize {
    index.saturating_sub(1)
}

fn session_tabs(tabs: &[Tab], selected: usize) -> Option<(Vec<PathBuf>, usize)> {
    let mut paths = Vec::new();
    let mut active = 0;
    for (index, tab) in tabs.iter().enumerate() {
        if let Some(path) = tab.session_path() {
            if index <= selected {
                active = paths.len();
            }
            paths.push(path.to_path_buf());
        }
    }
    // Retain the previous session until a real startup tab has a committed path.
    (!paths.is_empty()).then_some((paths, active))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_goes_to_the_tab_before() {
        assert_eq!([0, 1, 4].map(after_closing), [0, 0, 3]);
    }

    #[test]
    fn opening_is_neither_a_drop_target_nor_a_saved_location() {
        let folder = Path::new(r"C:\Photos");
        let mut location = FolderLocation::default();
        assert!(location.update(folder, false, false));
        assert_eq!(location.open_path(), None);
        assert_eq!(location.session_path(), None);
        assert!(location.update(folder, true, false));
        assert_eq!(location.open_path(), Some(folder));
        assert_eq!(location.session_path(), Some(folder));
        assert!(!location.update(folder, true, false));
    }

    #[test]
    fn automatic_fallback_keeps_a_missing_saved_path_until_user_navigation() {
        let saved = Path::new(r"Z:\Photos");
        let fallback = Path::new(crate::listing::HOME_PLACE);
        let mut location = FolderLocation {
            restored: Some(saved.to_owned()),
            ..Default::default()
        };
        assert!(location.update(saved, false, false));
        assert_eq!(location.session_path(), Some(saved));
        assert!(location.update(fallback, true, false));
        assert_eq!(location.session_path(), Some(saved));
        assert!(!location.update(fallback, true, false));
        assert!(location.update(fallback, true, true));
        assert_eq!(location.session_path(), Some(fallback));
        assert!(!location.update(fallback, true, true));
    }
}
