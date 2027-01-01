//! Volumes read whole: raw reads, what NTFS says about a volume and its records, and the change journal.

use super::{Handle, SyncHandle, os_error};
use crate::{le, num};
use std::io;
use std::mem::offset_of;
use windows::Win32::Storage::FileSystem::{
    BusType1394, BusTypeFileBackedVirtual, BusTypeMmc, BusTypeSd, BusTypeUsb, ReadFile,
};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, OVERLAPPED};
use windows::Win32::System::Ioctl::{
    CREATE_USN_JOURNAL_DATA, FSCTL_CREATE_USN_JOURNAL, FSCTL_GET_NTFS_FILE_RECORD, FSCTL_GET_NTFS_VOLUME_DATA,
    FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL, IOCTL_STORAGE_QUERY_PROPERTY, NTFS_FILE_RECORD_INPUT_BUFFER,
    NTFS_VOLUME_DATA_BUFFER, PropertyStandardQuery, READ_USN_JOURNAL_DATA_V1, STORAGE_DEVICE_DESCRIPTOR,
    STORAGE_PROPERTY_QUERY, StorageDeviceProperty, USN_JOURNAL_DATA_V0,
};

/// Reads into `buf` from byte `offset` of `file`: how many bytes it read. On a volume opened without buffering,
/// `offset`, the buffer's address and its length must be whole sectors.
///
/// # Errors
///
/// Any error from the read, such as `ERROR_HANDLE_EOF` from past the end.
pub(crate) fn read_at(file: &SyncHandle, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    let mut overlapped = OVERLAPPED::default();
    let [l0, l1, l2, l3, h0, h1, h2, h3] = offset.to_le_bytes();
    overlapped.Anonymous.Anonymous.Offset = u32::from_le_bytes([l0, l1, l2, l3]);
    overlapped.Anonymous.Anonymous.OffsetHigh = u32::from_le_bytes([h0, h1, h2, h3]);
    let mut read = 0;
    // SAFETY: `file` is synchronous, so the read is over when the call returns: `overlapped` only says where to read.
    // The buffer goes as a slice and `read` is a local.
    unsafe { ReadFile(file.raw(), Some(buf), Some(&raw mut read), Some(&raw mut overlapped)) }.map_err(os_error)?;
    Ok(read as usize)
}

/// For a control code that takes no input.
const NO_INPUT: Option<&()> = None;

/// `DeviceIoControl` with `code` on `file`, its input a structure (or [`NO_INPUT`]): how many bytes it wrote to
/// `output`.
///
/// # Safety
/// `code` must read nothing but its input and write nothing but `output`, and `I` must hold no pointers.
///
/// # Errors
///
/// Any error from the call.
unsafe fn control<I>(file: &SyncHandle, code: u32, input: Option<&I>, output: &mut [u8]) -> io::Result<usize> {
    let mut returned = 0u32;
    // SAFETY: the input is a live structure, passed by its address and its size: Windows reads it as it is, and no
    // slice of bytes is made of it here (a structure's padding isn't bytes Rust may read). The output goes with its
    // slice's length, and by this function's contract the code touches nothing else. `file` is synchronous, so the
    // call is over when it returns.
    unsafe {
        DeviceIoControl(
            file.raw(),
            code,
            input.map(|input| std::ptr::from_ref::<I>(input).cast()),
            input.map_or(0, |_| num::size_u32::<I>()),
            (!output.is_empty()).then_some(output.as_mut_ptr().cast()),
            u32::try_from(output.len()).unwrap_or(u32::MAX),
            Some(&raw mut returned),
            None,
        )
    }
    .map_err(os_error)?;
    Ok(returned as usize)
}

/// Whether the drive a volume is on is made to come and go: USB and FireWire disks, memory cards and disk images. It
/// asks for a description of the device, for which `volume` needs no access to what is on it.
///
/// # Errors
///
/// Any error from `IOCTL_STORAGE_QUERY_PROPERTY`, such as for a volume that several disks make up.
pub(crate) fn can_be_unplugged(volume: &SyncHandle) -> io::Result<bool> {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    // The device's names follow the structure, as far as there is room.
    let mut bytes = [0u8; 1024];
    // SAFETY: the code reads only `query`, a structure of integers, and writes only to `bytes`.
    let len = unsafe { control(volume, IOCTL_STORAGE_QUERY_PROPERTY, Some(&query), &mut bytes) }?;
    Ok(unplugs(bytes.get(..len).unwrap_or_default()))
}

/// [`can_be_unplugged`] as the bytes of a `STORAGE_DEVICE_DESCRIPTOR` say.
fn unplugs(bytes: &[u8]) -> bool {
    let removable = bytes.get(offset_of!(STORAGE_DEVICE_DESCRIPTOR, RemovableMedia));
    let bus = le::u32_at(bytes, offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType));
    removable.is_some_and(|&yes| yes != 0)
        || [BusTypeUsb, BusType1394, BusTypeSd, BusTypeMmc, BusTypeFileBackedVirtual]
            .iter()
            .any(|kind| bus == Some(kind.0.cast_unsigned()))
}

/// What an NTFS volume says about itself: its serial number, its sizes and where its $MFT is.
///
/// # Errors
///
/// Any error from `FSCTL_GET_NTFS_VOLUME_DATA`, such as for a volume that isn't NTFS.
pub(crate) fn ntfs_volume_data(volume: &SyncHandle) -> io::Result<NTFS_VOLUME_DATA_BUFFER> {
    let mut bytes = [0u8; size_of::<NTFS_VOLUME_DATA_BUFFER>()];
    // SAFETY: the code takes no input and writes only to `bytes`.
    unsafe { control(volume, FSCTL_GET_NTFS_VOLUME_DATA, NO_INPUT, &mut bytes) }?;
    Ok(ntfs_volume_data_in(&bytes))
}

/// The `NTFS_VOLUME_DATA_BUFFER` in the bytes `FSCTL_GET_NTFS_VOLUME_DATA` wrote, each field read at its own offset.
/// A field past the end of `bytes` is 0.
fn ntfs_volume_data_in(bytes: &[u8]) -> NTFS_VOLUME_DATA_BUFFER {
    let i64_at = |at| le::i64_at(bytes, at).unwrap_or(0);
    let u32_at = |at| le::u32_at(bytes, at).unwrap_or(0);
    NTFS_VOLUME_DATA_BUFFER {
        VolumeSerialNumber: i64_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, VolumeSerialNumber)),
        NumberSectors: i64_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, NumberSectors)),
        TotalClusters: i64_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, TotalClusters)),
        FreeClusters: i64_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, FreeClusters)),
        TotalReserved: i64_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, TotalReserved)),
        BytesPerSector: u32_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, BytesPerSector)),
        BytesPerCluster: u32_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, BytesPerCluster)),
        BytesPerFileRecordSegment: u32_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, BytesPerFileRecordSegment)),
        ClustersPerFileRecordSegment: u32_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, ClustersPerFileRecordSegment)),
        MftValidDataLength: i64_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, MftValidDataLength)),
        MftStartLcn: i64_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, MftStartLcn)),
        Mft2StartLcn: i64_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, Mft2StartLcn)),
        MftZoneStart: i64_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, MftZoneStart)),
        MftZoneEnd: i64_at(offset_of!(NTFS_VOLUME_DATA_BUFFER, MftZoneEnd)),
    }
}

/// Reads record `number` into `out` as the file system has it now: how many bytes it wrote. They are an
/// `NTFS_FILE_RECORD_OUTPUT_BUFFER`: the number of the record given, the record's length, then the record.
///
/// # Errors
///
/// Any error from `FSCTL_GET_NTFS_FILE_RECORD`.
pub(crate) fn ntfs_file_record(volume: &SyncHandle, number: u64, out: &mut [u8]) -> io::Result<usize> {
    let input = NTFS_FILE_RECORD_INPUT_BUFFER {
        FileReferenceNumber: number.cast_signed(),
    };
    // SAFETY: the code reads only `input`, one integer, and writes only to `out`.
    unsafe { control(volume, FSCTL_GET_NTFS_FILE_RECORD, Some(&input), out) }
}

/// Where the volume's change journal stands.
///
/// # Errors
///
/// Any error from `FSCTL_QUERY_USN_JOURNAL`, such as `ERROR_JOURNAL_NOT_ACTIVE` for a volume without one.
pub(crate) fn query_usn_journal(volume: &SyncHandle) -> io::Result<USN_JOURNAL_DATA_V0> {
    let mut bytes = [0u8; size_of::<USN_JOURNAL_DATA_V0>()];
    // SAFETY: the code takes no input and writes only to `bytes`.
    unsafe { control(volume, FSCTL_QUERY_USN_JOURNAL, NO_INPUT, &mut bytes) }?;
    Ok(usn_journal_data_in(&bytes))
}

/// The `USN_JOURNAL_DATA_V0` in the bytes `FSCTL_QUERY_USN_JOURNAL` wrote, each field read at its own offset. A field
/// past the end of `bytes` is 0.
fn usn_journal_data_in(bytes: &[u8]) -> USN_JOURNAL_DATA_V0 {
    let u64_at = |at| le::u64_at(bytes, at).unwrap_or(0);
    let i64_at = |at| le::i64_at(bytes, at).unwrap_or(0);
    USN_JOURNAL_DATA_V0 {
        UsnJournalID: u64_at(offset_of!(USN_JOURNAL_DATA_V0, UsnJournalID)),
        FirstUsn: i64_at(offset_of!(USN_JOURNAL_DATA_V0, FirstUsn)),
        NextUsn: i64_at(offset_of!(USN_JOURNAL_DATA_V0, NextUsn)),
        LowestValidUsn: i64_at(offset_of!(USN_JOURNAL_DATA_V0, LowestValidUsn)),
        MaxUsn: i64_at(offset_of!(USN_JOURNAL_DATA_V0, MaxUsn)),
        MaximumSize: u64_at(offset_of!(USN_JOURNAL_DATA_V0, MaximumSize)),
        AllocationDelta: u64_at(offset_of!(USN_JOURNAL_DATA_V0, AllocationDelta)),
    }
}

/// Turns the volume's change journal on, or resizes it, as `data` says.
///
/// # Errors
///
/// Any error from `FSCTL_CREATE_USN_JOURNAL`, such as for a handle without write access.
pub(crate) fn create_usn_journal(volume: &SyncHandle, data: &CREATE_USN_JOURNAL_DATA) -> io::Result<()> {
    // SAFETY: the code reads only `data`, two integers, and writes nothing.
    unsafe { control(volume, FSCTL_CREATE_USN_JOURNAL, Some(data), &mut []) }.map(|_| ())
}

/// Reads change journal records into `out` as `ask` says: how many bytes it wrote, the next USN and then whole
/// records. With `BytesToWaitFor` set it waits for records to come, until [`cancel_io`] on the handle.
///
/// # Errors
///
/// Any error from `FSCTL_READ_USN_JOURNAL`, such as `ERROR_JOURNAL_ENTRY_DELETED` when the records asked for are gone.
pub(crate) fn read_usn_journal(
    volume: &SyncHandle,
    ask: &READ_USN_JOURNAL_DATA_V1,
    out: &mut [u8],
) -> io::Result<usize> {
    // SAFETY: the code reads only `ask`, a structure of integers, and writes only to `out`.
    unsafe { control(volume, FSCTL_READ_USN_JOURNAL, Some(ask), out) }
}

/// Cancels every call of this process that waits on `file`, such as a [`read_usn_journal`] waiting for records on
/// another thread. A call that hasn't begun yet isn't caught.
pub(crate) fn cancel_io(file: &Handle) {
    // It fails when no call is waiting, which leaves nothing to cancel.
    // SAFETY: `file` is open as long as the reference lives, and with no `OVERLAPPED` every call on it is cancelled.
    let _ = unsafe { CancelIoEx(file.raw(), None) };
}
