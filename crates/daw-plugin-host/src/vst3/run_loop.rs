//! The run loop that VST3 modules are offered: their timers and descriptors, with or without a
//! window. `daw-plugin-main` runs it.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use daw_vst3::RunLoop;

use crate::platform::Waker;

/// Makes this thread the one that runs the loop. `hung` is the bundle whose entries the thread
/// before this one died over.
pub(crate) fn claim(waker: Waker, hung: Option<&Path>) {
    RunLoop::of_modules().claim(Arc::new(move || waker.wake()), hung);
}

pub(crate) fn next_due() -> Option<Instant> {
    RunLoop::of_modules().next_due()
}

pub(crate) fn run_due(now: Instant) {
    RunLoop::of_modules().run_due(now);
}

/// The descriptors to watch for reading.
pub(crate) fn fds() -> Vec<i32> {
    RunLoop::of_modules().fds()
}

pub(crate) fn fd_ready(fd: i32) {
    RunLoop::of_modules().fd_ready(fd);
}

pub(crate) fn forget_fd(fd: i32) {
    RunLoop::of_modules().forget_fd(fd);
}
