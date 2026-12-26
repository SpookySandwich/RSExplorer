//! Instance data written behind what the frame wrote before, not over it.
//!
//! A frame writes its instance buffers many times: once for the window, and
//! again for every rounded clip group and for the scene around it afterwards.
//! Upstream maps a buffer with `D3D11_MAP_WRITE_DISCARD` each time, and the
//! driver then hands out a whole new copy of it, however little is written.
//! One wide frame leaves the polychrome sprite buffer at 48 KiB; from then on
//! every frame asked for twenty or more copies, and Intel's driver answered by
//! keeping them in slabs of 12.8 MiB that it does not give back.
//!
//! A buffer with room for a few writes takes them one behind the other with
//! `D3D11_MAP_WRITE_NO_OVERWRITE`, and is discarded only when it is full. What
//! was drawn from the earlier part stays as it was. A draw adds the start of
//! the last write ([`Appends::base`]) to its first instance.

use anyhow::Result;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_FEATURE_D3D11_OPTIONS, D3D11_FEATURE_DATA_D3D11_OPTIONS, D3D11_MAP_WRITE_DISCARD,
    D3D11_MAP_WRITE_NO_OVERWRITE, D3D11_MAPPED_SUBRESOURCE, ID3D11Buffer, ID3D11Device,
    ID3D11DeviceContext,
};

/// The least a buffer holds, so that small writes share a copy.
const LEAST_BYTES: usize = 64 * 1024;
/// How many writes of the size that made it grow a buffer has room for.
const WRITES: usize = 4;

#[derive(Default)]
pub(crate) struct Appends {
    /// Whether the device can append to a buffer that shaders read
    /// (Direct3D 11.1). Without it every write discards, as upstream.
    allowed: bool,
    base: usize,
    next: usize,
}

impl Appends {
    pub(crate) fn new(device: &ID3D11Device) -> Self {
        let mut options = D3D11_FEATURE_DATA_D3D11_OPTIONS::default();
        // SAFETY: the structure is the one this feature is answered in.
        let known = unsafe {
            device.CheckFeatureSupport(
                D3D11_FEATURE_D3D11_OPTIONS,
                (&raw mut options).cast(),
                size_of_val(&options) as u32,
            )
        };
        Self {
            allowed: known.is_ok() && options.MapNoOverwriteOnDynamicBufferSRV.as_bool(),
            ..Self::default()
        }
    }

    /// The elements a new buffer has room for, for at least `count`.
    pub(crate) fn room<T>(&self, count: usize) -> usize {
        if self.allowed {
            count.max(LEAST_BYTES / size_of::<T>().max(1))
        } else {
            count
        }
    }

    /// The elements a buffer that was too small for `count` has room for next.
    pub(crate) fn grown(&self, count: usize) -> usize {
        let writes = if self.allowed { WRITES } else { 1 };
        count.saturating_mul(writes).next_power_of_two()
    }

    /// The element the last write began at.
    pub(crate) fn base(&self) -> u32 {
        self.base as u32
    }

    /// The next write goes to the start: of a new buffer, or because what
    /// refers to it counts from there.
    pub(crate) fn restart(&mut self) {
        self.base = 0;
        self.next = 0;
    }

    /// Where `count` elements go, and whether the buffer is discarded first.
    fn place(&mut self, count: usize, capacity: usize) -> (usize, bool) {
        if !self.allowed || self.next + count > capacity {
            self.next = 0;
        }
        self.base = self.next;
        self.next += count;
        (self.base, self.base == 0)
    }

    /// Writes `data`, which `capacity` has room for.
    pub(crate) fn write<T>(
        &mut self,
        context: &ID3D11DeviceContext,
        buffer: &ID3D11Buffer,
        capacity: usize,
        data: &[T],
    ) -> Result<()> {
        anyhow::ensure!(
            data.len() <= capacity,
            "more instances than the buffer holds"
        );
        if data.is_empty() {
            return Ok(());
        }
        let (start, discard) = self.place(data.len(), capacity);
        let how = if discard {
            D3D11_MAP_WRITE_DISCARD
        } else {
            D3D11_MAP_WRITE_NO_OVERWRITE
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: `place` keeps `start + data.len()` within the buffer, and no
        // draw reads that part before this write: it was handed out last.
        unsafe {
            context.Map(buffer, 0, how, 0, Some(&mut mapped))?;
            std::ptr::copy_nonoverlapping(
                data.as_ptr(),
                mapped.pData.cast::<T>().add(start),
                data.len(),
            );
            context.Unmap(buffer, 0);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_SHADER_RESOURCE, D3D11_BUFFER_DESC, D3D11_CPU_ACCESS_READ,
        D3D11_CPU_ACCESS_WRITE, D3D11_MAP_READ, D3D11_RESOURCE_MISC_BUFFER_STRUCTURED,
        D3D11_USAGE_DYNAMIC, D3D11_USAGE_STAGING,
    };

    #[test]
    fn earlier_writes_stay_whole_on_every_adapter() {
        const ROOM: usize = 1000;
        for (name, device, context) in crate::fast::staged::tests::devices() {
            let mut appends = Appends::new(&device);
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: (ROOM * 16) as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
                StructureByteStride: 16,
            };
            let read = D3D11_BUFFER_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..desc
            };
            let (mut buffer, mut back) = (None, None);
            unsafe {
                device.CreateBuffer(&desc, None, Some(&mut buffer)).unwrap();
                device.CreateBuffer(&read, None, Some(&mut back)).unwrap();
            }
            let (buffer, back) = (buffer.unwrap(), back.unwrap());
            // Three times over the end, checking after every write what was written since the
            // buffer was last discarded.
            let mut since: Vec<(usize, Vec<[u32; 4]>)> = Vec::new();
            for turn in 0..40u32 {
                let data: Vec<[u32; 4]> = (0..80 + turn % 7)
                    .map(|n| [turn, n, !turn, n * n])
                    .collect();
                appends.write(&context, &buffer, ROOM, &data).unwrap();
                if appends.base() == 0 {
                    since.clear();
                }
                since.push((appends.base() as usize, data));
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                unsafe {
                    context.CopyResource(&back, &buffer);
                    context
                        .Map(&back, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                        .unwrap();
                    let all = std::slice::from_raw_parts(mapped.pData.cast::<[u32; 4]>(), ROOM);
                    for (start, data) in &since {
                        assert!(
                            all[*start..start + data.len()] == data[..],
                            "turn {turn} on {name}"
                        );
                    }
                    context.Unmap(&back, 0);
                }
            }
        }
    }

    #[test]
    fn writes_follow_one_another_until_the_buffer_is_full() {
        let mut appends = Appends {
            allowed: true,
            ..Default::default()
        };
        assert_eq!(appends.place(30, 100), (0, true));
        assert_eq!(appends.place(50, 100), (30, false));
        assert_eq!(appends.base(), 30);
        assert_eq!(appends.place(20, 100), (80, false));
        assert_eq!(appends.place(1, 100), (0, true));
        appends.restart();
        assert_eq!(appends.place(100, 100), (0, true));
    }

    #[test]
    fn every_write_discards_where_appending_is_not_possible() {
        let mut appends = Appends::default();
        assert_eq!(appends.place(30, 100), (0, true));
        assert_eq!(appends.place(30, 100), (0, true));
        assert_eq!(appends.grown(33), 64);
        assert_eq!(appends.room::<u32>(4), 4);
    }
}
