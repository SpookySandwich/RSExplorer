//! Previews drawn by the handler Windows has registered for a file type, as
//! File Explorer's preview pane shows them.
//!
//! A handler is somebody else's code reading somebody else's file. A process of
//! its own (`worker`) asks for it, at low integrity unless the handler says it
//! cannot, and Windows starts the handler with the same rights. The window only
//! exchanges short messages with that process (`client`), so a handler that
//! hangs or crashes takes nothing with it.
pub(crate) mod client;
mod handler;
mod keys;
mod protocol;
pub(crate) mod worker;

pub(crate) use handler::{
    Kind, Treatment, kind, known_pictured, name, pictured, unpacked, untrusted,
};
pub(crate) use keys::{press, wanted};
pub(crate) use protocol::{Command, Event, Failure};
