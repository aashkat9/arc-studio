//! The nodes of a schedule, with their meters, inputs, faders, mute and solo.

use std::collections::BTreeSet;

use daw_dsp::SideBuffer;
use daw_model::{MixerChannel, ProjectState, StockDevice, TrackId};

use super::mirror::Mirror;
use super::pieces::Pieces;
use super::routing::EdgeSpec;
use crate::graph::{ChainEntry, Node, NodeInput, NodeOwner, PieceStart};
use crate::meter::MeterLayout;

/// One node per piece, with the meter layout and the number of meters it needs. The last piece
/// of a track, group, chain or the master has its meter, and the piece after a container has the
/// container's.
pub(super) fn build_nodes(
    pieces: &Pieces,
    edges: &[EdgeSpec],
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
        let input_meter = match piece.key.start {
            PieceStart::After(container) => {
                let meter = next_meter();
                layout.devices.insert(container, meter);
                Some(meter)
            }
            PieceStart::Owner | PieceStart::At(_) => None,
        };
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
                takes_side: piece.key.start == PieceStart::At(*device_id),
            });
            input_latency += u64::from(device.latency);
        }
        let mut node = Node::new(piece.key, entries, max_block_size);
        if let Some(MixerChannel::Track(track)) = piece.channel {
            node.track = Some(track);
        }
        node.input_meter = input_meter;
        let ports: BTreeSet<u32> = edges
            .iter()
            .filter(|edge| edge.to == index)
            .filter_map(|edge| match edge.input {
                NodeInput::Side(port) => Some(port),
                NodeInput::Main => None,
            })
            .collect();
        node.side = ports
            .into_iter()
            .map(|port| SideBuffer {
                port,
                left: vec![0.0; max_block_size],
                right: vec![0.0; max_block_size],
            })
            .collect();
        if pieces.last[&piece.key.owner] == index {
            let meter = next_meter();
            node.meter = Some(meter);
            match piece.key.owner {
                NodeOwner::Track(track) => {
                    layout.tracks.insert(track, meter);
                }
                NodeOwner::Group(group) => {
                    layout.groups.insert(group, meter);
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
    pieces: &Pieces,
    armed: &BTreeSet<TrackId>,
    nodes: &mut [Node],
) {
    for (track_id, track) in &state.tracks {
        let node = &mut nodes[pieces.first[&NodeOwner::Track(*track_id)]];
        node.input = track.input;
        node.monitor = track.monitor;
        node.armed = armed.contains(track_id);
    }
}

/// Only the last piece of a track, group, chain or the master has a fader. The others leave the level
/// alone.
pub(super) fn set_faders(state: &ProjectState, pieces: &Pieces, nodes: &mut [Node]) {
    for (&owner, &index) in &pieces.last {
        let (gain_db, pan) = match owner {
            NodeOwner::Track(id) => (state.tracks[&id].gain_db, state.tracks[&id].pan),
            NodeOwner::Group(id) => (state.groups[&id].gain_db, state.groups[&id].pan),
            NodeOwner::Chain(id) => (state.chains[&id].gain_db, state.chains[&id].pan),
            NodeOwner::Master => (state.master.gain_db, 0.0),
        };
        let (left, right) = owner.fader_gains(gain_db, pan);
        nodes[index].fader_left = daw_dsp::Ramp::new(left);
        nodes[index].fader_right = daw_dsp::Ramp::new(right);
    }
}

/// Mute always wins. With any track or group soloed, one plays only if it is soloed or fed by
/// a soloed one, directly or through others. A soloed group with no soloed track in it solos
/// all its tracks. A muted group silences only itself. The master plays unless it is muted.
/// Inside a track or group, the mute and solo of its chains count as well.
pub(super) fn set_audibility(
    state: &ProjectState,
    channels: &[MixerChannel],
    pieces: &Pieces,
    nodes: &mut [Node],
) {
    let soloed_tracks: BTreeSet<TrackId> = state
        .tracks
        .iter()
        .filter(|(_, track)| track.solo)
        .map(|(id, _)| *id)
        .collect();
    let mut reached: BTreeSet<MixerChannel> = soloed_tracks
        .iter()
        .map(|id| MixerChannel::Track(*id))
        .collect();
    for (id, group) in state.groups.iter().filter(|(_, group)| group.solo) {
        reached.insert(MixerChannel::Group(*id));
        if !group
            .tracks
            .iter()
            .any(|track| soloed_tracks.contains(track))
        {
            reached.extend(group.tracks.iter().map(|track| MixerChannel::Track(*track)));
        }
    }
    let any_solo = !reached.is_empty();

    // Feeders come first, so one pass follows a solo all the way down.
    for &channel in channels {
        if !reached.contains(&channel) {
            continue;
        }
        reached.extend(state.output_of(channel));
        let sends = state.routing.sends.iter();
        reached.extend(
            sends
                .filter(|send| send.from == channel)
                .map(|send| MixerChannel::Track(send.to_bus)),
        );
    }

    for (node, piece) in nodes.iter_mut().zip(&pieces.list) {
        let muted = match piece.channel {
            Some(MixerChannel::Track(id)) => state.tracks[&id].mute,
            Some(MixerChannel::Group(id)) => state.groups[&id].mute,
            None => state.master.mute,
        };
        // The master plays whatever is soloed.
        let soloed_out = piece
            .channel
            .is_some_and(|channel| any_solo && !reached.contains(&channel));
        node.heard = !muted && !soloed_out && piece.chains_play;
    }
}

/// Decides which nodes run although they are not heard, and which connections carry, once the
/// outputs are in place. Every connection points forward, so one pass from the last node to the
/// first is enough.
///
/// A node that is heard feeds everything it is connected to, even into something muted, so
/// that unmuting does not play old sound from a delay line. One that is not heard only feeds
/// what a side input needs, and for that a muted fader still counts: its own, and those further
/// back.
pub(super) fn set_runs(state: &ProjectState, pieces: &Pieces, nodes: &mut [Node]) {
    for index in (0..nodes.len()).rev() {
        let owner = nodes[index].key.owner;
        // Only the last piece of an owner has its fader.
        let muted = pieces.last[&owner] == index
            && match owner {
                NodeOwner::Track(id) => state.tracks[&id].mute,
                NodeOwner::Group(id) => state.groups[&id].mute,
                NodeOwner::Chain(id) => state.chains[&id].mute,
                NodeOwner::Master => false,
            };
        let (before, after) = nodes.split_at_mut(index + 1);
        let node = &mut before[index];
        let mut needed_by_any = false;
        for output in &mut node.outputs {
            let to = &after[output.to - index - 1];
            let needed = match output.input {
                NodeInput::Side(_) => {
                    let listens = to.chain.iter().any(|entry| entry.takes_side);
                    to.runs && listens && (output.pre_fader || !muted)
                }
                NodeInput::Main => to.runs && !to.heard && !muted,
            };
            output.carries = node.heard || needed;
            needed_by_any |= needed;
        }
        node.runs = node.heard || needed_by_any;
    }
}
