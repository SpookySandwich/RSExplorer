//! Cascading command menus. The pointer and the keyboard navigate the same tree.
//! Each level scrolls separately and can open on either side of its parent.
#[path = "flyout/access.rs"]
mod access;
#[path = "flyout/desktop.rs"]
mod desktop;
#[path = "flyout/placement.rs"]
mod placement;
pub(crate) use desktop::Desktop;
use placement::{ContextFrame, position};

use std::{cell::RefCell, rc::Rc};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, Deferred, Div, ElementId, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Role, ScrollHandle,
    SharedString, Size, Stateful, StatefulInteractiveElement, Styled, Toggled, Window, anchored,
    deferred, div, ease_out_quint, point, prelude::FluentBuilder as _, px, rgb, size,
};

use crate::{
    fluent::Theme,
    icons::{Icon, icon},
    menu, motion, scrollbar,
    text_mode::half_up,
};

const EDGE: f32 = 6.;
/// The least a menu of WinUI's is wide, inside its border.
const NARROWEST: f32 = 96.;
/// WinUI lets no flyout of a control be taller.
pub(crate) const TALLEST: f32 = 758.;
const OVERLAP: f32 = 8.;
const ROW: f32 = 32.;
/// What a plain menu's row is made of: the line of its words, and all that is above and below it.
/// The second is thirteen points, or the pixel below where they end in half of one.
const LINE: f32 = 18.62;
const AROUND_LINE: f32 = 12.9;
/// A menu's border, and the margin of its rows.
const BORDER: f32 = 1.;
const MARGIN: f32 = 2.;
/// From the top of a plain menu's row to its words, and to its icon.
const WORDS_TOP: f32 = 5.4;
const ICON_TOP: f32 = 7.5;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Mark {
    #[default]
    None,
    Dot(bool),
    Check(bool),
}

pub(crate) struct Item<A> {
    label: SharedString,
    quick: bool,
    access: Option<char>,
    shortcut: &'static str,
    tip: Option<SharedString>,
    glyph: Option<AnyElement>,
    mark: Mark,
    enabled: bool,
    section: bool,
    snug: bool,
    action: Option<A>,
    submenu: Option<Menu<A>>,
}

impl<A> Item<A> {
    pub fn action(label: impl Into<SharedString>, action: A) -> Self {
        Self {
            label: label.into(),
            action: Some(action),
            quick: false,
            access: None,
            shortcut: "",
            tip: None,
            glyph: None,
            mark: Mark::None,
            enabled: true,
            section: false,
            snug: false,
            submenu: None,
        }
    }

    pub fn branch(submenu: Menu<A>) -> Self {
        let enabled = submenu.items.iter().any(|item| item.enabled);
        Self {
            label: submenu.title.clone(),
            action: None,
            quick: false,
            access: None,
            shortcut: "",
            tip: None,
            glyph: None,
            mark: Mark::None,
            enabled,
            section: false,
            snug: false,
            submenu: Some(submenu),
        }
    }

    pub fn quick(mut self) -> Self {
        self.quick = true;
        self
    }
    pub fn access_key(mut self, letter: Option<char>) -> Self {
        self.access = letter;
        self
    }
    pub fn shortcut(mut self, shortcut: &'static str) -> Self {
        self.shortcut = shortcut;
        self
    }
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }
    pub fn glyph(mut self, glyph: AnyElement) -> Self {
        self.glyph = Some(glyph);
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled &= enabled;
        self
    }
    pub fn dot(mut self, selected: bool) -> Self {
        self.mark = Mark::Dot(selected);
        self
    }
    pub fn is_dotted(&self) -> bool {
        matches!(self.mark, Mark::Dot(true))
    }
    pub fn check(mut self, selected: bool) -> Self {
        self.mark = Mark::Check(selected);
        self
    }
    pub fn section(mut self) -> Self {
        self.section = true;
        self
    }
    /// Words a little longer than the other rows' reach into the space at the end of the row, and
    /// leave a roomy menu as wide as the others make it.
    pub fn snug(mut self) -> Self {
        self.snug = true;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Standard,
    Roomy,
    Context,
    Cascade,
}

const TOOLBAR: f32 = 59.;
const QUICK_HEIGHT: f32 = 48.;
const QUICK_WIDTH: f32 = 56.;
const QUICK_LABEL: f32 = crate::text_mode::CAPTION_SIZE;
const MENU_TEXT: f32 = 14.;
const SPANNED: f32 = 480.;
/// Between a row's words and its keys, and all else a row has beside those: the margins, the
/// insets and the room for a glyph.
const KEYS_GAP: f32 = 24.;
const ACCELERATED: f32 = 57.5;
/// What a row of a context menu has beside its words, and what it has between them and its keys.
const CONTEXT_ROW: f32 = 59.;
const CONTEXT_KEYS: f32 = 36.;
const CASCADE_INSET: f32 = 16.;
const CASCADE_COLUMN: f32 = 28.;
const ROOMY_LEFT: f32 = 8.;
const ROOMY_ICON_GAP: f32 = 10.;
const ARROW_SPACE: f32 = 17.;

/// How far the words of a snug row go into the space at its end.
const SNUG: f32 = 4.;

/// How wide a menu is with a snug row in it, given what its other rows need and what that one does.
fn with_snug(others: f32, snug: f32) -> f32 {
    if snug - others > SNUG { snug } else { others }
}

/// In the overflow panel a submenu uses a narrower focus rectangle and
/// reserves a full trailing column for its arrow. Both layout and width
/// measurement need the same margins, including the edge of the stroke.
struct OverflowRow {
    left_margin: f32,
    right_margin: f32,
    right_padding: f32,
}

fn overflow_row(branch: bool) -> OverflowRow {
    if branch {
        OverflowRow {
            left_margin: 6.,
            right_margin: 6.,
            right_padding: 12.,
        }
    } else {
        OverflowRow {
            left_margin: 4.,
            right_margin: 4.,
            right_padding: 6.,
        }
    }
}

pub(crate) struct Menu<A> {
    title: SharedString,
    width: f32,
    items: Vec<Item<A>>,
    style: Style,
    toolbar_after: bool,
    /// As wide as the window, for a window narrower than [`SPANNED`].
    spans: bool,
    /// The window's width when that is so.
    spanned: Option<Pixels>,
    /// Rows say which keys do the same, at the right.
    accelerated: bool,
    /// What a row has beside its words, for a menu as wide as those.
    fitted: Option<f32>,
    settled: bool,
    reserved: f32,
    pending_height: f32,
    projection: Option<desktop::Projection>,
    shortcut_width: f32,
    scale: f32,
}

impl<A> Menu<A> {
    pub fn new(title: impl Into<SharedString>, width: f32, items: Vec<Item<A>>) -> Self {
        Self {
            title: title.into(),
            width,
            items,
            style: Style::Standard,
            toolbar_after: false,
            spans: false,
            spanned: None,
            accelerated: false,
            fitted: None,
            settled: false,
            reserved: 0.,
            pending_height: 0.,
            projection: None,
            shortcut_width: 0.,
            scale: 1.,
        }
    }

    pub fn roomy(mut self) -> Self {
        self.style = Style::Roomy;
        self
    }
    /// As wide as its longest row. Its rows have a column for marks or icons, or one for each.
    pub fn fitted(mut self, both: bool) -> Self {
        self.fitted = Some(if both { 86. } else { 58. });
        self
    }
    /// The menu of what a command bar has no room for takes the whole width of a small window.
    pub fn spanning(mut self) -> Self {
        self.spans = true;
        self
    }
    /// The menu of a tab. It is as wide as its longest row and the keys beside that need.
    /// `settled` once it was open before: WinUI has counted the keys twice from then on.
    pub fn accelerated(mut self, settled: bool) -> Self {
        self.accelerated = true;
        self.settled = settled;
        self
    }
    pub fn context(mut self) -> Self {
        self.style = Style::Context;
        self
    }
    pub(crate) fn on_desktop(mut self, desktop: &Desktop) -> Self {
        self.projection = desktop.projection();
        self
    }

    pub fn cascade(mut self) -> Self {
        self.style = Style::Cascade;
        self
    }

    /// A label with no submenu can use the space a different row needs for
    /// its arrow. Match the real shaped Segoe UI run and the row's padding.
    fn measure(&mut self, window: &Window) {
        self.scale = window.scale_factor();
        if self.accelerated {
            use crate::text_mode::{CAPTION_SIZE, control_width};
            let mut widest: f32 = 0.;
            for row in &self.items {
                let keys = if row.shortcut.is_empty() {
                    0.
                } else {
                    control_width(row.shortcut, CAPTION_SIZE, window)
                };
                self.shortcut_width = self.shortcut_width.max(keys);
                widest = widest.max(control_width(&row.label, MENU_TEXT, window) + KEYS_GAP + keys);
            }
            let again = if self.settled {
                self.shortcut_width
            } else {
                0.
            };
            self.width = widest + again + ACCELERATED;
        }
        if let Some(beside) = self.fitted {
            let words = self
                .items
                .iter()
                .map(|row| crate::text_mode::control_width(&row.label, MENU_TEXT, window));
            self.width = (words.fold(0., f32::max) + beside).max(NARROWEST);
        }
        if self.style == Style::Standard {
            return;
        }
        if self.style == Style::Context {
            if self.width == 0. {
                use crate::text_mode::{CAPTION_SIZE, control_width};
                let whole = |width: f32| (width * self.scale).ceil() / self.scale;
                let (mut words, mut keys) = (0f32, 0f32);
                for row in self.items.iter().filter(|row| !row.quick) {
                    words = words.max(whole(control_width(&row.label, MENU_TEXT, window)));
                    if !row.shortcut.is_empty() {
                        keys = keys.max(whole(control_width(row.shortcut, CAPTION_SIZE, window)));
                    }
                }
                let keys = if keys > 0. { CONTEXT_KEYS + keys } else { 0. };
                self.width = CONTEXT_ROW + words + keys;
            }
            self.width = (self.width * self.scale).round() / self.scale;
            self.shortcut_width = self
                .items
                .iter()
                .filter(|row| !row.quick && !row.shortcut.is_empty())
                .map(|row| crate::list_text::measure(row.shortcut, self.scale).ceil() + 1.)
                .fold(0., f32::max);
            return;
        }
        let style = window.text_style();
        let measure = |text: SharedString, size: f32| {
            let mut run = style.to_run(text.len());
            run.font = crate::text_mode::control_font();
            f32::from(
                window
                    .text_system()
                    .layout_line(text, px(size), &[run], None)
                    .width,
            )
        };
        let has_icons = self.items.iter().any(|row| row.glyph.is_some());
        if self.style == Style::Cascade {
            let columns =
                u8::from(has_icons) + u8::from(self.items.iter().any(|row| row.mark != Mark::None));
            let mut label_width: f32 = 0.;
            for row in &self.items {
                let arrow = if row.action.is_none() {
                    ARROW_SPACE
                } else {
                    0.
                };
                label_width = label_width.max(measure(row.label.clone(), MENU_TEXT) + arrow);
                if !row.shortcut.is_empty() {
                    self.shortcut_width = self
                        .shortcut_width
                        .max(measure(row.shortcut.into(), crate::text_mode::CAPTION_SIZE).ceil());
                }
            }
            let shortcuts = if self.shortcut_width > 0. {
                self.shortcut_width + 22.
            } else {
                0.
            };
            self.width = (2. * CASCADE_INSET
                + f32::from(columns) * CASCADE_COLUMN
                + label_width
                + shortcuts)
                .ceil()
                .min(560.);
            return;
        }
        let icons = if has_icons { 16. + ROOMY_ICON_GAP } else { 0. };
        let mut snug = 0f32;
        for row in &self.items {
            let label = measure(row.label.clone(), MENU_TEXT);
            let branch = row.action.is_none();
            let space = overflow_row(branch);
            let outer =
                2. + space.left_margin + space.right_margin + ROOMY_LEFT + space.right_padding;
            let arrow = if branch { ARROW_SPACE } else { 0. };
            let needs = crate::text_mode::whole_pixels(label, self.scale) + outer + icons + arrow;
            let widest = if row.snug { &mut snug } else { &mut self.width };
            *widest = widest.max(needs);
        }
        self.width = with_snug(self.width, snug);
    }
    /// A length of the menu as it is laid out. The menu is as high as its parts are together,
    /// each of them rounded by itself, and is scrolled by the same numbers.
    fn laid(&self, length: f32) -> f32 {
        crate::text_mode::laid_out(length, self.scale)
    }
    /// Above the first row and below the last, with the border.
    fn pads(&self) -> (f32, f32) {
        let border = self.laid(BORDER);
        match self.style {
            Style::Context => (self.laid(4.), self.laid(4.)),
            Style::Roomy => (border + self.laid(4.), border + self.laid(4.)),
            Style::Cascade | Style::Standard => {
                let above = self.laid(MARGIN);
                (border + above, border + self.laid(2. * MARGIN) - above)
            }
        }
    }
    fn pitch(&self) -> f32 {
        match self.style {
            _ if self.accelerated => self.laid(33.),
            Style::Cascade if self.shortcut_width > 0. => self.laid(33.),
            Style::Standard => (LINE * self.scale).ceil() / self.scale + self.laid(AROUND_LINE),
            _ => self.laid(ROW),
        }
    }
    /// What is above the line between two groups, the line, and what is below it.
    fn rule_parts(&self) -> [f32; 3] {
        let line = self.laid(1.);
        match self.style {
            Style::Context | Style::Roomy => [self.laid(4.), line, self.laid(4.)],
            Style::Cascade | Style::Standard => [line, line, self.laid(MARGIN) - line],
        }
    }
    fn rule(&self) -> f32 {
        self.rule_parts().iter().sum()
    }
    fn toolbar(&self) -> f32 {
        self.laid(TOOLBAR)
    }

    /// The icon buttons form one visual row and several horizontal stops.
    /// Keep each route's geometry in the same coordinate system as scrolling.
    fn positions(&self) -> impl Iterator<Item = (f32, f32)> + '_ {
        let mut y = self.pads().0;
        let mut toolbar = None;
        self.items.iter().map(move |item| {
            let top = if item.quick {
                *toolbar.get_or_insert_with(|| {
                    let top = y;
                    y += self.toolbar();
                    top
                })
            } else {
                if item.section {
                    y += self.rule();
                }
                let top = y;
                y += self.pitch();
                top
            };
            (top, y)
        })
    }
    fn height(&self) -> f32 {
        let (above, below) = self.pads();
        self.positions().last().map_or(above, |(_, end)| end) + below
    }

    fn dimensions(&self, window: Size<Pixels>) -> Size<Pixels> {
        self.fit(window.width, window.height, EDGE * 2.)
    }

    /// A context menu and its cascades keep their native command columns
    /// even when the viewport clips the list. Only a regular flyout has a rail.
    fn uses_rail(&self) -> bool {
        matches!(self.style, Style::Standard | Style::Roomy)
    }

    // A 469-point panel at 125% and a 586-pixel viewport have identical
    // rendered heights. Decide both placement and scrolling on that grid.
    fn clipped(&self, height: Pixels) -> bool {
        (self.height() * self.scale).round() > (f32::from(height) * self.scale).round()
    }

    fn fit(&self, width: Pixels, height: Pixels, margin: f32) -> Size<Pixels> {
        let content = px(self.height());
        let limit = if !self.uses_rail() && !self.clipped(height) {
            height
        } else {
            (height - px(margin)).max(px(1.))
        };
        let limit = if self.uses_rail() {
            limit.min(px(TALLEST))
        } else {
            limit
        };
        if let Some(width) = self.spanned {
            return size(width, content.min(limit));
        }
        let extra = if self.uses_rail() {
            let rail = if self.clipped(limit) {
                scrollbar::BAND
            } else {
                0.
            };
            // The widths were read inside the border.
            rail + 2.
        } else {
            0.
        };
        size(
            px(self.width + extra).min((width - px(EDGE * 2.)).max(px(1.))),
            content.min(limit),
        )
    }
}

/// Where a flyout sits in relation to the control or row that opened it. Those under a control
/// go over it when the screen ends too soon, and beside it when there is no room there either.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Placement {
    /// Under the middle of a command.
    Below,
    /// Under a command, from its left edge.
    BelowLeft,
    /// Under a command, ending where it does, even past the edge of the screen.
    BelowEnd,
    /// Under a button of the navigation bar, from its left edge.
    BelowStart,
    /// Under the middle of a button of the navigation bar.
    BelowMiddle,
    /// Over the middle of a tab, or under it when there is no room over it.
    Above,
    /// The foot of the field that is being typed in.
    Attached,
    Submenu,
    ContextSubmenu,
    Context,
}

/// A Shell extension may finish populating the quick actions after the
/// first frame. Keep the opening preference until the user picks a target.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OpeningFocus {
    /// The first item in a context submenu already receives Enter. Its
    /// outline appears after navigation inside the submenu.
    Submenu,
    Primary,
    Last,
}

#[derive(Default)]
struct Session {
    frame: Option<ContextFrame>,
    fixed_prefix: Vec<SharedString>,
    /// A row index for each parent whose submenu is visible.
    path: Vec<usize>,
    cursor: Option<usize>,
    keyboard: bool,
    access: Option<access::State>,
    fitting_context: bool,
    reveal: bool,
    viewport: Option<Size<Pixels>>,
    opening_focus: Option<OpeningFocus>,
    hover: Option<(usize, usize)>,
    ticket: u64,
    scrolls: Vec<ScrollHandle>,
    labels: Vec<Vec<SharedString>>,
}

impl Session {
    fn resolve_cursor<A>(&mut self, routes: &[Route<A>]) {
        if self.opening_focus.is_none() && routes.iter().any(|row| Some(row.index) == self.cursor) {
            return;
        }
        let target = if self.opening_focus == Some(OpeningFocus::Last) {
            routes.last()
        } else {
            routes.iter().find(|r| r.quick).or_else(|| routes.first())
        };
        let next = target.map(|row| row.index);
        self.reveal |= self.keyboard && self.cursor != next;
        self.cursor = next;
    }

    /// App-provided actions arrive asynchronously. Preserve the focused
    /// command and the open branch when the surrounding rows change.
    fn reconcile<A>(&mut self, depth: usize, items: &[Item<A>]) {
        if self.labels.len() == depth {
            self.labels
                .push(items.iter().map(|item| item.label.clone()).collect());
            return;
        }
        let Some(previous) = self.labels.get_mut(depth) else {
            return;
        };
        if previous.iter().eq(items.iter().map(|i| &i.label)) {
            return;
        }
        let remap = |index: usize| {
            let name = previous.get(index)?;
            let occurrence = previous[..index].iter().filter(|s| *s == name).count();
            items
                .iter()
                .enumerate()
                .filter(|(_, i)| &i.label == name)
                .nth(occurrence)
                .map(|(index, _)| index)
        };
        let active = self.path.get(depth).copied().map(remap);
        self.reveal |= self.keyboard;
        if self.path.len() == depth {
            self.cursor = self.cursor.and_then(remap);
        }
        if let Some((d, index)) = self.hover
            && d == depth
            && remap(index) != Some(index)
        {
            self.hover = None;
            self.ticket = self.ticket.wrapping_add(1);
        }
        *previous = items.iter().map(|i| i.label.clone()).collect();
        match active {
            Some(Some(index)) => self.path[depth] = index,
            Some(None) => self.descend(depth, None, self.keyboard),
            None => {}
        }
    }
    fn descend(&mut self, depth: usize, index: Option<usize>, keyboard: bool) {
        self.opening_focus =
            (keyboard && index.is_some() && self.access.is_none()).then_some(OpeningFocus::Submenu);
        self.path.truncate(depth);
        self.path.extend(index);
        self.scrolls.truncate(depth + 1);
        self.labels.truncate(depth + 1);
        self.cursor = None;
        self.keyboard = keyboard;
        self.access = self
            .access
            .take()
            .filter(|_| keyboard)
            .map(|_| access::State::default());
        self.reveal = keyboard;
        self.hover = None;
        self.ticket = self.ticket.wrapping_add(1);
    }
}

#[derive(Clone, Default)]
pub(crate) struct Controller(Rc<RefCell<Session>>);

impl Controller {
    /// Delay reading icons, measuring and building child panels until this
    /// branch expands. A late extension command may shift the row index.
    pub fn branch<A>(
        &self,
        depth: usize,
        label: impl Into<SharedString>,
        build: impl FnOnce() -> Menu<A>,
    ) -> Item<A> {
        let label = label.into();
        let expanded = {
            let state = self.0.borrow();
            state
                .path
                .get(depth)
                .and_then(|&i| state.labels.get(depth)?.get(i))
                == Some(&label)
        };
        if expanded {
            return Item::branch(build());
        }
        Item {
            label,
            action: None,
            quick: false,
            access: None,
            shortcut: "",
            tip: None,
            glyph: None,
            mark: Mark::None,
            enabled: true,
            section: false,
            snug: false,
            submenu: None,
        }
    }

    pub fn open_from_keyboard(&self, keyboard: bool, start_last: bool) {
        let ticket = self.0.borrow().ticket.wrapping_add(1);
        *self.0.borrow_mut() = Session {
            ticket,
            keyboard,
            access: keyboard.then(access::State::default),
            opening_focus: keyboard.then_some(if start_last {
                OpeningFocus::Last
            } else {
                OpeningFocus::Primary
            }),
            reveal: keyboard,
            ..Session::default()
        };
    }
    pub(crate) fn hovering(&self) -> bool {
        let session = self.0.borrow();
        session.hover.is_some() && !session.keyboard
    }

    pub fn reset(&self, keyboard: bool) {
        self.open_from_keyboard(keyboard, false);
    }

    fn hover(&self, depth: usize, index: usize, expand: bool, window: &mut Window, cx: &mut App) {
        let mut current = self.0.borrow_mut();
        if current.hover == Some((depth, index)) && !current.keyboard {
            return;
        }
        current.ticket = current.ticket.wrapping_add(1);
        let ticket = current.ticket;
        current.opening_focus = None;
        current.hover = Some((depth, index));
        current.keyboard = false;
        current.access = None;
        current.reveal = false;
        if depth == current.path.len() {
            current.cursor = Some(index);
        }
        window.refresh();
        if current.path.get(depth).copied() == expand.then_some(index) {
            return;
        }
        let session = Rc::downgrade(&self.0);
        window
            .spawn(cx, async move |cx| {
                cx.background_executor().timer(menu::submenu_delay()).await;
                let Some(session) = session.upgrade() else {
                    return;
                };
                let mut state = session.borrow_mut();
                if state.ticket != ticket {
                    return;
                }
                state.descend(depth, expand.then_some(index), false);
                state.hover = Some((depth, index));
                if !expand {
                    state.cursor = Some(index);
                }
                drop(state);
                let _ = cx.update(|window, _| window.refresh());
            })
            .detach();
    }
}

struct Route<A> {
    index: usize,
    top: f32,
    quick: bool,
    action: Option<A>,
}

#[derive(Clone, Copy)]
pub(crate) enum Dismiss {
    Outside,
    Keyboard,
    Tab(bool),
    Classic,
    /// The menu stays. The keyboard goes on to the button it hangs from.
    Button,
}

type Choose<A> = Rc<dyn Fn(Result<A, Dismiss>, &mut Window, &mut App)>;

fn move_to<T>(choices: &[Route<T>], current: Option<usize>, key: &str) -> Option<usize> {
    let len = choices.len();
    if len == 0 {
        return None;
    }
    let from = current.and_then(|i| choices.iter().position(|row| row.index == i));
    let quick = from.is_some_and(|i| choices[i].quick);
    let start = from.unwrap_or(if key == "up" { 0 } else { len - 1 });
    let next = match key {
        "home" => 0,
        "end" => len - 1,
        // Explorer walks every enabled command vertically, including the
        // individual buttons. Horizontal travel stops at the toolbar edges.
        "left" | "right" if quick => {
            let next = if key == "left" {
                start.saturating_sub(1)
            } else {
                (start + 1).min(len - 1)
            };
            if choices[next].quick { next } else { start }
        }
        "left" | "right" => return None,
        "up" => (start + len - 1) % len,
        "down" => (start + 1) % len,
        // The menus of Explorer have access keys, but none looks for a letter in its words.
        _ => return current,
    };
    Some(choices[next].index)
}

fn page_to<A>(
    choices: &[Route<A>],
    current: Option<usize>,
    down: bool,
    viewport: f32,
) -> Option<usize> {
    let edge = if down {
        choices.last()
    } else {
        choices.first()
    }?;
    let Some(row) = choices.iter().find(|r| Some(r.index) == current) else {
        return Some(edge.index);
    };
    let step = (viewport - ROW).max(ROW);
    // A menu without a viewport fits in a single page. Do the endpoint
    // comparison before adding the step so a huge page cannot lose all
    // the item offsets to floating-point rounding.
    if (edge.top - row.top).abs() <= step {
        return Some(edge.index);
    }
    let destination = if down { row.top + step } else { row.top - step };
    choices
        .iter()
        .filter(|r| {
            if down {
                r.top > row.top
            } else {
                r.top < row.top
            }
        })
        .min_by(|a, b| {
            (a.top - destination)
                .abs()
                .total_cmp(&(b.top - destination).abs())
        })
        .map(|r| r.index)
        .or(current)
}

/// The keys that a XAML flyout knows. The others leave it as it is.
fn knows(style: Style, key: &str) -> bool {
    matches!(style, Style::Context | Style::Cascade)
        || matches!(
            key,
            "up" | "down" | "left" | "right" | "enter" | "space" | "escape" | "tab"
        )
}

/// Whether the button of the menu comes next. It is a stop between the last row and the first.
fn past_the_rows<A>(choices: &[Route<A>], cursor: Option<usize>, key: &str) -> bool {
    let edge = match key {
        "up" => choices.first(),
        "down" => choices.last(),
        _ => None,
    };
    edge.is_some_and(|row| Some(row.index) == cursor)
}

#[allow(clippy::too_many_arguments)]
fn navigate<A: Clone>(
    controller: &Controller,
    style: Style,
    choices: &[Route<A>],
    bindings: Option<&access::Keys>,
    event: &KeyDownEvent,
    choose: &Choose<A>,
    window: &mut Window,
    cx: &mut App,
) {
    let mut key = event.keystroke.key.as_str();
    let modifiers = event.keystroke.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform {
        return;
    }
    cx.stop_propagation();
    if !knows(style, key) {
        return;
    }
    let mut state = controller.0.borrow_mut();
    // Menus with explicit access keys own printable input for their
    // lifetime. Arrow and pointer navigation dismiss the letters.
    let mut letters = key.chars();
    if let (Some(bindings), Some(ch), None) = (bindings, letters.next(), letters.next()) {
        let Some(access) = &mut state.access else {
            return;
        };
        if event.is_held {
            return;
        }
        match bindings.press(ch) {
            access::Match::Prefix(letter) => {
                access.prefix = Some(letter);
                window.refresh();
                return;
            }
            access::Match::Item(index) => {
                // Go through the same enabled route and submenu handling as Enter.
                state.cursor = Some(index);
                key = "enter";
            }
            access::Match::Miss => return,
        }
    } else if state.access.is_some() {
        state.access = (key == "escape" && !state.path.is_empty()).then(access::State::default);
    }
    // In a context menu that fits, these keys dismiss access badges
    // without moving the keyboard focus. Keep paging available whenever
    // the work area actually requires scrolling.
    if state.keyboard
        && state.fitting_context
        && matches!(key, "home" | "end" | "pageup" | "pagedown")
    {
        window.refresh();
        return;
    }
    if style == Style::Roomy && state.keyboard && past_the_rows(choices, state.cursor, key) {
        state.keyboard = false;
        state.cursor = None;
        state.opening_focus = None;
        drop(state);
        choose(Err(Dismiss::Button), window, cx);
        return;
    }
    state.opening_focus = None;
    if !state.keyboard && state.hover.is_none() {
        state.cursor = None;
    }
    state.hover = None;
    state.ticket = state.ticket.wrapping_add(1);
    state.keyboard = true;
    state.reveal = true;
    match key {
        "pageup" | "pagedown" => {
            let page = state
                .scrolls
                .last()
                .map(|s| f32::from(s.bounds().size.height))
                .filter(|n| *n > 0.)
                .unwrap_or(f32::MAX);
            state.cursor = page_to(choices, state.cursor, key == "pagedown", page);
        }
        "escape" | "left" if !state.path.is_empty() => {
            state.cursor = state.path.pop();
            let levels = state.path.len() + 1;
            state.scrolls.truncate(levels);
            state.labels.truncate(levels);
        }
        "left" | "right"
            if choices
                .iter()
                .any(|r| Some(r.index) == state.cursor && r.quick) =>
        {
            state.cursor = move_to(choices, state.cursor, key);
        }
        "tab" => {
            drop(state);
            choose(Err(Dismiss::Tab(modifiers.shift)), window, cx);
            return;
        }
        "menu" => {
            drop(state);
            choose(Err(Dismiss::Classic), window, cx);
            return;
        }
        "f10" if modifiers.shift => {
            drop(state);
            choose(Err(Dismiss::Classic), window, cx);
            return;
        }
        "escape" => {
            drop(state);
            choose(Err(Dismiss::Keyboard), window, cx);
            return;
        }
        "enter" | "space" | "right" => {
            if let Some(row) = choices.iter().find(|row| Some(row.index) == state.cursor) {
                if let Some(action) = &row.action {
                    if key != "right" {
                        drop(state);
                        choose(Ok(action.clone()), window, cx);
                        return;
                    }
                } else {
                    let depth = state.path.len();
                    state.descend(depth, Some(row.index), true);
                }
            }
        }
        _ => {
            if let Some(index) = move_to(choices, state.cursor, key) {
                state.cursor = Some(index);
            }
        }
    }
    window.refresh();
}

struct Panel<'a, A> {
    depth: usize,
    controller: &'a Controller,
    choose: &'a Choose<A>,
    theme: Theme,
    style: Style,
    marks: bool,
    icons: bool,
    pitch: f32,
    /// A row without its margins.
    surface: f32,
    /// Above the words and the icon in that, where a row doesn't just centre them.
    tops: Option<(f32, f32)>,
    shortcut_width: f32,
    accelerated: bool,
    expanded: Option<usize>,
    focused: Option<usize>,
    /// Whether the focused row shows that it is.
    ringed: bool,
    badges: Option<&'a access::Keys>,
    /// The keys of all rows, for accessibility tools, shown or not.
    keys: &'a access::Keys,
    projection: Option<&'a desktop::Projection>,
    closing: bool,
}

impl<A: Clone + 'static> Panel<'_, A> {
    fn row(&self, index: usize, item: Item<A>) -> Stateful<Div> {
        let theme = self.theme;
        let mut row = div()
            .id(ElementId::NamedInteger(item.label.clone(), index as u64))
            .role(Role::MenuItem)
            .aria_label(item.label.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .rounded(px(4.))
            .whitespace_nowrap()
            .text_color(rgb(if item.enabled {
                theme.text
            } else {
                theme.menu_disabled()
            }));
        if self.focused == Some(index) && !self.closing {
            row = row.aria_active_descendant();
        }
        if let Some(tip) = item.tip {
            if self.focused == Some(index) && self.ringed && !self.closing {
                row = row.child(crate::tooltip::KeyTip {
                    label: tip.clone(),
                    shortcut: "",
                    focus: None,
                });
            }
            row = row.tooltip(move |_, cx| crate::tooltip::tooltip(&tip, "", cx));
        }
        if let Some(keys) = self.badges {
            row = keys.badge(row, index, item.quick, self.style, theme, self.projection);
        }
        if !item.shortcut.is_empty() {
            row = row.aria_keyshortcuts(item.shortcut);
        }
        if let Some(keys) = self.keys.spoken(index).filter(|_| self.depth == 0) {
            row = row.aria_access_key(keys);
        }
        let context = matches!(self.style, Style::Context | Style::Cascade);
        let expand = item.action.is_none();
        // Within a group of radio choices Windows uses its compact
        // submenu template. A separate group keeps the normal label inset.
        let inline_branch = self.style == Style::Standard && expand && self.marks && !item.section;
        if item.quick {
            let name = item.label.clone();
            let shortcut = item.shortcut;
            if self.focused == Some(index) && self.ringed && !self.closing {
                row = row.child(crate::tooltip::KeyTip {
                    label: name.clone(),
                    shortcut,
                    focus: None,
                });
            }
            row = row
                .flex_col()
                .h(px(QUICK_HEIGHT))
                .w(px(QUICK_WIDTH))
                .justify_center()
                .gap(px(6.))
                .pt(px(2.))
                .children(item.glyph)
                .child(
                    div()
                        .relative()
                        .top(px(1.))
                        .text_size(px(QUICK_LABEL))
                        .line_height(px(14.))
                        .child(item.label),
                )
                .tooltip(move |_, cx| crate::tooltip::tooltip(&name, shortcut, cx));
        } else {
            row = match self.style {
                Style::Context => row.h(px(ROW)).mx(px(5.)).px(px(10.)),
                Style::Cascade => row
                    .h(px(self.surface))
                    .my(px(MARGIN))
                    .mx(px(5.))
                    .px(px(CASCADE_INSET - 6.)),
                Style::Roomy => {
                    let space = overflow_row(expand);
                    row.h(px(self.surface))
                        .my(px(MARGIN))
                        .ml(px(space.left_margin))
                        .mr(px(space.right_margin))
                        .pl(px(ROOMY_LEFT))
                        .pr(px(space.right_padding))
                }
                Style::Standard => row
                    .h(px(self.surface))
                    .my(px(MARGIN))
                    .mx(px(4.))
                    .pl(px(if inline_branch { 10. } else { 11. }))
                    .pr(px(10.))
                    .pb(px(1.)),
            };
            if self.marks {
                let mut mark = div()
                    .relative()
                    .top(half_up())
                    .flex_none()
                    .w(px(28.))
                    .flex()
                    .items_center();
                if !matches!(item.mark, Mark::None) {
                    let checked = matches!(item.mark, Mark::Dot(true) | Mark::Check(true));
                    row = row.aria_toggled(if checked {
                        Toggled::True
                    } else {
                        Toggled::False
                    });
                    mark = match item.mark {
                        Mark::Dot(true) => mark.child(
                            div()
                                .ml(px(match self.style {
                                    Style::Standard => 0.,
                                    Style::Cascade => 0.5,
                                    _ => 2.5,
                                }))
                                .child(icon(Icon::MenuBullet, 12., rgb(theme.menu_secondary()))),
                        ),
                        Mark::Check(true) => mark.child(
                            div()
                                .ml(px(if self.style == Style::Standard {
                                    0.5
                                } else {
                                    3.
                                }))
                                .child(icon(Icon::Check, 12., rgb(theme.text))),
                        ),
                        _ => mark,
                    };
                }
                row = row.child(mark);
            }
            if self.icons {
                row = row.child(
                    div()
                        .relative()
                        .map(|glyph| match self.tops {
                            Some((_, top)) => glyph.self_start().mt(px(top)),
                            None if self.style == Style::Standard => glyph.top(half_up()),
                            None => glyph,
                        })
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(16.))
                        .mr(px(match self.style {
                            Style::Roomy => ROOMY_ICON_GAP,
                            Style::Context => 11.,
                            _ => 12.,
                        }))
                        .children(item.glyph),
                );
            }
            let label = div().flex_1().min_w_0().truncate();
            let label = match self.style {
                Style::Roomy => label
                    .pb(px(3.))
                    .when(item.snug, |label| label.mr(px(-SNUG))),
                Style::Cascade if self.pitch == ROW => label.pb(px(1.)),
                // The words may use a little of the end, so that rounding never cuts them short.
                Style::Context => label.pb(px(1.)).mr(px(-2.)),
                _ => match self.tops {
                    Some((top, _)) => label.self_start().mt(px(top)),
                    None => label,
                },
            };
            row = row.child(label.child(item.label));
            if (context || self.accelerated) && !item.shortcut.is_empty() {
                row = row.child(
                    div()
                        .when(!self.accelerated, |keys| {
                            keys.ml(px(8.)).w(px(self.shortcut_width))
                        })
                        .when(self.style == Style::Cascade, |shortcut| {
                            shortcut.relative().top(px(1.))
                        })
                        .when(self.accelerated, |keys| {
                            keys.relative().top(px(2.)).left(px(-0.5))
                        })
                        .flex_none()
                        .text_size(px(crate::text_mode::CAPTION_SIZE))
                        .text_color(if item.enabled {
                            rgb(theme.menu_secondary())
                        } else {
                            rgb(theme.menu_disabled())
                        })
                        .child(item.shortcut),
                );
            }
        }
        if expand {
            let tint = rgb(if item.enabled {
                theme.menu_secondary()
            } else {
                theme.menu_disabled()
            });
            // The system font has two distinct 12-point submenu arrows.
            // Inline and context rows use the full chevron. Standalone
            // command groups use the smaller glyph at the same em size.
            let symbol = if context || inline_branch {
                Icon::SectionClosed
            } else {
                Icon::ChevronRightMedium
            };
            let chevron = div()
                .relative()
                .when(self.style == Style::Standard, |arrow| {
                    arrow.left(px(-1.)).top(px(0.55))
                })
                .child(icon(symbol, 12., tint));
            row = row
                .aria_expanded(self.expanded == Some(index))
                .child(chevron.size(px(12.)).flex_none().ml(px(5.)));
        }
        if !item.enabled {
            return row.a11y_synthetic_children(|builder| builder.parent_node().set_disabled());
        }
        if self.expanded == Some(index) {
            row = row.bg(rgb(theme.bar_hover));
        }
        if self.focused == Some(index) && self.ringed {
            // The keyboard outline can extend past the pointer hit region.
            // The menu keeps its full row pitch and arrow hit targets.
            // It ends where the menu does.
            let (x, y, radius) = match self.style {
                _ if item.quick => (0., 0., 5.),
                Style::Context => (0., 2., 5.),
                Style::Roomy => (-3., -5., 8.),
                Style::Standard => (-4., -2., 5.),
                Style::Cascade => (-5., -2., 5.),
            };
            let ring = div()
                .absolute()
                .left(px(x))
                .right(px(x))
                .top(px(y))
                .bottom(px(y))
                .rounded(px(radius));
            row = row.child(ring.shadow(crate::focus::inset_bands(theme)));
        }
        if self.closing {
            return row;
        }
        let depth = self.depth;
        let hovered = self.controller.clone();
        let clicked = self.controller.clone();
        let choose = self.choose.clone();
        menu::row_states_for(row, theme)
            .on_mouse_move(move |_, window, cx| hovered.hover(depth, index, expand, window, cx))
            .on_hover(move |on, window, _| {
                if !*on {
                    let mut state = clicked.0.borrow_mut();
                    if state.hover == Some((depth, index)) {
                        state.hover = None;
                        state.ticket = state.ticket.wrapping_add(1);
                        if depth == 0 && state.frame.is_some() {
                            window.refresh();
                        }
                    }
                }
            })
            .on_click({
                let controller = self.controller.clone();
                move |_, window, cx| {
                    cx.stop_propagation();
                    if let Some(action) = &item.action {
                        choose(Ok(action.clone()), window, cx);
                    } else {
                        controller.0.borrow_mut().descend(depth, Some(index), false);
                        window.refresh();
                    }
                }
            })
    }
}

impl Controller {
    #[allow(clippy::too_many_arguments)]
    pub fn show<A: Clone + 'static>(
        &self,
        mut model: Menu<A>,
        trigger: Bounds<Pixels>,
        placement: Placement,
        focus: &FocusHandle,
        key_context: &'static str,
        animation: ElementId,
        closing: bool,
        exceptions: Vec<Bounds<Pixels>>,
        window: &Window,
        cx: &App,
        choose: impl Fn(Result<A, Dismiss>, &mut Window, &mut App) + 'static,
    ) -> Deferred {
        let projection = model.projection.take();
        let screen = projection
            .as_ref()
            .map_or_else(|| window.viewport_size(), |p| p.screen);
        let offset = projection
            .as_ref()
            .map_or_else(Default::default, |p| p.offset);
        let mut trigger = trigger;
        let mut exceptions = exceptions;
        let mut client = Bounds::new(point(px(0.), px(0.)), screen);
        if let Some(p) = &projection {
            trigger.origin += p.owner;
            for bounds in &mut exceptions {
                bounds.origin += p.owner;
            }
            client = Bounds::new(p.owner, p.client);
        }
        if model.spans && client.size.width <= px(SPANNED) {
            model.spanned = Some(client.size.width);
            trigger.origin.x = client.left();
            trigger.size.width = client.size.width;
        }
        let theme = Theme::for_window(window);
        let choose: Choose<A> = Rc::new(choose);
        model.measure(window);
        let scale = model.scale;
        let mut session = self.0.borrow_mut();
        if session.viewport.replace(screen) != Some(screen) {
            session.reveal = session.keyboard;
        }
        let root = session.root(
            &mut model,
            trigger,
            screen,
            placement,
            window.mouse_position().y + offset.y,
        );
        let mut bounds = root;
        let mut depth = 0usize;
        let mut routes = Vec::new();
        let mut bindings = None;
        let mut front = model.style;
        let mut measuring_badges = false;
        let mut group = div()
            .id("command-menu")
            .key_context(key_context)
            .relative()
            .w(root.size.width)
            .h(root.size.height)
            .role(Role::Menu)
            .aria_label(model.title.clone());
        let mut excluded = Vec::new();
        loop {
            let content = model.height();
            let scrollable = model.clipped(bounds.size.height);
            let rail = scrollable && model.uses_rail();
            let gutter = if rail { scrollbar::BAND } else { 0. };
            let [rule_above, _, rule_below] = model.rule_parts();
            let (pad_above, pad_below) = model.pads();
            let border = model.laid(BORDER);
            let toolbar_height = model.toolbar();
            let count = model.items.iter().filter(|i| i.quick).count();
            let docked = scrollable
                && count > 0
                && bounds.size.height >= px(toolbar_height + ROW + pad_above + pad_below);
            let above = if docked && !model.toolbar_after {
                toolbar_height
            } else {
                0.
            };
            let below = if docked && model.toolbar_after {
                toolbar_height
            } else {
                0.
            };
            session.reconcile(depth, &model.items);
            let mut active = session.path.get(depth).copied();
            if active.is_some_and(|i| {
                !model
                    .items
                    .get(i)
                    .is_some_and(|it| it.enabled && it.submenu.is_some())
            }) {
                session.descend(depth, None, true);
                active = None;
            }
            if session.scrolls.len() <= depth {
                session.scrolls.push(ScrollHandle::default());
            }
            let scroll = session.scrolls[depth].clone();
            if !scrollable && scroll.offset().y != px(0.) {
                scroll.set_offset(point(px(0.), px(0.)));
            }
            if active.is_none() {
                front = model.style;
                routes = model
                    .items
                    .iter()
                    .zip(model.positions())
                    .enumerate()
                    .filter(|(_, (i, _))| i.enabled)
                    .map(|(i, (item, (top, _)))| Route {
                        index: i,
                        quick: item.quick,
                        action: item.action.clone(),
                        top,
                    })
                    .collect();
                session.resolve_cursor(&routes);
                // Reveal once after navigation or layout changes. Repainting
                // must never undo a subsequent wheel or drag operation.
                if std::mem::take(&mut session.reveal)
                    && session.keyboard
                    && scrollable
                    && let Some(row) = routes.iter().find(|row| Some(row.index) == session.cursor)
                {
                    let y = if docked && row.quick {
                        if model.toolbar_after {
                            bounds.size.height - px(content)
                        } else {
                            px(0.)
                        }
                    } else {
                        let pitch = if row.quick {
                            toolbar_height
                        } else {
                            model.pitch()
                        };
                        let min = (bounds.size.height - px(below + row.top + pitch + pad_below))
                            .min(px(0.));
                        let max = px(above + pad_above - row.top);
                        scroll.offset().y.clamp(min.min(max), max)
                    };
                    scroll.set_offset(point(px(0.), y));
                }
            }
            let anchor = active.map(|i| {
                Bounds::new(
                    point(
                        bounds.left(),
                        bounds.top()
                            + px(model.positions().nth(i).map_or(0., |(top, _)| top))
                            + scroll.offset().y,
                    ),
                    size(bounds.size.width, px(model.pitch())),
                )
            });
            let model_style = model.style;
            let context = matches!(model.style, Style::Context | Style::Cascade);
            session.fitting_context = context && !scrollable;
            let mut badges = None;
            if context
                && !closing
                && active.is_none()
                && model.items.iter().any(|item| item.access.is_some())
            {
                let keys = bindings.get_or_insert_with(access::Keys::default);
                if let Some(access) = session.access.as_mut() {
                    *keys = access::Keys::for_items(&model.items, access.prefix);
                    if access.show(self, window, cx) {
                        badges = Some(&*keys);
                        measuring_badges = true;
                    }
                }
            }
            let keys = access::Keys::for_items(&model.items, None);
            let panel = Panel {
                badges,
                keys: &keys,
                projection: projection.as_ref(),
                shortcut_width: model.shortcut_width,
                accelerated: model.accelerated,
                pitch: model.pitch(),
                surface: model.pitch() - 2. * model.laid(MARGIN),
                tops: (model.style == Style::Standard && !model.accelerated).then(|| {
                    let margin = model.laid(MARGIN);
                    (
                        model.laid(WORDS_TOP) - margin,
                        model.laid(ICON_TOP) - margin,
                    )
                }),
                controller: self,
                depth,
                choose: &choose,
                theme,
                expanded: active,
                focused: session
                    .cursor
                    .filter(|_| active.is_none() && session.keyboard),
                // The first row has the keyboard as the menu opens, and shows it once a key has
                // been pressed there.
                ringed: !matches!(
                    (model.style, session.opening_focus),
                    (Style::Cascade, Some(OpeningFocus::Submenu))
                        | (Style::Standard, Some(OpeningFocus::Primary))
                ),
                style: model.style,
                closing,
                marks: model.items.iter().any(|i| i.mark != Mark::None),
                icons: model.items.iter().any(|i| i.glyph.is_some()),
            };
            let mut rows = div()
                .id(("menu-rows", depth))
                .relative()
                .flex()
                .flex_col()
                .size_full()
                .pt(px(pad_above - border))
                .pb(px(pad_below - border))
                .font(crate::text_mode::control_font())
                .text_size(px(MENU_TEXT))
                .line_height(px(20.))
                .text_color(rgb(theme.text))
                .when(scrollable, |div| {
                    div.overflow_y_scroll()
                        .track_scroll(&scroll)
                        .scrollbar_width(px(0.))
                        .pr(px(gutter))
                });
            let mut next = None;
            let mut toolbar = div()
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .h(px(TOOLBAR))
                .when(model.toolbar_after, |bar| bar.pt(px(7.)))
                .when(!model.toolbar_after, |bar| bar.pb(px(7.)));
            let room = f32::from(bounds.size.width) - 2. - if docked { 0. } else { gutter };
            let gap = ((room - QUICK_WIDTH * count as f32 - 8.)
                / count.saturating_sub(1).max(1) as f32)
                .clamp(0., 9.);
            let button_width = ((room - gap * count.saturating_sub(1) as f32 - 4.)
                / count.max(1) as f32)
                .clamp(1., QUICK_WIDTH);
            toolbar = toolbar.gap(px(gap)).child(
                div()
                    .absolute()
                    .left(px(3.))
                    .right(px(3.))
                    .h(px(1.))
                    .bg(rgb(theme.menu_rule))
                    .when(model.toolbar_after, |rule| rule.top(px(3.)))
                    .when(!model.toolbar_after, |rule| rule.bottom(px(3.))),
            );
            let mut first_button = true;
            if count >= 5 {
                toolbar = toolbar.justify_center();
            } else {
                toolbar = toolbar.pl(px(5.));
            }
            let mut body = Vec::with_capacity(model.items.len());
            for (index, mut item) in model.items.into_iter().enumerate() {
                if item.quick {
                    let mut button = panel.row(index, item).w(px(button_width));
                    if !first_button && gap >= 3. {
                        button = button.child(
                            div()
                                .absolute()
                                .left(px(-(gap + 1.) * 0.5))
                                .top(px(6.))
                                .bottom(px(6.))
                                .w(px(1.))
                                .bg(rgb(theme.menu_rule)),
                        );
                    }
                    first_button = false;
                    toolbar = toolbar.child(button);
                    continue;
                }
                if item.section {
                    body.push(
                        div()
                            .flex_none()
                            .h(px(1.))
                            .mt(px(rule_above))
                            .mb(px(rule_below))
                            .when(model.style == Style::Context, |rule| rule.mx(px(3.)))
                            .bg(rgb(theme.menu_rule))
                            .into_any_element(),
                    );
                }
                if Some(index) == active {
                    next = item.submenu.take();
                }
                body.push(panel.row(index, item).into_any_element());
            }
            // Keep the quick actions pinned on the side nearest the click,
            // including when app commands arrive after the first frame.
            let mut surface = div()
                .id(("menu-surface", depth))
                .role(Role::Menu)
                .aria_label(model.title.clone())
                .relative()
                .size_full()
                .rounded(px(8.))
                // GPUI paints a container's border after its children. Put
                // the chrome behind the rows so a keyboard focus ring can
                // reach the outer edge without being tinted by that border.
                .p(px(1.))
                .shadow_md()
                .occlude()
                .child(if context {
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(menu::context_edge(theme))
                        .bg(rgb(theme.menu_fill))
                } else {
                    // The edge darkens what is behind the menu, not the menu.
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(menu::edge(theme))
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(px(7.))
                                .bg(rgb(theme.menu_fill)),
                        )
                });
            if docked {
                rows = rows
                    .children(body)
                    .when(!model.toolbar_after, |list| list.pt_0())
                    .when(model.toolbar_after, |list| list.pb_0());
                let list = div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(rows)
                    .when(rail, |list| list.children(scrollbar::thumb(&scroll)));
                // The pinned commands and the body form one wheel target.
                let reach = (px(content) - bounds.size.height).max(px(0.));
                toolbar = toolbar.on_scroll(move |event, window, cx| {
                    let delta = event.delta.pixel_delta(px(20.)).y;
                    if delta == px(0.) {
                        return;
                    }
                    cx.stop_propagation();
                    let y = (scroll.offset().y + delta).clamp(-reach, px(0.));
                    scroll.set_offset(point(px(0.), y));
                    window.refresh();
                });
                surface = surface
                    .flex()
                    .flex_col()
                    .font(crate::text_mode::control_font())
                    .text_color(rgb(theme.text))
                    .text_size(px(MENU_TEXT))
                    .line_height(px(20.));
                surface = if model.toolbar_after {
                    surface
                        .child(list)
                        .child(toolbar.mb(px(pad_below - border)))
                } else {
                    surface
                        .child(toolbar.mt(px(pad_above - border)))
                        .child(list)
                };
            } else {
                rows = if count == 0 {
                    rows.children(body)
                } else if model.toolbar_after {
                    rows.children(body).child(toolbar)
                } else {
                    rows.child(toolbar).children(body)
                };
                surface = surface.child(rows);
                if rail {
                    surface = surface.children(scrollbar::thumb(&scroll));
                }
            }
            let id = if depth == 0 {
                animation.clone()
            } else {
                ElementId::NamedInteger(model.title.clone(), depth as u64)
            };
            let transferred = depth == 0 && projection.as_ref().is_some_and(|p| p.was_inline);
            let surface = if cx.reduce_motion() || transferred {
                surface.into_any_element()
            } else if context {
                surface
                    .with_animation(
                        id,
                        Animation::new(std::time::Duration::from_millis(60))
                            .with_easing(ease_out_quint()),
                        move |element, t| element.opacity(if closing { 1. - t } else { t }),
                    )
                    .into_any_element()
            } else {
                motion::menu_popup(surface, id, closing, model.style == Style::Roomy)
            };
            group = group.child(
                div()
                    .absolute()
                    .top(bounds.top() - root.top())
                    .left(bounds.left() - root.left())
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .child(surface)
                    .child(crate::native_view::cover(("menu-over", depth), 8., true)),
            );
            let (Some(sub), Some(mut at)) = (next, anchor) else {
                break;
            };
            if model_style == Style::Roomy {
                // The rows of the overflow panel end further from its edges, on both sides alike.
                at.origin.x += px(2.);
                at.size.width -= px(4.);
            }
            model = sub;
            model.measure(window);
            let placement = if context {
                Placement::ContextSubmenu
            } else {
                Placement::Submenu
            };
            bounds = position(at, model.dimensions(screen), screen, placement);
            excluded.push(bounds);
            depth += 1;
        }
        drop(session);
        if let Some(p) = projection {
            p.record(root, &excluded, measuring_badges);
            for bounds in excluded.iter_mut().chain(&mut exceptions) {
                bounds.origin -= offset;
            }
        }
        excluded.append(&mut exceptions);
        let root = Bounds::new(root.origin - offset, root.size);
        if !closing {
            let keys = self.clone();
            let action = choose.clone();
            group = group
                .track_focus(focus)
                .on_key_down(move |event, window, cx| {
                    navigate(
                        &keys,
                        front,
                        &routes,
                        bindings.as_ref(),
                        event,
                        &action,
                        window,
                        cx,
                    )
                })
                .on_mouse_down_out(move |event, window, cx| {
                    if !excluded
                        .iter()
                        .any(|bounds| bounds.contains(&event.position))
                    {
                        choose(Err(Dismiss::Outside), window, cx);
                    }
                });
        }
        // GPUI's Anchored rounds to a whole layout point. Leave the rest to
        // the layout, in whole device pixels: every fourth point is one of
        // them at all of Windows' scales.
        // All levels share this origin, including mouse hit testing.
        let anchor = root.origin.map(|at| px((f32::from(at) / 4.).floor() * 4.));
        let remainder = (root.origin - anchor)
            .map(|rest| px(crate::text_mode::laid_out(f32::from(rest), scale)));
        let group = group.left(remainder.x).top(remainder.y);
        deferred(
            anchored()
                .position(anchor)
                .child(crate::text_mode::grayscale_text(group)),
        )
        .with_priority(2)
    }
}
