//! What Windows knows of a file besides its name: the properties a word in a search is also
//! looked for in once "File contents" is on. They are the ones Windows marks as text for its
//! index, such as the type, the folder, the author and the title.
use super::shell_item;
use std::{cmp::Ordering, collections::HashMap, path::Path, sync::Mutex};
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        System::{
            Com::{CoTaskMemFree, StructuredStorage::*},
            Variant::{VT_BSTR, VT_EMPTY, VT_LPWSTR, VT_VECTOR},
        },
        UI::Shell::{
            IShellItem2,
            PropertiesSystem::{
                GPS_BESTEFFORT, IPropertyDescriptionSearchInfo, IPropertyStore,
                PDSIF_ININVERTEDINDEX, PSGetPropertyDescription, PSGetPropertyKeyFromName,
            },
        },
    },
    core::{HSTRING, Interface},
};

/// The property a name such as `System.Audio.SampleRate` stands for.
pub(crate) fn key(name: &str) -> Option<PROPERTYKEY> {
    let mut key = PROPERTYKEY::default();
    unsafe { PSGetPropertyKeyFromName(&HSTRING::from(name), &mut key) }.ok()?;
    Some(key)
}

fn store(path: &Path) -> Option<IPropertyStore> {
    let item: IShellItem2 = shell_item(path).ok()?.cast().ok()?;
    unsafe { item.GetPropertyStore(GPS_BESTEFFORT) }.ok()
}

/// How each value of a property compares with `other`. `None` if the file does not have it.
pub(crate) fn compare(
    path: &Path,
    key: &PROPERTYKEY,
    other: &PROPVARIANT,
) -> Option<Vec<Ordering>> {
    let value = unsafe { store(path)?.GetValue(key) }.ok()?;
    if value.vt() == VT_EMPTY {
        return None;
    }
    let count = unsafe { PropVariantGetElementCount(&value) }.max(1);
    let orders = (0..count).filter_map(|index| {
        let mut alike = PROPVARIANT::default();
        unsafe {
            let element = InitPropVariantFromPropVariantVectorElem(&value, index).ok()?;
            PropVariantChangeType(&mut alike, &element, PVCHF_DEFAULT, other.vt()).ok()?;
            Some(PropVariantCompareEx(&alike, other, PVCU_DEFAULT, PVCF_DEFAULT).cmp(&0))
        }
    });
    Some(orders.collect())
}

/// Whether `accepts` takes any of the texts of one property.
pub(crate) fn texts(
    path: &Path,
    key: &PROPERTYKEY,
    mut accepts: impl FnMut(&[u16]) -> bool,
) -> bool {
    store(path)
        .and_then(|store| unsafe { store.GetValue(key) }.ok())
        .is_some_and(|value| any_text(&value, &mut accepts))
}

/// Whether `accepts` takes any of the texts Windows has for the file.
pub(crate) fn any(path: &Path, mut accepts: impl FnMut(&[u16]) -> bool) -> bool {
    let Some(store) = store(path) else {
        return false;
    };
    let count = unsafe { store.GetCount() }.unwrap_or_default();
    (0..count).any(|index| {
        let mut key = PROPERTYKEY::default();
        if unsafe { store.GetAt(index, &mut key) }.is_err() || !is_text(key) {
            return false;
        }
        unsafe { store.GetValue(&key) }.is_ok_and(|value| any_text(&value, &mut accepts))
    })
}

fn any_text(value: &PROPVARIANT, accepts: &mut dyn FnMut(&[u16]) -> bool) -> bool {
    let kind = value.vt();
    if kind != VT_LPWSTR && kind != VT_BSTR && kind.0 != VT_VECTOR.0 | VT_LPWSTR.0 {
        return false;
    }
    let mut texts = std::ptr::null_mut();
    let mut count = 0;
    if unsafe { PropVariantToStringVectorAlloc(value, &mut texts, &mut count) }.is_err() {
        return false;
    }
    let mut accepted = false;
    for i in 0..count as usize {
        let text = unsafe { *texts.add(i) };
        accepted = accepted || accepts(unsafe { text.as_wide() });
        unsafe { CoTaskMemFree(Some(text.0.cast())) };
    }
    unsafe { CoTaskMemFree(Some(texts.cast())) };
    accepted
}

fn is_text(key: PROPERTYKEY) -> bool {
    static KNOWN: Mutex<Option<HashMap<(u128, u32), bool>>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    *known
        .get_or_insert_default()
        .entry((key.fmtid.to_u128(), key.pid))
        .or_insert_with(|| {
            let mut property: Option<IPropertyDescriptionSearchInfo> = None;
            let found = unsafe {
                PSGetPropertyDescription(
                    &key,
                    &IPropertyDescriptionSearchInfo::IID,
                    (&raw mut property).cast(),
                )
            };
            found.is_ok()
                && property
                    .and_then(|property| unsafe { property.GetSearchInfoFlags() }.ok())
                    .is_some_and(|flags| flags.0 & PDSIF_ININVERTEDINDEX.0 != 0)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_known_by_its_type_and_folder_but_not_its_dates() {
        let _apartment = crate::shell::Apartment::ole().unwrap();
        let scratch = crate::listing::zip::tests::Scratch::new("facts");
        let path = scratch.0.join("a name.txt");
        std::fs::write(&path, "words").unwrap();
        let has = |word: &str| any(&path, |text| String::from_utf16_lossy(text).contains(word));
        assert!(has("text/plain"));
        assert!(has("rsexplorer-facts"));
        assert!(!has(":"[..].repeat(3).as_str()));
    }
}
