//! Reproduce the Home keyboard sequence with the same 14 folders in
//! every run, regardless of the user's Quick access pins or Recent feed.
use super::*;

fn home(label: &str, steps: &str) -> PathBuf {
    capture_configured(label, steps, fixture, "client", |dir, command| {
        let collection = dir.join("collection");
        fs::create_dir_all(&collection).unwrap();
        for i in 1..=14 {
            fs::create_dir(collection.join(format!("Folder {i:02}"))).unwrap();
        }
        for i in 1..=40 {
            fs::write(collection.join(format!("Document {i:02}.txt")), b"").unwrap();
        }
        command
            .args(["-Launch", "Home"])
            .env("RSEXPLORER_COMPARE_COLLECTION", &collection);
    })
}

fn focus(frame: &RgbImage, x: u32, y: u32, w: u32, label: &str) {
    let ink = (x..x + w)
        .filter(|&x| frame.get_pixel(x, y).0.into_iter().all(|v| v >= 245))
        .count();
    assert!(
        ink * 100 >= w as usize * 97,
        "{label}: expected a keyboard outline at ({x},{y}), got {ink}/{w} pixels"
    );
}

const OPEN: &str = "active;mods,plain;dpi,200;client,690,700;wait,1640;move,41,660;wait,200;";

#[test]
#[ignore = "private desktop, synthetic comparison collection"]
fn opening_quick_access_reveals_the_group_once_and_respects_the_next_key() {
    let mut steps = OPEN.to_owned();
    let sizes = [
        (690, 700, 350),
        (990, 626, 350),
        (990, 627, 352),
        (990, 628, 354),
        (990, 629, 356),
        (990, 630, 358),
        (990, 700, 358),
    ];
    for (width, height, _) in sizes {
        steps.push_str(&format!(
            "client,{width},{height};wait,150;mods,ctrl;key,84;mods,plain;wait,420;still;\
             key,38;wait,170;still;client,690,564;wait,200;still;\
             mods,ctrl;key,87;mods,plain;wait,240;"
        ));
    }
    let dir = home("homeOpening", &steps);
    for (i, (_, _, y)) in sizes.into_iter().enumerate() {
        // These are the bottom focus edges after Explorer's Ctrl+T, Up
        // and resize sequence at 200%. Home opens scrolled by what does not
        // fit, at most the 8 pixels above the heading.
        focus(&screenshot(&dir, i * 3), 825, y, 211, "opening heading");
        focus(&screenshot(&dir, i * 3 + 1), 825, 278, 211, "after Up");
        focus(&screenshot(&dir, i * 3 + 2), 825, 278, 211, "after resize");
    }
}

#[test]
#[ignore = "private desktop, synthetic comparison collection"]
fn focus_crosses_groups_and_keeps_card_borders_visible() {
    let mut steps = OPEN.to_string();
    for _ in 0..16 {
        steps.push_str("key,40;wait,160;still;");
    }
    steps.push_str("key,38;wait,188;still;key,38;wait,206;still;key,38;wait,202;still;");
    steps.push_str("key,40;wait,162;key,34;wait,202;still;key,34;wait,200;still;");
    let dir = home("homeGroups", &steps);
    for i in 0..14 {
        let frame = screenshot(&dir, i);
        let y = (312 + 120 * i as u32).min(1182);
        focus(&frame, 824, y, 475, "pin top");
        focus(&frame, 824, y + 126, 475, "pin bottom");
    }
    for (frame, y) in [(14, 1175), (16, 1045), (20, 1175)] {
        focus(&screenshot(&dir, frame), 914, y, 113, "recent");
    }
    focus(&screenshot(&dir, 15), 828, 1218, 491, "first file");
    focus(&screenshot(&dir, 17), 828, 352, 474, "return to pins");
    focus(&screenshot(&dir, 18), 825, 272, 210, "heading");
    focus(&screenshot(&dir, 19), 828, 1182, 474, "page to last pin");
}

#[test]
#[ignore = "private desktop, synthetic comparison collection"]
fn filter_overflow_preserves_focus_through_a_resize() {
    let steps = format!(
        "{OPEN}{}",
        concat!(
            "key,38;wait,155;key,37;wait,209;key,40;wait,182;still;",
            "key,39;wait,182;still;key,32;wait,425;still;key,40;wait,201;still;",
            "escape;wait,247;still;client,990,700;wait,366;still;key,39;wait,210;still;",
            "client,690,700;wait,365;still;key,32;wait,376;still;",
            "client,990,700;wait,436;still;key,38;wait,246;still;key,39;wait,276;key,40;wait,180;still;"
        )
    );
    let dir = home("homeOverflow", &steps);
    focus(&screenshot(&dir, 0), 914, 389, 113, "Recent");
    for i in [1, 4, 7] {
        focus(&screenshot(&dir, i), 1080, 380, 60, "More");
    }
    for (frame, y) in [(2, 478), (3, 548), (8, 478)] {
        focus(&screenshot(&dir, frame), 937, y, 142, "Overflow choice");
    }
    focus(&screenshot(&dir, 5), 1114, 389, 121, "Favorites");
    for i in [6, 9] {
        focus(&screenshot(&dir, i), 1330, 389, 110, "Shared");
    }
    focus(&screenshot(&dir, 10), 825, 278, 211, "heading");
    focus(&screenshot(&dir, 11), 823, 312, 477, "expanded first pin");
}

#[test]
#[ignore = "private desktop, synthetic comparison collection"]
fn filter_pointer_and_keyboard_share_the_choice_but_not_the_outline() {
    let steps = format!(
        "{OPEN}{}",
        concat!(
            "key,38;wait,172;key,37;wait,203;click,554,209;wait,416;still;",
            "move,511,288;wait,172;still;key,38;wait,158;still;",
            "move,505,252;wait,169;still;key,35;wait,184;still;",
            "escape;wait,194;still;"
        )
    );
    let dir = home("homePointer", &steps);
    for i in [0, 1, 3] {
        let frame = screenshot(&dir, i);
        assert!(
            count(&frame, (949, 493, 162, 35), 180) > 300,
            "no choices on frame {i}"
        );
        for y in [472, 542] {
            assert!(
                count(&frame, (937, y, 142, 12), 245) < 8,
                "pointer left an outline on frame {i}"
            );
        }
    }
    focus(
        &screenshot(&dir, 2),
        937,
        478,
        142,
        "up from hovered Shared",
    );
    focus(&screenshot(&dir, 4), 937, 548, 142, "last choice");
    focus(&screenshot(&dir, 5), 1080, 380, 60, "More");
}

fn count(frame: &RgbImage, area: (u32, u32, u32, u32), level: u8) -> usize {
    let (x, y, w, h) = area;
    (x..x + w)
        .flat_map(|x| (y..y + h).map(move |y| (x, y)))
        .filter(|&(x, y)| frame.get_pixel(x, y)[1] >= level)
        .count()
}

#[test]
#[ignore = "private desktop, synthetic comparison collection"]
fn keyboard_pages_reveal_only_complete_cards_and_retire_the_indicator() {
    let steps = format!(
        "{OPEN}{}",
        concat!(
            "key,38;wait,230;still;key,34;wait,175;still;wait,900;still;",
            "key,34;wait,202;still;key,34;wait,203;still;",
            "key,33;wait,176;still;key,35;wait,204;still;key,36;wait,189;still;"
        )
    );
    let dir = home("homePages", &steps);
    for index in [1, 2, 3, 4] {
        let frame = screenshot(&dir, index);
        focus(&frame, 828, 1218, 490, "last fully visible file");
        focus(&frame, 828, 1306, 490, "file bottom");
        // The 5-point corner of the selected card must remain intact
        // within the larger radius of its keyboard outline.
        assert_eq!(
            frame.get_pixel(814, 1224),
            frame.get_pixel(847, 1224),
            "selection border clipped by keyboard focus on frame {index}"
        );
        // Keep the text document's artwork centered independently of
        // the baseline correction on the two-line caption.
        let mut ink = (1230..1297).filter(|&y| count(&frame, (951, y, 72, 1), 150) > 0);
        let first = ink.next().expect("missing file icon");
        let last = ink.next_back().expect("incomplete file icon");
        assert!(
            (first + last).abs_diff(1218 + 1309) <= 2,
            "file icon shifted on frame {index}: {first}..{last}"
        );
    }
    let indicator = |index| count(&screenshot(&dir, index), (1369, 272, 6, 1077), 65);
    assert!(indicator(1) > 350, "an active page scroll needs a thumb");
    assert!(
        indicator(2) < 10,
        "a stationary list should let the indicator fade"
    );
    focus(
        &screenshot(&dir, 5),
        828,
        338,
        490,
        "first fully visible file",
    );
    focus(&screenshot(&dir, 6), 828, 1252, 490, "last file");
    focus(&screenshot(&dir, 7), 825, 272, 213, "return to heading");
}

#[test]
#[ignore = "private desktop, synthetic comparison collection"]
fn empty_filters_keep_the_total_and_replace_the_column_headers() {
    let steps = format!(
        "{OPEN}{}",
        concat!(
            "key,38;wait,200;still;key,37;wait,281;key,40;wait,224;still;",
            "key,39;wait,218;key,32;wait,390;key,13;wait,782;still;",
            "client,990,700;wait,480;still;key,39;wait,194;key,32;wait,765;still;",
            "key,37;wait,180;key,37;wait,180;key,32;wait,567;still;"
        )
    );
    let dir = home("homeEmpty", &steps);
    let initial = screenshot(&dir, 0);
    for index in 1..=5 {
        let frame = screenshot(&dir, index);
        for x in 21..139 {
            for y in 1353..1396 {
                assert_eq!(
                    initial.get_pixel(x, y),
                    frame.get_pixel(x, y),
                    "collection total changed on frame {index}"
                );
            }
        }
        let heading = count(&frame, (928, 476, 117, 57), 160);
        if index == 1 || index == 5 {
            assert!(heading > 220, "missing Name heading {index}");
        } else {
            assert_eq!(
                heading, 0,
                "unexpected column header above empty state {index}"
            );
            if index > 2 {
                assert!(
                    count(&frame, (1167, 559, 453, 209), 112) > 7500,
                    "missing illustration {index}"
                );
                assert!(
                    count(&frame, (1032, 815, 711, 115), 100) > 1650,
                    "missing title or description {index}"
                );
            }
        }
    }
}
