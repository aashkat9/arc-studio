//! The stock Basic Synth: a polyphonic two-oscillator virtual-analog instrument.

mod envelope;
mod filter;
mod oscillator;
mod voice;

use daw_math::db_to_gain;
use daw_model::{ParamId, SynthParams};

use envelope::frames_in;
use voice::{Controls, Voice, VoiceSettings};

use crate::event::{Chunks, Event, PlayedNoteId};
use crate::process::{AudioBuffers, AudioProcessor, ProcessConfig, ProcessContext};
use crate::ramp::{Ramp, checked_value, ramp_frames};

/// How many notes can sound at once.
const VOICE_COUNT: usize = 16;
/// The level of one voice, which leaves headroom for chords.
const VOICE_LEVEL: f32 = 0.25;
/// Time a taken-over voice needs to reach the loudness of its new note.
const TAKE_OVER_SECONDS: f64 = 0.005;
const CHANNEL_COUNT: usize = 16;
const DEFAULT_SAMPLE_RATE: f64 = 48_000.0;

const CC_SUSTAIN: u8 = 64;
const CC_ALL_SOUND_OFF: u8 = 120;
const CC_ALL_NOTES_OFF: u8 = 123;
/// The lowest pedal value that means "down".
const PEDAL_DOWN: u8 = 64;

/// The controls that glide, so turning them does not click.
#[derive(Debug, Clone, Copy)]
struct Smoothed {
    mix: Ramp,
    cutoff_log2: Ramp,
    resonance: Ramp,
    filter_env_octaves: Ramp,
    gain: Ramp,
}

impl Smoothed {
    fn new(params: &SynthParams) -> Self {
        Self {
            mix: Ramp::new(params.osc_mix),
            cutoff_log2: Ramp::new(params.cutoff_hz.log2()),
            resonance: Ramp::new(params.resonance),
            filter_env_octaves: Ramp::new(params.filter_env_octaves),
            gain: Ramp::new(db_to_gain(params.gain_db)),
        }
    }

    fn set_targets(&mut self, params: &SynthParams, frames: u32) {
        let targets = Self::new(params);
        for (ramp, target) in [
            (&mut self.mix, targets.mix),
            (&mut self.cutoff_log2, targets.cutoff_log2),
            (&mut self.resonance, targets.resonance),
            (&mut self.filter_env_octaves, targets.filter_env_octaves),
            (&mut self.gain, targets.gain),
        ] {
            // A ramp that already heads there must not start over.
            if ramp.target() != target.target() {
                ramp.set_target(target.target(), frames);
            }
        }
    }

    fn next_controls(&mut self) -> Controls {
        Controls {
            mix: self.mix.next_frame(),
            cutoff_log2: self.cutoff_log2.next_frame(),
            resonance: self.resonance.next_frame(),
            filter_env_octaves: self.filter_env_octaves.next_frame(),
        }
    }
}

/// Plays its track's MIDI and adds the sound to its input. The voices are a fixed array, so
/// playing never allocates.
///
/// shortcut: a change of waveform, octave or detune is not smoothed and can click. Crossfade
/// the old and new oscillator if that bothers anyone.
#[derive(Debug)]
pub struct SynthProcessor {
    params: SynthParams,
    settings: VoiceSettings,
    smoothed: Smoothed,
    voices: [Voice; VOICE_COUNT],
    /// Whether the sustain pedal of each channel is down.
    pedals: [bool; CHANNEL_COUNT],
    notes_started: u64,
}

impl SynthProcessor {
    /// A synth set to `params`.
    #[must_use]
    pub fn new(params: &SynthParams) -> Self {
        Self {
            params: params.clone(),
            settings: VoiceSettings::new(params, DEFAULT_SAMPLE_RATE),
            smoothed: Smoothed::new(params),
            voices: [Voice::default(); VOICE_COUNT],
            pedals: [false; CHANNEL_COUNT],
            notes_started: 0,
        }
    }

    /// Changes one parameter. Values are clamped to the parameter's range. Anything that is
    /// not a finite value for a synth parameter is ignored.
    pub fn set_param(&mut self, id: ParamId, value: f64) {
        let ParamId::Synth(param) = id else {
            return;
        };
        let Some(value) = checked_value(id, value) else {
            return;
        };
        self.params.set(param, value);
        let sample_rate = self.settings.sample_rate;
        self.settings = VoiceSettings::new(&self.params, sample_rate);
        self.smoothed
            .set_targets(&self.params, ramp_frames(sample_rate));
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::ParamChange { param, value, .. } => self.set_param(param, value),
            Event::NoteOn {
                channel,
                key,
                velocity,
                id,
                ..
            } => self.note_on(channel, key, id, velocity),
            Event::NoteOff {
                channel, key, id, ..
            } => self
                .release_keys(|voice| (voice.channel, voice.key, voice.id) == (channel, key, id)),
            Event::MidiCc {
                channel,
                controller,
                value,
                ..
            } => self.control_change(channel, controller, value),
        }
    }

    fn note_on(&mut self, channel: u8, key: u8, id: PlayedNoteId, velocity: u8) {
        self.notes_started += 1;
        let glide_frames = frames_in(TAKE_OVER_SECONDS, self.settings.sample_rate) as u32;
        let index = self.voice_for(channel, key);
        self.voices[index].start(channel, key, id, velocity, self.notes_started, glide_frames);
    }

    /// The voice a new note takes: one already let go on that key, then an idle one, then the
    /// quietest one that is releasing, then the oldest.
    fn voice_for(&self, channel: u8, key: u8) -> usize {
        let voices = || self.voices.iter().enumerate();
        let same_key = || {
            voices().find(|(_, voice)| {
                !voice.is_idle() && !voice.key_down && (voice.channel, voice.key) == (channel, key)
            })
        };
        let idle = || voices().find(|(_, voice)| voice.is_idle());
        let quietest_releasing = || {
            voices()
                .filter(|(_, voice)| voice.is_releasing())
                .min_by(|(_, a), (_, b)| a.level().total_cmp(&b.level()))
        };
        let oldest = || voices().min_by_key(|(_, voice)| voice.started);
        same_key()
            .or_else(idle)
            .or_else(quietest_releasing)
            .or_else(oldest)
            .map_or(0, |(index, _)| index)
    }

    /// Lets go of the keys of the voices that `released` picks. The pedal keeps them sounding.
    fn release_keys(&mut self, released: impl Fn(&Voice) -> bool) {
        let held = self
            .voices
            .iter_mut()
            .filter(|voice| voice.key_down && released(voice));
        for voice in held {
            if self.pedals[usize::from(voice.channel & 15)] {
                voice.key_down = false;
                voice.sustained = true;
            } else {
                voice.release();
            }
        }
    }

    fn control_change(&mut self, channel: u8, controller: u8, value: u8) {
        match controller {
            CC_SUSTAIN => self.set_pedal(channel, value >= PEDAL_DOWN),
            CC_ALL_SOUND_OFF => {
                let on_channel = self.voices.iter_mut().filter(|v| v.channel == channel);
                for voice in on_channel {
                    voice.cut();
                }
            }
            CC_ALL_NOTES_OFF => self.release_keys(|voice| voice.channel == channel),
            _ => {}
        }
    }

    fn set_pedal(&mut self, channel: u8, down: bool) {
        self.pedals[usize::from(channel & 15)] = down;
        if down {
            return;
        }
        let sustained = self
            .voices
            .iter_mut()
            .filter(|voice| voice.sustained && voice.channel == channel);
        for voice in sustained {
            voice.release();
        }
    }

    fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (left_sample, right_sample) in left.iter_mut().zip(right) {
            let controls = self.smoothed.next_controls();
            let gain = self.smoothed.gain.next_frame();
            let mut sum = 0.0;
            for voice in self.voices.iter_mut().filter(|voice| !voice.is_idle()) {
                sum += voice.next(&self.settings, controls);
            }
            let sample = sum * VOICE_LEVEL * gain;
            *left_sample += sample;
            *right_sample += sample;
        }
    }
}

impl AudioProcessor for SynthProcessor {
    fn prepare(&mut self, config: ProcessConfig) {
        self.settings = VoiceSettings::new(&self.params, config.sample_rate);
        self.reset();
    }

    fn reset(&mut self) {
        self.voices = [Voice::default(); VOICE_COUNT];
        self.pedals = [false; CHANNEL_COUNT];
        self.smoothed = Smoothed::new(&self.params);
    }

    fn receives_midi(&self) -> bool {
        true
    }

    fn tail_samples(&self) -> u32 {
        let release = f64::from(self.params.amp_envelope.release_s);
        // One frame more, because rounding can leave a trace of level at the last one.
        frames_in(release, self.settings.sample_rate) as u32 + 1
    }

    fn process(&mut self, ctx: &mut ProcessContext, buffers: &mut AudioBuffers) {
        let frames = buffers.left.len().min(buffers.right.len());
        let mut chunks = Chunks::new(ctx.events_in, frames);
        while let Some(chunk) = chunks.next_chunk(usize::MAX) {
            for event in chunk.events {
                self.handle(*event);
            }
            self.render(
                &mut buffers.left[chunk.start..chunk.end],
                &mut buffers.right[chunk.start..chunk.end],
            );
        }
    }
}

#[cfg(test)]
mod tests;
