//! What the MIDI clips of one track play, worked out on the control thread.

use std::collections::{BTreeMap, BTreeSet};

use super::{HOLD_PEDALS, PEDAL_DOWN};
use daw_model::{
    DeviceKind, MidiClip, Placement, ProjectState, StockDevice, Tick, TrackId, loop_passes,
    tick_to_sample,
};

/// The start or the end of a note, in project time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NoteEdge {
    pub(super) at: u64,
    pub(super) channel: u8,
    pub(super) key: u8,
    /// The velocity of a note that starts, or `None` for one that ends.
    pub(super) starts: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ControllerPoint {
    pub(super) at: u64,
    pub(super) channel: u8,
    pub(super) controller: u8,
    pub(super) value: u8,
}

/// What the MIDI clips of one track play.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct MidiSchedule {
    /// Sorted by time, ends before starts. A key never starts twice without ending between.
    pub(super) notes: Vec<NoteEdge>,
    /// Sorted by time, with one value per time, channel and controller.
    pub(super) controllers: Vec<ControllerPoint>,
    /// Whether a note plays one sound from its start, as a drum hit does. Such a note is not
    /// started again when the playhead lands inside it: that would be a late hit.
    pub(super) one_shot: bool,
}

/// A note as it plays: cut to its placement, in project samples.
struct PlayedNote {
    start: u64,
    end: u64,
    pub(super) channel: u8,
    pub(super) key: u8,
    velocity: u8,
}

impl MidiSchedule {
    /// Whether no note ever plays.
    pub(crate) fn has_no_notes(&self) -> bool {
        self.notes.is_empty()
    }

    /// Collects the MIDI clips placed on `track`. Also returns where the last one ends, in
    /// project samples.
    pub(crate) fn build(state: &ProjectState, track: TrackId) -> (Self, u64) {
        let mut placements: Vec<(&Placement, &MidiClip)> = state
            .placements
            .values()
            .filter(|placement| placement.track == track)
            .filter_map(|placement| Some((placement, state.clips.get(&placement.clip)?.as_midi()?)))
            .collect();
        placements.sort_by_key(|(placement, _)| placement.range.start);

        let mut played = Vec::new();
        let mut controllers = BTreeMap::new();
        let mut last_end = 0;
        for (placement, clip) in placements {
            let offset = placement.source_offset_ticks;
            let length = placement.range.length();
            let to_sample = |placement_tick: u64| {
                let tick = Tick(placement.range.start.0 + placement_tick);
                tick_to_sample(tick, &state.tempo_map, state.project_sample_rate)
            };

            // The hold pedals this placement leaves down.
            let mut pedals_left_down = BTreeSet::new();
            let mut played_ticks = 0;
            // A clip shorter than its placement starts again, pass after pass.
            for pass in loop_passes(offset, length, clip.length) {
                let window = pass.ticks;
                let at_clip_tick = |clip_tick: u64| to_sample(pass.at + (clip_tick - window.start));
                played_ticks = pass.at + (window.end - window.start);

                for note in clip.notes.values() {
                    let start = note.start.0.max(window.start);
                    let end = note.start.0.saturating_add(note.length.0).min(window.end);
                    if end <= start {
                        continue;
                    }
                    played.push(PlayedNote {
                        start: at_clip_tick(start),
                        end: at_clip_tick(end),
                        channel: note.channel,
                        key: note.pitch,
                        velocity: note.velocity,
                    });
                }
                for point in &clip.controllers {
                    if point.tick.0 >= window.end {
                        continue;
                    }
                    // Points before the window all land on its first sample, where the last
                    // one replaces the others.
                    let at = at_clip_tick(point.tick.0.max(window.start));
                    controllers.insert((at, point.channel, point.controller), point.value);
                    if !HOLD_PEDALS.contains(&point.controller) {
                        continue;
                    }
                    if point.value >= PEDAL_DOWN {
                        pedals_left_down.insert((point.channel, point.controller));
                    } else {
                        pedals_left_down.remove(&(point.channel, point.controller));
                    }
                }
            }
            last_end = last_end.max(to_sample(played_ticks));
            // Lifted at the placement's end, or its notes would be held for ever. A placement
            // that starts there and sets the pedal replaces this point.
            for (channel, pedal) in pedals_left_down {
                controllers.insert((to_sample(played_ticks), channel, pedal), 0);
            }
        }

        let controllers = controllers
            .into_iter()
            .map(|((at, channel, controller), value)| ControllerPoint {
                at,
                channel,
                controller,
                value,
            })
            .collect();
        let one_shot = state.tracks.get(&track).is_some_and(|track| {
            let first = track.device_chain.first();
            let generator = first.and_then(|id| state.devices.get(id));
            matches!(
                generator.map(|device| &device.kind),
                Some(DeviceKind::Stock(StockDevice::DrumKit(_)))
            )
        });
        let schedule = Self {
            notes: note_edges(played),
            controllers,
            one_shot,
        };
        (schedule, last_end)
    }
}

/// The edges of `notes`. A note that starts while the same key sounds ends the earlier one, and
/// of notes that start together the longest plays.
fn note_edges(mut notes: Vec<PlayedNote>) -> Vec<NoteEdge> {
    notes.sort_by_key(|note| (note.channel, note.key, note.start, note.end));
    let mut edges = Vec::with_capacity(notes.len() * 2);
    for (index, note) in notes.iter().enumerate() {
        let end = match notes.get(index + 1) {
            Some(next) if (next.channel, next.key) == (note.channel, note.key) => {
                note.end.min(next.start)
            }
            _ => note.end,
        };
        if end <= note.start {
            continue;
        }
        for (at, starts) in [(note.start, Some(note.velocity)), (end, None)] {
            edges.push(NoteEdge {
                at,
                channel: note.channel,
                key: note.key,
                starts,
            });
        }
    }
    edges.sort_by_key(|edge| (edge.at, edge.starts.is_some(), edge.channel, edge.key));
    edges
}
