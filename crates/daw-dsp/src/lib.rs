//! Pure, safe, real-time DSP: the [`AudioProcessor`] trait and the stock Gain, Parametric
//! EQ, Basic Synth and Drum Kit devices. No FFI, no OS or UI code.

#![warn(missing_docs)]

mod devices;
mod event;
mod process;
mod ramp;

pub use devices::{
    DrumKitProcessor, EqProcessor, GainProcessor, PadAudio, SynthProcessor, create_processor,
};
pub use event::{Event, EventBuffer, EventBufferFull, PlayedNoteId};
pub use process::{
    AudioBuffers, AudioProcessor, ProcessConfig, ProcessContext, SideBuffer, TransportInfo,
};
pub use ramp::{Ramp, ramp_frames};
