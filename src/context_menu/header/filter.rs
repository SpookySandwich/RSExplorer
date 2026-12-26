//! The header dropdown is a list, not a command menu. Box clicks preview
//! a set, label clicks select exactly one value, and Escape restores the
//! opening snapshot. Reads are cancellable and belong to one popup id.
use crate::{
    app::RSExplorer,
    context_menu,
    filter_list::{self, Event},
    listing::{
        SortColumn,
        groups::{Filters, Value, Values},
    },
    page::{
        grid::Choices,
        shell::{receive, shell_worker},
    },
    shell_icons::{IconKey, IconSize, ShellIcons},
};
use gpui::{App, Bounds, Context, Deferred, FocusHandle, Pixels, SharedString, Window};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(crate) type PageFilter = Request<usize>;

pub(crate) struct Request<K> {
    pub field: K,
    pub title: SharedString,
    pub initial: Values,
    pub source: Choices,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Column {
    Folder(SortColumn),
    Page(usize),
}

pub(in crate::context_menu) struct Popup {
    column: Column,
    owner: FocusHandle,
    title: SharedString,
    rect: Bounds<Pixels>,
    list: filter_list::State,
    checks: Checks,
    cancel: Arc<AtomicBool>,
}
impl Drop for Popup {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Default)]
struct Checks {
    initial: Arc<Values>,
    current: Arc<Values>,
    options: Option<Arc<[Value]>>,
    previewed: bool,
}

impl filter_list::Rows for Checks {
    fn len(&self) -> usize {
        self.options.as_ref().map_or(0, |rows| rows.len())
    }
    fn label(&self, i: usize) -> SharedString {
        self.options
            .as_ref()
            .and_then(|rows| rows.get(i))
            .map(|option| option.label().into())
            .unwrap_or_default()
    }
    fn checked(&self, i: usize) -> bool {
        self.options
            .as_ref()
            .and_then(|rows| rows.get(i))
            .is_some_and(|v| self.current.contains(v))
    }
}

impl Checks {
    fn new(values: Values) -> Self {
        let initial = Arc::new(values);
        Self {
            current: initial.clone(),
            initial,
            ..Default::default()
        }
    }
    /// A repeated Enter after preview must also be able to confirm zero checks.
    fn change(&mut self, event: Event) -> Option<Values> {
        let row = |i: usize| self.options.as_ref()?.get(i).cloned();
        let next = match event {
            Event::Toggle(i) => {
                let mut set = (*self.current).clone();
                let value = row(i)?;
                if !set.remove(&value) {
                    set.insert(value);
                }
                self.previewed = true;
                set
            }
            Event::Choose(i) => [row(i)?].into(),
            Event::Accept(Some(i)) if !self.previewed && self.current.is_empty() => {
                [row(i)?].into()
            }
            Event::Cancel => (*self.initial).clone(),
            Event::Dismiss | Event::Accept(_) => return None,
        };
        if next == *self.current {
            return None;
        }
        self.current = Arc::new(next.clone());
        Some(next)
    }
}

impl Popup {
    pub(in crate::context_menu) fn matches(&self, app: &RSExplorer, cx: &App) -> bool {
        app.current_view(cx) == crate::folder_views::FolderView::Details
            && self.owner == app.focus_handle(cx)
    }

    pub(in crate::context_menu) fn render(
        &self,
        menu: &context_menu::Popup,
        window: &mut Window,
        cx: &mut Context<RSExplorer>,
    ) -> Deferred {
        let id = menu.id;
        let view = cx.weak_entity();
        let key = IconKey::resource(
            r"%SystemRoot%\System32\imageres.dll,-148",
            IconSize::new(16., window.scale_factor()),
        );
        let image = ShellIcons::visible(&[key], window.window_handle(), cx)
            .pop()
            .and_then(|state| state.ready());
        self.list.render(
            filter_list::Panel {
                title: self.title.clone(),
                rect: self.rect,
                loading: self.checks.options.is_none(),
                image,
                focus: &menu.focus,
                context: context_menu::MENU_CONTEXT,
            },
            self.checks.clone(),
            window,
            move |event, window, cx| {
                let _ = view.update(cx, |app, cx| handle(app, id, event, window, cx));
            },
        )
    }
}

fn handle(
    app: &mut RSExplorer,
    id: u64,
    event: Event,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    let Some(menu) = app.context_menu.popup.as_ref().filter(|p| p.id == id) else {
        return;
    };
    if !menu.matches_view(app, cx) || !menu.focus.is_focused(window) {
        context_menu::dismiss(app, id, window, cx);
        return;
    }
    let Some(filter) = app
        .context_menu
        .popup
        .as_mut()
        .and_then(|p| p.header.as_mut())
    else {
        return;
    };
    let column = filter.column;
    let values = filter.checks.change(event);
    if !matches!(event, Event::Toggle(_)) {
        context_menu::dismiss(app, id, window, cx);
    }
    if let Some(values) = values {
        match column {
            Column::Folder(field) => app.filter_column(field, values, cx),
            Column::Page(field) => {
                if let Some(page) = app.page.as_ref() {
                    page.set_filter(Some(field), values, cx);
                }
            }
        }
        cx.notify();
    }
}

pub(crate) fn page_filter(
    app: &mut RSExplorer,
    target: PageFilter,
    rect: Bounds<Pixels>,
    keyboard: bool,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    show(
        app,
        Request {
            field: Column::Page(target.field),
            title: target.title,
            initial: target.initial,
            source: target.source,
        },
        rect,
        keyboard,
        window,
        cx,
    );
}

pub(crate) fn filter(
    app: &mut RSExplorer,
    field: SortColumn,
    rect: Bounds<Pixels>,
    keyboard: bool,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    let initial = app.column_filters.selected(field);
    let (rows, filters) = if initial.is_empty() && !app.loading {
        (app.entries.clone(), Filters::default())
    } else {
        (app.all_rows(), app.column_filters.clone())
    };
    let source = Box::new(move |cancel: &AtomicBool| filters.choices(field, &rows, cancel));
    show(
        app,
        Request {
            field: Column::Folder(field),
            title: field.label().into(),
            initial,
            source,
        },
        rect,
        keyboard,
        window,
        cx,
    );
}

fn show(
    app: &mut RSExplorer,
    request: Request<Column>,
    rect: Bounds<Pixels>,
    keyboard: bool,
    window: &mut Window,
    cx: &mut Context<RSExplorer>,
) {
    if app.editor.is_some() {
        return;
    }
    let Request {
        field: column,
        title,
        initial,
        source,
    } = request;
    let cancel = Arc::new(AtomicBool::new(false));
    let checks = Checks::new(initial);
    let previous = checks.initial.clone();
    let popup = Popup {
        owner: app.focus_handle(cx),
        title,
        column,
        rect,
        checks,
        list: filter_list::State::default(),
        cancel: cancel.clone(),
    };
    context_menu::present(
        app,
        context_menu::MenuTarget::Filter(Box::new(popup)),
        rect.origin,
        keyboard,
        window,
        cx,
    );
    let Some(id) = app.context_menu.popup.as_ref().map(|menu| menu.id) else {
        return;
    };
    let ready = shell_worker(move || {
        let mut choices = source(&cancel);
        choices.extend(previous.iter().cloned());
        let missing = choices.take(&Value::missing());
        let mut entries = Vec::with_capacity(choices.len() + usize::from(missing.is_some()));
        entries.extend(choices);
        entries.extend(missing);
        Ok(Arc::<[Value]>::from(entries))
    });
    cx.spawn(async move |this, cx| {
        let values = receive(ready).await.unwrap_or_default();
        let _ = this.update(cx, |app, cx| {
            let Some(menu) = app.context_menu.popup.as_mut().filter(|p| p.id == id) else {
                return;
            };
            if let Some(filter) = &mut menu.header {
                filter.checks.options = Some(values);
                cx.notify();
            }
        });
    })
    .detach();
}

impl context_menu::ContextMenu {
    fn dropdown(&self) -> Option<Column> {
        Some(self.popup.as_ref()?.header.as_ref()?.column)
    }
    pub(crate) fn folder_dropdown(&self, field: SortColumn) -> bool {
        self.dropdown() == Some(Column::Folder(field))
    }
    pub(crate) fn page_dropdown(&self) -> Option<usize> {
        if let Some(Column::Page(field)) = self.dropdown() {
            Some(field)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_restores_checks_and_enter_accepts_even_the_empty_preview() {
        let a = Value::name("Alex");
        let b = Value::name("Julia");
        let mut list = Checks::new([a.clone()].into());
        list.options = Some([a.clone(), b.clone()].into());
        assert!(list.change(Event::Toggle(1)).unwrap() == [a.clone(), b.clone()].into());
        assert!(list.change(Event::Cancel).unwrap() == [a.clone()].into());
        assert!(list.change(Event::Toggle(0)).unwrap().is_empty());
        assert!(list.change(Event::Accept(Some(0))).is_none());
        assert!(list.current.is_empty());
        assert!(list.change(Event::Choose(1)).unwrap() == [b].into());
    }

    #[test]
    fn enter_with_no_checks_accepts_the_cursor_and_label_click_replaces_the_set() {
        let mut list = Checks {
            options: Some([Value::text("blue"), Value::text("green")].into()),
            ..Default::default()
        };
        assert!(list.change(Event::Accept(Some(1))).unwrap() == [Value::text("green")].into());
        assert!(list.change(Event::Choose(0)).unwrap() == [Value::text("blue")].into());
    }
}
