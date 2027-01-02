//! The audio of every bus. Only the first main bus each way and the side inputs in use have
//! memory of their own; every other channel points at one scratch block, so a plugin never
//! meets a null pointer. After the buffer handling of `vst3-host`.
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
    /// The channels of the buses with memory, one block after another.
    audio: Vec<f32>,
    /// Where in `audio` each bus begins, if it has memory.
    offsets: Vec<Option<usize>>,
    scratch: Vec<f32>,
    /// Every channel of every bus, in order.
    pointers: Vec<*mut f32>,
    max_frames: usize,
}

impl Buffers {
    pub(crate) fn new(
        buses: &[Bus],
        max_frames: usize,
        side_inputs: &[u32],
    ) -> Result<Self, Vst3Error> {
        Ok(Self {
            inputs: Side::new(buses, BusDirection::Input, max_frames, side_inputs)?,
            outputs: Side::new(buses, BusDirection::Output, max_frames, &[])?,
        })
    }

    /// Fills the inputs from the two sides and from `side`, clears the outputs and sets the
    /// silence flags. The blocks are not longer than `max_frames`.
    pub(crate) fn fill<'a>(
        &mut self,
        left: &[f32],
        right: &[f32],
        side: impl Iterator<Item = (u32, &'a [f32], &'a [f32])>,
    ) {
        let frames = left.len();
        self.inputs.clear(frames);
        self.outputs.clear(frames);

        let main = self.inputs.main;
        if let Some(main) = main {
            self.inputs.fill_bus(main, left, right);
        }
        for (port, left, right) in side {
            let bus = port as usize;
            if Some(bus) != main {
                self.inputs.fill_bus(bus, left, right);
            }
        }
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
                let start = outputs.offsets[main].unwrap_or(0) + channel * outputs.max_frames;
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
    fn new(
        buses: &[Bus],
        direction: BusDirection,
        max_frames: usize,
        side_inputs: &[u32],
    ) -> Result<Self, Vst3Error> {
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
        let mut samples = 0;
        let offsets = side
            .iter()
            .enumerate()
            .map(|(index, bus)| {
                let used =
                    Some(index) == main || side_inputs.iter().any(|&port| port as usize == index);
                used.then(|| {
                    let offset = samples;
                    samples += bus.numChannels as usize * max_frames;
                    offset
                })
            })
            .collect();
        let channels = side.iter().map(|bus| bus.numChannels as usize).sum();
        Ok(Self {
            buses: side,
            main,
            audio: vec![0.0; samples],
            offsets,
            scratch: vec![0.0; max_frames],
            pointers: vec![std::ptr::null_mut(); channels],
            max_frames,
        })
    }

    /// Writes a stereo signal into a bus with memory: mono gets the average, and channels past
    /// the second stay silent.
    fn fill_bus(&mut self, bus: usize, left: &[f32], right: &[f32]) {
        let Some(Some(offset)) = self.offsets.get(bus).copied() else {
            return;
        };
        let frames = left.len();
        let channels = self.buses[bus].numChannels as usize;
        let mut silent = 0;
        for channel in 0..channels {
            let start = offset + channel * self.max_frames;
            let samples = &mut self.audio[start..start + frames];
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
        self.buses[bus].silenceFlags = silent;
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
                let pointer = match self.offsets[index] {
                    Some(offset) => audio.wrapping_add(offset + channel * self.max_frames),
                    None => scratch,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::info::BusInfo;
    use vst3::Steinberg::Vst;

    fn input(index: i32, main: bool, channels: u32) -> Bus {
        Bus {
            media: Vst::MediaTypes_::kAudio as Vst::MediaType,
            direction: Vst::BusDirections_::kInput as Vst::BusDirection,
            index,
            info: BusInfo {
                kind: BusKind::Audio,
                direction: BusDirection::Input,
                main,
                name: String::new(),
                channels,
            },
        }
    }

    #[test]
    fn a_side_bus_has_memory_of_its_own_and_honest_silence_flags() {
        let buses = [input(0, true, 2), input(1, false, 2), input(2, false, 1)];
        let mut buffers = Buffers::new(&buses, 2, &[1]).unwrap();
        let (main, side, silence) = ([1.0, 1.0], [0.0, 0.5], [0.0, 0.0]);

        buffers.fill(&main, &main, [(1, &side[..], &silence[..])].into_iter());

        let flags: Vec<u64> = buffers
            .inputs
            .buses
            .iter()
            .map(|bus| bus.silenceFlags)
            .collect();
        // The right side of the side input is silent, and the bus that is off has no memory.
        assert_eq!(flags, [0, 0b10, ALL_SILENT]);
        assert_eq!(buffers.inputs.offsets, [Some(0), Some(4), None]);
        assert_eq!(
            buffers.inputs.audio,
            [1.0, 1.0, 1.0, 1.0, 0.0, 0.5, 0.0, 0.0]
        );

        // Without a signal it is silent again.
        buffers.fill(&main, &main, std::iter::empty());
        assert_eq!(buffers.inputs.buses[1].silenceFlags, ALL_SILENT);
        assert!(
            buffers.inputs.audio[4..]
                .iter()
                .all(|&sample| sample == 0.0)
        );
    }
}
