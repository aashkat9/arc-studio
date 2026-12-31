//! The live engine, in two halves joined by lock-free queues.
//!
//! - [`AudioEngine`] runs on the audio thread. [`AudioEngine::fill`] is the whole callback.
//!   It never allocates, frees or blocks.
//! - [`EngineController`] stays on the control thread. It compiles projects into swap packets,
//!   sends commands, and collects what comes back: retired memory, meter and transport
//!   readings, and status events.
//!
//! Commands travel control to audio. Retired packets travel audio to control, because
//! dropping them (freeing processors, clip regions and buffers) must happen off the audio
//! thread. If the retirement queue is full, a retired packet waits in a fixed staging array,
//! and a swap is only applied while the array has room, so nothing is ever dropped on the
//! audio thread.

mod analysis;
mod audio;
mod command;
mod controller;
mod input;
mod output_resampler;
mod preview;
mod readings;
mod recorder;

use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use daw_dsp::ProcessConfig;
use rtrb::RingBuffer;
use triple_buffer::triple_buffer;

pub use self::analysis::{FFT_SIZE, SPECTRUM_BINS, SPECTRUM_FLOOR_DB, SpectrumView};
pub use self::audio::AudioEngine;
use self::audio::{Audition, Playback};
pub(crate) use self::command::HeldNotes;
pub use self::command::QueueSizes;
use self::command::{EngineCommand, TransportCommand};
use self::controller::ControllerLinks;
pub use self::controller::{EngineController, PluginNode, Recorded};
use self::input::split_input;
pub use self::input::{EngineInput, InputFeed, simulated_input};
pub(crate) use self::input::{
    InputErrorSink, InputShared, InputWriter, MAX_INPUT_CHANNELS, input_link,
};
use self::output_resampler::OutputResampler;
use self::preview::PreviewPlayer;
pub use self::readings::{EngineHealth, TransportState};
use self::readings::{EngineStats, TransportSnapshot};
pub use self::recorder::{FinishedTake, TakeSpec};
use crate::error::EngineError;
use crate::graph::Graph;
use crate::status::ErrorSink;

/// The most frames `fill` handles at once. A bigger callback is processed in slices.
pub(crate) const MAX_CALLBACK_FRAMES: usize = 8192;

/// Samples the EQ tap ring holds.
const TAP_RING_SAMPLES: usize = 16_384;

/// How quickly the CPU load figure follows the callback time.
const LOAD_SMOOTHING: f32 = 0.05;

/// How long a Play waits for streamed audio to load before it starts anyway.
const PLAY_WAIT_LIMIT: Duration = Duration::from_millis(500);

/// The least time between two [`AudioStatusEvent::DiskTooSlow`](crate::status::AudioStatusEvent::DiskTooSlow) events.
const DISK_WARNING_INTERVAL: Duration = Duration::from_secs(1);

/// How long stopping a recording waits for the audio callback to finish its last block.
const RECORD_STOP_WAIT: Duration = Duration::from_millis(250);

/// Creates the two halves. `output_rate` is the sound card's rate: when it differs from the
/// project rate, the engine converts in real time.
///
/// # Errors
///
/// Returns [`EngineError::Resampler`] when the rate conversion cannot be set up.
pub fn engine_pair(
    config: ProcessConfig,
    output_rate: u32,
    sizes: QueueSizes,
) -> Result<(EngineController, AudioEngine), EngineError> {
    engine_pair_with_input(config, output_rate, sizes, None)
}

/// Like [`engine_pair`], with a sound card input from [`CpalBackend::take_input`].
///
/// # Errors
///
/// Returns [`EngineError::InputRate`] when there is an input and `output_rate` is not the
/// project rate, because the input is not resampled, and [`EngineError::Resampler`] when the
/// rate conversion cannot be set up.
///
/// [`CpalBackend::take_input`]: crate::CpalBackend::take_input
pub fn engine_pair_with_input(
    config: ProcessConfig,
    output_rate: u32,
    sizes: QueueSizes,
    input: Option<EngineInput>,
) -> Result<(EngineController, AudioEngine), EngineError> {
    let project_rate = config.sample_rate as u32;
    if input.is_some() && output_rate != project_rate {
        return Err(EngineError::InputRate {
            output: output_rate,
            project: project_rate,
        });
    }
    let (input_port, input_control) = match input {
        Some(input) => {
            let (port, control) = split_input(input, MAX_CALLBACK_FRAMES);
            (Some(port), Some(control))
        }
        None => (None, None),
    };
    let (command_producer, command_consumer) = RingBuffer::new(sizes.commands);
    let (garbage_producer, garbage_consumer) = RingBuffer::new(sizes.garbage);
    let (status_producer, status_consumer) = RingBuffer::new(sizes.status);
    let (error_producer, error_consumer) = RingBuffer::new(sizes.status);
    let (transport_input, transport_output) = triple_buffer(&TransportSnapshot::default());
    let stats = Arc::new(EngineStats::default());
    let playhead = Arc::new(AtomicU64::new(0));

    let resampler = if output_rate == project_rate {
        None
    } else {
        Some(OutputResampler::new(
            project_rate,
            output_rate,
            MAX_CALLBACK_FRAMES,
        )?)
    };
    let silent = Graph::silent(config, project_rate);

    let engine = AudioEngine {
        playback: Playback {
            graph: silent,
            playing: false,
            position: 0,
            loop_range: None,
            recording: false,
            audition: Audition::Idle,
            silent: true,
        },
        resampler,
        input: input_port,
        commands: command_consumer,
        garbage: garbage_producer,
        staging: (0..sizes.staging).map(|_| None).collect(),
        status: status_producer,
        stream_errors: Some(ErrorSink(error_producer)),
        transport: transport_input,
        stats: Arc::clone(&stats),
        playhead: Arc::clone(&playhead),
        project_rate,
        output_rate,
        preview: PreviewPlayer::new(output_rate),
        left: vec![0.0; MAX_CALLBACK_FRAMES],
        right: vec![0.0; MAX_CALLBACK_FRAMES],
        smoothed_load: 0.0,
        draining: None,
    };
    let links = ControllerLinks {
        commands: command_producer,
        garbage: garbage_consumer,
        status: status_consumer,
        stream_errors: error_consumer,
        snapshot: transport_output,
        stats,
        playhead,
        input: input_control,
    };
    let controller = EngineController::new(config, output_rate, links);
    Ok((controller, engine))
}
