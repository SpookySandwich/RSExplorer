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
            Err(error) if self.proxy => {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    // A key made for these tests, and what it signed: a file with the words "a setup".
    const KEY: &str = "RWQ2AGo5dd1bFblKM81QBvA97279zQajnSHyubngQEshEj6QwO50kf+X";
    const SIGNATURE: &str = "untrusted comment: signature from minisign secret key\nRUQ2AGo5dd1bFcIXmRIRbfe9z+TWfQjP3ibY009USwn5vRkAxqbfPNEkrYIce4y5mhAy9bL0rsQLzGBc8k1i20mBg/Wg7ujnhgU=\ntrusted comment: RSExplorer 9.0.0, search service 9.0.0\nc0tJW6/7a6U0785nqsSiAt+qh9843t5W/t+kCvtcKmxshgrRjMZXH4RWCVLbHm/Bqgga3gGVOPJvfXKtj4ZLBA==\n";

    /// Serves these answers, one connection each, and says what was asked for.
    fn serve(answers: Vec<Vec<u8>>) -> (&'static str, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let releases = format!("http://{}/releases", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let asked = answers.into_iter().map(|answer| {
                let (mut stream, _) = listener.accept().unwrap();
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    head.push(byte[0]);
                }
                stream.write_all(&answer).unwrap();
                let head = String::from_utf8(head).unwrap();
                head.split(' ').nth(1).unwrap().to_owned()
            });
            asked.collect()
        });
        (releases.leak(), server)
    }

    fn ok(body: &[u8]) -> Vec<u8> {
        let length = body.len();
        let head =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
        [head.as_bytes(), body].concat()
    }

    fn folder(name: &str) -> PathBuf {
        let folder = crate::cache::profile().unwrap().join(name);
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn a_newer_setup_is_downloaded_once_and_opened_only_as_it_was_signed() {
        let (releases, server) = serve(vec![ok(SIGNATURE.as_bytes()), ok(b"a setup")]);
        let source = Source { releases, key: KEY };
        let release = source.newer("0.1.0").unwrap().unwrap();
        assert_eq!(
            (release.version.as_str(), release.service.as_str()),
            ("9.0.0", "9.0.0")
        );
        let folder = folder("updates-good");
        let setup = source.download(&release, &folder).unwrap();
        assert_eq!(
            server.join().unwrap(),
            [
                "/releases/latest/download/RSExplorer-setup.exe.minisig",
                "/releases/download/v9.0.0/RSExplorer-setup.exe"
            ]
        );
        // It is there now, and nobody serves it any more.
        assert_eq!(source.download(&release, &folder).unwrap(), setup);
        let open = source.open(&release, &setup).unwrap();
        assert!(fs::write(&setup, "another").is_err(), "it was just checked");
        drop(open);
        fs::write(&setup, "another").unwrap();
        assert!(source.open(&release, &setup).is_err());
    }

    #[test]
    fn what_was_changed_cut_short_or_is_not_there_is_refused() {
        let mut short = ok(b"a setup");
        short.pop();
        let missing = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        for (index, answer) in [ok(b"a Setup"), short, missing.to_vec()]
            .into_iter()
            .enumerate()
        {
            let (releases, server) = serve(vec![answer]);
            let source = Source { releases, key: KEY };
            let release = Release::read(SIGNATURE).unwrap();
            let folder = folder(&format!("updates-bad-{index}"));
            assert!(source.download(&release, &folder).is_err(), "{index}");
            server.join().unwrap();
        }
    }

    #[test]
    fn the_signature_holds_for_its_key_and_its_version_alone() {
        let folder = folder("updates-signed");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("setup.exe");
        fs::write(&path, "a setup").unwrap();
        let signs = |key: &str, text: &str| {
            let release = Release::read(text).unwrap();
            release.signs(key, &mut File::open(&path).unwrap())
        };
        assert!(signs(KEY, SIGNATURE));
        // An old setup can't be passed off as a new one.
        assert!(!signs(KEY, &SIGNATURE.replace("9.0.0", "9.0.1")));
        let other = KEY.replacen(
            &KEY[20..24],
            if &KEY[20..24] == "AAAA" {
                "BBBB"
            } else {
                "AAAA"
            },
            1,
        );
        assert!(!signs(&other, SIGNATURE));
    }

    #[test]
    fn an_older_or_the_same_release_is_no_update_and_a_stranger_is_none() {
        for (current, newer) in [("9.0.0", false), ("10.0.0", false), ("8.9.9", true)] {
            let (releases, server) = serve(vec![ok(SIGNATURE.as_bytes())]);
            let source = Source { releases, key: KEY };
            assert_eq!(source.newer(current).unwrap().is_some(), newer, "{current}");
            server.join().unwrap();
        }
        assert!(Release::read("no signature").is_none());
        // The version becomes a part of a path.
        assert!(
            Release::read(&SIGNATURE.replace("RSExplorer 9.0.0", r"RSExplorer ..\9")).is_none()
        );
    }
}
