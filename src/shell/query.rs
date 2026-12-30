//! Resolve Advanced Query Syntax with the Windows parser. Its locale,
//! property names, date intervals and units are shared with File Explorer.
use crate::shell::windows_error;
use windows::Win32::Foundation::ERROR_INVALID_PARAMETER;
use windows::{
    Win32::{
        Globalization::GetUserDefaultUILanguage,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IEnumUnknown,
                StructuredStorage::{
                    PROPVARIANT, PropVariantClear, PropVariantCopy, PropVariantToFileTime,
                    PropVariantToStringAlloc, PropVariantToUInt64,
                },
            },
            Search::{
                Common::*, ICondition, IQueryParser, IQueryParserManager, QueryParserManager,
                SQRO_DONT_SPLIT_WORDS,
            },
            Variant::{PSTF_UTC, VT_BSTR, VT_LPWSTR, VT_VECTOR},
        },
    },
    core::{HSTRING, Interface, PWSTR, w},
};

#[derive(Debug)]
pub(crate) enum Condition {
    All(Vec<Condition>),
    Any(Vec<Condition>),
    Not(Box<Condition>),
    Leaf(String, CONDITION_OPERATION, Value),
}

#[derive(Debug)]
pub(crate) enum Value {
    Text(String),
    Size(u64),
    Date(std::time::SystemTime),
    /// A number, a yes or no, or a date of a property that a listing does not have.
    Other(PROPVARIANT),
}

fn take(ptr: PWSTR) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let value = unsafe { ptr.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(ptr.0.cast())) };
    value
}

fn convert(property: &str, value: &PROPVARIANT) -> Option<Value> {
    match property {
        "System.Size" => unsafe { PropVariantToUInt64(value) }.ok().map(Value::Size),
        "System.DateModified"
        | "System.DateCreated"
        | "System.DateAccessed"
        | "System.ItemDate" => unsafe { PropVariantToFileTime(value, PSTF_UTC) }
            .ok()
            .and_then(crate::page::index::time)
            .map(Value::Date),
        _ if matches!(value.vt(), VT_LPWSTR | VT_BSTR) || value.vt().0 & VT_VECTOR.0 != 0 => {
            take(unsafe { PropVariantToStringAlloc(value) }.ok()?).map(Value::Text)
        }
        _ => {
            let mut copy = PROPVARIANT::default();
            unsafe { PropVariantCopy(&mut copy, value) }.ok()?;
            Some(Value::Other(copy))
        }
    }
}

fn read(node: &ICondition, depth: u8, remaining: &mut usize) -> Option<Condition> {
    if depth >= 32 || *remaining == 0 {
        return None;
    }
    *remaining -= 1;
    let ty = unsafe { node.GetConditionType() }.ok()?;
    if ty == CT_LEAF_CONDITION {
        let mut name = PWSTR::null();
        let mut op = COP_IMPLICIT;
        let mut value = PROPVARIANT::default();
        unsafe { node.GetComparisonInfo(Some(&mut name), Some(&mut op), Some(&mut value)) }.ok()?;
        let property = take(name).unwrap_or_default();
        let converted = convert(&property, &value);
        unsafe {
            let _ = PropVariantClear(&mut value);
        }
        return Some(Condition::Leaf(property, op, converted?));
    }
    if ty == CT_NOT_CONDITION {
        let child: ICondition = unsafe { node.GetSubConditions() }.ok()?;
        return Some(Condition::Not(Box::new(read(
            &child,
            depth + 1,
            remaining,
        )?)));
    }
    let children: IEnumUnknown = unsafe { node.GetSubConditions() }.ok()?;
    let mut list = Vec::new();
    loop {
        let mut item = [None];
        let hr = unsafe { children.Next(&mut item, None) };
        if hr.is_err() {
            return None;
        }
        let Some(item) = item[0].take() else {
            break;
        };
        list.push(read(&item.cast().ok()?, depth + 1, remaining)?);
    }
    Some(if ty == CT_AND_CONDITION || list.is_empty() {
        Condition::All(list)
    } else {
        Condition::Any(list)
    })
}

/// `None` if Windows cannot read it. A search that asks for nothing, such as `name:`, is an
/// empty `All`.
pub(crate) fn parse(query: &str) -> Option<Condition> {
    if query.len() > 8192 || query.contains('\0') {
        return None;
    }
    let _apt = super::Apartment::initialize().ok()?;
    unsafe {
        let manager: IQueryParserManager =
            CoCreateInstance(&QueryParserManager, None, CLSCTX_INPROC_SERVER).ok()?;
        let parser: IQueryParser = manager
            .CreateLoadedParser(w!("SystemIndex"), GetUserDefaultUILanguage())
            .ok()?;
        manager.InitializeOptions(false, true, &parser).ok()?;
        let solution = parser.Parse(&HSTRING::from(query), None).ok()?;
        let mut condition = None;
        solution.GetQuery(Some(&mut condition), None).ok()?;
        if condition.is_none() {
            return Some(Condition::All(Vec::new()));
        }
        let now = windows::Win32::System::SystemInformation::GetLocalTime();
        let resolved = solution
            .Resolve(&condition?, SQRO_DONT_SPLIT_WORDS, Some(&now))
            .ok()?;
        read(&resolved, 0, &mut 512)
    }
}

/// The index provider creates its own comparison expressions. Only the
/// independently quoted local scope and fixed result columns are supplied by
/// the caller. The user's text never becomes part of a SQL format string.
pub(crate) fn statement(
    input: &str,
    columns: &str,
    scope: &str,
    content: Option<&str>,
) -> Result<String, String> {
    use windows::Win32::System::Search::{
        CSearchManager, ISearchManager, SEARCH_ADVANCED_QUERY_SYNTAX, SEARCH_TERM_PREFIX_ALL,
    };
    if input.contains('\0') || input.len() > 8192 {
        return Err(windows_error(
            ERROR_INVALID_PARAMETER,
            "Invalid search text",
        ));
    }
    let generate = || unsafe {
        let manager: ISearchManager = CoCreateInstance(
            &CSearchManager,
            None,
            windows::Win32::System::Com::CLSCTX_LOCAL_SERVER,
        )?;
        let catalog = manager.GetCatalog(w!("SystemIndex"))?;
        let helper = catalog.GetQueryHelper()?;
        helper.SetQuerySyntax(SEARCH_ADVANCED_QUERY_SYNTAX)?;
        helper.SetQueryTermExpansion(SEARCH_TERM_PREFIX_ALL)?;
        helper.SetQuerySelectColumns(&HSTRING::from(columns))?;
        if let Some(content) = content {
            helper.SetQueryContentProperties(&HSTRING::from(content))?;
        }
        helper.SetQueryWhereRestrictions(&HSTRING::from(format!("AND ({scope})")))?;
        helper.GenerateSQLFromUserQuery(&HSTRING::from(input))
    };
    let sql = generate()
        .map_err(|err| crate::shell::failed("Windows could not interpret the search", err))?;
    take(sql).ok_or_else(|| {
        windows_error(
            ERROR_INVALID_PARAMETER,
            "Windows returned an empty search expression",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Requires the Windows Search service. Generates and validates a read-only query."]
    fn generated_query_keeps_the_local_scope() {
        let _apt = crate::shell::Apartment::ole().unwrap();
        let text = statement(
            "System.FileExtension:txt OR System.FileExtension:csv",
            "System.ItemPathDisplay,System.FileAttributes,System.Size,System.DateModified",
            "SCOPE='file:C:/Some''s folder'",
            Some("System.FileName"),
        )
        .unwrap();
        eprintln!("{text}");
        assert!(text.contains("SCOPE='file:C:/Some''s folder'"));
        assert!(text.contains("System.ItemPathDisplay"));
    }

    #[test]
    fn parse_named_fields_boolean_conditions_sizes_and_date_intervals() {
        let expr =
            parse("System.Size:>1KB AND (System.FileExtension:txt OR System.FileExtension:csv)")
                .unwrap();
        let Condition::All(terms) = expr else {
            panic!("Expected AND");
        };
        assert!(terms.iter().any(|c|matches!(c,Condition::Leaf(name,COP_GREATERTHAN,Value::Size(1024)) if name=="System.Size")));
        assert!(
            terms
                .iter()
                .any(|c| matches!(c,Condition::Any(items) if items.len()==2))
        );
        let date = parse("System.DateModified:2026-12-09").unwrap();
        assert!(
            matches!(date,Condition::All(ref leaves) if leaves.len()==2),
            "{date:?}"
        );
        assert!(parse("name:abc\0def").is_none());
    }
}
