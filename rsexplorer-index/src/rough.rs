//! Sizes and dates as the index keeps them: only as exact as it takes to rule files out. The program reads the exact ones
//! in the folder itself. Both forms keep the order, so whatever lies between two values lies between their forms too.

#![forbid(unsafe_code)]

/// The class of a size. Up to 4 bytes each size has its own, and above that every doubling has four. A class ends with a
/// power of two and not before it, as the bands of sizes in Explorer's search do.
pub(crate) fn size(bytes: u64) -> u8 {
    let Some(below) = bytes.checked_sub(1) else {
        return 0;
    };
    if below < 4 {
        return 1 + below as u8;
    }
    let doubling = below.ilog2();
    let quarter = (below >> (doubling - 2)) & 3;
    // 5 + 61 * 4 + 3 = 252 at most.
    (5 + (doubling - 2) * 4) as u8 + quarter as u8
}

/// The day of a `FILETIME`, counted from 1970. Everything before that is its first day, and everything after 2149 its
/// last.
pub(crate) fn day(time: i64) -> u16 {
    const TICKS: i64 = 864_000_000_000;
    const FROM_1601: i64 = 134_774;
    let day = time.div_euclid(TICKS) - FROM_1601;
    u16::try_from(day.max(0)).unwrap_or(u16::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_of_sizes_keep_their_order_and_end_with_powers_of_two() {
        let sizes: Vec<u64> = (0..64).flat_map(|n| [(1 << n) - 1, 1 << n, (1 << n) + 1]).collect();
        let mut sizes: Vec<u64> = sizes
            .into_iter()
            .chain((0..5000).map(|n| n * 977))
            .chain([u64::MAX])
            .collect();
        sizes.sort_unstable();
        assert!(sizes.iter().map(|&bytes| size(bytes)).is_sorted());
        assert_eq!([0, 1, 2, 3, 4, 5].map(size), [0, 1, 2, 3, 4, 5]);
        for power in 3..64 {
            assert!(size(1 << power) < size((1 << power) + 1), "2^{power}");
        }
        // Never more than a quarter off.
        assert_ne!(size(100 << 20), size(125 << 20));
        assert_eq!(size(u64::MAX), 252);
    }

    #[test]
    fn days_keep_their_order_from_1601_to_the_end_of_time() {
        const DAY: i64 = 864_000_000_000;
        let first = 134_774 * DAY;
        assert_eq!([i64::MIN, 0, first - 1, first, first + DAY - 1].map(day), [0; 5]);
        assert_eq!([first + DAY, first + 20_810 * DAY].map(day), [1, 20_810]);
        assert_eq!([first + 65_535 * DAY, i64::MAX].map(day), [u16::MAX; 2]);
    }
}
