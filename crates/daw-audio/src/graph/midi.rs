//! MIDI playback. A [`MidiSchedule`] is what one track's MIDI clips play, worked out on the
//! control thread. A [`MidiPlayer`] sends it to one device, block by block, and remembers which
//! notes the device is holding, so that none is left hanging when playback jumps or the project
//! changes.

mod player;
mod schedule;
#[cfg(test)]
mod tests;

pub(super) use self::player::{BlockSpan, MidiPlayer};
pub(crate) use self::schedule::MidiSchedule;

/// The pedals that hold notes: sustain, sostenuto and hold 2.
const HOLD_PEDALS: [u8; 3] = [64, 66, 69];

/// The lowest pedal value that means "down".
const PEDAL_DOWN: u8 = 64;
