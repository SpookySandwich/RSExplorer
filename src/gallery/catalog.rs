//! A window may have several Gallery tabs. Keep one live catalog, one Windows
//! Search query and one chronological order while any such tab is open. Views
//! retain independent layout, filters, selection and scroll positions.

use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use futures_channel::oneshot;

use super::{Order, Picture, library};
use crate::page::source::{Data, Source};

#[derive(Clone, Default)]
pub(super) struct Snapshot {
    pub pictures: Arc<[Picture]>,
    pub by_date: Arc<Order>,
    pub roots: Arc<[PathBuf]>,
}

impl Snapshot {
    pub fn new(pictures: Vec<Picture>, roots: Vec<PathBuf>) -> Self {
        let by_date = Order::make(&pictures, None);
        Self {
            pictures: pictures.into(),
            by_date: Arc::new(by_date),
            roots: roots.into(),
        }
    }
}

pub(super) type Catalog = Source<Snapshot>;

impl Data for Snapshot {
    const KEEP_WHILE_CLOSED: bool = false;
    const REVALIDATE_AFTER: Duration = Duration::from_secs(60);

    type Input = ();
    fn input(_: &gpui::App) {}

    fn read(
        (): (),
        cancel: &AtomicBool,
        preview: Option<oneshot::Sender<Self>>,
    ) -> Result<Self, String> {
        library::pictures(cancel, preview)
    }
}
