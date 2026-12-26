//! Optical sizes for variable fonts, as XAML draws them.
//!
//! Windows 11's interface font carries an optical size axis, and every XAML
//! control asks DirectWrite to follow it: a 12-point label is drawn at the axis
//! value for 9 typographic points, which is slightly wider and sturdier than
//! the family's Text instance. A font whose features hold `opsz` = 1 is laid
//! out that way here. DirectWrite only varies the axis for a typographic
//! family, so the layout names that family instead of the instance's own, and
//! the varied faces it hands back get a `FontId` each, held for reuse.

use anyhow::Result;
use collections::HashMap;
use gpui::{Font, FontId, FontRun, Pixels};
use smallvec::SmallVec;
use windows::{
    Win32::Graphics::DirectWrite::{
        DWRITE_AUTOMATIC_FONT_AXES_OPTICAL_SIZE, DWRITE_FONT_AXIS_TAG, DWRITE_FONT_AXIS_VALUE,
        DWRITE_FONT_FAMILY_MODEL_TYPOGRAPHIC,
        DWRITE_INFORMATIONAL_STRING_TYPOGRAPHIC_FAMILY_NAMES, DWRITE_TEXT_RANGE, IDWriteFactory6,
        IDWriteFontCollection2, IDWriteFontFace3, IDWriteFontFace5, IDWriteTextFormat1,
        IDWriteTextLayout, IDWriteTextLayout4,
    },
    core::{HSTRING, Interface},
};

use crate::direct_write::{DirectWriteComponents, DirectWriteState, FontInfo};

const OPTICAL_SIZE: DWRITE_FONT_AXIS_TAG = DWRITE_FONT_AXIS_TAG(u32::from_le_bytes(*b"opsz"));
const WEIGHT: DWRITE_FONT_AXIS_TAG = DWRITE_FONT_AXIS_TAG(u32::from_le_bytes(*b"wght"));

struct Family {
    name: HSTRING,
    collection: IDWriteFontCollection2,
    weight: DWRITE_FONT_AXIS_VALUE,
    glyphs: u16,
}

#[derive(Default)]
pub(crate) struct OpticalFonts {
    families: HashMap<FontId, Family>,
    /// The faces DirectWrite varied for a font, by the bits of their axis value.
    faces: HashMap<(FontId, u32), FontId>,
    /// The optical fonts in the line being laid out.
    line: SmallVec<[FontId; 2]>,
}

/// Notes a newly opened font that asks for its optical size.
pub(crate) fn opened(
    state: &mut DirectWriteState,
    components: &DirectWriteComponents,
    font: &Font,
    id: FontId,
) {
    let asked = font
        .features
        .tag_value_list()
        .iter()
        .any(|(tag, value)| tag == "opsz" && *value != 0);
    if asked && let Some(family) = family(state.info(id), components) {
        state.optical.families.insert(id, family);
    }
}

/// `None` for a font without the axis, or a Windows without the interfaces.
fn family(info: &FontInfo, components: &DirectWriteComponents) -> Option<Family> {
    optical_size(&info.font_face)?;
    unsafe {
        let mut names = None;
        let mut exists = Default::default();
        info.font_face
            .GetInformationalStrings(
                DWRITE_INFORMATIONAL_STRING_TYPOGRAPHIC_FAMILY_NAMES,
                &mut names,
                &mut exists,
            )
            .ok()?;
        let names = names.filter(|_| exists.as_bool())?;
        let mut name = vec![0; names.GetStringLength(0).ok()? as usize + 1];
        names.GetString(0, &mut name).ok()?;
        name.pop();
        let factory: IDWriteFactory6 = components.factory.cast().ok()?;
        Some(Family {
            name: HSTRING::from_wide(&name),
            collection: factory
                .GetSystemFontCollection(false, DWRITE_FONT_FAMILY_MODEL_TYPOGRAPHIC)
                .ok()?,
            weight: DWRITE_FONT_AXIS_VALUE {
                axisTag: WEIGHT,
                value: info.font_face.GetWeight().0 as f32,
            },
            glyphs: info.font_face.GetGlyphCount(),
        })
    }
}

fn optical_size(face: &IDWriteFontFace3) -> Option<f32> {
    let face: IDWriteFontFace5 = face.cast().ok()?;
    unsafe {
        let mut axes = vec![DWRITE_FONT_AXIS_VALUE::default(); face.GetFontAxisValueCount() as _];
        face.GetFontAxisValues(&mut axes).ok()?;
        axes.iter()
            .find(|axis| axis.axisTag == OPTICAL_SIZE)
            .map(|axis| axis.value)
    }
}

/// The format of a line that starts in an optical font.
pub(crate) fn text_format(
    optical: &mut OpticalFonts,
    components: &DirectWriteComponents,
    run: &FontRun,
    size: Pixels,
    locale: &HSTRING,
) -> Result<Option<IDWriteTextFormat1>> {
    optical.line.clear();
    let Some(family) = optical.families.get(&run.font_id) else {
        return Ok(None);
    };
    optical.line.push(run.font_id);
    let factory: IDWriteFactory6 = components.factory.cast()?;
    unsafe {
        let format = factory.CreateTextFormat(
            &family.name,
            &family.collection,
            &[family.weight],
            size.as_f32(),
            locale,
        )?;
        format.SetAutomaticFontAxes(DWRITE_AUTOMATIC_FONT_AXES_OPTICAL_SIZE)?;
        Ok(Some(format.cast()?))
    }
}

/// Gives a later run of the line its optical font.
pub(crate) fn set_run(
    optical: &mut OpticalFonts,
    layout: &IDWriteTextLayout,
    run: &FontRun,
    range: DWRITE_TEXT_RANGE,
) -> Result<()> {
    let Some(family) = optical.families.get(&run.font_id) else {
        return Ok(());
    };
    optical.line.push(run.font_id);
    let layout: IDWriteTextLayout4 = layout.cast()?;
    unsafe {
        layout.SetFontCollection(&family.collection, range)?;
        layout.SetFontFamilyName(&family.name, range)?;
        layout.SetFontAxisValues(&[family.weight], range)?;
        layout.SetAutomaticFontAxes(DWRITE_AUTOMATIC_FONT_AXES_OPTICAL_SIZE)?;
    }
    Ok(())
}

/// The font for a face DirectWrite varied, or `None` when `face` is not one.
/// DirectWrite makes such a face anew for each layout, so its address says
/// nothing about which font it is.
pub(crate) fn font_for_face(
    state: &mut DirectWriteState,
    face: &IDWriteFontFace3,
) -> Option<FontId> {
    if state.optical.line.is_empty() {
        return None;
    }
    let size = optical_size(face)?;
    let (weight, glyphs) = unsafe { (face.GetWeight().0 as f32, face.GetGlyphCount()) };
    let base = state.optical.line.iter().copied().find(|id| {
        let family = &state.optical.families[id];
        family.weight.value == weight && family.glyphs == glyphs
    })?;
    if let Some(&id) = state.optical.faces.get(&(base, size.to_bits())) {
        return Some(id);
    }
    let info = state.info(base);
    let varied = FontInfo {
        font_family_h: info.font_family_h.clone(),
        font_face: face.clone(),
        features: info.features.clone(),
        fallbacks: info.fallbacks.clone(),
        font_collection: info.font_collection.clone(),
    };
    let id = state.push(varied);
    state.optical.faces.insert((base, size.to_bits()), id);
    Some(id)
}
