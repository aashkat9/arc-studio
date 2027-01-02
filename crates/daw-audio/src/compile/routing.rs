//! The order tracks and groups are processed in, and the connections between them.

use std::collections::{BTreeMap, BTreeSet};

use daw_math::db_to_gain;
use daw_model::{MixerChannel, ProjectState, SidechainSource};

use super::pieces::Pieces;
use crate::error::EngineError;
use crate::graph::{NodeInput, NodeOwner};

pub(super) struct EdgeSpec {
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) input: NodeInput,
    pub(super) gain: f32,
    pub(super) pre_fader: bool,
}

/// Orders tracks and groups so that each comes after whatever feeds it (Kahn's algorithm).
/// Ties go to the lower channel, so the order is the same on every run.
pub(super) fn processing_order(state: &ProjectState) -> Result<Vec<MixerChannel>, EngineError> {
    let tracks = state.tracks.keys().map(|id| MixerChannel::Track(*id));
    let groups = state.groups.keys().map(|id| MixerChannel::Group(*id));
    let channels: Vec<MixerChannel> = tracks.chain(groups).collect();
    let mut waiting_on: BTreeMap<MixerChannel, usize> =
        channels.iter().map(|channel| (*channel, 0)).collect();
    let mut feeds: BTreeMap<MixerChannel, Vec<MixerChannel>> = channels
        .iter()
        .map(|channel| (*channel, Vec::new()))
        .collect();
    let mut add_feeder = |from: MixerChannel, to: MixerChannel| -> Result<(), EngineError> {
        let (Some(consumers), Some(waiting)) = (feeds.get_mut(&from), waiting_on.get_mut(&to))
        else {
            return Err(EngineError::InvalidProject(format!(
                "routing from {from} to {to} uses one that does not exist"
            )));
        };
        consumers.push(to);
        *waiting += 1;
        Ok(())
    };
    for &channel in &channels {
        if let Some(to) = state.output_of(channel) {
            add_feeder(channel, to)?;
        }
    }
    for send in &state.routing.sends {
        add_feeder(send.from, MixerChannel::Track(send.to_bus))?;
    }

    let mut ready: BTreeSet<MixerChannel> = waiting_on
        .iter()
        .filter(|(_, waiting)| **waiting == 0)
        .map(|(channel, _)| *channel)
        .collect();
    let mut order = Vec::with_capacity(channels.len());
    while let Some(channel) = ready.pop_first() {
        order.push(channel);
        for consumer in &feeds[&channel] {
            let waiting = waiting_on
                .get_mut(consumer)
                .expect("every channel is listed");
            *waiting -= 1;
            if *waiting == 0 {
                ready.insert(*consumer);
            }
        }
    }
    if order.len() != channels.len() {
        return Err(EngineError::RoutingCycle);
    }
    Ok(order)
}

/// The connections between tracks and groups, and from them to the master. Sound leaves one
/// at its last piece and enters another at its first.
pub(super) fn collect_edges(
    state: &ProjectState,
    channels: &[MixerChannel],
    pieces: &Pieces,
) -> Result<Vec<EdgeSpec>, EngineError> {
    let entry_of = |channel: MixerChannel| pieces.first.get(&NodeOwner::from(channel)).copied();
    let exit_of = |channel: MixerChannel| pieces.last.get(&NodeOwner::from(channel)).copied();
    let mut edges = Vec::new();
    for &channel in channels {
        let to = match state.output_of(channel) {
            None => pieces.first[&NodeOwner::Master],
            Some(to) => entry_of(to)
                .ok_or_else(|| EngineError::InvalidProject(format!("unknown bus {to}")))?,
        };
        edges.push(EdgeSpec {
            from: pieces.last[&NodeOwner::from(channel)],
            to,
            input: NodeInput::Main,
            gain: 1.0,
            pre_fader: false,
        });
    }
    for send in &state.routing.sends {
        let to_bus = MixerChannel::Track(send.to_bus);
        let (Some(from), Some(to)) = (exit_of(send.from), entry_of(to_bus)) else {
            return Err(EngineError::InvalidProject(
                "a send uses an unknown track".to_owned(),
            ));
        };
        edges.push(EdgeSpec {
            from,
            to,
            input: NodeInput::Main,
            gain: db_to_gain(send.gain_db),
            pre_fader: send.pre_fader,
        });
    }
    Ok(edges)
}

/// The connections into side inputs. One whose source or receiver does not run, because it is
/// bypassed or in a bypassed container, has no pieces to connect and is left out.
pub(super) fn side_edges(state: &ProjectState, pieces: &Pieces) -> Vec<EdgeSpec> {
    let sidechains = state.routing.sidechains.iter();
    sidechains
        .filter_map(|tap| {
            let source = match tap.from {
                SidechainSource::Track(id) => NodeOwner::Track(id),
                SidechainSource::Group(id) => NodeOwner::Group(id),
                SidechainSource::Chain(id) => NodeOwner::Chain(id),
            };
            Some(EdgeSpec {
                from: *pieces.last.get(&source)?,
                to: *pieces.receivers.get(&tap.to_device)?,
                input: NodeInput::Side(tap.port),
                gain: 1.0,
                pre_fader: tap.pre_fader,
            })
        })
        .collect()
}
