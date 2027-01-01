//! NTFS file records ("FILE" records of the Master File Table) parsed from raw bytes: what the index
//! needs from each (names and their folders, size, last write time), plus the data runs
//! that say where the $MFT itself lies.
//!
//! Layouts follow the NTFS on-disk format as documented by the Linux NTFS project (layout.h) and
//! Microsoft's `FILE_RECORD_SEGMENT_HEADER` / `ATTRIBUTE_RECORD_HEADER`. Every offset is bounds-checked:
//! a malformed record is skipped, never trusted.

#![forbid(unsafe_code)]
#![deny(clippy::indexing_slicing)]
#![deny(clippy::cast_possible_truncation, clippy::cast_possible_wrap, clippy::cast_sign_loss)]

use crate::le::{i64_at, u16_at, u32_at, u64_at};
use crate::wtf8::Wtf8Buf;

/// Type code of the `$STANDARD_INFORMATION` attribute.
pub(crate) const ATTR_STANDARD_INFORMATION: u32 = 0x10;
/// Type code of the `$ATTRIBUTE_LIST` attribute.
pub(crate) const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
/// Type code of the `$FILE_NAME` attribute.
pub(crate) const ATTR_FILE_NAME: u32 = 0x30;
/// Type code of the `$DATA` attribute.
pub(crate) const ATTR_DATA: u32 = 0x80;
const ATTR_END: u32 = 0xFFFF_FFFF;

const RECORD_IN_USE: u16 = 0x1;
const RECORD_IS_DIRECTORY: u16 = 0x2;

/// A `$FILE_NAME` in the DOS namespace, an 8.3 alias of another name.
pub(crate) const NAMESPACE_DOS: u8 = 2;

/// Update sequence arrays protect every 512 bytes of a record, whatever the sector size.
const FIXUP_STRIDE: usize = 512;

/// A volume's layout, as `FSCTL_GET_NTFS_VOLUME_DATA` gives it (volume.rs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Geometry {
    /// Bytes per sector.
    pub bytes_per_sector: u32,
    /// Bytes per cluster.
    pub bytes_per_cluster: u32,
    /// Bytes per file record in the `$MFT`.
    pub record_size: u32,
    /// First cluster of the $MFT.
    pub mft_lcn: u64,
    /// Sectors on the volume.
    pub total_sectors: u64,
}

/// A run of clusters: `lcn` is None for a sparse run (no clusters on disk).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    /// The run's first cluster, as a logical cluster number.
    pub lcn: Option<u64>,
    /// How many clusters the run covers.
    pub clusters: u64,
}

/// Why an attribute's mapping pairs don't decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum RunsError {
    /// A run's header or fields are cut short or out of range.
    #[error("malformed data run")]
    Malformed,
    /// A run starts 2^63 clusters or more into the volume, where the running cluster number would overflow: past any
    /// volume's end. Nothing here knows the volume's own size; reading a run past it fails when it is read.
    #[error("data run past any volume's end")]
    PastEnd,
    /// A run starts before the volume's first cluster.
    #[error("data run before the volume start")]
    BeforeStart,
    /// A run has no clusters.
    #[error("empty data run")]
    Empty,
    /// The runs end without their terminating zero byte.
    #[error("unterminated data runs")]
    Unterminated,
}

/// Reads a little-endian number of up to 8 bytes. `fill` sets the bits above them. It is 0, or -1 for a negative
/// number.
fn le_number(bytes: &[u8], fill: i64) -> i64 {
    bytes.iter().rev().fold(fill, |value, &b| (value << 8) | i64::from(b))
}

/// Decodes a non-resident attribute's mapping pairs.
///
/// # Errors
///
/// `Malformed` when a run's header or fields are cut short or out of range, `PastEnd` when a run's start is past any
/// volume's end (2^63 clusters or more in), `BeforeStart` when it is before the volume's first cluster, `Empty` when a
/// run has no clusters, and `Unterminated` when the runs don't end.
pub(crate) fn parse_runs(mapping: &[u8]) -> Result<Vec<Run>, RunsError> {
    let mut runs = Vec::new();
    let mut lcn: i64 = 0;
    let mut rest = mapping;
    while let Some((&header, fields)) = rest.split_first() {
        if header == 0 {
            return Ok(runs);
        }
        let (len_size, off_size) = (usize::from(header & 0xF), usize::from(header >> 4));
        if !(1..=8).contains(&len_size) || off_size > 8 {
            return Err(RunsError::Malformed);
        }
        let (length, fields) = fields.split_at_checked(len_size).ok_or(RunsError::Malformed)?;
        let (offset, next) = fields.split_at_checked(off_size).ok_or(RunsError::Malformed)?;
        rest = next;
        let clusters = le_number(length, 0);
        let run = if offset.is_empty() {
            Run {
                lcn: None,
                clusters: clusters.cast_unsigned(),
            }
        } else {
            let negative = offset.last().is_some_and(|&b| b & 0x80 != 0);
            lcn = lcn
                .checked_add(le_number(offset, if negative { -1 } else { 0 }))
                .ok_or(RunsError::PastEnd)?;
            if lcn < 0 {
                return Err(RunsError::BeforeStart);
            }
            Run {
                lcn: Some(lcn.cast_unsigned()),
                clusters: clusters.cast_unsigned(),
            }
        };
        if clusters <= 0 {
            return Err(RunsError::Empty);
        }
        runs.push(run);
    }
    Err(RunsError::Unterminated)
}

/// Undoes the update sequence protection (the last two bytes of every 512 were swapped out for a
/// check value when the record was written). With `strict`, a sector whose check value is missing
/// means a torn or corrupt record and fails the whole record; otherwise such sectors are taken as
/// already fixed up, which is what records read through the file system can look like.
pub(crate) fn apply_fixups(record: &mut [u8], strict: bool) -> bool {
    let (Some(offset), Some(count)) = (u16_at(record, 4), u16_at(record, 6)) else {
        return false;
    };
    let (offset, count) = (usize::from(offset), usize::from(count));
    if count < 2 || offset + 2 * count > record.len() || (count - 1) * FIXUP_STRIDE > record.len() {
        return false;
    }
    let check = u16_at(record, offset);
    for i in 1..count {
        let end = i * FIXUP_STRIDE - 2;
        if u16_at(record, end) == check {
            let saved = offset + 2 * i;
            record.copy_within(saved..saved + 2, end);
        } else if strict {
            return false;
        }
    }
    true
}

/// One attribute's header and where its value lies.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Attribute<'a> {
    /// The attribute's type code (`ATTR_*`).
    pub kind: u32,
    /// Length of the attribute's own name in UTF-16 units (0 for the default $DATA stream).
    pub name_len: u8,
    /// Where the attribute's value is.
    pub body: Body<'a>,
}

/// The value of an attribute.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Body<'a> {
    /// The value is in the record itself.
    Resident(&'a [u8]),
    /// The value is in clusters outside the record.
    NonResident {
        /// The first virtual cluster number the runs map.
        lowest_vcn: u64,
        /// The value's real size in bytes.
        data_size: u64,
        /// The mapping pairs that locate the clusters, not yet decoded (`parse_runs`).
        runs: &'a [u8],
    },
}

/// The fixed part of a file record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    /// The record's sequence number, which NTFS bumps when it reuses the record.
    pub seq: u16,
    /// `RECORD_IN_USE` and `RECORD_IS_DIRECTORY` bits.
    pub flags: u16,
    /// Reference to the base record when this is an extension record, else 0.
    pub base: u64,
    attrs_offset: usize,
    used: usize,
}

impl Header {
    /// Whether the record holds a file or folder.
    pub(crate) fn in_use(&self) -> bool {
        self.flags & RECORD_IN_USE != 0
    }
    /// Whether the record is a folder.
    pub(crate) fn dir(&self) -> bool {
        self.flags & RECORD_IS_DIRECTORY != 0
    }
}

/// The header of a record (fixups already applied), if it is one.
pub(crate) fn header(record: &[u8]) -> Option<Header> {
    if record.get(0..4)? != b"FILE" {
        return None;
    }
    let header = Header {
        seq: u16_at(record, 0x10)?,
        flags: u16_at(record, 0x16)?,
        base: u64_at(record, 0x20)?,
        attrs_offset: usize::from(u16_at(record, 0x14)?),
        used: (u32_at(record, 0x18)? as usize).min(record.len()),
    };
    (header.attrs_offset >= 0x30 && header.attrs_offset < header.used).then_some(header)
}

/// The record's attributes in order, stopping at the end marker or anything out of bounds.
pub(crate) fn attributes<'a>(record: &'a [u8], header: &Header) -> impl Iterator<Item = Attribute<'a>> + 'a {
    let used = header.used;
    let mut at = header.attrs_offset;
    std::iter::from_fn(move || {
        let kind = u32_at(record, at)?;
        let len = u32_at(record, at + 4)? as usize;
        if kind == ATTR_END || len < 0x18 || at + len > used {
            return None;
        }
        let attr = record.get(at..at + len)?;
        at += len;
        let (non_resident, name_len) = (*attr.get(8)?, *attr.get(9)?);
        let body = if non_resident == 0 {
            let size = u32_at(attr, 0x10)? as usize;
            let offset = usize::from(u16_at(attr, 0x14)?);
            Body::Resident(attr.get(offset..offset.checked_add(size)?)?)
        } else {
            let runs = usize::from(u16_at(attr, 0x20)?);
            Body::NonResident {
                lowest_vcn: u64_at(attr, 0x10)?,
                data_size: u64_at(attr, 0x30)?,
                runs: attr.get(runs..)?,
            }
        };
        Some(Attribute { kind, name_len, body })
    })
}

/// One $`FILE_NAME`: a name of the file in folder `parent` (a file reference).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileName {
    /// File reference of the folder the name is in.
    pub parent: u64,
    /// The name's namespace (`NAMESPACE_*`).
    pub namespace: u8,
    /// The name, unpaired surrogates included.
    pub name: Wtf8Buf,
}

/// Reads a $`FILE_NAME` value. None for a DOS 8.3 alias (the index keeps the long name beside it) and for a value too
/// short for the name it claims. The alias is told apart before anything is decoded: a drive has millions of them
/// and each used to cost two heap allocations to be thrown away.
pub(crate) fn file_name(value: &[u8]) -> Option<FileName> {
    if value.get(0x41) == Some(&NAMESPACE_DOS) {
        return None;
    }
    let len = usize::from(*value.get(0x40)?);
    let namespace = *value.get(0x41)?;
    let raw = value.get(0x42..0x42 + 2 * len)?;
    // One allocation, sized for an all-ASCII name (the usual one). An unpaired surrogate is kept.
    let name = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .collect();
    Some(FileName {
        parent: u64_at(value, 0)?,
        namespace,
        name,
    })
}

/// Where a non-resident attribute list's bytes are, when they don't fit in the base record.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum AttributeList {
    /// The list is in the record, as these bytes.
    Resident(Vec<u8>),
    /// The list is in clusters outside the record.
    NonResident {
        /// The clusters that hold the list.
        runs: Vec<Run>,
        /// The list's size in bytes.
        size: u64,
    },
}

/// What the index takes from one record.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Parsed {
    /// The record's sequence number.
    pub seq: u16,
    /// Whether the record is in use.
    pub in_use: bool,
    /// Whether it is a folder.
    pub dir: bool,
    /// Base record reference for an extension record, else 0.
    pub base: u64,
    /// From $`STANDARD_INFORMATION`: last write time (base records only).
    pub modified: Option<i64>,
    /// Names, DOS 8.3 aliases left out.
    pub names: Vec<FileName>,
    /// Size of the unnamed data stream, from its first extent.
    pub size: Option<u64>,
    /// Where the attribute list is, for a record that has one.
    pub attribute_list: Option<AttributeList>,
}

/// Parses one record in place (fixups are applied to `record`). None when it isn't a valid file record.
pub(crate) fn parse(record: &mut [u8], strict: bool) -> Option<Parsed> {
    if record.get(0..4)? != b"FILE" || !apply_fixups(record, strict) {
        return None;
    }
    let header = header(record)?;
    let mut parsed = Parsed {
        seq: header.seq,
        in_use: header.in_use(),
        dir: header.dir(),
        base: header.base,
        ..Default::default()
    };
    if !parsed.in_use {
        return Some(parsed);
    }
    for attr in attributes(record, &header) {
        match (attr.kind, attr.body) {
            (ATTR_STANDARD_INFORMATION, Body::Resident(value)) => {
                parsed.modified = i64_at(value, 0x08);
            }
            (ATTR_FILE_NAME, Body::Resident(value)) => {
                if let Some(name) = file_name(value) {
                    parsed.names.push(name);
                }
            }
            (ATTR_DATA, body) if attr.name_len == 0 => match body {
                Body::Resident(value) => parsed.size = Some(value.len() as u64),
                Body::NonResident {
                    lowest_vcn: 0,
                    data_size,
                    ..
                } => parsed.size = Some(data_size),
                Body::NonResident { .. } => {}
            },
            (ATTR_ATTRIBUTE_LIST, Body::Resident(value)) => {
                parsed.attribute_list = Some(AttributeList::Resident(value.to_vec()));
            }
            (ATTR_ATTRIBUTE_LIST, Body::NonResident { data_size, runs, .. }) => {
                parsed.attribute_list = parse_runs(runs)
                    .ok()
                    .map(|runs| AttributeList::NonResident { runs, size: data_size });
            }
            _ => {}
        }
    }
    Some(parsed)
}

/// The records an attribute list points to for names and data (the base record's own number excluded).
pub(crate) fn extension_records(list: &[u8], base: u64) -> Vec<u64> {
    let mut records = Vec::new();
    let mut at = 0;
    while let (Some(kind), Some(len)) = (u32_at(list, at), u16_at(list, at + 4)) {
        if len < 0x1A {
            break;
        }
        if let Some(reference) = u64_at(list, at + 0x10) {
            let number = reference & 0xFFFF_FFFF_FFFF;
            if (kind == ATTR_FILE_NAME || kind == ATTR_DATA) && number != base && !records.contains(&number) {
                records.push(number);
            }
        }
        at += usize::from(len);
    }
    records
}

/// The unnamed $DATA extents of a record as (first VCN, data size when it's the first extent, runs):
/// how the $MFT finds itself.
pub(crate) fn data_extents(record: &[u8]) -> Vec<(u64, Option<u64>, Vec<Run>)> {
    let Some(header) = header(record) else {
        return Vec::new();
    };
    attributes(record, &header)
        .filter(|a| a.kind == ATTR_DATA && a.name_len == 0)
        .filter_map(|a| match a.body {
            Body::NonResident {
                lowest_vcn,
                data_size,
                runs,
            } => Some((
                lowest_vcn,
                (lowest_vcn == 0).then_some(data_size),
                parse_runs(runs).ok()?,
            )),
            Body::Resident(_) => None,
        })
        .collect()
}
