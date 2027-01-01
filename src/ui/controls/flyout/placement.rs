//! Position the root against the monitor's work area. Commands, keyboard
//! hints and cascades can extend past the owner without changing its size.
use super::{
    Bounds, EDGE, Item, Menu, OVERLAP, Pixels, Placement, Session, Size, Style, TOOLBAR, point, px,
};

/// How a flyout hangs from its control. WinUI tries under it, over it, then beside it.
struct Hang {
    /// From the control to the flyout under it, and to the one over it.
    under: f32,
    over: f32,
    /// What the flyout must have under it, besides its own height, to go there.
    spare: f32,
    align: Align,
    /// Whether it moves sideways to stay on the screen.
    kept: bool,
    over_first: bool,
}

#[derive(Clone, Copy)]
enum Align {
    Start,
    Middle,
    End,
}

impl Hang {
    /// From an anchor that is as tall as the control Explorer has there.
    const fn list(align: Align) -> Self {
        Self {
            under: 4.,
            over: 4.,
            spare: 0.,
            align,
            kept: true,
            over_first: false,
        }
    }

    /// A command's button starts a point below the control that Explorer measures from.
    const fn command(align: Align) -> Self {
        Self {
            under: 5.,
            over: 5.,
            spare: 1.,
            ..Self::list(align)
        }
    }

    fn of(placement: Placement) -> Option<Self> {
        Some(match placement {
            Placement::Below => Self::command(Align::Middle),
            Placement::BelowLeft => Self::command(Align::Start),
            Placement::BelowEnd => Self {
                under: 1.,
                over: 1.,
                spare: 1.,
                kept: false,
                ..Self::list(Align::End)
            },
            Placement::BelowStart => Self::list(Align::Start),
            Placement::BelowMiddle => Self::list(Align::Middle),
            Placement::Above => Self {
                under: 5.,
                over_first: true,
                ..Self::list(Align::Middle)
            },
            Placement::Attached
            | Placement::Submenu
            | Placement::ContextSubmenu
            | Placement::Context => return None,
        })
    }

    fn place(
        &self,
        anchor: Bounds<Pixels>,
        size: Size<Pixels>,
        screen: Size<Pixels>,
    ) -> gpui::Point<Pixels> {
        let under = anchor.bottom() + px(self.spare) + size.height <= screen.height;
        let over = anchor.top() - px(self.spare) - size.height >= px(0.);
        let below = anchor.bottom() + px(self.under);
        let above = anchor.top() - px(self.over) - size.height;
        let top = match (under, over) {
            (true, false) => below,
            (false, true) => above,
            (true, true) if self.over_first => above,
            (true, true) => below,
            (false, false) => {
                let left = anchor.left() - px(self.over) - size.width;
                let x = if left >= px(0.) {
                    left
                } else {
                    anchor.right() + px(self.under)
                };
                let y = anchor.center().y - size.height * 0.5;
                return point(
                    keep(x, size.width, screen.width),
                    keep(y, size.height, screen.height),
                );
            }
        };
        let x = match self.align {
            Align::Start => anchor.left(),
            Align::Middle => anchor.center().x - size.width * 0.5,
            Align::End => anchor.right() - size.width,
        };
        let x = if self.kept {
            keep(x, size.width, screen.width)
        } else {
            x
        };
        point(x, top)
    }
}

/// As near to where it would be as the screen lets it.
fn keep(preferred: Pixels, length: Pixels, screen: Pixels) -> Pixels {
    preferred.min(screen - length).max(px(0.))
}

/// A submenu lies over the inset of its parent's rows, and ends this far from the screen's edge.
const NESTED: f32 = 5.;
const NESTED_EDGE: f32 = 4.;

fn fit_axis(preferred: Pixels, length: Pixels, viewport: Pixels) -> Pixels {
    let room = (viewport - length).max(px(0.));
    let edge = (room * 0.5).min(px(EDGE));
    preferred.clamp(edge, room - edge)
}

pub(super) fn position(
    anchor: Bounds<Pixels>,
    size: Size<Pixels>,
    screen: Size<Pixels>,
    placement: Placement,
) -> Bounds<Pixels> {
    if let Some(hang) = Hang::of(placement) {
        return Bounds::new(hang.place(anchor, size, screen), size);
    }
    let side = |overlap: Pixels, edge: Pixels| {
        let right = anchor.right() - overlap;
        let left = anchor.left() + overlap - size.width;
        if right + size.width <= screen.width - edge
            || left < edge && screen.width - anchor.right() >= anchor.left()
        {
            right
        } else {
            left
        }
    };
    let edge = px(EDGE);
    let (x, y) = match placement {
        // What a field suggests stays with the field, on the screen or not.
        Placement::Attached => return Bounds::new(point(anchor.left(), anchor.bottom()), size),
        Placement::Submenu => {
            let x = side(px(NESTED), px(NESTED_EDGE));
            // Both start at the top of the row that opened it, or else end at its foot.
            let y = if anchor.top() + size.height + px(NESTED_EDGE) <= screen.height {
                anchor.top()
            } else {
                anchor.bottom() - size.height
            };
            return Bounds::new(
                point(
                    keep(x, size.width, screen.width),
                    keep(y, size.height, screen.height),
                ),
                size,
            );
        }
        Placement::ContextSubmenu => (side(px(OVERLAP), edge), anchor.top()),
        _ => (side(px(0.), edge), anchor.bottom()),
    };
    Bounds::new(
        point(
            fit_axis(x, size.width, screen.width),
            fit_axis(y, size.height, screen.height),
        ),
        size,
    )
}

/// Explorer places the command strip at the pointer, then chooses a side
/// for the list using a roomier measure than the compact rows it paints.
/// Only this estimate uses the 39-DIP pitch measured at direction changes.
/// It must never enlarge the hit region or create a scrolling viewport.
const MEASURED_ROW: f32 = 39.;
const STRIP: f32 = TOOLBAR + 1.;
const EMPTY_STRIP: f32 = 48.;
const BACKGROUND_GAP: f32 = 2.;

impl<A> Menu<A> {
    /// Include slots known to the Shell before it filters or resolves
    /// commands. No disabled placeholders appear while we wait for them.
    pub(crate) fn reserve_for_placement(mut self, rows: usize, sections: usize) -> Self {
        self.reserved += rows as f32 * MEASURED_ROW + sections as f32 * self.rule();
        self
    }

    /// Extensions and sync providers may also change the compact height.
    /// On small screens reserve their painted height for positioning only.
    pub(crate) fn pending_rows(mut self, rows: usize, sections: usize) -> Self {
        self.pending_height += rows as f32 * self.pitch() + sections as f32 * self.rule();
        self.reserve_for_placement(rows, sections)
    }

    fn context_layout(
        &self,
        trigger: Bounds<Pixels>,
        screen: Size<Pixels>,
        previous: Option<ContextFrame>,
        targeted: bool,
    ) -> (Bounds<Pixels>, bool) {
        let dimensions = self.dimensions(screen);
        let (above, below) = self.pads();
        let mut measure = MEASURED_ROW + above + below + self.reserved;
        let mut quick = false;
        for item in &self.items {
            if item.quick {
                quick = true;
            } else {
                measure += MEASURED_ROW + if item.section { self.rule() } else { 0. };
            }
        }
        let snap = |v: Pixels| px((f32::from(v) * self.scale).round() / self.scale);
        let measured = snap(px(measure));
        let strip = snap(px(if quick { STRIP } else { EMPTY_STRIP }));
        let gap = if quick {
            strip
        } else {
            snap(px(BACKGROUND_GAP))
        };
        let height = screen.height;
        let keep = previous.filter(|_| targeted);
        let extent = snap(dimensions.width);
        let x = if snap(trigger.right()) + extent <= screen.width {
            trigger.right()
        } else {
            trigger.left() - dimensions.width
        };
        let x = x.clamp(px(0.), (screen.width - dimensions.width).max(px(0.)));
        let (top, above) = if measured + gap <= height {
            let anchor = if snap(trigger.bottom()) + strip > height {
                trigger.top() - strip
            } else {
                trigger.bottom()
            };
            let limit = height - gap - measured;
            let above = keep.map_or(anchor > limit && anchor >= measured, |old| {
                old.toolbar_after
            });
            let top = if above {
                anchor - dimensions.height + if quick { strip } else { px(0.) }
            } else {
                anchor.min(limit) + if quick { px(0.) } else { gap }
            };
            (top.clamp(px(0.), height - dimensions.height), above)
        } else {
            // On short displays the estimate may exceed the entire work
            // area while every real command still fits. Use every available
            // pixel and keep the opening direction across late insertions.
            let pending = (dimensions.height + px(self.pending_height)).min(height);
            let above = previous.map_or_else(
                || {
                    trigger.bottom() + pending + px(EDGE) > height
                        && trigger.top() > height - trigger.bottom()
                },
                |old| old.toolbar_after,
            );
            let proposed = if above {
                trigger.top() - pending
            } else {
                trigger.bottom()
            };
            let top = fit_axis(proposed, pending, height);
            (
                if above {
                    top + pending - dimensions.height
                } else {
                    top
                },
                above,
            )
        };
        let x = if self.clipped(height) {
            fit_axis(x, dimensions.width, screen.width)
        } else {
            x
        };
        (Bounds::new(point(x, top), dimensions), above)
    }
}

/// The previous painted frame constrains a menu that is already in use.
#[derive(Clone, Copy)]
pub(super) struct ContextFrame {
    trigger: Bounds<Pixels>,
    screen: Size<Pixels>,
    bounds: Bounds<Pixels>,
    toolbar_after: bool,
}

impl Session {
    // Preserve an already targeted command if a new action becomes available
    // above it. New actions can still appear immediately after that prefix.
    pub(super) fn protect_target<A>(&mut self, items: &mut [Item<A>]) {
        if let Some(previous) = self.labels.first()
            && let Some(index) = self
                .path
                .first()
                .copied()
                .or_else(|| self.hover.filter(|(d, _)| *d == 0).map(|(_, i)| i))
            && let Some(prefix) = previous.get(..=index)
            && prefix.len() > self.fixed_prefix.len()
            && items
                .iter()
                .take(prefix.len())
                .map(|i| &i.label)
                .ne(prefix.iter())
            && items.iter().any(|i| i.label == prefix[index] && !i.quick)
        {
            self.fixed_prefix = prefix.to_vec();
        }
        for (to, name) in self.fixed_prefix.iter().enumerate() {
            let Some(slice) = items.get_mut(to..) else {
                break;
            };
            let Some(from) = slice.iter().position(|item| item.label == *name) else {
                break;
            };
            if from != 0 {
                slice[..=from].rotate_right(1);
            }
        }
    }

    pub(super) fn root<A>(
        &mut self,
        menu: &mut Menu<A>,
        trigger: Bounds<Pixels>,
        screen: Size<Pixels>,
        placement: Placement,
        pointer_y: Pixels,
    ) -> Bounds<Pixels> {
        if !matches!(placement, Placement::Context) || menu.style != Style::Context {
            return position(trigger, menu.dimensions(screen), screen, placement);
        }
        let previous = self
            .frame
            .filter(|f| f.trigger == trigger && f.screen == screen);
        let targeted = !self.path.is_empty()
            || self.hover.is_some()
            || self.keyboard && self.access.is_none() && self.cursor.is_some();
        let (mut bounds, above) = menu.context_layout(trigger, screen, previous, targeted);
        menu.toolbar_after = above;
        menu.items.sort_by_key(|item| item.quick == above);
        if previous.is_some() {
            self.protect_target(&mut menu.items);
        }
        if let Some(frame) = previous {
            // Do not slide a command out from under an active pointer or a
            // cascade. Release the restriction as soon as that target goes away.
            if let Some(index) = self
                .path
                .first()
                .copied()
                .or_else(|| self.hover.filter(|(d, _)| *d == 0).map(|(_, i)| i))
                && let Some(item) = menu.items.get(index)
            {
                let old = frame.bounds;
                if menu.toolbar_after && item.quick {
                    bounds.size = menu.fit(screen.width, old.bottom(), EDGE);
                    bounds.origin.y = old.bottom() - bounds.size.height;
                } else {
                    let mut top = old.top();
                    // A late command may need a few pixels above the trigger.
                    // The pointer constrains the row's hit area, not the
                    // entire window. Intersect that area with all origins that
                    // fit the full menu. Keep an open cascade or a scrolled
                    // viewport stationary, as moving either changes its target.
                    if !item.quick
                        && self.path.is_empty()
                        && menu.clipped(screen.height - top)
                        && !menu.clipped(bounds.size.height)
                        && self.scrolls.first().is_none_or(|s| s.offset().y == px(0.))
                        && self.labels.first().and_then(|labels| labels.get(index))
                            == Some(&item.label)
                        && let Some((start, end)) = menu.positions().nth(index)
                    {
                        let guard = px(1. / menu.scale);
                        let lowest =
                            (pointer_y - px(start) - guard).min(screen.height - bounds.size.height);
                        let highest = (pointer_y - px(end) + guard).max(px(0.));
                        if highest <= lowest {
                            // Once a user has aimed at a row, only move as
                            // far as its real contents require. The Shell's
                            // larger estimate is for the initial placement.
                            top = fit_axis(old.top(), bounds.size.height, screen.height)
                                .clamp(highest, lowest);
                        }
                    }
                    bounds.size = menu.fit(screen.width, screen.height - top, EDGE);
                    bounds.origin.y = top;
                }
                bounds.origin.x = old.left();
                bounds.size.width = bounds.size.width.min(screen.width - old.left());
            }
        }
        self.frame = Some(ContextFrame {
            trigger,
            screen,
            bounds,
            toolbar_after: menu.toolbar_after,
        });
        bounds
    }
}
