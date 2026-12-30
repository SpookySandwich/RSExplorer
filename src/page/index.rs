//! A read-only Windows Search cursor for Gallery and indexed location searches.
//! Query only file scopes and project native metadata in batches. The provider and
//! all row handles live on the worker's STA. No live file streams or property
//! handlers are opened to collect timestamps, dimensions or byte counts.

use crate::shell::windows_error;
use std::{
    ffi::OsString,
    mem::{offset_of, size_of},
    os::windows::ffi::OsStringExt,
    path::{Component, Path, PathBuf, Prefix},
    ptr,
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};
use windows::Win32::Foundation::{ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED};

use windows::{
    Win32::{
        Foundation::FILETIME,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
            Search::{
                DBACCESSOR_ROWDATA, DBBINDING, DBMEMOWNER_CLIENTOWNED, DBPARAMIO_NOTPARAM,
                DBPART_LENGTH, DBPART_STATUS, DBPART_VALUE, DBSTATUS_S_OK, DBTYPE_FILETIME,
                DBTYPE_UI4, DBTYPE_UI8, DBTYPE_WSTR, HACCESSOR, IAccessor, ICommandText,
                IDBCreateCommand, IDBCreateSession, IDBInitialize, IDataInitialize, IRowset,
                MSDAINITIALIZE,
            },
        },
    },
    core::{GUID, Interface, PCWSTR, w},
};

#[derive(Debug, Clone, Copy)]
pub(crate) struct Query<'a> {
    /// An empty slice means all local indexed files, never email or other protocols.
    pub roots: &'a [PathBuf],
    pub media: bool,
    pub subfolders: bool,
    pub name: Option<&'a str>,
    pub contents: Option<&'a str>,
    pub advanced: Option<&'a str>,
}

impl Default for Query<'_> {
    fn default() -> Self {
        Self {
            roots: &[],
            media: false,
            subfolders: true,
            name: None,
            contents: None,
            advanced: None,
        }
    }
}

pub(crate) struct Row {
    pub path: PathBuf,
    pub attributes: u32,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    /// What Windows calls Date: when it was taken, or else changed.
    pub dated: Option<SystemTime>,
    pub dimensions: Option<(u32, u32)>,
    pub frame: Option<(u32, u32)>,
    pub duration: Option<u32>,
}

/// Whether Windows keeps an index of this folder.
pub(crate) fn includes(folder: &Path) -> bool {
    use windows::Win32::System::{
        Com::CLSCTX_LOCAL_SERVER,
        Search::{CSearchManager, ISearchManager},
    };
    let Some(path) = folder.to_str().filter(|_| scope(folder, true).is_ok()) else {
        return false;
    };
    let url = format!("file:///{}\\", path.trim_end_matches('\\'));
    let ask = || unsafe {
        let _apartment = crate::shell::Apartment::initialize().ok()?;
        let manager: ISearchManager =
            CoCreateInstance(&CSearchManager, None, CLSCTX_LOCAL_SERVER).ok()?;
        let catalog = manager.GetCatalog(w!("SystemIndex")).ok()?;
        let rules = catalog.GetCrawlScopeManager().ok()?;
        rules
            .IncludedInCrawlScope(&windows::core::HSTRING::from(url))
            .ok()
    };
    ask().is_some_and(|included| included.as_bool())
}

fn literal(value: &str) -> Result<String, String> {
    if value.contains('\0') {
        return Err(windows_error(
            ERROR_INVALID_PARAMETER,
            "Search text contains a null character",
        ));
    }
    Ok(value.replace('\'', "''"))
}

fn scope(root: &Path, subfolders: bool) -> Result<String, String> {
    let local = matches!(root.components().next(),Some(Component::Prefix(prefix))
        if matches!(prefix.kind(),Prefix::Disk(_)));
    if !local || !root.is_absolute() {
        return Err(windows_error(
            ERROR_NOT_SUPPORTED,
            "This location is outside the local file index",
        ));
    }
    let Some(path) = root.to_str() else {
        return Err(windows_error(
            ERROR_NOT_SUPPORTED,
            "This path cannot be represented by the index",
        ));
    };
    let scope = if subfolders { "SCOPE" } else { "DIRECTORY" };
    Ok(format!(
        "{scope}='file:{}'",
        literal(path)?.replace('\\', "/")
    ))
}

impl Query<'_> {
    fn statement(self) -> Result<String, String> {
        let mut filters = Vec::new();
        if self.roots.is_empty() {
            filters.push("SCOPE='file:'".to_owned());
        } else {
            let scopes = self
                .roots
                .iter()
                .map(|path| scope(path, self.subfolders))
                .collect::<Result<Vec<_>, _>>()?;
            filters.push(format!("({})", scopes.join(" OR ")));
        }
        if self.media {
            filters.push("(System.Kind='picture' OR System.Kind='video')".to_owned());
        }
        let mut columns =
            "System.ItemPathDisplay,System.FileAttributes,System.Size,System.DateModified"
                .to_owned();
        if self.media {
            columns.push_str(",System.ItemDate,System.Image.HorizontalSize,System.Image.VerticalSize,System.Video.FrameWidth,System.Video.FrameHeight,System.Media.Duration");
        }
        if let Some(advanced) = self.advanced {
            let content = match (self.name.is_some(), self.contents.is_some()) {
                (true, true) => Some("System.FileName,System.Search.Contents"),
                (false, true) => Some("System.Search.Contents"),
                (true, false) => Some("System.FileName"),
                // Everything that is indexed of a file.
                (false, false) => None,
            };
            return crate::shell::query::statement(
                advanced,
                &columns,
                &filters.join(" AND "),
                content,
            );
        }
        let mut text = Vec::new();
        if let Some(name) = self.name.filter(|value| !value.is_empty()) {
            let pattern = literal(name)?
                .replace('[', "[[]")
                .replace('%', "[%]")
                .replace('_', "[_]");
            text.push(format!("System.FileName LIKE '%{pattern}%'"));
        }
        if let Some(contents) = self.contents.filter(|value| !value.is_empty()) {
            text.push(format!(
                "FREETEXT(System.Search.Contents, '{}')",
                literal(contents)?
            ));
        }
        if !text.is_empty() {
            filters.push(format!("({})", text.join(" OR ")));
        }
        let order = if self.media && !self.roots.is_empty() && text.is_empty() {
            " ORDER BY System.ItemDate DESC"
        } else {
            ""
        };
        Ok(format!(
            "SELECT {columns} FROM SYSTEMINDEX WHERE {}{order}",
            filters.join(" AND ")
        ))
    }
}

pub(crate) fn query(
    query: Query<'_>,
    cancel: &AtomicBool,
    mut visit: impl FnMut(Row) -> bool,
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    let _apartment = crate::shell::Apartment::ole()?;
    let statement = query.statement()?;
    read(&statement, query.media, cancel, &mut visit)
        .map_err(|error| crate::shell::failed("The Windows Search index is unavailable", error))
}

// DBGUID_DEFAULT from the Windows SDK oledb.h. The Windows Search provider chooses
// its native SQL dialect for this GUID.
const DIALECT: GUID = GUID::from_u128(0xc8b521fb_5cf3_11ce_ade5_00aa0044773d);
const BATCH: usize = 128;
const MAX_PATH_UNITS: usize = 32768;
const MAX_COLUMNS: usize = 10;

struct Database(IDBInitialize);

impl Drop for Database {
    fn drop(&mut self) {
        let _ = unsafe { self.0.Uninitialize() };
    }
}

struct Accessor {
    access: IAccessor,
    handle: HACCESSOR,
}

impl Drop for Accessor {
    fn drop(&mut self) {
        let _ = unsafe { self.access.ReleaseAccessor(self.handle, None) };
    }
}

/// A rowset allocates its handle array using the COM task allocator. Even when a
/// callback stops in mid-batch, all acquired handles must be returned before freeing it.
struct Batch<'a> {
    rows: &'a IRowset,
    ids: *mut usize,
    count: usize,
}

impl Drop for Batch<'_> {
    fn drop(&mut self) {
        if self.ids.is_null() {
            return;
        }
        unsafe {
            if self.count != 0 {
                let _ = self.rows.ReleaseRows(
                    self.count,
                    self.ids,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                );
            }
            CoTaskMemFree(Some(self.ids.cast()));
        }
    }
}

fn read(
    sql: &str,
    media: bool,
    cancel: &AtomicBool,
    visit: &mut impl FnMut(Row) -> bool,
) -> windows::core::Result<()> {
    let sql = sql.encode_utf16().chain([0]).collect::<Vec<_>>();
    // No external SQL enters this function. Only Query's file scopes, media predicate
    // and escaped text operands can vary. Use the system's local read-only provider.
    let init: IDataInitialize =
        unsafe { CoCreateInstance(&MSDAINITIALIZE, None, CLSCTX_INPROC_SERVER) }?;
    let mut source = None;
    unsafe {
        init.GetDataSource(
            None,
            CLSCTX_INPROC_SERVER.0,
            w!("Provider=Search.CollatorDSO.1;Extended Properties='Application=Windows';"),
            &IDBInitialize::IID,
            &mut source,
        )?;
    }
    let empty = || windows::core::Error::from_hresult(windows::Win32::Foundation::E_POINTER);
    let db: IDBInitialize = source.ok_or_else(empty)?.cast()?;
    unsafe {
        db.Initialize()?;
    }
    let db = Database(db);
    let session: IDBCreateCommand = unsafe {
        db.0.cast::<IDBCreateSession>()?
            .CreateSession(None, &IDBCreateCommand::IID)
    }?
    .cast()?;
    let command: ICommandText =
        unsafe { session.CreateCommand(None, &ICommandText::IID) }?.cast()?;
    let mut result = None;
    unsafe {
        command.SetCommandText(&DIALECT, PCWSTR(sql.as_ptr()))?;
        command.Execute(None, &IRowset::IID, None, None, Some(&mut result))?;
    }
    let rows: IRowset = result.ok_or_else(empty)?.cast()?;
    let bindings = bindings();
    let access: IAccessor = rows.cast()?;
    let mut handle = HACCESSOR::default();
    unsafe {
        access.CreateAccessor(
            DBACCESSOR_ROWDATA.0 as u32,
            if media { MAX_COLUMNS } else { 4 },
            bindings.as_ptr(),
            size_of::<Data>(),
            &mut handle,
            None,
        )?;
    }
    let access = Accessor { access, handle };
    // All fields are integers and FILETIMEs. Reuse one caller-owned buffer for every
    // row, checking each column's DBSTATUS before consulting its corresponding value.
    let mut data: Box<Data> = Box::new(unsafe { std::mem::zeroed() });
    while !cancel.load(Ordering::Relaxed) {
        let mut ptrs = [ptr::null_mut(); BATCH];
        let mut count = 0;
        // The binding derives cRows from this slice's length. OLE DB writes the one
        // pointer to its allocated array in the first slot (HROW **prghRows).
        unsafe {
            rows.GetNextRows(0, 0, &mut count, &mut ptrs)?;
        }
        let batch = Batch {
            rows: &rows,
            ids: ptrs[0],
            count,
        };
        if count == 0 {
            break;
        }
        if batch.ids.is_null() || count > BATCH {
            return Err(empty());
        }
        for &id in unsafe { std::slice::from_raw_parts(batch.ids, count) } {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            data.status.fill(u32::MAX);
            unsafe {
                rows.GetData(id, access.handle, ptr::from_mut(&mut *data).cast())?;
            }
            if let Some(row) = data.value()
                && !visit(row)
            {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[repr(C)]
struct Data {
    path: [u16; MAX_PATH_UNITS],
    attributes: u32,
    size: u64,
    modified: FILETIME,
    dated: FILETIME,
    width: u32,
    height: u32,
    frame_width: u32,
    frame_height: u32,
    duration: u64,
    status: [u32; MAX_COLUMNS],
    lengths: [usize; MAX_COLUMNS],
}

fn bindings() -> [DBBINDING; MAX_COLUMNS] {
    let fields = [
        (offset_of!(Data, path), MAX_PATH_UNITS * 2, DBTYPE_WSTR.0),
        (offset_of!(Data, attributes), 4, DBTYPE_UI4.0),
        (offset_of!(Data, size), 8, DBTYPE_UI8.0),
        (offset_of!(Data, modified), 8, DBTYPE_FILETIME.0),
        (offset_of!(Data, dated), 8, DBTYPE_FILETIME.0),
        (offset_of!(Data, width), 4, DBTYPE_UI4.0),
        (offset_of!(Data, height), 4, DBTYPE_UI4.0),
        (offset_of!(Data, frame_width), 4, DBTYPE_UI4.0),
        (offset_of!(Data, frame_height), 4, DBTYPE_UI4.0),
        (offset_of!(Data, duration), 8, DBTYPE_UI8.0),
    ];
    std::array::from_fn(|i| DBBINDING {
        iOrdinal: i + 1,
        obValue: fields[i].0,
        obLength: offset_of!(Data, lengths) + i * size_of::<usize>(),
        obStatus: offset_of!(Data, status) + i * size_of::<u32>(),
        dwPart: (DBPART_VALUE.0 | DBPART_STATUS.0 | DBPART_LENGTH.0) as u32,
        dwMemOwner: DBMEMOWNER_CLIENTOWNED.0 as u32,
        eParamIO: DBPARAMIO_NOTPARAM.0 as u32,
        cbMaxLen: fields[i].1,
        wType: fields[i].2 as u16,
        ..Default::default()
    })
}

impl Data {
    fn value(&self) -> Option<Row> {
        let ok = |i: usize| self.status[i] == DBSTATUS_S_OK.0 as u32;
        if !ok(0) || self.lengths[0] == 0 || !self.lengths[0].is_multiple_of(2) {
            return None;
        }
        let path = PathBuf::from(OsString::from_wide(self.path.get(..self.lengths[0] / 2)?));
        if !path.is_absolute() {
            return None;
        }
        let attributes = if ok(1) { self.attributes } else { 0 };
        let size = ok(2).then_some(self.size);
        let modified = ok(3).then(|| time(self.modified)).flatten();
        let dated = ok(4).then(|| time(self.dated)).flatten();
        let dimensions = (ok(5) && ok(6) && self.width > 0 && self.height > 0)
            .then_some((self.width, self.height));
        Some(Row {
            path,
            attributes,
            size,
            modified,
            dated,
            dimensions,
            frame: (ok(7) && ok(8) && self.frame_width != 0 && self.frame_height != 0)
                .then_some((self.frame_width, self.frame_height)),
            duration: ok(9)
                .then(|| u32::try_from(self.duration / 10_000_000).ok())
                .flatten(),
        })
    }
}

pub(crate) use crate::shell::folder::time;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_scopes_and_null_characters_are_rejected() {
        assert!(scope(Path::new("relative"), true).is_err());
        assert!(scope(Path::new(r"\\server\share"), true).is_err());
        assert!(
            Query {
                name: Some("one\0two"),
                ..Query::default()
            }
            .statement()
            .is_err()
        );
    }

    #[test]
    #[ignore = "requires the Windows Search service and an indexed media file"]
    fn indexed_media_can_be_read_in_one_rowset() {
        let _ole = crate::shell::Apartment::ole().unwrap();
        let mut total = 0;
        let mut photos = 0;
        let mut videos = 0;
        query(
            Query {
                media: true,
                ..Default::default()
            },
            &AtomicBool::new(false),
            |row| {
                total += 1;
                if row.dimensions.is_some() {
                    photos += 1;
                }
                if row.frame.is_some() && row.duration.is_some() {
                    videos += 1;
                }
                total < 1024
            },
        )
        .unwrap();
        eprintln!("Indexed rows {total}, photo dimensions {photos}, timed video frames {videos}");
        assert!(total > 0);
    }

    #[test]
    fn library_scope_and_search_terms_are_quoted_independently() {
        let roots = [PathBuf::from(r"C:\Mary's photos")];
        let sql = Query {
            roots: &roots,
            media: true,
            subfolders: false,
            name: Some("A's_100%"),
            contents: Some("Sam's"),
            advanced: None,
        }
        .statement()
        .unwrap();
        assert!(sql.contains("DIRECTORY='file:C:/Mary''s photos'"));
        assert!(sql.contains("System.FileName LIKE '%A''s[_]100[%]%'"));
        assert!(sql.contains("FREETEXT(System.Search.Contents, 'Sam''s')"));
        assert!(sql.contains("System.Kind='video'"));
        assert!(!sql.contains("ORDER BY"));
        let gallery = Query {
            roots: &roots,
            media: true,
            ..Default::default()
        }
        .statement()
        .unwrap();
        assert!(gallery.ends_with(" ORDER BY System.ItemDate DESC"));
        assert_eq!(
            gallery.split(" FROM ").next().unwrap().split(',').count(),
            MAX_COLUMNS
        );
        for (index, binding) in bindings().into_iter().enumerate() {
            assert_eq!(index + 1, binding.iOrdinal);
            assert!(binding.obValue + binding.cbMaxLen <= offset_of!(Data, status));
        }
    }
}
