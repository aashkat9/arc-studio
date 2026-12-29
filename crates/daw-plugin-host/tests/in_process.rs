//! Reads the test plugins through clack, with no file on disk.

use std::ffi::CStr;
use std::path::Path;

use clack_host::prelude::PluginEntry;
use daw_clap_test_plugin::{GAIN_ID, SYNTH_ID, TestEntry};
use daw_model::{PluginInfo, PluginRole};
use daw_plugin_host::read_entry;

fn read(path: &CStr) -> Vec<PluginInfo> {
    let entry = PluginEntry::load_from_clack::<TestEntry>(path).unwrap();
    read_entry(&entry, Path::new(path.to_str().unwrap())).unwrap()
}

fn param_names(plugin: &PluginInfo) -> Vec<&str> {
    plugin.params.iter().map(|p| p.name.as_str()).collect()
}

#[test]
fn an_effect_and_an_instrument_are_described() {
    let plugins = read(c"/test.clap");
    let [gain, synth] = plugins.as_slice() else {
        panic!("expected two plugins, got {plugins:?}");
    };

    assert_eq!(gain.id, GAIN_ID);
    assert_eq!(gain.name, "Test Gain");
    assert_eq!(gain.vendor, "Arc");
    assert_eq!(gain.role, PluginRole::Effect);
    assert_eq!(gain.audio_inputs, [2]);
    assert_eq!(gain.audio_outputs, [2]);
    assert!(!gain.receives_midi);
    assert!(!gain.has_gui);
    assert_eq!(param_names(gain), ["gain", "latency"]);
    assert_eq!((gain.params[0].min, gain.params[0].max), (-60.0, 12.0));
    assert!(gain.params[0].automatable);

    assert_eq!(synth.id, SYNTH_ID);
    assert_eq!(synth.role, PluginRole::Generator);
    assert!(synth.receives_midi);
    assert_eq!(synth.audio_inputs, Vec::<u32>::new());
    assert_eq!(synth.audio_outputs, [2]);
}

#[test]
fn a_plugin_can_be_both() {
    assert_eq!(read(c"/both.clap")[0].role, PluginRole::Both);
}

#[test]
fn unusable_numbers_and_text_are_dropped() {
    let plugins = read(c"/badparams.clap");
    let gain = &plugins[0];

    assert_eq!(param_names(gain), ["gain", "latency"]);
    assert_eq!(gain.description.chars().count(), 256);
    assert!(gain.description.starts_with("badx"), "{}", gain.description);
}
