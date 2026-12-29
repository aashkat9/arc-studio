//! What a plugin's own editor changes, on its way from the audio thread to the control thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rtrb::{Consumer, Producer, RingBuffer};

/// What the user does to a parameter in the plugin's own editor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PluginEdit {
    /// A knob was grabbed.
    Begin { param: u32 },
    Value {
        param: u32,
        value: f64,
        /// False for a change that comes from something Arc records anyway, such as MIDI.
        recorded: bool,
    },
    /// The knob was let go.
    End { param: u32 },
}

/// How many edits can wait for the control thread.
const EDIT_QUEUE: usize = 1024;

/// The audio thread's end of a plugin's edits. Never allocates or blocks.
pub(crate) struct PluginOutput {
    edits: Producer<PluginEdit>,
    lost: Arc<AtomicBool>,
}

/// The control thread's end.
pub(crate) struct PluginEdits {
    edits: Consumer<PluginEdit>,
    lost: Arc<AtomicBool>,
}

pub(crate) fn plugin_output() -> (PluginOutput, PluginEdits) {
    let (producer, consumer) = RingBuffer::new(EDIT_QUEUE);
    let lost = Arc::new(AtomicBool::new(false));
    let output = PluginOutput {
        edits: producer,
        lost: Arc::clone(&lost),
    };
    let edits = PluginEdits {
        edits: consumer,
        lost,
    };
    (output, edits)
}

impl PluginOutput {
    /// `false` when the queue is full; the control thread then learns that edits were lost.
    pub(crate) fn push(&mut self, edit: PluginEdit) -> bool {
        let pushed = self.edits.push(edit).is_ok();
        if !pushed {
            self.lose();
        }
        pushed
    }

    /// Tells the control thread that edits were lost.
    pub(crate) fn lose(&mut self) {
        self.lost.store(true, Ordering::Release);
    }
}

impl PluginEdits {
    pub(crate) fn next(&mut self) -> Option<PluginEdit> {
        self.edits.pop().ok()
    }

    /// Whether some did not fit since this was last asked.
    pub(crate) fn take_lost(&self) -> bool {
        self.lost.swap(false, Ordering::AcqRel)
    }

    /// Whether the node is gone, so that nothing more comes.
    pub(crate) fn is_finished(&self) -> bool {
        self.edits.is_abandoned() && self.edits.is_empty()
    }
}
