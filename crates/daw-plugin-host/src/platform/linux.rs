//! Sleeping in `poll`, woken through an `eventfd`.

#![allow(unsafe_code)]

use std::io;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::sync::Arc;
use std::time::Duration;

use rustix::event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll};
use rustix::io::Errno;

use super::{FdEvent, Ready, WatchedFd};

/// Ends the current or the next [`Waiter::wait`]. The default one wakes nobody.
#[derive(Debug, Clone, Default)]
pub(crate) struct Waker(Option<Arc<OwnedFd>>);

impl Waker {
    /// One system call that never blocks or allocates, so it is fine from the audio thread.
    pub(crate) fn wake(&self) {
        if let Some(event) = &self.0 {
            // It fails only when the counter is full, and then the thread is being woken anyway.
            let _ = rustix::io::write(event, &1_u64.to_ne_bytes());
        }
    }
}

pub(crate) struct Waiter {
    event: Arc<OwnedFd>,
}

impl Waiter {
    pub(crate) fn new() -> io::Result<(Self, Waker)> {
        let event = Arc::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?);
        let waker = Waker(Some(Arc::clone(&event)));
        Ok((Self { event }, waker))
    }

    /// Sleeps until it is woken, `timeout` passes or something happens to one of `fds`. Returns
    /// those with their place in `fds`. It may also return early for no reason.
    pub(crate) fn wait(
        &mut self,
        timeout: Option<Duration>,
        fds: &[WatchedFd],
    ) -> Vec<(usize, FdEvent)> {
        let mut polled = Vec::with_capacity(fds.len() + 1);
        polled.push(PollFd::new(&self.event, PollFlags::IN));
        // `borrow_raw` does not allow -1.
        let watched: Vec<usize> = (0..fds.len()).filter(|&index| fds[index].fd >= 0).collect();
        for &index in &watched {
            // SAFETY: the descriptor is not -1, and the borrow ends with this call. Between
            // registering and unregistering it the plugin owns it and keeps it open. If the
            // plugin breaks that, `poll` reports a closed descriptor and nothing else uses it.
            let fd = unsafe { BorrowedFd::borrow_raw(fds[index].fd) };
            polled.push(PollFd::from_borrowed_fd(fd, poll_flags(fds[index])));
        }

        let timeout = timeout.map(|timeout| Timespec {
            tv_sec: i64::try_from(timeout.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: timeout.subsec_nanos().into(),
        });
        match poll(&mut polled, timeout.as_ref()) {
            Ok(_) => {}
            // The caller has a look around and waits again.
            Err(Errno::INTR) => return Vec::new(),
            Err(error) => {
                tracing::error!(%error, "the plugin thread could not wait");
                std::thread::sleep(Duration::from_millis(10));
                return Vec::new();
            }
        }
        // Emptied before the caller reads its queue, so a later message wakes the next wait.
        let _ = rustix::io::read(&self.event, &mut [0_u8; 8]);

        watched
            .into_iter()
            .zip(&polled[1..])
            .filter_map(|(index, polled)| Some((index, fd_event(polled.revents())?)))
            .collect()
    }
}

fn poll_flags(watched: WatchedFd) -> PollFlags {
    let mut wanted = PollFlags::empty();
    // Errors are always reported.
    if watched.read {
        wanted |= PollFlags::IN;
    }
    if watched.write {
        wanted |= PollFlags::OUT;
    }
    wanted
}

fn fd_event(happened: PollFlags) -> Option<FdEvent> {
    if happened.contains(PollFlags::NVAL) {
        return Some(FdEvent::Closed);
    }
    let ready = Ready {
        // The other end hanging up is read as the end of the stream.
        read: happened.intersects(PollFlags::IN | PollFlags::HUP),
        write: happened.contains(PollFlags::OUT),
        error: happened.intersects(PollFlags::ERR | PollFlags::HUP),
    };
    (ready.read || ready.write || ready.error).then_some(FdEvent::Ready(ready))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::time::Instant;

    use super::*;

    const LONG: Option<Duration> = Some(Duration::from_secs(30));
    const READABLE: Ready = Ready {
        read: true,
        write: false,
        error: false,
    };

    fn reading(fd: i32) -> WatchedFd {
        WatchedFd {
            fd,
            read: true,
            write: false,
        }
    }

    #[test]
    fn a_wake_before_the_wait_is_not_lost_and_counts_once() {
        let (mut waiter, waker) = Waiter::new().unwrap();
        waker.wake();
        waker.wake();

        let start = Instant::now();
        waiter.wait(LONG, &[]);
        assert!(start.elapsed() < Duration::from_secs(10));

        let start = Instant::now();
        waiter.wait(Some(Duration::from_millis(50)), &[]);
        assert!(start.elapsed() >= Duration::from_millis(50));
    }

    #[test]
    fn a_readable_descriptor_is_reported_and_a_quiet_one_is_not() {
        let (mut waiter, _waker) = Waiter::new().unwrap();
        let (quiet, _quiet_end) = UnixStream::pair().unwrap();
        let (busy, mut busy_end) = UnixStream::pair().unwrap();
        busy_end.write_all(b"x").unwrap();

        let fds = [reading(quiet.as_raw_fd()), reading(busy.as_raw_fd())];

        assert_eq!(waiter.wait(LONG, &fds), [(1, FdEvent::Ready(READABLE))]);
    }

    #[test]
    fn a_descriptor_that_is_not_open_is_reported_as_closed() {
        let (mut waiter, _waker) = Waiter::new().unwrap();

        // Far above any descriptor this process has open.
        assert_eq!(
            waiter.wait(LONG, &[reading(1_000_000)]),
            [(0, FdEvent::Closed)]
        );
    }
}
