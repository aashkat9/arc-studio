//! Translates the engine's events into CLAP events, and takes what a plugin sends back.

use clack_host::events::event_types::{MidiEvent, NoteOffEvent, NoteOnEvent, ParamValueEvent};
use clack_host::events::io::{EventBuffer, OutputEventBuffer, TryPushError};
use clack_host::events::spaces::CoreEventSpace;
use clack_host::events::{Event as _, EventFlags, Match, UnknownEvent};
use clack_host::prelude::*;
use daw_dsp::Event;
use daw_model::ParamId;

use crate::events::{PluginEdit, PluginOutput};

/// How a plugin's note port takes notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoteDialectInUse {
    Clap,
    Midi,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct NoteInput {
    /// `None` when the plugin takes no notes Arc can send.
    pub(crate) notes: Option<NoteDialectInUse>,
    /// Whether the port takes MIDI, which controllers need.
    pub(crate) midi: bool,
}

/// Appends `events`, which are already in time order, to `out`.
pub(crate) fn translate(events: &[Event], input: NoteInput, out: &mut EventBuffer) {
    for event in events {
        match *event {
            Event::ParamChange {
                offset,
                param: ParamId::Plugin(param),
                value,
            } => {
                if let Some(param) = ClapId::from_raw(param) {
                    out.push(&ParamValueEvent::new(
                        offset,
                        param,
                        Pckn::match_all(),
                        value,
                    ));
                }
            }
            // A plugin has no parameters of a stock device.
            Event::ParamChange { .. } => {}
            Event::NoteOn {
                offset,
                channel,
                key,
                velocity,
            } => match input.notes {
                Some(NoteDialectInUse::Clap) => {
                    let velocity = f64::from(velocity) / 127.0;
                    out.push(&NoteOnEvent::new(offset, note(channel, key), velocity));
                }
                Some(NoteDialectInUse::Midi) => {
                    out.push(&MidiEvent::new(offset, 0, [0x90 | channel, key, velocity]));
                }
                None => {}
            },
            Event::NoteOff {
                offset,
                channel,
                key,
            } => match input.notes {
                Some(NoteDialectInUse::Clap) => {
                    out.push(&NoteOffEvent::new(offset, note(channel, key), 0.0));
                }
                Some(NoteDialectInUse::Midi) => {
                    out.push(&MidiEvent::new(offset, 0, [0x80 | channel, key, 0]));
                }
                None => {}
            },
            Event::MidiCc {
                offset,
                channel,
                controller,
                value,
            } => {
                if input.midi {
                    out.push(&MidiEvent::new(
                        offset,
                        0,
                        [0xb0 | channel, controller, value],
                    ));
                }
            }
        }
    }
}

fn note(channel: u8, key: u8) -> Pckn {
    Pckn::new(0_u16, u16::from(channel), u16::from(key), Match::<u32>::All)
}

/// Takes and drops whatever a plugin sends while it is being set up: Arc caused that itself.
pub(crate) struct DiscardEvents;

impl OutputEventBuffer for DiscardEvents {
    fn try_push(&mut self, _event: &UnknownEvent) -> Result<(), TryPushError> {
        Ok(())
    }
}

impl OutputEventBuffer for PluginOutput {
    fn try_push(&mut self, event: &UnknownEvent) -> Result<(), TryPushError> {
        // Notes and everything else a plugin may send have nowhere to go.
        let Some(edit) = plugin_edit(event) else {
            return Ok(());
        };
        if self.push(edit) {
            Ok(())
        } else {
            Err(TryPushError::new())
        }
    }
}

fn plugin_edit(event: &UnknownEvent) -> Option<PluginEdit> {
    let edit = match event.as_core_event()? {
        CoreEventSpace::ParamValue(change) => PluginEdit::Value {
            param: change.param_id()?.get(),
            value: change.value(),
            recorded: !change.header().flags().contains(EventFlags::DONT_RECORD),
        },
        CoreEventSpace::ParamGestureBegin(gesture) => PluginEdit::Begin {
            param: gesture.param_id()?.get(),
        },
        CoreEventSpace::ParamGestureEnd(gesture) => PluginEdit::End {
            param: gesture.param_id()?.get(),
        },
        _ => return None,
    };
    Some(edit)
}
