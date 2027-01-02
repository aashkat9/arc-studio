//! Applies one [`EditCommand`] to a [`ProjectState`]. This is pure state mutation: file work
//! for imports happens in the session first. A command that fails may leave the state
//! half-edited, so callers must discard the state on error (the session does).

mod clip;
mod container;
mod device;
mod drum;
mod group;
mod midi;
mod placement;
mod recording;
mod sub_track;
mod track;

pub(crate) use drum::{drum_kit_mut, new_layer_start};
pub(crate) use recording::{RecordedTake, add_recording};

use crate::error::{CoreError, EntityKind};
use crate::media::import::ImportedAsset;
use clip::audio_clip_mut;
use clip::import_clip;
use clip::remove_clip;
use clip::set_clip_trim;
use container::add_chain;
use container::add_container;
use container::chain_entry;
use container::move_chain;
use container::remove_chain;
use container::set_chain_mixer;
use container::set_chain_part;
use container::unwrap_container;
use container::wrap_devices;
use daw_model::{
    ChainId, DeviceCategory, DeviceId, DeviceKind, DeviceTarget, EditCommand, GAIN_DB_RANGE,
    LayoutItem, MidiClip, MidiController, MidiNote, OutputTarget, ParamError, ParamId,
    PluginParamInfo, ProjectState, StockDevice, TimeSignature, Track, TrackId, TrackKind,
    set_param,
};
use device::device_mut;
use device::external_mut;
use device::insert_device;
use device::load_state;
use device::move_device;
use device::pin_param;
use device::register_param;
use device::remove_device;
use device::replace_generator;
use drum::add_layer;
use drum::layered_pad;
use drum::set_pad;
use drum::split_layers;
use drum::swap_pads;
use group::add_group;
use group::group_mut;
use group::move_group;
use group::remove_group;
use group::set_group_mixer;
use group::set_group_output;
use midi::add_midi_clip;
use midi::add_note;
use midi::clear_part;
use midi::import_midi;
use midi::midi_clip_mut;
use midi::move_part;
use midi::note_ref;
use midi::remove_controller;
use midi::set_controller;
use placement::add_empty_placement;
use placement::add_placement;
use placement::duplicate_placement;
use placement::move_placement;
use placement::resize_placement;
use placement::split_placements;
use sub_track::add_sub_track;
use sub_track::move_sub_track;
use sub_track::remove_sub_track;
use sub_track::set_sub_track_mixer;
use sub_track::sub_track_mut;
use track::add_send;
use track::move_track;
use track::remove_send;
use track::remove_sidechain;
use track::remove_track;
use track::set_send;
use track::set_sidechain;
use track::set_track_mixer;

/// The highest MIDI note.
pub(crate) const MAX_NOTE: u8 = 127;

/// What a command created, if anything. The CLI prints it and batch scripts can bind it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Applied {
    /// The ID of what the command made, if it made something.
    pub created: Option<u64>,
}

impl Applied {
    fn created(id: u64) -> Self {
        Self { created: Some(id) }
    }
}

pub(crate) fn execute(
    state: &mut ProjectState,
    command: EditCommand,
    imported: Option<ImportedAsset>,
    new_param: Option<PluginParamInfo>,
) -> Result<Applied, CoreError> {
    let applied = run(state, command, imported, new_param)?;
    name_chains_after_instruments(state);
    Ok(applied)
}

/// The instrument a chain holds, when it holds one.
fn instrument_of(state: &ProjectState, chain: ChainId) -> Option<DeviceId> {
    let devices = &state.chains.get(&chain)?.devices;
    devices.iter().copied().find(|id| {
        state
            .devices
            .get(id)
            .is_some_and(|device| device.category() == DeviceCategory::Generator)
    })
}

/// An instrument has one name: the chain that holds it is called what it is called.
pub(crate) fn name_chains_after_instruments(state: &mut ProjectState) {
    let stale: Vec<(ChainId, String)> = state
        .chains
        .iter()
        .filter_map(|(id, chain)| {
            let name = &state.devices.get(&instrument_of(state, *id)?)?.name;
            (chain.name != *name).then(|| (*id, name.clone()))
        })
        .collect();
    for (id, name) in stale {
        if let Some(chain) = state.chains.get_mut(&id) {
            chain.name = name;
        }
    }
}

/// Settles a project saved while an instrument and its chain could be named apart: a name
/// given to the chain moves to an instrument still called by its default, and otherwise the
/// instrument's name wins.
pub(crate) fn settle_instrument_names(state: &mut ProjectState) {
    let chains: Vec<ChainId> = state.chains.keys().copied().collect();
    for id in chains {
        let Some(instrument) = instrument_of(state, id) else {
            continue;
        };
        let chain_name = state.chains[&id].name.clone();
        if let Some(device) = state.devices.get_mut(&instrument)
            && device.name == device.kind.default_name()
        {
            device.name = chain_name;
        }
    }
    name_chains_after_instruments(state);
}

#[expect(
    clippy::too_many_lines,
    reason = "one short arm per command; an exhaustive match the compiler checks"
)]
fn run(
    state: &mut ProjectState,
    command: EditCommand,
    imported: Option<ImportedAsset>,
    new_param: Option<PluginParamInfo>,
) -> Result<Applied, CoreError> {
    match command {
        EditCommand::SetTempo { tick, bpm } => {
            state.tempo_map.set(tick, bpm)?;
        }
        EditCommand::SetTimeSignature {
            tick,
            numerator,
            denominator,
        } => {
            let signature = TimeSignature::new(numerator, denominator)?;
            state.time_signatures.set(tick, signature);
        }

        EditCommand::TrackAdd { name, output, kind } => {
            let name = non_empty(name)?;
            let id = TrackId::new(state.allocate_id());
            let track = Track {
                kind,
                ..Track::new(name, output)
            };
            state.tracks.insert(id, track);
            state.layout.push(LayoutItem::Track(id));
            if kind == TrackKind::Instrument {
                let generator = StockDevice::generators().swap_remove(0);
                let generator = DeviceKind::Stock(generator);
                insert_device(state, DeviceTarget::Track(id), None, None, generator)?;
            }
            return Ok(Applied::created(id.get()));
        }
        EditCommand::TrackRemove { track } => remove_track(state, track)?,
        EditCommand::TrackRename { track, name } => {
            let name = non_empty(name)?;
            track_mut(state, track)?.name = name;
        }
        EditCommand::TrackMove {
            track,
            index,
            group,
        } => move_track(state, track, index, group)?,
        EditCommand::TrackSetMixer {
            track,
            gain_db,
            pan,
            mute,
            solo,
        } => set_track_mixer(track_mut(state, track)?, gain_db, pan, mute, solo)?,
        EditCommand::TrackSetOutput { track, output } => {
            if let OutputTarget::Bus(bus) = output {
                track_mut(state, bus)?;
            }
            track_mut(state, track)?.output = output;
        }
        EditCommand::TrackSetInput { track, input } => track_mut(state, track)?.input = input,
        EditCommand::TrackSetMonitor { track, mode } => track_mut(state, track)?.monitor = mode,
        EditCommand::SubTrackAdd { track, name } => return add_sub_track(state, track, name),
        EditCommand::SubTrackRemove { sub_track } => remove_sub_track(state, sub_track)?,
        EditCommand::SubTrackMove { sub_track, index } => {
            move_sub_track(state, sub_track, index)?;
        }
        EditCommand::SubTrackRename { sub_track, name } => {
            let name = non_empty(name)?;
            sub_track_mut(state, sub_track)?.name = name;
        }
        EditCommand::SubTrackSetMixer {
            sub_track,
            gain_db,
            mute,
            solo,
        } => set_sub_track_mixer(state, sub_track, gain_db, mute, solo)?,
        EditCommand::GroupAdd { name, tracks } => return add_group(state, name, &tracks),
        EditCommand::GroupRemove { group } => remove_group(state, group)?,
        EditCommand::GroupMove { group, index } => move_group(state, group, index)?,
        EditCommand::GroupRename { group, name } => {
            let name = non_empty(name)?;
            group_mut(state, group)?.name = name;
        }
        EditCommand::GroupSetMixer {
            group,
            gain_db,
            pan,
            mute,
            solo,
        } => set_group_mixer(group_mut(state, group)?, gain_db, pan, mute, solo)?,
        EditCommand::GroupSetOutput { group, output } => set_group_output(state, group, output)?,
        EditCommand::MasterSetMixer { gain_db, mute } => {
            if let Some(value) = gain_db {
                state.master.gain_db = clamp("gain_db", value, GAIN_DB_RANGE)?;
            }
            if let Some(value) = mute {
                state.master.mute = value;
            }
        }

        EditCommand::ClipImport { .. } => return import_clip(state, imported),
        EditCommand::DrumPadSet {
            device,
            note,
            path,
            name,
        } => set_pad(state, device, note, &path, name, imported)?,
        EditCommand::DrumLayerAdd {
            device,
            note,
            path,
            from,
        } => add_layer(state, device, note, &path, from, imported)?,
        EditCommand::DrumLayerRemove {
            device,
            note,
            layer,
        } => {
            let pad = layered_pad(state, device, note, layer)?;
            if pad.layers.len() == 1 {
                return Err(CoreError::LastLayer(note));
            }
            pad.layers.remove(layer);
            // The softest layer always starts at 1.
            pad.layers[0].from = 1;
        }
        EditCommand::DrumLayerMove {
            device,
            note,
            layer,
            to,
        } => {
            layered_pad(state, device, note, to)?;
            let layers = &mut layered_pad(state, device, note, layer)?.layers;
            let (first, second) = (layers[layer].from, layers[to].from);
            layers.swap(layer, to);
            layers[layer].from = first;
            layers[to].from = second;
        }
        EditCommand::DrumLayerSplit {
            device,
            note,
            layer,
            from,
        } => split_layers(layered_pad(state, device, note, layer)?, layer, from),
        EditCommand::DrumPadSwap { device, from, to } => swap_pads(state, device, from, to)?,
        EditCommand::DrumPadClear { device, note } => {
            if drum_kit_mut(state, device)?.pads.remove(&note).is_none() {
                return Err(ParamError::EmptyPad(note).into());
            }
        }
        EditCommand::ClipSetTrim {
            clip,
            source_start,
            source_length,
        } => set_clip_trim(state, clip, source_start, source_length)?,
        EditCommand::ClipSetGain { clip, gain_db } => {
            audio_clip_mut(state, clip)?.gain_db = clamp("gain_db", gain_db, GAIN_DB_RANGE)?;
        }
        EditCommand::ClipRemove { clip } => remove_clip(state, clip)?,

        EditCommand::MidiClipAdd { length } => return add_midi_clip(state, length),
        EditCommand::MidiImport { path, part } => return import_midi(state, &path, part),
        EditCommand::MidiClipSetLength { clip, length } => {
            MidiClip::check_length(length)?;
            let midi = midi_clip_mut(state, clip)?;
            midi.length = length;
            midi.grown_from = None;
        }
        EditCommand::MidiClipFit { clip, length } => {
            MidiClip::check_length(length)?;
            let midi = midi_clip_mut(state, clip)?;
            let set_by_hand = midi.grown_from.unwrap_or(midi.length);
            midi.grown_from = (length > set_by_hand).then_some(set_by_hand);
            midi.length = length;
        }
        EditCommand::MidiNoteAdd {
            clip,
            part,
            start,
            length,
            pitch,
            velocity,
            channel,
        } => {
            let note = MidiNote {
                start,
                length,
                pitch,
                velocity,
                channel,
            };
            return add_note(state, clip, part, note);
        }
        EditCommand::MidiNoteSet {
            clip,
            note,
            part,
            start,
            length,
            pitch,
            velocity,
            channel,
        } => {
            // Checked as a whole before it is written, because a note drag is a live edit.
            let (from, mut changed) = note_ref(state, clip, note)?;
            changed.start = start.unwrap_or(changed.start);
            changed.length = length.unwrap_or(changed.length);
            changed.pitch = pitch.unwrap_or(changed.pitch);
            changed.velocity = velocity.unwrap_or(changed.velocity);
            changed.channel = channel.unwrap_or(changed.channel);
            changed.check()?;
            let to = part.unwrap_or(from);
            let midi = midi_clip_mut(state, clip)?;
            if to != from {
                midi.edit_part(from, |part| {
                    part.notes.remove(&note);
                });
            }
            midi.edit_part(to, |part| {
                part.notes.insert(note, changed);
            });
        }
        EditCommand::MidiNoteRemove { clip, note } => {
            let (part, _) = note_ref(state, clip, note)?;
            midi_clip_mut(state, clip)?.edit_part(part, |part| {
                part.notes.remove(&note);
            });
        }
        EditCommand::MidiControllerSet {
            clip,
            part,
            tick,
            channel,
            controller,
            value,
        } => {
            let point = MidiController {
                tick,
                channel,
                controller,
                value,
            };
            set_controller(state, clip, part, point)?;
        }
        EditCommand::MidiControllerRemove {
            clip,
            part,
            tick,
            channel,
            controller,
        } => remove_controller(state, clip, part, (tick, channel, controller))?,
        EditCommand::MidiPartMove {
            clip,
            from,
            to,
            track,
        } => return move_part(state, clip, from, to, track),
        EditCommand::MidiPartClear { clip, part, track } => {
            return clear_part(state, clip, part, track);
        }

        EditCommand::PlacementAdd {
            clip,
            track,
            start,
            end,
            sub_track,
        } => return add_placement(state, clip, (track, sub_track), start, end),
        EditCommand::PlacementMove {
            placement,
            start,
            track,
            sub_track,
        } => move_placement(state, placement, start, track, sub_track)?,
        EditCommand::PlacementRemove { placement } => {
            state
                .placements
                .remove(&placement)
                .ok_or_else(|| CoreError::not_found(EntityKind::Placement, placement.get()))?;
        }
        EditCommand::PlacementResize {
            placement,
            start,
            end,
        } => resize_placement(state, placement, start, end)?,
        EditCommand::PlacementSplit { placements, at } => {
            return split_placements(state, &placements, at);
        }
        EditCommand::PlacementDuplicate {
            placement,
            track,
            start,
            sub_track,
        } => return duplicate_placement(state, placement, (track, sub_track), start),
        EditCommand::PlacementAddEmpty {
            track,
            start,
            end,
            sub_track,
        } => return add_empty_placement(state, (track, sub_track), start, end),

        EditCommand::DeviceInsert {
            target,
            index,
            name,
            device,
        } => return insert_device(state, target, index, name, device),
        EditCommand::GeneratorReplace { target, device } => {
            return replace_generator(state, target, device);
        }
        EditCommand::DeviceRemove { device } => remove_device(state, device)?,
        EditCommand::DeviceMove {
            device,
            index,
            target,
        } => move_device(state, device, index, target)?,
        EditCommand::DeviceSetBypass { device, bypassed } => {
            device_mut(state, device)?.bypassed = bypassed;
        }
        EditCommand::DeviceSetOverlappingNotes { device, allowed } => {
            external_mut(state, device)?.overlapping_notes = allowed;
        }
        EditCommand::DeviceRename { device, name } => {
            let name = non_empty(name)?;
            device_mut(state, device)?.name = name;
        }
        EditCommand::SetDeviceParam {
            device,
            param,
            value,
        } => match &mut device_mut(state, device)?.kind {
            DeviceKind::Stock(stock) => {
                set_param(stock, param, value)?;
            }
            DeviceKind::Container(_) => return Err(ParamError::WrongDevice(param).into()),
            DeviceKind::External(external) => {
                let ParamId::Plugin(id) = param else {
                    return Err(ParamError::WrongDevice(param).into());
                };
                register_param(external, id, new_param)?;
                external.set_param(id, value)?;
            }
        },
        EditCommand::DeviceLoadState { device, sha256 } => {
            load_state(external_mut(state, device)?, sha256);
        }
        EditCommand::DevicePinParam { device, param } => {
            pin_param(external_mut(state, device)?, param, new_param)?;
        }
        EditCommand::DeviceUnpinParam { device, param } => {
            let external = external_mut(state, device)?;
            external
                .pinned_params
                .retain(|id| ParamId::Plugin(*id) != param);
        }

        EditCommand::ContainerAdd {
            target,
            index,
            name,
        } => return add_container(state, target, index, name),
        EditCommand::DeviceWrap { devices, name } => return wrap_devices(state, &devices, name),
        EditCommand::ContainerUnwrap { container } => unwrap_container(state, container)?,
        EditCommand::ChainAdd {
            container,
            name,
            part,
            device,
        } => return add_chain(state, container, name, part, device),
        EditCommand::ChainRemove { chain } => remove_chain(state, chain)?,
        EditCommand::ChainMove { chain, index } => move_chain(state, chain, index)?,
        EditCommand::ChainRename { chain, name } => {
            let name = non_empty(name)?;
            chain_entry(state, chain)?.name.clone_from(&name);
            if let Some(instrument) = instrument_of(state, chain) {
                device_mut(state, instrument)?.name = name;
            }
        }
        EditCommand::ChainSetMixer {
            chain,
            gain_db,
            pan,
            mute,
            solo,
        } => set_chain_mixer(state, chain, gain_db, pan, mute, solo)?,
        EditCommand::ChainSetPart { chain, part } => set_chain_part(state, chain, part)?,

        EditCommand::RoutingAddSend {
            from,
            to_bus,
            gain_db,
            pre_fader,
        } => add_send(state, from, to_bus, gain_db, pre_fader)?,
        EditCommand::RoutingSetSend {
            from,
            to_bus,
            gain_db,
            pre_fader,
        } => set_send(state, from, to_bus, gain_db, pre_fader)?,
        EditCommand::RoutingRemoveSend { from, to_bus } => {
            remove_send(state, from, to_bus)?;
        }
        EditCommand::RoutingSetSidechain {
            to_device,
            port,
            from,
            pre_fader,
        } => set_sidechain(state, to_device, port, from, pre_fader)?,
        EditCommand::RoutingRemoveSidechain { to_device, port } => {
            remove_sidechain(state, to_device, port)?;
        }
    }
    Ok(Applied::default())
}

pub(super) fn clamp(
    field: &'static str,
    value: f32,
    (min, max): (f32, f32),
) -> Result<f32, CoreError> {
    if !value.is_finite() {
        return Err(CoreError::NotFinite { field });
    }
    Ok(value.clamp(min, max))
}

pub(super) fn track_mut(state: &mut ProjectState, id: TrackId) -> Result<&mut Track, CoreError> {
    state
        .tracks
        .get_mut(&id)
        .ok_or_else(|| CoreError::not_found(EntityKind::Track, id.get()))
}

/// Names are what the user sees in lists, so a blank one is refused. A project that already
/// holds one still opens, because only edits check.
pub(super) fn non_empty(name: String) -> Result<String, CoreError> {
    if name.trim().is_empty() {
        return Err(CoreError::EmptyName);
    }
    Ok(name)
}
