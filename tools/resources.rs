//! The icon and the version that Windows shows for a program, in its Properties and in Task Manager. The build scripts of
//! RSExplorer and of its search service share this. The resource compiler comes with the Windows SDK.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

/// The icon the window also sets at run time, so one file serves both.
const ICON: &str = "assets/rsexplorer.ico";

/// Gives the package's programs the icon and a version block. `root` is the folder of the repository, `file` the
/// program's name without its extension, and `description` what Windows calls it.
pub(crate) fn embed(root: &Path, file: &str, description: &str) {
    let root =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("the manifest directory is set"))
            .join(root);
    println!("cargo:rerun-if-changed={}", root.join(ICON).display());
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set for a build script"));
    let Some(rc) = compiler() else {
        println!("cargo:warning=no rc.exe found: the binary gets no icon");
        return;
    };
    let source = out.join(format!("{file}.rc"));
    fs::write(&source, script(file, description)).expect("write the resource script");

    let target = out.join(format!("{file}.res"));
    let status = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&target)
        .arg(&source)
        .current_dir(root)
        .status();
    match status {
        Ok(status) if status.success() => {}
        other => {
            println!("cargo:warning=rc.exe could not build {target:?}: {other:?}");
            return;
        }
    }
    // The MSVC linker reads a `.res` file named on its command line.
    println!("cargo:rustc-link-arg-bins={}", target.display());
}

/// The resource script: the icon under the lowest id, which Windows takes as the application's
/// own, and the version block the Properties dialog reads.
fn script(file: &str, description: &str) -> String {
    let (major, minor, patch) = version_numbers();
    let text = format!("{major}.{minor}.{patch}.0");
    format!(
        r#"1 ICON "{ICON}"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004L
FILETYPE 0x1L
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "RSExplorer"
      VALUE "FileDescription", "{description}"
      VALUE "FileVersion", "{text}"
      VALUE "InternalName", "{file}"
      VALUE "OriginalFilename", "{file}.exe"
      VALUE "ProductName", "RSExplorer"
      VALUE "ProductVersion", "{text}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    )
}

fn version_numbers() -> (u16, u16, u16) {
    let raw = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_owned());
    let mut parts = raw.split('.').map(|part| {
        part.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u16>()
            .unwrap_or(0)
    });
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

/// The newest resource compiler in the installed Windows SDK, under its x64 bin folder.
fn compiler() -> Option<PathBuf> {
    let kits = [
        Path::new("C:/Program Files (x86)/Windows Kits/10/bin"),
        Path::new("C:/Program Files/Windows Kits/10/bin"),
    ];
    let mut found: Vec<PathBuf> = Vec::new();
    for kit in kits {
        let Ok(entries) = fs::read_dir(kit) else {
            continue;
        };
        for entry in entries.flatten() {
            let candidate = entry.path().join("x64/rc.exe");
            if candidate.is_file() {
                found.push(candidate);
            }
        }
    }
    found.sort();
    found.pop()
}
