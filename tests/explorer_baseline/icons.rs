//! Check an in-progress folder change. A settled screenshot alone cannot
//! detect a frame where the file names appeared ahead of all their icons.
use super::*;
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IPersistFile,
        },
        UI::Shell::{IShellLinkW, ShellLink},
    },
    core::{HSTRING, Interface},
};

/// The folder menu reference was captured with explorer.exe registered.
/// When this test PC uses RSExplorer, compare Open with the original, unscaled
/// frame from the application icon. Keep the same bounds and pixel limit.
pub(super) fn folder_icon_reference(source: &RgbImage, menu: Menu) -> RgbImage {
    use windows::{
        Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW},
        core::{PWSTR, w},
    };
    let mut result =
        image::imageops::crop_imm(source, menu.left + 24, menu.top + 134, 48, 48).to_image();
    let mut text = [0; 1024];
    let mut n = text.len() as u32;
    if unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            w!("Directory"),
            w!("open"),
            Some(PWSTR(text.as_mut_ptr())),
            &mut n,
        )
    }
    .is_err()
    {
        return result;
    }
    let path =
        String::from_utf16_lossy(&text[..text.iter().position(|x| *x == 0).unwrap_or(text.len())]);
    if !Path::new(&path)
        .file_name()
        .is_some_and(|exe| exe.eq_ignore_ascii_case("rsexplorer.exe"))
    {
        return result;
    }
    let bytes = include_bytes!("../../assets/rsexplorer.ico");
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    let entry = bytes[6..]
        .as_chunks::<16>()
        .0
        .iter()
        .take(count)
        .find(|e| e[..2] == [32, 32])
        .expect("Original 32px RSExplorer icon");
    let size = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
    let start = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
    let icon = image::load_from_memory(&bytes[start..start + size])
        .unwrap()
        .to_rgba8();
    let paper = *result.get_pixel(0, 0);
    result.pixels_mut().for_each(|p| *p = paper);
    for (x, y, p) in icon.enumerate_pixels() {
        let alpha = p[3] as u32;
        let rgb = std::array::from_fn(|i| {
            ((p[i] as u32 * alpha + paper[i] as u32 * (255 - alpha) + 127) / 255) as u8
        });
        result.put_pixel(x + 8, y + 8, Rgb(rgb));
    }
    result
}

const PROGRAMS: [&str; 10] = [
    "calc", "charmap", "cmd", "control", "magnify", "mmc", "notepad", "osk", "taskmgr", "winver",
];

const DOCUMENTS: [&str; 21] = [
    "txt", "csv", "docx", "xlsx", "md", "pptx", "rs", "html", "css", "xml", "bat", "ps1", "ini",
    "json", "pdf", "rtf", "svg", "mp4", "zip", "jpg", "xls",
];

/// Keep the fixture out of synced and temporary folders with custom Explorer views.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let parent = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("icons-{}-{}", std::process::id(), time.as_nanos()));
        fs::create_dir(&parent).unwrap();
        let links = Self(parent);
        fs::create_dir(links.0.join("Open")).unwrap();
        links
    }

    fn documents() -> Self {
        let folder = Self::new();
        for ext in DOCUMENTS {
            fs::write(folder.document(ext), []).unwrap();
        }
        folder
    }

    fn document(&self, ext: &str) -> PathBuf {
        self.0.join("Open").join(format!("Document {ext}.{ext}"))
    }

    /// Real per-item icons with different targets. Nothing is executed.
    fn links() -> Self {
        let links = Self::new();
        let system = PathBuf::from(env::var_os("SystemRoot").unwrap()).join("System32");
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let result = (|| -> windows::core::Result<()> {
                for program in PROGRAMS {
                    let source = system.join(format!("{program}.exe"));
                    let file = links.path(program);
                    let link: IShellLinkW =
                        CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                    link.SetPath(&HSTRING::from(source.as_os_str()))?;
                    link.cast::<IPersistFile>()?
                        .Save(&HSTRING::from(file.as_os_str()), true)?;
                }
                Ok(())
            })();
            CoUninitialize();
            result.unwrap();
        }
        links
    }

    fn path(&self, program: &str) -> PathBuf {
        self.0.join("Open").join(format!("{program}.lnk"))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        for program in PROGRAMS {
            let _ = fs::remove_file(self.path(program));
        }
        for ext in DOCUMENTS {
            let _ = fs::remove_file(self.document(ext));
        }
        let _ = fs::remove_dir(self.0.join("Open"));
        let _ = fs::remove_dir(&self.0);
    }
}

#[test]
#[ignore = "live folder navigation on an isolated Windows desktop"]
fn opening_a_folder_draws_icons_with_the_first_names() {
    let mut links = None;
    let dir = capture_from(
        "first-icons",
        concat!(
            "active;mods,plain;dpi,100;client,1387,894;wait,1550;",
            "double,455,178;burst,18,396,134,180,330;wait,1400;burst,1,396,134,180,330",
        ),
        || links.insert(Folder::links()).0.clone(),
    );
    let mut visible = 0;
    let mut missing = Vec::new();
    let mut complete = false;
    for frame in 0..=18 {
        let image = screenshot(&dir, frame);
        let ink = |left, top, width| {
            (top..top + 16)
                .map(|y| {
                    (left..left + width)
                        .filter(|&x| image.get_pixel(x, y).0.into_iter().max().unwrap() > 128)
                        .count()
                })
                .sum::<usize>()
        };
        // The source folder has one row. The second name means we've
        // reached the destination, even if the selection has not moved yet.
        if ink(29, 65, 120) < 9 {
            continue;
        }
        visible += 1;
        let mut distinct = std::collections::HashSet::new();
        for row in 0..PROGRAMS.len() as u32 {
            let y = 37 + row * 28;
            assert!(ink(29, y, 120) >= 9, "frame {frame}, name {row}");
            if ink(9, y, 16) < 12 {
                missing.push((frame, row));
            }
            distinct.insert(
                image::imageops::crop_imm(&image, 9, y, 16, 16)
                    .to_image()
                    .into_raw(),
            );
        }
        // A permanently generic icon is also a failure. Avoid hard-coding
        // app artwork that may change between Windows releases.
        complete = distinct.len() >= PROGRAMS.len() / 2;
    }
    assert!(visible >= 2, "no folder transition captured");
    assert!(
        missing.is_empty(),
        "blank icon slots (frame, row) {missing:?}"
    );
    assert!(complete, "the final shortcut icons never arrived");
}

/// Record only the Status glyphs. The fixture can be an existing synced
/// folder. No filename, document or change to sync settings is required.
#[test]
#[ignore = "live cloud folder with 37 stable badges in Details view"]
fn cloud_badges_arrive_together() {
    const BURST: usize = 16;
    let path = env::var("RSEXPLORER_TEST_CLOUD_ROWS").unwrap_or_default();
    if env::var_os("RSEXPLORER_COMPARE_REPLAY").is_none() {
        assert!(
            Path::new(&path).is_absolute() && !path.contains([',', ';']),
            "Set RSEXPLORER_TEST_CLOUD_ROWS to a synced folder with 37 or more items or pass --skip cloud"
        );
    }
    let burst = |rows: u32| {
        let strip = format!("660,165,20,{}", rows * 31);
        format!("burst,{BURST},{strip};wait,800;still,0,{strip};")
    };
    let frames = burst(19);
    let tall = burst(37);
    let steps = format!(
        "active;mods,plain;dpi,100;client,1210,830;wait,850;move,957,90;\
         mods,ctrl;key,76;mods,plain;wait,245;text,{path};wait,410;postkey,13;{frames}\
         postkey,116;{frames}back,955,515;wait,750;forward,955,515;{frames}\
         client,1210,1410;wait,850;right,121,23;wait,370;click,182,142;{tall}caption;metrics"
    );
    let dir = capture("cloud-status", &steps);
    // A duplicate must inherit the measured area. Using the startup
    // estimate would fill the first 32 slots ahead of the rest.
    let title = fs::read_to_string(dir.join("captions.txt")).unwrap();
    assert!(
        title.trim_end().ends_with("and 1 more tab - RSExplorer"),
        "duplicate tab did not open"
    );
    for (pass, action) in ["open", "refresh", "forward", "duplicate"]
        .into_iter()
        .enumerate()
    {
        let start = pass * (BURST + 1);
        let last = screenshot(&dir, start + BURST);
        let rows = last.height() / 31;
        assert_eq!(rows, if action == "duplicate" { 37 } else { 19 });
        let mut masks = Vec::new();
        for row in 0..rows {
            let top = row * 31 + 7;
            let mut mask = Vec::new();
            for y in top..top + 16 {
                for x in 2..18 {
                    let rgb = last.get_pixel(x, y).0;
                    let hi = *rgb.iter().max().unwrap();
                    let lo = *rgb.iter().min().unwrap();
                    if hi > 120 && hi - lo > 40 {
                        mask.push((x, y, rgb));
                    }
                }
            }
            assert!(
                mask.len() >= 4,
                "missing badge in final {action} row {row}, check fixture"
            );
            masks.push(mask);
        }
        let mut seen = false;
        for frame in start..=start + BURST {
            let image = screenshot(&dir, frame);
            let count = masks
                .iter()
                .filter(|mask| {
                    let present = mask
                        .iter()
                        .filter(|&&(x, y, rgb)| {
                            image
                                .get_pixel(x, y)
                                .0
                                .into_iter()
                                .zip(rgb)
                                .all(|(a, b)| a.abs_diff(b) <= 32)
                        })
                        .count();
                    present * 2 >= mask.len()
                })
                .count();
            assert!(
                count == rows as usize
                    || count == 0 && (action == "duplicate" || !seen && action != "refresh"),
                "{action} frame {frame} has {count} of {rows} badges"
            );
            seen |= count > 0;
        }
        assert!(seen, "no Status column after {action}");
    }
}

/// Relaunch with only the saved icons from the first isolated profile.
/// Compare the first visible names with the final rows in this new process.
/// The first row is under the mouse, so its hover shade can change.
#[test]
#[ignore = "two live folder transitions on isolated Windows desktops"]
fn saved_shortcut_artwork_is_visible_with_the_first_names() {
    check_saved("cold-links", "warm-links", Folder::links, PROGRAMS.len());
}

#[test]
#[ignore = "two live folder transitions on isolated Windows desktops"]
fn saved_document_artwork_is_visible_with_the_first_names() {
    check_saved(
        "cold-types",
        "warm-types",
        Folder::documents,
        DOCUMENTS.len(),
    );
}

/// Losing the native client must retire every hover in it. The first
/// move back can have exactly the same position as the last one inside.
#[test]
#[ignore = "pointer entry and exit on an isolated Windows desktop"]
fn leaving_the_window_clears_the_row_and_same_point_reentry_works() {
    let mut folder = None;
    let dir = capture_from(
        "exit-hover",
        concat!(
            "active;mods,plain;dpi,100;client,1100,550;wait,1094;",
            "move,314,102;wait,252;still;move,420,369;wait,208;still;",
            "leave;wait,741;still;move,420,369;wait,207;still;",
            "wheel,420,369,-1;wait,319;still;leave;wait,251;still;",
            "wheel-only,420,369,-1;wait,379;still;move,314,102;wait,234;still;",
            "move,420,369;wait,1002;still;leave;wait,299;still",
        ),
        || folder.insert(Folder::documents()).0.join("Open"),
    );
    let images: Vec<_> = (0..10).map(|n| screenshot(&dir, n)).collect();
    let row = |a: usize, b: usize| {
        let (x, y) = (401, 365);
        delta(&images[a], (x, y), &images[b], (x, y), (223, 11))
    };
    let tip = |a: usize, b: usize| delta(&images[a], (424, 391), &images[b], (424, 391), (220, 92));
    let deltas = [(0, 1), (0, 2), (0, 3), (4, 5), (6, 7), (7, 8), (7, 9)].map(|(a, b)| row(a, b));
    eprintln!(
        "pointer transitions {deltas:?}, tip {} after exit {}",
        tip(7, 8),
        tip(7, 9)
    );
    assert!(row(0, 1) > 1100, "no initial hover");
    assert!(
        row(0, 2) < 60 && tip(0, 2) < 60,
        "stale hover or pending tip after leaving"
    );
    assert!(row(0, 3) > 1100, "first move back into the window was lost");
    assert!(
        row(4, 5) > 1100,
        "the wheel's hot row stayed painted on exit"
    );
    assert!(
        row(6, 7) < 60,
        "a wheel event created a hover without an entry"
    );
    assert!(tip(7, 8) > 1200, "no fresh infotip");
    assert!(
        row(7, 9) < 60 && tip(7, 9) < 60,
        "visible tip or hot row outlived the pointer"
    );
}

/// Scrolling changes the row beneath a still pointer. Both a visible
/// infotip and one that is waiting to appear must leave with the old row.
#[test]
#[ignore = "live hover timing on an isolated Windows desktop"]
fn wheel_retires_visible_and_pending_file_tips() {
    let mut folder = None;
    let dir = capture_from(
        "wheel-tips",
        concat!(
            "active;mods,plain;dpi,100;client,1100,550;wait,1192;",
            "move,314,102;wait,272;still;move,420,362;wait,992;still;",
            "wheel,420,362,-1;wait,625;still;move,314,102;wait,287;still;",
            "move,420,362;wait,325;wheel,420,362,-1;wait,794;still;",
            "move,314,102;wait,291;still;move,420,362;wait,927;still",
        ),
        || folder.insert(Folder::documents()).0.join("Open"),
    );
    let images: Vec<_> = (0..7).map(|n| screenshot(&dir, n)).collect();
    let tip = |a: usize, b: usize| delta(&images[a], (424, 384), &images[b], (424, 384), (220, 92));
    assert!(tip(0, 1) > 1200 && tip(5, 6) > 1200, "expected fresh tips");
    for (before, scrolled, rest) in [(0, 2, 3), (3, 4, 5)] {
        assert!(
            delta(
                &images[before],
                (398, 182),
                &images[rest],
                (398, 182),
                (190, 134)
            ) > 500,
            "the list did not scroll"
        );
        assert!(tip(scrolled, rest) < 60, "stale tip after frame {scrolled}");
    }
}

fn check_saved(cold_name: &str, warm_name: &str, create: fn() -> Folder, rows: usize) {
    let mut folder = None;
    let height = 50 + 28 * rows;
    let steps = format!(
        "active;mods,plain;dpi,100;client,1387,894;wait,1518;\
         double,455,178;burst,14,396,134,180,{height};wait,1627;burst,1,396,134,180,{height}"
    );
    let cold = capture_from(cold_name, &steps, || folder.insert(create()).0.clone());
    let warm = capture_prepared(
        warm_name,
        &steps,
        || folder.as_ref().unwrap().0.clone(),
        |dir| {
            let icons = Path::new("profile/RSExplorer/cache/icons");
            let dest = dir.join(icons);
            fs::create_dir_all(&dest).unwrap();
            for file in fs::read_dir(cold.join(icons)).into_iter().flatten() {
                let file = file.unwrap();
                if file.file_type().unwrap().is_file()
                    && file.path().extension().is_some_and(|ext| ext == "img")
                {
                    fs::copy(file.path(), dest.join(file.file_name())).unwrap();
                }
            }
        },
    );
    let end = screenshot(&warm, 14);
    let settled = (1..rows as u32)
        .map(|row| {
            image::imageops::crop_imm(&end, 9, 37 + row * 28, 16, 16)
                .to_image()
                .into_raw()
        })
        .collect::<std::collections::HashSet<_>>();
    assert!(
        settled.len() >= 4,
        "no distinct Shell artwork in the final frame"
    );
    let mut frames = 0;
    for frame in 0..14 {
        let image = screenshot(&warm, frame);
        if delta(&image, (29, 65), &end, (29, 65), (110, 16)) > 4 {
            continue;
        }
        frames += 1;
        for row in 1..rows as u32 {
            let corner = (9, 37 + row * 28);
            let different = delta(&image, corner, &end, corner, (16, 16));
            assert!(
                different < 5,
                "row {row} changed {different} pixels after frame {frame}"
            );
        }
    }
    assert!(frames > 1, "no destination captured");
}

/// Explorer preserves the full-height slot when a directory opens or
/// refreshes. A deliberate change of view can fit the landscape images.
/// Reusing the same ten pictures separates layout policy from cache warmth.
#[test]
#[ignore = "live photo navigation and view changes on a Windows desktop"]
fn opening_and_refreshing_pictures_keep_the_full_icon_rows() {
    struct Pictures(PathBuf);
    impl Drop for Pictures {
        fn drop(&mut self) {
            for n in 1..=10 {
                let _ = fs::remove_file(self.0.join(format!("Frame {n:02}.png")));
            }
            let _ = fs::remove_dir(&self.0);
        }
    }
    let mut pictures = None;
    let dir = capture_from(
        "photo-rows",
        concat!(
            "active;mods,plain;dpi,100;client,1387,894;wait,1690;",
            "move,1300,748;wait,323;still;",
            "mods,ctrl+shift;key,54;mods,plain;wait,523;",
            "mods,ctrl+shift;key,50;mods,plain;wait,1083;still;",
            "key,116;wait,1020;still;",
            "mods,ctrl+shift;key,51;mods,plain;wait,580;",
            "mods,ctrl+shift;key,50;mods,plain;wait,747;still;",
            "key,116;wait,1073;still",
        ),
        || {
            let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("rows-{}-{}", std::process::id(), time.as_nanos()));
            fs::create_dir(&path).unwrap();
            let folder = pictures.insert(Pictures(path));
            for n in 1..=10 {
                let image = RgbImage::from_pixel(320, 200, image::Rgb([38, 148, 195]));
                image
                    .save(folder.0.join(format!("Frame {n:02}.png")))
                    .unwrap();
            }
            folder.0.clone()
        },
    );
    let mut tops = Vec::new();
    for frame in 0..5 {
        let image = screenshot(&dir, frame);
        let top = (144..215).find(|&y| {
            let [red, green, blue] = image.get_pixel(438, y).0;
            red < 60 && green > 125 && blue > 170
        });
        tops.push(top.expect("missing first photo"));
    }
    // Native 96 DPI after Open, Details → Large, F5, Medium → Large, F5.
    assert_eq!(tops, [180, 146, 180, 146, 180]);
}
