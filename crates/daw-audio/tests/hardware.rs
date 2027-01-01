//! Needs a sound card, so it is ignored by default:
//! `cargo test -p daw-audio --locked -- --ignored`

mod common;

use std::thread;
use std::time::Duration;

use daw_audio::{CpalBackend, LiveOptions, QueueSizes, engine_pair, offline_config};
use daw_model::OutputTarget;

use common::{SAMPLE_RATE, TestProject, sine_audio};

#[test]
#[ignore = "plays through the default output device"]
fn the_default_device_plays_for_two_seconds_without_a_glitch() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(
        track,
        sine_audio(1_000.0, 0.1, 96_000, SAMPLE_RATE),
        0,
        4_000,
    );

    let backend = CpalBackend::open(&LiveOptions::default(), 48_000).unwrap();
    let (mut controller, engine) = engine_pair(
        offline_config(48_000),
        backend.output_rate(),
        QueueSizes::default(),
    )
    .unwrap();
    controller.sync(&project.state, &project.assets).unwrap();
    let _stream = backend.start(engine).unwrap();
    controller.play();

    for _ in 0..20 {
        thread::sleep(Duration::from_millis(100));
        controller
            .maintain(&project.state, &project.assets)
            .unwrap();
    }

    assert!(controller.transport().position_samples > 40_000);
    assert_eq!(controller.health().xrun_count, 0);
}
