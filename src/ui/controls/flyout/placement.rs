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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    fn context(quick: usize, groups: &[usize], width: f32) -> Menu<()> {
        let mut rows: Vec<_> = (0..quick)
            .map(|_| Item::action("Cut", ()).quick())
            .collect();
        for (group, &len) in groups.iter().enumerate() {
            for i in 0..len {
                let row = Item::action("Command", ());
                rows.push(if group > 0 && i == 0 {
                    row.section()
                } else {
                    row
                });
            }
        }
        Menu::new("Actions", width, rows).context()
    }

    fn opened(menu: &Menu<()>, x: f32, y: f32) -> (Bounds<Pixels>, bool) {
        let anchor = Bounds::new(point(px(x), px(y)), size(px(0.), px(0.)));
        menu.context_layout(anchor, size(px(1920.), px(1032.)), None, false)
    }

    /// Where Explorer had its flyouts on a screen of 1600 by 952 points: the last place where
    /// each still opened under its control, the next where it did not, and both sides.
    #[test]
    fn flyouts_of_the_frame_turn_over_where_explorers_do() {
        let screen = size(px(1600.), px(952.));
        let at = |anchor: (f32, f32, f32, f32), flyout: (f32, f32), placement| {
            let (x, y, w, h) = anchor;
            let anchor = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
            let origin =
                position(anchor, size(px(flyout.0), px(flyout.1)), screen, placement).origin;
            (f32::from(origin.x), f32::from(origin.y))
        };
        // View, whose button starts a point below the one Explorer measures from.
        let view = (189., 364.);
        let button = |x: f32, y: f32| (x, y + 1., 87., 46.);
        assert_eq!(
            at(button(687.5, 540.), view, Placement::Below),
            (636.5, 592.)
        );
        assert_eq!(
            at(button(687.5, 540.5), view, Placement::Below),
            (636.5, 172.5)
        );
        assert_eq!(
            at(button(1533., 209.), view, Placement::Below),
            (1411., 261.)
        );
        assert_eq!(at(button(-20., 209.), view, Placement::Below), (0., 261.));
        // New starts where its button does.
        assert_eq!(
            at(button(212.5, 610.), (273.5, 294.), Placement::BelowLeft),
            (212.5, 662.)
        );
        // See more ends where its button does, on the screen or not.
        let more = (176., 325.);
        let dots = |x: f32, y: f32| (x, y + 1., 48., 46.);
        assert_eq!(
            at(dots(781.5, 579.), more, Placement::BelowEnd),
            (653.5, 627.)
        );
        assert_eq!(
            at(dots(781.5, 579.5), more, Placement::BelowEnd),
            (653.5, 254.5)
        );
        assert_eq!(
            at(dots(1572., 209.), more, Placement::BelowEnd),
            (1444., 257.)
        );
        assert_eq!(
            at(dots(-20., 209.), more, Placement::BelowEnd),
            (-148., 257.)
        );
        // The parents a trail has no room for, and the same list with more of them than fit
        // over or under it.
        let parents = |y, height| {
            at(
                (471.5, y, 31., 24.),
                (143.5, height),
                Placement::BelowMiddle,
            )
        };
        assert_eq!(parents(514., 414.), (415.25, 542.));
        assert_eq!(parents(514.5, 414.), (415.25, 96.5));
        assert_eq!(parents(112., 758.), (415.25, 140.));
        assert_eq!(parents(172., 758.), (324., 0.));
        assert_eq!(parents(432., 758.), (324., 65.));
        assert_eq!(parents(752., 758.), (324., 194.));
        assert_eq!(parents(864., 758.), (415.25, 102.));
        // A tab's menu goes over the tab as soon as it can.
        let tab = |y| at((210.5, y, 248., 31.), (260., 138.), Placement::Above);
        assert_eq!(tab(138.), (204.5, -4.));
        assert_eq!(tab(137.5), (204.5, 173.5));
        // Show, beside its row, which is as wide as View.
        let show = |x, y| at((x, y, 189., 32.), (216.5, 172.), Placement::Submenu);
        assert_eq!(show(636.5, 590.), (820.5, 590.));
        assert_eq!(show(636.5, 862.), (820.5, 722.));
        assert_eq!(show(1195.5, 590.), (1379.5, 590.));
        assert_eq!(show(1196., 590.), (984.5, 590.));
        // Suggestions stay with their field.
        assert_eq!(
            at((1408.5, 860., 476., 32.), (476., 378.), Placement::Attached),
            (1408.5, 892.)
        );
    }

    #[test]
    fn strip_and_body_match_explorer_at_direction_changes() {
        // Real 96-DPI positions immediately either side of each transition.
        let cloud = context(4, &[8, 2, 3, 1], 328.5).reserve_for_placement(1, 0);
        for (click, origin, above) in [
            (5., 5., false),
            (313., 313., false),
            (314., 313., false),
            (658., 313., false),
            (659., 177., true),
            (972., 490., true),
            (973., 431., true),
            (1031., 489., true),
        ] {
            let (rect, flipped) = opened(&cloud, 315., click);
            assert_eq!(
                (rect.top(), flipped),
                (px(origin), above),
                "click at {click}"
            );
            assert_eq!(rect.size.height, px(542.));
        }
        let folder = context(4, &[8, 3, 1], 316.5).reserve_for_placement(1, 0);
        let office = context(5, &[9, 3, 1], 328.);
        let text = context(5, &[8, 3, 1], 328.);
        for (model, last_down, first_up, body) in [
            (&folder, 400., 572., 409.),
            (&office, 400., 572., 441.),
            (&text, 439., 533., 409.),
        ] {
            assert_eq!(opened(model, 621., first_up - 1.).0.top(), px(last_down));
            assert_eq!(opened(model, 621., first_up).0.top(), px(first_up - body));
        }
        let empty = context(0, &[3, 3, 1, 1], 268.);
        for (y, top) in [
            (0., 2.),
            (644., 646.),
            (645., 354.),
            (984., 693.),
            (985., 646.),
        ] {
            assert_eq!(opened(&empty, 621., y).0.top(), px(top));
        }
    }

    #[test]
    fn pending_sections_use_the_final_origin_at_multiple_work_area_heights() {
        let first = context(4, &[8, 1], 328.5)
            .reserve_for_placement(1, 0)
            .pending_rows(2, 1)
            .pending_rows(3, 1);
        let last = context(4, &[8, 2, 3, 1], 328.5).reserve_for_placement(1, 0);
        let anchor = Bounds::new(point(px(492.), px(180.)), size(px(0.), px(0.)));
        for (height, top) in [(563., 15.), (695., 147.), (815., 96.), (1032., 180.)] {
            let screen = size(px(1200.), px(height));
            let rect = |menu: &Menu<()>| menu.context_layout(anchor, screen, None, false).0;
            assert_eq!(rect(&first).top(), px(top));
            assert_eq!(rect(&last).top(), px(top));
            assert!(rect(&first).size.height < rect(&last).size.height);
        }
    }

    #[test]
    fn whole_work_area_is_available_without_drawing_the_estimated_slots() {
        let menu = context(4, &[8, 3, 1], 328.5).reserve_for_placement(3, 1);
        let (beside, _) = opened(&menu, 1591., 500.);
        assert_eq!(beside.origin, point(px(1591.), px(313.)));
        assert_eq!(beside.size.height, px(469.));
        assert_eq!(opened(&menu, 1592., 500.).0.right(), px(1592.));
        assert_eq!(opened(&menu, 0., 0.).0.origin, point(px(0.), px(0.)));
        assert_eq!(opened(&menu, 1919., 1031.).0.bottom(), px(1031.));
    }
}
