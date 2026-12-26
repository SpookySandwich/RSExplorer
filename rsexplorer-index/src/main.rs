//! The service that keeps the program's index of file names, and its installer. The program runs it elevated once, to
//! install it, and once more to remove it. Windows runs it from then on.

#![forbid(unsafe_code)]

fn main() {
    std::process::exit(rsexplorer_index::run());
}
