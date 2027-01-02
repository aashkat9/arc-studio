//! That a message sent from any thread reaches the other part of the plugin.

mod common;

use std::sync::atomic::Ordering;

use common::{Bundle, CONFIG};
use daw_vst3::{Transport, Vst3Instance, Vst3Processor};
use daw_vst3_test_plugin as plugin;

/// What of the flood's 100 messages fits: the pool holds 64, one of which is being sent.
const DELIVERED: usize = 63;
/// The others, the one that was too big, and the plugin's own.
const LOST: u32 = 100 - DELIVERED as u32 + 2;

fn run(bundle: &mut Bundle, class: &str) -> (Vst3Instance, Vst3Processor) {
    let mut instance = bundle.instance(class);
    let processor = instance.activate(CONFIG, &[]).unwrap().processor;
    let _ = bundle.probe.take_calls();
    (instance, processor)
}

/// One block on a thread of its own, as the audio thread runs it.
fn block(processor: &mut Vst3Processor) {
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let (mut left, mut right) = (vec![0.5; 64], vec![0.5; 64]);
            processor
                .process(
                    &Transport::default(),
                    &mut left,
                    &mut right,
                    std::iter::empty(),
                )
                .unwrap();
        });
    });
}

fn notified(bundle: &Bundle) -> Vec<String> {
    let mut calls = bundle.probe.take_calls();
    calls.retain(|call| call.contains(".notify "));
    calls
}

#[test]
fn a_message_from_audio_arrives_as_it_was_sent() {
    let mut bundle = Bundle::new();
    let (mut instance, mut processor) = run(&mut bundle, plugin::CALLS_FROM_AUDIO);
    let woken = bundle.wakes.load(Ordering::SeqCst);

    block(&mut processor);
    assert_eq!(
        notified(&bundle),
        Vec::<String>::new(),
        "not from the audio thread"
    );
    assert!(bundle.wakes.load(Ordering::SeqCst) > woken);

    let requests = instance.update();
    // One object was sent twice, changed in between.
    assert_eq!(
        notified(&bundle),
        ["controller.notify audio 1", "controller.notify audio 2"]
    );
    assert!(requests.restart);
    assert!(requests.dirty);
    assert_eq!(requests.lost_messages, 0);
}

#[test]
fn answers_wait_for_the_next_update() {
    let mut bundle = Bundle::new();
    let (mut instance, mut processor) = run(&mut bundle, plugin::CALLS_FROM_AUDIO);
    block(&mut processor);

    instance.update();
    assert_eq!(notified(&bundle).len(), 2, "no answer yet");

    instance.update();
    assert_eq!(notified(&bundle), ["component.notify answer 0"]);
}

#[test]
fn messages_come_before_requests() {
    let mut bundle = Bundle::new();
    let (mut instance, mut processor) = run(&mut bundle, plugin::MESSAGE_FLOOD);
    block(&mut processor);

    // The controller asks for a restart when the first message reaches it.
    assert!(instance.update().restart);
}

#[test]
fn a_flood_is_counted() {
    let mut bundle = Bundle::new();
    let (mut instance, mut processor) = run(&mut bundle, plugin::MESSAGE_FLOOD);

    for round in 0..2 {
        block(&mut processor);
        assert_eq!(instance.update().lost_messages, LOST, "round {round}");
        assert_eq!(notified(&bundle).len(), DELIVERED, "round {round}");
    }
}
