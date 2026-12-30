//! Both the command strip and its overflow use this plan. There is only one
//! definition of each item, including when it should be enabled.
use super::*;
use crate::command_bar::{
    FAR, GLYPH, NEAR, RULE_MARGIN, Room, label_width, menu, named, rule, settle, slot,
};
use crate::locale::{Text, tr};
use crate::{
    native_actions::PictureAction,
    page::{Page, PageCommand},
};

#[derive(Clone, Copy)]
pub(super) struct ExtraCommand {
    pub id: &'static str,
    pub icon: Icon,
    pub action: ExtraAction,
}

#[derive(Clone, Copy)]
pub(super) enum ExtraAction {
    Picture(PictureAction),
    Extract,
}
impl ExtraAction {
    pub fn text(self) -> Text {
        match self {
            Self::Picture(action) => action.text(),
            Self::Extract => Text::ExtractAll,
        }
    }
    pub fn label(self) -> &'static str {
        tr(self.text())
    }
    pub fn command(self) -> Command {
        match self {
            Self::Picture(action) => Command::Picture(action),
            Self::Extract => Command::System(crate::shell::commands::Action::Extract),
        }
    }
}

const PICTURES: [ExtraCommand; 3] = [
    ExtraCommand {
        id: "set-background",
        icon: Icon::SetWallpaper,
        action: ExtraAction::Picture(PictureAction::Wallpaper),
    },
    ExtraCommand {
        id: "rotate-left",
        icon: Icon::RotateLeft,
        action: ExtraAction::Picture(PictureAction::RotateLeft),
    },
    ExtraCommand {
        id: "rotate-right",
        icon: Icon::RotateRight,
        action: ExtraAction::Picture(PictureAction::RotateRight),
    },
];
const EXTRACT: [ExtraCommand; 1] = [ExtraCommand {
    id: "extract-all",
    icon: Icon::Extract,
    action: ExtraAction::Extract,
}];

#[derive(Clone, Copy, Default, Debug)]
enum Group {
    #[default]
    None,
    Pictures,
    Archive,
}
impl Group {
    fn get(app: &RSExplorer, cx: &App) -> Self {
        if let Some(format) = app.archive_format() {
            return if format.can_extract_all() {
                Self::Archive
            } else {
                Self::None
            };
        }
        if matches!(app.page, Some(Page::RecycleBin(_))) {
            return Self::None;
        }
        if app.only_pictures(cx) {
            return Self::Pictures;
        }
        if let Some(file) = app
            .selected_entry(cx)
            .filter(|entry| !entry.is_dir && entry.path.is_absolute() && entry.archive().is_none())
            && crate::shell::commands::Action::extracts(&file.path)
        {
            return Self::Archive;
        }
        Self::None
    }
    fn items(self) -> &'static [ExtraCommand] {
        match self {
            Self::None => &[],
            Self::Pictures => &PICTURES,
            Self::Archive => &EXTRACT,
        }
    }
}

/// One place on the bar.
#[derive(Clone, Copy)]
pub(super) enum Slot {
    New,
    /// A rule, and what is free after it.
    Rule(f32),
    /// A command for files, by its place among them.
    File(usize),
    Sort,
    View,
    /// A command the page in view brings, by its place among them.
    Page(usize),
    SearchOptions,
    CloseSearch,
    Extra(&'static ExtraCommand),
}

impl Slot {
    fn width(self, page: &[PageCommand], word: &dyn Fn(Text) -> f32, scale: f32) -> f32 {
        let (width, margin) = match self {
            Self::New => (menu(word(Text::New)), NEAR),
            Self::Rule(after) => return rule(after, scale),
            Self::File(_) => (GLYPH, 0.),
            Self::Sort => (menu(word(Text::Sort)), NEAR),
            Self::View => (menu(word(Text::View)), NEAR),
            Self::Page(index) => {
                let command = page[index];
                let surface = if command.menu { menu } else { named };
                (surface(word(command.text)), command.margin)
            }
            Self::SearchOptions => (menu(word(Text::SearchOptions)), FAR),
            Self::CloseSearch => (named(word(Text::CloseSearch)), FAR),
            Self::Extra(item) => (named(word(item.action.text())), FAR),
        };
        slot(width, margin, scale)
    }
}

/// The room between the end of the pane toggle and the edge of the window.
pub(super) const END: f32 = 10.;

/// The commands for what is in view, in order, and how many of them the bar has room for. See
/// more has the rest.
#[derive(Clone, Default)]
pub(super) struct Plan {
    slots: Rc<[Slot]>,
    shown: usize,
}

impl Plan {
    pub fn for_window(app: &RSExplorer, before: &Self, window: &Window, cx: &App) -> Self {
        let page = app.page.as_ref().map_or(&[][..], |page| page.bar(cx));
        let search: &[Slot] = match app.search_query() {
            Some(_) if app.page.is_none() => &[Slot::SearchOptions, Slot::CloseSearch],
            Some(_) => &[Slot::CloseSearch],
            None => &[],
        };
        let slots = slots(
            file_items(app).len(),
            page,
            search,
            Group::get(app, cx).items(),
        );
        let word = |text| label_width(tr(text), window);
        let scale = window.scale_factor();
        let trailing = slot(named(word(pane_toggle(app).text)), 0., scale)
            + crate::text_mode::laid_out(END, scale);
        // Other commands start over, as if the bar had always been this wide.
        let before = (before.slots.len() == slots.len()).then_some(before.shown);
        let shown = settle(
            window.viewport_size().width.into(),
            scale,
            before,
            |shown| *shown,
            |width| {
                fit(
                    &slots,
                    page,
                    Room::new(width, trailing, scale),
                    &word,
                    scale,
                )
            },
        );
        Self { slots, shown }
    }

    pub fn visible(&self) -> &[Slot] {
        &self.slots[..self.shown]
    }

    pub fn overflow(&self) -> &[Slot] {
        &self.slots[self.shown..]
    }

    pub fn on_bar(&self, which: Disclosure) -> bool {
        which == Disclosure::More
            || self.visible().iter().any(|slot| {
                matches!(
                    (which, slot),
                    (Disclosure::New, Slot::New)
                        | (Disclosure::Sort, Slot::Sort)
                        | (Disclosure::View, Slot::View)
                        | (Disclosure::Page(_), Slot::Page(0))
                        | (Disclosure::Search, Slot::SearchOptions)
                )
            })
    }
}

/// Every group of commands but the first follows a rule, and so does See more.
fn slots(
    files: usize,
    page: &[PageCommand],
    search: &[Slot],
    group: &'static [ExtraCommand],
) -> Rc<[Slot]> {
    const RULE: Slot = Slot::Rule(RULE_MARGIN);
    let mut slots = vec![Slot::New, Slot::Rule(NEAR)];
    slots.extend((0..files).map(Slot::File));
    slots.extend([RULE, Slot::Sort, Slot::View]);
    if page.first().is_some_and(|command| command.margin == FAR) {
        slots.push(RULE);
    }
    slots.extend((0..page.len()).map(Slot::Page));
    if !search.is_empty() {
        slots.push(RULE);
        slots.extend(search);
    }
    if !group.is_empty() {
        slots.push(RULE);
        slots.extend(group.iter().map(Slot::Extra));
    }
    slots.push(RULE);
    slots.into()
}

fn fit(
    slots: &[Slot],
    page: &[PageCommand],
    mut room: Room,
    word: &dyn Fn(Text) -> f32,
    scale: f32,
) -> usize {
    slots
        .iter()
        .take_while(|slot| room.take(slot.width(page, word, scale)))
        .count()
}

pub(super) struct FileItem {
    pub id: &'static str,
    pub name: &'static str,
    pub key: &'static str,
    pub icon: Icon,
    pub command: Command,
    pub enabled: bool,
}

pub(super) fn file_items(app: &RSExplorer) -> Vec<FileItem> {
    let selected = !app.selected.is_empty();
    vec![
        FileItem {
            id: "cut",
            name: tr(Text::Cut),
            key: "Ctrl+X",
            icon: Icon::Cut,
            command: Command::Cut,
            enabled: selected,
        },
        FileItem {
            id: "copy",
            name: tr(Text::Copy),
            key: "Ctrl+C",
            icon: Icon::Copy,
            command: Command::Copy,
            enabled: selected,
        },
        FileItem {
            id: "paste",
            name: tr(Text::Paste),
            key: "Ctrl+V",
            icon: Icon::Paste,
            command: Command::Paste,
            enabled: app.drop_destination().is_some() && app.clipboard_files,
        },
        FileItem {
            id: "rename",
            name: tr(Text::Rename),
            key: "F2",
            icon: Icon::Rename,
            command: Command::Rename,
            enabled: selected && app.can_edit_names(),
        },
        FileItem {
            id: "share",
            name: tr(Text::Share),
            key: "",
            icon: Icon::Share,
            command: Command::Share,
            enabled: app.can_share(),
        },
        FileItem {
            id: "recycle",
            name: tr(Text::Delete),
            key: "Delete",
            icon: Icon::Delete,
            command: Command::Recycle,
            enabled: selected,
        },
    ]
}

impl FileItem {
    pub fn available(&self, app: &RSExplorer, cx: &App) -> bool {
        app.supports_file_command(&self.command)
            && app
                .page
                .as_ref()
                .map_or(self.enabled, |page| page.can_dispatch(&self.command, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words as File Explorer lays them out at 100%.
    fn word(text: Text) -> f32 {
        match text {
            Text::New => 25.,
            Text::Sort => 23.,
            Text::View => 26.,
            Text::SearchOptions => 81.,
            Text::CloseSearch => 68.,
            Text::SetAsBackground => 101.,
            Text::RotateLeft => 57.,
            Text::RotateRight => 65.,
            Text::ExtractAll => 53.,
            Text::EmptyRecycleBin => 98.,
            Text::RestoreAll => 90.,
            _ => unreachable!(),
        }
    }

    /// The left edge of See more in a window of this width, frame included.
    fn more_at(slots: &[Slot], page: &[PageCommand], window: f32) -> f32 {
        let room = Room::new(window - 16., named(37.) + END, 1.);
        let shown = fit(slots, page, room, &word, 1.);
        8. + crate::command_bar::START * 2.
            + slots[..shown]
                .iter()
                .map(|slot| slot.width(page, &word, 1.))
                .sum::<f32>()
    }

    #[test]
    fn commands_leave_the_bar_at_the_widths_they_leave_file_explorer() {
        let folder = slots(6, &[], &[], &[]);
        for (window, more) in [
            (1400., 584.),
            (743., 584.),
            (742., 579.),
            (738., 579.),
            (737., 488.),
            (647., 488.),
            (646., 400.),
            (559., 400.),
            (558., 395.),
            (554., 395.),
            (553., 347.),
            (505., 299.),
            (457., 251.),
            (409., 203.),
            (361., 155.),
            (313., 107.),
            (261., 102.),
            (260., 12.),
        ] {
            assert_eq!(
                more_at(&folder, &[], window),
                more,
                "in a window of {window}"
            );
        }
    }

    #[test]
    fn what_is_in_view_brings_its_commands_after_view() {
        let search = [Slot::SearchOptions, Slot::CloseSearch];
        let search = slots(6, &[], &search, &[]);
        for (window, more) in [(1050., 863.), (1000., 734.), (900., 734.), (880., 584.)] {
            assert_eq!(
                more_at(&search, &[], window),
                more,
                "in a window of {window}"
            );
        }
        let picture = slots(6, &[], &[], &PICTURES);
        for (window, more) in [(1400., 980.), (1100., 854.), (1000., 741.), (860., 584.)] {
            assert_eq!(
                more_at(&picture, &[], window),
                more,
                "in a window of {window}"
            );
        }
        assert_eq!(more_at(&slots(6, &[], &[], &EXTRACT), &[], 1400.), 698.);
        let bin = [Text::EmptyRecycleBin, Text::RestoreAll].map(|text| PageCommand {
            text,
            menu: false,
            margin: FAR,
        });
        assert_eq!(more_at(&slots(6, &bin, &[], &[]), &bin, 1400.), 889.);
    }
}
