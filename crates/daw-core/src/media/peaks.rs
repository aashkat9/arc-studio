//! Waveform peaks: the lowest and highest sample of each bucket of frames, at five zoom levels,
//! so a waveform can be drawn without reading the audio again.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use daw_audio::DecodeError;
use daw_model::Asset;

use crate::app_dirs;
use crate::error::{CoreError, io_error};
use crate::project::file::ProjectFile;
use crate::project::format::validate_asset_path;

const FRAMES_PER_BUCKET: [u32; 5] = [64, 256, 1_024, 4_096, 16_384];
const CACHE_MAGIC: &[u8; 4] = b"APK1";
/// Four buckets of one level make one bucket of the next.
const MERGE: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq)]
/// The lowest and highest sample of a stretch of audio.
pub struct PeakBucket {
    /// The lowest sample.
    pub min: f32,
    /// The highest sample.
    pub max: f32,
}

impl PeakBucket {
    const EMPTY: Self = Self {
        min: f32::INFINITY,
        max: f32::NEG_INFINITY,
    };

    fn include(&mut self, other: Self) {
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
    }
}

#[derive(Debug, Clone, PartialEq)]
/// The peaks of a whole file at one zoom level.
pub struct PeakLevel {
    /// How many frames each bucket covers.
    pub frames_per_bucket: u32,
    /// Frame-major: the bucket of `channel` in frame bucket `n` is `buckets[n * channels + channel]`.
    pub buckets: Vec<PeakBucket>,
}

/// Peaks of one audio file, indexed by the file's own frames (the unit clip trims use).
#[derive(Debug, Clone, PartialEq)]
pub struct Peaks {
    /// Buckets per time step, one for each channel.
    pub channels: usize,
    /// From the finest level (64 frames per bucket) to the coarsest (16 384).
    pub levels: Vec<PeakLevel>,
}

/// Reads the peaks of an asset, from `<cache folder>/<app>/peaks/<sha256>.peaks` when it holds
/// a valid copy and otherwise by decoding the audio stored in the project file at `file`, then
/// saves them there. Takes no project lock and changes nothing but that cache file. The cache
/// lives outside the project, keyed by the audio's hash, so it never makes the project bigger
/// and can be deleted at any time.
///
/// # Errors
///
/// Returns [`CoreError::InvalidAssetPath`] when the asset's path is not a valid stored path,
/// the errors of opening the project file, and [`CoreError::Decode`] when the stored audio is
/// missing or cannot be decoded.
pub fn waveform_peaks(file: &Path, asset: &Asset) -> Result<Peaks, CoreError> {
    waveform_peaks_cached(file, asset, app_dirs::peaks_dir().as_deref())
}

/// [`waveform_peaks`] with the cache folder chosen by the caller, or `None` for no cache.
#[doc(hidden)]
pub fn waveform_peaks_cached(
    file: &Path,
    asset: &Asset,
    cache_dir: Option<&Path>,
) -> Result<Peaks, CoreError> {
    validate_asset_path(&asset.path)?;
    let cache_file = cache_path(cache_dir, asset);

    if let Some(path) = &cache_file
        && let Ok(bytes) = fs::read(path)
        && let Some(peaks) = decode_cache(&bytes, asset)
    {
        return Ok(peaks);
    }

    let audio = ProjectFile::open_read_only(file)?
        .read_asset_bytes(asset)
        .map_err(DecodeError::Store)?;
    let extension = Path::new(&asset.path)
        .extension()
        .and_then(|extension| extension.to_str());

    // Each packet is folded into the peaks and dropped, so memory holds the peaks and one
    // packet on top of the stored file, not the whole decoded audio.
    let mut builder = PeakBuilder::new(usize::from(asset.channels));
    daw_audio::decode_bytes_streaming(audio, extension, |chunk| {
        builder.push(chunk);
    })?;
    let (peaks, frames) = builder.finish();
    if let Some(path) = cache_file {
        // The cache is optional, and the peaks are in hand, so a failed write is not an error.
        if let Err(error) = write_cache(&path, &encode_cache(&peaks, frames)) {
            tracing::warn!(%error, "could not cache waveform peaks");
        }
    }
    Ok(peaks)
}

/// The project file is not trusted, so the hash only names a file when it is a plain name.
fn cache_path(cache_dir: Option<&Path>, asset: &Asset) -> Option<PathBuf> {
    let is_plain =
        !asset.sha256.is_empty() && asset.sha256.bytes().all(|b| b.is_ascii_alphanumeric());
    if !is_plain {
        return None;
    }
    Some(cache_dir?.join(format!("{}.peaks", asset.sha256)))
}

fn write_cache(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io_error(dir))?;
    }
    write_atomic(path, bytes)
}

/// Writes `bytes` to `target` so a crash leaves either the old file or the new one: write a
/// temp file, sync it, then rename it into place.
// shortcut: the folder entry is not synced. A lost rename only costs a rebuild of the cache.
fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let mut temp_name = target.file_name().unwrap_or_default().to_owned();
    temp_name.push(".tmp");
    let temp = target.with_file_name(temp_name);

    let mut file = File::create(&temp).map_err(io_error(&temp))?;
    file.write_all(bytes).map_err(io_error(&temp))?;
    file.sync_all().map_err(io_error(&temp))?;
    drop(file);

    fs::rename(&temp, target).map_err(io_error(target))
}

/// Builds the finest level one decoded chunk at a time. A bucket can span two chunks, so the
/// partly filled one is kept between calls. The channel count comes from the asset, which the
/// cache check also trusts.
struct PeakBuilder {
    channels: usize,
    /// The bucket being filled, one entry per channel.
    open: Vec<PeakBucket>,
    frames_in_open: u32,
    finest: Vec<PeakBucket>,
    frames: u64,
}

impl PeakBuilder {
    fn new(channels: usize) -> Self {
        Self {
            channels,
            open: vec![PeakBucket::EMPTY; channels],
            frames_in_open: 0,
            finest: Vec::new(),
            frames: 0,
        }
    }

    /// Takes interleaved samples. Every chunk must hold whole frames, as a decoded packet does.
    fn push(&mut self, samples: &[f32]) {
        debug_assert_eq!(samples.len() % self.channels, 0);
        for frame in samples.chunks_exact(self.channels) {
            for (bucket, &sample) in self.open.iter_mut().zip(frame) {
                bucket.include(PeakBucket {
                    min: sample,
                    max: sample,
                });
            }
            self.frames += 1;
            self.frames_in_open += 1;
            if self.frames_in_open == FRAMES_PER_BUCKET[0] {
                self.close_open_bucket();
            }
        }
    }

    fn close_open_bucket(&mut self) {
        self.finest.extend_from_slice(&self.open);
        self.open.fill(PeakBucket::EMPTY);
        self.frames_in_open = 0;
    }

    /// The peaks at every level, and how many frames went in.
    fn finish(mut self) -> (Peaks, u64) {
        if self.frames_in_open > 0 {
            self.close_open_bucket();
        }
        let channels = self.channels;
        let mut levels = vec![PeakLevel {
            frames_per_bucket: FRAMES_PER_BUCKET[0],
            buckets: self.finest,
        }];
        for &frames_per_bucket in &FRAMES_PER_BUCKET[1..] {
            let finer = &levels[levels.len() - 1];
            let buckets = merge_buckets(&finer.buckets, channels);
            levels.push(PeakLevel {
                frames_per_bucket,
                buckets,
            });
        }
        (Peaks { channels, levels }, self.frames)
    }
}

fn merge_buckets(finer: &[PeakBucket], channels: usize) -> Vec<PeakBucket> {
    let group_len = MERGE * channels;
    let mut merged = Vec::with_capacity(finer.len().div_ceil(group_len) * channels);
    for group in finer.chunks(group_len) {
        for channel in 0..channels {
            let mut bucket = PeakBucket::EMPTY;
            for &finer_bucket in group.iter().skip(channel).step_by(channels) {
                bucket.include(finer_bucket);
            }
            merged.push(bucket);
        }
    }
    merged
}

// Cache layout, all little-endian: magic, channels u32, frames u64, level count u32, then per
// level its frames per bucket u32, its bucket count u32 and a min and max f32 per bucket.

fn encode_cache(peaks: &Peaks, frames: u64) -> Vec<u8> {
    let channels = u32::try_from(peaks.channels).unwrap_or(u32::MAX);
    let mut bytes = Vec::new();
    bytes.extend_from_slice(CACHE_MAGIC);
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&frames.to_le_bytes());
    bytes.extend_from_slice(&(peaks.levels.len() as u32).to_le_bytes());
    for level in &peaks.levels {
        bytes.extend_from_slice(&level.frames_per_bucket.to_le_bytes());
        bytes.extend_from_slice(&(level.buckets.len() as u32).to_le_bytes());
        for bucket in &level.buckets {
            bytes.extend_from_slice(&bucket.min.to_le_bytes());
            bytes.extend_from_slice(&bucket.max.to_le_bytes());
        }
    }
    bytes
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(len)?;
        self.0 = tail;
        Some(head)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
}

/// `None` unless the cache is exactly what [`PeakBuilder`] would make for this asset.
fn decode_cache(bytes: &[u8], asset: &Asset) -> Option<Peaks> {
    let mut reader = Reader(bytes);
    if reader.take(CACHE_MAGIC.len())? != CACHE_MAGIC {
        return None;
    }
    let channels = usize::try_from(reader.u32()?).ok()?;
    if channels == 0 || channels != usize::from(asset.channels) || reader.u64()? != asset.frames {
        return None;
    }
    if usize::try_from(reader.u32()?).ok()? != FRAMES_PER_BUCKET.len() {
        return None;
    }

    let mut levels = Vec::with_capacity(FRAMES_PER_BUCKET.len());
    for expected_size in FRAMES_PER_BUCKET {
        if reader.u32()? != expected_size {
            return None;
        }
        let expected_count = asset.frames.div_ceil(u64::from(expected_size)) * channels as u64;
        let count = usize::try_from(reader.u32()?).ok()?;
        if count as u64 != expected_count || reader.0.len() / 8 < count {
            return None;
        }
        let mut buckets = Vec::with_capacity(count);
        for _ in 0..count {
            buckets.push(PeakBucket {
                min: reader.f32()?,
                max: reader.f32()?,
            });
        }
        levels.push(PeakLevel {
            frames_per_bucket: expected_size,
            buckets,
        });
    }
    reader.0.is_empty().then_some(Peaks { channels, levels })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(frames: usize, channels: usize) -> Vec<f32> {
        (0..frames * channels)
            .map(|index| ((index * 7919) % 2_000) as f32 / 1_000.0 - 1.0)
            .collect()
    }

    fn build_in_chunks(samples: &[f32], channels: usize, frames_per_chunk: usize) -> Peaks {
        let mut builder = PeakBuilder::new(channels);
        for chunk in samples.chunks(frames_per_chunk * channels) {
            builder.push(chunk);
        }
        builder.finish().0
    }

    #[test]
    fn peaks_do_not_depend_on_how_the_samples_are_chunked() {
        for channels in [1, 2] {
            let all = samples(5_000, channels);
            let whole = build_in_chunks(&all, channels, 5_000);
            // 37 frames never divides a 64-frame bucket, so buckets span chunk boundaries.
            for frames_per_chunk in [1, 37, 64, 1_153] {
                assert_eq!(
                    build_in_chunks(&all, channels, frames_per_chunk),
                    whole,
                    "{channels} channels in chunks of {frames_per_chunk} frames"
                );
            }
        }
    }

    #[test]
    fn a_partly_filled_last_bucket_still_counts() {
        let (peaks, frames) = {
            let mut builder = PeakBuilder::new(1);
            builder.push(&[0.5; 100]);
            builder.finish()
        };
        assert_eq!(frames, 100);
        assert_eq!(peaks.levels[0].buckets.len(), 2);
    }
}
