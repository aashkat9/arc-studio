//! Takes an interrupted recording left behind. While a recording runs its folder holds, next
//! to the audio, a note of where the takes belong, so a later session can add them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use daw_audio::{FinishedTake, Recorded};
use daw_model::TrackId;
use serde::{Deserialize, Serialize};

const NOTE_FILE: &str = "take.json";

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct RecordingNote {
    // shortcut: the project is found by its path, so takes of a project that was moved are not
    // offered. Give projects an ID if that happens.
    pub(crate) project: PathBuf,
    pub(crate) start_samples: u64,
    pub(crate) round_trip_frames: u32,
    /// The track and the file name of each take.
    pub(crate) takes: Vec<(TrackId, String)>,
}

impl RecordingNote {
    pub(crate) fn write(&self, dir: &Path) -> io::Result<()> {
        fs::write(dir.join(NOTE_FILE), serde_json::to_vec(self)?)
    }

    /// The takes in `dir` as a finished recording. A file that cannot be read is left out, so
    /// nothing later deletes it.
    pub(crate) fn recorded(&self, dir: &Path) -> Recorded {
        let takes = self
            .takes
            .iter()
            .filter_map(|(track, name)| {
                let path = dir.join(name);
                let frames = u64::from(hound::WavReader::open(&path).ok()?.duration());
                Some(FinishedTake {
                    track: *track,
                    path,
                    frames,
                })
            })
            .filter(|take| take.frames > 0)
            .collect();
        Recorded {
            takes,
            start_samples: self.start_samples,
            round_trip_frames: self.round_trip_frames,
            lost_frames: 0,
            error: None,
        }
    }
}

/// The folders under `recordings` that hold takes of `project`, oldest first.
pub(crate) fn find(recordings: &Path, project: &Path) -> Vec<(PathBuf, RecordingNote)> {
    // No folder means nothing was ever recorded.
    let Ok(entries) = fs::read_dir(recordings) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .filter_map(|entry| {
            let dir = entry.ok()?.path();
            let bytes = fs::read(dir.join(NOTE_FILE)).ok()?;
            let note: RecordingNote = serde_json::from_slice(&bytes).ok()?;
            (note.project == project).then_some((dir, note))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

pub(crate) fn remove_note(dir: &Path) {
    let _ = fs::remove_file(dir.join(NOTE_FILE));
}

/// Stops offering the takes in `dir`. Their files stay.
pub(crate) fn set_aside(dir: &Path) -> io::Result<()> {
    fs::rename(dir.join(NOTE_FILE), dir.join("take.set-aside.json"))
}
