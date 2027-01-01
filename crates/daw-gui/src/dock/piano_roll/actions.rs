//! What the piano roll does to the project. The canvas says what the pointer did; the edits,
//! the undo step and the audition are decided here.

use std::collections::BTreeSet;

use std::time::Instant;

use iced::{Color, Point};

use daw_model::{
    AuditionNote, ClipId, EditCommand, MidiNote, NoteId, PartNumber, PlacementId, RuntimeAction,
    Tick, TrackId, loops,
};

use super::{InstrumentPick, PianoRollMessage, grid_height, instruments, max_scroll_y, shown_clip};
use crate::app::{App, ClipFade, ClipFadeKind};
use crate::context_menu::MenuSubject;
use crate::dock::DockTab;
use crate::piano_roll_math::{grown_end, moved_notes, resized_notes, snap_clip_tick};
use crate::theme;
use crate::timeline_hit::Edge;
use crate::timeline_math::Snap;

/// A drag of notes, from the press to the release. Every step is computed from the notes as
/// they were, so rounding never adds up.
#[derive(Debug, Clone)]
pub(crate) struct NoteDrag {
    placement: PlacementId,
    originals: Vec<(NoteId, MidiNote)>,
    grabbed: NoteId,
    /// The side being resized, or `None` for a move.
    edge: Option<Edge>,
    /// How far after the grabbed note's start, or end, the pointer took hold.
    grab_offset: i64,
    /// Shift was held: copies are made on the first step that moves.
    copy_pending: bool,
    /// How far into the clip the notes reached before the drag.
    reach_before: u64,
    /// Shift was held at the press: the notes are copied, not moved.
    copy: bool,
    /// What the copies were made of, while there are copies.
    copied_from: Option<CopySources>,
    /// Where the pointer is in the window while the drag is off the grid.
    over_list: Option<Point>,
}

/// The drag as it was before its copies were made, to go back to.
#[derive(Debug, Clone)]
struct CopySources {
    originals: Vec<(NoteId, MidiNote)>,
    grabbed: NoteId,
    reach_before: u64,
}

/// The label that follows notes dragged off the grid.
pub(crate) struct NoteGhost {
    pub at: Point,
    pub text: String,
    /// The width of a bar for each of the first few notes.
    pub widths: Vec<f32>,
    pub color: Color,
}

/// The most bars the label draws.
const GHOST_BARS: usize = 4;

fn reach<'a>(notes: impl Iterator<Item = &'a MidiNote>) -> u64 {
    notes
        .map(|note| note.start.0 + note.length.0)
        .max()
        .unwrap_or(0)
}

impl App {
    pub(crate) fn piano_roll_message(&mut self, message: PianoRollMessage) {
        let grid = grid_height(self.dock_height());
        let roll = &mut self.view.piano_roll;
        match message {
            PianoRollMessage::On { placement, then } => {
                self.switch_piano_roll(placement);
                self.piano_roll_message(*then);
            }
            PianoRollMessage::SetSnap(step) => roll.snap.step = step,
            PianoRollMessage::ToggleSnap => roll.snap.on = !roll.snap.on,
            PianoRollMessage::Scrolled { dx_px, dy_px } => {
                roll.viewport
                    .scroll_by(dx_px, dy_px, max_scroll_y(roll.row_height, grid));
            }
            PianoRollMessage::ZoomRows { factor, anchor_y } => {
                roll.zoom_rows(factor, anchor_y, grid)
            }
            PianoRollMessage::Zoomed { factor, anchor_x } => {
                roll.viewport.zoom_at(anchor_x, factor);
            }
            PianoRollMessage::Draw {
                tick,
                pointer,
                pitch,
            } => self.draw_note(tick, pointer, pitch),
            PianoRollMessage::Grab {
                note,
                edge,
                tick,
                duplicate,
            } => self.grab_note(note, edge, tick, duplicate),
            PianoRollMessage::DragTo {
                tick,
                pitch,
                snap,
                origin,
            } => self.drag_notes(tick, pitch, snap, origin),
            PianoRollMessage::Erase(notes) => self.erase_notes(&notes),
            PianoRollMessage::Select(notes) => roll.selected = notes,
            PianoRollMessage::SetVelocity { notes, velocity } => {
                self.set_velocity(&notes, velocity);
            }
            PianoRollMessage::PressKey(pitch) => {
                if let Some((track, part)) = shown_clip(self).map(|shown| (shown.track, shown.part))
                {
                    self.audition(track, part, pitch, self.view.piano_roll.next_velocity);
                }
            }
            PianoRollMessage::ShowInstrument(part) => {
                if let Some(track) = shown_clip(self).map(|shown| shown.track) {
                    self.choose_instrument(track, InstrumentPick { part, all: false });
                }
            }
            PianoRollMessage::Released => {
                self.drop_dragged_notes();
                self.release_piano_roll();
            }
            PianoRollMessage::DragOut(at) => self.drag_off_grid(at),
            PianoRollMessage::OpenNoteMenu { note, at } => {
                if let Some(note) = note
                    && !roll.selected.contains(&note)
                {
                    roll.selected = BTreeSet::from([note]);
                }
                self.release_piano_roll();
                self.open_context_menu(MenuSubject::Notes, at);
            }
        }
    }

    /// Edits another placement of the track, leaving the view where it is.
    fn switch_piano_roll(&mut self, placement: PlacementId) {
        self.release_piano_roll();
        self.select_placement(Some(placement));
        let origin = shown_clip(self).map(|shown| shown.origin);
        self.view.piano_roll.shown = origin.map(|origin| (placement, origin));
    }

    /// Whether the piano roll is on screen.
    pub(crate) fn piano_roll_is_shown(&self) -> bool {
        self.view.dock_tab == DockTab::Editor
            && !self.view.dock_collapsed
            && shown_clip(self).is_some()
    }

    /// Whether a press on the piano roll is still going on, as far as the project or the
    /// sound is concerned.
    pub(crate) fn piano_roll_is_busy(&self) -> bool {
        let roll = &self.view.piano_roll;
        roll.drag.is_some() || roll.editing.is_some() || roll.audition.is_some()
    }

    /// Ends the press: grows the clip to fit what it did, closes its undo step and lets go
    /// of the audition. Safe to call when nothing is going on.
    pub(crate) fn release_piano_roll(&mut self) {
        if let Some(drag) = self.view.piano_roll.drag.take() {
            self.grow_to_fit(&drag);
        }
        if let Some(placement) = self.view.piano_roll.editing {
            self.close_empty_growth(placement);
            self.view.piano_roll.editing = None;
            self.end_gesture();
        }
        self.end_audition();
    }

    /// Removes the selected notes, when there are any on screen. Returns whether it did.
    pub(crate) fn delete_selected_notes(&mut self) -> bool {
        if !self.piano_roll_is_shown() || self.view.piano_roll.selected.is_empty() {
            return false;
        }
        self.release_piano_roll();
        let notes: Vec<NoteId> = self.view.piano_roll.selected.iter().copied().collect();
        self.erase_notes(&notes);
        self.release_piano_roll();
        true
    }

    /// One edit of the open press. The first one opens the undo step, under `label`.
    fn roll_edit(&mut self, label: &str, command: EditCommand) -> Option<u64> {
        self.view.piano_roll.editing = shown_clip(self).map(|shown| shown.placement);
        self.drag_edit(label.to_owned(), command)?.created
    }

    fn draw_note(&mut self, tick: u64, pointer: u64, pitch: u8) {
        self.release_piano_roll();
        let Some(shown) = shown_clip(self) else {
            return;
        };
        let (placement, track, clip) = (shown.placement, shown.track, shown.clip_id);
        let part = shown.part;
        let loop_end = shown.looped().then_some(shown.clip.length.0);
        let note = MidiNote {
            start: Tick(tick),
            length: self.view.piano_roll.next_length,
            pitch,
            velocity: self.view.piano_roll.next_velocity,
            channel: 0,
        };
        let note = match loop_end {
            Some(end) => within(note, end),
            None => note,
        };
        let Some(created) = self.roll_edit("Draw note", add_command(clip, part, &note)) else {
            return;
        };
        let id = NoteId::new(created);
        self.view.piano_roll.selected = BTreeSet::from([id]);
        self.view.piano_roll.drag = Some(NoteDrag {
            placement,
            originals: vec![(id, note)],
            grabbed: id,
            edge: None,
            grab_offset: pointer.cast_signed() - tick.cast_signed(),
            copy_pending: false,
            reach_before: 0,
            copy: false,
            copied_from: None,
            over_list: None,
        });
        self.audition(track, part, pitch, note.velocity);
    }

    fn grab_note(&mut self, id: NoteId, edge: Option<Edge>, tick: u64, duplicate: bool) {
        self.release_piano_roll();
        let Some(shown) = shown_clip(self) else {
            return;
        };
        let (placement, track) = (shown.placement, shown.track);
        let Some(note) = shown.contents().notes.get(&id).copied() else {
            return;
        };
        let part = shown.part_of(id).unwrap_or(shown.part);
        let mut selected = self.view.piano_roll.selected.clone();
        if !selected.contains(&id) {
            selected = BTreeSet::from([id]);
        }
        let originals: Vec<(NoteId, MidiNote)> = selected
            .iter()
            .filter_map(|id| Some((*id, *shown.contents().notes.get(id)?)))
            .collect();
        let held_edge = match edge {
            Some(Edge::End) => note.start.0 + note.length.0,
            Some(Edge::Start) | None => note.start.0,
        };
        let drag = NoteDrag {
            placement,
            reach_before: reach(originals.iter().map(|(_, note)| note)),
            originals,
            grabbed: id,
            edge,
            grab_offset: tick.cast_signed() - held_edge.cast_signed(),
            copy_pending: duplicate && edge.is_none(),
            copy: duplicate && edge.is_none(),
            copied_from: None,
            over_list: None,
        };
        let roll = &mut self.view.piano_roll;
        roll.selected = selected;
        roll.next_length = note.length;
        roll.next_velocity = note.velocity;
        roll.drag = Some(drag);
        self.audition(track, part, note.pitch, note.velocity);
    }

    fn drag_notes(&mut self, tick: u64, pitch: u8, snap: Snap, origin: i64) {
        if let Some(drag) = self.view.piano_roll.drag.as_mut() {
            drag.over_list = None;
        }
        let Some(mut drag) = self.view.piano_roll.drag.clone() else {
            return;
        };
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Some(shown) = shown_clip(self) else {
            return;
        };
        let (track, clip_id) = (shown.track, shown.clip_id);
        // A grabbed note sounds on its own instrument.
        let part = shown.part_of(drag.grabbed).unwrap_or(shown.part);
        let loop_end = shown.looped().then_some(shown.clip.length.0);
        let signatures = &session.state().time_signatures;
        let wanted_tick = tick.cast_signed() - drag.grab_offset;
        let target = snap_clip_tick(signatures, origin, wanted_tick, snap);
        let mut next = match drag.edge {
            None => moved_notes(&drag.originals, drag.grabbed, target, pitch),
            Some(edge) => {
                let min_length = match snap {
                    Snap::Off => 1,
                    _ => {
                        let at = Tick(u64::try_from(origin + target.cast_signed()).unwrap_or(0));
                        snap.step_ticks(signatures.signature_at(at))
                    }
                };
                resized_notes(&drag.originals, drag.grabbed, edge, target, min_length)
            }
        };

        if let Some(end) = loop_end {
            for (_, note) in &mut next {
                *note = within(*note, end);
            }
        }

        if drag.copy_pending {
            if next == drag.originals {
                return;
            }
            self.copy_and_drag(clip_id, &mut drag, &next);
        } else {
            let label = match drag.edge {
                None => "Move notes",
                Some(_) => "Resize notes",
            };
            let changed: Vec<(NoteId, MidiNote)> = next
                .iter()
                .filter(|(id, note)| shown.contents().notes.get(id) != Some(note))
                .copied()
                .collect();
            for (id, note) in changed {
                self.roll_edit(label, set_command(clip_id, id, &note));
            }
        }

        // `next` still carries the IDs from before any copying, in the drag's order.
        let held = drag
            .originals
            .iter()
            .position(|(id, _)| *id == drag.grabbed);
        let Some((_, grabbed)) = held.and_then(|index| next.get(index)).copied() else {
            return;
        };
        self.view.piano_roll.next_length = grabbed.length;
        self.view.piano_roll.drag = Some(drag);
        if self.view.piano_roll.audition != Some(grabbed.pitch) {
            self.audition(track, part, grabbed.pitch, grabbed.velocity);
        }
    }

    /// Adds the dragged notes as `next` places them, and makes the copies what the drag, and
    /// the selection, are about.
    fn copy_and_drag(&mut self, clip: ClipId, drag: &mut NoteDrag, next: &[(NoteId, MidiNote)]) {
        let mut originals = Vec::with_capacity(next.len());
        let mut grabbed = drag.grabbed;
        // Each copy goes in its source's part, read before the first copy is made.
        let Some(parts) = shown_clip(self).map(|shown| {
            let part_of = |(id, _): &(NoteId, MidiNote)| shown.part_of(*id).unwrap_or(shown.part);
            drag.originals
                .iter()
                .map(part_of)
                .collect::<Vec<PartNumber>>()
        }) else {
            return;
        };
        for (((source, original), (_, wanted)), part) in drag.originals.iter().zip(next).zip(parts)
        {
            let Some(created) = self.roll_edit("Duplicate notes", add_command(clip, part, wanted))
            else {
                continue;
            };
            let copy = NoteId::new(created);
            if *source == drag.grabbed {
                grabbed = copy;
            }
            originals.push((copy, *original));
        }
        self.view.piano_roll.selected = originals.iter().map(|(id, _)| *id).collect();
        drag.copied_from = Some(CopySources {
            originals: std::mem::replace(&mut drag.originals, originals),
            grabbed: drag.grabbed,
            reach_before: drag.reach_before,
        });
        drag.grabbed = grabbed;
        drag.copy_pending = false;
        // Copies reach nowhere until they are made.
        drag.reach_before = 0;
    }

    /// A move drag has left the grid: the notes go back where they were, and copies go away,
    /// until it returns or ends on an instrument's row.
    fn drag_off_grid(&mut self, at: Point) {
        let Some(mut drag) = self.view.piano_roll.drag.clone() else {
            return;
        };
        if drag.over_list.replace(at).is_none() {
            self.put_back(&mut drag);
            self.end_audition();
        }
        self.view.piano_roll.drag = Some(drag);
    }

    fn put_back(&mut self, drag: &mut NoteDrag) {
        let Some(shown) = shown_clip(self) else {
            return;
        };
        let clip = shown.clip_id;
        if let Some(sources) = drag.copied_from.take() {
            for &(copy, _) in &drag.originals {
                self.roll_edit(
                    "Duplicate notes",
                    EditCommand::MidiNoteRemove { clip, note: copy },
                );
            }
            drag.originals = sources.originals;
            drag.grabbed = sources.grabbed;
            drag.reach_before = sources.reach_before;
            drag.copy_pending = true;
            self.view.piano_roll.selected = drag.originals.iter().map(|(id, _)| *id).collect();
            return;
        }
        let moved: Vec<(NoteId, MidiNote)> = drag
            .originals
            .iter()
            .filter(|(id, note)| shown.contents().notes.get(id) != Some(note))
            .copied()
            .collect();
        for (id, note) in moved {
            self.roll_edit("Move notes", set_command(clip, id, &note));
        }
    }

    /// The row that notes dragged off the grid would land on.
    pub(crate) fn dragged_notes_part(&self) -> Option<PartNumber> {
        self.view.piano_roll.drag.as_ref()?.over_list?;
        self.view.instrument_list.hovered
    }

    /// Moves or copies notes let go over a row. One undo step with the drag.
    fn drop_dragged_notes(&mut self) {
        let Some(part) = self.dragged_notes_part() else {
            return;
        };
        let Some(drag) = self.view.piano_roll.drag.take() else {
            return;
        };
        let notes: Vec<NoteId> = drag.originals.iter().map(|(id, _)| *id).collect();
        let label = if drag.copy {
            "Copy notes to instrument"
        } else {
            "Move notes to instrument"
        };
        for command in self.commands_to_part(&notes, part, drag.copy) {
            self.roll_edit(label, command);
        }
    }

    /// What puts those of `notes` that are in another part into `to`, as moves or as copies.
    fn commands_to_part(&self, notes: &[NoteId], to: PartNumber, copy: bool) -> Vec<EditCommand> {
        let Some(shown) = shown_clip(self) else {
            return Vec::new();
        };
        let clip = shown.clip_id;
        notes
            .iter()
            .filter(|id| shown.part_of(**id) != Some(to))
            .filter_map(|&id| {
                let (_, note) = shown.clip.find_note(id)?;
                Some(if copy {
                    add_command(clip, to, note)
                } else {
                    EditCommand::MidiNoteSet {
                        clip,
                        note: id,
                        part: Some(to),
                        start: None,
                        length: None,
                        pitch: None,
                        velocity: None,
                        channel: None,
                    }
                })
            })
            .collect()
    }

    /// Whether any selected note is in another part than `part`.
    pub(crate) fn selected_would_move(&self, part: PartNumber) -> bool {
        let Some(shown) = shown_clip(self) else {
            return false;
        };
        let selected = &self.view.piano_roll.selected;
        selected.iter().any(|id| shown.part_of(*id) != Some(part))
    }

    /// Moves or copies the selected notes to the instrument that plays `part`.
    pub(crate) fn send_selected_notes(&mut self, part: PartNumber, copy: bool) {
        self.release_piano_roll();
        let notes: Vec<NoteId> = self.view.piano_roll.selected.iter().copied().collect();
        let commands = self.commands_to_part(&notes, part, copy);
        if commands.is_empty() {
            return;
        }
        let label = if copy {
            "Copy notes to instrument"
        } else {
            "Move notes to instrument"
        };
        self.apply_as_one_step(label, commands);
    }

    pub(crate) fn note_ghost(&self) -> Option<NoteGhost> {
        let drag = self.view.piano_roll.drag.as_ref()?;
        let at = drag.over_list?;
        let shown = shown_clip(self)?;
        let rows = instruments::rows(self.session.as_ref()?.state(), shown.track);
        let row = self
            .dragged_notes_part()
            .and_then(|part| rows.iter().find(|row| row.part == part));
        // Notes already on the row stay as they are.
        let notes: Vec<&MidiNote> = drag
            .originals
            .iter()
            .filter(|(id, _)| row.is_none_or(|row| shown.part_of(*id) != Some(row.part)))
            .map(|(_, note)| note)
            .collect();
        if notes.is_empty() {
            return None;
        }
        let verb = if drag.copy { "Copy" } else { "Move" };
        let count = match notes.len() {
            1 => "1 note".to_owned(),
            count => format!("{count} notes"),
        };
        let text = match row {
            Some(row) => format!("{verb} {count} to {}", row.name),
            None => format!("{verb} {count}"),
        };
        let px_per_tick = self.view.piano_roll.viewport.px_per_tick;
        let widths = notes
            .iter()
            .take(GHOST_BARS)
            .map(|note| ((note.length.0 as f64 * px_per_tick) as f32).clamp(6.0, 96.0))
            .collect();
        Some(NoteGhost {
            at,
            text,
            widths,
            color: row.map_or(theme::TEXT_MUTED, |row| row.color),
        })
    }

    fn erase_notes(&mut self, notes: &[NoteId]) {
        let Some(shown) = shown_clip(self) else {
            return;
        };
        let clip = shown.clip_id;
        let erased: Vec<(NoteId, PartNumber, MidiNote)> = notes
            .iter()
            .filter_map(|&id| {
                let note = *shown.contents().notes.get(&id)?;
                Some((id, shown.part_of(id)?, note))
            })
            .collect();
        for (id, part, note) in erased {
            self.roll_edit(
                "Erase notes",
                EditCommand::MidiNoteRemove { clip, note: id },
            );
            self.clip_fades.push(ClipFade {
                kind: ClipFadeKind::Note { clip, part, note },
                started: Instant::now(),
            });
        }
    }

    fn set_velocity(&mut self, notes: &[NoteId], velocity: u8) {
        let Some(shown) = shown_clip(self) else {
            return;
        };
        let clip = shown.clip_id;
        let changed: Vec<(NoteId, MidiNote)> = notes
            .iter()
            .filter_map(|id| Some((*id, *shown.contents().notes.get(id)?)))
            .filter(|(_, note)| note.velocity != velocity)
            .collect();
        self.view.piano_roll.next_velocity = velocity;
        for (id, note) in changed {
            let note = MidiNote { velocity, ..note };
            self.roll_edit("Note velocity", set_command(clip, id, &note));
        }
    }

    /// Grows the clip, and the placement that was edited, to the end of the bar the dragged
    /// notes now reach. Other placements of the clip keep their size.
    fn grow_to_fit(&mut self, drag: &NoteDrag) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let state = session.state();
        let Some(placement) = state.placements.get(&drag.placement) else {
            return;
        };
        let clip_id = placement.clip;
        let Some(clip) = state.clips.get(&clip_id).and_then(|clip| clip.as_midi()) else {
            return;
        };
        let range = placement.range;
        let offset = placement.source_offset_ticks % clip.length.0.max(1);
        // A looping placement keeps its size: its notes stop at the loop's end.
        if loops(offset, range.length(), clip.length) {
            return;
        }
        let origin = range.start.0.cast_signed() - offset.cast_signed();
        let dragged = drag
            .originals
            .iter()
            .filter_map(|(id, _)| clip.find_note(*id).map(|(_, note)| note));
        let visible_end = (offset + range.length()).min(clip.length.0);
        let Some(end) = grown_end(
            &state.time_signatures,
            origin,
            drag.reach_before,
            reach(dragged),
            visible_end,
        ) else {
            return;
        };
        if end > clip.length.0 {
            self.roll_edit(
                "Grow clip",
                EditCommand::MidiClipFit {
                    clip: clip_id,
                    length: Tick(end),
                },
            );
        }
        let new_end = Tick(range.start.0 + (end - offset));
        if new_end > range.end {
            self.roll_edit(
                "Grow clip",
                EditCommand::PlacementResize {
                    placement: drag.placement,
                    start: range.start,
                    end: new_end,
                },
            );
        }
    }

    /// Gives back what drawing past the end added to the clip, up to the bar of its last
    /// note, and shortens the placements that showed it.
    fn close_empty_growth(&mut self, edited: PlacementId) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let state = session.state();
        let Some(placement) = state.placements.get(&edited) else {
            return;
        };
        let clip_id = placement.clip;
        let Some(clip) = state.clips.get(&clip_id).and_then(|clip| clip.as_midi()) else {
            return;
        };
        let Some(set_by_hand) = clip.grown_from else {
            return;
        };
        let length = clip.length;
        let offset = placement.source_offset_ticks % length.0.max(1);
        if loops(offset, placement.range.length(), length) {
            return;
        }
        let origin = placement.range.start.0.cast_signed() - offset.cast_signed();
        let last_note_end = reach(clip.parts.values().flat_map(|part| part.notes.values()));
        let last_bar_end = grown_end(&state.time_signatures, origin, 0, last_note_end, 0);
        let end = set_by_hand.0.max(last_bar_end.unwrap_or(0));
        if end >= length.0 {
            return;
        }

        let mut shortened = Vec::new();
        for (id, placement) in &state.placements {
            if placement.clip != clip_id {
                continue;
            }
            let offset = placement.source_offset_ticks % length.0.max(1);
            // One that starts in the part to be closed would be left with nothing to show.
            if offset >= end {
                return;
            }
            let visible = placement.range.length();
            if !loops(offset, visible, length) && offset + visible > end {
                let start = placement.range.start;
                shortened.push(EditCommand::PlacementResize {
                    placement: *id,
                    start,
                    end: Tick(start.0 + (end - offset)),
                });
            }
        }

        self.roll_edit(
            "Shrink clip",
            EditCommand::MidiClipFit {
                clip: clip_id,
                length: Tick(end),
            },
        );
        for command in shortened {
            self.roll_edit("Shrink clip", command);
        }
    }

    pub(crate) fn audition(&mut self, track: TrackId, part: PartNumber, pitch: u8, velocity: u8) {
        if self.session.is_none() {
            return;
        }
        self.view.piano_roll.audition = Some(pitch);
        self.send_audition(Some(AuditionNote {
            track,
            part,
            pitch,
            velocity,
        }));
    }

    /// Stops the note being auditioned, if one is.
    pub(crate) fn end_audition(&mut self) {
        if self.view.piano_roll.audition.take().is_some() {
            self.send_audition(None);
        }
    }

    fn send_audition(&mut self, note: Option<AuditionNote>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        // With no engine running there is nothing to hear, which is not worth reporting.
        drop(session.run(&RuntimeAction::AuditionNote { note }));
    }
}

/// A note kept inside a loop that ends at clip tick `end`.
fn within(note: MidiNote, end: u64) -> MidiNote {
    let start = note.start.0.min(end.saturating_sub(1));
    MidiNote {
        start: Tick(start),
        length: Tick(note.length.0.min(end - start)),
        ..note
    }
}

fn add_command(clip: ClipId, part: PartNumber, note: &MidiNote) -> EditCommand {
    EditCommand::MidiNoteAdd {
        clip,
        part,
        start: note.start,
        length: note.length,
        pitch: note.pitch,
        velocity: note.velocity,
        channel: note.channel,
    }
}

fn set_command(clip: ClipId, id: NoteId, note: &MidiNote) -> EditCommand {
    EditCommand::MidiNoteSet {
        clip,
        note: id,
        start: Some(note.start),
        length: Some(note.length),
        pitch: Some(note.pitch),
        velocity: Some(note.velocity),
        channel: None,
        part: None,
    }
}

#[cfg(test)]
mod tests {
    use crate::arrange_rows::Lane;
    use daw_model::{ClipId, EditCommand, MidiNote, PartNumber, PlacementId, Tick, TrackKind};
    use tempfile::TempDir;

    use super::*;
    use crate::app::Message;
    use crate::app::tests::{app_with_project, edit, wrap};
    use crate::dialogs::{Dialog, NewProjectForm};
    use crate::dock::{DockMessage, DockTab};
    use crate::timeline_math::Snap;

    const BEAT: u64 = 960;
    const BAR: u64 = 4 * BEAT;

    fn send(app: &mut App, message: Message) {
        drop(app.update(message));
    }

    fn roll(app: &mut App, message: PianoRollMessage) {
        send(app, Message::PianoRoll(message));
    }

    /// A one-bar MIDI clip at the start of an instrument track, selected.
    fn app_with_clip(dir: &TempDir) -> (App, PlacementId, ClipId) {
        let mut app = app_with_project(dir);
        send(
            &mut app,
            Message::Edit(EditCommand::TrackAdd {
                name: "Keys".to_owned(),
                output: Default::default(),
                kind: TrackKind::Instrument,
            }),
        );
        let state = app.session.as_ref().unwrap().state();
        let track = *state.tracks_in_order().last().unwrap();
        send(
            &mut app,
            Message::PencilClick {
                lane: Lane::main(track),
                tick: Tick(0),
            },
        );
        let state = app.session.as_ref().unwrap().state();
        let (id, placement) = state.placements.iter().next().unwrap();
        let (id, clip) = (*id, placement.clip);
        (app, id, clip)
    }

    /// The notes as `(start, length, pitch, velocity)`, in the order they were made.
    fn notes(app: &App, clip: ClipId) -> Vec<(u64, u64, u8, u8)> {
        let state = app.session.as_ref().unwrap().state();
        let midi = state.clips[&clip].as_midi().unwrap();
        midi.part(PartNumber::FIRST)
            .notes
            .values()
            .map(|note: &MidiNote| (note.start.0, note.length.0, note.pitch, note.velocity))
            .collect()
    }

    fn note_ids(app: &App, clip: ClipId) -> Vec<NoteId> {
        let state = app.session.as_ref().unwrap().state();
        let midi = state.clips[&clip].as_midi().unwrap();
        midi.part(PartNumber::FIRST).notes.keys().copied().collect()
    }

    fn draw(app: &mut App, start: u64, pitch: u8) {
        roll(
            app,
            PianoRollMessage::Draw {
                tick: start,
                pointer: start + 10,
                pitch,
            },
        );
        roll(app, PianoRollMessage::Released);
    }

    fn grab(app: &mut App, note: NoteId, edge: Option<Edge>, tick: u64, duplicate: bool) {
        roll(
            app,
            PianoRollMessage::Grab {
                note,
                edge,
                tick,
                duplicate,
            },
        );
    }

    fn drag_to(app: &mut App, tick: u64, pitch: u8) {
        let origin = shown_clip(app).unwrap().origin;
        roll(
            app,
            PianoRollMessage::DragTo {
                tick,
                pitch,
                snap: Snap::Sixteenth,
                origin,
            },
        );
    }

    /// Checks that one undo restores `before`, and puts the edit back.
    fn assert_one_undo_step(app: &mut App, clip: ClipId, before: &[(u64, u64, u8, u8)]) {
        let after = notes(app, clip);
        send(app, Message::Undo);
        assert_eq!(notes(app, clip), before);
        send(app, Message::Redo);
        assert_eq!(notes(app, clip), after);
    }

    #[test]
    fn a_click_on_the_grid_draws_a_note_and_dragging_on_moves_it() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = app_with_clip(&dir);

        roll(
            &mut app,
            PianoRollMessage::Draw {
                tick: BEAT,
                pointer: BEAT + 100,
                pitch: 60,
            },
        );
        assert_eq!(app.view.piano_roll.audition, Some(60));
        drag_to(&mut app, 2 * BEAT + 100, 64);
        assert_eq!(app.view.piano_roll.audition, Some(64));
        roll(&mut app, PianoRollMessage::Released);

        assert_eq!(notes(&app, clip), [(2 * BEAT, BEAT, 64, 100)]);
        assert_eq!(app.view.piano_roll.audition, None);
        assert!(app.gesture.is_none());
        assert_one_undo_step(&mut app, clip, &[]);
    }

    #[test]
    fn a_click_on_a_note_selects_it_and_the_next_note_takes_after_it() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = app_with_clip(&dir);
        send(
            &mut app,
            Message::Edit(EditCommand::MidiNoteAdd {
                part: PartNumber::FIRST,
                clip,
                start: Tick(0),
                length: Tick(BEAT / 2),
                pitch: 67,
                velocity: 40,
                channel: 0,
            }),
        );
        let id = note_ids(&app, clip)[0];

        grab(&mut app, id, None, 10, false);
        roll(&mut app, PianoRollMessage::Released);
        draw(&mut app, BEAT, 60);

        assert_eq!(
            notes(&app, clip),
            [(0, BEAT / 2, 67, 40), (BEAT, BEAT / 2, 60, 40)]
        );
    }

    #[test]
    fn dragging_a_selected_note_moves_the_whole_selection() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = app_with_clip(&dir);
        draw(&mut app, 0, 60);
        draw(&mut app, BEAT, 64);
        let ids = note_ids(&app, clip);
        let before = notes(&app, clip);
        roll(
            &mut app,
            PianoRollMessage::Select(ids.iter().copied().collect()),
        );

        grab(&mut app, ids[0], None, 10, false);
        drag_to(&mut app, BEAT + 10, 62);
        roll(&mut app, PianoRollMessage::Released);

        assert_eq!(
            notes(&app, clip),
            [(BEAT, BEAT, 62, 100), (2 * BEAT, BEAT, 66, 100)]
        );
        assert_one_undo_step(&mut app, clip, &before);
    }

    #[test]
    fn dragging_an_edge_resizes_the_note() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = app_with_clip(&dir);
        draw(&mut app, 0, 60);
        let id = note_ids(&app, clip)[0];
        let before = notes(&app, clip);

        grab(&mut app, id, Some(Edge::End), BEAT - 5, false);
        drag_to(&mut app, 2 * BEAT - 5, 72);
        roll(&mut app, PianoRollMessage::Released);

        assert_eq!(notes(&app, clip), [(0, 2 * BEAT, 60, 100)]);
        assert_eq!(app.view.piano_roll.next_length, Tick(2 * BEAT));
        assert_one_undo_step(&mut app, clip, &before);
    }

    #[test]
    fn shift_dragging_moves_copies_and_shift_clicking_copies_nothing() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = app_with_clip(&dir);
        draw(&mut app, 0, 60);
        let id = note_ids(&app, clip)[0];
        let before = notes(&app, clip);

        grab(&mut app, id, None, 10, true);
        drag_to(&mut app, 12, 60);
        roll(&mut app, PianoRollMessage::Released);
        assert_eq!(notes(&app, clip), before);

        grab(&mut app, id, None, 10, true);
        drag_to(&mut app, BEAT + 10, 60);
        drag_to(&mut app, 2 * BEAT + 10, 60);
        roll(&mut app, PianoRollMessage::Released);

        assert_eq!(
            notes(&app, clip),
            [(0, BEAT, 60, 100), (2 * BEAT, BEAT, 60, 100)]
        );
        let copy = note_ids(&app, clip)[1];
        assert_eq!(app.view.piano_roll.selected, [copy].into());
        assert_one_undo_step(&mut app, clip, &before);
    }

    #[test]
    fn erasing_along_a_stroke_is_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = app_with_clip(&dir);
        draw(&mut app, 0, 60);
        draw(&mut app, BEAT, 64);
        let ids = note_ids(&app, clip);
        let before = notes(&app, clip);

        roll(&mut app, PianoRollMessage::Erase(vec![ids[0]]));
        roll(&mut app, PianoRollMessage::Erase(vec![ids[0], ids[1]]));
        roll(&mut app, PianoRollMessage::Released);

        assert!(notes(&app, clip).is_empty());
        assert_one_undo_step(&mut app, clip, &before);
    }

    #[test]
    fn a_sweep_of_the_velocity_lane_sets_velocities() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = app_with_clip(&dir);
        draw(&mut app, 0, 60);
        draw(&mut app, BEAT, 64);
        let ids = note_ids(&app, clip);
        let before = notes(&app, clip);

        for (id, velocity) in [(ids[0], 30), (ids[1], 70)] {
            roll(
                &mut app,
                PianoRollMessage::SetVelocity {
                    notes: vec![id],
                    velocity,
                },
            );
        }
        roll(&mut app, PianoRollMessage::Released);

        assert_eq!(notes(&app, clip), [(0, BEAT, 60, 30), (BEAT, BEAT, 64, 70)]);
        assert_eq!(app.view.piano_roll.next_velocity, 70);
        assert_one_undo_step(&mut app, clip, &before);
    }

    #[test]
    fn a_key_press_sounds_until_it_is_released() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = app_with_clip(&dir);

        roll(&mut app, PianoRollMessage::PressKey(72));
        assert_eq!(app.view.piano_roll.audition, Some(72));
        assert!(app.needs_frames());
        roll(&mut app, PianoRollMessage::Released);

        assert_eq!(app.view.piano_roll.audition, None);
        assert!(notes(&app, clip).is_empty());
    }

    #[test]
    fn drawing_past_the_end_grows_the_clip_and_only_the_selected_placement() {
        let dir = TempDir::new().unwrap();
        let (mut app, placement, clip) = app_with_clip(&dir);
        let track = app.session.as_ref().unwrap().state().placements[&placement].track;
        send(
            &mut app,
            Message::Edit(EditCommand::PlacementAdd {
                clip,
                track,
                start: Tick(8 * BAR),
                end: None,
                sub_track: None,
            }),
        );
        let lengths = |app: &App| {
            let state = app.session.as_ref().unwrap().state();
            let placed: Vec<u64> = state
                .placements
                .values()
                .map(|placement| placement.range.length())
                .collect();
            (state.clips[&clip].as_midi().unwrap().length.0, placed)
        };

        draw(&mut app, BAR, 60);

        assert_eq!(lengths(&app), (2 * BAR, vec![2 * BAR, BAR]));
        send(&mut app, Message::Undo);
        assert_eq!(lengths(&app), (BAR, vec![BAR, BAR]));
        assert!(notes(&app, clip).is_empty());
    }

    fn clip_and_placement_lengths(app: &App, clip: ClipId, placement: PlacementId) -> (u64, u64) {
        let state = app.session.as_ref().unwrap().state();
        (
            state.clips[&clip].as_midi().unwrap().length.0,
            state.placements[&placement].range.length(),
        )
    }

    #[test]
    fn emptying_the_grown_part_closes_it_bar_by_bar() {
        let dir = TempDir::new().unwrap();
        let (mut app, placement, clip) = app_with_clip(&dir);
        for start in [BAR, 2 * BAR] {
            draw(&mut app, start, 60);
            roll(&mut app, PianoRollMessage::Released);
        }
        let ids = note_ids(&app, clip);

        roll(&mut app, PianoRollMessage::Erase(vec![ids[1]]));
        roll(&mut app, PianoRollMessage::Released);
        assert_eq!(
            clip_and_placement_lengths(&app, clip, placement),
            (2 * BAR, 2 * BAR)
        );

        roll(&mut app, PianoRollMessage::Select([ids[0]].into()));
        assert!(app.delete_selected_notes());
        assert_eq!(
            clip_and_placement_lengths(&app, clip, placement),
            (BAR, BAR)
        );

        send(&mut app, Message::Undo);
        assert_eq!(
            clip_and_placement_lengths(&app, clip, placement),
            (2 * BAR, 2 * BAR)
        );
    }

    #[test]
    fn a_grown_clip_does_not_shrink_over_another_parts_notes() {
        let dir = TempDir::new().unwrap();
        let (mut app, placement, clip) = app_with_clip(&dir);
        draw(&mut app, BAR, 60);
        let drawn = note_ids(&app, clip);
        send(
            &mut app,
            Message::Edit(EditCommand::MidiNoteAdd {
                part: "2".parse().unwrap(),
                clip,
                start: Tick(BAR),
                length: Tick(BEAT),
                pitch: 36,
                velocity: 100,
                channel: 0,
            }),
        );

        roll(&mut app, PianoRollMessage::Erase(drawn));
        roll(&mut app, PianoRollMessage::Released);

        assert_eq!(
            clip_and_placement_lengths(&app, clip, placement),
            (2 * BAR, 2 * BAR)
        );
    }

    #[test]
    fn a_length_set_by_hand_stays_when_its_notes_go() {
        let dir = TempDir::new().unwrap();
        let (mut app, placement, clip) = app_with_clip(&dir);
        draw(&mut app, BAR, 60);
        roll(&mut app, PianoRollMessage::Released);
        send(
            &mut app,
            Message::Edit(EditCommand::MidiClipSetLength {
                clip,
                length: Tick(2 * BAR),
            }),
        );
        let ids = note_ids(&app, clip);

        roll(&mut app, PianoRollMessage::Erase(ids));
        roll(&mut app, PianoRollMessage::Released);

        assert_eq!(
            clip_and_placement_lengths(&app, clip, placement),
            (2 * BAR, 2 * BAR)
        );
    }

    #[test]
    fn delete_removes_the_selected_notes_before_the_clip() {
        let dir = TempDir::new().unwrap();
        let (mut app, placement, clip) = app_with_clip(&dir);
        draw(&mut app, 0, 60);
        let ids = note_ids(&app, clip);
        let before = notes(&app, clip);
        roll(
            &mut app,
            PianoRollMessage::Select(ids.iter().copied().collect()),
        );

        send(&mut app, Message::DeleteSelection);
        assert!(notes(&app, clip).is_empty());
        assert!(app.view.selected_placement.is_some());
        assert_one_undo_step(&mut app, clip, &before);

        // A click on the clip in the arrangement lets go of the notes.
        send(&mut app, Message::Undo);
        roll(
            &mut app,
            PianoRollMessage::Select(ids.iter().copied().collect()),
        );
        send(&mut app, Message::SelectPlacement(Some(placement)));
        send(&mut app, Message::DeleteSelection);
        assert!(app.session.as_ref().unwrap().state().placements.is_empty());
    }

    #[test]
    fn an_audition_stops_when_the_piano_roll_goes_away() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, _) = app_with_clip(&dir);

        roll(&mut app, PianoRollMessage::PressKey(60));
        app.dialog = Some(Dialog::NewProject(NewProjectForm::new()));
        send(&mut app, Message::Tick);
        assert_eq!(app.view.piano_roll.audition, None);

        app.dialog = None;
        roll(&mut app, PianoRollMessage::PressKey(60));
        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Mixer)));
        send(&mut app, Message::Tick);
        assert_eq!(app.view.piano_roll.audition, None);
    }

    #[test]
    fn undo_in_the_middle_of_a_press_ends_it_first() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = app_with_clip(&dir);
        roll(
            &mut app,
            PianoRollMessage::Draw {
                tick: 0,
                pointer: 10,
                pitch: 60,
            },
        );

        send(&mut app, Message::Undo);
        drag_to(&mut app, BEAT, 62);

        assert!(notes(&app, clip).is_empty());
        assert_eq!(app.view.piano_roll.audition, None);
        assert!(app.gesture.is_none());
    }

    #[test]
    fn saving_in_the_middle_of_a_drag_keeps_the_notes() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = app_with_clip(&dir);
        roll(
            &mut app,
            PianoRollMessage::Draw {
                tick: 0,
                pointer: 10,
                pitch: 60,
            },
        );

        send(&mut app, Message::Save);
        drag_to(&mut app, BEAT + 10, 60);
        roll(&mut app, PianoRollMessage::Released);

        assert_eq!(notes(&app, clip), [(BEAT, BEAT, 60, 100)]);
        assert!(app.gesture.is_none());
    }

    #[test]
    fn the_roll_edits_the_part_of_the_first_instrument_only() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (_, chain) = wrap(&mut app);
        let track = app.view.selected_track.unwrap();
        let two: PartNumber = "2".parse().unwrap();
        let part = Some(two);
        edit(&mut app, EditCommand::ChainSetPart { chain, part });
        let tick = Tick(0);
        send(
            &mut app,
            Message::PencilClick {
                lane: Lane::main(track),
                tick,
            },
        );
        let clip = shown_clip(&app).unwrap().clip_id;
        let other = MidiNote {
            start: Tick(0),
            length: Tick(BEAT),
            pitch: 60,
            velocity: 90,
            channel: 0,
        };
        edit(&mut app, add_command(clip, PartNumber::FIRST, &other));
        let note_of = |app: &App, number| -> Vec<(u64, u8, u8)> {
            let state = app.session.as_ref().unwrap().state();
            let midi = state.clips[&clip].as_midi().unwrap();
            let notes = midi.part(number).notes.values();
            notes
                .map(|note| (note.start.0, note.pitch, note.velocity))
                .collect()
        };

        draw(&mut app, 0, 60);
        assert_eq!(note_of(&app, two), [(0, 60, 100)]);
        let shown = shown_clip(&app).unwrap();
        let drawn = *shown.contents().notes.keys().next().unwrap();

        grab(&mut app, drawn, None, 0, false);
        drag_to(&mut app, BEAT, 64);
        roll(&mut app, PianoRollMessage::Released);
        roll(
            &mut app,
            PianoRollMessage::SetVelocity {
                notes: vec![drawn],
                velocity: 40,
            },
        );
        roll(&mut app, PianoRollMessage::Released);
        assert_eq!(note_of(&app, two), [(BEAT, 64, 40)]);

        grab(&mut app, drawn, None, BEAT, true);
        drag_to(&mut app, 2 * BEAT, 64);
        roll(&mut app, PianoRollMessage::Released);
        assert_eq!(note_of(&app, two).len(), 2);

        roll(&mut app, PianoRollMessage::Erase(vec![drawn]));
        roll(&mut app, PianoRollMessage::Released);
        assert_eq!(note_of(&app, two), [(2 * BEAT, 64, 40)]);
        assert_eq!(note_of(&app, PartNumber::FIRST), [(0, 60, 90)]);
    }
}
