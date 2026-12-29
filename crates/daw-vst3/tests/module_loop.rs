//! The run loop of a module's host object, which runs a plugin's timers without a window. The
//! list is the process's, so this file has the only test that claims it.
#![cfg(target_os = "linux")]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::Bundle;
use daw_vst3::{Modules, RunLoop};

#[test]
fn a_module_offered_the_run_loop_has_its_timer_run_until_it_hangs() {
    let mut silent = Bundle::new();
    silent.module();
    assert_eq!(silent.probe.take_calls(), ["factory.setHostContext"]);
    assert_ne!(silent.probe.module_timer(), 0);

    let mut bundle = Bundle::new();
    bundle.modules = Modules::with_run_loop();
    bundle.module();
    assert_eq!(
        bundle.probe.take_calls(),
        ["factory.setHostContext", "factory.runLoop"]
    );
    let list = RunLoop::of_modules();
    list.claim(Arc::new(|| {}), None);
    assert_eq!(bundle.probe.module_timer(), 0);
    let later = |seconds| Instant::now() + Duration::from_secs(seconds);

    list.run_due(later(1));
    assert_eq!(bundle.probe.take_calls(), ["module.timer"]);

    list.claim(Arc::new(|| {}), Some(&bundle.path));
    // Past the next time the timer would be due.
    list.run_due(later(2));
    assert!(bundle.probe.take_calls().is_empty());
}
