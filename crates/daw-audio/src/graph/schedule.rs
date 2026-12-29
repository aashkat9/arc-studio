//! How the processors are wired, and what a new wiring takes over from the old one.

use std::collections::BTreeMap;
use std::mem;
use std::sync::Arc;

use daw_dsp::{ProcessConfig, ramp_frames};
use daw_model::{DeviceId, TempoMap, TimeSignature, TimeSignatureMap, TrackId};

use super::node::Node;
use crate::meter::MeterBank;

/// Everything about how the processors are wired: the order of the nodes, their clips, faders,
/// delay lines and meters. Nodes name processors by their slot in the pool.
pub(crate) struct Schedule {
    pub(crate) config: ProcessConfig,
    pub(crate) sample_rate: u32,
    pub(crate) tempo_map: TempoMap,
    pub(crate) signatures: TimeSignatureMap,
    /// Tracks and buses in processing order, then the master last.
    pub(crate) nodes: Vec<Node>,
    /// The pool slot of every device in the schedule.
    pub(crate) device_slots: BTreeMap<DeviceId, usize>,
    pub(crate) track_nodes: BTreeMap<TrackId, usize>,
    pub(crate) scratch_left: Vec<f32>,
    pub(crate) scratch_right: Vec<f32>,
    pub(crate) length_samples: u64,
    pub(crate) latency_samples: u64,
    pub(crate) meters: Arc<MeterBank>,
}

impl Schedule {
    /// Takes over what a swap must not interrupt from the schedule it replaces: each fader
    /// glides from where it was to its new target, and a delay line that keeps its length
    /// keeps its contents. Nodes are matched by track, edges by destination. Does not
    /// allocate.
    pub(super) fn carry_state_from(&mut self, old: &mut Schedule) {
        let glide_frames = ramp_frames(self.config.sample_rate);
        let old_master = old.nodes.len() - 1;
        for node_index in 0..self.nodes.len() {
            let old_index = match self.nodes[node_index].track {
                Some(track) => match old.track_nodes.get(&track) {
                    Some(old_index) => *old_index,
                    None => continue,
                },
                None => old_master,
            };

            let node = &mut self.nodes[node_index];
            let old_node = &mut old.nodes[old_index];
            for (fader, old_fader) in [
                (&mut node.fader_left, old_node.fader_left),
                (&mut node.fader_right, old_node.fader_right),
            ] {
                let target = fader.target();
                *fader = old_fader;
                fader.set_target(target, glide_frames);
            }

            for output_index in 0..self.nodes[node_index].outputs.len() {
                let destination = self.nodes[self.nodes[node_index].outputs[output_index].to].track;
                let old_output = (0..old.nodes[old_index].outputs.len()).find(|&candidate| {
                    old.nodes[old.nodes[old_index].outputs[candidate].to].track == destination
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
        Self {
            config,
            sample_rate,
            tempo_map: TempoMap::constant(daw_model::DEFAULT_BPM)
                .expect("the default tempo is valid"),
            signatures: TimeSignatureMap::constant(TimeSignature {
                numerator: 4,
                denominator: 4,
            }),
            nodes: vec![Node::new(Vec::new(), 0, config.max_block_size)],
            device_slots: BTreeMap::new(),
            track_nodes: BTreeMap::new(),
            scratch_left: vec![0.0; config.max_block_size],
            scratch_right: vec![0.0; config.max_block_size],
            length_samples: 0,
            latency_samples: 0,
            meters: Arc::new(MeterBank::new(1)),
        }
    }
}

#[cfg(test)]
mod tests {
    use daw_model::TrackId;

    use super::*;
    use crate::graph::{DelayLine, Output};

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
            let mut node = Node::new(Vec::new(), index, config.max_block_size);
            node.fader_left = daw_dsp::Ramp::new(fader * id as f32);
            node.outputs.push(Output {
                to: 2,
                gain: 1.0,
                pre_fader: false,
                delay: DelayLine::new(1),
            });
            node.track = Some(TrackId::new(id));
            schedule.track_nodes.insert(TrackId::new(id), index);
            schedule.nodes.push(node);
        }
        schedule
            .nodes
            .push(Node::new(Vec::new(), 2, config.max_block_size));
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
}
