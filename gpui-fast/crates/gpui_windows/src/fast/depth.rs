//! A D32 depth surface costs four bytes per physical pixel in every window.
//! On a hardware adapter the painter's-order path used by layer tiles also
//! draws an ordinary 2D scene: draw opaque rectangles in the regular quad
//! pass and omit the reverse opaque pre-pass and its depth surface.
//! Software rasterization keeps early depth rejection for large opaque fills.
//! GPUI_DEPTH_PREPASS=1 or 0 forces either path for comparison.
use anyhow::Result;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CLEAR_DEPTH, ID3D11DepthStencilView, ID3D11DeviceContext, ID3D11Texture2D,
};

use crate::directx_renderer::{
    DirectXRendererDevices, DirectXResources, create_depth_stencil_texture_and_view,
};

pub(crate) type Texture = Option<ID3D11Texture2D>;

fn wanted(devices: &DirectXRendererDevices) -> bool {
    match std::env::var("GPUI_DEPTH_PREPASS").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => {
            // SAFETY: queries on the renderer's live device and adapter.
            let capturing = devices.annotation.as_ref()
                .is_some_and(|a| unsafe { a.GetStatus().as_bool() });
            capturing || unsafe { devices.adapter.GetDesc1() }
                .map_or(true, |desc| crate::fast::occlusion::is_software_adapter(&desc))
        }
    }
}

pub(crate) fn create(
    devices: &DirectXRendererDevices,
    width: u32,
    height: u32,
) -> Result<(Texture, Option<ID3D11DepthStencilView>)> {
    if !wanted(devices) {
        return Ok((None, None));
    }
    let (texture, view) = create_depth_stencil_texture_and_view(&devices.device, width, height)?;
    Ok((Some(texture), view))
}

pub(crate) fn shader_flags(resources: &DirectXResources) -> [u32; 2] {
    [u32::from(resources.depth_stencil_view.is_none()), 0]
}

pub(crate) fn clear(context: &ID3D11DeviceContext, resources: &DirectXResources) {
    if let Some(view) = &resources.depth_stencil_view {
        // SAFETY: this frame's depth view belongs to the context's device.
        unsafe { context.ClearDepthStencilView(view, D3D11_CLEAR_DEPTH.0, 0.0, 0) };
    }
}
