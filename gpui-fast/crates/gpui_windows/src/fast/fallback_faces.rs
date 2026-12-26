//! Fonts for the faces DirectWrite substitutes while it lays out a line.
//!
//! A glyph id means something only in the face it was shaped with. Upstream
//! turned a substituted face into its family name, weight and style, and opened
//! a font by those. For semibold Chinese that can be another file, since a face
//! may carry its weight as a simulation, or another member of the family may be
//! nearer to it. Upstream also remembered the face by its address without
//! keeping it, and DirectWrite makes such faces anew: a later face at the same
//! address was drawn with the first one's font. Either way other characters
//! appear. Here the very face that shaped the text is kept as the font.

use anyhow::Result;
use gpui::FontId;
use windows::{
    Win32::Graphics::DirectWrite::{IDWriteFontFace3, IDWriteFontFace5},
    core::{HSTRING, Interface},
};

use crate::direct_write::{DirectWriteComponents, DirectWriteState, FontInfo};

/// The font that draws with exactly `face`, opened now if there is none yet.
pub(crate) fn font_for_face(
    state: &mut DirectWriteState,
    components: &DirectWriteComponents,
    face: &IDWriteFontFace3,
    family: HSTRING,
) -> Result<FontId> {
    if let Some(index) = state
        .fonts()
        .iter()
        .position(|info| same(&info.font_face, face))
    {
        return Ok(FontId(index));
    }
    let info = FontInfo {
        font_family_h: family,
        font_face: face.clone(),
        features: unsafe { components.factory.CreateTypography()? },
        fallbacks: None,
        font_collection: state.system_font_collection.clone(),
    };
    Ok(state.push(info))
}

/// Whether two faces are one: the file, the member of it, the values of its
/// axes and the simulations.
fn same(a: &IDWriteFontFace3, b: &IDWriteFontFace3) -> bool {
    if a == b {
        return true;
    }
    unsafe {
        if a.GetIndex() != b.GetIndex()
            || a.GetSimulations() != b.GetSimulations()
            || a.GetGlyphCount() != b.GetGlyphCount()
        {
            return false;
        }
        match (a.cast::<IDWriteFontFace5>(), b.cast::<IDWriteFontFace5>()) {
            (Ok(a), Ok(b)) => a.Equals(&b).as_bool(),
            _ => match (a.GetFontFaceReference(), b.GetFontFaceReference()) {
                (Ok(a), Ok(b)) => a.Equals(&b).as_bool(),
                _ => false,
            },
        }
    }
}
