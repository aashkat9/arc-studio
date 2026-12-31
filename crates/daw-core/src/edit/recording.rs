//! Adding recorded takes to the project.

use super::clip::register_asset;
use super::placement::add_placement;
use super::placement::split_placements;
use super::placement::whole_clip_end;
use super::track_mut;
use crate::error::CoreError;
use crate::media::import::ImportedAsset;
use daw_model::{
    AudioClip, Clip, ClipId, PlacementId, ProjectState, Tick, TickRange, TrackId, sample_to_tick,
    tick_to_sample,
};

/// A recorded take whose file is already stored in the project file.
pub(crate) struct RecordedTake {
    pub(crate) track: TrackId,
    pub(crate) imported: ImportedAsset,
}

/// Puts a recorded take on its track and clears what the track had under it. The take's
/// first `skip_frames` frames came in before the performer could hear the start, so they are
/// left out, and the next frame plays at `start_sample`. Returns whether anything was added:
/// a take with nothing left after the skip is not.
pub(crate) fn add_recording(
    state: &mut ProjectState,
    take: RecordedTake,
    start_sample: u64,
    skip_frames: u64,
) -> Result<bool, CoreError> {
    track_mut(state, take.track)?;
    let asset_id = match take.imported {
        ImportedAsset::New { asset, .. } => register_asset(state, asset),
        ImportedAsset::Existing(id) => id,
    };
    let frames = state.assets[&asset_id].frames;

    // A placement starts on a tick, which can be a few samples after the take's start. The
    // clip starts that much later, so the audio still lands on the exact sample.
    let project_rate = state.project_sample_rate;
    let mut start = sample_to_tick(start_sample, &state.tempo_map, project_rate);
    if tick_to_sample(start, &state.tempo_map, project_rate) < start_sample {
        start = Tick(start.0 + 1);
    }
    let tick_sample = tick_to_sample(start, &state.tempo_map, project_rate);
    let source_start = skip_frames + (tick_sample - start_sample);
    if source_start >= frames {
        return Ok(false);
    }

    let clip_id = ClipId::new(state.allocate_id());
    state.clips.insert(
        clip_id,
        Clip::Audio(AudioClip {
            asset: asset_id,
            source_start,
            source_length: frames - source_start,
            gain_db: 0.0,
        }),
    );
    let end = whole_clip_end(state, clip_id, start)?;
    clear_range(state, take.track, TickRange { start, end })?;
    add_placement(state, clip_id, (take.track, None), start, Some(end))?;
    Ok(true)
}

/// Removes what a track's main row, where takes go, plays inside `range`: placements that cross an edge are cut there,
/// and the pieces inside go.
fn clear_range(
    state: &mut ProjectState,
    track: TrackId,
    range: TickRange,
) -> Result<(), CoreError> {
    for edge in [range.start, range.end] {
        let crossing: Vec<PlacementId> = state
            .placements
            .iter()
            .filter(|(_, placement)| {
                placement.track == track
                    && placement.sub_track.is_none()
                    && placement.range.start < edge
                    && edge < placement.range.end
            })
            .map(|(id, _)| *id)
            .collect();
        if !crossing.is_empty() {
            split_placements(state, &crossing, edge)?;
        }
    }
    let inside: Vec<PlacementId> = state
        .placements
        .iter()
        .filter(|(_, placement)| {
            placement.track == track
                && placement.sub_track.is_none()
                && placement.range.start >= range.start
                && placement.range.end <= range.end
        })
        .map(|(id, _)| *id)
        .collect();
    for id in inside {
        state.placements.remove(&id);
    }
    Ok(())
}
