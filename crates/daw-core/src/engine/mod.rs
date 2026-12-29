//! The running audio engine, and everything that reaches `daw-audio`.

pub(crate) mod devices;
pub(crate) mod render;
pub(crate) mod telemetry;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use daw_audio::{
    AssetCache, AudioEngine, AudioStatusEvent, CpalBackend, EngineController, EngineInput,
    LiveOptions, LiveStream, ProcessConfig, QueueSizes, StreamConfig, StreamMode,
    engine_pair_with_input, offline_config,
};
use daw_model::{ProjectState, TrackId};

use crate::app_dirs;
use crate::error::CoreError;
use crate::project::file::ProjectFile;

/// Long assets stream from decoded cache files in the user's cache folder. Without a cache
/// folder everything stays in RAM.
pub(crate) fn stream_config(mode: StreamMode) -> StreamConfig {
    match app_dirs::decoded_dir() {
        Some(dir) => StreamConfig::new(dir, mode),
        None => StreamConfig::default(),
    }
}

/// The control side of a running audio engine, together with the audio files it plays.
///
/// Keep it alive for as long as the sound should play: dropping a live handle stops the stream.
pub struct EngineHandle {
    // Held for its Drop: it owns the sound card stream. First, so it stops before the
    // controller frees what the audio thread was playing.
    stream: Option<LiveStream>,
    controller: EngineController,
    assets: AssetCache,
    file: PathBuf,
    buffer_frames: Option<u32>,
}

impl std::fmt::Debug for EngineHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineHandle")
            .field("file", &self.file)
            .finish_non_exhaustive()
    }
}

impl EngineHandle {
    /// Opens the sound card, builds the engine for `state` and starts the stream.
    ///
    /// # Errors
    ///
    /// Fails when there is no usable output device, an asset cannot be loaded, the routing is
    /// invalid, or the stream cannot start.
    pub fn start_live(
        file: &Path,
        state: &ProjectState,
        options: &LiveOptions,
    ) -> Result<Self, CoreError> {
        let mut backend = CpalBackend::open(options, state.project_sample_rate)?;
        let (controller, engine) = engine_pair_with_input(
            offline_config(state.project_sample_rate),
            backend.output_rate(),
            QueueSizes::default(),
            backend.take_input(),
        )?;
        let mut handle = Self::new(file, controller);
        handle.sync(state)?;
        handle.buffer_frames = backend.buffer_frames();
        handle.stream = Some(backend.start(engine)?);
        handle.follow_input_use(state)?;
        Ok(handle)
    }

    /// An engine with no sound card. The caller runs [`AudioEngine::fill`] itself, which is
    /// how tests and other hosts drive it. `input` stands in for a sound card input.
    ///
    /// # Errors
    ///
    /// Fails when an asset cannot be loaded or the routing is invalid.
    pub fn start_manual(
        file: &Path,
        state: &ProjectState,
        config: ProcessConfig,
        output_rate: u32,
        input: Option<EngineInput>,
    ) -> Result<(Self, AudioEngine), CoreError> {
        let (controller, engine) =
            engine_pair_with_input(config, output_rate, QueueSizes::default(), input)?;
        let mut handle = Self::new(file, controller);
        handle.sync(state)?;
        Ok((handle, engine))
    }

    fn new(file: &Path, controller: EngineController) -> Self {
        Self {
            controller,
            assets: AssetCache::new(stream_config(StreamMode::Live)),
            file: file.to_path_buf(),
            stream: None,
            buffer_frames: None,
        }
    }

    /// The sound card input runs only while some track has an input.
    fn follow_input_use(&self, state: &ProjectState) -> Result<(), CoreError> {
        let Some(stream) = &self.stream else {
            return Ok(());
        };
        let used = state.tracks.values().any(|track| track.input.is_some());
        stream.set_input_active(used)?;
        Ok(())
    }

    /// Loads any new audio from the project file and sends the engine the whole project.
    ///
    /// # Errors
    ///
    /// Fails when an asset cannot be loaded or the routing is invalid.
    pub fn sync(&mut self, state: &ProjectState) -> Result<(), CoreError> {
        // The project file is only opened when some audio still has to be loaded.
        let file = &self.file;
        let mut project: Option<ProjectFile> = None;
        self.assets.update(state, |asset| {
            let open = if let Some(open) = &project {
                open
            } else {
                let opened = ProjectFile::open_read_only(file)
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
                &*project.insert(opened)
            };
            open.read_asset_bytes(asset)
        })?;
        self.controller.sync(state, &self.assets)?;
        self.follow_input_use(state)
    }

    /// Sets which tracks are armed for recording and sends the engine the whole project, which
    /// is how arming reaches it.
    ///
    /// # Errors
    ///
    /// Fails when an asset cannot be loaded or the routing is invalid.
    pub(crate) fn set_armed(
        &mut self,
        armed: BTreeSet<TrackId>,
        state: &ProjectState,
    ) -> Result<(), CoreError> {
        self.controller.set_armed(armed);
        self.sync(state)
    }

    pub(crate) fn is_recording(&self) -> bool {
        self.controller.is_recording()
    }

    /// Points the engine at a copy of the project file, which holds the same audio. Nothing is
    /// reloaded: what is already loaded keeps playing.
    pub(crate) fn set_file(&mut self, file: &Path) {
        self.file = file.to_path_buf();
    }

    /// Housekeeping to run a few times a second: frees what the audio thread let go, resends
    /// anything a full queue dropped, and returns the audio thread's status events.
    ///
    /// # Errors
    ///
    /// Fails when a resync cannot compile the project.
    pub fn maintain(&mut self, state: &ProjectState) -> Result<Vec<AudioStatusEvent>, CoreError> {
        let mut events = self.controller.maintain(state, &self.assets)?;
        events.extend(self.stream.as_ref().and_then(LiveStream::callback_event));
        Ok(events)
    }

    /// Lets go of an engine whose audio callback never returns, without waiting for it.
    pub(crate) fn abandon(mut self) {
        if let Some(stream) = self.stream.take() {
            stream.abandon();
        }
    }

    /// The frames per sound card buffer, or `None` for no sound card or a device that chose its
    /// own size.
    pub fn buffer_frames(&self) -> Option<u32> {
        self.buffer_frames
    }

    /// The engine's control side.
    pub fn controller(&mut self) -> &mut EngineController {
        &mut self.controller
    }

    /// Warnings from loading the audio, such as a project close to the memory limit.
    pub fn asset_warnings(&self) -> Vec<String> {
        self.assets.warnings()
    }
}
