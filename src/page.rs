//! The places Explorer draws instead of a folder: This PC, Home, Gallery, the Recycle Bin, Linux and Network.
//!
//! A page fills the folder pane's content area, and the chrome round it — the address bar, the
//! command bar, the navigation pane and the status bar — is the folder pane's own, because
//! Explorer has one window chrome and swaps only what fills it. Making the pane hold a page
//! rather than a folder is what keeps those four bands identical on every place.

use crate::locale::{Text, tr};
use std::path::{Path, PathBuf};

pub(crate) mod grid;
pub(crate) mod history;
pub(crate) mod index;
pub(crate) mod items;
mod marquee;
pub(crate) mod picker;
pub(crate) mod shell;
pub(crate) mod source;

use crate::{
    folder_views::FolderView,
    listing::{Entry, SortSpec},
};
use items::Collection;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, IntoElement, SharedString, div,
};

use crate::{
    app::{Command, RSExplorer},
    fluent::Theme,
    gallery::GalleryPage,
    home::HomePage,
    icons::{Icon, command_icon},
    namespace::RecycleBinPage,
    network::{self, NetworkPage},
    volumes::ThisPcPage,
};

/// Explorer's special places, held by a folder pane in place of a directory.
pub(crate) enum Page {
    ThisPc(Entity<ThisPcPage>),
    Home(Entity<HomePage>),
    Gallery(Entity<GalleryPage>),
    RecycleBin(Entity<RecycleBinPage>),
    Network(Entity<NetworkPage>),
    Linux(Entity<NetworkPage>),
}

impl Page {
    pub(crate) fn wheel(&self, delta: gpui::ScrollDelta, cx: &App) -> bool {
        let grid = &self.collection(cx).items().grid;
        grid.active() && grid.handle.wheel(delta)
    }

    pub(crate) fn reveal_cursor(&self, cx: &App) {
        let page = self.collection(cx);
        if let Some(i) = page.items().selection.cursor {
            page.reveal(i);
        }
        if let Some(scroll) = page.horizontal_handle() {
            scroll.set_offset(Default::default());
        }
    }

    /// The commands the page adds to the bar. Explorer sets them beside View, and those that
    /// come from the Shell itself after a rule and a little further apart.
    pub(crate) fn bar(&self, cx: &App) -> &'static [PageCommand] {
        use crate::command_bar::{FAR, NEAR};
        const fn command(text: Text, menu: bool, margin: f32) -> PageCommand {
            PageCommand { text, menu, margin }
        }
        const HOME: [PageCommand; 1] = [command(Text::Filter, true, NEAR)];
        const GALLERY: [PageCommand; 2] = [
            command(Text::Collection, true, NEAR),
            command(Text::AddPhonePhotos, false, NEAR),
        ];
        const BIN: [PageCommand; 2] = [
            command(Text::EmptyRecycleBin, false, FAR),
            command(Text::RestoreAll, false, FAR),
        ];
        const BIN_SELECTED: [PageCommand; 3] = [
            command(Text::EmptyRecycleBin, false, FAR),
            command(Text::RestoreAll, false, FAR),
            command(Text::RestoreSelected, false, FAR),
        ];
        match self {
            Self::Home(_) => &HOME,
            Self::Gallery(_) => &GALLERY,
            Self::RecycleBin(bin) if bin.read(cx).has_selection() => &BIN_SELECTED,
            Self::RecycleBin(_) => &BIN,
            Self::ThisPc(_) | Self::Network(_) | Self::Linux(_) => &[],
        }
    }

    fn collection<'a>(&'a self, cx: &'a App) -> &'a dyn Collection {
        match self {
            Self::ThisPc(page) => page.read(cx),
            Self::Home(page) => page.read(cx),
            Self::Gallery(page) => page.read(cx),
            Self::RecycleBin(page) => page.read(cx),
            Self::Network(page) | Self::Linux(page) => page.read(cx),
        }
    }

    pub(crate) fn header_focus(
        &self,
        window: &gpui::Window,
        cx: &App,
    ) -> Option<gpui::FocusHandle> {
        self.collection(cx).items().headers.target(window)
    }
    pub(crate) fn folder_view(&self, cx: &App) -> FolderView {
        self.collection(cx).items().mode
    }
    pub(crate) fn sort(&self, cx: &App) -> Option<SortSpec> {
        self.collection(cx).items().sort
    }

    pub(crate) fn arrangement<'a>(&'a self, cx: &'a App) -> Option<&'a grid::Arrangement> {
        self.collection(cx).items().arrangement.as_ref()
    }

    /// The columns a menu of a place has: all of them, or those that are shown, in the order
    /// they stand in.
    pub(crate) fn fields(&self, shown: bool, cx: &App) -> Vec<(usize, SharedString)> {
        let items = self.collection(cx).items();
        let named = |index: usize| {
            let field = items.field(index).filter(|field| !field.label.is_empty())?;
            Some((index, field.label.clone()))
        };
        if shown {
            return items
                .grid
                .layout
                .columns()
                .filter_map(|(index, _)| named(index))
                .collect();
        }
        let visible: Vec<_> = items
            .grid
            .layout
            .columns()
            .map(|(index, _)| index)
            .collect();
        let count = items.arrangement.as_ref().map_or(0, |now| now.fields.len());
        (0..count)
            .filter(|index| {
                visible.contains(index) || items.field(*index).is_some_and(|field| field.offered)
            })
            .filter_map(named)
            .collect()
    }

    /// `shown` leaves out the columns that are not in the list, as the right-click menu does.
    pub(crate) fn sort_choices(&self, shown: bool, cx: &App) -> Vec<(SharedString, Command, bool)> {
        let Some(now) = self.arrangement(cx) else {
            return Vec::new();
        };
        self.fields(shown, cx)
            .into_iter()
            .map(|(index, label)| {
                (
                    label,
                    Command::SetPageSort(index),
                    index == now.sort.field && !now.unsorted,
                )
            })
            .collect()
    }

    /// Gallery has pictures in rows, and no other way to show them.
    pub(crate) fn offers(&self, view: FolderView) -> bool {
        !matches!(self, Self::Gallery(_)) || view.is_grid()
    }

    pub(crate) fn selected_item(&self, cx: &App) -> Option<Entry> {
        self.collection(cx).selected_item()
    }
    /// Those that have a sheet of their own, as This PC has the computer's.
    pub(crate) fn has_properties(&self) -> bool {
        !matches!(self, Self::Home(_) | Self::Gallery(_))
    }

    /// The disk that is selected on its own in This PC.
    pub(crate) fn local_drive(&self, cx: &App) -> Option<PathBuf> {
        match self {
            Self::ThisPc(page) => page.read(cx).local_drive().map(Path::to_owned),
            _ => None,
        }
    }

    pub(crate) fn drive_label(&self, cx: &App) -> Option<PathBuf> {
        if !matches!(self, Self::ThisPc(_)) || !self.can_dispatch(&Command::Rename, cx) {
            return None;
        }
        self.collection(cx).label_path().map(Path::to_owned)
    }

    pub(crate) fn selection<'a>(&'a self, cx: &'a App) -> &'a crate::app::Selected {
        &self.collection(cx).items().selection.selected
    }
    pub(crate) fn selected_files(&self, cx: &App) -> bool {
        self.collection(cx).files_only()
    }
    pub(crate) fn entry(&self, index: usize, cx: &App) -> Option<Entry> {
        self.collection(cx).entry(index)
    }

    pub(crate) fn drag_access(&self, cx: &App) -> crate::shell::drag::Access {
        self.collection(cx).drag_access()
    }

    pub(crate) fn pointer_menu(
        &self,
        at: gpui::Point<gpui::Pixels>,
        style: crate::context_menu::Style,
        window: &mut gpui::Window,
        cx: &mut Context<RSExplorer>,
    ) {
        macro_rules! present {
            ($entity:expr) => {
                $entity.update(cx, |page, cx| {
                    items::menu(page, at, false, style, window, cx)
                })
            };
        }
        match self {
            Self::Home(page) => present!(page),
            Self::Gallery(page) => present!(page),
            Self::ThisPc(page) => present!(page),
            Self::RecycleBin(page) => present!(page),
            Self::Network(page) | Self::Linux(page) => present!(page),
        }
    }
    pub(crate) fn selected_size(&self, cx: &App) -> Option<u64> {
        self.collection(cx).selected_size()
    }
    pub(crate) fn selected_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.collection(cx).selected_paths()
    }

    pub(crate) fn can_dispatch(&self, command: &Command, cx: &App) -> bool {
        items::can_dispatch(self.collection(cx), command)
    }

    pub(crate) fn dispatch(
        &self,
        command: &Command,
        window: &mut gpui::Window,
        cx: &mut Context<RSExplorer>,
    ) -> bool {
        match self {
            Self::ThisPc(page) => items::dispatch(page, command, window, cx),
            Self::Home(page) => items::dispatch(page, command, window, cx),
            Self::Gallery(page) => items::dispatch(page, command, window, cx),
            Self::Network(page) | Self::Linux(page) => items::dispatch(page, command, window, cx),
            Self::RecycleBin(page) => items::dispatch(page, command, window, cx),
        }
    }

    /// This PC opens a drive by steering the pane it stands in, as Home opens a pin: Explorer
    /// leaves the page for the folder in the tab the page was in.
    pub(crate) fn this_pc(cx: &mut Context<RSExplorer>) -> Self {
        let rsexplorer = cx.weak_entity();
        Self::ThisPc(cx.new(|cx| ThisPcPage::new(rsexplorer, cx)))
    }

    /// Home hands the pane to its page: Explorer opens a pin in the tab it stands in, so the
    /// page navigates the pane rather than opening a tab of its own.
    pub(crate) fn home(cx: &mut Context<RSExplorer>) -> Self {
        let rsexplorer = cx.weak_entity();
        Self::Home(cx.new(|cx| HomePage::new(rsexplorer, cx)))
    }

    /// Gallery, like Home, hands the pane to its page: a picture opens from it.
    pub(crate) fn gallery(cx: &mut Context<RSExplorer>) -> Self {
        let rsexplorer = cx.weak_entity();
        Self::Gallery(cx.new(|cx| GalleryPage::new(rsexplorer, cx)))
    }

    pub(crate) fn recycle_bin(cx: &mut Context<RSExplorer>) -> Self {
        let pane = cx.weak_entity();
        Self::RecycleBin(cx.new(|cx| RecycleBinPage::new(pane, cx)))
    }

    fn network(place: network::Place, cx: &mut Context<RSExplorer>) -> Self {
        let rsexplorer = cx.weak_entity();
        let page = cx.new(|cx| NetworkPage::new(place, rsexplorer, cx));
        match place {
            network::Place::Network => Self::Network(page),
            network::Place::Linux => Self::Linux(page),
        }
    }

    /// The page one of Explorer's namespace places stands for, where a place is one of them:
    /// Home, Gallery and Network are namespaces the Shell answers for rather than directories,
    /// so the pane draws a page when it is asked for one of their places.
    pub(crate) fn for_place(path: &Path, cx: &mut Context<RSExplorer>) -> Option<Self> {
        if path == Path::new(crate::listing::HOME_PLACE) {
            Some(Self::home(cx))
        } else if path == Path::new(crate::listing::GALLERY_PLACE) {
            Some(Self::gallery(cx))
        } else if path == Path::new(crate::listing::NETWORK_PLACE) {
            Some(Self::network(network::Place::Network, cx))
        } else if path == Path::new(crate::listing::LINUX_PLACE) {
            Some(Self::network(network::Place::Linux, cx))
        } else if path == Path::new(crate::places_tree::THIS_PC_PLACE) {
            // This PC and the Recycle Bin are places the tab in front navigates to, as
            // Explorer's does, so they are pages in the folder pane like Home and Network.
            Some(Self::this_pc(cx))
        } else if path == Path::new(crate::listing::RECYCLE_PLACE) {
            Some(Self::recycle_bin(cx))
        } else {
            None
        }
    }

    /// The place Explorer's navigation pane highlights and its address bar names: the pane's
    /// current directory is this path while the page is in view.
    pub(crate) fn place(&self) -> PathBuf {
        PathBuf::from(match self {
            Self::ThisPc(_) => crate::places_tree::THIS_PC_PLACE,
            Self::Home(_) => crate::listing::HOME_PLACE,
            Self::Gallery(_) => crate::listing::GALLERY_PLACE,
            Self::RecycleBin(_) => crate::listing::RECYCLE_PLACE,
            Self::Network(_) => crate::listing::NETWORK_PLACE,
            Self::Linux(_) => crate::listing::LINUX_PLACE,
        })
    }

    /// The name Explorer gives the place in its tab, its trail and its search box.
    pub(crate) fn title(&self) -> SharedString {
        match self {
            Self::ThisPc(_) => tr(Text::ThisPc).into(),
            Self::Home(_) => tr(Text::Home).into(),
            Self::Gallery(_) => tr(Text::Gallery).into(),
            Self::RecycleBin(_) => tr(Text::RecycleBin).into(),
            Self::Network(_) => tr(Text::Network).into(),
            Self::Linux(_) => tr(Text::Linux).into(),
        }
    }

    pub(crate) fn body(&self) -> AnyElement {
        match self {
            Self::ThisPc(page) => page.clone().into_any_element(),
            Self::Home(page) => page.clone().into_any_element(),
            Self::Gallery(page) => page.clone().into_any_element(),
            Self::RecycleBin(page) => page.clone().into_any_element(),
            Self::Network(page) | Self::Linux(page) => page.clone().into_any_element(),
        }
    }

    /// Keep the pane's status and commands in sync with its current page. The pane owns this
    /// subscription so a late result from a previous page can't update the new one.
    pub(crate) fn observe_changes(&self, cx: &mut Context<RSExplorer>) -> gpui::Subscription {
        match self {
            Self::ThisPc(page) => cx.observe(page, |_, _, cx| cx.notify()),
            Self::Home(page) => cx.observe(page, |_, _, cx| cx.notify()),
            Self::Gallery(page) => cx.observe(page, |_, _, cx| cx.notify()),
            Self::RecycleBin(page) => cx.observe(page, |_, _, cx| cx.notify()),
            Self::Network(page) | Self::Linux(page) => cx.observe(page, |_, _, cx| cx.notify()),
        }
    }

    pub(crate) fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self {
            Self::ThisPc(page) => page.read(cx).focus_handle(),
            Self::Home(page) => page.read(cx).focus_handle(),
            Self::Gallery(page) => page.read(cx).focus_handle(),
            Self::RecycleBin(page) => page.read(cx).focus_handle(),
            Self::Network(page) | Self::Linux(page) => page.read(cx).focus_handle(),
        }
    }

    /// The items the status bar counts, and how many of them are selected.
    /// Whether it is not known yet how many items there are.
    pub(crate) fn counting(&self, cx: &App) -> bool {
        matches!(self, Self::Gallery(page) if page.read(cx).counting(cx))
    }

    pub(crate) fn counts(&self, cx: &App) -> (usize, usize) {
        match self {
            Self::ThisPc(page) => page.read(cx).counts(cx),
            Self::Home(page) => page.read(cx).counts(),
            Self::Gallery(page) => page.read(cx).counts(),
            Self::RecycleBin(page) => page.read(cx).counts(),
            Self::Network(page) | Self::Linux(page) => page.read(cx).counts(),
        }
    }

    /// The bar Explorer draws under its command bar for a page, the whole width of the window
    /// and above the navigation pane as Explorer's own is: Network's notice that file sharing
    /// is turned off.
    pub(crate) fn banner(&self, theme: Theme, cx: &mut Context<RSExplorer>) -> Option<AnyElement> {
        match self {
            Self::Network(page) if page.read(cx).notice() => Some(network::banner(page, theme)),
            _ => None,
        }
    }

    /// Collections without an indexed directory search their current shell children.
    /// Keep the filter through F5 and asynchronously arriving enumeration results.
    pub(crate) fn filter(&self, query: &str, cx: &mut Context<RSExplorer>) -> bool {
        match self {
            Self::RecycleBin(page) => page.update(cx, |page, cx| page.filter(query, cx)),
            Self::Network(page) | Self::Linux(page) => {
                page.update(cx, |page, cx| page.filter(query, cx))
            }
            _ => return false,
        }
        true
    }

    /// What the user's F5 does.
    pub(crate) fn reload(&self, cx: &mut App) {
        match self {
            Self::Home(page) => page.update(cx, |page, cx| page.start_over(cx)),
            page => page.refresh(cx),
        }
    }

    /// Reads the page again because something has changed.
    pub(crate) fn refresh(&self, cx: &mut App) {
        match self {
            Self::ThisPc(page) => page.update(cx, |page, cx| page.refresh(cx)),
            Self::Home(page) => page.update(cx, |page, cx| page.refresh_now(cx)),
            Self::Gallery(page) => page.update(cx, |page, cx| page.refresh_now(cx)),
            Self::RecycleBin(page) => page.update(cx, RecycleBinPage::refresh_now),
            Self::Network(page) | Self::Linux(page) => page.update(cx, NetworkPage::refresh_now),
        }
    }
}

/// A command a page adds to the bar: its word, whether it opens a menu, and its distance from
/// its neighbours.
#[derive(Clone, Copy)]
pub(crate) struct PageCommand {
    pub text: Text,
    pub menu: bool,
    pub margin: f32,
}

/// What a command of the page does, and what it looks like.
struct Face {
    id: &'static str,
    icon: Icon,
    command: Command,
    enabled: bool,
}

fn face(page: &Page, text: Text, cx: &App) -> Option<Face> {
    if text == Text::AddPhonePhotos {
        return Some(Face {
            id: "gallery-phone",
            icon: Icon::AddPhone,
            command: Command::AddPhonePhotos,
            enabled: true,
        });
    }
    let Page::RecycleBin(bin) = page else {
        return None;
    };
    let bin = bin.read(cx);
    let enabled = !bin.is_empty() && !bin.busy();
    Some(match text {
        Text::EmptyRecycleBin => Face {
            id: "empty-recycle-bin",
            icon: Icon::RecycleBin,
            command: Command::EmptyRecycleBin,
            enabled: bin.can_empty(),
        },
        Text::RestoreSelected => Face {
            id: "restore-selected-items",
            icon: Icon::RestoreSelected,
            command: Command::PageRestoreSelected,
            enabled,
        },
        _ => Face {
            id: "restore-all-items",
            icon: Icon::RestoreAll,
            command: Command::PageRestoreAll,
            enabled,
        },
    })
}

/// One of the page's commands as it stands on the bar.
pub(crate) fn command(
    app: &RSExplorer,
    index: usize,
    theme: Theme,
    window: &gpui::Window,
    cx: &Context<RSExplorer>,
) -> AnyElement {
    let Some(page) = app.page.as_ref() else {
        return div().into_any_element();
    };
    let PageCommand { text, margin, .. } = page.bar(cx)[index];
    let word = crate::command_bar::label_width(tr(text), window);
    match (page, face(page, text, cx)) {
        (_, Some(face)) => crate::button::Bar::named(face.id, tr(text), word, margin).render(
            command_icon(face.icon, 16., face.enabled, theme),
            face.enabled,
            theme,
            cx,
            cx.listener(move |app, _, window, cx| app.dispatch(face.command.clone(), window, cx)),
        ),
        _ => div().into_any_element(),
    }
}

/// The command that opens a menu of the page's own, if it has one: what it says, and its icon.
pub(crate) fn menu_command(app: &RSExplorer, cx: &App) -> Option<(Text, Icon)> {
    match app.page.as_ref()? {
        Page::Home(home) => Some((Text::Filter, crate::home::filter_icon(home, cx))),
        Page::Gallery(_) => Some((Text::Collection, Icon::GalleryFilter)),
        _ => None,
    }
}

/// The rows of that menu.
pub(crate) fn menu(
    app: &RSExplorer,
    theme: Theme,
    window: &gpui::Window,
    cx: &mut Context<RSExplorer>,
) -> Option<crate::flyout::Menu<Command>> {
    use crate::flyout::{Item, Menu};
    use gpui::{ParentElement as _, Styled as _, px};
    let (title, _) = menu_command(app, cx)?;
    let item = |row, label: SharedString| Item::action(label, Command::ChooseOnPage(row));
    let (rows, icons): (Vec<_>, bool) = match app.page.as_ref()? {
        Page::Home(home) => {
            let kinds = home.read(cx).kinds().enumerate();
            (
                kinds
                    .map(|(row, (label, shown))| item(row, label.into()).dot(shown))
                    .collect(),
                false,
            )
        }
        Page::Gallery(gallery) => {
            use crate::shell_icons::{IconKey, IconSize, IconState, ShellIcons};
            let volumes = crate::volumes::Volumes::shared(cx);
            let (sources, shown) = gallery.read(cx).sources();
            let sources = sources.to_vec();
            let size = IconSize::new(16., window.scale_factor());
            let keys: Vec<_> = std::iter::once(IconKey::destination(
                crate::listing::GALLERY_PLACE.as_ref(),
                size,
            ))
            .chain(sources.iter().map(|path| IconKey::pin(path, "", size)))
            .collect();
            let mut images = ShellIcons::visible(&keys, window.window_handle(), cx).into_iter();
            let mut picture = move || {
                let image = images.next().and_then(IconState::ready);
                div()
                    .flex_none()
                    .size(px(16.))
                    .children(image.map(|image| gpui::img(image).size(px(16.)).flex_none()))
                    .into_any_element()
            };
            let last = sources.len() + 1;
            let mut rows = vec![
                item(0, tr(Text::ShowAll).into())
                    .dot(shown.is_none())
                    .glyph(picture()),
            ];
            for (index, path) in sources.iter().enumerate() {
                let name = volumes.read(cx).place_name(path);
                // One in a folder that is kept in sync says in which.
                let name = match app.synced_root(path) {
                    Some(root) => format!("{name} ({root})").into(),
                    None => name,
                };
                let row = item(index + 1, name)
                    .dot(shown == Some(index))
                    .glyph(picture());
                rows.push(if index == 0 { row.section() } else { row });
            }
            rows.push(
                item(last, tr(Text::ManageCollection).into())
                    .glyph(command_icon(Icon::GalleryManage, 16., true, theme))
                    .section(),
            );
            (rows, true)
        }
        _ => return None,
    };
    Some(Menu::new(tr(title), 0., rows).fitted(icons))
}

/// The same command as a row of See more.
pub(crate) fn overflowed(
    app: &RSExplorer,
    index: usize,
    theme: Theme,
    window: &gpui::Window,
    cx: &mut Context<RSExplorer>,
) -> Option<crate::flyout::Item<Command>> {
    use crate::flyout::Item;
    let page = app.page.as_ref()?;
    let text = page.bar(cx)[index].text;
    if let Some(face) = face(page, text, cx) {
        let label = if text == Text::RestoreSelected {
            Text::RestoreSelectedMenu
        } else {
            text
        };
        return Some(
            Item::action(tr(label), face.command)
                .enabled(face.enabled)
                .glyph(command_icon(face.icon, 16., face.enabled, theme)),
        );
    }
    let (_, glyph) = menu_command(app, cx)?;
    let menu = menu(app, theme, window, cx)?;
    Some(Item::branch(menu).glyph(command_icon(glyph, 16., true, theme)))
}

impl Page {
    /// Picks a row of the menu the page's own command opens.
    pub(crate) fn choose(
        &self,
        row: usize,
        window: &mut gpui::Window,
        cx: &mut Context<RSExplorer>,
    ) {
        match self {
            Self::Home(home) => home.update(cx, |page, cx| page.show_kind(row, window, cx)),
            Self::Gallery(gallery) => {
                gallery.update(cx, |page, cx| page.show_source(row, window, cx))
            }
            _ => {}
        }
    }
}
