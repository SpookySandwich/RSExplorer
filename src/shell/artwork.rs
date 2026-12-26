//! Read installed File Explorer artwork without probing other directories.
use std::{
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

const IMAGES: &str = r"SystemApps\MicrosoftWindows.Client.FileExp_cw5n1h2txyewy\FileExplorerExtensions\Assets\images";

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum Palette {
    Dark,
    Light,
    ContrastBlack,
    ContrastWhite,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_theme_asset_is_an_error() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("rsexplorer-icons-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let file = "windows.copy.svg";
        let dark = root.join(Palette::Dark.directory());
        std::fs::create_dir_all(&dark).unwrap();
        std::fs::write(dark.join(file), b"<svg/>").unwrap();
        assert_eq!(Palette::Dark.read_in(&root, file).unwrap(), b"<svg/>");
        for palette in [
            Palette::Light,
            Palette::ContrastBlack,
            Palette::ContrastWhite,
        ] {
            assert_eq!(
                palette.read_in(&root, file).unwrap_err().kind(),
                io::ErrorKind::NotFound
            );
        }
        std::fs::remove_file(dark.join(file)).unwrap();
        std::fs::remove_dir(&dark).unwrap();
        std::fs::remove_dir(dark.parent().unwrap()).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
