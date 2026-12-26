//! A menu belongs to the selection present on release. A pointer comparison
//! handles ordinary frames. Retain a bounded set of entry identities to match
//! after a refresh or reorder without holding on to the entire old listing.
use super::{Command, Icon, Item, RSExplorer, RowAction, Submenu, listing};
use crate::locale::{Text, tr};
use crate::{
    home::Removal,
    native_actions::PlaceVerb,
    page::Page,
    shell::{
        commands::Action,
        items::offers::{Chosen, Link, Offer, Offers, rank, read_types},
        shortcut,
    },
};
use gpui::{App, FocusHandle, SharedString};
use std::{cell::RefCell, collections::BTreeSet, path::PathBuf, rc::Rc};

/// The most files the menu lists programs to share with. For more it has the window that does.
pub(super) const SHARED_FROM_MENU: usize = 16;

pub(super) struct Files {
    pub primary: listing::Entry,
    pub documents: bool,
    selected: RefCell<Rc<BTreeSet<usize>>>,
    members: Option<Vec<listing::Entry>>,
    focus: FocusHandle,
    pub(super) folders: bool,
    pin: bool,
    removal: Option<Removal>,
}

fn members(app: &RSExplorer, selected: &BTreeSet<usize>, cx: &App) -> Option<Vec<listing::Entry>> {
    if selected.len() > 512 {
        return None;
    }
    let mut items = selected
        .iter()
        .map(|&i| match &app.page {
            Some(page) => page.entry(i, cx),
            None => app.entries.get(i).cloned(),
        })
        .collect::<Option<Vec<_>>>()?;
    items.sort_unstable_by(|a, b| a.path.cmp(&b.path).then(a.is_dir.cmp(&b.is_dir)));
    Some(items)
}
fn same_targets(a: &[listing::Entry], b: &[listing::Entry]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.is_dir == b.is_dir && a.path == b.path)
}

impl Files {
    pub fn capture(app: &RSExplorer, index: usize, cx: &App) -> Option<Self> {
        let selected = app.active_selection(cx).snapshot();
        if !selected.contains(&index) {
            return None;
        }
        let direct = selected.len() <= crate::shell::confirm::FOLDER_LIMIT;
        let (primary, documents, folders) = match &app.page {
            Some(page) => (
                page.entry(index, cx)?,
                page.selected_files(cx),
                direct && page.can_dispatch(&Command::OpenInTab, cx),
            ),
            None => (
                app.entries.get(index)?.clone(),
                app.selection_files(),
                direct
                    && selected.iter().all(|&i| {
                        app.entries.get(i).is_some_and(|item| {
                            item.is_dir
                                || item.archive().is_none()
                                    && listing::sources::opens_here(&item.path)
                        })
                    }),
            ),
        };
        let pin = matches!(app.page, Some(Page::Home(_))) && primary.is_dir;
        let shared = matches!(&app.page, Some(page @ Page::RecycleBin(_))
            if page.can_dispatch(&Command::Share, cx));
        let members = members(app, &selected, cx);
        Some(Self {
            primary,
            documents: documents || shared,
            folders,
            pin,
            selected: RefCell::new(selected),
            members,
            focus: app.focus_handle(cx),
            removal: app.home_removal(cx),
        })
    }

    pub fn current(&self, app: &RSExplorer, cx: &App) -> bool {
        if self.focus != app.focus_handle(cx) || app.home_removal(cx) != self.removal {
            return false;
        }
        let current = app.active_selection(cx);
        if current.unchanged(&self.selected.borrow()) {
            return true;
        }
        if current.len() != self.count() {
            return false;
        }
        if let Some(previous) = &self.members
            && let Some(next) = members(app, current, cx)
            && same_targets(previous, &next)
        {
            self.selected.replace(current.snapshot());
            return true;
        }
        false
    }
    pub fn count(&self) -> usize {
        self.selected.borrow().len()
    }

    /// Everything that is selected, with the item the menu was opened on first because its type
    /// decides, and whether there are folders among it.
    pub fn chosen(&self, app: &RSExplorer, cx: &App) -> (Vec<PathBuf>, bool) {
        let primary = &self.primary.path;
        let mut paths = app.active_paths(cx);
        paths.retain(|path| path != primary);
        paths.insert(0, primary.clone());
        let folders = match &app.page {
            Some(page) => !page.selected_files(cx),
            None => app.selected.contains_directory(&app.entries),
        };
        (paths, folders)
    }

    /// The commands of the type, for the first frame of the menu. A shortcut has to be read from
    /// the disk to know what it leads to, so its commands follow.
    pub fn offers(&self, app: &RSExplorer, cx: &App) -> Option<Offers> {
        let entry = &self.primary;
        if entry.is_dir
            || entry.rights().is_some()
            || app.selection_in_archive()
            || matches!(app.page, Some(Page::RecycleBin(_)))
        {
            return None;
        }
        let (paths, folders) = self.chosen(app, cx);
        if paths.iter().any(|path| shortcut::is_link(path)) {
            return None;
        }
        read_types(Chosen {
            paths: &paths,
            folders,
        })
    }

    /// What Explorer offers for something in the Recycle Bin.
    fn recycled(&self, app: &RSExplorer) -> Vec<Item> {
        let mut items = Vec::new();
        let mut add = |group, label: &'static str, shortcut, action, icon| {
            items.push(Item {
                group,
                label: label.into(),
                shortcut,
                action,
                icon: Some(icon),
                enabled: true,
            });
        };
        let run = |command| RowAction::Command(command);
        if self.documents {
            if app.context_menu.commands.phone {
                add(
                    0,
                    Action::Phone.label(),
                    "",
                    run(Command::System(Action::Phone)),
                    Icon::SendToPhone,
                );
            }
            let share = RowAction::Submenu(Submenu::Share);
            add(0, tr(Text::ShareWith), "", share, Icon::Share);
        }
        let restore = run(Command::PageRestoreSelected);
        add(0, tr(Text::Restore), "", restore, Icon::RestoreSelected);
        let compress = RowAction::Submenu(Submenu::Compress);
        add(0, tr(Text::CompressTo), "", compress, Icon::MenuCompress);
        add(
            0,
            tr(Text::Properties),
            "Alt+Enter",
            run(Command::Properties),
            Icon::MenuProperties,
        );
        add(1, tr(Text::Cut), "Ctrl+X", run(Command::Cut), Icon::Cut);
        add(
            1,
            tr(Text::Delete),
            "Delete",
            run(Command::Recycle),
            Icon::Delete,
        );
        add(
            2,
            tr(Text::ShowMoreOptions),
            "",
            RowAction::Classic,
            Icon::MenuMore,
        );
        items
    }

    pub fn items(&self, app: &RSExplorer, cx: &App) -> Vec<Item> {
        if matches!(app.page, Some(Page::RecycleBin(_))) {
            return self.recycled(app);
        }
        // A Linux distribution is mapped to a letter as a share is.
        let share = matches!(app.page, Some(Page::Linux(_) | Page::Network(_)));
        let mut items = Vec::new();
        let mut add = |group, label: SharedString, shortcut, action, icon: Option<Icon>| {
            if let RowAction::Command(command) = &action {
                if !app.supports_file_command(command) {
                    return;
                }
                if let Some(page) = &app.page
                    && !matches!(
                        command,
                        Command::System(_) | Command::SetPinned { .. } | Command::RemoveFromHome(_)
                    )
                    && !page.can_dispatch(command, cx)
                {
                    return;
                }
            }
            let enabled = !matches!(action, RowAction::Unavailable)
                && (!matches!(action, RowAction::Command(Command::Rename)) || app.can_edit_names());
            items.push(Item {
                group,
                label,
                shortcut,
                action,
                icon,
                enabled,
            });
        };
        let archive = app.selection_in_archive();
        let entry = &self.primary;
        let single = self.count() == 1;
        let direct = self.count() <= crate::shell::confirm::FOLDER_LIMIT;
        // A library is a file that opens as a folder.
        let folder = entry.is_dir || entry.is_library();
        let association = &app.context_menu.commands.associations;
        // The type of the item the menu was opened on decides for everything that is selected.
        // A shortcut offers what its target would.
        let offers = association.offers.as_ref().filter(|_| !folder && !archive);
        let link = offers.and_then(|offers| offers.link);
        let to_folder = link == Some(Link::Folder);
        let first = offers.and_then(|offers| offers.first.as_ref());
        if let Some(first) = first {
            add(
                3,
                first.label.clone().into(),
                "",
                RowAction::Offer(first.clone()),
                None,
            );
        }
        // The command that opens a file says how many it takes.
        let open = offers.map_or(direct, |offers| offers.open);
        if open {
            add(
                0,
                tr(Text::Open).into(),
                "Enter",
                RowAction::Command(Command::OpenSelection),
                Some(if folder || to_folder {
                    Icon::MenuOpenFolder
                } else {
                    Icon::Document
                }),
            );
        }
        let open_with = !folder
            && !archive
            && (single || link.is_some())
            && offers.is_none_or(|offers| offers.open_with);
        if open_with {
            // Without a program Windows knows for the type, the row itself asks for one.
            let choose = link.is_some() && !single
                || association.complete && association.programs.is_empty();
            add(
                0,
                tr(Text::OpenWith).into(),
                if open || first.is_some() { "" } else { "Enter" },
                if choose {
                    RowAction::Command(Command::OpenWith)
                } else {
                    RowAction::Submenu(Submenu::OpenWith)
                },
                Some(Icon::MenuOpenWith),
            );
        }
        if self.folders || direct && (to_folder || app.page.is_none() && !archive && entry.is_dir) {
            self.add_windows(single || to_folder || app.page.is_some(), &mut add);
        }
        if single {
            for (verb, icon) in self.place_verbs(share) {
                let action = app.context_menu.verb(&entry.path, verb);
                add(0, verb.label().into(), "", action, Some(icon));
            }
        }
        // Files that can be shared say where they are after that.
        let shared = self.documents && !archive && !self.pin;
        if self.located(app) && !shared {
            add(
                0,
                tr(Text::OpenFolderLocation).into(),
                "",
                RowAction::Command(Command::OpenContainingFolder),
                Some(Icon::MenuOpenFolder),
            );
        }
        if folder && !archive {
            let pinned = if single {
                // The Shell has a pin for the folder, not for its place on the desktop.
                entry.rights().is_none() && app.pinned(&entry.path)
            } else {
                app.selected_folders().iter().all(|path| app.pinned(path))
            };
            let (label, icon) = if pinned {
                (tr(Text::UnpinFromQuickAccess), Icon::MenuUnpin)
            } else {
                (tr(Text::PinToQuickAccess), Icon::MenuPin)
            };
            if single {
                add(
                    0,
                    label.into(),
                    "",
                    RowAction::Command(Command::SetPinned {
                        path: entry.path.clone(),
                        pinned: !pinned,
                    }),
                    Some(icon),
                );
                if !self.pin {
                    let verb = app.context_menu.start_verb();
                    add(
                        0,
                        verb.label().into(),
                        "",
                        app.context_menu.verb(&entry.path, verb),
                        Some(Icon::MenuPinStart),
                    );
                }
            } else if app.page.is_none() {
                add(
                    0,
                    label.into(),
                    "",
                    RowAction::Command(Command::PinFolders(!pinned)),
                    Some(icon),
                );
            }
        }
        if !archive && !self.pin {
            if !app.context_menu.commands.ai.is_empty() {
                add(
                    0,
                    tr(Text::AiActions).into(),
                    "",
                    RowAction::Submenu(Submenu::Ai),
                    Some(Icon::AiActions),
                );
            }
            if self.documents {
                if app.context_menu.commands.phone {
                    add(
                        0,
                        Action::Phone.label().into(),
                        "",
                        RowAction::Command(Command::System(Action::Phone)),
                        Some(Icon::SendToPhone),
                    );
                }
                let (label, action) = if self.count() <= SHARED_FROM_MENU {
                    (Text::ShareWith, RowAction::Submenu(Submenu::Share))
                } else {
                    (Text::Share, RowAction::Command(Command::Share))
                };
                add(0, tr(label).into(), "", action, Some(Icon::Share));
            }
            for (label, action, icon) in self.typed(app, single) {
                add(0, label, "", action, icon);
            }
            if self.documents
                && self.removal != Some(Removal::Favorite)
                && !matches!(link, Some(Link::Folder | Link::Web))
                || !self.documents && !single && !folder && app.page.is_none()
            {
                add(
                    0,
                    tr(Text::AddToFavoritesMenu).into(),
                    "",
                    RowAction::Command(Command::FavoriteSelection),
                    Some(Icon::Favorite),
                );
            }
            if self.documents
                && let Some(removal) = self.removal
            {
                add(
                    0,
                    removal.label().into(),
                    "",
                    RowAction::Command(Command::RemoveFromHome(removal)),
                    Some(if removal == Removal::Favorite {
                        Icon::Favorite
                    } else {
                        Icon::MenuUnpin
                    }),
                );
            }
            if app.can_archive(cx) && !matches!(app.page, Some(Page::Linux(_))) {
                add(
                    0,
                    tr(Text::CompressTo).into(),
                    "",
                    RowAction::Submenu(Submenu::Compress),
                    Some(Icon::MenuCompress),
                );
            }
        }
        add(
            1,
            tr(Text::Cut).into(),
            "Ctrl+X",
            RowAction::Command(Command::Cut),
            Some(Icon::Cut),
        );
        add(
            1,
            tr(Text::Copy).into(),
            "Ctrl+C",
            RowAction::Command(Command::Copy),
            Some(Icon::Copy),
        );
        if entry.is_dir && single && app.clipboard_files {
            add(
                1,
                tr(Text::Paste).into(),
                "Ctrl+V",
                RowAction::Command(Command::Paste),
                Some(Icon::Paste),
            );
        }
        add(
            1,
            tr(Text::Rename).into(),
            "F2",
            RowAction::Command(Command::Rename),
            Some(Icon::Rename),
        );
        if self.documents {
            add(
                1,
                tr(Text::Share).into(),
                "",
                RowAction::Command(Command::Share),
                Some(Icon::Share),
            );
        }
        add(
            1,
            tr(Text::Delete).into(),
            "Delete",
            RowAction::Command(Command::Recycle),
            Some(Icon::Delete),
        );
        add(
            0,
            tr(Text::CopyAsPath).into(),
            "Ctrl+Shift+C",
            RowAction::Command(Command::CopyPath),
            Some(Icon::MenuCopyPath),
        );
        if single && self.documents && app.destination().is_some() && association.new_menu {
            add(
                0,
                tr(Text::New).into(),
                "",
                RowAction::Submenu(Submenu::New),
                Some(Icon::MenuNew),
            );
        }
        add(
            0,
            tr(Text::Properties).into(),
            "Alt+Enter",
            RowAction::Command(Command::Properties),
            Some(Icon::MenuProperties),
        );
        add(
            2,
            tr(Text::ShowMoreOptions).into(),
            "",
            RowAction::Classic,
            Some(Icon::MenuMore),
        );
        items
    }

    /// Whether the list has things from more than one folder, so that the menu says where this
    /// one is.
    fn located(&self, app: &RSExplorer) -> bool {
        self.count() == 1
            && (app.search_query().is_some()
                || app.page.is_some() && !self.pin
                || matches!(app.source, listing::Source::Library(_)))
            && self
                .primary
                .path
                .parent()
                .is_some_and(|parent| parent.is_absolute())
    }

    /// What Windows does with places on the desktop and with shares.
    fn place_verbs(&self, share: bool) -> Vec<(PlaceVerb, Icon)> {
        let map = (PlaceVerb::MapDrive, Icon::MenuMapDrive);
        let is = |place: &str| {
            self.primary.is_place() && self.primary.path == std::path::Path::new(place)
        };
        if share {
            vec![map]
        } else if is(listing::NETWORK_PLACE) || is(crate::places_tree::THIS_PC_PLACE) {
            vec![map, (PlaceVerb::DisconnectDrive, Icon::MenuDisconnectDrive)]
        } else if is(listing::RECYCLE_PLACE) {
            vec![(PlaceVerb::EmptyBin, Icon::RecycleBin)]
        } else {
            Vec::new()
        }
    }

    /// Explorer opens several folders in windows, never in tabs.
    fn add_windows(
        &self,
        tab: bool,
        add: &mut impl FnMut(u8, SharedString, &'static str, RowAction, Option<Icon>),
    ) {
        if tab {
            add(
                0,
                tr(Text::OpenInNewTab).into(),
                "",
                RowAction::Command(Command::OpenInTab),
                Some(Icon::MenuOpenTab),
            );
        }
        add(
            0,
            tr(Text::OpenInNewWindow).into(),
            "",
            RowAction::Command(Command::NewWindowSelection),
            Some(Icon::WindowNew),
        );
    }

    /// The rows between Share with and Add to Favorites, which depend on the type of the file.
    fn typed(
        &self,
        app: &RSExplorer,
        single: bool,
    ) -> Vec<(SharedString, RowAction, Option<Icon>)> {
        use crate::native_actions::PictureAction::{self, RotateLeft, RotateRight, Wallpaper};
        let entry = &self.primary;
        if entry.is_dir || entry.rights().is_some() {
            return Vec::new();
        }
        let association = &app.context_menu.commands.associations;
        let offers = association.offers.as_ref();
        let link = offers.and_then(|offers| offers.link);
        let subject = offers.map_or(&entry.path, |offers| &offers.subject);
        let own = |verb: &str, label: &'static str, access| {
            RowAction::Offer(Offer {
                verb: verb.into(),
                label: label.into(),
                access: Some(access),
                lone: false,
            })
        };
        let mut rows: Vec<(usize, SharedString, RowAction, Option<Icon>)> = Vec::new();
        if self.located(app) {
            rows.push((
                rank("opencontaining"),
                tr(Text::OpenFileLocation).into(),
                RowAction::Command(Command::OpenContainingFolder),
                Some(Icon::MenuOpenFolder),
            ));
        }
        if (single || link.is_none()) && Action::extracts(subject) {
            rows.push((
                rank("extract"),
                tr(Text::ExtractAllMenu).into(),
                RowAction::Command(Command::System(Action::Extract)),
                Some(Icon::Extract),
            ));
        }
        if crate::preview::is_photo(subject) && (single || link.is_none() && app.page.is_none()) {
            for (action, verb, access, visible, icon) in [
                (
                    Wallpaper,
                    "setdesktopwallpaper",
                    'B',
                    association.wallpaper,
                    Icon::SetWallpaper,
                ),
                (
                    RotateRight,
                    "rotate90",
                    'T',
                    association.rotate,
                    Icon::RotateRight,
                ),
                (
                    RotateLeft,
                    "rotate270",
                    'L',
                    association.rotate,
                    Icon::RotateLeft,
                ),
            ] {
                let label = if action == PictureAction::Wallpaper {
                    tr(Text::SetDesktopBackground)
                } else {
                    action.label()
                };
                if visible {
                    let command = if link.is_some() {
                        own(verb, label, access)
                    } else {
                        RowAction::Command(Command::Picture(action))
                    };
                    rows.push((rank(verb), label.into(), command, Some(icon)));
                }
            }
        }
        if app.page.is_none()
            && let Some(offers) = offers
        {
            if single && let Some(link) = link.filter(|link| *link != Link::Web) {
                let folder = matches!(link, Link::Folder | Link::File { container: true });
                let label = if folder {
                    tr(Text::OpenFolderLocation)
                } else {
                    tr(Text::OpenFileLocation)
                };
                rows.push((
                    rank("opencontaining"),
                    label.into(),
                    RowAction::Reveal(offers.subject.clone()),
                    Some(Icon::MenuOpenFolder),
                ));
            }
            if link == Some(Link::Folder) {
                rows.push((
                    rank("pintohome"),
                    tr(Text::PinToQuickAccess).into(),
                    own("pintohome", tr(Text::PinToQuickAccess), 'Q'),
                    Some(Icon::MenuPin),
                ));
                rows.push((
                    rank("pintostartscreen"),
                    tr(Text::PinToStart).into(),
                    own("PinToStartScreen", tr(Text::PinToStart), 'P'),
                    Some(Icon::MenuPinStart),
                ));
            }
            for offer in &offers.rows {
                // Pictures, archives and links have their own rows for some of these.
                if rows.iter().any(|(at, ..)| *at == rank(&offer.verb)) {
                    continue;
                }
                let icon = match rank(&offer.verb) {
                    at if at == rank("runas") => Some(Icon::RunAsAdministrator),
                    at if at == rank("windows.powershell.run") => Some(Icon::RunWithPowerShell),
                    at if at == rank("install") => Some(Icon::Install),
                    at if at == rank("format") => Some(Icon::MenuFormat),
                    at if at == rank("eject") => Some(Icon::Eject),
                    // Unpin from Start stands where Pin to Start does.
                    at if at >= rank("pintostartscreen") => Some(Icon::MenuPinStart),
                    _ => None,
                };
                rows.push((
                    rank(&offer.verb),
                    offer.label.clone().into(),
                    RowAction::Offer(offer.clone()),
                    icon,
                ));
            }
        }
        rows.sort_by_key(|(rank, ..)| *rank);
        rows.into_iter()
            .map(|(_, label, action, icon)| (label, action, icon))
            .collect()
    }
}
