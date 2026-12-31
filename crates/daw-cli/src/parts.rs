//! Notes that nobody hears: parts of a clip that no instrument on the clip's track plays.

use std::collections::BTreeMap;

use daw_model::{Clip, ClipId, MidiClip, PartNumber, ProjectState, TrackId};

/// For each part of a clip that nothing on a track plays, how many notes and controller points
/// it has.
pub type SilentParts = BTreeMap<(TrackId, ClipId, PartNumber), usize>;

pub fn silent_parts(state: &ProjectState) -> SilentParts {
    let mut silent = SilentParts::new();
    for placement in state.placements.values() {
        let Some(Clip::Midi(clip)) = state.clips.get(&placement.clip) else {
            continue;
        };
        for number in without_instrument(state, placement.track, clip) {
            let part = clip.part(number);
            silent.insert(
                (placement.track, placement.clip, number),
                part.notes.len() + part.controllers.len(),
            );
        }
    }
    silent
}

/// The parts of `clip` that nothing on `track` plays.
pub fn without_instrument(
    state: &ProjectState,
    track: TrackId,
    clip: &MidiClip,
) -> Vec<PartNumber> {
    let played = state.parts_played(track);
    let numbers = clip.parts.keys().copied();
    numbers.filter(|part| !played.contains(part)).collect()
}

/// Warns about what became silent since `before`: a part that lost its instrument, or one
/// without an instrument that got more notes.
pub fn warn_about_new(before: &SilentParts, state: &ProjectState) {
    for (key, count) in silent_parts(state) {
        if count <= before.get(&key).copied().unwrap_or(0) {
            continue;
        }
        let (track, clip, part) = key;
        eprintln!(
            "warning: part {part} of clip {clip} has no instrument on track {track} {:?}, so it \
             is silent",
            state.tracks[&track].name
        );
    }
}
