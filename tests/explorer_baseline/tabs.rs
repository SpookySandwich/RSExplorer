//! Tab view measurements from the 96-DPI Explorer fixture. All keystrokes
//! run on a private desktop. These checks need no changes to saved tabs.
use super::{RgbImage, capture, delta, screenshot};

fn three_tabs(width: u32) -> String {
    format!(
        concat!(
            "active;mods,plain;dpi,100;client,{},572;wait,1292;move,435,511;wait,255;still;",
            "mods,ctrl;key,84;mods,plain;wait,823;mods,ctrl;key,84;mods,plain;wait,823;",
            "mods,ctrl;key,49;mods,plain;wait,698;still;",
            "key,9;wait,168;key,9;wait,168;key,9;wait,209;still;"
        ),
        width
    )
}

/// Measure both vertical strokes. The label, glyphs and divider don't
/// reach far enough to look like a focus ring.
fn outline(frame: &RgbImage) -> Option<(u32, u32)> {
    let mut edges = (2..(frame.width() - 152)).filter(|&x| {
        (12..35)
            .filter(|&y| frame.get_pixel(x, y)[1] >= 195)
            .count()
            >= 17
    });
    let left = edges.next()?;
    Some((left, edges.next_back()?))
}

fn check(frame: &RgbImage, step: usize, expected: (u32, u32), errors: &mut Vec<String>) {
    let found = outline(frame);
    if !found.is_some_and(|(l, r)| l.abs_diff(expected.0) <= 1 && r.abs_diff(expected.1) <= 1) {
        errors.push(format!("step {step}: wanted {expected:?}, found {found:?}"));
    }
}

#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn arrows_walk_tabs_and_close_buttons_without_opening_a_folder() {
    let mut steps = three_tabs(798);
    steps.push_str(&"key,39;wait,176;still;".repeat(7));
    steps.push_str(&"key,37;wait,176;still;".repeat(7));
    steps.push_str("key,9;wait,175;still;escape;wait,180;still");
    let dir = capture("tab-arrows", &steps);
    // The first Tab removes the list's keyboard outline. Compare the
    // content against the first focused tab and also verify its path
    // against the initial folder before any tabs were opened.
    let original = screenshot(&dir, 0);
    let first = screenshot(&dir, 2);
    let positions = [
        (7, 196),
        (157, 194),
        (196, 383),
        (344, 381),
        (384, 571),
        (532, 569),
        (576, 613),
    ];
    let mut errors = vec![];
    for step in 2..=18 {
        let current = screenshot(&dir, step);
        let i = match step {
            2..=9 => (step - 2) % 7,
            10..=16 => 16 - step,
            _ => 6,
        };
        check(&current, step, positions[i], &mut errors);
        if delta(&original, (249, 49), &current, (249, 49), (349, 30)) > 45
            || delta(&first, (389, 137), &current, (389, 137), (400, 303)) > 60
        {
            errors.push(format!("step {step}: focus changed the open folder"));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// At 500 px the viewport clips through the outer tabs. Moving left from
/// a close button reveals the whole tab, while focusing a close button
/// needs only the button and its focus margin.
#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn narrow_tabs_reveal_each_arrow_target_and_wrap_at_both_ends() {
    let mut steps = three_tabs(500);
    steps.push_str(&"key,39;wait,279;still;".repeat(7));
    steps.push_str(&"key,37;wait,279;still;".repeat(7));
    steps.push_str("key,9;wait,201;still;key,9;wait,208;still");
    let dir = capture("tab-overflow", &steps);
    let positions = [
        (48, 149),
        (110, 147),
        (114, 213),
        (174, 211),
        (130, 229),
        (190, 227),
        (277, 314),
        (48, 149),
        (277, 314),
        (190, 227),
        (130, 229),
        (90, 127),
        (65, 164),
        (62, 99),
        (48, 149),
        (277, 314),
    ];
    let mut errors = vec![];
    for (step, expected) in (2..).zip(positions) {
        check(&screenshot(&dir, step), step, expected, &mut errors);
    }
    let up = screenshot(&dir, 18);
    let edge = |x| (47..82).filter(|&y| up.get_pixel(x, y)[1] >= 170).count();
    if outline(&up).is_some() || edge(104) < 23 || edge(141) < 23 {
        errors.push("Tab did not leave the strip for the Up button".into());
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
#[ignore = "needs a private desktop and the RSExplorerRef folder"]
fn closing_inactive_tabs_retains_the_folder_and_numeric_keys_require_a_tab() {
    let mut steps = three_tabs(798);
    steps.push_str(concat!(
        "key,39;wait,171;key,39;wait,171;key,39;wait,171;still;",
        "key,32;wait,522;still;key,9;wait,180;still;",
        "mods,shift;key,9;mods,plain;wait,175;still;",
        "mods,ctrl;key,57;mods,plain;wait,458;still;",
        "mods,ctrl;key,50;mods,plain;wait,650;still;",
        "mods,ctrl;key,49;mods,plain;wait,515;still"
    ));
    let dir = capture("tab-close", &steps);
    let mut errors = vec![];
    let original = screenshot(&dir, 1);
    for (step, expected) in [
        (3, (344, 381)),
        (4, (7, 248)),
        (5, (492, 529)),
        (6, (7, 248)),
    ] {
        check(&screenshot(&dir, step), step, expected, &mut errors);
    }
    for step in 3..=9 {
        let current = screenshot(&dir, step);
        let changed = delta(&original, (249, 49), &current, (249, 49), (349, 30));
        if (step == 8 && changed < 336) || (step != 8 && changed > 45) {
            errors.push(format!(
                "step {step}: unexpected location, {changed} changed pixels"
            ));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
