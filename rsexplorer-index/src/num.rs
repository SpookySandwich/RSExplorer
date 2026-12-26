//! Number conversions, each saying what it does with a value that doesn't fit.

#![forbid(unsafe_code)]

/// The size of `T` as Windows takes it.
pub(crate) const fn size_u32<T>() -> u32 {
    assert!(size_of::<T>() <= u32::MAX as usize);
    size_of::<T>() as u32
}

/// `n` as a length in memory. This program is 64-bit, where every `u64` is one.
#[cfg(feature = "service")]
pub(crate) const fn usize_from_u64(n: u64) -> usize {
    const { assert!(size_of::<usize>() == size_of::<u64>()) };
    n as usize
}

/// A count or position in the index as a `u32`, which is how the index numbers its records, links and names.
///
/// # Panics
///
/// If `n` is 2^32 or more: the index can't number that many entries, and wrapping around would point into another
/// one.
#[must_use]
#[cfg(feature = "service")]
pub(crate) fn index_u32(n: usize) -> u32 {
    u32::try_from(n).expect("the index holds fewer than 2^32 entries")
}

#[cfg(test)]
#[cfg(feature = "service")]
mod tests {
    use super::*;

    #[test]
    fn positions_fit() {
        assert_eq!(index_u32(7), 7);
    }

    #[test]
    #[should_panic(expected = "fewer than 2^32")]
    fn a_position_past_32_bits_stops() {
        let _ = index_u32(1 << 32);
    }
}
