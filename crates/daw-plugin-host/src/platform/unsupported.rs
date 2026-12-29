//! Systems without plugin windows yet. The thread still sleeps and is woken.

use std::convert::Infallible;
use std::io;
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use super::{FdEvent, ResizeHints, Size, WatchedFd, WindowEvent};

pub(crate) type WindowId = u32;

/// Ends the current or the next [`Waiter::wait`]. The default one wakes nobody.
#[derive(Debug, Clone, Default)]
pub(crate) struct Waker(Option<Thread>);

impl Waker {
    /// Never blocks or allocates, so it is fine from the audio thread.
    pub(crate) fn wake(&self) {
        if let Some(thread) = &self.0 {
            thread.unpark();
        }
    }
}

pub(crate) struct Waiter;

impl Waiter {
    /// Has to be called by the thread that will wait.
    pub(crate) fn new() -> io::Result<(Self, Waker)> {
        Ok((Self, Waker(Some(thread::current()))))
    }

    pub(crate) fn wait(
        &mut self,
        timeout: Option<Duration>,
        _fds: &[WatchedFd],
    ) -> Vec<(usize, FdEvent)> {
        match timeout {
            Some(timeout) => thread::park_timeout(timeout),
            None => thread::park(),
        }
        Vec::new()
    }
}

/// Never exists: there are no windows here.
pub(crate) struct Windows(Infallible);

impl Windows {
    pub(crate) fn connect() -> Result<Self, &'static str> {
        Err("plugin windows are not supported on this system yet")
    }

    pub(crate) fn watched_fd(&self) -> Option<WatchedFd> {
        match self.0 {}
    }

    pub(crate) fn next_timer(&self) -> Option<Instant> {
        match self.0 {}
    }

    pub(crate) fn scale(&self, _window: WindowId) -> f64 {
        match self.0 {}
    }

    pub(crate) fn create(&self, _title: &str) -> io::Result<WindowId> {
        match self.0 {}
    }

    pub(crate) fn resize(
        &self,
        _window: WindowId,
        _size: Size,
        _hints: Option<ResizeHints>,
    ) -> io::Result<()> {
        match self.0 {}
    }

    pub(crate) fn show(&self, _window: WindowId) -> io::Result<()> {
        match self.0 {}
    }

    pub(crate) fn destroy(&self, _window: WindowId) {
        match self.0 {}
    }

    pub(crate) fn take_events(&mut self) -> Vec<WindowEvent> {
        match self.0 {}
    }
}
