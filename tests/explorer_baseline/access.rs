//! The keyboard-invoked and pointer-invoked menus are visually distinct.
use super::{Menu, RgbImage, capture, delta, screenshot};

pub(super) fn check_navigation(
    (reference, target): (&RgbImage, Menu),
    (initial, menu): (&RgbImage, Menu),
    next: &RgbImage,
    name: &str,
) {
    // Compare the actual glyphs of the first four rows. These are above
    // the variable extension rows and clear of the first button's tooltip.
    // Allow one physical pixel of horizontal centering at 200%.
    for offset in [16, 98, 162, 226] {
        let from = (target.left + target.width - 10, target.top + offset);
        let at = (menu.left + menu.width - 10, menu.top + offset);
        let size = (30, 48);
        let mismatch = (at.0 - 1..=at.0 + 1)
            .map(|x| delta(reference, from, initial, (x, at.1), size))
            .min()
            .unwrap();
        println!("{name} access letter at {offset}: {mismatch} differing pixels");
        assert!(
            mismatch <= 105,
            "Incorrect {name} access letter at {offset}"
        );
        assert!(
            delta(reference, from, next, at, size) > 900,
            "{name} still showed letters after Right"
        );
    }
}

// Each label has a flat rectangular fill 24 points tall. Look for the
// corners of that fill, independently of text, undo history or menu width.
fn keys(image: &RgbImage) -> Vec<(u32, u32)> {
    let fill = |x, y| image.get_pixel(x, y).0 == [118; 3];
    let mut found = Vec::new();
    for y in 1..image.height() - 23 {
        for x in 392..image.width() - 11 {
            if fill(x, y)
                && !fill(x - 1, y)
                && !fill(x, y - 1)
                && (0..24).all(|dy| fill(x, y + dy))
                && (1..12).all(|dx| fill(x + dx, y) && fill(x + dx, y + 23))
            {
                found.push((x, y));
            }
        }
    }
    found
}

#[test]
#[ignore = "needs a Windows desktop and the RSExplorerRef fixture"]
fn keyboard_prefixes_enter_and_leave_submenus() {
    // Use the keyboard on the folder background. Nothing is created.
    let dir = capture(
        "access",
        concat!(
            "active;mods,plain;dpi,100;client,1387,894;wait,1657;move,1297,777;wait,245;",
            "click,848,720;wait,185;key,93;menu-ready;wait,727;still;",
            "key,87;wait,210;still;key,49;wait,858;still;escape;wait,590;still;",
            "key,86;wait,858;still;escape;wait,587;still;",
            "key,40;wait,587;still;key,86;wait,530;still;escape;wait,340;still;",
            "right,828,580;menu-ready;wait,771;still;escape;wait,390;metrics",
        ),
    );
    let labels = |frame| keys(&screenshot(&dir, frame));
    let first = labels(0);
    assert!(first.len() >= 6, "No keyboard menu: {first:?}");
    let prefix = labels(1);
    assert_eq!(prefix.len(), 2, "W should leave only the numbered suffixes");
    assert!(prefix.iter().all(|pos| first.contains(pos)));
    let new = labels(2);
    assert_eq!(new.len(), 2, "New should expose Folder and Shortcut");
    assert!(new.iter().all(|(x, _)| *x > prefix[0].0 + 100));
    assert_eq!(labels(3), first, "Esc did not restore the parent keys");
    let view = labels(4);
    assert_eq!(view.len(), 8, "View should expose the eight layouts");
    assert!(view.iter().all(|(x, _)| *x > prefix[0].0 + 100));
    assert_eq!(labels(5), first);
    for frame in [6, 7, 8, 9] {
        assert!(
            labels(frame).is_empty(),
            "Unexpected letters in frame {frame}"
        );
    }
    let after_arrow = screenshot(&dir, 6);
    let after_v = screenshot(&dir, 7);
    let closed = screenshot(&dir, 8);
    let pointer = screenshot(&dir, 9);
    let region = ((394, 150), (950, 680));
    let changed = |a, b| delta(a, region.0, b, region.0, region.1);
    assert!(
        changed(&after_arrow, &after_v) < 100,
        "V invoked View after arrow navigation"
    );
    assert!(changed(&after_arrow, &closed) > 1000);
    assert!(
        changed(&closed, &pointer) > 1000,
        "Pointer check requires an open menu"
    );
}

#[test]
#[ignore = "needs a Windows desktop, RSExplorerRef and the native Choose Details dialog"]
fn keyboard_group_by_tracks_visible_columns_and_direction() {
    // The test profile owns the view state. Use the Apps key, not a
    // pointer shortcut to the menu, and restore grouping at the end.
    let dir = capture(
        "group-access",
        concat!(
            "active;mods,plain;dpi,100;client,1387,894;wait,1600;move,1297,777;wait,220;still;",
            "click,848,720;wait,185;key,93;menu-ready;wait,727;still;",
            "key,80;wait,735;still;key,77;wait,433;still;key,50;wait,760;",
            "columns,still;columns,cancel;wait,605;still;",
            "key,93;menu-ready;wait,532;key,80;wait,633;key,78;wait,998;still;",
            "key,93;menu-ready;wait,683;key,80;wait,735;still;",
            "key,78;wait,418;still;key,50;wait,808;still;metrics",
        ),
    );
    let labels = |frame| keys(&screenshot(&dir, frame));
    let plain = labels(2);
    assert_eq!(plain.len(), 3, "Expected N, M1 and M2 only: {plain:?}");
    let prefix = labels(3);
    assert_eq!(prefix.len(), 2);
    assert!(prefix.iter().all(|pos| plain.contains(pos)));
    assert!(
        dir.join("04-columns.png").is_file(),
        "M2 should open Choose Details"
    );
    let grouped = labels(7);
    assert_eq!(
        grouped.len(),
        6,
        "Expected N1, M1, N2, A, D and M2: {grouped:?}"
    );
    assert_eq!(
        labels(8).len(),
        2,
        "N should resolve between Name and (None)"
    );
    let original = screenshot(&dir, 5);
    let changed = |frame| {
        delta(
            &original,
            (414, 174),
            &screenshot(&dir, frame),
            (414, 174),
            (518, 336),
        )
    };
    assert!(
        changed(6) > 2000,
        "Name grouping did not rearrange the pane"
    );
    assert!(
        changed(9) < 36,
        "(None) did not return to the original rows"
    );
}

#[test]
#[ignore = "needs a Windows desktop, RSExplorerRef and the native Choose Details dialog"]
fn moving_name_preserves_the_file_icon_and_the_rename_target() {
    // Capture sessions use their own profile and never write a Shell folder bag.
    // Activate list focus before measuring. Opening a keyboard menu also
    // makes the cursor visible, and that outline runs across the icon lane.
    // Move Name down via Group by > More. F2 should edit the second column.
    // Drag the Name header back, then check the complete list and the dialog.
    let dir = capture(
        "column-order",
        concat!(
            "active;mods,plain;dpi,100;client,1387,894;wait,1600;move,1297,777;wait,211;still;key,36;wait,238;click,910,711;",
            "wait,255;still;key,93;menu-ready;wait,456;key,80;wait,389;key,77;wait,275;key,50;wait,657;",
            "columns,still;columns,down;wait,274;columns,still;columns,accept;wait,815;still;click,515,183;",
            "wait,360;still;key,113;wait,545;still;escape;wait,552;key,39;wait,533;still;click,877,654;",
            "wait,332;drag,623,149,399,149,163;move,893,668;wait,562;still;key,93;menu-ready;wait,516;key,80;",
            "wait,393;key,77;wait,226;key,50;wait,719;columns,still;columns,cancel;wait,612;still;metrics",
        ),
    );
    let before = screenshot(&dir, 1);
    let moved = screenshot(&dir, 4);
    let area = |a: &RgbImage, b: &RgbImage| delta(a, (391, 136), b, (391, 136), (418, 238));
    assert!(
        area(&before, &moved) > 8000,
        "Move Down did not swap the columns"
    );
    assert!(
        delta(&before, (403, 168), &moved, (403, 168), (20, 235)) < 10,
        "The file icons moved with Name"
    );
    let selection = screenshot(&dir, 5);
    for (frame, minimum) in [(6, 1500), (7, 500)] {
        let after = screenshot(&dir, frame);
        let changes = |x, w| delta(&selection, (x, 168), &after, (x, 168), (w, 23));
        assert!(
            changes(532, 271) > minimum && changes(402, 100) < 160,
            "F2 and Right Arrow must target the second column, frame {frame}"
        );
    }
    assert!(
        area(&before, &screenshot(&dir, 9)) < 32,
        "Dragging Name back did not restore the original alignment"
    );
    assert!(
        area(&before, &screenshot(&dir, 11)) < 32,
        "Cancelling Choose Details changed the rows"
    );
    assert!(dir.join("10-columns.png").is_file());
}

#[test]
#[ignore = "needs a Windows desktop and the RSExplorerRef fixture"]
fn details_scrollbars_follow_focused_columns_and_window_width() {
    // The reference file pane is 606 × 478 physical pixels including
    // both scrollbars. Explorer's Details pane ends it at x=1380.
    let dir = capture(
        "column-scroll",
        concat!(
            "active;mods,plain;dpi,200;client,1387,894;wait,1522;move,1237,777;wait,211;client,690,400;wait,392;key,36;wait,276;still;",
            "key,39;wait,284;still;",
            "key,39;wait,284;still;",
            "key,39;wait,284;still;",
            "key,37;wait,292;still;",
            "key,37;wait,292;still;",
            "key,37;wait,292;still;",
            "key,35;wait,352;still;",
            "key,36;wait,223;click,665,366;move,295,73;wait,439;still;",
            "click,635,366;move,297,75;wait,462;still;",
            "drag,568,366,680,366,224;move,297,75;wait,495;still;",
            "client,1106.5,400;wait,392;still;",
            "client,1107,400;wait,459;still;",
            "client,690,400;wait,461;still;",
            "metrics",
        ),
    );
    let wide = screenshot(&dir, 13);
    assert_eq!(wide.dimensions(), (2214, 800));
    let grip = |frame: &RgbImage| {
        let mut pixels = (774..frame.width() - 34).filter(|&x| frame.get_pixel(x, 733).0[1] > 100);
        let start = pixels.next()?;
        let mut end = start + 1;
        for x in pixels {
            assert_eq!(x, end, "discontinuous thumb");
            end += 1;
        }
        Some(start..end)
    };
    assert!(grip(&wide).is_none(), "all columns fit exactly");
    let narrow = screenshot(&dir, 12);
    assert_eq!(narrow.dimensions(), (2213, 800));
    assert_eq!(
        grip(&narrow),
        Some(809..2145),
        "one pixel of overflow at the right edge"
    );

    // Native scroll positions and thumb starts after Home, Right × 3,
    // Left × 3, End, line, page, thumb drag and shrinking the window.
    for (i, offset, start) in [
        (0, 0, 808),
        (1, 364, 938),
        (2, 634, 1035),
        (3, 814, 1100),
        (4, 814, 1100),
        (5, 612, 1027),
        (6, 0, 808),
        (7, 0, 808),
        (8, 10, 812),
        (9, 572, 1013),
        (11, 834, 1107),
        (14, 0, 808),
    ] {
        let small = screenshot(&dir, i);
        assert_eq!(small.dimensions(), (1380, 800));
        assert_eq!(
            grip(&small),
            Some(start..start + 205),
            "horizontal thumb in frame {i}"
        );
        let shift = |y, h| delta(&wide, (774 + offset, y), &small, (774, y), (572, h));
        assert!(shift(272, 58) < 16, "header at {offset} in frame {i}");
        // Skip the changing focus rectangle. End scrolls the rows vertically.
        if i != 7 {
            assert!(shift(386, 330) < 36, "rows at {offset} in frame {i}");
        }
        // Moving back from Size to Type leaves the scroll position unchanged.
        if let Some((a, b)) = match i {
            1 => Some((1022, 1346)),
            2 => Some((1076, 1346)),
            3 => Some((1166, 1346)),
            4 => Some((896, 1166)),
            5 => Some((774, 1098)),
            _ => None,
        } {
            let top = (774..1346).filter(|&x| small.get_pixel(x, 342).0[1] > 100);
            assert!(top.eq(a..b), "focused cell in frame {i}");
        }
    }
}

/// A notch lands each row at its trailing edge. The fixed header clips
/// at 324, six pixels above the resting origin of the first row.
#[test]
#[ignore = "needs RSExplorerRef on a Windows desktop with a three-line wheel"]
fn details_wheel_respects_the_last_partial_line_and_header() {
    let mut steps =
        String::from("active;mods,plain;dpi,200;client,1100,720;wait,1440;move,300,74;wait,182;");
    // One more complete row fits at 752 physical pixels.
    let reference = [(780, 140), (750, 114), (751, 113), (752, 168)];
    for (height, _) in reference {
        let height = f64::from(height) * 0.5;
        steps.push_str(&format!(
            "client,690,{height};wait,224;key,36;wait,191;still;"
        ));
        steps.push_str("wheel,550,251,-1;wait,294;move,300,74;wait,269;still;");
    }
    let dir = capture("details-wheel", &steps);
    for (i, (height, travel)) in reference.into_iter().enumerate() {
        let before = screenshot(&dir, 2 * i);
        let moved = screenshot(&dir, 2 * i + 1);
        assert_eq!(moved.dimensions(), (1380, height));
        // Compare the same files, including the clipped top of the first icon.
        let diff = delta(&before, (801, 324 + travel), &moved, (801, 324), (447, 164));
        assert!(
            diff < 12,
            "{height}px, expected {travel}px travel, {diff} changed pixels"
        );
        assert!(
            delta(&before, (774, 272), &moved, (774, 272), (572, 52)) < 10,
            "header moved"
        );
        assert!(
            delta(&before, (801, 324), &moved, (801, 324), (447, 164)) > 900,
            "empty file rows"
        );
    }
}
