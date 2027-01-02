//! The twin test plugins give what the shared host tests expect of them.

mod common;

use common::{Bundle, CONFIG, id};
use daw_vst3::{RenderMode, StateSource, Tail, Transport, Vst3Instance};
use daw_vst3_test_plugin as plugin;

#[test]
fn the_twin_gain_keeps_its_level_delay_and_state_promises() {
    let mut bundle = Bundle::new();
    let mut instance = Vst3Instance::create(
        bundle.module(),
        id(plugin::TWIN_GAIN),
        RenderMode::Live,
        std::sync::Arc::new(|| {}),
    )
    .unwrap();
    let saved = plugin::preset(plugin::TWIN_GAIN, -6.0, 32, false);
    instance.load_state(&saved, StateSource::Project).unwrap();

    let mut activation = instance.activate(CONFIG, &[]).unwrap();

    assert_eq!(activation.latency, 32);
    assert_eq!(activation.tail, Tail::Samples(1000));
    let (mut left, mut right) = (vec![0.5; 64], vec![0.5; 64]);
    activation
        .processor
        .process(
            &Transport::default(),
            &mut left,
            &mut right,
            std::iter::empty(),
        )
        .unwrap();
    assert_eq!(left[31], 0.0);
    assert!(
        (left[32] - 0.5 * 10.0_f32.powf(-0.3)).abs() < 1e-6,
        "{}",
        left[32]
    );
    drop(activation);
    assert_eq!(instance.save_state().unwrap().unwrap(), saved);
    let values = instance.param_values();
    assert_eq!(values[0], (0, plugin::gain_value(-6.0)));
    assert_eq!(values[1], (1, plugin::latency_value(32)));
}
