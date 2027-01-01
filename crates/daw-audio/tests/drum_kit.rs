//! The Drum Kit in a compiled project.

mod common;

use common::{SAMPLE_RATE, TestProject, note};
use daw_audio::{AudioEngine, QueueSizes, compile, engine_pair, offline_config};
use daw_model::{DeviceId, DeviceKind, OutputTarget, Pad, StockDevice, TrackId};

const FRAMES: usize = 512;

/// A kit with one long pad, and a note held for a second.
fn project() -> (TestProject, TrackId, DeviceId) {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let device = project.add_drum_kit(track, &[36], 48_000);
    project.place_midi(track, &[note(0, 1_920, 36)], &[], 0, 1_920);
    (project, track, device)
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |peak, s| peak.max(s.abs()))
}

#[test]
fn a_playhead_that_lands_inside_a_note_does_not_hit_the_pad() {
    let (project, ..) = project();
    let config = offline_config(SAMPLE_RATE);
    let (mut left, mut right) = (vec![0.0; FRAMES], vec![0.0; FRAMES]);

    let mut graph = compile(&project.state, &project.assets, config).unwrap();
    graph.process(0, &mut left, &mut right);
    assert!(peak(&left) > 0.1);

    let mut graph = compile(&project.state, &project.assets, config).unwrap();
    graph.process(1_000, &mut left, &mut right);
    assert!(peak(&left) == 0.0);
}

fn pad(project: &mut TestProject, device: DeviceId) -> &mut Pad {
    match &mut project.state.devices.get_mut(&device).unwrap().kind {
        DeviceKind::Stock(StockDevice::DrumKit(kit)) => kit.pads.get_mut(&36).unwrap(),
        other => panic!("not a Drum Kit: {other:?}"),
    }
}

fn ringing(engine: &mut AudioEngine) -> f32 {
    let mut output = vec![0.0_f32; FRAMES * 2];
    // Twice, so that a parameter has arrived.
    for _ in 0..2 {
        engine.fill(&mut output, 2);
    }
    peak(&output)
}

#[test]
fn a_pad_setting_keeps_the_sound_ringing_and_a_new_sound_cuts_it() {
    let (mut project, _, device) = project();
    let (mut controller, mut engine) = engine_pair(
        offline_config(SAMPLE_RATE),
        SAMPLE_RATE,
        QueueSizes::default(),
    )
    .unwrap();
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    assert!(ringing(&mut engine) > 0.1);

    pad(&mut project, device).gain_db = -6.0;
    controller.sync(&project.state, &project.assets).unwrap();
    assert!(ringing(&mut engine) > 0.1);

    pad(&mut project, device).layers[0].asset = project.add_pad_asset(100);
    project.load_pads(100);
    controller.sync(&project.state, &project.assets).unwrap();
    assert!(ringing(&mut engine) == 0.0);
}
