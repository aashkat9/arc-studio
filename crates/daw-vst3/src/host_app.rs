//! The host objects a plugin is given.
#![allow(unsafe_code, non_snake_case)]

use std::ffi::c_void;
use std::sync::Arc;

use vst3::Steinberg::Vst::{
    IAttributeList, IAttributeList_iid, IAudioProcessor_iid, IComponent_iid, IConnectionPoint_iid,
    IEditController_iid, IHostApplication, IHostApplicationTrait, IMessage, IMessage_iid,
    IMidiMapping_iid, IMidiMapping2_iid, IPlugInterfaceSupport, IPlugInterfaceSupportTrait,
    String128,
};
use vst3::Steinberg::{
    IPlugView_iid, IPlugViewContentScaleSupport_iid, TUID, kInvalidArgument, kNoInterface,
    kResultFalse, kResultOk, kResultTrue, tresult,
};
use vst3::{Class, ComWrapper};

use crate::main_thread::MainThreadCell;
use crate::messages::{HostAttributeList, HostMessage, MessagePool};
#[cfg(target_os = "linux")]
use crate::run_loop::{RunLoop, run_loop_of};

const HOST_NAME: &str = "Arc Studio";

pub(crate) struct HostApp {
    thread: MainThreadCell<()>,
    /// The messages of the instance; the host object of a module has none.
    pool: Option<Arc<MessagePool>>,
}

impl HostApp {
    pub(crate) fn new(pool: Option<Arc<MessagePool>>) -> Self {
        Self {
            thread: MainThreadCell::new(()),
            pool,
        }
    }

    /// A message of the pool on any thread; when none is free, only the main thread gets a
    /// new one.
    fn message(&self) -> Option<*mut c_void> {
        let pooled = self.pool.as_ref().and_then(|pool| pool.take());
        let message = pooled.or_else(|| {
            self.thread.is_here().then_some(())?;
            ComWrapper::new(HostMessage::new()).to_com_ptr::<IMessage>()
        });
        if message.is_none()
            && let Some(pool) = &self.pool
        {
            pool.lose();
        }
        message.map(|message| message.into_raw().cast())
    }
}

/// The host object of a module's factory with a run loop, so that a plugin's timers also run
/// while it has no window.
#[cfg(target_os = "linux")]
pub(crate) struct ModuleHost {
    app: HostApp,
    bundle: std::path::PathBuf,
}

#[cfg(target_os = "linux")]
impl ModuleHost {
    pub(crate) fn new(bundle: std::path::PathBuf) -> Self {
        Self {
            app: HostApp::new(None),
            bundle,
        }
    }

    fn list(&self) -> &'static RunLoop {
        RunLoop::of_modules()
    }

    fn bundle(&self) -> Option<&std::path::Path> {
        tracing::debug!(bundle = %self.bundle.display(), "a module uses the run loop");
        Some(&self.bundle)
    }
}

#[cfg(target_os = "linux")]
impl Class for ModuleHost {
    type Interfaces = (
        IHostApplication,
        IPlugInterfaceSupport,
        vst3::Steinberg::Linux::IRunLoop,
    );
}

#[cfg(target_os = "linux")]
run_loop_of!(ModuleHost, list, bundle);

#[cfg(target_os = "linux")]
impl IHostApplicationTrait for ModuleHost {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        // SAFETY: passed on as it came.
        unsafe { self.app.getName(name) }
    }

    unsafe fn createInstance(
        &self,
        cid: *mut TUID,
        iid: *mut TUID,
        object: *mut *mut c_void,
    ) -> tresult {
        // SAFETY: passed on as they came.
        unsafe { self.app.createInstance(cid, iid, object) }
    }
}

#[cfg(target_os = "linux")]
impl IPlugInterfaceSupportTrait for ModuleHost {
    unsafe fn isPlugInterfaceSupported(&self, iid: *const TUID) -> tresult {
        // SAFETY: passed on as it came.
        unsafe { self.app.isPlugInterfaceSupported(iid) }
    }
}

impl Class for HostApp {
    type Interfaces = (IHostApplication, IPlugInterfaceSupport);
}

impl IHostApplicationTrait for HostApp {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        // SAFETY: the plugin gives a `String128` or null.
        let Some(name) = (unsafe { name.as_mut() }) else {
            return kInvalidArgument;
        };
        name.fill(0);
        for (to, from) in name.iter_mut().zip(HOST_NAME.encode_utf16()) {
            *to = from;
        }
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        cid: *mut TUID,
        iid: *mut TUID,
        object: *mut *mut c_void,
    ) -> tresult {
        if cid.is_null() || iid.is_null() || object.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: none is null; the plugin gives two IDs and a place for the result.
        let (cid, iid) = unsafe {
            object.write(std::ptr::null_mut());
            (*cid, *iid)
        };
        let made = if cid == IMessage_iid && iid == IMessage_iid {
            let Some(message) = self.message() else {
                return kResultFalse;
            };
            Some(message)
        } else if cid == IAttributeList_iid && iid == IAttributeList_iid {
            if !self.thread.is_here() {
                return kResultFalse;
            }
            ComWrapper::new(HostAttributeList::new())
                .to_com_ptr::<IAttributeList>()
                .map(|list| list.into_raw().cast::<c_void>())
        } else {
            None
        };
        let Some(made) = made else {
            return kNoInterface;
        };
        // SAFETY: `object` is not null, and the plugin takes over the reference.
        unsafe { object.write(made) };
        kResultOk
    }
}

impl IPlugInterfaceSupportTrait for HostApp {
    unsafe fn isPlugInterfaceSupported(&self, iid: *const TUID) -> tresult {
        // SAFETY: the plugin gives an ID or null.
        let Some(iid) = (unsafe { iid.as_ref() }) else {
            return kInvalidArgument;
        };
        // Only what Arc really calls.
        let supported = [
            IComponent_iid,
            IAudioProcessor_iid,
            IEditController_iid,
            IConnectionPoint_iid,
            IMidiMapping_iid,
            IMidiMapping2_iid,
            IPlugView_iid,
            IPlugViewContentScaleSupport_iid,
        ];
        if supported.contains(iid) {
            kResultTrue
        } else {
            kResultFalse
        }
    }
}
