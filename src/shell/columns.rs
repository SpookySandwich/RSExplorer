//! A Shell folder that is not a directory names its own columns: what they are called, how wide
//! they start, which of them it shows and which it only offers. A compressed folder has Ratio,
//! Network has Workgroup. Ask the folder, so that every place has the columns Explorer gives it,
//! in the language of Windows.
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        System::Com::{CoTaskMemFree, StructuredStorage::PropVariantClear},
        UI::Shell::{
            Common::{SHELLDETAILS, STRRET},
            IShellFolder, IShellFolder2, IShellItem2,
            PropertiesSystem::{
                PDFF_ALWAYSKB, PDFF_DEFAULT, PROPDESC_FORMAT_FLAGS, PSFormatForDisplayAlloc,
                PSGetNameFromPropertyKey,
            },
            StrRetToStrW,
        },
    },
    core::{Interface, PWSTR},
};

/// SHCOLSTATEF, which the bindings leave out.
const ON_BY_DEFAULT: u32 = 0x10;
const SECONDARY: u32 = 0x80;
const HIDDEN: u32 = 0x100;
/// LVCFMT_RIGHT
const RIGHT: i32 = 1;
/// More than any folder of Windows has. A folder without an end must not hang the listing.
const MOST: u32 = 1024;

#[derive(Clone, Debug)]
pub(crate) struct Column {
    pub key: PROPERTYKEY,
    /// The property's name, such as System.Size. A few old folders have columns without one.
    pub name: Option<String>,
    pub label: String,
    pub characters: u16,
    pub right: bool,
    pub shown: bool,
    /// In the menus. The folder keeps the others for the More... dialog.
    pub offered: bool,
}

/// Every column the folder has in its menus, in its own order.
pub(crate) fn offered(folder: &IShellFolder) -> Vec<Column> {
    let mut columns = all(folder);
    columns.retain(|column| column.offered);
    columns
}

/// Every column the folder can show, in its own order.
pub(crate) fn all(folder: &IShellFolder) -> Vec<Column> {
    let Ok(folder) = folder.cast::<IShellFolder2>() else {
        return Vec::new();
    };
    (0..MOST)
        .map_while(|index| {
            let mut details = SHELLDETAILS::default();
            unsafe { folder.GetDetailsOf(std::ptr::null(), index, &mut details) }.ok()?;
            Some((index, details))
        })
        .filter_map(|(index, details)| {
            // An old folder, such as a cabinet, has no states and shows all it has.
            let state = unsafe { folder.GetDefaultColumnState(index) }
                .map_or(ON_BY_DEFAULT, |state| state.0 as u32);
            let label = text(details.str).unwrap_or_default();
            if state & HIDDEN != 0 {
                return None;
            }
            let mut key = PROPERTYKEY::default();
            unsafe { folder.MapColumnToSCID(index, &mut key) }.ok()?;
            Some(Column {
                key,
                name: name(&key),
                label,
                characters: (details.cxChar.max(4) as u16).min(128),
                right: details.fmt == RIGHT,
                shown: state & ON_BY_DEFAULT != 0,
                offered: state & SECONDARY == 0,
            })
        })
        .collect()
}

fn name(key: &PROPERTYKEY) -> Option<String> {
    let value = unsafe { PSGetNameFromPropertyKey(key) }.ok()?;
    let name = unsafe { value.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    name
}

fn text(mut value: STRRET) -> Option<String> {
    let mut text = PWSTR::null();
    let result = unsafe { StrRetToStrW(&mut value, None, &mut text) };
    let string = (result.is_ok() && !text.is_null())
        .then(|| String::from_utf16_lossy(unsafe { text.as_wide() }));
    unsafe { CoTaskMemFree(Some(text.0.cast())) };
    string.filter(|text| !text.is_empty())
}

/// What an item has in a column: the words Explorer shows, with sizes in whole kilobytes, and the number behind them if there
/// is one, as "96%" and "100%" do not sort as words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Value {
    pub text: Box<str>,
    pub number: Option<u64>,
}

impl Column {
    /// What a list of files has in this column, with sizes in whole kilobytes.
    pub(crate) fn value(&self, item: &IShellItem2) -> Option<Value> {
        self.read(item, PDFF_ALWAYSKB)
    }
    /// The same with sizes in the unit that suits each, as drives have them.
    pub(crate) fn words(&self, item: &IShellItem2) -> Option<Value> {
        self.read(item, PDFF_DEFAULT)
    }
    fn read(&self, item: &IShellItem2, format: PROPDESC_FORMAT_FLAGS) -> Option<Value> {
        let mut value = unsafe { item.GetProperty(&self.key) }.ok()?;
        let vt = unsafe { value.Anonymous.Anonymous.vt };
        let shown = super::properties::regional_date(&value).or_else(|| {
            (vt.0 != 0)
                .then(|| unsafe { PSFormatForDisplayAlloc(&self.key, &value, format) }.ok())
                .flatten()
                .and_then(super::properties::text)
        });
        use windows::Win32::System::{
            Com::StructuredStorage::{PropVariantToFileTime, PropVariantToUInt64},
            Variant::{PSTF_UTC, VT_FILETIME, VT_UI1, VT_UI2, VT_UI4, VT_UI8},
        };
        let number = matches!(vt, VT_UI1 | VT_UI2 | VT_UI4 | VT_UI8)
            .then(|| unsafe { PropVariantToUInt64(&value) }.ok())
            .flatten()
            .or_else(|| {
                // A date sorts by the moment it is.
                let time = (vt == VT_FILETIME)
                    .then(|| unsafe { PropVariantToFileTime(&value, PSTF_UTC) }.ok())??;
                Some(u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime))
            });
        unsafe {
            let _ = PropVariantClear(&mut value);
        }
        Some(Value {
            // Windows wraps numbers in marks for right-to-left text, which would be measured.
            text: shown?.replace(['\u{200E}', '\u{200F}'], "").into(),
            number,
        })
    }
}
