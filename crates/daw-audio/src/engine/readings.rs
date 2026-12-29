//! What the audio thread publishes for the control thread to read.

use std::sync::atomic::{AtomicU32, AtomicU64};

use daw_model::Tick;

/// Counters the audio thread keeps and the control thread reads. Each is independent of the
/// rest of the engine's state, so `Relaxed` accesses are enough.
#[derive(Debug, Default)]
pub(super) struct EngineStats {
    pub(super) xruns: AtomicU64,
    /// Parameter changes a full event buffer refused.
    pub(super) dropped_param_events: AtomicU64,
    /// Notes and controller changes a full event buffer refused.
    pub(super) dropped_midi_events: AtomicU64,
    pub(super) cpu_load_bits: AtomicU32,
}

/// A reading of the engine's health.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineHealth {
    /// Callbacks that took longer than their buffer lasts, since the engine started.
    pub xrun_count: u64,
    /// Smoothed callback time as a percentage of the time one buffer lasts.
    pub cpu_load_pct: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct TransportSnapshot {
    pub(super) playing: bool,
    /// What is being heard now, in project samples.
    pub(super) position_samples: u64,
    pub(super) looping: bool,
}

/// The transport as the control side shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransportState {
    /// Whether the transport is running.
    pub playing: bool,
    /// What is being heard now: the render position minus delay compensation and resampler
    /// delay.
    pub position_samples: u64,
    /// What is being heard now, as a tick.
    pub position_tick: Tick,
    /// Whether a loop range is set.
    pub looping: bool,
}
