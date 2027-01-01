//! Render acceptance tests against a captured Windows Explorer baseline.
//! Run from the repository root with
//! cargo test --release --test explorer_baseline -- --ignored --nocapture --test-threads=1
//! For local folders only, append --skip cloud. See tools/compare/README.md.
//! Both the fixture and the reference PNGs are local. The test runs RSExplorer on
//! a non-input desktop and never sends keys or changes settings in Explorer.

#[path = "explorer_baseline/access.rs"]
mod access;
#[path = "explorer_baseline/chrome.rs"]
mod chrome;
#[path = "explorer_baseline/desktop.rs"]
mod desktop;
#[cfg(feature = "comparison")]
#[path = "explorer_baseline/home.rs"]
mod home;
#[path = "explorer_baseline/icons.rs"]
mod icons;
#[path = "explorer_baseline/rename.rs"]
mod rename;
#[path = "explorer_baseline/review.rs"]
mod review;
#[cfg(feature = "comparison")]
#[path = "explorer_baseline/search.rs"]
mod search;
#[path = "explorer_baseline/tabs.rs"]
mod tabs;
#[path = "explorer_baseline/welcome.rs"]
mod welcome;

use image::{Rgb, RgbImage};
use std::{
    env, fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

fn fixture() -> PathBuf {
    env::var_os("RSEXPLORER_TEST_FIXTURE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\RSExplorerRef"))
}

fn output() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/compare/out")
}

fn baseline(name: &str) -> RgbImage {
    let path = output().join("reference").join(format!("{name}.png"));
    image::open(&path)
        .unwrap_or_else(|e| panic!("Explorer reference {}: {e}", path.display()))
        .to_rgb8()
}

/// The scale of the main display in percent. The driver gives RSExplorer any scale it likes, but
/// what Windows' own programs draw into it has that of the display.
fn display_scale() -> u32 {
    use windows::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint},
        UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
            SetThreadDpiAwarenessContext,
        },
    };
    let (mut across, mut down) = (0, 0);
    unsafe {
        let before = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let read = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut across, &mut down);
        SetThreadDpiAwarenessContext(before);
        read.expect("the scale of the main display");
    }
    across * 100 / 96
}

fn capture(label: &str, steps: &str) -> PathBuf {
    capture_from(label, steps, fixture)
}

fn cloud_fixture() -> PathBuf {
    env::var_os("RSEXPLORER_TEST_CLOUD_FOLDER")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .expect("Set RSEXPLORER_TEST_CLOUD_FOLDER for live cloud tests or pass --skip cloud")
}

fn capture_from(label: &str, steps: &str, folder: impl FnOnce() -> PathBuf) -> PathBuf {
    capture_prepared(label, steps, folder, |_| {})
}

fn capture_prepared(
    label: &str,
    steps: &str,
    folder: impl FnOnce() -> PathBuf,
    prepare: impl FnOnce(&Path),
) -> PathBuf {
    // The Explorer references emulate the whole display in the client's
    // area even when its DPI is larger than that of the physical monitor.
    // desktop.rs separately exercises the real monitor and owned popups.
    capture_display(label, steps, folder, prepare, "client")
}

fn capture_display(
    label: &str,
    steps: &str,
    folder: impl FnOnce() -> PathBuf,
    prepare: impl FnOnce(&Path),
    work_area: &str,
) -> PathBuf {
    capture_configured(label, steps, folder, work_area, |dir, _| prepare(dir))
}

fn comparison_binary() -> PathBuf {
    env::var_os("RSEXPLORER_COMPARE_BINARY")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_rsexplorer").into())
        .into()
}

fn capture_configured(
    label: &str,
    steps: &str,
    folder: impl FnOnce() -> PathBuf,
    work_area: &str,
    configure: impl FnOnce(&Path, &mut Command),
) -> PathBuf {
    let root = output();
    if let Some(prefix) = env::var_os("RSEXPLORER_COMPARE_REPLAY") {
        return root.join(format!("{}{}", prefix.to_string_lossy(), label));
    }
    // A replay depends only on the saved frames. Require the fixture for a
    // live capture, so a missing folder cannot produce a passing test.
    let folder = folder();
    // Windows can recycle process IDs between runs. Keep the same prefix for
    // every case in one run without ever reusing a stale screenshot.
    static RUN: OnceLock<String> = OnceLock::new();
    let run = RUN.get_or_init(|| {
        let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        format!("{}{}", std::process::id(), time.as_millis())
    });
    let name = format!("accept-{run}-{label}");
    let dir = root.join(&name);
    assert!(
        !dir.exists(),
        "use a new capture name for {}",
        dir.display()
    );
    let mut request = Command::new("pwsh");
    request
        .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("RSEXPLORER_OPAQUE", "1")
        .env("RSEXPLORER_TEST_THEME", "dark")
        .env("RSEXPLORER_TEST_WORK_AREA", work_area)
        .env_remove("RSEXPLORER_TEST_SCROLLBARS")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-File",
            "tools/compare/isolated.ps1",
            "-Name",
            &name,
        ])
        .arg("-Binary")
        .arg(comparison_binary())
        .arg("-Folder")
        .arg(folder)
        .arg("-Steps")
        .arg(steps);
    configure(&dir, &mut request);
    let result = request
        .output()
        .expect("pwsh and the isolated capture harness");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Third-party context handlers can launch background helpers on a
    // private desktop. A completed capture must have no surviving children.
    let counts = fs::read_to_string(dir.join("job.tsv")).expect("capture job accounting");
    let (started, remaining) = counts.trim().split_once('\t').unwrap();
    assert!(started.parse::<u32>().unwrap() >= 1);
    assert_eq!(remaining, "0", "child process leaked after {name}");
    dir
}

fn screenshot(path: &Path, frame: usize) -> RgbImage {
    let name = format!("{frame:02}-");
    let mut files = fs::read_dir(path)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|f| {
            f.extension().is_some_and(|e| e == "png")
                && f.file_name().unwrap().to_string_lossy().starts_with(&name)
        });
    let file = files
        .next()
        .unwrap_or_else(|| panic!("{} missing frame {frame}", path.display()));
    assert!(
        files.next().is_none(),
        "ambiguous frame {frame} in {}",
        path.display()
    );
    image::open(&file).unwrap().to_rgb8()
}

#[derive(Clone, Copy, Debug)]
struct Menu {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    thumb: u32,
    separator_inset: Option<u32>,
}

fn surface([r, g, b]: [u8; 3]) -> bool {
    // Dark Explorer and RSExplorer fill. The native acrylic varies by 1-2 levels.
    [r, g, b].into_iter().all(|v| (40..=46).contains(&v))
}

fn pixels(n: f32, scale: f32) -> u32 {
    (n * scale).round() as u32
}

/// A thumb is continuous. An arrow, shortcut or focus outline is not.
fn longest_thumb(image: &RgbImage, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> u32 {
    let mut thumb = 0;
    for x in xs {
        let mut run = 0;
        for y in ys.clone() {
            let [r, g, b] = image.get_pixel(x, y).0;
            if (80..=204).contains(&r) && r.abs_diff(g) < 4 && g.abs_diff(b) < 4 {
                run += 1;
                thumb = thumb.max(run);
            } else {
                run = 0;
            }
        }
    }
    thumb
}

impl Menu {
    /// The anchor and a broad search window are known. Infer the real width
    /// from the outer surface. Separately measure how far the rows extend.
    fn measure(image: &RgbImage, left: u32, scale: f32) -> Self {
        let h = image.height();
        let end = (left + pixels(372., scale)).min(image.width());
        let at = |x| (0..h).filter(|&y| surface(image.get_pixel(x, y).0)).count() as u32;
        let peak = at(left + pixels(3., scale));
        assert!(
            peak > pixels(100., scale),
            "menu did not appear at x={left}"
        );
        // The pane divider can have the same color as the menu. Require
        // a continuous band wider than that divider at the right edge.
        let span = pixels(2., scale).max(2);
        let last = (left + span..end)
            .rev()
            .find(|&x| (x - span..=x).rev().all(|column| at(column) * 5 > peak * 3))
            .unwrap();
        let right = (last + 1 + pixels(1., scale)).min(image.width());
        let width = right - left;
        let line = |y| {
            (left..right)
                .step_by(3)
                .filter(|&x| surface(image.get_pixel(x, y).0))
                .count() as u32
                * 6
                > width
        };
        // The address bar can have the same fill as the popup. Locate the
        // single longest inside edge, bridging the thin divider below the
        // quick actions. Only search near that edge for the rounded corners.
        let edge = left + pixels(2., scale);
        let gap = pixels(2., scale);
        let mut longest = 0..0;
        let mut run = 0..0;
        for y in (0..h).filter(|&y| surface(image.get_pixel(edge, y).0)) {
            if y > run.end + gap {
                run.start = y;
            }
            run.end = y + 1;
            if run.end - run.start > longest.end - longest.start {
                longest = run.clone();
            }
        }
        let corner = pixels(8., scale);
        assert!(longest.end - longest.start > pixels(60., scale));
        // A same-coloured band can touch the edge. In the top corner
        // distinguish the full-window band from the bounded menu surface.
        let top = (longest.start.saturating_sub(corner)..longest.start + 2 * corner)
            .find(|&y| {
                line(y)
                    && (!surface(image.get_pixel(left.saturating_sub(gap), y).0)
                        || !surface(image.get_pixel((right + gap).min(image.width() - 1), y).0))
            })
            .expect("missing top border")
            .saturating_sub(pixels(1., scale));
        let underhang = (longest.end..(longest.end + corner).min(h))
            .take_while(|&y| line(y))
            .count() as u32;
        let bottom = (longest.end + underhang + pixels(1., scale)).min(h);
        let thumb = longest_thumb(
            image,
            right - pixels(14., scale)..right - pixels(2., scale),
            top..bottom.min(h),
        );
        // The separator below the pinned toolbar extends farther than the
        // rows if a scroll gutter is reserved. Measure the largest inset of
        // all long horizontal separators, even if the thumb is transparent.
        let separator = |x, y| {
            let [r, g, b] = image.get_pixel(x, y).0;
            (59..=66).contains(&r) && r.abs_diff(g) <= 2 && g.abs_diff(b) <= 2
        };
        let start = left + pixels(12., scale);
        let end = right - pixels(36., scale);
        let separator_inset = (top + pixels(5., scale)..bottom - pixels(5., scale))
            .filter(|&y| (start..end).step_by(7).all(|x| separator(x, y)))
            .map(|y| {
                // A thumb painted over a full-width rule can interrupt it.
                // Find the last pixel of the rule inside the window border.
                let edge = (end..right - pixels(2., scale))
                    .rfind(|&x| separator(x, y))
                    .map_or(end, |x| x + 1);
                right - edge
            })
            .max();
        Self {
            left,
            top,
            width,
            height: bottom - top,
            thumb,
            separator_inset,
        }
    }

    fn compare(self, reference: Self, scale: f32, description: &str, failures: &mut Vec<String>) {
        self.compare_geometry(
            reference.width as f32 / 2.,
            reference.separator_inset.map(|n| n as f32 / 2.),
            scale,
            description,
            failures,
        );
    }

    fn compare_cloud(self, description: &str, failures: &mut Vec<String>) {
        // Explorer on the online-only folder, 96 DPI, Dec 20. The popup
        // bridge is 349 px across with a 10 px shadow on each side. A
        // plain local folder has a different native width and command set.
        self.compare_geometry(329., Some(4.), 1., description, failures);
    }

    fn compare_geometry(
        self,
        width: f32,
        inset: Option<f32>,
        scale: f32,
        description: &str,
        failures: &mut Vec<String>,
    ) {
        let expected = pixels(width, scale);
        if self.width.abs_diff(expected) > 2 {
            failures.push(format!(
                "{description} measured {}px, Explorer width at this DPI is {expected}px",
                self.width
            ));
        }
        if let Some(inset) = inset {
            let expected = pixels(inset, scale);
            match self.separator_inset {
                None => failures.push(format!("{description} has no visible separator")),
                Some(actual) if actual > expected + 2 => failures.push(format!(
                    "{description} leaves a {actual}px gutter at the right edge (expected {expected}px)"
                )),
                _ => {}
            }
        }
        if self.thumb > pixels(20., scale) {
            failures.push(format!(
                "{description} has a {}px vertical scrollbar",
                self.thumb
            ));
        }
    }
}

#[test]
fn menu_comparison_rejects_both_a_scrollbar_and_an_empty_gutter() {
    use image::Rgb;
    // Geometry of the reported case. The border never moved, even though
    // every row below the toolbar gave up 17 pixels to a scroll track.
    let surface = |inset: u32, thumb: bool| {
        RgbImage::from_fn(360, 550, |x, y| {
            let grey = if (346..348).contains(&x) {
                44 // underlying pane divider outside the menu
            } else if !(11..325).contains(&x) || !(11..519).contains(&y) {
                24
            } else if thumb && (315..318).contains(&x) && (90..500).contains(&y) {
                149
            } else if x >= 14 && ((y == 69 && x < 322) || (y == 333 && x < 326 - inset)) {
                61
            } else {
                43
            };
            Rgb([grey; 3])
        })
    };
    let baseline = Menu {
        left: 20,
        top: 20,
        width: 633,
        height: 1020,
        thumb: 0,
        separator_inset: Some(8),
    };
    for (inset, thumb) in [(4, false), (4, true), (21, false), (21, true)] {
        let measured = Menu::measure(&surface(inset, thumb), 10, 1.);
        let mut failures = Vec::new();
        measured.compare(baseline, 1., "cloud", &mut failures);
        assert_eq!(measured.width, 316);
        assert_eq!(measured.thumb, if thumb { 410 } else { 0 });
        assert_eq!(measured.separator_inset, Some(inset));
        assert_eq!(failures.len(), usize::from(thumb) + usize::from(inset > 4));
    }
}

#[test]
fn menu_edges_ignore_the_address_bar_and_selection_behind_it() {
    let image = RgbImage::from_fn(490, 740, |x, y| {
        let grey = if (40..48).contains(&y) || (175..183).contains(&y) || y == 721 {
            44
        } else if (51..365).contains(&x) && (184..692).contains(&y) {
            if y == 242 { 62 } else { 43 }
        } else {
            24
        };
        Rgb([grey; 3])
    });
    let menu = Menu::measure(&image, 50, 1.);
    assert_eq!((menu.top, menu.height), (183, 510));
}

fn menu_steps(dpi: u32) -> String {
    format!(
        "active;mods,plain;dpi,{dpi};client,1200,853;wait,850;right,501,180;menu-ready;wait,240;still;key,36;wait,240;still;escape;wait,205;right,501,375;menu-ready;wait,240;still;escape;wait,232;right,830,497;menu-ready;wait,240;still;escape;wait,215;client,1200,652;wait,323;right,452,178;menu-ready;wait,240;move,541,475;wait,245;still;escape;wait,216;client,1200,469;wait,321;right,451,262;menu-ready;wait,240;still;escape;wait,225;client,1200,375;wait,317;right,453,178;menu-ready;wait,240;still;key,35;wait,285;still;wheel,630,188,6;wait,278;still;wheel,531,22,-6;wait,412;still;escape;wait,190;metrics"
    )
}

const NOTICEABLE: u8 = 30;

fn channel_difference(a: Rgb<u8>, b: Rgb<u8>) -> u8 {
    a.0.into_iter()
        .zip(b.0)
        .map(|(a, b)| a.abs_diff(b))
        .max()
        .unwrap()
}

fn changed(a: Rgb<u8>, b: Rgb<u8>) -> bool {
    channel_difference(a, b) > NOTICEABLE
}

fn delta(a: &RgbImage, from: (u32, u32), b: &RgbImage, to: (u32, u32), size: (u32, u32)) -> u32 {
    let mut n = 0;
    for dy in 0..size.1 {
        for dx in 0..size.0 {
            let x = a.get_pixel(from.0 + dx, from.1 + dy);
            let y = b.get_pixel(to.0 + dx, to.1 + dy);
            if changed(*x, *y) {
                n += 1;
            }
        }
    }
    n
}

#[test]
#[ignore = "needs local Explorer captures, an RSExplorerRef fixture and a Windows desktop"]
fn context_menus_match_explorer() {
    let folder = baseline("context/folder-alpha");
    let file = baseline("context/file-notes");
    let background = baseline("context/background");
    let anchors = [
        Menu::measure(&folder, 1002, 2.),
        Menu::measure(&file, 1002, 2.),
        Menu::measure(&background, 2160, 2.),
    ];
    println!("Explorer {anchors:?}");
    for menu in anchors {
        assert!(menu.thumb <= 40);
        assert!(menu.separator_inset.is_some_and(|n| n <= 10), "{menu:?}");
    }
    assert_eq!(anchors[0].width, 633);
    assert_eq!(anchors[0].height, 938);
    let mut failures = Vec::new();
    let scales =
        env::var("RSEXPLORER_COMPARE_DPI").unwrap_or_else(|_| "100,125,150,175,200".into());
    for dpi in scales.split(',').map(|s| s.parse::<u32>().unwrap()) {
        let scale = dpi as f32 / 100.;
        let captures = capture(&dpi.to_string(), &menu_steps(dpi));
        let mut short = Vec::new();
        let mut full_height = 0;
        for (number, (subject, x, reference)) in [
            ("folder", 501., 0),
            ("keyboard", 501., 0),
            ("file", 501., 1),
            ("background", 830., 2),
            ("near-fit", 452., 0),
            ("above", 451., 0),
            ("short", 453., 0),
            ("end", 453., 0),
            ("wheel up", 453., 0),
            ("wheel down", 453., 0),
        ]
        .into_iter()
        .enumerate()
        {
            let im = screenshot(&captures, number);
            let actual = Menu::measure(&im, (x * scale) as u32, scale);
            let label = format!("{dpi}% {subject}");
            println!("{label} {actual:?}");
            actual.compare(anchors[reference], scale, &label, &mut failures);
            if dpi == 200 && matches!(number, 1..=3) {
                let original = [&folder, &file, &background][reference];
                let name = ["folder", "file", "background"][reference];
                review::menus(
                    &captures,
                    name,
                    (original, anchors[reference]),
                    (&im, actual),
                );
            }
            if number == 0 {
                full_height = actual.height;
            }
            if matches!(number, 1 | 4 | 5)
                // At 150% it doesn't: Explorer's is 706 pixels on a display of 704.
                && full_height <= im.height()
                && actual.height.abs_diff(full_height) > 2
            {
                failures.push(format!(
                    "{label} height changed from {full_height} to {} despite enough room",
                    actual.height
                ));
            }
            if dpi == 200 && number == 1 {
                // Common commands only. Never assert which third-party
                // applications are currently installed or their order.
                let icon = icons::folder_icon_reference(&folder, anchors[0]);
                let different = delta(
                    &icon,
                    (0, 0),
                    &im,
                    (actual.left + 24, actual.top + 134),
                    (48, 48),
                );
                if different > 120 {
                    failures.push(format!(
                        "{label} folder application icon differs in {different} pixels (limit 120)"
                    ));
                }
                for (region, x, y, w, h, limit) in [
                    ("keyboard focus", 8, 8, 120, 104, 560),
                    ("Open label", 78, 141, 174, 42, 340),
                    ("Open shortcut", 455, 139, 120, 45, 280),
                    ("new tab", 24, 193, 299, 56, 850),
                    ("submenu arrow", 574, 457, 37, 43, 18),
                ] {
                    let changed = delta(
                        &folder,
                        (anchors[0].left + x, anchors[0].top + y),
                        &im,
                        (actual.left + x, actual.top + y),
                        (w, h),
                    );
                    println!("{region} {changed} different pixels");
                    if changed > limit {
                        failures.push(format!(
                            "{label} {region}: {changed} different pixels (limit {limit})"
                        ));
                    }
                }
            }
            if number >= 6 {
                short.push(im);
            }
        }
        // Exercise both scroll directions and both halves of the flyout.
        let origin = (pixels(464., scale), pixels(79., scale));
        let size = (pixels(170., scale), pixels(217., scale));
        for (a, b, changed) in [(0, 1, true), (0, 2, false), (1, 3, false)] {
            let diff = delta(&short[a], origin, &short[b], origin, size);
            let limit = pixels(160., scale * scale);
            if (diff > limit) != changed {
                failures.push(format!(
                    "{dpi}% clipped menu frames {a} and {b}: {diff} differing command pixels"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The reported case has an extra OneDrive command inserted above the
/// extensions. Reopen either side of the one-pixel boundary instead of
/// assuming the last menu layout was correct just because it fit once.
fn check_availability(frame: &RgbImage, menu: Menu, description: &str) {
    // Directly below Properties, Windows keeps both availability commands.
    // These are text pixels only, excluding the icon and the divider.
    for (name, top, low, high) in [("Keep", 336, 180, 255), ("Free", 368, 118, 124)] {
        let ink = image::imageops::crop_imm(frame, menu.left + 42, menu.top + top, 92, 18);
        let brightest = ink.to_image().pixels().map(|p| p[1]).max().unwrap();
        assert!(
            (low..=high).contains(&brightest),
            "{description} {name}: unexpected ink level {brightest}"
        );
    }
}

#[test]
#[ignore = "needs a sync folder containing just an empty online-only subfolder"]
fn cloud_folder_menu_stays_full_width() {
    let mut commands = String::from(
        "active;mods,plain;dpi,100;client,1200,815;wait,1272;right,492,180;wait,202;still;wait,428;still;menu-ready;move,574,480;wait,245;still;escape;wait,218;",
    );
    use std::fmt::Write as _;
    for height in 695..=699 {
        write!(commands,"client,1200,{height};wait,270;right,452,183;menu-ready;move,556,479;wait,211;still;escape;wait,218;").unwrap();
    }
    commands.push_str("client,1200,563;wait,306;right,452,183;menu-ready;move,558,318;wait,228;still;key,35;wait,240;still;escape;wait,212;metrics");
    let captures = capture_from("cloud", &commands, cloud_fixture);
    let mut failures = Vec::new();
    let mut natural = None;
    for i in 0..10 {
        let frame = screenshot(&captures, i);
        let menu = Menu::measure(&frame, if i <= 2 { 492 } else { 452 }, 1.);
        let description = format!("Cloud folder at {}px, frame {i}", frame.height());
        println!("{description} {menu:?}");
        menu.compare_cloud(&description, &mut failures);
        // The first frame and the final frame must use the same origin.
        // 815 less the native strip (60) and measured body (659) leaves
        // 96 pixels. Only the painted 542 pixels are interactive.
        if i <= 2 && menu.top.abs_diff(96) > 1 {
            failures.push(format!(
                "{description} shifted from Explorer's 96px origin to {}",
                menu.top
            ));
        }
        if i < 2 {
            // During enumeration the command count can grow, but the popup
            // must already be usable and have the correct width and edges.
            continue;
        }
        check_availability(&frame, menu, &description);
        let (first, expected) = natural.get_or_insert_with(|| (frame.clone(), menu));
        if i > 2 {
            review::menus(
                &captures,
                &format!("tall-vs-{}-{i}", frame.height()),
                (first, *expected),
                (&frame, menu),
            );
        }
        if expected.height <= frame.height() {
            if menu.height != expected.height {
                failures.push(format!(
                    "{description} should be {}px tall",
                    expected.height
                ));
                continue;
            }
            // Stable first and last commands must be visible, including
            // after Home/End. Exclude the outer keyboard focus outline.
            for y in [17, expected.height - 28] {
                if delta(
                    first,
                    (expected.left + 18, expected.top + y),
                    &frame,
                    (menu.left + 18, menu.top + y),
                    (192, 15),
                ) > 150
                {
                    failures.push(format!("{description} lost commands at y={y}"));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

type Position = (u32, u32);
// View, Photos (where native focus was left), cover.png and notes.txt.
const LAYOUTS: [(&str, Position, Position, Position); 8] = [
    ("extra-large", (892, 212), (1172, 217), (470, 366)),
    ("large", (781, 198), (1001, 200), (1220, 201)),
    ("medium", (652, 175), (815, 176), (966, 176)),
    ("small", (553, 190), (1173, 189), (864, 221)),
    ("list", (460, 255), (466, 323), (466, 389)),
    ("details", (610, 264), (725, 320), (725, 376)),
    ("tiles", (529, 224), (1034, 225), (779, 284)),
    ("content", (526, 313), (894, 412), (894, 510)),
];

fn layout_steps() -> String {
    use std::fmt::Write as _;
    let mut commands = "active;mods,plain;dpi,200;client,1387,893.5;wait,1321".to_owned();
    for (index, (view, (px, py), (x, y), (a, b))) in LAYOUTS.into_iter().enumerate() {
        // The Content still has the pointer on the notes row in its
        // unselected and single-selection states.
        let hover = if view == "content" {
            ";move,894,510;wait,185"
        } else {
            ""
        };
        // Always perform the real gestures. A selection model unit test
        // cannot tell if the mouse hit the wrong tile at this window size.
        write!(
            commands,
            ";click,1266,761;wait,196;mods,ctrl+shift;key,{};mods,plain;wait,761;click,{px},{py};wait,128;click,1266,761;wait,198{hover};still",
            49 + index
        )
        .unwrap();
        let rest = if hover.is_empty() {
            ";move,1262,801;wait,324"
        } else {
            hover
        };
        write!(commands, ";click,{x},{y};wait,176{rest};still").unwrap();
        write!(commands,";mods,ctrl;wait,119;click,{a},{b};wait,188;mods,plain;move,1264,807;wait,390;still;metrics").unwrap();
    }
    commands
}

/// Locate the rectangle that changes from unselected to selected. Buttons,
/// the status area and the tree must not affect which item the test detects.
fn newly_selected(previous: &RgbImage, current: &RgbImage) -> ([u32; 4], usize) {
    let [left, top, width, height] = review::PANE;
    let mut cols = vec![0; (left + width) as usize];
    let mut rows = vec![0; (top + height) as usize];
    let mut count = 0;
    for y in top..top + height {
        for x in left..left + width {
            let before = previous.get_pixel(x, y).0;
            let after = current.get_pixel(x, y).0;
            if (before == [25; 3] || before == [77; 3]) && (after == [80; 3] || after == [98; 3]) {
                cols[x as usize] += 1;
                rows[y as usize] += 1;
                count += 1;
            }
        }
    }
    let edges = |v: Vec<i32>| {
        let lo = v.iter().position(|&n| n > 10).unwrap_or(0);
        let hi = v.iter().rposition(|&n| n > 10).unwrap_or(0);
        (lo as u32, hi as u32)
    };
    let (l, r) = edges(cols);
    let (t, b) = edges(rows);
    ([l, t, r, b], count)
}

fn review_layout(dir: &Path, name: &str, original: &RgbImage, candidate: &RgbImage, failed: bool) {
    // Full-size sheets are 6016 pixels wide. Only keep the failed states
    // by default. A replay can request all 32 from the captured frames.
    if failed || env::var("RSEXPLORER_COMPARE_ALL_IMAGES").is_ok_and(|v| v == "1") {
        review::region(dir, name, original, candidate, review::PANE);
    }
}

#[test]
#[ignore = "needs the Explorer view captures and RSExplorerRef folder"]
fn folder_layouts_match_explorer() {
    let dir = capture("layoutsBase", &layout_steps());
    let mut failures = Vec::new();
    for (index, (view, ..)) in LAYOUTS.into_iter().enumerate() {
        let mut previous = None;
        for (state, name) in ["none", "one", "two"].into_iter().enumerate() {
            let image = screenshot(&dir, index * 3 + state);
            let expect = baseline(&format!("views/{view}-{name}"));
            let id = format!("{view}/{name}");
            let before = failures.len();
            review::compare_pane(&expect, &image, &id, &mut failures);
            if let Some((old_expected, old_image)) = previous {
                let (bounds, area) = newly_selected(&old_expected, &expect);
                let (found, covered) = newly_selected(&old_image, &image);
                print!(" original {bounds:?} ({area}) result {found:?} ({covered})");
                if area == 0
                    || area.abs_diff(covered) > area / 20
                    || bounds.iter().zip(found).any(|(&a, b)| a.abs_diff(b) > 2)
                {
                    failures.push(format!(
                        "{view}/{name}: expected {bounds:?} ({area}), got {found:?} ({covered})"
                    ));
                }
            }
            println!();
            review_layout(&dir, &id, &expect, &image, failures.len() > before);
            previous = Some((expect, image));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A resize is not a request to navigate. In Explorer, shrinking the
/// content pane past the current drive leaves Home and Gallery in place.
/// Compare the same controls across sizes, independent of personal pins.
#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn shrinking_the_window_keeps_the_navigation_pane_in_place() {
    let dir = capture(
        "rail-resize",
        concat!(
            "active;mods,plain;dpi,100;client,1387,1036;wait,1422;",
            "move,1288,315;wait,217;mods,shift;key,117;mods,ctrl;key,36;mods,plain;key,117;wait,380;still;",
            "client,1387,894;wait,435;still;client,1387,840;wait,417;still;",
            "client,1024,611;wait,461;still;client,754,421;wait,466;still;",
            "client,1387,1036;wait,381;still"
        ),
    );
    let first = screenshot(&dir, 0);
    let top = (9, 139);
    let size = (147, 75);
    let mut failures = Vec::new();
    for frame in 1..=5 {
        let now = screenshot(&dir, frame);
        let moved = delta(&first, top, &now, top, size);
        if moved > 120 {
            failures.push(format!(
                "{}x{} moved the top of the tree by {moved} pixels",
                now.width(),
                now.height()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Explorer enters a folder with an item focused, but nothing selected.
/// Back and Up select the directory we left. Escape while the folder is
/// idle must preserve a selection, including its inactive state under F3.
#[test]
#[ignore = "needs the Explorer navigation captures and RSExplorerRef/Photos"]
fn navigation_preserves_focus_and_selection() {
    let dir = capture(
        "folder-focus",
        concat!(
            "active;mods,plain;dpi,200;client,1387,893.5;wait,1470;",
            "move,1297,777;wait,262;click,1297,777;wait,185;",
            "double,501,264;move,1297,777;wait,1031;still;",
            "back,1297,777;wait,902;still;forward,1297,777;wait,991;still;",
            "mods,alt;key,38;mods,plain;wait,810;still;",
            "key,27;wait,221;still;key,114;wait,243;still;",
            "text,a;wait,1641;still;key,27;wait,500;still"
        ),
    );
    let child = baseline("anim/photos-details");
    let parent = baseline("anim/back-in-rsexplorerref");
    let mut errors = Vec::new();
    for (frame, step, reference, height) in [
        (0, "open", &child, 322),
        (1, "back", &parent, 640),
        (2, "forward", &child, 322),
        (3, "up", &parent, 640),
        (4, "escape", &parent, 640),
    ] {
        let actual = screenshot(&dir, frame);
        let position = (792, 277);
        let mut reference = reference.clone();
        // Explorer's picture outlines the first row, most likely because the keyboard was in use.
        // This folder is opened and reached with the mouse, which outlines nothing. Leave out
        // the outline's own two pixels. After a real key nothing here tests the outline.
        if matches!(step, "open" | "forward") {
            let (xs, ys) = (802..=2133, 336..=383);
            for (x, y) in ys.flat_map(|y| xs.clone().map(move |x| (x, y))) {
                if !(804..=2131).contains(&x) || !(338..=381).contains(&y) {
                    reference.put_pixel(x, y, *actual.get_pixel(x, y));
                }
            }
        }
        let delta = delta(&reference, position, &actual, position, (1936, height));
        println!("{step} file pane: {delta} differing pixels");
        if delta > 340 {
            errors.push(format!("{step}: file pane differs by {delta} pixels"));
        }
    }
    let unfocused = screenshot(&dir, 5);
    let result = screenshot(&dir, 6);
    let restored = screenshot(&dir, 7);
    let point = (1100, 525);
    let shade = |image: &RgbImage| image.get_pixel(point.0, point.1)[1];
    for (action, image) in [("F3", &unfocused), ("cancel search", &restored)] {
        if shade(image).abs_diff(0x33) > 2 {
            errors.push(format!(
                "{action} should retain the inactive Photos selection"
            ));
        }
    }
    let origin = (792, 277);
    if delta(&unfocused, origin, &result, origin, (1936, 640)) < 25000 {
        errors.push("typing in search did not replace the listing".into());
    }
    if delta(&unfocused, origin, &restored, origin, (1936, 640)) > 170 {
        errors.push("Escape did not restore the listing under the search box".into());
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// Up from a search shows the folder. Back brings the results again, as they were.
#[test]
#[ignore = "needs the RSExplorerRef folder and a Windows desktop"]
fn back_after_up_returns_to_the_search_results() {
    let dir = capture(
        "search-history",
        concat!(
            "active;mods,plain;dpi,100;client,1200,563;wait,1400;still;",
            "mods,ctrl;key,70;mods,plain;wait,400;text,notes;wait,2500;still;",
            "mods,alt;syskey,38;mods,plain;wait,1200;still;",
            "mods,alt;syskey,37;mods,plain;wait,1500;still"
        ),
    );
    let [folder, results, up, back] = [0, 1, 2, 3].map(|frame| screenshot(&dir, frame));
    // The names alone. Rows can be selected or outlined differently.
    let names = |a: &RgbImage, b: &RgbImage| delta(a, (425, 172), b, (425, 172), (120, 300));
    assert!(names(&folder, &results) > 400, "the search found no less");
    assert!(names(&results, &up) > 400, "Up kept the results");
    assert!(names(&results, &back) < 40, "Back did not return to them");
}

/// A folder reached by a command has no outline until a key is used in its list.
#[test]
#[ignore = "needs RSExplorerRef/Photos and a Windows desktop"]
fn navigation_outlines_no_row_until_a_key_is_used_in_the_list() {
    let dir = capture_from(
        "navigation-cues",
        concat!(
            "active;mods,plain;dpi,100;client,1200,563;wait,1400;",
            "mods,alt;syskey,38;mods,plain;wait,1200;still;",
            "mods,alt;syskey,37;mods,plain;wait,1200;still;",
            "mods,ctrl;key,40;mods,plain;wait,310;still"
        ),
        || fixture().join("Photos"),
    );
    let outline = |frame, top| {
        let image = screenshot(&dir, frame);
        (511..655)
            .filter(|&x| image.get_pixel(x, top)[1] > 210)
            .count()
    };
    assert_eq!(outline(0, 167), 0, "Up outlined the first row");
    assert_eq!(outline(1, 167), 0, "Back outlined the first row");
    assert_eq!(
        outline(2, 195),
        144,
        "Ctrl+Down did not outline the second row"
    );
}
#[test]
#[ignore = "needs the Explorer photo captures and RSExplorerRef/Photos"]
fn photo_layouts_match_explorer() {
    use std::fmt::Write as _;
    // Enter Photos through the file pane. Changing the view at startup
    // would miss a broken double-click or an inherited column set.
    let mut steps = "active;mods,plain;dpi,200;client,1387,893.5;wait,1115;double,560,264;wait,1250;click,566,180;wait,190;click,1154,716;wait,307".to_owned();
    for i in 0..LAYOUTS.len() {
        write!(
            steps,
            ";mods,ctrl+shift;key,{};mods,plain;wait,962;click,1246,749;wait,211;still",
            49 + i
        )
        .unwrap();
    }
    let dir = capture("photos", &steps);
    let mut failures = Vec::new();
    for (i, (view, ..)) in LAYOUTS.into_iter().enumerate() {
        let image = screenshot(&dir, i);
        let expect = baseline(&format!("views/{view}-photos"));
        let id = format!("{view}/photos");
        let before = failures.len();
        review::compare_pane(&expect, &image, &id, &mut failures);
        review_layout(&dir, &id, &expect, &image, failures.len() > before);
        println!();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "needs RSExplorerRef, including the original notes.txt and Alpha folder"]
fn reopening_a_menu_keeps_the_settled_rows_in_place() {
    // Check the very next opening, while the Shell is still refreshing.
    // The file and folder have different actions and icons. No command
    // is invoked. Switching back to the file must drop the folder results.
    let dir = capture(
        "reopen",
        concat!(
            "active;mods,plain;dpi,100;client,881,854;wait,1100;",
            "click,501,375;wait,399;right,501,375;menu-ready;wait,332;still;",
            "escape;wait,287;right,501,375;burst,7;menu-ready;wait,307;still;",
            "escape;wait,279;right,501,180;menu-ready;wait,374;still;",
            "escape;wait,265;right,501,180;burst,6;menu-ready;wait,321;still;",
            "escape;wait,327;right,501,375;menu-ready;wait,336;still;escape;wait,309;metrics"
        ),
    );
    let mut failures = Vec::new();
    for (name, first, last) in [("file", 0, 8), ("folder", 9, 16)] {
        let original = screenshot(&dir, first);
        let target = Menu::measure(&original, 501, 1.);
        let area = [target.left, target.top, target.width, target.height];
        let mut checked_burst = false;
        for frame in first + 1..=last {
            let current = screenshot(&dir, frame);
            // Ignore the opening fade until the toolbar has settled. Test
            // the entire surface below it, including the bottom command.
            let toolbar = (target.left + 6, target.top + 7);
            if frame != last && delta(&original, toolbar, &current, toolbar, (250, 44)) > 100 {
                continue;
            }
            let from = (target.left, target.top + 60);
            let changed = delta(
                &original,
                from,
                &current,
                from,
                (target.width, target.height - 60),
            );
            println!("reopened {name} frame {frame}: {changed} changed pixels");
            if !checked_burst || changed > 180 {
                review::region(
                    &dir,
                    &format!("settled-vs-{name}-{frame}"),
                    &original,
                    &current,
                    area,
                );
            }
            checked_burst |= frame != last;
            if changed > 180 {
                failures.push(format!(
                    "{name} changed {changed} pixels after reopening at frame {frame}"
                ));
            }
        }
        if !checked_burst {
            failures.push(format!(
                "{name} toolbar did not settle in the reopening burst"
            ));
        }
        if first == 0 {
            let back = screenshot(&dir, 17);
            let pos = (target.left, target.top);
            let changed = delta(&original, pos, &back, pos, (target.width, target.height));
            assert!(
                changed <= 180,
                "file inherited a folder menu ({changed} pixels)"
            );
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "needs the drive and This PC Explorer menus, with the fixture on D:"]
fn navigation_menu_starts_on_the_first_quick_action() {
    // Follow the current drive up one level rather than assuming a number
    // of Quick access pins. The Apps key opens a keyboard menu. No actions
    // are invoked, even when navigating across a destructive command.
    let dir = capture(
        "navigation",
        concat!(
            "active;mods,plain;dpi,200;client,1387,893.5;wait,1270;",
            "mods,shift;key,117;mods,plain;wait,217;still;",
            "key,93;menu-ready;wait,920;still;key,39;wait,286;still;escape;wait,278;",
            "key,37;wait,895;still;key,93;menu-ready;wait,920;still;",
            "key,39;wait,286;still;key,37;wait,173;still;key,36;wait,175;still;",
            "key,35;wait,168;still;key,40;wait,182;still;key,40;wait,182;still;",
            "escape;wait,369;still;metrics"
        ),
    );
    let mut failures = vec![];
    // Today the menu begins under the row's words, further in for a row that
    // is. The references are from before that, with the same panel.
    for (name, left, first, at) in [("nav-drive-d", 170, 1, 120), ("nav-thispc", 144, 4, 104)] {
        let reference = baseline(&format!("context/{name}"));
        let target = Menu::measure(&reference, left, 2.);
        let initial = screenshot(&dir, first);
        // The delayed letters cover the outer edge. Measure the same panel
        // after Right clears them, then use that rectangle for both frames.
        let next = screenshot(&dir, first + 1);
        let menu = Menu::measure(&next, at, 2.);
        let with_keys = baseline(&format!("context/{name}-tooltip"));
        access::check_navigation((&with_keys, target), (&initial, menu), &next, name);
        println!("{name} Explorer {target:?} RSExplorer {menu:?}");
        menu.compare(target, 2., name, &mut failures);
        review::menus(&dir, name, (&reference, target), (&initial, menu));
        // Extension rows and the position of the selected drive may vary.
        // Align the quick actions by the bottom of each measured menu.
        let from = (target.left + 8, target.top + target.height - 112);
        let at = (menu.left + 8, menu.top + menu.height - 112);
        let focus = delta(&with_keys, from, &initial, at, (120, 104));
        println!("{name} initial keyboard focus: {focus} different pixels");
        if focus > 500 {
            failures.push(format!(
                "{name} has the wrong initial action ({focus} pixels)"
            ));
        }
        // The white upper and lower sides of the focus frame must move
        // together. Label pixels and tooltip timing are irrelevant here.
        let focused = |image: &RgbImage, offset| {
            let x = at.0 + offset + 54;
            [6, 98]
                .into_iter()
                .all(|y| image.get_pixel(x, at.1 + y)[1] >= 235)
        };
        if !focused(&initial, 0) || focused(&next, 0) || !focused(&next, 130) {
            failures.push(format!(
                "{name} Right did not move focus to the next quick action"
            ));
        }
        if first == 4 {
            let previous = screenshot(&dir, first + 2);
            let home = screenshot(&dir, first + 3);
            // With the toolbar below the body, Explorer keeps Rename
            // focused on Home and End. Down walks to Delete, then Collapse.
            let end = screenshot(&dir, first + 4);
            let delete = screenshot(&dir, first + 5);
            let collapse = screenshot(&dir, first + 6);
            if !focused(&previous, 0) || !focused(&home, 0) || !focused(&end, 0) {
                failures.push(format!("{name} Left, Home or End lost Rename"));
            }
            if !focused(&delete, 130)
                || focused(&collapse, 130)
                || collapse.get_pixel(menu.left + 62, menu.top + 14)[1] < 235
            {
                failures.push(format!("{name} Down missed Delete or Collapse"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "needs a Windows desktop, RSExplorerRef and Notepad as the text file handler"]
fn selected_files_menu_keeps_the_selection_and_primary_application() {
    let expected = baseline("context/two-selected");
    let target = Menu::measure(&expected, 1002, 2.);
    let start = "active;mods,plain;dpi,200;client,1387,893.5;wait,1210;click,540,320;wait,252;mods,ctrl;click,540,376;wait,318;mods,plain;";
    let dir = capture(
        "multiple",
        &format!(
            "{start}right,501,376;wait,1437;key,36;wait,240;still;escape;wait,314;move,1012,734;wait,295;still"
        ),
    );
    let open = screenshot(&dir, 0);
    let actual = Menu::measure(&open, 1002, 2.);
    let mut failures = Vec::new();
    actual.compare(target, 2., "multiple selection", &mut failures);
    review::menus(&dir, "multiple", (&expected, target), (&open, actual));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // Use the default app on the right-clicked item, independent of
    // selection order. The Open with submenu is single-selection only.
    for (name, x, y, w, h, budget) in [
        ("handler", 22, 132, 50, 50, 120),
        ("next row", 22, 193, 331, 56, 600),
    ] {
        let diff = delta(
            &expected,
            (target.left + x, target.top + y),
            &open,
            (actual.left + x, actual.top + y),
            (w, h),
        );
        assert!(diff <= budget, "{name}: {diff} pixels differ");
    }
    let closed = screenshot(&dir, 1);
    for y in [638, 750] {
        assert!(closed.get_pixel(946, y)[0] >= 70, "lost selected row {y}");
    }
    assert!(
        closed.get_pixel(946, 695)[0] < 50,
        "selected the intervening row"
    );
}

#[test]
#[ignore = "needs the Win32 menu and Choose Details dialog on a Windows desktop"]
fn column_heading_uses_a_native_menu_and_honors_each_action() {
    // 'classic' only returns a PNG when a real #32768 menu and its
    // owner are both present in the test process. It dismisses with Esc.
    let steps = "active;mods,plain;dpi,100;client,1130,800;wait,1266;still;right,479,149;wait,430;classic;wait,421;still;right,479,149;wait,310;classic-column;wait,482;still;right,479,149;wait,310;classic-column;wait,504;still;right,479,149;wait,320;classic-fit;wait,730;still;right,444,149;wait,320;classic-more;wait,840;columns,still;columns,cancel;wait,512;still;metrics";
    let dir = capture("columns", steps);
    let original = screenshot(&dir, 0);
    let compare =
        |from: &RgbImage, to: &RgbImage| delta(from, (396, 164), to, (396, 164), (678, 280));
    let escaped = screenshot(&dir, 2);
    let hidden = screenshot(&dir, 4);
    let restored = screenshot(&dir, 6);
    let fitted = screenshot(&dir, 8);
    let after_dialog = screenshot(&dir, 11);
    assert_eq!(compare(&original, &escaped), 0, "Esc changed the file pane");
    assert!(
        compare(&escaped, &hidden) > 1000,
        "Date modified was not hidden"
    );
    assert_eq!(
        compare(&escaped, &restored),
        0,
        "Date modified did not return"
    );
    assert!(
        compare(&restored, &fitted) > 1000,
        "Size to fit did not change a column"
    );
    assert_eq!(
        compare(&fitted, &after_dialog),
        0,
        "Cancel changed the dialog selection"
    );
    assert!(dir.join("10-columns.png").is_file());
}

/// Keep the button, focus ring, glyphs and all the rows at the same
/// coordinates. A single device pixel of X rounding is allowed for the
/// whole menu, never an independent fit per icon or text line.
fn aligned_delta(reference: &RgbImage, frame: &RgbImage, [x, y, w, h]: [u32; 4]) -> u32 {
    [x - 1, x, x + 1]
        .into_iter()
        .map(|left| delta(reference, (x, y), frame, (left, y), (w, h)))
        .min()
        .unwrap()
}

#[test]
#[ignore = "needs Windows 11 command bar captures at 200% and the RSExplorerRef fixture"]
fn command_bar_and_cascades_match_explorer() {
    // F10, Space, then travel between disclosure buttons with Escape and
    // Right. Test both cascade directions, including the overflow menu
    // after a resize. Clicking the picture adds three extra commands.
    // The references in "bar" are Explorer's after the same keys. One taken
    // through UI Automation has its menus beside the button instead.
    let dir = capture(
        "bar",
        concat!(
            "active;mods,plain;dpi,200;client,1387,893.5;wait,1309;key,121;wait,204;key,32;wait,519;still;",
            "key,40;wait,240;still;",
            "escape;wait,213;key,39;wait,182;key,32;wait,522;still;",
            "key,40;wait,240;still;",
            "key,40;key,40;key,39;wait,520;still;",
            "key,37;key,40;key,40;key,40;key,39;wait,575;still;",
            "escape;escape;wait,274;key,39;wait,181;key,32;wait,582;still;",
            "key,40;wait,240;still;",
            "key,38;key,38;key,39;wait,512;still;",
            "escape;escape;wait,271;key,39;wait,233;key,32;wait,477;still;",
            "escape;escape;wait,351;click,530,319;wait,301;click,990,111;move,1142,602;wait,190;key,40;wait,285;still;",
            "escape;wait,315;click,912,790;move,412,760;wait,320;client,787,893.5;wait,550;still;",
            "click,596,111;move,412,760;wait,190;key,40;wait,285;still;",
            "escape;wait,307;click,473,704;wait,243;client,537,893.5;wait,554;still;",
            "click,361,111;move,412,760;wait,190;key,40;wait,285;still;",
            "key,39;wait,404;still;",
            "key,37;key,40;key,39;wait,405;still;",
            "metrics",
        ),
    );
    let mut failures = Vec::new();
    for (frame, name, region, budget) in [
        // New's remaining rows depend on locally installed programs.
        (0, "bar/new-open", [15, 286, 542, 135], 900),
        (1, "bar/new-down", [15, 286, 542, 135], 900),
        (2, "bar/sort-open", [719, 286, 304, 462], 2200),
        (3, "bar/sort-down", [719, 286, 304, 462], 2200),
        (4, "bar/sort-more-open", [1018, 483, 270, 328], 1300),
        (5, "bar/sort-groupby-open", [1018, 688, 290, 518], 1800),
        (6, "bar/view-open", [862, 286, 374, 721], 1500),
        (7, "bar/view-down", [862, 286, 374, 721], 1500),
        (8, "bar/view-show-open", [1231, 943, 426, 335], 1250),
        (11, "bar/narrow-1600", [6, 180, 1562, 87], 950),
        (13, "bar/narrow-1100", [6, 180, 1062, 87], 780),
        // The same commands have now moved into overflow. The topmost
        // available action is Sort. Delete is disabled, so Down skips it.
        (14, "bar/narrow-1100-more-open", [437, 342, 333, 132], 1200),
    ] {
        let expected = baseline(name);
        let frame = screenshot(&dir, frame);
        assert_eq!(expected.dimensions(), frame.dimensions(), "{name}");
        let difference = aligned_delta(&expected, &frame, region);
        review::region(&dir, name, &expected, &frame, region);
        println!("{name}: {difference} different pixels");
        if difference > budget {
            failures.push(format!("{name} differs at {difference} pixels"));
        }
        // On a dark surface the black inner keyline can differ by exactly
        // 30 levels. The broader text threshold would miss it completely.
        // The outline is on the second row. Opening a menu shows none.
        if matches!(name, "bar/new-down" | "bar/sort-down" | "bar/view-down") {
            let middle = region[0] + region[2] / 2;
            let left = (region[0].saturating_sub(4)..middle)
                .find(|&x| expected.get_pixel(x, 384).0[0] > 240)
                .expect("Explorer's keyboard focus outline");
            // Check the outside edge too. A border painted after the row
            // darkens the outer half of the otherwise white focus band.
            for (x, y) in (351..358)
                .map(|y| (middle, y))
                .chain((left..left + 6).map(|x| (x, 384)))
            {
                let reference = expected.get_pixel(x, y).0;
                let observed = frame.get_pixel(x, y).0;
                if reference
                    .iter()
                    .zip(observed)
                    .any(|(&a, b)| a.abs_diff(b) > 6)
                {
                    failures.push(format!(
                        "{name} focus band at ({x},{y}) is {observed:?}, expected {reference:?}"
                    ));
                    break;
                }
            }
        }
        if name == "bar/narrow-1100-more-open" {
            // Overflow branches have a wider trailing inset than regular
            // commands. Text alone cannot detect a misplaced arrow.
            for (label, area) in [
                ("Sort arrow", [697, 356, 55, 48]),
                ("View arrow", [697, 420, 55, 48]),
            ] {
                let diff = aligned_delta(&expected, &frame, area);
                if diff > 15 {
                    failures.push(format!("{name} {label} differs at {diff} pixels"));
                }
            }
        }
        if name == "bar/sort-open" {
            for (label, area, limit) in [
                ("inline submenu label", [791, 493, 137, 45], 60),
                ("separate submenu label", [791, 694, 152, 52], 60),
                ("inline chevron", [959, 483, 42, 50], 18),
                ("group chevron", [959, 684, 42, 54], 12),
                ("sort indicator", [749, 310, 28, 24], 10),
            ] {
                let diff = aligned_delta(&expected, &frame, area);
                if diff > limit {
                    failures.push(format!("{name} {label} differs at {diff} pixels"));
                }
            }
        }
    }

    // The narrow reference has the parent open, and the wide references
    // have the complete child surfaces. Anchor both left-opening children
    // to Explorer's parent focus ring. At the screen's right edge its child
    // reaches ten pixels into the parent, which is four past that ring. Using
    // two absolute positions loses the relationship across resizes.
    let parent = baseline("bar/narrow-1100-more-open");
    let child_right = (400..480)
        .find(|&x| parent.get_pixel(x, 380).0[0] > 240)
        .expect("Explorer overflow focus ring")
        + 4;
    for (i, menu, source, top, width, height, budget) in [
        (15, "sort", 719, 352, 304, 452, 2200),
        (16, "view", 862, 416, 374, 719, 1500),
    ] {
        let target = (child_right - width, top);
        let image = screenshot(&dir, i);
        // The first row of a child shows the outline that the menu under
        // the bar doesn't show as it opens.
        let expected = baseline(&format!("bar/{menu}-open"));
        let skipped = 66;
        let diff = delta(
            &expected,
            (source, 286 + skipped),
            &image,
            (target.0, target.1 + skipped),
            (width, height - skipped),
        );
        review::save(
            &dir,
            &format!("overflow-{menu}"),
            (&expected, [source, 286, width, height]),
            (&image, [target.0, target.1, width, height]),
        );
        println!("Overflow {menu} at {target:?}: {diff} different pixels");
        if diff > budget {
            failures.push(format!("Overflow {menu} differs at {diff} pixels"));
        }
    }

    // A closed pane still has a selected mode. A missing radio marker is
    // small enough to slip through a menu-wide text antialiasing tolerance.
    let view = screenshot(&dir, 6);
    let expected = baseline("bar/view-open");
    for top in [620, 818, 883] {
        let diff = aligned_delta(&expected, &view, [882, top, 43, 43]);
        if diff > 46 {
            failures.push(format!("View selection mark at y={top}: {diff}"));
        }
    }
    // The shell's live Undo/Redo group can contain 0, 1 or 2 rows. Match
    // the stable selection commands as one block at the three valid
    // offsets. The extra RSExplorer default-manager option follows Options.
    for (frame, name, x, y) in [
        (9, "bar/more-open", 918, 441),
        (10, "bar/more-open-file-selected", 1698, 570),
        (12, "bar/narrow-1600-more-open", 918, 441),
        (14, "bar/narrow-1100-more-open", 447, 633),
    ] {
        let reference = baseline(name);
        let actual = screenshot(&dir, frame);
        let mut best = u32::MAX;
        for left in [x - 1, x, x + 1] {
            for top in [y - 82, y, y + 64] {
                best = best.min(delta(&reference, (x, y), &actual, (left, top), (304, 336)));
            }
        }
        println!("{name} selection commands: {best}");
        if best > 1200 {
            failures.push(format!("{name} selection group differs at {best} pixels"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Glyph edge antialiasing varies between DirectWrite and the XAML text
/// controls. Compare the locations of strokes in BOTH directions. A missing
/// icon, extra line or misplaced button must count even on a mostly empty pane.
fn missing_ink(a: &RgbImage, b: &RgbImage, [x, y, w, h]: [u32; 4], radius: u32) -> (usize, usize) {
    let lit = |image: &RgbImage, x, y| image.get_pixel(x, y).0.into_iter().max().unwrap() > 130;
    let mut missing = 0;
    let mut total = 0;
    for row in y..y + h {
        for col in x..x + w {
            if !lit(a, col, row) {
                continue;
            }
            total += 1;
            if !(row - radius..=row + radius)
                .any(|v| (col - radius..=col + radius).any(|u| lit(b, u, v)))
            {
                missing += 1;
            }
        }
    }
    (missing, total)
}

fn compare_ink(
    reference: &RgbImage,
    actual: &RgbImage,
    area: [u32; 4],
    radius: u32,
    description: &str,
    failures: &mut Vec<String>,
) {
    for (kind, a, b) in [("missing", reference, actual), ("extra", actual, reference)] {
        let (lost, ink) = missing_ink(a, b, area, radius);
        println!("{description} {kind} ink {lost}/{ink}");
        if ink == 0 || lost > (ink / 40).max(16) {
            failures.push(format!("{description} {kind} ink {lost}/{ink}"));
        }
    }
}

#[test]
#[ignore = "needs local Explorer pane captures and a Windows desktop"]
fn pane_switches_and_selection_match_explorer() {
    // Details via its toolbar button. Change the selection, including a
    // Ctrl-click and empty space, close it, and open Preview using Alt+P.
    let dir = capture(
        "panes",
        concat!(
            "active;mods,plain;dpi,200;client,1387,893.5;wait,1300;click,1332,111;move,870,793;wait,730;still;",
            "click,530,319;move,870,793;wait,790;still;",
            "click,530,428;move,870,793;wait,773;still;",
            "click,530,264;move,870,793;wait,948;still;",
            "mods,ctrl;click,530,374;wait,318;mods,plain;move,870,793;wait,822;still;",
            "click,530,319;wait,641;click,1332,111;move,870,793;wait,610;still;",
            "click,780,739;wait,248;alt-down;syskey,80;alt-up;move,870,793;wait,757;still;",
            "click,530,319;move,870,793;wait,846;still;",
            "click,530,374;move,870,793;wait,816;still;",
            "click,530,428;move,870,793;wait,770;still;",
            "click,530,264;move,870,793;wait,765;still;",
            "click,530,374;wait,582;click,1332,111;wait,618;still;",
            "click,522,111;move,870,793;wait,364;still;",
            "escape;metrics",
        ),
    );
    let mut failures = Vec::new();
    for (i, file) in ["none", "cover", "report", "photos", "two"]
        .into_iter()
        .enumerate()
    {
        let id = format!("panes/details-pane-{file}");
        let expected = baseline(&id);
        let frame = screenshot(&dir, i);
        let picture = delta(&expected, (1960, 272), &frame, (1960, 272), (814, 440));
        review::region(&dir, &id, &expected, &frame, [1960, 272, 814, 440]);
        println!("{id} picture: {picture}");
        if picture > 800 {
            failures.push(format!("{id} picture differs at {picture} pixels"));
        }
        // Last accessed dates and per-user document metadata are live.
        // Include the selection summary, Share, file type and location.
        let end = if file == "report" { 1150 } else { 1500 };
        compare_ink(
            &expected,
            &frame,
            [1975, 720, 779, end - 720],
            3,
            &id,
            &mut failures,
        );
    }
    for (i, file) in ["none", "cover", "notes", "report", "photos"]
        .into_iter()
        .enumerate()
    {
        let id = format!("panes/preview-pane-{file}");
        // The still of the text file is the first text shown after the pane
        // was opened, before Explorer had painted the strip on its left. Use
        // the last frame of the burst that chose the file again. Its region
        // starts at (774, 180).
        let (expected, from) = if file == "notes" {
            let burst = "panes/anim-preview-pane-select/anim-preview-pane-select-62";
            (baseline(burst), (1186, 92))
        } else {
            (baseline(&id), (1960, 272))
        };
        let frame = screenshot(&dir, 6 + i);
        let size = (814, 1462);
        let changed = delta(&expected, from, &frame, (1960, 272), size);
        review::save(
            &dir,
            &id,
            (&expected, [from.0, from.1, size.0, size.1]),
            (&frame, [1960, 272, size.0, size.1]),
        );
        println!("{id}: {changed}");
        // Windows' text preview draws at the scale of the display. Only at
        // 200% can it be what Explorer had there.
        if file == "notes" && display_scale() != 200 {
            println!("{id}: not compared on a display at {}%", display_scale());
            continue;
        }
        if changed > 30 {
            failures.push(format!("{id} differs at {changed} pixels"));
        }
    }
    // Closing the pane must restore the space to the list. The View menu
    // remembers the last pane even while it is closed.
    // Use the last frame of each close sequence. Those regions start at
    // (774, 180) and retain the selected picture or text file.
    for (i, pane, last) in [(5, "details", 43), (11, "preview", 41)] {
        let normal = baseline(&format!(
            "panes/anim-{pane}-pane-close/anim-{pane}-pane-close-{last}"
        ));
        let frame = screenshot(&dir, i);
        let diff = delta(&normal, (1186, 92), &frame, (1960, 272), (814, 1462));
        if diff > 120 {
            failures.push(format!("After closing frame {i}: {diff}"));
        }
    }
    // Explorer's menu after its own Preview pane was opened and closed.
    let menu = screenshot(&dir, 12);
    let reference = baseline("menus/view-open-after-preview");
    review::region(&dir, "view", &reference, &menu, [862, 284, 374, 724]);
    for (row, top) in [("Details pane", 818), ("Preview pane", 882)] {
        let mark = delta(&reference, (882, top), &menu, (882, top), (43, 43));
        println!("View radio mark at {row}: {mark}");
        if mark > 46 {
            failures.push(format!("View radio mark at {row} differs at {mark} pixels"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// Keep the real path through the overflow menu. A redesign that moves the
// default button or loses focus must be exercised through a live Settings tab.
/// Explorer reserves the navigation gutter only when the tree is visible.
/// Width-only and corner resizes have different compression limits.
#[test]
#[ignore = "private Windows desktop with the RSExplorerRef folder"]
fn the_same_width_can_hide_or_retain_details_during_a_resize() {
    let samples = [
        // width, height, navigation pane, details pane
        (1387, 894, 383, 407),
        (1000, 894, 383, 405),
        (894, 894, 383, 299),
        (893, 894, 383, 0),
        (843, 894, 383, 0),
        (1387, 894, 383, 407),
        (843, 624, 370, 334),
        (1387, 894, 383, 407),
        (602, 626, 129, 334),
        (1387, 894, 383, 407),
        (601, 626, 383, 0),
        (514, 500, 378, 0),
        (1387, 894, 383, 407),
    ];
    let mut steps = String::from(concat!(
        "active;mods,plain;dpi,100;client,1387,894;wait,1410;",
        "mods,alt+shift;syskey,80;mods,plain;wait,863;move,372,115;wait,155;still",
    ));
    for &(width, height, _, _) in &samples[1..] {
        steps.push_str(&format!(";client,{width},{height};wait,285;still"));
    }
    let dir = capture("splitters", &steps);
    let mut failures = Vec::new();
    for (frame, (width, height, rail, side)) in samples.into_iter().enumerate() {
        let image = screenshot(&dir, frame);
        assert_eq!(image.dimensions(), (width, height));
        // A clear horizontal strip between the command bar and first row.
        // Measure the light divider stripe between the two dark edge pixels.
        let gray = |x| image.get_pixel(x, 137).0[1];
        let stripes: Vec<_> = (1..width - 1)
            .filter(|&x| (42..=45).contains(&gray(x)) && gray(x - 1) == 32 && gray(x + 1) == 32)
            .collect();
        let mut expected = vec![rail + 2];
        if side > 0 {
            expected.push(width - side - 2);
        }
        if stripes != expected {
            failures.push(format!(
                "frame {frame} at {width}×{height} expected {expected:?}, got {stripes:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "private desktop with the Windows shell namespace"]
fn up_from_home_uses_the_shell_desktop_and_history_returns_to_the_right_tab() {
    let dir = capture(
        "desktop-navigation",
        concat!(
            "active;mods,plain;dpi,100;client,1387,894;wait,1600;move,1297,777;wait,211;still;",
            "mods,ctrl;key,84;mods,plain;wait,1822;still;",
            "mods,alt;syskey,38;mods,plain;wait,2304;still;",
            "mods,alt;syskey,38;mods,plain;wait,715;still;",
            "mods,alt;syskey,37;mods,plain;wait,1448;still;",
            "mods,alt;syskey,39;mods,plain;wait,1726;still;",
            "mods,ctrl;key,87;mods,plain;wait,721;still;",
            "mods,ctrl;key,76;mods,plain;text,shell:Desktop;wait,325;enter;wait,2407;still;",
            "mods,alt;syskey,37;mods,plain;wait,1088;still;metrics"
        ),
    );
    let disk = screenshot(&dir, 0);
    let home = screenshot(&dir, 1);
    let desktop = screenshot(&dir, 2);
    // A label in the breadcrumb strip, independent of the user's shell links.
    let address =
        |left: &RgbImage, right: &RgbImage| delta(left, (198, 51), right, (198, 51), (430, 30));
    assert!(address(&home, &desktop) > 100);
    assert!(address(&disk, &desktop) > 100);
    for (frame, expected) in [
        (3, &desktop),
        (4, &home),
        (5, &desktop),
        (6, &disk),
        (7, &desktop),
        (8, &disk),
    ] {
        let current = screenshot(&dir, frame);
        assert!(
            address(&current, expected) < 15,
            "frame {frame} returned to the wrong folder"
        );
    }
    // Up from the root must not add a history entry. The next Back
    // returns to Home, and the first tab keeps its own selection.
    assert!(
        delta(
            &disk,
            (395, 141),
            &screenshot(&dir, 6),
            (395, 141),
            (248, 300)
        ) < 60
    );
}

const OPEN_SETTINGS: &str = concat!(
    "active;mods,plain;dpi,100;client,1210,751;wait,1370;move,903,597;wait,260;still;",
    "click,594,112;move,903,597;wait,294;key,38;wait,402;still;",
    "enter;wait,1172;still;dialogs;"
);

#[test]
#[ignore = "requires the Windows confirmation dialog and RSExplorerRef fixture"]
fn default_file_manager_requires_confirmation_and_returns_to_the_same_folder() {
    // The first Settings tab stop opens the real prompt. The isolated driver
    // checks its title and process and can only decline. Registration changes
    // are independently blocked by the app in every capture session.
    let dir = capture(
        "default",
        &format!(
            "{OPEN_SETTINGS}key,tab;wait,253;still;enter;wait,816;dialogs;decline-default;wait,588;still;mods,ctrl;key,87;mods,plain;wait,493;still;metrics"
        ),
    );
    let dialogs = fs::read_to_string(dir.join("dialogs.txt")).unwrap();
    assert_eq!(
        dialogs
            .lines()
            .filter(|s| *s == "RSExplorer · Default file manager")
            .count(),
        1,
    );
    let before = screenshot(&dir, 0);
    let menu = screenshot(&dir, 1);
    let settings = screenshot(&dir, 2);
    let focused = screenshot(&dir, 3);
    let confirmation = screenshot(&dir, 4);
    let cancelled = screenshot(&dir, 5);
    let after = screenshot(&dir, 6);
    assert!(confirmation.width() > 200 && confirmation.height() > 100);
    let target = (1000, 172);
    let button = (104, 50);
    assert!(
        delta(&settings, target, &focused, target, button) > 120,
        "Tab must reach the default file manager switch"
    );
    assert_eq!(
        delta(&focused, target, &cancelled, target, button),
        0,
        "the prompt must return focus to its caller"
    );
    let origin = (420, 142);
    let size = (740, 390);
    assert!(delta(&before, origin, &menu, origin, size) > 1000);
    assert!(
        delta(&before, origin, &after, origin, size) < 100,
        "Ctrl+W must return to the original folder after declining"
    );
}

#[test]
#[ignore = "requires an isolated Settings window at 100%"]
fn settings_reflows_and_keeps_keyboard_actions_visible() {
    let dir = capture(
        "settings",
        &format!(
            "{OPEN_SETTINGS}client,422,320;wait,382;still;key,tab;wait,212;still;key,tab;wait,212;still;key,35;wait,352;still;key,36;wait,320;still;key,34;wait,380;still;key,33;wait,312;still;client,332,423;wait,426;key,36;wait,314;still;metrics"
        ),
    );
    // A control whose caption is below the clip can be focused and
    // activated without the user ever seeing it. Check both horizontal
    // edges of a keyboard outline in the viewport, below the tab strip.
    for i in [4, 5] {
        let frame = screenshot(&dir, i);
        let edges: Vec<_> = (41..frame.height())
            .filter(|&y| {
                let mut run = 0;
                (0..frame.width()).any(|x| {
                    if frame.get_pixel(x, y).0.iter().all(|&c| c > 226) {
                        run += 1;
                    } else {
                        run = 0;
                    }
                    run >= 55
                })
            })
            .collect();
        assert!(
            matches!(edges.as_slice(), [first, .., last] if last - first >= 27),
            "missing focus ring in Settings frame {i} at {edges:?}"
        );
    }
    let top = screenshot(&dir, 3);
    for (i, away) in [(6, true), (7, false), (8, true), (9, false)] {
        let area = (12, 56);
        let pixels = delta(&top, area, &screenshot(&dir, i), area, (290, 88));
        assert_eq!(
            pixels > 800,
            away,
            "wrong scroll position after key at frame {i}"
        );
    }
    // The first card must leave room for the name of the next. Before wrapping the action
    // as a whole, even the title of the first card broke in the middle of words.
    let narrow = screenshot(&dir, 10);
    let has_next = (312..332).any(|y| {
        (75..170)
            .filter(|&x| narrow.get_pixel(x, y).0[1] > 185)
            .count()
            >= 8
    });
    assert!(has_next, "the first card crowded the next off the page");
}
