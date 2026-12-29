//! Data one caller at a time can reach. A second call fails at once instead of waiting, so
//! the audio thread can use it whatever a plugin does.
#![allow(unsafe_code)]

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct TryCell<T> {
    in_use: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: `value` is only reached by the one caller that holds `in_use`.
unsafe impl<T: Send> Sync for TryCell<T> {}

/// Releases the flag, also when the closure panics.
struct Release<'a>(&'a AtomicBool);

impl Drop for Release<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl<T> TryCell<T> {
    pub(crate) fn new(value: T) -> Self {
        Self {
            in_use: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    /// Runs `f` on the value. `None` while another call holds it.
    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        self.in_use
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()?;
        let _release = Release(&self.in_use);
        // SAFETY: the flag is ours, so no other reference to the value exists.
        Some(f(unsafe { &mut *self.value.get() }))
    }
}
