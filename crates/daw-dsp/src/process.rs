//! The processor trait and the data every `process` call receives (design doc §7).

use daw_model::{NoteSupport, Tick, TickRange, TimeSignature};

use crate::event::EventBuffer;

#[derive(Debug, Clone, Copy, PartialEq)]
/// What a processor is prepared for.
pub struct ProcessConfig {
    /// Frames per second.
    pub sample_rate: f64,
    /// The most frames one block holds.
    pub max_block_size: usize,
    /// Channels read.
    pub input_channels: usize,
    /// Channels written.
    pub output_channels: usize,
}

/// Where the transport is at the start of a block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransportInfo {
    /// Whether the transport is running.
    pub playing: bool,
    /// The tempo at the start of the block.
    pub tempo_bpm: f64,
    /// The position at the start of the block.
    pub tick_pos: Tick,
    /// The same position in seconds of project time.
    pub seconds: f64,
    /// Where the bar holding the position starts.
    pub bar_start: Tick,
    /// That bar's number, from 0.
    pub bar_number: u32,
    /// The time signature at the start of the block.
    pub time_signature: TimeSignature,
    /// The loop range, when looping.
    pub loop_range: Option<TickRange>,
}

#[derive(Debug)]
/// Everything about one block besides its audio.
pub struct ProcessContext<'a> {
    /// Frames in this block.
    pub num_frames: usize,
    /// Frames per second.
    pub sample_rate: f64,
    /// Frames since the stream started. It keeps counting while the transport is stopped.
    pub steady_time_samples: u64,
    /// The musical position of the block.
    pub transport: TransportInfo,
    /// Changes to apply during the block.
    pub events_in: &'a EventBuffer,
    /// Where the processor puts events of its own.
    pub events_out: &'a mut EventBuffer,
}

/// A side input's audio for one block. Allocated when the graph is built.
#[derive(Debug)]
pub struct SideBuffer {
    /// The input's index among the plugin's audio inputs, the main one included.
    pub port: u32,
    /// The left channel, a whole block long: read `[..num_frames]`.
    pub left: Vec<f32>,
    /// The right channel, likewise.
    pub right: Vec<f32>,
}

/// Stereo audio, processed in place. Both slices hold `ProcessContext::num_frames` frames.
///
/// shortcut: stereo only. Widen this when buses with more channels arrive.
#[derive(Debug)]
pub struct AudioBuffers<'a> {
    /// The side inputs that have a source. Empty for most devices.
    pub side: &'a [SideBuffer],
    /// The left channel, processed in place.
    pub left: &'a mut [f32],
    /// The right channel, processed in place.
    pub right: &'a mut [f32],
}

/// A device's DSP. Everything except `prepare` runs on the audio thread, so `process` must not
/// allocate, lock, or block.
pub trait AudioProcessor: Send {
    /// Called before the first `process`, off the audio thread. Allocate here, using
    /// `config.max_block_size`, and jump all smoothed values to their targets.
    fn prepare(&mut self, config: ProcessConfig);

    /// Clears delay lines and filter history and silences sounding voices, for transport stop
    /// and seek. The next block still brings a note-off for every note that was held.
    fn reset(&mut self);

    /// Whether it may still sound from what it was given before a [`reset`](Self::reset) that
    /// did not clear it, as some plugins' reverbs do not. Runs on the audio thread.
    fn is_ringing(&self) -> bool {
        false
    }

    /// Runs one block of silence through it and drops the output, to use up what it still
    /// sounds. Called while [`is_ringing`](Self::is_ringing). Runs on the audio thread.
    fn drain(&mut self) {}

    /// Whether the engine sends this processor the notes and controller changes of its track's
    /// MIDI clips. Asked once, after `prepare`.
    fn receives_midi(&self) -> bool {
        false
    }

    /// What it can do with notes that overlap on one key. Asked after `prepare`, of a
    /// processor that receives MIDI. The stock instruments give every note its own voice.
    fn note_support(&self) -> NoteSupport {
        NoteSupport::Overlapping
    }

    /// Whether this processor can make sound without the song playing, so a stopped engine
    /// keeps running it. A plugin with its own window open can: it has keys of its own. Runs on
    /// the audio thread.
    fn wants_to_run(&self) -> bool {
        false
    }

    /// Frames by which the output trails the input.
    fn latency_samples(&self) -> u32 {
        0
    }

    /// Frames for which the output can go on after the last input and note, such as a synth's
    /// release. An offline render runs this much longer. Asked after `prepare`.
    fn tail_samples(&self) -> u32 {
        0
    }

    /// Takes parameter changes without producing audio, for a processor that did not run in a
    /// callback. Runs on the audio thread. Returns whether `events_in` was used; if not, the
    /// changes wait for the next block.
    fn flush(&mut self, events_in: &EventBuffer) -> bool {
        let _ = events_in;
        false
    }

    /// Processes one block in place. Runs on the audio thread, so it must not block or allocate.
    fn process(&mut self, ctx: &mut ProcessContext, buffers: &mut AudioBuffers);
}

/// A block of a playing 48 kHz project, for the processor tests.
#[cfg(test)]
pub(crate) fn test_context<'a>(
    num_frames: usize,
    events_in: &'a EventBuffer,
    events_out: &'a mut EventBuffer,
) -> ProcessContext<'a> {
    ProcessContext {
        num_frames,
        sample_rate: 48_000.0,
        steady_time_samples: 0,
        transport: TransportInfo {
            playing: true,
            tempo_bpm: 120.0,
            tick_pos: daw_model::Tick(0),
            seconds: 0.0,
            bar_start: daw_model::Tick(0),
            bar_number: 0,
            time_signature: TimeSignature::new(4, 4).expect("4/4 is valid"),
            loop_range: None,
        },
        events_in,
        events_out,
    }
}
