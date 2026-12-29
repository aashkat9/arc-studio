//! Makes the callback threads realtime, then watches the output callback. A callback that runs
//! far too long, which takes a plugin, loses that priority. On Linux, priority from rtkit comes
//! with a hard limit of 200 ms on how long a thread may compute without sleeping, and going over
//! it ends the program. Priority set directly has no limit, and a callback that never returned
//! would take a core from the rest of the system.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::realtime::CallbackThread;
use crate::status::AudioStatusEvent;

/// A callback running this long loses its realtime priority.
const TOO_LONG: Duration = Duration::from_millis(100);
/// One running this long is taken to never return.
const STUCK_AFTER: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(20);

/// When the callback that is running began.
#[derive(Debug)]
pub(crate) struct CallbackClock {
    epoch: Instant,
    /// Nanoseconds after `epoch`. Zero between callbacks.
    began: AtomicU64,
    /// The `began` of the callback that lost its priority. Zero once that has been told.
    stalled: AtomicU64,
}

impl CallbackClock {
    pub(crate) fn new() -> Self {
        Self {
            epoch: Instant::now(),
            began: AtomicU64::new(0),
            stalled: AtomicU64::new(0),
        }
    }

    fn now(&self) -> u64 {
        // Never zero, which means idle. A `u64` of nanoseconds lasts for centuries.
        (self.epoch.elapsed().as_nanos() as u64).max(1)
    }

    pub(crate) fn begin(&self) {
        self.began.store(self.now(), Ordering::Relaxed);
    }

    pub(crate) fn end(&self) {
        // `Release`, so whoever sees the callback over also sees what it did.
        self.began.store(0, Ordering::Release);
    }

    /// The running callback and how long it has taken. `None` between callbacks.
    fn running(&self) -> Option<(u64, Duration)> {
        let began = self.began.load(Ordering::Acquire);
        let taken = Duration::from_nanos(self.now().saturating_sub(began));
        (began != 0).then_some((began, taken))
    }

    /// What the control thread has to do something about, if anything. Each demotion is told
    /// once: as over, or as stuck.
    pub(crate) fn take_event(&self) -> Option<AudioStatusEvent> {
        let stalled = self.stalled.load(Ordering::Acquire);
        if stalled == 0 {
            return None;
        }
        // A slow plugin may be at it again already, so another callback running means this
        // one returned.
        let event = match self.running() {
            Some((began, taken)) if began == stalled => {
                if taken < STUCK_AFTER {
                    // It may still return.
                    return None;
                }
                AudioStatusEvent::CallbackStuck
            }
            _ => AudioStatusEvent::CallbackOverran,
        };
        self.stalled.store(0, Ordering::Release);
        Some(event)
    }
}

/// The watching thread. It stops when this is dropped.
pub(crate) struct Watchdog {
    stop: Arc<AtomicBool>,
    watcher: Option<JoinHandle<()>>,
}

impl Watchdog {
    /// `promote` lists the threads to make realtime once they have been noted.
    pub(crate) fn watch(
        clock: Arc<CallbackClock>,
        callback: Arc<CallbackThread>,
        promote: Vec<Arc<CallbackThread>>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let spawned = thread::Builder::new()
            .name("daw-watchdog".to_owned())
            .spawn(move || {
                let mut demoted = false;
                while !stopped.load(Ordering::Relaxed) {
                    thread::park_timeout(POLL);
                    for thread in &promote {
                        thread.promote();
                    }
                    let too_long = clock.running().filter(|(_, taken)| *taken >= TOO_LONG);
                    if let Some((began, _)) = too_long
                        && !demoted
                    {
                        callback.demote();
                        clock.stalled.store(began, Ordering::Release);
                        // The thread stays demoted, so once is enough for this stream.
                        demoted = true;
                    }
                }
            });
        if let Err(error) = &spawned {
            tracing::warn!(%error, "no audio watchdog, so the audio threads are not realtime");
        }
        Self {
            stop,
            watcher: spawned.ok(),
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(watcher) = self.watcher.take() {
            watcher.thread().unpark();
            let _ = watcher.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_callback_that_runs_too_long_is_told_once_it_returns() {
        let clock = Arc::new(CallbackClock::new());
        // No thread was noted, so demoting does nothing.
        let _watchdog = Watchdog::watch(Arc::clone(&clock), Arc::default(), Vec::new());

        clock.begin();
        clock.end();
        thread::sleep(POLL * 2);
        assert_eq!(clock.take_event(), None);

        clock.begin();
        thread::sleep(TOO_LONG * 2);
        assert_eq!(clock.take_event(), None);
        clock.end();

        assert_eq!(clock.take_event(), Some(AudioStatusEvent::CallbackOverran));
        assert_eq!(clock.take_event(), None);
    }

    #[test]
    fn a_callback_that_returned_is_told_while_the_next_one_runs() {
        let clock = Arc::new(CallbackClock::new());
        let _watchdog = Watchdog::watch(Arc::clone(&clock), Arc::default(), Vec::new());

        clock.begin();
        thread::sleep(TOO_LONG * 2);
        clock.end();
        clock.begin();

        assert_eq!(clock.take_event(), Some(AudioStatusEvent::CallbackOverran));
    }
}
