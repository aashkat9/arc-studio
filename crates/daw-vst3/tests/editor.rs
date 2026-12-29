//! A plugin's window: the calls that open, size and close it.

mod common;

#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

use common::Bundle;
use daw_vst3::{ViewSize, Vst3Instance};
use daw_vst3_test_plugin as plugin;

/// Stands for the window the host makes; the test plugin draws nothing into it.
const WINDOW: usize = 4_660;

fn size(width: u32, height: u32) -> ViewSize {
    ViewSize { width, height }
}

fn opened(bundle: &mut Bundle, class: &str) -> Vst3Instance {
    let mut instance = bundle.instance(class);
    instance.open_editor().unwrap();
    instance
}

#[test]
fn a_window_is_opened_and_closed_in_order() {
    let mut bundle = Bundle::new();
    let mut instance = opened(&mut bundle, plugin::TWIN_EDITOR);

    instance.set_editor_scale(2.0);
    assert_eq!(instance.editor_size(), Some(size(400, 300)));
    instance.attach_editor(WINDOW).unwrap();
    assert_eq!(instance.editor_size(), Some(size(400, 300)));
    instance.close_editor();
    instance.close_editor();

    assert_eq!(
        bundle.probe.take_calls(),
        [
            "view.create",
            "view.isPlatformTypeSupported",
            "view.setFrame",
            "view.setContentScaleFactor 2",
            "view.getSize",
            "view.attached 4660",
            "view.getSize",
            "view.removed",
            "view.clearFrame",
            "view.released",
        ]
    );
    assert_eq!(instance.editor_size(), None);
}

#[test]
fn a_plugin_without_a_window_is_an_error() {
    let mut bundle = Bundle::new();
    let mut instance = bundle.instance(plugin::TWIN_GAIN);

    assert!(instance.open_editor().is_err());
    assert!(instance.attach_editor(WINDOW).is_err());
    assert_eq!(instance.editor_size(), None);
}

/// Fix 13.
#[test]
fn a_window_without_a_size_opens_and_is_asked_again() {
    let mut bundle = Bundle::new();
    let mut instance = opened(&mut bundle, plugin::TWIN_EDITOR_LATE_SIZE);

    assert_eq!(instance.editor_size(), None);
    instance.attach_editor(WINDOW).unwrap();

    assert_eq!(instance.editor_size(), Some(size(400, 300)));
}

/// Fix 15.
#[test]
fn a_refused_frame_or_scale_does_not_stop_the_window() {
    let mut bundle = Bundle::new();
    let mut instance = opened(&mut bundle, plugin::TWIN_EDITOR_REFUSES);

    instance.set_editor_scale(1.5);

    instance.attach_editor(WINDOW).unwrap();
}

/// Fix 16.
#[test]
fn a_view_that_was_not_attached_is_not_removed() {
    let mut bundle = Bundle::new();
    let mut instance = opened(&mut bundle, plugin::TWIN_EDITOR_ATTACH_FAILS);

    assert!(instance.attach_editor(WINDOW).is_err());
    instance.close_editor();

    let calls = bundle.probe.take_calls();
    assert!(calls.contains(&"view.released".to_owned()), "{calls:?}");
    assert!(!calls.contains(&"view.removed".to_owned()), "{calls:?}");
}

#[test]
fn the_user_resizes_within_what_the_view_allows() {
    let mut bundle = Bundle::new();
    let mut instance = opened(&mut bundle, plugin::TWIN_EDITOR);
    instance.attach_editor(WINDOW).unwrap();

    assert!(instance.can_resize_editor());
    assert_eq!(
        instance.adjust_editor_size(size(10, 900)),
        Some(size(200, 900))
    );
    assert!(instance.set_editor_size(size(640, 480)));
    assert_eq!(instance.editor_size(), Some(size(640, 480)));

    let fixed = opened(&mut bundle, plugin::TWIN_EDITOR_FIXED);
    assert!(!fixed.can_resize_editor());
}

#[test]
fn a_view_resizes_from_inside_attached_but_not_from_inside_on_size() {
    let mut bundle = Bundle::new();
    let mut instance = opened(&mut bundle, plugin::TWIN_EDITOR_RESIZES);
    let _ = bundle.probe.take_calls();

    instance.attach_editor(WINDOW).unwrap();

    assert_eq!(
        bundle.probe.take_calls(),
        [
            "view.attached 4660",
            "view.onSize 500x400",
            "view.asked 600x500 refused",
            "view.asked 500x400 ok",
        ]
    );
    assert!(bundle.wakes.load(std::sync::atomic::Ordering::SeqCst) > 0);
    assert_eq!(instance.update().editor_size, Some(size(500, 400)));
    assert_eq!(instance.update().editor_size, None);
}

#[test]
fn a_view_that_asks_from_another_thread_is_refused() {
    let mut bundle = Bundle::new();
    let mut instance = opened(&mut bundle, plugin::TWIN_EDITOR);
    instance.attach_editor(WINDOW).unwrap();
    let _ = bundle.probe.take_calls();

    let mut answer = 0;
    bundle
        .probe
        .on_foreign_thread(|| answer = bundle.probe.resize_view(500, 400));

    assert_ne!(answer, 0);
    assert!(bundle.probe.take_calls().is_empty());
    assert_eq!(instance.update().editor_size, None);
    // The same call from here is taken.
    assert_eq!(bundle.probe.resize_view(500, 400), 0);
    assert_eq!(instance.update().editor_size, Some(size(500, 400)));
}

#[test]
fn a_size_that_cannot_be_is_no_size() {
    let mut bundle = Bundle::new();
    let mut instance = opened(&mut bundle, plugin::TWIN_EDITOR);
    instance.attach_editor(WINDOW).unwrap();

    for (width, height) in [(0, 300), (-4, 300), (400, i32::MAX)] {
        assert_ne!(bundle.probe.resize_view(width, height), 0);
    }
    assert_eq!(instance.update().editor_size, None);
}

#[test]
fn dropping_a_plugin_closes_its_window_first() {
    let mut bundle = Bundle::new();
    let mut instance = opened(&mut bundle, plugin::TWIN_EDITOR);
    instance.attach_editor(WINDOW).unwrap();
    let _ = bundle.probe.take_calls();

    drop(instance);

    assert_eq!(
        bundle.probe.take_calls(),
        [
            "view.removed",
            "view.clearFrame",
            "view.released",
            "twin.terminate"
        ]
    );
    assert_eq!(bundle.probe.live_objects(), 0);
}

/// Fix 17.
#[cfg(target_os = "linux")]
#[test]
fn closing_drops_the_timer_a_window_left_behind() {
    let mut bundle = Bundle::new();
    let mut instance = opened(&mut bundle, plugin::TWIN_EDITOR_LEAVES_TIMERS);
    instance.attach_editor(WINDOW).unwrap();
    let _ = bundle.probe.take_calls();

    let list = instance.editor_run_loop().unwrap();
    list.run_due(Instant::now() + Duration::from_secs(1));
    assert_eq!(bundle.probe.take_calls(), ["view.timer"]);
    instance.close_editor();

    assert_eq!(
        bundle.probe.take_calls(),
        [
            "view.removed",
            "view.clearFrame",
            "view.timerReleased",
            "view.released"
        ]
    );
}
