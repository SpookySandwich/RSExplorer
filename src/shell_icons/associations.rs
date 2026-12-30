//! Resolve a varied set of document types while the directory worker is
//! already asking Windows for their descriptions. Only the sorted, filtered
//! listing decides which results to use. No worker receives an item path.
use super::{BATCH_LIMIT, FirstIcons, IconKey, Image, disk, imaging_factory, pool, queue};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    os::windows::ffi::OsStringExt,
    path::Path,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};

/// Whether each file of a type has an icon of its own: the type names the file itself as where
/// its icon is, or a handler that looks into the file. Asked once for each type.
pub(super) fn per_item(extension: &OsStr) -> bool {
    use windows::{
        Win32::UI::Shell::{
            ASSOCF_NOTRUNCATE, ASSOCSTR, ASSOCSTR_DEFAULTICON, ASSOCSTR_SHELLEXTENSION,
            AssocQueryStringW,
        },
        core::{HSTRING, PCWSTR, PWSTR, w},
    };
    static KNOWN: LazyLock<Mutex<HashMap<OsString, bool>>> = LazyLock::new(Default::default);
    if extension.is_empty() {
        return false;
    }
    let mut known = KNOWN.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(&own) = known.get(extension) {
        return own;
    }
    let mut kind = OsString::from(".");
    kind.push(extension);
    let kind = HSTRING::from(kind.as_os_str());
    let ask = |what: ASSOCSTR, extra: PCWSTR| {
        let mut data = [0u16; 512];
        let mut length = data.len() as u32;
        let buffer = Some(PWSTR(data.as_mut_ptr()));
        unsafe { AssocQueryStringW(ASSOCF_NOTRUNCATE, what, &kind, extra, buffer, &mut length) }
            .ok()
            .ok()?;
        let end = data.iter().position(|&unit| unit == 0)?;
        Some(String::from_utf16_lossy(&data[..end]))
    };
    let own = ask(ASSOCSTR_DEFAULTICON, PCWSTR::null())
        .is_some_and(|icon| icon.trim_start_matches('"').starts_with("%1"))
        || ask(ASSOCSTR_SHELLEXTENSION, w!("IconHandler")).is_some_and(|id| !id.is_empty());
    known.insert(extension.to_owned(), own);
    own
}

#[derive(Default)]
pub(crate) struct Associations {
    pub(super) frames: disk::frames::Reader,
    requested: HashSet<IconKey>,
    receive: Option<mpsc::Receiver<(IconKey, Option<Image>)>>,
}

impl Associations {
    pub(crate) fn start(
        &mut self,
        names: &mut dyn Iterator<Item = &[u16]>,
        points: f32,
        scale: f32,
        known: &HashSet<IconKey>,
    ) {
        if points >= 32. {
            return;
        }
        let mut keys = Vec::new();
        for name in names.take(queue::AHEAD) {
            let Some(dot) = name.iter().rposition(|c| *c == b'.' as u16) else {
                continue;
            };
            if dot == 0 || !(2..=33).contains(&(name.len() - dot)) {
                continue;
            }
            let name = OsString::from_wide(name);
            let key = IconKey::for_path(Path::new(&name), false, None, points, scale);
            if known.contains(&key) || self.requested.contains(&key) {
                continue;
            }
            if let Some(frame) = disk::frames::FrameKey::association(&key)
                && self.frames.find(frame).is_none()
            {
                self.requested.insert(key.clone());
                keys.push(key);
                if keys.len() == BATCH_LIMIT {
                    break;
                }
            }
        }
        // Spinning up more apartments costs more than a couple of cache misses.
        if keys.len() < 6 {
            return;
        }
        let count = thread::available_parallelism().map_or(1, |n| n.get().min(3));
        let (send, receive) = mpsc::channel();
        for chunk in keys.chunks(keys.len().div_ceil(count)) {
            let send = send.clone();
            let chunk = chunk.to_vec();
            let _ = thread::Builder::new()
                .name("rsexplorer-file-types".into())
                .spawn(move || {
                    let Ok(_apartment) = crate::shell::Apartment::initialize() else {
                        return;
                    };
                    let Some(factory) = imaging_factory() else {
                        return;
                    };
                    let mut batch = pool::Batch::default();
                    let pool = pool::Pool::default();
                    for key in chunk {
                        let result = batch.lookup(&key, &factory, &pool);
                        if send.send((key, result)).is_err() {
                            break;
                        }
                    }
                });
        }
        self.receive = Some(receive);
    }

    pub(super) fn finish(
        &mut self,
        keys: &mut Vec<IconKey>,
        first: &mut FirstIcons,
        pending: &mut disk::Batch,
        deadline: Instant,
        cancel: &AtomicBool,
    ) {
        let Some(receive) = self.receive.take() else {
            return;
        };
        self.requested.retain(|key| keys.contains(key));
        // Do not extend the original time budget, even if a handler stalls.
        while !self.requested.is_empty() && !cancel.load(Ordering::Relaxed) {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok((key, image)) = receive.recv_timeout(left) else {
                break;
            };
            if self.requested.remove(&key)
                && let Some(image) = image
                && let Some(frame) = disk::frames::FrameKey::association(&key)
            {
                keys.retain(|other| *other != key);
                pending.save_frame(frame, &image);
                first.current.push((key, image));
            }
        }
    }
}
// Run alone in a fresh process to exercise initial Shell list creation.
// A later call can otherwise conceal a failed first request.
#[test]
fn concurrent_first_document_icons_use_the_system_list() {
    use super::{IconSize, system_icon_index};
    use std::sync::Barrier;
    let groups = [["xlsx", "png"], ["csv", "txt"], ["md", "docx"]];
    let start = Barrier::new(groups.len());
    thread::scope(|scope| {
        for extensions in groups {
            let start = &start;
            scope.spawn(move || {
                let apartment = crate::shell::Apartment::initialize();
                start.wait();
                let _apartment = apartment.unwrap();
                for extension in extensions {
                    let key = IconKey::for_extension(extension.as_ref(), IconSize::physical(32));
                    let index = system_icon_index(&key);
                    assert!(index.is_some(), "missing {extension} on the first lookup");
                    assert_eq!(
                        index,
                        system_icon_index(&key),
                        "{extension} changed on retry"
                    );
                }
            });
        }
    });
}
