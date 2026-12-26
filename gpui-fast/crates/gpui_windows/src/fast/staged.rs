//! Pictures copied into the atlas through a few textures of our own.
//!
//! `UpdateSubresource` leaves it to the driver where a picture waits for the
//! GPU. Intel's driver takes new memory for every picture of a frame and keeps
//! it: sixteen of 256 x 256 in one frame cost 16.7 MiB until the device is
//! gone. A staging texture that the GPU is done with is used again here, so a
//! folder of any number of pictures costs no more than [`SIZES`] says.
//!
//! Nothing here waits. When the GPU is still busy with every texture of a
//! size, the picture goes the driver's way, as upstream. A picture larger than
//! all of them, of which there are few, has a texture made for it alone: a
//! single one of 512 x 512 costs 12.8 MiB the driver's way.

use anyhow::{Context as _, Result};
use gpui::{Bounds, DevicePixels};
use windows::Win32::Graphics::{
    Direct3D11::{
        D3D11_BOX, D3D11_CPU_ACCESS_WRITE, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_WRITE,
        D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11Device,
        ID3D11DeviceContext, ID3D11Texture2D,
    },
    Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC},
};

/// Smaller pictures go to the driver as before: glyphs and small icons share
/// its upload memory well.
const LEAST_BYTES: usize = 8 * 1024;
/// The sides of the textures, and how many of each are kept at most: enough
/// for the pictures of a frame, which are 96 pixels wide in large icons, or 192
/// on a display at 200%. They are made as they are needed, and come to 7.5 MiB
/// when all are.
const SIZES: [(u32, usize); 2] = [(128, 24), (256, 24)];

#[derive(Default)]
struct Shelf {
    textures: Vec<ID3D11Texture2D>,
    /// The one used longest ago, which the GPU is done with first.
    next: usize,
}

#[derive(Default)]
pub(crate) struct Staged {
    shelves: [Shelf; SIZES.len()],
    format: DXGI_FORMAT,
}

impl Staged {
    pub(crate) fn wanted(bytes: usize, bytes_per_pixel: u32) -> bool {
        bytes_per_pixel == 4 && bytes >= LEAST_BYTES
    }

    /// Copies packed rows into `bounds` of `target`. Returns `false`, having
    /// done nothing, when there is no texture for them at the moment.
    pub(crate) fn copy(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        target: &ID3D11Texture2D,
        format: DXGI_FORMAT,
        bounds: Bounds<DevicePixels>,
        bytes: &[u8],
    ) -> Result<bool> {
        let (width, height) = (bounds.size.width.0 as u32, bounds.size.height.0 as u32);
        if self.format != format {
            *self = Self {
                format,
                ..Self::default()
            };
        }
        let size = SIZES
            .iter()
            .position(|(side, _)| width <= *side && height <= *side);
        let (source, mapped) = if let Some(size) = size {
            let (side, most) = SIZES[size];
            match self.shelves[size].free(device, context, format, side, most)? {
                Some(free) => free,
                None => return Ok(false),
            }
        } else {
            made(device, context, format, width, height)?
        };
        let row = width as usize * 4;
        // SAFETY: the caller checked that `bytes` holds `height` rows, and the
        // mapped texture is at least as wide and as high.
        unsafe {
            for y in 0..height as usize {
                std::ptr::copy_nonoverlapping(
                    bytes.as_ptr().add(y * row),
                    mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize),
                    row,
                );
            }
            context.Unmap(&source, 0);
            context.CopySubresourceRegion(
                target,
                0,
                bounds.origin.x.0 as u32,
                bounds.origin.y.0 as u32,
                0,
                &source,
                0,
                Some(&D3D11_BOX {
                    left: 0,
                    top: 0,
                    front: 0,
                    right: width,
                    bottom: height,
                    back: 1,
                }),
            );
        }
        Ok(true)
    }
}

impl Shelf {
    /// A texture the GPU has finished with, mapped; a new one while there is
    /// room for it; or none.
    fn free(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        format: DXGI_FORMAT,
        side: u32,
        most: usize,
    ) -> Result<Option<(ID3D11Texture2D, D3D11_MAPPED_SUBRESOURCE)>> {
        if let Some(texture) = self.textures.get(self.next)
            && let Some(mapped) = map(context, texture)
        {
            let texture = texture.clone();
            self.next = (self.next + 1) % self.textures.len();
            return Ok(Some((texture, mapped)));
        }
        if self.textures.len() >= most {
            return Ok(None);
        }
        let (texture, mapped) = made(device, context, format, side, side)?;
        // Before the oldest, so that it comes last in turn.
        self.textures.insert(self.next, texture.clone());
        self.next = (self.next + 1) % self.textures.len();
        Ok(Some((texture, mapped)))
    }
}

/// Maps a texture unless the GPU still needs it.
fn map(
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
) -> Option<D3D11_MAPPED_SUBRESOURCE> {
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    let how = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
    // SAFETY: a staging texture made for writing, on its own device's context.
    unsafe { context.Map(texture, 0, D3D11_MAP_WRITE, how, Some(&mut mapped)) }.ok()?;
    Some(mapped)
}

/// A new texture, mapped.
fn made(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    format: DXGI_FORMAT,
    width: u32,
    height: u32,
) -> Result<(ID3D11Texture2D, D3D11_MAPPED_SUBRESOURCE)> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: a plain description, filled in above.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
        .context("creating a staging texture")?;
    let texture = texture.context("the device returned no staging texture")?;
    let mapped = map(context, &texture).context("mapping a new staging texture")?;
    Ok((texture, mapped))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use gpui::{point, size};
    use windows::Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0},
            Direct3D11::{
                D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ,
                D3D11_SDK_VERSION, D3D11_USAGE_DEFAULT, D3D11CreateDevice,
            },
            Dxgi::{
                Common::DXGI_FORMAT_B8G8R8A8_UNORM, CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS,
                IDXGIFactory6,
            },
        },
    };

    /// A device of every graphics adapter in the machine, the software one included: what holds
    /// for one driver need not hold for the next.
    pub(crate) fn devices() -> Vec<(String, ID3D11Device, ID3D11DeviceContext)> {
        let factory: IDXGIFactory6 =
            unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
        let mut found = Vec::new();
        for index in 0.. {
            let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
                break;
            };
            let (mut device, mut context) = (None, None);
            let made = unsafe {
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    Default::default(),
                    Some(&[D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            };
            if made.is_ok() {
                let name = unsafe { adapter.GetDesc1() }.unwrap().Description;
                let name = String::from_utf16_lossy(&name);
                found.push((
                    name.trim_matches('\0').to_owned(),
                    device.unwrap(),
                    context.unwrap(),
                ));
            }
        }
        found
    }

    fn pixels(seed: usize, count: usize) -> Vec<u8> {
        (0..count * 4)
            .map(|at| (at * 7 + seed * 31 + at / 97) as u8)
            .collect()
    }

    /// A frame can bring fourteen new pictures of a folder in large icons, which are 192 pixels
    /// wide at 200%. One that found no texture cost 12.8 MiB on Intel's driver.
    #[test]
    fn a_frame_of_large_icons_at_200_percent_finds_room() {
        for (name, device, context) in devices() {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: 1024,
                Height: 1024,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let mut target = None;
            unsafe { device.CreateTexture2D(&desc, None, Some(&mut target)) }.unwrap();
            let target = target.unwrap();
            let bytes = pixels(1, 192 * 192);
            let mut staged = Staged::default();
            for n in 0..14 {
                let bounds = Bounds {
                    origin: point(DevicePixels(n % 5 * 200), DevicePixels(n / 5 * 200)),
                    size: size(DevicePixels(192), DevicePixels(192)),
                };
                let copied = staged.copy(&device, &context, &target, desc.Format, bounds, &bytes);
                assert!(copied.unwrap(), "picture {n} on {name}");
            }
        }
    }

    #[test]
    fn every_picture_arrives_whole_on_every_adapter() {
        const EDGE: usize = 1024;
        for (name, device, context) in devices() {
            let mut target = None;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: EDGE as u32,
                Height: EDGE as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            unsafe { device.CreateTexture2D(&desc, None, Some(&mut target)) }.unwrap();
            let target = target.unwrap();
            // More of one size at once than are kept, then a middle one and one larger than all.
            let mut wanted: Vec<_> = (0..70)
                .map(|n| (n % 10 * 100, n / 10 * 100, 96, 90))
                .collect();
            wanted.push((0, 700, 200, 256));
            wanted.push((300, 700, 600, 300));
            let mut staged = Staged::default();
            let mut here = Vec::new();
            for (seed, &(x, y, width, height)) in wanted.iter().enumerate() {
                let bytes = pixels(seed, width * height);
                let bounds = Bounds {
                    origin: point(DevicePixels(x as i32), DevicePixels(y as i32)),
                    size: size(DevicePixels(width as i32), DevicePixels(height as i32)),
                };
                let copied = staged
                    .copy(&device, &context, &target, desc.Format, bounds, &bytes)
                    .unwrap();
                here.push(copied);
            }
            assert!(here[..24].iter().all(|copied| *copied), "{name}");
            assert!(here[70] && here[71], "{name}");
            for (shelf, (_, most)) in staged.shelves.iter().zip(SIZES) {
                assert!(shelf.textures.len() <= most, "{name}");
            }

            let mut back = None;
            let read = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..desc
            };
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe {
                device
                    .CreateTexture2D(&read, None, Some(&mut back))
                    .unwrap();
                let back = back.unwrap();
                context.CopyResource(&back, &target);
                context
                    .Map(&back, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .unwrap();
                for (seed, &(x, y, width, height)) in wanted.iter().enumerate() {
                    if !here[seed] {
                        continue;
                    }
                    let bytes = pixels(seed, width * height);
                    for row in 0..height {
                        let at = (y + row) * mapped.RowPitch as usize + x * 4;
                        let shown = std::slice::from_raw_parts(
                            mapped.pData.cast::<u8>().add(at),
                            width * 4,
                        );
                        let start = row * width * 4;
                        assert!(
                            shown == &bytes[start..start + width * 4],
                            "picture {seed}, row {row} on {name}"
                        );
                    }
                }
                context.Unmap(&back, 0);
            }
        }
    }
}
