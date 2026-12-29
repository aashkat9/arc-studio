//! Arming tracks, recording takes and placing them in the project.

use super::Session;
use super::leftovers::{self, RecordingNote};
use crate::app_dirs;
use crate::edit::{self, RecordedTake};
use crate::engine::EngineHandle;
use crate::error::{CoreError, EntityKind, io_error};
use crate::integrity;
use crate::media::import::{self};
use daw_audio::{Recorded, TakeSpec};
use daw_model::{AudioEvent, ProjectState, TrackId};
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug)]
pub(super) struct RunningRecording {
    /// Where the takes are written.
    dir: PathBuf,
    takes: Vec<(TrackId, String)>,
    /// Whether the folder holds the note that lets a later session recover the takes.
    noted: bool,
}

/// What ending a recording did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingReport {
    /// Takes added to the project: one per armed track that recorded something.
    pub takes_added: usize,
    /// Frames the recorder had no room for, because the disk was too slow. Zero for a clean
    /// take.
    pub lost_frames: u64,
    /// The first error writing a take's file. The take holds what was written before it.
    pub write_error: Option<String>,
}

fn unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis())
}

/// A new folder for one recording. Two recordings started in the same millisecond, such as
/// by two processes, must not share one: finishing the first would delete the other's takes.
fn new_take_dir(recordings: &Path) -> Result<PathBuf, CoreError> {
    fs::create_dir_all(recordings).map_err(io_error(recordings))?;
    let millis = unix_millis();
    let mut attempt = 0;
    loop {
        let dir = recordings.join(format!("{millis}-{attempt}"));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => attempt += 1,
            Err(error) => return Err(io_error(&dir)(error)),
        }
    }
}

/// A file name for a take: the track's name made safe for a path, and its ID so two tracks
/// with one name do not share a file.
fn take_file_name(track_name: &str, track: TrackId) -> String {
    let raw = format!("{track_name} {}.wav", track.get());
    import::sanitized_name(Path::new(&raw))
}

/// Deletes a recording's files once the takes are in the project file, and the folder if
/// nothing else is in it.
fn remove_take_files(recorded: &Recorded, dir: &Path) {
    for take in &recorded.takes {
        let _ = fs::remove_file(&take.path);
    }
    leftovers::remove_note(dir);
    let _ = fs::remove_dir(dir);
}

impl Session {
    /// The tracks armed for recording.
    pub fn armed_tracks(&self) -> &BTreeSet<TrackId> {
        &self.armed
    }

    /// Whether a recording is running.
    pub fn is_recording(&self) -> bool {
        self.engine.as_ref().is_some_and(EngineHandle::is_recording)
    }

    pub(super) fn arm_track(&mut self, track: TrackId, armed: bool) -> Result<(), CoreError> {
        let found = self
            .state
            .tracks
            .get(&track)
            .ok_or_else(|| CoreError::not_found(EntityKind::Track, track.get()))?;
        if armed && found.input.is_none() {
            return Err(CoreError::TrackHasNoInput(track.get()));
        }
        let changed = if armed {
            self.armed.insert(track)
        } else {
            self.armed.remove(&track)
        };
        if !changed {
            return Ok(());
        }
        match self.engine.as_mut() {
            Some(engine) => engine.set_armed(self.armed.clone(), &self.state),
            None => Ok(()),
        }
    }

    /// Starts writing a take for every armed track and plays from the current position.
    pub(super) fn start_recording(&mut self) -> Result<(), CoreError> {
        self.ensure_writable()?;
        self.ensure_no_transaction()?;
        if self.engine.is_none() {
            return Err(CoreError::EngineUnavailable("record_start"));
        }
        let dir = new_take_dir(&app_dirs::recordings_dir())?;
        let takes: Vec<TakeSpec> = self
            .armed
            .iter()
            .filter_map(|id| {
                let track = self.state.tracks.get(id)?;
                Some(TakeSpec {
                    track: *id,
                    input: track.input?,
                    path: dir.join(take_file_name(&track.name, *id)),
                })
            })
            .collect::<Vec<_>>();
        let noted_takes = takes
            .iter()
            .filter_map(|take| {
                let name = take.path.file_name()?.to_str()?;
                Some((take.track, name.to_owned()))
            })
            .collect();
        let engine = self.engine.as_mut().expect("checked above");
        if let Err(error) = engine.controller().record_start(takes) {
            let _ = fs::remove_dir(&dir);
            return Err(error.into());
        }
        self.recording = Some(RunningRecording {
            dir,
            takes: noted_takes,
            noted: false,
        });
        Ok(())
    }

    /// Writes the running recording's note once audio arrives, which is when the take's start
    /// is known.
    pub(super) fn note_recording(&mut self) {
        let Some(recording) = self.recording.as_mut().filter(|recording| !recording.noted) else {
            return;
        };
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        let controller = engine.controller();
        let Some((start_samples, _)) = controller.recording_progress() else {
            return;
        };
        let round_trip_frames = controller.round_trip_frames().unwrap_or(0);
        let written = fs::canonicalize(&self.file).and_then(|project| {
            let note = RecordingNote {
                project,
                start_samples,
                round_trip_frames,
                takes: recording.takes.clone(),
            };
            note.write(&recording.dir)
        });
        match written {
            Ok(()) => recording.noted = true,
            Err(error) => tracing::warn!(%error, "a crash now would not offer the takes back"),
        }
    }

    /// The folders of interrupted recordings of this project. Only a session that holds the
    /// lock looks, so no other process can be recording into them.
    pub(super) fn leftovers(&self) -> Vec<(PathBuf, RecordingNote)> {
        if self.lock.is_none() {
            return Vec::new();
        }
        let Ok(project) = fs::canonicalize(&self.file) else {
            return Vec::new();
        };
        let running = self.recording.as_ref().map(|recording| &recording.dir);
        let mut found = leftovers::find(&app_dirs::recordings_dir(), &project);
        found.retain(|(dir, _)| Some(dir) != running);
        found
    }

    /// How many takes of interrupted recordings [`Session::recover_takes`] can add.
    pub fn leftover_takes(&self) -> usize {
        self.leftovers()
            .iter()
            .map(|(dir, note)| note.recorded(dir).takes.len())
            .sum()
    }

    /// Adds the takes of interrupted recordings where they were recorded, saves, and then
    /// deletes their files. Returns how many were added.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::RecordingKept`] when takes cannot be added, for example because
    /// their track only exists in an autosave that was not restored. Their files stay.
    pub fn recover_takes(&mut self) -> Result<usize, CoreError> {
        self.ensure_writable()?;
        self.ensure_no_transaction()?;
        let mut total = 0;
        for (dir, note) in self.leftovers() {
            let recorded = note.recorded(&dir);
            let (state, added) = self.state_with_takes(&recorded, &dir)?;
            if added > 0 {
                let before = std::mem::replace(&mut self.state, state);
                self.history
                    .record_replacement("recover recording", before, &self.state);
                self.save()?;
                total += added;
            }
            remove_take_files(&recorded, &dir);
        }
        self.resync_engine()?;
        Ok(total)
    }

    pub(super) fn finish_recording_if_running(&mut self) -> Result<(), CoreError> {
        if self.is_recording() {
            self.stop_recording()?;
        }
        Ok(())
    }

    /// Ends the recording and adds the takes to the project as one undo step, each one on its
    /// armed track, in place of whatever the track had there. The transport keeps playing.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::TransactionActive`] while a transaction is open, in which case
    /// the recording goes on, and [`CoreError::RecordingKept`] when the takes cannot be added.
    /// Their files stay in the folder the error names.
    pub(super) fn stop_recording(&mut self) -> Result<RecordingReport, CoreError> {
        self.ensure_no_transaction()?;
        let engine = self
            .engine
            .as_mut()
            .ok_or(CoreError::EngineUnavailable("record_stop"))?;
        let recorded = engine.controller().record_stop()?;
        let dir = self.recording.take().map(|recording| recording.dir);

        let takes_added = match &dir {
            Some(dir) => self.add_recorded_takes(&recorded, dir)?,
            None => 0,
        };
        Ok(RecordingReport {
            takes_added,
            lost_frames: recorded.lost_frames,
            write_error: recorded.error,
        })
    }

    /// Stores each take in the project file and places it. Nothing changes unless every take
    /// goes in, so a failure leaves the project as it was and the files where they are.
    pub(super) fn add_recorded_takes(
        &mut self,
        recorded: &Recorded,
        dir: &Path,
    ) -> Result<usize, CoreError> {
        let (state, added) = self.state_with_takes(recorded, dir)?;
        if added > 0 {
            let before = std::mem::replace(&mut self.state, state);
            self.history.mark_changed();
            self.history.record(Some("record".to_owned()), before);
        }
        remove_take_files(recorded, dir);
        if added > 0 {
            self.resync_engine()?;
        }
        Ok(added)
    }

    /// The project with the takes added, and how many were.
    fn state_with_takes(
        &self,
        recorded: &Recorded,
        dir: &Path,
    ) -> Result<(ProjectState, usize), CoreError> {
        let mut state = self.state.clone();
        let added = self
            .place_takes(&mut state, recorded)
            .and_then(|added| integrity::check_changes(&self.state, &state).map(|()| added))
            .map_err(|source| CoreError::RecordingKept {
                dir: dir.to_path_buf(),
                source: Box::new(source),
            })?;
        Ok((state, added))
    }

    fn place_takes(
        &self,
        state: &mut ProjectState,
        recorded: &Recorded,
    ) -> Result<usize, CoreError> {
        let skip_frames = u64::from(recorded.round_trip_frames);
        let mut added = 0;
        for take in &recorded.takes {
            if take.frames <= skip_frames {
                continue;
            }
            let imported = import::import_asset(&self.project, &take.path, &state.assets)?;
            let recorded_take = RecordedTake {
                track: take.track,
                imported,
            };
            if edit::add_recording(state, recorded_take, recorded.start_samples, skip_frames)? {
                added += 1;
            }
        }
        Ok(added)
    }

    /// A device that went away takes the recording with it, but not what was recorded: the
    /// takes go into the project, and the events say what happened.
    pub(super) fn keep_recording_after_device_loss(&mut self) -> Vec<AudioEvent> {
        if !self.is_recording() {
            return Vec::new();
        }
        match self.stop_recording() {
            Ok(report) => vec![AudioEvent::RecordingSaved {
                takes: report.takes_added,
            }],
            Err(error) => vec![AudioEvent::StreamError(error.to_string())],
        }
    }
}
