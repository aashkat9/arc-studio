use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use daw_audio::{
    AssetCache, AudioProcessor, NodeHealth, PluginHost, PluginHostError, ProcessConfig, StreamMode,
    compile_with_nodes, offline_config, render_all_cancellable, write_wav,
};
use daw_model::{
    DeviceId, DeviceInstance, DeviceKind, ExternalDevice, PluginCatalog, ProjectState,
};

use crate::engine::stream_config;
use crate::plugins::live::{connected_inputs, node_request};
use crate::project::file::ProjectFile;
use crate::{CoreError, plugin_catalog};

/// How long creating all the plugins of one render may take, and then destroying them.
const PLUGIN_DEADLINE: Duration = Duration::from_secs(60);

/// Plugin states by their SHA-256.
pub type PluginStates = BTreeMap<String, Arc<[u8]>>;

/// How to render.
#[derive(Debug, Clone)]
pub struct RenderOptions {
    /// Whether third-party plugins are loaded. When not, the render leaves them out.
    pub play_plugins: bool,
    /// States to use instead of the ones in the project file, for states not saved yet.
    pub states: PluginStates,
    /// Where plugins are looked up. `None` reads the catalog of the last scan.
    pub catalog: Option<PluginCatalog>,
    /// Devices whose plugin crashed Arc, or that the user turned off, which are not loaded again.
    pub disabled: BTreeSet<DeviceId>,
    /// The loading marker of a project whose lock is held, so that a plugin that crashes the
    /// export is named afterwards.
    pub blame: Option<PathBuf>,
    /// What running plugins hold now, used instead of the state their device starts from.
    pub captured: BTreeMap<DeviceId, Arc<[u8]>>,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            play_plugins: true,
            states: PluginStates::new(),
            catalog: None,
            disabled: BTreeSet::new(),
            blame: None,
            captured: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// What an export wrote.
pub struct RenderReport {
    /// The length in frames.
    pub frames: u64,
    /// Frames per second.
    pub sample_rate: u32,
    /// Things the user should know about, such as clipping.
    pub warnings: Vec<String>,
}

/// Renders the whole project to a 32-bit float stereo WAV at `out`. `file` is the project file
/// that holds the project's audio. This reads the file but never writes to it, so it needs no
/// lock on the project.
///
/// # Errors
///
/// Returns [`CoreError::Engine`] when an asset cannot be loaded, the routing is invalid, or
/// the file cannot be written.
pub fn render_mixdown(
    file: &Path,
    state: &ProjectState,
    out: &Path,
) -> Result<RenderReport, CoreError> {
    render_mixdown_cancellable(
        file,
        state,
        out,
        &RenderOptions::default(),
        &AtomicBool::new(false),
    )
}

/// Like [`render_mixdown`], but gives up once `cancel` is set. A cancelled render leaves no
/// file, because the WAV is written to a temporary name and renamed only when complete.
///
/// # Errors
///
/// Returns [`CoreError::Cancelled`] when `cancel` was set,
/// [`CoreError::PluginNotResponding`] when a plugin hangs, and the errors of
/// [`render_mixdown`] otherwise. A plugin that cannot be loaded is not an error: it is left out
/// and named in the warnings.
pub fn render_mixdown_cancellable(
    file: &Path,
    state: &ProjectState,
    out: &Path,
    options: &RenderOptions,
    cancel: &AtomicBool,
) -> Result<RenderReport, CoreError> {
    // shortcut: decoding one large asset is not interrupted, so a cancel waits for the file
    // being decoded. Pass the flag into the decoder if that wait becomes noticeable.
    check_not_cancelled(cancel)?;
    let project = ProjectFile::open_read_only(file)?;
    let mut assets = AssetCache::new(stream_config(StreamMode::Offline));
    assets.update(state, |asset| project.read_asset_bytes(asset))?;
    check_not_cancelled(cancel)?;
    let config = offline_config(state.project_sample_rate);
    // Declared before the graph, so it runs after the graph has dropped its plugins.
    let mut flush_plugins = FlushPlugins(false);
    let plugins = load_plugins(&project, state, config, options, cancel)?;
    flush_plugins.0 = !plugins.health.is_empty();
    let mut graph = compile_with_nodes(state, &assets, config, plugins.nodes)?;
    check_fits_in_wav(graph.render_length_samples(), state.project_sample_rate)?;
    let audio = render_all_cancellable(&mut graph, cancel).ok_or(CoreError::Cancelled)?;
    check_not_cancelled(cancel)?;
    let mut warnings = assets.warnings();
    warnings.extend(plugins.warnings);
    for (device, health) in &plugins.health {
        if health.had_bad_block() {
            warnings.push(format!(
                "{device} stopped working during the export, so part of it is missing"
            ));
        }
    }
    let dropped = graph.take_dropped_midi_events();
    if dropped > 0 {
        warnings.push(format!(
            "{dropped} MIDI notes or controller changes were left out, because too many fell at \
             the same time"
        ));
    }
    write_wav(out, &audio)?;
    Ok(RenderReport {
        frames: audio.frames() as u64,
        sample_rate: audio.sample_rate,
        warnings,
    })
}

/// Destroys the render's plugins before returning, so a program that ends right after does not
/// end in the middle of a plugin's destructor.
struct FlushPlugins(bool);

impl Drop for FlushPlugins {
    fn drop(&mut self) {
        if !self.0 {
            return;
        }
        if let Err(error) = PluginHost::global().flush(Instant::now() + PLUGIN_DEADLINE) {
            tracing::warn!(%error, "could not destroy the render's plugins");
        }
    }
}

#[derive(Default)]
struct LoadedPlugins {
    nodes: HashMap<DeviceId, Box<dyn AudioProcessor>>,
    /// The device's name with its node's health.
    health: Vec<(String, NodeHealth)>,
    warnings: Vec<String>,
}

/// The third-party devices that neither they nor a container around them has bypassed, in ID
/// order.
fn heard_plugins(state: &ProjectState) -> Vec<(&DeviceInstance, &ExternalDevice)> {
    let mut found = Vec::new();
    let mut waiting: Vec<DeviceId> = state.master.device_chain.clone();
    for track in state.tracks.values() {
        waiting.extend(&track.device_chain);
    }
    for group in state.groups.values() {
        waiting.extend(&group.device_chain);
    }
    while let Some(id) = waiting.pop() {
        let device = &state.devices[&id];
        if device.bypassed {
            continue;
        }
        match &device.kind {
            DeviceKind::External(external) => found.push((device, external)),
            DeviceKind::Container(container) => {
                for chain in &container.chains {
                    waiting.extend(&state.chains[chain].devices);
                }
            }
            DeviceKind::Stock(_) => {}
        }
    }
    found.sort_by_key(|(device, _)| device.id);
    found
}

/// Creates separate instances for the render, one for each of [`heard_plugins`].
fn load_plugins(
    project: &ProjectFile,
    state: &ProjectState,
    config: ProcessConfig,
    options: &RenderOptions,
    cancel: &AtomicBool,
) -> Result<LoadedPlugins, CoreError> {
    let mut loaded = LoadedPlugins::default();
    let devices = heard_plugins(state);
    if devices.is_empty() {
        return Ok(loaded);
    }
    if !options.play_plugins {
        loaded.warnings = devices
            .iter()
            .map(|(device, _)| {
                format!(
                    "{} is a third-party plugin, left out because plugins are off",
                    device.name
                )
            })
            .collect();
        return Ok(loaded);
    }

    let catalog = options.catalog.clone().unwrap_or_else(plugin_catalog);
    let deadline = Instant::now() + PLUGIN_DEADLINE;
    for (device, external) in devices {
        check_not_cancelled(cancel)?;
        if options.disabled.contains(&device.id) {
            loaded.warnings.push(format!(
                "{} is off after {} crashed Arc, so the export leaves it out",
                device.name, external.plugin_name
            ));
            continue;
        }
        let Some(info) = catalog.find(external.format, &external.plugin_id) else {
            loaded.warnings.push(format!(
                "{} uses {}, which is not installed or not scanned, so the export leaves it out",
                device.name, external.plugin_name
            ));
            continue;
        };
        let left_out = |reason: String| {
            format!(
                "{} could not be loaded ({reason}), so the export leaves it out",
                device.name
            )
        };
        let captured = options.captured.get(&device.id);
        let state_bytes = match &external.state.sha256 {
            _ if captured.is_some() => captured.map(Arc::clone),
            None => None,
            Some(sha256) => match options.states.get(sha256) {
                Some(bytes) => Some(Arc::clone(bytes)),
                None => match project.read_state(sha256)? {
                    Some(bytes) => Some(Arc::from(bytes)),
                    None => {
                        let reason = "its saved state is missing".to_owned();
                        loaded.warnings.push(left_out(reason));
                        continue;
                    }
                },
            },
        };
        let side_inputs = connected_inputs(state, device.id);
        let request = node_request(device, external, info, state_bytes, side_inputs);
        let host = PluginHost::global();
        match host.create_recorded(request, config, options.blame.as_deref(), deadline) {
            Ok((node, health)) => {
                loaded.nodes.insert(device.id, node);
                loaded.health.push((device.name.clone(), health));
            }
            Err(PluginHostError::NotResponding { name }) => {
                return Err(CoreError::PluginNotResponding { plugin: name });
            }
            Err(error) => loaded.warnings.push(left_out(error.to_string())),
        }
    }
    Ok(loaded)
}

/// A WAV file counts its bytes in 32 bits, and a stereo float frame takes 8 of them. This also
/// bounds the buffer the render is collected in.
// shortcut: the render is held in memory, up to 4 GiB. Write block by block if long projects
// run out of memory.
fn check_fits_in_wav(frames: u64, sample_rate: u32) -> Result<(), CoreError> {
    const MAX_FRAMES: u64 = (u32::MAX as u64 - 1024) / 8;
    if frames <= MAX_FRAMES {
        return Ok(());
    }
    Err(CoreError::RenderTooLong {
        minutes: MAX_FRAMES / u64::from(sample_rate) / 60,
    })
}

fn check_not_cancelled(cancel: &AtomicBool) -> Result<(), CoreError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(CoreError::Cancelled);
    }
    Ok(())
}
