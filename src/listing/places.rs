//! Windows namespace identities shared by the address bar, shell launch,
//! desktop enumeration, icon requests and saved tabs. Keep parsing names
//! on this allowlist separate from arbitrary paths typed by the user.
use crate::locale::{Text, tr};
use crate::places_tree::THIS_PC_PLACE;
use std::path::Path;

pub const DESKTOP_PLACE: &str = "::desktop";
pub const HOME_PLACE: &str = "::home";
pub const GALLERY_PLACE: &str = "::gallery";
pub const RECYCLE_PLACE: &str = "::recycle";
pub const NETWORK_PLACE: &str = "::Network";
pub const LINUX_PLACE: &str = "::Linux";

/// The desktop displays two registrations for Control Panel. Only the
/// browsable one is a folder. Windows owns its UI.
pub(crate) const CONTROL_PANEL: &str = "::{26EE0668-A00A-44D7-9371-BEB064C98683}";

struct Place {
    path: &'static str,
    label: Text,
    shell: &'static str,
    aliases: &'static [&'static str],
}

const PLACES: &[Place] = &[
    Place {
        path: DESKTOP_PLACE,
        label: Text::Desktop,
        shell: "shell:Desktop",
        aliases: &[],
    },
    Place {
        path: HOME_PLACE,
        label: Text::Home,
        shell: crate::shell::home::HOME,
        // What it was before it was Home.
        aliases: &["Quick access", "::{679F85CB-0220-4080-B29B-5540CC05AAB6}"],
    },
    Place {
        path: GALLERY_PLACE,
        label: Text::Gallery,
        shell: "shell:::{E88865EA-0E1C-4E20-9AA6-EDCD0212C87C}",
        aliases: &[],
    },
    Place {
        path: THIS_PC_PLACE,
        label: Text::ThisPc,
        shell: "shell:MyComputerFolder",
        aliases: &["::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"],
    },
    Place {
        path: RECYCLE_PLACE,
        label: Text::RecycleBin,
        shell: "shell:RecycleBinFolder",
        aliases: &["::{645FF040-5081-101B-9F08-00AA002F954E}"],
    },
    Place {
        path: NETWORK_PLACE,
        label: Text::Network,
        shell: "shell:NetworkPlacesFolder",
        aliases: &["::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}"],
    },
    Place {
        path: LINUX_PLACE,
        label: Text::Linux,
        shell: "shell:::{B2B4A4D1-2754-4140-A2EB-9A76D9D7CDC6}",
        aliases: &[],
    },
];

impl Place {
    /// Every Windows has the places that it gives a name. Home, Gallery and Linux go by their class,
    /// which older versions do not have.
    fn exists(&self) -> bool {
        self.shell
            .strip_prefix("shell:::")
            .is_none_or(super::added::known)
    }
}

/// Whether this Windows has a place. Anything that is not one of them is not for this to say.
pub(crate) fn exists(path: &Path) -> bool {
    place(path).is_none_or(Place::exists)
}

/// Where a window opens that is not told where.
pub(crate) fn start_place() -> &'static str {
    if exists(Path::new(HOME_PLACE)) {
        HOME_PLACE
    } else {
        THIS_PC_PLACE
    }
}

fn place(path: &Path) -> Option<&'static Place> {
    if path.is_absolute() {
        return None;
    }
    let id = path.to_str()?;
    PLACES.iter().find(|place| place.path == id)
}

/// How the Shell names what This PC has without a drive letter, such as a phone.
const COMPUTER: &str = r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\";

/// Whether a path is a device without a drive letter, or something on one.
pub(crate) fn on_device(path: &Path) -> bool {
    path.to_str()
        .and_then(|name| name.get(..COMPUTER.len()))
        .is_some_and(|head| head.eq_ignore_ascii_case(COMPUTER))
}

/// The name to give Windows for a place that only it can show.
pub(crate) fn shown_by_windows(path: &Path) -> Option<String> {
    (path == Path::new(CONTROL_PANEL) || on_device(path))
        .then(|| format!("shell:{}", path.display()))
}

pub(crate) fn shell_namespace(path: &Path) -> Option<&'static str> {
    if path == Path::new(CONTROL_PANEL) {
        return Some("shell:ControlPanelFolder");
    }
    Some(place(path)?.shell)
}

pub(crate) fn namespace_name(path: &Path) -> Option<&'static str> {
    // This PC has a user-editable volume label and drive dropdown.
    let place = place(path)?;
    (place.path != THIS_PC_PLACE).then(|| tr(place.label))
}

pub(crate) fn namespace_path(input: &str) -> Option<&'static str> {
    let input = input.trim_end_matches(['\\', '/']);
    if input.contains(['\\', '/']) {
        return None;
    }
    let name = input
        .get(..6)
        .filter(|prefix| prefix.eq_ignore_ascii_case("shell:"))
        .map_or(input, |_| &input[6..]);
    PLACES.iter().find_map(|place| {
        let named = name.eq_ignore_ascii_case(place.path)
            || name.eq_ignore_ascii_case(tr(place.label))
            || name.eq_ignore_ascii_case(&place.shell[6..])
            || place
                .aliases
                .iter()
                .any(|alias| name.eq_ignore_ascii_case(alias));
        (named && place.exists()).then_some(place.path)
    })
}
