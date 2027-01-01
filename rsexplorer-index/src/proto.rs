//! The pipe protocol between the program and the service. A connection carries requests, each a u32 length then a
//! JSON object. The answer is a series of frames, each a u32 length, a kind byte and a payload. Payloads are JSON
//! messages, or a compact binary form for what a search found (thousands of paths per frame).

#![forbid(unsafe_code)]

use crate::wanted::Test;
use crate::{le, wtf8};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::path::PathBuf;

/// Frame kind of a JSON `Message`.
pub(crate) const FRAME_JSON: u8 = 1;
/// A frame of hits (`encode_hit`). Its number changes with the layout of a hit. A program that gets one of another version
/// then knows that it can't read the answer, and reads the folders until it has put the service up to date.
pub(crate) const FRAME_HITS: u8 = 3;
/// Larger requests are refused before they are read. It fits in the pipe's buffer, so sending one never waits.
pub(crate) const MAX_REQUEST: usize = 256 << 10;
/// The longest frame a reader accepts, in bytes, the kind included in its u32 length.
pub(crate) const MAX_FRAME: usize = 4 << 20;
/// How many bytes come before a frame's payload, its u32 length and its kind.
pub(crate) const FRAME_HEAD: usize = 5;

/// A request, which is one JSON object.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Request {
    /// The service's version and the state of each drive.
    Status,
    Search(SearchRequest),
    /// Switches the index on or off for the account that asks.
    Switch(bool),
}

/// Asks for the names in or below one folder that may match.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SearchRequest {
    pub folder: Place,
    /// Everything below the folder, or only what is right inside it.
    pub deep: bool,
    pub test: Test,
}

/// A folder as the disk knows it. It names one folder whatever path led there, through a link or a drive letter made
/// with `subst`, and no other folder that took its place since.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Place {
    /// The drive's letter, a capital.
    pub drive: char,
    /// The lower half of the volume's serial number, which is what Windows says of it.
    pub serial: u32,
    /// The folder's file reference: its record number and that record's sequence number.
    pub folder: u64,
}

/// One JSON payload of an answer.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Message {
    Status(Status),
    /// The drive is still being read. Ask again.
    Reading {
        /// Records read so far.
        done: u64,
        /// Records in all, 0 while that isn't known.
        total: u64,
    },
    /// The index can't answer for certain, and what it may have sent is no answer. The folders have to be read.
    /// It says why, for a developer.
    Elsewhere(String),
    /// The search is complete: every name that may match was sent.
    Done {
        /// How many.
        count: u64,
    },
    /// The account's switch is as it asked, and stays so when Windows restarts.
    Switched,
}

/// The service's version and the state of each drive.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// The version of the service that runs. The program installs its own when it is another.
    pub version: String,
    /// The drives the service indexes.
    pub drives: Vec<DriveStatus>,
}

/// How far one drive's index has come.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum DriveState {
    /// The drive is being read.
    #[default]
    Reading,
    /// The index answers.
    Ready,
    /// Reading the drive failed. It is tried again.
    Failed,
}

/// The index of one drive.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct DriveStatus {
    /// Its letter.
    pub drive: String,
    /// How far the index has come.
    pub state: DriveState,
    /// How many files the index holds.
    pub files: u64,
    /// How many folders the index holds.
    pub folders: u64,
    /// Bytes the index takes in memory.
    pub memory: u64,
    /// Whether the index came from the snapshot of the last run, not from the drive.
    pub from_snapshot: bool,
    /// How long building the index took, in ms.
    pub built_in: f64,
    /// Records read so far while reading, of `total`.
    pub done: u64,
    /// What `done` counts up to.
    pub total: u64,
    /// Records that couldn't be read. The index doesn't answer while there are any.
    pub unread: u64,
}

/// A file or folder that may be what a search looks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// Its path from the searched folder down.
    pub path: PathBuf,
    /// Whether it is a folder.
    pub dir: bool,
}

/// The bytes of a hit before its path: a flag for a folder and the path's length.
const HIT_HEAD: usize = 1 + 4;

/// Appends one hit, its path in WTF-8.
#[cfg(feature = "service")]
pub(crate) fn encode_hit(out: &mut Vec<u8>, path: &[u8], dir: bool) {
    let len = u32::try_from(path.len()).expect("a path is shorter than 4 GB");
    out.push(u8::from(dir));
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(path);
}

/// Reads hits written by `encode_hit` back. `None` when the bytes aren't such hits.
pub(crate) fn decode_hits(mut bytes: &[u8]) -> Option<Vec<Hit>> {
    let mut hits = Vec::with_capacity(bytes.len() / 64);
    while !bytes.is_empty() {
        let len = le::u32_at(bytes, HIT_HEAD - 4)? as usize;
        let (head, rest) = bytes.split_at_checked(HIT_HEAD)?;
        let (path, rest) = rest.split_at_checked(len)?;
        hits.push(Hit {
            path: wtf8::to_os_string(path)?.into(),
            dir: head.first()? & 1 != 0,
        });
        bytes = rest;
    }
    Some(hits)
}

/// The u32 length field that starts a request or a frame of `len` bytes, refused when a reader would not take it.
///
/// # Errors
///
/// `InvalidInput` when `len` is longer than a reader accepts.
fn frame_len(len: usize) -> io::Result<u32> {
    u32::try_from(len)
        .ok()
        .filter(|_| len <= MAX_FRAME)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a frame longer than a reader accepts"))
}

/// Writes a frame whose first [`FRAME_HEAD`] bytes were reserved for the length and kind header, avoiding a
/// full-payload copy.
///
/// # Errors
///
/// `InvalidInput` when `buf` is shorter than the header or longer than `MAX_FRAME`, and any error from writing to
/// `w`.
#[cfg(feature = "service")]
pub(crate) fn write_frame<W: Write + ?Sized>(w: &mut W, kind: u8, buf: &mut [u8]) -> io::Result<()> {
    let len = frame_len(buf.len().saturating_sub(4))?;
    let Some((head, _)) = buf.split_first_chunk_mut::<FRAME_HEAD>() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a frame is shorter than its header",
        ));
    };
    let [a, b, c, d] = len.to_le_bytes();
    *head = [a, b, c, d, kind];
    w.write_all(buf)
}

/// Writes `message` as a JSON frame.
///
/// # Errors
///
/// Any error from encoding it, or as `write_frame`.
#[cfg(feature = "service")]
pub(crate) fn write_message<W: Write + ?Sized>(w: &mut W, message: &Message) -> io::Result<()> {
    let mut frame = vec![0; FRAME_HEAD];
    serde_json::to_writer(&mut frame, message).map_err(io::Error::other)?;
    write_frame(w, FRAME_JSON, &mut frame)
}

/// The next frame, or None once the other side has finished.
///
/// # Errors
///
/// Any error from reading `r`, `UnexpectedEof` among them when the connection ends inside a frame, and `InvalidData`
/// when a frame's length is 0 or more than `MAX_FRAME`.
pub(crate) fn read_frame<R: Read + ?Sized>(r: &mut R) -> io::Result<Option<(u8, Vec<u8>)>> {
    // Nothing at all is the other side's clean end, but a head cut short is a broken connection, which read_exact
    // reports as UnexpectedEof instead of it reading as an end.
    let mut head = [0u8; FRAME_HEAD];
    let got = r.read(&mut head)?;
    if got == 0 {
        return Ok(None);
    }
    r.read_exact(head.get_mut(got..).unwrap_or_default())?;
    let [a, b, c, d, kind] = head;
    let len = u32::from_le_bytes([a, b, c, d]) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame of {len} bytes"),
        ));
    }
    let mut payload = vec![0; len - 1];
    r.read_exact(&mut payload)?;
    Ok(Some((kind, payload)))
}

/// Writes `request` as its length and JSON.
///
/// # Errors
///
/// `InvalidInput` when it is longer than `MAX_REQUEST`, which a reader refuses, and any other error from
/// encoding it or writing to `w`.
pub(crate) fn write_request<W: Write + ?Sized>(w: &mut W, request: &Request) -> io::Result<()> {
    let json = serde_json::to_vec(request).map_err(io::Error::other)?;
    if json.len() > MAX_REQUEST {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "request too large"));
    }
    let mut frame = frame_len(json.len())?.to_le_bytes().to_vec();
    frame.extend_from_slice(&json);
    w.write_all(&frame)
}

/// Reads a request written by `write_request`.
///
/// # Errors
///
/// `InvalidData` when the request is too large or isn't a request, and any error from reading `r`.
#[cfg(feature = "service")]
pub(crate) fn read_request<R: Read + ?Sized>(r: &mut R) -> io::Result<Request> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_REQUEST {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "request too large"));
    }
    let mut json = vec![0u8; len];
    r.read_exact(&mut json)?;
    serde_json::from_slice(&json).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
#[cfg(feature = "service")]
mod tests;
