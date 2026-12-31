//! What a plugin asks of the host, in any format. Its callbacks only write here; the plugin
//! thread does the work after the plugin's call has returned.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::host::{Mailbox, Message};
use crate::platform::{Size, WatchedFd};

/// The shortest period a plugin's timer may have.
const MIN_TIMER_PERIOD: Duration = Duration::from_millis(10);

/// Plugins that change many values may say so for each one, so they are read a little later.
const RESCAN_DELAY: Duration = Duration::from_millis(100);

struct Timer {
    id: u32,
    period: Duration,
    due: Instant,
}

/// What a plugin asks on its main thread. Shared with the plugin's callbacks by `Rc`.
#[derive(Default)]
pub(crate) struct MainRequests {
    timers: RefCell<Vec<Timer>>,
    next_timer_id: Cell<u32>,
    fds: RefCell<Vec<WatchedFd>>,
    dirty: Cell<bool>,
    /// The plugin's answer about overlapping notes may differ now.
    note_support_changed: Cell<bool>,
    /// When to read the values that the plugin says it changed.
    rescan_due: Cell<Option<Instant>>,
    /// Whether it may now show the same values as other text.
    texts_changed: Cell<bool>,
}

impl MainRequests {
    /// Returns the ID that [`Self::take_due`] names the timer by.
    pub(crate) fn add_timer(&self, period_ms: u32) -> u32 {
        let id = self.next_timer_id.get();
        self.next_timer_id.set(id.wrapping_add(1));
        let period = Duration::from_millis(u64::from(period_ms)).max(MIN_TIMER_PERIOD);
        self.timers.borrow_mut().push(Timer {
            id,
            period,
            due: Instant::now() + period,
        });
        id
    }

    pub(crate) fn remove_timer(&self, id: u32) {
        self.timers.borrow_mut().retain(|timer| timer.id != id);
    }

    /// Replaces what was asked about the same descriptor before.
    #[cfg(target_os = "linux")]
    pub(crate) fn watch_fd(&self, watched: WatchedFd) {
        self.forget_fd(watched.fd);
        self.fds.borrow_mut().push(watched);
    }

    /// `false` when the descriptor is not watched.
    #[cfg(target_os = "linux")]
    pub(crate) fn change_fd(&self, changed: WatchedFd) -> bool {
        let mut fds = self.fds.borrow_mut();
        let Some(watched) = fds.iter_mut().find(|watched| watched.fd == changed.fd) else {
            return false;
        };
        *watched = changed;
        true
    }

    pub(crate) fn forget_fd(&self, fd: i32) {
        self.fds.borrow_mut().retain(|watched| watched.fd != fd);
    }

    pub(crate) fn watched_fds(&self) -> Vec<WatchedFd> {
        self.fds.borrow().clone()
    }

    pub(crate) fn mark_dirty(&self) {
        self.dirty.set(true);
    }

    /// Whether the plugin marked its state dirty since this was last asked.
    pub(crate) fn take_dirty(&self) -> bool {
        self.dirty.take()
    }

    pub(crate) fn change_note_support(&self) {
        self.note_support_changed.set(true);
    }

    pub(crate) fn take_note_support_changed(&self) -> bool {
        self.note_support_changed.take()
    }

    pub(crate) fn request_rescan(&self) {
        if self.rescan_due.get().is_none() {
            self.rescan_due.set(Some(Instant::now() + RESCAN_DELAY));
        }
    }

    /// The texts of the values changed. Told with the rescan that this asks for.
    pub(crate) fn change_texts(&self) {
        self.texts_changed.set(true);
        self.request_rescan();
    }

    pub(crate) fn take_texts_changed(&self) -> bool {
        self.texts_changed.take()
    }

    pub(crate) fn rescan_due(&self) -> Option<Instant> {
        self.rescan_due.get()
    }

    pub(crate) fn take_rescan(&self) {
        self.rescan_due.take();
    }

    /// When the first timer or rescan is due.
    pub(crate) fn next_due(&self) -> Option<Instant> {
        let timers = self.timers.borrow();
        let timers = timers.iter().map(|timer| timer.due);
        timers.chain(self.rescan_due.get()).min()
    }

    /// The timers that are due at `now`, each set to its next time. The borrow ends before the
    /// plugin is called, which may register or remove a timer.
    pub(crate) fn take_due(&self, now: Instant) -> Vec<u32> {
        self.timers
            .borrow_mut()
            .iter_mut()
            .filter(|timer| timer.due <= now)
            .map(|timer| {
                timer.due = now + timer.period;
                timer.id
            })
            .collect()
    }
}

/// What a plugin asks from any thread. Shared with the plugin's callbacks by `Arc`.
pub(crate) struct SharedRequests {
    key: u64,
    mailbox: Mailbox,
    callback_requested: AtomicBool,
    restart_requested: AtomicBool,
    pub(crate) editor: EditorRequests,
}

impl SharedRequests {
    pub(crate) fn new(key: u64, mailbox: Mailbox) -> Self {
        Self {
            key,
            mailbox,
            callback_requested: AtomicBool::new(false),
            restart_requested: AtomicBool::new(false),
            editor: EditorRequests::default(),
        }
    }

    pub(crate) fn request_restart(&self) {
        self.send_once(
            &self.restart_requested,
            Message::RestartRequested { key: self.key },
        );
    }

    pub(crate) fn request_callback(&self) {
        self.send_once(
            &self.callback_requested,
            Message::Callback { key: self.key },
        );
    }

    /// Lets the next `request_callback` queue a new callback.
    pub(crate) fn callback_started(&self) {
        self.callback_requested.store(false, Ordering::Release);
    }

    /// Lets the next `request_restart` queue a new message.
    pub(crate) fn restart_received(&self) {
        self.restart_requested.store(false, Ordering::Release);
    }

    /// Has the plugin thread look at the editor requests.
    pub(crate) fn wake(&self) {
        self.mailbox.wake();
    }

    /// What the plugin asked for about its editor since the last call.
    pub(crate) fn take_editor_requests(&self) -> Requested {
        self.editor.take()
    }

    /// Queues `message` once until `pending` is cleared. Never blocks or allocates, so it is
    /// fine from the audio thread.
    fn send_once(&self, pending: &AtomicBool, message: Message) {
        if pending.swap(true, Ordering::AcqRel) {
            return;
        }
        if self.mailbox.try_send(message).is_err() {
            pending.store(false, Ordering::Release);
        }
    }
}

/// What a plugin asked for about its editor, from any thread. It is done after the plugin's
/// call has returned.
#[derive(Debug, Default)]
pub(crate) struct EditorRequests {
    /// The width in the upper half and the height in the lower. Zero when there is none.
    size: AtomicU64,
    hints_changed: AtomicBool,
    hide: AtomicBool,
    closed: AtomicBool,
}

impl EditorRequests {
    pub(crate) fn resize(&self, size: Size) {
        let packed = u64::from(size.width) << 32 | u64::from(size.height);
        self.size.store(packed, Ordering::Release);
    }

    pub(crate) fn hints_changed(&self) {
        self.hints_changed.store(true, Ordering::Release);
    }

    pub(crate) fn hide(&self) {
        self.hide.store(true, Ordering::Release);
    }

    pub(crate) fn closed(&self) {
        self.closed.store(true, Ordering::Release);
    }

    pub(crate) fn take(&self) -> Requested {
        let packed = self.size.swap(0, Ordering::AcqRel);
        let size = Size {
            width: (packed >> 32) as u32,
            height: packed as u32,
        };
        Requested {
            size: (size.width > 0 && size.height > 0).then_some(size),
            hints_changed: self.hints_changed.swap(false, Ordering::AcqRel),
            close: self.hide.swap(false, Ordering::AcqRel)
                | self.closed.swap(false, Ordering::AcqRel),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Requested {
    pub(crate) size: Option<Size>,
    pub(crate) hints_changed: bool,
    /// The plugin's window is gone, or it wants it to be.
    pub(crate) close: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_due_timer_moves_on() {
        let requests = MainRequests::default();
        let id = requests.add_timer(20);
        let later = Instant::now() + Duration::from_secs(1);

        assert_eq!(requests.take_due(later), [id]);
        assert!(requests.take_due(later).is_empty());
        assert_eq!(requests.next_due(), Some(later + Duration::from_millis(20)));
    }
}
