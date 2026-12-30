//! Network and Linux enumerate Shell namespace children on an STA. Browsing either page
//! never tries to mount shares, launch a distribution or change any network settings.

use crate::locale::{Text, tr};
use crate::shell::windows_error;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::Win32::Foundation::ERROR_DEV_NOT_EXIST;

use gpui::{
    AnyElement, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    Render, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, WeakEntity, Window,
    div, px, rgb,
};

use crate::{
    app::{Command, RSExplorer},
    fluent::Theme,
    folder_views::FolderView,
    listing::{self, NaturalName, SortSpec},
    page::{
        grid::{self, Opening, Usual},
        items::{self, Collection, Items, Target},
        shell::{self, receive, shell_worker},
    },
    shell::{
        columns::{self, Column, Value as Cell},
        folder,
    },
    shell_icons::{IconKey, IconSize},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Network,
    Linux,
}

impl Place {
    fn title(self) -> &'static str {
        match self {
            Self::Network => tr(Text::Network),
            Self::Linux => tr(Text::Linux),
        }
    }
    pub(crate) fn namespace(self) -> &'static str {
        match self {
            Self::Network => "shell:NetworkPlacesFolder",
            Self::Linux => "shell:::{B2B4A4D1-2754-4140-A2EB-9A76D9D7CDC6}",
        }
    }
    fn path(self) -> &'static Path {
        Path::new(match self {
            Self::Network => listing::NETWORK_PLACE,
            Self::Linux => listing::LINUX_PLACE,
        })
    }
    /// Computers and devices are apart from each other by their category.
    fn usual(self) -> Usual {
        const CATEGORY: usize = 1;
        let network = self == Self::Network;
        Usual {
            mode: FolderView::Tiles,
            sort: if network { CATEGORY } else { 0 },
            group: network.then_some(CATEGORY),
        }
    }
}

#[derive(Clone)]
struct Node {
    label: SharedString,
    path: PathBuf,
    kind: NodeKind,
    /// What Windows says it is. Empty for a Linux distribution, as in Explorer.
    type_name: SharedString,
    cells: Arc<[Option<Cell>]>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum NodeKind {
    Distribution,
    Share,
    Device,
}

impl grid::FilterRow for Node {
    fn value_for_filter(
        &self,
        field: usize,
        _: Option<&crate::search::Date>,
    ) -> crate::listing::groups::Value {
        use crate::listing::groups::Value;
        if field == 0 {
            Value::name(&self.label)
        } else {
            Value::text(self.said(field))
        }
    }
}

impl grid::Row for Node {
    fn rank(&self) -> (u8, NaturalName) {
        (0, NaturalName::new(&self.label))
    }
    fn cell(&self, field: usize) -> Option<&Cell> {
        self.cells.get(field)?.as_ref()
    }
}

impl Node {
    fn said(&self, field: usize) -> &str {
        grid::Row::cell(self, field).map_or("", |cell| &cell.text)
    }
    fn in_scope(&self, query: &str) -> bool {
        query.is_empty() || self.label.to_lowercase().contains(query)
    }
}

pub(crate) struct NetworkPage {
    place: Place,
    items: Items,
    all: Vec<Node>,
    query: String,
    nodes: Vec<Node>,
    notice: bool,
    dismissed: bool,
    loading: bool,
    cancelled: Arc<AtomicBool>,
}

impl Drop for NetworkPage {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

/// `columns` are those to read of each. The tree has no use for any.
fn enumerate_nodes(
    place: Place,
    columns: &[Column],
    cancel: &AtomicBool,
) -> Result<Vec<Node>, String> {
    let mut nodes = Vec::new();
    shell::walk(place.namespace(), place.title(), |child| {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        if let (Some(path), Some(label)) = (child.path(), child.name()) {
            let kind = if place == Place::Linux {
                NodeKind::Distribution
            } else if path.is_absolute()
                && child.folder_and_shared().is_some_and(|(folder, _)| folder)
            {
                NodeKind::Share
            } else {
                NodeKind::Device
            };
            nodes.push(Node {
                label: label.into(),
                path,
                kind,
                type_name: child.type_name().unwrap_or_default().into(),
                cells: match child.item().filter(|_| !columns.is_empty()) {
                    Some(item) => columns.iter().map(|column| column.words(&item)).collect(),
                    None => Default::default(),
                },
            });
        }
        true
    })?;
    Ok(nodes)
}

/// Only filesystem targets belong in the tree. The page also presents
/// printers and devices that are activated through their Shell verbs.
pub(crate) fn tree_children(place: Place) -> Vec<listing::Subfolder> {
    let mut nodes = enumerate_nodes(place, &[], &AtomicBool::new(false)).unwrap_or_default();
    nodes.sort_by_cached_key(|node| node.label.to_lowercase());
    nodes
        .into_iter()
        .filter(|node| node.kind != NodeKind::Device && node.path.is_absolute())
        .map(|node| listing::Subfolder {
            name: node.label.to_string(),
            path: node.path,
            hidden: false,
        })
        .collect()
}

impl NetworkPage {
    pub(crate) fn new(
        place: Place,
        rsexplorer: WeakEntity<RSExplorer>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self {
            place,
            items: Items::new(rsexplorer, cx, FolderView::Tiles, Some(SortSpec::default())),
            all: Vec::new(),
            query: String::new(),
            nodes: Vec::new(),
            notice: false,
            dismissed: false,
            loading: false,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        page.items.unopened = true;
        page.refresh_now(cx);
        page
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.items.focus.clone()
    }
    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.len(), self.items.selection.selected.len())
    }
    pub(crate) fn notice(&self) -> bool {
        self.notice && !self.dismissed
    }

    pub(crate) fn filter(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.to_lowercase();
        self.rebuild();
        self.items.grid.top();
        cx.notify();
    }

    fn rebuild(&mut self) {
        let nodes: Vec<_> = self
            .all
            .iter()
            .filter(|node| {
                node.in_scope(&self.query)
                    && grid::FilterRow::include(*node, &self.items.grid.filters, None)
            })
            .cloned()
            .collect();
        let (nodes, groups) = match &self.items.arrangement {
            Some(now) => now.arrange(nodes),
            None => (nodes, Default::default()),
        };
        self.items.selection.remap(|index| {
            let path = &self.nodes.get(index)?.path;
            nodes.iter().position(|node| &node.path == path)
        });
        self.items.rows_changed();
        self.items.grid.groups.replace(groups);
        self.nodes = nodes;
    }

    pub(crate) fn refresh_now(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        let place = self.place;
        let cancel = self.cancelled.clone();
        let (checked, notice) = futures_channel::oneshot::channel();
        let result = shell_worker(move || {
            let _apartment = crate::shell::Apartment::ole()?;
            let columns = folder::bind(place.namespace().as_ref(), place.title())
                .map(|folder| columns::all(&folder));
            let opening = columns
                .as_ref()
                .ok()
                .map(|columns| Opening::read(place.path(), columns, place.usual()));
            // Network enumeration may take a few seconds. Publish how the place was left and
            // the read-only policy result right away so the pane doesn't jump when it ends.
            let notice = place == Place::Network && sharing_enabled() == Some(false);
            let _ = checked.send((notice, opening));
            enumerate_nodes(place, &columns?, &cancel)
        });
        cx.spawn(async move |this, cx| {
            if let Ok((notice, opening)) = notice.await {
                let _ = this.update(cx, |page, cx| {
                    page.notice = notice;
                    match opening {
                        Some(opening) => page.items.open_as(opening),
                        None => page.items.unopened = false,
                    }
                    cx.notify();
                });
            }
            let result = receive(result).await;
            let _ = this.update(cx, |page, cx| {
                page.loading = false;
                match result {
                    Ok(nodes) => {
                        page.all = nodes;
                        page.rebuild();
                    }
                    Err(error) => page.items.report(error, cx),
                }
                page.items.unopened = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// A computer or printer may have a Shell identity but no valid file path. Resolve
    /// it again in Network and invoke its PIDL only after explicit activation.
    fn open_device(&self, path: PathBuf, window: &Window, cx: &mut Context<Self>) {
        let owner = crate::owner_hwnd(window);
        let result = shell_worker(move || activate(&path, owner));
        cx.spawn(async move |this, cx| {
            if let Err(error) = receive(result).await {
                let _ = this.update(cx, |page, cx| page.items.report(error, cx));
            }
        })
        .detach();
    }
}

impl Collection for NetworkPage {
    fn loading(&self, _: &gpui::App) -> bool {
        self.loading
    }
    fn identity(&self, index: usize) -> Option<crate::app::position::Identity<'_>> {
        Some(self.nodes.get(index)?.path.as_path().into())
    }
    fn settings(&self) -> crate::page::history::Settings {
        crate::page::history::Settings::Network {
            dismissed: self.dismissed,
        }
    }
    fn restore_settings(
        &mut self,
        settings: crate::page::history::Settings,
        _: &mut Context<Self>,
    ) {
        if let crate::page::history::Settings::Network { dismissed } = settings {
            self.dismissed = dismissed;
            self.rebuild();
        }
    }
    fn items(&self) -> &Items {
        &self.items
    }
    fn items_mut(&mut self) -> &mut Items {
        &mut self.items
    }
    fn len(&self) -> usize {
        self.nodes.len()
    }
    fn target(&self, index: usize) -> Option<Target<'_>> {
        let node = self.nodes.get(index)?;
        Some(match node.kind {
            NodeKind::Device => Target::ShellItem,
            _ => Target::Directory(&node.path),
        })
    }
    fn label(&self, index: usize) -> &str {
        &self.nodes[index].label
    }
    fn objects(&self) -> Option<shell::Objects> {
        let selected = &self.items.selection.selected;
        if !selected.iter().any(|&i| {
            self.nodes
                .get(i)
                .is_some_and(|node| node.kind == NodeKind::Device)
        }) {
            return None;
        }
        let paths = selected
            .iter()
            .map(|&i| self.nodes.get(i).map(|node| node.path.clone()))
            .collect::<Option<Vec<_>>>()?;
        Some(shell::Objects {
            root: self.place.namespace(),
            title: self.place.title(),
            folders_only: false,
            paths,
        })
    }
    fn entry(&self, index: usize) -> Option<listing::Entry> {
        let node = self.nodes.get(index)?;
        if node.kind == NodeKind::Device || !node.path.is_absolute() {
            return None;
        }
        Some(crate::listing::Entry::new(crate::listing::Record {
            path: node.path.clone(),
            details: crate::listing::Details::Label(node.label.as_str().into()),
            kind: node.type_name.as_str().into(),
            suffix: Default::default(),
            is_dir: true,
            size: None,
            modified: None,
            sync: None,
        }))
    }
    fn modern_menu(&self) -> bool {
        !(self as &dyn Collection).has_shell_files()
    }
    fn copies_path(&self) -> bool {
        self.place == Place::Network
    }
    fn supports(&self, command: &Command) -> bool {
        matches!(command, Command::SetFolderView(_)) || self.items.can_arrange(command)
    }
    fn apply(&mut self, command: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Command::SetFolderView(mode) = *command {
            let last = std::mem::replace(&mut self.items.mode, mode);
            self.items.grid.change_view(last, mode);
        } else if matches!(
            command,
            Command::OpenSelection | Command::NewWindowSelection
        ) {
            let selected = &self.items.selection.selected;
            let Some(index) = self
                .items
                .selection
                .cursor
                .filter(|i| selected.contains(i))
                .or_else(|| selected.first().copied())
            else {
                return false;
            };
            let node = &self.nodes[index];
            if node.kind != NodeKind::Device {
                return false;
            }
            self.open_device(node.path.clone(), window, cx);
            return true;
        } else {
            return grid::rearrange(self, command, window, cx);
        }
        self.items.focus.focus(window, cx);
        self.items.reset_input();
        cx.notify();
        true
    }
}

impl grid::Table for NetworkPage {
    fn choices(&self, field: usize, _: &gpui::App) -> grid::Choices {
        let query = self.query.clone();
        grid::choices(field, &self.items.grid, self.all.clone(), move |node| {
            node.in_scope(&query)
        })
    }
    fn refilter(&mut self, _: &mut Context<Self>) {
        self.rebuild();
    }
    fn arranged(&mut self, _: &mut Context<Self>) {
        self.rebuild();
    }
    fn property(&self, index: usize, field: usize) -> std::borrow::Cow<'_, str> {
        let node = &self.nodes[index];
        if field == 0 {
            node.label.as_str().into()
        } else {
            node.said(field).into()
        }
    }
    fn icon(&self, index: usize, points: f32, scale: f32) -> IconKey {
        // Looking up a UNC path can start a distribution just to draw its icon.
        let size = IconSize::new(points, scale);
        if self.nodes[index].kind == NodeKind::Distribution {
            return IconKey::server_share(size);
        }
        IconKey::destination(Path::new(listing::NETWORK_PLACE), size)
    }
    fn info(&self, index: usize) -> grid::Info {
        let label = self.nodes[index].type_name.clone();
        let field = if self.items.mode == FolderView::Tiles {
            crate::item_view::ContentField::new(1, "", label.clone())
        } else {
            crate::item_view::ContentField::new(1, tr(Text::Type), label.clone())
        };
        grid::Info {
            description: label,
            fields: vec![field],
            meter: None,
        }
    }
    fn kind(&self, index: usize) -> crate::folder_views::flow::TileKind {
        use crate::folder_views::flow::TileKind;
        if self.nodes[index].kind == NodeKind::Distribution {
            TileKind::Name
        } else {
            TileKind::Properties
        }
    }
}

impl Render for NetworkPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let status = if self.nodes.is_empty() && !self.items.unopened {
            Some(if self.loading {
                tr(Text::WorkingOnIt)
            } else if !self.items.grid.filters.empty() {
                tr(grid::FILTER_EMPTY)
            } else if !self.query.is_empty() {
                tr(Text::NoSearchMatch)
            } else {
                tr(EMPTY)
            })
        } else {
            None
        };
        let status = status.map(|label| grid::status(label, theme));
        div()
            .id("network")
            .role(Role::Pane)
            .aria_label(self.place.title())
            .track_focus(&self.items.focus)
            .on_key_down(cx.listener(items::keyboard))
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(theme.surface))
            .text_color(rgb(theme.text))
            .font_family("Segoe UI")
            .text_size(px(12.))
            .child(grid::render(self, status, window, cx))
    }
}

/// Query the active profile's File and Printer Sharing group by its localized resource
/// identity. If the policy cannot be read, do not claim that sharing is disabled.
fn sharing_enabled() -> Option<bool> {
    use windows::{
        Win32::{
            NetworkManagement::WindowsFirewall::{INetFwPolicy2, NetFwPolicy2},
            System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        },
        core::BSTR,
    };
    let _apartment = crate::shell::Apartment::initialize().ok()?;
    let policy: INetFwPolicy2 =
        unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let profiles = unsafe { policy.CurrentProfileTypes() }.ok()?;
    let group = BSTR::from("@FirewallAPI.dll,-28502");
    unsafe { policy.IsRuleGroupEnabled(profiles, &group) }
        .ok()
        .map(|enabled| enabled.as_bool())
}

fn activate(path: &Path, owner: Option<isize>) -> Result<(), String> {
    crate::shell::capture::allow_operation("Open network location")?;
    use windows::Win32::{
        Foundation::HWND,
        System::Com::CoTaskMemFree,
        UI::{
            Shell::{
                SEE_MASK_IDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHGetIDListFromObject,
                ShellExecuteExW,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    };
    let mut result = Err(windows_error(
        ERROR_DEV_NOT_EXIST,
        "This device is no longer available",
    ));
    shell::walk(Place::Network.namespace(), tr(Text::Network), |child| {
        if child.path().as_deref() != Some(path) {
            return true;
        }
        let Some(item) = child.item() else {
            return false;
        };
        let Ok(id) = (unsafe { SHGetIDListFromObject(&item) }) else {
            return false;
        };
        let mut request = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            hwnd: HWND(owner.unwrap_or_default() as *mut _),
            fMask: SEE_MASK_IDLIST | SEE_MASK_NOASYNC,
            lpIDList: id.cast(),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        result = unsafe { ShellExecuteExW(&mut request) }
            .map_err(|error| crate::shell::failed("Could not open the device", error));
        unsafe { CoTaskMemFree(Some(id.cast())) };
        false
    })?;
    result
}

/// Explorer's notice that file sharing is turned off, word for word.
const NOTICE: Text = Text::FileSharingOff;
/// Explorer's bar is a 28-point band of cream with near-black text, under the command bar and
/// over the navigation pane, the whole width of the window.
const NOTICE_HEIGHT: f32 = 28.;
const NOTICE_FILL: u32 = 0xFFFFE1;
const NOTICE_TEXT: u32 = 0x000000;
const NOTICE_CLOSE: u32 = 0x969696;
const NOTICE_HOVER: u32 = 0xEFEFCF;
const NOTICE_PRESSED: u32 = 0xDDDDBB;
/// What Explorer writes in the middle of a place with nothing in it.
const EMPTY: Text = Text::PageIsEmpty;

/// Explorer's notice, drawn full width in the pane's frame above the navigation pane.
pub(crate) fn banner(page: &Entity<NetworkPage>, theme: Theme) -> AnyElement {
    div()
        .id("network-notice")
        .role(Role::Alert)
        .aria_label(tr(NOTICE))
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .h(px(NOTICE_HEIGHT))
        .pl(px(7.))
        .pr(px(6.5))
        .bg(rgb(NOTICE_FILL))
        .text_color(rgb(NOTICE_TEXT))
        .font_family("Segoe UI")
        .text_size(px(12.))
        .child(
            div()
                .id("network-sharing-settings")
                .role(Role::Button)
                .tab_index(0)
                .aria_label(tr(NOTICE))
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .cursor_pointer()
                .on_click(|_, _, cx| {
                    cx.stop_propagation();
                    crate::native_actions::open_link("ms-settings:network-advancedsettings", cx);
                })
                .child(div().min_w_0().truncate().child(tr(NOTICE))),
        )
        .child(close_button(page.clone(), theme))
        .into_any_element()
}

/// The cross Explorer puts at the end of its notice.
/// Explorer's cross here is one of the oldest in Windows: eight rows of whole pixels.
fn cross() -> impl IntoElement {
    const ROWS: [&[(f32, f32)]; 8] = [
        &[(0., 3.), (6., 3.)],
        &[(1., 3.), (5., 3.)],
        &[(2., 5.)],
        &[(3., 3.)],
        &[(3., 3.)],
        &[(2., 5.)],
        &[(1., 3.), (5., 3.)],
        &[(0., 3.), (6., 3.)],
    ];
    let marks = ROWS.iter().enumerate().flat_map(|(row, runs)| {
        runs.iter().map(move |&(left, width)| {
            div()
                .absolute()
                .left(px(left))
                .top(px(row as f32))
                .w(px(width))
                .h(px(1.))
                .bg(rgb(NOTICE_CLOSE))
        })
    });
    div().relative().w(px(9.)).h(px(8.)).children(marks)
}

fn close_button(page: Entity<NetworkPage>, _theme: Theme) -> Stateful<gpui::Div> {
    div()
        .id("network-notice-close")
        .role(Role::Button)
        .aria_label(tr(Text::Dismiss))
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded(px(4.))
        .hover(|style| style.bg(rgb(NOTICE_HOVER)))
        .active(|style| style.bg(rgb(NOTICE_PRESSED)))
        .on_click(move |_, _, cx| {
            page.update(cx, |page, cx| {
                page.dismissed = true;
                cx.notify();
            });
        })
        .child(cross())
}
