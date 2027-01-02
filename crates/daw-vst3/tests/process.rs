//! Audio through the processor, against the test plugin.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(debug_assertions)]
use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use common::{Bundle, CONFIG};
use daw_vst3::{ProcessError, Transport, Vst3Instance, Vst3Processor};
use daw_vst3_test_plugin as plugin;
#[cfg(debug_assertions)]
use daw_vst3_test_plugin::HandlerCall;

// A release build of `assert_no_alloc` has no checks.
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOCATOR: AllocDisabler = AllocDisabler;

const FRAMES: usize = 512;

/// An activated plugin. The processor is declared first, so it is dropped first.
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

/// One block with `left` and `right` at those levels.
fn block(running: &mut Running, left: f32, right: f32) -> (Vec<f32>, Vec<f32>) {
    let (mut left, mut right) = (vec![left; FRAMES], vec![right; FRAMES]);
    running
        .processor
        .process(
            &Transport::default(),
            &mut left,
            &mut right,
            std::iter::empty(),
        )
        .unwrap();
    (left, right)
}

#[test]
fn a_parameter_changes_at_its_frame() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    assert!(gain.processor.set_param(0, 0, 0.25));
    assert!(gain.processor.set_param(100, 0, 1.0));
    let (left, right) = block(&mut gain, 0.5, 0.5);

    assert_eq!(left, right);
    assert_eq!(left[..100], [0.25; 100]);
    assert_eq!(left[100..], [1.0; FRAMES - 100]);
}

#[test]
fn notes_start_and_end_at_their_frames() {
    let mut bundle = Bundle::new();
    let mut synth = run(&mut bundle, plugin::SYNTH);

    assert!(synth.processor.note_on(10, 3, 60, 0.5, 1));
    assert!(synth.processor.note_on(20, 0, 64, 0.25, 2));
    assert!(synth.processor.note_off(30, 3, 60, 1));
    let (left, _) = block(&mut synth, 0.0, 0.0);

    let levels = [left[9], left[10], left[19], left[20], left[29], left[30]];
    assert_eq!(levels, [0.0, 0.5, 0.5, 0.75, 0.75, 0.25]);
    assert_eq!(
        bundle.probe.take_calls(),
        [
            "processor.setProcessing 1",
            "synth.noteOn 10 3 60 0.5 1",
            "synth.noteOn 20 0 64 0.25 2",
            "synth.noteOff 30 3 60 0 1",
        ]
    );
    assert_eq!(block(&mut synth, 0.0, 0.0).0, [0.25; FRAMES]);
}

#[test]
fn a_mono_plugin_hears_both_sides() {
    let mut bundle = Bundle::new();
    let mut mono = run(&mut bundle, plugin::MONO);

    let (left, right) = block(&mut mono, 0.25, 0.75);

    assert_eq!((left, right), (vec![0.5; FRAMES], vec![0.5; FRAMES]));
}

#[test]
fn a_plugin_without_set_processing_plays() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::NO_SET_PROCESSING);

    assert_eq!(block(&mut gain, 0.5, 0.5).0, [0.5; FRAMES]);
}

#[test]
fn inactive_buses_have_memory() {
    let mut bundle = Bundle::new();
    let mut aux = run(&mut bundle, plugin::AUX_BUSES);

    // The plugin writes to every bus, so the second block shows the extra input silent again.
    assert_eq!(block(&mut aux, 0.5, 0.5).0, [0.5; FRAMES]);
    assert_eq!(block(&mut aux, 0.25, 0.25).0, [0.25; FRAMES]);
}

#[test]
fn the_context_is_always_complete() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::NEEDS_CONTEXT);

    for tempo in [0.0, f64::NAN] {
        let transport = Transport {
            tempo,
            time_signature: (0, 0),
            ..Transport::default()
        };
        let (mut left, mut right) = ([0.5; FRAMES], [0.5; FRAMES]);
        let result = gain
            .processor
            .process(&transport, &mut left, &mut right, std::iter::empty());
        assert_eq!(result, Ok(()));
    }
}

#[test]
fn a_flush_shows_no_buses() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    assert!(gain.processor.set_param(300, 0, 1.0));
    assert_eq!(gain.processor.flush(), Ok(()));

    assert!(bundle.probe.take_calls().is_empty(), "it is not started");
    assert_eq!(block(&mut gain, 0.5, 0.5).0, [1.0; FRAMES]);
}

#[test]
fn a_failed_block_is_not_sent_again() {
    let mut bundle = Bundle::new();
    let mut failing = run(&mut bundle, plugin::FAILS_PROCESS);
    assert!(failing.processor.note_on(0, 0, 60, 1.0, 1));
    assert!(failing.processor.set_param(0, 0, 1.0));

    for _ in 0..2 {
        let (mut left, mut right) = ([0.5; FRAMES], [0.25; FRAMES]);
        let result = failing.processor.process(
            &Transport::default(),
            &mut left,
            &mut right,
            std::iter::empty(),
        );
        assert!(matches!(result, Err(ProcessError::Failed(_))), "{result:?}");
        assert_eq!((left, right), ([0.5; FRAMES], [0.25; FRAMES]));
    }

    assert_eq!(
        bundle.probe.take_calls(),
        [
            "processor.setProcessing 1",
            "processor.process 1 1",
            "processor.process 0 0",
        ]
    );
}

#[test]
fn an_offset_past_the_block_is_its_last_frame() {
    let mut bundle = Bundle::new();
    let mut synth = run(&mut bundle, plugin::SYNTH);
    let mut gain = run(&mut bundle, plugin::GAIN);

    assert!(synth.processor.note_on(FRAMES as u32, 0, 60, 0.5, 1));
    assert!(synth.processor.note_on(u32::MAX, 0, 62, 0.25, 1));
    assert!(gain.processor.set_param(FRAMES as u32, 0, 0.25));
    assert!(gain.processor.set_param(u32::MAX, 0, 1.0));
    let (notes, _) = block(&mut synth, 0.0, 0.0);
    let (level, _) = block(&mut gain, 0.5, 0.5);

    assert_eq!((notes[FRAMES - 2], notes[FRAMES - 1]), (0.0, 0.75));
    assert_eq!((level[FRAMES - 2], level[FRAMES - 1]), (0.5, 1.0));
}

#[test]
fn bad_blocks_are_refused() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);
    let transport = Transport::default();

    for (left, right) in [(FRAMES, FRAMES - 1), (FRAMES + 1, FRAMES + 1)] {
        let (mut left, mut right) = (vec![0.5; left], vec![0.5; right]);
        let result = gain
            .processor
            .process(&transport, &mut left, &mut right, std::iter::empty());
        assert_eq!(result, Err(ProcessError::BadBlock));
        assert!(left.iter().chain(&right).all(|sample| *sample == 0.5));
    }
    assert_eq!(
        gain.processor
            .process(&transport, &mut [], &mut [], std::iter::empty()),
        Ok(())
    );
}

#[test]
fn bad_values_are_refused() {
    let mut bundle = Bundle::new();
    let mut synth = run(&mut bundle, plugin::SYNTH);

    assert!(!synth.processor.note_on(0, 16, 60, 1.0, 1));
    assert!(!synth.processor.note_on(0, 0, 128, 1.0, 1));
    assert!(!synth.processor.note_on(0, 0, 60, f32::NAN, 1));
    assert!(!synth.processor.note_off(0, 16, 60, 1));
    assert!(!synth.processor.set_param(0, 0, f64::NAN));
    assert_eq!(synth.processor.take_refused(), 0, "no list was full");
}

#[test]
fn output_marked_silent_is_silent() {
    let mut bundle = Bundle::new();
    let mut silent = run(&mut bundle, plugin::SILENT_FLAG);

    assert_eq!(block(&mut silent, 0.5, 0.5).0, [0.0; FRAMES]);
}

#[test]
fn stopping_starts_again_with_the_next_block() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    block(&mut gain, 0.0, 0.0);
    gain.processor.stop();
    gain.processor.stop();
    block(&mut gain, 0.0, 0.0);

    assert_eq!(
        bundle.probe.take_calls(),
        [
            "processor.setProcessing 1",
            "processor.setProcessing 0",
            "processor.setProcessing 1",
        ]
    );
}

#[test]
fn the_plugin_reports_its_meter() {
    let mut bundle = Bundle::new();
    let mut gain = run(&mut bundle, plugin::GAIN);

    block(&mut gain, 0.25, -0.5);
    let mut changed = Vec::new();
    gain.processor
        .output_params(|id, value| changed.push((id, value)));

    assert_eq!(changed, [(2, 0.5)]);
}

/// Every kind of work the audio thread does, with the lists, queues and tables full.
#[cfg(debug_assertions)]
struct AudioWork {
    gain: Vst3Processor,
    synth: Vst3Processor,
    failing: Vst3Processor,
    flooding: Vst3Processor,
    calling: Vst3Processor,
    flooded: Vst3Processor,
    /// Its window has made more edits than the queue holds. It is the newest, so the calls
    /// the plugins make from `process` reach its handler.
    edited: Vst3Processor,
}

#[cfg(debug_assertions)]
impl AudioWork {
    /// The instances stay on this thread, and have to outlive the work.
    fn new(bundle: &mut Bundle) -> (Vec<Vst3Instance>, Self) {
        let mut instances = Vec::new();
        let mut processor = |class| {
            let running = run(bundle, class);
            instances.push(running.instance);
            running.processor
        };
        let work = Self {
            synth: processor(plugin::SYNTH),
            failing: processor(plugin::FAILS_PROCESS),
            flooding: processor(plugin::OUTPUT_FLOOD),
            gain: processor(plugin::GAIN),
            calling: processor(plugin::CALLS_FROM_AUDIO),
            flooded: processor(plugin::MESSAGE_FLOOD),
            edited: processor(plugin::GAIN),
        };
        for step in 0..1100 {
            let value = f64::from(step) / 1100.0;
            assert_eq!(bundle.probe.handler(HandlerCall::Perform, 0, value), 0);
        }
        (instances, work)
    }

    /// Run it where nothing may allocate.
    fn drive(&mut self, left: &mut [f32], right: &mut [f32]) {
        let transport = Transport::default();
        assert!(self.edited.apply_edits(|_| {}));
        for round in 0..2000_u32 {
            let offset = round % FRAMES as u32;
            self.gain.set_param(offset, 0, 0.5);
            assert!(self.gain.controller(offset, 0, 1, 0.5));
            assert!(self.synth.controller(offset, 0, 7, 0.5));
            self.synth.note_on(offset, 0, 60, 0.5, 1);
            self.synth.note_off(FRAMES as u32 - 1, 0, 60, 1);
            for running in [&mut self.gain, &mut self.synth, &mut self.edited] {
                let result = running.process(&transport, left, right, std::iter::empty());
                assert_eq!(result, Ok(()));
                running.output_params(|_, _| {});
            }
        }
        // The first calls fill the pool; the later ones find no free message.
        for _ in 0..3 {
            for running in [&mut self.calling, &mut self.flooded] {
                assert_eq!(
                    running.process(&transport, left, right, std::iter::empty()),
                    Ok(())
                );
            }
        }
        self.gain.flush().unwrap();
        self.gain.stop();
        assert!(
            self.failing
                .process(&transport, left, right, std::iter::empty())
                .is_err()
        );

        for _ in 0..3000 {
            self.synth.note_on(0, 0, 60, 0.5, 1);
        }
        for id in 0..1100 {
            self.gain.set_param(0, id, 0.5);
        }
        for running in [&mut self.gain, &mut self.synth, &mut self.flooding] {
            let result = running.process(&transport, left, right, std::iter::empty());
            assert_eq!(result, Ok(()));
            assert!(running.take_refused() > 0);
            let result = running.process(&transport, left, right, std::iter::empty());
            assert_eq!(result, Ok(()));
        }
    }
}

/// The plugin library has its own allocator, so only the host's side is checked.
#[cfg(debug_assertions)]
#[test]
fn processing_never_allocates() {
    let mut bundle = Bundle::new();
    let (_instances, mut work) = AudioWork::new(&mut bundle);
    let (mut left, mut right) = (vec![0.5_f32; FRAMES], vec![0.5_f32; FRAMES]);

    std::thread::scope(|scope| {
        scope.spawn(|| assert_no_alloc(|| work.drive(&mut left, &mut right)));
    });
}

/// Rust sets a thread it did not start up on first use, which may allocate.
#[cfg(debug_assertions)]
#[test]
fn nothing_allocates_on_a_foreign_thread() {
    let mut bundle = Bundle::new();
    let (_instances, mut work) = AudioWork::new(&mut bundle);
    let (mut left, mut right) = (vec![0.5_f32; FRAMES], vec![0.5_f32; FRAMES]);

    bundle
        .probe
        .on_foreign_thread(|| assert_no_alloc(|| work.drive(&mut left, &mut right)));
}

/// No time is measured: the plugin answers only if blocks ran while the main thread was
/// inside it.
#[test]
fn audio_goes_on_while_the_main_thread_is_stuck() {
    let mut bundle = Bundle::new();
    let mut waiting = run(&mut bundle, plugin::WAITS_FOR_BLOCKS);
    let done = AtomicBool::new(false);
    let processor = &mut waiting.processor;

    let text = std::thread::scope(|scope| {
        scope.spawn(|| {
            let (mut left, mut right) = ([0.0; FRAMES], [0.0; FRAMES]);
            while !done.load(Ordering::SeqCst) {
                processor
                    .process(
                        &Transport::default(),
                        &mut left,
                        &mut right,
                        std::iter::empty(),
                    )
                    .unwrap();
            }
        });
        let text = waiting.instance.value_text(0, 0.25);
        done.store(true, Ordering::SeqCst);
        text
    });

    assert_eq!(text.as_deref(), Some("0.25"));
}
