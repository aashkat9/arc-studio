//! MIDI clip contents. Every position and length is in ticks, counted from the clip's start.

use std::fmt;
use std::num::{NonZeroU16, ParseIntError};
use std::ops::Range;
use std::str::FromStr;
use std::sync::LazyLock;

use imbl::OrdMap;
use serde::{Deserialize, Serialize};

use crate::{MAX_TICK, ModelError, NoteId, Tick, TrackId};

/// The most times a placement repeats its clip: over two hours of one-bar loops at 120 BPM.
/// Without a limit a one-tick clip could ask for billions of passes.
pub const MAX_LOOP_PASSES: usize = 4_096;

/// One repeat of a MIDI clip inside a placement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopPass {
    /// Where the pass starts, in ticks from the placement's start.
    pub at: u64,
    /// The clip ticks it plays.
    pub ticks: Range<u64>,
}

/// Whether a placement `visible` ticks long, starting `offset` ticks into a clip `length`
/// long, reaches the clip's end and starts it again.
#[must_use]
pub fn loops(offset: u64, visible: u64, length: Tick) -> bool {
    let length = length.0.max(1);
    (offset % length).saturating_add(visible) > length
}

/// The passes that fill such a placement. The first starts `offset` ticks into the clip and
/// the rest at its start.
pub fn loop_passes(offset: u64, visible: u64, length: Tick) -> impl Iterator<Item = LoopPass> {
    let length = length.0.max(1);
    let mut from = offset % length;
    let mut at = 0;
    std::iter::from_fn(move || {
        if at >= visible {
            return None;
        }
        let played = (length - from).min(visible - at);
        let pass = LoopPass {
            at,
            ticks: from..from + played,
        };
        at += played;
        from = 0;
        Some(pass)
    })
    .take(MAX_LOOP_PASSES)
}

/// Notes and controller changes that a placement plays.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MidiClip {
    /// How long the clip is. Notes and controller points past it are kept but do not play.
    pub length: Tick,
    /// The length before drawing past the end grew it, so that it can go back once the added
    /// part holds no note. `None` when the length was set by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grown_from: Option<Tick>,
    /// What each instrument plays. A part is stored only while it holds something.
    pub parts: OrdMap<PartNumber, MidiPart>,
}

/// The notes and controllers for one instrument.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MidiPart {
    /// The notes by ID, unique across the clip. A persistent map, so undo steps share what an
    /// edit left alone.
    pub notes: OrdMap<NoteId, MidiNote>,
    /// Controller points, sorted by [`MidiController::key`], one value per key.
    pub controllers: Vec<MidiController>,
}

impl MidiPart {
    /// Whether the part holds no note and no controller point.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.notes.is_empty() && self.controllers.is_empty()
    }
}

/// Which part of a clip, counted from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PartNumber(NonZeroU16);

impl PartNumber {
    /// Part 1.
    pub const FIRST: Self = Self(NonZeroU16::MIN);

    /// The part after this one, or `None` after the last.
    #[must_use]
    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

impl Default for PartNumber {
    fn default() -> Self {
        Self::FIRST
    }
}

impl fmt::Display for PartNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for PartNumber {
    type Err = ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

impl MidiClip {
    /// Whether a clip may be `length` long.
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::EmptyMidiLength`] for zero and [`ModelError::PastMaxTick`] past
    /// [`MAX_TICK`].
    pub fn check_length(length: Tick) -> Result<(), ModelError> {
        check_span(Tick(0), length)
    }

    /// Part `number`, empty when the clip holds nothing for it.
    #[must_use]
    pub fn part(&self, number: PartNumber) -> &MidiPart {
        static EMPTY: LazyLock<MidiPart> = LazyLock::new(MidiPart::default);
        self.parts.get(&number).unwrap_or(&EMPTY)
    }

    /// The note with `id`, and the part it is in.
    #[must_use]
    pub fn find_note(&self, id: NoteId) -> Option<(PartNumber, &MidiNote)> {
        self.parts
            .iter()
            .find_map(|(number, part)| Some((*number, part.notes.get(&id)?)))
    }

    /// Changes part `number`, which appears with its first note or controller point and goes
    /// with its last.
    pub fn edit_part(&mut self, number: PartNumber, edit: impl FnOnce(&mut MidiPart)) {
        let mut part = self.parts.remove(&number).unwrap_or_default();
        edit(&mut part);
        if !part.is_empty() {
            self.parts.insert(number, part);
        }
    }
}

/// One note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MidiNote {
    /// Where it starts.
    pub start: Tick,
    /// How long it sounds.
    pub length: Tick,
    /// The MIDI key, 0 to 127.
    pub pitch: u8,
    /// How hard the key was struck, 1 to 127.
    pub velocity: u8,
    /// The MIDI channel, 0 to 15.
    pub channel: u8,
}

impl MidiNote {
    /// Whether the note's values are ones a project may hold.
    ///
    /// # Errors
    ///
    /// Returns a [`ModelError`] for a pitch, velocity or channel out of range, a length of
    /// zero, or an end past [`MAX_TICK`].
    pub fn check(&self) -> Result<(), ModelError> {
        check_value("pitch", self.pitch, 0, 127)?;
        check_value("velocity", self.velocity, 1, 127)?;
        check_value("channel", self.channel, 0, 15)?;
        check_span(self.start, self.length)
    }
}

/// A note to sound on a track's instrument right now, outside any clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditionNote {
    /// The instrument track that plays it.
    pub track: TrackId,
    /// The part it stands for: the instruments that play this part sound it. Part 1 when left
    /// out.
    #[serde(default)]
    pub part: PartNumber,
    /// The MIDI key, 0 to 127.
    pub pitch: u8,
    /// How hard the key is struck, 1 to 127.
    pub velocity: u8,
}

impl AuditionNote {
    /// Whether the note's values are ones MIDI can carry.
    ///
    /// # Errors
    ///
    /// Returns a [`ModelError`] for a pitch or velocity out of range.
    pub fn check(&self) -> Result<(), ModelError> {
        check_value("pitch", self.pitch, 0, 127)?;
        check_value("velocity", self.velocity, 1, 127)
    }
}

/// One value of one controller from a tick on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MidiController {
    /// Where the value applies.
    pub tick: Tick,
    /// The MIDI channel, 0 to 15.
    pub channel: u8,
    /// The controller number, 0 to 127.
    pub controller: u8,
    /// The value, 0 to 127.
    pub value: u8,
}

impl MidiController {
    /// What identifies the point: a clip holds one value for each.
    #[must_use]
    pub fn key(&self) -> (Tick, u8, u8) {
        (self.tick, self.channel, self.controller)
    }

    /// Whether the point's values are ones a project may hold.
    ///
    /// # Errors
    ///
    /// Returns a [`ModelError`] for a channel, controller or value out of range, or a tick
    /// past [`MAX_TICK`].
    pub fn check(&self) -> Result<(), ModelError> {
        check_value("channel", self.channel, 0, 15)?;
        check_value("controller", self.controller, 0, 127)?;
        check_value("value", self.value, 0, 127)?;
        if self.tick.0 > MAX_TICK {
            return Err(ModelError::PastMaxTick);
        }
        Ok(())
    }
}

fn check_value(field: &'static str, value: u8, min: u8, max: u8) -> Result<(), ModelError> {
    if (min..=max).contains(&value) {
        return Ok(());
    }
    Err(ModelError::MidiValueOutOfRange {
        field,
        value,
        min,
        max,
    })
}

fn check_span(start: Tick, length: Tick) -> Result<(), ModelError> {
    if length.0 == 0 {
        return Err(ModelError::EmptyMidiLength);
    }
    if start
        .0
        .checked_add(length.0)
        .is_none_or(|end| end > MAX_TICK)
    {
        return Err(ModelError::PastMaxTick);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: MidiNote = MidiNote {
        start: Tick(0),
        length: Tick(1),
        pitch: 127,
        velocity: 127,
        channel: 15,
    };

    #[test]
    fn a_missing_part_reads_as_empty_and_an_emptied_one_is_dropped() {
        let mut clip = MidiClip {
            length: Tick(960),
            grown_from: None,
            parts: OrdMap::new(),
        };
        let second: PartNumber = "2".parse().unwrap();
        assert!(clip.part(second).is_empty());

        clip.edit_part(second, |part| {
            part.notes.insert(NoteId::new(1), NOTE);
        });
        assert_eq!(clip.find_note(NoteId::new(1)), Some((second, &NOTE)));

        clip.edit_part(second, |part| part.notes.clear());
        assert!(clip.parts.is_empty());
    }

    #[test]
    fn there_is_no_part_zero() {
        assert!("0".parse::<PartNumber>().is_err());
        assert!(serde_json::from_str::<PartNumber>("0").is_err());
    }

    #[test]
    fn a_note_at_the_limits_passes_and_one_past_them_fails() {
        assert_eq!(NOTE.check(), Ok(()));
        for note in [
            MidiNote { pitch: 128, ..NOTE },
            MidiNote {
                velocity: 0,
                ..NOTE
            },
            MidiNote {
                channel: 16,
                ..NOTE
            },
            MidiNote {
                length: Tick(0),
                ..NOTE
            },
            MidiNote {
                start: Tick(MAX_TICK),
                ..NOTE
            },
            MidiNote {
                start: Tick(u64::MAX),
                ..NOTE
            },
        ] {
            assert!(note.check().is_err(), "{note:?}");
        }
    }

    #[test]
    fn a_controller_point_checks_every_value() {
        let point = MidiController {
            tick: Tick(MAX_TICK),
            channel: 15,
            controller: 127,
            value: 127,
        };
        assert_eq!(point.check(), Ok(()));
        for bad in [
            MidiController {
                channel: 16,
                ..point
            },
            MidiController {
                controller: 128,
                ..point
            },
            MidiController {
                value: 128,
                ..point
            },
            MidiController {
                tick: Tick(MAX_TICK + 1),
                ..point
            },
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
    }

    fn passes(offset: u64, visible: u64, length: u64) -> Vec<(u64, Range<u64>)> {
        loop_passes(offset, visible, Tick(length))
            .map(|pass| (pass.at, pass.ticks))
            .collect()
    }

    #[test]
    fn a_placement_within_its_clip_is_one_pass() {
        assert!(!loops(100, 900, Tick(1_000)));
        assert_eq!(passes(100, 900, 1_000), [(0, 100..1_000)]);
    }

    #[test]
    fn a_longer_placement_starts_the_clip_again() {
        assert!(loops(100, 2_000, Tick(1_000)));
        assert_eq!(
            passes(1_100, 2_000, 1_000),
            [(0, 100..1_000), (900, 0..1_000), (1_900, 0..100)]
        );
    }

    #[test]
    fn a_tiny_clip_cannot_ask_for_endless_passes() {
        assert_eq!(passes(0, u64::MAX, 1).len(), MAX_LOOP_PASSES);
    }
}
