//! Searches in the running program, with a made-up index of file names and with none.
use super::*;
use rsexplorer_index::rehearsal;

/// A folder of made-up files, gone again after the test.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let root = env::temp_dir().join(format!("rsexplorer-search-view-{}", std::process::id()));
        for (folder, count) in [("Reports", 6), (r"Archive\2025\Spring", 4), ("Photos", 5)] {
            let folder = root.join(folder);
            fs::create_dir_all(&folder).unwrap();
            for n in 0..count {
                fs::write(folder.join(format!("Quarterly report {n}.txt")), "made up").unwrap();
                fs::write(folder.join(format!("airport {n}.txt")), "made up").unwrap();
                fs::write(folder.join(format!("Café {n}.csv")), "made up").unwrap();
            }
        }
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "requires the comparison build and a Windows desktop"]
fn a_search_shows_the_same_with_an_index_and_without() {
    let scratch = Scratch::new();
    let pipe = format!("rsexplorer-search-view-{}", std::process::id());
    let service = rehearsal::start(&scratch.0, &pipe).unwrap();
    let look = |label: &str, index: &str, query: &str| {
        let steps = format!(
            "active;mods,plain;dpi,100;client,1200,563;wait,1400;still;mods,ctrl;key,70;mods,plain;wait,400;text,{query};wait,2500;still"
        );
        let dir = capture_configured(
            &format!("search-{label}"),
            &steps,
            || scratch.0.clone(),
            "client",
            |_, command| {
                command.env("RSEXPLORER_COMPARE_INDEX", index);
            },
        );
        // An error of the search would open a dialog or a bar. The pictures below would show that.
        [0, 1].map(|frame| screenshot(&dir, frame))
    };
    let names = |a: &RgbImage, b: &RgbImage| delta(a, (425, 172), b, (425, 172), (600, 330));
    let nobody = format!("{pipe}-nobody");
    for (label, query) in [
        ("word", "report"),
        ("wildcard", "*.csv"),
        ("nothing", "zebra"),
    ] {
        let [folder, without] = look(&format!("{label}-without"), &nobody, query);
        let before = service.searches();
        let [_, with] = look(&format!("{label}-with"), &pipe, query);
        assert!(
            service.searches() > before,
            "{query}: the index was not asked"
        );
        assert!(
            names(&folder, &without) > 400,
            "{query}: the search changed nothing"
        );
        let differing = names(&without, &with);
        assert!(differing < 40, "{query}: {differing} differing pixels");
    }
}
