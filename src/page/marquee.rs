//! Measure the cells GPUI actually painted. Home combines a wrapping grid with
//! full-width rows, Gallery packs different numbers of images into each line and
//! the Recycle Bin virtualizes a scrolling table. Keep just the current viewport
//! plus the cells visited during a drag, in content coordinates.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    time::Duration,
};

use gpui::{
    AnyElement, Bounds, ContentMask, Context, DispatchPhase, HitboxBehavior, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, Styled,
    canvas, point, px, size,
};

use super::items::{Collection, Selection};
use crate::{
    folder_views::{self, FolderView},
    marquee::{band_quad, scroll_step},
};

#[derive(Clone, Copy)]
struct Cell {
    index: Option<usize>,
    bounds: Bounds<Pixels>,
}

#[derive(Default)]
struct Geometry {
    painting: Vec<Cell>,
    visible: Vec<Cell>,
    band: Option<Band>,
}

#[derive(Clone, Default)]
pub(crate) struct Surface(Rc<RefCell<Geometry>>);

struct Band {
    press: Point<Pixels>,
    origin: Point<Pixels>,
    pointer: Point<Pixels>,
    started: bool,
    mode: crate::selection::BandMode,
    initial: Selection,
    visited: BTreeMap<usize, Bounds<Pixels>>,
    scrolling: bool,
}

fn rect(a: Point<Pixels>, b: Point<Pixels>) -> Bounds<Pixels> {
    Bounds::new(
        point(a.x.min(b.x), a.y.min(b.y)),
        size((b.x - a.x).abs().max(px(1.)), (b.y - a.y).abs().max(px(1.))),
    )
}

impl Band {
    fn select(&self, offset: Point<Pixels>, selection: &mut Selection) {
        let pointer = self.pointer - offset;
        let bounds = rect(self.origin, pointer);
        let touched: BTreeSet<usize> = self
            .visited
            .iter()
            .filter_map(|(&i, cell)| cell.intersects(&bounds).then_some(i))
            .collect();
        selection.invalidate();
        let (selected, anchor) = self.mode.combine(&self.initial.selected, touched);
        selection.selected = selected.into();
        selection.anchor = anchor;
        // A press in a row sets focus on that row. A band beginning
        // between items leaves keyboard navigation where it started.
    }

    fn remember(&mut self, cells: &[Cell], offset: Point<Pixels>) {
        for &Cell { index, bounds } in cells {
            let Some(index) = index else {
                continue;
            };
            self.visited
                .insert(index, Bounds::new(bounds.origin - offset, bounds.size));
        }
    }
}

impl Surface {
    /// Controls within the scroll area are measured with no item index. Dragging a
    /// tab or column heading must never start selection underneath that control.
    pub(crate) fn measure(&self, index: Option<usize>) -> AnyElement {
        let geometry = self.0.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, _, _| {
                geometry.borrow_mut().painting.push(Cell { index, bounds });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    pub(super) fn anchor(&self, index: usize) -> Option<Point<Pixels>> {
        let geometry = self.0.borrow();
        let bounds = geometry
            .visible
            .iter()
            .find(|cell| cell.index == Some(index))?
            .bounds;
        Some(point(
            bounds.left() + px(24.).min(bounds.size.width * 0.5),
            bounds.top() + bounds.size.height * 0.5,
        ))
    }

    pub(super) fn cancel(&self) -> Option<Selection> {
        self.0.borrow_mut().band.take().map(|band| band.initial)
    }

    pub(crate) fn layer<P: Collection>(
        &self,
        scroll: &ScrollHandle,
        height: Option<f32>,
        cx: &Context<P>,
    ) -> AnyElement {
        let surface = self.clone();
        let scroll = scroll.clone();
        let page = cx.weak_entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let edge = crate::dragdrop::edge_scroll(page.entity_id(), &scroll, false, height);
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        edge(event, window, cx);
                    }
                });
                {
                    let offset = scroll.offset();
                    let mut geometry = surface.0.borrow_mut();
                    let Geometry {
                        painting,
                        visible,
                        band,
                    } = &mut *geometry;
                    std::mem::swap(painting, visible);
                    painting.clear();
                    visible.retain(|cell| cell.bounds.intersects(&bounds));
                    if let Some(band) = band {
                        band.remember(visible, offset);
                        if band.started {
                            let rect = rect(band.origin + offset, band.pointer);
                            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                                window.paint_quad(band_quad(rect, window));
                            });
                        }
                    }
                }
                {
                    let (page, scroll, surface) = (page.clone(), scroll.clone(), surface.clone());
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble
                            || event.button != MouseButton::Left
                            || !hitbox.is_hovered_at(event.position, window)
                        {
                            return;
                        }
                        let Some(page) = page.upgrade() else {
                            return;
                        };
                        let page = page.read(cx);
                        let mut geometry = surface.0.borrow_mut();
                        geometry.band = None;
                        if let Some(cell) = geometry
                            .visible
                            .iter()
                            .find(|cell| cell.bounds.contains(&event.position))
                        {
                            let Some(index) = cell.index.filter(|&i| i < page.len()) else {
                                return;
                            };
                            // A Details click anywhere selects the row. A drag starting
                            // past the actual icon and filename starts a band.
                            if !matches!(page.items().mode, FolderView::Details | FolderView::List)
                                || f32::from(event.position.x - cell.bounds.left())
                                    < 30. + folder_views::text_width(page.label(index), window)
                            {
                                return;
                            }
                        }
                        let offset = scroll.offset();
                        let mut band = Band {
                            press: event.position,
                            origin: event.position - offset,
                            pointer: event.position,
                            started: false,
                            mode: crate::selection::BandMode::new(
                                event.modifiers.control,
                                event.modifiers.shift,
                            ),
                            initial: page.items().selection.clone(),
                            visited: BTreeMap::new(),
                            scrolling: false,
                        };
                        band.remember(&geometry.visible, offset);
                        geometry.band = Some(band);
                    });
                }
                {
                    let (page, scroll, surface) = (page.clone(), scroll.clone(), surface.clone());
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let Some(mut band) = surface.0.borrow_mut().band.take() else {
                            return;
                        };
                        if event.pressed_button != Some(MouseButton::Left) {
                            window.refresh();
                            return;
                        }
                        band.pointer = event.position;
                        if !band.started && (band.pointer - band.press).magnitude() <= 2. {
                            surface.0.borrow_mut().band = Some(band);
                            return;
                        }
                        cx.stop_propagation();
                        let _ = page.update(cx, |page, cx| {
                            if !band.started {
                                page.items_mut().reset_input();
                                page.items().focus.focus(window, cx);
                                band.started = true;
                            }
                            band.select(scroll.offset(), &mut page.items_mut().selection);
                            if !band.scrolling && scroll_step(band.pointer, scroll.bounds()) != 0. {
                                band.scrolling = true;
                                autoscroll(scroll.clone(), height, cx);
                            }
                            surface.0.borrow_mut().band = Some(band);
                            page.changed(cx);
                        });
                    });
                }
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                        return;
                    }
                    let Some(mut band) = surface.0.borrow_mut().band.take() else {
                        return;
                    };
                    if !band.started {
                        return;
                    }
                    cx.stop_propagation();
                    band.pointer = event.position;
                    let _ = page.update(cx, |page, cx| {
                        band.select(scroll.offset(), &mut page.items_mut().selection);
                        page.changed(cx);
                    });
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
}

fn autoscroll<P: Collection>(scroll: ScrollHandle, height: Option<f32>, cx: &mut Context<P>) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let moving = this
                .update(cx, |page, cx| {
                    let surface = page.items().surface.clone();
                    let mut geometry = surface.0.borrow_mut();
                    let Some(band) = geometry.band.as_mut().filter(|b| b.started && b.scrolling)
                    else {
                        return false;
                    };
                    let offset = scroll.offset();
                    let bounds = scroll.bounds();
                    let step = scroll_step(band.pointer, bounds);
                    let reach = height
                        .map(|height| (px(height) - bounds.size.height).max(px(0.)))
                        .unwrap_or_else(|| scroll.max_offset().y);
                    let next = (offset.y - px(step)).clamp(-reach, px(0.));
                    if next == offset.y || step == 0. {
                        band.scrolling = false;
                        return false;
                    }
                    let offset = point(offset.x, next);
                    scroll.set_offset(offset);
                    band.select(offset, &mut page.items_mut().selection);
                    drop(geometry);
                    page.changed(cx);
                    true
                })
                .unwrap_or(false);
            if !moving {
                break;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_uses_the_starting_set_and_keeps_scrolled_rows() {
        let origin = point(px(0.), px(0.));
        let mut band = Band {
            press: origin,
            origin,
            pointer: point(px(40.), px(20.)),
            started: true,
            mode: crate::selection::BandMode::Toggle,
            initial: Selection::default(),
            visited: BTreeMap::new(),
            scrolling: false,
        };
        band.initial.selected.insert(1);
        let cell = |index| Cell {
            index: Some(index),
            bounds: Bounds::new(point(px(10.), px(10.)), size(px(20.), px(20.))),
        };
        band.remember(&[cell(0)], origin);
        let mut current = Selection::default();
        band.select(origin, &mut current);
        assert_eq!(*current.selected, BTreeSet::from([0, 1]));
        let offset = point(px(0.), px(-32.));
        band.remember(&[cell(1)], offset);
        band.select(offset, &mut current);
        assert_eq!(*current.selected, BTreeSet::from([0]));
        band.select(origin, &mut current);
        assert_eq!(*current.selected, BTreeSet::from([0, 1]));
    }
}
