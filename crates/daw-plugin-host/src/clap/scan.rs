//! Reads what the plugins of one loaded CLAP library say about themselves.

use std::collections::BTreeSet;
use std::path::Path;

use clack_extensions::audio_ports::{AudioPortFlags, AudioPortInfoBuffer, PluginAudioPorts};
use clack_extensions::gui::PluginGui;
use clack_extensions::note_ports::{NoteDialect, NotePortInfoBuffer, PluginNotePorts};
use clack_extensions::params::{ParamInfoBuffer, ParamInfoFlags, PluginParams};
use clack_host::prelude::{HostInfo, PluginEntry, PluginInstance, PluginMainThreadHandle};
use daw_model::brand::APP_NAME;
use daw_model::{PluginFormat, PluginInfo, PluginParamInfo, PluginRole, SideInput};

use crate::ScanError;
use crate::scan::ScanLine;
use crate::scan::{MAX_FEATURES, MAX_PARAMS, MAX_PLUGINS, MAX_PORTS, Ports, clean, role_of_ports};

/// CLAP's narrower words for instruments.
const GENERATOR_WORDS: [&str; 4] = ["synthesizer", "sampler", "drum", "drum-machine"];
/// CLAP's narrower words for effects, without those that instruments use as well, such as
/// `granular`.
const EFFECT_WORDS: [&str; 22] = [
    "filter",
    "phaser",
    "equalizer",
    "de-esser",
    "frequency-shifter",
    "pitch-shifter",
    "distortion",
    "transient-shaper",
    "compressor",
    "expander",
    "gate",
    "limiter",
    "flanger",
    "chorus",
    "delay",
    "reverb",
    "tremolo",
    "pitch-correction",
    "restoration",
    "multi-effects",
    "mixing",
    "mastering",
];

/// Creates each plugin of `entry` to read its ports and parameters. A plugin that cannot be
/// created, or is neither an instrument nor an effect, is left out.
///
/// # Errors
///
/// Returns [`ScanError::Load`] when the bundle offers no plugin factory.
pub fn read_entry(entry: &PluginEntry, bundle: &Path) -> Result<Vec<PluginInfo>, ScanError> {
    let mut plugins = Vec::new();
    read_plugins(entry, bundle, &BTreeSet::new(), &mut |line| {
        if let ScanLine::Plugin(plugin) = line {
            plugins.push(*plugin);
        }
    })?;
    Ok(plugins)
}

/// [`read_entry`], reporting each plugin as it goes and leaving out the IDs in `skip`.
pub(crate) fn read_plugins(
    entry: &PluginEntry,
    bundle: &Path,
    skip: &BTreeSet<String>,
    report: &mut dyn FnMut(ScanLine),
) -> Result<(), ScanError> {
    let load_error = |reason: String| ScanError::Load {
        path: bundle.to_path_buf(),
        reason,
    };
    let factory = entry
        .get_plugin_factory()
        .ok_or_else(|| load_error("it has no plugin factory".to_owned()))?;
    let host = HostInfo::new(APP_NAME, APP_NAME, "", env!("CARGO_PKG_VERSION"))
        .map_err(|error| load_error(error.to_string()))?;

    for descriptor in factory.plugin_descriptors().take(MAX_PLUGINS) {
        let Some(id) = descriptor.id() else {
            continue;
        };
        let text = |value: Option<&std::ffi::CStr>| clean(value.map_or(&[], |v| v.to_bytes()));
        let features: Vec<String> = descriptor
            .features()
            .take(MAX_FEATURES)
            .map(|feature| clean(feature.to_bytes()))
            .collect();
        if only_handles_notes(&features) {
            tracing::info!(plugin = ?id, "only handles notes, so not listed");
            continue;
        }
        let clean_id = clean(id.to_bytes());
        if skip.contains(&clean_id) {
            continue;
        }
        report(ScanLine::Reading(clean_id.clone()));
        let mut instance = match PluginInstance::<()>::new(|_| (), |_| (), entry, id, &host) {
            Ok(instance) => instance,
            Err(error) => {
                tracing::warn!(plugin = ?id, %error, "could not create a plugin");
                continue;
            }
        };

        let shared = instance.plugin_shared_handle();
        let audio_ports = shared.get_extension::<PluginAudioPorts>();
        let note_ports = shared.get_extension::<PluginNotePorts>();
        let params = shared.get_extension::<PluginParams>();
        let has_gui = shared.get_extension::<PluginGui>().is_some();
        let handle = instance.plugin_handle();

        let channels = |is_input| {
            audio_ports.map_or_else(Vec::new, |ports| port_channels(ports, &handle, is_input))
        };
        let audio_inputs = channels(true);
        let audio_outputs = channels(false);
        let effect = can_be_effect(
            &features,
            !audio_inputs.is_empty(),
            !audio_outputs.is_empty(),
        );
        let side_inputs =
            audio_ports.map_or_else(Vec::new, |ports| side_inputs(ports, &handle, effect));

        let receives_midi = note_ports.is_some_and(|ports| {
            let mut buffer = NotePortInfoBuffer::new();
            (0..ports.count(&handle, true).min(MAX_PORTS)).any(|index| {
                ports
                    .get(&handle, index, true, &mut buffer)
                    .is_some_and(|port| {
                        port.supported_dialects.supports(NoteDialect::Clap)
                            || port.supported_dialects.supports(NoteDialect::Midi)
                    })
            })
        });

        let ports = Ports {
            notes_in: receives_midi,
            audio_in: !audio_inputs.is_empty(),
            audio_out: !audio_outputs.is_empty(),
        };
        let Some(role) = role_of(&features, ports) else {
            tracing::info!(plugin = ?id, "neither an instrument nor an effect, so not listed");
            continue;
        };

        let mut parameters = Vec::new();
        if let Some(params) = params {
            let mut buffer = ParamInfoBuffer::new();
            for index in 0..params.count(&handle).min(MAX_PARAMS) {
                let Some(info) = params.get_info(&handle, index, &mut buffer) else {
                    continue;
                };
                let (min, max, default) = (info.min_value, info.max_value, info.default_value);
                if !(min.is_finite() && max.is_finite() && default.is_finite() && min <= max) {
                    tracing::warn!(plugin = ?descriptor.id(), id = info.id.get(), "unusable parameter range");
                    continue;
                }
                parameters.push(PluginParamInfo {
                    id: info.id.get(),
                    name: clean(info.name),
                    module: clean(info.module),
                    min,
                    max,
                    default,
                    step: info
                        .flags
                        .contains(ParamInfoFlags::IS_STEPPED)
                        .then_some(1.0),
                    read_only: info.flags.contains(ParamInfoFlags::IS_READONLY),
                    hidden: info.flags.contains(ParamInfoFlags::IS_HIDDEN),
                    automatable: info.flags.contains(ParamInfoFlags::IS_AUTOMATABLE),
                    modulatable: info.flags.contains(ParamInfoFlags::IS_MODULATABLE),
                });
            }
        }

        // Destroyed before it is reported, so one that crashes here is left out.
        drop(instance);
        report(ScanLine::Plugin(Box::new(PluginInfo {
            format: PluginFormat::Clap,
            id: clean_id,
            name: text(descriptor.name()),
            vendor: text(descriptor.vendor()),
            version: text(descriptor.version()),
            description: text(descriptor.description()),
            role,
            features,
            bundle_path: bundle.to_path_buf(),
            bridged: false,
            audio_inputs,
            audio_outputs,
            side_inputs: Some(side_inputs),
            receives_midi,
            has_gui,
            params: parameters,
        })));
    }
    Ok(())
}

/// The channel count of each audio port on one side.
pub(crate) fn port_channels(
    ports: PluginAudioPorts,
    handle: &PluginMainThreadHandle,
    is_input: bool,
) -> Vec<u32> {
    let mut buffer = AudioPortInfoBuffer::new();
    (0..ports.count(handle, is_input).min(MAX_PORTS))
        .filter_map(|index| {
            Some(
                ports
                    .get(handle, index, is_input, &mut buffer)?
                    .channel_count,
            )
        })
        .collect()
}

/// The input ports beside the main one. Port 0 of a plugin that can be an effect is its main
/// input; one that is only an instrument has a main input only when it says so.
pub(crate) fn side_inputs(
    ports: PluginAudioPorts,
    handle: &PluginMainThreadHandle,
    effect: bool,
) -> Vec<SideInput> {
    let mut buffer = AudioPortInfoBuffer::new();
    (0..ports.count(handle, true).min(MAX_PORTS))
        .filter_map(|index| {
            let info = ports.get(handle, index, true, &mut buffer)?;
            let main = index == 0 && (effect || info.flags.contains(AudioPortFlags::IS_MAIN));
            (!main).then(|| SideInput {
                port: index,
                name: clean(info.name),
                channels: info.channel_count,
            })
        })
        .collect()
}

/// Whether the plugin can be put in a chain as an effect. Its note ports do not matter here.
pub(crate) fn can_be_effect(features: &[String], audio_in: bool, audio_out: bool) -> bool {
    let ports = Ports {
        notes_in: false,
        audio_in,
        audio_out,
    };
    matches!(
        role_of(features, ports),
        Some(PluginRole::Effect | PluginRole::Both)
    )
}

fn has_any(features: &[String], words: &[&str]) -> bool {
    features
        .iter()
        .any(|feature| words.contains(&feature.as_str()))
}

/// Whether a plugin says it changes or detects notes and nothing else. A chain has no place for
/// one.
fn only_handles_notes(features: &[String]) -> bool {
    has_any(features, &["note-effect", "note-detector"])
        && !has_any(features, &["instrument", "audio-effect", "analyzer"])
}

/// What the plugin says it is. Without one of CLAP's main words, its narrower words decide, and
/// if those are missing or disagree, its ports.
fn role_of(features: &[String], ports: Ports) -> Option<PluginRole> {
    let instrument = has_any(features, &["instrument"]);
    let effect = has_any(features, &["audio-effect", "analyzer"]);
    match (instrument, effect) {
        (true, true) => return Some(PluginRole::Both),
        (true, false) => return Some(PluginRole::Generator),
        (false, true) => return Some(PluginRole::Effect),
        (false, false) => {}
    }

    let instrument = has_any(features, &GENERATOR_WORDS);
    let effect = has_any(features, &EFFECT_WORDS);
    match (instrument, effect) {
        (true, false) => Some(PluginRole::Generator),
        (false, true) => Some(PluginRole::Effect),
        _ => role_of_ports(ports),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYNTH_PORTS: Ports = Ports {
        notes_in: true,
        audio_in: false,
        audio_out: true,
    };
    const EFFECT_PORTS: Ports = Ports {
        notes_in: false,
        audio_in: true,
        audio_out: true,
    };
    const NOTE_PORTS: Ports = Ports {
        notes_in: true,
        audio_in: false,
        audio_out: false,
    };

    fn words(features: &[&str]) -> Vec<String> {
        features.iter().map(|&word| word.to_owned()).collect()
    }

    #[test]
    fn the_main_words_decide_whatever_the_ports_are() {
        let role = |features: &[&str], ports| role_of(&words(features), ports);

        assert_eq!(
            role(&["instrument", "chorus"], EFFECT_PORTS),
            Some(PluginRole::Generator)
        );
        assert_eq!(
            role(&["audio-effect", "synthesizer"], SYNTH_PORTS),
            Some(PluginRole::Effect)
        );
        assert_eq!(role(&["analyzer"], EFFECT_PORTS), Some(PluginRole::Effect));
        assert_eq!(
            role(&["audio-effect", "instrument"], SYNTH_PORTS),
            Some(PluginRole::Both)
        );
    }

    #[test]
    fn narrower_words_stand_in_for_a_missing_main_word() {
        let role = |features: &[&str], ports| role_of(&words(features), ports);

        assert_eq!(
            role(&["stereo", "sampler"], EFFECT_PORTS),
            Some(PluginRole::Generator)
        );
        assert_eq!(role(&["reverb"], SYNTH_PORTS), Some(PluginRole::Effect));
    }

    #[test]
    fn ports_decide_when_the_words_do_not() {
        let undecided: [&[&str]; 3] = [&[], &["stereo"], &["synthesizer", "chorus"]];
        for features in undecided {
            let role = |ports| role_of(&words(features), ports);

            assert_eq!(role(SYNTH_PORTS), Some(PluginRole::Generator));
            assert_eq!(role(EFFECT_PORTS), Some(PluginRole::Effect));
            assert_eq!(role(NOTE_PORTS), None);
        }
    }

    #[test]
    fn a_note_effect_is_skipped_unless_it_is_more_than_that() {
        assert!(only_handles_notes(&words(&["note-effect", "drum"])));
        assert!(!only_handles_notes(&words(&["note-effect", "instrument"])));
        assert!(!only_handles_notes(&words(&["reverb"])));
    }
}
