//! Explorer title bar, toolbar and breadcrumb measurements at 96 DPI.
use super::{RgbImage, capture, delta, screenshot};

/// Stable controls from a 96-DPI Explorer walk in RSExplorerRef. Check the
/// destination of every key. A disappearing outline must fail even if the
/// next tab would happen to put the user back on the expected control.
#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn tab_visits_each_explorer_control_once_in_both_directions() {
    let mut steps = String::from(
        "active;mods,plain;dpi,100;client,1387,894;wait,1500;move,1298,588;wait,232;still;",
    );
    steps.push_str(&"key,9;wait,180;still;".repeat(12));
    steps.push_str("mods,shift;");
    steps.push_str(&"key,9;wait,167;still;".repeat(12));
    steps.push_str("mods,plain");
    let dir = capture("tab-walk", &steps);
    let base = screenshot(&dir, 0);
    let header = ("Name", (386, 135), (308, 28), 340);
    let status = ("view buttons", (1331, 867), (31, 27), 59);
    let tab = ("selected tab", (5, 5), (247, 37), 470);
    let new_tab = ("new tab", (248, 6), (45, 35), 137);
    let up = ("up", (102, 42), (44, 43), 174);
    let refresh = ("refresh", (150, 42), (43, 43), 174);
    // Explorer's accent underline spans the editor. The selection fill
    // itself can be darker than the surrounding chrome on some themes.
    let address = ("editable path", (203, 76), (820, 5), 1200);
    let places = ("places", (200, 46), (68, 36), 123);
    let search = ("search", (1034, 75), (342, 6), 515);
    let new = ("New", (3, 89), (92, 46), 293);
    let more = ("See more", (570, 89), (53, 46), 161);
    let details = ("Details", (1288, 89), (94, 46), 300);
    // This PC and drive labels can vary. Constrain the check to the tree.
    let tree = ("navigation pane", (0, 136), (367, 732), 273);
    let walk = [
        header, status, tab, new_tab, up, refresh, address, places, search, new, details, tree,
        details, more, search, places, address, refresh, up, new_tab, tab, status, header,
    ];
    let mut errors = vec![];
    for (index, (name, (x, y), (w, h), min)) in walk.into_iter().enumerate() {
        let image = screenshot(&dir, index + 1);
        let ink = (y..y + h)
            .flat_map(|j| (x..x + w).map(move |i| (i, j)))
            .filter(|&(i, j)| {
                image.get_pixel(i, j)[1].saturating_sub(base.get_pixel(i, j)[1]) >= 70
            })
            .count();
        println!("{} {name}: {ink} brighter pixels", index + 1);
        if ink < min {
            errors.push(format!(
                "step {} missed {name} ({ink} bright pixels)",
                index + 1
            ));
        }
    }
    let last = screenshot(&dir, 24);
    if delta(&base, (0, 0), &last, (0, 0), (1387, 135)) > 277 {
        errors.push("reverse traversal did not return focus to the list".to_string());
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// Photos at this width leaves exactly three parents behind the
/// ellipsis. An overflow button opens a list of buttons, not a submenu.
#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn hidden_breadcrumbs_stop_at_the_edges_and_tab_resets_focus() {
    let dir = super::capture_from(
        "parents",
        concat!(
            "active;mods,plain;dpi,100;client,532,592;wait,1440;move,503,551;wait,230;still;",
            "key,115;wait,338;escape;wait,235;still;key,39;wait,184;still;",
            "key,32;wait,409;still;key,40;wait,230;still;key,40;wait,201;still;",
            "key,40;wait,224;still;key,9;wait,238;still;mods,shift;key,9;mods,plain;wait,247;still;",
            "key,38;wait,257;still;escape;wait,312;still"
        ),
        || super::fixture().join("Photos"),
    );
    let mut errors = vec![];
    for step in [2, 10] {
        let frame = screenshot(&dir, step);
        if ink(&frame, [270, 52, 22, 2]) < 41 || ink(&frame, [270, 74, 22, 2]) < 41 {
            errors.push(format!("step {step}: missing overflow focus"));
        }
    }
    let initial = screenshot(&dir, 3);
    for top in [82, 123, 164] {
        assert!(ink(&initial, [239, top + 10, 80, 18]) > 59);
        assert!(ink(&initial, [239, top, 80, 2]) < 12);
    }
    for (step, top) in [(4, 123), (5, 164), (6, 164), (7, 82), (8, 164), (9, 123)] {
        let frame = screenshot(&dir, step);
        if ink(&frame, [239, top, 83, 2]) < 157 || ink(&frame, [239, top + 39, 83, 2]) < 157 {
            errors.push(format!("step {step}: missing parent at y={top}"));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// Explorer's list of folders is 320 points tall at most, and moves beside
/// its arrow on a display too short for it. One more folder than it can
/// show exercises the same overflow behavior as a long shell menu.
#[test]
#[ignore = "needs a private desktop"]
fn folder_menu_indicator_is_transient_and_paging_preserves_focus() {
    let folders = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("trail");
    for number in 1..=11 {
        std::fs::create_dir_all(folders.join(format!("Folder {number:02}"))).unwrap();
    }
    // Right stops at the last name of the trail, however long that is.
    let dir = super::capture_from(
        "folder-indicator",
        &format!(
            concat!(
                "active;mods,plain;dpi,100;client,1387,594;wait,1650;move,1001,561;wait,210;still;",
                "mods,shift;key,9;key,9;key,9;key,9;key,9;mods,plain;wait,218;still;",
                "{}wait,208;still;key,40;wait,682;still;",
                "key,40;wait,122;still;wait,733;still;",
                "key,35;wait,147;still;wait,692;still;",
                "key,36;wait,143;still;wait,733;still;escape;wait,229;still"
            ),
            "key,39;".repeat(20)
        ),
        || folders,
    );
    let named = screenshot(&dir, 2);
    // The panel begins at the arrow, whose place depends on the path.
    let opened = screenshot(&dir, 4);
    let left = (0..1200)
        .find(|&x| ink(&opened, [x, 115, 80, 2]) == 160)
        .expect("a ring round the second folder");
    let right = (left..1387)
        .find(|&x| opened.get_pixel(x, 116)[1] < 100)
        .expect("the end of that ring");
    let mut errors = Vec::new();
    for step in 3..=9 {
        let frame = screenshot(&dir, step);
        let thumb = super::longest_thumb(&frame, right - 10..right + 4, 83..397);
        let expected = if step % 2 == 0 { 276..=283 } else { 0..=3 };
        if !expected.contains(&thumb) {
            errors.push(format!("step {step}: unexpected {thumb}px indicator"));
        }
        // The viewport is 314px tall. With 352px of folders, End
        // scrolls by 38px while the second row remains the target.
        let top = if matches!(step, 6 | 7) { 77 } else { 115 };
        // Its upper line is out of view then. The lower one always shows.
        if step > 3 && ink(&frame, [left, top + 30, 98, 2]) < 160 {
            errors.push(format!("step {step}: lost the second folder"));
        }
    }
    // Escape leaves the keyboard where the list was opened from.
    let restored = screenshot(&dir, 10);
    let ring = [left - 120, 48, 150, 5];
    assert!(ink(&restored, ring) >= 60 && ink(&restored, ring).abs_diff(ink(&named, ring)) < 8);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// Opening a history dropdown and typing in the editor both cancel
/// directly to the first breadcrumb. Successive Escapes stay there.
#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn escape_restores_the_breadcrumb_after_one_press() {
    let dir = capture(
        "address-escape",
        concat!(
            "active;mods,plain;dpi,100;client,1387,894;wait,1530;move,1282,723;wait,208;still;",
            "mods,ctrl;key,76;mods,plain;wait,430;still;escape;wait,339;still;",
            "key,115;wait,412;still;escape;wait,296;still;",
            "mods,ctrl;key,76;mods,plain;wait,212;text,a;wait,465;still;escape;wait,359;still;",
            "escape;wait,233;still;key,9;wait,247;still;"
        ),
    );
    let base = screenshot(&dir, 0);
    let mut errors = vec![];
    for step in [1, 3, 5] {
        let frame = screenshot(&dir, step);
        if ink(&frame, [209, 78, 812, 2]) < 1280 {
            errors.push(format!("step {step} failed to activate the address editor"));
        }
    }
    for step in [2, 4, 6, 7] {
        let frame = screenshot(&dir, step);
        if ink(&frame, [203, 48, 62, 3]) < 90 {
            errors.push(format!("step {step} missed the first breadcrumb"));
        }
        // At launch the first row may own a keyboard outline. Explorer
        // removes it while the address trail is focused.
        if ink(&frame, [401, 167, 615, 1]) > 32 {
            errors.push(format!("step {step} kept the file-list outline"));
        }
        let restored = |y, h| delta(&frame, (271, y), &base, (271, y), (748, h));
        if restored(50, 116) + restored(192, 69) > 78 {
            errors.push(format!("step {step} left the popup or editor open"));
        }
    }
    let search = screenshot(&dir, 8);
    if ink(&search, [1043, 78, 321, 2]) < 520 {
        errors.push("Tab from the restored address trail missed Search".to_owned());
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// Explorer lets the navigation menu own the arrow keys while still
/// accepting window shortcuts. Exercise the actual focus path, including
/// return to the first tab after switching away from an open menu.
#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn navigation_menu_keeps_window_shortcuts() {
    let dir = capture(
        "picker-keys",
        concat!(
            "active;mods,plain;dpi,100;client,1387,894;wait,1540;move,1282,723;wait,208;still;",
            "mods,ctrl;key,76;mods,plain;wait,383;escape;wait,288;key,40;wait,531;still;",
            "mods,ctrl;key,76;mods,plain;wait,478;still;",
            "escape;wait,279;key,40;wait,471;mods,ctrl;key,70;mods,plain;wait,548;still;",
            "escape;wait,226;mods,ctrl;key,76;mods,plain;wait,350;escape;wait,253;",
            "key,40;wait,523;still;mods,ctrl;key,84;mods,plain;wait,1002;still;",
            "mods,ctrl;key,49;mods,plain;wait,590;still;",
            "mods,ctrl;key,76;mods,plain;wait,316;escape;wait,227;key,40;wait,441;still;",
            "mods,ctrl;key,50;mods,plain;wait,749;still;",
            "escape;wait,226;mods,ctrl;key,49;mods,plain;wait,500;still"
        ),
    );
    let base = screenshot(&dir, 0);
    for step in [1, 4, 7] {
        let menu = screenshot(&dir, step);
        assert!(
            ink(&menu, [240, 90, 70, 54]) > 225,
            "menu missing at step {step}"
        );
    }
    assert!(
        ink(&screenshot(&dir, 2), [209, 78, 812, 2]) > 1280,
        "Ctrl+L missed Address"
    );
    assert!(
        ink(&screenshot(&dir, 3), [1043, 78, 321, 2]) > 520,
        "Ctrl+F missed Search"
    );

    let home = screenshot(&dir, 5);
    let first = screenshot(&dir, 6);
    assert!(
        ink(&home, [249, 6, 240, 35]) > 180,
        "Ctrl+T failed to open a second tab"
    );
    let address = |frame| delta(&base, (205, 43), frame, (205, 43), (877, 41));
    assert!(address(&home) > 450, "new tab kept the original address");
    assert!(
        address(&first) < 56,
        "Ctrl+1 failed to restore the original folder"
    );
    for (step, expected) in [(8, &home), (9, &first)] {
        let actual = screenshot(&dir, step);
        assert!(
            delta(&actual, (0, 0), expected, (0, 0), (1387, 133)) < 126,
            "wrong active tab or stale menu at step {step}"
        );
    }
}

/// In Explorer a preview uses a short accent marker at the start of the
/// row. Tab restores the breadcrumb, even while a filtered list is open.
#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn address_suggestions_preview_the_full_path_and_keep_the_tab_order() {
    let folder = super::fixture();
    let root = folder.display();
    let steps = format!(
        concat!(
            r"active;mods,plain;dpi,100;client,1387,894;wait,1520;move,1282,723;wait,226;still;",
            r"mods,ctrl;key,76;mods,plain;wait,364;text,{root}\;wait,595;still;",
            r"key,40;wait,328;still;",
            r"key,40;wait,312;still;",
            r"key,115;wait,370;still;",
            r"mods,ctrl;key,76;mods,plain;wait,317;still;",
            r"key,9;wait,385;still;",
            r"key,9;wait,362;still;",
            r"mods,ctrl;key,76;mods,plain;wait,318;text,{root}\G;wait,525;still;",
            r"key,40;wait,347;still;",
            r"key,115;wait,324;still;",
            r"key,13;wait,904;still;",
            r"mods,alt;syskey,38;mods,plain;wait,791;still",
        ),
        root = root,
    );
    let dir = capture("address-choices", &steps);
    let base = screenshot(&dir, 0);
    let list = screenshot(&dir, 1);
    let first = screenshot(&dir, 2);
    let second = screenshot(&dir, 3);

    // A folder name alone cannot reach this far. The prefix stays
    // visible and no keyboard outline surrounds the active label.
    for (n, frame) in [&list, &first, &second].iter().enumerate() {
        let top = 82;
        assert!(
            ink(frame, [331, top + 6, 160, 26]) > 86,
            "missing full path on first row at step {n}"
        );
        assert!(
            ink(frame, [221, top, 550, 5]) < 10,
            "unexpected focus border at step {n}"
        );
        for index in 0..2 {
            let mark = [205, 91 + 40 * index, 4, 21];
            let change = delta(
                frame,
                (mark[0], mark[1]),
                &list,
                (mark[0], mark[1]),
                (mark[2], mark[3]),
            );
            assert_eq!(
                change >= 36,
                n == index as usize + 1,
                "wrong selection at step {n}, row {index}"
            );
        }
    }
    for step in [4, 5] {
        // The idle text caret can blink once between the two frames.
        let held = screenshot(&dir, step);
        assert!(
            delta(&held, (203, 48), &second, (203, 48), (820, 199)) <= 44,
            "lost preview at step {step}"
        );
    }
    let trail = screenshot(&dir, 6);
    assert!(
        ink(&trail, [203, 48, 62, 3]) >= 90,
        "Tab missed first breadcrumb"
    );
    assert!(
        delta(&base, (274, 50), &trail, (274, 50), (733, 113)) < 60,
        "Tab left the preview open"
    );
    assert!(
        ink(&screenshot(&dir, 7), [1043, 78, 321, 2]) > 520,
        "Tab from breadcrumb missed Search"
    );
    let filtered = screenshot(&dir, 8);
    let preview = screenshot(&dir, 9);
    assert!(delta(&filtered, (205, 91), &preview, (205, 91), (4, 21)) >= 36);
    assert!(
        delta(
            &preview,
            (203, 48),
            &screenshot(&dir, 10),
            (203, 48),
            (820, 83)
        ) <= 44,
        "F4 replaced filtered results"
    );
    let entered = screenshot(&dir, 11);
    let returned = screenshot(&dir, 12);
    assert!(
        delta(&base, (265, 48), &entered, (265, 48), (725, 33)) > 200,
        "Enter failed to visit the chosen child"
    );
    assert!(
        delta(&base, (265, 48), &returned, (265, 48), (725, 33)) < 44,
        "Alt+Up did not restore parent"
    );
}

/// A centered anchor inside the address field can cover the lower part
/// of its focus line. Exercise each DPI change with an actual popup.
#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn address_list_clears_the_underline_at_each_display_scale() {
    let folder = super::fixture();
    let scales = [100, 125, 150, 175, 200];
    let mut steps = String::from("active;mods,plain;wait,810");
    for scale in scales {
        steps.push_str(&format!(
            concat!(
                ";dpi,{scale};client,1100,700;wait,735;move,895,586;wait,198;still;",
                r"mods,ctrl;key,76;mods,plain;wait,352;text,{root}\;wait,525;still;",
                "key,40;wait,352;still;escape;wait,351"
            ),
            scale = scale,
            root = folder.display()
        ));
    }
    let dir = capture("address-scales", &steps);
    for (i, scale) in scales.into_iter().enumerate() {
        let px = |v: u32| v * scale / 100;
        let idle = screenshot(&dir, 3 * i);
        let list = screenshot(&dir, 3 * i + 1);
        let preview = screenshot(&dir, 3 * i + 2);
        assert_eq!(preview.dimensions(), (px(1100), px(700)));
        // Where Explorer's address field ends at each scale. The search box
        // beside it is a pixel higher at 125 and 150%, and moves the row.
        let foot = match scale {
            125 => 101,
            150 => 121,
            _ => px(80),
        };
        for frame in [&list, &preview] {
            for y in foot - px(2)..foot {
                let bright = (px(221)..px(653))
                    .filter(|&x| {
                        frame.get_pixel(x, y)[1].saturating_sub(idle.get_pixel(x, y)[1]) > 70
                    })
                    .count();
                assert!(
                    bright >= px(419) as usize,
                    "{scale}% popup overlaps address line at y={y}"
                );
            }
        }
        let at = (px(201), px(90));
        let changed = delta(&list, at, &preview, at, (px(11), px(24)));
        assert!(
            changed >= px(2) * px(14),
            "{scale}% choice is missing its marker"
        );
    }
}

// The address and search fields remain eight pixels apart down to the
// narrowest clients. Boundaries are from Explorer's 96-DPI client images.
#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn search_and_tabs_resize_with_the_client() {
    let sizes = [
        (787, 617, 271),
        (514, 426, 271),
        (476, 399, 271),
        (464, 391, 262),
        (434, 370, 232),
        (415, 357, 213),
        (392, 341, 190),
        (356, 315, 154),
    ];
    let mut steps =
        String::from("active;mods,plain;dpi,100;client,1387,894;wait,1473;move,1280,743;");
    for (width, _, _) in sizes {
        steps.push_str(&format!("client,{width},468;wait,350;still;"));
    }
    let dir = capture("compact-chrome", &steps);
    let mut errors = vec![];
    for (frame, (width, search, plus)) in sizes.into_iter().enumerate() {
        let image = screenshot(&dir, frame);
        assert_eq!(image.dimensions(), (width, 468));
        let surrounding = image.get_pixel(193, 54)[1];
        let field = image.get_pixel(215, 54)[1];
        assert!(field.abs_diff(surrounding) > 5);
        let is_field = |x| image.get_pixel(x, 54)[1].abs_diff(field) < 3;
        let start = (201..width - 11)
            .rev()
            .find(|&x| !is_field(x))
            .map(|x| x + 1);
        if start != Some(search) || !is_field(search - 9) || (search - 8..search).any(is_field) {
            errors.push(format!(
                "{width} expected Search at {search}, saw {start:?}"
            ));
        }
        if ink(&image, [plus - 6, 18, 12, 13]) < 9 {
            errors.push(format!("{width} lost the tab button at {plus}"));
        }
        // The last label clips before the final 28 points reserved
        // for starting an address edit. Never squeeze a chevron into it.
        if ink(&image, [search - 35, 52, 26, 24]) > 2 {
            errors.push(format!("{width} drew into the address edit target"));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

fn ink(image: &RgbImage, [x, y, w, h]: [u32; 4]) -> usize {
    (y..y + h)
        .flat_map(|j| (x..x + w).map(move |i| (i, j)))
        .filter(|&(i, j)| image.get_pixel(i, j)[1] > 114)
        .count()
}

/// The focus stays on a breadcrumb until its list is dismissed. Opening
/// it sets the default item, then Up/Down wrap and Tab keeps the menu open.
#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn arrows_traverse_breadcrumbs_and_command_groups() {
    let dir = capture(
        "keyboard-groups",
        concat!(
            "active;mods,plain;dpi,100;client,1387,894;wait,1550;move,1283,609;wait,211;still;",
            "mods,shift;key,9;key,9;key,9;key,9;key,9;mods,plain;wait,236;still;",
            "key,39;wait,184;still;key,39;wait,185;still;key,39;wait,186;still;",
            "key,40;wait,578;still;key,38;wait,247;still;key,40;wait,237;still;",
            "key,9;wait,252;still;escape;wait,310;still;",
            "key,9;wait,221;key,9;wait,231;still;key,39;wait,208;still;",
            "key,39;wait,213;still;key,39;wait,233;still;key,39;wait,215;still;"
        ),
    );
    let base = screenshot(&dir, 0);
    let mut errors = Vec::new();
    for (i, [x, y, w, h]) in [
        (1, [203, 48, 62, 32]),
        (2, [262, 49, 92, 30]),
        (3, [348, 49, 106, 30]),
        (4, [448, 49, 118, 30]),
        (9, [448, 49, 118, 30]),
        (10, [5, 92, 88, 42]),
        (11, [393, 92, 86, 42]),
        (12, [481, 92, 89, 42]),
        (13, [575, 92, 46, 42]),
        (14, [1291, 92, 87, 42]),
    ] {
        let frame = screenshot(&dir, i);
        // Sample all four sides, leaving room for antialiased corners.
        for edge in [
            [x + 8, y - 1, w - 16, 4],
            [x + 8, y + h - 3, w - 16, 4],
            [x - 1, y + 6, 4, h - 12],
            [x + w - 3, y + 6, 4, h - 12],
        ] {
            let expected = edge[2].max(edge[3]) as usize;
            if ink(&frame, edge) < ink(&base, edge) + expected {
                errors.push(format!("step {i} missing focus edge {edge:?}"));
            }
        }
    }
    let panel = screenshot(&dir, 5);
    for row in 0..4 {
        let top = 83 + row * 32;
        assert!(
            ink(&panel, [553, top + 7, 96, 18]) > 74,
            "missing folder {row}"
        );
        if row > 0 {
            assert!(
                ink(&panel, [543, top + 2, 113, 3]) < 8,
                "unexpected outline at {row}"
            );
        }
    }
    // Explorer's child popup starts at y=162 at 200%. Down enters
    // its first row immediately. Up wraps, then Tab stays in the list.
    for (step, top) in [(5, 83), (6, 179), (7, 83), (8, 83)] {
        let frame = screenshot(&dir, step);
        assert!(
            ink(&frame, [545, top, 108, 3]) > 166,
            "wrong folder at step {step}"
        );
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
