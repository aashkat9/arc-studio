//! A thread that Rust did not start, as a plugin's own threads are.
#![allow(unsafe_code)]

use std::ffi::c_void;

/// What the new thread runs.
#[repr(C)]
struct Work {
    run: unsafe extern "C" fn(*mut c_void),
    data: *mut c_void,
}

/// Runs `run(data)` on a thread of the system's and waits for it. `false` if none started.
///
/// # Safety
///
/// `run(data)` must be sound on another thread while the caller waits.
#[unsafe(no_mangle)]
unsafe extern "C" fn ArcTestOnForeignThread(
    run: unsafe extern "C" fn(*mut c_void),
    data: *mut c_void,
) -> bool {
    let mut work = Work { run, data };
    // SAFETY: `work` lives until the thread has been waited for.
    unsafe { system::run_and_wait(&mut work) }
}

#[cfg(unix)]
mod system {
    use std::ffi::{c_int, c_ulong, c_void};

    use super::Work;

    type Start = extern "C" fn(*mut c_void) -> *mut c_void;

    unsafe extern "C" {
        fn pthread_create(
            thread: *mut c_ulong,
            attributes: *const c_void,
            start: Start,
            data: *mut c_void,
        ) -> c_int;
        fn pthread_join(thread: c_ulong, result: *mut *mut c_void) -> c_int;
    }

    extern "C" fn start(work: *mut c_void) -> *mut c_void {
        // SAFETY: `run_and_wait` passes a `Work`, and the caller promised the call is sound.
        unsafe {
            let work = &*work.cast::<Work>();
            (work.run)(work.data);
        }
        std::ptr::null_mut()
    }

    /// # Safety
    ///
    /// `work.run(work.data)` must be sound on another thread.
    pub(super) unsafe fn run_and_wait(work: &mut Work) -> bool {
        let mut thread = 0;
        let work = std::ptr::from_mut(work).cast::<c_void>();
        // SAFETY: the thread is joined before `work` goes away.
        unsafe {
            pthread_create(&mut thread, std::ptr::null(), start, work) == 0
                && pthread_join(thread, std::ptr::null_mut()) == 0
        }
    }
}

#[cfg(windows)]
mod system {
    use std::ffi::c_void;

    use super::Work;

    type Start = extern "system" fn(*mut c_void) -> u32;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateThread(
            attributes: *const c_void,
            stack_size: usize,
            start: Start,
            data: *mut c_void,
            flags: u32,
            id: *mut u32,
        ) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    extern "system" fn start(work: *mut c_void) -> u32 {
        // SAFETY: `run_and_wait` passes a `Work`, and the caller promised the call is sound.
        unsafe {
            let work = &*work.cast::<Work>();
            (work.run)(work.data);
        }
        0
    }

    /// # Safety
    ///
    /// `work.run(work.data)` must be sound on another thread.
    pub(super) unsafe fn run_and_wait(work: &mut Work) -> bool {
        let work = std::ptr::from_mut(work).cast::<c_void>();
        // SAFETY: the thread is waited for, without a time limit, before `work` goes away.
        unsafe {
            let thread = CreateThread(std::ptr::null(), 0, start, work, 0, std::ptr::null_mut());
            if thread.is_null() {
                return false;
            }
            let waited = WaitForSingleObject(thread, u32::MAX) == 0;
            CloseHandle(thread);
            waited
        }
    }
}
