//! Where a window opens. As in File Explorer that is where one was last moved or sized to,
//! maximized if the last one closed was, and beside a window that is already there.
use gpui::{App, Bounds, Pixels, PlatformDisplay, Point, Window, WindowBounds, point, px, size};
use std::{fmt, rc::Rc, str::FromStr};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Placement {
    /// The lasting id of the monitor. The bounds are in its logical pixels.
    display: String,
    /// The client area, while the window is neither maximized nor minimized.
    bounds: Bounds<Pixels>,
    maximized: bool,
}

impl Placement {
    pub(super) fn of(window: &Window, cx: &App) -> Option<Self> {
        let bounds = window.window_bounds();
        Self::new(
            window.display(cx)?.uuid().ok()?.to_string(),
            bounds.get_bounds(),
            matches!(bounds, WindowBounds::Maximized(_)),
        )
    }

    /// None without a size, as for a window that Windows has already destroyed.
    fn new(display: String, bounds: Bounds<Pixels>, maximized: bool) -> Option<Self> {
        (bounds.size.width > px(0.) && bounds.size.height > px(0.)).then_some(Self {
            display,
            bounds,
            maximized,
        })
    }

    /// The place to remember once a window went from `before` to `self`, if it was moved or sized.
    /// Whether it is maximized counts only when it closes.
    pub(super) fn moved(&self, before: &Self, saved: Option<&Self>) -> Option<Self> {
        (self.bounds != before.bounds || self.display != before.display).then(|| Self {
            maximized: saved.is_some_and(|saved| saved.maximized),
            ..self.clone()
        })
    }

    /// The place to remember once a window closed at `self`, if that changes it.
    pub(super) fn closed(&self, saved: Option<&Self>) -> Option<Self> {
        let known = saved.is_some_and(|saved| saved.maximized);
        (self.maximized != known).then(|| Self {
            maximized: self.maximized,
            ..saved.unwrap_or(self).clone()
        })
    }

    /// The monitor it was on, if that is connected.
    pub(super) fn display(&self, cx: &App) -> Option<Rc<dyn PlatformDisplay>> {
        cx.displays().into_iter().find(|display| {
            display
                .uuid()
                .is_ok_and(|id| id.to_string() == self.display)
        })
    }

    /// Where to open in this work area, with `open` the places of the windows there are.
    pub(super) fn restored<'a>(
        &self,
        area: Bounds<Pixels>,
        open: impl Iterator<Item = &'a Self> + Clone,
    ) -> WindowBounds {
        let dimensions = self.bounds.size.min(&area.size);
        let last = area.origin + corner(area.size - dimensions);
        let mut origin = self.bounds.origin.min(&last).max(&area.origin);
        // Each window can be in the way once.
        for _ in open.clone() {
            if !open.clone().any(|other| other.bounds.origin == origin) {
                break;
            }
            origin = staggered(origin, area.origin, last);
        }
        let bounds = Bounds::new(origin, dimensions);
        if self.maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }
    }
}

impl fmt::Display for Placement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Bounds { origin, size } = self.bounds;
        let [x, y, width, height] = [origin.x, origin.y, size.width, size.height].map(f32::from);
        write!(
            f,
            "{} {x} {y} {width} {height} {}",
            self.display, self.maximized
        )
    }
}

impl FromStr for Placement {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let parts: Vec<_> = text.split(' ').collect();
        let [display, x, y, width, height, maximized] = parts[..] else {
            return Err(());
        };
        let length = |text: &str| {
            let value = text.parse::<f32>().ok().filter(|value| value.is_finite());
            value.map(px).ok_or(())
        };
        let bounds = Bounds::new(
            point(length(x)?, length(y)?),
            size(length(width)?, length(height)?),
        );
        let maximized = maximized.parse().map_err(|_| ())?;
        Self::new(display.into(), bounds, maximized).ok_or(())
    }
}

fn corner(size: gpui::Size<Pixels>) -> Point<Pixels> {
    point(size.width, size.height)
}

/// Lower to the right, or from the first place again where there is no room.
fn staggered(from: Point<Pixels>, first: Point<Pixels>, last: Point<Pixels>) -> Point<Pixels> {
    let step = |from: Pixels, first: Pixels, last: Pixels| {
        let next = from + px(24.);
        if next > last { first } else { next.max(first) }
    };
    point(step(from.x, first.x, last.x), step(from.y, first.y, last.y))
}

// GPUI takes client sizes. Keep the frame inside the monitor work area even
// when scaling leaves less than the usual 1213 × 726.5 logical pixels.
pub(super) fn initial_bounds(
    work_area: Bounds<Pixels>,
    source: Option<Bounds<Pixels>>,
) -> Bounds<Pixels> {
    let preferred = source.map_or(size(px(1213.), px(726.5)), |bounds| bounds.size);
    let available = size(
        (work_area.size.width - px(24.)).max(px(1.)),
        (work_area.size.height - px(16.)).max(px(1.)),
    );
    let dimensions = preferred.min(&available);
    let first = work_area.origin + point(px(12.), px(8.));
    let room = corner(available - dimensions);
    let origin = source.map_or_else(
        || first + room * 0.5,
        |source| staggered(source.origin, first, first + room),
    );
    Bounds::new(origin, dimensions)
}
