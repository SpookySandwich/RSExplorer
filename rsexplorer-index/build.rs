//! What the linker is told about the service's executable. The program takes this crate without it.

use std::{env, path::Path};

// The program's build script has it too, and formats it to the program's line width.
#[rustfmt::skip]
#[path = "../tools/resources.rs"]
mod resources;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../tools/resources.rs");
    if env::var_os("CARGO_FEATURE_SERVICE").is_none() {
        return;
    }
    resources::embed(Path::new(".."), "rsexplorer-index", "RSExplorer search index");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // The service and its installer load only the libraries of Windows itself (LOAD_LIBRARY_SEARCH_SYSTEM32). The
        // program may lie in a folder that its user can write to, and a library planted there must never be loaded
        // behind the approval prompt.
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}
