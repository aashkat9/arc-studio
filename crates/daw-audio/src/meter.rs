//! Level meters the audio thread writes and the control thread reads without locking.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};

use daw_model::{ChainId, DeviceId, GroupId, TrackId};

/// How slowly the RMS value follows the signal, in seconds.
const RMS_SMOOTHING_SECONDS: f64 = 0.3;

/// One meter. The audio thread is the only writer of `rms`; the left and right peaks are
/// raised by the audio thread and reset by the control thread.
///
/// All accesses are `Relaxed`: each value stands alone, nothing else is published through
/// it, and a reader that sees a slightly old level loses nothing.
#[derive(Debug, Default)]
pub struct PeakMeter {
    /// Bits of a non-negative `f32`. For those, the numeric order equals the order of the
    /// bits, so `fetch_max` keeps the larger level.
    left_peak_bits: AtomicU32,
    right_peak_bits: AtomicU32,
    rms_bits: AtomicU32,
}

impl PeakMeter {
    /// Records one block: the largest sample of each channel and the mean square over both.
    pub(crate) fn record(
        &self,
        left_peak: f32,
        right_peak: f32,
        mean_square: f32,
        frames: usize,
        sample_rate: f64,
    ) {
        if left_peak.is_finite() {
            self.left_peak_bits
                .fetch_max(left_peak.to_bits(), Ordering::Relaxed);
        }
        if right_peak.is_finite() {
            self.right_peak_bits
                .fetch_max(right_peak.to_bits(), Ordering::Relaxed);
        }
        if !mean_square.is_finite() {
            return;
        }
        let follow = 1.0 - (-(frames as f64) / (RMS_SMOOTHING_SECONDS * sample_rate)).exp();
        let old_square = f32::from_bits(self.rms_bits.load(Ordering::Relaxed));
        let new_square = old_square + (mean_square - old_square) * follow as f32;
        self.rms_bits.store(new_square.to_bits(), Ordering::Relaxed);
    }

    /// The largest sample of each channel since the last call, which also starts the next
    /// period. Returns `(left, right)`.
    fn take_peaks(&self) -> (f32, f32) {
        let left = f32::from_bits(self.left_peak_bits.swap(0, Ordering::Relaxed));
        let right = f32::from_bits(self.right_peak_bits.swap(0, Ordering::Relaxed));
        (left, right)
    }

    /// The smoothed mean square. Its square root is the RMS level.
    fn mean_square(&self) -> f32 {
        f32::from_bits(self.rms_bits.load(Ordering::Relaxed))
    }
}

/// Every meter of one compiled schedule: one per track, bus, chain and the master, and one after
/// each device. Built on the control thread, shared with the audio thread through an `Arc`.
#[derive(Debug)]
pub struct MeterBank {
    meters: Vec<PeakMeter>,
}

impl MeterBank {
    pub(crate) fn new(count: usize) -> Self {
        Self {
            meters: (0..count).map(|_| PeakMeter::default()).collect(),
        }
    }

    pub(crate) fn get(&self, index: usize) -> Option<&PeakMeter> {
        self.meters.get(index)
    }
}

/// Which meter of a [`MeterBank`] belongs to what. Stays on the control side.
#[derive(Debug, Clone, Default)]
pub struct MeterLayout {
    /// The meter index of each track.
    pub tracks: BTreeMap<TrackId, usize>,
    /// The meter index of each group.
    pub groups: BTreeMap<GroupId, usize>,
    /// The meter index of each chain that is in the graph.
    pub chains: BTreeMap<ChainId, usize>,
    /// The meter index of the master.
    pub master: usize,
    /// The meter index of each device.
    pub devices: BTreeMap<DeviceId, usize>,
}

/// A level, as linear gain.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Level {
    /// The largest left sample since the previous reading.
    pub left: f32,
    /// The largest right sample since the previous reading.
    pub right: f32,
    /// Over both channels.
    pub rms: f32,
}

impl Level {
    /// The larger of the two channel peaks.
    #[must_use]
    pub fn peak(&self) -> f32 {
        self.left.max(self.right)
    }
}

/// A reading of every meter. Reading resets the peaks.
#[derive(Debug, Clone, Default)]
pub struct MeterReading {
    /// The level of each track.
    pub tracks: BTreeMap<TrackId, Level>,
    /// The level of each group.
    pub groups: BTreeMap<GroupId, Level>,
    /// The level of each chain, after its fader.
    pub chains: BTreeMap<ChainId, Level>,
    /// The level of the master.
    pub master: Level,
    /// The level after each device. A container's is what its chains add up to.
    pub devices: BTreeMap<DeviceId, Level>,
}

/// The level of one meter since the last reading, which also starts the next period.
pub(crate) fn level_at(bank: &MeterBank, index: usize) -> Level {
    bank.get(index).map_or(Level::default(), |meter| {
        let (left, right) = meter.take_peaks();
        Level {
            left,
            right,
            rms: meter.mean_square().sqrt(),
        }
    })
}

impl MeterReading {
    pub(crate) fn read(bank: &MeterBank, layout: &MeterLayout) -> Self {
        let level = |index: usize| level_at(bank, index);
        Self {
            tracks: layout
                .tracks
                .iter()
                .map(|(track, index)| (*track, level(*index)))
                .collect(),
            groups: layout
                .groups
                .iter()
                .map(|(group, index)| (*group, level(*index)))
                .collect(),
            chains: layout
                .chains
                .iter()
                .map(|(chain, index)| (*chain, level(*index)))
                .collect(),
            master: level(layout.master),
            devices: layout
                .devices
                .iter()
                .map(|(device, index)| (*device, level(*index)))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_peak_keeps_the_largest_block_until_it_is_read() {
        let meter = PeakMeter::default();

        meter.record(0.9, 0.8, 0.0, 512, 48_000.0);
        meter.record(0.2, 0.1, 0.0, 512, 48_000.0);

        assert_eq!(meter.take_peaks(), (0.9, 0.8));
        assert_eq!(meter.take_peaks(), (0.0, 0.0));
    }

    #[test]
    fn each_channel_keeps_its_own_peak() {
        let meter = PeakMeter::default();

        meter.record(0.9, 0.3, 0.0, 512, 48_000.0);
        let (left, right) = meter.take_peaks();

        assert_eq!((left, right), (0.9, 0.3));
        let level = Level {
            left,
            right,
            rms: 0.0,
        };
        assert_eq!(level.peak(), 0.9);
    }

    #[test]
    fn the_rms_settles_on_the_signal_level() {
        let meter = PeakMeter::default();

        for _ in 0..400 {
            meter.record(0.5, 0.5, 0.25, 512, 48_000.0);
        }

        assert!((meter.mean_square().sqrt() - 0.5).abs() < 0.01);
    }

    #[test]
    fn non_finite_input_is_ignored() {
        let meter = PeakMeter::default();

        meter.record(f32::NAN, f32::NEG_INFINITY, f32::INFINITY, 512, 48_000.0);

        assert_eq!(meter.take_peaks(), (0.0, 0.0));
        assert_eq!(meter.mean_square(), 0.0);
    }
}
