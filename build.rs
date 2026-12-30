//! Use the same RSExplorer icon for the executable, taskbar and window.
//! The Windows SDK resource compiler also embeds the version metadata.

use std::{
    env,
    path::{Path, PathBuf},
};

#[path = "tools/locales/build.rs"]
mod locales;
#[path = "tools/resources.rs"]
mod resources;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=tools/resources.rs");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set for a build script"));
    locales::generate(&out);
    resources::embed(Path::new("."), "rsexplorer", "RSExplorer");
    load_later();
}

/// Most of the time RSExplorer runs already, and a new process only passes a folder on to it. Windows
/// would still load graphics, text, accessibility and the Shell before its first line, which takes
/// longer than all it has to do. These wait until something in them is called.
fn load_later() {
    const LATER: [&str; 21] = [
        "api-ms-win-core-winrt-error-l1-1-0.dll",
        "api-ms-win-core-winrt-l1-1-0.dll",
        "api-ms-win-shcore-scaling-l1-1-1.dll",
        "cldapi.dll",
        "combase.dll",
        "comctl32.dll",
        "d3d11.dll",
        "dcomp.dll",
        "dwmapi.dll",
        "dwrite.dll",
        "dxgi.dll",
        "icuuc.dll",
        "imm32.dll",
        "ktmw32.dll",
        "ole32.dll",
        "propsys.dll",
        "shell32.dll",
        "shlwapi.dll",
        "uiautomationcore.dll",
        "usp10.dll",
        "uxtheme.dll",
    ];
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
    for name in LATER {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{name}");
    }
}
