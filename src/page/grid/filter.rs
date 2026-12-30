//! Filtering never changes the collection being queried. The domain for
//! each header comes from the full snapshot, including an active search or
//! collection root. All displayed indices go through the page's normal
//! rebuild, which also remaps its selection, cursor and anchor by identity.
use super::Table;
use crate::{
    listing::groups::Filters,
    search::{self, Date},
};
use crate::{
    listing::groups::{Value, Values},
    page::Page,
};
use gpui::{App, Context, Entity};
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) type Choices = Box<dyn FnOnce(&AtomicBool) -> Values + Send>;

pub(crate) trait FilterRow {
    fn value_for_filter(&self, field: usize, today: Option<&Date>) -> Value;
    fn include(&self, filters: &Filters<usize>, today: Option<&Date>) -> bool {
        filters.matches(|field| self.value_for_filter(field, today))
    }
}

impl<T: FilterRow> FilterRow for std::sync::Arc<T> {
    fn value_for_filter(&self, field: usize, today: Option<&Date>) -> Value {
        (**self).value_for_filter(field, today)
    }
}

/// Narrow the available choices by other columns only, so another
/// value in this column can still be checked on the next visit.
pub(crate) fn choices<R: FilterRow, S: AsRef<[R]> + Send + 'static>(
    field: usize,
    grid: &super::Grid,
    snapshot: S,
    scope: impl Fn(&R) -> bool + Send + 'static,
) -> Choices {
    let mut filters = grid.filters.clone();
    filters.clear(Some(field));
    Box::new(move |cancel| {
        let day = search::local_date(std::time::SystemTime::now());
        snapshot
            .as_ref()
            .iter()
            .take_while(|_| !cancel.load(Ordering::Relaxed))
            .filter(|row| scope(row) && row.include(&filters, day.as_ref()))
            .map(|row| row.value_for_filter(field, day.as_ref()))
            .collect()
    })
}

pub(super) fn change<P: Table>(
    page: &mut P,
    field: Option<usize>,
    values: Values,
    cx: &mut Context<P>,
) {
    let items = page.items_mut();
    items.reset_input();
    let grid = &mut items.grid;
    grid.reveal.take();
    // Keep horizontal alignment while the filter is open, including
    // when a column is only reachable by scrolling.
    grid.handle.scroll.set_offset(Default::default());
    match field {
        Some(field) => grid.filters.set(field, values),
        None => grid.filters.clear(None),
    }
    page.refilter(cx);
    cx.notify();
}

impl Page {
    pub(crate) fn set_filter(&self, field: Option<usize>, values: Values, cx: &mut App) {
        fn apply<P: Table>(page: &Entity<P>, field: Option<usize>, values: Values, cx: &mut App) {
            page.update(cx, |page, cx| change(page, field, values, cx));
        }
        match self {
            Self::ThisPc(page) => apply(page, field, values, cx),
            Self::Network(page) | Self::Linux(page) => apply(page, field, values, cx),
            Self::RecycleBin(page) => apply(page, field, values, cx),
            Self::Home(_) | Self::Gallery(_) => {}
        }
    }
}
