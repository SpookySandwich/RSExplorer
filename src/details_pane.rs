//! Explorer's Details pane: the pane down the window's right edge with the selected item's
//! picture, its name, and the properties Explorer lists under them.

use crate::locale::{Text, tr, trf};
use crate::{
    app::{
        Command, RSExplorer,
        work::{Job, on_worker},
    },
    shell::properties,
};
use std::path::Path;

use gpui::{
    App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, RenderImage,
    Role, StatefulInteractiveElement, Styled, Window, div, img, px, rgb,
};

use crate::{
    details,
    fluent::Theme,
    listing::Entry,
    preview::Preview,
    shell_icons::{IconKey, IconState, ShellIcons},
    text_mode::half_up,
};

/// The band Explorer keeps for the item's picture at the pane's top, the inset above it, and
/// the room outside the rows and the name.
const PICTURE_BAND: f32 = 220.;
const PICTURE_TOP: f32 = 0.;
const INSET_LEFT: f32 = 21.;
const INSET_RIGHT: f32 = 21.;
/// The box an icon is fitted into, so a folder's own preview stays a folder's size instead of
/// filling the band as a file's picture does.
const ICON_BOX: f32 = 96.;
/// Explorer places each property label opposite its value.
const ROW_PITCH: f32 = 22.;
const ROW_TEXT: f32 = 12.;
const NAME_TEXT: f32 = 16.;
/// The row a name stands in, and the height of its line. XAML rounds a line up to whole pixels,
/// and what follows a folder's name hangs from there.
const NAME_ROW: f32 = 24.;
const NAME_LINE: f32 = 23.4;

fn after_name(gap: f32, scale: f32) -> f32 {
    gap + crate::text_mode::whole_pixels(NAME_LINE, scale) - NAME_ROW
}

/// Read these inputs once so cache validation and reconstruction agree
/// even when a page has different capabilities from a regular folder.
#[derive(Clone, Copy)]
struct Selection<'a> {
    folder: &'a Path,
    /// What the tab calls the folder.
    name: &'a str,
    /// Whether the trail begins at the folder, as it does at a pinned Downloads.
    place: bool,
    /// The words searched for, while results are shown.
    query: Option<&'a str>,
    /// Nothing while it is not known.
    total: Option<usize>,
    selected: usize,
    entry: Option<&'a Entry>,
    extensions: bool,
    share: bool,
    properties: bool,
}

/// The comparison fast path borrows entry data so scrolling a folder
/// with nothing selected doesn't have to reconstruct its heading or icon.
#[derive(Default)]
struct Subject {
    entry: Option<Entry>,
    picture: Option<Entry>,
    query: Option<String>,
    name: String,
    place: bool,
    heading: gpui::SharedString,
    items: Option<usize>,
    selected: usize,
    extensions: bool,
    share: bool,
    properties: bool,
    /// A file has its icon beside its name. What Windows opens as a folder has not, and that is
    /// also a compressed file.
    small_icon: bool,
}

impl Subject {
    fn matches(&self, selection: Selection<'_>) -> bool {
        let Selection {
            folder,
            name,
            place,
            query,
            total,
            selected,
            entry,
            extensions,
            share,
            properties,
        } = selection;
        if self.selected != selected
            || self.query.as_deref() != query
            || self.share != share
            || self.properties != properties
            || self.extensions != extensions
        {
            return false;
        }
        match (&self.entry, entry) {
            (Some(old), Some(entry)) => {
                std::sync::Arc::ptr_eq(old, entry)
                    || (old.path == entry.path
                        && old.size == entry.size
                        && old.modified == entry.modified
                        && old.kind == entry.kind
                        && old.is_dir == entry.is_dir
                        && old.name() == entry.name())
            }
            (None, None) if selected > 1 => true,
            (None, None) => {
                self.items == total
                    && self.name == name
                    && self.place == place
                    && (query.is_some() || self.picture.as_ref().is_some_and(|p| p.path == folder))
            }
            _ => false,
        }
    }

    fn new(selection: Selection<'_>) -> Self {
        let Selection {
            folder,
            name,
            place,
            query,
            total,
            selected,
            entry,
            extensions,
            share,
            properties,
        } = selection;
        let counted = |name: &str| match total {
            Some(total) => format!("{name} ({})", crate::view::item_count(total)),
            None => name.to_owned(),
        };
        let (picture, heading, items) = match entry {
            Some(item) => (
                Some(item.clone()),
                item.display_name(extensions).into_owned(),
                None,
            ),
            None if selected > 1 => (
                None,
                trf(
                    Text::PaneItemsSelected,
                    &[&crate::view::format_count(selected)],
                ),
                None,
            ),
            None if let Some(query) = query => (None, counted(query), total),
            None => (Some(folder_entry(folder)), counted(name), total),
        };
        Self {
            entry: entry.cloned(),
            picture,
            query: query.map(str::to_owned),
            name: name.to_owned(),
            place,
            heading: heading.into(),
            items,
            selected,
            extensions,
            share,
            properties,
            small_icon: entry.is_some_and(|item| {
                !item.is_dir && !crate::listing::sources::shown_as_folder(&item.path)
            }),
        }
    }
}

pub(crate) struct DetailsPane {
    subject: Subject,
    fields: Vec<properties::Detail>,
    loading: Job,
    /// The pane's width, which a wide picture fills.
    width: f32,
    pub(crate) scroll: gpui::ScrollHandle,
    /// The preview pane's loader, which decodes a photo's own pixels: the Shell hands back a
    /// file type's icon rather than the contents for anything it has no thumbnail of.
    preview: gpui::Entity<Preview>,
    /// The window the pane stands in. The pane's buttons run the selected item's own commands,
    /// so a press means what the same command in the list's context menu means.
    app: gpui::WeakEntity<crate::app::RSExplorer>,
}

impl DetailsPane {
    pub(crate) fn new(
        preview: gpui::Entity<Preview>,
        app: gpui::WeakEntity<crate::app::RSExplorer>,
        cx: &mut Context<Self>,
    ) -> Self {
        // The loader fills a picture in after the pane has drawn once, so the pane follows it.
        cx.observe(&preview, |_, _, cx| cx.notify()).detach();
        Self {
            subject: Subject::default(),
            fields: Vec::new(),
            loading: Job::default(),
            width: 0.,
            scroll: gpui::ScrollHandle::new(),
            preview,
            app,
        }
    }
}

/// Keep the buttons tied to the same selection and capabilities as the
/// command bar, including read-only namespaces.
pub(crate) fn sync(
    app: &RSExplorer,
    entry: Option<&Entry>,
    visible: bool,
    width: f32,
    cx: &mut App,
) {
    if !visible {
        if app.details.read(cx).subject.picture.is_some()
            || app.details.read(cx).subject.selected > 0
        {
            app.details.update(cx, |pane, _| pane.suspend());
        }
        return;
    }
    if app.details.read(cx).width != width {
        app.details.update(cx, |pane, cx| {
            pane.width = width;
            cx.notify();
        });
    }
    let counting = app.page.as_ref().is_some_and(|page| page.counting(cx));
    let (total, selected) = app
        .page
        .as_ref()
        .map(|page| page.counts(cx))
        .unwrap_or((app.entries.len(), app.selected.len()));
    let share = entry.is_some_and(|item| !item.is_dir)
        && app.page.as_ref().map_or_else(
            || app.selection_files(),
            |page| page.can_dispatch(&Command::Share, cx),
        );
    let properties = entry.is_some()
        && app
            .page
            .as_ref()
            .is_none_or(|page| page.can_dispatch(&Command::Properties, cx));
    let name = app.page.as_ref().map_or_else(
        || {
            let volumes = crate::volumes::Volumes::shared(cx);
            app.place_name(&app.cwd, volumes.read(cx))
        },
        |page| page.title(),
    );
    let selection = Selection {
        folder: &app.cwd,
        name: &name,
        place: app.root().is_some_and(|root| root.is(&app.cwd))
            || crate::listing::sources::libraries_root() == Some(app.cwd.as_path()),
        query: app.search_query(),
        total: (!counting).then_some(total),
        selected,
        entry,
        extensions: app.show_file_extensions,
        share,
        properties,
    };
    if app.details.read(cx).subject.matches(selection) {
        return;
    }
    let subject = Subject::new(selection);
    app.details.update(cx, |pane, cx| {
        pane.suspend();
        pane.subject = subject;
        if let Some(entry) = pane.subject.entry.as_ref().filter(|item| {
            item.path.is_absolute()
                && (!item.is_dir
                    || crate::shell::content::fixed_drive(&item.path)
                        && item.path.parent().is_none())
        }) {
            let path = entry.path.clone();
            let cancel = pane.loading.start();
            let delay = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(100));
            cx.spawn(async move |this, cx| {
                delay.await;
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                let flag = cancel.clone();
                let result = on_worker("rsexplorer-details", move || {
                    properties::details(&path, &flag)
                })
                .await;
                let _ = this.update(cx, |pane, cx| {
                    if pane.loading.finish(&cancel)
                        && let Ok(Some(fields)) = result
                    {
                        pane.fields = fields;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    });
}

impl DetailsPane {
    pub(crate) fn suspend(&mut self) {
        self.loading.cancel();
        self.fields.clear();
        self.subject = Subject::default();
        self.scroll = gpui::ScrollHandle::new();
    }
}

fn folder_entry(folder: &Path) -> Entry {
    crate::listing::Record::file(folder.to_owned(), true, None, None, false)
}

impl Render for DetailsPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let scale = window.scale_factor();
        let subject = &self.subject;
        // A photo, a video or a song with a cover fills the band. The preview pane's loader has
        // the picture; the Shell answers a file that has none with its type's icon instead.
        let file = subject
            .picture
            .as_ref()
            .filter(|entry| !entry.is_dir && entry.path.is_absolute())
            .map(|entry| entry.path.as_path());
        let decoded = file.and_then(|path| self.preview.read(cx).loaded(path).cloned());
        // The band stays empty until it is known which of the two it will be.
        let waiting =
            decoded.is_none() && file.is_some_and(|path| self.preview.read(cx).expects(path));
        let results = subject.query.is_some() && subject.entry.is_none();
        let key = if subject.selected > 1 || results {
            Some(IconKey::resource(
                r"%SystemRoot%\System32\imageres.dll,-148",
                crate::shell_icons::IconSize::new(ICON_BOX, scale),
            ))
        } else if decoded.is_some() || waiting {
            None
        } else {
            subject.picture.as_ref().map(|entry| {
                // A place has a picture of its own, and other folders one of what is in them.
                let place = subject.place && subject.entry.is_none();
                if !entry.path.is_absolute() || place {
                    IconKey::destination(
                        &entry.path,
                        crate::shell_icons::IconSize::new(ICON_BOX, scale),
                    )
                } else if entry.path.to_string_lossy().starts_with(r"\\") {
                    IconKey::folder(crate::shell_icons::IconSize::new(ICON_BOX, scale))
                } else {
                    IconKey::new(entry, ICON_BOX, scale)
                }
            })
        };
        let icon = key.and_then(|key| {
            ShellIcons::visible(&[key], window.window_handle(), cx)
                .pop()
                .and_then(ready)
        });
        let band = div()
            .flex_none()
            .w_full()
            .h(px(PICTURE_BAND))
            .mt(px(PICTURE_TOP))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .bg(rgb(if theme.dark() {
                0x222222
            } else {
                theme.toolbar
            }));
        let band = match (decoded, icon) {
            (Some(picture), _) => {
                let image = picture.image;
                let size = image.size(0);
                let shape = (size.width.0 as f32, size.height.0 as f32);
                let filled = fill(shape, (self.width, PICTURE_BAND), scale);
                band.relative().child(
                    img(image)
                        .absolute()
                        .left(px(filled.origin.x))
                        .top(px(filled.origin.y))
                        .w(px(filled.size.width))
                        .h(px(filled.size.height)),
                )
            }
            (None, Some(image)) => {
                let (width, height) = drawn_size(&image, (ICON_BOX, ICON_BOX), scale);
                band.child(
                    img(image)
                        .relative()
                        .left(half_up())
                        .w(px(width))
                        .h(px(height)),
                )
            }
            (None, None) => band,
        };

        let body = div()
            .font(crate::text_mode::control_font())
            .flex()
            .flex_col()
            .items_start()
            .flex_none()
            .w_full()
            .pl(px(INSET_LEFT))
            .pr(px(INSET_RIGHT))
            .child(name_row(subject, window, cx, theme));
        // Explorer offers Share under a file's name, above the properties.
        let body = if subject.share {
            body.child(share_button(subject.small_icon, theme, &self.app, cx))
        } else {
            body
        };
        let body = match &subject.entry {
            Some(entry) => body
                .child(heading(theme, subject.share, scale))
                .children(property_rows(entry, theme))
                .children(
                    self.fields
                        .iter()
                        .map(|field| row(field.label.clone(), field.value.clone(), theme)),
                ),
            // Explorer explains what the pane needs before it can list anything, for a folder
            // and for a selection of several items alike.
            None => body.child(
                div()
                    .mt(px(after_name(15., scale)))
                    .w_full()
                    .child(crate::info::card(theme, tr(Text::SelectSingleFile), scale)),
            ),
        };
        // Explorer puts its Properties button under the rows, for a folder and a file alike.
        let body = if subject.properties {
            body.child(properties_button(theme, &self.app, cx))
        } else {
            body
        };
        let contents = div()
            .id("details-pane")
            .role(Role::Pane)
            .aria_label(tr(Text::DetailsPane))
            .w_full()
            .h_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .items_start()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .bg(rgb(theme.panel))
            .text_color(rgb(theme.text))
            .child(band)
            .child(body.pb(px(18.)));
        crate::text_mode::grayscale_text(
            div()
                .size_full()
                .min_w_0()
                .min_h_0()
                .relative()
                .overflow_hidden()
                .child(contents)
                .child(crate::scrollbar::indicator(&self.scroll, None)),
        )
    }
}

/// The name at the top of the properties: a file's own icon beside its name, or the folder's
/// name with its item count when the pane describes the folder.
fn name_row(
    subject: &Subject,
    window: &Window,
    cx: &mut Context<DetailsPane>,
    theme: Theme,
) -> impl IntoElement {
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(12.5))
        .mt(px(25.))
        .w_full()
        .h(px(NAME_ROW))
        .min_w_0()
        .text_size(px(NAME_TEXT))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme.text));
    if let Some(entry) = subject.entry.as_ref().filter(|_| subject.small_icon) {
        const EDGE: f32 = 28.;
        let key = if entry.path.to_string_lossy().starts_with(r"\\") {
            IconKey::for_extension(
                entry.path.extension().unwrap_or_default(),
                crate::shell_icons::IconSize::new(EDGE, window.scale_factor()),
            )
        } else {
            IconKey::new(entry, EDGE, window.scale_factor())
        };
        let icon = ShellIcons::visible(&[key], window.window_handle(), cx)
            .pop()
            .and_then(ready);
        row = row.child(
            div()
                .relative()
                .top(px(1.))
                .flex_none()
                .size(px(EDGE))
                .children(icon.map(|image| img(image).size_full())),
        );
    }
    row.child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_ellipsis_middle()
            .child(subject.heading.clone()),
    )
}

/// Explorer's Share button under a file's name: a press opens the Windows share sheet for the
/// file the pane is describing.
fn share_button(
    small_icon: bool,
    theme: Theme,
    app: &gpui::WeakEntity<crate::app::RSExplorer>,
    cx: &Context<DetailsPane>,
) -> impl IntoElement {
    let app = app.clone();
    div()
        .flex_none()
        // The icon beside a name is higher than the name.
        .mt(px(if small_icon { 19. } else { 15. }))
        .child(crate::button::secondary(
            "details-share",
            tr(Text::Share),
            crate::icons::command_icon(crate::icons::Icon::Share, 16., true, theme),
            theme,
            cx,
            move |_, window, cx| {
                if let Some(app) = app.upgrade() {
                    app.update(cx, |app, cx| {
                        app.dispatch(crate::app::Command::Share, window, cx)
                    });
                }
            },
        ))
}

/// Explorer's "Details" caption over the property rows.
fn heading(theme: Theme, has_actions: bool, scale: f32) -> impl IntoElement {
    div()
        .flex_none()
        // A folder has no Share row. Its heading follows the name using the
        // same smaller gap as the information card for a multiple selection.
        .mt(px(0.05
            + if has_actions {
                30.5
            } else {
                after_name(13.5, scale)
            }))
        .mb(px(11.))
        .h(px(16.))
        .text_size(px(ROW_TEXT))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme.text))
        .child(tr(Text::Details))
}

/// The properties Explorer lists, in its order: the type, a file's size, where the item sits,
/// and when it was last written.
fn property_rows(entry: &Entry, theme: Theme) -> Vec<AnyRow> {
    let mut rows = vec![row(tr(Text::Type), entry.kind.to_string(), theme)];
    if let Some(size) = entry.size {
        rows.push(row(tr(Text::Size), details::format_size(size), theme));
    }
    if let Some(parent) = entry.path.parent() {
        rows.push(row(
            tr(Text::FileLocation),
            parent.to_string_lossy().into_owned(),
            theme,
        ));
    }
    if let Some(modified) = entry.modified.and_then(details::format_date) {
        rows.push(row(tr(Text::DateModified), modified, theme));
    }
    rows
}

type AnyRow = gpui::AnyElement;

/// One property: its label in Explorer's grey at the left, its value at the right edge.
fn row(label: impl Into<gpui::SharedString>, value: String, theme: Theme) -> AnyRow {
    let label = label.into();
    let value: gpui::SharedString = value.into();
    div()
        .id(label.clone())
        .tooltip({
            let value = value.clone();
            move |_, cx| crate::tooltip::tooltip(&value, "", cx)
        })
        .flex()
        .flex_none()
        .items_center()
        .h(px(ROW_PITCH))
        .w_full()
        .min_w_0()
        .text_size(px(ROW_TEXT))
        .text_color(rgb(theme.card_caption()))
        // A third of the row has the label, and the rest the value after four points.
        .child(
            div()
                .flex_none()
                .w(gpui::relative(1. / 3.))
                .truncate()
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .ml(px(4.))
                .text_right()
                .truncate()
                .child(value),
        )
        .into_any_element()
}

fn properties_button(
    theme: Theme,
    app: &gpui::WeakEntity<crate::app::RSExplorer>,
    cx: &Context<DetailsPane>,
) -> impl IntoElement {
    let app = app.clone();
    div()
        .flex_none()
        .mt(px(15.5))
        .child(crate::button::secondary(
            "details-properties",
            tr(Text::Properties),
            crate::icons::command_icon(crate::icons::Icon::MenuProperties, 16., true, theme),
            theme,
            cx,
            move |_, window, cx| {
                if let Some(app) = app.upgrade() {
                    app.update(cx, |app, cx| {
                        app.dispatch(crate::app::Command::Properties, window, cx)
                    });
                }
            },
        ))
}

/// The Shell's bitmap, once it has arrived: a place with none, or one still being read, draws
/// nothing rather than an outline that would change under the eye.
fn ready(state: IconState) -> Option<std::sync::Arc<RenderImage>> {
    match state {
        IconState::Ready(image) => Some(image),
        IconState::Absent | IconState::Pending | IconState::Type(_) => None,
    }
}

/// Where a picture of this shape goes in a band: as large as fits, in whole pixels, with half a
/// pixel over going to the left and the top.
fn fill(shape: (f32, f32), room: (f32, f32), scale: f32) -> gpui::Bounds<f32> {
    let fit = (room.0 / shape.0.max(1.)).min(room.1 / shape.1.max(1.)) * scale;
    // Explorer rounds a size up at 100%, and to the nearest pixel at 200%.
    let side = |side: f32| {
        let exact = side.max(1.) * fit;
        // Not one pixel more for a rounding error in the sum.
        let whole = if scale > 1. {
            exact.round()
        } else {
            (exact - 0.01).ceil()
        };
        whole.max(1.)
    };
    let start = |room: f32, side: f32| ((room * scale - side) / 2. + 0.5).floor().max(0.);
    let (width, height) = (side(shape.0), side(shape.1));
    gpui::Bounds {
        origin: gpui::point(start(room.0, width) / scale, start(room.1, height) / scale),
        size: gpui::size(width / scale, height / scale),
    }
}

/// The size an icon is drawn at to fill its box.
fn drawn_size(image: &RenderImage, (box_width, box_height): (f32, f32), scale: f32) -> (f32, f32) {
    let size = image.size(0);
    let natural_width = (size.width.0 as f32 / scale).max(1.);
    let natural_height = (size.height.0 as f32 / scale).max(1.);
    let fit = (box_width / natural_width).min(box_height / natural_height);
    (natural_width * fit, natural_height * fit)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read from File Explorer's details pane at 100%, which was 407 wide.
    #[test]
    fn a_picture_fills_the_band_as_in_explorer() {
        for (shape, place) in [
            ((1000., 500.), (0., 8., 407., 204.)),
            ((1000., 400.), (0., 29., 407., 163.)),
            ((1000., 200.), (0., 69., 407., 82.)),
            ((1000., 50.), (0., 100., 407., 21.)),
            ((1280., 320.), (0., 59., 407., 102.)),
            ((720., 1280.), (142., 0., 124., 220.)),
            ((1600., 900.), (8., 0., 392., 220.)),
            ((320., 200.), (28., 0., 352., 220.)),
            ((60., 40.), (39., 0., 330., 220.)),
        ] {
            let found = fill(shape, (407., PICTURE_BAND), 1.);
            let found = (
                found.origin.x,
                found.origin.y,
                found.size.width,
                found.size.height,
            );
            assert_eq!(found, place, "{shape:?}");
        }
        // At 200%, in pixels.
        for (shape, place) in [
            ((720., 1280.), (283., 0., 248., 440.)),
            ((1600., 900.), (16., 0., 782., 440.)),
            ((1000., 200.), (0., 139., 814., 163.)),
            ((1000., 400.), (0., 57., 814., 326.)),
            ((1000., 50.), (0., 200., 814., 41.)),
            ((60., 40.), (77., 0., 660., 440.)),
        ] {
            let found = fill(shape, (407., PICTURE_BAND), 2.);
            let found = (
                found.origin.x * 2.,
                found.origin.y * 2.,
                found.size.width * 2.,
                found.size.height * 2.,
            );
            assert_eq!(found, place, "{shape:?}");
        }
    }
}
