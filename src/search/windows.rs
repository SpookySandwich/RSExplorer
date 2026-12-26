//! Asks the search engine behind File Explorer the same question, to hold ours against it.
use crate::shell::shell_item;
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Globalization::GetUserDefaultUILanguage,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, StructuredStorage::*},
            Search::*,
            SystemInformation::GetLocalTime,
        },
        UI::Shell::{
            BHID_EnumItems, IEnumShellItems, ISearchFolderItemFactory, IShellItem, IShellItemArray,
            SHCreateShellItemArrayFromShellItem, SIGDN_DESKTOPABSOLUTEPARSING,
            SearchFolderItemFactory,
        },
    },
    core::{HSTRING, w},
};

/// How the question is put. Explorer's search box uses one of these.
#[derive(Clone, Copy, Debug)]
pub(super) struct Manner {
    /// What a word without a property is looked for in, or everything there is.
    pub(super) property: Option<&'static str>,
    pub(super) options: i32,
    pub(super) natural: bool,
}

/// The same condition with each word that may be anywhere looked for in one property alone.
unsafe fn narrow(node: &ICondition, property: &str) -> windows::core::Result<ICondition> {
    use windows::core::{Interface, PWSTR};
    unsafe {
        let factory: IConditionFactory2 =
            CoCreateInstance(&ConditionFactory, None, CLSCTX_INPROC_SERVER)?;
        let kind = node.GetConditionType()?;
        if kind == Common::CT_LEAF_CONDITION {
            let mut name = PWSTR::null();
            let mut operation = Common::COP_IMPLICIT;
            let mut value = PROPVARIANT::default();
            node.GetComparisonInfo(Some(&mut name), Some(&mut operation), Some(&mut value))?;
            if !name.is_null() && !matches!(name.to_string().as_deref(), Ok("" | "*")) {
                return Ok(node.clone());
            }
            let key = ::windows::Win32::Foundation::PROPERTYKEY {
                fmtid: windows::core::GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
                pid: if property == "System.FileName" {
                    100
                } else {
                    10
                },
            };
            let text = PropVariantToStringAlloc(&value)?;
            return factory.CreateStringLeaf(
                &key,
                operation,
                text,
                None,
                CONDITION_CREATION_DEFAULT,
            );
        }
        if kind == Common::CT_NOT_CONDITION {
            let child: ICondition = node.GetSubConditions()?;
            return factory.MakeNot(&narrow(&child, property)?, false);
        }
        let children: windows::Win32::System::Com::IEnumUnknown = node.GetSubConditions()?;
        let mut parts = Vec::new();
        loop {
            let mut next = [None];
            if children.Next(&mut next, None).is_err() {
                break;
            }
            let Some(child) = next[0].take() else { break };
            parts.push(Some(narrow(&child.cast()?, property)?));
        }
        if parts.is_empty() {
            return Ok(node.clone());
        }
        factory.CreateCompoundFromArray(kind, &parts, CONDITION_CREATION_DEFAULT)
    }
}

/// Everything Windows finds below `root`, in the order it finds it.
pub(super) fn ask(root: &Path, query: &str, manner: Manner) -> windows::core::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    unsafe {
        let manager: IQueryParserManager =
            CoCreateInstance(&QueryParserManager, None, CLSCTX_INPROC_SERVER)?;
        let parser: IQueryParser =
            manager.CreateLoadedParser(w!("SystemIndex"), GetUserDefaultUILanguage())?;
        manager.InitializeOptions(manner.natural, true, &parser)?;
        let solution = parser.Parse(&HSTRING::from(query), None)?;
        let mut condition = None;
        solution.GetQuery(Some(&mut condition), None)?;
        let condition = solution.Resolve(
            condition.as_ref().unwrap(),
            STRUCTURED_QUERY_RESOLVE_OPTION(manner.options),
            Some(&GetLocalTime()),
        )?;
        let condition = match manner.property {
            Some(property) => narrow(&condition, property)?,
            None => condition,
        };
        let factory: ISearchFolderItemFactory =
            CoCreateInstance(&SearchFolderItemFactory, None, CLSCTX_INPROC_SERVER)?;
        let item = shell_item(root).unwrap();
        let scope: IShellItemArray = SHCreateShellItemArrayFromShellItem(&item)?;
        factory.SetScope(&scope)?;
        factory.SetCondition(&condition)?;
        let folder: IShellItem = factory.GetShellItem()?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            let mut count = 0;
            if items.Next(&mut next, Some(&mut count)).is_err() || count == 0 {
                break;
            }
            let name = next[0]
                .as_ref()
                .unwrap()
                .GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)?;
            found.push(PathBuf::from(name.to_string().unwrap_or_default()));
            CoTaskMemFree(Some(name.0.cast()));
        }
    }
    Ok(found)
}

/// Finds the manner that gives what Explorer's window showed. Each line of the file is a query,
/// a tab, and the names seen, with bars between them. A window shows sixteen at most.
#[test]
#[ignore = "set RSEXPLORER_ASK_FOLDER and RSEXPLORER_ASK_SEEN"]
fn find_the_manner_of_explorer() {
    let root = PathBuf::from(std::env::var_os("RSEXPLORER_ASK_FOLDER").unwrap());
    let seen = std::fs::read_to_string(std::env::var_os("RSEXPLORER_ASK_SEEN").unwrap()).unwrap();
    let _apartment = crate::shell::Apartment::ole().unwrap();
    let mut best = Vec::new();
    for property in [Some("System.ItemNameDisplay")] {
        for options in [0x80, 0x40, 0x280, 0xC0] {
            let manner = Manner {
                property,
                options,
                natural: false,
            };
            let mut wrong = Vec::new();
            for line in seen.lines() {
                let (query, names) = line.split_once('\t').unwrap();
                let mut names: Vec<_> = names.split('|').filter(|n| !n.is_empty()).collect();
                names.sort_unstable();
                let found = ask(&root, query, manner).unwrap_or_default();
                let mut found: Vec<_> = found
                    .iter()
                    .map(|path| path.file_name().unwrap().to_str().unwrap())
                    .collect();
                found.sort_unstable();
                let right = if names.len() < 16 {
                    names == found
                } else {
                    names.iter().all(|name| found.contains(name))
                };
                if !right {
                    wrong.push(query);
                }
            }
            best.push((wrong.len(), format!("{manner:?} wrong {wrong:?}")));
        }
    }
    best.sort();
    for (_, line) in &best[..4] {
        eprintln!("MANNER {line}");
    }
}

/// Which characters start a new word: what Windows finds, by the kind of character before it.
#[test]
#[ignore = "set RSEXPLORER_ASK_FOLDER to the words folder"]
fn show_word_starts() {
    let root = PathBuf::from(std::env::var_os("RSEXPLORER_ASK_FOLDER").unwrap());
    let _apartment = crate::shell::Apartment::ole().unwrap();
    for word in ["qq", "88", "告诉", "レポ", "のけ", "고서", "жж", "ωω"] {
        let found = ask(&root, word, EXPLORER).unwrap();
        let kinds: std::collections::BTreeSet<_> = found
            .iter()
            .map(|p| {
                p.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .split(' ')
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        eprintln!("STARTS {word}: {} {kinds:?}", kinds.len());
    }
}

/// Holds ours against what Explorer's window showed, from a file of queries and names.
#[test]
#[ignore = "set RSEXPLORER_ASK_FOLDER and RSEXPLORER_ASK_SEEN"]
fn compare_with_the_window() {
    let root = PathBuf::from(std::env::var_os("RSEXPLORER_ASK_FOLDER").unwrap());
    let seen = std::fs::read_to_string(std::env::var_os("RSEXPLORER_ASK_SEEN").unwrap()).unwrap();
    let filters = super::Filters {
        archives: std::env::var_os("RSEXPLORER_ASK_ARCHIVES").is_some(),
        contents: std::env::var_os("RSEXPLORER_ASK_CONTENTS").is_some(),
        ..Default::default()
    };
    let (mut same, mut total) = (0, 0);
    for line in seen.lines() {
        let (query, names) = line.split_once('\t').unwrap();
        total += 1;
        let mut names: Vec<_> = names.split('|').filter(|n| !n.is_empty()).collect();
        names.sort_unstable();
        let source = crate::listing::Source::Disk;
        let found = super::find(
            (&root, &source),
            query,
            &Default::default(),
            true,
            &false.into(),
            None,
            filters,
        );
        let found = found.map(|found| found.entries).unwrap_or_default();
        let mut found: Vec<_> = found.iter().map(|entry| entry.name()).collect();
        found.sort_unstable();
        // The window reads out the rows it shows, which are sixteen at most.
        let right = if names.len() < 16 {
            names == found
        } else {
            names.iter().all(|name| found.contains(name))
        };
        if right {
            same += 1;
        } else {
            let missing: Vec<_> = names
                .iter()
                .filter(|n| !found.contains(n))
                .take(6)
                .collect();
            let extra: Vec<_> = found
                .iter()
                .filter(|n| !names.contains(n))
                .take(6)
                .collect();
            eprintln!(
                "DIFF [{query}] {} / {} missing {missing:?} extra {extra:?}",
                names.len(),
                found.len()
            );
        }
    }
    eprintln!("SAME {same} of {total}");
}
/// Puts each line of a file to both and prints where they differ.
#[test]
#[ignore = "set RSEXPLORER_ASK_FOLDER to a folder of test files and RSEXPLORER_ASK_FILE to a file of queries"]
fn compare_with_windows() {
    let root = PathBuf::from(std::env::var_os("RSEXPLORER_ASK_FOLDER").unwrap());
    let file = std::env::var_os("RSEXPLORER_ASK_FILE").unwrap();
    let show_trees = std::env::var_os("RSEXPLORER_ASK_TREES").is_some();
    let queries = std::fs::read_to_string(file).unwrap();
    let _apartment = crate::shell::Apartment::ole().unwrap();
    let filters = super::Filters {
        archives: std::env::var_os("RSEXPLORER_ASK_ARCHIVES").is_some(),
        contents: std::env::var_os("RSEXPLORER_ASK_CONTENTS").is_some(),
        ..Default::default()
    };
    let short = |mut paths: Vec<PathBuf>| {
        paths.sort();
        paths
            .iter()
            .map(|path| {
                path.strip_prefix(&root)
                    .unwrap_or(path)
                    .display()
                    .to_string()
            })
            .collect::<Vec<_>>()
    };
    let (mut same, mut total) = (0, 0);
    for query in queries.lines().filter(|line| !line.trim().is_empty()) {
        total += 1;
        // With contents on, a word can be in anything Windows knows of the file.
        let manner = Manner {
            property: EXPLORER.property.filter(|_| !filters.contents),
            ..EXPLORER
        };
        let theirs = match ask(&root, query, manner) {
            Ok(found) => short(found),
            Err(error) => vec![format!("error {error}")],
        };
        let ours = super::find(
            (&root, &crate::listing::Source::Disk),
            query,
            &Default::default(),
            true,
            &false.into(),
            None,
            filters,
        );
        let ours = match ours {
            Ok(found) => short(found.entries.iter().map(|e| e.path.clone()).collect()),
            Err(error) => vec![format!("error {error}")],
        };
        let missing: Vec<_> = theirs.iter().filter(|name| !ours.contains(name)).collect();
        let extra: Vec<_> = ours.iter().filter(|name| !theirs.contains(name)).collect();
        if missing.is_empty() && extra.is_empty() {
            same += 1;
        } else {
            eprintln!(
                "DIFF [{query}] {} / {} missing {:?} extra {:?}",
                theirs.len(),
                ours.len(),
                &missing[..missing.len().min(5)],
                &extra[..extra.len().min(5)]
            );
        }
        if show_trees {
            eprintln!("TREE [{query}] {:?}", crate::shell::query::parse(query));
        }
    }
    eprintln!("SAME {same} of {total}");
}

const EXPLORER: Manner = Manner {
    property: Some("System.ItemNameDisplay"),
    options: 0x80,
    natural: false,
};
