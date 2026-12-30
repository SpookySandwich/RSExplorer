//! Selection, activation and keyboard navigation shared by the Shell's special views.
//!
//! A page owns its list. A list keeps only a weak link back to the pane, so closing a tab
//! releases its pictures and pending work even while the Shell is still answering.

use crate::locale::{Text, tr};
use std::{
    cell::OnceCell,
    path::{Path, PathBuf},
    time::Instant,
};

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FocusHandle, InteractiveElement,
    IntoElement, KeyDownEvent, Modifiers, MouseButton, ParentElement, Pixels, Point, Render,
    Stateful, StatefulInteractiveElement, Styled, WeakEntity, Window, div, point,
    prelude::FluentBuilder, px,
};

use super::shell::{self, Objects};
use crate::{
    app::{Command, RSExplorer},
    check_box, classic_menu,
    fluent::Theme,
    folder_views::FolderView,
    listing::{Entry, SortSpec},
    motion,
    native_actions::Request as Native,
    shell::Request as Shell,
    typeahead::{TYPING_PAUSE, matches_name, type_prefix},
};

#[derive(Clone, Copy)]
pub(crate) enum Target<'a> {
    File(&'a Path),
    Directory(&'a Path),
    Drive(&'a Path),
    Namespace(&'a Path),
    ShellItem,
}

impl<'a> Target<'a> {
    /// The folder or drive that files let go over it are put into.
    pub(crate) fn takes_drops(self) -> Option<&'a Path> {
        match self {
            Self::Directory(path) | Self::Drive(path) => Some(path).filter(|p| p.is_absolute()),
            _ => None,
        }
    }
    fn browsable(self) -> bool {
        self.folder().is_some()
            || matches!(self,Self::File(path) if crate::listing::sources::is_container(path))
    }
    fn path(self) -> Option<&'a Path> {
        match self {
            Self::File(path) | Self::Directory(path) | Self::Drive(path) => Some(path),
            Self::Namespace(_) | Self::ShellItem => None,
        }
    }

    fn folder(self) -> Option<&'a Path> {
        match self {
            Self::Directory(path) | Self::Drive(path) | Self::Namespace(path) => Some(path),
            _ => None,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Selection {
    pub selected: crate::app::Selected,
    pub cursor: Option<usize>,
    pub focus: crate::folder_views::flow::Focus,
    pub(super) anchor: Option<usize>,
    summary: OnceCell<Summary>,
}

#[derive(Clone, Copy)]
struct Summary {
    files: bool,
    paths: bool,
    shell_items: bool,
    same_parent: bool,
    bytes: Option<u64>,
}

impl Selection {
    pub(super) fn invalidate(&mut self) {
        self.summary.take();
    }

    /// Ctrl alone moves the keyboard focus independently of the selection. A Ctrl-click or
    /// Ctrl+Space toggles an item. A Shift range keeps the starting point as it shrinks again.
    pub fn select(&mut self, index: usize, ctrl: bool, shift: bool, movement: bool) {
        self.change(
            index,
            crate::selection::Change::select(ctrl, shift, movement),
            movement,
        );
    }

    fn change(&mut self, index: usize, change: crate::selection::Change, movement: bool) {
        self.focus.item(movement);
        self.invalidate();
        change.apply(
            index,
            &mut self.selected,
            &mut self.cursor,
            &mut self.anchor,
            |_| true,
        );
    }

    pub fn clear(&mut self) {
        self.focus.selected = false;
        self.focus.column = 0;
        self.invalidate();
        self.selected.clear();
        self.anchor = None;
    }

    pub(super) fn checked(&self, range: std::ops::Range<usize>) -> bool {
        let n = range.len();
        let selected = if range.start == 0 {
            self.selected.len()
        } else {
            self.selected.range(range).count()
        };
        n > 0 && selected == n
    }

    pub(super) fn check_range(&mut self, range: std::ops::Range<usize>) {
        if range.is_empty() {
            return;
        }
        self.invalidate();
        self.focus.item(false);
        if self.checked(range.clone()) {
            self.selected.retain(|index| !range.contains(index));
            self.anchor = None;
        } else {
            self.cursor = self
                .cursor
                .filter(|i| range.contains(i))
                .or(Some(range.start));
            self.anchor = self.cursor;
            self.selected.extend(range);
        }
    }

    fn apply(&mut self, command: &Command, count: usize, hidden: &dyn Fn(usize) -> bool) -> bool {
        self.invalidate();
        if matches!(command, Command::SelectAll | Command::InvertSelection) {
            self.focus.item(false);
        }
        match command {
            Command::Deselect => self.clear(),
            Command::SelectAll => {
                self.selected = (0..count).filter(|&i| !hidden(i)).collect();
                self.cursor = self.cursor.or_else(|| self.selected.first().copied());
                self.anchor = self.cursor;
            }
            Command::InvertSelection => {
                self.selected = (0..count)
                    .filter(|i| !self.selected.contains(i) && !hidden(*i))
                    .collect();
                self.cursor = self.selected.first().copied().or(self.cursor);
                self.anchor = self.cursor;
            }
            Command::Space { ctrl, shift } if count > 0 => {
                crate::selection::Change::space(*ctrl, *shift).apply(
                    self.cursor.unwrap_or(0),
                    &mut self.selected,
                    &mut self.cursor,
                    &mut self.anchor,
                    |_| true,
                );
            }
            _ => return false,
        }
        true
    }

    /// Refreshes, sort changes and filters can reorder items. Follow their identities,
    /// dropping hidden ones instead of leaving the same numeric slot selected.
    pub fn remap(&mut self, map: impl Fn(usize) -> Option<usize>) {
        self.invalidate();
        self.selected = self.selected.iter().copied().filter_map(&map).collect();
        self.cursor = self.cursor.and_then(&map);
        if self.cursor.is_none() {
            self.focus.column = 0;
        }
        self.anchor = self.anchor.and_then(map);
    }
}

pub(crate) struct Items {
    pub(crate) pane: WeakEntity<RSExplorer>,
    pub grid: super::grid::Grid,
    pub focus: FocusHandle,
    pub headers: crate::focus::Row,
    pub selection: Selection,
    pub(super) pending_position: Option<crate::app::position::Position<usize>>,
    pub surface: super::marquee::Surface,
    pub mode: FolderView,
    pub sort: Option<SortSpec>,
    /// The columns of a place that is a folder of the Shell, and its order and groups.
    pub arrangement: Option<super::grid::Arrangement>,
    /// It is still to be read how File Explorer left the place.
    pub unopened: bool,
    pub compact: bool,
    pub checkboxes: bool,
    pub extensions: bool,
    viewport_height: f32,
    pub shrinking: bool,
    pub(super) revision: u64,
    typeahead: Option<(String, Instant)>,
}

impl Items {
    pub fn new(
        pane: WeakEntity<RSExplorer>,
        cx: &gpui::App,
        mode: FolderView,
        sort: Option<SortSpec>,
    ) -> Self {
        Self {
            pane,
            grid: Default::default(),
            focus: crate::focus::tab_stop(cx),
            headers: Default::default(),
            mode,
            sort,
            arrangement: None,
            unopened: false,
            compact: false,
            checkboxes: false,
            extensions: true,
            viewport_height: 0.,
            shrinking: false,
            revision: 0,
            selection: Selection::default(),
            pending_position: None,
            surface: Default::default(),
            typeahead: None,
        }
    }

    /// A previously painted cell may still receive a release while a worker
    /// has already supplied a new order. Never act on the old numeric index.
    pub fn toggle_group(&mut self, index: usize) {
        self.rows_changed();
        self.reset_input();
        let selection = &mut self.selection;
        selection.invalidate();
        selection.focus.toggle(
            &mut self.grid.groups,
            index,
            &mut selection.selected,
            &mut selection.cursor,
            &mut selection.anchor,
        );
        self.grid.handle.reveal_group(index);
    }

    pub fn focus_group(&mut self, index: usize, ctrl: bool, shift: bool, movement: bool) {
        self.reset_input();
        let selection = &mut self.selection;
        selection.invalidate();
        selection.focus.select_group(
            &self.grid.groups,
            crate::folder_views::flow::GroupSelection {
                index,
                ctrl,
                shift,
                movement,
            },
            &mut selection.selected,
            &mut selection.cursor,
            &mut selection.anchor,
        );
        if movement {
            self.grid.handle.reveal_group(index);
        }
    }

    fn move_in_grid(&mut self, key: &str, ctrl: bool, shift: bool) -> bool {
        use crate::folder_views::flow::{Target, Travel};
        let focus = self.selection.focus;
        if let Some(index) = focus.heading {
            match key {
                "space" => {
                    if ctrl || shift {
                        self.focus_group(index, ctrl, shift, false);
                    }
                    return true;
                }
                "enter" if !ctrl && !shift => {
                    self.toggle_group(index);
                    return true;
                }
                _ => {}
            }
        }
        let direction = match key {
            "home" => Travel::First,
            "end" => Travel::Last,
            "up" => Travel::Vertical(-1),
            "down" => Travel::Vertical(1),
            "left" => Travel::Horizontal(-1),
            "right" => Travel::Horizontal(1),
            "pageup" => Travel::Page(-1),
            "pagedown" => Travel::Page(1),
            _ => return false,
        };
        self.reset_input();
        let grid = &self.grid;
        let current = self.selection.cursor;
        let Some(step) = grid.handle.movement(
            focus,
            current,
            direction,
            grid.layout.columns().count(),
            crate::selection::Change::select(ctrl, shift, true),
        ) else {
            return true;
        };
        if let Some((index, change)) = step.selection {
            self.selection.change(index, change, true);
        }
        match step.target {
            Target::Group(i) => self.focus_group(i, ctrl, shift, true),
            Target::Toggle(i) => self.toggle_group(i),
            Target::Field(column) => {
                self.selection.focus.field(
                    column,
                    &grid.across,
                    grid.layout.columns().map(|(_, width)| width),
                );
                self.selection.cursor = Some(current.unwrap_or(0));
                grid.reveal(current.unwrap_or(0));
            }
            Target::Item(index) => {
                if !matches!(direction, Travel::Vertical(_)) {
                    self.selection.focus.column = 0;
                }
                grid.reveal(index);
            }
        }
        true
    }

    pub fn rows_changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.surface.cancel();
        self.typeahead = None;
    }

    pub fn reset_input(&mut self) {
        self.pending_position = None;
        self.surface.cancel();
        self.typeahead = None;
    }

    pub(crate) fn drive_editor(&self, cx: &App) -> Option<(PathBuf, crate::inline_editor::Anchor)> {
        self.pane
            .read_with(cx, |app, _| {
                let (path, anchor) = app.drive_editor()?;
                Some((path.to_owned(), anchor))
            })
            .ok()
            .flatten()
    }

    /// Says what Windows says went wrong, in the box a folder would say it in.
    pub(crate) fn report(&self, error: String, cx: &mut App) {
        let _ = self.pane.update(cx, |app, cx| {
            app.error = Some(error);
            cx.notify();
        });
    }

    pub fn is_cut(&self, path: &Path, cx: &App) -> bool {
        self.pane
            .read_with(cx, |app, _| app.cut_paths.contains(path))
            .unwrap_or(false)
    }

    /// The pane owns presentation preferences and splitters. Read them together
    /// before laying out a page so its virtual list and painted rows always agree.
    pub fn layout(&mut self, window: &Window, cx: &App) -> f32 {
        let Ok((width, compact, checkboxes, extensions)) = self.pane.read_with(cx, |app, _| {
            (
                crate::view::content_pane_width(app, window) as f32,
                app.layout.compact,
                app.layout.checkboxes,
                app.show_file_extensions,
            )
        }) else {
            return 0.;
        };
        self.compact = compact;
        if self.checkboxes != checkboxes {
            self.selection.focus.column = 0;
        }
        self.checkboxes = checkboxes;
        self.extensions = extensions;
        let height = f32::from(window.viewport_size().height);
        self.shrinking = self.viewport_height > height;
        self.viewport_height = height;
        width
    }

    pub fn check_width(&self) -> f32 {
        check_box::inset(self.checkboxes)
    }

    /// Defer until both the page and pane borrows have ended. Actions must stay in the
    /// originating pane even when another tab becomes active before a worker completes.
    /// Explorer goes back to the top when it puts items in another order, and then on to what
    /// is chosen.
    pub(crate) fn start_over(&self) {
        self.grid.top();
        let chosen = self.selection.cursor;
        if let Some(index) = chosen.filter(|index| self.selection.selected.contains(index)) {
            self.grid.reveal(index);
        }
    }

    pub fn send(&self, command: Command, window: &Window, cx: &mut App) {
        let pane = self.pane.clone();
        let focus = self.focus.clone();
        window.defer(cx, move |window, cx| {
            let _ = pane.update(cx, |app, cx| {
                if app
                    .page
                    .as_ref()
                    .is_some_and(|page| page.focus_handle(cx) == focus)
                {
                    app.dispatch(command, window, cx);
                }
            });
        });
    }
}

/// Pages provide their own item identities and geometry. The same control handles mouse,
/// keyboard, accessibility and command bar selection over those items.
pub(crate) trait Collection: 'static {
    fn items(&self) -> &Items;
    fn items_mut(&mut self) -> &mut Items;
    fn len(&self) -> usize;
    fn target(&self, index: usize) -> Option<Target<'_>>;
    fn identity(&self, index: usize) -> Option<crate::app::position::Identity<'_>> {
        let target = self.target(index)?;
        target.path().or_else(|| target.folder()).map(Into::into)
    }
    fn scroll_handle(&self) -> gpui::ScrollHandle {
        self.items().grid.handle.scroll.clone()
    }
    fn horizontal_handle(&self) -> Option<gpui::ScrollHandle> {
        self.items()
            .grid
            .active()
            .then(|| self.items().grid.across.clone())
    }
    fn settings(&self) -> super::history::Settings;
    fn restore_settings(&mut self, settings: super::history::Settings, cx: &mut Context<Self>)
    where
        Self: Sized;
    fn loading(&self, cx: &App) -> bool;

    fn column_name(&self, index: usize) -> Option<&str> {
        self.items().field(index).map(|field| field.label.as_ref())
    }
    fn label(&self, index: usize) -> &str;
    fn bytes(&self, _index: usize) -> Option<u64> {
        None
    }
    fn entry(&self, _index: usize) -> Option<Entry> {
        None
    }
    fn overlay_check(&self) -> bool {
        self.items().mode.spreads()
    }
    fn drag_access(&self) -> crate::shell::drag::Access {
        crate::shell::drag::Access::CopyOrLink
    }
    fn modern_menu(&self) -> bool {
        false
    }
    /// What is selected on its own, if it has a name to edit that is not a file's.
    fn label_path(&self) -> Option<&std::path::Path> {
        None
    }
    /// Whether Explorer has a path to copy for what is here.
    fn copies_path(&self) -> bool {
        true
    }
    fn hover_fill(&self) -> bool {
        true
    }
    fn reveal(&self, index: usize) {
        self.items().grid.reveal(index);
    }
    fn columns(&self) -> usize {
        1
    }
    fn page_rows(&self) -> usize {
        1
    }
    fn changed(&mut self, cx: &mut Context<Self>)
    where
        Self: Sized,
    {
        cx.notify();
    }
    fn objects(&self) -> Option<Objects> {
        None
    }
    fn context_menu(
        &mut self,
        at: Point<Pixels>,
        extended: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) where
        Self: Sized,
    {
        if let Some(objects) = self.objects() {
            show_objects(
                self.items(),
                objects,
                shell::Action::Menu(at, window.scale_factor(), extended),
                window,
                cx,
            );
        } else {
            show_menu(self, at, extended, window);
        }
    }
    fn supports(&self, _command: &Command) -> bool {
        false
    }
    fn apply(&mut self, _command: &Command, _window: &mut Window, _cx: &mut Context<Self>) -> bool
    where
        Self: Sized,
    {
        false
    }
    fn travel(&self, key: &str, cursor: Option<usize>) -> Option<usize> {
        travel(key, cursor, self.len(), self.columns(), self.page_rows())
    }
}

/// In a grid, horizontal travel follows reading order across line breaks.
pub(crate) fn travel(
    key: &str,
    cursor: Option<usize>,
    count: usize,
    columns: usize,
    page: usize,
) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let columns = columns.max(1);
    let cursor = cursor.filter(|&i| i <= last);
    match key {
        "home" => return Some(0),
        "end" => return Some(last),
        "left" | "right" | "up" | "down" | "pageup" | "pagedown" => {}
        _ => return None,
    }
    let index = cursor.unwrap_or(0);
    let row = index / columns;
    let col = index % columns;
    let next = match key {
        "left" if columns > 1 => index.saturating_sub(1),
        "right" if columns > 1 => (index + 1).min(last),
        "up" | "down" | "pageup" | "pagedown" => {
            let steps = if key.starts_with("page") {
                page.max(1)
            } else {
                1
            };
            let row = if key.ends_with("up") {
                row.saturating_sub(steps)
            } else {
                row.saturating_add(steps).min(last / columns)
            };
            (row * columns + col).min(last)
        }
        _ => index,
    };
    Some(next)
}

impl dyn Collection {
    pub fn files_only(&self) -> bool {
        summary(self).files
    }

    pub fn has_shell_files(&self) -> bool {
        summary(self).shell_items
    }

    pub fn selected_item(&self) -> Option<Entry> {
        let selected = &self.items().selection.selected;
        if selected.len() != 1 {
            return None;
        }
        self.entry(*selected.first()?)
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.items()
            .selection
            .selected
            .iter()
            .filter_map(|&index| self.target(index)?.path().map(Path::to_path_buf))
            .collect()
    }

    pub fn selected_size(&self) -> Option<u64> {
        summary(self).bytes
    }
}

/// Every toolbar button and status read shares the same aggregate. In particular,
/// selecting an entire large Gallery must not rescan the album on every paint.
fn summary(page: &dyn Collection) -> Summary {
    let selection = &page.items().selection;
    *selection.summary.get_or_init(|| {
        let any = !selection.selected.is_empty();
        let parent = selection
            .selected
            .first()
            .and_then(|&i| page.target(i)?.path()?.parent());
        let mut result = Summary {
            files: any,
            paths: any,
            shell_items: false,
            same_parent: parent.is_some(),
            bytes: any.then_some(0u64),
        };
        for &i in selection.selected.iter() {
            let target = page.target(i);
            let path = target.and_then(Target::path);
            result.paths &= path.is_some();
            result.shell_items |= matches!(target, Some(Target::ShellItem));
            result.files &= matches!(target, Some(Target::File(path)) if path.is_absolute() && path.file_name().is_some());
            result.same_parent &= path.and_then(Path::parent) == parent;
            result.bytes = result
                .bytes
                .and_then(|bytes| bytes.checked_add(page.bytes(i)?));
        }
        result
    })
}

pub(crate) fn can_dispatch(page: &dyn Collection, command: &Command) -> bool {
    let selection = &page.items().selection;
    let count = selection.selected.len();
    let first = selection
        .selected
        .first()
        .and_then(|&index| page.target(index));
    let single = first.filter(|_| count == 1);
    match command {
        Command::SelectAll | Command::InvertSelection | Command::Space { .. } => page.len() > 0,
        Command::CancelInteraction => true,
        Command::Deselect => count > 0,
        Command::OpenSelection | Command::NewWindowSelection => first.is_some(),
        Command::OpenInTab => {
            count > 0
                && selection
                    .selected
                    .iter()
                    .all(|&i| page.target(i).is_some_and(Target::browsable))
        }
        Command::OpenWith => matches!(single, Some(Target::File(_))),
        Command::Share => summary(page).files || page.supports(command),
        Command::FavoriteSelection => summary(page).files,
        Command::OpenContainingFolder => {
            matches!(single,Some(Target::File(path)) if path.parent().is_some_and(Path::is_absolute))
        }
        Command::Rename => page
            .label_path()
            .is_some_and(crate::shell::labels::supports),
        Command::CopyPath => page.copies_path() && summary(page).paths,
        Command::Copy => summary(page).paths,
        Command::Cut => page.supports(command),
        Command::Properties => {
            single.and_then(Target::path).is_some()
                || (count > 1 && summary(page).same_parent)
                || page.supports(command)
                || (single.is_some() && page.objects().is_some())
        }
        Command::SetSortDirection(_) => page.items().sort.is_some(),
        _ => page.supports(command),
    }
}

pub(crate) fn dispatch<P: Collection>(
    page: &Entity<P>,
    command: &Command,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> bool {
    if page.update(cx, |page, cx| {
        if matches!(command, Command::CancelInteraction) {
            if let Some(initial) = page.items().surface.cancel() {
                page.items_mut().selection = initial;
                page.changed(cx);
            }
            return true;
        }
        if page.apply(command, window, cx) {
            return true;
        }
        if matches!(command, Command::Properties)
            && page.items().selection.selected.len() == 1
            && let Some(objects) = page.objects()
        {
            show_objects(page.items(), objects, shell::Action::Properties, window, cx);
            return true;
        }
        let count = page.len();
        let Items {
            selection, grid, ..
        } = page.items_mut();
        if !selection.apply(command, count, &|i| grid.groups.is_hidden(i)) {
            return false;
        }
        page.items_mut().reset_input();
        page.items().focus.focus(window, cx);
        page.changed(cx);
        true
    }) {
        return true;
    }

    let page = page.read(cx);
    if !can_dispatch(page, command) {
        return false;
    }
    let selection = &page.items().selection;
    let Some(index) = selection
        .cursor
        .filter(|i| selection.selected.contains(i))
        .or_else(|| selection.selected.first().copied())
    else {
        return false;
    };
    let Some(target) = page.target(index) else {
        return false;
    };
    let paths = || (page as &dyn Collection).selected_paths();
    let pane = page.items().pane.clone();
    let focus = page.items().focus.clone();
    use crate::app::open::{Destination, Targets};
    enum Run {
        Shell(Shell),
        Native(Native),
        Open(Targets, Destination),
    }
    let action = match command {
        Command::OpenInTab | Command::NewWindowSelection | Command::OpenSelection => {
            let mut targets = Targets::default();
            for &i in selection.selected.iter() {
                match page.target(i) {
                    Some(Target::File(path)) => targets.files.push(path.into()),
                    Some(item) if let Some(folder) = item.folder() => {
                        targets.folders.push(folder.into())
                    }
                    _ => return false,
                }
            }
            Run::Open(
                targets,
                match command {
                    Command::OpenInTab => Destination::Tab,
                    Command::NewWindowSelection => Destination::Window,
                    _ => Destination::Current,
                },
            )
        }
        Command::Copy => Run::Shell(Shell::CopyToClipboard(paths())),
        Command::Cut => Run::Shell(Shell::CutToClipboard(paths())),
        Command::Recycle => Run::Shell(Shell::Delete(paths(), crate::shell::Disposal::Recycle)),
        Command::DeletePermanently => {
            Run::Shell(Shell::Delete(paths(), crate::shell::Disposal::Permanent))
        }
        Command::CopyPath => Run::Native(Native::CopyPaths(paths())),
        Command::Share => Run::Native(Native::Share(paths())),
        Command::FavoriteSelection => Run::Native(Native::Favorite(paths())),
        Command::OpenWith if let Target::File(path) = target => {
            Run::Native(Native::OpenWith(path.into()))
        }
        Command::Properties if selection.selected.len() > 1 => {
            Run::Native(Native::PropertiesMany(paths()))
        }
        Command::Properties if let Some(path) = target.path() => {
            Run::Native(Native::Properties(path.into()))
        }
        _ => return false,
    };
    window.defer(cx, move |window, cx| {
        let _ = pane.update(cx, |app, cx| {
            if !app
                .page
                .as_ref()
                .is_some_and(|page| page.focus_handle(cx) == focus)
            {
                return;
            }
            match action {
                Run::Open(targets, destination) => {
                    app.open_targets(targets, destination, window, cx)
                }
                Run::Shell(request) => {
                    match &request {
                        Shell::CutToClipboard(paths) => {
                            app.cut_paths = paths.iter().cloned().collect()
                        }
                        Shell::CopyToClipboard(_) => app.cut_paths.clear(),
                        _ => {}
                    }
                    app.run_shell(request, window, cx);
                }
                Run::Native(request) => app.run_native(request, window, cx),
            }
            cx.notify();
        });
    });
    true
}

/// Capture only real file paths and only at GPUI's drag threshold. A stale cell
/// must not drag whatever has since moved into its old index. A Quick access
/// pin is a destination, never a request to transfer the entire pinned folder.
fn dragged_files(page: &dyn Collection, index: usize, expected: &Path) -> Vec<PathBuf> {
    if !matches!(page.target(index),Some(Target::File(path)) if path==expected) {
        return Vec::new();
    }
    if !page.items().selection.selected.contains(&index) {
        return vec![expected.to_owned()];
    }
    if !summary(page).files {
        return Vec::new();
    }
    page.selected_paths()
}

/// Home's Name column acts on the files below Quick access. Other headers
/// include the full visible selection. Keep the mixed state for partial sets.
pub(crate) fn check_header<P: Collection>(
    page: &P,
    start: usize,
    cx: &Context<P>,
) -> Stateful<Div> {
    let checked = page.items().selection.checked(start..page.len());
    check_box::check_box(
        tr(Text::SelectAll),
        check_box::Choice::All(checked),
        cx.listener(move |page, _, window, cx| {
            let end = page.len();
            if start >= end {
                return;
            }
            let items = page.items_mut();
            items.focus.focus(window, cx);
            items.reset_input();
            items.selection.check_range(start..end);
            page.changed(cx);
        }),
    )
}

pub(crate) fn accessible_item<P: Collection>(
    element: Stateful<Div>,
    owner: &P,
    index: usize,
    accessible: WeakEntity<P>,
    window: &Window,
) -> Stateful<Div> {
    let items = owner.items();
    let revision = items.revision;
    let entry = crate::item_view::access::Entry {
        index,
        count: owner.len(),
        name: owner.label(index).to_owned().into(),
        selected: items.selection.selected.contains(&index),
        blank: if items.grid.active() {
            let scale = window.scale_factor();
            crate::item_view::drawn_edges(items.mode, items.compact, scale)
        } else {
            Default::default()
        },
    };
    crate::item_view::access::item(element, entry, window, move |request, window, cx| {
        let _ = accessible.update(cx, |page, cx| {
            if page.items().revision != revision
                || index >= page.len()
                || page.items().drive_editor(cx).is_some()
            {
                return;
            }
            let items = page.items_mut();
            if let Some(change) = request.change(items.selection.selected.contains(&index)) {
                items.focus.focus(window, cx);
                items.reset_input();
                items.selection.change(index, change, false);
            }
            if matches!(request, crate::item_view::access::Request::Open) {
                let open = crate::app::open::Activation::Open.command();
                page.items().send(open, window, cx);
            }
            page.reveal(index);
            page.changed(cx);
        });
    })
}

pub(crate) fn item<P: Collection + Render>(
    element: Stateful<Div>,
    page: WeakEntity<P>,
    index: usize,
    owner: &P,
    theme: Theme,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let items = owner.items();
    let revision = items.revision;
    let selected = items.selection.selected.contains(&index);
    let element = crate::item_view::access::focus(
        element,
        !items.grid.active() && items.selection.cursor == Some(index),
    );
    let element = accessible_item(element, owner, index, page.clone(), window);
    let element = element.when(items.checkboxes, |element| {
        let check_page = page.clone();
        let check = check_box::check_box(
            owner.label(index).to_string(),
            check_box::Choice::Item(selected),
            move |event, window, cx| {
                let _ = check_page.update(cx, |page, cx| {
                    if page.items().revision != revision || index >= page.len() {
                        return;
                    }
                    let items = page.items_mut();
                    items.focus.focus(window, cx);
                    items.reset_input();
                    items
                        .selection
                        .select(index, true, event.modifiers().shift, false);
                    page.changed(cx);
                });
            },
        );
        let slot = if items.grid.active() {
            crate::item_view::panel::check_slot(items.mode, check)
        } else {
            let host = div()
                .absolute()
                .left_0()
                .top_0()
                .flex()
                .items_center()
                .child(check);
            if owner.overlay_check() {
                host.top(px(3.)).left(px(3.))
            } else {
                host.bottom_0()
            }
        };
        check_box::host(element, slot)
    });
    let element = match owner.target(index) {
        Some(Target::File(path)) if path.is_absolute() => {
            let expected = path.to_owned();
            let source = page.clone();
            let access = owner.drag_access();
            crate::dragdrop::source_paths(element, move |cx| {
                let paths = source
                    .read_with(cx, |page, _| dragged_files(page, index, &expected))
                    .unwrap_or_default();
                (paths, false, access)
            })
        }
        Some(target) if let Some(path) = target.takes_drops() => {
            let (path, pane) = (path.to_owned(), items.pane.clone());
            if items.grid.active() {
                crate::dragdrop::row_target(element, path, true, pane)
            } else {
                crate::dragdrop::target(element, path, pane, cx)
            }
        }
        _ => element,
    };
    let press = page.clone();
    let gesture = crate::click::Row(page.entity_id(), revision, index);
    let secondary = page.clone();
    let middle = page.clone();
    let hover = page.clone();
    let element = element
        .when(!items.grid.active(), |row| {
            row.child(items.surface.measure(Some(index)))
        })
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            let _ = press.update(cx, |page, cx| {
                if page.items().revision != revision || index >= page.len() {
                    return;
                }
                let items = page.items_mut();
                let selected = items.selection.selected.contains(&index);
                let focused = items.selection.selected.len() == 1 && items.focus.is_focused(window);
                let immediate = gesture.press(event, selected, focused, cx);
                items.focus.focus(window, cx);
                items.typeahead = None;
                if immediate {
                    items.selection.select(
                        index,
                        event.modifiers.control,
                        event.modifiers.shift,
                        false,
                    );
                    page.changed(cx);
                }
            });
        })
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            let Some(release) = gesture.release(event, cx) else {
                return;
            };
            let _ = page.update(cx, |page, cx| {
                if page.items().revision != revision || index >= page.len() {
                    return;
                }
                let items = page.items_mut();
                items.focus.focus(window, cx);
                if release.select {
                    items.selection.select(
                        index,
                        release.modifiers.control,
                        release.modifiers.shift,
                        false,
                    );
                }
                if let Some(command) = crate::app::open::Activation::clicked(
                    &release,
                    items.selection.selected.contains(&index),
                ) {
                    items.reset_input();
                    items.send(command, window, cx);
                } else if release.rename && can_dispatch(page, &Command::Rename) {
                    let pane = page.items().pane.clone();
                    let focus = page.items().focus.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = pane.update(cx, |app, cx| {
                            if app.focus_handle(cx) == focus && focus.is_focused(window) {
                                app.rename_after_pause(window, cx);
                            }
                        });
                    });
                }
                page.changed(cx);
            });
        })
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            cx.stop_propagation();
            let _ = secondary.update(cx, |page, cx| {
                if page.items().revision != revision || index >= page.len() {
                    return;
                }
                secondary_press(page, Some(index), event, window, cx);
            });
        })
        .on_aux_click(move |event, window, cx| {
            if !event.is_middle_click() {
                return;
            }
            cx.stop_propagation();
            let _ = middle.update(cx, |page, cx| {
                if page.items().revision != revision
                    || !page.target(index).is_some_and(Target::browsable)
                {
                    return;
                }
                let items = page.items_mut();
                items.focus.focus(window, cx);
                items.reset_input();
                items.selection.select(index, false, false, false);
                items.send(Command::OpenInTab, window, cx);
                page.changed(cx);
            });
        });
    if items.grid.active() || !owner.hover_fill() {
        return element.into_any_element();
    }
    let key = motion::key("page-row", (hover.entity_id(), revision, index));
    let element = element.on_hover(motion::tracker(key, hover));
    if selected {
        motion::hold(element, key)
    } else {
        let row = element.active(move |s| s.bg(gpui::rgb(theme.pressed)));
        motion::row_hover(row, key, motion::state(cx, key), theme.hover, window, cx)
    }
}

pub(crate) fn show_objects(
    items: &Items,
    objects: Objects,
    action: shell::Action,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(owner) = crate::owner_hwnd(window) else {
        return;
    };
    let pane = items.pane.clone();
    let focus = items.focus.clone();
    let operation = shell::shell_worker(move || objects.perform(owner, action));
    window
        .spawn(cx, async move |cx| {
            let result = shell::receive(operation).await;
            let _ = cx.update(|window, cx| {
                let _ = pane.update(cx, |app, cx| {
                    if !app
                        .page
                        .as_ref()
                        .is_some_and(|page| page.focus_handle(cx) == focus)
                    {
                        return;
                    }
                    match result {
                        Err(error) => {
                            app.error = Some(error);
                            cx.notify();
                        }
                        Ok(()) if matches!(action, shell::Action::Menu(..)) => {
                            app.dispatch(Command::Refresh, window, cx)
                        }
                        Ok(()) => {}
                    }
                });
            });
        })
        .detach();
}

pub(super) fn menu<P: Collection>(
    page: &mut P,
    at: Point<Pixels>,
    keyboard: bool,
    style: crate::context_menu::Style,
    window: &mut Window,
    cx: &mut Context<P>,
) {
    use crate::context_menu::{self, Style};
    let items = page.items();
    let selected = &items.selection.selected;
    let index = items
        .selection
        .cursor
        .filter(|i| selected.contains(i))
        .or_else(|| selected.first().copied());
    let drive = index
        .filter(|_| selected.len() == 1)
        .and_then(|i| match page.target(i)? {
            Target::Drive(path) if crate::shell::labels::supports(path) => {
                Some((path.to_owned(), page.label(i).to_owned()))
            }
            _ => None,
        });
    if index.is_some() && (style != Style::Modern || drive.is_none() && !page.modern_menu()) {
        page.context_menu(at, style == Style::Extended, window, cx);
        return;
    }
    let selection = selected.snapshot();
    let focus = items.focus.clone();
    let pane = items.pane.clone();
    window.defer(cx, move |window, cx| {
        let _ = pane.update(cx, |app, cx| {
            if app.focus_handle(cx) != focus || !app.active_selection(cx).unchanged(&selection) {
                return;
            }
            if let Some((path, label)) = drive {
                context_menu::drive_menu(app, path, label.into(), at, keyboard, window, cx);
            } else {
                context_menu::page_menu(app, index, at, keyboard, style, window, cx);
            }
        });
    });
}

pub(crate) fn background_press<P: Collection>(
    page: &mut P,
    event: &gpui::MouseDownEvent,
    window: &mut Window,
    cx: &mut Context<P>,
) {
    cx.stop_propagation();
    secondary_press(page, None, event, window, cx);
}

fn secondary_press<P: Collection>(
    page: &mut P,
    index: Option<usize>,
    event: &gpui::MouseDownEvent,
    window: &mut Window,
    cx: &mut Context<P>,
) {
    let items = page.items_mut();
    items.focus.focus(window, cx);
    items.reset_input();
    match index {
        Some(i) if items.selection.selected.contains(&i) => items.selection.cursor = Some(i),
        Some(i) => items.selection.select(i, false, false, false),
        None => items.selection.clear(),
    }
    let _ = items.pane.update(cx, |app, _| {
        app.context_menu
            .press_page(items.focus.clone(), &items.selection.selected, event);
    });
    page.changed(cx);
}

pub(crate) fn show_menu<P: Collection>(
    page: &P,
    at: Point<Pixels>,
    extended: bool,
    window: &Window,
) {
    let selected = &page.items().selection.selected;
    if selected
        .iter()
        .any(|&i| page.target(i).and_then(Target::path).is_none())
    {
        return;
    }
    let paths = selected
        .iter()
        .filter_map(|&i| page.target(i)?.path().map(Path::to_path_buf))
        .collect::<Vec<_>>();
    if !paths.is_empty()
        && let Some(owner) = crate::owner_hwnd(window)
    {
        let _ = classic_menu::open(
            owner,
            at,
            window.scale_factor(),
            classic_menu::Target::Items(paths),
            extended,
        );
    }
}

pub(crate) fn clear<P: Collection>(
    page: &mut P,
    event: &ClickEvent,
    window: &mut Window,
    cx: &mut Context<P>,
) {
    if event.modifiers().modified() {
        return;
    }
    let items = page.items_mut();
    items.focus.focus(window, cx);
    items.reset_input();
    items.selection.clear();
    page.changed(cx);
}

pub(crate) fn keyboard<P: Collection>(
    page: &mut P,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<P>,
) {
    if !page.items().focus.is_focused(window) {
        return;
    }
    let key = event.keystroke.key.as_str();
    let Modifiers {
        control,
        shift,
        alt,
        platform,
        ..
    } = event.keystroke.modifiers;
    if platform {
        return;
    }
    if !alt && !control && (key == "menu" || key == "f10" && shift) {
        use crate::context_menu::Style;
        let selected = &page.items().selection;
        let at = selected
            .cursor
            .filter(|i| selected.selected.contains(i))
            .or_else(|| selected.selected.first().copied())
            .and_then(|index| {
                page.items()
                    .grid
                    .anchor(index)
                    .or_else(|| page.items().surface.anchor(index))
            })
            .unwrap_or_else(|| {
                let bounds = page.scroll_handle().bounds();
                if bounds.size.width > px(0.) {
                    bounds.origin + point(px(18.), px(8.))
                } else {
                    let size = window.viewport_size();
                    point(size.width * 0.45, size.height * 0.45)
                }
            });
        menu(
            page,
            at,
            true,
            if shift { Style::Classic } else { Style::Modern },
            window,
            cx,
        );
        cx.stop_propagation();
        return;
    }
    if !alt && page.items().grid.active() && page.items_mut().move_in_grid(key, control, shift) {
        page.changed(cx);
        cx.stop_propagation();
        return;
    }
    let command = match (key, control, shift, alt) {
        ("f2", false, false, false) if can_dispatch(page, &Command::Rename) => {
            Some(Command::Rename)
        }
        ("backspace", false, _, false) => Some(Command::Back),
        ("delete", false, false, false) if page.supports(&Command::Recycle) => {
            Some(Command::Recycle)
        }
        ("delete", false, true, false) if page.supports(&Command::DeletePermanently) => {
            Some(Command::DeletePermanently)
        }
        ("a", true, false, false) => Some(Command::SelectAll),
        ("c", true, false, false) => Some(Command::Copy),
        ("c", true, true, false) => Some(Command::CopyPath),
        ("x", true, false, false) => Some(Command::Cut),
        ("enter", _, _, _) => crate::app::open::Activation::from_keys(control, shift, alt)
            .map(crate::app::open::Activation::command),
        ("escape", false, false, false) => Some(Command::CancelInteraction),
        ("space", _, _, false)
            if control
                || shift
                || page
                    .items()
                    .typeahead
                    .as_ref()
                    .is_none_or(|(_, last)| last.elapsed() >= TYPING_PAUSE) =>
        {
            Some(Command::Space {
                ctrl: control,
                shift,
            })
        }
        _ => None,
    };
    if let Some(command) = command {
        if !event.is_held {
            if !matches!(command, Command::CancelInteraction) {
                page.items_mut().reset_input();
            }
            page.items().send(command, window, cx);
        }
        cx.stop_propagation();
        return;
    }
    if alt || page.len() == 0 {
        return;
    }
    let cursor = page.items().selection.cursor;
    let (index, extend) = if let Some(index) = page.travel(key, cursor.or(Some(0))) {
        if index == cursor.unwrap_or(0) {
            page.items_mut().reset_input();
            page.reveal(index);
            page.changed(cx);
            cx.stop_propagation();
            return;
        }
        page.items_mut().reset_input();
        (index, shift)
    } else if !control && !event.keystroke.modifiers.function {
        let letter = if key == "space" {
            Some(' ')
        } else {
            event.keystroke.key_char.as_deref().and_then(|text| {
                let mut chars = text.chars();
                chars
                    .next()
                    .filter(|ch| !ch.is_control() && chars.next().is_none())
            })
        };
        let Some(letter) = letter else {
            return;
        };
        cx.stop_propagation();
        let (prefix, cycle) = type_prefix(&mut page.items_mut().typeahead, letter, Instant::now());
        let start = cursor.map_or(0, |index| index + usize::from(cycle));
        let found = (0..page.len())
            .map(|n| (start + n) % page.len())
            .find(|&index| matches_name(page.label(index), &prefix));
        let Some(index) = found else {
            return;
        };
        (index, false)
    } else {
        return;
    };
    page.items_mut()
        .selection
        .select(index, control, extend, true);
    page.reveal(index);
    page.changed(cx);
    cx.stop_propagation();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn typing_cycles_repeated_letters_and_preserves_embedded_spaces() {
        let mut state = None;
        let now = Instant::now();
        assert_eq!(type_prefix(&mut state, 'A', now), ("a".to_owned(), true));
        assert_eq!(type_prefix(&mut state, 'a', now), ("a".to_owned(), true));
        assert_eq!(type_prefix(&mut state, ' ', now), ("aa ".to_owned(), false));
        assert_eq!(
            type_prefix(&mut state, 'Ç', now + TYPING_PAUSE),
            ("ç".to_owned(), true)
        );
        assert!(matches_name("Çalışma alanı", "çal"));
        assert!(!matches_name("Documents", "documentary"));
    }

    #[test]
    fn shift_retains_anchor_and_control_moves_cursor_independently() {
        let mut set = Selection::default();
        set.select(3, false, false, false);
        set.select(6, false, true, true);
        assert_eq!(*set.selected, BTreeSet::from([3, 4, 5, 6]));
        set.select(4, false, true, true);
        set.select(0, true, false, true);
        assert_eq!(*set.selected, BTreeSet::from([3, 4]));
        set.apply(
            &Command::Space {
                ctrl: true,
                shift: false,
            },
            7,
            &|_| false,
        );
        assert_eq!(*set.selected, BTreeSet::from([0, 3, 4]));
        set.apply(&Command::InvertSelection, 7, &|_| false);
        assert_eq!(*set.selected, BTreeSet::from([1, 2, 5, 6]));
    }

    #[test]
    fn movement_follows_reading_order_and_keeps_partial_rows() {
        assert_eq!(travel("right", Some(2), 8, 3, 2), Some(3));
        assert_eq!(travel("left", Some(3), 8, 3, 2), Some(2));
        assert_eq!(travel("down", None, 8, 3, 2), Some(3));
        assert_eq!(travel("down", Some(5), 8, 3, 2), Some(7));
        assert_eq!(travel("pageup", Some(7), 8, 3, 2), Some(1));
        assert_eq!(travel("down", Some(2), 8, 1, 2), Some(3));
        assert_eq!(travel("home", None, 0, 1, 1), None);
    }

    #[test]
    fn a_section_checkbox_respects_pins_and_shows_the_mixed_state() {
        let mut set = Selection::default();
        set.select(0, false, false, false);
        assert!(!set.checked(2..6));
        set.select(3, true, false, false);
        assert!(!set.checked(2..6));
        set.check_range(2..6);
        assert!(set.checked(2..6));
        assert_eq!(*set.selected, BTreeSet::from([0, 2, 3, 4, 5]));
        set.check_range(2..6);
        assert_eq!(*set.selected, BTreeSet::from([0]));
        assert!(!set.checked(2..6));
        set.check_range(0..6);
        assert!(set.checked(0..6));
        set.check_range(0..6);
        assert!(set.selected.is_empty());
        set.check_range(6..6);
        assert!(set.selected.is_empty());
    }

    #[test]
    fn cell_clicks_checkboxes_and_reorders_discard_stale_selection_totals() {
        let mut set = Selection::default();
        let cached = Summary {
            files: true,
            paths: true,
            shell_items: false,
            same_parent: true,
            bytes: Some(81),
        };
        let _ = set.summary.set(cached);
        set.select(0, false, false, false);
        assert!(set.summary.get().is_none());
        let _ = set.summary.set(cached);
        set.check_range(0..4);
        assert!(set.summary.get().is_none());
        let _ = set.summary.set(cached);
        set.remap(|i| Some(3 - i));
        assert!(set.summary.get().is_none());
        let _ = set.summary.set(cached);
        set.clear();
        assert!(set.summary.get().is_none());
    }

    #[test]
    fn filtering_drops_hidden_selections_and_sort_follows_the_same_item() {
        let mut set = Selection::default();
        set.select(1, false, false, false);
        set.select(3, true, false, false);
        set.remap(|i| [Some(2), Some(0), Some(1), None][i]);
        assert_eq!(*set.selected, BTreeSet::from([0]));
        assert_eq!(set.cursor, None);
        set.select(1, false, true, true);
        assert_eq!(*set.selected, BTreeSet::from([0, 1]));
    }
}
