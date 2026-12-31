//! The instrument: one sine per held key, or per note ID, with a short linear release.

use std::f32::consts::TAU;
use std::sync::atomic::Ordering;

use clack_extensions::tail::{PluginTailImpl, TailLength};
use clack_plugin::events::Match;
use clack_plugin::events::spaces::CoreEventSpace;
use clack_plugin::prelude::*;

use crate::{Fault, MainThread, Shared};

const RELEASE_FRAMES: u32 = 480;
const SUSTAIN_CONTROLLER: u8 = 64;
const OVERLAP_CONTROLLER: u8 = 119;

#[derive(Clone, Copy, Default)]
struct Voice {
    key: usize,
    /// The note's ID, if the synth tells notes apart by it.
    id: Option<u32>,
    amplitude: f32,
    phase: f32,
    /// The key is down.
    held: bool,
    /// Frames left of the release, once it has started.
    release_left: u32,
}

pub struct SynthProcessor<'a> {
    host: HostAudioProcessorHandle<'a>,
    shared: &'a Shared,
    voices: [Voice; 128],
    sustain: bool,
    sample_rate: f32,
    fault_nan: bool,
}

impl SynthProcessor<'_> {
    fn by_id(&self) -> bool {
        self.shared.fault == Fault::Overlap
    }

    fn note_on(&mut self, key: usize, id: Option<u32>, velocity: f32) {
        let key = key % 128;
        let slot = if self.by_id() {
            let free = self.voices.iter().position(|voice| voice.amplitude == 0.0);
            free.unwrap_or(key)
        } else {
            key
        };
        self.voices[slot] = Voice {
            key,
            id,
            amplitude: 0.25 * velocity,
            phase: 0.0,
            held: true,
            release_left: 0,
        };
    }

    /// Without an ID, every note on the key.
    fn note_off(&mut self, key: usize, id: Option<u32>) {
        let by_id = self.by_id();
        let sustain = self.sustain;
        for voice in &mut self.voices {
            if voice.key != key % 128 || (by_id && id.is_some() && voice.id != id) {
                continue;
            }
            voice.held = false;
            if !sustain && voice.amplitude > 0.0 && voice.release_left == 0 {
                voice.release_left = RELEASE_FRAMES;
            }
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
                    let id = note.note_id().into_specific();
                    self.note_on(usize::from(key), id, note.velocity() as f32);
                }
            }
            CoreEventSpace::NoteOff(note) => {
                if let Match::Specific(key) = note.key() {
                    self.note_off(usize::from(key), note.note_id().into_specific());
                }
            }
            CoreEventSpace::Midi(midi) => {
                let [status, data1, data2] = midi.data();
                match status & 0xf0 {
                    0x90 if data2 > 0 => {
                        self.note_on(usize::from(data1), None, f32::from(data2) / 127.0);
                    }
                    0x80 | 0x90 => self.note_off(usize::from(data1), None),
                    0xb0 if data1 == SUSTAIN_CONTROLLER => self.set_sustain(data2 >= 64),
                    0xb0 if data1 == OVERLAP_CONTROLLER && self.by_id() => {
                        self.shared
                            .overlapping
                            .store(data2 >= 64, Ordering::Relaxed);
                        self.shared
                            .overlapping_changed
                            .store(true, Ordering::Relaxed);
                        self.host.shared().request_callback();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn next_sample(&mut self) -> f32 {
        let mut sum = 0.0;
        for voice in &mut self.voices {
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
            let frequency = 440.0 * ((voice.key as f32 - 69.0) / 12.0).exp2();
            voice.phase = (voice.phase + TAU * frequency / self.sample_rate) % TAU;
        }
        sum
    }
}

impl<'a> PluginAudioProcessor<'a, Shared, MainThread<'a>> for SynthProcessor<'a> {
    fn activate(
        host: HostAudioProcessorHandle<'a>,
        _main_thread: &MainThread<'a>,
        shared: &'a Shared,
        config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self {
            host,
            shared,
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

impl PluginTailImpl for SynthProcessor<'_> {
    fn get(&self) -> TailLength {
        TailLength::Finite(RELEASE_FRAMES)
    }
}
