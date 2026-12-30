use std::ffi::c_void;
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        System::Com::{CoTaskMemFree, StructuredStorage::IPropertyBag},
        UI::Shell::{
            IStream_Read, IStream_Reset, IStream_Size,
            PropertiesSystem::{
                PSGetNameFromPropertyKey, PSGetPropertyKeyFromName, PSPropertyBag_ReadDWORD,
                PSPropertyBag_ReadPropertyKey, PSPropertyBag_ReadStream, PSPropertyBag_WriteStream,
            },
            SHCreateMemStream,
        },
    },
    core::{GUID, HSTRING, PCWSTR, w},
};

// PSPropertyBag_ReadStream returns the payload after the registry value's
// 16-byte prefix. The stream begins at the signature.
const HEADER: [u8; 16] = [0xfd, 0xdf, 0xdf, 0xfd, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const HEADER_LEN: usize = HEADER.len() + 8;
const RECORD_LEN: usize = 24;
const MAX_COLUMNS: usize = 256;
const MAX_BYTES: usize = HEADER_LEN + RECORD_LEN * MAX_COLUMNS;

const STATUS: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xe77e90df_6271_4f5b_834f_2dd1f245dda4),
    pid: 2,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedColumn {
    pub name: String,
    pub width: u32,
}

fn records(bytes: &[u8]) -> Option<impl Iterator<Item = (PROPERTYKEY, u32)> + '_> {
    let rest = bytes.strip_prefix(&HEADER)?;
    let count = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?) as usize;
    let stride = u32::from_le_bytes(rest.get(4..8)?.try_into().ok()?) as usize;
    if !(1..=MAX_COLUMNS).contains(&count) || stride != RECORD_LEN {
        return None;
    }
    let records = &bytes[HEADER_LEN..];
    if records.len() != count * RECORD_LEN {
        return None;
    }
    Some(records.as_chunks::<RECORD_LEN>().0.iter().map(parse_record))
}

/// A property and a number that belongs to it: its width, or its direction.
fn parse_record(record: &[u8; RECORD_LEN]) -> (PROPERTYKEY, u32) {
    let key = PROPERTYKEY {
        fmtid: GUID::from_values(
            u32::from_le_bytes(record[..4].try_into().unwrap()),
            u16::from_le_bytes(record[4..6].try_into().unwrap()),
            u16::from_le_bytes(record[6..8].try_into().unwrap()),
            record[8..16].try_into().unwrap(),
        ),
        pid: u32::from_le_bytes(record[16..20].try_into().unwrap()),
    };
    (key, u32::from_le_bytes(record[20..24].try_into().unwrap()))
}

fn stream(
    bag: &IPropertyBag,
    name: PCWSTR,
    sizes: std::ops::RangeInclusive<u64>,
) -> Option<Vec<u8>> {
    let stream = unsafe { PSPropertyBag_ReadStream(bag, name) }.ok()?;
    let len = unsafe { IStream_Size(&stream) }.ok()?;
    if !sizes.contains(&len) {
        return None;
    }
    let mut bytes = vec![0; len as usize];
    unsafe {
        IStream_Reset(&stream).ok()?;
        IStream_Read(&stream, bytes.as_mut_ptr().cast::<c_void>(), len as u32).ok()?;
    }
    Some(bytes)
}

fn property_name(key: &PROPERTYKEY) -> Option<String> {
    let value = unsafe { PSGetNameFromPropertyKey(key) }.ok()?;
    if value.is_null() {
        return None;
    }
    let name = unsafe { value.to_string() };
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    name.ok()
}

/// "Sort" is a count and then a property and a direction for each, of which the first is the
/// one the header shows.
fn first_order(bytes: &[u8]) -> Option<(PROPERTYKEY, bool)> {
    let record = bytes.get(4..4 + RECORD_LEN)?;
    if u32::from_le_bytes(bytes[..4].try_into().ok()?) == 0 {
        return None;
    }
    let (key, direction) = parse_record(record.try_into().ok()?);
    Some((key, direction as i32 == -1))
}

/// What the folder is sorted by, and what it is grouped by.
pub(super) fn orders(bag: &IPropertyBag) -> (Option<super::Order>, Option<super::Order>) {
    let sort = stream(bag, w!("Sort"), 4 + RECORD_LEN as u64..=MAX_BYTES as u64)
        .and_then(|bytes| first_order(&bytes))
        .and_then(|(key, descending)| Some((property_name(&key)?, descending)));
    let mut key = PROPERTYKEY::default();
    let group = unsafe { PSPropertyBag_ReadPropertyKey(bag, w!("GroupByKey"), &mut key) }
        .ok()
        .and_then(|()| {
            let direction =
                unsafe { PSPropertyBag_ReadDWORD(bag, w!("GroupByDirection")) }.unwrap_or(1);
            Some((property_name(&key)?, direction as i32 == -1))
        });
    (sort, group)
}

pub(super) fn read(bag: &IPropertyBag) -> Option<Vec<SavedColumn>> {
    let bytes = stream(bag, w!("ColInfo"), HEADER_LEN as u64..=MAX_BYTES as u64)?;
    Some(
        records(&bytes)?
            .filter_map(|(key, width)| {
                // Explorer persists its composite Status column under the
                // provider's UI status key. RSExplorer renders the provider state.
                if key.fmtid == STATUS.fmtid && key.pid == STATUS.pid {
                    return Some(SavedColumn {
                        name: "System.StorageProviderState".to_owned(),
                        width,
                    });
                }
                Some(SavedColumn {
                    name: property_name(&key)?,
                    width,
                })
            })
            .collect(),
    )
}

pub(super) fn write(bag: &IPropertyBag, columns: &[SavedColumn]) -> windows::core::Result<()> {
    use windows::Win32::Foundation::{E_INVALIDARG, E_OUTOFMEMORY};
    if columns.is_empty() || columns.len() > MAX_COLUMNS {
        return Err(E_INVALIDARG.into());
    }
    let mut bytes = Vec::with_capacity(HEADER_LEN + columns.len() * RECORD_LEN);
    bytes.extend(HEADER);
    bytes.extend((columns.len() as u32).to_le_bytes());
    bytes.extend((RECORD_LEN as u32).to_le_bytes());
    for column in columns {
        let key = if column.name == "System.StorageProviderState" {
            STATUS
        } else {
            let mut key = PROPERTYKEY::default();
            unsafe { PSGetPropertyKeyFromName(&HSTRING::from(&column.name), &mut key)? };
            key
        };
        bytes.extend(key.fmtid.data1.to_le_bytes());
        bytes.extend(key.fmtid.data2.to_le_bytes());
        bytes.extend(key.fmtid.data3.to_le_bytes());
        bytes.extend(key.fmtid.data4);
        bytes.extend(key.pid.to_le_bytes());
        bytes.extend(column.width.to_le_bytes());
    }
    let stream = unsafe { SHCreateMemStream(Some(&bytes)) }.ok_or(E_OUTOFMEMORY)?;
    unsafe { PSPropertyBag_WriteStream(bag, w!("ColInfo"), &stream) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_order_is_the_one_in_force() {
        let mut bytes = vec![2, 0, 0, 0];
        let name = [
            0x30, 0xf1, 0x25, 0xb7, 0xef, 0x47, 0x1a, 0x10, 0xa5, 0xf1, 2, 0x60, 0x8c, 0x9e, 0xeb,
            0xac,
        ];
        for (pid, direction) in [(14, -1i32), (10, 1)] {
            bytes.extend(name);
            bytes.extend(u32::to_le_bytes(pid));
            bytes.extend(direction.to_le_bytes());
        }
        let (key, descending) = first_order(&bytes).unwrap();
        assert_eq!((key.pid, descending), (14, true));
        assert_eq!(first_order(&bytes[..20]), None);
        bytes[0] = 0;
        assert_eq!(first_order(&bytes), None);
    }

    #[test]
    fn col_info_validates_header_length_and_record_stride() {
        let mut bytes = HEADER.to_vec();
        bytes.extend([1, 0, 0, 0, 24, 0, 0, 0]);
        bytes.extend([
            0x30, 0xf1, 0x25, 0xb7, 0xef, 0x47, 0x1a, 0x10, 0xa5, 0xf1, 2, 0x60, 0x8c, 0x9e, 0xeb,
            0xac, 10, 0, 0, 0, 0x32, 1, 0, 0,
        ]);
        let (key, width) = records(&bytes).unwrap().next().unwrap();
        assert_eq!(
            key.fmtid,
            GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac)
        );
        assert_eq!(key.pid, 10);
        assert_eq!(width, 306);
        for (offset, wrong) in [(0, 0), (8, 1), (16, 0), (17, 1), (20, 20)] {
            let mut invalid = bytes.clone();
            invalid[offset] = wrong;
            assert!(records(&invalid).is_none());
        }
        assert!(records(&bytes[..bytes.len() - 1]).is_none());
        bytes.push(0);
        assert!(records(&bytes).is_none());
    }
}
