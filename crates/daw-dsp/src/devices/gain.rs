//! The stock Gain device: level, pan, per-channel phase invert and mute.

use daw_math::{db_to_gain, pan_gains};
use daw_model::{GainParam, GainParams, ParamId};

use crate::event::{Chunks, Event};
use crate::process::{AudioBuffers, AudioProcessor, ProcessConfig, ProcessContext};
use crate::ramp::{Ramp, checked_value, ramp_frames};

const DEFAULT_SAMPLE_RATE: f64 = 48_000.0;

/// Each channel has one smoothed factor that folds level, pan, invert and mute together, so
/// every parameter change fades in instead of clicking. An invert flips the sign through zero.
#[derive(Debug)]
pub struct GainProcessor {
    params: GainParams,
    left: Ramp,
    right: Ramp,
    ramp_frames: u32,
}

impl GainProcessor {
    /// A processor set to `params`.
    #[must_use]
    pub fn new(params: &GainParams) -> Self {
        let (left, right) = channel_factors(params);
        Self {
            params: params.clone(),
            left: Ramp::new(left),
            right: Ramp::new(right),
            ramp_frames: ramp_frames(DEFAULT_SAMPLE_RATE),
        }
    }

    /// Changes one parameter. Values are clamped to the parameter's range. Anything that is
    /// not a finite value for a gain parameter is ignored.
    pub fn set_param(&mut self, id: ParamId, value: f64) {
        let ParamId::Gain(param) = id else {
            return;
        };
        let Some(value) = checked_value(id, value) else {
            return;
        };
        match param {
            GainParam::GainDb => self.params.gain_db = value as f32,
            GainParam::Pan => self.params.pan = value as f32,
            GainParam::InvertLeft => self.params.invert_left = value >= 0.5,
            GainParam::InvertRight => self.params.invert_right = value >= 0.5,
            GainParam::Mute => self.params.mute = value >= 0.5,
        }
        let (left, right) = channel_factors(&self.params);
        self.left.set_target(left, self.ramp_frames);
        self.right.set_target(right, self.ramp_frames);
    }
}

fn channel_factors(params: &GainParams) -> (f32, f32) {
    if params.mute {
        return (0.0, 0.0);
    }
    let level = db_to_gain(params.gain_db);
    let (pan_left, pan_right) = pan_gains(params.pan);
    let left_sign = if params.invert_left { -1.0 } else { 1.0 };
    let right_sign = if params.invert_right { -1.0 } else { 1.0 };
    (level * pan_left * left_sign, level * pan_right * right_sign)
}

impl AudioProcessor for GainProcessor {
    fn prepare(&mut self, config: ProcessConfig) {
        self.ramp_frames = ramp_frames(config.sample_rate);
        self.reset();
    }

    fn reset(&mut self) {
        self.left.snap();
        self.right.snap();
    }

    fn process(&mut self, ctx: &mut ProcessContext, buffers: &mut AudioBuffers) {
        let frames = buffers.left.len().min(buffers.right.len());
        let mut chunks = Chunks::new(ctx.events_in, frames);
        while let Some(chunk) = chunks.next_chunk(usize::MAX) {
            for event in chunk.events {
                if let Event::ParamChange { param, value, .. } = *event {
                    self.set_param(param, value);
                }
            }
            let left = &mut buffers.left[chunk.start..chunk.end];
            let right = &mut buffers.right[chunk.start..chunk.end];
            for (left_sample, right_sample) in left.iter_mut().zip(right.iter_mut()) {
                *left_sample *= self.left.next_frame();
                *right_sample *= self.right.next_frame();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PlayedNoteId;
    use crate::event::EventBuffer;
    use crate::process::test_context;

    const RATE: f64 = 48_000.0;

    fn prepared(params: GainParams) -> GainProcessor {
        let mut processor = GainProcessor::new(&params);
        processor.prepare(ProcessConfig {
            sample_rate: RATE,
            max_block_size: 512,
            input_channels: 2,
            output_channels: 2,
        });
        processor
    }

    fn run(
        processor: &mut GainProcessor,
        events: &EventBuffer,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let mut events_out = EventBuffer::new(0);
        let mut ctx = test_context(left.len(), events, &mut events_out);
        processor.process(
            &mut ctx,
            &mut AudioBuffers {
                side: &[],
                left,
                right,
            },
        );
    }

    fn pan_event(offset: u32, param: GainParam, value: f64) -> Event {
        Event::ParamChange {
            offset,
            param: ParamId::Gain(param),
            value,
        }
    }

    fn peak_at_centre_pan(params: GainParams) -> f32 {
        let mut processor = prepared(params);
        let mut left = vec![1.0; 64];
        let mut right = vec![1.0; 64];
        run(&mut processor, &EventBuffer::new(0), &mut left, &mut right);
        left[63]
    }

    #[test]
    fn minus_six_db_halves_the_amplitude() {
        let params = GainParams {
            gain_db: -6.0,
            pan: -1.0,
            ..GainParams::default()
        };
        let mut processor = prepared(params);
        let mut left = vec![1.0; 64];
        let mut right = vec![1.0; 64];

        run(&mut processor, &EventBuffer::new(0), &mut left, &mut right);

        assert!((left[10] - 0.501_187).abs() < 0.01, "{}", left[10]);
    }

    #[test]
    fn centre_pan_is_three_db_down_on_both_sides() {
        let amplitude = peak_at_centre_pan(GainParams::default());

        assert!((amplitude - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4);
    }

    #[test]
    fn an_inverted_channel_is_negated() {
        let params = GainParams {
            pan: -1.0,
            invert_left: true,
            ..GainParams::default()
        };
        let mut processor = prepared(params);
        let mut left = vec![0.5; 16];
        let mut right = vec![0.5; 16];

        run(&mut processor, &EventBuffer::new(0), &mut left, &mut right);

        assert!((left[4] + 0.5).abs() < 1e-6);
    }

    #[test]
    fn mute_silences_the_output() {
        let params = GainParams {
            mute: true,
            ..GainParams::default()
        };
        let mut processor = prepared(params);
        let mut left = vec![1.0; 16];
        let mut right = vec![1.0; 16];

        run(&mut processor, &EventBuffer::new(0), &mut left, &mut right);

        assert!(left.iter().chain(&right).all(|sample| *sample == 0.0));
    }

    #[test]
    fn a_gain_step_ramps_without_a_jump_larger_than_the_slope() {
        let params = GainParams {
            pan: -1.0,
            ..GainParams::default()
        };
        let mut processor = prepared(params);
        let mut events = EventBuffer::new(4);
        events
            .push(pan_event(100, GainParam::GainDb, -24.0))
            .unwrap();
        let mut left = vec![1.0; 2_000];
        let mut right = vec![1.0; 2_000];

        run(&mut processor, &events, &mut left, &mut right);

        let ramp_frames = ramp_frames(RATE) as f32;
        let slope = (1.0 - db_to_gain(-24.0)) / ramp_frames;
        let largest_jump = left
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0, f32::max);
        assert!(largest_jump <= slope * 1.01, "{largest_jump} > {slope}");
        assert_eq!(left[99], 1.0, "nothing changes before the event offset");
        assert!((left[1_999] - db_to_gain(-24.0)).abs() < 1e-6);
    }

    #[test]
    fn events_for_other_devices_and_bad_values_are_ignored() {
        let mut processor = prepared(GainParams::default());
        let before = (processor.left, processor.right);

        processor.set_param("eq.0.q".parse().unwrap(), 2.0);
        processor.set_param(ParamId::Gain(GainParam::Pan), f64::NAN);

        assert_eq!((processor.left, processor.right), before);
    }

    #[test]
    fn reset_jumps_to_the_target_instead_of_finishing_a_ramp() {
        let mut processor = prepared(GainParams::default());
        processor.set_param(ParamId::Gain(GainParam::Mute), 1.0);
        assert!(processor.left.is_ramping());

        processor.reset();

        assert_eq!(processor.left.value(), 0.0);
    }

    #[test]
    fn pan_and_polarity_change_while_processing() {
        let mut processor = prepared(GainParams::default());
        let mut events = EventBuffer::new(8);
        assert!(events.is_empty());
        for (param, value) in [
            (GainParam::Pan, -1.0),
            (GainParam::InvertLeft, 1.0),
            (GainParam::InvertRight, 1.0),
        ] {
            events.push(pan_event(0, param, value)).unwrap();
        }
        let mut left = vec![0.5; 512];
        let mut right = vec![0.5; 512];

        run(&mut processor, &events, &mut left, &mut right);
        // A second block, by when every ramp has arrived.
        left.fill(0.5);
        right.fill(0.5);
        run(&mut processor, &EventBuffer::new(0), &mut left, &mut right);

        // Hard left, flipped: the left channel ends negative and the right one silent.
        assert!(left[511] < 0.0);
        assert!(right[511].abs() < 1e-6);
    }

    #[test]
    fn midi_events_leave_the_output_unchanged() {
        let params = GainParams {
            gain_db: -6.0,
            ..GainParams::default()
        };
        let mut events = EventBuffer::new(3);
        for event in [
            Event::NoteOn {
                offset: 1,
                channel: 0,
                key: 60,
                velocity: 100,
                id: PlayedNoteId::FIRST,
            },
            Event::MidiCc {
                offset: 2,
                channel: 0,
                controller: 7,
                value: 0,
            },
            Event::NoteOff {
                offset: 3,
                channel: 0,
                key: 60,
                id: PlayedNoteId::FIRST,
            },
        ] {
            events.push(event).unwrap();
        }
        let (mut left, mut right) = ([1.0_f32; 8], [1.0_f32; 8]);
        let (mut plain_left, mut plain_right) = ([1.0_f32; 8], [1.0_f32; 8]);

        run(
            &mut prepared(params.clone()),
            &events,
            &mut left,
            &mut right,
        );
        run(
            &mut prepared(params),
            &EventBuffer::new(0),
            &mut plain_left,
            &mut plain_right,
        );

        assert_eq!((left, right), (plain_left, plain_right));
    }
}
