//! Calls the test makes on the host's handler, as the plugin's window or threads would.
#![allow(unsafe_code)]

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{ComPtr, ComRef};

/// What the test asks the newest controller to call.
#[derive(Debug, Clone, Copy)]
#[repr(u32)]
pub enum HandlerCall {
    Begin,
    /// The controller sets its own value first, as a window does.
    Perform,
    End,
    /// The flags are passed as the ID.
    Restart,
    Dirty,
}

/// A controller's values, normalized.
pub(crate) type Values = Arc<[AtomicU64; 3]>;

pub(crate) fn values(defaults: [f64; 3]) -> Values {
    Arc::new(defaults.map(|value| AtomicU64::new(value.to_bits())))
}

pub(crate) fn value(values: &Values, id: ParamID) -> f64 {
    values
        .get(id as usize)
        .map_or(0.0, |value| f64::from_bits(value.load(Ordering::SeqCst)))
}

pub(crate) fn set_value(values: &Values, id: ParamID, value: f64) -> bool {
    values
        .get(id as usize)
        .map(|slot| slot.store(value.to_bits(), Ordering::SeqCst))
        .is_some()
}

struct Newest {
    handler: ComPtr<IComponentHandler>,
    values: Values,
}

static NEWEST: Mutex<Option<Newest>> = Mutex::new(None);

/// The controller number the synth maps to its Level parameter.
pub(crate) static MAPPED_CONTROLLER: AtomicU32 = AtomicU32::new(7);

/// Keeps the host's handler for the test, with the values of the controller that got it.
///
/// # Safety
///
/// `handler` must be null or a live component handler.
pub(crate) unsafe fn remember(handler: *mut IComponentHandler, values: &Values) {
    // SAFETY: the caller's promise.
    let handler = unsafe { ComRef::from_raw(handler) }.map(|handler| handler.to_com_ptr());
    *NEWEST.lock().unwrap_or_else(PoisonError::into_inner) = handler.map(|handler| Newest {
        handler,
        values: values.clone(),
    });
}

/// Changes a value of the newest controller, without a word to the host.
pub(crate) fn set_shown(id: ParamID, value: f64) {
    if let Some(newest) = NEWEST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        set_value(&newest.values, id, value);
    }
}

pub(crate) fn forget() {
    // Released outside the lock, since releasing runs host code.
    let newest = NEWEST.lock().unwrap_or_else(PoisonError::into_inner).take();
    drop(newest);
}

/// The host's answer to `call`, made on the calling thread.
pub(crate) fn call(call: u32, id: u32, value: f64) -> tresult {
    let newest = NEWEST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|newest| (newest.handler.clone(), newest.values.clone()));
    let Some((handler, values)) = newest else {
        return kNotInitialized;
    };
    // SAFETY: we hold a reference to the handler.
    unsafe {
        match call {
            0 => handler.beginEdit(id),
            1 => {
                set_value(&values, id, value);
                handler.performEdit(id, value)
            }
            2 => handler.endEdit(id),
            3 => handler.restartComponent(id as int32),
            _ => handler
                .cast::<IComponentHandler2>()
                .map_or(kNoInterface, |handler| handler.setDirty(1)),
        }
    }
}
