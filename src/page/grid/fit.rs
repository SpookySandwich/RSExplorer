//! A column is made as wide as what it says of the rows in view, as in a folder.
use super::Table;
use crate::list_text::Measurer;
use gpui::{App, Entity, Window};

impl crate::page::Page {
    pub(crate) fn fit_columns(&self, window: &Window, cx: &mut App) {
        fn fit<P: Table>(view: &Entity<P>, window: &Window, cx: &mut App) {
            view.update(cx, |page, cx| {
                let items = page.items();
                if items.grid.active() && items.mode == crate::folder_views::FolderView::Details {
                    start(page, None, window);
                    cx.notify();
                }
            });
        }
        match self {
            Self::ThisPc(p) => fit(p, window, cx),
            Self::Network(p) | Self::Linux(p) => fit(p, window, cx),
            Self::RecycleBin(p) => fit(p, window, cx),
            Self::Home(_) | Self::Gallery(_) => {}
        }
    }
}

struct Measure {
    field: usize,
    extra: f32,
    width: f32,
}
impl Measure {
    fn include(&mut self, value: &str, gdi: &mut Measurer) {
        if !value.is_empty() && self.width < crate::column_header::MAX_WIDTH {
            self.width = self.width.max(gdi.width(value) + self.extra);
        }
    }
}

pub(super) fn start<P: Table>(page: &mut P, key: Option<usize>, window: &Window) {
    page.items_mut().selection.focus.column = 0;
    let scale = window.scale_factor();
    let Some(mut gdi) = Measurer::new(scale) else {
        return;
    };
    let items = page.items();
    let mut specs = items
        .grid
        .layout
        .columns()
        .filter_map(|(field, _)| {
            if key.is_some_and(|key| key != field) {
                return None;
            }
            let width = crate::column_header::fit_label(
                gdi.width(page.column_name(field).unwrap_or_default()),
                field == 0,
                items.checkboxes,
                scale,
            );
            let extra = crate::item_view::columns::insets(field == 0, items.checkboxes);
            Some(Measure {
                field,
                extra,
                width,
            })
        })
        .collect::<Vec<_>>();
    let rows = page.items().grid.handle.in_view();
    for spec in &mut specs {
        for &row in rows.iter().filter(|&&row| row < page.len()) {
            if spec.field == 0 {
                spec.include(page.label(row), &mut gdi);
            } else {
                spec.include(&page.property(row, spec.field), &mut gdi);
            }
        }
        page.items_mut().grid.layout.resize(spec.field, spec.width);
    }
}
