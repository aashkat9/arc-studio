//! How the processors are wired, and what a new wiring takes over from the old one.

use std::collections::BTreeMap;
use std::mem;
use std::sync::Arc;

use daw_dsp::{ProcessConfig, ramp_frames};
use daw_model::{DeviceId, TempoMap, TimeSignature, TimeSignatureMap};

use super::node::{Node, NodeKey, NodeOwner, PieceStart};
use crate::meter::MeterBank;

/// Everything about how the processors are wired: the order of the nodes, their clips, faders,
/// delay lines and meters. Nodes name processors by their slot in the pool.
pub(crate) struct Schedule {
    pub(crate) config: ProcessConfig,
    pub(crate) sample_rate: u32,
    pub(crate) tempo_map: TempoMap,
    pub(crate) signatures: TimeSignatureMap,
    /// The pieces of the tracks and buses in processing order, then those of the master.
    pub(crate) nodes: Vec<Node>,
    /// The pool slot of every device in the schedule.
    pub(crate) device_slots: BTreeMap<DeviceId, usize>,
    pub(crate) nodes_by_key: BTreeMap<NodeKey, usize>,
    /// The last piece of each owner, which has its fader.
    pub(crate) last_nodes: BTreeMap<NodeOwner, usize>,
    pub(crate) scratch_left: Vec<f32>,
    pub(crate) scratch_right: Vec<f32>,
    pub(crate) length_samples: u64,
    pub(crate) latency_samples: u64,
    pub(crate) meters: Arc<MeterBank>,
}

/// The master before its first container.
const MASTER: NodeKey = NodeKey {
    owner: NodeOwner::Master,
    start: PieceStart::Owner,
};

impl Schedule {
    /// Takes over what a swap must not interrupt from the schedule it replaces: each fader
    /// glides from where it was to its new target, and a delay line that keeps its length
    /// keeps its contents. Does not allocate.
    ///
    /// The last piece of a track, chain or the master is matched by owner, because that is
    /// where the fader is: a container added at the end moves the fader to a new piece, and it
    /// must not jump. The other pieces are matched by key. They have no fader, so they do not
    /// take one over either. Connections are matched by the key of their destination and the
    /// input they go to there.
    pub(super) fn carry_state_from(&mut self, old: &mut Schedule) {
        let glide_frames = ramp_frames(self.config.sample_rate);
        for node_index in 0..self.nodes.len() {
            let key = self.nodes[node_index].key;
            // Rows are on the first piece, which `old_index` below misses when it is also the
            // last and the old schedule had more pieces.
            if let Some(&same) = old.nodes_by_key.get(&key) {
                carry_rows(&mut self.nodes[node_index], &old.nodes[same], glide_frames);
            }
            let is_last = self.last_nodes.get(&key.owner) == Some(&node_index);
            let old_index = if is_last {
                old.last_nodes.get(&key.owner)
            } else {
                old.nodes_by_key.get(&key)
            };
            let Some(&old_index) = old_index else {
                continue;
            };

            if is_last {
                let node = &mut self.nodes[node_index];
                let old_node = &old.nodes[old_index];
                for (fader, old_fader) in [
                    (&mut node.fader_left, old_node.fader_left),
                    (&mut node.fader_right, old_node.fader_right),
                ] {
                    let target = fader.target();
                    *fader = old_fader;
                    fader.set_target(target, glide_frames);
                }
            }

            for output_index in 0..self.nodes[node_index].outputs.len() {
                let output = &self.nodes[node_index].outputs[output_index];
                let (destination, input) = (self.nodes[output.to].key, output.input);
                let old_output = (0..old.nodes[old_index].outputs.len()).find(|&candidate| {
                    let output = &old.nodes[old_index].outputs[candidate];
                    old.nodes[output.to].key == destination && output.input == input
                });
                let Some(old_output) = old_output else {
                    continue;
                };
                let line = &mut self.nodes[node_index].outputs[output_index].delay;
                let old_line = &mut old.nodes[old_index].outputs[old_output].delay;
                if line.len() == old_line.len() {
                    mem::swap(line, old_line);
                }
            }
        }
    }

    /// A schedule that plays silence: only the master, with nothing on it.
    pub(crate) fn silent(config: ProcessConfig, sample_rate: u32) -> Self {
        let mut master = Node::new(MASTER, Vec::new(), config.max_block_size);
        master.meter = Some(0);
        Self {
            config,
            sample_rate,
            tempo_map: TempoMap::constant(daw_model::DEFAULT_BPM)
                .expect("the default tempo is valid"),
            signatures: TimeSignatureMap::constant(TimeSignature {
                numerator: 4,
                denominator: 4,
            }),
            nodes: vec![master],
            device_slots: BTreeMap::new(),
            nodes_by_key: BTreeMap::from([(MASTER, 0)]),
            last_nodes: BTreeMap::from([(MASTER.owner, 0)]),
            scratch_left: vec![0.0; config.max_block_size],
            scratch_right: vec![0.0; config.max_block_size],
            length_samples: 0,
            latency_samples: 0,
            meters: Arc::new(MeterBank::new(1)),
        }
    }
}

/// Each row glides from where it was to where it is going. A new row is already there.
fn carry_rows(node: &mut Node, old: &Node, glide_frames: u32) {
    for row in &mut node.rows {
        let Ok(found) = old.rows.binary_search_by_key(&row.row, |old| old.row) else {
            continue;
        };
        let target = row.gain.target();
        row.gain = old.rows[found].gain;
        row.gain.set_target(target, glide_frames);
    }
}

#[cfg(test)]
mod tests {
    use daw_model::TrackId;

    use super::*;
    use crate::graph::{DelayLine, NodeInput, Output};

    /// Two tracks and the master, the tracks in the order given. Each track feeds the master.
    fn schedule(order: [u64; 2], fader: f32) -> Schedule {
        let config = ProcessConfig {
            sample_rate: 48_000.0,
            max_block_size: 64,
            input_channels: 2,
            output_channels: 2,
        };
        let mut schedule = Schedule::silent(config, 48_000);
        schedule.nodes.clear();
        for (index, id) in order.into_iter().enumerate() {
            let owner = NodeOwner::Track(TrackId::new(id));
            let key = NodeKey {
                owner,
                start: PieceStart::Owner,
            };
            let mut node = Node::new(key, Vec::new(), config.max_block_size);
            node.fader_left = daw_dsp::Ramp::new(fader * id as f32);
            node.outputs.push(Output {
                to: 2,
                input: NodeInput::Main,
                carries: true,
                gain: 1.0,
                pre_fader: false,
                delay: DelayLine::new(1),
            });
            schedule.nodes_by_key.insert(key, index);
            schedule.last_nodes.insert(owner, index);
            schedule.nodes.push(node);
        }
        let master = Node::new(MASTER, Vec::new(), config.max_block_size);
        schedule.nodes.push(master);
        schedule.nodes_by_key.insert(MASTER, 2);
        schedule.last_nodes.insert(MASTER.owner, 2);
        schedule
    }

    #[test]
    fn faders_and_delay_lines_follow_their_track_when_the_order_changes() {
        let mut old = schedule([1, 2], 0.25);
        old.nodes[0].outputs[0].delay.exchange(0.5, 0.5);
        let mut new = schedule([2, 1], 0.0);

        new.carry_state_from(&mut old);

        // Track 1 is second now: its fader starts from where it was, and its line kept its frame.
        assert_eq!(new.nodes[1].fader_left.next_frame().signum(), 1.0);
        assert!(new.nodes[1].fader_left.next_frame() > new.nodes[1].fader_left.target());
        assert_eq!(new.nodes[1].outputs[0].delay.exchange(0.0, 0.0), (0.5, 0.5));
        assert_eq!(new.nodes[0].outputs[0].delay.exchange(0.0, 0.0), (0.0, 0.0));
    }

    #[test]
    fn each_side_input_keeps_its_own_delay() {
        // Track 1 feeds two side inputs of one device on the master.
        let two_side_inputs = |ports: [u32; 2]| {
            let mut schedule = schedule([1, 2], 1.0);
            schedule.nodes[0].outputs = ports
                .into_iter()
                .map(|port| Output {
                    to: 2,
                    input: NodeInput::Side(port),
                    carries: true,
                    gain: 1.0,
                    pre_fader: true,
                    delay: DelayLine::new(1),
                })
                .collect();
            schedule
        };
        let mut old = two_side_inputs([1, 2]);
        old.nodes[0].outputs[0].delay.exchange(0.25, 0.25);
        old.nodes[0].outputs[1].delay.exchange(0.75, 0.75);
        let mut new = two_side_inputs([2, 1]);

        new.carry_state_from(&mut old);

        assert_eq!(
            new.nodes[0].outputs[0].delay.exchange(0.0, 0.0),
            (0.75, 0.75)
        );
        assert_eq!(
            new.nodes[0].outputs[1].delay.exchange(0.0, 0.0),
            (0.25, 0.25)
        );
    }
}
