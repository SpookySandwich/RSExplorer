//! Read installed File Explorer artwork without probing other directories.
use std::{
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

const IMAGES: &str = r"SystemApps\MicrosoftWindows.Client.FileExp_cw5n1h2txyewy\FileExplorerExtensions\Assets\images";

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
        static ROOT: OnceLock<PathBuf> = OnceLock::new();
        let root = if let Some(root) = ROOT.get() {
            root
        } else {
            let path = super::windows_directory()?.join(IMAGES);
            ROOT.get_or_init(|| path)
        };
        self.read_in(root, name)
    }

    fn read_in(self, root: &Path, name: &str) -> io::Result<Vec<u8>> {
        std::fs::read(root.join(self.directory()).join(name))
    }
}
