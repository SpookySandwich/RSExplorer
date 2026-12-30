//! Filename editing. Exercise the real input element and pointer routing.
//! The fixture is read-only in these captures. Escape cancels every edit.
use super::{baseline, capture, changed, delta, screenshot};

#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn selection_collapse_and_double_click_follow_the_native_edit_control() {
    let dir = capture(
        "rename-keys",
        concat!(
            "active;mods,plain;dpi,100;client,1387,894;wait,1514;move,1297,777;wait,210;still;",
            "click,501,376;move,1097,618;wait,170;key,F2;wait,272;still;",
            "key,37;mods,shift;key,39;mods,plain;wait,231;still;escape;wait,203;",
            "key,F2;wait,185;key,39;mods,shift;key,39;mods,plain;wait,189;still;",
            "mods,ctrl;key,65;mods,plain;wait,179;still;escape;wait,186;still;",
            "click,489,207;move,1191,681;wait,263;key,F2;wait,623;still;",
            "double,439,207;wait,212;still;wait,714;double,469,207;wait,206;still;",
            "escape;wait,296;still"
        ),
    );
    // Native 96 DPI edit controls. Select the stem, its first letter,
    // the period after the stem and the whole value. A double-click
    // selects "Beta " including its space, then "folder".
    let mut errors = Vec::new();
    for (frame, y, from, to) in [
        (1, 369, 424, 453),
        (2, 369, 424, 431),
        (3, 369, 453, 456),
        (4, 369, 424, 469),
        (6, 201, 424, 481),
        (7, 201, 424, 450),
        (8, 201, 450, 481),
    ] {
        let image = screenshot(&dir, frame);
        // Compare with unselected edit paper in the same frame. The
        // system text highlight can differ from the user's accent.
        let paper = *image.get_pixel(494, y);
        let lit = |x| changed(*image.get_pixel(x, y), paper);
        let left = (424..490).find(|&x| lit(x));
        let right = (424..490).rev().find(|&x| lit(x));
        if left != Some(from)
            || !right.is_some_and(|end| end.abs_diff(to) <= 1)
            || !(from..to).all(lit)
        {
            errors.push(format!(
                "frame {frame}: expected {from}..{to}, found {left:?}..{right:?}"
            ));
        }
    }
    for (frame, top) in [(5, 366), (9, 198)] {
        let image = screenshot(&dir, frame);
        if (424..488).all(|x| image.get_pixel(x, top)[1] > 240) {
            errors.push(format!("frame {frame}: Escape left the editor open"));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
#[ignore = "needs a private desktop and Explorer rename references at 200%"]
fn rename_uses_the_windows_character_positions_in_rows_and_tiles() {
    let dir = capture(
        "rename-frame",
        concat!(
            "active;mods,plain;dpi,200;client,1387,893.5;wait,1630;move,1297,777;wait,262;",
            "click,501,376;wait,276;key,F2;wait,298;still;escape;wait,345;",
            "mods,ctrl+shift;key,50;mods,plain;wait,632;click,1220,201;move,1297,777;",
            "wait,225;key,F2;wait,234;still;escape;wait,327;still"
        ),
    );
    let mut errors = Vec::new();
    for (i, name, x, y, width, caret) in [
        (0, "anim/rename-box", 846, 733, 157, 908),
        (1, "anim/rename-box-large-icons", 2357, 476, 165, 2455),
    ] {
        let original = baseline(name);
        let image = screenshot(&dir, i);
        let compare = |start, w| delta(&original, (start, y), &image, (start, y), (w, 40));
        // The caret can be on or off. Both adjacent characters and
        // all four edges of the editor must still match.
        let count = compare(x, caret - x) + compare(caret + 2, x + width - caret - 2);
        println!("{name}: {count} differing pixels outside the caret");
        if count > 38 {
            errors.push(format!("{name} drifted by {count} pixels"));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
