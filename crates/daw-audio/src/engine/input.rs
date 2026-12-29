//! Live input. The sound card's input callback writes frames into a ring, and the audio
//! callback reads them back in step with the output: to play them through a track
//! (monitoring), to meter them, and to hand them to the recorder.
//!
//! Reading the input inside the output callback is what keeps a take lined up with the
//! timeline: the frame that comes in with an output block belongs to that block's position.
//! The two streams have clocks of their own, so the ring holds a cushion, and a reader that runs
//! dry or falls behind repairs itself and counts it. A simulated input starts with its cushion
//! of silence. A sound card input *primes* instead, each time it starts or resumes: it gives
//! silence, uncounted, until real frames have filled the cushion, which is at least one input
//! packet however small a buffer was asked for.

mod link;
mod port;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use rtrb::Consumer;

pub use self::link::{EngineInput, InputFeed, simulated_input};
pub(crate) use self::link::{InputErrorSink, InputShared, InputWriter, input_link};
pub(crate) use self::port::InputPort;
use super::DISK_WARNING_INTERVAL;
use super::recorder::Recorder;
use crate::meter::MeterBank;
use crate::status::AudioStatusEvent;

/// The most device channels an input stream opens.
pub(crate) const MAX_INPUT_CHANNELS: usize = 16;

/// How much captured audio the recorder thread may fall behind by before frames are lost.
const CAPTURE_SECONDS: usize = 2;

/// The monitor ring holds this many callbacks of the largest size, besides its cushion.
const MONITOR_RING_BLOCKS: usize = 4;

/// The control thread's end of the input.
pub(crate) struct InputControl {
    pub(crate) shared: Arc<InputShared>,
    pub(crate) meters: Arc<MeterBank>,
    pub(crate) channels: usize,
    /// The capture ring's reader. The recorder thread holds it while a recording runs.
    pub(crate) capture: Option<Consumer<f32>>,
    pub(crate) errors: Consumer<AudioStatusEvent>,
    pub(crate) recorder: Option<Recorder>,
    pub(crate) reported_dropouts: u64,
    pub(crate) reported_lost_frames: u64,
    pub(crate) last_dropout_warning: Option<std::time::Instant>,
}

impl InputControl {
    /// How far a recording trails what was heard: the cushion, plus the device delays the
    /// stream reports.
    pub(crate) fn round_trip_frames(&self, sample_rate: u32) -> u32 {
        let device = self.shared.device_latency().as_secs_f64() * f64::from(sample_rate);
        let cushion = self.shared.cushion_frames.load(Ordering::Relaxed);
        let frames = cushion as f64 + device;
        frames.round() as u32
    }
}

impl InputControl {
    /// What the input reports: stream errors, drift between the input and the output while
    /// something is listening to it, and frames the recorder lost.
    pub(super) fn events(&mut self, listening: bool) -> Vec<AudioStatusEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.errors.pop() {
            if event == AudioStatusEvent::XrunDetected {
                tracing::warn!("the input stream reported a gap");
                // A gap in audio that nothing hears or records is not the user's concern.
                if !listening {
                    continue;
                }
            }
            events.push(event);
        }

        let dropouts = self.shared.overruns.load(Ordering::Relaxed)
            + self.shared.underruns.load(Ordering::Relaxed);
        let grew = dropouts > self.reported_dropouts;
        self.reported_dropouts = dropouts;
        let recently_warned = self
            .last_dropout_warning
            .is_some_and(|warned| warned.elapsed() < DISK_WARNING_INTERVAL);
        if grew && listening && !recently_warned {
            self.last_dropout_warning = Some(std::time::Instant::now());
            events.push(AudioStatusEvent::InputDropout);
        }

        let lost = self.shared.lost_frames.load(Ordering::Relaxed);
        if lost > self.reported_lost_frames {
            self.reported_lost_frames = lost;
            events.push(AudioStatusEvent::RecordingDropout);
        }
        events
    }
}

/// Splits an input into the audio callback's half and the control thread's half.
pub(crate) fn split_input(
    input: EngineInput,
    max_callback_frames: usize,
) -> (InputPort, InputControl) {
    let EngineInput {
        monitor,
        capture_writer,
        capture_reader,
        errors,
        channels,
        prefill_frames,
        shared,
    } = input;
    let meters = Arc::new(MeterBank::new(channels));
    let port = InputPort::new(
        monitor,
        capture_writer,
        channels,
        prefill_frames,
        Arc::clone(&shared),
        Arc::clone(&meters),
        max_callback_frames,
    );
    let control = InputControl {
        shared,
        meters,
        channels,
        capture: Some(capture_reader),
        errors,
        recorder: None,
        reported_dropouts: 0,
        reported_lost_frames: 0,
        last_dropout_warning: None,
    };
    (port, control)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn input_that_nobody_reads_is_dropped_and_counted() {
        let (mut writer, mut errors, mut input) = input_link(1, 0, 48_000, 16);
        let frames = vec![0.5; 16 * MONITOR_RING_BLOCKS];

        writer.write(&frames, Duration::from_millis(1));
        assert_eq!(input.shared.overruns.load(Ordering::Relaxed), 0);
        writer.write(&frames, Duration::from_millis(1));
        assert_eq!(input.shared.overruns.load(Ordering::Relaxed), 1);

        input.shared.set_output_latency(Duration::from_millis(2));
        assert_eq!(input.shared.device_latency(), Duration::from_millis(3));
        errors.report(AudioStatusEvent::DeviceLost);
        assert_eq!(input.errors.pop(), Ok(AudioStatusEvent::DeviceLost));
    }

    const BLOCK: usize = 4;
    /// A packet larger than the block and the buffer, as WASAPI delivers.
    const PACKET: usize = 10;

    /// A mono sound card input with a buffer of two frames, not yet resumed.
    fn sound_card() -> (InputWriter, InputErrorSink, InputPort, InputControl) {
        let (writer, errors, input) = input_link(1, 2, 48_000, 64);
        input.shared.hold_until_resumed();
        let (port, control) = split_input(input, 64);
        (writer, errors, port, control)
    }

    fn counted(control: &InputControl) -> u64 {
        control.shared.overruns.load(Ordering::Relaxed)
            + control.shared.underruns.load(Ordering::Relaxed)
    }

    fn pulled(port: &mut InputPort) -> Vec<f32> {
        port.pull(BLOCK);
        port.block(false, false).samples.to_vec()
    }

    fn numbered(range: std::ops::Range<u16>) -> Vec<f32> {
        range.map(f32::from).collect()
    }

    #[test]
    fn a_sound_card_input_primes_without_counting_and_keeps_a_packet_as_cushion() {
        let (mut writer, _errors, mut port, control) = sound_card();
        control.shared.set_paused(false);

        // The output asks before the first packet.
        assert_eq!(pulled(&mut port), [0.0; BLOCK]);
        writer.write(&numbered(0..10), Duration::ZERO);
        // Ten frames are fewer than a block and a cushion of a packet.
        assert_eq!(pulled(&mut port), [0.0; BLOCK]);
        writer.write(&numbered(10..20), Duration::ZERO);
        // The oldest six are dropped, leaving the block and a packet behind it.
        assert_eq!(pulled(&mut port), [6.0, 7.0, 8.0, 9.0]);

        assert_eq!(counted(&control), 0);
        assert_eq!(control.round_trip_frames(48_000), PACKET as u32);
    }

    #[test]
    fn a_paused_input_gives_silence_and_primes_again_when_resumed() {
        let (mut writer, _errors, mut port, control) = sound_card();
        control.shared.set_paused(false);
        writer.write(&numbered(0..10), Duration::ZERO);
        writer.write(&numbered(10..20), Duration::ZERO);
        assert_eq!(pulled(&mut port), [6.0, 7.0, 8.0, 9.0]);

        control.shared.set_paused(true);
        assert_eq!(pulled(&mut port), [0.0; BLOCK]);
        control.shared.set_paused(false);
        assert_eq!(pulled(&mut port), [0.0; BLOCK]);
        writer.write(&numbered(100..110), Duration::ZERO);
        writer.write(&numbered(110..120), Duration::ZERO);
        // Nothing from before the pause, and the oldest six after it are dropped.
        assert_eq!(pulled(&mut port), [106.0, 107.0, 108.0, 109.0]);

        assert_eq!(counted(&control), 0);
    }

    #[test]
    fn a_packet_waiting_behind_a_small_output_block_is_not_drift() {
        let (mut writer, _errors, mut port, control) = sound_card();
        control.shared.set_paused(false);
        writer.write(&numbered(0..10), Duration::ZERO);
        writer.write(&numbered(10..20), Duration::ZERO);
        pulled(&mut port);

        // A cushion and a fresh packet are twenty frames; the output now asks for two.
        writer.write(&numbered(20..30), Duration::ZERO);
        port.pull(2);

        assert_eq!(counted(&control), 0);
    }

    #[test]
    fn a_gap_flagged_while_priming_is_not_reported() {
        let (mut writer, mut errors, mut port, mut control) = sound_card();
        control.shared.set_paused(false);

        errors.report(AudioStatusEvent::XrunDetected);
        assert!(control.errors.pop().is_err());

        writer.write(&numbered(0..10), Duration::ZERO);
        writer.write(&numbered(10..20), Duration::ZERO);
        pulled(&mut port);
        errors.report(AudioStatusEvent::XrunDetected);
        assert_eq!(control.errors.pop(), Ok(AudioStatusEvent::XrunDetected));
    }
}
