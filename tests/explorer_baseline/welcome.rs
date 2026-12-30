//! First launch shares the actual preferences writer and window routing code.
//! Use a profile local to each private desktop, even when testing upgrades.
use super::*;
use std::os::windows::ffi::OsStrExt;

fn session(label: &str, steps: &str, initial: &str) -> PathBuf {
    capture_configured(
        label,
        &format!("active;mods,plain;dpi,100;client,500,360;wait,400;caption;still;{steps}"),
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        "client",
        |dir, command| {
            let profile = dir.join("profile/RSExplorer");
            fs::create_dir_all(&profile).unwrap();
            fs::write(profile.join("preferences.txt"), initial).unwrap();
            command.args(["-Launch", "Session"]);
        },
    )
}

fn tab(path: &Path) -> String {
    let encoded: String = path
        .as_os_str()
        .encode_wide()
        .map(|unit| format!("{unit:04x}"))
        .collect();
    format!("tab={encoded}")
}

#[test]
#[ignore = "requires a Windows desktop and two live launches"]
fn setup_preserves_the_session_and_only_appears_once() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tabs = [tab(&root.join("src")), tab(&root.join("assets"))];
    let existing = format!("version=1\nactive_tab=1\n{}\n", tabs.join("\n"));
    let first = session(
        "setup-first",
        "mods,ctrl;key,84;mods,plain;wait,220;caption;enter;wait,1200;caption;still",
        &existing,
    );
    let titles = fs::read_to_string(first.join("captions.txt")).unwrap();
    let restored = "assets and 1 more tab - RSExplorer";
    assert_eq!(
        titles.lines().collect::<Vec<_>>(),
        ["Welcome to RSExplorer", "Welcome to RSExplorer", restored]
    );
    let saved = fs::read_to_string(first.join("profile/RSExplorer/preferences.txt")).unwrap();
    for expected in ["welcome_complete=true", "active_tab=1"] {
        assert!(
            saved.lines().any(|line| line == expected),
            "missing {expected}"
        );
    }
    assert_eq!(
        saved
            .lines()
            .filter(|s| s.starts_with("tab="))
            .collect::<Vec<_>>(),
        tabs
    );

    let next = session("setup-return", "", &saved);
    assert_eq!(
        fs::read_to_string(next.join("captions.txt"))
            .unwrap()
            .trim(),
        restored
    );
    // A correct title alone must not mask an overlay still hiding the two tabs.
    let header = |a: &RgbImage, b: &RgbImage| delta(a, (0, 0), b, (0, 0), (400, 80));
    let intro = screenshot(&first, 0);
    let folder = screenshot(&first, 1);
    let returned = screenshot(&next, 0);
    assert!(header(&intro, &folder) > 1000);
    assert!(header(&folder, &returned) < 400);
}

#[test]
#[ignore = "requires a Windows desktop and live shell forwarding"]
fn folder_requests_bypass_setup_and_escape_finishes_it() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let dir = session(
        "setup-route",
        &format!(
            "route,shell,{};close-route;active;mods,plain;wait,250;caption;escape;wait,1050;caption;still",
            folder.display()
        ),
        &format!("version=1\n{}\n", tab(&folder)),
    );
    let route = fs::read_to_string(dir.join("routes.tsv")).unwrap();
    assert!(route.trim().ends_with("\tassets - RSExplorer"), "{route}");
    let titles = fs::read_to_string(dir.join("captions.txt")).unwrap();
    assert_eq!(
        titles.lines().collect::<Vec<_>>(),
        [
            "Welcome to RSExplorer",
            "Welcome to RSExplorer",
            "assets - RSExplorer"
        ]
    );
    let saved = fs::read_to_string(dir.join("profile/RSExplorer/preferences.txt")).unwrap();
    assert!(saved.lines().any(|line| line == "welcome_complete=true"));
}

#[test]
#[ignore = "requires Windows and a private desktop"]
fn a_legacy_icon_preference_does_not_add_a_setup_step() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let dir = session(
        "setup-upgrade",
        "key,tab;wait,250;still;enter;wait,820;dialogs;decline-default;wait,490;still;escape;wait,980;caption;still",
        &format!("version=1\nwindows_icons=false\n{}\n", tab(&root)),
    );
    // Tab from the page must land directly on Default file manager.
    // The isolated driver only declines a prompt with the exact expected title.
    let dialogs = fs::read_to_string(dir.join("dialogs.txt")).unwrap();
    assert_eq!(
        dialogs
            .lines()
            .filter(|s| *s == "RSExplorer · Default file manager")
            .count(),
        1
    );
    let saved = fs::read_to_string(dir.join("profile/RSExplorer/preferences.txt")).unwrap();
    assert!(saved.lines().any(|s| s == "welcome_complete=true"));
    assert!(!saved.lines().any(|s| s.starts_with("windows_icons=")));
    let captions = fs::read_to_string(dir.join("captions.txt")).unwrap();
    assert_eq!(captions.lines().last(), Some("assets - RSExplorer"));
}

#[test]
#[ignore = "requires the RSExplorerRef fixture and Windows 11"]
fn a_legacy_profile_and_a_new_profile_use_the_same_windows_commands() {
    let toolbar = |label: &str, profile: &str| {
        let dir = capture_prepared(
            label,
            concat!(
                "active;mods,plain;dpi,200;client,1200,740;wait,970;",
                "click,451,181;move,829,557;wait,715;still,0,0,91,617,43"
            ),
            fixture,
            |dir| {
                let prefs = dir.join("profile/RSExplorer");
                fs::create_dir_all(&prefs).unwrap();
                fs::write(prefs.join("preferences.txt"), profile).unwrap();
            },
        );
        screenshot(&dir, 0)
    };
    let fresh = toolbar("commands-new", "version=1\n");
    let old = toolbar("commands-upgrade", "version=1\nwindows_icons=false\n");
    assert_eq!(fresh.dimensions(), old.dimensions());
    assert!(delta(&fresh, (0, 0), &old, (0, 0), fresh.dimensions()) < 30);
    // Check the blue strokes in Cut and Copy too. Two empty toolbars would
    // otherwise compare equal.
    for left in [225, 320] {
        assert!(
            image::imageops::crop_imm(&fresh, left, 22, 42, 42)
                .to_image()
                .pixels()
                .filter(|p| p[2] > 190 && p[0] < 120)
                .count()
                > 12
        );
    }
}

#[test]
#[ignore = "requires the RSExplorerRef fixture and an isolated Windows desktop"]
fn about_closes_and_opens_from_the_keyboard() {
    // Tab goes over the switch and Folder Options to the header of About, which is open at first.
    let dir = capture(
        "settings-about",
        &format!(
            "{OPEN_SETTINGS}caption;key,tab;key,tab;key,tab;wait,215;enter;wait,515;caption;still;enter;wait,620;caption;still"
        ),
    );
    let titles = fs::read_to_string(dir.join("captions.txt")).unwrap();
    let titles = titles.lines().collect::<Vec<_>>();
    assert_eq!(titles.len(), 3);
    assert!(
        titles
            .iter()
            .all(|title| title.starts_with("RSExplorer Settings"))
    );
    let before = screenshot(&dir, 2);
    let closed = screenshot(&dir, 3);
    let reopened = screenshot(&dir, 4);
    // The rows are attached to the header. Its ring reaches three points into the first.
    let below = (106, 440);
    let area = (998, 200);
    assert!(delta(&before, below, &closed, below, area) > 1000);
    assert!(delta(&before, below, &reopened, below, area) < 30);
    // Nothing is left of them, not even an edge.
    let page = closed.get_pixel(20, 440);
    let rest = image::imageops::crop_imm(&closed, 106, 440, 998, 200).to_image();
    assert!(rest.pixels().all(|pixel| pixel == page));
}

#[test]
#[ignore = "requires two isolated Windows launches"]
fn closing_the_welcome_window_without_pressing_continue_counts_as_a_visit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let first = session(
        "setup-close",
        "wait,540",
        &format!("version=1\n{}\n", tab(&root)),
    );
    let prefs = fs::read_to_string(first.join("profile/RSExplorer/preferences.txt")).unwrap();
    assert!(prefs.lines().any(|line| line == "welcome_complete=true"));
    let second = session("setup-after-close", "", &prefs);
    assert_eq!(
        fs::read_to_string(second.join("captions.txt"))
            .unwrap()
            .trim(),
        "assets - RSExplorer"
    );
}

#[test]
#[ignore = "requires a restored Windows session"]
fn start_browsing_opens_files_even_when_settings_was_selected() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let initial = format!(
        "version=1\nactive_tab=1\n{}\n{}\n",
        tab(&root),
        tab(Path::new("::rsexplorer-settings"))
    );
    let dir = session(
        "setup-active-settings",
        "enter;wait,850;caption;still",
        &initial,
    );
    let titles = fs::read_to_string(dir.join("captions.txt")).unwrap();
    assert_eq!(
        titles.lines().collect::<Vec<_>>(),
        [
            "Welcome to RSExplorer",
            "assets and 1 more tab - RSExplorer"
        ]
    );
    let prefs = fs::read_to_string(dir.join("profile/RSExplorer/preferences.txt")).unwrap();
    assert!(prefs.lines().any(|line| line == "active_tab=0"));
}
