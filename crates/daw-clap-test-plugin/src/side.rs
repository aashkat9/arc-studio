//! "Side Input": puts out what arrives at its second input, after the delay of the gain, or
//! silence while that input is off.

use std::sync::atomic::Ordering;

use clack_extensions::audio_ports::PluginAudioPorts;
use clack_extensions::audio_ports_activation::{
    PluginAudioPortsActivation, PluginAudioPortsActivationImpl, PluginAudioPortsActivationSetImpl,
    SampleSize,
};
use clack_extensions::latency::PluginLatency;
use clack_extensions::params::{PluginAudioProcessorParams, PluginParams};
use clack_extensions::state::PluginState;
use clack_plugin::events::io::{InputEvents, OutputEvents};
use clack_plugin::prelude::*;

use crate::{MainThread, Shared};

const MAX_DELAY: usize = 4096;
/// The most channels a side input of these plugins has.
const MAX_CHANNELS: usize = 4;

pub(crate) struct Side;
pub(crate) struct SideFixed;

impl Plugin for Side {
    type AudioProcessor<'a> = SideProcessor<'a>;
    type Shared<'a> = Shared;
    type MainThread<'a> = MainThread<'a>;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, _: Option<&Shared>) {
        builder
            .register::<PluginAudioPorts>()
            .register::<PluginAudioPortsActivation>()
            .register::<PluginParams>()
            .register::<PluginState>()
            .register::<PluginLatency>();
    }
}

impl Plugin for SideFixed {
    type AudioProcessor<'a> = SideProcessor<'a>;
    type Shared<'a> = Shared;
    type MainThread<'a> = MainThread<'a>;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, _: Option<&Shared>) {
        builder
            .register::<PluginAudioPorts>()
            .register::<PluginParams>()
            .register::<PluginState>()
            .register::<PluginLatency>();
    }
}

impl Shared {
    fn switch_side(&self, is_input: bool, port: u32, on: bool) -> bool {
        if !is_input || port != 1 {
            return false;
        }
        self.side_on.store(on, Ordering::Relaxed);
        self.editor.log(if on { "side on" } else { "side off" });
        true
    }
}

impl PluginAudioPortsActivationImpl for MainThread<'_> {
    fn can_activate_while_processing(&self) -> bool {
        false
    }
}

impl PluginAudioPortsActivationSetImpl for MainThread<'_> {
    fn set_active(&self, is_input: bool, port: u32, on: bool, _: SampleSize) -> bool {
        self.shared.switch_side(is_input, port, on)
    }
}

pub(crate) struct SideProcessor<'a> {
    shared: &'a Shared,
    delay: usize,
    lines: [Vec<f32>; 2],
    write: usize,
}

impl PluginAudioPortsActivationSetImpl for SideProcessor<'_> {
    fn set_active(&self, is_input: bool, port: u32, on: bool, _: SampleSize) -> bool {
        self.shared.switch_side(is_input, port, on)
    }
}

impl<'a> PluginAudioProcessor<'a, Shared, MainThread<'a>> for SideProcessor<'a> {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &MainThread<'a>,
        shared: &'a Shared,
        _config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        let latency = shared.latency.load(Ordering::Relaxed);
        shared.active_latency.store(latency, Ordering::Relaxed);
        Ok(Self {
            shared,
            delay: latency as usize,
            lines: [vec![0.0; MAX_DELAY + 1], vec![0.0; MAX_DELAY + 1]],
            write: 0,
        })
    }

    fn process(
        &mut self,
        _process: Process,
        mut audio: Audio,
        events: Events,
    ) -> Result<ProcessStatus, PluginError> {
        self.shared.apply_events(events.input);
        let frames = audio.frames_count() as usize;
        let wrong = || PluginError::Message("not the ports it declared");
        let on = self.shared.side_on.load(Ordering::Relaxed);

        // Added up first, as the ports are borrowed one at a time.
        let mut sum = [[0.0_f32; 2]; 8192];
        if frames > sum.len() {
            return Err(PluginError::Message("the block is too long"));
        }
        if on {
            let side = audio.input_port(1).ok_or_else(wrong)?;
            let channels = side.channels()?.into_f32().ok_or_else(wrong)?;
            let count = (channels.channel_count() as usize).min(MAX_CHANNELS);
            for index in 0..count {
                let channel = channels.channel(index as u32).ok_or_else(wrong)?;
                for (sum, sample) in sum.iter_mut().zip(channel.iter()) {
                    if count == 1 {
                        *sum = [*sample; 2];
                    } else {
                        sum[index % 2] += *sample;
                    }
                }
            }
        }

        let mut output = audio.output_port(0).ok_or_else(wrong)?;
        let mut channels = output.channels()?.into_f32().ok_or_else(wrong)?;
        let length = MAX_DELAY + 1;
        for (index, line) in self.lines.iter_mut().enumerate() {
            let channel = channels.channel_mut(index as u32).ok_or_else(wrong)?;
            for (frame, (sample, sum)) in channel.iter_mut().zip(&sum).enumerate() {
                let write = (self.write + frame) % length;
                line[write] = sum[index];
                *sample = line[(write + length - self.delay) % length];
            }
        }
        self.write = (self.write + frames) % length;
        Ok(ProcessStatus::Continue)
    }

    fn reset(&mut self) {
        for line in &mut self.lines {
            line.fill(0.0);
        }
    }
}

impl PluginAudioProcessorParams for SideProcessor<'_> {
    fn flush(&mut self, input: &InputEvents, _output: &mut OutputEvents) {
        self.shared.apply_events(input);
    }
}
