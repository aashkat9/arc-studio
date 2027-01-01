//! The rules for IDs, the timeline, assets and clips.

use super::broken;
use super::routing::wrong_kind;
use super::scope::Scope;
use crate::error::CoreError;
use daw_model::{AudioClip, Clip, ClipId, MAX_TICK, MidiClip, ProjectState, TrackKind};
use std::collections::BTreeSet;

/// The highest `next_id` a project may hold. No project gets near it by editing, so
/// [`ProjectState::allocate_id`] cannot overflow.
pub(super) const MAX_NEXT_ID: u64 = 1 << 62;

/// Looks only at the largest ID of each registry, which is enough to know that `next_id`
/// is still ahead of all of them.
pub(super) fn check_ids(state: &ProjectState) -> Result<(), CoreError> {
    if state.next_id > MAX_NEXT_ID {
        return Err(broken(format!("next_id is past {MAX_NEXT_ID}")));
    }
    let largest = [
        state.assets.get_max().map(|(id, _)| id.get()),
        state.clips.get_max().map(|(id, _)| id.get()),
        state.placements.get_max().map(|(id, _)| id.get()),
        state.devices.get_max().map(|(id, _)| id.get()),
        state.chains.get_max().map(|(id, _)| id.get()),
        state.tracks.get_max().map(|(id, _)| id.get()),
        state.sub_tracks.get_max().map(|(id, _)| id.get()),
        state.groups.get_max().map(|(id, _)| id.get()),
    ]
    .into_iter()
    .flatten()
    .max();
    match largest {
        Some(largest) if largest >= state.next_id => Err(broken(format!(
            "id {largest} is in use but next_id is {}",
            state.next_id
        ))),
        _ => Ok(()),
    }
}

/// Tempo and time-signature changes stay within the longest timeline.
pub(super) fn check_timeline(state: &ProjectState) -> Result<(), CoreError> {
    let tempo_ticks = state.tempo_map.points().map(|(tick, _)| tick);
    let signature_ticks = state.time_signatures.points().map(|(tick, _)| tick);
    if tempo_ticks
        .chain(signature_ticks)
        .any(|tick| tick.0 > MAX_TICK)
    {
        return Err(broken(format!("the timeline changes past tick {MAX_TICK}")));
    }
    Ok(())
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The most audio frames an asset or an offset may count, about 185 years at 48 kHz. It keeps
/// sums of the sample counts a project file holds far from overflowing.
pub(super) const MAX_SAMPLES: u64 = 1 << 48;

fn check_audio_clip(state: &ProjectState, id: ClipId, clip: &AudioClip) -> Result<(), CoreError> {
    if clip.source_length == 0 {
        return Err(broken(format!("clip {id} is empty")));
    }
    let asset = state
        .assets
        .get(&clip.asset)
        .ok_or_else(|| broken(format!("clip {id} uses missing asset {}", clip.asset)))?;
    let end = clip.source_start.checked_add(clip.source_length);
    if end.is_none_or(|end| end > asset.frames) {
        return Err(broken(format!(
            "clip {id} reaches outside asset {}",
            clip.asset
        )));
    }
    Ok(())
}

fn check_midi_clip(state: &ProjectState, id: ClipId, clip: &MidiClip) -> Result<(), CoreError> {
    let invalid = |error| broken(format!("clip {id}: {error}"));
    MidiClip::check_length(clip.length).map_err(invalid)?;
    let mut note_ids = BTreeSet::new();
    for (number, part) in &clip.parts {
        if part.is_empty() {
            return Err(broken(format!("clip {id} stores an empty part {number}")));
        }
        if let Some((note, _)) = part.notes.get_max()
            && note.get() >= state.next_id
        {
            return Err(broken(format!(
                "note id {note} is in use but next_id is {}",
                state.next_id
            )));
        }
        for (note_id, note) in &part.notes {
            if !note_ids.insert(*note_id) {
                return Err(broken(format!("clip {id} uses note id {note_id} twice")));
            }
            note.check().map_err(invalid)?;
        }
        for point in &part.controllers {
            point.check().map_err(invalid)?;
        }
        let sorted = part
            .controllers
            .windows(2)
            .all(|pair| pair[0].key() < pair[1].key());
        if !sorted {
            return Err(broken(format!(
                "clip {id} has controller points out of order or repeated"
            )));
        }
    }
    Ok(())
}

pub(super) fn check_media(state: &ProjectState, scope: &Scope) -> Result<(), CoreError> {
    scope.assets.visit(&state.assets, |id, asset| {
        if asset.sample_rate == 0 || asset.channels == 0 || asset.frames == 0 {
            return Err(broken(format!("asset {id} has an empty audio format")));
        }
        if asset.frames > MAX_SAMPLES {
            return Err(broken(format!("asset {id} is impossibly long")));
        }
        // The hash names cache files, and the project file is not trusted.
        if !is_sha256(&asset.sha256) {
            return Err(broken(format!("asset {id} has a malformed audio hash")));
        }
        Ok(())
    })?;
    scope.clips.visit(&state.clips, |id, clip| match clip {
        Clip::Audio(clip) => check_audio_clip(state, id, clip),
        Clip::Empty(clip) if clip.length_samples == 0 => Err(broken(format!("clip {id} is empty"))),
        Clip::Empty(_) => Ok(()),
        Clip::Midi(clip) => check_midi_clip(state, id, clip),
    })?;
    scope.placements.visit(&state.placements, |id, placement| {
        if !state.clips.contains_key(&placement.clip) {
            return Err(broken(format!(
                "placement {id} uses missing clip {}",
                placement.clip
            )));
        }
        let Some(track) = state.tracks.get(&placement.track) else {
            return Err(broken(format!(
                "placement {id} is on missing track {}",
                placement.track
            )));
        };
        if let Some(row) = placement.sub_track
            && !(state.sub_tracks.contains_key(&row) && track.sub_tracks.contains(&row))
        {
            return Err(broken(format!(
                "placement {id} is on sub-track {row}, which track {} does not have",
                placement.track
            )));
        }
        if !track.kind.accepts(&state.clips[&placement.clip]) {
            let reason = match track.kind {
                TrackKind::Audio => "MIDI clips can't go on an audio track",
                TrackKind::Instrument => "audio clips can't go on an instrument track",
            };
            return Err(wrong_kind(placement.track, reason));
        }
        if placement.range.end <= placement.range.start {
            return Err(broken(format!("placement {id} has an empty range")));
        }
        if placement.source_offset_samples > MAX_SAMPLES {
            return Err(broken(format!(
                "placement {id} starts impossibly far into its clip"
            )));
        }
        if placement.source_offset_ticks > MAX_TICK {
            return Err(broken(format!(
                "placement {id} starts impossibly far into its clip"
            )));
        }
        if placement.range.end.0 > MAX_TICK {
            return Err(broken(format!("placement {id} ends past tick {MAX_TICK}")));
        }
        Ok(())
    })
}
