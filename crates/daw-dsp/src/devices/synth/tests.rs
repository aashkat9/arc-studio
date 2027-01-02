use daw_model::{SynthParam, SynthWave};

use super::*;
use crate::PlayedNoteId;
use crate::event::EventBuffer;
use crate::process::test_context;

const RATE: f64 = 48_000.0;

fn prepared(params: SynthParams) -> SynthProcessor {
    let mut synth = SynthProcessor::new(&params);
    synth.prepare(ProcessConfig {
        sample_rate: RATE,
        max_block_size: 512,
        input_channels: 2,
        output_channels: 2,
    });
    synth
}

/// One sine with an open filter and no sustain fall, so that levels are easy to predict.
fn sine_params() -> SynthParams {
    let mut params = SynthParams {
        osc_mix: 0.0,
        cutoff_hz: 20_000.0,
        resonance: 0.0,
        ..SynthParams::default()
    };
    params.osc1.wave = SynthWave::Sine;
    params.amp_envelope.sustain = 1.0;
    params.amp_envelope.release_s = 0.01;
    params
}

fn on(offset: u32, key: u8) -> Event {
    Event::NoteOn {
        offset,
        channel: 0,
        key,
        velocity: 127,
        id: PlayedNoteId::FIRST,
    }
}

fn off(offset: u32, key: u8) -> Event {
    Event::NoteOff {
        offset,
        channel: 0,
        key,
        id: PlayedNoteId::FIRST,
    }
}

fn cc(offset: u32, controller: u8, value: u8) -> Event {
    Event::MidiCc {
        offset,
        channel: 0,
        controller,
        value,
    }
}

/// Renders `frames` frames in blocks of `block`, with `events` placed by their offset from the
/// start of the whole stretch.
fn render(synth: &mut SynthProcessor, events: &[Event], frames: usize, block: usize) -> Vec<f32> {
    let mut left = vec![0.0; frames];
    let mut right = vec![0.0; frames];
    for (index, (l, r)) in left
        .chunks_mut(block)
        .zip(right.chunks_mut(block))
        .enumerate()
    {
        let start = (index * block) as u32;
        let end = start + l.len() as u32;
        let mut events_in = EventBuffer::new(events.len());
        for event in events {
            if (start..end).contains(&event.offset()) {
                events_in.push(shifted(*event, start)).unwrap();
            }
        }
        let mut events_out = EventBuffer::new(0);
        let mut ctx = test_context(l.len(), &events_in, &mut events_out);
        synth.process(
            &mut ctx,
            &mut AudioBuffers {
                side: &[],
                left: l,
                right: r,
            },
        );
    }
    assert_eq!(left, right, "the synth is mono");
    left
}

fn shifted(event: Event, by: u32) -> Event {
    let mut event = event;
    match &mut event {
        Event::ParamChange { offset, .. }
        | Event::NoteOn { offset, .. }
        | Event::NoteOff { offset, .. }
        | Event::MidiCc { offset, .. } => *offset -= by,
    }
    event
}

fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}

#[test]
fn a_note_starts_on_its_frame_and_is_silent_after_its_tail() {
    let mut synth = prepared(sine_params());
    let tail = synth.tail_samples() as usize;

    let out = render(&mut synth, &[on(100, 69), off(2_000, 69)], 4_000, 512);

    assert_eq!(peak(&out[..100]), 0.0);
    assert!(peak(&out[100..2_000]) > 0.2);
    assert!(peak(&out[2_000..2_200]) > 0.0);
    assert_eq!(peak(&out[2_000 + tail..]), 0.0);
}

#[test]
fn key_69_plays_at_440_hz() {
    let out = render(&mut prepared(sine_params()), &[on(0, 69)], 48_000, 512);

    let rises = out.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();

    assert!((439..=441).contains(&rises), "{rises}");
}

#[test]
fn the_block_size_does_not_change_the_output() {
    let params = SynthParams {
        filter_env_octaves: 3.0,
        resonance: 0.7,
        ..SynthParams::default()
    };
    let events = [
        on(0, 40),
        on(33, 64),
        Event::ParamChange {
            offset: 700,
            param: ParamId::Synth(SynthParam::CutoffHz),
            value: 500.0,
        },
        off(900, 40),
        on(901, 52),
        off(1_500, 64),
    ];

    let whole = render(&mut prepared(params.clone()), &events, 2_048, 2_048);

    for block in [1, 64, 512] {
        let split = render(&mut prepared(params.clone()), &events, 2_048, block);
        assert_eq!(split, whole, "blocks of {block}");
    }
}

#[test]
fn taking_over_voices_does_not_jump() {
    // Sixteen low notes use every voice, then sixteen more take them over one by one.
    let held = (0..16).map(|i| on(0, 24 + i));
    let taking = (0..16).map(|i| on(5_000 + u32::from(i) * 777, 40 + i));
    let events: Vec<Event> = held.chain(taking).collect();

    let out = render(&mut prepared(sine_params()), &events, 24_000, 512);

    let largest = out
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    // Sixteen sines no higher than key 55 (196 Hz) move less than this per frame. A voice that
    // started over from phase or level 0 would jump by up to a quarter.
    let bound = VOICE_LEVEL * 16.0 * (std::f64::consts::TAU * 196.0 / RATE) as f32;
    assert!(largest < bound, "{largest} against {bound}");
}

#[test]
fn a_seventeenth_note_takes_the_oldest_voice() {
    let mut synth = prepared(sine_params());
    let events: Vec<Event> = (0..17).map(|i| on(i, 40 + i as u8)).collect();

    render(&mut synth, &events, 64, 64);

    let keys: Vec<u8> = synth.voices.iter().map(|voice| voice.key).collect();
    assert!(!keys.contains(&40), "{keys:?}");
    assert!(keys.contains(&56), "{keys:?}");
}

#[test]
fn the_sustain_pedal_holds_a_released_note_until_it_is_lifted() {
    let events = [cc(0, 64, 127), on(0, 60), off(100, 60), cc(3_000, 64, 0)];

    let out = render(&mut prepared(sine_params()), &events, 6_000, 512);

    assert!(peak(&out[2_500..3_000]) > 0.2);
    assert_eq!(peak(&out[4_000..]), 0.0);
}

#[test]
fn all_notes_off_and_all_sound_off_silence_the_channel() {
    for controller in [120, 123] {
        let events = [on(0, 60), on(0, 67), cc(1_000, controller, 0)];

        let out = render(&mut prepared(sine_params()), &events, 4_000, 512);

        assert_eq!(peak(&out[2_000..]), 0.0, "controller {controller}");
    }
}

#[test]
fn the_synth_adds_to_its_input() {
    let mut synth = prepared(sine_params());
    let (mut left, mut right) = (vec![0.5; 64], vec![0.25; 64]);
    let (events_in, mut events_out) = (EventBuffer::new(0), EventBuffer::new(0));
    let mut ctx = test_context(64, &events_in, &mut events_out);

    synth.process(
        &mut ctx,
        &mut AudioBuffers {
            side: &[],
            left: &mut left,
            right: &mut right,
        },
    );

    assert_eq!((left, right), (vec![0.5; 64], vec![0.25; 64]));
}

#[test]
fn reset_silences_every_voice() {
    let mut synth = prepared(sine_params());
    render(&mut synth, &[on(0, 60)], 512, 512);

    synth.reset();

    assert_eq!(peak(&render(&mut synth, &[], 512, 512)), 0.0);
}

#[test]
fn extreme_settings_stay_finite() {
    let mut params = SynthParams {
        cutoff_hz: 20_000.0,
        resonance: 1.0,
        filter_env_octaves: 6.0,
        gain_db: 12.0,
        ..SynthParams::default()
    };
    params.osc2.octave = 2;
    let events: Vec<Event> = (0..16).map(|i| on(0, 112 + i)).collect();

    let out = render(&mut prepared(params), &events, 4_800, 512);

    assert!(out.iter().all(|sample| sample.is_finite()));
}

/// The same note under another ID, as a second note on its key arrives.
fn second(event: Event) -> Event {
    let other = PlayedNoteId::FIRST.next();
    match event {
        Event::NoteOn {
            offset,
            channel,
            key,
            velocity,
            ..
        } => Event::NoteOn {
            offset,
            channel,
            key,
            velocity,
            id: other,
        },
        Event::NoteOff {
            offset,
            channel,
            key,
            ..
        } => Event::NoteOff {
            offset,
            channel,
            key,
            id: other,
        },
        event => event,
    }
}

fn loudest(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |peak, s| peak.max(s.abs()))
}

#[test]
fn two_notes_on_one_key_each_have_their_own_voice() {
    let one = render(&mut prepared(sine_params()), &[on(0, 69)], 4_800, 512);
    let events = [on(0, 69), second(on(0, 69)), second(off(2_400, 69))];

    let two = render(&mut prepared(sine_params()), &events, 4_800, 512);

    let ratio = loudest(&two[1_000..2_400]) / loudest(&one[1_000..2_400]);
    assert!((ratio - 2.0).abs() < 0.01, "{ratio}");
    // The second released, the first is left as it was.
    for (after, alone) in two[3_000..].iter().zip(&one[3_000..]) {
        assert!((after - alone).abs() < 1e-6);
    }
}

#[test]
fn a_repeated_note_takes_over_the_voice_that_was_released() {
    let events = [on(0, 69), off(1_000, 69), second(on(1_000, 69))];
    let mut synth = prepared(sine_params());

    render(&mut synth, &events, 2_000, 512);

    let sounding = synth.voices.iter().filter(|voice| !voice.is_idle()).count();
    assert_eq!(sounding, 1);
}
