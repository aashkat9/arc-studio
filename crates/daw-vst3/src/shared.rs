//! What the two halves of one plugin share: atomics only, so that any thread may use it and the
//! audio thread never waits.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use vst3::Steinberg::Vst::kNoParamId;

use crate::values::{LatestValues, ParamIds};

/// Called from any thread, also from the audio thread: it must not block or allocate.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

pub(crate) const CHANNELS: usize = 16;
/// 128 MIDI controllers, aftertouch and pitch bend.
pub(crate) const CONTROLLERS: usize = 130;

/// The tables, made once the parameters are known.
pub(crate) struct Params {
    pub(crate) ids: ParamIds,
    /// Values the controller has not heard of.
    pub(crate) to_controller: LatestValues,
    /// The window's edits made on a wrong thread.
    pub(crate) late_edits: LatestValues,
    /// The window's edits that are not in the ring.
    pub(crate) edit_overflow: LatestValues,
    /// The number of each parameter's newest edit, and of the newest one the processor took.
    sent: Box<[AtomicU32]>,
    applied: Box<[AtomicU32]>,
}

impl Params {
    fn new(ids: ParamIds) -> Self {
        let len = ids.len();
        let numbers = || {
            std::iter::repeat_with(AtomicU32::default)
                .take(len)
                .collect()
        };
        Self {
            to_controller: LatestValues::new(len),
            late_edits: LatestValues::new(len),
            edit_overflow: LatestValues::new(len),
            sent: numbers(),
            applied: numbers(),
            ids,
        }
    }

    pub(crate) fn next_edit(&self, index: usize) -> u32 {
        self.sent[index]
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1)
    }

    pub(crate) fn newest_edit(&self, index: usize) -> u32 {
        self.sent[index].load(Ordering::Acquire)
    }

    /// Records that the processor has queued edit `number`, after which no older value of the
    /// parameter is passed to the controller.
    pub(crate) fn edit_applied(&self, index: usize, number: u32) {
        self.to_controller.clear(index);
        self.applied[index].store(number, Ordering::Release);
    }

    /// Whether the processor has taken every edit of the parameter.
    pub(crate) fn edits_applied(&self, index: usize) -> bool {
        self.applied[index].load(Ordering::Acquire) == self.newest_edit(index)
    }

    /// Drops everything on its way, when a loaded state replaces it.
    pub(crate) fn forget_values(&self) {
        self.to_controller.clear_all();
        self.late_edits.clear_all();
        self.edit_overflow.clear_all();
        for (applied, sent) in self.applied.iter().zip(&self.sent) {
            applied.store(sent.load(Ordering::Acquire), Ordering::Release);
        }
    }
}

pub(crate) struct Shared {
    // shortcut: the parameters are those of creation; a plugin that adds some later needs new
    // tables, when restarts are handled.
    params: OnceLock<Params>,
    midi_map: Box<[AtomicU32]>,
    /// The flags of `restartComponent` since the last update.
    restart: AtomicI32,
    dirty: AtomicBool,
    /// The start or end of a gesture did not reach the processor.
    gesture_lost: AtomicBool,
    lost_messages: AtomicU32,
    woken: AtomicBool,
    /// How many calls of ours into the controller are running.
    quiet: AtomicU32,
    wake: Wake,
}

/// While it lives, what the plugin reports back from the main thread is our own doing.
pub(crate) struct Quiet(Arc<Shared>);

impl Drop for Quiet {
    fn drop(&mut self) {
        self.0.quiet.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Shared {
    pub(crate) fn new(wake: Wake) -> Arc<Self> {
        Arc::new(Self {
            params: OnceLock::new(),
            midi_map: std::iter::repeat_with(|| AtomicU32::new(kNoParamId))
                .take(CHANNELS * CONTROLLERS)
                .collect(),
            restart: AtomicI32::new(0),
            dirty: AtomicBool::new(false),
            gesture_lost: AtomicBool::new(false),
            lost_messages: AtomicU32::new(0),
            woken: AtomicBool::new(false),
            quiet: AtomicU32::new(0),
            wake,
        })
    }

    pub(crate) fn set_params(&self, ids: Vec<u32>) {
        // Set once, at creation.
        let _ = self.params.set(Params::new(ParamIds::new(ids)));
    }

    pub(crate) fn params(&self) -> Option<&Params> {
        self.params.get()
    }

    /// Wakes the host, once until it updates.
    pub(crate) fn wake(&self) {
        if !self.woken.swap(true, Ordering::AcqRel) {
            (self.wake)();
        }
    }

    /// What wakes the host, for what asks outside the flags of this struct.
    #[cfg(target_os = "linux")]
    pub(crate) fn wake_fn(&self) -> Wake {
        Arc::clone(&self.wake)
    }

    pub(crate) fn allow_wake(&self) {
        self.woken.swap(false, Ordering::AcqRel);
    }

    pub(crate) fn quiet(self: &Arc<Self>) -> Quiet {
        self.quiet.fetch_add(1, Ordering::Relaxed);
        Quiet(Arc::clone(self))
    }

    pub(crate) fn is_quiet(&self) -> bool {
        self.quiet.load(Ordering::Relaxed) != 0
    }

    pub(crate) fn request_restart(&self, flags: i32) {
        self.restart.fetch_or(flags, Ordering::AcqRel);
        self.wake();
    }

    pub(crate) fn take_restart(&self) -> i32 {
        self.restart.swap(0, Ordering::AcqRel)
    }

    pub(crate) fn set_dirty(&self) {
        self.dirty.store(true, Ordering::Release);
        self.wake();
    }

    pub(crate) fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn lose_gesture(&self) {
        self.gesture_lost.store(true, Ordering::Release);
    }

    pub(crate) fn take_gesture_lost(&self) -> bool {
        self.gesture_lost.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn lose_message(&self) {
        self.lost_messages.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn take_lost_messages(&self) -> u32 {
        self.lost_messages.swap(0, Ordering::Relaxed)
    }

    /// The parameter that a MIDI controller moves.
    pub(crate) fn mapped(&self, channel: usize, controller: usize) -> Option<u32> {
        let id = self.midi_map[channel * CONTROLLERS + controller].load(Ordering::Relaxed);
        (id != kNoParamId).then_some(id)
    }

    /// Replaces the MIDI map in place, one entry at a time.
    pub(crate) fn set_midi_map(&self, map: &[u32]) {
        for (entry, id) in self.midi_map.iter().zip(map) {
            entry.store(*id, Ordering::Relaxed);
        }
    }
}
