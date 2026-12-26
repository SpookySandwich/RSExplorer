use crate::locale::{Text, tr};
pub(crate) mod captions;
pub(crate) mod flow;

use gpui::{
    Context, IntoElement, ParentElement, SharedString, Styled, TextRun, Window, black, div, font,
    px,
};

use crate::{app::RSExplorer, details, icons::Icon};

/// Explorer's View menu layouts, in menu order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FolderView {
    ExtraLarge,
    Large,
    Medium,
    Small,
    List,
    #[default]
    Details,
    Tiles,
    Content,
    /// A Ctrl+wheel size between menu presets, in Shell view units.
    Zoomed(u16),
}

impl FolderView {
    pub(crate) const ALL: [Self; 8] = [
        Self::ExtraLarge,
        Self::Large,
        Self::Medium,
        Self::Small,
        Self::List,
        Self::Details,
        Self::Tiles,
        Self::Content,
    ];
    pub(crate) fn id(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::ExtraLarge => "extra_large",
            Self::Large => "large",
            Self::Medium => "medium",
            Self::Small => "small",
            Self::List => "list",
            Self::Details => "details",
            Self::Tiles => "tiles",
            Self::Content => "content",
            Self::Zoomed(value) => return format!("icons-{value}").into(),
        }
        .into()
    }
    pub(crate) fn parse(id: &str) -> Option<Self> {
        if let Some(value) = id.strip_prefix("icons-") {
            let value = value.parse::<u16>().ok()?;
            return (16..=256).contains(&value).then(|| Self::icons(value));
        }
        Self::ALL.into_iter().find(|mode| mode.id() == id)
    }

    pub(crate) fn icons(value: u16) -> Self {
        match value {
            16 => Self::Small,
            48 => Self::Medium,
            96 => Self::Large,
            256 => Self::ExtraLarge,
            _ => Self::Zoomed(value),
        }
    }

    pub(crate) fn preset(self) -> Self {
        match self {
            Self::Zoomed(..=32) => Self::Small,
            Self::Zoomed(..=72) => Self::Medium,
            Self::Zoomed(..=128) => Self::Large,
            Self::Zoomed(_) => Self::ExtraLarge,
            preset => preset,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::ExtraLarge => tr(Text::ExtraLargeIcons),
            Self::Large => tr(Text::LargeIcons),
            Self::Medium => tr(Text::MediumIcons),
            Self::Small => tr(Text::SmallIcons),
            Self::List => tr(Text::List),
            Self::Details => tr(Text::Details),
            Self::Tiles => tr(Text::Tiles),
            Self::Content => tr(Text::Content),
            Self::Zoomed(_) => self.preset().label(),
        }
    }

    /// These are the wheel stops returned by the Windows folder view, in order.
    /// A wheel message advances one stop independent of the system lines-per-notch
    /// setting. The status buttons and number-row shortcuts still use exact presets.
    pub(crate) fn zoom(self, larger: bool, scale: f32) -> Self {
        if let Some(next) = self.zoom_at_double(larger, scale) {
            return next;
        }
        let size = match self {
            Self::Content => return if larger { Self::Tiles } else { self },
            Self::Tiles => return if larger { Self::Details } else { Self::Content },
            Self::Details => return if larger { Self::List } else { Self::Tiles },
            Self::List => return if larger { Self::Small } else { Self::Details },
            Self::Small => return if larger { Self::icons(18) } else { Self::List },
            Self::Medium => return Self::icons(if larger { 50 } else { 44 }),
            Self::Large => return Self::icons(if larger { 102 } else { 89 }),
            Self::ExtraLarge => return if larger { self } else { Self::icons(239) },
            Self::Zoomed(value) => value,
        };
        const STOPS: &[u16] = &[
            16, 17, 18, 19, 20, 22, 23, 25, 27, 29, 31, 33, 35, 38, 41, 44, 47, 50, 54, 58, 62, 67,
            72, 77, 83, 89, 95, 102, 110, 118, 126, 136, 145, 156, 168, 180, 193, 207, 223, 239,
            256,
        ];
        let next = if larger {
            let advance = if size < 22 { 2 } else { 1 };
            STOPS.partition_point(|&step| step < size.saturating_add(advance))
        } else {
            STOPS.partition_point(|&step| step < size).saturating_sub(1)
        };
        Self::icons(STOPS[next.min(STOPS.len() - 1)])
    }

    /// At 200% Explorer has stops of its own above Large, and more of them on the way back up than
    /// on the way down. From below, the wheel goes no further than 97 points.
    fn zoom_at_double(self, larger: bool, scale: f32) -> Option<Self> {
        /// The icons' size in points, as recorded from Explorer, and what the wheel makes of it.
        const STOPS: [(u16, u16, u16); 24] = [
            (96, 89, 97),
            (97, 89, 97),
            (98, 97, 100),
            (99, 97, 100),
            (100, 98, 101),
            (101, 99, 102),
            (102, 100, 104),
            (103, 101, 105),
            (104, 102, 106),
            (105, 103, 107),
            (106, 104, 108),
            (107, 105, 109),
            (108, 106, 110),
            (109, 106, 110),
            (110, 107, 112),
            (112, 109, 114),
            (114, 112, 117),
            (117, 114, 120),
            (120, 117, 123),
            (121, 117, 123),
            (123, 120, 126),
            (125, 121, 128),
            (126, 121, 128),
            (128, 125, 128),
        ];
        if scale != 2. || !self.spreads() {
            return None;
        }
        let size = self.icon_size(scale)? as u16;
        let stop = STOPS.iter().rfind(|stop| stop.0 <= size)?;
        Some(match if larger { stop.2 } else { stop.1 } {
            small @ ..=96 => Self::icons(small),
            // The other way round from `icon_size`.
            points => Self::icons(96 + 5 * (points - 96)),
        })
    }

    /// The glyph Explorer shows beside the layout name in the command bar and status bar.
    pub(crate) fn symbol(self) -> Icon {
        match self {
            // Explorer shows the active layout's own picture in its size switch.
            Self::ExtraLarge => Icon::ViewExtraLarge,
            Self::Large => Icon::ViewLarge,
            Self::Medium => Icon::ViewMedium,
            Self::Small => Icon::ViewSmall,
            Self::List => Icon::ViewList,
            Self::Details => Icon::ViewDetails,
            Self::Tiles => Icon::ViewGrid,
            Self::Content => Icon::ViewContent,
            Self::Zoomed(_) => self.preset().symbol(),
        }
    }

    /// Icon edge in points for the layouts that draw a cell grid, at `scale` device pixels per
    /// point. Explorer draws Extra large icons at 256 device pixels whatever the scaling (the
    /// largest artwork the Shell has), so its edge in points shrinks as the scaling grows.
    pub(crate) fn icon_size(self, scale: f32) -> Option<f32> {
        let cap = 256. / scale;
        let value = match self {
            Self::ExtraLarge => return Some(cap),
            Self::Large => 96.,
            Self::Medium | Self::Tiles => 48.,
            Self::Small => 16.,
            Self::Zoomed(value) if value > 96 => {
                // The region above Large fills the space up to the physical cap.
                let fraction = (value - 96) as f32 / 160.;
                (96. + fraction * (cap - 96.).max(0.)).round()
            }
            Self::Zoomed(value) => value as f32,
            Self::List | Self::Details => return None,
            Self::Content => 32.,
        };
        Some(value.min(cap))
    }

    pub(crate) fn small(self) -> bool {
        matches!(self, Self::Small | Self::Zoomed(..=32))
    }

    pub(crate) fn is_grid(self) -> bool {
        self.small() || self.spreads()
    }

    pub(crate) fn spreads(self) -> bool {
        matches!(
            self,
            Self::ExtraLarge | Self::Large | Self::Medium | Self::Zoomed(33..)
        )
    }

    /// Limit speculative picture reads to the first page. The measured
    /// grid handles the next rows, scrolling and any resize during the read.
    pub(crate) fn first_page(self, (width, height): (f32, f32), count: usize, scale: f32) -> usize {
        if !self.spreads() || width <= 0. || height <= 0. {
            return count;
        }
        let (columns, _) = grid(width.into(), height.into(), count, self, scale);
        let rows = ((height - GRID_TOP) / self.row_height_at(scale))
            .ceil()
            .max(1.) as usize;
        columns.saturating_mul(rows).min(count)
    }

    pub(crate) fn item_width(self, scale: f32) -> f32 {
        if self.spreads() {
            let edge = self.icon_size(scale).unwrap();
            // The folder view adds six points at 16 and fifteen at 256,
            // with the inset rounded before scaling to device pixels.
            (edge + 6. + ((edge - 16.) * 9. / 240.).round()).max(74.)
        } else if self.small() {
            308.
        } else if self == Self::Tiles {
            MIN_TILE_WIDTH
        } else {
            0.
        }
    }

    /// A one-line lower bound for a grid. Visible rows are measured by Flow.
    pub(crate) fn row_height_at(self, scale: f32) -> f32 {
        let line = captions::line_height(scale);
        match self {
            Self::List => 33.,
            Self::Details => 28.,
            Self::Tiles => 11. + 3. * line,
            Self::Content => 33. + line,
            mode if mode.small() => self.icon_size(scale).unwrap().max(line + 1.) + 15.,
            _ => self.icon_size(scale).unwrap() + 6. + line,
        }
    }

    /// The divider in Content is painted on the far edge of the row.
    /// Leave it in view when the final row lands against the status bar.
    pub(crate) fn trailing_rule(self) -> f32 {
        if self == Self::Content { 1. } else { 0. }
    }

    pub(crate) fn row_gap(self) -> f32 {
        match self {
            Self::Tiles => 4.,
            Self::Details | Self::Content => 0.,
            _ => 1.,
        }
    }

    pub(crate) fn pitch_y(self, scale: f32, compact: bool) -> f32 {
        let line = captions::line_height(scale);
        match self {
            _ if !compact || !self.compacts() => self.row_height_at(scale),
            Self::Details | Self::List => line.max(16.) + 5.,
            mode if mode.small() => self.icon_size(scale).unwrap().max(line + 1.) + 5.,
            _ => self.row_height_at(scale),
        }
    }

    /// Explorer's compact view leaves the rows of two and three lines as they are.
    pub(crate) fn compacts(self) -> bool {
        !matches!(self, Self::Tiles | Self::Content)
    }

    #[cfg(test)]
    pub(crate) fn row_height(self) -> f32 {
        self.row_height_at(1.)
    }

    pub(crate) fn label_width(self, scale: f32) -> f32 {
        if self.spreads() {
            // DirectUI reserves thirteen points across the two sides of a
            // caption, independent of where a zoom step falls between presets.
            self.item_width(scale) - 13.
        } else {
            0.
        }
    }

    pub(crate) fn column_pitch(self) -> f32 {
        if self.small() { 309. } else { 0. }
    }
}

/// Room Explorer leaves between the pane's edge and the first column of a grid, and above its
/// first row, in points.
pub(crate) const GRID_LEFT: f32 = 14.;
pub(crate) const GRID_TOP: f32 = 6.;
/// The band Explorer keeps for its vertical scrollbar once the items run past the pane.
const SCROLLBAR_BAND: f64 = 17.;

/// In List, the item starts at GRID_LEFT. Its border and these insets put the icon
/// 46 points from the pane edge and the first letter at 64.
const LIST_LEAD: f32 = 31.;
const LIST_GAP: f32 = 2.;
pub(crate) const LIST_NAME: f32 = 1. + LIST_LEAD + 16. + LIST_GAP;
const LIST_TRAILING: f32 = 6.;
pub(crate) const LIST_INSETS: f32 = LIST_NAME + LIST_TRAILING;
/// The room for a name in Small icons, which ends five points before the item does.
const SMALL_TRAILING: f32 = 5.;
pub(crate) fn small_label(mode: FolderView, scale: f32, checks: bool) -> f32 {
    let icon = mode.icon_size(scale).unwrap_or(16.);
    let insets = 2. + LIST_LEAD + icon + LIST_GAP + SMALL_TRAILING;
    mode.item_width(scale) - insets - crate::check_box::inset(checks)
}
pub(crate) fn list_insets(checks: bool) -> f32 {
    LIST_INSETS + crate::check_box::inset(checks)
}
const LIST_COLUMN_GAP: f32 = 10.;
const LIST_MAX_WIDTH: f32 = 800.;

/// Room Explorer leaves between two tile cells, in points.
pub(crate) const TILE_GAP: f32 = 4.;
/// A Tiles cell's own width: the box its selection edges.
const MIN_TILE_WIDTH: f32 = 250.;
const SYNC_TILE_WIDTH: f32 = 280.;
/// Space between the left inset and the file image when the folder
/// supplies storage-provider status, including the gap after the glyph.
pub(crate) const TILE_STATUS_SLOT: f32 = 34.;

pub(crate) fn tile_width(status: bool) -> f32 {
    if status {
        SYNC_TILE_WIDTH
    } else {
        MIN_TILE_WIDTH
    }
}
pub(crate) const TILE_MARGIN: f32 = 3.;
pub(crate) const TILE_CHECK_MARGIN: f32 = 24.;
pub(crate) const TILE_GAP_TO_CAPTION: f32 = 5.;
pub(crate) fn tile_lead(checks: bool) -> f32 {
    if checks {
        TILE_CHECK_MARGIN
    } else {
        TILE_MARGIN
    }
}
pub(crate) fn tile_label_width(checks: bool, status: bool) -> f32 {
    // Both borders, leading inset, icon, spacing and trailing inset.
    let slot = if status { TILE_STATUS_SLOT } else { 0. };
    tile_width(status) - 2. - tile_lead(checks) - slot - 48. - TILE_GAP_TO_CAPTION - 5.
}

/// How tall what a tile shows is: the lines of its name and the properties under it. A single
/// line with nothing under it keeps the room of a second.
pub(crate) fn tile_text(lines: usize, properties: usize, scale: f32) -> f32 {
    let line = captions::line_height(scale);
    let property = properties as f32 * (line + 1.);
    match (lines, properties) {
        (1, 0) => 2. * line + 3.,
        _ => lines as f32 * line + 1. + property,
    }
}

/// Where the name starts, so that the text is in the middle of a tile this tall.
pub(crate) fn tile_top(height: f32, lines: usize, properties: usize, scale: f32) -> f32 {
    ((height - tile_text(lines, properties, scale)) * 0.5 * scale).floor() / scale
}

/// Tiles columns: Explorer starts them at the grid's margin and advances by the cell's width and
/// the gap between cells.
pub(crate) fn tile_columns(pane_width: f32, status: bool) -> (usize, f32) {
    let available = pane_width - GRID_LEFT;
    let pitch = tile_width(status) + TILE_GAP;
    ((available / pitch).floor().max(1.) as usize, pitch)
}

/// Columns and their pitch in points for a layout of `count` items in a pane `pane_width`
/// wide whose list showed `viewport_height` points last frame. The icon layouts fit as many
/// columns as an item's box and a point of air allow and share the width left over between
/// them, after the scrollbar's band once the rows run past the pane; Small icons and Tiles
/// keep a fixed pitch. Single-column layouts answer one column.
pub(crate) fn grid(
    pane_width: f64,
    viewport_height: f64,
    count: usize,
    mode: FolderView,
    scale: f32,
) -> (usize, f32) {
    if mode.spreads() {
        let least = f64::from(mode.item_width(scale) + 1.);
        let fit = |available: f64| {
            let columns = (available / least).floor().max(1.);
            // Explorer divides in device pixels. Rounding in points instead loses half a
            // point per column in all three 200% reference grids.
            let density = f64::from(scale);
            let pitch = (available * density / columns).floor() / density;
            (columns as usize, pitch.max(1.) as f32)
        };
        let available = pane_width - f64::from(GRID_LEFT);
        let (columns, pitch) = fit(available);
        let height = count.div_ceil(columns) as f64 * f64::from(mode.row_height_at(scale));
        if viewport_height > 0. && height > viewport_height {
            fit(available - SCROLLBAR_BAND)
        } else {
            (columns, pitch)
        }
    } else if mode.is_grid() {
        let pitch = mode.column_pitch();
        let available = pane_width - f64::from(GRID_LEFT);
        (
            ((available / f64::from(pitch)).floor().max(1.)) as usize,
            pitch,
        )
    } else {
        (1, 0.)
    }
}

pub(crate) fn render(
    app: &mut RSExplorer,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) -> impl IntoElement {
    let mode = app.list_view();
    details::render(app, window, cx, mode)
}

/// Measure names with the same typeface and size used by the item pane.
pub(crate) fn text_width(text: &str, window: &Window) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: font("Segoe UI"),
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().layout_line(
        SharedString::from(text.to_owned()),
        px(12.),
        &[run],
        None,
    );
    f32::from(line.width)
}

/// One row of a single-column layout: the glyph and the name beside it, starting `lead` in from
/// the row's left edge with `gap` points between the two. Explorer indents its List rows well in
/// from the pane's edge and sets the name close behind the glyph, where a Small icons cell holds
/// both nearer the edge and further apart.
pub(crate) fn name_cell(
    name_icon: impl IntoElement,
    caption: impl IntoElement,
    list: bool,
    editing: bool,
    checks: bool,
) -> impl IntoElement {
    let (lead, gap, tail) = if list {
        (LIST_LEAD, LIST_GAP, LIST_TRAILING - 1.)
    } else {
        (LIST_LEAD, LIST_GAP, SMALL_TRAILING)
    };
    let gap = if editing {
        gap - crate::inline_editor::LABEL_INSET
    } else {
        gap
    };
    div()
        .flex()
        .flex_1()
        .h_full()
        .min_w_0()
        .items_center()
        .gap(px(gap))
        .pl(px(lead + crate::check_box::inset(checks)))
        .pr(px(tail))
        .overflow_hidden()
        .child(name_icon)
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .child(caption),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As recorded from Explorer at 200% and at 100%.
    #[test]
    fn compact_view_closes_up_the_rows_of_one_line() {
        for mode in [FolderView::Small, FolderView::List, FolderView::Details] {
            assert_eq!(mode.pitch_y(1., true), 21.);
        }
        for mode in [FolderView::Tiles, FolderView::Content, FolderView::Large] {
            assert_eq!(mode.pitch_y(1., true), mode.pitch_y(1., false));
        }
        for (mode, usual, compact) in [
            (FolderView::Small, 32., 22.),
            (FolderView::List, 33., 21.),
            (FolderView::Details, 28., 21.),
            (FolderView::Content, 49., 49.),
            (FolderView::Medium, 70., 70.),
        ] {
            assert_eq!(mode.pitch_y(2., false), usual);
            assert_eq!(mode.pitch_y(2., true), compact);
        }
    }

    #[test]
    fn a_tile_centers_what_it_shows() {
        // Explorer at 200%: the height of a tile, the lines of its name, its properties, and
        // how far down the name starts.
        for (height, lines, properties, top) in [
            (52., 1, 0, 8.5),
            (52., 2, 0, 9.5),
            (54., 2, 0, 10.5),
            (52., 1, 1, 9.),
            (54., 1, 1, 10.),
            (54., 2, 1, 2.),
            (55., 2, 1, 2.5),
            (55., 1, 2, 2.),
        ] {
            assert_eq!(tile_top(height, lines, properties, 2.), top);
        }
    }

    #[test]
    fn first_page_includes_the_partial_picture_row_after_resizing() {
        let files = FolderView::Large;
        assert_eq!(files.first_page((713., 539.), 180, 2.), 30);
        let size = (350., GRID_TOP + files.row_height_at(2.) * 2.);
        assert_eq!(files.first_page(size, 180, 2.), 6);
        assert_eq!(files.first_page((size.0, size.1 + 0.5), 180, 2.), 9);
        assert_eq!(files.first_page(size, 3, 2.), 3);
        assert_eq!(files.first_page(size, 0, 2.), 0);
        assert_eq!(FolderView::Details.first_page(size, 100, 2.), 100);
    }

    #[test]
    fn icon_pitches_match_the_200_percent_reference_pane() {
        // 1387-point client less the 387-point navigation pane.
        for (mode, columns, pitch, height) in [
            (FolderView::Medium, 13, 75.5, 70.),
            (FolderView::Large, 9, 109.5, 118.),
            (FolderView::ExtraLarge, 7, 140.5, 150.),
        ] {
            assert_eq!(grid(1000., 720., 10, mode, 2.), (columns, pitch));
            assert_eq!(mode.row_height_at(2.), height);
        }
        assert_eq!(grid(1000., 720., 10, FolderView::Medium, 1.), (13, 75.));
    }

    #[test]
    fn wheel_stops_resize_the_glyph_between_menu_layouts() {
        use FolderView::*;
        let mut view = Content;
        for next in [
            Tiles,
            Details,
            List,
            Small,
            Zoomed(18),
            Zoomed(20),
            Zoomed(22),
            Zoomed(23),
            Zoomed(25),
            Zoomed(27),
            Zoomed(29),
            Zoomed(31),
            Zoomed(33),
        ] {
            view = view.zoom(true, 1.);
            assert_eq!(view, next);
            assert_eq!(FolderView::parse(&view.id()), Some(view));
        }
        assert!(view.spreads());
        assert!(view.zoom(false, 1.).small());
        assert_eq!(Medium.zoom(false, 1.), Zoomed(44));
        assert_eq!(Large.zoom(false, 1.), Zoomed(89));
        assert_eq!(Content.zoom(false, 1.), Content);
        assert_eq!(ExtraLarge.zoom(true, 1.), ExtraLarge);
        assert_eq!(FolderView::parse("icons-257"), None);
        for scale in [1., 1.25, 1.50, 2., 2.5, 3.] {
            let mut mode = Small;
            for _ in 0..50 {
                let next = mode.zoom(true, scale);
                assert!(next.icon_size(scale) >= mode.icon_size(scale));
                assert!(next.icon_size(scale).unwrap() * scale <= 256.01);
                mode = next;
            }
            if scale == 2. {
                assert_eq!(mode.icon_size(scale), Some(97.));
            } else {
                assert_eq!(mode, ExtraLarge);
            }
        }
        // As recorded from Explorer at 200%.
        let sizes = |mut mode: FolderView, steps: &[bool]| {
            let mut sizes = Vec::new();
            for &larger in steps {
                mode = mode.zoom(larger, 2.);
                sizes.push(mode.icon_size(2.).unwrap());
            }
            sizes
        };
        assert_eq!(
            sizes(ExtraLarge, &[false; 14]),
            [
                125., 121., 117., 114., 112., 109., 106., 104., 102., 100., 98., 97., 89., 83.
            ]
        );
        assert_eq!(
            sizes(ExtraLarge, &[false, false, false, true, true, true, true]),
            [125., 121., 117., 120., 123., 126., 128.]
        );
        assert_eq!(sizes(Medium, &[true; 12])[9..], [95., 97., 97.]);
        // Explorer cuts a name in Small icons at 252 points.
        assert_eq!(small_label(Small, 2., false), 252.);
        assert_eq!(ExtraLarge.item_width(1.), 271.);
        assert_eq!(ExtraLarge.item_width(2.), 138.);
        assert_eq!(Zoomed(83).item_width(2.), 92.);
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            assert_eq!(Medium.label_width(scale), 61.);
            assert_eq!(Large.label_width(scale), 92.);
        }
    }
}
