//! Windows can rename an output during collision resolution. Only the
//! completed operation knows which directory entry should receive focus.
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use windows::{
    Win32::UI::Shell::{IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem},
    core::{HRESULT, PCWSTR, Ref, Result, implement},
};

type Item<'a> = Ref<'a, IShellItem>;

#[derive(Default, Clone)]
pub(super) struct Created(Arc<Mutex<Vec<PathBuf>>>);

impl Created {
    pub(super) fn sink(&self) -> IFileOperationProgressSink {
        Listener {
            created: self.clone(),
            destination: None,
        }
        .into()
    }
    pub(super) fn for_transfer(&self, target: &IShellItem) -> IFileOperationProgressSink {
        Listener {
            created: self.clone(),
            destination: Some(target.clone()),
        }
        .into()
    }

    pub(super) fn path(&self) -> Option<PathBuf> {
        self.0.lock().ok()?.first().cloned()
    }

    pub(super) fn take(&self) -> Vec<PathBuf> {
        self.0
            .lock()
            .map(|mut paths| std::mem::take(&mut *paths))
            .unwrap_or_default()
    }

    fn record(&self, status: HRESULT, item: Item<'_>) {
        if status.is_err() {
            return;
        }
        let Some(item) = item.as_ref() else { return };
        if let Some(path) = super::folder::filesystem_path(item)
            && let Ok(mut paths) = self.0.lock()
        {
            paths.push(path);
        }
    }
}

#[implement(IFileOperationProgressSink)]
struct Listener {
    created: Created,
    destination: Option<IShellItem>,
}
impl Listener_Impl {
    // A recursive transfer sends callbacks for each descendant too. Compare
    // Shell identities before allocating a path or retaining a result.
    fn transfer(&self, parent: Item<'_>, status: HRESULT, result: Item<'_>) {
        use windows::Win32::UI::Shell::SICHINT_CANONICAL;
        if status.is_err() {
            return;
        }
        let Some(target) = self.destination.as_ref() else {
            return;
        };
        if let Some(folder) = parent.as_ref()
            && unsafe { folder.Compare(target, SICHINT_CANONICAL.0 as u32) } == Ok(0)
        {
            self.created.record(status, result);
        }
    }
}

impl IFileOperationProgressSink_Impl for Listener_Impl {
    fn PostNewItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        status: HRESULT,
        created: Item<'_>,
    ) -> Result<()> {
        if self.destination.is_none() {
            self.created.record(status, created);
        }
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: &PCWSTR,
        status: HRESULT,
        created: Item<'_>,
    ) -> Result<()> {
        if self.destination.is_none() {
            self.created.record(status, created);
        }
        Ok(())
    }
    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Item<'_>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PreMoveItem(&self, _: u32, _: Item<'_>, _: Item<'_>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Item<'_>,
        parent: Item<'_>,
        _: &PCWSTR,
        status: HRESULT,
        created: Item<'_>,
    ) -> Result<()> {
        self.transfer(parent, status, created);
        Ok(())
    }
    fn PreCopyItem(&self, _: u32, _: Item<'_>, _: Item<'_>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Item<'_>,
        parent: Item<'_>,
        _: &PCWSTR,
        status: HRESULT,
        created: Item<'_>,
    ) -> Result<()> {
        self.transfer(parent, status, created);
        Ok(())
    }
    fn PreDeleteItem(&self, _: u32, _: Item<'_>) -> Result<()> {
        Ok(())
    }
    fn PostDeleteItem(&self, _: u32, _: Item<'_>, _: HRESULT, _: Item<'_>) -> Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Item<'_>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}
