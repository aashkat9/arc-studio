//! Reads what the plugins of one loaded VST3 library say about themselves.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use daw_model::{PluginFormat, PluginInfo, PluginParamInfo, PluginRole, SideInput};
use daw_vst3::{BusDirection, BusInfo, BusKind, RenderMode, Vst3Instance, Vst3Module};

use crate::scan::ScanLine;
use crate::scan::{MAX_FEATURES, MAX_PLUGINS, Ports, clean, role_of_ports};

/// Creates each plugin of `module` to read its buses and parameters, and reports each as it
/// goes, leaving out the IDs in `skip`. A plugin that cannot be created, or is neither an
/// instrument nor an effect, is left out.
pub(crate) fn read_plugins(
    module: Vst3Module,
    bundle: &Path,
    skip: &BTreeSet<String>,
    report: &mut dyn FnMut(ScanLine),
) {
    for class in module.classes().into_iter().take(MAX_PLUGINS) {
        let id = class.id.to_string();
        if skip.contains(&id) {
            continue;
        }
        report(ScanLine::Reading(id.clone()));
        let instance =
            match Vst3Instance::create(module, class.id, RenderMode::Live, Arc::new(|| {})) {
                Ok(instance) => instance,
                Err(error) => {
                    tracing::warn!(plugin = id, %error, "could not create a plugin");
                    continue;
                }
            };

        let buses = instance.buses();
        let features: Vec<String> = class
            .sub_categories
            .iter()
            .take(MAX_FEATURES)
            .map(|word| clean(word.as_bytes()))
            .collect();
        let Some(role) = role_of(&features, &buses) else {
            tracing::info!(
                plugin = id,
                "neither an instrument nor an effect, so not listed"
            );
            continue;
        };
        let channels = |direction| {
            buses
                .iter()
                .filter(|bus| bus.kind == BusKind::Audio && bus.direction == direction)
                .map(|bus| bus.channels)
                .collect()
        };
        let audio_inputs = channels(BusDirection::Input);
        let audio_outputs = channels(BusDirection::Output);
        let side_inputs = instance
            .side_inputs()
            .into_iter()
            .map(|(port, bus)| {
                let name = clean(bus.name.as_bytes());
                SideInput {
                    port,
                    name: if name.is_empty() {
                        "Sidechain".to_owned()
                    } else {
                        name
                    },
                    channels: bus.channels,
                }
            })
            .collect();
        let receives_midi = buses
            .iter()
            .any(|bus| bus.kind == BusKind::Event && bus.direction == BusDirection::Input);
        let params = parameters(&instance);
        // Last, as a plugin may build its whole window to answer.
        let has_gui = instance.has_editor();
        let bridged = instance.is_bridged();

        // Destroyed before it is reported, so one that crashes here is left out.
        drop(instance);
        report(ScanLine::Plugin(Box::new(PluginInfo {
            format: PluginFormat::Vst3,
            id,
            name: clean(class.name.as_bytes()),
            vendor: clean(class.vendor.as_bytes()),
            version: clean(class.version.as_bytes()),
            description: String::new(),
            role,
            features,
            bundle_path: bundle.to_path_buf(),
            bridged,
            audio_inputs,
            audio_outputs,
            side_inputs: Some(side_inputs),
            receives_midi,
            has_gui,
            params,
        })));
    }
}

/// The parameters as Arc sets them: VST3 values run from 0 to 1.
fn parameters(instance: &Vst3Instance) -> Vec<PluginParamInfo> {
    let midi_params = instance.midi_params();
    instance
        .params()
        .into_iter()
        .filter(|param| param.default.is_finite())
        .map(|param| PluginParamInfo {
            id: param.id,
            name: clean(param.name.as_bytes()),
            module: clean(param.group.as_bytes()),
            min: 0.0,
            max: 1.0,
            default: param.default.clamp(0.0, 1.0),
            step: (param.step_count > 0).then(|| 1.0 / f64::from(param.step_count)),
            read_only: param.read_only,
            // Many plugins add parameters only so that MIDI controllers reach them.
            hidden: param.hidden || (!param.automatable && midi_params.contains(&param.id)),
            automatable: param.automatable,
            modulatable: false,
        })
        .collect()
}

/// What the plugin says it is, or without either word, what its main buses make it.
fn role_of(features: &[String], buses: &[BusInfo]) -> Option<PluginRole> {
    let says = |word: &str| features.iter().any(|feature| feature == word);
    match (says("Instrument"), says("Fx")) {
        (true, true) => Some(PluginRole::Both),
        (true, false) => Some(PluginRole::Generator),
        (false, true) => Some(PluginRole::Effect),
        (false, false) => {
            let has_main = |kind, direction| {
                buses
                    .iter()
                    .any(|bus| bus.main && bus.kind == kind && bus.direction == direction)
            };
            role_of_ports(Ports {
                notes_in: has_main(BusKind::Event, BusDirection::Input),
                audio_in: has_main(BusKind::Audio, BusDirection::Input),
                audio_out: has_main(BusKind::Audio, BusDirection::Output),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bus(kind: BusKind, direction: BusDirection, main: bool) -> BusInfo {
        BusInfo {
            kind,
            direction,
            main,
            name: String::new(),
            channels: 2,
        }
    }

    #[test]
    fn the_sub_categories_decide_and_without_them_the_main_buses() {
        let words =
            |words: &[&str]| -> Vec<String> { words.iter().map(|&word| word.to_owned()).collect() };
        let side_chain_synth = [
            bus(BusKind::Event, BusDirection::Input, true),
            bus(BusKind::Audio, BusDirection::Input, false),
            bus(BusKind::Audio, BusDirection::Output, true),
        ];
        let role = |features: &[&str]| role_of(&words(features), &side_chain_synth);

        assert_eq!(role(&["Fx", "Instrument"]), Some(PluginRole::Both));
        assert_eq!(role(&["Fx", "Reverb"]), Some(PluginRole::Effect));
        assert_eq!(role(&["Instrument"]), Some(PluginRole::Generator));
        assert_eq!(role(&["Tools"]), Some(PluginRole::Generator));
        assert_eq!(role_of(&[], &side_chain_synth[..1]), None);
    }
}
