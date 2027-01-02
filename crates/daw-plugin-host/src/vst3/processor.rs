//! The audio half of a VST3 plugin in the engine's terms. Nothing here allocates, locks or
//! waits.

use daw_dsp::{Event, SideBuffer, TransportInfo};
use daw_model::{PPQN, ParamId, Tick};
use daw_vst3::{ParamEdit, ProcessError, Transport, Vst3Processor};

use crate::events::{PluginEdit, PluginOutput};
use crate::format::{Notes, ProcessFault, Tail};

pub(crate) struct Vst3NodeProcessor {
    processor: Vst3Processor,
    /// The IDs of the meters and other values the plugin only reports, sorted. They are not
    /// the user's edits.
    read_only: Box<[u32]>,
    sample_rate: f64,
    tail: Option<Tail>,
}

impl Vst3NodeProcessor {
    /// `tail` is what the plugin said when it was activated.
    pub(crate) fn new(
        processor: Vst3Processor,
        mut read_only: Box<[u32]>,
        sample_rate: f64,
        tail: daw_vst3::Tail,
        instrument: bool,
    ) -> Self {
        read_only.sort_unstable();
        let tail = match tail {
            // Many instruments say they have none and still release their notes.
            daw_vst3::Tail::None if instrument => None,
            daw_vst3::Tail::None => Some(Tail::Samples(0)),
            daw_vst3::Tail::Samples(samples) => Some(Tail::Samples(samples)),
            daw_vst3::Tail::Infinite => Some(Tail::Infinite),
        };
        Self {
            processor,
            read_only,
            sample_rate,
            tail,
        }
    }

    /// Adds the window's edits and then `events` to what waits for the next call, so that
    /// automation wins over the window in the same block. What an earlier block did not take
    /// stays, so that no note is left hanging.
    pub(crate) fn queue(&mut self, events: &[Event], notes: Notes, edits: &mut PluginOutput) {
        let kept = self.processor.apply_edits(|edit| {
            // A full queue is noted by `push`.
            edits.push(plugin_edit(edit));
        });
        if !kept {
            edits.lose();
        }
        // An event the plugin's full list refuses is counted by the processor and dropped.
        for event in events {
            match *event {
                Event::ParamChange {
                    offset,
                    param: ParamId::Plugin(param),
                    value,
                } => {
                    self.processor.set_param(offset, param, value);
                }
                // A plugin has no parameters of a stock device.
                Event::ParamChange { .. } => {}
                Event::NoteOn {
                    offset,
                    channel,
                    key,
                    velocity,
                    id,
                } if notes == Notes::Send => {
                    let velocity = f32::from(velocity) / 127.0;
                    self.processor
                        .note_on(offset, channel, key, velocity, id.get());
                }
                Event::NoteOff {
                    offset,
                    channel,
                    key,
                    id,
                } if notes == Notes::Send => {
                    self.processor.note_off(offset, channel, key, id.get());
                }
                Event::MidiCc {
                    offset,
                    channel,
                    controller,
                    value,
                } if notes == Notes::Send => {
                    let value = f64::from(value) / 127.0;
                    self.processor
                        .controller(offset, channel, controller, value);
                }
                Event::NoteOn { .. } | Event::NoteOff { .. } | Event::MidiCc { .. } => {}
            }
        }
    }

    pub(crate) fn process(
        &mut self,
        transport: Option<&TransportInfo>,
        left: &mut [f32],
        right: &mut [f32],
        side: &[SideBuffer],
        edits: &mut PluginOutput,
    ) -> Result<(), ProcessFault> {
        let transport = transport.map_or_else(Transport::default, |transport| {
            vst3_transport(transport, self.sample_rate)
        });
        let frames = left.len();
        let side = side
            .iter()
            .map(|side| (side.port, &side.left[..frames], &side.right[..frames]));
        match self.processor.process(&transport, left, right, side) {
            Ok(()) => {
                self.report_output(edits);
                Ok(())
            }
            Err(ProcessError::Refused(_)) => Err(ProcessFault::NotStarted),
            Err(_) => Err(ProcessFault::Failed),
        }
    }

    /// Passes on what waits, without audio.
    pub(crate) fn flush(&mut self, edits: &mut PluginOutput) {
        if !self.processor.has_pending() {
            return;
        }
        if self.processor.flush().is_ok() {
            self.report_output(edits);
        }
    }

    /// The next block starts the plugin again, so this is the reset as well as the stop.
    pub(crate) fn stop(&mut self) {
        self.processor.stop();
    }

    pub(crate) fn tail(&self) -> Option<Tail> {
        self.tail
    }

    /// The values the plugin changed in its last call.
    fn report_output(&self, edits: &mut PluginOutput) {
        let read_only = &self.read_only;
        self.processor.output_params(|param, value| {
            if read_only.binary_search(&param).is_err() {
                edits.push(PluginEdit::Value {
                    param,
                    value,
                    recorded: false,
                });
            }
        });
    }
}

fn plugin_edit(edit: ParamEdit) -> PluginEdit {
    match edit {
        ParamEdit::Begin { id } => PluginEdit::Begin { param: id },
        ParamEdit::Value { id, value } => PluginEdit::Value {
            param: id,
            value,
            recorded: true,
        },
        ParamEdit::End { id } => PluginEdit::End { param: id },
    }
}

fn vst3_transport(transport: &TransportInfo, sample_rate: f64) -> Transport {
    let quarters = |tick: Tick| tick.0 as f64 / PPQN as f64;
    let signature = transport.time_signature;
    Transport {
        playing: transport.playing,
        tempo: transport.tempo_bpm,
        time_signature: (
            u16::from(signature.numerator),
            u16::from(signature.denominator),
        ),
        samples: (transport.seconds * sample_rate).round() as i64,
        quarters: quarters(transport.tick_pos),
        bar_start: quarters(transport.bar_start),
        loop_range: transport
            .loop_range
            .map(|range| (quarters(range.start), quarters(range.end))),
    }
}

#[cfg(test)]
mod tests {
    use daw_dsp::PlayedNoteId;
    use std::path::Path;
    use std::sync::Arc;

    use daw_model::{TickRange, TimeSignature};
    use daw_vst3::{ActivateConfig, Modules, RenderMode, Vst3Instance};
    use daw_vst3_test_plugin as plugin;
    use plugin::Probe;

    use super::*;
    use crate::events::{PluginEdits, plugin_output};

    const FRAMES: usize = 512;

    /// The fields drop in this order: the processor before its instance.
    struct Running {
        node: Vst3NodeProcessor,
        output: PluginOutput,
        edits: PluginEdits,
        probe: Probe,
        _instance: Vst3Instance,
        _modules: Modules,
        _dir: tempfile::TempDir,
    }

    fn run(class: &str) -> Running {
        let dir = tempfile::tempdir().unwrap();
        let path: &Path = &plugin::install(dir.path(), "test").unwrap();
        let probe = Probe::open(path).unwrap();
        let mut modules = Modules::default();
        let module = modules.load(path).unwrap();
        let mut instance = Vst3Instance::create(
            module,
            class.parse().unwrap(),
            RenderMode::Live,
            Arc::new(|| {}),
        )
        .unwrap();
        let config = ActivateConfig {
            sample_rate: 48_000.0,
            max_frames: FRAMES as u32,
        };
        let activation = instance.activate(config, &[]).unwrap();
        let read_only = instance
            .params()
            .iter()
            .filter(|param| param.read_only)
            .map(|param| param.id)
            .collect();
        let node = Vst3NodeProcessor::new(
            activation.processor,
            read_only,
            48_000.0,
            activation.tail,
            false,
        );
        let (output, edits) = plugin_output();
        let _ = probe.take_calls();
        Running {
            node,
            output,
            edits,
            probe,
            _instance: instance,
            _modules: modules,
            _dir: dir,
        }
    }

    impl Running {
        /// One block of 0.5 with `events`.
        fn block(&mut self, events: &[Event]) -> (Result<(), ProcessFault>, f32) {
            let mut left = [0.5; FRAMES];
            let mut right = [0.5; FRAMES];
            self.node.queue(events, Notes::Send, &mut self.output);
            let result = self
                .node
                .process(None, &mut left, &mut right, &[], &mut self.output);
            (result, left[FRAMES - 1])
        }
    }

    fn gain(value: f64) -> Event {
        Event::ParamChange {
            offset: 0,
            param: ParamId::Plugin(0),
            value,
        }
    }

    const NOTE_OFF: Event = Event::NoteOff {
        offset: 0,
        channel: 0,
        key: 60,
        id: PlayedNoteId::FIRST,
    };

    #[test]
    fn the_transport_is_told_in_quarters_and_samples() {
        let transport = TransportInfo {
            playing: true,
            tempo_bpm: 90.0,
            tick_pos: Tick(PPQN * 9),
            seconds: 6.0,
            bar_start: Tick(PPQN * 8),
            bar_number: 2,
            time_signature: TimeSignature {
                numerator: 4,
                denominator: 4,
            },
            loop_range: Some(TickRange {
                start: Tick(PPQN * 4),
                end: Tick(PPQN * 12),
            }),
        };

        assert_eq!(
            vst3_transport(&transport, 48_000.0),
            Transport {
                playing: true,
                tempo: 90.0,
                time_signature: (4, 4),
                samples: 288_000,
                quarters: 9.0,
                bar_start: 8.0,
                loop_range: Some((4.0, 12.0)),
            }
        );
    }

    #[test]
    fn what_a_refused_block_did_not_take_is_sent_with_the_next() {
        let mut running = run(plugin::TWIN_REFUSES_ONCE);
        let quiet = gain(plugin::gain_value(-60.0));

        assert_eq!(
            running.block(&[quiet, NOTE_OFF]).0,
            Err(ProcessFault::NotStarted)
        );
        let (result, level) = running.block(&[]);

        assert_eq!(result, Ok(()));
        assert!(level < 0.01, "the change was dropped: {level}");
    }

    #[test]
    fn dropped_notes_leave_nothing_to_send() {
        let mut running = run(plugin::TWIN_SYNTH);
        let events = [
            Event::NoteOn {
                offset: 0,
                channel: 0,
                key: 60,
                velocity: 100,
                id: PlayedNoteId::FIRST,
            },
            NOTE_OFF,
            Event::MidiCc {
                offset: 0,
                channel: 0,
                controller: 64,
                value: 127,
            },
        ];

        running
            .node
            .queue(&events, Notes::Drop, &mut running.output);

        assert!(!running.node.processor.has_pending());
    }

    #[test]
    fn a_flush_with_nothing_waiting_does_not_call_the_plugin() {
        let mut running = run(plugin::TWIN_GAIN);

        running.node.flush(&mut running.output);
        assert!(running.probe.take_calls().is_empty());

        running
            .node
            .queue(&[gain(0.5)], Notes::Drop, &mut running.output);
        running.node.flush(&mut running.output);
        assert_eq!(running.probe.take_calls(), ["twin.flush"]);
    }

    #[test]
    fn a_meter_is_not_an_edit() {
        let mut running = run(plugin::TWIN_GAIN);

        running.block(&[]).0.unwrap();
        running.block(&[]).0.unwrap();

        assert_eq!(running.edits.next(), None);
    }

    #[test]
    fn edits_that_do_not_fit_are_told_as_lost() {
        let mut running = run(plugin::TWIN_FLOOD);

        running.block(&[]).0.unwrap();
        running.block(&[]).0.unwrap();

        assert!(running.edits.take_lost());
    }
}
