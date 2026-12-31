//! Edits to MIDI clips, their notes and controllers.

use super::Applied;
use super::clip::clip_ref;
use crate::error::{CoreError, EntityKind};
use crate::media::midi_file;
use daw_model::{
    Clip, ClipId, MidiClip, MidiController, MidiNote, NoteId, PartNumber, ProjectState, Tick,
};
use std::path::Path;

pub(super) fn add_midi_clip(state: &mut ProjectState, length: Tick) -> Result<Applied, CoreError> {
    MidiClip::check_length(length)?;
    let id = ClipId::new(state.allocate_id());
    state.clips.insert(
        id,
        Clip::Midi(MidiClip {
            grown_from: None,
            length,
            parts: Default::default(),
        }),
    );
    Ok(Applied::created(id.get()))
}

pub(super) fn import_midi(
    state: &mut ProjectState,
    path: &Path,
    part: PartNumber,
) -> Result<Applied, CoreError> {
    let clip = midi_file::read_clip(state, path, part)?;
    let id = ClipId::new(state.allocate_id());
    state.clips.insert(id, Clip::Midi(clip));
    Ok(Applied::created(id.get()))
}

pub(super) fn add_note(
    state: &mut ProjectState,
    clip: ClipId,
    part: PartNumber,
    note: MidiNote,
) -> Result<Applied, CoreError> {
    note.check()?;
    // Looked up before an ID is taken: a live edit that fails is not rolled back.
    midi_clip_mut(state, clip)?;
    let id = NoteId::new(state.allocate_id());
    midi_clip_mut(state, clip)?.edit_part(part, |part| {
        part.notes.insert(id, note);
    });
    Ok(Applied::created(id.get()))
}

pub(super) fn set_controller(
    state: &mut ProjectState,
    clip: ClipId,
    part: PartNumber,
    point: MidiController,
) -> Result<(), CoreError> {
    point.check()?;
    midi_clip_mut(state, clip)?.edit_part(part, |part| {
        let controllers = &mut part.controllers;
        match controllers.binary_search_by_key(&point.key(), MidiController::key) {
            Ok(index) => controllers[index] = point,
            Err(index) => controllers.insert(index, point),
        }
    });
    Ok(())
}

pub(super) fn remove_controller(
    state: &mut ProjectState,
    clip: ClipId,
    part: PartNumber,
    (tick, channel, controller): (Tick, u8, u8),
) -> Result<(), CoreError> {
    let midi = midi_clip_mut(state, clip)?;
    let index = midi
        .part(part)
        .controllers
        .binary_search_by_key(&(tick, channel, controller), MidiController::key)
        .map_err(|_| CoreError::ControllerNotFound {
            clip: clip.get(),
            tick: tick.0,
            channel,
            controller,
        })?;
    midi.edit_part(part, |part| {
        part.controllers.remove(index);
    });
    Ok(())
}

pub(super) fn midi_clip_mut(
    state: &mut ProjectState,
    id: ClipId,
) -> Result<&mut MidiClip, CoreError> {
    let clip = state
        .clips
        .get_mut(&id)
        .ok_or_else(|| CoreError::not_found(EntityKind::Clip, id.get()))?;
    match clip {
        Clip::Midi(midi) => Ok(midi),
        Clip::Audio(_) | Clip::Empty(_) => Err(not_a_midi_clip(id)),
    }
}

fn not_a_midi_clip(id: ClipId) -> CoreError {
    CoreError::WrongClipKind {
        clip: id.get(),
        expected: "a MIDI clip",
    }
}

pub(super) fn note_ref(
    state: &ProjectState,
    clip: ClipId,
    note: NoteId,
) -> Result<(PartNumber, MidiNote), CoreError> {
    clip_ref(state, clip)?
        .as_midi()
        .ok_or_else(|| not_a_midi_clip(clip))?
        .find_note(note)
        .map(|(part, found)| (part, *found))
        .ok_or_else(|| CoreError::not_found(EntityKind::Note, note.get()))
}
