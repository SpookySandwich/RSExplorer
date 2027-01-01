//! What was asked for and what came of it, for whoever looks into a problem. It names commands, never files, and
//! stays on this PC.
use std::{
    fmt::{self, Debug, Display, Write as _},
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
    time::Instant,
};
use windows::Win32::System::SystemInformation::GetLocalTime;

/// A full log takes the place of the one before it, so there are never more than two of this size.
const LIMIT: u64 = 512 << 10;

pub(crate) fn start() {
    line(format_args!(
        "started, version {}",
        env!("CARGO_PKG_VERSION")
    ));
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        line(panic);
        report(panic);
    }));
}

pub(crate) fn line(text: impl Display) {
    eprintln!("rsexplorer: {text}");
    if let Some(folder) = crate::cache::profile() {
        // There is nowhere left to say that this failed.
        let _ = append(&folder, &text.to_string());
    }
}

/// The file is opened for each line: several processes write to it, and any of them may begin a new one.
fn append(folder: &Path, text: &str) -> io::Result<()> {
    let path = folder.join("rsexplorer.log");
    if fs::metadata(&path).is_ok_and(|file| file.len() >= LIMIT) {
        fs::rename(&path, folder.join("rsexplorer.old.log"))?;
    }
    fs::create_dir_all(folder)?;
    let now = unsafe { GetLocalTime() };
    let line = format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {} {}\n",
        now.wYear,
        now.wMonth,
        now.wDay,
        now.wHour,
        now.wMinute,
        now.wSecond,
        now.wMilliseconds,
        std::process::id(),
        text.replace(['\r', '\n'], " "),
    );
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?
        .write_all(line.as_bytes())
}

/// The name of a command, without the files it is for.
pub(crate) fn name(command: &impl Debug) -> String {
    struct Name(String);
    impl fmt::Write for Name {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            let end = text.find(|c: char| !c.is_alphanumeric());
            self.0.push_str(&text[..end.unwrap_or(text.len())]);
            // Nothing more is written, and there can be thousands of files.
            end.map_or(Ok(()), |_| Err(fmt::Error))
        }
    }
    let mut name = Name(String::new());
    let _ = write!(name, "{command:?}");
    name.0
}

/// Does what `name` says, and notes how long it took and how it ended.
pub(crate) fn timed<T>(name: &str, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let began = Instant::now();
    let result = work();
    let time = began.elapsed().as_millis();
    match &result {
        Ok(_) => line(format_args!("{name}: done in {time} ms")),
        Err(error) if error.is_empty() => line(format_args!("{name}: cancelled after {time} ms")),
        Err(error) => line(format_args!("{name}: failed after {time} ms: {error}")),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_log_makes_room_and_never_grows_past_two() {
        let folder = crate::cache::profile().unwrap().join("log-test");
        let _ = fs::remove_dir_all(&folder);
        let long = "x".repeat(100 << 10);
        for _ in 0..30 {
            append(&folder, &long).unwrap();
        }
        append(&folder, "two\r\nlines").unwrap();
        let files: Vec<_> = fs::read_dir(&folder).unwrap().flatten().collect();
        assert_eq!(files.len(), 2);
        let size: u64 = files
            .iter()
            .map(|file| file.metadata().unwrap().len())
            .sum();
        assert!(size < 2 * LIMIT + 2 * (101 << 10), "{size}");
        let now = fs::read_to_string(folder.join("rsexplorer.log")).unwrap();
        assert!(now.ends_with("two  lines\n"));
    }

    #[test]
    fn a_command_is_named_without_its_files() {
        #[derive(Debug)]
        #[allow(dead_code)]
        enum Command {
            Plain,
            With(&'static str),
            Named { path: &'static str },
        }
        assert_eq!(name(&Command::Plain), "Plain");
        assert_eq!(name(&Command::With(r"C:\secret")), "With");
        assert_eq!(name(&Command::Named { path: "secret" }), "Named");
    }
}
