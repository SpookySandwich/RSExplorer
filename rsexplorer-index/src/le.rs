//! Little-endian numbers out of a byte slice. Each is `None` when the slice ends before the number does, so a
//! short or damaged buffer is an error to whoever reads it and never a panic.

#![forbid(unsafe_code)]

#[cfg(feature = "service")]
pub(crate) fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*b.get(at..)?.first_chunk()?))
}

pub(crate) fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*b.get(at..)?.first_chunk()?))
}

#[cfg(feature = "service")]
pub(crate) fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*b.get(at..)?.first_chunk()?))
}

#[cfg(feature = "service")]
pub(crate) fn i64_at(b: &[u8], at: usize) -> Option<i64> {
    Some(i64::from_le_bytes(*b.get(at..)?.first_chunk()?))
}
