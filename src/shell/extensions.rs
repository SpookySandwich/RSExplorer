//! App-provided File Explorer commands. The selection and command objects
//! stay in the apartment where Windows created them.
use crate::shell::{site::Lent, windows_error};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, Weak},
    time::{Duration, Instant},
};
use windows::Win32::Foundation::{ERROR_NOT_SUPPORTED, HWND};
use windows::{
    Win32::{
        Storage::Packaging::Appx::{GetPackagePathByFullName, PackageFamilyNameFromFullName},
        System::Com::{
            CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree,
            StructuredStorage::IPropertyBag,
        },
        UI::Shell::{
            ECF_HASSUBCOMMANDS, ECF_ISSEPARATOR, ECF_SEPARATORAFTER, ECF_SEPARATORBEFORE,
            ECS_CHECKBOX, ECS_CHECKED, ECS_DISABLED, ECS_HIDDEN, ECS_RADIOCHECK, IExplorerCommand,
            IInitializeCommand, IShellItemArray,
        },
    },
    core::{GUID, Interface, PCWSTR, PWSTR, w},
};
use winreg::{RegKey, enums::HKEY_CLASSES_ROOT};

#[derive(Debug)]
struct Registration {
    class: GUID,
    application: Option<Arc<Application>>,
    // A class may declare a different verb name for each target type.
    verbs: BTreeMap<String, String>,
}

/// Resolve localized application names at most once per catalog, on
/// the Shell worker. Multiple command classes may share an application.
#[derive(Debug)]
struct Application {
    identity: Option<Box<str>>,
    name: OnceLock<Option<Box<str>>>,
}

impl Application {
    fn from_manifest(element: roxmltree::Node<'_, '_>, family: Option<&str>) -> Option<Self> {
        let app = element
            .ancestors()
            .find(|a| a.has_tag_name("Application"))?;
        let name = app
            .children()
            .find(|n| n.has_tag_name("VisualElements"))
            .and_then(|n| n.attribute("DisplayName"))
            .filter(|name| !name.is_empty() && !name.starts_with("ms-resource:"));
        if let Some(name) = name {
            return Some(Self {
                identity: None,
                name: OnceLock::from(Some(name.to_lowercase().into_boxed_str())),
            });
        }
        let id = app.attribute("Id")?;
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        {
            return None;
        }
        Some(Self {
            identity: Some(format!(r"shell:AppsFolder\{}!{id}", family?).into_boxed_str()),
            name: OnceLock::new(),
        })
    }

    fn sort_name(&self) -> Option<&str> {
        self.name
            .get_or_init(|| {
                let path = self.identity.as_deref()?;
                crate::listing::shell_name(Path::new(path))
                    .map(|s| s.to_lowercase().into_boxed_str())
            })
            .as_deref()
    }
}

fn family_name(package: &str) -> Option<String> {
    let source: Vec<u16> = package.encode_utf16().chain([0]).collect();
    let mut name = [0u16; 128];
    let mut n = name.len() as u32;
    unsafe {
        PackageFamilyNameFromFullName(
            PCWSTR(source.as_ptr()),
            &mut n,
            Some(PWSTR(name.as_mut_ptr())),
        )
    }
    .ok()
    .ok()?;
    String::from_utf16(name.get(..(n as usize).checked_sub(1)?)?).ok()
}

fn manifest(package: &str) -> Option<String> {
    let name: Vec<_> = package.encode_utf16().chain([0]).collect();
    let mut path = [0u16; 1024];
    let mut n = path.len() as u32;
    unsafe {
        GetPackagePathByFullName(
            PCWSTR(name.as_ptr()),
            &mut n,
            Some(PWSTR(path.as_mut_ptr())),
        )
    }
    .ok()
    .ok()?;
    let root = PathBuf::from(OsString::from_wide(
        path.get(..(n as usize).checked_sub(1)?)?,
    ));
    let file = root.join("AppxManifest.xml");
    if !root.is_absolute() || file.metadata().ok()?.len() > 4 * 1024 * 1024 {
        return None;
    }
    std::fs::read_to_string(file).ok()
}

fn scan(xml: &str, family: Option<&str>, registry: &mut Vec<Registration>) {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return;
    };
    for extension in doc.descendants().filter(|n| {
        n.has_tag_name("Extension")
            && n.attribute("Category") == Some("windows.fileExplorerContextMenus")
    }) {
        let application = Application::from_manifest(extension, family).map(Arc::new);
        for item in extension
            .descendants()
            .filter(|n| n.has_tag_name("ItemType"))
        {
            let Some(kind) = item.attribute("Type") else {
                continue;
            };
            for verb in item.children().filter(|n| n.has_tag_name("Verb")) {
                let Some(class) = verb
                    .attribute("Clsid")
                    .and_then(|s| GUID::try_from(s.trim_matches(['{', '}'])).ok())
                else {
                    continue;
                };
                let Some(order) = verb.attribute("Id") else {
                    continue;
                };
                let kind = kind.to_ascii_lowercase();
                if order.is_empty() || order.contains(['\\', '/', '\0']) {
                    continue;
                }
                let id = order.to_lowercase();
                if let Some(existing) = registry.iter_mut().find(|r| r.class == class) {
                    existing.verbs.entry(kind).or_insert(id);
                } else {
                    registry.push(Registration {
                        class,
                        application: application.clone(),
                        verbs: BTreeMap::from([(kind, id)]),
                    });
                }
            }
        }
    }
}

fn discover() -> Vec<Registration> {
    let mut handlers = Vec::new();
    if let Ok(packages) = RegKey::predef(HKEY_CLASSES_ROOT).open_subkey(r"PackagedCom\Package") {
        for package in packages.enum_keys().flatten() {
            if let Some(xml) =
                manifest(&package).filter(|s| s.contains("windows.fileExplorerContextMenus"))
            {
                scan(&xml, family_name(&package).as_deref(), &mut handlers);
            }
        }
    }
    handlers
}

fn take(s: windows::core::Result<PWSTR>) -> Option<String> {
    let text = s.ok()?;
    if text.is_null() {
        return None;
    }
    let label = unsafe { text.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(text.as_ptr().cast())) };
    label.filter(|s| !s.trim().is_empty())
}

/// Explorer asks a command about the first hundred items and no more. Some have no row when they
/// are asked about more than that.
pub(crate) const ASKED: usize = 100;
const MAX_DEPTH: usize = 4;
const MAX_ACTIONS: usize = 96;

/// The files a menu was opened on. The first is the one under the pointer, and like Explorer the
/// menu takes the programs that registered for its type, whatever else is selected with it.
#[derive(Default)]
pub(crate) struct Target {
    paths: Vec<PathBuf>,
    kind: Option<String>,
}

impl Target {
    pub fn background(path: &Path) -> Self {
        Self {
            paths: vec![path.to_owned()],
            kind: Some(r"directory\background".to_owned()),
        }
    }
    pub fn add(&mut self, path: &Path, directory: bool) {
        let kind = if directory {
            if path.parent().is_none() {
                "drive".to_owned()
            } else {
                "directory".to_owned()
            }
        } else {
            path.extension()
                .and_then(|s| s.to_str())
                .map_or("*".to_owned(), |s| format!(".{}", s.to_ascii_lowercase()))
        };
        self.kind.get_or_insert(kind);
        self.paths.push(path.to_owned());
    }

    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub fn offers_phone(&self) -> bool {
        super::commands::Action::Phone.offered(&self.paths)
    }
    fn matches(&self, handler: &Registration) -> bool {
        self.kind.as_ref().is_some_and(|kind| {
            handler.verbs.contains_key(kind)
                || kind.starts_with('.') && handler.verbs.contains_key("*")
        })
    }

    /// A verb registered directly on the selected class already has a
    /// place in its Shell menu. Merge the package's matching command
    /// there, ahead of appended package verbs. Use the registry only as
    /// an ordering hint. Never invoke a command string from this key.
    fn ordered<'a>(
        &self,
        catalog: &'a [Registration],
        mut registered: impl FnMut(&str, &str) -> bool,
    ) -> Vec<&'a Registration> {
        let Some(kind) = &self.kind else {
            return Vec::new();
        };
        let mut rows = catalog
            .iter()
            .filter(|r| self.matches(r))
            .map(|r| {
                let (target, id) = r
                    .verbs
                    .get_key_value(kind)
                    .or_else(|| r.verbs.get_key_value("*"))
                    .expect("matched selection type");
                let direct = registered(target, id);
                (!direct, id, r)
            })
            .collect::<Vec<_>>();
        // The visible app name governs extension order. Keep verb IDs as
        // the deterministic fallback for missing names or a shared title.
        rows.sort_by_key(|&(appended, id, registration)| {
            let app = registration
                .application
                .as_ref()
                .and_then(|a| a.sort_name())
                .unwrap_or(id);
            (appended, app, id)
        });
        rows.into_iter().map(|(_, _, r)| r).collect()
    }

    pub fn list(mut self, alive: Weak<()>) -> Vec<Entry> {
        if self.paths.is_empty()
            || self.paths.iter().any(|p| !p.is_absolute())
            || alive.strong_count() == 0
        {
            return Vec::new();
        }
        let catalog = catalog();
        // Most file types have no matching packaged command. Avoid binding
        // a Shell selection or initializing COM just to return an empty menu.
        if !catalog
            .iter()
            .any(|registration| self.matches(registration))
        {
            return Vec::new();
        }
        let Ok(_apt) = super::Apartment::ole() else {
            return Vec::new();
        };
        let Ok(array) = super::items::array(&self.paths) else {
            return Vec::new();
        };
        let mut reader = Reader {
            alive,
            selection: array,
            paths: std::mem::take(&mut self.paths).into(),
            count: 0,
        };
        let mut list = Vec::new();
        let root = RegKey::predef(HKEY_CLASSES_ROOT);
        let registrations = self.ordered(&catalog, |kind, id| {
            let Ok(key) = root.open_subkey(format!(r"{kind}\shell\{id}")) else {
                return false;
            };
            key.get_raw_value("LegacyDisable").is_err()
                && key.get_raw_value("ProgrammaticAccessOnly").is_err()
        });
        for registration in registrations {
            if !reader.active() {
                break;
            }
            let class = registration.class;
            let Some(cmd) = bind(&class, &reader.selection) else {
                continue;
            };
            if let Some(item) = reader.read(class, &cmd, &[], 0) {
                list.push(item);
            }
        }
        list
    }
}

fn catalog() -> Arc<[Registration]> {
    // Cache identifiers only. Do not hold a COM server or the user's files
    // open for the life of the application.
    type Cache = Option<(std::time::Instant, Arc<[Registration]>)>;
    static CACHE: std::sync::Mutex<Cache> = std::sync::Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((when, entries)) = &*cache
        && when.elapsed().as_secs() < 300
    {
        return Arc::clone(entries);
    }
    let entries: Arc<[Registration]> = discover().into();
    *cache = Some((std::time::Instant::now(), entries.clone()));
    entries
}

/// Explorer's own Share with command, whose rows are the programs that take the selection.
const SHARE_WITH: GUID = GUID::from_u128(0x9ad244df_e071_4b65_b741_2a4c5f52bf32);

/// The programs are there within half a second. Give up on a PC that has none.
const GATHERING: Duration = Duration::from_secs(4);

/// Handing the files over goes on after the command has returned.
const SHARING: Duration = Duration::from_secs(60);

/// Use the registered out-of-process server. A handler is never loaded as
/// an arbitrary DLL inside this process. Windows' own is a part of the Shell.
fn bind(class: &GUID, selection: &IShellItemArray) -> Option<IExplorerCommand> {
    if *class == SHARE_WITH {
        return bind_share(selection, || true);
    }
    unsafe { CoCreateInstance(class, None, CLSCTX_LOCAL_SERVER) }.ok()
}

/// Windows' own commands are told which entry of the command store they stand for, and this one
/// fails without it. It gathers the programs in the background, on messages to its thread.
fn bind_share(selection: &IShellItemArray, wanted: impl Fn() -> bool) -> Option<IExplorerCommand> {
    let command: IExplorerCommand =
        unsafe { CoCreateInstance(&SHARE_WITH, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let entry: IPropertyBag = super::site::NoProperties.into();
    unsafe {
        command
            .cast::<IInitializeCommand>()
            .ok()?
            .Initialize(w!("Windows.ModernShareFlyout"), &entry)
            .ok()?;
        command.GetState(selection, true).ok()?;
    }
    // Until then its only row is the last one, which leads to Windows' own panel.
    let start = Instant::now();
    while children(&command).count() <= 1 {
        if start.elapsed() > GATHERING || !wanted() {
            break;
        }
        super::items::handle_messages(Duration::from_millis(20));
    }
    Some(command)
}

/// The rows of Explorer's Share with list for these files, without the one for Windows' own
/// panel. The caller owns the worker's COM apartment.
pub(crate) fn share_with(paths: &[PathBuf], alive: Weak<()>) -> Vec<Entry> {
    let Ok(selection) = super::items::array(paths) else {
        return Vec::new();
    };
    let Some(command) = bind_share(&selection, || alive.strong_count() > 0) else {
        return Vec::new();
    };
    let mut reader = Reader {
        alive,
        selection,
        paths: paths.into(),
        count: 0,
    };
    let mut rows = reader
        .read(SHARE_WITH, &command, &[], 0)
        .map(|entry| entry.children)
        .unwrap_or_default();
    // Every program has a picture. The panel's row, which Windows puts last, has none.
    if rows.last().is_some_and(|row| row.icon.is_none()) {
        rows.pop();
    }
    // Explorer has a blank page for a program that keeps its picture outside a package.
    for row in &mut rows {
        if row.icon.as_ref().is_some_and(|icon| !icon.starts_with('@')) {
            row.icon = Some(r"%SystemRoot%\System32\imageres.dll,-2".into());
        }
    }
    rows
}

fn title(source: &str) -> Option<(String, Option<char>)> {
    let (mut label, access) = crate::locale::plain_label(source.split('\t').next()?);
    label.retain(|c| !c.is_control());
    let label = label.trim();
    (!label.is_empty()).then(|| (label.to_owned(), access))
}

fn children(parent: &IExplorerCommand) -> impl Iterator<Item = IExplorerCommand> + use<> {
    let enumerator = unsafe { parent.EnumSubCommands() }.ok();
    std::iter::from_fn(move || {
        let mut child = [None];
        let mut fetched = 0;
        unsafe { enumerator.as_ref()?.Next(&mut child, Some(&mut fetched)) }
            .ok()
            .ok()?;
        if fetched != 1 {
            return None;
        }
        child[0].take()
    })
    .take(MAX_ACTIONS)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Step {
    index: usize,
    canonical: Option<GUID>,
    label: String,
    access_key: Option<char>,
}

impl Step {
    fn get(cmd: &IExplorerCommand, selection: &IShellItemArray, index: usize) -> Option<Self> {
        let source = take(unsafe { cmd.GetTitle(selection) })?;
        let (label, access_key) = title(&source)?;
        let canonical = unsafe { cmd.GetCanonicalName() }
            .ok()
            .filter(|id| *id != GUID::zeroed());
        Some(Self {
            index,
            canonical,
            label,
            access_key,
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Choice {
    class: GUID,
    steps: Arc<[Step]>,
    paths: Arc<[PathBuf]>,
}

impl Choice {
    // A callback may outlive a registration change or selection change.
    // Re-bind on the worker that will invoke it. Reject a changed label,
    // identity or state instead of trusting a numeric menu position.
    fn resolve(&self, selection: &IShellItemArray) -> Option<IExplorerCommand> {
        let mut cmd = bind(&self.class, selection)?;
        for (depth, step) in self.steps.iter().enumerate() {
            if depth != 0 {
                cmd = children(&cmd).nth(step.index)?;
            }
            let state = unsafe { cmd.GetState(selection, true) }.ok()?;
            if state & (ECS_HIDDEN.0 | ECS_DISABLED.0) as u32 != 0
                || Step::get(&cmd, selection, step.index)?.ne(step)
            {
                return None;
            }
        }
        Some(cmd)
    }
    /// Runs for the whole selection, which may have more items than the command was asked about.
    pub fn on(mut self, mut selected: Vec<PathBuf>) -> Self {
        if selected.len() > self.paths.len() {
            let first = self.paths.first();
            selected.sort_by_key(|path| Some(path) != first);
            self.paths = selected.into();
        }
        self
    }

    pub fn invoke(self, owner: Option<HWND>) -> Result<(), String> {
        if self.class == SHARE_WITH {
            let owner = owner.map(|window| window.0 as usize);
            return super::items::ask_and_stay("rsexplorer-share", SHARING, move || {
                let owner = owner.map(|window| HWND(window as _));
                self.run(owner).map(|command| ((), command))
            });
        }
        let _apt = super::Apartment::ole()?;
        self.run(None).map(drop)
    }

    /// Returns the command, which can still be at work, with what it was lent.
    fn run(self, owner: Option<HWND>) -> Result<(IExplorerCommand, Lent), String> {
        let selection = super::items::array(&self.paths)?;
        let asked = super::items::array(&self.paths[..self.paths.len().min(ASKED)])?;
        let cmd = self.resolve(&asked).ok_or_else(|| {
            windows_error(
                ERROR_NOT_SUPPORTED,
                "This app command is no longer available for the selection",
            )
        })?;
        let lent = Lent::to(&cmd, owner.unwrap_or_default());
        unsafe { cmd.Invoke(&selection, None) }.map_err(|e| e.to_string())?;
        Ok((cmd, lent))
    }
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub label: String,
    pub access_key: Option<char>,
    pub icon: Option<String>,
    pub enabled: bool,
    pub checked: Option<bool>,
    pub separated: bool,
    pub children: Vec<Self>,
    pub action: Option<Choice>,
}
struct Reader {
    alive: Weak<()>,
    selection: IShellItemArray,
    paths: Arc<[PathBuf]>,
    count: usize,
}

impl Reader {
    fn active(&self) -> bool {
        self.count < MAX_ACTIONS && self.alive.strong_count() > 0
    }
    fn read(
        &mut self,
        class: GUID,
        cmd: &IExplorerCommand,
        steps: &[Step],
        index: usize,
    ) -> Option<Entry> {
        if steps.len() >= MAX_DEPTH || !self.active() {
            return None;
        }
        self.count += 1;
        let state = unsafe { cmd.GetState(&self.selection, true) }.ok()?;
        if state & ECS_HIDDEN.0 as u32 != 0 {
            return None;
        }
        let flags = unsafe { cmd.GetFlags() }.unwrap_or_default();
        if flags & ECF_ISSEPARATOR.0 as u32 != 0 {
            return None;
        }
        let next = Step::get(cmd, &self.selection, index)?;
        let label = next.label.clone();
        let access_key = next.access_key;
        let mut here = steps.to_vec();
        here.push(next);
        let icon = take(unsafe { cmd.GetIcon(&self.selection) });
        let mut rows = Vec::new();
        let action = if flags & ECF_HASSUBCOMMANDS.0 as u32 != 0 {
            let mut rule = false;
            for (index, child) in children(cmd).enumerate() {
                if !self.active() {
                    break;
                }
                let flags = unsafe { child.GetFlags() }.unwrap_or_default();
                if flags & ECF_ISSEPARATOR.0 as u32 != 0 {
                    rule = true;
                    continue;
                }
                if let Some(mut row) = self.read(class, &child, &here, index) {
                    row.separated =
                        !rows.is_empty() && (rule || flags & ECF_SEPARATORBEFORE.0 as u32 != 0);
                    rule = flags & ECF_SEPARATORAFTER.0 as u32 != 0;
                    rows.push(row);
                }
            }
            if rows.is_empty() {
                return None;
            }
            None
        } else {
            Some(Choice {
                class,
                paths: self.paths.clone(),
                steps: here.into(),
            })
        };
        Some(Entry {
            label,
            access_key,
            icon,
            action,
            enabled: state & ECS_DISABLED.0 as u32 == 0,
            children: rows,
            checked: (state & (ECS_CHECKBOX.0 | ECS_RADIOCHECK.0) as u32 != 0)
                .then_some(state & ECS_CHECKED.0 as u32 != 0),
            separated: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extension_labels_preserve_explicit_mnemonics_and_escaped_ampersands() {
        assert_eq!(
            title("Open in &Terminal\tCtrl+T"),
            Some(("Open in Terminal".into(), Some('T')))
        );
        assert_eq!(title("Fish && Chips"), Some(("Fish & Chips".into(), None)));
        assert_eq!(
            title("Edit in Notepad"),
            Some(("Edit in Notepad".into(), None))
        );
        assert_eq!(title("&"), None);
    }
    #[test]
    fn the_first_item_decides_which_programs_a_selection_has() {
        let mut catalog = Vec::new();
        scan(
            r#"<App xmlns:x="urn:desktop"><x:Extension Category="windows.fileExplorerContextMenus"><x:FileExplorerContextMenus>
        <x:ItemType Type="Directory"><x:Verb Id="folder" Clsid="01234567-0123-0123-0123-0123456789AB"/></x:ItemType>
        <x:ItemType Type=".png"><x:Verb Id="picture" Clsid="{01234567-0123-0123-0123-0123456789AB}"/></x:ItemType>
        <x:ItemType Type="*"><x:Verb Id="files" Clsid="ABCD4567-0123-0123-0123-0123456789AB"/></x:ItemType>
        </x:FileExplorerContextMenus></x:Extension></App>"#,
            None,
            &mut catalog,
        );
        assert_eq!(catalog.len(), 2);
        let mut target = Target::default();
        target.add(Path::new(r"C:\temp\ex.PnG"), false);
        assert!(target.matches(&catalog[0]) && target.matches(&catalog[1]));
        // A folder and a text file beside the picture change nothing, as in Explorer.
        target.add(Path::new(r"C:\temp"), true);
        target.add(Path::new(r"C:\temp\doc.txt"), false);
        assert!(target.matches(&catalog[0]) && target.matches(&catalog[1]));
        let mut folder = Target::default();
        folder.add(Path::new(r"C:\temp"), true);
        folder.add(Path::new(r"C:\temp\doc.txt"), false);
        assert!(folder.matches(&catalog[0]) && !folder.matches(&catalog[1]));
        let mut text = Target::default();
        text.add(Path::new(r"C:\temp\doc.txt"), false);
        text.add(Path::new(r"C:\temp\ex.png"), false);
        assert!(!text.matches(&catalog[0]) && text.matches(&catalog[1]));
        assert!(!Target::background(Path::new(r"C:\temp")).matches(&catalog[0]));
    }
    #[test]
    fn file_extensions_follow_the_application_name_instead_of_the_verb_id() {
        let mut catalog = Vec::new();
        scan(
            r#"<Applications>
            <Application Id="Viewer"><VisualElements DisplayName="Viewer"/>
            <Extension Category="windows.fileExplorerContextMenus"><ItemType Type=".png">
            <Verb Id="AEdit" Clsid="01234567-0123-0123-0123-0123456789AB"/>
            </ItemType></Extension></Application>
            <Application Id="Editor"><VisualElements DisplayName="editor"/>
            <Extension Category="windows.fileExplorerContextMenus"><ItemType Type="*">
            <Verb Id="ZEdit" Clsid="ABCD4567-0123-0123-0123-0123456789AB"/>
            </ItemType></Extension></Application>
        </Applications>"#,
            None,
            &mut catalog,
        );
        let mut file = Target::default();
        file.add(Path::new(r"C:\temp\a.png"), false);
        assert_eq!(
            file.ordered(&catalog, |_, _| false)[0].class,
            catalog[1].class
        );
    }

    #[test]
    fn direct_verbs_precede_appended_verbs_only_for_their_own_target() {
        let mut catalog = vec![];
        scan(
            r#"<App><Extension Category="windows.fileExplorerContextMenus">
        <ItemType Type="Directory">
        <Verb Id="000Archive" Clsid="01234567-0123-0123-0123-0123456789AB"/>
        <Verb Id="Work" Clsid="ABCD4567-0123-0123-0123-0123456789AB"/>
        </ItemType>
        <ItemType Type="*">
        <Verb Id="FileAction" Clsid="ABCD4567-0123-0123-0123-0123456789AB"/>
        <Verb Id="Edit" Clsid="01234567-0123-0123-0123-0123456789AB"/>
        </ItemType></Extension></App>"#,
            None,
            &mut catalog,
        );
        let direct = |kind: &str, name: &str| kind == "directory" && name == "work";
        let mut folder = Target::default();
        folder.add(Path::new(r"C:\test"), true);
        assert_eq!(folder.ordered(&catalog, direct)[0].class, catalog[1].class);
        assert_eq!(
            folder.ordered(&catalog, |_, _| false)[0].class,
            catalog[0].class
        );
        let mut file = Target::default();
        file.add(Path::new(r"C:\test\a.txt"), false);
        assert_eq!(file.ordered(&catalog, direct)[0].class, catalog[0].class);
    }
    #[test]
    #[ignore = "reads the Share with rows for RSEXPLORER_TEST_PICTURE without sharing anything"]
    fn inspect_share_targets() {
        let _apt = crate::shell::Apartment::ole().unwrap();
        let path = PathBuf::from(std::env::var_os("RSEXPLORER_TEST_PICTURE").unwrap());
        let active = Arc::new(());
        for entry in share_with(&[path], Arc::downgrade(&active)) {
            println!(
                "{} icon={:?} enabled={}",
                entry.label, entry.icon, entry.enabled
            );
        }
    }

    #[test]
    #[ignore = "inspects application extensions on this machine without invoking commands"]
    fn inspect_registration() {
        let _apt = crate::shell::Apartment::ole().unwrap();
        let cwd = std::env::current_dir().unwrap();
        let active = Arc::new(());
        for p in [cwd.clone(), cwd.join("Cargo.toml")] {
            let mut target = Target::default();
            target.add(&p, p == cwd);
            let array = super::super::items::array(&[p]).unwrap();
            let entries = target.list(Arc::downgrade(&active));
            for entry in entries {
                assert!(!entry.label.trim().is_empty());
                let first = entry.action.or_else(|| {
                    entry
                        .children
                        .into_iter()
                        .filter(|e| e.enabled)
                        .find_map(|e| e.action)
                });
                if let Some(mut action) = first.filter(|_| entry.enabled) {
                    assert!(action.resolve(&array).is_some(), "{}", entry.label);
                    Arc::make_mut(&mut action.steps)[0].label.push('_');
                    assert!(action.resolve(&array).is_none());
                }
            }
        }
    }
}
