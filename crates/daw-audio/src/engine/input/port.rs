//! The audio callback's end of the input.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use rtrb::{Consumer, Producer};

use super::link::InputShared;
use crate::graph::InputBlock;
use crate::meter::MeterBank;

/// The audio callback's end of the input.
pub(crate) struct InputPort {
    monitor: Consumer<f32>,
    capture: Producer<f32>,
    channels: usize,
    prefill_samples: usize,
    /// What the ring holds back: the prefill, or more once a sound card input has primed.
    cushion_samples: usize,
    /// See the module documentation.
    priming: bool,
    /// The block pulled last, interleaved.
    scratch: Vec<f32>,
    pulled_frames: usize,
    shared: Arc<InputShared>,
    meters: Arc<MeterBank>,
    /// A recording was started and the first frame has not been captured yet.
    capture_pending: bool,
}

impl InputPort {
    pub(crate) fn new(
        monitor: Consumer<f32>,
        capture: Producer<f32>,
        channels: usize,
        prefill_frames: usize,
        shared: Arc<InputShared>,
        meters: Arc<MeterBank>,
        max_callback_frames: usize,
    ) -> Self {
        Self {
            monitor,
            capture,
            channels,
            prefill_samples: prefill_frames * channels,
            cushion_samples: prefill_frames * channels,
            priming: shared.priming.load(Ordering::Relaxed),
            scratch: vec![0.0; max_callback_frames * channels],
            pulled_frames: 0,
            shared,
            meters,
            capture_pending: false,
        }
    }

    /// Takes the next `frames` frames from the ring into the scratch block. A ring that is
    /// short gives silence for the rest, and a ring that has fallen far behind skips to its
    /// cushion. A paused or priming input gives silence. Does not allocate.
    pub(crate) fn pull(&mut self, frames: usize) {
        let wanted = frames * self.channels;
        self.pulled_frames = frames;
        if self.shared.is_paused() {
            // Whatever is left is from before the pause.
            self.discard(self.buffered_samples());
            self.set_priming(true);
            self.scratch[..wanted].fill(0.0);
            return;
        }
        if self.priming && !self.prime(wanted) {
            self.scratch[..wanted].fill(0.0);
            return;
        }
        let available = self.buffered_samples();
        let take = wanted.min(available);
        if let Ok(chunk) = self.monitor.read_chunk(take) {
            let (first, second) = chunk.as_slices();
            self.scratch[..first.len()].copy_from_slice(first);
            self.scratch[first.len()..take].copy_from_slice(second);
            chunk.commit_all();
        }
        self.scratch[take..wanted].fill(0.0);
        if take < wanted {
            self.shared.underruns.fetch_add(1, Ordering::Relaxed);
        }

        let backlog = self.buffered_samples();
        // A whole packet may just have arrived, however little the output asked for.
        let limit = self.cushion_samples + 2 * wanted.max(self.packet_samples());
        if backlog > limit {
            self.discard(backlog - self.cushion_samples);
            self.shared.overruns.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Ends the priming once the ring holds what is wanted plus the cushion, and drops the
    /// frames older than that. Returns whether it ended.
    fn prime(&mut self, wanted: usize) -> bool {
        let packet = self.packet_samples();
        // No packet yet: whatever is in the ring did not come from the sound card.
        if packet == 0 {
            return false;
        }
        let cushion = self.prefill_samples.max(packet);
        let needed = wanted + cushion;
        let available = self.buffered_samples();
        if available < needed {
            return false;
        }
        self.discard(available - needed);
        self.cushion_samples = cushion;
        self.shared
            .cushion_frames
            .store((cushion / self.channels) as u64, Ordering::Relaxed);
        self.set_priming(false);
        true
    }

    fn packet_samples(&self) -> usize {
        self.shared.packet_frames.load(Ordering::Relaxed) as usize * self.channels
    }

    fn set_priming(&mut self, priming: bool) {
        self.priming = priming;
        self.shared.priming.store(priming, Ordering::Relaxed);
    }

    /// The samples in the ring that make up whole frames.
    fn buffered_samples(&self) -> usize {
        self.monitor.slots() / self.channels * self.channels
    }

    fn discard(&mut self, samples: usize) {
        if let Ok(chunk) = self.monitor.read_chunk(samples) {
            chunk.commit_all();
        }
    }

    /// The block pulled last, for the graph.
    pub(crate) fn block(&self, playing: bool, recording: bool) -> InputBlock<'_> {
        InputBlock {
            samples: &self.scratch[..self.pulled_frames * self.channels],
            channels: self.channels,
            playing,
            recording,
            loop_range: None,
        }
    }

    /// Records the peak of every channel in the block pulled last.
    pub(crate) fn meter(&self, sample_rate: f64) {
        let frames = self.pulled_frames;
        if frames == 0 {
            return;
        }
        for channel in 0..self.channels {
            let Some(meter) = self.meters.get(channel) else {
                continue;
            };
            let mut peak = 0.0_f32;
            let mut square_sum = 0.0_f32;
            for frame in self.scratch[..frames * self.channels].chunks_exact(self.channels) {
                let sample = frame[channel];
                peak = peak.max(sample.abs());
                square_sum += sample * sample;
            }
            meter.record(peak, peak, square_sum / frames as f32, frames, sample_rate);
        }
    }

    pub(crate) fn start_capture(&mut self) {
        self.capture_pending = true;
    }

    pub(crate) fn stop_capture(&mut self) {
        self.capture_pending = false;
        self.shared.capturing.store(false, Ordering::Release);
    }

    /// Writes the block pulled last to the capture ring. `position` is the graph position of
    /// its first frame. Frames the recorder has no room for are counted as lost.
    pub(crate) fn capture(&mut self, position: u64) {
        if self.capture_pending {
            self.capture_pending = false;
            self.shared.record_start.store(position, Ordering::Relaxed);
            self.shared.captured_frames.store(0, Ordering::Relaxed);
            self.shared.capturing.store(true, Ordering::Release);
        }
        let wanted = self.pulled_frames * self.channels;
        let room = self.capture.slots() / self.channels * self.channels;
        let take = wanted.min(room);
        if let Ok(chunk) = self.capture.write_chunk_uninit(take) {
            chunk.fill_from_iter(self.scratch[..take].iter().copied());
        }
        self.shared
            .captured_frames
            .fetch_add((take / self.channels) as u64, Ordering::Relaxed);
        if take < wanted {
            self.shared
                .lost_frames
                .fetch_add(((wanted - take) / self.channels) as u64, Ordering::Relaxed);
        }
    }
}
