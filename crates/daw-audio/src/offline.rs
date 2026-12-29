//! Rendering a graph to memory and to a WAV file. This is also the engine's test backend:
//! there is no separate mock (design doc §8).

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use daw_dsp::ProcessConfig;
use hound::{SampleFormat, WavSpec, WavWriter};

use crate::{EngineError, Graph};

/// Frames per `Graph::process` call when rendering.
pub const OFFLINE_BLOCK_FRAMES: usize = 512;

/// The graph configuration for rendering at `sample_rate`.
#[must_use]
pub fn offline_config(sample_rate: u32) -> ProcessConfig {
    ProcessConfig {
        sample_rate: f64::from(sample_rate),
        max_block_size: OFFLINE_BLOCK_FRAMES,
        input_channels: 2,
        output_channels: 2,
    }
}

#[derive(Debug, Clone, PartialEq)]
/// The result of an offline render: two channels of equal length.
pub struct RenderedAudio {
    /// The left channel.
    pub left: Vec<f32>,
    /// The right channel.
    pub right: Vec<f32>,
    /// Frames per second.
    pub sample_rate: u32,
}

impl RenderedAudio {
    /// The length in frames.
    #[must_use]
    pub fn frames(&self) -> usize {
        self.left.len()
    }
}

/// Renders the whole project, from time zero to the end of the last clip and any tail after
/// it (see [`Graph::render_length_samples`]).
pub fn render_all(graph: &mut Graph) -> RenderedAudio {
    let end = graph.render_length_samples();
    render(graph, 0, end)
}

/// Like [`render_all`], but stops and returns `None` once `cancel` is set.
pub fn render_all_cancellable(graph: &mut Graph, cancel: &AtomicBool) -> Option<RenderedAudio> {
    let end = graph.render_length_samples();
    render_cancellable(graph, 0, end, cancel)
}

/// Renders project time `start..end`. The graph's output trails project time by its latency,
/// so this runs the graph that much longer and drops the leading frames. Use a freshly
/// compiled graph: filters and delay lines keep their history between calls.
///
/// # Panics
///
/// Never in practice: nothing can cancel this render.
///
/// # Examples
///
/// ```
/// use daw_audio::{AssetCache, compile, offline_config, render};
/// use daw_model::ProjectState;
///
/// let project = ProjectState::new(48_000, 120.0)?;
/// let mut graph = compile(&project, &AssetCache::default(), offline_config(48_000))?;
/// let audio = render(&mut graph, 0, 480);
/// assert_eq!(audio.frames(), 480);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn render(graph: &mut Graph, start: u64, end: u64) -> RenderedAudio {
    render_cancellable(graph, start, end, &AtomicBool::new(false))
        .expect("a flag nobody can set never cancels")
}

/// Like [`render`], but checks `cancel` before each block and returns `None` once it is set.
pub fn render_cancellable(
    graph: &mut Graph,
    start: u64,
    end: u64,
    cancel: &AtomicBool,
) -> Option<RenderedAudio> {
    let frames_wanted = end.saturating_sub(start) as usize;
    let mut frames_to_drop = graph.latency_samples() as usize;
    let mut audio = RenderedAudio {
        left: Vec::with_capacity(frames_wanted),
        right: Vec::with_capacity(frames_wanted),
        sample_rate: graph.sample_rate(),
    };

    let mut block_left = [0.0_f32; OFFLINE_BLOCK_FRAMES];
    let mut block_right = [0.0_f32; OFFLINE_BLOCK_FRAMES];
    let mut position = start;
    while audio.left.len() < frames_wanted {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let frames = OFFLINE_BLOCK_FRAMES.min(frames_wanted + frames_to_drop - audio.left.len());
        graph.process(
            position,
            &mut block_left[..frames],
            &mut block_right[..frames],
        );
        position += frames as u64;

        let dropped = frames_to_drop.min(frames);
        frames_to_drop -= dropped;
        audio.left.extend_from_slice(&block_left[dropped..frames]);
        audio.right.extend_from_slice(&block_right[dropped..frames]);
    }
    Some(audio)
}

/// Writes 32-bit float stereo. The file appears only when it is complete: the data goes to
/// `<path>.tmp` first and is renamed over `path`.
///
/// # Errors
///
/// Returns [`EngineError::WriteWav`] or [`EngineError::Io`] when the file cannot be written.
pub fn write_wav(path: &Path, audio: &RenderedAudio) -> Result<(), EngineError> {
    let mut temp_name = OsString::from(path.as_os_str());
    temp_name.push(".tmp");
    let temp_path = Path::new(&temp_name);

    let result = write_samples(temp_path, audio).and_then(|()| {
        fs::rename(temp_path, path).map_err(|source| EngineError::Io {
            path: path.to_path_buf(),
            source,
        })
    });
    if result.is_err() {
        let _ = fs::remove_file(temp_path);
    }
    result
}

fn write_samples(path: &Path, audio: &RenderedAudio) -> Result<(), EngineError> {
    let wav_error = |source| EngineError::WriteWav {
        path: path.to_path_buf(),
        source,
    };
    let spec = WavSpec {
        channels: 2,
        sample_rate: audio.sample_rate,
        bits_per_sample: 32,
        sample_format: SampleFormat::Float,
    };
    let mut writer = WavWriter::create(path, spec).map_err(wav_error)?;
    for (left, right) in audio.left.iter().zip(&audio.right) {
        writer.write_sample(*left).map_err(wav_error)?;
        writer.write_sample(*right).map_err(wav_error)?;
    }
    writer.finalize().map_err(wav_error)
}
