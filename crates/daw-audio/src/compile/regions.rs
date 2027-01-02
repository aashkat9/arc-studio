//! What each track plays: its audio clip regions and MIDI.

use std::collections::BTreeMap;
use std::sync::Arc;

use daw_dsp::Ramp;
use daw_math::db_to_gain;
use daw_model::{MixerChannel, ProjectState, TrackId, frames_to_project_samples, tick_to_sample};

use super::pieces::Pieces;
use crate::error::EngineError;
use crate::graph::{ClipRegion, MidiSchedule, Node, NodeOwner, RowGain};
use crate::media::AssetCache;
use crate::media::stream::StreamRegion;

/// Gives the first piece of every track its clip regions, and all its pieces the MIDI of the
/// parts they play. Returns where the last clip ends.
pub(super) fn set_regions(
    state: &ProjectState,
    assets: &AssetCache,
    pieces: &Pieces,
    in_latency: &[u32],
    nodes: &mut [Node],
    stream_regions: &mut Vec<StreamRegion>,
) -> Result<u64, EngineError> {
    let mut length_samples = 0;
    for track_id in state.tracks.keys() {
        let node_index = pieces.first[&NodeOwner::Track(*track_id)];
        let rows = row_gains(state, *track_id);
        let (regions, end) = build_regions(
            state,
            assets,
            *track_id,
            &rows,
            in_latency[node_index],
            stream_regions,
        )?;
        nodes[node_index].longest_region = regions
            .iter()
            .map(|region| region.end - region.start)
            .max()
            .unwrap_or(0);
        nodes[node_index].regions = regions;
        nodes[node_index].rows = rows;
        length_samples = length_samples.max(end);
    }

    // Pieces of a track that play the same parts share one schedule.
    let mut schedules = BTreeMap::new();
    for (node, piece) in nodes.iter_mut().zip(&pieces.list) {
        let Some(MixerChannel::Track(track)) = piece.channel else {
            continue;
        };
        let midi = schedules.entry((track, &*piece.parts)).or_insert_with(|| {
            let (midi, end) = MidiSchedule::build(state, track, &piece.parts);
            length_samples = length_samples.max(end);
            Arc::new(midi)
        });
        node.midi = Arc::clone(midi);
    }
    Ok(length_samples)
}

/// The rows of `track`, each resting at its volume, or at nothing when mute or solo silence it.
fn row_gains(state: &ProjectState, track: TrackId) -> Vec<RowGain> {
    let playing = state.rows_playing(track);
    let sub_tracks = state.tracks.get(&track).into_iter();
    let mut rows: Vec<_> = std::iter::once(None)
        .chain(
            sub_tracks
                .flat_map(|track| &track.sub_tracks)
                .copied()
                .map(Some),
        )
        .collect();
    rows.sort_unstable();
    rows.into_iter()
        .map(|row| {
            let volume_db = row
                .and_then(|id| state.sub_tracks.get(&id))
                .map_or(0.0, |sub| sub.gain_db);
            let gain = if playing.contains(&row) {
                db_to_gain(volume_db)
            } else {
                0.0
            };
            RowGain {
                row,
                gain: Ramp::new(gain),
            }
        })
        .collect()
}

/// Returns the regions of one track, shifted by `input_latency`, and the end of the last one
/// in project time. The regions that play streamed audio are also added to `stream_regions`.
pub(super) fn build_regions(
    state: &ProjectState,
    assets: &AssetCache,
    track: TrackId,
    rows: &[RowGain],
    input_latency: u32,
    stream_regions: &mut Vec<StreamRegion>,
) -> Result<(Vec<ClipRegion>, u64), EngineError> {
    let rate = state.project_sample_rate;
    let mut regions = Vec::new();
    let mut last_end = 0;
    for placement in state.placements.values().filter(|p| p.track == track) {
        let clip = state.clips.get(&placement.clip).ok_or_else(|| {
            EngineError::InvalidProject(format!("a placement uses missing clip {}", placement.clip))
        })?;
        // Empty clips are silent placeholders, and MIDI clips go to `MidiSchedule`.
        let Some(clip) = clip.as_audio() else {
            continue;
        };
        let source = assets
            .get(clip.asset)
            .ok_or(EngineError::MissingAsset(clip.asset))?;
        let clip_rate = state
            .assets
            .get(&clip.asset)
            .ok_or(EngineError::MissingAsset(clip.asset))?
            .sample_rate;
        let to_samples = |frames| frames_to_project_samples(frames, clip_rate, rate);

        // Audio plays unstretched: it ends where the placement ends or the clip runs out,
        // whichever comes first.
        let start = tick_to_sample(placement.range.start, &state.tempo_map, rate);
        let placement_end = tick_to_sample(placement.range.end, &state.tempo_map, rate);
        // Offsets count project-rate samples, the unit the resampled asset plays in.
        let clip_samples = to_samples(clip.source_length);
        let clip_frames = clip_samples.saturating_sub(placement.source_offset_samples);
        let end = placement_end.min(start.saturating_add(clip_frames));
        if end <= start {
            continue;
        }

        last_end = last_end.max(end);
        let row = rows
            .binary_search_by_key(&placement.sub_track, |row| row.row)
            .map_err(|_| {
                EngineError::InvalidProject("a placement is on a missing sub-track".to_owned())
            })?;
        let region = ClipRegion {
            row,
            start: start + u64::from(input_latency),
            end: end + u64::from(input_latency),
            source: Arc::clone(source),
            source_offset: to_samples(clip.source_start) + placement.source_offset_samples,
            gain: db_to_gain(clip.gain_db),
        };
        if let Some(stream) = assets.stream(clip.asset) {
            stream_regions.push(StreamRegion {
                source: Arc::clone(stream),
                start: region.start,
                end: region.end,
                source_offset: region.source_offset,
            });
        }
        regions.push(region);
    }
    regions.sort_by_key(|region| region.start);
    Ok((regions, last_end))
}
