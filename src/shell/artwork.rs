//! Read installed File Explorer artwork.
use std::{
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

const IMAGES: &str = r"FileExplorerExtensions\Assets\images";

/// The folder of the package that Explorer's command bar and menus come from. It has gone by more than
/// one name, and Windows 10 has none.
pub(crate) fn package() -> Option<&'static Path> {
    static PACKAGE: OnceLock<Option<PathBuf>> = OnceLock::new();
    PACKAGE
        .get_or_init(|| {
            let apps = super::windows_directory().ok()?.join("SystemApps");
            let mut folders = std::fs::read_dir(apps)
                .ok()?
                .flatten()
                .map(|app| app.path());
            folders.find(|folder| folder.join(IMAGES).is_dir())
        })
        .as_deref()
}

/// The font of Windows' symbols. Windows 10 has an older one, with the same characters.
pub(crate) fn symbol_font() -> &'static str {
    static FONT: OnceLock<&str> = OnceLock::new();
    FONT.get_or_init(|| {
        let fluent =
            super::windows_directory().map(|windows| windows.join(r"Fonts\SegoeIcons.ttf"));
        if fluent.is_ok_and(|file| file.is_file()) {
            "Segoe Fluent Icons"
        } else {
            "Segoe MDL2 Assets"
        }
    })
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum Palette {
    Dark,
    Light,
    ContrastBlack,
    ContrastWhite,
}

/// The color of a stand-in, which has only one. Explorer's own have up to two.
#[derive(Clone, Copy)]
pub(crate) enum Tint {
    Ink,
    Blue,
}

impl Palette {
    pub(crate) fn for_display(dark: bool, contrast: bool) -> Self {
        match (dark, contrast) {
            (true, false) => Self::Dark,
            (false, false) => Self::Light,
            (true, true) => Self::ContrastBlack,
            (false, true) => Self::ContrastWhite,
        }
    }

    fn directory(self) -> &'static str {
        match self {
            Self::Dark => r"contrast-standard\theme-dark",
            Self::Light => r"contrast-standard\theme-light",
            Self::ContrastBlack => "contrast-black",
            Self::ContrastWhite => "contrast-white",
        }
    }

    /// Colors a stand-in as Explorer's own artwork for this theme is.
    pub(crate) fn paint(self, svg: &str, tint: Tint) -> String {
        let color = match (self, tint) {
            (Self::Dark, Tint::Ink) => "#E0DFDF",
            (Self::Dark, Tint::Blue) => "#4CC2FF",
            (Self::Light, Tint::Ink) => "#555555",
            (Self::Light, Tint::Blue) => "#0078D4",
            (Self::ContrastBlack, _) => "#FFFFFF",
            (Self::ContrastWhite, _) => "#000000",
        };
        svg.replacen("<svg ", &format!("<svg fill=\"{color}\" "), 1)
    }

    pub(crate) fn read(self, name: &str) -> io::Result<Vec<u8>> {
        let package = package().ok_or(io::ErrorKind::NotFound)?;
        std::fs::read(package.join(IMAGES).join(self.directory()).join(name))
    }
}
