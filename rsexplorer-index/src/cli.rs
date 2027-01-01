//! The command line of the service's executable: what Windows and the program run, and nothing else.

use crate::{install, service, win};
use std::io;

/// Runs the command line and returns the process's exit code: 0, or the Windows error of what failed, which the
/// program shows in Windows' words.
#[must_use]
pub fn run() -> i32 {
    win::load_only_from_system();
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        // Started by Windows.
        ["service"] => service::dispatch(),
        // Started by the program, behind the approval prompt.
        ["install", "--allow-sid", user] => install::install(Some(user)),
        ["uninstall", "--remove-sid", user] => install::disable(user),
        // An administrator explicitly removing the service for the whole machine.
        ["uninstall"] => install::uninstall(),
        _ => Err(io::ErrorKind::InvalidInput.into()),
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("rsexplorer-index: {e}");
            exit_code(&e)
        }
    }
}

/// `ERROR_GEN_FAILURE`, "a device attached to the system is not functioning", is what Windows says when it can't say
/// more. A timeout and a refusal have words of their own.
fn exit_code(e: &io::Error) -> i32 {
    let own = match e.kind() {
        io::ErrorKind::PermissionDenied => 5,
        io::ErrorKind::InvalidInput => 87,
        io::ErrorKind::TimedOut => 1053,
        _ => 31,
    };
    e.raw_os_error().filter(|&code| code != 0).unwrap_or(own)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exit_code_is_the_windows_error_of_what_failed() {
        assert_eq!(exit_code(&io::Error::from_raw_os_error(740)), 740);
        assert_eq!(exit_code(&io::ErrorKind::TimedOut.into()), 1053);
        assert_eq!(exit_code(&io::Error::other("something")), 31);
    }
}
