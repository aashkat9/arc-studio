//! The nodes of a schedule, with their meters, inputs, faders, mute and solo.

use std::collections::BTreeSet;

use daw_math::{db_to_gain, pan_gains};
use daw_model::{DeviceId, ProjectState, TrackId};

use super::mirror::Mirror;
use crate::graph::{ChainEntry, Node};
use crate::meter::MeterLayout;

/// One node per chain, with the meter layout and the number of meters it needs. Meters 0..=n
/// belong to the tracks and the master; the devices come after them.
pub(super) fn build_nodes(
    chains: &[Vec<DeviceId>],
    track_ids: &[TrackId],
    mirror: &Mirror,
    in_latency: &[u32],
    max_block_size: usize,
) -> (Vec<Node>, MeterLayout, usize) {
    let mut layout = MeterLayout {
        master: track_ids.len(),
        ..MeterLayout::default()
    };
    let mut next_meter = track_ids.len() + 1;
    let mut nodes = Vec::with_capacity(chains.len());
    for (node_index, chain) in chains.iter().enumerate() {
        let mut entries = Vec::with_capacity(chain.len());
        let mut input_latency = u64::from(in_latency[node_index]);
        for device_id in chain {
            let device = &mirror.slots[device_id];
            layout.devices.insert(*device_id, next_meter);
            entries.push(ChainEntry {
                slot: device.slot,
                meter: next_meter,
                input_latency,
            });
            input_latency += u64::from(device.latency);
            next_meter += 1;
        }
        nodes.push(Node::new(entries, node_index, max_block_size));
    }
    for (node_index, track_id) in track_ids.iter().enumerate() {
        layout.tracks.insert(*track_id, node_index);
        nodes[node_index].track = Some(*track_id);
    }
    (nodes, layout, next_meter)
}

pub(super) fn set_inputs(
    state: &ProjectState,
    track_ids: &[TrackId],
    armed: &BTreeSet<TrackId>,
    nodes: &mut [Node],
) {
    for (node, track_id) in nodes.iter_mut().zip(track_ids) {
        let track = &state.tracks[track_id];
        node.input = track.input;
        node.monitor = track.monitor;
        node.armed = armed.contains(track_id);
    }
}

pub(super) fn set_faders(state: &ProjectState, track_ids: &[TrackId], nodes: &mut [Node]) {
    for (node, track_id) in nodes.iter_mut().zip(track_ids) {
        let track = &state.tracks[track_id];
        let (pan_left, pan_right) = pan_gains(track.pan);
        let gain = db_to_gain(track.gain_db);
        node.fader_left = daw_dsp::Ramp::new(gain * pan_left);
        node.fader_right = daw_dsp::Ramp::new(gain * pan_right);
    }
    let master_gain = db_to_gain(state.master.gain_db);
    if let Some(master) = nodes.last_mut() {
        master.fader_left = daw_dsp::Ramp::new(master_gain);
        master.fader_right = daw_dsp::Ramp::new(master_gain);
    }
}

/// Mute always wins. With any solo set, a track plays only if it is soloed or feeds from a
/// soloed track, directly or through buses. The master plays unless it is muted.
pub(super) fn set_audibility(state: &ProjectState, track_ids: &[TrackId], nodes: &mut [Node]) {
    let any_solo = state.tracks.values().any(|track| track.solo);
    let mut reached_by_solo = vec![false; nodes.len()];
    for (index, track_id) in track_ids.iter().enumerate() {
        if state.tracks[track_id].solo {
            reached_by_solo[index] = true;
        }
        if !reached_by_solo[index] {
            continue;
        }
        for output in &nodes[index].outputs {
            reached_by_solo[output.to] = true;
        }
    }

    for (index, track_id) in track_ids.iter().enumerate() {
        let track = &state.tracks[track_id];
        nodes[index].audible = !track.mute && (!any_solo || reached_by_solo[index]);
    }
    if let Some(master) = nodes.last_mut() {
        master.audible = !state.master.mute;
    }
}
