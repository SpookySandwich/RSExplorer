//! The messages between the window and the process that hosts a handler:
//! a tag, a length, and that many bytes.
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    sync::Arc,
};
use windows::core::GUID;

/// Nothing here is longer than a path, except a file with its contents.
const LONGEST: usize = 128 * 1024;
/// The largest packed file that is unpacked for a preview.
pub(crate) const LARGEST: usize = 64 * 1024 * 1024;
/// The tag of the only message that may carry one.
const SHOW: u8 = 1;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Command {
    /// Draw a file. The ticket comes back with whatever becomes of it.
    Show {
        ticket: u32,
        class: GUID,
        size: (i32, i32),
        path: PathBuf,
        /// What is in a file that only the window can read, as it is packed.
        contents: Option<Arc<[u8]>>,
    },
    Resize(i32, i32),
    /// Give the handler the keyboard.
    Focus,
    /// Let go of the file, if it is still the one with this ticket.
    Unload(u32),
    /// Whether the window took the key with this number.
    Taken(u32, bool),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Failure {
    /// The handler could not be started, or could not read the file.
    Plain,
    /// It was given the file by name and could not open it. File Explorer
    /// names the handler then, and only then.
    Named,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Event {
    /// The window that will hold the handler's own.
    Window(isize),
    Shown(u32),
    /// The handler took the file and then drew nothing.
    Blank(u32),
    Failed(u32, Failure),
    Unloaded(u32),
    /// A key the handler offers to the window it is shown in. It waits for
    /// `Taken` with the same number, but not for long.
    Key {
        number: u32,
        message: u32,
        wparam: usize,
        lparam: isize,
    },
}

fn send(out: &mut impl Write, tag: u8, body: &[u8]) -> io::Result<()> {
    let mut bytes = Vec::with_capacity(body.len() + 5);
    bytes.push(tag);
    bytes.extend((body.len() as u32).to_le_bytes());
    bytes.extend(body);
    out.write_all(&bytes)?;
    out.flush()
}

fn receive(input: &mut impl Read) -> io::Result<(u8, Fields)> {
    let mut head = [0; 5];
    input.read_exact(&mut head)?;
    let length = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    let allowed = LONGEST + if head[0] == SHOW { LARGEST } else { 0 };
    if length > allowed {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    Ok((head[0], Fields(body, 0)))
}

struct Fields(Vec<u8>, usize);

impl Fields {
    fn slice(&mut self, length: usize) -> io::Result<&[u8]> {
        let end = self.1.saturating_add(length);
        let part = self.0.get(self.1..end).ok_or(io::ErrorKind::InvalidData)?;
        self.1 = end;
        Ok(part)
    }
    fn take<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let part = self.slice(N)?;
        Ok(part.try_into().expect("the slice has this length"))
    }
    fn u32(&mut self) -> io::Result<u32> {
        self.take().map(u32::from_le_bytes)
    }
    fn i32(&mut self) -> io::Result<i32> {
        self.take().map(i32::from_le_bytes)
    }
    fn i64(&mut self) -> io::Result<i64> {
        self.take().map(i64::from_le_bytes)
    }
}

impl Command {
    pub(super) fn write(&self, out: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Show {
                ticket,
                class,
                size,
                path,
                contents,
            } => {
                let mut body = Vec::new();
                body.extend(ticket.to_le_bytes());
                body.extend(class.to_u128().to_le_bytes());
                body.extend(size.0.to_le_bytes());
                body.extend(size.1.to_le_bytes());
                let path: Vec<_> = path.as_os_str().encode_wide().collect();
                body.extend((path.len() as u32).to_le_bytes());
                body.extend(path.into_iter().flat_map(u16::to_le_bytes));
                body.push(u8::from(contents.is_some()));
                body.extend(contents.iter().flat_map(|bytes| bytes.iter()));
                send(out, SHOW, &body)
            }
            Self::Resize(width, height) => send(
                out,
                2,
                &[width.to_le_bytes(), height.to_le_bytes()].concat(),
            ),
            Self::Focus => send(out, 3, &[]),
            Self::Unload(ticket) => send(out, 4, &ticket.to_le_bytes()),
            Self::Taken(number, taken) => {
                let mut body = number.to_le_bytes().to_vec();
                body.push(u8::from(*taken));
                send(out, 5, &body)
            }
        }
    }

    pub(super) fn read(input: &mut impl Read) -> io::Result<Self> {
        let (tag, mut body) = receive(input)?;
        Ok(match tag {
            SHOW => Self::Show {
                ticket: body.u32()?,
                class: GUID::from_u128(u128::from_le_bytes(body.take()?)),
                size: (body.i32()?, body.i32()?),
                path: {
                    let length = body.u32()? as usize;
                    let units: Vec<_> = body
                        .slice(length.saturating_mul(2))?
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|unit| u16::from_le_bytes(*unit))
                        .collect();
                    OsString::from_wide(&units).into()
                },
                contents: match body.take::<1>()?[0] {
                    0 => None,
                    _ => Some(body.0[body.1..].into()),
                },
            },
            2 => Self::Resize(body.i32()?, body.i32()?),
            3 => Self::Focus,
            4 => Self::Unload(body.u32()?),
            5 => Self::Taken(body.u32()?, body.take::<1>()?[0] != 0),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        })
    }
}

impl Event {
    pub(super) fn write(&self, out: &mut impl Write) -> io::Result<()> {
        match *self {
            Self::Window(handle) => send(out, 1, &(handle as i64).to_le_bytes()),
            Self::Shown(ticket) => send(out, 2, &ticket.to_le_bytes()),
            Self::Blank(ticket) => send(out, 3, &ticket.to_le_bytes()),
            Self::Failed(ticket, failure) => {
                let mut body = ticket.to_le_bytes().to_vec();
                body.push(u8::from(failure == Failure::Named));
                send(out, 4, &body)
            }
            Self::Unloaded(ticket) => send(out, 5, &ticket.to_le_bytes()),
            Self::Key {
                number,
                message,
                wparam,
                lparam,
            } => {
                let mut body = number.to_le_bytes().to_vec();
                body.extend(message.to_le_bytes());
                body.extend((wparam as i64).to_le_bytes());
                body.extend((lparam as i64).to_le_bytes());
                send(out, 6, &body)
            }
        }
    }

    pub(super) fn read(input: &mut impl Read) -> io::Result<Self> {
        let (tag, mut body) = receive(input)?;
        Ok(match tag {
            1 => Self::Window(body.i64()? as isize),
            2 => Self::Shown(body.u32()?),
            3 => Self::Blank(body.u32()?),
            4 => Self::Failed(
                body.u32()?,
                match body.take::<1>()?[0] {
                    0 => Failure::Plain,
                    1 => Failure::Named,
                    _ => return Err(io::ErrorKind::InvalidData.into()),
                },
            ),
            5 => Self::Unloaded(body.u32()?),
            6 => Self::Key {
                number: body.u32()?,
                message: body.u32()?,
                wparam: body.i64()? as usize,
                lparam: body.i64()? as isize,
            },
            _ => return Err(io::ErrorKind::InvalidData.into()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_pipe_and_cut_ones_are_refused() {
        let commands = [
            Command::Show {
                ticket: 7,
                class: GUID::from_u128(0x1531d583_8375_4d3f_b5fb_d23bbd169f22),
                size: (407, 732),
                path: OsString::from_wide(&[0x43, 0x3a, 0x5c, 0xd800, 0x4e2d]).into(),
                contents: None,
            },
            Command::Show {
                ticket: 8,
                class: GUID::zeroed(),
                size: (1, 1),
                path: r"C:\a.zip\b.pdf".into(),
                contents: Some(vec![7; LONGEST + 1].into()),
            },
            Command::Resize(1, -1),
            Command::Focus,
            Command::Unload(u32::MAX),
            Command::Taken(8, true),
            Command::Taken(9, false),
        ];
        let mut bytes = Vec::new();
        for command in &commands {
            command.write(&mut bytes).unwrap();
        }
        let mut input = bytes.as_slice();
        for command in &commands {
            assert_eq!(&Command::read(&mut input).unwrap(), command);
        }
        assert!(Command::read(&mut input).is_err());
        for end in 0..20 {
            assert!(Command::read(&mut &bytes[..end]).is_err());
        }

        let events = [
            Event::Window(-3),
            Event::Shown(1),
            Event::Blank(2),
            Event::Failed(3, Failure::Named),
            Event::Failed(4, Failure::Plain),
            Event::Unloaded(5),
            Event::Key {
                number: 6,
                message: 0x100,
                wparam: 9,
                lparam: -1,
            },
        ];
        let mut bytes = Vec::new();
        for event in &events {
            event.write(&mut bytes).unwrap();
        }
        let mut input = bytes.as_slice();
        for event in &events {
            assert_eq!(&Event::read(&mut input).unwrap(), event);
        }
    }

    #[test]
    fn an_absurd_length_is_not_allocated() {
        let bytes = [1, 0xff, 0xff, 0xff, 0xff];
        assert!(Event::read(&mut bytes.as_slice()).is_err());
    }
}
