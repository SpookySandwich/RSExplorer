//! What a Shell command can ask of the window that offers it. Some handlers, Defender's scan
//! among them, keep their row to themselves when nobody can name a window for their dialogs.
use std::ffi::c_void;
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, HWND},
        System::{
            Com::{
                IErrorLog, IServiceProvider, IServiceProvider_Impl,
                StructuredStorage::{IPropertyBag, IPropertyBag_Impl},
            },
            Ole::{IObjectWithSite, IOleWindow, IOleWindow_Impl},
            Variant::VARIANT,
        },
    },
    core::{BOOL, GUID, IUnknown, Interface, PCWSTR, Ref, Result, implement},
};

/// What one of Windows' own commands can read of its entry in the registry: nothing, which
/// leaves it as it is.
#[implement(IPropertyBag)]
pub(crate) struct NoProperties;

impl IPropertyBag_Impl for NoProperties_Impl {
    fn Read(&self, _: &PCWSTR, _: *mut VARIANT, _: Ref<IErrorLog>) -> Result<()> {
        Err(E_INVALIDARG.into())
    }
    fn Write(&self, _: &PCWSTR, _: *const VARIANT) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

#[implement(IOleWindow, IServiceProvider)]
struct Site(HWND);

impl IOleWindow_Impl for Site_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(self.0)
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IServiceProvider_Impl for Site_Impl {
    fn QueryService(&self, _: *const GUID, _: *const GUID, object: *mut *mut c_void) -> Result<()> {
        if !object.is_null() {
            unsafe { *object = std::ptr::null_mut() };
        }
        Err(E_NOINTERFACE.into())
    }
}

/// Lends `window` to a command object. The object lets go of it again when this is dropped, so
/// the two cannot keep each other alive.
pub(crate) struct Lent(Option<IObjectWithSite>);

impl Lent {
    pub(crate) fn to(object: &impl Interface, window: HWND) -> Self {
        let object = object
            .cast::<IObjectWithSite>()
            .ok()
            .filter(|_| !window.is_invalid());
        if let Some(object) = &object {
            let site: IUnknown = Site(window).into();
            let _ = unsafe { object.SetSite(&site) };
        }
        Self(object)
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        if let Some(object) = &self.0 {
            let _ = unsafe { object.SetSite(None) };
        }
    }
}
