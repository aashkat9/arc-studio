use std::fmt::Display;
use std::io::{self, Write};

use daw_core::sidechain_source_name;
use daw_model::{
    Clip, DeviceCategory, DeviceId, DeviceKind, GroupId, LayoutItem, MidiClip, PartNumber,
    Placement, ProjectState, TrackId, TrackKind,
};

/// A short human-readable summary. `daw inspect --json` prints everything.
pub fn print_summary(out: &mut impl Write, state: &ProjectState) -> io::Result<()> {
    writeln!(out, "sample rate  {} Hz", state.project_sample_rate)?;
    for (tick, bpm) in state.tempo_map.points() {
        writeln!(out, "tempo        {bpm} bpm from tick {tick}")?;
    }
    for (tick, signature) in state.time_signatures.points() {
        writeln!(
            out,
            "time sig     {}/{} from tick {tick}",
            signature.numerator, signature.denominator
        )?;
    }

    writeln!(out, "tracks       {}", state.tracks.len())?;
    for item in &state.layout {
        match item {
            LayoutItem::Track(id) => print_track(out, state, "  ", *id)?,
            LayoutItem::Group(id) => print_group(out, state, *id)?,
        }
    }
    writeln!(
        out,
        "master       {} dB{}",
        state.master.gain_db,
        flag(state.master.mute, ", muted")
    )?;
    print_chain(out, state, "    ", &state.master.device_chain)?;

    writeln!(out, "assets       {}", state.assets.len())?;
    for (id, asset) in &state.assets {
        writeln!(
            out,
            "  {id} {}  {} Hz, {} ch, {} frames",
            asset.path, asset.sample_rate, asset.channels, asset.frames
        )?;
    }
    writeln!(out, "clips        {}", state.clips.len())?;
    for (id, clip) in &state.clips {
        match clip {
            Clip::Audio(audio) => writeln!(
                out,
                "  {id} asset {}  frames {}+{}, {} dB",
                audio.asset, audio.source_start, audio.source_length, audio.gain_db
            )?,
            Clip::Midi(midi) => {
                writeln!(
                    out,
                    "  {id} midi  {} ticks, {} notes, {} controller points",
                    midi.length,
                    midi.parts
                        .values()
                        .map(|part| part.notes.len())
                        .sum::<usize>(),
                    midi.parts
                        .values()
                        .map(|part| part.controllers.len())
                        .sum::<usize>()
                )?;
                print_parts(out, midi)?;
            }
            Clip::Empty(empty) => {
                writeln!(out, "  {id} empty  {} samples", empty.length_samples)?;
            }
        }
    }
    writeln!(out, "placements   {}", state.placements.len())?;
    for (id, placement) in &state.placements {
        writeln!(
            out,
            "  {id} clip {} on track {}{}  ticks {}..{}{}{}",
            placement.clip,
            placement.track,
            row_note(placement),
            placement.range.start,
            placement.range.end,
            offset_note(placement),
            silent_note(state, placement)
        )?;
    }
    writeln!(out, "sends        {}", state.routing.sends.len())?;
    for send in &state.routing.sends {
        writeln!(
            out,
            "  {} -> track {}  {} dB{}",
            send.from,
            send.to_bus,
            send.gain_db,
            flag(send.pre_fader, ", pre-fader")
        )?;
    }
    Ok(())
}

/// A group, then its effects and its tracks below it.
fn print_group(out: &mut impl Write, state: &ProjectState, id: GroupId) -> io::Result<()> {
    let group = &state.groups[&id];
    writeln!(
        out,
        "  group {id} {:?}  {} dB, pan {}{}{}, output {}",
        group.name,
        group.gain_db,
        group.pan,
        flag(group.mute, ", muted"),
        flag(group.solo, ", solo"),
        group.output,
    )?;
    print_chain(out, state, "    ", &group.device_chain)?;
    for track in &group.tracks {
        print_track(out, state, "    ", *track)?;
    }
    Ok(())
}

fn print_track(
    out: &mut impl Write,
    state: &ProjectState,
    indent: &str,
    id: TrackId,
) -> io::Result<()> {
    let track = &state.tracks[&id];
    writeln!(
        out,
        "{indent}{id} {:?}  {} track, {} dB, pan {}{}{}, output {}",
        track.name,
        match track.kind {
            TrackKind::Audio => "audio",
            TrackKind::Instrument => "instrument",
        },
        track.gain_db,
        track.pan,
        flag(track.mute, ", muted"),
        flag(track.solo, ", solo"),
        track.output,
    )?;
    print_chain(out, state, &format!("{indent}  "), &track.device_chain)?;
    for sub_id in &track.sub_tracks {
        let sub_track = &state.sub_tracks[sub_id];
        let flags = match (sub_track.mute, sub_track.solo) {
            (false, false) => "",
            (true, false) => "  muted",
            (false, true) => "  solo",
            (true, true) => "  muted, solo",
        };
        // Said only when it is not the unity every row starts at.
        let volume = if sub_track.gain_db == 0.0 {
            String::new()
        } else {
            format!("  {} dB", sub_track.gain_db)
        };
        writeln!(
            out,
            "{indent}  sub-track {sub_id} {:?}{volume}{flags}",
            sub_track.name
        )?;
    }
    Ok(())
}

fn print_chain(
    out: &mut impl Write,
    state: &ProjectState,
    indent: &str,
    chain: &[DeviceId],
) -> io::Result<()> {
    for id in chain {
        let device = &state.devices[id];
        write!(out, "{indent}device {id} {:?}", device.name)?;
        if let DeviceKind::External(external) = &device.kind {
            write!(out, " plugin {}", external.plugin_id)?;
        }
        if let DeviceKind::External(external) = &device.kind
            && let Some(allowed) = external.overlapping_notes
        {
            let setting = if allowed { "on" } else { "off" };
            write!(out, " (overlapping notes {setting})")?;
        }
        if let DeviceKind::Container(container) = &device.kind {
            let category = match container.category {
                DeviceCategory::Generator => "instrument",
                DeviceCategory::Effect => "effect",
            };
            write!(out, " {category} container")?;
        }
        writeln!(out, "{}", flag(device.bypassed, " (bypassed)"))?;
        for edge in &state.routing.sidechains {
            if edge.to_device != *id {
                continue;
            }
            let tap = if edge.pre_fader { "pre" } else { "post" };
            writeln!(
                out,
                "{indent}  sidechain {}: {} ({}), {tap}-fader",
                edge.port,
                sidechain_source_name(state, edge.from),
                edge.from,
            )?;
        }
        let DeviceKind::Container(container) = &device.kind else {
            continue;
        };
        for chain_id in &container.chains {
            let chain = &state.chains[chain_id];
            write!(out, "{indent}  chain {chain_id} {:?}  ", chain.name)?;
            if let Some(part) = chain.part {
                write!(out, "part {part}, ")?;
            }
            writeln!(
                out,
                "{} dB, pan {}{}{}",
                chain.gain_db,
                chain.pan,
                flag(chain.mute, ", muted"),
                flag(chain.solo, ", solo")
            )?;
            print_chain(out, state, &format!("{indent}    "), &chain.devices)?;
        }
    }
    Ok(())
}

/// One line for each part, for a clip that has more than part 1.
fn print_parts(out: &mut impl Write, clip: &MidiClip) -> io::Result<()> {
    if clip.parts.keys().all(|part| *part == PartNumber::FIRST) {
        return Ok(());
    }
    for (number, part) in &clip.parts {
        writeln!(
            out,
            "    part {number}  {} notes, {} controller points",
            part.notes.len(),
            part.controllers.len()
        )?;
    }
    Ok(())
}

/// Names the parts of a placement's clip that nothing on its track plays.
fn silent_note(state: &ProjectState, placement: &Placement) -> String {
    let Some(Clip::Midi(clip)) = state.clips.get(&placement.clip) else {
        return String::new();
    };
    state
        .parts_not_played(placement.track, clip)
        .iter()
        .map(|part| format!(", no instrument for part {part}"))
        .collect()
}

/// The sub-track a placement is on; nothing for the main row.
fn row_note(placement: &Placement) -> String {
    placement
        .sub_track
        .map_or_else(String::new, |id| format!(", sub-track {id}"))
}

fn offset_note(placement: &Placement) -> String {
    if placement.source_offset_ticks > 0 {
        return format!(
            ", starts {} ticks into the clip",
            placement.source_offset_ticks
        );
    }
    if placement.source_offset_samples == 0 {
        return String::new();
    }
    format!(
        ", starts {} samples into the clip",
        placement.source_offset_samples
    )
}

fn flag(on: bool, text: &'static str) -> impl Display {
    if on { text } else { "" }
}
