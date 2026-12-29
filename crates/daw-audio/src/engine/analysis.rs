//! The EQ spectrum analyser: a low-rate thread that turns the samples the EQs tap into
//! smoothed dB spectra.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use daw_model::DeviceId;
use realfft::{RealFftPlanner, RealToComplex};
use triple_buffer::Input;

use crate::worker::Worker;

/// Samples in one analysis window.
pub const FFT_SIZE: usize = 2048;
/// Frequency bins in a spectrum.
pub const SPECTRUM_BINS: usize = FFT_SIZE / 2 + 1;
/// What an empty spectrum reads, in dB.
pub const SPECTRUM_FLOOR_DB: f32 = -120.0;

const HOP_SIZE: usize = FFT_SIZE / 2;
const RELEASE_SECONDS: f32 = 0.3;
const POLL_INTERVAL: Duration = Duration::from_millis(10);

pub(crate) enum AnalysisMessage {
    AddTap {
        device: DeviceId,
        samples: rtrb::Consumer<f32>,
        spectrum: Input<Vec<f32>>,
        sample_rate: f32,
    },
    RemoveTap(DeviceId),
}

// shortcut: the thread runs at normal priority. Lower it when profiling shows the analyser
// competing with the audio threads.
pub(crate) fn spawn_analyser() -> Worker<AnalysisMessage> {
    Worker::spawn("daw-spectrum", run)
}

struct Tap {
    device: DeviceId,
    samples: rtrb::Consumer<f32>,
    spectrum: Input<Vec<f32>>,
    /// The newest `FFT_SIZE` samples.
    history: VecDeque<f32>,
    since_last_window: usize,
    smoothed: Vec<f32>,
    /// How much of the old level is left after one hop.
    release_per_hop: f32,
}

fn run(messages: Receiver<AnalysisMessage>) {
    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT_SIZE);
    let window = hann_window();
    let mut taps: Vec<Tap> = Vec::new();

    loop {
        loop {
            match messages.try_recv() {
                Ok(AnalysisMessage::AddTap {
                    device,
                    samples,
                    spectrum,
                    sample_rate,
                }) => taps.push(Tap {
                    device,
                    samples,
                    spectrum,
                    history: VecDeque::with_capacity(FFT_SIZE + 1),
                    since_last_window: 0,
                    smoothed: vec![SPECTRUM_FLOOR_DB; SPECTRUM_BINS],
                    release_per_hop: (-(HOP_SIZE as f32) / (RELEASE_SECONDS * sample_rate)).exp(),
                }),
                Ok(AnalysisMessage::RemoveTap(device)) => taps.retain(|tap| tap.device != device),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }

        for tap in &mut taps {
            analyse_available(tap, &*fft, &window);
        }
        taps.retain(|tap| !(tap.samples.is_abandoned() && tap.samples.is_empty()));
        thread::sleep(POLL_INTERVAL);
    }
}

fn hann_window() -> Vec<f32> {
    (0..FFT_SIZE)
        .map(|n| {
            let phase = std::f32::consts::TAU * n as f32 / FFT_SIZE as f32;
            0.5 - 0.5 * phase.cos()
        })
        .collect()
}

fn analyse_available(tap: &mut Tap, fft: &dyn RealToComplex<f32>, window: &[f32]) {
    while let Ok(sample) = tap.samples.pop() {
        tap.history.push_back(sample);
        tap.since_last_window += 1;
        if tap.history.len() > FFT_SIZE {
            tap.history.pop_front();
        }
        if tap.history.len() == FFT_SIZE && tap.since_last_window >= HOP_SIZE {
            tap.since_last_window = 0;
            publish_window(tap, fft, window);
        }
    }
}

fn publish_window(tap: &mut Tap, fft: &dyn RealToComplex<f32>, window: &[f32]) {
    let mut input: Vec<f32> = tap
        .history
        .iter()
        .zip(window)
        .map(|(sample, weight)| sample * weight)
        .collect();
    let mut output = fft.make_output_vec();
    if fft.process(&mut input, &mut output).is_err() {
        return;
    }

    // Scaled so a full-scale sine reads 0 dB at its bin.
    let window_sum: f32 = window.iter().sum();
    for (smoothed, bin) in tap.smoothed.iter_mut().zip(&output) {
        let amplitude = 2.0 * bin.norm() / window_sum;
        let level_db = (20.0 * amplitude.max(1.0e-9).log10()).max(SPECTRUM_FLOOR_DB);
        *smoothed = if level_db > *smoothed {
            level_db
        } else {
            level_db + (*smoothed - level_db) * tap.release_per_hop
        };
    }

    let buffer = tap.spectrum.input_buffer_mut();
    buffer.clear();
    buffer.extend_from_slice(&tap.smoothed);
    tap.spectrum.publish();
}

/// The latest spectrum of one EQ.
#[derive(Debug, Clone, Copy)]
pub struct SpectrumView<'a> {
    /// Levels in dB, from 0 Hz up to half the sample rate.
    pub bins_db: &'a [f32],
    /// Width of one bin in Hz.
    pub bin_width_hz: f32,
}
