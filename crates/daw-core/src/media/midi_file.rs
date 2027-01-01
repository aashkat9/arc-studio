//! Standard MIDI Files (`.mid`). A file becomes one MIDI clip with one part, and a clip
//! becomes a file with a track for each of its parts. Positions are rescaled between the
//! file's ticks and the project's.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::Path;

use daw_model::{
    ClipId, DeviceKind, MidiClip, MidiController, MidiNote, MidiPart, NoteId, PPQN, PartNumber,
    ProjectState, Tick, TrackId,
};
use midly::num::{u4, u7, u15, u24, u28};
use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind};

use crate::error::io_error;
use crate::{CoreError, EntityKind};

/// Reads `path` into a clip. Every track is merged and each note keeps its channel. The
/// file's tempo and time signature are ignored, so notes stay on the same beats at the
/// project's tempo. Pitch bend, aftertouch and program changes are not stored.
pub(crate) fn read_clip(
    state: &mut ProjectState,
    path: &Path,
    number: PartNumber,
) -> Result<MidiClip, CoreError> {
    let bytes = fs::read(path).map_err(io_error(path))?;
    let file = Smf::parse(&bytes).map_err(|error| file_error(path, error.to_string()))?;
    let Timing::Metrical(per_quarter) = file.header.timing else {
        return Err(file_error(path, "it is timed in frames, not in beats"));
    };
    let per_quarter = u64::from(per_quarter.as_int());
    if per_quarter == 0 {
        return Err(file_error(path, "it has no ticks per beat"));
    }
    if file.header.format == Format::Sequential {
        return Err(file_error(path, "it holds separate sequences (format 2)"));
    }
    let to_ticks = |file_ticks: u64| Tick(file_ticks.saturating_mul(PPQN) / per_quarter);

    let mut notes = Vec::new();
    // One value per key, in the order a clip stores them.
    let mut controllers = BTreeMap::new();
    let mut length = Tick(0);
    for track in &file.tracks {
        // Notes that have started and not ended, oldest first, by channel and pitch.
        let mut open: BTreeMap<(u8, u8), VecDeque<(Tick, u8)>> = BTreeMap::new();
        let mut file_ticks = 0_u64;
        for event in track {
            file_ticks = file_ticks.saturating_add(u64::from(event.delta.as_int()));
            let TrackEventKind::Midi { channel, message } = event.kind else {
                continue;
            };
            let channel = channel.as_int();
            let tick = to_ticks(file_ticks);
            match message {
                MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => open
                    .entry((channel, key.as_int()))
                    .or_default()
                    .push_back((tick, vel.as_int())),
                // A note-on at velocity 0 is the other way to write a note-off.
                MidiMessage::NoteOn { key, .. } | MidiMessage::NoteOff { key, .. } => {
                    let pitch = key.as_int();
                    let started = open
                        .get_mut(&(channel, pitch))
                        .and_then(VecDeque::pop_front);
                    if let Some((start, velocity)) = started {
                        notes.push(note(start, tick, pitch, velocity, channel));
                    }
                }
                MidiMessage::Controller { controller, value } => {
                    let point = MidiController {
                        tick,
                        channel,
                        controller: controller.as_int(),
                        value: value.as_int(),
                    };
                    controllers.insert(point.key(), point);
                }
                _ => {}
            }
        }
        let track_end = to_ticks(file_ticks);
        for ((channel, pitch), started) in open {
            for (start, velocity) in started {
                notes.push(note(start, track_end, pitch, velocity, channel));
            }
        }
        length = length.max(track_end);
    }
    for note in &notes {
        length = length.max(Tick(note.start.0.saturating_add(note.length.0)));
    }

    MidiClip::check_length(length)?;
    let mut part = MidiPart::default();
    for note in notes {
        note.check()?;
        part.notes.insert(NoteId::new(state.allocate_id()), note);
    }
    for point in controllers.into_values() {
        point.check()?;
        part.controllers.push(point);
    }
    let mut clip = MidiClip {
        grown_from: None,
        length,
        parts: Default::default(),
    };
    clip.edit_part(number, |empty| *empty = part);
    Ok(clip)
}

/// A note from `start` to `end`. One too short to survive rescaling lasts a tick.
fn note(start: Tick, end: Tick, pitch: u8, velocity: u8, channel: u8) -> MidiNote {
    MidiNote {
        start,
        length: Tick(end.0.saturating_sub(start.0).max(1)),
        pitch,
        velocity,
        channel,
    }
}

/// Writes what a MIDI clip holds to `out`: notes are cut at the clip's end, and notes and
/// controller points past it are left out. The file carries the project's starting tempo and
/// time signature.
///
/// A clip with one part, or none, becomes a single track. A clip with more becomes a tempo
/// track followed by one track per part in number order, named after the instruments that play
/// the part on `track`, or "Part N" when none does. Without a `track`, the first one the clip
/// is on is used.
///
/// # Errors
///
/// Fails when the clip does not exist or is not a MIDI clip, when `track` does not exist or
/// the clip is not on it, when two events are too far apart for the file format, or when the
/// file cannot be written.
pub fn export_midi(
    state: &ProjectState,
    clip: ClipId,
    track: Option<TrackId>,
    out: &Path,
) -> Result<(), CoreError> {
    let midi = state
        .clips
        .get(&clip)
        .ok_or_else(|| CoreError::not_found(EntityKind::Clip, clip.get()))?
        .as_midi()
        .ok_or(CoreError::WrongClipKind {
            clip: clip.get(),
            expected: "a MIDI clip",
        })?;

    let track = named_after(state, clip, track)?;
    let names: Vec<String> = midi
        .parts
        .keys()
        .map(|number| {
            track
                .and_then(|track| instruments_of(state, track, *number))
                .unwrap_or_else(|| format!("Part {number}"))
        })
        .collect();
    let timing = Timing::Metrical(u15::new(PPQN as u16));
    let mut file;
    if midi.parts.len() > 1 {
        file = Smf::new(Header::new(Format::Parallel, timing));
        let mut tempo = header_events(state);
        tempo.push(TrackEvent {
            delta: u28::new(0),
            kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
        });
        file.tracks.push(tempo);
        for (name, part) in names.iter().zip(midi.parts.values()) {
            let mut track = vec![TrackEvent {
                delta: u28::new(0),
                kind: TrackEventKind::Meta(MetaMessage::TrackName(name.as_bytes())),
            }];
            track.extend(part_events(part, midi.length, out)?);
            file.tracks.push(track);
        }
    } else {
        file = Smf::new(Header::new(Format::SingleTrack, timing));
        let mut track = header_events(state);
        let empty = MidiPart::default();
        let part = midi.parts.values().next().unwrap_or(&empty);
        track.extend(part_events(part, midi.length, out)?);
        file.tracks.push(track);
    }
    file.save(out).map_err(io_error(out))
}

/// The track whose instruments name the parts of `clip`: `wanted`, or the first one the clip is
/// on. `None` for a clip that is on no track.
fn named_after(
    state: &ProjectState,
    clip: ClipId,
    wanted: Option<TrackId>,
) -> Result<Option<TrackId>, CoreError> {
    let is_on = |track: TrackId| {
        let mut placements = state.placements.values();
        placements.any(|placement| placement.clip == clip && placement.track == track)
    };
    let Some(track) = wanted else {
        let mut tracks = state.tracks_in_order().into_iter();
        return Ok(tracks.find(|track| is_on(*track)));
    };
    if !state.tracks.contains_key(&track) {
        return Err(CoreError::not_found(EntityKind::Track, track.get()));
    }
    if !is_on(track) {
        return Err(CoreError::ClipNotOnTrack {
            clip: clip.get(),
            track: track.get(),
        });
    }
    Ok(Some(track))
}

/// The names of the instruments that play part `number` on `track`, or `None` when none does.
fn instruments_of(state: &ProjectState, track: TrackId, number: PartNumber) -> Option<String> {
    if !state.parts_played(track).contains(&number) {
        return None;
    }
    let instrument = state.tracks.get(&track)?.device_chain.first()?;
    let instrument = state.devices.get(instrument)?;
    let DeviceKind::Container(container) = &instrument.kind else {
        return Some(instrument.name.clone());
    };
    let chains = container
        .chains
        .iter()
        .filter_map(|id| state.chains.get(id));
    let names: Vec<&str> = chains
        .filter(|chain| chain.part == Some(number))
        .map(|chain| chain.name.as_str())
        .collect();
    Some(names.join(" + "))
}

/// The events of one part up to the clip's `length`, ending the track there.
fn part_events(
    part: &MidiPart,
    length: Tick,
    out: &Path,
) -> Result<Vec<TrackEvent<'static>>, CoreError> {
    // At one tick, notes end before controllers change and new notes start.
    let mut events = Vec::new();
    for note in part.notes.values().filter(|note| note.start < length) {
        let end = Tick((note.start.0 + note.length.0).min(length.0));
        let key = u7::new(note.pitch);
        let on = MidiMessage::NoteOn {
            key,
            vel: u7::new(note.velocity),
        };
        let off = MidiMessage::NoteOff {
            key,
            vel: u7::new(0),
        };
        events.push((note.start, 2, note.channel, on));
        events.push((end, 0, note.channel, off));
    }
    for point in part.controllers.iter().filter(|point| point.tick < length) {
        let message = MidiMessage::Controller {
            controller: u7::new(point.controller),
            value: u7::new(point.value),
        };
        events.push((point.tick, 1, point.channel, message));
    }
    events.sort_by_key(|&(tick, order, ..)| (tick, order));

    let mut track = Vec::with_capacity(events.len() + 1);
    let mut previous = Tick(0);
    for (tick, _, channel, message) in events {
        let kind = TrackEventKind::Midi {
            channel: u4::new(channel),
            message,
        };
        track.push(event_after(out, previous, tick, kind)?);
        previous = tick;
    }
    let end = TrackEventKind::Meta(MetaMessage::EndOfTrack);
    track.push(event_after(out, previous, length, end)?);
    Ok(track)
}

fn header_events(state: &ProjectState) -> Vec<TrackEvent<'static>> {
    let bpm = state.tempo_map.bpm_at(Tick(0));
    // The file holds microseconds per beat in 24 bits, which stops short of the slowest
    // tempos a project allows.
    let micros = (60_000_000.0 / bpm)
        .round()
        .min(f64::from(u24::max_value().as_int())) as u32;
    let signature = state.time_signatures.signature_at(Tick(0));
    let denominator = signature.denominator.trailing_zeros() as u8;
    let metas = [
        MetaMessage::Tempo(u24::new(micros)),
        // 24 clocks per metronome click and 8 32nd notes per quarter, the usual values.
        MetaMessage::TimeSignature(signature.numerator, denominator, 24, 8),
    ];
    metas
        .into_iter()
        .map(|meta| TrackEvent {
            delta: u28::new(0),
            kind: TrackEventKind::Meta(meta),
        })
        .collect()
}

fn event_after(
    out: &Path,
    previous: Tick,
    tick: Tick,
    kind: TrackEventKind<'static>,
) -> Result<TrackEvent<'static>, CoreError> {
    let delta = u32::try_from(tick.0 - previous.0)
        .ok()
        .filter(|delta| *delta <= u28::max_value().as_int())
        .ok_or_else(|| file_error(out, "two events are too far apart for a MIDI file"))?;
    Ok(TrackEvent {
        delta: u28::new(delta),
        kind,
    })
}

fn file_error(path: &Path, reason: impl Into<String>) -> CoreError {
    CoreError::MidiFile {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}
