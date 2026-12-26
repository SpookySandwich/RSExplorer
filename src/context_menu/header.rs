//! Column visibility and sizing use the native Windows check menu.
//! Filter checkboxes are a live preview and keep their own session.
use crate::locale::{Text, tr};
mod filter;
use crate::{
    app::RSExplorer,
    classic_menu::{self, Mark, Model, Row},
    column_header::MenuRequest,
    folder_views::FolderView,
    listing::SortColumn as Field,
};
pub(super) use filter::Popup as Filter;
pub(crate) use filter::{PageFilter, filter, page_filter};
use gpui::{App, Context, SharedString, Window};

#[derive(Clone, Copy)]
pub(crate) enum PageColumnAction {
    Fit(Option<usize>),
    Toggle(usize),
}

enum Choice<K> {
    Fit(Option<K>),
    Toggle(K),
    More,
}

fn show<K: Copy + 'static>(
    app: &RSExplorer,
    request: MenuRequest<K>,
    columns: impl IntoIterator<Item = (K, SharedString, bool, bool)>,
    more: bool,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
    run: impl FnOnce(Choice<K>, &mut RSExplorer, &Window, &mut Context<RSExplorer>) + 'static,
) {
    if app.editor.is_some() || app.current_view(cx) != FolderView::Details {
        return;
    }
    let Some(owner) = crate::owner_hwnd(window) else {
        return;
    };
    let MenuRequest {
        field: current,
        position: at,
        keyboard,
    } = request;
    let mut model = Model::default();
    let mut choices = Vec::new();
    let mut add = |choice, label: String, key, checked: bool, enabled, separator: bool| {
        if separator {
            model.rows.push(Row::Separator);
        }
        let index = choices.len();
        choices.push(choice);
        let mark = if checked { Mark::Check } else { Mark::None };
        model.rows.push(Row::Action {
            label,
            index,
            mark,
            enabled,
            key,
        });
    };
    add(
        Choice::Fit(current),
        tr(Text::SizeColumnToFit).into(),
        Some('s'),
        false,
        current.is_some(),
        false,
    );
    add(
        Choice::Fit(None),
        tr(Text::SizeAllColumnsToFit).into(),
        Some('a'),
        false,
        true,
        false,
    );
    for (index, (field, title, visible, required)) in columns.into_iter().enumerate() {
        add(
            Choice::Toggle(field),
            title.to_string(),
            None,
            visible,
            !required,
            index == 0,
        );
    }
    if more {
        add(
            Choice::More,
            tr(Text::MoreMenu).into(),
            Some('m'),
            false,
            true,
            true,
        );
    }
    let focus = app.focus_handle(cx);
    let path = app.cwd.clone();
    let search = app.search_query().map(str::to_owned);
    let result = classic_menu::choose(owner, at, window.scale_factor(), keyboard, model);
    cx.spawn_in(window, async move |this, cx| {
        let result = match result {
            Ok(answer) => crate::page::shell::receive(answer).await,
            Err(error) => Err(error),
        };
        let _ = this.update_in(cx, |app, window, cx| {
            if app.cwd != path
                || app.focus_handle(cx) != focus
                || app.search_query() != search.as_deref()
                || app.current_view(cx) != FolderView::Details
                || app.editor.is_some()
                || app.context_menu.popup.is_some()
            {
                return;
            }
            let index = match result {
                Ok(Some(index)) => index,
                Ok(None) => return,
                Err(error) => {
                    app.error = Some(error);
                    cx.notify();
                    return;
                }
            };
            if let Some(choice) = choices.into_iter().nth(index) {
                match choice {
                    Choice::More => app.choose_columns(window, cx),
                    other => run(other, app, window, cx),
                }
            }
        });
    })
    .detach();
}

pub(crate) fn page_fields(
    app: &mut RSExplorer,
    request: MenuRequest<usize>,
    columns: Vec<(usize, SharedString, bool)>,
    more: bool,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
    callback: impl Fn(PageColumnAction, &Window, &mut App) + 'static,
) {
    let fields = columns
        .into_iter()
        .map(|(key, title, shown)| (key, title, shown, key == 0));
    show(
        app,
        request,
        fields,
        more,
        window,
        cx,
        move |choice, _, window, cx| match choice {
            Choice::Toggle(field) => callback(PageColumnAction::Toggle(field), window, cx),
            Choice::Fit(field) => callback(PageColumnAction::Fit(field), window, cx),
            _ => {}
        },
    );
}

pub(crate) fn columns(
    app: &mut RSExplorer,
    request: MenuRequest<Field>,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    let own = app
        .own_fields()
        .map(|own| own.iter().map(|own| own.field).collect::<Vec<_>>());
    let more = app.source.archive().is_none();
    let mut known = own.unwrap_or_else(|| app.columns().collect());
    // Those a folder of this type shows at first, and then those it only offers.
    let of_type = |shown| {
        app.listed
            .iter()
            .filter(move |(_, at_first)| *at_first == shown)
            .map(|&(field, _)| field)
    };
    let status = app.has_status.then_some(Field::Status);
    for field in of_type(true).chain(status).chain(of_type(false)) {
        if more && !known.contains(&field) {
            known.push(field);
        }
    }
    let fields = known.into_iter().map(|field| {
        (
            field,
            app.field_label(field),
            app.shows_column(field),
            field == Field::Name,
        )
    });
    show(
        app,
        request,
        fields,
        more,
        window,
        cx,
        |choice, app, window, cx| match choice {
            Choice::Toggle(field) => app.toggle_field(field, cx),
            Choice::Fit(field) => app.fit_columns(field, window, cx),
            _ => {}
        },
    );
}
