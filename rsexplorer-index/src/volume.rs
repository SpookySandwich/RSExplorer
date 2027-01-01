//! Raw access to an NTFS volume, which needs an administrator or SYSTEM. It provides one fast sequential read
//! of the whole $MFT, single-record reads through the file system (current, unlike the disk's copy of the MFT,
//! which can lag a few seconds), and the USN change journal.

#![forbid(unsafe_code)]
#![deny(clippy::indexing_slicing)]

use crate::le;
use crate::num;
use crate::record::{self, Geometry, Parsed, Run};
use crate::tree::{Builder, FIRST_USER_RECORD, ROOT, RecordState, Tree, split_ref};
use crate::win::{self, AlignedBuf, SyncHandle};
use rayon::prelude::*;
use std::io;
use std::sync::mpsc;
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::FILE_FLAG_NO_BUFFERING;
use windows::Win32::System::Ioctl::{CREATE_USN_JOURNAL_DATA, READ_USN_JOURNAL_DATA_V1};

/// Bytes per sequential read of the $MFT.
const CHUNK: u64 = 8 << 20;
const ERROR_INVALID_PARAMETER: i32 = 87;
const ERROR_JOURNAL_DELETE_IN_PROGRESS: i32 = 1178;
const ERROR_JOURNAL_NOT_ACTIVE: i32 = 1179;
const ERROR_JOURNAL_ENTRY_DELETED: i32 = 1181;

/// A stretch of the $MFT: (offset in the $MFT, offset on disk, length), in bytes.
pub(crate) type Extent = (u64, u64, u64);

/// Where the journal stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Journal {
    pub id: u64,
    pub first_usn: i64,
    pub next_usn: i64,
}

#[derive(Debug)]
pub(crate) enum JournalError {
    /// The needed records are gone because the journal wrapped past them or was deleted or recreated.
    Lost,
    Io(io::Error),
}

pub(crate) struct Volume {
    handle: SyncHandle,
    pub letter: char,
    pub geometry: Geometry,
    pub serial: u64,
    /// How much of the $MFT holds records (the rest was never written).
    mft_valid: u64,
}

/// The drives the index reads, by letter: NTFS ones that stay in the PC. The index keeps a drive open as long as it
/// follows it, and Windows doesn't let go of an open drive that its user wants to unplug.
pub(crate) fn drives() -> Vec<char> {
    win::fixed_drives()
        .filter(|letter| {
            win::file_system(&format!(r"{letter}:\")).is_ok_and(|name| name == "NTFS")
                && !open_volume(*letter, 0, 0)
                    .and_then(|volume| win::can_be_unplugged(&volume))
                    .unwrap_or(false)
        })
        .collect()
}

/// Opens the volume itself with `access` and `flags`, which needs an administrator. Other programs can keep using it.
///
/// # Errors
///
/// Any error from opening `\\.\X:`, such as `PermissionDenied` when the caller isn't an administrator.
fn open_volume(letter: char, access: u32, flags: u32) -> io::Result<SyncHandle> {
    SyncHandle::open(format!(r"\\.\{letter}:"), access, flags)
}

impl Volume {
    /// Opens the volume `letter` and reads its geometry.
    ///
    /// # Errors
    ///
    /// Any error from opening the volume or asking it for its data, and an error when its record or cluster size
    /// can't be right.
    pub(crate) fn open(letter: char) -> io::Result<Volume> {
        let handle = open_volume(letter, GENERIC_READ.0, FILE_FLAG_NO_BUFFERING.0)?;
        let data = win::ntfs_volume_data(&handle)?;
        let geometry = Geometry {
            bytes_per_sector: data.BytesPerSector,
            bytes_per_cluster: data.BytesPerCluster,
            record_size: data.BytesPerFileRecordSegment,
            mft_lcn: data.MftStartLcn.cast_unsigned(),
            total_sectors: data.NumberSectors.cast_unsigned(),
        };
        if geometry.record_size < 1024 || !geometry.record_size.is_power_of_two() || geometry.bytes_per_cluster == 0 {
            return Err(io::Error::other(format!("unexpected NTFS geometry {geometry:?}")));
        }
        Ok(Volume {
            handle,
            letter,
            geometry,
            serial: data.VolumeSerialNumber.cast_unsigned(),
            mft_valid: data.MftValidDataLength.cast_unsigned(),
        })
    }

    /// Reads `buf.len()` bytes at `offset` (both sector-aligned, as unbuffered reads require).
    ///
    /// # Errors
    ///
    /// Any error from reading the volume at `offset`.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if win::read_at(&self.handle, offset, buf)? != buf.len() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "short read from the volume",
            ));
        }
        Ok(())
    }

    fn cluster(&self) -> u64 {
        u64::from(self.geometry.bytes_per_cluster)
    }

    /// Reads `buf.len()` bytes at any `offset`. Unbuffered reads must be aligned, so this reads whole units, a
    /// cluster or 4 KB if that is larger, and copies the requested bytes out of them.
    ///
    /// # Errors
    ///
    /// Any error from `read_at`, and an error when the bytes read don't reach what was asked for.
    fn read_bytes(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let unit = self.cluster().max(4096);
        let before = offset % unit;
        let len = (before + buf.len() as u64).div_ceil(unit) * unit;
        let from = num::usize_from_u64(before);
        let mut units = AlignedBuf::new(num::usize_from_u64(len));
        self.read_at(offset - before, &mut units)?;
        let bytes = units.get(from..from + buf.len());
        buf.copy_from_slice(bytes.ok_or_else(past_the_buffer)?);
        Ok(())
    }

    /// Where the $MFT's bytes are on disk, and its size.
    ///
    /// # Errors
    ///
    /// Any error from reading the $MFT's first record, an error when that record is damaged or its size is missing,
    /// and one when part of the $MFT can't be found.
    fn mft_layout(&self) -> io::Result<(Vec<Extent>, u64)> {
        let record_size = self.geometry.record_size as usize;
        let start = self.geometry.mft_lcn * self.cluster();
        let mut first = vec![0; record_size];
        self.read_bytes(start, &mut first)?;
        if !record::apply_fixups(&mut first, true) {
            if let Ok(Some(mut fs_first)) = self.file_record(0) {
                if record::apply_fixups(&mut fs_first, false) {
                    first = fs_first;
                } else {
                    return Err(io::Error::other("the $MFT's own record is damaged"));
                }
            } else {
                return Err(io::Error::other("the $MFT's own record is damaged"));
            }
        }
        let mut extents = record::data_extents(&first);
        // A very fragmented $MFT continues its run list in extension records named by its attribute list.
        // Those records lie in the part of the $MFT already mapped, or are read directly through the file
        // system driver.
        if let Some(parsed) = record::parse(&mut first.clone(), false) {
            let list = match parsed.attribute_list {
                Some(record::AttributeList::Resident(list)) => Some(list),
                Some(record::AttributeList::NonResident { runs, size }) => Some(self.read_runs(&runs, size)?),
                None => None,
            };
            if let Some(list) = list {
                let mut pending = record::extension_records(&list, 0);
                // First try reading each extension record via the NTFS driver, which works even when
                // the base $DATA extent itself was moved into an extension record (e.g. record 15).
                pending.retain(|&number| {
                    if let Ok(Some(mut ext)) = self.file_record(number)
                        && record::apply_fixups(&mut ext, false)
                    {
                        if extends_mft(&ext) {
                            extents.extend(record::data_extents(&ext));
                        }
                        return false;
                    }
                    true
                });
                // Fallback for records not returned by the driver: resolve iteratively as extents grow.
                loop {
                    let before = pending.len();
                    let layout = self.byte_extents(&extents);
                    pending.retain(|&number| {
                        let at = number * record_size as u64;
                        let disk_offset = layout
                            .iter()
                            .find(|&&(from, _, len)| at >= from && at < from + len)
                            .map(|&(from, disk, _)| disk + (at - from))
                            .or_else(|| (number < 16).then_some(start + at));
                        let Some(offset) = disk_offset else { return true };
                        let mut ext = vec![0; record_size];
                        if self.read_bytes(offset, &mut ext).is_err() {
                            return true;
                        }
                        if record::apply_fixups(&mut ext, true) && extends_mft(&ext) {
                            extents.extend(record::data_extents(&ext));
                        }
                        false
                    });
                    if pending.is_empty() || pending.len() == before {
                        break;
                    }
                }
            }
        }
        extents.sort_by_key(|e| e.0);
        let bytes = self.byte_extents(&extents);
        let size = extents
            .iter()
            .find_map(|e| e.1)
            .ok_or_else(|| io::Error::other("the $MFT has no size"))?;
        // Every record must be mapped. A hole would silently leave its records out of the index.
        let wanted = size.min(if self.mft_valid > 0 { self.mft_valid } else { size });
        let mut mapped = 0;
        for &(at, _, len) in &bytes {
            if at > mapped {
                break;
            }
            mapped = mapped.max(at + len);
        }
        if mapped < wanted {
            return Err(io::Error::other("part of the $MFT can't be found"));
        }
        Ok((bytes, size))
    }

    fn byte_extents(&self, extents: &[(u64, Option<u64>, Vec<Run>)]) -> Vec<Extent> {
        byte_extents(self.cluster(), extents)
    }

    /// Fills `buf` with the $MFT's bytes from `start`, whichever extents they're in.
    ///
    /// # Errors
    ///
    /// Any error from reading the volume.
    fn read_mft(&self, layout: &[Extent], start: u64, buf: &mut [u8]) -> io::Result<()> {
        let end = start + buf.len() as u64;
        let covered: u64 = layout
            .iter()
            .map(|&(at, _, len)| (at + len).min(end).saturating_sub(at.max(start)))
            .sum();
        if covered < buf.len() as u64 {
            buf.fill(0); // holes must not keep the last chunk's records
        }
        for &(at, disk, len) in layout {
            let (from, to) = (at.max(start), (at + len).min(end));
            if from < to {
                let offset = disk + (from - at);
                let dst = buf.get_mut(num::usize_from_u64(from - start)..num::usize_from_u64(to - start));
                let dst = dst.ok_or_else(past_the_buffer)?;
                // Unbuffered reads on 4Kn drives require 4096-byte buffer, offset, and length alignment.
                if (from - start).is_multiple_of(4096) && dst.len().is_multiple_of(4096) && offset.is_multiple_of(4096)
                {
                    self.read_at(offset, dst)?;
                } else {
                    self.read_bytes(offset, dst)?;
                }
            }
        }
        Ok(())
    }

    /// Reads every record of the $MFT in one sequential pass, parsing in parallel while the next chunk is read,
    /// and builds the index. `progress` receives (records read, total records) and returns false to stop. With the
    /// index come the numbers of the records that couldn't be read, which it doesn't hold.
    ///
    /// # Errors
    ///
    /// Any error from reading the $MFT, and `Interrupted` when `progress` says to stop.
    pub(crate) fn scan(&self, progress: &(dyn Fn(u64, u64) -> bool + Sync)) -> io::Result<(Tree, Vec<u32>)> {
        let (layout, size) = self.mft_layout()?;
        let record_size = u64::from(self.geometry.record_size);
        let record_len = num::usize_from_u64(record_size);
        let total = size.min(if self.mft_valid > 0 { self.mft_valid } else { size }) / record_size;
        let end = total * record_size;
        let unit = self.cluster().max(record_size).max(4096);
        let piece = (CHUNK / unit).max(1) * unit;
        let pieces: Vec<(u64, u64)> = (0..end.div_ceil(piece))
            .map(|i| (i * piece, (end - i * piece).min(piece)))
            .collect();
        let mut builder = Builder::new(num::usize_from_u64(total));
        // Records with the FILE signature that didn't parse, torn mid-write on a busy drive, are reread
        // through the file system after the pass.
        let mut torn = Vec::new();

        std::thread::scope(|scope| {
            let (full_tx, full_rx) = mpsc::sync_channel::<io::Result<(u64, AlignedBuf, usize)>>(2);
            let (free_tx, free_rx) = mpsc::channel::<AlignedBuf>();
            for _ in 0..3 {
                let _ = free_tx.send(AlignedBuf::new(num::usize_from_u64(piece)));
            }
            let layout = &layout;
            scope.spawn(move || {
                for (start, len) in pieces {
                    let Ok(mut buf) = free_rx.recv() else { return };
                    let read = len.div_ceil(unit) * unit;
                    let result = buf
                        .get_mut(..num::usize_from_u64(read))
                        .ok_or_else(past_the_buffer)
                        .and_then(|piece| self.read_mft(layout, start, piece))
                        .map(|()| (start, buf, num::usize_from_u64(len)));
                    let failed = result.is_err();
                    if full_tx.send(result).is_err() || failed {
                        return;
                    }
                }
            });
            for item in full_rx {
                let (start, mut buf, len) = item?;
                let first = start / record_size;
                let parsed: Vec<Option<Parsed>> = buf
                    .get_mut(..len)
                    .ok_or_else(past_the_buffer)?
                    .par_chunks_mut(num::usize_from_u64(record_size))
                    .map(|r| record::parse(r, true))
                    .collect();
                for (i, parsed) in parsed.into_iter().enumerate() {
                    let number = first + i as u64;
                    if let Some(parsed) = parsed {
                        merge(&mut builder, number, parsed);
                    } else if buf.get(i * record_len..i * record_len + 4) == Some(b"FILE") {
                        torn.push(number);
                    }
                }
                let _ = free_tx.send(buf);
                if !progress((first + (len as u64 / record_size)).min(total), total) {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
                }
            }
            Ok::<(), io::Error>(())
        })?;
        let left_out = reread_torn(torn, &mut builder, |number| self.file_record(number));
        Ok((builder.finish(), left_out))
    }

    /// A record as the file system has it now, not the possibly older copy on disk. `None` when it isn't in
    /// use.
    ///
    /// # Errors
    ///
    /// Any error from asking the file system for the record.
    fn file_record(&self, number: u64) -> io::Result<Option<Vec<u8>>> {
        // The output header is 12 bytes; Windows wants room for its padded size plus a record.
        let mut out = vec![0u8; 16 + self.geometry.record_size as usize];
        let len = win::ntfs_file_record(&self.handle, number, &mut out)?;
        Ok(record_in(&out, len, number))
    }

    /// The current state of record `number`. `None` for a deleted file or one the index doesn't keep.
    ///
    /// # Errors
    ///
    /// Any error from reading the record or the file's attributes, other than that the record is gone, and
    /// `InvalidData` when what was read is no record.
    pub(crate) fn record_state(&self, number: u32) -> io::Result<Option<RecordState>> {
        state_with(
            number,
            |number| self.file_record(number),
            |runs, size| self.read_runs(runs, size),
        )
    }

    /// The bytes of a non-resident attribute.
    ///
    /// # Errors
    ///
    /// An error when `size` is more than an attribute list can be, when a run lies past any volume's end, or when the
    /// volume can't be read.
    fn read_runs(&self, runs: &[Run], size: u64) -> io::Result<Vec<u8>> {
        // Only attribute lists are read this way, and NTFS keeps those under 256 KiB.
        if size > 256 << 10 {
            return Err(io::Error::other("an attribute list is too big"));
        }
        let mut out = Vec::new();
        for run in runs {
            if out.len() as u64 >= size || run.clusters > (64 << 20) / self.cluster() {
                break;
            }
            let len = num::usize_from_u64(run.clusters * self.cluster());
            match run.lcn {
                Some(lcn) => {
                    let at = lcn
                        .checked_mul(self.cluster())
                        .ok_or_else(|| io::Error::other("an attribute list lies past any volume's end"))?;
                    let mut bytes = vec![0; len];
                    self.read_bytes(at, &mut bytes)?;
                    out.extend(bytes);
                }
                None => out.resize(out.len() + len, 0),
            }
        }
        out.truncate(num::usize_from_u64(size));
        Ok(out)
    }

    /// The journal's position, or None when the volume has none.
    ///
    /// # Errors
    ///
    /// Any error from asking the volume for its journal, other than that it has none.
    pub(crate) fn journal(&self) -> io::Result<Option<Journal>> {
        match win::query_usn_journal(&self.handle) {
            Ok(data) => Ok(Some(Journal {
                id: data.UsnJournalID,
                first_usn: data.FirstUsn,
                next_usn: data.NextUsn,
            })),
            Err(e)
                if matches!(
                    e.raw_os_error(),
                    Some(ERROR_JOURNAL_NOT_ACTIVE | ERROR_JOURNAL_DELETE_IN_PROGRESS)
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// Turns the journal on, with Windows' own default size (32 MiB). That changes the volume, so it
    /// takes a handle with write access.
    ///
    /// # Errors
    ///
    /// Any error from opening the volume with write access or turning the journal on.
    pub(crate) fn create_journal(&self) -> io::Result<()> {
        let handle = open_volume(self.letter, GENERIC_READ.0 | GENERIC_WRITE.0, 0)?;
        let input = CREATE_USN_JOURNAL_DATA {
            MaximumSize: 32 << 20,
            AllocationDelta: 8 << 20,
        };
        win::create_usn_journal(&handle, &input)
    }

    /// A second handle on the volume for waiting on the journal (`Waiter`): a blocking read holds its handle's
    /// file object, so it can't share the one the index reads records through.
    ///
    /// # Errors
    ///
    /// Any error from opening the volume a second time.
    pub(crate) fn waiter(&self) -> io::Result<Waiter> {
        let handle = open_volume(self.letter, GENERIC_READ.0, 0)?;
        Ok(Waiter { handle })
    }

    /// Reads journal records from `start` into `buf`; returns the bytes filled (the next USN, then
    /// records, as `usn::parse_page` takes them).
    ///
    /// # Errors
    ///
    /// `Lost` when the records at `start` are gone (the journal was deleted, or wrapped past them), and `Io` for any
    /// other error from reading it.
    pub(crate) fn read_journal(&self, start: i64, id: u64, buf: &mut [u8]) -> Result<usize, JournalError> {
        let input = READ_USN_JOURNAL_DATA_V1 {
            StartUsn: start,
            ReasonMask: u32::MAX,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            BytesToWaitFor: 0,
            UsnJournalID: id,
            MinMajorVersion: 2,
            MaxMajorVersion: 3,
        };
        win::read_usn_journal(&self.handle, &input, buf).map_err(|e| match e.raw_os_error() {
            Some(
                ERROR_JOURNAL_ENTRY_DELETED
                | ERROR_JOURNAL_DELETE_IN_PROGRESS
                | ERROR_JOURNAL_NOT_ACTIVE
                | ERROR_INVALID_PARAMETER,
            ) => JournalError::Lost,
            _ => JournalError::Io(e),
        })
    }
}

/// [`Volume::record_state`] with the reads given: a record by its number, and an attribute's bytes by its runs.
///
/// # Errors
///
/// As [`Volume::record_state`].
fn state_with(
    number: u32,
    read: impl Fn(u64) -> io::Result<Option<Vec<u8>>>,
    read_runs: impl Fn(&[Run], u64) -> io::Result<Vec<u8>>,
) -> io::Result<Option<RecordState>> {
    let parse = |mut bytes: Vec<u8>| {
        record::parse(&mut bytes, false)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a file record is damaged"))
    };
    let Some(bytes) = read(u64::from(number))? else {
        return Ok(None);
    };
    let parsed = parse(bytes)?;
    if !parsed.in_use || parsed.base != 0 {
        return Ok(None);
    }
    let mut state = RecordState {
        seq: parsed.seq,
        dir: parsed.dir,
        modified: parsed.modified.unwrap_or(0),
        names: parsed.names.into_iter().map(|n| (n.parent, n.name)).collect(),
        ..RecordState::default()
    };
    let mut size = parsed.size;
    // Names and the data stream can sit in extension records, listed in the attribute list.
    let list = match parsed.attribute_list {
        Some(record::AttributeList::Resident(list)) => list,
        Some(record::AttributeList::NonResident { runs, size }) => read_runs(&runs, size)?,
        None => Vec::new(),
    };
    for ext in record::extension_records(&list, u64::from(number)) {
        let Some(bytes) = read(ext)? else {
            continue;
        };
        let parsed = parse(bytes)?;
        if !parsed.in_use || split_ref(parsed.base).0 != u64::from(number) {
            continue;
        }
        state.names.extend(parsed.names.into_iter().map(|n| (n.parent, n.name)));
        size = size.or(parsed.size);
    }
    state.size = size.unwrap_or(0);
    Ok(Some(state))
}

/// A volume handle that waits for the journal to have news and can be told from another thread to stop
/// waiting.
pub(crate) struct Waiter {
    handle: SyncHandle,
}

impl Waiter {
    /// Blocks until the journal has a record at or after `start`, at once if it already has, then returns the
    /// bytes read into `buf`: the next USN and whatever records fit. An error also ends the wait, when the
    /// journal went away, its records at `start` were deleted, the volume left, or `cancel` was called.
    ///
    /// # Errors
    ///
    /// When the journal went away, its records at `start` were deleted, the volume left, `cancel` was called, or the
    /// journal can't be read.
    pub(crate) fn wait(&self, start: i64, id: u64, buf: &mut [u8]) -> io::Result<usize> {
        let input = READ_USN_JOURNAL_DATA_V1 {
            StartUsn: start,
            ReasonMask: u32::MAX,
            ReturnOnlyOnClose: 0,
            // 0 with a byte count to wait for: no time-out.
            Timeout: 0,
            BytesToWaitFor: 1,
            UsnJournalID: id,
            MinMajorVersion: 2,
            MaxMajorVersion: 3,
        };
        win::read_usn_journal(&self.handle, &input, buf)
    }

    /// Ends a `wait` in progress on another thread (its call fails with `ERROR_OPERATION_ABORTED`). One that
    /// hasn't begun yet isn't caught: the caller repeats it until the thread has stopped.
    pub(crate) fn cancel(&self) {
        win::cancel_io(&self.handle);
    }
}

/// The error for a range outside a read buffer.
fn past_the_buffer() -> io::Error {
    io::Error::other("a read went past its buffer")
}

/// Where a file's extents lie in bytes, from its runs in clusters of `cluster` bytes (sparse runs take room in
/// the file and none on the disk). Every extent ends inside what a u64 can say, in the file and on the disk: a
/// run that would not is damage, and it and the runs after it map nothing (the hole fails the scan, as any hole
/// in the $MFT does).
pub(crate) fn byte_extents(cluster: u64, extents: &[(u64, Option<u64>, Vec<Run>)]) -> Vec<Extent> {
    let mut out = Vec::new();
    for (vcn, _, runs) in extents {
        let Some(mut at) = vcn.checked_mul(cluster) else {
            continue;
        };
        for run in runs {
            let Some((len, end)) = run
                .clusters
                .checked_mul(cluster)
                .and_then(|len| Some((len, at.checked_add(len)?)))
            else {
                break;
            };
            if let Some(lcn) = run.lcn {
                let Some(disk) = lcn.checked_mul(cluster).filter(|disk| disk.checked_add(len).is_some()) else {
                    break;
                };
                out.push((at, disk, len));
            }
            at = end;
        }
    }
    out
}

/// Whether an extension record belongs to the $MFT itself (record 0), so its $DATA runs are the $MFT's. A
/// damaged attribute list must not map in another file's runs.
pub(crate) fn extends_mft(record: &[u8]) -> bool {
    record::header(record).is_some_and(|h| split_ref(h.base).0 == 0)
}

/// Adds one scanned record to the index being built: a base record as itself, an extension record's
/// names and data size to its base record.
pub(crate) fn merge(builder: &mut Builder, number: u64, parsed: Parsed) {
    if !parsed.in_use {
        return;
    }
    let Some(number) = u32::try_from(number).ok().filter(|&n| n != u32::MAX) else {
        return;
    };
    let owner = if parsed.base == 0 {
        builder.record(number, parsed.seq, parsed.dir, parsed.modified.unwrap_or(0));
        number
    } else {
        match u32::try_from(split_ref(parsed.base).0) {
            Ok(base) if base != u32::MAX => base,
            _ => return,
        }
    };
    if let Some(size) = parsed.size {
        builder.size(owner, size);
    }
    for name in parsed.names {
        builder.name(owner, name.parent, &name.name);
    }
}

/// The record in the first `len` bytes of `out`, which `FSCTL_GET_NTFS_FILE_RECORD` wrote, when it is record
/// `number`. For a record not in use, NTFS answers with the closest one before it that is. The bytes are the number
/// of the record given (its sequence number in the top 16 bits), the record's length, then the record.
fn record_in(out: &[u8], len: usize, number: u64) -> Option<Vec<u8>> {
    let (returned, size) = (le::u64_at(out, 0)?, le::u32_at(out, 8)?);
    let (returned, size) = (returned & 0xFFFF_FFFF_FFFF, size as usize);
    if returned != number || len < 12 {
        return None;
    }
    out.get(12..(12 + size).min(len)).map(<[u8]>::to_vec)
}

/// Merges the torn records `read` can give again, and returns those it can't: those the disk couldn't give, and
/// those that still don't parse.
fn reread_torn(
    torn: Vec<u64>,
    builder: &mut Builder,
    mut read: impl FnMut(u64) -> io::Result<Option<Vec<u8>>>,
) -> Vec<u32> {
    torn.into_iter()
        .filter(|&number| match read(number) {
            Ok(Some(mut clean)) => match record::parse(&mut clean, false) {
                Some(parsed) => {
                    merge(builder, number, parsed);
                    false
                }
                None => true,
            },
            // Not in use any more: there is nothing to index.
            Ok(None) => false,
            Err(_) => true,
        })
        .filter_map(|number| u32::try_from(number).ok())
        // NTFS's own files are not in the index.
        .filter(|&number| number >= FIRST_USER_RECORD || number == ROOT)
        .collect()
}
