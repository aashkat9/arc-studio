//! Splits every track, and the master, into graph nodes at its containers.
//!
//! A container ends the piece before it and starts another behind it, with its chains in
//! between. A chain is split the same way, so containers inside containers need nothing more.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use daw_model::{
    ChainId, Container, DeviceCategory, DeviceId, DeviceInstance, DeviceKind, MAX_CONTAINER_DEPTH,
    MixerChannel, PartNumber, ProjectState,
};

use super::mirror::{PluginValues, Plugins, PoolDevice, stored_values};
use super::routing::EdgeSpec;
use super::slots::Wanted;
use crate::error::EngineError;
use crate::graph::{NodeKey, NodeOwner};

/// What becomes one node: the devices of a track, group, chain or the master up to its next
/// container.
pub(super) struct Piece {
    pub(super) key: NodeKey,
    /// The track or group it is on, however deep in containers, or `None` on the master.
    pub(super) channel: Option<MixerChannel>,
    /// The devices that run.
    pub(super) devices: Vec<DeviceId>,
    /// The parts of the track's clips that its devices get notes from.
    pub(super) parts: Rc<BTreeSet<PartNumber>>,
    /// Whether mute and solo let every chain around it play.
    pub(super) chains_play: bool,
}

#[derive(Default)]
pub(super) struct Pieces {
    /// In processing order. The last is the end of the master.
    pub(super) list: Vec<Piece>,
    /// The connections inside tracks and the master.
    pub(super) edges: Vec<EdgeSpec>,
    /// Where the sound that feeds an owner goes in.
    pub(super) first: BTreeMap<NodeOwner, usize>,
    /// The piece with the owner's fader.
    pub(super) last: BTreeMap<NodeOwner, usize>,
    /// Every device that needs a processor.
    pub(super) wanted: Wanted,
}

impl Pieces {
    fn add(&mut self, place: &Place, after: Option<DeviceId>) -> usize {
        self.list.push(Piece {
            key: NodeKey {
                owner: place.owner,
                after,
            },
            channel: place.channel,
            devices: Vec::new(),
            parts: Rc::clone(&place.parts),
            chains_play: place.chains_play,
        });
        self.list.len() - 1
    }

    fn connect(&mut self, from: usize, to: usize) {
        self.edges.push(EdgeSpec {
            from,
            to,
            gain: 1.0,
            pre_fader: false,
        });
    }
}

/// Splits the tracks and groups, in the order given, and then the master.
pub(super) fn split_into_pieces(
    state: &ProjectState,
    channels: &[MixerChannel],
    plugins: &Plugins,
) -> Result<Pieces, EngineError> {
    let mut splitter = Splitter {
        state,
        plugins,
        pieces: Pieces::default(),
    };
    for &channel in channels {
        // A group's place has no parts, so its effects get no notes.
        let (devices, parts) = match channel {
            MixerChannel::Track(id) => (
                &state.tracks[&id].device_chain,
                // An effect after an instrument container gets every part a chain plays.
                state.parts_played(id).into_iter().collect(),
            ),
            MixerChannel::Group(id) => (&state.groups[&id].device_chain, BTreeSet::new()),
        };
        let place = Place {
            owner: channel.into(),
            channel: Some(channel),
            parts: Rc::new(parts),
            chains_play: true,
            depth: 0,
        };
        splitter.split(&place, devices)?;
    }
    let master = Place {
        owner: NodeOwner::Master,
        channel: None,
        parts: Rc::default(),
        chains_play: true,
        depth: 0,
    };
    splitter.split(&master, &state.master.device_chain)?;
    Ok(splitter.pieces)
}

/// The device chain being split, and where it is.
struct Place {
    owner: NodeOwner,
    channel: Option<MixerChannel>,
    parts: Rc<BTreeSet<PartNumber>>,
    chains_play: bool,
    /// How many containers are around it.
    depth: usize,
}

struct Splitter<'a> {
    state: &'a ProjectState,
    plugins: &'a Plugins,
    pieces: Pieces,
}

impl Splitter<'_> {
    fn split(&mut self, place: &Place, devices: &[DeviceId]) -> Result<(), EngineError> {
        let mut current = self.pieces.add(place, None);
        self.pieces.first.insert(place.owner, current);
        for &id in devices {
            let device = self.device(id)?;
            if let DeviceKind::Container(container) = &device.kind {
                current = if device.bypassed {
                    self.pass_by(place, id, container, current)?
                } else {
                    self.split_container(place, id, container, current)?
                };
                continue;
            }
            // A bypassed device keeps its processor in the pool, so it comes back with its
            // filter memory and still takes parameter edits, but it is not in any chain.
            if self.want(id, device) && !device.bypassed {
                self.pieces.list[current].devices.push(id);
            }
        }
        self.pieces.last.insert(place.owner, current);
        Ok(())
    }

    /// Puts the chains of a container between `before` and a new piece, which it returns.
    fn split_container(
        &mut self,
        place: &Place,
        id: DeviceId,
        container: &Container,
        before: usize,
    ) -> Result<usize, EngineError> {
        check_depth(place.depth)?;
        let mut any_solo = false;
        for chain_id in &container.chains {
            any_solo |= self.chain(*chain_id)?.solo;
        }
        let mut ends = Vec::with_capacity(container.chains.len());
        for &chain_id in &container.chains {
            let chain = self.chain(chain_id)?;
            let owner = NodeOwner::Chain(chain_id);
            let inside = Place {
                owner,
                channel: place.channel,
                // Only the chains of a track's own instrument container have a part.
                parts: match chain.part {
                    Some(part) => Rc::new(BTreeSet::from([part])),
                    None => Rc::clone(&place.parts),
                },
                chains_play: place.chains_play && !chain.mute && (!any_solo || chain.solo),
                depth: place.depth + 1,
            };
            self.split(&inside, &chain.devices)?;
            self.pieces.connect(before, self.pieces.first[&owner]);
            ends.push(self.pieces.last[&owner]);
        }
        let after = self.pieces.add(place, Some(id));
        for end in ends {
            self.pieces.connect(end, after);
        }
        Ok(after)
    }

    /// Leads around a bypassed container: an effect container passes the sound on, and an
    /// instrument container is silent. Its devices keep their processors.
    fn pass_by(
        &mut self,
        place: &Place,
        id: DeviceId,
        container: &Container,
        before: usize,
    ) -> Result<usize, EngineError> {
        self.want_all_in(container, place.depth)?;
        let after = self.pieces.add(place, Some(id));
        if container.category == DeviceCategory::Effect {
            self.pieces.connect(before, after);
        }
        Ok(after)
    }

    fn want_all_in(&mut self, container: &Container, depth: usize) -> Result<(), EngineError> {
        check_depth(depth)?;
        for chain_id in &container.chains {
            for &id in &self.chain(*chain_id)?.devices {
                let device = self.device(id)?;
                if let DeviceKind::Container(inner) = &device.kind {
                    self.want_all_in(inner, depth + 1)?;
                    continue;
                }
                self.want(id, device);
            }
        }
        Ok(())
    }

    /// Notes that a device needs a processor. A plugin without a node cannot have one, and is
    /// left out: an effect passes audio through and a generator is silent.
    fn want(&mut self, id: DeviceId, device: &DeviceInstance) -> bool {
        let pool_device = match &device.kind {
            DeviceKind::Stock(stock) => PoolDevice::Stock(stock.clone()),
            DeviceKind::External(_) => {
                let Some(node) = self.plugins.get(&id) else {
                    return false;
                };
                PoolDevice::Plugin(PluginValues {
                    generation: node.generation,
                    params: stored_values(self.state, id).unwrap_or_default(),
                    note_support: node.note_support,
                })
            }
            DeviceKind::Container(_) => return false,
        };
        self.pieces.wanted.insert(id, pool_device);
        true
    }
}

impl<'a> Splitter<'a> {
    fn device(&self, id: DeviceId) -> Result<&'a DeviceInstance, EngineError> {
        self.state
            .devices
            .get(&id)
            .ok_or_else(|| EngineError::InvalidProject(format!("a chain uses missing device {id}")))
    }

    fn chain(&self, id: ChainId) -> Result<&'a daw_model::Chain, EngineError> {
        self.state.chains.get(&id).ok_or_else(|| {
            EngineError::InvalidProject(format!("a container uses missing chain {id}"))
        })
    }
}

/// Stops a container that is inside itself from being followed for ever.
fn check_depth(containers_around: usize) -> Result<(), EngineError> {
    if containers_around < MAX_CONTAINER_DEPTH {
        return Ok(());
    }
    Err(EngineError::InvalidProject(
        "containers are nested too deep".to_owned(),
    ))
}
