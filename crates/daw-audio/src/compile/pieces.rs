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
use crate::graph::{NodeInput, NodeKey, NodeOwner, PieceStart};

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
    /// Split in list order, and in processing order once [`sort_pieces`] ran. The last is the
    /// end of the master.
    pub(super) list: Vec<Piece>,
    /// The connections inside tracks and the master.
    pub(super) edges: Vec<EdgeSpec>,
    /// Where the sound that feeds an owner goes in.
    pub(super) first: BTreeMap<NodeOwner, usize>,
    /// The piece with the owner's fader.
    pub(super) last: BTreeMap<NodeOwner, usize>,
    /// The piece that starts with each device that has a side signal.
    pub(super) receivers: BTreeMap<DeviceId, usize>,
    /// Every device that needs a processor.
    pub(super) wanted: Wanted,
}

impl Pieces {
    fn add(&mut self, place: &Place, start: PieceStart) -> usize {
        self.list.push(Piece {
            key: NodeKey {
                owner: place.owner,
                start,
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
            input: NodeInput::Main,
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
    let sidechains = state.routing.sidechains.iter();
    let mut splitter = Splitter {
        state,
        plugins,
        receivers: sidechains.map(|tap| tap.to_device).collect(),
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
    /// The devices that a sidechain feeds.
    receivers: BTreeSet<DeviceId>,
    pieces: Pieces,
}

impl Splitter<'_> {
    fn split(&mut self, place: &Place, devices: &[DeviceId]) -> Result<(), EngineError> {
        let mut current = self.pieces.add(place, PieceStart::Owner);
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
            // Whether or not the plugin has a node, so that pieces keep their names and delays
            // while it loads.
            if self.receivers.contains(&id) && !device.bypassed {
                let receiver = self.pieces.add(place, PieceStart::At(id));
                self.pieces.connect(current, receiver);
                self.pieces.receivers.insert(id, receiver);
                current = receiver;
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
        let after = self.pieces.add(place, PieceStart::After(id));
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
        let after = self.pieces.add(place, PieceStart::After(id));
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

/// Puts the pieces in an order in which each comes after whatever feeds it (Kahn's algorithm),
/// and renumbers the connections to match. Ties keep the order they have, so that pieces
/// already in order stay where they are, and the end of the master, which has the highest
/// number and feeds nothing, stays last.
pub(super) fn sort_pieces(
    mut pieces: Pieces,
    mut edges: Vec<EdgeSpec>,
) -> Result<(Pieces, Vec<EdgeSpec>), EngineError> {
    let count = pieces.list.len();
    let mut waiting_on = vec![0_usize; count];
    let mut feeds = vec![Vec::new(); count];
    for edge in &edges {
        feeds[edge.from].push(edge.to);
        waiting_on[edge.to] += 1;
    }
    let mut ready: BTreeSet<usize> = (0..count).filter(|&piece| waiting_on[piece] == 0).collect();
    let mut order = Vec::with_capacity(count);
    while let Some(piece) = ready.pop_first() {
        order.push(piece);
        for &consumer in &feeds[piece] {
            waiting_on[consumer] -= 1;
            if waiting_on[consumer] == 0 {
                ready.insert(consumer);
            }
        }
    }
    if order.len() != count {
        return Err(EngineError::RoutingCycle);
    }

    let mut moved_to = vec![0; count];
    for (new, &old) in order.iter().enumerate() {
        moved_to[old] = new;
    }
    let mut list: Vec<Option<Piece>> = pieces.list.into_iter().map(Some).collect();
    pieces.list = order
        .iter()
        .map(|&old| list[old].take().expect("each piece is listed once"))
        .collect();
    for index in pieces
        .first
        .values_mut()
        .chain(pieces.last.values_mut())
        .chain(pieces.receivers.values_mut())
    {
        *index = moved_to[*index];
    }
    for edge in &mut edges {
        edge.from = moved_to[edge.from];
        edge.to = moved_to[edge.to];
    }
    Ok((pieces, edges))
}

#[cfg(test)]
mod tests {
    use daw_model::{
        Chain, Container, GainParams, Group, GroupId, LayoutItem, OutputTarget, StockDevice, Track,
        TrackId,
    };

    use super::*;
    use crate::compile::routing::{collect_edges, processing_order};

    /// A device with this ID in `state`.
    fn add_device(state: &mut ProjectState, kind: DeviceKind) -> DeviceId {
        let id = DeviceId::new(state.allocate_id());
        state.devices.insert(
            id,
            DeviceInstance {
                id,
                name: "Device".to_owned(),
                bypassed: false,
                kind,
            },
        );
        id
    }

    /// An effect container with one chain that holds `devices`.
    fn add_container(state: &mut ProjectState, devices: Vec<DeviceId>) -> DeviceId {
        let chain = ChainId::new(state.allocate_id());
        let mut inside = Chain::new("Chain".to_owned());
        inside.devices = devices;
        state.chains.insert(chain, inside);
        add_device(
            state,
            DeviceKind::Container(Container {
                category: DeviceCategory::Effect,
                chains: vec![chain],
            }),
        )
    }

    /// Without a sidechain, splitting already lists the pieces in an order that works, so the
    /// sort must leave it alone.
    #[test]
    fn sorting_keeps_an_order_that_works() {
        let mut state = ProjectState::new(48_000, 120.0).unwrap();
        let tracks = [(); 3].map(|()| TrackId::new(state.allocate_id()));
        for track in tracks {
            let found = Track::new("Track".to_owned(), OutputTarget::Parent);
            state.tracks.insert(track, found);
        }
        let gain = DeviceKind::Stock(StockDevice::Gain(GainParams::default()));
        let innermost = add_device(&mut state, gain);
        let inner = add_container(&mut state, vec![innermost]);
        let outer = add_container(&mut state, vec![inner]);
        state
            .tracks
            .get_mut(&tracks[0])
            .unwrap()
            .device_chain
            .push(outer);
        // The second track is the bus of the first, and the third is in a group.
        state.tracks.get_mut(&tracks[0]).unwrap().output = OutputTarget::Bus(tracks[1]);
        let group = GroupId::new(state.allocate_id());
        let mut found = Group::new("Group".to_owned());
        found.tracks = vec![tracks[2]];
        state.groups.insert(group, found);
        state.layout = vec![
            LayoutItem::Track(tracks[0]),
            LayoutItem::Track(tracks[1]),
            LayoutItem::Group(group),
        ];

        let channels = processing_order(&state).unwrap();
        let pieces = split_into_pieces(&state, &channels, &Plugins::default()).unwrap();
        let mut edges = collect_edges(&state, &channels, &pieces).unwrap();
        edges.extend(pieces.edges.iter().map(|edge| EdgeSpec { ..*edge }));
        let keys: Vec<NodeKey> = pieces.list.iter().map(|piece| piece.key).collect();

        let (sorted, _) = sort_pieces(pieces, edges).unwrap();

        let sorted: Vec<NodeKey> = sorted.list.iter().map(|piece| piece.key).collect();
        assert_eq!(sorted, keys);
    }
}
