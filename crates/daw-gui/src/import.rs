//! Import audio or MIDI: pick a file, then one undo step that imports it and places it.

use std::path::PathBuf;

use daw_model::{ClipId, EditCommand, PartNumber, PlacementId, Tick, TrackKind};
use iced::Task;

use crate::app::{App, Message};
use crate::arrange_rows::Lane;
use crate::dialogs::Dialog;
use crate::file_dialog::{FileDialog, Purpose};

const MIDI_EXTENSIONS: [&str; 2] = ["mid", "midi"];
const AUDIO_EXTENSIONS: [&str; 6] = ["wav", "flac", "ogg", "mp3", "aif", "aiff"];

impl App {
    pub(crate) fn choose_audio_file(&mut self) -> Task<Message> {
        if self.session.is_none() {
            return Task::none();
        }
        let dialog = FileDialog {
            purpose: Purpose::Open,
            title: "Import audio",
            filter_name: "Audio".to_owned(),
            extensions: &AUDIO_EXTENSIONS,
            folder: None,
            file_name: None,
        };
        self.show_file_dialog(dialog, Message::ImportPicked)
    }

    /// Copies `path` into the project file and places it at the playhead on the selected audio
    /// track, or on a new one when none is selected. An instrument track cannot take audio, so
    /// with one selected the user is asked first.
    pub(crate) fn import_audio(&mut self, path: PathBuf) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let target = self.view.selected_track;
        let instrument = target
            .and_then(|track| session.state().tracks.get(&track))
            .filter(|track| track.kind == TrackKind::Instrument);
        if let Some(track) = instrument {
            self.dialog = Some(Dialog::AudioTrackNeeded {
                track_name: track.name.clone(),
                path,
            });
            return;
        }
        let start = self.playhead();
        self.import_audio_to(path, target.map(Lane::main), start);
    }

    /// Imports onto `target`, or onto a new audio track, as one undo step.
    pub(crate) fn import_audio_to(&mut self, path: PathBuf, target: Option<Lane>, start: Tick) {
        self.begin_gesture("Import audio".to_owned());
        if self.gesture.is_none() {
            return;
        }
        // The import is the only step that realistically fails, and it runs first, so a
        // failure leaves an empty transaction and no undo step.
        let imported = self.import_and_place(path, target, start);
        self.end_gesture();
        match imported {
            Some(placement) => self.select_placement(Some(placement)),
            None => self.show_error("The audio file was not imported."),
        }
    }

    fn import_and_place(
        &mut self,
        path: PathBuf,
        target: Option<Lane>,
        start: Tick,
    ) -> Option<PlacementId> {
        let clip = ClipId::new(self.apply_edit(EditCommand::ClipImport { path })?.created?);
        let lane = match target {
            Some(lane) => lane,
            None => Lane::main(self.add_default_track(TrackKind::Audio)?),
        };
        self.place_at(clip, lane, start)
    }

    fn place_at(&mut self, clip: ClipId, lane: Lane, start: Tick) -> Option<PlacementId> {
        let applied = self.apply_edit(EditCommand::PlacementAdd {
            clip,
            track: lane.track,
            start,
            end: None,
            sub_track: lane.sub_track,
        })?;
        applied.created.map(PlacementId::new)
    }

    pub(crate) fn choose_midi_file(&mut self) -> Task<Message> {
        if self.session.is_none() {
            return Task::none();
        }
        let dialog = FileDialog {
            purpose: Purpose::Open,
            title: "Import MIDI",
            filter_name: "MIDI".to_owned(),
            extensions: &MIDI_EXTENSIONS,
            folder: None,
            file_name: None,
        };
        self.show_file_dialog(dialog, Message::ImportMidiPicked)
    }

    /// Reads a `.mid` file into a clip on the selected instrument track, for the instrument
    /// chosen there, or on a new track, as one undo step.
    pub(crate) fn import_midi(&mut self, path: PathBuf) {
        self.begin_gesture("Import MIDI".to_owned());
        if self.gesture.is_none() {
            return;
        }
        let imported = self.import_midi_and_place(path);
        self.end_gesture();
        match imported {
            Some(placement) => self.select_placement(Some(placement)),
            None => self.show_error("The MIDI file was not imported."),
        }
    }

    fn import_midi_and_place(&mut self, path: PathBuf) -> Option<PlacementId> {
        let selected = self.view.selected_track.filter(|id| {
            self.session.as_ref().is_some_and(|session| {
                session
                    .state()
                    .tracks
                    .get(id)
                    .is_some_and(|track| track.kind == TrackKind::Instrument)
            })
        });
        let part = selected.map_or(PartNumber::FIRST, |track| self.instrument_pick(track).part);
        // Reading comes before adding a track, so a file that cannot be read adds none.
        let applied = self.apply_edit(EditCommand::MidiImport { path, part })?;
        let clip = ClipId::new(applied.created?);
        let track = match selected {
            Some(track) => track,
            None => self.add_default_track(TrackKind::Instrument)?,
        };
        self.place_at(clip, Lane::main(track), self.playhead())
    }
}
