//! Edits to audio clips and the assets they play.

use super::Applied;
use super::placement::reconcile_placements;
use crate::error::{CoreError, EntityKind};
use crate::media::import::ImportedAsset;
use daw_model::{
    Asset, AssetId, AudioClip, Clip, ClipId, ProjectState, TrackId, frames_to_project_samples,
};

pub(super) fn audio_clip_mut(
    state: &mut ProjectState,
    id: ClipId,
) -> Result<&mut AudioClip, CoreError> {
    let clip = state
        .clips
        .get_mut(&id)
        .ok_or_else(|| CoreError::not_found(EntityKind::Clip, id.get()))?;
    match clip {
        Clip::Audio(audio) => Ok(audio),
        Clip::Midi(_) | Clip::Empty(_) => Err(not_an_audio_clip(id)),
    }
}

pub(super) fn not_an_audio_clip(id: ClipId) -> CoreError {
    CoreError::WrongClipKind {
        clip: id.get(),
        expected: "an audio clip",
    }
}

pub(super) fn import_clip(
    state: &mut ProjectState,
    imported: Option<ImportedAsset>,
) -> Result<Applied, CoreError> {
    let asset_id = match imported {
        Some(ImportedAsset::New { asset, .. }) => register_asset(state, asset),
        Some(ImportedAsset::Existing(id)) => id,
        None => unreachable!("the session imports the file before executing ClipImport"),
    };
    let frames = state.assets[&asset_id].frames;
    let clip_id = ClipId::new(state.allocate_id());
    state.clips.insert(
        clip_id,
        Clip::Audio(AudioClip {
            asset: asset_id,
            source_start: 0,
            source_length: frames,
            gain_db: 0.0,
        }),
    );
    Ok(Applied::created(clip_id.get()))
}

pub(super) fn register_asset(state: &mut ProjectState, asset: Asset) -> AssetId {
    let id = AssetId::new(state.allocate_id());
    state.assets.insert(id, asset);
    id
}

pub(super) fn set_clip_trim(
    state: &mut ProjectState,
    id: ClipId,
    source_start: u64,
    source_length: u64,
) -> Result<(), CoreError> {
    let asset_id = audio_clip_mut(state, id)?.asset;
    let frames = state.assets[&asset_id].frames;
    let fits = source_start
        .checked_add(source_length)
        .is_some_and(|end| end <= frames);
    if source_length == 0 || !fits {
        return Err(CoreError::InvalidTrim {
            start: source_start,
            length: source_length,
            frames,
        });
    }
    let reconciled = reconcile_placements(state, id, source_start, source_length)?;
    let clip = audio_clip_mut(state, id)?;
    clip.source_start = source_start;
    clip.source_length = source_length;
    for (placement, range, offset) in reconciled {
        let placement = state
            .placements
            .get_mut(&placement)
            .expect("the placement was read while reconciling");
        placement.range = range;
        placement.source_offset_samples = offset;
    }
    Ok(())
}

pub(super) fn remove_clip(state: &mut ProjectState, id: ClipId) -> Result<(), CoreError> {
    if !state.clips.contains_key(&id) {
        return Err(CoreError::not_found(EntityKind::Clip, id.get()));
    }
    let user = state
        .placements
        .iter()
        .find(|(_, placement)| placement.clip == id);
    if let Some((placement, _)) = user {
        return Err(CoreError::ClipInUse {
            clip: id.get(),
            placement: placement.get(),
        });
    }
    state.clips.remove(&id);
    Ok(())
}

/// How many project-rate samples an audio or empty clip holds. A MIDI clip is measured in
/// ticks, so it has no sample length.
pub(super) fn clip_samples(state: &ProjectState, id: ClipId) -> Result<u64, CoreError> {
    match clip_ref(state, id)? {
        Clip::Audio(clip) => Ok(frames_to_project_samples(
            clip.source_length,
            state.assets[&clip.asset].sample_rate,
            state.project_sample_rate,
        )),
        Clip::Empty(clip) => Ok(clip.length_samples),
        Clip::Midi(_) => Err(CoreError::WrongClipKind {
            clip: id.get(),
            expected: "measured in samples",
        }),
    }
}

/// The clip to change so that only `track` hears it: `clip` itself, or, when it is also on
/// another track, a copy that this track's placements now use.
pub(super) fn clip_for_track(state: &mut ProjectState, clip: ClipId, track: TrackId) -> ClipId {
    let is_shared = state
        .placements
        .values()
        .any(|placement| placement.clip == clip && placement.track != track);
    let Some(content) = state.clips.get(&clip).filter(|_| is_shared).cloned() else {
        return clip;
    };
    let copy = ClipId::new(state.allocate_id());
    state.clips.insert(copy, content);
    for (_, placement) in state.placements.iter_mut() {
        if placement.clip == clip && placement.track == track {
            placement.clip = copy;
        }
    }
    copy
}

pub(super) fn clip_ref(state: &ProjectState, id: ClipId) -> Result<&Clip, CoreError> {
    state
        .clips
        .get(&id)
        .ok_or_else(|| CoreError::not_found(EntityKind::Clip, id.get()))
}
