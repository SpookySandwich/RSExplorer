//! Reopening the same menu should not move the user's next target while
//! Windows rechecks app commands. Keep a small set of completed presentations
//! briefly, keyed by exact live item identity. Each open still queries Windows.

use super::{ContextMenu, RSExplorer, ShellRows, files::Files, listing};
use gpui::{Context, Task};
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

const REOPEN: Duration = Duration::from_secs(10);
const MAX_RECENT: usize = 8;

pub(super) fn eligible(app: &RSExplorer) -> bool {
    app.page.is_none() && app.source.archive().is_none() && app.search_query().is_none()
}

pub(super) struct Recent {
    entry: Weak<listing::Record>,
    valid_until: Instant,
    commands: ShellRows,
    _expiry: Task<()>,
}

fn matches(
    previous: &Weak<listing::Record>,
    entry: &listing::Entry,
    valid_until: Instant,
    now: Instant,
) -> bool {
    now < valid_until && Weak::ptr_eq(previous, &Arc::downgrade(entry))
}

impl ContextMenu {
    /// Predict only geometry, never commands, from similar recent selections.
    /// A package can register many handlers that ultimately hide themselves.
    /// The cold estimates are the typical visible section lengths, in rows.
    pub(super) fn expected_apps(&self, files: Option<&Files>) -> (usize, usize) {
        if !self.commands.apps.is_empty() || self.commands.phone {
            return (0, 0);
        }
        let Some(set) = files else { return (1, 1) };
        if set.count() == 1 {
            for recent in self.recent.iter().rev() {
                let Some(item) = recent.entry.upgrade() else {
                    continue;
                };
                if item.is_dir == set.primary.is_dir
                    && (item.is_dir || item.path.extension() == set.primary.path.extension())
                {
                    let apps = recent.commands.apps.len();
                    return (
                        apps + usize::from(recent.commands.phone),
                        usize::from(apps != 0),
                    );
                }
            }
        }
        // One short section and, for files, a possible phone command.
        // Never instantiate a provider just to measure it.
        (3 + usize::from(set.documents), 1)
    }

    pub(super) fn prepare_commands(&mut self, files: Option<&Files>) {
        let now = Instant::now();
        let commands = files.filter(|files| files.count() == 1).and_then(|files| {
            let index = self
                .recent
                .iter()
                .position(|last| matches(&last.entry, &files.primary, last.valid_until, now))?;
            self.recent.remove(index).map(|last| last.commands)
        });
        self.commands = commands.unwrap_or_default();
    }

    pub(super) fn remember_commands(&mut self, cx: &mut Context<RSExplorer>) {
        let Some(popup) = &self.popup else { return };
        let Some(files) = &popup.files else { return };
        if files.count() != 1 || !popup.apps_ready || !popup.handlers_ready {
            return;
        }
        // Drop the strings and extension descriptions even if the user
        // never opens another menu. Taking the snapshot cancels this task.
        let expiry = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REOPEN).await;
            let _ = this.update(cx, |app, _| {
                let now = Instant::now();
                app.context_menu
                    .recent
                    .retain(|entry| entry.valid_until > now);
            });
        });
        if self.recent.len() == MAX_RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(Recent {
            entry: Arc::downgrade(&files.primary),
            valid_until: Instant::now() + REOPEN,
            commands: std::mem::take(&mut self.commands),
            _expiry: expiry,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopening_requires_the_same_live_record_and_expires() {
        let item = || listing::Record::file("sample.txt".into(), false, None, None, false);
        let file = item();
        let identity = Arc::downgrade(&file);
        let now = Instant::now();
        let expires = now + REOPEN;
        assert!(matches(&identity, &file.clone(), expires, now));
        assert!(!matches(&identity, &item(), expires, now));
        assert!(!matches(&identity, &file, expires, expires));
        drop(file);
        assert!(identity.upgrade().is_none());
    }
}
