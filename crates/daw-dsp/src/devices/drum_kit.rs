//! The stock Drum Kit: a pad per note, each playing all or part of a recorded sound.

use std::collections::BTreeMap;
use std::sync::Arc;

use daw_math::{db_to_gain, pan_gains};
use daw_model::{DrumKit, DrumParam, Pad, ParamId};

use crate::event::{Chunks, Event, PlayedNoteId};
use crate::process::{AudioBuffers, AudioProcessor, ProcessConfig, ProcessContext};
use crate::ramp::{Ramp, checked_value, ramp_frames};

/// The audio of a kit's pads by note, one buffer per layer: interleaved stereo at the rate the
/// processor runs at.
pub type PadAudio = BTreeMap<u8, Vec<Arc<[f32]>>>;

const DEFAULT_SAMPLE_RATE: f64 = 48_000.0;
/// The most voices that play at once. A new hit fades the oldest.
const MAX_SOUNDING: usize = 32;
/// The voices beyond [`MAX_SOUNDING`] hold the ones that are fading out.
const VOICE_COUNT: usize = 40;
/// How long a stopped voice takes to go silent.
const FADE_SECONDS: f64 = 0.004;
const CC_ALL_SOUND_OFF: u8 = 120;

#[derive(Debug)]
struct LoadedPad {
    note: u8,
    layers: Vec<Arc<[f32]>>,
    settings: Pad,
    /// Source frames per output frame.
    rate: f64,
    left: Ramp,
    right: Ramp,
}

impl LoadedPad {
    fn new(note: u8, settings: Pad, layers: Vec<Arc<[f32]>>) -> Self {
        let (left, right) = channel_gains(&settings);
        Self {
            note,
            layers,
            rate: tune_rate(settings.tune_semitones),
            settings,
            left: Ramp::new(left),
            right: Ramp::new(right),
        }
    }
}

fn channel_gains(pad: &Pad) -> (f32, f32) {
    let level = db_to_gain(pad.gain_db);
    let (left, right) = pan_gains(pad.pan);
    (level * left, level * right)
}

fn tune_rate(semitones: f32) -> f64 {
    (f64::from(semitones) / 12.0).exp2()
}

#[derive(Debug, Clone, Copy, Default)]
struct Voice {
    /// The index of the pad it plays, or `None` for a free voice.
    pad: Option<usize>,
    /// Which note hit it.
    id: Option<PlayedNoteId>,
    layer: usize,
    /// The next source frame to play.
    position: f64,
    loudness: f32,
    started: u64,
    /// Output frames since the hit.
    age: u32,
    /// 1 while sounding, then down to 0.
    fade: f32,
    /// What `fade` loses each frame: 0 until the voice is stopped.
    fade_by: f32,
}

impl Voice {
    fn is_fading(&self) -> bool {
        self.fade_by > 0.0
    }

    /// Fades at least as fast as `by`.
    fn stop(&mut self, by: f32) {
        self.fade_by = self.fade_by.max(by);
    }
}

/// Plays the sounds of a Drum Kit's pads. A note starts its pad's sound, which plays to its end
/// unless the pad is gated, when the note's end fades it out.
#[derive(Debug)]
pub struct DrumKitProcessor {
    pads: Vec<LoadedPad>,
    voices: [Voice; VOICE_COUNT],
    sample_rate: f64,
    /// The fade of a voice that is cut off, per frame.
    fade_step: f32,
    ramp_frames: u32,
    notes_started: u64,
}

impl DrumKitProcessor {
    /// A processor for `kit`. A pad whose audio is not in `audio` is silent.
    #[must_use]
    pub fn new(kit: &DrumKit, audio: &PadAudio) -> Self {
        let pads = kit
            .pads
            .iter()
            .map(|(&note, pad)| {
                let layers = audio.get(&note).cloned().unwrap_or_default();
                LoadedPad::new(note, pad.clone(), layers)
            })
            .collect();
        Self {
            pads,
            voices: [Voice::default(); VOICE_COUNT],
            sample_rate: DEFAULT_SAMPLE_RATE,
            fade_step: fade_step(DEFAULT_SAMPLE_RATE),
            ramp_frames: ramp_frames(DEFAULT_SAMPLE_RATE),
            notes_started: 0,
        }
    }

    /// Changes one pad parameter. Values are clamped to the parameter's range. Anything that is
    /// not a finite value for a pad that is filled is ignored.
    pub fn set_param(&mut self, id: ParamId, value: f64) {
        let ParamId::Drum { note, param } = id else {
            return;
        };
        let Some(value) = checked_value(id, value) else {
            return;
        };
        let Some(pad) = self.pads.iter_mut().find(|pad| pad.note == note) else {
            return;
        };
        match param {
            DrumParam::GainDb => pad.settings.gain_db = value as f32,
            DrumParam::Pan => pad.settings.pan = value as f32,
            DrumParam::TuneSemitones => pad.settings.tune_semitones = value as f32,
            DrumParam::Choke => pad.settings.choke = value as u8,
            DrumParam::Start => pad.settings.start = value as f32,
            DrumParam::Length => pad.settings.length = value as f32,
            DrumParam::DecaySeconds => pad.settings.decay_s = value as f32,
            DrumParam::Gate => pad.settings.gate = value >= 0.5,
        }
        pad.rate = tune_rate(pad.settings.tune_semitones);
        let (left, right) = channel_gains(&pad.settings);
        pad.left.set_target(left, self.ramp_frames);
        pad.right.set_target(right, self.ramp_frames);
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::ParamChange { param, value, .. } => self.set_param(param, value),
            Event::NoteOn {
                key, velocity, id, ..
            } => self.hit(key, velocity, id),
            Event::MidiCc {
                controller: CC_ALL_SOUND_OFF,
                ..
            } => {
                for voice in &mut self.voices {
                    voice.stop(self.fade_step);
                }
            }
            Event::NoteOff { key, id, .. } => self.release(key, id),
            Event::MidiCc { .. } => {}
        }
    }

    /// Fades out the sounds of a gated pad over its decay, when its note ends.
    fn release(&mut self, note: u8, id: PlayedNoteId) {
        let Some(index) = self.pads.iter().position(|pad| pad.note == note) else {
            return;
        };
        let settings = &self.pads[index].settings;
        if !settings.gate {
            return;
        }
        let by = if settings.decay_s > 0.0 {
            (1.0 / (f64::from(settings.decay_s) * self.sample_rate)) as f32
        } else {
            self.fade_step
        };
        for voice in &mut self.voices {
            if voice.pad == Some(index) && voice.id == Some(id) {
                voice.stop(by);
            }
        }
    }

    fn hit(&mut self, note: u8, velocity: u8, id: PlayedNoteId) {
        let Some(index) = self.pads.iter().position(|pad| pad.note == note) else {
            return;
        };
        let group = self.pads[index].settings.choke;
        if group > 0 {
            for voice in &mut self.voices {
                let other = voice.pad.map(|pad| self.pads[pad].settings.choke);
                if other == Some(group) {
                    voice.stop(self.fade_step);
                }
            }
        }
        self.make_room();

        let settings = &self.pads[index].settings;
        let layer = settings.layer_at(velocity);
        let relative = f32::from(velocity) / 127.0;
        // Recorded layers already differ in level, so the curve is gentler over them.
        let loudness = if settings.layers.len() > 1 {
            relative
        } else {
            relative * relative
        };
        self.notes_started += 1;
        let free = self
            .voices
            .iter()
            .position(|voice| voice.pad.is_none())
            .or_else(|| {
                // Every spare voice is still fading: take the one that is nearly silent.
                self.voices
                    .iter()
                    .enumerate()
                    .filter(|(_, voice)| voice.is_fading())
                    .min_by(|(_, a), (_, b)| a.fade.total_cmp(&b.fade))
                    .map(|(at, _)| at)
            });
        let frames = layer_frames(&self.pads[index], layer);
        if let Some(free) = free {
            self.voices[free] = Voice {
                pad: Some(index),
                id: Some(id),
                layer,
                position: f64::from(self.pads[index].settings.start) * frames,
                loudness,
                started: self.notes_started,
                age: 0,
                fade: 1.0,
                fade_by: 0.0,
            };
        }
    }

    /// Fades the oldest voice when no more may sound.
    fn make_room(&mut self) {
        let sounding = |voice: &&mut Voice| voice.pad.is_some() && !voice.is_fading();
        if self.voices.iter_mut().filter(sounding).count() < MAX_SOUNDING {
            return;
        }
        let oldest = self
            .voices
            .iter_mut()
            .filter(sounding)
            .min_by_key(|voice| voice.started);
        if let Some(oldest) = oldest {
            oldest.stop(self.fade_step);
        }
    }

    fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (left_sample, right_sample) in left.iter_mut().zip(right) {
            for pad in &mut self.pads {
                pad.left.advance(1);
                pad.right.advance(1);
            }
            let mut sum = (0.0, 0.0);
            for voice in &mut self.voices {
                let Some(index) = voice.pad else {
                    continue;
                };
                let pad = &self.pads[index];
                let settings = &pad.settings;
                let samples = pad.layers.get(voice.layer).map_or(&[][..], |layer| layer);
                let frames = (samples.len() / 2) as f64;
                let end = frames * f64::from(settings.start + settings.length).min(1.0);
                // With a gate, the decay waits for the note to end.
                let decay = if settings.gate {
                    0.0
                } else {
                    f64::from(settings.decay_s) * self.sample_rate
                };
                let age = f64::from(voice.age);
                let decayed = decay > 0.0 && age >= decay;
                if voice.position >= end || voice.fade <= 0.0 || decayed {
                    voice.pad = None;
                    continue;
                }
                let mut level = voice.loudness * voice.fade;
                if decay > 0.0 {
                    let left_over = (1.0 - age / decay) as f32;
                    level *= left_over * left_over;
                }
                // A sound cut short fades out, so that it does not click.
                if end < frames {
                    let fade_frames = pad.rate * self.sample_rate * FADE_SECONDS;
                    level *= ((end - voice.position) / fade_frames).min(1.0) as f32;
                }
                let at = voice.position as usize;
                let fraction = (voice.position - at as f64) as f32;
                sum.0 += sample(samples, at, 0, fraction) * pad.left.value() * level;
                sum.1 += sample(samples, at, 1, fraction) * pad.right.value() * level;
                voice.position += pad.rate;
                voice.age = voice.age.saturating_add(1);
                voice.fade -= voice.fade_by;
            }
            *left_sample += sum.0;
            *right_sample += sum.1;
        }
    }
}

/// How many frames the layer of a pad has.
fn layer_frames(pad: &LoadedPad, layer: usize) -> f64 {
    pad.layers
        .get(layer)
        .map_or(0.0, |audio| (audio.len() / 2) as f64)
}

/// One channel of interleaved stereo, read between frame `at` and the next.
fn sample(samples: &[f32], at: usize, channel: usize, fraction: f32) -> f32 {
    let here = samples[at * 2 + channel];
    let next = samples.get((at + 1) * 2 + channel).copied().unwrap_or(0.0);
    here + (next - here) * fraction
}

fn fade_step(sample_rate: f64) -> f32 {
    (1.0 / (sample_rate * FADE_SECONDS).max(1.0)) as f32
}

impl AudioProcessor for DrumKitProcessor {
    fn prepare(&mut self, config: ProcessConfig) {
        self.sample_rate = config.sample_rate;
        self.fade_step = fade_step(config.sample_rate);
        self.ramp_frames = ramp_frames(config.sample_rate);
        self.reset();
    }

    fn reset(&mut self) {
        self.voices = [Voice::default(); VOICE_COUNT];
        for pad in &mut self.pads {
            pad.left.snap();
            pad.right.snap();
        }
    }

    fn receives_midi(&self) -> bool {
        true
    }

    fn tail_samples(&self) -> u32 {
        let longest = self
            .pads
            .iter()
            .flat_map(|pad| {
                let settings = &pad.settings;
                let part = f64::from(settings.length.min(1.0 - settings.start));
                let decay = f64::from(settings.decay_s) * self.sample_rate;
                (0..pad.layers.len()).map(move |layer| {
                    let played = layer_frames(pad, layer) * part / pad.rate;
                    // A gated pad's decay starts when its note ends, which is not known here.
                    if decay > 0.0 && !settings.gate {
                        played.min(decay).ceil() as u32
                    } else {
                        played.ceil() as u32
                    }
                })
            })
            .max();
        longest.unwrap_or(0)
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
mod tests {
    use crate::PlayedNoteId;
    use daw_model::{AssetId, PadLayer};

    use super::*;
    use crate::event::EventBuffer;
    use crate::process::test_context;

    fn layer(from: u8) -> PadLayer {
        PadLayer {
            asset: AssetId::new(1),
            file: "a.wav".to_owned(),
            from,
        }
    }

    fn pad(choke: u8) -> Pad {
        Pad {
            name: "A".to_owned(),
            layers: vec![layer(1)],
            gain_db: 0.0,
            pan: -1.0,
            tune_semitones: 0.0,
            choke,
            start: 0.0,
            length: 1.0,
            decay_s: 0.0,
            gate: false,
        }
    }

    /// Pads on notes 36 and up, each a constant level for `frames` frames.
    fn kit(chokes: &[u8], frames: usize) -> DrumKitProcessor {
        let notes = || (36_u8..).zip(chokes);
        let kit = DrumKit {
            pads: notes().map(|(note, &choke)| (note, pad(choke))).collect(),
        };
        let audio = notes()
            .map(|(note, _)| (note, vec![Arc::from(vec![0.5; frames * 2])]))
            .collect();
        let mut processor = DrumKitProcessor::new(&kit, &audio);
        processor.prepare(ProcessConfig {
            sample_rate: DEFAULT_SAMPLE_RATE,
            max_block_size: 1024,
            input_channels: 2,
            output_channels: 2,
        });
        processor
    }

    fn run(processor: &mut DrumKitProcessor, events: &[Event], frames: usize) -> Vec<f32> {
        let mut input = EventBuffer::new(64);
        for event in events {
            input.push(*event).unwrap();
        }
        let mut output = EventBuffer::new(1);
        let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
        processor.process(
            &mut test_context(frames, &input, &mut output),
            &mut AudioBuffers {
                side: &[],
                left: &mut left,
                right: &mut right,
            },
        );
        left
    }

    fn on(key: u8) -> Event {
        Event::NoteOn {
            offset: 0,
            channel: 0,
            key,
            velocity: 127,
            id: PlayedNoteId::FIRST,
        }
    }

    #[test]
    fn a_hit_plays_to_the_end_of_its_sound_though_the_note_ends() {
        let mut processor = kit(&[0], 100);
        let off = Event::NoteOff {
            offset: 1,
            channel: 0,
            key: 36,
            id: PlayedNoteId::FIRST,
        };

        let out = run(&mut processor, &[on(36), off], 128);

        assert!(out[..100].iter().all(|&sample| (sample - 0.5).abs() < 1e-6));
        assert!(out[100..].iter().all(|&sample| sample == 0.0));
    }

    #[test]
    fn the_velocity_picks_the_layer_and_layers_are_not_turned_down_twice() {
        let mut layered = pad(0);
        layered.layers = vec![layer(1), layer(60)];
        let kit = DrumKit {
            pads: [(36, layered)].into_iter().collect(),
        };
        let level = |value: f32| Arc::from(vec![value; 200]);
        let audio = [(36, vec![level(0.25), level(0.5)])].into_iter().collect();
        let mut processor = DrumKitProcessor::new(&kit, &audio);
        let hit = |velocity| Event::NoteOn {
            offset: 0,
            channel: 0,
            key: 36,
            velocity,
            id: PlayedNoteId::FIRST,
        };

        for (velocity, recorded) in [(1_u8, 0.25_f32), (59, 0.25), (60, 0.5), (127, 0.5)] {
            processor.reset();

            let out = run(&mut processor, &[hit(velocity)], 16);

            let expected = recorded * f32::from(velocity) / 127.0;
            assert!((out[0] - expected).abs() < 1e-6, "velocity {velocity}");
        }
    }

    fn set(processor: &mut DrumKitProcessor, id: &str, value: f64) {
        processor.set_param(id.parse().unwrap(), value);
    }

    #[test]
    fn start_and_length_play_part_of_the_sound() {
        let mut processor = kit(&[0], 1_000);
        set(&mut processor, "drum.36.start", 0.5);
        set(&mut processor, "drum.36.length", 0.25);

        let out = run(&mut processor, &[on(36)], 512);

        assert!((out[0] - 0.5).abs() < 1e-6);
        assert!(out[249] > 0.0 && out[249] < 0.01, "{}", out[249]);
        assert!(out[250..].iter().all(|&sample| sample == 0.0));
        assert_eq!(processor.tail_samples(), 250);
    }

    #[test]
    fn decay_fades_a_hit_to_silence() {
        let mut processor = kit(&[0], 10_000);
        set(&mut processor, "drum.36.decay_s", 0.01);

        let out = run(&mut processor, &[on(36)], 1_024);

        assert!((out[240] - 0.125).abs() < 1e-3, "{}", out[240]);
        assert!(out[480..].iter().all(|&sample| sample == 0.0));
        assert_eq!(processor.tail_samples(), 480);
    }

    #[test]
    fn the_end_of_a_note_releases_only_its_own_hit_of_a_gated_pad() {
        let mut processor = kit(&[0], 10_000);
        set(&mut processor, "drum.36.gate", 1.0);
        let other = Event::NoteOn {
            offset: 0,
            channel: 0,
            key: 36,
            velocity: 127,
            id: PlayedNoteId::FIRST.next(),
        };
        let both = run(&mut processor, &[on(36), other], 64);
        assert!((both[63] - 1.0).abs() < 1e-6, "{}", both[63]);
        let off = Event::NoteOff {
            offset: 0,
            channel: 0,
            key: 36,
            id: PlayedNoteId::FIRST,
        };

        let out = run(&mut processor, &[off], 1_024);

        assert!((out[1_023] - 0.5).abs() < 1e-6, "{}", out[1_023]);
    }

    #[test]
    fn the_end_of_a_note_releases_only_a_gated_pad() {
        let off = Event::NoteOff {
            offset: 0,
            channel: 0,
            key: 36,
            id: PlayedNoteId::FIRST,
        };
        for (gate, decay_s, silent_from, sounding_at) in
            [(1.0, 0.0, 193, 100), (1.0, 0.01, 481, 400)]
        {
            let mut processor = kit(&[0], 10_000);
            set(&mut processor, "drum.36.gate", gate);
            set(&mut processor, "drum.36.decay_s", decay_s);
            let held = run(&mut processor, &[on(36)], 64);
            assert!((held[63] - 0.5).abs() < 1e-6, "held until the note ends");

            let out = run(&mut processor, &[off], 1_024);

            assert!(out[sounding_at] > 0.0, "decay {decay_s}");
            assert!(out[silent_from..].iter().all(|&sample| sample == 0.0));
        }
        let mut processor = kit(&[0], 10_000);
        run(&mut processor, &[on(36)], 64);
        assert!(run(&mut processor, &[off], 1_024)[1_000] > 0.0);
    }

    #[test]
    fn a_choke_group_fades_its_other_sounds() {
        let mut processor = kit(&[1, 1, 0], 10_000);
        run(&mut processor, &[on(36), on(38)], 64);

        let out = run(&mut processor, &[on(37)], 512);

        // The choked pad is gone after the fade, leaving the new one and the ungrouped one.
        assert!(out[0] > 1.4);
        assert!((out[511] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_hit_too_many_fades_the_oldest() {
        let mut processor = kit(&[0], 10_000);
        run(&mut processor, &[on(36); MAX_SOUNDING + 1], 512);

        let sounding = processor.voices.iter().filter(|v| v.pad.is_some()).count();
        assert_eq!(sounding, MAX_SOUNDING);
    }

    #[test]
    fn an_octave_up_halves_the_length() {
        let mut processor = kit(&[0], 100);
        processor.set_param("drum.36.tune_semitones".parse().unwrap(), 12.0);
        assert_eq!(processor.tail_samples(), 50);

        let out = run(&mut processor, &[on(36)], 128);

        assert!(out[49] > 0.0);
        assert_eq!(out[50], 0.0);
    }
}
