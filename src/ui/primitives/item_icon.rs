//! A single, fixed-size slot for a file image, with an optional lower-left
//! badge. Dimming the slot keeps the label and selection at full contrast.
use gpui::{AnyElement, IntoElement, ParentElement, RenderImage, Styled, div, img, px};
use std::sync::Arc;

pub(crate) fn item_icon(
    image: Option<Arc<RenderImage>>,
    badge: Option<Arc<RenderImage>>,
    edge: f32,
    scale: f32,
    dimmed: bool,
) -> AnyElement {
    let Some(image) = image else {
        return div().size(px(edge)).flex_none().into_any_element();
    };
    let size = image.size(0);
    let height = if size.height < size.width {
        size.height.0 as f32 / scale
    } else {
        edge
    };
    let slot = || div().w(px(edge)).h(px(height)).flex_none();
    let glyph = img(image).w(px(edge)).h(px(height)).flex_none();
    if badge.is_none() && !dimmed {
        return glyph.into_any_element();
    }
    let mut cell = slot().relative().child(glyph);
    if let Some(badge) = badge {
        let side = px((badge.size(0).width.0 as f32 / scale).min(edge));
        cell = cell.child(img(badge).size(side).absolute().left_0().bottom_0());
    }
    if dimmed {
        cell = cell.opacity(0.5);
    }
    cell.into_any_element()
}
