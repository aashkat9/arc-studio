//! The effect: a gain, then a delay that is reported as latency.

use std::sync::atomic::Ordering;

use clack_extensions::params::PluginAudioProcessorParams;
use clack_extensions::tail::{PluginTailImpl, TailLength};
use clack_plugin::events::Pckn;
use clack_plugin::events::event_types::ParamValueEvent;
use clack_plugin::events::io::{InputEvents, OutputEvents};
use clack_plugin::prelude::*;

use crate::{Fault, MainThread, Shared};

/// How many events the `flood` fault sends in each block.
pub const FLOOD_EVENTS: u32 = 2_000;
const MAX_DELAY: usize = 4096;

pub struct GainProcessor<'a> {
    host: HostAudioProcessorHandle<'a>,
    restart_requested: bool,
    shared: &'a Shared,
    delay: usize,
    lines: [Vec<f32>; 2],
    write: usize,
}

impl<'a> PluginAudioProcessor<'a, Shared, MainThread<'a>> for GainProcessor<'a> {
    fn activate(
        host: HostAudioProcessorHandle<'a>,
        _main_thread: &MainThread<'a>,
        shared: &'a Shared,
        _config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        match shared.fault {
            Fault::Slow => std::thread::sleep(std::time::Duration::from_secs(1)),
            Fault::CrashActivate => std::process::abort(),
            _ => {}
        }
        let latency = shared.latency.load(Ordering::Relaxed);
        shared.active_latency.store(latency, Ordering::Relaxed);
        Ok(Self {
            host,
            restart_requested: false,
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
        if self.shared.fault == Fault::CrashProcess {
            std::process::abort();
        }
        if self.shared.fault == Fault::Burn {
            let began = std::time::Instant::now();
            while began.elapsed() < std::time::Duration::from_millis(500) {
                std::hint::spin_loop();
            }
        }
        self.shared.apply_events(events.input);
        self.shared.editor.send_edits(events.output);
        let latency_changed = self.shared.latency.load(Ordering::Relaxed) as usize != self.delay;
        if self.shared.fault == Fault::RestartLoop || (latency_changed && !self.restart_requested) {
            self.restart_requested = true;
            self.host.shared().request_restart();
        }
        if self.shared.fault == Fault::Flood {
            for index in 0..FLOOD_EVENTS {
                let event =
                    ParamValueEvent::new(0, ClapId::new(0), Pckn::match_all(), f64::from(index));
                // A host may refuse events it has no room for.
                let _ = events.output.try_push(event);
            }
        }

        let sign = if self.shared.inverted.load(Ordering::Relaxed) {
            -1.0
        } else {
            1.0
        };
        let factor = sign * 10.0_f32.powf(self.shared.gain_db() as f32 / 20.0);
        let mut port = audio
            .port_pair(0)
            .ok_or(PluginError::Message("no audio port"))?;
        let mut channels = port
            .channels()?
            .into_f32()
            .ok_or(PluginError::Message("not 32-bit audio"))?;
        let frames = channels.frames_count() as usize;
        let length = MAX_DELAY + 1;
        for (index, line) in self.lines.iter_mut().enumerate() {
            let Some(ChannelPair::InputOutput(input, output)) = channels.channel_pair(index) else {
                return Err(PluginError::Message("expected separate stereo buffers"));
            };
            for (frame, (input, output)) in input.iter().zip(output.iter_mut()).enumerate() {
                let write = (self.write + frame) % length;
                line[write] = *input * factor;
                *output = line[(write + length - self.delay) % length];
                if self.shared.fault == Fault::Nan {
                    *output = f32::NAN;
                }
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

impl PluginAudioProcessorParams for GainProcessor<'_> {
    fn flush(&mut self, input: &InputEvents, output: &mut OutputEvents) {
        self.shared.apply_events(input);
        // As some real plugins do, this one tells about edits only while it processes.
        if self.shared.fault != Fault::Floating {
            self.shared.editor.send_edits(output);
        }
    }
}

impl PluginTailImpl for GainProcessor<'_> {
    fn get(&self) -> TailLength {
        TailLength::Finite(1000)
    }
}
