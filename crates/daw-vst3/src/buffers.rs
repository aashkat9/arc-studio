//! The audio of every bus. Only the first main bus each way has memory of its own; every other
//! channel points at one scratch block, so a plugin never meets a null pointer. After the
//! buffer handling of `vst3-host`.
#![allow(unsafe_code)]

use vst3::Steinberg::Vst::{AudioBusBuffers, AudioBusBuffers__type0};

use crate::Vst3Error;
use crate::info::{self, Bus, BusDirection, BusKind};

/// Silence flags are one bit per channel.
const MAX_CHANNELS: u32 = 64;
/// The flags of a bus that carries nothing.
const ALL_SILENT: u64 = u64::MAX;

pub(crate) struct Buffers {
    inputs: Side,
    outputs: Side,
}

/// The buses of one direction.
struct Side {
    /// One per audio bus, at its index.
    buses: Vec<AudioBusBuffers>,
    /// The bus that carries audio.
    main: Option<usize>,
    /// The channels of the main bus, one block after another.
    audio: Vec<f32>,
    scratch: Vec<f32>,
    /// Every channel of every bus, in order.
    pointers: Vec<*mut f32>,
    max_frames: usize,
}

impl Buffers {
    pub(crate) fn new(buses: &[Bus], max_frames: usize) -> Result<Self, Vst3Error> {
        Ok(Self {
            inputs: Side::new(buses, BusDirection::Input, max_frames)?,
            outputs: Side::new(buses, BusDirection::Output, max_frames)?,
        })
    }

    /// Fills the inputs from the two sides, clears the outputs and sets the silence flags.
    /// The blocks are not longer than `max_frames`.
    pub(crate) fn fill(&mut self, left: &[f32], right: &[f32]) {
        let frames = left.len();
        self.inputs.clear(frames);
        self.outputs.clear(frames);

        let inputs = &mut self.inputs;
        let Some(main) = inputs.main else {
            return;
        };
        let channels = inputs.buses[main].numChannels as usize;
        let mut silent = 0;
        for channel in 0..channels {
            let start = channel * inputs.max_frames;
            let samples = &mut inputs.audio[start..start + frames];
            match channel {
                0 if channels == 1 => {
                    for (sample, (left, right)) in samples.iter_mut().zip(left.iter().zip(right)) {
                        *sample = (left + right) * 0.5;
                    }
                }
                0 => samples.copy_from_slice(left),
                1 => samples.copy_from_slice(right),
                _ => {}
            }
            if samples.iter().all(|sample| *sample == 0.0) {
                silent |= 1 << channel;
            }
        }
        inputs.buses[main].silenceFlags = silent;
    }

    /// Copies the main output to the two sides. Without one they stay as they are.
    pub(crate) fn copy_output(&self, left: &mut [f32], right: &mut [f32]) {
        let outputs = &self.outputs;
        let Some(main) = outputs.main else {
            return;
        };
        let bus = &outputs.buses[main];
        let channels = bus.numChannels as usize;
        if channels == 0 {
            return;
        }
        for (channel, side) in [(0, left), (1.min(channels - 1), right)] {
            if bus.silenceFlags & (1 << channel) != 0 {
                side.fill(0.0);
            } else {
                let start = channel * outputs.max_frames;
                side.copy_from_slice(&outputs.audio[start..start + side.len()]);
            }
        }
    }

    /// The input and output buses for one call. The channel pointers are written anew each
    /// time, because borrowing the buffers in between made the old ones invalid.
    pub(crate) fn buses(&mut self) -> [&mut [AudioBusBuffers]; 2] {
        [self.inputs.point(), self.outputs.point()]
    }
}

impl Side {
    fn new(buses: &[Bus], direction: BusDirection, max_frames: usize) -> Result<Self, Vst3Error> {
        let audio = || {
            buses.iter().filter(move |bus| {
                bus.info.kind == BusKind::Audio && bus.info.direction == direction
            })
        };
        let count = audio().map(|bus| bus.index as usize + 1).max().unwrap_or(0);
        let empty = AudioBusBuffers {
            numChannels: 0,
            silenceFlags: 0,
            __field0: AudioBusBuffers__type0 {
                channelBuffers32: std::ptr::null_mut(),
            },
        };
        let mut side = vec![empty; count];
        for bus in audio() {
            if bus.info.channels > MAX_CHANNELS {
                return Err(Vst3Error::Activate(format!(
                    "a bus has {} channels, more than {MAX_CHANNELS}",
                    bus.info.channels
                )));
            }
            side[bus.index as usize].numChannels = bus.info.channels as i32;
        }
        let main = info::main_audio_bus(buses, direction).map(|index| index as usize);
        let main_channels = main.map_or(0, |main| side[main].numChannels as usize);
        let channels = side.iter().map(|bus| bus.numChannels as usize).sum();
        Ok(Self {
            buses: side,
            main,
            audio: vec![0.0; main_channels * max_frames],
            scratch: vec![0.0; max_frames],
            pointers: vec![std::ptr::null_mut(); channels],
            max_frames,
        })
    }

    /// Silences all memory. Only the main bus is not marked silent.
    fn clear(&mut self, frames: usize) {
        self.audio.fill(0.0);
        self.scratch[..frames].fill(0.0);
        for (index, bus) in self.buses.iter_mut().enumerate() {
            bus.silenceFlags = if Some(index) == self.main {
                0
            } else {
                ALL_SILENT
            };
        }
    }

    fn point(&mut self) -> &mut [AudioBusBuffers] {
        let audio = self.audio.as_mut_ptr();
        let scratch = self.scratch.as_mut_ptr();
        let pointers = self.pointers.as_mut_ptr();
        let mut start = 0;
        for (index, bus) in self.buses.iter().enumerate() {
            for channel in 0..bus.numChannels as usize {
                let pointer = if Some(index) == self.main {
                    audio.wrapping_add(channel * self.max_frames)
                } else {
                    scratch
                };
                // SAFETY: `pointers` has a place for every channel of every bus.
                unsafe { pointers.add(start + channel).write(pointer) };
            }
            start += bus.numChannels as usize;
        }
        let mut start = 0;
        for bus in &mut self.buses {
            bus.__field0.channelBuffers32 = pointers.wrapping_add(start);
            start += bus.numChannels as usize;
        }
        &mut self.buses
    }
}
