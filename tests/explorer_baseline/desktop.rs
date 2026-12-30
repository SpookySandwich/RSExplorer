//! With enough space on the display, a small window must not clip a file
//! menu or make the command under the mouse change as extensions arrive.
use super::{Menu, capture_display, check_availability, cloud_fixture, delta, fixture, screenshot};
use image::RgbImage;
use std::{fs, path::Path};

fn positions(dir: &Path) -> Vec<[i32; 4]> {
    fs::read_to_string(dir.join("popup.tsv"))
        .unwrap()
        .lines()
        .map(|line| {
            let mut cols = line.split('\t').skip(1);
            std::array::from_fn(|_| cols.next().unwrap().parse().unwrap())
        })
        .collect()
}

fn ring(image: &RgbImage, y: u32) -> bool {
    (y.saturating_sub(1)..=y + 1).any(|y| {
        (46..image.width() - 32)
            .filter(|&x| image.get_pixel(x, y)[1] > 220)
            .count()
            > 200
    })
}

#[test]
#[ignore = "needs Explorer reference captures, RSExplorerRef and a private desktop"]
fn owned_menu_paints_and_hits_the_same_commands_at_every_scale() {
    use super::{baseline, pixels, surface};
    let reference = Menu::measure(&baseline("context/folder-alpha"), 1002, 2.);
    let scales = [100, 125, 150, 175, 200, 100];
    let mut commands = String::from("active;mods,plain;wait,1353;");
    for dpi in scales {
        commands.push_str(&format!(
            "dpi,{dpi};client,1200,380;move,914,75;wait,283;right,452,183;menu-ready;wait,228;popup;popup-move,111,112;wait,236;popup;escape;wait,241;no-popup;"
        ));
    }
    commands.push_str("metrics");
    let dir = capture_display("popupScale", &commands, fixture, |_| {}, "monitor");
    let locations = positions(&dir);
    assert_eq!(locations.len(), scales.len() * 2);
    let mut failures = Vec::new();
    for (i, dpi) in scales.into_iter().enumerate() {
        let scale = dpi as f32 / 100.;
        let label = format!("{dpi}% owned folder menu");
        let initial = screenshot(&dir, i * 2);
        let over = screenshot(&dir, i * 2 + 1);
        assert_eq!(
            locations[i * 2],
            locations[i * 2 + 1],
            "{label} moved on hover"
        );
        let menu = Menu::measure(&over, 0, scale);
        menu.compare(reference, scale, &label, &mut failures);
        assert!(
            menu.height
                .abs_diff(pixels(reference.height as f32 / 2., scale))
                <= 2,
            "{label} clipped at {menu:?}"
        );
        // A correct outer rectangle alone cannot detect a surface whose
        // content mask or pointer coordinates use the monitor's other DPI.
        let x = pixels(205., scale);
        let y = pixels(112., scale);
        assert!(
            surface(initial.get_pixel(x, y).0),
            "{label} second row not at rest"
        );
        assert!(
            (51..=59).contains(&over.get_pixel(x, y)[1]),
            "{label} missed Open in new tab"
        );
        assert!(
            surface(over.get_pixel(x, pixels(80., scale)).0),
            "{label} incorrectly hit Open"
        );
        let bottom = over.height() - pixels(19., scale);
        assert!(
            surface(over.get_pixel(x, bottom).0),
            "{label} lost bottom fill"
        );
        let ink = (bottom - pixels(9., scale)..bottom + pixels(9., scale))
            .map(|row| {
                (pixels(44., scale)..pixels(188., scale))
                    .filter(|&u| over.get_pixel(u, row)[1] > 145)
                    .count()
            })
            .sum::<usize>();
        assert!(ink > 120, "{label} lost the last command");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "needs a private desktop and the online-only test subfolder"]
fn arriving_cloud_commands_keep_the_hovered_row_and_last_action_visible() {
    // The menu is initially small enough for the owner. Its natural 542px
    // height is larger than the space below the click (505px). A movement
    // in the owner should still address the same row after moving surfaces.
    let commands = format!(
        "active;mods,plain;dpi,100;client,1200,688;wait,1410;right,452,183;wait,74;menu-move,540,486;wait,144;menu-ready;wait,248;popup;popup-move,106,303;wait,198;popup;popup-move,142,375;wait,196;popup;popup-click,142,375;wait,258;popup;key,36;wait,123;popup;{}popup;key,40;wait,186;popup;key,35;wait,236;popup;{}popup;escape;wait,338;no-popup;metrics",
        "key,40;wait,62;".repeat(12),
        "key,40;wait,91;".repeat(3)
    );
    let dir = capture_display("cloudHover", &commands, cloud_fixture, |_| {}, "monitor");
    let settled = screenshot(&dir, 2);
    let geometry = positions(&dir);
    assert_eq!(geometry.len(), 9);
    let mut failures = Vec::new();
    for (i, rect) in geometry.iter().enumerate() {
        let image = screenshot(&dir, i);
        let menu = Menu::measure(&image, 0, 1.);
        let label = format!("Cloud popup {i}");
        println!("{label} {rect:?} {menu:?}");
        assert_eq!(
            rect,
            &[452, 183, 329, 542],
            "{label} changed its position or command area"
        );
        menu.compare_cloud(&label, &mut failures);
        check_availability(&image, menu, &label);
        if i < 2 {
            assert!(
                (51..=59).contains(&image.get_pixel(192, 303)[0]),
                "{label} lost Properties hover"
            );
            assert!(
                delta(&image, (12, 512), &settled, (12, 512), (209, 22)) <= 40,
                "{label} lost Show more options"
            );
        }
        if i == 3 {
            assert_eq!(
                delta(&settled, (0, 0), &image, (0, 0), settled.dimensions()),
                0,
                "disabled click changed the menu"
            );
        }
        match i {
            4 => assert!(
                image.get_pixel(28, 7)[1] > 220,
                "Home lost the first quick command"
            ),
            5 => assert!(
                ring(&image, 330),
                "missing focus on Always keep on this device"
            ),
            6 => assert!(
                ring(&image, 403),
                "Down did not skip the disabled cloud command"
            ),
            7 => assert!(
                ring(&image, 403),
                "End moved focus in a fitting context menu"
            ),
            8 => assert!(ring(&image, 508), "Down lost Show more options"),
            _ => {}
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "needs the RSExplorerRef fixture and a Windows desktop"]
fn popup_restores_focus_and_dispatches_a_click_to_the_owning_tab() {
    let commands = format!(
        "active;mods,plain;dpi,100;client,1200,380;wait,1320;right,452,183;menu-ready;wait,238;popup;key,36;{}key,39;wait,336;popup;escape;wait,312;popup;escape;wait,277;no-popup;still;right,452,183;menu-ready;wait,235;popup;popup-click,108,112;wait,699;no-popup;still;mods,ctrl;key,87;mods,plain;wait,507;still;metrics",
        "key,40;wait,70;".repeat(9)
    );
    let dir = capture_display("popupKeys", &commands, fixture, |_| {}, "monitor");
    let locations = positions(&dir);
    assert_eq!(locations.len(), 4);
    let first = locations[0];
    assert_eq!(first, [452, 183, 317, 469]);
    assert!(
        locations[1][2] > first[2] + 120,
        "Right arrow did not expand Compress to"
    );
    assert_eq!(
        locations[2], first,
        "Escape did not return to the root panel"
    );
    assert_eq!(locations[3], first);
    assert!(
        ring(&screenshot(&dir, 2), 226),
        "missing parent focus after Escape"
    );
    let initial = screenshot(&dir, 3);
    let opened = screenshot(&dir, 5);
    let restored = screenshot(&dir, 6);
    // The first tab stays in place. A second tab opens with a folder icon and
    // a new address. Ctrl+W must return to the original directory.
    let tab = (240, 7);
    assert!(delta(&initial, tab, &opened, tab, (174, 28)) > 275);
    assert!(delta(&initial, (203, 50), &opened, (203, 50), (422, 22)) > 110);
    assert!(delta(&initial, tab, &restored, tab, (174, 28)) < 35);
    assert!(delta(&initial, (203, 50), &restored, (203, 50), (422, 22)) < 45);
}

#[test]
#[ignore = "needs RSExplorerRef, the reference app registrations and a private desktop"]
fn file_menu_arrows_follow_the_toolbar_and_new_submenu() {
    // Reference sequence for Report.docx, the last item in Details.
    // There are five toolbar buttons and three app verbs after Properties.
    let commands = format!(
        concat!(
            "active;mods,plain;dpi,100;client,1200,546;wait,1513;still;",
            "key,35;wait,280;key,93;menu-ready;wait,482;popup;",
            "key,40;wait,171;popup;key,40;wait,167;popup;",
            "key,36;key,35;key,34;key,33;wait,268;popup;",
            "key,40;wait,84;key,40;wait,97;key,39;wait,223;popup;",
            "key,40;wait,212;popup;key,38;wait,212;popup;escape;wait,293;no-popup;",
            "key,93;menu-ready;wait,412;{}wait,250;popup;key,39;wait,543;popup;",
            "key,40;wait,215;popup;key,40;wait,215;popup;",
            "escape;wait,262;escape;wait,338;no-popup;still;metrics",
        ),
        "key,38;wait,108;".repeat(6)
    );
    let dir = capture_display("fileArrows", &commands, fixture, |_| {}, "monitor");
    for (frame, button) in [(2, 1), (3, 2), (4, 2), (5, 4), (7, 4)] {
        let menu = screenshot(&dir, frame);
        for slot in 0..5 {
            assert_eq!(
                menu.get_pixel(33 + slot * 65, 7)[1] > 220,
                slot == button,
                "unexpected focus on toolbar button {slot} in frame {frame}"
            );
        }
    }
    assert!(ring(&screenshot(&dir, 6), 65), "missing focus on Open");
    let parent = screenshot(&dir, 8);
    assert!(
        ring(&parent, 289),
        "Up through Show more options missed New"
    );
    // The first command is initially implicit. Down outlines Shortcut,
    // then the next command, without activating either.
    for (frame, target) in [(9, None), (10, Some(1)), (11, Some(2))] {
        let menu = screenshot(&dir, frame);
        let left = parent.width() - 8;
        assert!(menu.width() > left + 200, "New menu did not expand");
        for item in 0..3 {
            let y = 287 + 3 + 32 * item;
            let stroke = (left + 12..menu.width() - 12).all(|x| menu.get_pixel(x, y)[1] > 220);
            assert_eq!(
                stroke,
                target == Some(item),
                "New row {item}, frame {frame}"
            );
        }
    }
}

#[test]
#[ignore = "needs a private desktop and the online-only test subfolder"]
fn single_cloud_item_has_a_keyboard_menu_and_availability_label() {
    let dir = capture_display(
        "cloudKeyboard",
        concat!(
            "active;mods,plain;dpi,100;client,1200,563;wait,1651;still;",
            "mods,ctrl;key,36;mods,plain;wait,355;still;",
            "key,93;menu-ready;wait,531;popup;key,36;wait,404;popup;escape;wait,367;no-popup;still;",
            "key,39;wait,308;still;metrics"
        ),
        cloud_fixture,
        |_| {},
        "monitor",
    );
    let initial = screenshot(&dir, 0);
    let selected = screenshot(&dir, 1);
    let hinted = screenshot(&dir, 2);
    let popup = screenshot(&dir, 3);
    let restored = screenshot(&dir, 4);
    let field = screenshot(&dir, 5);
    let rows = (396, 163);
    let size = (360, 36);
    assert!(
        initial.get_pixel(554, 167)[1] < 48,
        "premature focus outline"
    );
    assert_eq!(
        selected.get_pixel(554, 179)[1],
        80,
        "Ctrl+Home missed the sole item"
    );
    assert!(
        delta(&selected, rows, &restored, rows, size) < 10,
        "selection changed on Escape"
    );
    // Separators enclose 'Available when online' after the item count
    // and selection count. A single size-only summary would end at x=157.
    let availability = (163, 540);
    let summary_size = (135, 21);
    assert!(
        delta(
            &initial,
            availability,
            &selected,
            availability,
            summary_size
        ) > 230,
        "missing availability label"
    );
    assert!(delta(&selected, availability, &field, availability, summary_size) <= 3);
    assert!(
        field.get_pixel(661, 175)[1] > 220 && field.get_pixel(695, 170)[1] < 120,
        "property focus should surround the status glyph"
    );
    let geometry = positions(&dir);
    assert_eq!(geometry.len(), 2);
    let [x, y, w, h] = geometry[1];
    assert!(
        (412..=415).contains(&x) && (179..=182).contains(&y),
        "Apps key lost the icon anchor"
    );
    assert_eq!((w, h), (329, 542));
    // Hints escape the menu in both directions. Dismissing them with
    // Home must preserve the command rectangle and the focused action.
    // The picture leaves out the margin a shadow has at the top and right,
    // so the hints show there without their outer 2 and 10 pixels.
    let [left, top, wide, tall] = geometry[0];
    assert_eq!((left, top), (x, y - 17));
    assert_eq!(tall, h + 17);
    assert!((5..=7).contains(&(wide - w)), "missing outside hints");
    for (px, py) in [(29, 2), (95, 2), (159, 2), (224, 2), (334, 88)] {
        assert_eq!(
            hinted.get_pixel(px, py)[1],
            118,
            "missing hint at {px},{py}"
        );
    }
    assert_eq!(delta(&hinted, (8, 73), &popup, (8, 56), (307, 482)), 0);
    assert!(popup.get_pixel(28, 7)[1] > 220, "Cut lost focus");
    check_availability(&popup, Menu::measure(&popup, 0, 1.), "Apps key");
}

#[test]
#[ignore = "needs the RSExplorerRef fixture and a Windows desktop"]
fn unselected_cursor_appears_after_list_interaction_and_survives_pointer_input() {
    let dir = capture_display(
        "cursor",
        concat!(
            "active;mods,plain;dpi,100;client,1200,563;wait,1340;still;",
            "click,523,481;wait,220;still;key,36;wait,290;still;",
            "click,452,207;move,750,479;wait,319;still;click,751,481;wait,348;still;",
            "mods,ctrl;key,40;mods,plain;wait,310;still;metrics"
        ),
        fixture,
        |_| {},
        "monitor",
    );
    let bright = |image: &RgbImage, top| {
        (511..655)
            .filter(|&x| image.get_pixel(x, top)[1] > 210)
            .count()
    };
    for step in [0, 1] {
        assert_eq!(
            bright(&screenshot(&dir, step), 167),
            0,
            "unexpected initial ring at step {step}"
        );
    }
    assert_eq!(
        bright(&screenshot(&dir, 2), 167),
        144,
        "Home should reveal the keyboard cursor"
    );
    assert_eq!(screenshot(&dir, 3).get_pixel(599, 206)[1], 80);
    for (i, y) in [(4, 195), (5, 223)] {
        let current = screenshot(&dir, i);
        assert_eq!(bright(&current, y), 144, "cursor missing at step {i}");
        assert!(
            current.get_pixel(599, y + 10)[1] < 40,
            "focus travel selected a row at step {i}"
        );
    }
}

/// A global tolerance for a multi-megapixel pane can hide every corner of
/// a selection. Compare the two physical pixels of curvature at the row's
/// actual location against Explorer's original selected and current rows.
#[test]
#[ignore = "needs the Explorer Details captures, RSExplorerRef and a Windows desktop"]
fn selection_corners_keep_the_windows_shape_at_each_scale() {
    use std::fmt::Write;

    let scales = [100, 125, 150, 175, 200];
    let mut steps = "active;mods,plain;".to_string();
    for dpi in scales {
        write!(
            steps,
            "dpi,{dpi};client,1200,563;wait,740;click,452,207;move,749,481;wait,354;still;\
             mods,ctrl;wait,119;click,461,235;wait,220;mods,plain;move,750,480;wait,372;still;\
             click,751,481;wait,335;still;"
        )
        .unwrap();
    }
    let dir = super::capture("selection-corners", &steps);
    let explorer = super::baseline("views/details-two");
    for (i, dpi) in scales.into_iter().enumerate() {
        let single = screenshot(&dir, i * 3);
        let multiple = screenshot(&dir, i * 3 + 1);
        let focus = screenshot(&dir, i * 3 + 2);
        let sample_x = 514 * dpi / 100;
        let left = 401 * dpi / 100;
        let top = |frame: &RgbImage, row: u32| {
            let approx = (167 + row * 28) * dpi / 100;
            // Not as far up as the lower edge of the row before.
            (approx - 2..=approx + 4)
                .find(|&y| frame.get_pixel(sample_x, y)[1] > 170)
                .unwrap_or_else(|| panic!("no selection edge on row {row} at {dpi}%"))
        };
        let corner = |frame: &RgbImage, row: u32, reference_y: u32| {
            let y = top(frame, row);
            let x = (left - 4..=left + 4)
                .find(|&x| frame.get_pixel(x, y + 5)[1] > 170)
                .expect("missing left selection edge");
            assert!(
                x.abs_diff(left) <= 2,
                "misplaced left selection edge at {dpi}%"
            );
            for dy in 0..4 {
                for dx in 0..4 {
                    let expected = explorer.get_pixel(802 + dx, reference_y + dy);
                    let actual = frame.get_pixel(x + dx, y + dy);
                    assert!(
                        actual
                            .0
                            .iter()
                            .zip(expected.0)
                            .all(|(a, b)| a.abs_diff(b) <= 3),
                        "{dpi}% row {row} at {},{} expected {expected:?}, found {actual:?}",
                        x + dx,
                        y + dy
                    );
                }
            }
        };
        corner(&single, 1, 728);
        corner(&multiple, 1, 616);
        corner(&multiple, 2, 728);
        // An unselected keyboard cursor uses the same curve, with a
        // light outer stroke and dark lining. Its middle must stay empty.
        let y = top(&focus, 2);
        let x = (left - 4..=left + 4)
            .find(|&x| focus.get_pixel(x, y + 6)[1] > 218)
            .unwrap();
        for (dx, dy, expected) in [
            (0, 0, 99),
            (0, 1, 226),
            (1, 1, 47),
            (3, 0, 243),
            (3, 1, 29),
            (3, 3, 25),
        ] {
            assert!(
                focus.get_pixel(x + dx, y + dy)[1].abs_diff(expected) <= 30,
                "{dpi}% keyboard corner at {dx},{dy}"
            );
        }
    }
}
