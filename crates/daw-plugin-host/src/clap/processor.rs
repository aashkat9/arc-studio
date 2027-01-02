//! The audio half of a CLAP instance.

use clack_extensions::params::PluginParams;
use clack_extensions::tail::{PluginTail, TailLength};
use clack_host::events::event_types::{TransportEvent, TransportFlags};
use clack_host::events::io::EventBuffer;
use clack_host::events::{EventFlags, EventHeader};
use clack_host::prelude::*;
use clack_host::utils::{BeatTime, SecondsTime};
use daw_dsp::{Event, SideBuffer, TransportInfo};
use daw_model::{PPQN, Tick};

use crate::clap::events::{NoteInput, translate};
use crate::clap::handlers::ArcHost;
use crate::clap::ports::Ports;
use crate::events::PluginOutput;
use crate::format::{Notes, ProcessFault, Tail};

/// Room for the events of one block, so filling it never allocates.
const INPUT_EVENT_CAPACITY: usize = 2048;

/// What activating an instance made and found out.
pub(crate) struct ClapSetup {
    pub(crate) processor: StoppedPluginAudioProcessor<ArcHost>,
    pub(crate) input_channels: Vec<u32>,
    pub(crate) output_channels: Vec<u32>,
    pub(crate) notes: NoteInput,
    pub(crate) params: Option<PluginParams>,
    pub(crate) tail: Option<PluginTail>,
    pub(crate) max_frames: usize,
}

pub(crate) struct ClapProcessor {
    processor: PluginAudioProcessor<ArcHost>,
    input: Ports,
    output: Ports,
    input_events: EventBuffer,
    notes: NoteInput,
    params: Option<PluginParams>,
    tail: Option<PluginTail>,
    steady_time: u64,
}

impl ClapProcessor {
    pub(crate) fn new(setup: ClapSetup) -> Self {
        Self {
            processor: setup.processor.into(),
            input: Ports::new(&setup.input_channels, setup.max_frames),
            output: Ports::new(&setup.output_channels, setup.max_frames),
            input_events: EventBuffer::with_capacity(INPUT_EVENT_CAPACITY),
            notes: setup.notes,
            params: setup.params,
            tail: setup.tail,
            steady_time: 0,
        }
    }

    pub(crate) fn queue(&mut self, events: &[Event], notes: Notes) {
        let notes = match notes {
            Notes::Send => self.notes,
            Notes::Drop => NoteInput::default(),
        };
        self.input_events.clear();
        translate(events, notes, &mut self.input_events);
    }

    pub(crate) fn process(
        &mut self,
        transport: Option<&TransportInfo>,
        left: &mut [f32],
        right: &mut [f32],
        side: &[SideBuffer],
        edits: &mut PluginOutput,
    ) -> Result<(), ProcessFault> {
        let frames = left.len();
        let transport = transport.map(transport_event);
        self.input.fill(left, right, side);
        let processor = self
            .processor
            .ensure_processing_started()
            .map_err(|_| ProcessFault::NotStarted)?;
        let inputs = self.input.inputs(frames);
        let mut outputs = self.output.outputs(frames);
        let result = processor.process(
            &inputs,
            &mut outputs,
            &InputEvents::from_buffer(&self.input_events),
            &mut OutputEvents::from_buffer(edits),
            Some(self.steady_time),
            transport.as_ref(),
        );
        self.steady_time += frames as u64;
        if result.is_err() {
            return Err(ProcessFault::Failed);
        }
        if let Some((output_left, output_right)) = self.output.main_output(frames) {
            left.copy_from_slice(output_left);
            right.copy_from_slice(output_right);
        }
        Ok(())
    }

    pub(crate) fn flush(&mut self, edits: &mut PluginOutput) {
        let Some(extension) = self.params else {
            return;
        };
        extension.flush_active(
            &mut self.processor.plugin_handle(),
            &InputEvents::from_buffer(&self.input_events),
            &mut OutputEvents::from_buffer(edits),
        );
    }

    pub(crate) fn reset(&mut self) {
        self.processor.reset();
    }

    pub(crate) fn stop(&mut self) {
        let _ = self.processor.stop_processing();
    }

    pub(crate) fn tail(&mut self) -> Option<Tail> {
        let extension = self.tail?;
        Some(match extension.get(&self.processor.plugin_handle()) {
            TailLength::Finite(frames) => Tail::Samples(frames),
            TailLength::Infinite => Tail::Infinite,
        })
    }

    pub(crate) fn take_tail_changed(&mut self) -> bool {
        self.processor
            .access_handler_mut(|audio| std::mem::take(&mut audio.tail_changed))
    }
}

fn transport_event(transport: &TransportInfo) -> TransportEvent {
    let beats = |tick: Tick| BeatTime::from_float(tick.0 as f64 / PPQN as f64);
    let mut flags = TransportFlags::HAS_TEMPO
        | TransportFlags::HAS_BEATS_TIMELINE
        | TransportFlags::HAS_SECONDS_TIMELINE
        | TransportFlags::HAS_TIME_SIGNATURE;
    if transport.playing {
        flags |= TransportFlags::IS_PLAYING;
    }
    let mut loop_start_beats = BeatTime::from_float(0.0);
    let mut loop_end_beats = BeatTime::from_float(0.0);
    if let Some(range) = transport.loop_range {
        flags |= TransportFlags::IS_LOOP_ACTIVE;
        loop_start_beats = beats(range.start);
        loop_end_beats = beats(range.end);
    }
    TransportEvent {
        header: EventHeader::new_core(0, EventFlags::empty()),
        flags,
        song_pos_beats: beats(transport.tick_pos),
        song_pos_seconds: SecondsTime::from_float(transport.seconds),
        tempo: transport.tempo_bpm,
        tempo_inc: 0.0,
        loop_start_beats,
        loop_end_beats,
        // shortcut: the loop is given in beats only. Add the seconds if a plugin needs them.
        loop_start_seconds: SecondsTime::from_float(0.0),
        loop_end_seconds: SecondsTime::from_float(0.0),
        bar_start: beats(transport.bar_start),
        bar_number: i32::try_from(transport.bar_number).unwrap_or(i32::MAX),
        time_signature_numerator: u16::from(transport.time_signature.numerator),
        time_signature_denominator: u16::from(transport.time_signature.denominator),
    }
}
