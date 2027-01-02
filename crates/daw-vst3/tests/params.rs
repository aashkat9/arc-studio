//! That a plugin's controller and processor agree, and what a plugin asks of the host.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};

use common::{Bundle, CONFIG};
use daw_vst3::{ParamEdit, Requests, StateSource, Transport, Vst3Instance, Vst3Processor};
use daw_vst3_test_plugin as plugin;
use daw_vst3_test_plugin::HandlerCall;

const FRAMES: usize = 512;
/// The flags of `restartComponent`.
const RELOAD: u32 = 1;
const IO_CHANGED: u32 = 2;
const VALUES_CHANGED: u32 = 4;
const LATENCY_CHANGED: u32 = 8;
const TITLES_CHANGED: u32 = 16;
const MIDI_MAP_CHANGED: u32 = 32;

struct Running {
    processor: Vst3Processor,
    instance: Vst3Instance,
}

fn run(bundle: &mut Bundle, class: &str) -> Running {
    let mut instance = bundle.instance(class);
    let processor = instance.activate(CONFIG, &[]).unwrap().processor;
    let _ = bundle.probe.take_calls();
    Running {
        processor,
        instance,
    }
}

/// One block of 0.5 after the window's edits.
fn block(processor: &mut Vst3Processor) -> Vec<f32> {
    processor.apply_edits(|_| {});
    let (mut left, mut right) = (vec![0.5; FRAMES], vec![0.5; FRAMES]);
    processor
        .process(
            &Transport::default(),
            &mut left,
            &mut right,
            std::iter::empty(),
        )
        .unwrap();
    left
}

fn controller_gain(instance: &mut Vst3Instance) -> f64 {
    instance.param_values()[0].1
}

/// The processor's Gain, heard, is the controller's.
fn assert_agreed(running: &mut Running, gain: f64) {
    assert_eq!(
        block(&mut running.processor)[FRAMES - 1],
        gain as f32,
        "processor"
    );
    assert_eq!(controller_gain(&mut running.instance), gain, "controller");
}

fn edit(bundle: &Bundle, value: f64) {
    assert_eq!(bundle.probe.handler(HandlerCall::Begin, 0, 0.0), 0);
    assert_eq!(bundle.probe.handler(HandlerCall::Perform, 0, value), 0);
    assert_eq!(bundle.probe.handler(HandlerCall::End, 0, 0.0), 0);
}

#[test]
fn requests_arrive_from_any_thread() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    std::thread::scope(|scope| {
        scope.spawn(|| {
            let flags = LATENCY_CHANGED | VALUES_CHANGED | TITLES_CHANGED;
            bundle.probe.handler(HandlerCall::Restart, flags, 0.0);
            bundle.probe.handler(HandlerCall::Dirty, 0, 0.0);
        });
    });

    let wanted = Requests {
        editor_size: None,
        restart: true,
        values_changed: true,
        texts_changed: true,
        dirty: true,
        lost_messages: 0,
    };
    assert_eq!(gain.instance.update(), wanted);
    assert_eq!(gain.instance.update(), Requests::default());

    bundle.probe.handler(HandlerCall::Restart, IO_CHANGED, 0.0);
    assert!(gain.instance.update().restart);
}

#[test]
fn a_wake_comes_once_until_update() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);
    let woken = |bundle: &Bundle| bundle.wakes.load(Ordering::SeqCst);
    let before = woken(&bundle);

    bundle.probe.handler(HandlerCall::Dirty, 0, 0.0);
    bundle.probe.handler(HandlerCall::Dirty, 0, 0.0);
    assert_eq!(woken(&bundle), before + 1);

    gain.instance.update();
    bundle.probe.handler(HandlerCall::Dirty, 0, 0.0);
    assert_eq!(woken(&bundle), before + 2);
}

#[test]
fn reloading_is_refused() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    let result = bundle
        .probe
        .handler(HandlerCall::Restart, RELOAD | LATENCY_CHANGED, 0.0);

    assert_ne!(result, 0);
    assert!(gain.instance.update().restart, "the other flags are kept");
}

#[test]
fn a_card_value_reaches_the_controller() {
    for class in [plugin::GAIN, plugin::FALSE_RESULTS] {
        let mut bundle = Bundle::new();
        let mut gain = run(&mut bundle, class);

        assert!(gain.processor.set_param(0, 0, 0.25));
        assert!(gain.processor.set_param(0, 1, 0.75));
        block(&mut gain.processor);
        gain.instance.update();

        assert_agreed(&mut gain, 0.25);
        // A refusal of one value must not stop the next.
        assert_eq!(gain.instance.param_values()[1].1, 0.75, "{class}");
    }
}

#[test]
fn a_window_edit_reaches_the_processor() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    edit(&bundle, 0.25);
    let mut seen = Vec::new();
    assert!(gain.processor.apply_edits(|edit| seen.push(edit)));
    block(&mut gain.processor);
    gain.instance.update();

    assert_eq!(
        seen,
        [
            ParamEdit::Begin { id: 0 },
            ParamEdit::Value { id: 0, value: 0.25 },
            ParamEdit::End { id: 0 },
        ]
    );
    let calls = bundle.probe.take_calls();
    assert!(
        !calls
            .iter()
            .any(|call| call.starts_with("controller.setParamNormalized 0 ")),
        "the controller has it already: {calls:?}"
    );
    assert_agreed(&mut gain, 0.25);
}

#[test]
fn an_older_card_value_does_not_undo_an_edit() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    assert!(gain.processor.set_param(0, 0, 0.25));
    block(&mut gain.processor);
    edit(&bundle, 0.75);
    gain.instance.update();
    block(&mut gain.processor);
    gain.instance.update();

    assert_agreed(&mut gain, 0.75);
}

#[test]
fn an_edit_from_another_thread_counts() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    std::thread::scope(|scope| {
        scope.spawn(|| {
            assert_ne!(bundle.probe.handler(HandlerCall::Begin, 0, 0.0), 0);
            assert_eq!(bundle.probe.handler(HandlerCall::Perform, 0, 0.25), 0);
        });
    });
    gain.instance.update();

    assert_agreed(&mut gain, 0.25);
}

#[test]
fn edits_survive_a_full_ring() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    bundle.probe.handler(HandlerCall::Begin, 0, 0.0);
    for step in 0..3000 {
        bundle
            .probe
            .handler(HandlerCall::Perform, 0, f64::from(step) / 4096.0);
    }
    bundle.probe.handler(HandlerCall::End, 0, 0.0);

    assert!(!gain.processor.apply_edits(|_| {}), "the end was lost");
    assert!(gain.processor.apply_edits(|_| {}), "it is told once");
    gain.instance.update();
    assert_agreed(&mut gain, 2999.0 / 4096.0);
}

#[test]
fn edits_survive_a_restart() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    edit(&bundle, 0.25);
    drop(gain.processor);
    bundle.probe.handler(HandlerCall::Perform, 0, 0.75);
    gain.processor = gain.instance.activate(CONFIG, &[]).unwrap().processor;
    gain.instance.update();

    assert_agreed(&mut gain, 0.75);
}

#[test]
fn an_edit_left_in_the_ring_reaches_the_next_processor() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    edit(&bundle, 0.25);
    drop(gain.processor);
    gain.processor = gain.instance.activate(CONFIG, &[]).unwrap().processor;

    assert_agreed(&mut gain, 0.25);
}

#[test]
fn output_values_reach_the_controller() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    block(&mut gain.processor);
    gain.instance.update();

    assert_eq!(gain.instance.param_values()[2], (2, 0.5));
}

#[test]
fn project_values_are_applied_before_the_first_block() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);
    let mut flushes = 0;

    // More parameters than one call takes; the plugin ignores the ones it does not have.
    for id in (0..3000).rev() {
        while !gain.processor.set_param(0, id, 0.25) {
            gain.processor.flush().unwrap();
            flushes += 1;
        }
    }
    gain.processor.flush().unwrap();
    gain.instance.update();

    assert!(flushes > 0);
    assert_agreed(&mut gain, 0.25);
}

#[test]
fn a_loaded_state_reaches_both() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);
    assert!(gain.processor.set_param(0, 0, 0.25));
    block(&mut gain.processor);
    let preset = gain.instance.save_state().unwrap().unwrap();
    drop(gain.processor);
    // Waiting edits belong to the state being replaced.
    bundle.probe.handler(HandlerCall::Perform, 0, 0.75);

    gain.instance
        .load_state(&preset, StateSource::Project)
        .unwrap();
    gain.processor = gain.instance.activate(CONFIG, &[]).unwrap().processor;
    gain.instance.update();

    assert_agreed(&mut gain, 0.25);
}

#[test]
fn both_agree_after_a_race() {
    const ROUNDS: u32 = 2000;
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);
    let done = AtomicBool::new(false);
    let processor = &mut gain.processor;

    std::thread::scope(|scope| {
        scope.spawn(|| {
            for round in 0..ROUNDS {
                processor.apply_edits(|_| {});
                processor.set_param(0, 0, f64::from(round % 64) / 128.0);
                block(processor);
            }
            done.store(true, Ordering::SeqCst);
        });
        let mut round = 0;
        while round < ROUNDS || !done.load(Ordering::SeqCst) {
            if round < ROUNDS {
                let value = 0.5 + f64::from(round % 64) / 128.0;
                bundle.probe.handler(HandlerCall::Perform, 0, value);
            }
            gain.instance.update();
            round += 1;
        }
    });
    block(&mut gain.processor);
    gain.instance.update();
    block(&mut gain.processor);
    gain.instance.update();

    let value = controller_gain(&mut gain.instance);
    assert_agreed(&mut gain, value);
}

#[test]
fn a_controller_moves_its_parameter() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    assert!(gain.processor.controller(100, 0, 1, 1.0));
    let out = block(&mut gain.processor);
    gain.instance.update();

    assert_eq!((out[99], out[100]), (0.5, 1.0));
    assert_eq!(controller_gain(&mut gain.instance), 1.0);

    let mut synth = run(&mut bundle, plugin::SYNTH);
    assert!(synth.processor.note_on(0, 0, 60, 1.0, 1));
    assert!(synth.processor.controller(100, 3, 7, 0.25));
    let out = block(&mut synth.processor);
    synth.instance.update();

    assert_eq!((out[99], out[100]), (1.0, 0.25));
    assert_eq!(synth.instance.param_values(), [(0, 0.25)]);
}

#[test]
fn an_unmapped_controller_does_nothing() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    // Controller 2 is only mapped on another bus and on a channel that does not exist.
    assert!(gain.processor.controller(0, 0, 2, 1.0));
    assert!(!gain.processor.controller(0, 16, 1, 1.0));
    assert!(!gain.processor.controller(0, 0, 130, 1.0));
    assert!(!gain.processor.controller(0, 0, 1, f64::NAN));

    assert_eq!(block(&mut gain.processor)[0], 0.5);
}

#[test]
fn a_changed_map_is_used() {
    let mut bundle = Bundle::new();
    let mut synth = run(&mut bundle, plugin::SYNTH);
    assert!(synth.processor.note_on(0, 0, 60, 1.0, 1));
    bundle.probe.map_controller(11);

    bundle
        .probe
        .handler(HandlerCall::Restart, MIDI_MAP_CHANGED, 0.0);
    synth.instance.update();
    assert!(synth.processor.controller(0, 0, 7, 0.0));
    assert_eq!(block(&mut synth.processor)[0], 1.0, "7 is free again");
    assert!(synth.processor.controller(0, 0, 11, 0.5));

    assert_eq!(block(&mut synth.processor)[0], 0.5);
}

#[test]
fn a_processor_says_whether_something_waits() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);
    assert!(!gain.processor.has_pending());

    assert!(gain.processor.set_param(0, 0, 0.25));
    assert!(gain.processor.has_pending());
    gain.processor.flush().unwrap();
    assert!(!gain.processor.has_pending());

    assert!(gain.processor.note_on(0, 0, 60, 0.5, 1));
    assert!(gain.processor.has_pending());
    gain.processor.flush().unwrap();
    assert!(!gain.processor.has_pending());

    edit(&bundle, 0.75);
    assert!(gain.processor.has_pending());
    gain.processor.apply_edits(|_| {});
    assert!(gain.processor.has_pending());
    gain.processor.flush().unwrap();
    assert!(!gain.processor.has_pending());
}
