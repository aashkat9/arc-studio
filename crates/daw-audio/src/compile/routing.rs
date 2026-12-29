//! The order tracks are processed in, and the connections between them.

use std::collections::{BTreeMap, BTreeSet};

use daw_math::db_to_gain;
use daw_model::{OutputTarget, ProjectState, TrackId};

use crate::error::EngineError;

pub(super) struct EdgeSpec {
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) gain: f32,
    pub(super) pre_fader: bool,
}

/// Orders tracks so that every track comes after the tracks that feed it (Kahn's algorithm).
/// Ties go to the lower track ID, so the order is the same on every run.
pub(super) fn processing_order(state: &ProjectState) -> Result<Vec<TrackId>, EngineError> {
    let mut waiting_on: BTreeMap<TrackId, usize> = state.tracks.keys().map(|id| (*id, 0)).collect();
    let mut feeds: BTreeMap<TrackId, Vec<TrackId>> =
        state.tracks.keys().map(|id| (*id, Vec::new())).collect();
    let mut add_feeder = |from: TrackId, to: TrackId| -> Result<(), EngineError> {
        let (Some(consumers), Some(waiting)) = (feeds.get_mut(&from), waiting_on.get_mut(&to))
        else {
            return Err(EngineError::InvalidProject(format!(
                "routing from track {from} to track {to} uses a track that does not exist"
            )));
        };
        consumers.push(to);
        *waiting += 1;
        Ok(())
    };
    for (id, track) in &state.tracks {
        if let OutputTarget::Bus(bus) = track.output {
            add_feeder(*id, bus)?;
        }
    }
    for send in &state.routing.sends {
        add_feeder(send.from_track, send.to_bus)?;
    }

    let mut ready: BTreeSet<TrackId> = waiting_on
        .iter()
        .filter(|(_, waiting)| **waiting == 0)
        .map(|(id, _)| *id)
        .collect();
    let mut order = Vec::with_capacity(state.tracks.len());
    while let Some(id) = ready.pop_first() {
        order.push(id);
        for consumer in &feeds[&id] {
            let waiting = waiting_on.get_mut(consumer).expect("every track is listed");
            *waiting -= 1;
            if *waiting == 0 {
                ready.insert(*consumer);
            }
        }
    }
    if order.len() != state.tracks.len() {
        return Err(EngineError::RoutingCycle);
    }
    Ok(order)
}

pub(super) fn collect_edges(
    state: &ProjectState,
    track_ids: &[TrackId],
    master_index: usize,
) -> Result<Vec<EdgeSpec>, EngineError> {
    let index_of = |id: TrackId| track_ids.iter().position(|t| *t == id);
    let mut edges = Vec::new();
    for (from, track_id) in track_ids.iter().enumerate() {
        let to = match state.tracks[track_id].output {
            OutputTarget::Master => master_index,
            OutputTarget::Bus(bus) => index_of(bus)
                .ok_or_else(|| EngineError::InvalidProject(format!("unknown bus {bus}")))?,
        };
        edges.push(EdgeSpec {
            from,
            to,
            gain: 1.0,
            pre_fader: false,
        });
    }
    for send in &state.routing.sends {
        let (Some(from), Some(to)) = (index_of(send.from_track), index_of(send.to_bus)) else {
            return Err(EngineError::InvalidProject(
                "a send uses an unknown track".to_owned(),
            ));
        };
        edges.push(EdgeSpec {
            from,
            to,
            gain: db_to_gain(send.gain_db),
            pre_fader: send.pre_fader,
        });
    }
    Ok(edges)
}
