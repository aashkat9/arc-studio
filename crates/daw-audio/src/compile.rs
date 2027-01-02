//! Turns a [`ProjectState`] into a [`Schedule`] and the pool changes that go with it. Runs on
//! the control thread. A [`Mirror`] remembers which device sits in which pool slot, so the next
//! compile keeps the processors that did not change and only builds the new ones.
mod mirror;
mod mix;
mod pdc;
mod pieces;
mod regions;
mod routing;
mod slots;

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use daw_dsp::{AudioProcessor, ProcessConfig, create_processor};
use daw_model::{DeviceId, ProjectState, StockDevice, TrackId};

pub(crate) use self::mirror::{Mirror, PluginValues, Plugins, PoolDevice};
use self::mirror::{note_mode, stored_values};
use self::mix::{build_nodes, set_audibility, set_faders, set_inputs, set_runs};
use self::pdc::plan_delays;
use self::pieces::{sort_pieces, split_into_pieces};
use self::regions::set_regions;
use self::routing::{collect_edges, processing_order, side_edges};
use self::slots::{assign_slots, build_packet, grown_pool_size};
use crate::error::EngineError;
use crate::graph::{DelayLine, Graph, NodeOwner, Output, ProcessorPool, Schedule, SwapPacket};
use crate::media::AssetCache;
use crate::media::stream::StreamRegion;
use crate::meter::{MeterBank, MeterLayout};

/// Compiles with the stock device processors.
///
/// # Errors
///
/// Returns an [`EngineError`] when the project is inconsistent, its routing has a cycle, or
/// a clip's asset is missing from `assets`.
pub fn compile(
    state: &ProjectState,
    assets: &AssetCache,
    config: ProcessConfig,
) -> Result<Graph, EngineError> {
    compile_with(state, assets, config, &|device| {
        create_processor(device, None)
    })
}

/// Like [`compile`], with the processor factory chosen by the caller. Tests use it to put a
/// processor with latency in a chain.
///
/// # Errors
///
/// Same as [`compile`].
pub fn compile_with(
    state: &ProjectState,
    assets: &AssetCache,
    config: ProcessConfig,
    make_processor: &dyn Fn(&StockDevice) -> Box<dyn AudioProcessor>,
) -> Result<Graph, EngineError> {
    compile_graph(state, assets, config, make_processor, HashMap::new())
}

/// Like [`compile`], with a ready processor for each third-party device that should play.
/// Such a device without one is left out: an effect passes audio through and a generator is
/// silent.
///
/// # Errors
///
/// Same as [`compile`].
pub fn compile_with_nodes(
    state: &ProjectState,
    assets: &AssetCache,
    config: ProcessConfig,
    nodes: HashMap<DeviceId, Box<dyn AudioProcessor>>,
) -> Result<Graph, EngineError> {
    let make_stock = |device: &StockDevice| create_processor(device, None);
    compile_graph(state, assets, config, &make_stock, nodes)
}

fn compile_graph(
    state: &ProjectState,
    assets: &AssetCache,
    config: ProcessConfig,
    make_processor: &dyn Fn(&StockDevice) -> Box<dyn AudioProcessor>,
    mut nodes: HashMap<DeviceId, Box<dyn AudioProcessor>>,
) -> Result<Graph, EngineError> {
    // A ready node was activated with the values the project has now.
    let plugins: Plugins = nodes
        .iter()
        .filter_map(|(id, node)| {
            let values = PluginValues {
                generation: 0,
                params: stored_values(state, *id)?,
                note_support: node.note_support(),
            };
            Some((*id, values))
        })
        .collect();
    let planned = plan_swap(
        &Mirror::default(),
        state,
        assets,
        &BTreeSet::new(),
        &plugins,
        config,
        &mut |id, device| match device {
            Some(stock) => make_processor(stock),
            None => nodes
                .remove(&id)
                .expect("only a plugin with a node is wanted"),
        },
    )?;
    Ok(Graph::from_packet(
        *planned.packet,
        planned.mirror.pool_size,
    ))
}

/// The result of planning a swap. Nothing in it has reached the audio thread yet, so the
/// caller commits `mirror` and the rest only once the packet is queued.
pub(crate) struct Planned {
    pub(crate) packet: Box<SwapPacket>,
    pub(crate) mirror: Mirror,
    pub(crate) layout: MeterLayout,
    pub(crate) meters: Arc<MeterBank>,
    pub(crate) length_samples: u64,
    pub(crate) latency_samples: u64,
    pub(crate) removed: Vec<DeviceId>,
    /// What the prefetch thread has to keep loaded for this schedule.
    pub(crate) stream_regions: Vec<StreamRegion>,
}

/// Given no [`StockDevice`], returns the node of a third-party plugin.
pub(crate) type ProcessorFactory<'a> =
    dyn FnMut(DeviceId, Option<&StockDevice>) -> Box<dyn AudioProcessor> + 'a;

/// `armed` names the tracks armed for recording, which the project does not store.
/// `plugins` names the third-party devices that have a node, in the pool or from
/// `make_processor`.
pub(crate) fn plan_swap(
    mirror: &Mirror,
    state: &ProjectState,
    assets: &AssetCache,
    armed: &BTreeSet<TrackId>,
    plugins: &Plugins,
    config: ProcessConfig,
    make_processor: &mut ProcessorFactory<'_>,
) -> Result<Planned, EngineError> {
    let channels = processing_order(state)?;
    let mut pieces = split_into_pieces(state, &channels, plugins)?;
    let mut edges = std::mem::take(&mut pieces.edges);
    edges.extend(collect_edges(state, &channels, &pieces)?);
    edges.extend(side_edges(state, &pieces));
    let (pieces, edges) = sort_pieces(pieces, edges)?;

    let mut slots = assign_slots(
        mirror,
        &pieces.wanted,
        plugins,
        config,
        assets,
        make_processor,
    )?;
    let pool_size = grown_pool_size(&slots.used, mirror.pool_size);
    let next_mirror = Mirror {
        slots: std::mem::take(&mut slots.mirror_slots),
        pool_size,
    };

    let piece_latency: Vec<u32> = pieces
        .list
        .iter()
        .map(|piece| {
            let latencies = piece.devices.iter().map(|id| next_mirror.slots[id].latency);
            latencies.sum()
        })
        .collect();
    let edge_pairs: Vec<(usize, usize)> = edges.iter().map(|e| (e.from, e.to)).collect();
    let plan = plan_delays(&piece_latency, &edge_pairs)?;

    let (mut nodes, layout, meter_count) = build_nodes(
        &pieces,
        &edges,
        &next_mirror,
        &plan.in_latency,
        config.max_block_size,
    );
    set_inputs(state, &pieces, armed, &mut nodes);
    for (edge, delay) in edges.iter().zip(&plan.edge_delay) {
        nodes[edge.from].outputs.push(Output {
            to: edge.to,
            input: edge.input,
            carries: true,
            gain: edge.gain,
            pre_fader: edge.pre_fader,
            delay: DelayLine::new(*delay),
        });
    }

    let mut stream_regions = Vec::new();
    let length_samples = set_regions(
        state,
        assets,
        &pieces,
        &plan.in_latency,
        &mut nodes,
        &mut stream_regions,
    )?;
    set_faders(state, &pieces, &mut nodes);
    set_audibility(state, &channels, &pieces, &mut nodes);
    set_runs(state, &pieces, &mut nodes);

    let meters = Arc::new(MeterBank::new(meter_count));
    let latency_samples = u64::from(plan.out_latency[pieces.last[&NodeOwner::Master]]);
    let nodes_by_key = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| (node.key, index))
        .collect();
    let schedule = Schedule {
        config,
        sample_rate: state.project_sample_rate,
        tempo_map: state.tempo_map.clone(),
        signatures: state.time_signatures.clone(),
        nodes,
        device_slots: next_mirror
            .slots
            .iter()
            .map(|(id, slot)| (*id, slot.slot))
            .collect(),
        nodes_by_key,
        last_nodes: pieces.last,
        scratch_left: vec![0.0; config.max_block_size],
        scratch_right: vec![0.0; config.max_block_size],
        length_samples,
        latency_samples,
        meters: Arc::clone(&meters),
    };

    let grown = (pool_size > mirror.pool_size).then(|| ProcessorPool::vacant(pool_size));
    let removed = std::mem::take(&mut slots.removed);
    let mut packet = build_packet(schedule, slots, grown);
    packet.note_modes = next_mirror
        .slots
        .iter()
        .map(|(&id, slot)| (slot.slot, note_mode(state, id, &slot.device)))
        .collect();

    Ok(Planned {
        packet: Box::new(packet),
        mirror: next_mirror,
        layout,
        meters,
        length_samples,
        latency_samples,
        removed,
        stream_regions,
    })
}
