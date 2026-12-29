//! The rings between the input callback and the rest of the engine.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use rtrb::{Consumer, Producer, RingBuffer};

use super::{CAPTURE_SECONDS, MONITOR_RING_BLOCKS};
use crate::engine::MAX_CALLBACK_FRAMES;
use crate::status::AudioStatusEvent;

/// What the input callback, the audio callback and the control thread share. Each value stands
/// alone, so `Relaxed` accesses are enough, except for `capturing`, which publishes the frames
/// the audio callback wrote before it.
#[derive(Debug, Default)]
pub(crate) struct InputShared {
    /// Time from capture to the input callback, in nanoseconds.
    pub(super) input_nanos: AtomicU64,
    /// Time from the output callback to playback, in nanoseconds.
    pub(super) output_nanos: AtomicU64,
    /// Set while the input stream is stopped because no track has an input.
    pub(super) paused: AtomicBool,
    /// Set from the start or a resume of a sound card input until its cushion has filled.
    pub(super) priming: AtomicBool,
    /// The largest packet the input callback has written, in frames.
    pub(super) packet_frames: AtomicU64,
    /// The frames the monitor ring holds back.
    pub(super) cushion_frames: AtomicU64,
    /// Times the monitor ring was full or the audio callback skipped ahead.
    pub(crate) overruns: AtomicU64,
    /// Times the monitor ring was empty when the audio callback needed frames.
    pub(crate) underruns: AtomicU64,
    /// Whether frames are being written to the capture ring.
    pub(crate) capturing: AtomicBool,
    /// The graph position of the first captured frame.
    pub(crate) record_start: AtomicU64,
    /// Frames written to the capture ring since the recording started.
    pub(crate) captured_frames: AtomicU64,
    /// Frames that did not fit in the capture ring.
    pub(crate) lost_frames: AtomicU64,
}

impl InputShared {
    pub(crate) fn set_input_latency(&self, latency: Duration) {
        self.input_nanos.store(nanos(latency), Ordering::Relaxed);
    }

    pub(crate) fn set_output_latency(&self, latency: Duration) {
        self.output_nanos.store(nanos(latency), Ordering::Relaxed);
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    /// Marks an input as a sound card's, whose stream is not running yet.
    pub(crate) fn hold_until_resumed(&self) {
        self.paused.store(true, Ordering::Relaxed);
        self.priming.store(true, Ordering::Relaxed);
    }

    pub(super) fn device_latency(&self) -> Duration {
        let total =
            self.input_nanos.load(Ordering::Relaxed) + self.output_nanos.load(Ordering::Relaxed);
        Duration::from_nanos(total)
    }
}

fn nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

/// The input callback's end of the monitor ring.
pub(crate) struct InputWriter {
    ring: Producer<f32>,
    channels: usize,
    shared: Arc<InputShared>,
}

impl InputWriter {
    /// Writes whole frames. Frames that do not fit are dropped and counted.
    /// `capture_latency` is how long ago the sound card captured them.
    pub(crate) fn write(&mut self, samples: &[f32], capture_latency: Duration) {
        self.shared.set_input_latency(capture_latency);
        self.shared
            .packet_frames
            .fetch_max((samples.len() / self.channels) as u64, Ordering::Relaxed);
        let room = self.ring.slots() / self.channels * self.channels;
        let take = samples.len().min(room);
        if take < samples.len() {
            self.shared.overruns.fetch_add(1, Ordering::Relaxed);
        }
        if take == 0 {
            return;
        }
        if let Ok(chunk) = self.ring.write_chunk_uninit(take) {
            chunk.fill_from_iter(samples[..take].iter().copied());
        }
    }
}

/// The input stream's error callback reports here.
pub(crate) struct InputErrorSink {
    events: Producer<AudioStatusEvent>,
    shared: Arc<InputShared>,
}

impl InputErrorSink {
    pub(crate) fn report(&mut self, event: AudioStatusEvent) {
        // A stream that is just starting or resuming flags a gap before its first frames.
        let gap_while_priming =
            event == AudioStatusEvent::XrunDetected && self.shared.priming.load(Ordering::Relaxed);
        if !gap_while_priming {
            let _ = self.events.push(event);
        }
    }
}

/// A sound card input in the making: everything but the stream. The backend keeps the writer
/// and the error sink for the input callback and hands the rest to [`engine_pair`].
///
/// [`engine_pair`]: crate::engine_pair
pub struct EngineInput {
    pub(crate) monitor: Consumer<f32>,
    pub(crate) capture_writer: Producer<f32>,
    pub(crate) capture_reader: Consumer<f32>,
    pub(crate) errors: Consumer<AudioStatusEvent>,
    pub(crate) channels: usize,
    pub(crate) prefill_frames: usize,
    pub(crate) shared: Arc<InputShared>,
}

/// Creates the rings for an input of `channels` channels. `prefill_frames` of silence go into
/// the monitor ring as a cushion.
pub(crate) fn input_link(
    channels: usize,
    prefill_frames: usize,
    sample_rate: u32,
    max_callback_frames: usize,
) -> (InputWriter, InputErrorSink, EngineInput) {
    let ring_frames = prefill_frames + MONITOR_RING_BLOCKS * max_callback_frames;
    let (mut monitor_writer, monitor) = RingBuffer::new(ring_frames * channels);
    if let Ok(chunk) = monitor_writer.write_chunk_uninit(prefill_frames * channels) {
        chunk.fill_from_iter(std::iter::repeat(0.0_f32));
    }
    let capture_frames = CAPTURE_SECONDS * sample_rate as usize;
    let (capture_writer, capture_reader) = RingBuffer::new(capture_frames * channels);
    let (error_writer, errors) = RingBuffer::new(8);
    let shared = Arc::new(InputShared::default());
    shared
        .cushion_frames
        .store(prefill_frames as u64, Ordering::Relaxed);

    let writer = InputWriter {
        ring: monitor_writer,
        channels,
        shared: Arc::clone(&shared),
    };
    let input = EngineInput {
        monitor,
        capture_writer,
        capture_reader,
        errors,
        channels,
        prefill_frames,
        shared,
    };
    let error_sink = InputErrorSink {
        events: error_writer,
        shared: Arc::clone(&input.shared),
    };
    (writer, error_sink, input)
}

/// Writes frames into an input the way the sound card's input callback does, for tests and
/// hosts without a sound card.
pub struct InputFeed {
    writer: InputWriter,
}

impl InputFeed {
    /// Writes whole interleaved frames. Frames that do not fit are dropped.
    pub fn write(&mut self, samples: &[f32]) {
        self.writer.write(samples, Duration::ZERO);
    }
}

/// An input with no sound card behind it: write frames with the [`InputFeed`], and give the
/// [`EngineInput`] to [`engine_pair_with_input`]. `prefill_frames` of silence are in the ring
/// to begin with, as for a real input.
///
/// [`engine_pair_with_input`]: crate::engine_pair_with_input
#[must_use]
pub fn simulated_input(
    channels: usize,
    prefill_frames: usize,
    sample_rate: u32,
) -> (InputFeed, EngineInput) {
    let (writer, _errors, input) =
        input_link(channels, prefill_frames, sample_rate, MAX_CALLBACK_FRAMES);
    (InputFeed { writer }, input)
}
