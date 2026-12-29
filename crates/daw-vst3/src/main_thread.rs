//! Data that only the thread that made it can reach. A plugin may call our objects from
//! anywhere.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};

thread_local!(static HERE: Cell<u8> = const { Cell::new(0) });

/// Tells threads apart by the address of a thread-local. Unlike `thread::current()`, it never
/// allocates, not even on a thread Rust did not start. An address is used again only after its
/// thread has ended.
pub(crate) fn thread_mark() -> usize {
    HERE.with(|here| std::ptr::from_ref(here) as usize)
}

pub(crate) struct MainThreadCell<T: Send> {
    owner: usize,
    value: RefCell<T>,
}

// SAFETY: `owner` is never written, and `value` with its borrow flag is only touched after
// `with` has checked that this is the owner's thread. Dropping elsewhere is covered by `Send`.
unsafe impl<T: Send> Sync for MainThreadCell<T> {}

impl<T: Send> MainThreadCell<T> {
    pub(crate) fn new(value: T) -> Self {
        Self {
            owner: thread_mark(),
            value: RefCell::new(value),
        }
    }

    /// Whether this is the thread that made the cell.
    pub(crate) fn is_here(&self) -> bool {
        thread_mark() == self.owner
    }

    /// Runs `f` on the value. `None` on another thread, or when the value is already borrowed:
    /// a plugin may call back into us, and a panic there would end the process.
    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        if !self.is_here() {
            return None;
        }
        let mut value = self.value.try_borrow_mut().ok()?;
        Some(f(&mut value))
    }
}
