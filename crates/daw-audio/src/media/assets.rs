//! Decoded audio for a project, loaded once on the control thread before compiling a graph.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use daw_model::{Asset, AssetId, DeviceKind, ProjectState, StockDevice};

use crate::media::decoded_file::{DecodedFile, write_decoded};
use crate::media::stream::{FileSource, StreamSource};
use crate::{AudioSource, DecodeError, Decoded, EngineError, RamSource, decode_bytes, resample};

/// Past this much decoded audio in RAM, compiling reports a warning (design doc §4).
pub const RAM_WARNING_BYTES: usize = 2 * 1024 * 1024 * 1024;

/// Assets whose decoded audio is at least this big stream from disk (about three minutes of
/// stereo at 48 kHz).
pub const STREAM_THRESHOLD_BYTES: usize = 32 * 1024 * 1024;

/// How a streamed asset is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreamMode {
    /// Chunks are loaded ahead of the playhead by the prefetch thread. For playback.
    #[default]
    Live,
    /// Every read goes to the file and may block. For rendering.
    Offline,
}

/// Whether long assets stream from disk, and where their decoded audio is cached.
#[derive(Debug, Clone)]
pub struct StreamConfig {
    dir: Option<PathBuf>,
    mode: StreamMode,
    threshold_bytes: usize,
}

impl StreamConfig {
    /// Streams assets of [`STREAM_THRESHOLD_BYTES`] and more, caching their decoded audio in
    /// `dir`.
    #[must_use]
    pub fn new(dir: PathBuf, mode: StreamMode) -> Self {
        Self {
            dir: Some(dir),
            mode,
            threshold_bytes: STREAM_THRESHOLD_BYTES,
        }
    }

    /// Streams assets of `bytes` decoded size and more. Tests use it to stream short audio.
    #[must_use]
    pub fn with_threshold(mut self, bytes: usize) -> Self {
        self.threshold_bytes = bytes;
        self
    }
}

impl Default for StreamConfig {
    /// No cache folder, so every asset stays in RAM.
    fn default() -> Self {
        Self {
            dir: None,
            mode: StreamMode::default(),
            threshold_bytes: STREAM_THRESHOLD_BYTES,
        }
    }
}

#[derive(Clone)]
struct CachedAsset {
    source: Arc<dyn AudioSource>,
    /// The same source, when it streams in [`StreamMode::Live`], so the prefetch thread can
    /// reach its chunks.
    stream: Option<Arc<StreamSource>>,
    /// RAM the asset holds.
    bytes: usize,
}

#[derive(Default)]
/// The audio of a project's assets, ready for the graph to read, in RAM or streamed from disk.
pub struct AssetCache {
    assets: BTreeMap<AssetId, CachedAsset>,
    total_bytes: usize,
    streaming: StreamConfig,
    /// Why an asset that should stream was kept in RAM.
    fallbacks: BTreeMap<AssetId, String>,
    /// The sounds of Drum Kit pads, always in RAM: interleaved stereo at the project rate.
    pads: BTreeMap<AssetId, Arc<[f32]>>,
}

impl AssetCache {
    /// An empty cache that streams long assets as `streaming` says.
    #[must_use]
    pub fn new(streaming: StreamConfig) -> Self {
        Self {
            streaming,
            ..Self::default()
        }
    }

    /// Decodes every asset that a placed clip or a Drum Kit pad uses, once each, and resamples
    /// it to the project rate. Assets nothing plays are skipped.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::InvalidProject`] when a placement or clip points at something
    /// missing, and [`EngineError::Asset`] when a file cannot be read, decoded or resampled.
    ///
    /// `read_bytes` returns the stored audio file of an asset. It is called once per asset that
    /// still has to be decoded.
    pub fn load(
        state: &ProjectState,
        read_bytes: impl FnMut(&Asset) -> std::io::Result<Vec<u8>>,
    ) -> Result<Self, EngineError> {
        let mut cache = Self::default();
        cache.update(state, read_bytes)?;
        Ok(cache)
    }

    /// Brings the cache in line with `state`: decodes only assets it has not loaded yet, and
    /// forgets those nothing uses any more. Decoded audio is shared through `Arc`s, so
    /// a schedule that already uses an asset keeps it alive.
    ///
    /// # Errors
    ///
    /// Same as [`AssetCache::load`].
    pub fn update(
        &mut self,
        state: &ProjectState,
        mut read_bytes: impl FnMut(&Asset) -> std::io::Result<Vec<u8>>,
    ) -> Result<(), EngineError> {
        let wanted = placed_assets(state)?;
        self.assets.retain(|id, _| wanted.contains(id));
        self.fallbacks.retain(|id, _| wanted.contains(id));
        for asset_id in wanted {
            if self.assets.contains_key(&asset_id) {
                continue;
            }
            let asset = state.assets.get(&asset_id).ok_or_else(|| {
                EngineError::InvalidProject(format!("a clip uses missing asset {asset_id}"))
            })?;
            let loaded = self.load_asset(state, asset_id, asset, &mut read_bytes)?;
            self.assets.insert(asset_id, loaded);
        }
        self.update_pads(state, &mut read_bytes)?;
        let clip_bytes: usize = self.assets.values().map(|asset| asset.bytes).sum();
        let pad_bytes: usize = self.pads.values().map(|pad| size_of_val(&**pad)).sum();
        self.total_bytes = clip_bytes + pad_bytes;
        Ok(())
    }

    fn update_pads(
        &mut self,
        state: &ProjectState,
        read_bytes: &mut impl FnMut(&Asset) -> io::Result<Vec<u8>>,
    ) -> Result<(), EngineError> {
        let wanted = pad_assets(state);
        self.pads.retain(|id, _| wanted.contains(id));
        for asset_id in wanted {
            if self.pads.contains_key(&asset_id) {
                continue;
            }
            let asset = state.assets.get(&asset_id).ok_or_else(|| {
                EngineError::InvalidProject(format!("a pad uses missing asset {asset_id}"))
            })?;
            let decoded = decode_asset(asset_id, asset, state.project_sample_rate, read_bytes)?;
            self.pads.insert(asset_id, decoded.to_stereo());
        }
        Ok(())
    }

    /// The audio of a pad's asset: interleaved stereo at the project rate.
    pub(crate) fn pad(&self, asset: AssetId) -> Option<Arc<[f32]>> {
        self.pads.get(&asset).map(Arc::clone)
    }

    fn load_asset(
        &mut self,
        state: &ProjectState,
        asset_id: AssetId,
        asset: &Asset,
        read_bytes: &mut impl FnMut(&Asset) -> io::Result<Vec<u8>>,
    ) -> Result<CachedAsset, EngineError> {
        let asset_error = |source| EngineError::Asset {
            asset: asset_id,
            path: asset.path.clone(),
            source,
        };
        let project_rate = state.project_sample_rate;
        let cache_path = self.cache_path(asset, project_rate);

        if let Some(file) = cache_path
            .as_deref()
            .and_then(|path| DecodedFile::open(path, project_rate))
        {
            return Ok(self.streamed(file));
        }

        let bytes = read_bytes(asset)
            .map_err(DecodeError::Store)
            .map_err(asset_error)?;
        let extension = Path::new(&asset.path)
            .extension()
            .and_then(|extension| extension.to_str());
        let decoded = decode_bytes(bytes, extension).map_err(asset_error)?;
        // shortcut: the whole asset is decoded in RAM once, to build its cache file, and freed
        // right after. Decode and resample in pieces if one very long asset strains the RAM.
        let decoded = resample(decoded, project_rate).map_err(asset_error)?;

        if let Some(path) = &cache_path {
            match write_cache(path, &decoded, project_rate) {
                Ok(file) => return Ok(self.streamed(file)),
                Err(error) => {
                    self.fallbacks.insert(
                        asset_id,
                        format!(
                            "{} stays in RAM because its decoded audio cannot be cached: {error}",
                            asset.path
                        ),
                    );
                }
            }
        }

        let source = RamSource::from_decoded(decoded);
        Ok(CachedAsset {
            bytes: source.size_bytes(),
            source: Arc::new(source),
            stream: None,
        })
    }

    /// Where the decoded audio of `asset` is cached, when it is long enough to stream.
    fn cache_path(&self, asset: &Asset, project_rate: u32) -> Option<PathBuf> {
        let dir = self.streaming.dir.as_ref()?;
        let ratio = f64::from(project_rate) / f64::from(asset.sample_rate.max(1));
        let decoded_bytes = asset.frames as f64 * ratio * f64::from(asset.channels.max(1)) * 4.0;
        if decoded_bytes < self.streaming.threshold_bytes as f64 {
            return None;
        }
        Some(dir.join(format!("{}-{project_rate}.apld", asset.sha256)))
    }

    fn streamed(&self, file: DecodedFile) -> CachedAsset {
        match self.streaming.mode {
            StreamMode::Live => {
                let stream = Arc::new(StreamSource::new(file));
                CachedAsset {
                    source: Arc::clone(&stream) as Arc<dyn AudioSource>,
                    stream: Some(stream),
                    bytes: StreamSource::ram_bytes(),
                }
            }
            StreamMode::Offline => CachedAsset {
                source: Arc::new(FileSource::new(file)),
                stream: None,
                bytes: 0,
            },
        }
    }

    /// Adds a source that is already at the project rate. Used by tests that build audio in
    /// memory.
    pub fn insert(&mut self, asset: AssetId, source: Arc<dyn AudioSource>) {
        self.assets.insert(
            asset,
            CachedAsset {
                source,
                stream: None,
                bytes: 0,
            },
        );
    }

    /// RAM held by decoded audio and by the chunk buffers of streamed assets.
    #[must_use]
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// What the user should know about how the audio was loaded, such as nearing the memory limit.
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        let mut warnings: Vec<String> = self.fallbacks.values().cloned().collect();
        if self.total_bytes > RAM_WARNING_BYTES {
            let gib = self.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            warnings.push(format!(
                "decoded audio uses {gib:.1} GiB of RAM, which is past the 2 GiB budget"
            ));
        }
        warnings
    }

    pub(crate) fn get(&self, asset: AssetId) -> Option<&Arc<dyn AudioSource>> {
        self.assets.get(&asset).map(|cached| &cached.source)
    }

    /// The asset's stream, when the prefetch thread has to keep it loaded.
    pub(crate) fn stream(&self, asset: AssetId) -> Option<&Arc<StreamSource>> {
        self.assets.get(&asset)?.stream.as_ref()
    }
}

/// Writes the cache file of a decoded asset and opens it.
fn write_cache(path: &Path, decoded: &Decoded, project_rate: u32) -> io::Result<DecodedFile> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    write_decoded(path, decoded)?;
    DecodedFile::open(path, project_rate)
        .ok_or_else(|| io::Error::other("the cache file cannot be read back"))
}

fn decode_asset(
    asset_id: AssetId,
    asset: &Asset,
    project_rate: u32,
    read_bytes: &mut impl FnMut(&Asset) -> io::Result<Vec<u8>>,
) -> Result<Decoded, EngineError> {
    let asset_error = |source| EngineError::Asset {
        asset: asset_id,
        path: asset.path.clone(),
        source,
    };
    let bytes = read_bytes(asset)
        .map_err(DecodeError::Store)
        .map_err(asset_error)?;
    let extension = Path::new(&asset.path)
        .extension()
        .and_then(|extension| extension.to_str());
    let decoded = decode_bytes(bytes, extension).map_err(asset_error)?;
    resample(decoded, project_rate).map_err(asset_error)
}

fn pad_assets(state: &ProjectState) -> BTreeSet<AssetId> {
    state
        .devices
        .values()
        .filter_map(|device| match &device.kind {
            DeviceKind::Stock(StockDevice::DrumKit(kit)) => Some(kit),
            _ => None,
        })
        .flat_map(|kit| kit.pads.values().flat_map(|pad| &pad.layers))
        .map(|layer| layer.asset)
        .collect()
}

fn placed_assets(state: &ProjectState) -> Result<BTreeSet<AssetId>, EngineError> {
    let mut assets = BTreeSet::new();
    for placement in state.placements.values() {
        let clip = state.clips.get(&placement.clip).ok_or_else(|| {
            EngineError::InvalidProject(format!("a placement uses missing clip {}", placement.clip))
        })?;
        // Only audio clips have audio to load.
        if let Some(audio) = clip.as_audio() {
            assets.insert(audio.asset);
        }
    }
    Ok(assets)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache_with_bytes(total_bytes: usize) -> AssetCache {
        AssetCache {
            total_bytes,
            ..AssetCache::default()
        }
    }

    #[test]
    fn the_warning_appears_only_past_two_gibibytes() {
        assert!(cache_with_bytes(RAM_WARNING_BYTES).warnings().is_empty());
        assert_eq!(cache_with_bytes(RAM_WARNING_BYTES + 1).warnings().len(), 1);
    }
}
