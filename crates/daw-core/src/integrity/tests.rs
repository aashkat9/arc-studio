use super::devices::check_external_device;
use super::devices::check_stock_device;
use super::media::MAX_NEXT_ID;
use super::media::MAX_SAMPLES;
use super::scope::Scope;
use super::scope::Selection;
use daw_model::{
    Asset, DeviceInstance, GainParams, Group, GroupId, LayoutItem, MidiController, MidiNote,
    MidiPart, MixerChannel, NoteId, ParametricEqParams, PartNumber, Placement, SendEdge,
    SidechainEdge, SidechainSource, SubTrack, SubTrackId, Tick, TickRange, Track,
};

use super::*;
use daw_model::{
    AssetId, AudioClip, Chain, ChainId, Clip, ClipId, Container, DRUM_MAX_LAYERS, DeviceCategory,
    DeviceId, DeviceKind, DeviceTarget, EditCommand, ExternalDevice, MAX_TICK, MidiClip,
    OutputTarget, PlacementId, StockDevice, TrackId, TrackKind,
};
use imbl::OrdMap;

/// Wraps the instrument of `track` in a container with a second chain, and puts an effect
/// container, nested in its first chain, after the instrument.
fn add_containers(state: &mut ProjectState, track: TrackId) {
    let synth = state.tracks[&track].device_chain[0];
    let wrap = EditCommand::DeviceWrap {
        devices: vec![synth],
        name: None,
    };
    let container = DeviceId::new(run(state, wrap));
    let second = EditCommand::ChainAdd {
        container,
        name: None,
        part: None,
        device: None,
    };
    run(state, second);
    let first = instrument_chains(state)[0];
    let nested = EditCommand::ContainerAdd {
        target: DeviceTarget::Chain(first),
        index: None,
        name: None,
    };
    run(state, nested);
    let effects = effect_chain(state);
    let gain = EditCommand::DeviceInsert {
        target: DeviceTarget::Chain(effects),
        index: None,
        name: None,
        device: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
    };
    run(state, gain);
}

/// Turns a device into a third-party one of the same category, which a sidechain can go into.
fn make_plugin(state: &mut ProjectState, id: DeviceId) {
    let device = state.devices.get_mut(&id).unwrap();
    let category = device.category();
    device.kind = DeviceKind::External(super::sidechain::tests::plugin(category));
}

fn run(state: &mut ProjectState, command: EditCommand) -> u64 {
    let applied = crate::edit::execute(state, command, None, None).unwrap();
    applied.created.unwrap()
}

/// The device that holds the chains of the instrument container, or of the effect container.
fn container_id(state: &ProjectState, category: DeviceCategory) -> DeviceId {
    *state
        .devices
        .iter()
        .find(|(_, device)| {
            matches!(device.kind, DeviceKind::Container(_)) && device.category() == category
        })
        .unwrap()
        .0
}

fn container(state: &mut ProjectState, category: DeviceCategory) -> &mut Container {
    let id = container_id(state, category);
    let DeviceKind::Container(container) = &mut state.devices.get_mut(&id).unwrap().kind else {
        unreachable!();
    };
    container
}

fn instrument_chains(state: &mut ProjectState) -> Vec<ChainId> {
    container(state, DeviceCategory::Generator).chains.clone()
}

fn effect_chain(state: &mut ProjectState) -> ChainId {
    container(state, DeviceCategory::Effect).chains[0]
}

fn chain_mut(state: &mut ProjectState, id: ChainId) -> &mut Chain {
    state.chains.get_mut(&id).unwrap()
}

/// Five tracks (the fourth feeds the fifth, a bus), two assets, three clips, eight
/// placements, devices on tracks and the master, an instrument container and a nested effect
/// container on the instrument track, a send and a sidechain. It passes the full check.
fn base_project() -> ProjectState {
    let mut state = ProjectState::new(48_000, 120.0).unwrap();
    let mut assets = Vec::new();
    for _ in 0..2 {
        let id = AssetId::new(state.allocate_id());
        state.assets.insert(
            id,
            Asset {
                path: format!("audio/{id}.wav"),
                sample_rate: 48_000,
                channels: 2,
                frames: 1_000,
                sha256: "0".repeat(64),
            },
        );
        assets.push(id);
    }
    let mut clips = Vec::new();
    for asset in [assets[0], assets[0], assets[1]] {
        let id = ClipId::new(state.allocate_id());
        state.clips.insert(
            id,
            Clip::Audio(AudioClip {
                asset,
                source_start: 0,
                source_length: 500,
                gain_db: 0.0,
            }),
        );
        clips.push(id);
    }
    let midi = ClipId::new(state.allocate_id());
    let note = NoteId::new(state.allocate_id());
    let point = |tick| MidiController {
        tick: Tick(tick),
        channel: 0,
        controller: 64,
        value: 127,
    };
    state.clips.insert(
        midi,
        Clip::Midi(MidiClip {
            grown_from: None,
            length: Tick(3_840),
            parts: OrdMap::unit(
                PartNumber::FIRST,
                MidiPart {
                    notes: OrdMap::unit(
                        note,
                        MidiNote {
                            start: Tick(0),
                            length: Tick(480),
                            pitch: 60,
                            velocity: 100,
                            channel: 0,
                        },
                    ),
                    controllers: vec![point(0), point(960)],
                },
            ),
        }),
    );
    clips.push(midi);
    let mut tracks = Vec::new();
    for index in 0..5 {
        let id = TrackId::new(state.allocate_id());
        state
            .tracks
            .insert(id, Track::new(format!("T{index}"), OutputTarget::Parent));
        state.layout.push(LayoutItem::Track(id));
        tracks.push(id);
    }
    // The fourth track holds the MIDI placements.
    state.tracks.get_mut(&tracks[3]).unwrap().kind = TrackKind::Instrument;
    state.tracks.get_mut(&tracks[3]).unwrap().output = OutputTarget::Bus(tracks[4]);
    // Two sub-tracks on the first track, one on the second.
    let rows: Vec<SubTrackId> = [0, 0, 1]
        .into_iter()
        .map(|track: usize| {
            let id = SubTrackId::new(state.allocate_id());
            let row = SubTrack {
                name: id.to_string(),
                mute: false,
                solo: false,
                gain_db: 0.0,
            };
            state.sub_tracks.insert(id, row);
            state
                .tracks
                .get_mut(&tracks[track])
                .unwrap()
                .sub_tracks
                .push(id);
            id
        })
        .collect();
    for index in 0..8_u64 {
        let id = PlacementId::new(state.allocate_id());
        state.placements.insert(
            id,
            Placement {
                clip: clips[index as usize % 4],
                track: tracks[index as usize % 4],
                // The last two of the first two tracks are on a sub-track.
                sub_track: match index {
                    4 => Some(rows[0]),
                    5 => Some(rows[2]),
                    _ => None,
                },
                range: TickRange {
                    start: Tick(index * 1_000),
                    end: Tick(index * 1_000 + 500),
                },
                source_offset_samples: 0,
                source_offset_ticks: 0,
            },
        );
    }
    let kinds = [
        StockDevice::Gain(GainParams::default()),
        StockDevice::ParametricEq(ParametricEqParams::default()),
        StockDevice::Gain(GainParams::default()),
        StockDevice::ParametricEq(ParametricEqParams::default()),
    ];
    for (index, kind) in kinds.into_iter().enumerate() {
        let id = DeviceId::new(state.allocate_id());
        state.devices.insert(
            id,
            DeviceInstance {
                id,
                name: format!("D{index}"),
                bypassed: false,
                kind: DeviceKind::Stock(kind),
            },
        );
        match index {
            3 => state.master.device_chain.push(id),
            _ => state
                .tracks
                .get_mut(&tracks[index])
                .unwrap()
                .device_chain
                .push(id),
        }
    }
    for kind in [
        StockDevice::Synth(Default::default()),
        StockDevice::Gain(GainParams::default()),
    ] {
        let id = DeviceId::new(state.allocate_id());
        state.devices.insert(
            id,
            DeviceInstance {
                id,
                name: "Keys".to_owned(),
                bypassed: false,
                kind: DeviceKind::Stock(kind),
            },
        );
        state
            .tracks
            .get_mut(&tracks[3])
            .unwrap()
            .device_chain
            .push(id);
    }
    add_containers(&mut state, tracks[3]);
    state.routing.sends.push(SendEdge {
        from: MixerChannel::Track(tracks[1]),
        to_bus: tracks[4],
        gain_db: -6.0,
        pre_fader: false,
    });
    let sidechain_target = *state.devices.keys().nth(1).unwrap();
    make_plugin(&mut state, sidechain_target);
    state.routing.sidechains.push(SidechainEdge {
        from: SidechainSource::Track(tracks[2]),
        pre_fader: true,
        to_device: sidechain_target,
        port: 0,
    });
    add_groups(&mut state, &tracks);
    check(&state).unwrap();
    state
}

/// The first two tracks in a group with an effect and a send, and the third in one that
/// outputs to the fifth track.
fn add_groups(state: &mut ProjectState, tracks: &[TrackId]) {
    let [first, second] = [(); 2].map(|()| GroupId::new(state.allocate_id()));
    let effect = DeviceId::new(state.allocate_id());
    let kind = DeviceKind::Stock(StockDevice::Gain(GainParams::default()));
    state.devices.insert(
        effect,
        DeviceInstance {
            id: effect,
            name: "Glue".to_owned(),
            bypassed: false,
            kind,
        },
    );
    let mut group = Group::new("Group 1".to_owned());
    group.tracks = tracks[0..2].to_vec();
    group.device_chain.push(effect);
    state.groups.insert(first, group);
    let mut group = Group::new("Group 2".to_owned());
    group.tracks = vec![tracks[2]];
    group.output = OutputTarget::Bus(tracks[4]);
    state.groups.insert(second, group);
    state.layout = vec![LayoutItem::Group(first), LayoutItem::Group(second)];
    let loose = tracks[3..].iter().map(|track| LayoutItem::Track(*track));
    state.layout.extend(loose);
    state.routing.sends.push(SendEdge {
        from: MixerChannel::Group(first),
        to_bus: tracks[4],
        gain_db: -9.0,
        pre_fader: true,
    });
}

/// Takes `id` out of wherever the layout or a group lists it.
fn unlist(state: &mut ProjectState, id: TrackId) {
    state.layout.retain(|item| *item != LayoutItem::Track(id));
    for (_, group) in state.groups.iter_mut() {
        group.tracks.retain(|track| *track != id);
    }
}

/// Changes a group by hand, or runs a group command on a sound project.
fn mutate_groups(state: &mut ProjectState, rng: &mut Rng) {
    let (Some(group), Some(track)) = (rng.key(&state.groups), rng.key(&state.tracks)) else {
        return;
    };
    let bus = match rng.below(3) {
        0 => OutputTarget::Parent,
        1 => OutputTarget::Bus(TrackId::new(9_999)),
        _ => OutputTarget::Bus(track),
    };
    match rng.below(10) {
        0 => state.groups.get_mut(&group).unwrap().output = bus,
        1 => state.groups.get_mut(&group).unwrap().gain_db = rng.float(),
        2 => state.groups.get_mut(&group).unwrap().tracks.push(track),
        3 => state.groups.get_mut(&group).unwrap().tracks.clear(),
        4 => {
            state.groups.remove(&group);
        }
        5 => state.layout.push(LayoutItem::Group(group)),
        6 => state.routing.sends.push(SendEdge {
            from: MixerChannel::Group(group),
            to_bus: track,
            gain_db: 0.0,
            pre_fader: false,
        }),
        7 => {
            let chain = &mut state.groups.get_mut(&group).unwrap().device_chain;
            chain.pop();
        }
        _ => {
            if check(state).is_err() {
                return;
            }
            let command = match rng.below(4) {
                0 => EditCommand::GroupRemove { group },
                1 => EditCommand::GroupAdd {
                    name: None,
                    tracks: vec![track],
                },
                2 => EditCommand::TrackRemove { track },
                _ => EditCommand::TrackMove {
                    track,
                    index: rng.below(2),
                    group: (rng.below(2) == 0).then_some(group),
                },
            };
            let mut edited = state.clone();
            if crate::edit::execute(&mut edited, command, None, None).is_ok() {
                *state = edited;
            }
        }
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }

    fn key<K: Copy + Ord, V>(&mut self, registry: &OrdMap<K, V>) -> Option<K> {
        if registry.is_empty() {
            return None;
        }
        registry.keys().nth(self.below(registry.len())).copied()
    }

    fn float(&mut self) -> f32 {
        [0.0, -3.0, 12.0, 30.0, -200.0, f32::NAN, f32::INFINITY][self.below(7)]
    }
}

/// Removes a sidechain, or adds one that may be valid or not.
fn mutate_sidechains(state: &mut ProjectState, rng: &mut Rng) {
    if !state.routing.sidechains.is_empty() && rng.below(3) == 0 {
        let index = rng.below(state.routing.sidechains.len());
        state.routing.sidechains.remove(index);
        return;
    }
    let from = match rng.below(4) {
        0 => rng.key(&state.tracks).map(SidechainSource::Track),
        1 => rng.key(&state.groups).map(SidechainSource::Group),
        2 => rng.key(&state.chains).map(SidechainSource::Chain),
        _ => Some(SidechainSource::Chain(ChainId::new(9_999))),
    };
    let to_device = if rng.below(8) == 0 {
        Some(DeviceId::new(9_999))
    } else {
        rng.key(&state.devices)
    };
    let (Some(from), Some(to_device)) = (from, to_device) else {
        return;
    };
    let is_container = state
        .devices
        .get(&to_device)
        .is_none_or(|device| matches!(device.kind, DeviceKind::Container(_)));
    if !is_container && rng.below(4) != 0 {
        make_plugin(state, to_device);
    }
    state.routing.sidechains.push(SidechainEdge {
        from,
        pre_fader: rng.below(2) == 0,
        to_device,
        port: u32::try_from(rng.below(3)).unwrap(),
    });
}

/// One random change to the project: some keep it valid, some break one rule.
#[expect(clippy::too_many_lines, reason = "a flat menu of mutations")]
fn mutate(state: &mut ProjectState, rng: &mut Rng) {
    match rng.below(51) {
        47..=50 => mutate_groups(state, rng),
        43..=46 => mutate_rows(state, rng),
        41 | 42 => run_container_command(state, rng),
        37..=40 => mutate_containers(state, rng),
        36 => {
            if let Some(id) = rng.key(&state.tracks) {
                let track = state.tracks.get_mut(&id).unwrap();
                track.kind = match track.kind {
                    TrackKind::Audio => TrackKind::Instrument,
                    TrackKind::Instrument => TrackKind::Audio,
                };
            }
        }
        0 => {
            if let Some(id) = rng.key(&state.assets) {
                state.assets.remove(&id);
            }
        }
        1 => {
            if let Some(id) = rng.key(&state.clips) {
                state.clips.remove(&id);
            }
        }
        2 => {
            if let Some(id) = rng.key(&state.tracks) {
                state.tracks.remove(&id);
            }
        }
        3 => {
            if let Some(id) = rng.key(&state.tracks) {
                state.tracks.remove(&id);
                unlist(state, id);
            }
        }
        4 => {
            if let Some(id) = rng.key(&state.placements) {
                state.placements.remove(&id);
            }
        }
        5 => {
            if let Some(id) = rng.key(&state.devices) {
                state.devices.remove(&id);
            }
        }
        6 => {
            let target = match rng.below(4) {
                0 => OutputTarget::Parent,
                1 => OutputTarget::Bus(rng.key(&state.tracks).unwrap_or(TrackId::new(1))),
                2 => OutputTarget::Bus(TrackId::new(9_999)),
                _ => OutputTarget::Bus(rng.key(&state.tracks).unwrap_or(TrackId::new(1))),
            };
            if let Some(id) = rng.key(&state.tracks) {
                state.tracks.get_mut(&id).unwrap().output = target;
            }
        }
        7 => {
            if let Some(id) = rng.key(&state.tracks) {
                state.tracks.get_mut(&id).unwrap().gain_db = rng.float();
            }
        }
        8 => {
            if let Some(id) = rng.key(&state.tracks) {
                state.tracks.get_mut(&id).unwrap().pan = rng.float() / 30.0;
            }
        }
        9 => {
            if let Some(id) = rng.key(&state.clips)
                && let Clip::Audio(clip) = state.clips.get_mut(&id).unwrap()
            {
                clip.gain_db = rng.float();
            }
        }
        10 => state.master.gain_db = rng.float(),
        11 => match rng.below(3) {
            0 if state.layout.len() > 1 => {
                let (a, b) = (rng.below(state.layout.len()), rng.below(state.layout.len()));
                state.layout.swap(a, b);
            }
            1 => state.layout.push(LayoutItem::Track(TrackId::new(9_999))),
            _ => {
                state.layout.pop();
            }
        },
        12..=15 => mutate_chains(state, rng),
        16 => {
            if let Some(id) = rng.key(&state.devices) {
                let value = rng.float();
                match &mut state.devices.get_mut(&id).unwrap().kind {
                    DeviceKind::Stock(StockDevice::Gain(params)) => params.gain_db = value,
                    DeviceKind::Stock(StockDevice::ParametricEq(params)) => {
                        params.bands[rng.below(8)].freq_hz = value * 1_000.0;
                    }
                    DeviceKind::Stock(StockDevice::Synth(params)) => params.cutoff_hz = value,
                    DeviceKind::Stock(StockDevice::DrumKit(kit)) => kit.pads.clear(),
                    DeviceKind::External(_) | DeviceKind::Container(_) => {}
                }
            }
        }
        17 => {
            if let Some(id) = rng.key(&state.devices) {
                state.devices.get_mut(&id).unwrap().id = DeviceId::new(9_999);
            }
        }
        18 => {
            let (from, to) = (rng.key(&state.tracks), rng.key(&state.tracks));
            let to = if rng.below(4) == 0 {
                Some(TrackId::new(9_999))
            } else {
                to
            };
            if let (Some(from_track), Some(to_bus)) = (from, to) {
                state.routing.sends.push(SendEdge {
                    from: MixerChannel::Track(from_track),
                    to_bus,
                    gain_db: -3.0,
                    pre_fader: rng.below(2) == 0,
                });
            }
        }
        19 => {
            if !state.routing.sends.is_empty() {
                let index = rng.below(state.routing.sends.len());
                state.routing.sends.remove(index);
            }
        }
        20 => mutate_sidechains(state, rng),
        21 => {
            if !state.routing.sends.is_empty() {
                let index = rng.below(state.routing.sends.len());
                state.routing.sends[index].gain_db = rng.float();
            }
        }
        22 => {
            if let Some(id) = rng.key(&state.placements) {
                let placement = state.placements.get_mut(&id).unwrap();
                match rng.below(4) {
                    0 => placement.range.end = placement.range.start,
                    1 => placement.clip = daw_model::ClipId::new(9_999),
                    2 => placement.track = TrackId::new(9_999),
                    _ => {
                        let length = placement.range.length();
                        placement.range.start = Tick(placement.range.start.0 + 77);
                        placement.range.end = Tick(placement.range.start.0 + length);
                    }
                }
            }
        }
        23 => {
            if let Some(id) = rng.key(&state.clips)
                && let Clip::Audio(clip) = state.clips.get_mut(&id).unwrap()
            {
                match rng.below(4) {
                    0 => clip.source_length = 0,
                    1 => clip.source_start = u64::MAX,
                    2 => clip.asset = AssetId::new(9_999),
                    _ => clip.source_length = 400,
                }
            }
        }
        24 => {
            if let Some(id) = rng.key(&state.assets) {
                let asset = state.assets.get_mut(&id).unwrap();
                match rng.below(3) {
                    0 => asset.frames = 0,
                    1 => asset.frames = 100,
                    _ => asset.channels = 0,
                }
            }
        }
        25 => state.next_id = 3,
        26 => state.project_sample_rate = 0,
        27 => {
            let id = TrackId::new(state.allocate_id());
            state
                .tracks
                .insert(id, Track::new("New".to_owned(), OutputTarget::Parent));
            if rng.below(5) != 0 {
                state.layout.push(LayoutItem::Track(id));
            }
        }
        28 => {
            if let (Some(clip), Some(track)) = (rng.key(&state.clips), rng.key(&state.tracks)) {
                let id = PlacementId::new(state.allocate_id());
                state.placements.insert(
                    id,
                    Placement {
                        clip,
                        track,
                        range: TickRange {
                            start: Tick(5),
                            end: Tick(50),
                        },
                        source_offset_samples: 0,
                        source_offset_ticks: 0,
                        sub_track: None,
                    },
                );
            }
        }
        29 => {
            let id = DeviceId::new(state.allocate_id());
            state.devices.insert(
                id,
                DeviceInstance {
                    id,
                    name: "New".to_owned(),
                    bypassed: false,
                    kind: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
                },
            );
            if rng.below(4) != 0
                && let Some(track) = rng.key(&state.tracks)
            {
                state.tracks.get_mut(&track).unwrap().device_chain.push(id);
            }
        }
        30 => {
            if let Some(id) = rng.key(&state.tracks) {
                state.tracks.get_mut(&id).unwrap().name.push('!');
            }
        }
        31 => {
            state.tempo_map.set(Tick(960), 90.0).unwrap();
        }
        32 => {
            if let Some(id) = rng.key(&state.devices) {
                state.devices.get_mut(&id).unwrap().bypassed ^= true;
            }
        }
        33 => {
            if let Some(id) = rng.key(&state.clips)
                && let Clip::Midi(clip) = state.clips.get_mut(&id).unwrap()
            {
                match rng.below(6) {
                    0 => clip.length = Tick(0),
                    3 => clip.length = Tick(960),
                    damage => clip.edit_part(PartNumber::FIRST, |part| match damage {
                        1 => part.controllers.reverse(),
                        2 => part.controllers.extend(part.controllers.first().copied()),
                        4 => {
                            if let Some(point) = part.controllers.first_mut() {
                                point.value = 200;
                            }
                        }
                        _ => {
                            for (_, note) in part.notes.iter_mut() {
                                note.pitch = 200;
                            }
                        }
                    }),
                }
            }
        }
        34 => {
            if let Some(id) = rng.key(&state.placements) {
                state.placements.get_mut(&id).unwrap().source_offset_ticks = u64::MAX;
            }
        }
        _ => state.master.mute ^= true,
    }
}

/// Edits, moves and breaks the chains of containers.
fn mutate_containers(state: &mut ProjectState, rng: &mut Rng) {
    let (Some(id), Some(device)) = (rng.key(&state.chains), rng.key(&state.devices)) else {
        return;
    };
    let other = rng.key(&state.chains).unwrap_or(id);
    match rng.below(9) {
        0 => chain_mut(state, id).gain_db = rng.float(),
        1 => chain_mut(state, id).pan = rng.float(),
        2 => chain_mut(state, id).mute ^= true,
        3 => {
            let part = &mut chain_mut(state, id).part;
            *part = part.map_or(Some(PartNumber::FIRST), |_| None);
        }
        4 => chain_mut(state, id).devices.push(device),
        5 => {
            chain_mut(state, id)
                .devices
                .retain(|found| *found != device);
            chain_mut(state, other).devices.push(device);
        }
        6 => {
            state.chains.remove(&id);
        }
        7 => chain_mut(state, id).devices.clear(),
        _ => {
            if let Some(DeviceKind::Container(container)) =
                state.devices.get_mut(&device).map(|found| &mut found.kind)
            {
                match rng.below(3) {
                    0 => container.chains.clear(),
                    1 => container.chains.push(id),
                    _ => container.chains.reverse(),
                }
            }
        }
    }
}

/// Moves, drops and invents rows, on tracks and on placements.
fn mutate_rows(state: &mut ProjectState, rng: &mut Rng) {
    let (Some(row), Some(track)) = (rng.key(&state.sub_tracks), rng.key(&state.tracks)) else {
        return;
    };
    match rng.below(5) {
        0 => {
            state.sub_tracks.remove(&row);
        }
        1 => state.tracks.get_mut(&track).unwrap().sub_tracks.clear(),
        2 => state.tracks.get_mut(&track).unwrap().sub_tracks.push(row),
        3 => {
            if let Some(id) = rng.key(&state.placements) {
                state.placements.get_mut(&id).unwrap().sub_track = Some(row);
            }
        }
        _ => {
            let command = EditCommand::SubTrackAdd { track, name: None };
            let mut edited = state.clone();
            if check(state).is_ok()
                && crate::edit::execute(&mut edited, command, None, None).is_ok()
            {
                *state = edited;
            }
        }
    }
}

/// Moves a device or unwraps a container the way a front end does. Commands expect a sound
/// project, and a refused one is rolled back, as the session does.
fn run_container_command(state: &mut ProjectState, rng: &mut Rng) {
    if check(state).is_err() {
        return;
    }
    let (Some(device), Some(chain)) = (rng.key(&state.devices), rng.key(&state.chains)) else {
        return;
    };
    let target = match rng.below(3) {
        0 => rng.key(&state.tracks).map(DeviceTarget::Track),
        1 => Some(DeviceTarget::Master),
        _ => Some(DeviceTarget::Chain(chain)),
    };
    let part = |rng: &mut Rng| [PartNumber::FIRST, PartNumber::FIRST.next().unwrap()][rng.below(2)];
    if let (Some(clip), Some(track)) = (rng.key(&state.clips), rng.key(&state.tracks)) {
        let track = (rng.below(2) == 0).then_some(track);
        let command = match rng.below(2) {
            0 => EditCommand::MidiPartMove {
                clip,
                from: part(rng),
                to: part(rng),
                track,
            },
            _ => EditCommand::MidiPartClear {
                clip,
                part: part(rng),
                track,
            },
        };
        let mut edited = state.clone();
        if crate::edit::execute(&mut edited, command, None, None).is_ok() {
            *state = edited;
        }
    }
    let command = match rng.below(3) {
        0 => EditCommand::ContainerUnwrap { container: device },
        _ => EditCommand::DeviceMove {
            device,
            index: rng.below(3),
            target,
        },
    };
    let mut edited = state.clone();
    if crate::edit::execute(&mut edited, command, None, None).is_ok() {
        *state = edited;
    }
}

/// Moves, duplicates, drops and invents entries in the device chains.
fn mutate_chains(state: &mut ProjectState, rng: &mut Rng) {
    let Some(device) = rng.key(&state.devices) else {
        return;
    };
    let destination = rng.key(&state.tracks);
    match rng.below(4) {
        0 => {
            for track in state.tracks.clone().keys() {
                state
                    .tracks
                    .get_mut(track)
                    .unwrap()
                    .device_chain
                    .retain(|id| *id != device);
            }
            state.master.device_chain.retain(|id| *id != device);
            match destination {
                Some(track) if rng.below(3) != 0 => {
                    state
                        .tracks
                        .get_mut(&track)
                        .unwrap()
                        .device_chain
                        .push(device);
                }
                _ => state.master.device_chain.push(device),
            }
        }
        1 => {
            if let Some(track) = destination {
                state
                    .tracks
                    .get_mut(&track)
                    .unwrap()
                    .device_chain
                    .push(device);
            }
        }
        2 => {
            for track in state.tracks.clone().keys() {
                state
                    .tracks
                    .get_mut(track)
                    .unwrap()
                    .device_chain
                    .retain(|id| *id != device);
            }
            state.master.device_chain.retain(|id| *id != device);
        }
        _ => {
            if let Some(track) = destination {
                state
                    .tracks
                    .get_mut(&track)
                    .unwrap()
                    .device_chain
                    .push(DeviceId::new(9_999));
            }
        }
    }
}

#[test]
fn checking_only_what_changed_agrees_with_checking_everything() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut before = base_project();
    let (mut valid, mut invalid) = (0, 0);

    for trial in 0..20_000 {
        let mut after = before.clone();
        for _ in 0..=rng.below(3) {
            mutate(&mut after, &mut rng);
        }

        let incremental = check_scope(&after, &Scope::of_changes(&before, &after));
        let full = check(&after);
        assert_eq!(
            incremental.is_ok(),
            full.is_ok(),
            "trial {trial}: incremental {incremental:?}, full {full:?}"
        );

        if full.is_ok() {
            valid += 1;
            before = after;
        } else {
            invalid += 1;
            before = base_project();
        }
    }

    assert!(valid > 2_000, "only {valid} trials stayed valid");
    assert!(invalid > 2_000, "only {invalid} trials were invalid");
}

#[test]
fn an_edit_that_changes_nothing_has_nothing_to_check() {
    let before = base_project();
    let after = before.clone();

    let scope = Scope::of_changes(&before, &after);

    assert!(matches!(&scope.tracks, Selection::Only(ids) if ids.is_empty()));
    assert!(matches!(&scope.devices, Selection::Only(ids) if ids.is_empty()));
    assert!(matches!(&scope.placements, Selection::Only(ids) if ids.is_empty()));
    assert!(!scope.device_chains && !scope.routing && !scope.layout);
}

#[test]
fn a_mixer_edit_looks_at_that_track_alone() {
    let before = base_project();
    let mut after = before.clone();
    let track = *after.tracks.keys().nth(2).unwrap();
    after.tracks.get_mut(&track).unwrap().gain_db = -4.0;

    let scope = Scope::of_changes(&before, &after);

    assert!(matches!(&scope.tracks, Selection::Only(ids) if ids == &[track]));
    assert!(!scope.device_chains && !scope.routing && !scope.layout);
}

/// `OrdMap` equality and diffs skip subtrees two maps share, so they treat a value as
/// equal to itself even when it holds NaN. That is harmless only while no registry value
/// can hold a non-finite number, which is what this test pins down for every float field.
#[test]
fn a_non_finite_number_in_any_registry_value_is_refused() {
    let poisoned = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
    type Poison = fn(&mut ProjectState, f32);
    let edits: [(&str, Poison); 10] = [
        ("chain gain", |state, value| {
            let id = *state.chains.keys().next().unwrap();
            chain_mut(state, id).gain_db = value;
        }),
        ("chain pan", |state, value| {
            let id = *state.chains.keys().next().unwrap();
            chain_mut(state, id).pan = value;
        }),
        ("track gain", |state, value| {
            let id = *state.tracks.keys().next().unwrap();
            state.tracks.get_mut(&id).unwrap().gain_db = value;
        }),
        ("track pan", |state, value| {
            let id = *state.tracks.keys().next().unwrap();
            state.tracks.get_mut(&id).unwrap().pan = value;
        }),
        ("clip gain", |state, value| {
            let id = *state.clips.keys().next().unwrap();
            if let Clip::Audio(clip) = state.clips.get_mut(&id).unwrap() {
                clip.gain_db = value;
            }
        }),
        ("gain device gain", |state, value| {
            edit_gain_device(state, |params| params.gain_db = value);
        }),
        ("gain device pan", |state, value| {
            edit_gain_device(state, |params| params.pan = value);
        }),
        ("eq band frequency", |state, value| {
            edit_eq_band(state, |band| band.freq_hz = value);
        }),
        ("eq band gain", |state, value| {
            edit_eq_band(state, |band| band.gain_db = value);
        }),
        ("eq band q", |state, value| {
            edit_eq_band(state, |band| band.q = value);
        }),
    ];

    for (name, edit) in edits {
        for value in poisoned {
            let before = base_project();
            let mut after = before.clone();
            edit(&mut after, value);

            assert!(check(&after).is_err(), "{name} = {value} passed the check");
            assert!(
                check_scope(&after, &Scope::of_changes(&before, &after)).is_err(),
                "{name} = {value} passed the incremental check"
            );
        }
    }
}

fn edit_gain_device(state: &mut ProjectState, edit: impl FnOnce(&mut GainParams)) {
    let id = state
        .devices
        .iter()
        .find(|(_, device)| matches!(device.kind, DeviceKind::Stock(StockDevice::Gain(_))))
        .map(|(id, _)| *id)
        .unwrap();
    if let DeviceKind::Stock(StockDevice::Gain(params)) =
        &mut state.devices.get_mut(&id).unwrap().kind
    {
        edit(params);
    }
}

fn edit_eq_band(state: &mut ProjectState, edit: impl FnOnce(&mut daw_model::EqBand)) {
    let id = state
        .devices
        .iter()
        .find(|(_, device)| matches!(device.kind, DeviceKind::Stock(StockDevice::ParametricEq(_))))
        .map(|(id, _)| *id)
        .unwrap();
    if let DeviceKind::Stock(StockDevice::ParametricEq(params)) =
        &mut state.devices.get_mut(&id).unwrap().kind
    {
        edit(&mut params.bands[0]);
    }
}

#[test]
fn a_damaged_plugin_device_is_refused() {
    let damage: [fn(&mut ExternalDevice); 11] = [
        |device| device.plugin_id.clear(),
        |device| device.state.sha256 = Some("A".repeat(64)),
        |device| device.params.get_mut(&1).unwrap().info.min = 2.0,
        |device| device.params.get_mut(&1).unwrap().info.max = f64::INFINITY,
        |device| device.params.get_mut(&1).unwrap().value = Some(f64::NAN),
        |device| device.params.get_mut(&1).unwrap().info.id = 9,
        |device| device.pinned_params = vec![2],
        |device| device.pinned_params = vec![1, 1],
        |device| device.params.get_mut(&1).unwrap().info.step = Some(0.0),
        |device| device.params.get_mut(&1).unwrap().info.step = Some(-1.0),
        |device| device.params.get_mut(&1).unwrap().info.step = Some(f64::NAN),
    ];
    for (index, damage) in damage.into_iter().enumerate() {
        let mut device = plugin_device();
        assert!(check_external_device(DeviceId::new(1), &device).is_ok());
        damage(&mut device);
        assert!(
            check_external_device(DeviceId::new(1), &device).is_err(),
            "case {index}"
        );
    }
}

fn plugin_device() -> ExternalDevice {
    let info = daw_model::PluginParamInfo {
        id: 1,
        name: "Gain".to_owned(),
        module: String::new(),
        min: 0.0,
        max: 1.0,
        default: 0.5,
        step: None,
        read_only: false,
        hidden: false,
        automatable: true,
        modulatable: false,
    };
    ExternalDevice {
        format: daw_model::PluginFormat::Clap,
        plugin_id: "test.plugin".to_owned(),
        plugin_name: "Test".to_owned(),
        vendor: String::new(),
        plugin_version: String::new(),
        category: DeviceCategory::Effect,
        bundle_hint: None,
        state: daw_model::PluginStateRef::default(),
        params: [(1_u32, daw_model::ExternalParam { info, value: None })]
            .into_iter()
            .collect(),
        pinned_params: vec![1],
        overlapping_notes: None,
    }
}

#[test]
fn removing_the_audio_of_a_pad_is_caught_by_the_incremental_check() {
    let mut before = ProjectState::new(48_000, 120.0).unwrap();
    let asset = AssetId::new(before.allocate_id());
    before.assets.insert(
        asset,
        Asset {
            path: "audio/abc_kick.wav".to_owned(),
            sample_rate: 48_000,
            channels: 1,
            frames: 1,
            sha256: "0".repeat(64),
        },
    );
    let pad = drum_pad(vec![daw_model::PadLayer {
        asset,
        file: "kick.wav".to_owned(),
        from: 1,
    }]);
    let device = DeviceId::new(before.allocate_id());
    before.devices.insert(
        device,
        DeviceInstance {
            id: device,
            name: "Drum Kit".to_owned(),
            bypassed: false,
            kind: DeviceKind::Stock(StockDevice::DrumKit(daw_model::DrumKit {
                pads: [(36, pad)].into_iter().collect(),
            })),
        },
    );
    before.master.device_chain.push(device);
    let mut after = before.clone();
    after.assets.remove(&asset);

    let error = check_changes(&before, &after).unwrap_err();

    assert!(error.to_string().contains("missing asset"), "{error}");
}

fn drum_pad(layers: Vec<daw_model::PadLayer>) -> daw_model::Pad {
    daw_model::Pad {
        name: "Kick".to_owned(),
        layers,
        gain_db: 0.0,
        pan: 0.0,
        tune_semitones: 0.0,
        choke: 0,
        start: 0.0,
        length: 1.0,
        decay_s: 0.0,
        gate: false,
    }
}

type Damage = fn(&mut ProjectState);

fn first_audio_clip(state: &mut ProjectState) -> &mut AudioClip {
    let id = *state.clips.keys().next().unwrap();
    let Some(Clip::Audio(clip)) = state.clips.get_mut(&id) else {
        panic!("the first clip is audio");
    };
    clip
}

fn first_asset(state: &mut ProjectState) -> &mut Asset {
    let id = *state.assets.keys().next().unwrap();
    state.assets.get_mut(&id).unwrap()
}

fn first_placement(state: &mut ProjectState) -> &mut Placement {
    let id = *state.placements.keys().next().unwrap();
    state.placements.get_mut(&id).unwrap()
}

fn midi_clip(state: &mut ProjectState) -> &mut MidiClip {
    let id = *state.clips.keys().nth(3).unwrap();
    let Some(Clip::Midi(clip)) = state.clips.get_mut(&id) else {
        panic!("the fourth clip is MIDI");
    };
    clip
}

fn assert_each_refused(damages: &[Damage]) {
    for (index, damage) in damages.iter().enumerate() {
        let mut state = base_project();
        damage(&mut state);
        assert!(check(&state).is_err(), "case {index}");
    }
}

fn assert_each_accepted(changes: &[Damage]) {
    for (index, change) in changes.iter().enumerate() {
        let mut state = base_project();
        change(&mut state);
        let result = check(&state);
        assert!(result.is_ok(), "case {index}: {result:?}");
    }
}

#[test]
fn damaged_sub_tracks_are_refused() {
    assert_each_refused(&[
        // Listed twice.
        |state| {
            let track = state.tracks_in_order()[0];
            let row = state.tracks[&track].sub_tracks[0];
            state.tracks.get_mut(&track).unwrap().sub_tracks.push(row);
        },
        // On no track.
        |state| {
            let track = state.tracks_in_order()[1];
            state.tracks.get_mut(&track).unwrap().sub_tracks.clear();
            let ids: Vec<PlacementId> = state.placements.keys().copied().collect();
            for id in ids {
                state.placements.get_mut(&id).unwrap().sub_track = None;
            }
        },
        // Listed but missing.
        |state| {
            let track = state.tracks_in_order()[2];
            let row = SubTrackId::new(9_999);
            state.tracks.get_mut(&track).unwrap().sub_tracks.push(row);
        },
        // A placement on a row its track does not have.
        |state| {
            let row = *state.sub_tracks.keys().next().unwrap();
            let third = state.tracks_in_order()[2];
            let placement = first_placement(state);
            (placement.track, placement.sub_track) = (third, Some(row));
        },
        // An ID that `next_id` has not passed.
        |state| {
            let row = SubTrack {
                name: "late".to_owned(),
                mute: false,
                solo: false,
                gain_db: 0.0,
            };
            let id = SubTrackId::new(state.next_id);
            state.sub_tracks.insert(id, row);
            let track = state.tracks_in_order()[2];
            state.tracks.get_mut(&track).unwrap().sub_tracks.push(id);
        },
    ]);
}

#[test]
fn damaged_media_is_refused() {
    assert_each_refused(&[
        |state| first_audio_clip(state).source_length = 0,
        |state| first_audio_clip(state).source_start = u64::MAX,
        |state| first_audio_clip(state).source_length = 1_001,
        |state| first_audio_clip(state).asset = AssetId::new(9_999),
        |state| first_asset(state).sample_rate = 0,
        |state| first_asset(state).channels = 0,
        |state| first_asset(state).frames = 0,
        |state| {
            midi_clip(state).edit_part(PartNumber::FIRST, |part| {
                part.controllers[1] = part.controllers[0];
            });
        },
        |state| {
            let second = "2".parse().unwrap();
            midi_clip(state).parts.insert(second, Default::default());
        },
        |state| {
            let clip = midi_clip(state);
            let copy = clip.part(PartNumber::FIRST).clone();
            clip.parts.insert("2".parse().unwrap(), copy);
        },
        |state| {
            let id = ClipId::new(state.allocate_id());
            let empty = daw_model::EmptyClip { length_samples: 0 };
            state.clips.insert(id, Clip::Empty(empty));
        },
        |state| {
            let first = state.tracks_in_order()[0];
            state.layout.push(LayoutItem::Track(first));
        },
    ]);
}

#[test]
fn each_limit_accepts_its_edge_and_refuses_one_past_it() {
    assert_each_accepted(&[
        |state| first_asset(state).frames = MAX_SAMPLES,
        |state| first_placement(state).source_offset_samples = MAX_SAMPLES,
        |state| first_placement(state).source_offset_ticks = MAX_TICK,
        |state| first_placement(state).range.end = Tick(MAX_TICK),
        |state| state.tempo_map.set(Tick(MAX_TICK), 90.0).unwrap(),
        |state| state.project_sample_rate = *SAMPLE_RATE_RANGE.start(),
        |state| state.project_sample_rate = *SAMPLE_RATE_RANGE.end(),
        |state| state.next_id = MAX_NEXT_ID,
    ]);
    assert_each_refused(&[
        |state| first_asset(state).frames = MAX_SAMPLES + 1,
        |state| first_placement(state).source_offset_samples = MAX_SAMPLES + 1,
        |state| first_placement(state).source_offset_ticks = MAX_TICK + 1,
        |state| first_placement(state).range.end = Tick(MAX_TICK + 1),
        |state| state.tempo_map.set(Tick(MAX_TICK + 1), 90.0).unwrap(),
        |state| state.project_sample_rate = *SAMPLE_RATE_RANGE.start() - 1,
        |state| state.project_sample_rate = *SAMPLE_RATE_RANGE.end() + 1,
        |state| state.next_id = MAX_NEXT_ID + 1,
    ]);
}

/// Checks a Drum Kit with one pad on `note`, its layers starting at `starts`.
fn check_pad(note: u8, starts: &[u8]) -> Result<(), CoreError> {
    let state = base_project();
    let asset = *state.assets.keys().next().unwrap();
    let layers = starts
        .iter()
        .map(|&from| daw_model::PadLayer {
            asset,
            file: "kick.wav".to_owned(),
            from,
        })
        .collect();
    let mut kit = daw_model::DrumKit::default();
    kit.pads.insert(note, drum_pad(layers));
    check_stock_device(&state, DeviceId::new(1), &StockDevice::DrumKit(kit))
}

#[test]
fn drum_pads_are_checked_at_their_limits() {
    let most: Vec<u8> = (1..=DRUM_MAX_LAYERS as u8).collect();
    assert!(check_pad(127, &[1, 127]).is_ok());
    assert!(check_pad(36, &most).is_ok());

    let too_many: Vec<u8> = (1..=DRUM_MAX_LAYERS as u8 + 1).collect();
    assert!(check_pad(128, &[1]).is_err());
    assert!(check_pad(36, &too_many).is_err());
    assert!(check_pad(36, &[]).is_err());
    assert!(check_pad(36, &[2]).is_err());
    assert!(check_pad(36, &[1, 90, 60]).is_err());
    assert!(check_pad(36, &[1, 60, 60]).is_err());
    assert!(check_pad(36, &[1, 128]).is_err());
}

/// The base project with the fourth track's output and the second track's send going to
/// a new bus that holds nothing else.
fn project_with_two_buses() -> (ProjectState, TrackId, TrackId) {
    let mut state = base_project();
    let output_bus = TrackId::new(state.allocate_id());
    let send_bus = TrackId::new(state.allocate_id());
    for bus in [output_bus, send_bus] {
        let track = Track::new("Bus".to_owned(), OutputTarget::Parent);
        state.tracks.insert(bus, track);
        state.layout.push(LayoutItem::Track(bus));
    }
    let fourth = state.tracks_in_order()[3];
    state.tracks.get_mut(&fourth).unwrap().output = OutputTarget::Bus(output_bus);
    state.routing.sends[0].to_bus = send_bus;
    assert!(check(&state).is_ok());
    (state, output_bus, send_bus)
}

fn remove_track(state: &mut ProjectState, id: TrackId) {
    state.tracks.remove(&id);
    unlist(state, id);
}

/// Debug builds also fail here when the incremental check misses what the full one finds.
#[test]
fn an_edit_that_breaks_what_depends_on_it_is_refused() {
    let (before, output_bus, send_bus) = project_with_two_buses();
    let refused = |after: &ProjectState| check_changes(&before, after).is_err();

    let mut after = before.clone();
    let midi = Clip::Midi(midi_clip(&mut after).clone());
    let audio_clip = *after.clips.keys().next().unwrap();
    after.clips.insert(audio_clip, midi);
    assert!(refused(&after), "a placed clip changes kind");

    let mut after = before.clone();
    remove_track(&mut after, output_bus);
    assert!(refused(&after), "a track's output is removed");

    let mut after = before.clone();
    remove_track(&mut after, send_bus);
    assert!(refused(&after), "a send's bus is removed");

    let mut after = before.clone();
    let tapped = after.routing.sidechains[0].to_device;
    after.devices.remove(&tapped);
    for id in after.tracks_in_order() {
        let track = after.tracks.get_mut(&id).unwrap();
        track.device_chain.retain(|device| *device != tapped);
    }
    assert!(refused(&after), "a sidechain's device is removed");
}

/// One case for each rule about containers.
#[test]
fn damaged_containers_are_refused() {
    assert_each_refused(&[
        // A device in two chains.
        |state| {
            let chains = instrument_chains(state);
            let synth = chain_mut(state, chains[0]).devices[0];
            chain_mut(state, chains[1]).devices = vec![synth];
        },
        // A chain in two containers.
        |state| {
            let chain = instrument_chains(state)[1];
            container(state, DeviceCategory::Effect).chains.push(chain);
        },
        // A container inside itself.
        |state| {
            let id = container_id(state, DeviceCategory::Effect);
            let chain = effect_chain(state);
            chain_mut(state, chain).devices.push(id);
        },
        // A container and its chain that nothing else reaches.
        |state| {
            let id = DeviceId::new(state.allocate_id());
            let chain = ChainId::new(state.allocate_id());
            let mut lost = Chain::new("Lost".to_owned());
            lost.devices.push(id);
            state.chains.insert(chain, lost);
            let kind = DeviceKind::Container(Container {
                category: DeviceCategory::Effect,
                chains: vec![chain],
            });
            let device = DeviceInstance {
                id,
                name: "Lost".to_owned(),
                bypassed: false,
                kind,
            };
            state.devices.insert(id, device);
        },
        // A chain in no container.
        |state| {
            let chain = ChainId::new(state.allocate_id());
            state.chains.insert(chain, Chain::new("Lost".to_owned()));
        },
        // A listed chain that does not exist.
        |state| {
            container(state, DeviceCategory::Effect)
                .chains
                .push(ChainId::new(9_999));
        },
        // Nine containers deep.
        |state| {
            let mut chain = effect_chain(state);
            for _ in 0..7 {
                let add = EditCommand::ContainerAdd {
                    target: DeviceTarget::Chain(chain),
                    index: None,
                    name: None,
                };
                let id = DeviceId::new(run(state, add));
                let DeviceKind::Container(added) = &state.devices[&id].kind else {
                    unreachable!();
                };
                chain = added.chains[0];
            }
        },
        // A container without a chain.
        |state| {
            let chain = effect_chain(state);
            container(state, DeviceCategory::Effect).chains.clear();
            let devices = state.chains.remove(&chain).unwrap().devices;
            for device in devices {
                state.devices.remove(&device);
            }
        },
        // A chain of an instrument container without an instrument.
        |state| {
            let chain = instrument_chains(state)[1];
            let devices = std::mem::take(&mut chain_mut(state, chain).devices);
            state.devices.remove(&devices[0]);
        },
        // An instrument in an effect container.
        |state| {
            let second = instrument_chains(state)[1];
            let synth = chain_mut(state, second).devices[0];
            let effects = effect_chain(state);
            chain_mut(state, effects).devices.push(synth);
            chain_mut(state, second).devices.clear();
        },
        // A missing part, and a part where there is none.
        |state| {
            let chain = instrument_chains(state)[0];
            chain_mut(state, chain).part = None;
        },
        |state| {
            let chain = effect_chain(state);
            chain_mut(state, chain).part = Some(PartNumber::FIRST);
        },
        // Mixer values out of range.
        |state| {
            let chain = effect_chain(state);
            chain_mut(state, chain).gain_db = 25.0;
        },
        |state| {
            let chain = effect_chain(state);
            chain_mut(state, chain).pan = -2.0;
        },
        // A chain ID that next_id has not passed.
        |state| {
            let chain = effect_chain(state);
            let moved = state.chains.remove(&chain).unwrap();
            let ahead = ChainId::new(state.next_id);
            state.chains.insert(ahead, moved);
            container(state, DeviceCategory::Effect).chains = vec![ahead];
        },
    ]);
}

#[test]
fn damaged_groups_are_refused() {
    assert_each_refused(&[
        // A track in two groups.
        |state| {
            let track = state.tracks_in_order()[0];
            let other = *state.groups.keys().nth(1).unwrap();
            state.groups.get_mut(&other).unwrap().tracks.push(track);
        },
        // A track in a group and at the top level.
        |state| {
            let track = state.tracks_in_order()[0];
            state.layout.push(LayoutItem::Track(track));
        },
        // A group listed twice, not listed, and listed but missing.
        |state| {
            let first = state.layout[0];
            state.layout.push(first);
        },
        |state| {
            state.layout.remove(0);
        },
        |state| {
            state.layout.push(LayoutItem::Group(GroupId::new(9_999)));
        },
        // An output to a missing bus, and to an instrument track.
        |state| first_group(state).output = OutputTarget::Bus(TrackId::new(9_999)),
        |state| {
            let keys = state.tracks_in_order()[3];
            first_group(state).output = OutputTarget::Bus(keys);
        },
        // A send from a missing group.
        |state| state.routing.sends[1].from = MixerChannel::Group(GroupId::new(9_999)),
        // Loops through membership.
        |state| {
            let member = first_group(state).tracks[0];
            first_group(state).output = OutputTarget::Bus(member);
        },
        |state| first_group(state).gain_db = 30.0,
        |state| first_group(state).pan = 2.0,
        // An instrument on a group.
        |state| {
            let effect = first_group(state).device_chain[0];
            let synth = StockDevice::Synth(Default::default());
            state.devices.get_mut(&effect).unwrap().kind = DeviceKind::Stock(synth);
        },
        // An ID that `next_id` has not passed.
        |state| {
            let id = GroupId::new(state.next_id);
            state.groups.insert(id, Group::new("late".to_owned()));
            state.layout.push(LayoutItem::Group(id));
        },
    ]);
}

fn first_group(state: &mut ProjectState) -> &mut Group {
    let id = *state.groups.keys().next().unwrap();
    state.groups.get_mut(&id).unwrap()
}
