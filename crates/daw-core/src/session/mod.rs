//! One open project. `Session` is defined here; what it does is split by concern below.

mod apply;
mod engine_sync;
mod history;
mod leftovers;
mod persistence;
mod plugin_edits;
mod plugins;
mod recording;
mod transport;

pub use recording::RecordingReport;
pub use transport::ActionResult;

use crate::engine::EngineHandle;
use crate::error::CoreError;
use crate::plugins::live::{LivePlugins, PluginSuspect};
use crate::plugins::states::PluginStateStore;
use crate::project::file::{AutosaveId, ProjectFile, ensure_parent_dir};
use crate::project::lock::{ProcessKind, ProjectLock, loading_marker};
use daw_model::{AudioOutputSettings, DEFAULT_BPM, DEFAULT_SAMPLE_RATE, ProjectState, TrackId};
use history::History;
use plugin_edits::EditorEdit;
use recording::RunningRecording;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// What `Session::open` found that the caller may want to tell the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenReport {
    /// The previous session ended without releasing the lock cleanly.
    pub previous_session_crashed: bool,
    /// Plugins that were in use when an earlier session ended without closing them.
    pub plugin_suspects: Vec<PluginSuspect>,
    /// An autosave newer than the last save. Pass it to [`Session::recover`] to restore it.
    pub recovery: Option<AutosaveId>,
}

/// One open project: its state, its lock, and its undo history.
///
/// # Examples
///
/// ```
/// use daw_core::{ProcessKind, Session};
/// use daw_model::{EditCommand, OutputTarget};
///
/// let dir = tempfile::tempdir()?;
/// # daw_core::set_state_dir(dir.path().to_path_buf());
/// let file = dir.path().join("song.arc");
/// let mut session = Session::create(&file, 48_000, 120.0, ProcessKind::Cli)?;
/// session.apply(EditCommand::TrackAdd {
///     name: "Drums".to_owned(),
///     output: OutputTarget::Parent,
///     kind: Default::default(),
/// })?;
/// assert_eq!(session.state().tracks.len(), 1);
/// assert!(session.undo()?);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Session {
    file: PathBuf,
    project: ProjectFile,
    state: ProjectState,
    history: History,
    /// Set while `transaction` holds what the user does in a plugin's own editor.
    editor_edit: Option<EditorEdit>,
    engine: Option<EngineHandle>,
    /// What `RuntimeAction::StartAudio` last started. Kept after the device is lost, so a front
    /// end can say which device went away.
    audio_settings: Option<AudioOutputSettings>,
    /// The tracks armed for recording. Not saved with the project, so opening one never starts
    /// with a live input.
    armed: BTreeSet<TrackId>,
    recording: Option<RunningRecording>,
    /// The paths of the audio this session's imports added to the project file.
    stored_imports: Vec<String>,
    /// The plugin states the project, an undo step or a redo step can name.
    plugin_states: PluginStateStore,
    // Declared after the engine, so the engine lets go of the nodes first.
    plugins: LivePlugins,
    // Held for its Drop: releasing it frees the project for the next process. A read-only
    // session has none.
    lock: Option<ProjectLock>,
}

impl Session {
    /// Creates a new project file at `file` and opens it.
    ///
    /// # Errors
    ///
    /// Fails when a file already exists there, the tempo or sample rate is invalid, or the
    /// file cannot be written.
    pub fn create(
        file: &Path,
        sample_rate: u32,
        bpm: f64,
        kind: ProcessKind,
    ) -> Result<Self, CoreError> {
        if file.exists() {
            return Err(CoreError::ProjectExists(file.to_path_buf()));
        }
        let state = ProjectState::new(sample_rate, bpm)?;
        ensure_parent_dir(file)?;
        let (lock, _) = ProjectLock::acquire(file, kind)?;
        let project = ProjectFile::create(file, &state)?;
        Ok(Self::new(file, project, state, Some(lock)))
    }

    /// A new project file with the default sample rate and tempo.
    ///
    /// # Errors
    ///
    /// See [`Session::create`].
    pub fn create_default(file: &Path, kind: ProcessKind) -> Result<Self, CoreError> {
        Self::create(file, DEFAULT_SAMPLE_RATE, DEFAULT_BPM, kind)
    }

    /// Opens a project file for editing and takes its lock.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Locked`] while another process has the project open,
    /// [`CoreError::NotAProject`] when the file is not a project file, and the errors of
    /// [`read_project`](crate::read_project) when the saved project is unusable.
    pub fn open(file: &Path, kind: ProcessKind) -> Result<(Self, OpenReport), CoreError> {
        let project = ProjectFile::open(file)?;
        let (lock, previous_session_crashed) = ProjectLock::acquire(file, kind)?;
        let state = project.read_project()?;
        let recovery = project.newest_unsaved_autosave()?;

        let mut session = Self::new(file, project, state, Some(lock));
        let report = OpenReport {
            previous_session_crashed,
            plugin_suspects: session.plugins.take_suspects(),
            recovery,
        };
        Ok((session, report))
    }

    /// Opens a project file to read and play it, without taking its lock, so it works while
    /// another process is editing. Every change, undo, save and recovery is refused with
    /// [`CoreError::ReadOnly`]; `run` still plays and renders.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::NotAProject`] when the file is missing or is not a project
    /// file, and the errors of [`read_project`](crate::read_project) when it is unusable.
    pub fn open_read_only(file: &Path) -> Result<Self, CoreError> {
        let project = ProjectFile::open_read_only(file)?;
        let state = project.read_project()?;
        Ok(Self::new(file, project, state, None))
    }

    fn new(
        file: &Path,
        project: ProjectFile,
        state: ProjectState,
        lock: Option<ProjectLock>,
    ) -> Self {
        let mut session = Self {
            file: file.to_path_buf(),
            project,
            history: History::new(state.clone()),
            state,
            editor_edit: None,
            engine: None,
            audio_settings: None,
            armed: BTreeSet::new(),
            recording: None,
            stored_imports: Vec::new(),
            plugin_states: PluginStateStore::default(),
            plugins: LivePlugins::new(&loading_marker(file), lock.is_some()),
            lock,
        };
        session.load_named_states();
        session
    }

    /// Whether edits and saving are refused.
    pub fn is_read_only(&self) -> bool {
        self.lock.is_none()
    }

    pub(super) fn ensure_writable(&self) -> Result<(), CoreError> {
        if self.is_read_only() {
            return Err(CoreError::ReadOnly);
        }
        Ok(())
    }

    /// The project file this session edits.
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The project as it is now.
    pub fn state(&self) -> &ProjectState {
        &self.state
    }
}

#[cfg(test)]
mod tests {
    use daw_model::{ClipId, DeviceTarget, GainParams, OutputTarget, StockDevice, Tick};
    use tempfile::TempDir;

    use super::*;
    use daw_audio::Recorded;
    use daw_model::{DeviceId, DeviceKind, EditCommand};
    use std::fs;

    /// A recorded take becomes an asset and a placement. It overwrites what was under it, one
    /// undo brings everything back, and the temporary file is gone either way.
    #[test]
    fn committing_a_take_places_it_over_a_clip_and_one_undo_removes_it() {
        crate::test_support::init_state_dir();
        let dir = TempDir::new().unwrap();
        let mut session = Session::create(
            &dir.path().join("demo.arc"),
            48_000,
            120.0,
            ProcessKind::Cli,
        )
        .unwrap();
        let track = session
            .apply(EditCommand::TrackAdd {
                name: "Vocals".to_owned(),
                output: OutputTarget::Parent,
                kind: Default::default(),
            })
            .unwrap()
            .created
            .map(TrackId::new)
            .unwrap();
        let tone = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav");
        let clip = session
            .apply(EditCommand::ClipImport { path: tone })
            .unwrap()
            .created
            .map(ClipId::new)
            .unwrap();
        session
            .apply(EditCommand::PlacementAdd {
                clip,
                track,
                start: Tick(0),
                end: None,
                sub_track: None,
            })
            .unwrap();
        let before = session.state().clone();

        let take_dir = dir.path().join("takes");
        fs::create_dir(&take_dir).unwrap();
        let take_path = take_dir.join("take.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&take_path, spec).unwrap();
        for _ in 0..4_800 {
            writer.write_sample(1_000_000_i32).unwrap();
        }
        writer.finalize().unwrap();
        let recorded = Recorded {
            takes: vec![daw_audio::FinishedTake {
                track,
                path: take_path.clone(),
                frames: 4_800,
            }],
            start_samples: 1_000,
            round_trip_frames: 0,
            lost_frames: 0,
            error: None,
        };

        let added = session.add_recorded_takes(&recorded, &take_dir).unwrap();

        assert_eq!(added, 1);
        assert_eq!(session.state().assets.len(), before.assets.len() + 1);
        assert_ne!(session.state().placements, before.placements);
        assert!(!take_path.exists());
        assert_eq!(session.undo_label(), Some("record"));

        assert!(session.undo().unwrap());
        assert_eq!(session.state().placements, before.placements);
        assert_eq!(session.state().assets, before.assets);
    }

    /// Live commands validate their input, so no public call can break the project. This
    /// corrupts the state by hand to check the safety net in `commit_transaction`.
    #[test]
    fn a_failed_check_at_commit_restores_the_state_from_before_the_drag() {
        crate::test_support::init_state_dir();
        let dir = TempDir::new().unwrap();
        let mut session = Session::create(
            &dir.path().join("demo.arc"),
            48_000,
            120.0,
            ProcessKind::Cli,
        )
        .unwrap();
        let track = session
            .apply(EditCommand::TrackAdd {
                name: "A".to_owned(),
                output: OutputTarget::Parent,
                kind: Default::default(),
            })
            .unwrap()
            .created
            .map(TrackId::new)
            .unwrap();
        let device = session
            .apply(EditCommand::DeviceInsert {
                target: DeviceTarget::Track(track),
                index: None,
                name: None,
                device: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
            })
            .unwrap()
            .created
            .map(DeviceId::new)
            .unwrap();
        session.save().unwrap();
        let before_drag = session.state().clone();

        session.begin_transaction("Gain").unwrap();
        session
            .apply_live(EditCommand::SetDeviceParam {
                device,
                param: "gain.gain_db".parse().unwrap(),
                value: -6.0,
            })
            .unwrap();
        session
            .state
            .layout
            .push(daw_model::LayoutItem::Track(TrackId::new(9_999)));

        let result = session.commit_transaction();

        assert!(result.is_err());
        assert_eq!(session.state(), &before_drag);
        assert!(!session.is_dirty());
        assert_eq!(session.undo_label(), None, "the drag left no undo step");
    }

    #[test]
    fn a_plugin_on_a_group_is_titled_after_the_group() {
        use daw_model::{
            Chain, ChainId, Container, DeviceCategory, DeviceInstance, ExternalDevice, Group,
            GroupId, PluginFormat, PluginStateRef,
        };

        crate::test_support::init_state_dir();
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("demo.arc");
        let mut session = Session::create(&file, 48_000, 120.0, ProcessKind::Cli).unwrap();
        let [straight, container, nested] = [1, 2, 3].map(DeviceId::new);
        let (chain, group) = (ChainId::new(4), GroupId::new(5));
        let external = || {
            DeviceKind::External(ExternalDevice {
                format: PluginFormat::Clap,
                plugin_id: "test.plugin".to_owned(),
                plugin_name: "Test".to_owned(),
                vendor: String::new(),
                plugin_version: "1.0".to_owned(),
                category: DeviceCategory::Effect,
                bundle_hint: None,
                state: PluginStateRef::default(),
                params: Default::default(),
                pinned_params: Vec::new(),
                overlapping_notes: None,
            })
        };
        let holder = DeviceKind::Container(Container {
            category: DeviceCategory::Effect,
            chains: vec![chain],
        });
        for (id, kind) in [
            (straight, external()),
            (container, holder),
            (nested, external()),
        ] {
            let instance = DeviceInstance {
                id,
                name: "Comp".to_owned(),
                bypassed: false,
                kind,
            };
            session.state.devices.insert(id, instance);
        }
        let mut inner = Chain::new("Wet".to_owned());
        inner.devices = vec![nested];
        session.state.chains.insert(chain, inner);
        let mut found = Group::new("Synths".to_owned());
        found.device_chain = vec![straight, container];
        session.state.groups.insert(group, found);

        for device in [straight, nested] {
            assert_eq!(
                session.editor_title(device).unwrap(),
                "Synths \u{2014} Comp"
            );
        }
    }
}
