//! What the MIDI clips of one track play in some of their parts, worked out on the control thread.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use super::{HOLD_PEDALS, PEDAL_DOWN};
use daw_model::{
    MidiClip, NoteId, PartNumber, Placement, PlacementId, ProjectState, Tick, TrackId, loop_passes,
    tick_to_sample,
};

/// Which note of the project an edge belongs to. It stays the same across schedules while the
/// note stays in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NoteRef {
    pub(super) placement: PlacementId,
    /// Which pass of a looping clip.
    pub(super) pass: u32,
    pub(super) note: NoteId,
}

/// The start or the end of a note, in project time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NoteEdge {
    pub(super) note: NoteRef,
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

/// What the MIDI clips of one track play in some of their parts.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct MidiSchedule {
    /// Sorted by time, ends before starts, and of the starts on one key the loudest first.
    pub(super) notes: Vec<NoteEdge>,
    /// Sorted by time, with one value per time, channel and controller.
    pub(super) controllers: Vec<ControllerPoint>,
    /// The parts it is made from.
    pub(super) parts: BTreeSet<PartNumber>,
}

/// A note as it plays: cut to its placement, in project samples.
struct PlayedNote {
    note: NoteRef,
    start: u64,
    end: u64,
    channel: u8,
    key: u8,
    velocity: u8,
}

impl MidiSchedule {
    /// Whether no note ever plays.
    pub(crate) fn has_no_notes(&self) -> bool {
        self.notes.is_empty()
    }

    /// Whether it is made from `part`, among others.
    pub(crate) fn has_part(&self, part: PartNumber) -> bool {
        self.parts.contains(&part)
    }

    /// Collects `parts` of the MIDI clips placed on the rows of `track` that play. Also returns
    /// where the last clip ends, in project samples, whichever parts and rows hold it.
    pub(crate) fn build(
        state: &ProjectState,
        track: TrackId,
        parts: &BTreeSet<PartNumber>,
    ) -> (Self, u64) {
        let mut placements: Vec<(PlacementId, &Placement, &MidiClip)> = state
            .placements
            .iter()
            .filter(|(_, placement)| placement.track == track)
            .filter_map(|(&id, placement)| {
                Some((id, placement, state.clips.get(&placement.clip)?.as_midi()?))
            })
            .collect();
        placements.sort_by_key(|(_, placement, _)| placement.range.start);

        let rows = state.rows_playing(track);
        let mut played = Vec::new();
        let mut controllers = BTreeMap::new();
        let mut last_end = 0;
        for (placement_id, placement, clip) in placements {
            let offset = placement.source_offset_ticks;
            let length = placement.range.length();
            let to_sample = |placement_tick: u64| {
                let tick = Tick(placement.range.start.0 + placement_tick);
                tick_to_sample(tick, &state.tempo_map, state.project_sample_rate)
            };

            let passes = || (0..).zip(loop_passes(offset, length, clip.length));
            let played_ticks = passes()
                .last()
                .map_or(0, |(_, pass)| pass.at + (pass.ticks.end - pass.ticks.start));
            let placement_end = to_sample(played_ticks);
            last_end = last_end.max(placement_end);
            if !rows.contains(&placement.sub_track) {
                continue;
            }

            for part in parts.iter().map(|&part| clip.part(part)) {
                // The hold pedals this part leaves down. Each part has its own, or a pedal
                // lifted in one would hide that another holds it.
                let mut pedals_left_down = BTreeSet::new();
                // A clip shorter than its placement starts again, pass after pass.
                for (pass_number, pass) in passes() {
                    let window = pass.ticks;
                    let at_clip_tick =
                        |clip_tick: u64| to_sample(pass.at + (clip_tick - window.start));

                    for (&id, note) in &part.notes {
                        let start = note.start.0.max(window.start);
                        let end = note.start.0.saturating_add(note.length.0).min(window.end);
                        if end <= start {
                            continue;
                        }
                        played.push(PlayedNote {
                            note: NoteRef {
                                placement: placement_id,
                                pass: pass_number,
                                note: id,
                            },
                            start: at_clip_tick(start),
                            end: at_clip_tick(end),
                            channel: note.channel,
                            key: note.pitch,
                            velocity: note.velocity,
                        });
                    }
                    for point in &part.controllers {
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
                // Lifted at the placement's end, or its notes would be held for ever. A placement
                // that starts there and sets the pedal replaces this point.
                for (channel, pedal) in pedals_left_down {
                    controllers.insert((placement_end, channel, pedal), 0);
                }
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
        let schedule = Self {
            notes: note_edges(played),
            controllers,
            parts: parts.clone(),
        };
        (schedule, last_end)
    }
}

/// The edges of `notes`. Notes that overlap on one key each keep their own end: what the
/// instrument gets for them is the player's business.
fn note_edges(notes: Vec<PlayedNote>) -> Vec<NoteEdge> {
    let mut edges = Vec::with_capacity(notes.len() * 2);
    for note in notes {
        if note.end <= note.start {
            continue;
        }
        for (at, starts) in [(note.start, Some(note.velocity)), (note.end, None)] {
            edges.push(NoteEdge {
                note: note.note,
                at,
                channel: note.channel,
                key: note.key,
                starts,
            });
        }
    }
    edges.sort_by_key(|edge| {
        let loudest_first = Reverse(edge.starts);
        (
            edge.at,
            edge.starts.is_some(),
            edge.channel,
            edge.key,
            loudest_first,
        )
    });
    edges
}
