//! The instrument: one sine per held key, with a short linear release.

use std::f32::consts::TAU;

use clack_extensions::tail::{PluginTailImpl, TailLength};
use clack_plugin::events::Match;
use clack_plugin::events::spaces::CoreEventSpace;
use clack_plugin::prelude::*;

use crate::{Fault, MainThread, Shared};

const RELEASE_FRAMES: u32 = 480;
const SUSTAIN_CONTROLLER: u8 = 64;

#[derive(Clone, Copy, Default)]
struct Voice {
    amplitude: f32,
    phase: f32,
    /// The key is down.
    held: bool,
    /// Frames left of the release, once it has started.
    release_left: u32,
}

pub struct SynthProcessor {
    voices: [Voice; 128],
    sustain: bool,
    sample_rate: f32,
    fault_nan: bool,
}

impl SynthProcessor {
    fn note_on(&mut self, key: usize, velocity: f32) {
        self.voices[key % 128] = Voice {
            amplitude: 0.25 * velocity,
            phase: 0.0,
            held: true,
            release_left: 0,
        };
    }

    fn note_off(&mut self, key: usize) {
        let sustain = self.sustain;
        let voice = &mut self.voices[key % 128];
        voice.held = false;
        if !sustain && voice.amplitude > 0.0 {
            voice.release_left = RELEASE_FRAMES;
        }
    }

    fn set_sustain(&mut self, down: bool) {
        self.sustain = down;
        if down {
            return;
        }
        for voice in &mut self.voices {
            if !voice.held && voice.amplitude > 0.0 && voice.release_left == 0 {
                voice.release_left = RELEASE_FRAMES;
            }
        }
    }

    fn handle(&mut self, event: CoreEventSpace) {
        match event {
            CoreEventSpace::NoteOn(note) => {
                if let Match::Specific(key) = note.key() {
                    self.note_on(usize::from(key), note.velocity() as f32);
                }
            }
            CoreEventSpace::NoteOff(note) => {
                if let Match::Specific(key) = note.key() {
                    self.note_off(usize::from(key));
                }
            }
            CoreEventSpace::Midi(midi) => {
                let [status, data1, data2] = midi.data();
                match status & 0xf0 {
                    0x90 if data2 > 0 => {
                        self.note_on(usize::from(data1), f32::from(data2) / 127.0);
                    }
                    0x80 | 0x90 => self.note_off(usize::from(data1)),
                    0xb0 if data1 == SUSTAIN_CONTROLLER => self.set_sustain(data2 >= 64),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn next_sample(&mut self) -> f32 {
        let mut sum = 0.0;
        for (key, voice) in self.voices.iter_mut().enumerate() {
            if voice.amplitude == 0.0 {
                continue;
            }
            let mut level = voice.amplitude;
            if voice.release_left > 0 {
                level *= voice.release_left as f32 / RELEASE_FRAMES as f32;
                voice.release_left -= 1;
                if voice.release_left == 0 {
                    voice.amplitude = 0.0;
                }
            }
            // A cosine, so the first frame of a note is not silent.
            sum += level * voice.phase.cos();
            let frequency = 440.0 * ((key as f32 - 69.0) / 12.0).exp2();
            voice.phase = (voice.phase + TAU * frequency / self.sample_rate) % TAU;
        }
        sum
    }
}

impl<'a> PluginAudioProcessor<'a, Shared, MainThread<'a>> for SynthProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &MainThread<'a>,
        shared: &'a Shared,
        config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self {
            voices: [Voice::default(); 128],
            sustain: false,
            sample_rate: config.sample_rate as f32,
            fault_nan: shared.fault == Fault::Nan,
        })
    }

    fn process(
        &mut self,
        _process: Process,
        mut audio: Audio,
        events: Events,
    ) -> Result<ProcessStatus, PluginError> {
        let mut port = audio
            .port_pair(0)
            .ok_or(PluginError::Message("no audio port"))?;
        let mut channels = port
            .channels()?
            .into_f32()
            .ok_or(PluginError::Message("not 32-bit audio"))?;
        let Some(ChannelPair::OutputOnly(left)) = channels.channel_pair(0) else {
            return Err(PluginError::Message("expected a stereo output"));
        };
        let Some(ChannelPair::OutputOnly(right)) = channels.channel_pair(1) else {
            return Err(PluginError::Message("expected a stereo output"));
        };

        let mut pending = events.input.iter().peekable();
        for (frame, (left, right)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            while let Some(event) = pending.next_if(|e| e.header().time() as usize <= frame) {
                if let Some(event) = event.as_core_event() {
                    self.handle(event);
                }
            }
            let mut sample = self.next_sample();
            if self.fault_nan {
                sample = f32::NAN;
            }
            *left = sample;
            *right = sample;
        }
        Ok(ProcessStatus::Continue)
    }

    fn reset(&mut self) {
        self.voices = [Voice::default(); 128];
        self.sustain = false;
    }
}

impl PluginTailImpl for SynthProcessor {
    fn get(&self) -> TailLength {
        TailLength::Finite(RELEASE_FRAMES)
    }
}
