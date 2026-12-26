//! Home is one scrolling list. Quick access and the selected file tab have separate
//! presentations, but share keyboard navigation, selection and the pane's commands.

use crate::locale::{Text, tr};
mod filters;
mod native;
mod navigation;
mod settings;
pub(crate) use native::entries;
pub(crate) use settings::Settings;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::SystemTime,
};

use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, div, img,
    prelude::FluentBuilder, px, rgb,
};

use crate::{
    app::{Command, RSExplorer},
    details::{format_date, provider_status},
    fluent::Theme,
    focus,
    folder_views::FolderView,
    icons::{Icon, command_icon, icon},
    item_view::card,
    page::{
        items::{self, Collection, Items, Target},
        picker::{Host, Picker},
        source::Source,
    },
    scrollbar,
    shell_icons::{IconKey, IconSize, IconState, ShellIcons},
    view,
    volumes::Volumes,
};

#[derive(Default)]
struct HomeItem {
    name: SharedString,
    place: PathBuf,
    detail: SharedString,
    account: SharedString,
    activity: SharedString,
    accessed: Option<SystemTime>,
    access_label: OnceLock<SharedString>,
    modified: Option<SystemTime>,
    bytes: Option<u64>,
    kind: SharedString,
    pinned: bool,
    shared: bool,
    status: Option<u32>,
}

impl HomeItem {
    // A remote item's identity is only meaningful to the Shell parent.
    // Use the displayed file name for its local type and extension.
    fn display_path(&self) -> &Path {
        if self.place.is_absolute() {
            &self.place
        } else {
            Path::new(self.name.as_ref())
        }
    }
    fn accessed_label(&self) -> SharedString {
        self.access_label
            .get_or_init(|| {
                self.accessed
                    .and_then(format_date)
                    .unwrap_or_default()
                    .into()
            })
            .clone()
    }

    fn link(&self) -> bool {
        if self.place.is_absolute() {
            crate::listing::types::of(&self.place, false).suffix.link
        } else {
            self.place
                .as_os_str()
                .as_encoded_bytes()
                .starts_with(b"https://")
        }
    }

    fn artwork_key(&self, points: f32, scale: f32) -> IconKey {
        if self.place.is_absolute() {
            return IconKey::for_path(&self.place, false, self.modified, points, scale);
        }
        let size = IconSize::new(points, scale);
        if self.link() {
            IconKey::for_extension(self.display_path().extension().unwrap_or_default(), size)
        } else {
            IconKey::folder(size)
        }
    }
}

struct Artwork {
    image: IconState,
    status: Option<IconState>,
    link: Option<Arc<gpui::RenderImage>>,
}

#[derive(Clone, Default)]
struct HomeContents {
    pins: Arc<[HomeItem]>,
    files: Arc<[HomeItem]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HomeList {
    Recent,
    Favorites,
    Shared,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Removal {
    Recent,
    Favorite,
}
impl Removal {
    pub fn label(self) -> &'static str {
        match self {
            Self::Recent => tr(Text::RemoveFromRecent),
            Self::Favorite => tr(Text::RemoveFromFavorites),
        }
    }
    pub fn verb(self) -> &'static str {
        match self {
            Self::Recent => "remove",
            Self::Favorite => "unpinfromhomefile",
        }
    }
}

/// Starts to read what Home shows, for a window that is about to be made.
pub(crate) fn begin(cx: &mut App) {
    Source::<HomeContents>::shared(cx);
}

pub(crate) fn invalidate(cx: &mut App) {
    Source::<HomeContents>::refresh_existing(cx);
}

pub(crate) fn files(paths: Vec<PathBuf>) -> crate::page::shell::Objects {
    crate::page::shell::Objects {
        root: crate::shell::home::HOME,
        title: tr(Text::Home),
        folders_only: false,
        paths,
    }
}

impl HomeList {
    // Segoe Fluent Icons supplies Windows' clock, outlined star, and people glyphs.
    const ALL: [(Self, Text, &'static str); 3] = [
        (Self::Recent, Text::Recent, "\u{E823}"),
        (Self::Favorites, Text::Favorites, "\u{E734}"),
        (Self::Shared, Text::Shared, "\u{E716}"),
    ];

    fn matches(self, item: &HomeItem) -> bool {
        match self {
            Self::Recent => !item.pinned,
            Self::Favorites => item.pinned,
            Self::Shared => item.shared,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Word,
    Excel,
    PowerPoint,
    Pdf,
    Pictures,
    Videos,
    Other,
}

impl Kind {
    const CHOICES: [(Option<Self>, Text); 7] = [
        (None, Text::AllFileTypes),
        (Some(Self::Word), Text::Word),
        (Some(Self::Excel), Text::Excel),
        (Some(Self::PowerPoint), Text::PowerPoint),
        (Some(Self::Pictures), Text::Images),
        (Some(Self::Videos), Text::Videos),
        (Some(Self::Pdf), Text::Pdf),
    ];

    fn of(path: &Path) -> Self {
        match path
            .extension()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .to_str()
            .unwrap_or("")
        {
            "doc" | "docm" | "docx" | "dot" | "dotx" | "odt" | "rtf" => Self::Word,
            "xls" | "xlsb" | "xlsm" | "xlsx" | "ods" | "csv" => Self::Excel,
            "ppt" | "pptx" | "pptm" | "pps" | "ppsx" | "odp" => Self::PowerPoint,
            "pdf" => Self::Pdf,
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "heic" | "webp" | "tiff" | "tif" | "svg"
            | "avif" | "ico" => Self::Pictures,
            "mp4" | "wmv" | "mov" | "avi" | "mkv" | "webm" | "m4v" | "mpg" | "mpeg" => Self::Videos,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Pin(usize),
    File(usize),
}

impl Part {
    fn resolve(self, contents: &HomeContents) -> Option<&HomeItem> {
        match self {
            Part::Pin(i) => contents.pins.get(i),
            Part::File(i) => contents.files.get(i),
        }
    }
}

pub(crate) struct HomePage {
    view: Items,
    source: Entity<Source<HomeContents>>,
    _changes: Subscription,
    contents: HomeContents,
    visible: Vec<Part>,
    settings: Settings,
    filters: focus::Row,
    shown: usize,
    more: Picker,
    scroll: ScrollHandle,
    opening: bool,
    last_navigation: Option<std::time::Instant>,
    pending_reveal: std::cell::Cell<Option<usize>>,
    columns: usize,
    loading: bool,
}

impl HomePage {
    pub(crate) fn removal(&self) -> Option<Removal> {
        if *self.view.selection.selected.first()? < self.pin_count()
            || (self as &dyn Collection).has_shell_files()
        {
            return None;
        }
        match self.settings.list {
            HomeList::Recent => Some(Removal::Recent),
            HomeList::Favorites => Some(Removal::Favorite),
            HomeList::Shared => None,
        }
    }

    pub(crate) fn new(rsexplorer: WeakEntity<RSExplorer>, cx: &mut Context<Self>) -> Self {
        let source = Source::<HomeContents>::shared(cx);
        let changes = cx.observe(&source, |page, source, cx| {
            let feed = source.read(cx);
            page.loading = feed.loading;
            if !Arc::ptr_eq(&page.contents.pins, &feed.snapshot.pins)
                || !Arc::ptr_eq(&page.contents.files, &feed.snapshot.files)
            {
                page.rebuild(Some(feed.snapshot.clone()));
            }
            cx.notify();
        });
        let feed = source.read(cx);
        let mut page = Self {
            contents: feed.snapshot.clone(),
            loading: feed.loading,
            source,
            _changes: changes,
            view: Items::new(rsexplorer, cx, FolderView::Tiles, None),
            visible: Vec::new(),
            settings: Settings::default(),
            filters: focus::Row::default(),
            shown: 0,
            more: Picker::new(tr(Text::MoreOptions), cx.focus_handle()),
            scroll: ScrollHandle::new(),
            opening: true,
            last_navigation: None,
            pending_reveal: Default::default(),
            columns: 1,
        };
        page.rebuild(None);
        page
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.view.focus.clone()
    }
    pub(crate) fn counts(&self) -> (usize, usize) {
        // Collapsing a section or switching filters changes the navigable
        // rows. Explorer's status bar retains the size of the Home collection.
        (
            self.contents.pins.len() + self.contents.files.len(),
            self.view.selection.selected.len(),
        )
    }

    /// Compact view has files on one line, with where they are in a column of its own.
    fn row_height(&self) -> f32 {
        if self.view.compact { 34. } else { ROW_HEIGHT }
    }
    fn row_gap(&self) -> f32 {
        if self.view.compact { 2. } else { 4. }
    }
    fn row_end(&self) -> f32 {
        if self.view.compact { 1.5 } else { 0. }
    }
    fn row_icon(&self) -> f32 {
        if self.view.compact { 24. } else { ROW_ICON }
    }
    fn file_rows(&self) -> crate::virtual_panel::Rows {
        let first = self.pin_count();
        crate::virtual_panel::Rows {
            first,
            count: self.visible.len() - first,
            pitch: px(self.row_height()),
        }
    }

    fn file_slot(&self) -> usize {
        // Quick access heading, wrapped pin rows, tabs and column headings.
        3 + self.pin_count().div_ceil(self.columns)
    }

    fn item_theme(&self, index: usize, theme: Theme, window: &Window) -> Theme {
        if theme.contrast() {
            theme.for_item(
                self.view.selection.selected.contains(&index),
                self.view.selection.cursor == Some(index),
                self.view.focus.is_focused(window) && window.is_window_active(),
            )
        } else {
            theme
        }
    }

    /// Only a pin is a folder destination. Ordinary recent files share type
    /// art, while custom icons and previews retain their file identity.
    fn images(
        &self,
        range: std::ops::Range<usize>,
        window: &Window,
        cx: &mut App,
    ) -> impl Iterator<Item = Artwork> + use<> {
        let scale = window.scale_factor();
        let pins = range.start < self.pin_count();
        let points = if pins {
            self.view.mode.icon_size(scale).unwrap_or(16.)
        } else {
            // Compact view shrinks the same picture.
            ROW_ICON
        };
        let icon_size = IconSize::new(points, scale);
        let mut keys = Vec::with_capacity(range.len() + 1);
        let mut links = false;
        let mut sync = Vec::with_capacity(range.len());
        for index in range {
            let item = self.item(index).expect("Home row must resolve");
            keys.push(if pins {
                IconKey::pin(&item.place, &item.name, icon_size)
            } else {
                links |= item.link();
                item.artwork_key(points, scale)
            });
            sync.push(
                item.status
                    .filter(|&state| sync_glyph(state).is_none())
                    .and_then(provider_status),
            );
        }
        for (resource, _) in sync.iter().flatten() {
            keys.push(IconKey::resource(resource, IconSize::new(16., scale)));
        }
        // Each visible shortcut uses the same size and Windows image-list overlay.
        if links {
            let side = if pins { points } else { self.row_icon() };
            keys.push(IconKey::shortcut_badge(side, scale));
        }
        // Pins use the supplementary queue so a scroll only cancels
        // obsolete file work. Include a real Shell folder for missing pins.
        let mut images = if keys.is_empty() {
            Vec::new()
        } else if pins {
            keys.push(IconKey::folder(icon_size));
            ShellIcons::visible(&keys, window.window_handle(), cx)
        } else {
            ShellIcons::items(&keys, window, cx)
        };
        let fallback = pins.then(|| images.pop()).flatten();
        let link = links
            .then(|| images.pop())
            .flatten()
            .and_then(IconState::ready);
        let mut badges = images.split_off(sync.len()).into_iter();
        images.into_iter().zip(sync).map(move |(image, badge)| {
            let icon = match (&image, &fallback) {
                (IconState::Absent, Some(fallback)) => fallback.clone(),
                _ => image,
            };
            Artwork {
                image: icon,
                status: badge.and_then(|_| badges.next()),
                link: link.clone(),
            }
        })
    }

    fn visible_files(
        &self,
        area: Bounds<Pixels>,
        layout: Layout,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(Bounds<Pixels>, AnyElement)> {
        let rows = self.file_rows();
        let visible = rows.visible(area);
        let images = self.images(visible.clone(), window, cx);
        let volumes = Volumes::shared(cx);
        let width = self.scroll.bounds().size.width;
        let inset = window.pixel_snap(px(card::INSET));
        let bounds = |index| {
            let mut rect = rows.bounds(index, width);
            rect.origin.x = inset;
            rect.size.width = (rect.size.width - inset * 2.).max(px(0.));
            rect.origin.y += px(self.row_gap() * 0.5);
            rect.size.height -= px(self.row_gap());
            rect
        };
        let edges = crate::item_view::access::Edges::for_range(
            visible.clone(),
            self.view.selection.cursor,
            window,
            |i| (rows.first..self.len()).contains(&i).then(|| bounds(i)),
            |i| {
                let item = self.item(i).expect("Home row must resolve");
                let row = div()
                    .id(("home-item", i))
                    .size_full()
                    .aria_label(item.name.clone())
                    .aria_description(item.detail.clone());
                items::accessible_item(row, self, i, cx.weak_entity(), window)
            },
        );
        edges.around(visible.zip(images).map(|(index, artwork)| {
            let item = self.item(index).expect("Home row must resolve");
            let theme = self.item_theme(index, theme, window);
            let rect = bounds(index);
            let row = self
                .file_row(
                    index,
                    item,
                    artwork,
                    layout,
                    theme,
                    window,
                    volumes.read(cx),
                    self.view.is_cut(&item.place, cx),
                )
                .w(rect.size.width);
            (rect, self.with_actions(row, index, theme, window, cx))
        }))
    }

    fn pin_count(&self) -> usize {
        if self.settings.collapsed {
            0
        } else {
            self.contents.pins.len()
        }
    }
    fn item(&self, index: usize) -> Option<&HomeItem> {
        self.visible.get(index)?.resolve(&self.contents)
    }

    /// Rebuild indices, not file records. Selection is remapped by exact path whenever the
    /// Shell changes an order, a tab is switched, a filter changes or a group closes.
    fn rebuild(&mut self, replacement: Option<HomeContents>) {
        self.pending_reveal.set(None);
        let contents = replacement.as_ref().unwrap_or(&self.contents);
        let visible = self.settings.rows(contents);
        settings::follow(
            &mut self.view.selection,
            &self.visible,
            &self.contents,
            &visible,
            contents,
        );
        let appended = replacement.as_ref().is_some_and(|next| {
            Arc::ptr_eq(&next.pins, &self.contents.pins) && self.contents.files.is_empty()
        });
        self.visible = visible;
        if let Some(contents) = replacement {
            self.contents = contents;
        }
        if !appended {
            self.view.rows_changed();
        }
    }

    /// F5 goes back to the top, with nothing chosen.
    pub(crate) fn start_over(&mut self, cx: &mut Context<Self>) {
        self.opening = false;
        self.scroll.set_offset(Default::default());
        self.view.selection.clear();
        self.view.selection.cursor = None;
        self.refresh_now(cx);
    }

    pub(crate) fn refresh_now(&mut self, cx: &mut Context<Self>) {
        self.source.update(cx, Source::refresh);
    }
}

impl HomePage {
    /// The kinds of file its Filter offers, and whether each is the one that is shown.
    pub(crate) fn kinds(&self) -> impl Iterator<Item = (&'static str, bool)> {
        let shown = self.settings.filter;
        Kind::CHOICES
            .into_iter()
            .map(move |(kind, label)| (tr(label), kind == shown))
    }
    pub(crate) fn show_kind(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.view.focus.clone().focus(window, cx);
        let Some(&(kind, _)) = Kind::CHOICES.get(index) else {
            return;
        };
        self.settings.filter = kind;
        self.settings.files_collapsed = false;
        self.rebuild(None);
        self.scroll
            .scroll_to_item(self.pin_count().div_ceil(self.columns) + 1);
        cx.notify();
    }
}

impl Collection for HomePage {
    fn scroll_handle(&self) -> gpui::ScrollHandle {
        self.scroll.clone()
    }
    fn loading(&self, _: &gpui::App) -> bool {
        self.loading
    }
    fn settings(&self) -> crate::page::history::Settings {
        crate::page::history::Settings::Home(self.settings)
    }
    fn restore_settings(
        &mut self,
        settings: crate::page::history::Settings,
        _: &mut Context<Self>,
    ) {
        if let crate::page::history::Settings::Home(options) = settings {
            self.settings = options;
            self.rebuild(None);
        }
    }
    fn items(&self) -> &Items {
        &self.view
    }
    fn items_mut(&mut self) -> &mut Items {
        &mut self.view
    }
    fn len(&self) -> usize {
        self.visible.len()
    }
    fn target(&self, index: usize) -> Option<Target<'_>> {
        let path = &self.item(index)?.place;
        Some(match self.visible[index] {
            Part::Pin(_) if crate::listing::namespace_name(path).is_some() => {
                Target::Namespace(path)
            }
            Part::Pin(_) => Target::Directory(path),
            Part::File(_) if !path.is_absolute() => Target::ShellItem,
            Part::File(_) => Target::File(path),
        })
    }
    fn label(&self, index: usize) -> &str {
        self.item(index)
            .map(|item| item.name.as_str())
            .unwrap_or("")
    }
    fn bytes(&self, index: usize) -> Option<u64> {
        self.item(index)?.bytes
    }
    fn objects(&self) -> Option<crate::page::shell::Objects> {
        let selected = &self.view.selection.selected;
        let last = *selected.last()?;
        if last >= self.pin_count() {
            if *selected.first()? < self.pin_count() {
                return None;
            }
            return Some(files(
                selected
                    .iter()
                    .map(|&i| self.item(i).map(|item| item.place.clone()))
                    .collect::<Option<Vec<_>>>()?,
            ));
        }
        let paths = selected
            .iter()
            .map(|&index| self.item(index).map(|item| item.place.clone()))
            .collect::<Option<Vec<_>>>()?;
        Some(crate::page::shell::Objects {
            root: crate::shell::home::QUICK_ACCESS,
            title: tr(Text::QuickAccess),
            folders_only: true,
            paths,
        })
    }
    fn entry(&self, index: usize) -> Option<crate::listing::Entry> {
        let item = self.item(index)?;
        if !item.place.is_absolute() {
            return None;
        }
        let is_dir = matches!(self.visible[index], Part::Pin(_));
        Some(crate::listing::Entry::new(crate::listing::Record {
            details: crate::listing::Details::Label(item.name.as_str().into()),
            path: item.place.clone(),
            kind: item.kind.as_str().into(),
            suffix: crate::listing::types::of(&item.place, is_dir).suffix,
            is_dir,
            size: item.bytes,
            modified: item.modified,
            sync: item.status.map(Into::into),
        }))
    }
    fn reveal(&self, index: usize) {
        self.pending_reveal.set(None);
        if index < self.pin_count() {
            let slot = 1 + index / self.columns;
            if let Some(row) = self.scroll.bounds_for_item(slot) {
                let end = if slot == 1 && !self.settings.files_collapsed {
                    self.scroll
                        .bounds_for_item(self.file_slot())
                        .map(|files| files.top() + px(4.))
                } else {
                    None
                };
                card::reveal(&self.scroll, row, end);
            } else {
                self.scroll.scroll_to_item(slot);
            }
        } else if index < self.len()
            && !self.file_rows().reveal(
                &self.scroll,
                self.file_slot(),
                index,
                px(card::CLEARANCE + 1.),
            )
        {
            // A history restore can precede the first layout of the file group.
            self.pending_reveal.set(Some(index));
        }
    }
    fn columns(&self) -> usize {
        self.columns
    }
    fn page_rows(&self) -> usize {
        // Page travel keeps one complete row in common with the previous page.
        let room = f32::from(self.scroll.bounds().size.height) - 2. * card::CLEARANCE;
        ((room / self.row_height()).floor() - 1.).max(1.) as usize
    }
    fn travel(&self, key: &str, cursor: Option<usize>) -> Option<usize> {
        home_travel(
            key,
            cursor,
            self.len(),
            self.pin_count(),
            self.columns,
            self.page_rows(),
        )
    }
    fn supports(&self, command: &Command) -> bool {
        matches!(command, Command::SetFolderView(_))
    }
    fn modern_menu(&self) -> bool {
        let selected = &self.view.selection.selected;
        !(self as &dyn Collection).has_shell_files()
            && selected.first().is_some_and(|&i| {
                i >= self.pin_count()
                    || selected.len() == 1
                        && self.item(i).is_some_and(|pin| pin.place.is_absolute())
            })
    }
    fn apply(&mut self, command: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if matches!(
            command,
            Command::OpenSelection | Command::NewWindowSelection
        ) && (self as &dyn Collection).has_shell_files()
            && let Some(objects) = self.objects()
        {
            items::show_objects(
                &self.view,
                objects,
                crate::page::shell::Action::Open,
                window,
                cx,
            );
            return true;
        }
        let Command::SetFolderView(mode) = *command else {
            return false;
        };
        self.view.mode = mode;
        self.view.reset_input();
        self.view.focus.focus(window, cx);
        cx.notify();
        true
    }
}

fn home_travel(
    key: &str,
    cursor: Option<usize>,
    count: usize,
    pins: usize,
    columns: usize,
    page_rows: usize,
) -> Option<usize> {
    let Some(index) = cursor else {
        return items::travel(key, cursor, count, columns, page_rows);
    };
    if index < pins && matches!(key, "left" | "right" | "home" | "end") {
        return items::travel(key, cursor, pins, columns.max(2), page_rows);
    }
    if index >= pins && matches!(key, "pageup" | "pagedown") {
        return items::travel(key, Some(index - pins), count - pins, 1, page_rows)
            .map(|i| i + pins);
    }
    if key == "home" || key == "end" {
        return items::travel(key, cursor, count, 1, page_rows);
    }
    let grid_rows = pins.div_ceil(columns);
    let rows = grid_rows + count - pins;
    let row = if index < pins {
        index / columns
    } else {
        grid_rows + index - pins
    };
    let target = items::travel(key, Some(row), rows, 1, page_rows)?;
    Some(if target < grid_rows {
        let column = if index < pins { index % columns } else { 0 };
        (target * columns + column).min(pins - 1)
    } else {
        pins + target - grid_rows
    })
}

const HEADING_TOP: f32 = 3.;
const HEADING_HEIGHT: f32 = 42.;
const PIN_GAP: f32 = 2.;
const TILE_HEIGHT: f32 = 58.;
const TILE_ICON: f32 = 48.;
const ROW_HEIGHT: f32 = 44.;
const ROW_ICON: f32 = 32.;

#[derive(Clone, Copy)]
struct Layout {
    indent: f32,
    columns: usize,
    stride: f32,
    metadata: card::Columns,
    narrow: bool,
}

impl Layout {
    fn measure(width: f32, mode: FolderView, scale: f32, single: bool) -> Self {
        let narrow = width < 225.;
        let indent = 54.;
        let available = (width - indent - 12.).max(1.);
        let (stride, columns) = if mode == FolderView::Tiles {
            card::grid(width)
        } else {
            let stride = match mode {
                FolderView::Details | FolderView::Content => available,
                FolderView::Small | FolderView::Zoomed(..=32) | FolderView::List => 229.,
                _ => mode.item_width(scale) + 4.,
            }
            .min(available);
            (stride, (available / stride).floor().max(1.) as usize)
        };
        Self {
            indent,
            columns,
            stride,
            metadata: card::Columns::measure(width, scale, single),
            narrow,
        }
    }
}

impl Render for HomePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let scale = window.scale_factor();
        let mode = self.view.mode;
        let width = self.view.layout(window, cx);
        self.arrange_filters(width, window, cx);
        let layout = Layout::measure(width, mode, scale, self.view.compact);
        self.columns = layout.columns;
        crate::page::history::finish(self, cx);
        let pins = self.pin_count();
        if self.loading && self.contents.pins.is_empty() && !self.settings.collapsed {
            let size = IconSize::new(mode.icon_size(scale).unwrap_or(16.), scale);
            self.source.read(cx).first_size.set(Some(size));
        }
        // A cached tab can lay out a frame before the workspace moves
        // keyboard focus into it. Apply the opening scroll on that frame.
        let opening = (pins > 0 || !self.loading) && std::mem::take(&mut self.opening);
        let reveal_group = opening
            && pins > 0
            && mode == FolderView::Tiles
            && self.last_navigation.is_none()
            && self.view.selection.cursor.is_none();
        if let Some(index) = self.pending_reveal.get() {
            cx.on_next_frame(window, move |page, _, cx| {
                if page.pending_reveal.get() == Some(index) {
                    page.pending_reveal.set(None);
                    if page.file_rows().reveal(
                        &page.scroll,
                        page.file_slot(),
                        index,
                        px(card::CLEARANCE + 1.),
                    ) {
                        cx.notify();
                    }
                }
            });
        }
        let mut pictures = self.images(0..pins, window, cx);
        let mut sections = Vec::<AnyElement>::new();
        sections.push(self.heading(theme, window, cx));
        for start in (0..pins).step_by(self.columns) {
            let (indent, gap) = if mode == FolderView::Tiles {
                (card::INSET, card::GAP)
            } else {
                (layout.indent, 4.)
            };
            let mut row = div().flex_none().flex().pl(px(indent)).gap(px(gap));
            for index in start..(start + self.columns).min(pins) {
                let Some(item) = self.item(index) else {
                    continue;
                };
                let Some(artwork) = pictures.next() else {
                    break;
                };
                let theme = self.item_theme(index, theme, window);
                let tile = if mode == FolderView::Tiles {
                    self.pin_tile(index, item, artwork, layout, theme, window)
                } else {
                    self.pin_in_view(index, item, artwork.image, layout, theme, window)
                };
                row = row.child(self.with_actions(tile, index, theme, window, cx));
            }
            sections.push(row.mb(px(PIN_GAP)).into_any_element());
        }
        sections.push(self.tabs(theme, scale, cx));
        if !self.settings.files_collapsed {
            let rows = self.file_rows();
            if rows.count > 0 {
                sections.push(self.column_row(theme, layout, cx));
                let view = cx.entity();
                sections.push(
                    crate::virtual_panel::visible(
                        gpui::relative(1.),
                        rows.height(),
                        move |area, window, cx| {
                            view.update(cx, |page, cx| {
                                page.visible_files(area, layout, theme, window, cx)
                            })
                        },
                    )
                    .into_any_element(),
                );
            } else if !self.loading {
                let (title, help, illustration) = match self.settings.list {
                    HomeList::Recent => (
                        tr(Text::RecentEmpty),
                        Some(tr(Text::RecentEmptyHelp)),
                        Icon::NoRecent,
                    ),
                    HomeList::Favorites => (
                        tr(Text::FavoritesEmpty),
                        Some(tr(Text::FavoritesEmptyHelp)),
                        Icon::NoFavorites,
                    ),
                    HomeList::Shared => (
                        tr(Text::SharedEmpty),
                        Some(tr(Text::SharedEmptyHelp)),
                        Icon::NoShared,
                    ),
                };
                let (title, help) = if self.settings.filter.is_some() {
                    (tr(Text::NoSearchMatch), None)
                } else {
                    (title, help)
                };
                sections.push(
                    div()
                        .flex_none()
                        .w_full()
                        .pl(px(ROW_ICON.min((width - 380.).max(0.))))
                        .child(crate::info::empty(
                            "home-empty",
                            title,
                            help,
                            scale,
                            |side| command_icon(illustration, side, true, theme),
                        ))
                        .into_any_element(),
                );
            }
        }
        div()
            .id("home")
            .role(Role::Pane)
            .aria_label(tr(Text::Home))
            .track_focus(&self.view.focus)
            .on_key_down(cx.listener(Self::keyboard))
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .relative()
            .overflow_hidden()
            .bg(rgb(theme.surface))
            .text_color(rgb(theme.text))
            .font(crate::text_mode::control_font())
            .text_size(px(crate::text_mode::CAPTION_SIZE))
            .when(reveal_group, |page| {
                let rows = pins.div_ceil(self.columns);
                let height = HEADING_TOP
                    + HEADING_HEIGHT
                    + 2. * PIN_GAP
                    + rows as f32 * (TILE_HEIGHT + PIN_GAP);
                page.child(card::open_group(self.scroll.clone(), px(height)))
            })
            .child(crate::text_mode::grayscale_text(
                crate::item_view::access::list(
                    div().id("home-scroll"),
                    tr(Text::ItemsView),
                    self.len(),
                )
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(items::background_press),
                )
                .on_click(cx.listener(items::clear))
                .children(sections)
                .child(div().flex_none().h(px(7.))),
            ))
            .child(self.view.surface.layer(&self.scroll, None, cx))
            .child(scrollbar::indicator(&self.scroll, self.last_navigation))
            .children(self.popup(133., theme, window, cx))
    }
}

fn shell_image(state: Option<IconState>, size: f32) -> AnyElement {
    if let Some(image) = state.and_then(IconState::ready) {
        img(image).size(px(size)).flex_none().into_any_element()
    } else {
        div().size(px(size)).flex_none().into_any_element()
    }
}

fn symbol(glyph: &'static str) -> Div {
    div()
        .flex_none()
        .font_family("Segoe Fluent Icons")
        .text_size(px(16.))
        .line_height(px(16.))
        .child(glyph)
}

/// Home uses the outlined status symbols on a transparent surface. imageres.dll
/// includes a white background on these resources, even in the dark theme.
fn sync_glyph(state: u32) -> Option<(&'static str, u32)> {
    const CLOUD: u32 = 0x0078D7;
    const AVAILABLE: u32 = 0x188F2A;
    match state {
        1 => Some(("\u{E753}", CLOUD)),
        2 => Some(("\u{E930}", AVAILABLE)),
        4 | 5 | 6 | 10 => Some(("\u{E895}", CLOUD)),
        _ => None,
    }
}

fn status_image(index: usize, item: &HomeItem, image: Option<IconState>) -> AnyElement {
    let Some((_, name)) = item.status.and_then(provider_status) else {
        return div().size(px(16.)).flex_none().into_any_element();
    };
    let glyph = if let Some((text, color)) = item.status.and_then(sync_glyph) {
        symbol(text).text_color(rgb(color)).into_any_element()
    } else {
        shell_image(image, 16.)
    };
    div()
        .id(("home-provider", index))
        .role(Role::Image)
        .aria_label(name)
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(glyph)
        .tooltip(move |_, cx| view::tooltip(name, "", cx))
        .into_any_element()
}

/// Explorer's command bar owns the trigger's position. Opening from the keyboard uses
/// the exact same measured bounds as opening it with a mouse.
pub(crate) fn filter_icon(page: &Entity<HomePage>, cx: &App) -> Icon {
    if page.read(cx).settings.filter.is_some() {
        Icon::ActiveFilter
    } else {
        Icon::HomeFilter
    }
}

impl HomePage {
    fn with_actions(
        &self,
        tile: Stateful<Div>,
        index: usize,
        theme: Theme,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let weak = cx.weak_entity();
        let tile = tile.tooltip(move |_, cx| {
            let label = weak
                .read_with(cx, |home, _| {
                    home.item(index).map(|item| {
                        if item.place.is_absolute() {
                            item.place.display().to_string()
                        } else {
                            item.name.to_string()
                        }
                    })
                })
                .ok()
                .flatten()
                .unwrap_or_default();
            view::tooltip(&label, "", cx)
        });
        let current =
            self.view.focus.is_focused(window) && self.view.selection.cursor == Some(index);
        let tile = items::item(tile, cx.weak_entity(), index, self, theme, window, cx);
        card::frame(tile, current, window)
    }

    fn heading(&self, theme: Theme, window: &Window, cx: &Context<Self>) -> AnyElement {
        let focused = self.view.selection.cursor.is_none() && self.view.focus.is_focused(window);
        let chevron = if self.settings.collapsed {
            Icon::SectionClosed
        } else {
            Icon::SectionOpen
        };
        div()
            .id("home-heading")
            .role(Role::Button)
            .aria_label(tr(Text::QuickAccess))
            .aria_expanded(!self.settings.collapsed)
            .when(focused, |row| row.aria_active_descendant())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(20.))
            .self_start()
            .ml(px(11.))
            .mt(px(HEADING_TOP))
            .mb(px(PIN_GAP))
            .pl(px(11.))
            .pr(px(14.5))
            .h(px(HEADING_HEIGHT))
            .rounded(px(8.))
            .hover(move |s| s.bg(rgb(theme.hover)))
            .active(move |s| s.bg(rgb(theme.pressed)))
            .when(
                focused && window.is_window_active() && window.last_input_was_keyboard(),
                |row| row.shadow(focus::inset_bands(theme)),
            )
            .on_mouse_down(gpui::MouseButton::Right, Self::heading_press(false, cx))
            .on_click(cx.listener(|page, _, window, cx| {
                cx.stop_propagation();
                page.toggle_pins(window, cx);
            }))
            .relative()
            .child(self.view.surface.measure(None))
            .child(div().child(icon(chevron, 16., rgb(theme.text))))
            .child(
                div()
                    .pt(px(1.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(14.))
                    .child(tr(Text::QuickAccess)),
            )
            .into_any_element()
    }

    fn column_row(&self, theme: Theme, layout: Layout, cx: &Context<Self>) -> AnyElement {
        let header = |index: usize, label: &'static str| {
            div()
                .id(("home-column", index))
                .role(Role::ColumnHeader)
                .aria_label(label)
                .aria_column_index(index)
                .text_size(px(14.))
                .text_color(rgb(theme.text))
                .min_w_0()
                .truncate()
                .child(label)
                .when(index < 2, |header| {
                    header
                        .hover(move |s| s.bg(rgb(theme.hover)))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            let name = index == 0;
                            page.settings.descending = if page.settings.order_by_name == name {
                                !page.settings.descending
                            } else {
                                !name
                            };
                            page.settings.order_by_name = name;
                            page.rebuild(None);
                            cx.notify();
                        }))
                })
        };
        div()
            .id("home-columns")
            .role(Role::Row)
            .flex_none()
            .flex()
            .items_center()
            .relative()
            .child(self.view.surface.measure(None))
            .pl(px(layout.indent + 31. + self.view.check_width()))
            .pr(px(12. + self.row_end()))
            .pb(px(5.))
            .h(px(40.))
            .mb(px(if self.view.compact { 8.5 } else { 9. }))
            .when(self.view.checkboxes, |row| {
                row.child(
                    items::check_header(self, self.pin_count(), cx)
                        .absolute()
                        .left(px(layout.indent))
                        .top(px(10.)),
                )
            })
            .child(header(0, tr(Text::Name)).flex_1())
            .children(
                [
                    Some(tr(Text::DateAccessed)),
                    self.view.compact.then(|| tr(Text::FileLocation)),
                    Some(tr(Text::Account)),
                    Some(tr(Text::Activity)),
                ]
                .into_iter()
                .flatten()
                .take(layout.metadata.count)
                .enumerate()
                .map(|(i, label)| {
                    header(i + 1, label)
                        .flex_none()
                        .w(px(layout.metadata.width))
                }),
            )
            .into_any_element()
    }

    fn cell(&self, index: usize, item: &HomeItem, window: &Window) -> Stateful<Div> {
        let selected = self.view.selection.selected.contains(&index);
        let cell = div()
            .id(("home-item", index))
            .aria_label(item.name.clone())
            .aria_description(item.detail.clone())
            .relative()
            .flex()
            .flex_none()
            .min_w_0()
            .items_center()
            .overflow_hidden();
        card::style(cell, selected, window)
    }

    fn pin_in_view(
        &self,
        index: usize,
        item: &HomeItem,
        image: IconState,
        layout: Layout,
        theme: Theme,
        window: &Window,
    ) -> Stateful<Div> {
        use crate::{
            folder_views::{captions, flow::TileKind},
            item_view::{self, Caption, ContentField},
        };
        let mode = self.view.mode;
        let scale = window.scale_factor();
        let width = (layout.stride - 4.).max(1.);
        let side = mode.icon_size(scale).unwrap_or(16.);
        let glyph = crate::item_icon::item_icon(image.ready(), None, side, scale, false);
        let caption = Caption {
            status: None,
            text: item.name.clone(),
            matches: Vec::new(),
            editor: None,
        };
        let mut height = mode.pitch_y(scale, self.view.compact);
        let wrap = if mode.spreads() {
            crate::list_text::Measurer::new(scale).map(|mut gdi| {
                let wrap = captions::Wrap::new(&item.name, mode.label_width(scale), &mut gdi);
                height += captions::line_height(scale) * (wrap.lines().saturating_sub(1) as f32);
                wrap
            })
        } else {
            None
        };
        let row = self.cell(index, item, window).w(px(width)).h(px(height));
        if mode == FolderView::Details {
            return row.child(item_view::columns::name(
                item_view::access::Property::name(window),
                width,
                self.view.checkboxes,
                caption,
                item_view::columns::icon(glyph, scale),
                theme,
            ));
        }
        let fields = [ContentField::new(1, "", item.detail.clone())];
        item_view::Item {
            caption,
            glyph,
            width,
            height,
            wrap,
            field_kind: TileKind::Name,
            description: item.detail.clone(),
            fields: &fields,
            checks: self.view.checkboxes,
            status_slot: false,
            meter: None,
        }
        .render(row, mode, theme, window)
    }

    fn pin_tile(
        &self,
        index: usize,
        item: &HomeItem,
        artwork: Artwork,
        layout: Layout,
        theme: Theme,
        window: &Window,
    ) -> Stateful<Div> {
        self.cell(index, item, window)
            .w(px(layout.stride - card::GAP))
            .h(px(TILE_HEIGHT))
            .pl(px(self.view.check_width() + card::STATUS))
            .child(status_image(index, item, artwork.status))
            .child(
                div()
                    .flex_none()
                    .ml(px(14.))
                    .size(px(TILE_ICON))
                    .child(shell_image(Some(artwork.image), TILE_ICON)),
            )
            .child(
                div()
                    .ml(px(12.))
                    .flex_1()
                    .min_w_0()
                    .max_w(px(116.))
                    .pb(px(2.))
                    .child(
                        div()
                            .truncate()
                            .line_height(px(16.))
                            .child(item.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .line_height(px(16.))
                            .text_color(rgb(theme.card_caption()))
                            .child(item.detail.clone()),
                    )
                    .child(
                        div()
                            .h(px(14.))
                            .pt(px(3.))
                            .pl(px(4.))
                            .children(item.pinned.then(|| {
                                crate::icons::pin_badge(
                                    theme,
                                    self.view.selection.selected.contains(&index),
                                )
                            })),
                    ),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn file_row(
        &self,
        index: usize,
        item: &HomeItem,
        artwork: Artwork,
        layout: Layout,
        theme: Theme,
        window: &Window,
        volumes: &Volumes,
        cut: bool,
    ) -> Stateful<Div> {
        let location = if item.place.is_absolute() && item.detail.as_bytes().get(1) == Some(&b':') {
            let volume = volumes.label(item.place.ancestors().last().unwrap_or(&item.place));
            SharedString::from(format!("{volume}{}", &item.detail[2..]))
        } else {
            item.detail.clone()
        };
        let path = item.display_path();
        let display = if self.view.extensions {
            path.file_name()
        } else {
            path.file_stem()
        };
        let caption = match display.and_then(|n| n.to_str()) {
            Some(label) if label != item.name.as_str() => SharedString::from(label.to_owned()),
            _ => item.name.clone(),
        };
        let metadata = [
            Some(item.accessed_label()),
            self.view.compact.then(|| location.clone()),
            Some(item.account.clone()),
            Some(item.activity.clone()),
        ]
        .into_iter()
        .flatten()
        .take(layout.metadata.count)
        .map(|value| layout.metadata.value(value, theme))
        .collect::<Vec<_>>();
        let icon = self.row_icon();
        let detail = (!self.view.compact).then_some(location);
        self.cell(index, item, window)
            .h(px(self.row_height() - self.row_gap()))
            .pl(px(card::STATUS + self.view.check_width()))
            .pr(px(self.row_end()))
            .child(status_image(index, item, artwork.status))
            .child(
                div()
                    .ml(px(14.))
                    .flex_none()
                    .relative()
                    .top(px(if self.view.compact { 0.5 } else { 0. }))
                    .child(crate::item_icon::item_icon(
                        artwork.image.ready(),
                        artwork.link.filter(|_| item.link()),
                        icon,
                        window.scale_factor(),
                        cut,
                    )),
            )
            .child(card::caption(caption, detail, layout.narrow, theme))
            .children(metadata)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_crosses_last_short_row_and_recent_files() {
        assert_eq!(home_travel("down", Some(5), 10, 7, 3, 4), Some(6));
        assert_eq!(home_travel("down", Some(6), 10, 7, 3, 4), Some(7));
        assert_eq!(home_travel("up", Some(7), 10, 7, 3, 4), Some(6));
        assert_eq!(home_travel("up", Some(1), 10, 0, 3, 4), Some(0));
        assert_eq!(home_travel("end", Some(2), 10, 7, 3, 4), Some(6));
        assert_eq!(home_travel("end", Some(7), 10, 7, 3, 4), Some(9));
        assert_eq!(home_travel("right", Some(0), 10, 7, 1, 4), Some(1));
        assert_eq!(home_travel("right", Some(6), 10, 7, 1, 4), Some(6));
        assert_eq!(home_travel("right", Some(3), 10, 0, 3, 4), Some(3));
    }

    #[test]
    fn narrow_windows_reserve_space_for_name_before_optional_columns() {
        for width in [120., 230., 350., 510., 600., 760., 840., 1000., 1250.] {
            let layout = Layout::measure(width, FolderView::Tiles, 1.5, false);
            assert!(layout.columns > 0);
            if layout.columns > 1 {
                assert!(layout.stride * layout.columns as f32 + card::INSET - 3. <= width);
            }
            let remaining =
                width - layout.indent - layout.metadata.count as f32 * layout.metadata.width;
            assert!(remaining >= 200. || width < 260.);
        }
    }

    #[test]
    fn online_documents_use_the_label_and_never_the_url_for_artwork() {
        let online = HomeItem {
            place: "https://example.invalid/document?id=7".into(),
            name: "Meeting.docx".into(),
            ..Default::default()
        };
        assert_eq!(Kind::of(online.display_path()), Kind::Word);
        assert!(online.link());
        let size = IconSize::new(32., 2.);
        assert!(online.artwork_key(32., 2.) == IconKey::for_extension("docx".as_ref(), size));
        let folder = HomeItem {
            place: "::{virtual}".into(),
            ..Default::default()
        };
        assert!(!folder.link());
        assert!(folder.artwork_key(32., 2.) == IconKey::folder(size));
        let local = |path: &str| HomeItem {
            place: path.into(),
            ..Default::default()
        };
        assert!(!local(r"C:\Local\Report.docx").link());
        assert!(local(r"C:\Local\Report.LNK").link());
        assert!(local(r"C:\Local\Report.URL").link());
    }

    #[test]
    fn file_kind_uses_extension_even_if_hidden_in_caption() {
        assert_eq!(Kind::of(Path::new("report.DoCX")), Kind::Word);
        assert_eq!(Kind::of(Path::new("sheet.XLSX")), Kind::Excel);
        assert_eq!(Kind::of(Path::new("photo.JPEG")), Kind::Pictures);
        assert_eq!(Kind::of(Path::new("clip.mkv")), Kind::Videos);
        assert_eq!(Kind::of(Path::new("file")), Kind::Other);
    }
}
