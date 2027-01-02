//! The audio half of one plugin instance, in any format. Nothing here allocates, locks or
//! waits.

use daw_dsp::{Event, SideBuffer, TransportInfo};

use crate::clap::processor::ClapProcessor;
use crate::events::PluginOutput;
use crate::vst3::processor::Vst3NodeProcessor;

/// Whether the queued events keep their notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Notes {
    Send,
    Drop,
}

/// Why a block was not processed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessFault {
    /// The plugin refused to start processing, so no later block can work either.
    NotStarted,
    Failed,
}

/// How long a plugin says it sounds on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tail {
    Samples(u32),
    Infinite,
}

pub(crate) enum Processor {
    Clap(ClapProcessor),
    Vst3(Vst3NodeProcessor),
}

/// It goes to the audio thread and back.
const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<Processor>();
};

impl Processor {
    /// Sets what the next call gets. CLAP replaces what waits; VST3 keeps what the last call
    /// did not take, and adds what was done in the plugin's window, telling `edits`.
    pub(crate) fn queue(&mut self, events: &[Event], notes: Notes, edits: &mut PluginOutput) {
        match self {
            Self::Clap(processor) => processor.queue(events, notes),
            Self::Vst3(processor) => processor.queue(events, notes, edits),
        }
    }

    /// Processes the block in place. A plugin without an output leaves the block alone.
    pub(crate) fn process(
        &mut self,
        transport: Option<&TransportInfo>,
        left: &mut [f32],
        right: &mut [f32],
        side: &[SideBuffer],
        edits: &mut PluginOutput,
    ) -> Result<(), ProcessFault> {
        match self {
            Self::Clap(processor) => processor.process(transport, left, right, side, edits),
            Self::Vst3(processor) => processor.process(transport, left, right, side, edits),
        }
    }

    /// Passes on the queued parameter changes without processing.
    pub(crate) fn flush(&mut self, edits: &mut PluginOutput) {
        match self {
            Self::Clap(processor) => processor.flush(edits),
            Self::Vst3(processor) => processor.flush(edits),
        }
    }

    pub(crate) fn reset(&mut self) {
        match self {
            Self::Clap(processor) => processor.reset(),
            Self::Vst3(processor) => processor.stop(),
        }
    }

    pub(crate) fn stop(&mut self) {
        match self {
            Self::Clap(processor) => processor.stop(),
            Self::Vst3(processor) => processor.stop(),
        }
    }

    /// `None` when the plugin does not say.
    pub(crate) fn tail(&mut self) -> Option<Tail> {
        match self {
            Self::Clap(processor) => processor.tail(),
            Self::Vst3(processor) => processor.tail(),
        }
    }

    pub(crate) fn take_tail_changed(&mut self) -> bool {
        match self {
            Self::Clap(processor) => processor.take_tail_changed(),
            // It changes only with a restart.
            Self::Vst3(_) => false,
        }
    }
}
