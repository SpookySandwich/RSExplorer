//! The command bar and its overflow mount the same menus.
use super::*;
use crate::locale::{Text, tr};
use crate::shell::commands::Action as ShellCommand;
use crate::{
    flyout::{Item, Menu},
    page::Page,
};

type Row = Item<Command>;
type Model = Menu<Command>;

pub(super) fn model(
    disclosure: Disclosure,
    app: &RSExplorer,
    plan: &overflow::Plan,
    options: &MoreState,
    theme: Theme,
    window: &Window,
    cx: &mut Context<RSExplorer>,
) -> Option<Model> {
    Some(match disclosure {
        Disclosure::Page(_) => return crate::page::menu(app, theme, window, cx),
        Disclosure::New => new(app, window, cx),
        Disclosure::Sort => sort(app, cx),
        Disclosure::View => view(app, theme, cx),
        Disclosure::Search => search(app, theme),
        Disclosure::More => more(app, plan, options, theme, window, cx),
    })
}

fn new(app: &RSExplorer, window: &Window, cx: &mut Context<RSExplorer>) -> Model {
    let types = new_item_types(app);
    let keys: Vec<_> = types
        .iter()
        .map(|kind| new_type_icon(kind, window.scale_factor()))
        .collect();
    let images = ShellIcons::visible(&keys, window.window_handle(), cx);
    let rows = types
        .into_iter()
        .zip(images)
        .map(|(kind, state)| {
            let glyph = div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(16.))
                .children(
                    state
                        .ready()
                        .map(|image| img(image).size(px(16.)).flex_none()),
                );
            let label = kind.label().to_owned();
            let link = kind.extension() == Some("lnk");
            let command = if link {
                Command::NewShortcut
            } else {
                Command::NewItem(kind)
            };
            Item::action(label, command).glyph(glyph.into_any_element())
        })
        .collect();
    Menu::new(tr(Text::New), 0., rows).fitted(false)
}

fn sort(app: &RSExplorer, cx: &App) -> Model {
    let current = app.current_sort(cx);
    let mut primary = Vec::new();
    let mut extra = Vec::new();
    if let Some(page) = &app.page {
        let first = if page.arrangement(cx).is_some() {
            3
        } else {
            usize::MAX
        };
        for (label, cmd, checked) in page.sort_choices(false, cx) {
            let enabled = page.can_dispatch(&cmd, cx);
            let destination = if primary.len() >= first {
                &mut extra
            } else {
                &mut primary
            };
            destination.push(Item::action(label, cmd).dot(checked).enabled(enabled));
        }
    } else {
        let mut fields = app.sort_fields();
        if app.search_query().is_some() {
            fields.truncate(8);
        }
        // Explorer has three of them before More.
        for field in fields {
            let destination = if primary.len() >= 3 {
                &mut extra
            } else {
                &mut primary
            };
            destination.push(
                Item::action(app.field_label(field), Command::SetSortColumn(field))
                    .dot(!app.unsorted && current.is_some_and(|s| s.column == field)),
            );
        }
    }
    if !extra.is_empty() {
        // The dot is here too when the column in force is one of those, or none is.
        let unsorted = match &app.page {
            Some(page) => page.arrangement(cx).is_some_and(|now| now.unsorted),
            None => app.unsorted,
        };
        let within = extra.iter().any(Item::is_dotted);
        let more = Item::branch(Menu::new(tr(Text::More), 136., extra));
        primary.push(if within || unsorted {
            more.dot(true)
        } else {
            more
        });
    }
    primary.push(
        Item::action(tr(Text::Ascending), Command::SetSortDirection(false))
            .tip(tr(Text::AscendingTip))
            .dot(current.is_some_and(|s| !s.descending))
            .enabled(current.is_some())
            .section(),
    );
    primary.push(
        Item::action(tr(Text::Descending), Command::SetSortDirection(true))
            .tip(tr(Text::DescendingTip))
            .dot(current.is_some_and(|s| s.descending))
            .enabled(current.is_some()),
    );
    if app.can_group(cx) {
        let groups = app
            .group_choices(cx)
            .into_iter()
            .map(|choice| {
                let item = Item::action(choice.label, choice.command).dot(choice.checked);
                if choice.section { item.section() } else { item }
            })
            .collect();
        primary
            .push(Item::branch(Menu::new(tr(Text::GroupBy), 0., groups).fitted(false)).section());
    }
    Menu::new(
        tr(Text::Sort),
        if app.can_group(cx) { 152. } else { 201. },
        primary,
    )
}

fn view(app: &RSExplorer, theme: Theme, cx: &App) -> Model {
    let mode = app.current_view(cx).preset();
    let mut layouts: Vec<_> = [
        FolderView::ExtraLarge,
        FolderView::Large,
        FolderView::Medium,
        FolderView::Small,
        FolderView::List,
        FolderView::Details,
        FolderView::Tiles,
        FolderView::Content,
    ]
    .into_iter()
    .filter(|&view| app.page.as_ref().is_none_or(|page| page.offers(view)))
    .map(|view| {
        let cmd = Command::SetFolderView(view);
        let enabled = app
            .page
            .as_ref()
            .is_none_or(|page| page.can_dispatch(&cmd, cx));
        Item::action(view.label(), cmd)
            .enabled(enabled)
            .dot(view == mode)
            .glyph(menu_glyph(view.symbol(), enabled, theme))
    })
    .collect();
    layouts.push(
        Item::action(tr(Text::DetailsPane), Command::ToggleDetails)
            .section()
            .shortcut("Alt+Shift+P")
            .dot(!app.layout.preview_button())
            .glyph(menu_glyph(Icon::MenuDetailsPane, true, theme)),
    );
    layouts.push(
        Item::action(tr(Text::PreviewPane), Command::TogglePreview)
            .shortcut("Alt+P")
            .dot(app.layout.preview_button())
            .glyph(menu_glyph(Icon::MenuPreviewPane, true, theme)),
    );
    let show = vec![
        Item::action(tr(Text::NavigationPane), Command::ToggleNavigation)
            .check(!app.layout.panes.hidden)
            .tip(tr(Text::ShowHideNavigation))
            .glyph(command_icon(Icon::NavigationPane, 16., true, theme)),
        Item::action(tr(Text::CompactView), Command::ToggleCompact)
            .section()
            .check(app.layout.compact)
            .tip(tr(Text::CompactTip))
            .glyph(command_icon(Icon::Compact, 16., true, theme)),
        Item::action(tr(Text::ItemCheckBoxes), Command::ToggleCheckboxes)
            .section()
            .check(app.layout.checkboxes)
            .tip(tr(Text::CheckBoxesTip))
            .glyph(command_icon(Icon::Checkboxes, 16., true, theme)),
        Item::action(tr(Text::FileNameExtensions), Command::ToggleExtensions)
            .check(app.show_file_extensions)
            .tip(tr(Text::ExtensionsTip))
            .glyph(command_icon(Icon::MenuExtensions, 16., true, theme)),
        Item::action(tr(Text::HiddenItems), Command::ToggleHidden)
            .check(app.show_hidden)
            .tip(tr(Text::HiddenItemsTip))
            .glyph(command_icon(Icon::MenuHidden, 16., true, theme)),
    ];
    layouts.push(Item::branch(Menu::new(tr(Text::Show), 0., show).fitted(true)).section());
    Menu::new(tr(Text::View), 0., layouts).fitted(true)
}

fn search(app: &RSExplorer, theme: Theme) -> Model {
    let glyph = |symbol| menu_glyph(symbol, true, theme);
    let f = app.search_filters();
    // Choosing the row that is on turns it off, as in Explorer.
    let dates = DATE_CHOICES
        .into_iter()
        .map(|(span, label)| {
            let on = f.date == Some(span);
            Item::action(tr(label), Command::SearchDate((!on).then_some(span))).dot(on)
        })
        .collect();
    let kinds = KIND_CHOICES
        .into_iter()
        .map(|(kind, label)| {
            let on = f.kind == Some(kind);
            Item::action(tr(label), Command::SearchKind((!on).then_some(kind))).dot(on)
        })
        .collect();
    let sizes = SizeBand::ALL
        .into_iter()
        .map(|band| {
            let on = f.size == Some(band);
            Item::action(band.label(), Command::SearchSize((!on).then_some(band))).dot(on)
        })
        .collect();
    // Home, This PC and a library have no folder of their own to stay in.
    let own_folder = app
        .source_page()
        .map_or(!app.in_library(), |page| matches!(page, Page::Gallery(_)));
    Menu::new(
        tr(Text::SearchOptions),
        263.,
        vec![
            Item::action(tr(Text::AllSubfolders), Command::SearchSubfolders(true))
                .dot(f.subfolders)
                .tip(tr(Text::AllSubfoldersTip))
                .glyph(glyph(Icon::SearchSubfolders)),
            Item::action(tr(Text::CurrentFolder), Command::SearchSubfolders(false))
                .dot(!f.subfolders)
                .tip(tr(Text::CurrentFolderTip))
                .glyph(glyph(Icon::SearchCurrent))
                .enabled(own_folder),
            Item::branch(Menu::new(tr(Text::DateModified), 164., dates))
                .glyph(glyph(Icon::SearchDate))
                .section(),
            Item::branch(Menu::new(tr(Text::Kind), 190., kinds)).glyph(glyph(Icon::SearchKind)),
            Item::branch(Menu::new(tr(Text::Size), 235., sizes)).glyph(glyph(Icon::SearchSize)),
            Item::action(tr(Text::SystemFiles), Command::SearchSystem(!f.system))
                .check(f.system)
                .tip(tr(Text::SystemFilesTip))
                .glyph(glyph(Icon::SearchSystem))
                .section(),
            Item::action(
                tr(Text::ZippedFolders),
                Command::SearchArchives(!f.archives),
            )
            .check(f.archives)
            .tip(tr(Text::ZippedFoldersTip))
            .glyph(glyph(Icon::SearchArchives)),
            Item::action(tr(Text::FileContents), Command::SearchContents(!f.contents))
                .check(f.contents)
                .tip(tr(Text::FileContentsTip))
                .glyph(glyph(Icon::SearchContents)),
            Item::action(tr(Text::IndexedLocations), Command::IndexedLocations)
                .tip(tr(Text::IndexedLocationsTip))
                .glyph(glyph(Icon::SearchIndexed))
                .section(),
        ],
    )
}

/// The row See more has for a command the bar has no room for. A rule of the bar has none.
fn overflowed(
    app: &RSExplorer,
    slot: overflow::Slot,
    theme: Theme,
    window: &Window,
    cx: &mut Context<RSExplorer>,
) -> Option<Row> {
    use overflow::Slot;
    let glyph = |icon, enabled| menu_glyph(icon, enabled, theme);
    Some(match slot {
        Slot::Rule(_) => return None,
        Slot::New => {
            let enabled = can_make_new(app);
            Item::branch(new(app, window, cx))
                .glyph(glyph(Icon::MenuNew, enabled))
                .enabled(enabled)
                .tip(tr(Text::NewTip))
        }
        Slot::File(index) => {
            let item = overflow::file_items(app).swap_remove(index);
            let enabled = item.available(app, cx);
            Item::action(item.name, item.command)
                .enabled(enabled)
                .glyph(glyph(item.icon, enabled))
                .shortcut(item.key)
        }
        Slot::Sort => {
            let enabled = app.current_sort(cx).is_some();
            Item::branch(sort(app, cx))
                .glyph(glyph(Icon::Sort, enabled))
                .enabled(enabled)
                .tip(tr(Text::SortTip))
        }
        Slot::View => Item::branch(view(app, theme, cx))
            .glyph(glyph(app.current_view(cx).symbol(), true))
            .tip(tr(Text::ViewTip)),
        Slot::Page(index) => crate::page::overflowed(app, index, theme, window, cx)?,
        Slot::SearchOptions => {
            Item::branch(search(app, theme)).glyph(glyph(Icon::SearchOptions, true))
        }
        Slot::CloseSearch => Item::action(tr(Text::CloseSearch), Command::ClearSearch)
            .glyph(glyph(Icon::CloseSearch, true)),
        Slot::Extra(item) => {
            Item::action(item.action.label(), item.action.command()).glyph(glyph(item.icon, true))
        }
    })
}

fn more(
    app: &RSExplorer,
    plan: &overflow::Plan,
    options: &MoreState,
    theme: Theme,
    window: &Window,
    cx: &mut Context<RSExplorer>,
) -> Model {
    let row = |label: &'static str, cmd, enabled, icon| {
        Item::action(label, cmd)
            .enabled(enabled)
            .glyph(menu_glyph(icon, enabled, theme))
    };
    let mut items: Vec<Row> = plan
        .overflow()
        .iter()
        .filter_map(|&slot| overflowed(app, slot, theme, window, cx))
        .collect();
    let has_entries = app.page.as_ref().map_or(!app.entries.is_empty(), |page| {
        page.can_dispatch(&Command::SelectAll, cx)
    });
    let has_selection = app.page.as_ref().map_or(!app.selected.is_empty(), |page| {
        page.can_dispatch(&Command::Deselect, cx)
    });
    let selected = app.selected_entry(cx);
    let selected = selected.as_deref();
    let history = &options.history;
    let mut new_group = !items.is_empty();
    for (action, icon, shortcut) in [
        (ShellCommand::Undo, Icon::Undo, "Ctrl+Z"),
        (ShellCommand::Redo, Icon::Redo, "Ctrl+Y"),
    ] {
        if let Some(tip) = history.description(action) {
            let command = row(
                action.label(),
                Command::History(action, tip.to_owned()),
                true,
                icon,
            )
            .shortcut(shortcut)
            .tip(tip.to_owned());
            items.push(if new_group {
                command.section()
            } else {
                command
            });
            new_group = false;
        }
    }
    let this_pc = matches!(app.page, Some(Page::ThisPc(_)));
    // The drive selected in This PC, or the one whose root is open with nothing selected.
    let drive = if this_pc {
        app.page.as_ref().and_then(|page| page.local_drive(cx))
    } else {
        Some(&app.cwd)
            .filter(|path| {
                app.page.is_none()
                    && !has_selection
                    && path.is_absolute()
                    && path.parent().is_none()
                    && app.search_query().is_none()
                    && crate::shell::content::local_drive(path)
            })
            .cloned()
    };
    if this_pc || drive.is_some() {
        use crate::native_actions::PlaceVerb;
        let tools = [
            (PlaceVerb::CleanUp, Icon::MenuCleanUp),
            (PlaceVerb::Optimize, Icon::MenuOptimize),
            (PlaceVerb::Format, Icon::MenuFormat),
        ];
        let network = [
            (PlaceVerb::MediaServer, Icon::MenuMediaServer),
            (PlaceVerb::AddNetworkLocation, Icon::MenuNetworkLocation),
            (PlaceVerb::MapDrive, Icon::MenuMapDrive),
            (PlaceVerb::DisconnectDrive, Icon::MenuDisconnectDrive),
        ];
        let tools = drive.as_deref().map(|drive| (drive, &tools[..]));
        let network = this_pc.then_some((app.cwd.as_path(), &network[..]));
        for (path, verbs) in tools.into_iter().chain(network) {
            for (index, &(verb, icon)) in verbs.iter().enumerate() {
                let command = Command::Place(path.to_owned(), verb);
                let item = row(verb.command_label(), command, true, icon);
                let item = match verb {
                    PlaceVerb::CleanUp => item.tip(tr(Text::CleanUpDriveTip)),
                    PlaceVerb::Optimize => item.tip(tr(Text::OptimizeDriveTip)),
                    PlaceVerb::Format => item.tip(tr(Text::FormatDriveTip)),
                    _ => item,
                };
                let first = index == 0 && !items.is_empty();
                items.push(if first { item.section() } else { item });
            }
        }
    }
    let mut selected_group = !items.is_empty();
    if has_selection && app.can_archive(cx) {
        let zip = row(
            tr(Text::CompressToZip),
            Command::System(ShellCommand::Zip),
            true,
            Icon::MenuCompress,
        )
        .tip(tr(Text::CompressToZipTip));
        items.push(if selected_group { zip.section() } else { zip });
        selected_group = false;
    }

    let rights = app.selection_rights();
    let folder = if app.selection_in_archive() {
        None
    } else if has_selection {
        // A drive has its pin only in the right-click menu, and a recycled folder has none.
        selected
            .filter(|e| e.is_dir || e.is_library())
            .filter(|_| !matches!(app.page, Some(Page::ThisPc(_) | Page::RecycleBin(_))))
            .map(|e| e.path.as_path())
    } else {
        app.committed_directory().filter(|p| match &app.page {
            Some(page) => matches!(page, Page::Network(_) | Page::Linux(_)),
            None => p.is_absolute(),
        })
    };
    if let Some(path) = folder.filter(|p| p.is_absolute() || crate::shell::items::name(p).is_some())
    {
        let pinned = (!has_selection || rights.is_none()) && app.pinned(path);
        let (label, icon) = if pinned {
            (tr(Text::UnpinFromQuickAccess), Icon::MenuUnpin)
        } else {
            (tr(Text::PinToQuickAccess), Icon::MenuPin)
        };
        let pin = row(
            label,
            Command::SetPinned {
                path: path.to_owned(),
                pinned: !pinned,
            },
            true,
            icon,
        )
        .tip(tr(if pinned {
            Text::UnpinFromQuickAccess
        } else {
            Text::PinFolderTip
        }));
        items.push(if selected_group { pin.section() } else { pin });
    }
    let format = app.archive_format();
    let several = app.page.is_none()
        && !app.selection_in_archive()
        && rights.is_none()
        && app.selected.len() > 1;
    let folders = if several {
        app.selected_folders()
    } else {
        Vec::new()
    };
    if !folders.is_empty() {
        let pinned = folders.iter().all(|path| app.pinned(path));
        let (label, tip, icon) = if pinned {
            (
                Text::UnpinFromQuickAccess,
                Text::UnpinFromQuickAccess,
                Icon::MenuUnpin,
            )
        } else {
            (Text::PinToQuickAccess, Text::PinFolderTip, Icon::MenuPin)
        };
        items.push(row(tr(label), Command::PinFolders(!pinned), true, icon).tip(tr(tip)));
    }
    if crate::shell::items::has_favorites()
        && (format.is_some()
            || several && folders.is_empty()
            || selected.is_some_and(|f| {
                !f.is_dir && !f.is_library() && f.path.is_absolute() && f.archive().is_none()
            }) && !matches!(&app.page, Some(Page::RecycleBin(_))))
    {
        let favorite = if let Some(removal @ crate::home::Removal::Favorite) = app.home_removal(cx)
        {
            row(
                removal.label(),
                Command::RemoveFromHome(removal),
                true,
                Icon::Favorite,
            )
        } else {
            row(
                tr(Text::AddToFavorites),
                Command::FavoriteSelection,
                true,
                Icon::Favorite,
            )
            .tip(tr(Text::AddToFavorites))
        };
        items.push(if selected_group {
            favorite.section()
        } else {
            favorite
        });
    }
    if has_selection
        && format.is_none_or(|format| format.copies_path())
        && rights.is_none_or(|rights| rights.is_file())
        && !matches!(
            app.page,
            Some(Page::ThisPc(_) | Page::RecycleBin(_) | Page::Linux(_))
        )
    {
        let enabled = app
            .page
            .as_ref()
            .is_none_or(|page| page.can_dispatch(&Command::CopyPath, cx));
        items.push(
            row(
                tr(Text::CopyPath),
                Command::CopyPath,
                enabled,
                Icon::MenuCopyPath,
            )
            .tip(tr(Text::CopyPathTip)),
        );
    }
    let place = app.page.as_ref().is_some_and(Page::has_properties);
    let properties = if has_selection || app.page.is_some() && !place {
        Command::Properties
    } else {
        Command::FolderProperties
    };
    let can_properties = app.page.as_ref().map_or_else(
        || match format {
            Some(format) => !has_selection || format.has_properties(),
            None if has_selection => rights.is_none_or(|rights| rights.has_properties()),
            None => app.can_folder_properties(),
        },
        |page| place && !has_selection || page.can_dispatch(&Command::Properties, cx),
    );
    items.extend([
        row(
            tr(Text::SelectAll),
            Command::SelectAll,
            has_entries,
            Icon::MenuSelectAll,
        )
        .tip(tr(Text::SelectAllTip))
        .shortcut("Ctrl+A")
        .section(),
        row(
            tr(Text::SelectNone),
            Command::Deselect,
            has_entries,
            Icon::MenuSelectNone,
        )
        .tip(tr(Text::SelectNoneTip)),
        row(
            tr(Text::InvertSelection),
            Command::InvertSelection,
            has_entries,
            Icon::MenuInvert,
        )
        .tip(tr(Text::InvertSelectionTip)),
        row(
            tr(Text::Properties),
            properties,
            can_properties,
            Icon::MenuProperties,
        )
        .tip(tr(Text::PropertiesTip))
        .shortcut("Alt+Enter")
        .section(),
        Item::action(tr(Text::Options), Command::FolderOptions)
            .glyph(command_icon(Icon::MenuOptions, 16., true, theme))
            .tip(tr(Text::OptionsTip)),
        // Explorer has no such row, and its menu is as wide as its own rows.
        Item::action(tr(Text::RSExplorerSettings), Command::OpenSettings)
            .glyph(crate::icons::command_icon(Icon::Settings, 16., true, theme))
            .snug(),
    ]);
    Menu::new(tr(Text::MoreOptions), 0., items)
        .roomy()
        .spanning()
}
