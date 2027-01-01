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
