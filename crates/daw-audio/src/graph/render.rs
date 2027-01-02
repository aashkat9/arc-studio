//! Rendering a block: what each node does with its clips, input, chain and outputs.

use daw_dsp::{AudioBuffers, ProcessContext, TransportInfo};
use daw_model::{TickRange, bar_beat_sixteenth, bar_start, sample_to_tick};

use super::Graph;
use super::midi::BlockSpan;
use super::node::{Node, NodeInput};
use super::pool::{PoolSlot, ProcessorPool};
use super::schedule::Schedule;
use crate::denormals::without_denormals;
use crate::meter::MeterBank;

impl Graph {
    /// Renders `left.len()` frames starting at graph position `position`. The two slices must
    /// have equal lengths. Does not allocate. The output trails project time by
    /// [`Graph::latency_samples`].
    pub fn process(&mut self, position: u64, left: &mut [f32], right: &mut [f32]) {
        debug_assert_eq!(left.len(), right.len());
        without_denormals(|| {
            self.process_without_denormals(position, left, right, InputBlock::none(true));
        });
    }

    /// Gives every processor that has not run since the last call its parameter changes, so a
    /// plugin follows a knob while stopped, bypassed or muted. Call it once per callback.
    pub(crate) fn flush_idle(&mut self) {
        for slot in &mut self.pool.slots {
            if std::mem::take(&mut slot.ran) {
                continue;
            }
            let Some(processor) = slot.processor.as_mut() else {
                continue;
            };
            if processor.flush(&slot.events) {
                slot.events.clear();
            }
        }
    }

    /// Whether any track plays its live input now, so the graph has to run even though no
    /// clip is playing.
    pub(crate) fn monitors_input(&self, playing: bool, recording: bool) -> bool {
        self.schedule
            .nodes
            .iter()
            .any(|node| node.monitors_input(playing, recording))
    }

    /// Like [`Graph::process`] for callers that already turned denormals off, with the sound
    /// card input that arrived with the block.
    pub(crate) fn process_without_denormals(
        &mut self,
        position: u64,
        left: &mut [f32],
        right: &mut [f32],
        input: InputBlock<'_>,
    ) {
        let total_frames = left.len().min(right.len());
        let mut done = 0;
        while done < total_frames {
            let frames = (total_frames - done).min(self.schedule.config.max_block_size);
            let range = done..done + frames;
            process_block(
                &mut self.pool,
                &mut self.schedule,
                position + done as u64,
                input.slice(done, frames),
                &mut left[range.clone()],
                &mut right[range],
            );
            done += frames;
        }
    }
}

/// The frames the sound card input delivered with one output block, and what the transport
/// was doing while they came in.
#[derive(Clone, Copy)]
pub(crate) struct InputBlock<'a> {
    /// Interleaved frames. Empty when there is no input.
    pub(crate) samples: &'a [f32],
    pub(crate) channels: usize,
    /// Whether the transport is playing. When it is not, clips are silent and only monitored
    /// inputs make sound.
    pub(crate) playing: bool,
    pub(crate) recording: bool,
    /// The loop, in project samples.
    pub(crate) loop_range: Option<(u64, u64)>,
}

impl InputBlock<'static> {
    /// A block with no input, for offline rendering and tests.
    pub(crate) fn none(playing: bool) -> Self {
        Self {
            samples: &[],
            channels: 0,
            playing,
            recording: false,
            loop_range: None,
        }
    }
}

impl<'a> InputBlock<'a> {
    /// The part of the block that starts `from` frames in and lasts `frames` frames.
    pub(crate) fn slice(&self, from: usize, frames: usize) -> InputBlock<'a> {
        let samples = match self.channels {
            0 => self.samples,
            channels => &self.samples[from * channels..(from + frames) * channels],
        };
        InputBlock { samples, ..*self }
    }
}

struct Block<'a> {
    position: u64,
    frames: usize,
    sample_rate: f64,
    transport: TransportInfo,
    input: InputBlock<'a>,
}

fn process_block(
    pool: &mut ProcessorPool,
    schedule: &mut Schedule,
    position: u64,
    input: InputBlock<'_>,
    out_left: &mut [f32],
    out_right: &mut [f32],
) {
    let frames = out_left.len();
    let block = Block {
        position,
        frames,
        sample_rate: schedule.config.sample_rate,
        transport: transport_at(
            schedule,
            position.saturating_sub(schedule.latency_samples),
            &input,
        ),
        input,
    };
    let Schedule {
        nodes,
        scratch_left,
        scratch_right,
        meters,
        ..
    } = schedule;

    for node in nodes.iter_mut() {
        node.left[..frames].fill(0.0);
        node.right[..frames].fill(0.0);
        for side in &mut node.side {
            side.left[..frames].fill(0.0);
            side.right[..frames].fill(0.0);
        }
    }
    for node_index in 0..nodes.len() {
        process_node(
            nodes,
            node_index,
            pool,
            &mut scratch_left[..frames],
            &mut scratch_right[..frames],
            meters,
            &block,
        );
    }

    let master = &nodes[nodes.len() - 1];
    out_left.copy_from_slice(&master.left[..frames]);
    out_right.copy_from_slice(&master.right[..frames]);
}

/// The transport as devices see it. `position` is project time: the graph position minus the
/// latency that delay compensation adds.
fn transport_at(schedule: &Schedule, position: u64, input: &InputBlock<'_>) -> TransportInfo {
    let tick_at = |sample| sample_to_tick(sample, &schedule.tempo_map, schedule.sample_rate);
    let tick = sample_to_tick(position, &schedule.tempo_map, schedule.sample_rate);
    let tempo_bpm = schedule
        .tempo_map
        .points()
        .take_while(|(point, _)| *point <= tick)
        .last()
        .map_or(0.0, |(_, bpm)| bpm);
    let bar = bar_beat_sixteenth(&schedule.signatures, tick).bar;
    TransportInfo {
        playing: input.playing,
        tempo_bpm,
        tick_pos: tick,
        seconds: position as f64 / f64::from(schedule.sample_rate),
        bar_start: bar_start(&schedule.signatures, bar),
        bar_number: u32::try_from(bar - 1).unwrap_or(u32::MAX),
        time_signature: schedule.signatures.signature_at(tick),
        loop_range: input.loop_range.map(|(start, end)| TickRange {
            start: tick_at(start),
            end: tick_at(end),
        }),
    }
}

fn process_node(
    nodes: &mut [Node],
    index: usize,
    pool: &mut ProcessorPool,
    scratch_left: &mut [f32],
    scratch_right: &mut [f32],
    meters: &MeterBank,
    block: &Block<'_>,
) {
    let (processed, downstream) = nodes.split_at_mut(index + 1);
    let node = &mut processed[index];
    if !node.runs {
        node.snap_rows();
        return;
    }

    if let Some(meter) = node.input_meter {
        record_level(meters, meter, node, block);
    }
    let monitors_input = node.monitors_input(block.input.playing, block.input.recording);
    let clips_play = block.input.playing && !monitors_input;
    if monitors_input {
        add_input(node, block);
    }
    if clips_play {
        add_regions(node, scratch_left, scratch_right, block);
    } else {
        node.snap_rows();
    }
    run_chain(node, pool, meters, block, clips_play);
    send_outputs(node, downstream, index, block.frames, true);
    apply_fader(node, block.frames);
    // A meter shows what is heard.
    if let Some(meter) = node.meter.filter(|_| node.heard) {
        record_level(meters, meter, node, block);
    }
    send_outputs(node, downstream, index, block.frames, false);
}

/// Adds the node's input channels to its buffers. A mono input feeds both sides. A channel
/// the device does not have is silent.
fn add_input(node: &mut Node, block: &Block<'_>) {
    let Some(input) = node.input else {
        return;
    };
    let channels = block.input.channels;
    let left_channel = usize::from(input.first_channel);
    if channels == 0 || left_channel >= channels {
        return;
    }
    let right_channel = if input.stereo {
        left_channel + 1
    } else {
        left_channel
    };
    let frames = block
        .input
        .samples
        .chunks_exact(channels)
        .take(block.frames);
    for (index, frame) in frames.enumerate() {
        node.left[index] += frame[left_channel];
        node.right[index] += frame.get(right_channel).copied().unwrap_or(0.0);
    }
}

fn add_regions(
    node: &mut Node,
    scratch_left: &mut [f32],
    scratch_right: &mut [f32],
    block: &Block<'_>,
) {
    let block_end = block.position + block.frames as u64;
    // Regions are sorted by start, so only those that start before the block ends and not
    // longer ago than the longest region can overlap it.
    let first = node.regions.partition_point(|region| {
        region.start.saturating_add(node.longest_region) <= block.position
    });
    let last = node
        .regions
        .partition_point(|region| region.start < block_end)
        .max(first);
    for region in &node.regions[first..last] {
        let start = region.start.max(block.position);
        let end = region.end.min(block_end);
        if start >= end {
            continue;
        }
        // A copy, so that every clip of the row follows the same curve.
        let mut row = node.rows[region.row].gain;
        if row.value() == 0.0 && row.target() == 0.0 {
            continue;
        }
        let frames = (end - start) as usize;
        let into_block = (start - block.position) as usize;
        row.advance(into_block as u32);
        let source_position = region.source_offset + (start - region.start);

        region.source.read_frames(
            source_position,
            &mut scratch_left[..frames],
            &mut scratch_right[..frames],
        );
        let targets = node.left[into_block..into_block + frames]
            .iter_mut()
            .zip(&mut node.right[into_block..into_block + frames]);
        for ((left, right), (scratch_l, scratch_r)) in
            targets.zip(scratch_left.iter().zip(scratch_right.iter()))
        {
            let gain = region.gain * row.next_frame();
            *left += scratch_l * gain;
            *right += scratch_r * gain;
        }
    }
    for row in &mut node.rows {
        row.gain.advance(block.frames as u32);
    }
}

fn run_chain(
    node: &mut Node,
    pool: &mut ProcessorPool,
    meters: &MeterBank,
    block: &Block<'_>,
    clips_play: bool,
) {
    for entry in &node.chain {
        let Some(slot) = pool.slots.get_mut(entry.slot) else {
            continue;
        };
        let PoolSlot {
            processor,
            events,
            events_out,
            midi,
            ran,
        } = slot;
        let Some(processor) = processor.as_mut() else {
            continue;
        };
        if let Some(midi) = midi {
            let span = BlockSpan {
                position: block.position,
                frames: block.frames,
                delay: entry.input_latency,
            };
            if clips_play {
                midi.play(&node.midi, span, entry.one_shot, events);
            } else {
                midi.silence(events);
            }
        }
        *ran = true;
        events_out.clear();
        let mut context = ProcessContext {
            num_frames: block.frames,
            sample_rate: block.sample_rate,
            steady_time_samples: block.position,
            transport: block.transport,
            events_in: events,
            events_out,
        };
        let side = if entry.takes_side {
            node.side.as_slice()
        } else {
            &[]
        };
        let mut buffers = AudioBuffers {
            side,
            left: &mut node.left[..block.frames],
            right: &mut node.right[..block.frames],
        };
        processor.process(&mut context, &mut buffers);
        events.clear();
        record_level(meters, entry.meter, node, block);
    }
}

fn record_level(meters: &MeterBank, index: usize, node: &Node, block: &Block<'_>) {
    let Some(meter) = meters.get(index) else {
        return;
    };
    let mut left_peak = 0.0_f32;
    let mut right_peak = 0.0_f32;
    let mut square_sum = 0.0_f32;
    for sample in &node.left[..block.frames] {
        left_peak = left_peak.max(sample.abs());
        square_sum += sample * sample;
    }
    for sample in &node.right[..block.frames] {
        right_peak = right_peak.max(sample.abs());
        square_sum += sample * sample;
    }
    let mean_square = square_sum / (2 * block.frames).max(1) as f32;
    meter.record(
        left_peak,
        right_peak,
        mean_square,
        block.frames,
        block.sample_rate,
    );
}

fn apply_fader(node: &mut Node, frames: usize) {
    for frame in 0..frames {
        node.left[frame] *= node.fader_left.next_frame();
        node.right[frame] *= node.fader_right.next_frame();
    }
}

fn send_outputs(
    node: &mut Node,
    downstream: &mut [Node],
    node_index: usize,
    frames: usize,
    pre_fader: bool,
) {
    let outputs = node.outputs.iter_mut();
    for output in outputs.filter(|o| o.carries && o.pre_fader == pre_fader) {
        let destination = &mut downstream[output.to - node_index - 1];
        let (to_left, to_right) = match output.input {
            NodeInput::Main => (&mut destination.left, &mut destination.right),
            NodeInput::Side(port) => {
                let Some(side) = destination.side.iter_mut().find(|side| side.port == port) else {
                    continue;
                };
                (&mut side.left, &mut side.right)
            }
        };
        for frame in 0..frames {
            let (left, right) = output.delay.exchange(
                node.left[frame] * output.gain,
                node.right[frame] * output.gain,
            );
            to_left[frame] += left;
            to_right[frame] += right;
        }
    }
}

#[cfg(test)]
mod tests {
    use daw_dsp::ProcessConfig;
    use daw_model::{TempoMap, Tick};

    use super::*;

    #[test]
    fn the_transport_knows_its_seconds_and_bar() {
        let config = ProcessConfig {
            sample_rate: 48_000.0,
            max_block_size: 64,
            input_channels: 2,
            output_channels: 2,
        };
        let mut schedule = Schedule::silent(config, 48_000);
        schedule.tempo_map = TempoMap::constant(120.0).unwrap();

        let stopped = InputBlock::none(false);
        let transport = transport_at(&schedule, 3 * 48_000, &stopped);
        let looping = InputBlock {
            loop_range: Some((0, 48_000)),
            ..InputBlock::none(true)
        };
        let looped = transport_at(&schedule, 0, &looping);

        assert!(!transport.playing);
        assert_eq!(
            looped.loop_range,
            Some(TickRange {
                start: Tick(0),
                end: Tick(1920)
            })
        );

        assert_eq!(transport.seconds, 3.0);
        assert_eq!(transport.bar_number, 1);
        assert_eq!(transport.bar_start, Tick(3840));
    }
}
