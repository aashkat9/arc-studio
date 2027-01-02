//! Third-party plugins as the scanner found them. Plain data: the front ends list and
//! describe plugins from this without loading any.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::DeviceCategory;

/// The kind of plugin a file holds. Its order is the order formats are listed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginFormat {
    /// CLAP.
    Clap,
    /// VST3.
    Vst3,
}

impl PluginFormat {
    /// The format of the plugin file or folder at `path`, from its extension.
    #[must_use]
    pub fn of_bundle(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()? {
            "clap" => Some(Self::Clap),
            "vst3" => Some(Self::Vst3),
            _ => None,
        }
    }
}

impl fmt::Display for PluginFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Clap => "CLAP",
            Self::Vst3 => "VST3",
        })
    }
}

/// What a plugin can be in a chain. The place it is added to picks one for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginRole {
    /// Only an instrument.
    Generator,
    /// Only an effect.
    Effect,
    /// An instrument that can also process audio.
    Both,
}

impl PluginRole {
    /// Whether the plugin can be used as `category`.
    #[must_use]
    pub fn allows(self, category: DeviceCategory) -> bool {
        self.category_for(category) == category
    }

    /// What the plugin becomes where `wanted` is asked for. A plugin that cannot be that stays
    /// what it is, so the chain rules refuse it.
    #[must_use]
    pub fn category_for(self, wanted: DeviceCategory) -> DeviceCategory {
        match self {
            Self::Generator => DeviceCategory::Generator,
            Self::Effect => DeviceCategory::Effect,
            Self::Both => wanted,
        }
    }
}

/// One plugin of a bundle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginInfo {
    /// The format of the bundle it is in.
    pub format: PluginFormat,
    /// The plugin's ID in its format, such as `org.surge-synth-team.surge-xt`.
    pub id: String,
    /// Its display name.
    pub name: String,
    /// Who makes it.
    pub vendor: String,
    /// Its version, as it says.
    pub version: String,
    /// What it says about itself.
    pub description: String,
    /// Whether it is an instrument, an effect or both.
    pub role: PluginRole,
    /// The CLAP feature words the plugin declares.
    pub features: Vec<String>,
    /// The plugin file or folder it is in.
    pub bundle_path: PathBuf,
    /// Whether it is a Windows plugin on Linux, run through a bridge. Catalogs written before
    /// this existed do not say.
    #[serde(default)]
    pub bridged: bool,
    /// Channels of each audio input port.
    pub audio_inputs: Vec<u32>,
    /// Channels of each audio output port.
    pub audio_outputs: Vec<u32>,
    /// Its inputs beside the main one. `None` in a list written before Arc recorded them.
    #[serde(default)]
    pub side_inputs: Option<Vec<SideInput>>,
    /// Whether it has a note input Arc can send to.
    pub receives_midi: bool,
    /// Whether it has its own editor window.
    pub has_gui: bool,
    /// Its parameters.
    pub params: Vec<PluginParamInfo>,
}

/// An audio input of a plugin beside its main one, which another track can feed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideInput {
    /// The port in CLAP, the bus in VST3, counted from 0 among the audio inputs.
    pub port: u32,
    /// Display name.
    pub name: String,
    /// How many channels it has.
    pub channels: u32,
}

/// One parameter of a plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginParamInfo {
    /// The parameter's ID in the plugin's format.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// The group the parameter is in, with `/` between levels.
    pub module: String,
    /// Lowest value.
    pub min: f64,
    /// Highest value.
    pub max: f64,
    /// Value it starts with.
    pub default: f64,
    /// The distance between the values it can have, counted from 0. `None` for any value.
    pub step: Option<f64>,
    /// The host cannot set it.
    pub read_only: bool,
    /// Not to be shown to the user.
    pub hidden: bool,
    /// Can be automated.
    pub automatable: bool,
    /// Can be modulated.
    pub modulatable: bool,
}

impl PluginParamInfo {
    /// The nearest value the parameter can have.
    #[must_use]
    pub fn nearest(&self, value: f64) -> f64 {
        let value = match self.step {
            Some(step) => (value / step).round() * step,
            None => value,
        };
        // Not `f64::clamp`, which panics on a range that is backwards or NaN.
        value.max(self.min).min(self.max)
    }
}

/// A plugin file that crashed or hung the scanner, and so is skipped until it changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedBundle {
    /// The bundle.
    pub path: PathBuf,
    /// What went wrong.
    pub reason: String,
}

/// What the last scan found.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginCatalog {
    /// Every plugin of the bundles that loaded.
    pub plugins: Vec<PluginInfo>,
    /// Bundles that are skipped.
    pub blocked: Vec<BlockedBundle>,
}

impl PluginCatalog {
    /// The plugin a device names. The same ID in another format is another plugin.
    #[must_use]
    pub fn find(&self, format: PluginFormat, id: &str) -> Option<&PluginInfo> {
        self.plugins
            .iter()
            .find(|plugin| plugin.format == format && plugin.id == id)
    }
}

/// What a scan did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanSummary {
    /// Plugins in the catalog.
    pub found: usize,
    /// Bundles that had not changed, and were not read again.
    pub cached: usize,
    /// Bundles that are skipped.
    pub blocked: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stepped(min: f64, max: f64, step: f64) -> PluginParamInfo {
        PluginParamInfo {
            id: 0,
            name: "Mode".to_owned(),
            module: String::new(),
            min,
            max,
            default: min,
            step: Some(step),
            read_only: false,
            hidden: false,
            automatable: true,
            modulatable: false,
        }
    }

    fn found(format: PluginFormat, name: &str) -> PluginInfo {
        PluginInfo {
            format,
            id: "a.b".to_owned(),
            name: name.to_owned(),
            vendor: String::new(),
            version: String::new(),
            description: String::new(),
            role: PluginRole::Effect,
            features: Vec::new(),
            bundle_path: PathBuf::from("/p/b"),
            bridged: false,
            audio_inputs: Vec::new(),
            audio_outputs: Vec::new(),
            side_inputs: Some(Vec::new()),
            receives_midi: false,
            has_gui: false,
            params: Vec::new(),
        }
    }

    #[test]
    fn a_bundle_has_the_format_of_its_extension() {
        let format = |path: &str| PluginFormat::of_bundle(Path::new(path));

        assert_eq!(format("/p/a.clap"), Some(PluginFormat::Clap));
        assert_eq!(format("/p/a.vst3"), Some(PluginFormat::Vst3));
        assert_eq!(format("/p/a.so"), None);
        assert_eq!(format("/p/clap"), None);
    }

    #[test]
    fn one_id_in_both_formats_is_two_plugins() {
        let catalog = PluginCatalog {
            plugins: vec![
                found(PluginFormat::Clap, "one"),
                found(PluginFormat::Vst3, "two"),
            ],
            blocked: Vec::new(),
        };

        for plugin in &catalog.plugins {
            let device = crate::ExternalDevice::new(plugin, DeviceCategory::Effect);
            let saved = serde_json::to_string(&device).unwrap();
            let device: crate::ExternalDevice = serde_json::from_str(&saved).unwrap();

            let own = catalog.find(device.format, &device.plugin_id);
            assert_eq!(own, Some(plugin), "{saved}");
        }
    }

    #[test]
    fn a_step_of_a_third_gives_four_values() {
        let param = stepped(0.0, 1.0, 1.0 / 3.0);

        let near = [0.1, 0.3, 0.7, 0.9].map(|value| param.nearest(value));

        assert_eq!(near, [0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0]);
    }

    #[test]
    fn a_step_of_one_rounds_to_whole_numbers() {
        let param = stepped(-60.0, 12.0, 1.0);

        for halves in -120..=24 {
            let value = f64::from(halves) / 2.0;
            assert_eq!(param.nearest(value), value.round(), "{value}");
        }
    }

    #[test]
    fn the_nearest_value_stays_in_the_range_even_a_backwards_one() {
        assert_eq!(stepped(0.0, 1.0, 0.4).nearest(5.0), 1.0);
        assert_eq!(stepped(0.0, 1.0, 1.0 / 3.0).nearest(-2.0), 0.0);
        assert_eq!(stepped(2.0, 1.0, 1.0).nearest(0.0), 1.0);
    }

    #[test]
    fn a_catalog_round_trips_through_json() {
        let catalog = PluginCatalog {
            plugins: vec![PluginInfo {
                format: PluginFormat::Clap,
                id: "a.b".to_owned(),
                name: "B".to_owned(),
                vendor: "A".to_owned(),
                version: "1".to_owned(),
                description: String::new(),
                role: PluginRole::Both,
                features: vec!["audio-effect".to_owned()],
                bundle_path: PathBuf::from("/p/b.clap"),
                bridged: false,
                audio_inputs: vec![2],
                audio_outputs: vec![2],
                side_inputs: Some(Vec::new()),
                receives_midi: false,
                has_gui: true,
                params: vec![PluginParamInfo {
                    id: 3,
                    name: "Gain".to_owned(),
                    module: String::new(),
                    min: -1.0,
                    max: 1.0,
                    default: 0.0,
                    step: None,
                    read_only: false,
                    hidden: false,
                    automatable: true,
                    modulatable: false,
                }],
            }],
            blocked: vec![BlockedBundle {
                path: PathBuf::from("/p/c.clap"),
                reason: "crashed".to_owned(),
            }],
        };

        let json = serde_json::to_string(&catalog).unwrap();

        assert!(json.contains(r#""role":"both""#), "{json}");
        assert_eq!(
            serde_json::from_str::<PluginCatalog>(&json).unwrap(),
            catalog
        );
    }
}
