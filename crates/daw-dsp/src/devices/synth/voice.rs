//! One note of the synth: two oscillators into the low-pass, then the loudness envelope.

use crate::PlayedNoteId;
use daw_model::{SynthParams, SynthWave};

use super::envelope::{Envelope, EnvelopeSettings, Stage};
use super::filter::{Filter, FilterCoeffs};
use super::oscillator::Oscillator;
use crate::ramp::Ramp;

/// Frames between updates of pitch and filter. It is counted from the note's start, so the
/// output does not depend on the block size.
const CONTROL_FRAMES: u32 = 32;
/// Highest filter cutoff and oscillator frequency, as a fraction of the sample rate.
const MAX_FREQ_FRACTION: f64 = 0.45;
const MIN_CUTOFF_HZ: f64 = 20.0;

/// What every voice reads while it plays.
#[derive(Debug, Clone, Copy)]
pub(super) struct VoiceSettings {
    pub(super) sample_rate: f64,
    pub(super) osc1: OscillatorSettings,
    pub(super) osc2: OscillatorSettings,
    pub(super) amp: EnvelopeSettings,
    pub(super) filter: EnvelopeSettings,
}

impl VoiceSettings {
    pub(super) fn new(params: &SynthParams, sample_rate: f64) -> Self {
        let oscillator = |params: &daw_model::OscillatorParams| OscillatorSettings {
            wave: params.wave,
            semitones: f64::from(params.octave) * 12.0 + f64::from(params.detune_cents) / 100.0,
        };
        Self {
            sample_rate,
            osc1: oscillator(&params.osc1),
            osc2: oscillator(&params.osc2),
            amp: EnvelopeSettings::new(&params.amp_envelope, sample_rate),
            filter: EnvelopeSettings::new(&params.filter_envelope, sample_rate),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct OscillatorSettings {
    wave: SynthWave,
    /// How far above the played key it sounds.
    semitones: f64,
}

impl OscillatorSettings {
    /// Cycles per frame for `key`.
    fn step(self, key: u8, sample_rate: f64) -> f64 {
        // MIDI key 69 is the A at 440 Hz.
        let semitones_from_a = f64::from(key) - 69.0 + self.semitones;
        let freq = 440.0 * (semitones_from_a / 12.0).exp2();
        (freq / sample_rate).min(MAX_FREQ_FRACTION)
    }
}

/// The smoothed controls at one frame.
#[derive(Debug, Clone, Copy)]
pub(super) struct Controls {
    pub(super) mix: f32,
    /// The cutoff as a power of two, so that it glides evenly by pitch.
    pub(super) cutoff_log2: f32,
    pub(super) resonance: f32,
    pub(super) filter_env_octaves: f32,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Voice {
    pub(super) channel: u8,
    pub(super) key: u8,
    /// Which note it plays. Only that note's note-off releases it.
    pub(super) id: PlayedNoteId,
    pub(super) key_down: bool,
    /// Released while the sustain pedal was down.
    pub(super) sustained: bool,
    /// When the note started, counted in notes.
    pub(super) started: u64,
    loudness: Ramp,
    oscillators: [Oscillator; 2],
    steps: [f64; 2],
    amp: Envelope,
    filter_envelope: Envelope,
    filter: Filter,
    coeffs: FilterCoeffs,
    frames_to_control: u32,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            channel: 0,
            key: 0,
            id: PlayedNoteId::FIRST,
            key_down: false,
            sustained: false,
            started: 0,
            loudness: Ramp::new(0.0),
            oscillators: [Oscillator::default(); 2],
            steps: [0.0; 2],
            amp: Envelope::default(),
            filter_envelope: Envelope::default(),
            filter: Filter::default(),
            coeffs: FilterCoeffs::default(),
            frames_to_control: 0,
        }
    }
}

impl Voice {
    pub(super) fn is_idle(&self) -> bool {
        self.amp.stage() == Stage::Idle
    }

    pub(super) fn is_releasing(&self) -> bool {
        matches!(self.amp.stage(), Stage::Release | Stage::Cut)
    }

    pub(super) fn level(&self) -> f32 {
        self.amp.level() * self.loudness.value()
    }

    /// Plays a note. A voice that still sounds keeps its oscillator phases, filter and envelope
    /// levels and glides to the new loudness, so taking it over does not click.
    pub(super) fn start(
        &mut self,
        channel: u8,
        key: u8,
        id: PlayedNoteId,
        velocity: u8,
        started: u64,
        glide_frames: u32,
    ) {
        let relative = f32::from(velocity) / 127.0;
        let loudness = relative * relative;
        if self.is_idle() {
            *self = Self {
                loudness: Ramp::new(loudness),
                ..Self::default()
            };
        } else {
            self.loudness.set_target(loudness, glide_frames);
        }
        self.channel = channel;
        self.key = key;
        self.id = id;
        self.key_down = true;
        self.sustained = false;
        self.started = started;
        self.frames_to_control = 0;
        self.amp.start();
        self.filter_envelope.start();
    }

    pub(super) fn release(&mut self) {
        self.key_down = false;
        self.sustained = false;
        self.amp.release();
        self.filter_envelope.release();
    }

    /// Silences the voice within a few milliseconds.
    pub(super) fn cut(&mut self) {
        self.key_down = false;
        self.sustained = false;
        self.amp.cut();
    }

    /// The next sample. An idle voice must not be asked.
    pub(super) fn next(&mut self, settings: &VoiceSettings, controls: Controls) -> f32 {
        let amp = self.amp.next(&settings.amp);
        let filter_envelope = self.filter_envelope.next(&settings.filter);
        if self.frames_to_control == 0 {
            self.update_controls(settings, controls, filter_envelope);
            self.frames_to_control = CONTROL_FRAMES;
        }
        self.frames_to_control -= 1;

        let first = self.oscillators[0].next(settings.osc1.wave, self.steps[0]);
        let second = self.oscillators[1].next(settings.osc2.wave, self.steps[1]);
        let mixed = first + (second - first) * controls.mix;
        self.filter.next(mixed, self.coeffs) * amp * self.loudness.next_frame()
    }

    fn update_controls(
        &mut self,
        settings: &VoiceSettings,
        controls: Controls,
        filter_envelope: f32,
    ) {
        let rate = settings.sample_rate;
        self.steps = [
            settings.osc1.step(self.key, rate),
            settings.osc2.step(self.key, rate),
        ];
        let octaves = controls.cutoff_log2 + controls.filter_env_octaves * filter_envelope;
        let cutoff = f64::from(octaves)
            .exp2()
            .clamp(MIN_CUTOFF_HZ, rate * MAX_FREQ_FRACTION);
        self.coeffs = FilterCoeffs::low_pass(cutoff, f64::from(controls.resonance), rate);
    }
}
