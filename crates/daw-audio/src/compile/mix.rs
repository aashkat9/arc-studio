//! The nodes of a schedule, with their meters, inputs, faders, mute and solo.

use std::collections::BTreeSet;

use daw_model::{OutputTarget, ProjectState, StockDevice, TrackId};

use super::mirror::Mirror;
use super::pieces::Pieces;
use crate::graph::{ChainEntry, Node, NodeOwner};
use crate::meter::MeterLayout;

/// One node per piece, with the meter layout and the number of meters it needs. The last piece
/// of a track, chain or the master has its meter, and the piece after a container has the
/// container's.
pub(super) fn build_nodes(
    pieces: &Pieces,
    mirror: &Mirror,
    in_latency: &[u32],
    max_block_size: usize,
) -> (Vec<Node>, MeterLayout, usize) {
    let mut layout = MeterLayout::default();
    let mut meter_count = 0;
    let mut next_meter = || {
        meter_count += 1;
        meter_count - 1
    };
    let mut nodes = Vec::with_capacity(pieces.list.len());
    for (index, piece) in pieces.list.iter().enumerate() {
        let input_meter = piece.key.after.map(|container| {
            let meter = next_meter();
            layout.devices.insert(container, meter);
            meter
        });
        let mut entries = Vec::with_capacity(piece.devices.len());
        let mut input_latency = u64::from(in_latency[index]);
        for device_id in &piece.devices {
            let device = &mirror.slots[device_id];
            let meter = next_meter();
            layout.devices.insert(*device_id, meter);
            entries.push(ChainEntry {
                slot: device.slot,
                meter,
                input_latency,
                one_shot: matches!(device.device.stock(), Some(StockDevice::DrumKit(_))),
            });
            input_latency += u64::from(device.latency);
        }
        let mut node = Node::new(piece.key, entries, max_block_size);
        node.track = piece.track;
        node.input_meter = input_meter;
        if pieces.last[&piece.key.owner] == index {
            let meter = next_meter();
            node.meter = Some(meter);
            match piece.key.owner {
                NodeOwner::Track(track) => {
                    layout.tracks.insert(track, meter);
                }
                NodeOwner::Chain(chain) => {
                    layout.chains.insert(chain, meter);
                }
                NodeOwner::Master => layout.master = meter,
            }
        }
        nodes.push(node);
    }
    (nodes, layout, meter_count)
}

/// The sound card input goes in at the first piece of a track.
pub(super) fn set_inputs(
    state: &ProjectState,
    track_ids: &[TrackId],
    pieces: &Pieces,
    armed: &BTreeSet<TrackId>,
    nodes: &mut [Node],
) {
    for track_id in track_ids {
        let track = &state.tracks[track_id];
        let node = &mut nodes[pieces.first[&NodeOwner::Track(*track_id)]];
        node.input = track.input;
        node.monitor = track.monitor;
        node.armed = armed.contains(track_id);
    }
}

/// Only the last piece of a track, chain or the master has a fader. The others leave the level
/// alone.
pub(super) fn set_faders(state: &ProjectState, pieces: &Pieces, nodes: &mut [Node]) {
    for (&owner, &index) in &pieces.last {
        let (gain_db, pan) = match owner {
            NodeOwner::Track(id) => (state.tracks[&id].gain_db, state.tracks[&id].pan),
            NodeOwner::Chain(id) => (state.chains[&id].gain_db, state.chains[&id].pan),
            NodeOwner::Master => (state.master.gain_db, 0.0),
        };
        let (left, right) = owner.fader_gains(gain_db, pan);
        nodes[index].fader_left = daw_dsp::Ramp::new(left);
        nodes[index].fader_right = daw_dsp::Ramp::new(right);
    }
}

/// Mute always wins. With any solo set, a track plays only if it is soloed or feeds from a
/// soloed track, directly or through buses. The master plays unless it is muted. Inside a
/// track, the mute and solo of its chains count as well.
pub(super) fn set_audibility(
    state: &ProjectState,
    track_ids: &[TrackId],
    pieces: &Pieces,
    nodes: &mut [Node],
) {
    let any_solo = state.tracks.values().any(|track| track.solo);
    let mut reached_by_solo = BTreeSet::new();
    // Feeders come first, so one pass follows a solo all the way down.
    for track_id in track_ids {
        let track = &state.tracks[track_id];
        if track.solo {
            reached_by_solo.insert(*track_id);
        }
        if !reached_by_solo.contains(track_id) {
            continue;
        }
        if let OutputTarget::Bus(bus) = track.output {
            reached_by_solo.insert(bus);
        }
        let sends = state.routing.sends.iter();
        reached_by_solo.extend(
            sends
                .filter(|send| send.from_track == *track_id)
                .map(|send| send.to_bus),
        );
    }

    for (node, piece) in nodes.iter_mut().zip(&pieces.list) {
        let owner_plays = match piece.track {
            Some(id) => !state.tracks[&id].mute && (!any_solo || reached_by_solo.contains(&id)),
            None => !state.master.mute,
        };
        node.audible = owner_plays && piece.chains_play;
    }
}
