//! The Recycle Bin is a Shell namespace. Keep its opaque IDs, typed ordering, verbs
//! and locale-specific descriptions. No action is reconstructed from a displayed name.

use crate::locale::{Text, tr, trf};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Render,
    Role, StatefulInteractiveElement, Styled, WeakEntity, Window, div, px, rgb,
};

use crate::{
    app::{Command, RSExplorer},
    fluent::Theme,
    folder_views::{FolderView, flow::TileKind},
    item_view::ContentField,
    listing::{Details, Entry, NaturalName, Record, SortSpec},
    owner_hwnd,
    page::{
        grid::{self, PlaceField, Usual},
        items::{self, Collection, Items, Target},
        shell::{receive, shell_worker},
    },
    shell::columns::Value as Cell,
    shell_icons::IconKey,
};

const USUAL: Usual = Usual {
    mode: FolderView::Details,
    sort: 0,
    group: None,
};

/// These are read of every item. Layouts other than Details, and the tooltip, have them too.
const LOCATION: &str = "System.Recycle.DeletedFrom";
const DELETED: &str = "System.Recycle.DateDeleted";
const SIZE: &str = "System.Size";
const TYPE: &str = "System.ItemType";
const MODIFIED: &str = "System.DateModified";
const ALWAYS: [&str; 5] = [LOCATION, DELETED, SIZE, TYPE, MODIFIED];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RecycleId(Arc<[u8]>);

struct RecycledItem {
    id: RecycleId,
    name: String,
    /// Where it is kept until it is restored.
    path: PathBuf,
    folder: bool,
    bytes: Option<u64>,
    special_icon: Option<String>,
    /// For each column of the folder, if it was read.
    cells: Vec<Option<Cell>>,
    fields: Arc<[PlaceField]>,
}

impl grid::Row for Arc<RecycledItem> {
    fn rank(&self) -> (u8, NaturalName) {
        (0, NaturalName::new(&self.name))
    }
    fn cell(&self, field: usize) -> Option<&Cell> {
        self.cells.get(field)?.as_ref()
    }
}

impl grid::FilterRow for RecycledItem {
    fn value_for_filter(
        &self,
        field: usize,
        today: Option<&crate::search::Date>,
    ) -> crate::listing::groups::Value {
        use crate::listing::groups::Value;
        match self.fields.get(field) {
            Some(_) if field == 0 => Value::name(&self.name),
            Some(kind) => kind.value(self.cells.get(field).and_then(Option::as_ref), today),
            None => Value::missing(),
        }
    }
}

impl RecycledItem {
    fn in_scope(&self, query: &str) -> bool {
        query.is_empty() || self.name.to_lowercase().contains(query)
    }
    fn caption(&self, extensions: bool) -> &str {
        if self.folder || extensions {
            return &self.name;
        }
        Path::new(&self.name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&self.name)
    }

    fn text(&self, column: usize) -> &str {
        match self.cells.get(column) {
            _ if column == 0 => &self.name,
            Some(Some(cell)) => &cell.text,
            _ => "",
        }
    }
    /// What it has in the column for a property.
    fn said(&self, property: &str) -> &str {
        let named = |field: &PlaceField| field.name.as_deref() == Some(property);
        self.fields
            .iter()
            .position(named)
            .map_or("", |column| self.text(column))
    }
    fn glyph(&self, points: crate::shell_icons::IconSize) -> IconKey {
        if let Some(place) = &self.special_icon {
            IconKey::place(place, points)
        } else if self.folder {
            IconKey::folder(points)
        } else {
            IconKey::for_extension(
                Path::new(&self.name).extension().unwrap_or_default(),
                points,
            )
        }
    }
}

#[derive(Clone, Copy)]
enum ItemAction {
    Properties,
    Restore,
    Share,
    Run(crate::shell::commands::Action),
    Cut,
    Delete,
    Empty,
    ContextMenu(Point<Pixels>, f32, bool),
}

pub(crate) struct RecycleBinPage {
    view: Items,
    all: Arc<[Arc<RecycledItem>]>,
    query: String,
    rows: Vec<Arc<RecycledItem>>,
    /// The columns that were read of each item.
    read: BTreeSet<usize>,
    loading: bool,
    running: bool,
    cancel: Arc<AtomicBool>,
}

impl Drop for RecycleBinPage {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl RecycleBinPage {
    pub(crate) fn new(pane: WeakEntity<RSExplorer>, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            view: Items::new(pane, cx, USUAL.mode, Some(SortSpec::default())),
            all: Arc::default(),
            query: String::new(),
            rows: Vec::new(),
            read: BTreeSet::new(),
            loading: false,
            running: false,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        page.view.unopened = true;
        page.refresh_now(cx);
        page
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.view.focus.clone()
    }
    /// What the folder calls the column for a property.
    fn label_of(&self, property: &str) -> Option<&str> {
        let now = self.view.arrangement.as_ref()?;
        Some(&now.fields[now.position(property)?].label)
    }
    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.len(), self.view.selection.selected.len())
    }
    pub(crate) fn has_selection(&self) -> bool {
        !self.view.selection.selected.is_empty()
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub(crate) fn busy(&self) -> bool {
        self.loading || self.running
    }

    pub(crate) fn can_empty(&self) -> bool {
        self.query.is_empty() && self.view.grid.filters.empty() && !self.busy() && !self.is_empty()
    }

    pub(crate) fn filter(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.to_lowercase();
        self.rebuild();
        self.view.grid.top();
        cx.notify();
    }

    fn rebuild(&mut self) {
        let today = crate::search::local_date(std::time::SystemTime::now());
        let rows: Vec<_> = self
            .all
            .iter()
            .filter(|row| {
                row.in_scope(&self.query)
                    && grid::FilterRow::include(*row, &self.view.grid.filters, today.as_ref())
            })
            .cloned()
            .collect();
        let (rows, groups) = match &self.view.arrangement {
            Some(now) => now.arrange(rows),
            None => (rows, Default::default()),
        };
        let positions: HashMap<_, _> = rows
            .iter()
            .enumerate()
            .map(|(i, row)| (&row.id, i))
            .collect();
        self.view
            .selection
            .remap(|index| positions.get(&self.rows.get(index)?.id).copied());
        self.rows = rows;
        self.view.rows_changed();
        self.view.grid.groups.replace(groups);
    }

    /// The columns that are shown, sorted by or grouped by.
    fn needed(&self) -> Option<BTreeSet<usize>> {
        let now = self.view.arrangement.as_ref()?;
        let shown = self.view.grid.layout.columns().map(|(field, _)| field);
        Some(
            shown
                .chain([now.sort.field])
                .chain(now.group.map(|by| by.field))
                .collect(),
        )
    }

    /// An item has hundreds of columns. One is read when it is first asked for.
    fn read_or_rebuild(&mut self, cx: &mut Context<Self>) {
        if self
            .needed()
            .is_some_and(|needed| !needed.is_subset(&self.read))
        {
            self.refresh_now(cx);
        } else {
            self.rebuild();
        }
    }

    pub(crate) fn refresh_now(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let token = cancel.clone();
        self.loading = true;
        let needed = self.needed();
        let result = shell_worker(move || native::enumerate(needed, &cancel));
        cx.spawn(async move |this, cx| {
            let result = receive(result).await;
            if token.load(Ordering::Relaxed) {
                return;
            }
            let _ = this.update(cx, |page, cx| {
                page.loading = false;
                match result {
                    Ok(found) => {
                        page.view.open_as(found.opening);
                        page.read = found.read;
                        page.all = found.items.into_iter().map(Arc::new).collect();
                        page.rebuild();
                        if let Some(cursor) = page.view.selection.cursor {
                            page.reveal(cursor);
                        }
                    }
                    Err(error) => page.view.report(error, cx),
                }
                page.view.unopened = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn invoke(&mut self, action: ItemAction, all: bool, window: &Window, cx: &mut Context<Self>) {
        if self.busy()
            || self.is_empty()
            || (matches!(action, ItemAction::Empty) && !self.can_empty())
        {
            return;
        }
        let ids = if matches!(action, ItemAction::Empty) {
            Vec::new()
        } else if all {
            self.rows.iter().map(|item| item.id.clone()).collect()
        } else {
            if !self.has_selection() {
                return;
            }
            self.view
                .selection
                .selected
                .iter()
                .filter_map(|&i| self.rows.get(i).map(|r| r.id.clone()))
                .collect()
        };
        let Some(owner) = owner_hwnd(window) else {
            return;
        };
        self.running = true;
        self.view.reset_input();
        let result = shell_worker(move || native::invoke(ids, action, all, owner));
        cx.spawn(async move |this, cx| {
            let result = receive(result).await;
            let _ = this.update(cx, |page, cx| {
                page.running = false;
                match result {
                    Ok(())
                        if !matches!(
                            action,
                            ItemAction::Properties
                                | ItemAction::Cut
                                | ItemAction::Share
                                | ItemAction::Run(_)
                        ) =>
                    {
                        page.refresh_now(cx)
                    }
                    Ok(()) => {}
                    Err(error) => page.view.report(error, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Compresses what is selected, or sends it to a phone.
    pub(crate) fn run(
        &mut self,
        command: crate::shell::commands::Action,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.invoke(ItemAction::Run(command), false, window, cx);
    }
    fn has_folder(&self) -> bool {
        let selected = &self.view.selection.selected;
        selected
            .iter()
            .any(|&index| self.rows.get(index).is_some_and(|row| row.folder))
    }
    pub(crate) fn restore_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.invoke(ItemAction::Restore, false, window, cx);
    }
    pub(crate) fn restore_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.invoke(ItemAction::Restore, true, window, cx);
    }
    pub(crate) fn empty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_empty() {
            self.invoke(ItemAction::Empty, true, window, cx);
        }
    }
}

impl Collection for RecycleBinPage {
    fn loading(&self, _: &gpui::App) -> bool {
        self.loading
    }
    fn identity(&self, index: usize) -> Option<crate::app::position::Identity<'_>> {
        Some(crate::app::position::Identity::Shell(
            &self.rows.get(index)?.id.0,
        ))
    }
    fn settings(&self) -> crate::page::history::Settings {
        crate::page::history::Settings::Place
    }
    fn restore_settings(&mut self, _: crate::page::history::Settings, cx: &mut Context<Self>) {
        self.read_or_rebuild(cx);
    }
    fn items(&self) -> &Items {
        &self.view
    }
    fn items_mut(&mut self) -> &mut Items {
        &mut self.view
    }
    fn len(&self) -> usize {
        self.rows.len()
    }
    fn label(&self, index: usize) -> &str {
        self.rows[index].caption(self.view.extensions)
    }
    fn bytes(&self, index: usize) -> Option<u64> {
        self.rows.get(index)?.bytes
    }
    fn target(&self, index: usize) -> Option<Target<'_>> {
        (index < self.len()).then_some(Target::ShellItem)
    }
    fn modern_menu(&self) -> bool {
        self.has_selection()
    }
    /// The pane beside the list names the file by where it was.
    fn entry(&self, index: usize) -> Option<Entry> {
        let row = self.rows.get(index)?;
        let was = Path::new(row.said(LOCATION)).join(&row.name);
        let modified = row
            .fields
            .iter()
            .position(|field| field.name.as_deref() == Some(MODIFIED))
            .and_then(|column| row.cells.get(column)?.as_ref()?.number);
        Some(Entry::new(Record {
            path: row.path.clone(),
            details: Details::Label(was.to_string_lossy().into()),
            kind: row.said(TYPE).into(),
            suffix: crate::listing::types::of(&row.path, row.folder).suffix,
            is_dir: row.folder,
            size: row.bytes,
            modified: modified.and_then(crate::shell::folder::time_from_ticks),
            sync: None,
        }))
    }
    fn context_menu(
        &mut self,
        at: Point<Pixels>,
        extended: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.invoke(
            ItemAction::ContextMenu(at, window.scale_factor(), extended),
            false,
            window,
            cx,
        );
    }
    fn supports(&self, command: &Command) -> bool {
        if self.view.can_arrange(command) || matches!(command, Command::SetFolderView(_)) {
            return !self.running;
        }
        if matches!(command, Command::Share) {
            return self.has_selection() && !self.busy() && !self.has_folder();
        }
        self.has_selection()
            && !self.busy()
            && matches!(
                command,
                Command::Properties | Command::Recycle | Command::Cut | Command::OpenSelection
            )
    }
    fn apply(&mut self, command: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.view.can_arrange(command) {
            return !self.running && grid::rearrange(self, command, window, cx);
        }
        match *command {
            Command::SetFolderView(mode) => {
                let last = std::mem::replace(&mut self.view.mode, mode);
                self.view.grid.change_view(last, mode);
                self.view.focus.focus(window, cx);
                self.view.reset_input();
                cx.notify();
            }
            Command::OpenSelection | Command::NewWindowSelection | Command::Properties => {
                self.invoke(ItemAction::Properties, false, window, cx)
            }
            Command::Recycle => self.invoke(ItemAction::Delete, false, window, cx),
            Command::Cut => self.invoke(ItemAction::Cut, false, window, cx),
            Command::Share => self.invoke(ItemAction::Share, false, window, cx),
            _ => return false,
        }
        true
    }
}

impl grid::Table for RecycleBinPage {
    fn choices(&self, field: usize, _: &gpui::App) -> grid::Choices {
        let query = self.query.clone();
        grid::choices(field, &self.view.grid, self.all.clone(), move |row| {
            row.in_scope(&query)
        })
    }
    fn refilter(&mut self, _: &mut Context<Self>) {
        self.rebuild();
    }
    fn arranged(&mut self, cx: &mut Context<Self>) {
        self.read_or_rebuild(cx);
    }
    fn fields_changed(&mut self, cx: &mut Context<Self>) {
        self.read_or_rebuild(cx);
    }
    fn property(&self, index: usize, field: usize) -> std::borrow::Cow<'_, str> {
        self.rows[index].text(field).into()
    }
    fn icon(&self, index: usize, points: f32, scale: f32) -> IconKey {
        self.rows[index].glyph(crate::shell_icons::IconSize::new(points, scale))
    }
    fn kind(&self, index: usize) -> TileKind {
        if self.rows[index].folder {
            TileKind::Name
        } else {
            TileKind::Properties
        }
    }
    fn info(&self, index: usize) -> grid::Info {
        let row = &self.rows[index];
        let mut fields = Vec::with_capacity(2);
        if self.view.mode == FolderView::Tiles {
            if !row.folder {
                fields.push(ContentField::new(1, "", row.said(TYPE).to_owned()));
                fields.push(ContentField::new(2, "", row.said(SIZE).to_owned()));
            }
        } else {
            if let Some(modified) = self.label_of(MODIFIED) {
                fields.push(ContentField::new(
                    4,
                    modified,
                    row.said(MODIFIED).to_owned(),
                ));
            }
            if let Some(size) = self.label_of(SIZE)
                && !row.folder
            {
                fields.push(ContentField::new(5, size, row.said(SIZE).to_owned()));
            }
        }
        grid::Info {
            fields,
            description: row.said(TYPE).to_owned().into(),
            meter: None,
        }
    }
    fn tooltip(&self, index: usize) -> Option<String> {
        let row = &self.rows[index];
        let lines = [LOCATION, DELETED, TYPE, SIZE]
            .into_iter()
            .filter_map(|property| {
                let value = row.said(property);
                if value.is_empty() {
                    return None;
                }
                let label = self.label_of(property)?;
                Some(trf(Text::LabelValue, &[&label, &value]))
            })
            .collect::<Vec<_>>();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

impl Render for RecycleBinPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let empty = if self.is_empty() && !self.loading {
            Some(if !self.view.grid.filters.empty() {
                tr(grid::FILTER_EMPTY)
            } else if self.query.is_empty() {
                tr(Text::PageIsEmpty)
            } else {
                tr(Text::NoSearchMatch)
            })
        } else {
            None
        };
        let title = tr(Text::RecycleBin);
        let status = empty.map(|text| grid::status(text, theme));
        div()
            .id("recycle-bin")
            .role(Role::Pane)
            .aria_label(title)
            .track_focus(&self.view.focus)
            .on_key_down(cx.listener(items::keyboard))
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(theme.surface))
            .text_color(rgb(theme.text))
            .text_size(px(12.))
            .font_family("Segoe UI")
            .child(grid::render(self, status, window, cx))
    }
}

mod native {
    use std::{
        collections::{BTreeSet, HashSet},
        ptr::{self, NonNull},
        slice,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    use windows::{
        Win32::{
            Foundation::{ERROR_FILE_NOT_FOUND, HWND},
            System::{Com::CoTaskMemFree, Ole::OleFlushClipboard, SystemServices::SFGAO_FOLDER},
            UI::{
                Shell::{
                    Common::{ITEMIDLIST, STRRET},
                    FOLDERID_RecycleBinFolder, IContextMenu, IEnumIDList, ILGetSize, IShellFolder,
                    IShellItem2, SHCONTF_FOLDERS, SHCONTF_INCLUDEHIDDEN, SHCONTF_NONFOLDERS,
                    SHCreateItemWithParent, SHCreateShellItemArray, SHEmptyRecycleBinW,
                    SHGDN_FORPARSING, SHGDN_INFOLDER, SHGetDesktopFolder, SHGetKnownFolderIDList,
                    StrRetToStrW,
                },
                WindowsAndMessaging::{
                    IDYES, IsWindow, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO, MessageBoxW,
                },
            },
        },
        core::{Error, HSTRING, PCWSTR, PWSTR},
    };

    use super::{ALWAYS, ItemAction, RecycleId, RecycledItem, SIZE, TYPE, USUAL};
    use crate::{
        locale::{Text, tr},
        page::grid::{Opening, PlaceField},
        shell::{
            Apartment,
            columns::{self, Column, Value as Cell},
            folder::Child,
            windows_error,
        },
    };

    struct Pidl(NonNull<ITEMIDLIST>);

    impl Pidl {
        fn from_shell(pidl: *mut ITEMIDLIST) -> Result<Self, String> {
            NonNull::new(pidl).map(Self).ok_or_else(|| {
                windows_error(
                    ERROR_FILE_NOT_FOUND,
                    "The Shell returned an empty item identifier",
                )
            })
        }

        fn as_ptr(&self) -> *const ITEMIDLIST {
            self.0.as_ptr()
        }

        fn bytes(&self) -> &[u8] {
            unsafe {
                slice::from_raw_parts(
                    self.as_ptr().cast(),
                    ILGetSize(Some(self.as_ptr())) as usize,
                )
            }
        }
    }

    impl Drop for Pidl {
        fn drop(&mut self) {
            unsafe { CoTaskMemFree(Some(self.as_ptr().cast())) };
        }
    }

    /// What the bin has, and how it is to be shown.
    pub(super) struct Found {
        pub items: Vec<RecycledItem>,
        pub opening: Opening,
        pub read: BTreeSet<usize>,
    }

    struct Folder {
        folder: IShellFolder,
    }

    impl Folder {
        fn open() -> Result<Self, String> {
            let folder = unsafe {
                let root = Pidl::from_shell(
                    SHGetKnownFolderIDList(&FOLDERID_RecycleBinFolder, 0, None)
                        .map_err(|error| failure("Could not find the Recycle Bin", error))?,
                )?;
                let desktop = SHGetDesktopFolder()
                    .map_err(|error| failure("Could not open the Windows Shell desktop", error))?;
                desktop
                    .BindToObject::<_, IShellFolder>(root.as_ptr(), None)
                    .map_err(|error| failure("Could not open the Recycle Bin", error))?
            };
            Ok(Self { folder })
        }

        fn children(&self) -> Result<Option<IEnumIDList>, String> {
            let flags = SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0 | SHCONTF_INCLUDEHIDDEN.0;
            let mut items = None;
            unsafe {
                self.folder
                    .EnumObjects(HWND::default(), flags as u32, &mut items)
            }
            .ok()
            .map_err(|error| failure("Could not enumerate the Recycle Bin", error))?;
            Ok(items)
        }

        fn item(
            &self,
            pidl: &Pidl,
            columns: &[Column],
            read: &BTreeSet<usize>,
            fields: &Arc<[PlaceField]>,
        ) -> Result<RecycledItem, String> {
            let mut name = STRRET::default();
            unsafe {
                self.folder
                    .GetDisplayNameOf(pidl.as_ptr(), SHGDN_INFOLDER, &mut name)
            }
            .map_err(|error| failure("Could not read a recycled item's name", error))?;
            let name = shell_string(name, pidl).ok_or_else(|| {
                windows_error(
                    ERROR_FILE_NOT_FOUND,
                    "The Shell returned a recycled item without a name",
                )
            })?;
            let item = unsafe {
                SHCreateItemWithParent::<_, IShellItem2>(None, &self.folder, pidl.as_ptr())
            }
            .ok();
            let child = Child {
                folder: &self.folder,
                pidl: pidl.as_ptr(),
            };
            let cells: Vec<_> = columns
                .iter()
                .enumerate()
                .map(|(index, column)| {
                    if !read.contains(&index) {
                        return None;
                    }
                    if column.name.as_deref() == Some(TYPE) {
                        // The words for it, rather than the extension it goes by.
                        return Some(Cell {
                            text: child.type_name()?.into(),
                            number: None,
                        });
                    }
                    column.value(item.as_ref()?)
                })
                .collect();
            let bytes = columns
                .iter()
                .position(|column| column.name.as_deref() == Some(SIZE))
                .and_then(|size| cells[size].as_ref()?.number);
            let mut flags = SFGAO_FOLDER.0;
            let folder = unsafe { self.folder.GetAttributesOf(&[pidl.as_ptr()], &mut flags) }
                .is_ok()
                && flags & SFGAO_FOLDER.0 != 0;
            let special_icon = if !folder
                && (!name.contains('.') || name.ends_with(".exe") || name.ends_with(".lnk"))
            {
                let mut value = STRRET::default();
                unsafe {
                    self.folder
                        .GetDisplayNameOf(pidl.as_ptr(), SHGDN_FORPARSING, &mut value)
                }
                .ok()
                .and_then(|_| shell_string(value, pidl))
            } else {
                None
            };
            Ok(RecycledItem {
                id: RecycleId(Arc::from(pidl.bytes())),
                name,
                path: child.path().unwrap_or_default(),
                folder,
                bytes: bytes.filter(|_| !folder),
                special_icon,
                cells,
                fields: fields.clone(),
            })
        }
    }

    fn next(items: &IEnumIDList) -> Result<Option<Pidl>, String> {
        let mut raw = [ptr::null_mut()];
        let mut count = 0;
        let result = unsafe { items.Next(&mut raw, Some(&mut count)) };
        let pidl = NonNull::new(raw[0]).map(Pidl);
        result
            .ok()
            .map_err(|error| failure("Could not read the next recycled item", error))?;
        match (count, pidl) {
            (0, _) => Ok(None),
            (1, Some(pidl)) => Ok(Some(pidl)),
            _ => Err(windows_error(
                ERROR_FILE_NOT_FOUND,
                "The Shell returned an invalid recycled item",
            )),
        }
    }

    fn shell_string(value: STRRET, pidl: &Pidl) -> Option<String> {
        shell_text(value, Some(pidl.as_ptr()))
    }

    /// A Shell text out of a STRRET, whose offset form names its text by the item it belongs to
    /// and so needs no pidl for a column title.
    fn shell_text(mut value: STRRET, pidl: Option<*const ITEMIDLIST>) -> Option<String> {
        let mut text = PWSTR::null();
        let result = unsafe { StrRetToStrW(&mut value, pidl, &mut text) };
        let string = if result.is_ok() && !text.is_null() {
            Some(String::from_utf16_lossy(unsafe { text.as_wide() }))
        } else {
            None
        };
        unsafe { CoTaskMemFree(Some(text.0.cast())) };
        string.filter(|string| !string.is_empty())
    }

    /// Everything in the bin, in no order. `needed` are the columns to read, or none if it is
    /// not known yet how the bin was left.
    pub(super) fn enumerate(
        needed: Option<BTreeSet<usize>>,
        cancel: &AtomicBool,
    ) -> Result<Found, String> {
        let _apartment = Apartment::ole()?;
        let folder = Folder::open()?;
        let columns = columns::all(&folder.folder);
        let place = std::path::Path::new(crate::listing::RECYCLE_PLACE);
        let opening = Opening::read(place, &columns, USUAL);
        let mut read = needed.unwrap_or_else(|| opening.needed().collect());
        read.extend(ALWAYS.iter().filter_map(|name| {
            columns
                .iter()
                .position(|column| column.name.as_deref() == Some(name))
        }));
        let mut found = Found {
            items: Vec::new(),
            opening,
            read,
        };
        let Some(children) = folder.children()? else {
            return Ok(found);
        };
        while let Some(pidl) = next(&children)? {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let item = folder.item(&pidl, &columns, &found.read, found.opening.fields())?;
            found.items.push(item);
        }
        Ok(found)
    }

    /// The list may have changed since the user selected it. Rebind every requested
    /// PIDL from one fresh enumeration. If any identity vanished, invoke no verb.
    pub(super) fn invoke(
        ids: Vec<RecycleId>,
        action: ItemAction,
        all: bool,
        owner: isize,
    ) -> Result<(), String> {
        crate::shell::capture::allow_operation("Recycle Bin command")?;
        let _apartment = Apartment::ole()?;
        let hwnd = HWND(owner as *mut _);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return Err(String::new());
        }
        if matches!(action, ItemAction::Empty) {
            return empty(owner);
        }
        if ids.is_empty() {
            return Ok(());
        }
        // Restoring everything is the one question Explorer asks itself. The Shell asks before it
        // deletes, and restoring a selection asks nothing.
        if all && matches!(action, ItemAction::Restore) {
            let prompt = tr(Text::RestoreAllAsk);
            let text = prompt.encode_utf16().chain([0]).collect::<Vec<_>>();
            if unsafe {
                MessageBoxW(
                    Some(hwnd),
                    PCWSTR(text.as_ptr()),
                    &HSTRING::from(tr(Text::RecycleBin)),
                    MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                )
            } != IDYES
            {
                return Ok(());
            }
        }
        let folder = Folder::open()?;
        let missing = || {
            windows_error(
                ERROR_FILE_NOT_FOUND,
                "An item is no longer available in. Refresh the list",
            )
        };
        let children = folder.children()?.ok_or_else(missing)?;
        let mut wanted: HashSet<_> = ids.iter().map(|id| id.0.as_ref()).collect();
        let mut fresh = Vec::with_capacity(wanted.len());
        while !wanted.is_empty() {
            let id = next(&children)?.ok_or_else(missing)?;
            if wanted.remove(id.bytes()) {
                fresh.push(id);
            }
        }
        let pointers = fresh.iter().map(Pidl::as_ptr).collect::<Vec<_>>();
        if let ItemAction::Share | ItemAction::Run(_) = action {
            let items = unsafe { SHCreateShellItemArray(None, &folder.folder, Some(&pointers)) }
                .map_err(|error| failure("Could not read the recycled items", error))?;
            return match action {
                ItemAction::Run(command) => command.run_on(&items),
                _ => crate::shell::commands::share_on(&items),
            };
        }
        let context = unsafe {
            folder
                .folder
                .GetUIObjectOf::<IContextMenu>(hwnd, &pointers, None)
        }
        .map_err(|error| failure("Could not get actions for the recycled items", error))?;
        let verb = match action {
            ItemAction::ContextMenu(at, scale, extended) => {
                return crate::classic_menu::show_context(owner, at, scale, context, extended);
            }
            ItemAction::Cut => "cut",
            ItemAction::Delete => "delete",
            ItemAction::Properties => "properties",
            ItemAction::Restore => "undelete",
            ItemAction::Empty | ItemAction::Share | ItemAction::Run(_) => unreachable!(),
        };
        crate::shell::items::invoke_context(context, verb, Some(hwnd))?;
        if matches!(action, ItemAction::Cut) {
            unsafe { OleFlushClipboard() }
                .map_err(|error| failure("Could not publish the selected items", error))?;
        }
        Ok(())
    }

    /// Explorer's Empty Recycle Bin. The Shell asks the user first, on this window, before it
    /// deletes anything for good; a user who says no leaves an empty run rather than an error.
    fn empty(owner: isize) -> Result<(), String> {
        let owner = HWND(owner as *mut _);
        if !unsafe { IsWindow(Some(owner)) }.as_bool() {
            return Err(String::new());
        }
        // No flags: the Shell puts its own question and its own progress to the user, which is
        // what Explorer's Empty Recycle Bin shows.
        unsafe { SHEmptyRecycleBinW(Some(owner), PCWSTR::null(), 0) }
            .map_err(|error| failure("Could not empty the Recycle Bin", error))
    }

    fn failure(message: &str, error: Error) -> String {
        crate::shell::failed(message, crate::shell::message(&error))
    }
}
