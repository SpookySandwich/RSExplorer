//! The newest release, as its signature tells it. The signature is a small file beside the setup. It names the
//! version and the version of the search service in it, and covers those words together with the setup.
use super::http;
use crate::shell::windows_error;
use minisign_verify::{PublicKey, Signature};
use rsexplorer_index::older;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use windows::Win32::{
    Foundation::{ERROR_INVALID_DATA, TRUST_E_BAD_DIGEST},
    Storage::FileSystem::FILE_SHARE_READ,
};

/// A service of somebody else's that passes on what GitHub has. The signature tells whether it did.
const PROXY: &str = "https://gh-proxy.com/";

/// Where the releases are, and the key that signs them.
#[derive(Clone, Copy)]
pub(super) struct Source {
    pub(super) releases: &'static str,
    pub(super) key: &'static str,
    /// Whether to go through the proxy if GitHub can't be reached.
    pub(super) proxy: bool,
}

pub(super) struct Release {
    pub(super) version: String,
    pub(super) service: String,
    signature: Signature,
}

fn is_version(text: &str) -> bool {
    let parts: Vec<_> = text.split('.').collect();
    parts.len() == 3 && parts.iter().all(|part| part.parse::<u16>().is_ok())
}

impl Release {
    fn read(text: &str) -> Option<Self> {
        let signature = Signature::decode(text).ok()?;
        let (version, service) = signature
            .trusted_comment()
            .strip_prefix("RSExplorer ")?
            .split_once(", search service ")?;
        (is_version(version) && is_version(service)).then(|| Self {
            version: version.to_owned(),
            service: service.to_owned(),
            signature: signature.clone(),
        })
    }

    /// Whether the key has signed this very file under this very version.
    fn signs(&self, key: &str, file: &mut File) -> bool {
        let Ok(key) = PublicKey::from_base64(key) else {
            return false;
        };
        let Ok(mut verifier) = key.verify_stream(&self.signature) else {
            return false;
        };
        let mut buffer = vec![0u8; 64 << 10];
        loop {
            match file.read(&mut buffer) {
                Ok(0) => return verifier.finalize().is_ok(),
                Ok(read) => verifier.update(&buffer[..read]),
                Err(_) => return false,
            }
        }
    }
}

impl Source {
    /// Gets something from the releases, which `get` is given the address of.
    fn reach<T>(&self, mut get: impl FnMut(&str) -> io::Result<T>) -> io::Result<T> {
        let direct = get(self.releases);
        match &direct {
            Err(error) if self.proxy && error.kind() == io::ErrorKind::NetworkUnreachable => {
                crate::log::line(format_args!("trying the proxy: {error}"));
                get(&format!("{PROXY}{}", self.releases))
            }
            _ => direct,
        }
    }

    /// The newest release, if it is newer than `current`. Nothing is to be believed of it before [`Self::open`].
    pub(super) fn newer(&self, current: &str) -> io::Result<Option<Release>> {
        let release = self.reach(|releases| {
            let url = format!("{releases}/latest/download/RSExplorer-setup.exe.minisig");
            let mut text = Vec::new();
            http::get(&url, 4 << 10, |part| {
                text.extend_from_slice(part);
                Ok(())
            })?;
            std::str::from_utf8(&text)
                .ok()
                .and_then(Release::read)
                .ok_or_else(|| {
                    let detail = "The release has no signature of RSExplorer's";
                    io::Error::other(windows_error(ERROR_INVALID_DATA, detail))
                })
        })?;
        Ok(older(current, &release.version).then_some(release))
    }

    /// Has the setup of `release` in `folder`, and nothing else there.
    pub(super) fn download(&self, release: &Release, folder: &Path) -> io::Result<PathBuf> {
        let path = folder.join(format!("RSExplorer-setup-{}.exe", release.version));
        if self.open(release, &path).is_ok() {
            return Ok(path);
        }
        match fs::remove_dir_all(folder) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => fs::create_dir_all(folder)?,
        }
        self.reach(|releases| {
            let url = format!(
                "{releases}/download/v{}/RSExplorer-setup.exe",
                release.version
            );
            let mut file = File::create(&path)?;
            http::get(&url, 256 << 20, |part| file.write_all(part))?;
            drop(file);
            self.open(release, &path)
        })?;
        Ok(path)
    }

    /// The setup, if it is what was signed. Nobody can write to it while it is open.
    pub(super) fn open(&self, release: &Release, path: &Path) -> io::Result<File> {
        let mut file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(path)?;
        if release.signs(self.key, &mut file) {
            file.rewind()?;
            Ok(file)
        } else {
            crate::log::line("the downloaded setup is not what was signed");
            Err(windows::core::Error::from(TRUST_E_BAD_DIGEST).into())
        }
    }
}
