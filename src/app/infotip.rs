//! File tips are independent of the selection. GPUI owns the hover delay,
//! placement and cancellation. Only a visible tip starts a property read.
use crate::locale::{Text, tr, trf};
use crate::{
    details,
    fluent::Theme,
    listing::{self, Entry},
    shell::properties,
    tooltip,
};
use gpui::{
    AnyView, App, AppContext, Context, IntoElement, Render, SharedString, Styled, Task, Window, div,
};
use std::sync::Mutex;

struct Tip {
    text: Option<SharedString>,
    _load: Task<()>,
}

impl Render for Tip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &self.text {
            Some(text) => tooltip::tooltip_body(text.clone(), Theme::for_window(window)),
            None => div().size_0().into_any_element(),
        }
    }
}

pub(crate) fn show(
    entry: &Entry,
    header: Option<SharedString>,
    archive: bool,
    cx: &mut App,
) -> AnyView {
    let entry = entry.clone();
    cx.new(move |cx: &mut Context<Tip>| {
        let load = cx.spawn(async move |view, cx| {
            let Ok(text) = super::on_worker("rsexplorer-hover", move || {
                if !listing::explorer_switch("ShowInfoTip", true) {
                    return header;
                }
                // A slow third-party provider must never build up a queue of
                // queries for rows the pointer has already left.
                static ACTIVE: Mutex<()> = Mutex::new(());
                let fields = if !archive && let Ok(_lock) = ACTIVE.try_lock() {
                    properties::info_tip(&entry.path)
                } else {
                    None
                };
                let fields = fields.unwrap_or_else(|| summary(&entry));
                combine(header.as_deref(), &fields).map(SharedString::from)
            })
            .await
            else {
                return;
            };
            let _ = view.update(cx, |tip, cx| {
                tip.text = text;
                cx.notify();
            });
        });
        Tip {
            text: None,
            _load: load,
        }
    })
    .into()
}

// For virtual and offline items use the attributes already in the listing.
fn summary(entry: &Entry) -> String {
    let line = |label, value: &dyn std::fmt::Display| trf(Text::LabelValue, &[&tr(label), value]);
    let mut rows = Vec::new();
    if !entry.kind.is_empty() {
        rows.push(line(Text::Type, &entry.kind));
    }
    if !entry.is_dir
        && let Some(bytes) = entry.size
    {
        rows.push(line(Text::Size, &details::format_size(bytes)));
    }
    if let Some(date) = entry.modified.and_then(details::format_date) {
        rows.push(line(Text::DateModified, &date));
    }
    rows.join("\n")
}

fn combine(header: Option<&str>, fields: &str) -> Option<String> {
    let fields = fields.trim();
    let header = header.filter(|text| !text.is_empty() && fields.lines().next() != Some(*text));
    let mut lines = header
        .into_iter()
        .chain(fields.lines().map(str::trim_end))
        .take(12);
    let mut result = lines.next()?.to_owned();
    for line in lines {
        result.push('\n');
        result.push_str(line);
    }
    if let Some((index, _)) = result.char_indices().nth(1024) {
        result.truncate(index);
        result.push('…');
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_clipped_labels_precede_the_native_fields() {
        assert_eq!(combine(None, " \r\n "), None);
        assert_eq!(
            combine(Some("photo"), "photo\r\nSize: 14 KB  ").as_deref(),
            Some("photo\nSize: 14 KB")
        );
        assert_eq!(
            combine(Some("photo"), "Size: 14 KB\r\n").as_deref(),
            Some("photo\nSize: 14 KB")
        );
        assert_eq!(combine(Some("photo"), "").as_deref(), Some("photo"));
        let long = combine(None, &"图".repeat(65000)).unwrap();
        assert_eq!(long.chars().count(), 1025);
        assert!(long.ends_with('…'));
    }
}
