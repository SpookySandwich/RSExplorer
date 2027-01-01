//! Additional columns offered by this installation of Windows. Only the
//! canonical names are persistent. COM objects stay in the caller's apartment.
use std::{
    path::Path,
    sync::{
        LazyLock, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        System::Com::{
            CoTaskMemFree,
            StructuredStorage::{
                PROPVARIANT, PropVariantClear, PropVariantToFileTime, PropVariantToInt64,
                PropVariantToUInt64,
            },
        },
        UI::Shell::{
            IShellItem2,
            PropertiesSystem::{
                GPS_BESTEFFORT, GPS_PREFERQUERYPROPERTIES, IPropertyDescription,
                IPropertyDescriptionList, IPropertyEnumType, IPropertyEnumTypeList, IPropertyStore,
                PDEF_COLUMN, PDFF_DEFAULT, PDGR_ALPHANUMERIC, PDGR_ENUMERATED, PDGR_SIZE,
                PSEnumeratePropertyDescriptions, PSFormatForDisplayAlloc,
                PSGetPropertyDescriptionByName, PSGetPropertyKeyFromName,
            },
        },
    },
    core::{Interface, PCWSTR, PWSTR, w},
};

pub(crate) fn key(name: PCWSTR) -> Option<PROPERTYKEY> {
    let mut key = PROPERTYKEY::default();
    unsafe { PSGetPropertyKeyFromName(name, &mut key) }.ok()?;
    Some(key)
}

/// The same status column appears in file listings, Quick access and Home.
pub(crate) static PROVIDER: LazyLock<Option<PROPERTYKEY>> =
    LazyLock::new(|| key(w!("System.StorageProviderState")));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DataType {
    Text,
    Date,
    Unsigned,
    Signed,
}

impl DataType {
    fn from_vt(vt: u16) -> Self {
        use windows::Win32::System::Variant::*;
        match VARENUM(vt) {
            VT_FILETIME | VT_DATE => Self::Date,
            VT_UI1 | VT_UI2 | VT_UI4 | VT_UINT | VT_UI8 => Self::Unsigned,
            VT_I1 | VT_I2 | VT_I4 | VT_INT | VT_I8 => Self::Signed,
            _ => Self::Text,
        }
    }
}

pub(crate) struct Column {
    pub name: String,
    pub label: String,
    pub key: PROPERTYKEY,
    pub characters: u16,
    pub data_type: DataType,
    pub descending: bool,
    pub right: bool,
    hide_label: bool,
}

pub(super) fn text(ptr: PWSTR) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let result = unsafe { ptr.to_string() }
        .ok()
        .filter(|s| !s.trim().is_empty());
    unsafe { CoTaskMemFree(Some(ptr.0.cast())) };
    result
}

/// Invoked only on the hover worker. Avoid following shortcut targets or
/// triggering a cloud recall. A slow folder tip asks Windows for the short
/// contents summary when the user has enabled it in Folder Options.
pub(crate) fn info_tip(path: &Path) -> Option<String> {
    use super::content;
    use windows::Win32::UI::Shell::{
        BHID_SFUIObject, IQueryInfo, QITIPF_DEFAULT, QITIPF_LINKNOTARGET, QITIPF_USESLOWTIP,
    };
    if !content::local_drive(path) {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !content::readable(&meta) || meta.is_file() && !content::preview_allowed(path) {
        return None;
    }
    let flags = if meta.is_dir() && crate::listing::explorer_switch("FolderContentsInfoTip", true) {
        QITIPF_USESLOWTIP
    } else if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("url"))
    {
        QITIPF_LINKNOTARGET
    } else {
        QITIPF_DEFAULT
    };
    let _apt = super::Apartment::initialize().ok()?;
    let item = super::shell_item(path).ok()?;
    let info: IQueryInfo = unsafe { item.BindToHandler(None, &BHID_SFUIObject) }.ok()?;
    text(unsafe { info.GetInfoTip(flags) }.ok()?)
}

fn describe(item: IPropertyDescription) -> Option<Column> {
    let mut key = PROPERTYKEY::default();
    let (name, label, chars) = unsafe {
        item.GetPropertyKey(&mut key).ok()?;
        (
            text(item.GetCanonicalName().ok()?)?,
            text(item.GetDisplayName().ok()?)?,
            item.GetDefaultColumnWidth().unwrap_or(18),
        )
    };
    if name.contains(['|', ':', '\r', '\n']) || name.len() > 255 {
        return None;
    }
    use windows::Win32::UI::Shell::PropertiesSystem::{
        PDVF_HIDELABEL, PDVF_RIGHTALIGN, PDVF_SORTDESCENDING,
    };
    let flags = unsafe { item.GetViewFlags() }.unwrap_or_default();
    let data_type = DataType::from_vt(unsafe { item.GetPropertyType() }.unwrap_or_default());
    Some(Column {
        name,
        label,
        key,
        characters: chars.clamp(4, 56) as u16,
        data_type,
        descending: flags.contains(PDVF_SORTDESCENDING),
        right: flags.contains(PDVF_RIGHTALIGN),
        hide_label: flags.contains(PDVF_HIDELABEL),
    })
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Layout {
    Browse,
    Search,
    Tiles,
}

/// Content lists include the name in their first slot. TileInfo is the
/// list of secondary fields only. Keep placeholders in their native order.
pub(crate) struct ContentColumns {
    key: PROPERTYKEY,
    offset: u32,
    _apartment: super::Apartment,
}
pub(crate) type Template = [Option<Column>; 5];
impl ContentColumns {
    pub(crate) fn new(layout: Layout) -> Option<Self> {
        let apartment = super::Apartment::initialize().ok()?;
        let name = match layout {
            Layout::Search => w!("System.PropList.ContentViewModeForSearch"),
            Layout::Browse => w!("System.PropList.ContentViewModeForBrowse"),
            Layout::Tiles => w!("System.PropList.TileInfo"),
        };
        Some(Self {
            key: key(name)?,
            offset: u32::from(layout != Layout::Tiles),
            _apartment: apartment,
        })
    }
    pub(crate) fn template(&self, item: &IShellItem2) -> Option<Template> {
        let list: IPropertyDescriptionList =
            unsafe { item.GetPropertyDescriptionList(&self.key) }.ok()?;
        let count = unsafe { list.GetCount() }.ok()?;
        if count == 0 {
            return None;
        }
        Some(std::array::from_fn(|i| {
            let slot = i as u32 + self.offset;
            if slot >= count {
                return None;
            }
            let item: IPropertyDescription = unsafe { list.GetAt(slot) }.ok()?;
            let mut column = describe(item)?;
            if column.hide_label {
                column.label.clear();
            }
            (!matches!(
                column.name.as_str(),
                "System.LayoutPattern.PlaceHolder"
                    | "System.Search.QueryFocusedSummaryWithFallback"
            ))
            .then_some(column)
        }))
    }
}

fn enumerate() -> Option<Vec<Column>> {
    let _apt = super::Apartment::initialize().ok()?;
    let list = unsafe {
        let mut raw = std::ptr::null_mut();
        PSEnumeratePropertyDescriptions(PDEF_COLUMN, &IPropertyDescriptionList::IID, &mut raw)
            .ok()?;
        if raw.is_null() {
            return None;
        }
        IPropertyDescriptionList::from_raw(raw)
    };
    let count = unsafe { list.GetCount() }.ok()?;
    let mut result = (0..count.min(u16::MAX as u32))
        .filter_map(|i| {
            let column = describe(unsafe { list.GetAt(i) }.ok()?)?;
            // Built-in columns use the directory record or a special renderer.
            (column.name != LOCATION
                && crate::listing::SortColumn::ALL
                    .iter()
                    .all(|field| field.canonical() != column.name))
            .then_some(column)
        })
        .collect::<Vec<_>>();
    result.sort_by_cached_key(|c| c.label.to_lowercase());
    // Windows leaves these out of its list of columns.
    let special = OF_ONE_FOLDER.into_iter();
    result.extend(special.filter_map(|name| describe(description(name)?)));
    Some(result)
}

/// Every folder offers some details that Windows leaves out of its list of columns, such as
/// Perceived type and File version.
fn enumerate_more() -> Option<Vec<Column>> {
    let _apt = super::Apartment::initialize().ok()?;
    let windows = std::env::var_os("SystemRoot")?;
    let folder = super::folder::bind(&windows, "a folder's details").ok()?;
    let known: std::collections::HashSet<_> = columns()
        .iter()
        .map(|column| column.name.as_str())
        .collect();
    let builtin = |name: &str| {
        name != AVAILABILITY
            && crate::listing::SortColumn::ALL
                .iter()
                .any(|field| field.canonical() == name)
    };
    Some(
        super::columns::all(&folder)
            .into_iter()
            .filter_map(|column| {
                let name = column.name.filter(|name| {
                    !column.label.is_empty() && !known.contains(name.as_str()) && !builtin(name)
                })?;
                let name = windows::core::HSTRING::from(name);
                let described = describe(description(PCWSTR(name.as_ptr()))?)?;
                Some(Column {
                    label: column.label,
                    ..described
                })
            })
            .collect(),
    )
}

fn description(name: PCWSTR) -> Option<IPropertyDescription> {
    let mut raw = std::ptr::null_mut();
    unsafe {
        PSGetPropertyDescriptionByName(name, &IPropertyDescription::IID, &mut raw).ok()?;
        (!raw.is_null()).then(|| IPropertyDescription::from_raw(raw))
    }
}

/// Which of a library's folders something is in.
pub(crate) const LOCATION: &str = "System.ItemSearchLocation";

const OF_ONE_FOLDER: [PCWSTR; 6] = [
    w!("System.ItemSearchLocation"),
    w!("System.ZipFolder.CompressedSize"),
    w!("System.ZipFolder.Encrypted"),
    w!("System.ZipFolder.Method"),
    w!("System.ZipFolder.Ratio"),
    w!("System.ZipFolder.CRC32"),
];

/// What Windows sorts by where two items have the same value of a property, and whether each
/// starts descending: a type goes on to the name, an author to the newest. An answer is kept, so
/// that one call that fails cannot make two sorts in a row differ.
pub(crate) fn tie_breakers(property: &str) -> Vec<(String, bool)> {
    use std::{collections::BTreeMap, sync::Mutex};
    static KEPT: Mutex<BTreeMap<String, Vec<(String, bool)>>> = Mutex::new(BTreeMap::new());
    let kept = || KEPT.lock().unwrap_or_else(|error| error.into_inner());
    let known = kept().get(property).cloned();
    if let Some(rules) = known {
        return rules;
    }
    for _ in 0..2 {
        match read_tie_breakers(property) {
            Ok(rules) => {
                kept().insert(property.to_owned(), rules.clone());
                return rules;
            }
            Err(error) => crate::log::line(format_args!(
                "Could not read the tie breakers of {property}: {error}"
            )),
        }
    }
    Vec::new()
}

fn read_tie_breakers(property: &str) -> Result<Vec<(String, bool)>, String> {
    use windows::Win32::UI::Shell::PropertiesSystem::{
        IPropertyDescriptionAliasInfo, PDVF_SORTDESCENDING,
    };
    let _apartment = super::Apartment::initialize()?;
    let read = || -> windows::core::Result<Vec<(String, bool)>> {
        unsafe {
            let mut raw = std::ptr::null_mut();
            PSGetPropertyDescriptionByName(
                &windows::core::HSTRING::from(property),
                &IPropertyDescriptionAliasInfo::IID,
                &mut raw,
            )?;
            let info = IPropertyDescriptionAliasInfo::from_raw(raw);
            let list: IPropertyDescriptionList = info.GetAdditionalSortByAliases()?;
            let mut found = Vec::new();
            for index in 0..list.GetCount()? {
                let item: IPropertyDescription = list.GetAt(index)?;
                let descending = item
                    .GetViewFlags()
                    .is_ok_and(|flags| flags.contains(PDVF_SORTDESCENDING));
                let name = text(item.GetCanonicalName()?).unwrap_or_default();
                found.push((name, descending));
            }
            Ok(found)
        }
    };
    read().map_err(|error| error.to_string())
}
/// How Windows puts the values of a property into groups.
pub(crate) enum Range {
    /// Each value has a group of its own.
    Each,
    /// By the letter a text starts with.
    Letters,
    Size,
    /// By the names Windows has for parts of the scale, such as "Short (1 - 5 mins)".
    Named(Names),
}

pub(crate) struct Names {
    list: IPropertyEnumTypeList,
    labels: Vec<&'static str>,
}

impl Names {
    pub fn find(&self, store: &IPropertyStore, key: &PROPERTYKEY) -> Option<(u8, &'static str)> {
        let value = Value::read(store, key)?;
        let index = unsafe { self.list.FindMatchingIndex(&value.0) }.ok()?;
        let label = self.labels.get(index as usize).copied()?;
        (!label.is_empty()).then_some((index.min(250) as u8, label))
    }
}

/// A label of Windows' schema, which has few of them and keeps them as long as it runs.
fn lasting(label: String) -> &'static str {
    static LABELS: LazyLock<std::sync::Mutex<std::collections::HashSet<&'static str>>> =
        LazyLock::new(Default::default);
    let mut labels = LABELS.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(known) = labels.get(label.as_str()) {
        return known;
    }
    let label: &'static str = Box::leak(label.into_boxed_str());
    labels.insert(label);
    label
}

/// The caller keeps its apartment open for as long as it uses this.
pub(crate) fn range(property: &str) -> Range {
    let read = || unsafe {
        let mut raw = std::ptr::null_mut();
        let name = windows::core::HSTRING::from(property);
        PSGetPropertyDescriptionByName(&name, &IPropertyDescription::IID, &mut raw).ok()?;
        if raw.is_null() {
            return None;
        }
        let description = IPropertyDescription::from_raw(raw);
        Some(match description.GetGroupingRange().ok()? {
            PDGR_ALPHANUMERIC => Range::Letters,
            PDGR_SIZE => Range::Size,
            PDGR_ENUMERATED => {
                let list: IPropertyEnumTypeList = description.GetEnumTypeList().ok()?;
                let labels = (0..list.GetCount().ok()?)
                    .map(|index| {
                        let item: IPropertyEnumType = list.GetAt(index).ok()?;
                        text(item.GetDisplayText().ok()?).map(lasting)
                    })
                    .map(Option::unwrap_or_default)
                    .collect();
                Range::Named(Names { list, labels })
            }
            _ => Range::Each,
        })
    };
    read().unwrap_or(Range::Each)
}

/// What a sync provider says of an item. The Status column shows it as a picture. As words it is a
/// detail of its own.
pub(crate) const AVAILABILITY: &str = "System.StorageProviderState";

fn columns() -> &'static [Column] {
    static COLUMNS: OnceLock<Vec<Column>> = OnceLock::new();
    COLUMNS.get_or_init(|| enumerate().unwrap_or_default())
}

/// Opening a folder for these takes a while. Do it once somebody means one of them.
fn more() -> &'static [Column] {
    static MORE: OnceLock<Vec<Column>> = OnceLock::new();
    MORE.get_or_init(|| enumerate_more().unwrap_or_default())
}

pub(crate) fn column(index: u16) -> Option<&'static Column> {
    let (index, first) = (usize::from(index), columns());
    first
        .get(index)
        .or_else(|| more().get(index.checked_sub(first.len())?))
}

/// The number `column` knows a property by.
pub(crate) fn find(name: &str) -> Option<u16> {
    let at = |list: &[Column]| list.iter().position(|column| column.name == name);
    let index = at(columns()).or_else(|| Some(columns().len() + at(more())?))?;
    u16::try_from(index).ok()
}

/// The formatted label may have units, stars or a localized date. Do
/// all ordering on the property's value, without retaining COM objects
/// for each row of a potentially very large listing.
struct Value(PROPVARIANT);
impl Drop for Value {
    fn drop(&mut self) {
        unsafe {
            let _ = PropVariantClear(&mut self.0);
        }
    }
}
impl Value {
    fn read(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<Self> {
        use windows::Win32::System::Variant::{VT_EMPTY, VT_NULL};
        let value = Self(unsafe { store.GetValue(key) }.ok()?);
        let vt = unsafe { value.0.Anonymous.Anonymous.vt };
        (!matches!(vt, VT_EMPTY | VT_NULL)).then_some(value)
    }
}

pub(crate) fn formatted(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    let value = Value::read(store, key)?;
    regional_date(&value.0)
        .or_else(|| text(unsafe { PSFormatForDisplayAlloc(key, &value.0, PDFF_DEFAULT) }.ok()?))
}

/// Windows writes dates as the user's region does. This is a date as another language asked for
/// writes it, and nothing where none was.
pub(super) fn regional_date(value: &PROPVARIANT) -> Option<String> {
    use windows::Win32::System::Variant::{PSTF_UTC, VT_FILETIME};
    crate::locale::region()?;
    let time = (unsafe { value.Anonymous.Anonymous.vt } == VT_FILETIME)
        .then(|| unsafe { PropVariantToFileTime(value, PSTF_UTC) }.ok())??;
    crate::details::format_date(super::folder::time(time)?)
}
pub(crate) fn date(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<SystemTime> {
    use windows::Win32::System::Variant::PSTF_UTC;
    let value = Value::read(store, key)?;
    super::folder::time(unsafe { PropVariantToFileTime(&value.0, PSTF_UTC) }.ok()?)
}
pub(crate) fn number(store: &IPropertyStore, key: &PROPERTYKEY, ty: DataType) -> Option<i128> {
    let value = Value::read(store, key)?;
    match ty {
        DataType::Unsigned => unsafe { PropVariantToUInt64(&value.0) }
            .ok()
            .map(i128::from),
        DataType::Signed => unsafe { PropVariantToInt64(&value.0) }.ok().map(i128::from),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Detail {
    pub label: String,
    pub value: String,
}

/// What the pane has in a place of its own, and what File Explorer leaves out of it.
fn beside_the_list(property: &str) -> bool {
    matches!(
        property,
        "System.Size"
            | "System.DateModified"
            | "System.DateCreated"
            | "System.Attributes"
            | "System.ComputerName"
            | "System.File.Owner"
            | "System.OfflineAvailability"
            | "System.OfflineStatus"
            | "System.SharedWith"
            | "System.StorageProviderState"
    )
}

/// The Shell associates a preview property list with each file type, and File Explorer keeps its
/// order. The primary rows are already available from the listing. Read the remaining document,
/// picture and media fields from one local property store. A downloaded file has them as well.
pub(crate) fn details(path: &Path, cancel: &AtomicBool) -> Option<Vec<Detail>> {
    use super::content;
    if cancel.load(Ordering::Relaxed) || !content::local_drive(path) {
        return None;
    }
    let metadata = std::fs::symlink_metadata(path).ok()?;
    // A disk has how full it is.
    let disk = path.parent().is_none();
    if !disk && !metadata.is_file() || !content::readable(&metadata) {
        return None;
    }
    let _apartment = super::Apartment::initialize().ok()?;
    let item: IShellItem2 = super::shell_item(path).ok()?.cast().ok()?;
    let key = key(w!("System.PropList.PreviewDetails"))?;
    let list: IPropertyDescriptionList = unsafe { item.GetPropertyDescriptionList(&key) }.ok()?;
    let count = unsafe { list.GetCount() }.ok()?.min(128);
    let store: IPropertyStore =
        unsafe { item.GetPropertyStore(GPS_BESTEFFORT | GPS_PREFERQUERYPROPERTIES) }.ok()?;
    let mut fields = Vec::new();
    for index in 0..count {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Some(column) = unsafe { list.GetAt(index) }.ok().and_then(describe) else {
            continue;
        };
        if !disk && beside_the_list(&column.name) {
            continue;
        }
        let Some(value) = formatted(&store, &column.key) else {
            continue;
        };
        if column.name == "System.Rating"
            && unsafe { item.GetUInt32(&column.key) }.unwrap_or_default() == 0
        {
            continue;
        }
        let mut value = value.lines().next().unwrap_or_default().trim().to_string();
        if value.is_empty() {
            continue;
        }
        if value.len() > 1024 {
            value.truncate(value.floor_char_boundary(1024));
            value.push('…');
        }
        fields.push(Detail {
            label: column.label,
            value,
        });
    }
    Some(fields)
}
#[cfg(test)]
mod tests {
    #[test]
    fn the_details_pane_keeps_the_order_of_windows() {
        let picture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(r"gpui-fast\crates\gpui\examples\image\app-icon.png");
        let fields = super::details(&picture, &Default::default()).unwrap();
        assert!(fields.iter().any(|field| field.value.contains(" x ")));
        assert!(!super::beside_the_list("System.Link.TargetUrl"));
        assert!(super::beside_the_list("System.DateModified"));
    }
    #[test]
    fn shell_offers_named_columns() {
        let now = std::time::Instant::now();
        let fields = super::columns();
        eprintln!("{} property columns in {:?}", fields.len(), now.elapsed());
        assert!(fields.iter().all(|field| !field.label.is_empty()));
        assert!(fields.iter().any(|field| field.name == "System.Rating"));
        assert!(
            !fields
                .iter()
                .any(|field| field.name == "System.ItemNameDisplay")
        );
        eprintln!(
            "{:?}",
            fields
                .iter()
                .take(8)
                .map(|c| (&c.name, &c.label))
                .collect::<Vec<_>>()
        );
    }
}
