//! The modal host. M7 restyles the cards and adds Export and Audio output.

mod about;
mod add_track;
mod audio_output;
mod audio_track_needed;
mod confirm_removal;
mod export;
pub(crate) mod new_project;
mod parts;
mod plugin_crash;
mod recover;
mod save_failed;
mod unsaved;

pub(crate) use plugin_crash::{crashed, suspect_notice};
use std::path::PathBuf;

use daw_core::LostConnection;
use daw_model::{DeviceId, DeviceKind, PartNumber, TrackKind};
use iced::widget::{Space, center, container, opaque, operation, stack};
use iced::{Color, Element, Task};

use crate::app::{App, Message};
use crate::instruments::InstrumentFilter;
use crate::instruments::{self, InstrumentChoice};
use crate::removal::Removal;
use crate::theme;

pub use add_track::AddTrackForm;
pub use audio_output::AudioForm;
#[cfg(test)]
pub use export::ExportPhase;
#[cfg(test)]
pub(crate) use export::render_to_file;
pub use export::{ExportError, ExportForm};
pub use new_project::NewProjectForm;
pub use recover::Recovery;

#[derive(Debug, Clone)]
pub enum Dialog {
    About,
    /// An autosave newer than the last save, offered before any edit.
    Recover(Recovery),
    /// Sets up a new project. Also shown when no project is open or one could not be opened.
    NewProject(NewProjectForm),
    Export(ExportForm),
    AudioOutput(AudioForm),
    /// The open project has changes that leaving it would lose.
    Unsaved(PendingAction),
    /// The original of an older project could not be kept, so the save wrote nothing.
    SaveFailed {
        reason: String,
        /// What the save was for, done once it works.
        then: Option<PendingAction>,
    },
    AddTrack(AddTrackForm),
    /// Audio was imported with an instrument track selected.
    AudioTrackNeeded {
        path: PathBuf,
        track_name: String,
    },
    /// The devices a crash turned off.
    PluginCrash(Vec<String>),
    /// Plugins that may have crashed an earlier session, for the user to judge.
    PluginSuspect {
        devices: Vec<DeviceId>,
        names: Vec<String>,
        /// Whether they were being called, and did not merely have their windows open.
        was_running: bool,
    },
    /// Something in use is about to be removed.
    ConfirmRemoval {
        removal: Removal,
        lost: Vec<LostConnection>,
    },
}

/// What the user was doing when the Unsaved card interrupted, to be done once it is settled.
#[derive(Debug, Clone)]
pub enum PendingAction {
    Close,
    NewProject { sample_rate: u32, bpm: f64 },
    Open(PathBuf),
    OpenWithoutPlugins(PathBuf),
}

#[derive(Debug, Clone)]
pub enum DialogMessage {
    Restore,
    SetAside,
    Create,
    SampleRateChanged(u32),
    TempoChanged(String),
    ChooseProject,
    ChooseExportFile,
    ExportFileEdited(String),
    ExportFilePicked(Option<PathBuf>),
    StartExport,
    /// The render ended: its warnings, or why it failed.
    ExportDone(Result<Vec<String>, ExportError>),
    CloseExport,
    HostChanged(String),
    /// The devices of a host, or why they could not be listed.
    DevicesLoaded(Option<String>, Result<Vec<daw_core::OutputDevice>, String>),
    /// The input device names of a host, or why they could not be listed.
    InputDevicesLoaded(Option<String>, Result<Vec<daw_core::InputDevice>, String>),
    DevicePicked(String),
    /// An input device name, or `None` for "No input".
    InputPicked(Option<String>),
    /// The "System default" row: no device is named, so the host chooses.
    DefaultPicked,
    BufferChanged(u32),
    UseDevice,
    CloseAudio,
    /// Closes the Start card and keeps the open project.
    Cancel,
    Picked(Option<PathBuf>),
    ChooseProjectWithoutPlugins,
    PickedWithoutPlugins(Option<PathBuf>),
    /// The crash notice's button: unload the plugins of the open project.
    TurnPluginsOff,
    /// The suspect notice's button.
    TurnSuspectsOff,
    /// The Unsaved card's three buttons.
    SaveAndContinue,
    DiscardAndContinue,
    CancelUnsaved,
    /// The failed-save card's "Try again" and "Save As…".
    RetrySave,
    ChooseSaveAs,
    TrackKindPicked(TrackKind),
    TrackNameChanged(String),
    InstrumentSearch(String),
    InstrumentPicked(InstrumentChoice),
    InstrumentFilterPicked(InstrumentFilter),
    /// "One instrument" or "Instrument rack".
    RackPicked(bool),
    /// Adds an instrument to the rack of a new track, or takes it out.
    PickToggled(InstrumentChoice),
    /// Enter in the instrument list: a rack track toggles the highlighted row, and any
    /// other track, or Ctrl+Enter, is created.
    SubmitPick,
    RescanPlugins,
    CreateTrack,
    ImportIntoNewAudioTrack,
    /// Cancel on the add-track and audio-track-needed cards.
    CloseCard,
    /// The removal card's button that goes ahead.
    RemoveAnyway,
    /// Where the Save As picker ended, `None` when it was closed.
    SaveAsPicked(Option<PathBuf>),
    /// Enter: presses the primary button of the open card.
    Confirm,
}

impl Dialog {
    /// What the card's primary button sends.
    fn default_action(&self) -> DialogMessage {
        match self {
            Dialog::Recover(_) => DialogMessage::Restore,
            Dialog::NewProject(_) => DialogMessage::Create,
            Dialog::Export(form) if matches!(form.phase, export::ExportPhase::Done(_)) => {
                DialogMessage::CloseExport
            }
            Dialog::Export(_) => DialogMessage::StartExport,
            Dialog::AudioOutput(_) => DialogMessage::UseDevice,
            Dialog::Unsaved(_) => DialogMessage::SaveAndContinue,
            Dialog::SaveFailed { .. } => DialogMessage::ChooseSaveAs,
            Dialog::AddTrack(_) => DialogMessage::SubmitPick,
            Dialog::AudioTrackNeeded { .. } => DialogMessage::ImportIntoNewAudioTrack,
            // Enter cancels a removal: it follows Delete too easily.
            Dialog::About
            | Dialog::PluginCrash(_)
            | Dialog::PluginSuspect { .. }
            | Dialog::ConfirmRemoval { .. } => DialogMessage::CloseCard,
        }
    }
}

pub fn card<'a>(dialog: &'a Dialog, app: &'a App, project_name: &str) -> Element<'a, Message> {
    let has_project = app.session.is_some();
    let content = match dialog {
        Dialog::About => about::view(),
        Dialog::Recover(recovery) => recover::view(recovery),
        Dialog::NewProject(form) => new_project::view(form, has_project),
        Dialog::Export(form) => export::view(form),
        Dialog::AudioOutput(form) => audio_output::view(form),
        Dialog::Unsaved(_) => unsaved::view(project_name),
        Dialog::SaveFailed { reason, .. } => save_failed::view(reason),
        Dialog::AddTrack(form) => add_track::view(form, &app.plugin_catalog, app.scanning),
        Dialog::AudioTrackNeeded { path, track_name } => audio_track_needed::view(path, track_name),
        Dialog::PluginCrash(names) => plugin_crash::view(names),
        Dialog::PluginSuspect {
            names, was_running, ..
        } => plugin_crash::suspect_view(names, *was_running),
        Dialog::ConfirmRemoval { removal, lost } => match &app.session {
            Some(session) => confirm_removal::view(removal, lost, session.state()),
            None => Space::new().into(),
        },
    };
    let width = match dialog {
        Dialog::AudioOutput(_) => 560,
        Dialog::AddTrack(_) => 760,
        Dialog::About | Dialog::AudioTrackNeeded { .. } => 420,
        _ => 520,
    };
    let card = container(content)
        .padding(iced::Padding {
            top: 22.0,
            right: 24.0,
            bottom: 24.0,
            left: 24.0,
        })
        .width(width)
        .style(theme::card(theme::PANEL, 12.0));
    match dialog {
        Dialog::Recover(_) => card.height(300).into(),
        Dialog::About
        | Dialog::NewProject(_)
        | Dialog::Export(_)
        | Dialog::AudioOutput(_)
        | Dialog::Unsaved(_)
        | Dialog::SaveFailed { .. }
        | Dialog::AddTrack(_)
        | Dialog::AudioTrackNeeded { .. }
        | Dialog::PluginCrash(_)
        | Dialog::PluginSuspect { .. }
        | Dialog::ConfirmRemoval { .. } => card.into(),
    }
}

/// Dims `base` and puts `card` in the middle; the backdrop swallows clicks meant for `base`.
pub fn modal<'a>(base: Element<'a, Message>, card: Element<'a, Message>) -> Element<'a, Message> {
    let backdrop = container(center(card))
        .width(iced::Length::Fill)
        .height(iced::Length::Fill)
        .style(|_| container::Style {
            background: Some(Color::from_rgba(0.0, 0.0, 0.0, 0.6).into()),
            ..container::Style::default()
        });
    stack![base, opaque(backdrop)].into()
}

/// Runs `work` on its own thread and waits for it without blocking the UI. `None` means the
/// thread died before it answered.
pub(crate) async fn on_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (sender, receiver) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        // The receiver is gone only when the app is closing, so the answer is not needed.
        let _ = sender.send(work());
    });
    receiver.await.ok()
}

impl App {
    pub(crate) fn dialog_message(&mut self, message: DialogMessage) -> Task<Message> {
        match message {
            DialogMessage::Restore => self.restore_recovery(),
            DialogMessage::SetAside => self.set_recovery_aside(),
            DialogMessage::Create => return self.create_from_form(),
            DialogMessage::SampleRateChanged(rate) => {
                if let Some(Dialog::NewProject(form)) = self.dialog.as_mut() {
                    form.sample_rate = rate;
                }
            }
            DialogMessage::TempoChanged(text) => {
                if let Some(Dialog::NewProject(form)) = self.dialog.as_mut() {
                    form.tempo_text = text;
                }
            }
            DialogMessage::ChooseProject => {
                return self.show_file_dialog(new_project::project_picker(), |picked| {
                    Message::Dialog(DialogMessage::Picked(picked))
                });
            }
            DialogMessage::Picked(Some(root)) => {
                return self.leave_project(PendingAction::Open(root));
            }
            DialogMessage::Picked(None) => {}
            DialogMessage::ChooseProjectWithoutPlugins => {
                return self.show_file_dialog(new_project::project_picker(), |picked| {
                    Message::Dialog(DialogMessage::PickedWithoutPlugins(picked))
                });
            }
            DialogMessage::PickedWithoutPlugins(Some(root)) => {
                return self.leave_project(PendingAction::OpenWithoutPlugins(root));
            }
            DialogMessage::PickedWithoutPlugins(None) => {}
            DialogMessage::TurnPluginsOff => self.turn_plugins_off(),
            DialogMessage::ChooseExportFile => return self.choose_export_file(),
            DialogMessage::ExportFileEdited(text) => self.export_file_edited(text),
            DialogMessage::ExportFilePicked(picked) => self.export_file_picked(picked),
            DialogMessage::StartExport => return self.start_export(),
            DialogMessage::ExportDone(result) => self.export_done(result),
            DialogMessage::CloseExport => self.close_export(),
            DialogMessage::HostChanged(host) => return self.audio_host_changed(host),
            DialogMessage::DevicesLoaded(host, result) => {
                self.audio_devices_loaded(host.as_deref(), result)
            }
            DialogMessage::InputDevicesLoaded(host, result) => {
                self.audio_input_devices_loaded(host.as_deref(), result)
            }
            DialogMessage::InputPicked(name) => self.audio_input_picked(name),
            DialogMessage::DevicePicked(name) => self.audio_device_picked(name),
            DialogMessage::DefaultPicked => self.audio_default_picked(),
            DialogMessage::BufferChanged(frames) => self.audio_buffer_changed(frames),
            DialogMessage::UseDevice => self.use_audio_device(),
            DialogMessage::CloseAudio => self.close_audio_output(),
            DialogMessage::Cancel => self.cancel_start(),
            DialogMessage::SaveAndContinue => return self.save_and_continue(),
            DialogMessage::DiscardAndContinue => return self.discard_and_continue(),
            DialogMessage::CancelUnsaved => self.cancel_unsaved(),
            DialogMessage::RetrySave => return self.retry_save(),
            DialogMessage::ChooseSaveAs => return self.save_as_message(),
            DialogMessage::SaveAsPicked(picked) => return self.save_as_picked(picked),
            DialogMessage::Confirm => return self.confirm_dialog(),
            DialogMessage::TrackKindPicked(kind) => {
                if let Some(Dialog::AddTrack(form)) = self.dialog.as_mut() {
                    form.kind = kind;
                    if kind == TrackKind::Instrument {
                        return operation::focus(instruments::search_id());
                    }
                }
            }
            DialogMessage::InstrumentSearch(search) => {
                return self.relist_instruments(|form| form.search = search);
            }
            DialogMessage::InstrumentFilterPicked(filter) => {
                return self.relist_instruments(|form| form.filter = filter);
            }
            DialogMessage::RackPicked(rack) => self.pick_rack(rack),
            DialogMessage::PickToggled(choice) => self.toggle_pick(choice),
            DialogMessage::SubmitPick => self.submit_pick(),
            DialogMessage::InstrumentPicked(choice) => self.pick_instrument(choice),
            DialogMessage::RescanPlugins => return self.rescan_plugins(),
            DialogMessage::TrackNameChanged(name) => {
                if let Some(Dialog::AddTrack(form)) = self.dialog.as_mut() {
                    form.name = Some(name);
                }
            }
            DialogMessage::CreateTrack => self.create_track_from_form(),
            DialogMessage::ImportIntoNewAudioTrack => self.import_into_new_audio_track(),
            DialogMessage::CloseCard => self.dialog = None,
            DialogMessage::RemoveAnyway => {
                if let Some(Dialog::ConfirmRemoval { removal, .. }) = self.dialog.take() {
                    self.remove(removal);
                }
            }
            DialogMessage::TurnSuspectsOff => self.turn_suspects_off(),
        }
        Task::none()
    }

    /// Each action checks for itself whether it may run, as its button does.
    fn confirm_dialog(&mut self) -> Task<Message> {
        let Some(action) = self.dialog.as_ref().map(Dialog::default_action) else {
            return Task::none();
        };
        self.dialog_message(action)
    }

    fn create_track_from_form(&mut self) {
        let Some(Dialog::AddTrack(form)) = &self.dialog else {
            return;
        };
        if !form.can_create(&self.plugin_catalog) {
            return;
        }
        let (kind, name) = (form.kind, form.name().to_owned());
        if kind == TrackKind::Instrument && form.rack {
            let picks: Vec<DeviceKind> = form
                .picks
                .iter()
                .filter_map(|choice| instruments::device(choice, &self.plugin_catalog))
                .collect();
            self.dialog = None;
            self.add_rack_track(name, picks);
            return;
        }
        // The new track comes with the first instrument, so only another one replaces it.
        let replacement = (kind == TrackKind::Instrument
            && form.instrument != InstrumentChoice::default())
        .then(|| instruments::device(&form.instrument, &self.plugin_catalog))
        .flatten();
        self.dialog = None;
        let Some(replacement) = replacement else {
            self.add_track_of(kind, name);
            return;
        };
        // One gesture, so one undo step.
        self.begin_gesture("Add track".to_owned());
        if let Some(track) = self.add_track_of(kind, name) {
            self.replace_generator(track, replacement);
        }
        self.end_gesture();
    }

    /// Makes an instrument track with a rack of `picks`, each with notes of its own, as one
    /// undo step.
    fn add_rack_track(&mut self, name: String, picks: Vec<DeviceKind>) {
        let mut picks = picks.into_iter();
        let Some(first) = picks.next() else {
            return;
        };
        self.begin_gesture("Add track".to_owned());
        if let Some(track) = self.add_track_of(TrackKind::Instrument, name) {
            self.replace_generator(track, first);
            if picks.len() == 0 {
                self.wrap_in_rack(track);
            }
            for device in picks {
                self.add_instrument(track, None, device);
            }
            self.show_instrument(track, PartNumber::FIRST);
        }
        self.end_gesture();
    }

    /// Lists the card's instruments again and keeps the highlight on a listed one.
    fn relist_instruments(
        &mut self,
        change: impl FnOnce(&mut add_track::AddTrackForm),
    ) -> Task<Message> {
        let Some(Dialog::AddTrack(form)) = self.dialog.as_mut() else {
            return Task::none();
        };
        change(form);
        let (rows, _) = instruments::rows(&self.plugin_catalog, &form.search, form.filter);
        let choice = instruments::keep(&rows, form.instrument.clone());
        let task = instruments::follow(&rows, &choice);
        self.pick_instrument(choice);
        task
    }

    fn pick_rack(&mut self, rack: bool) {
        if let Some(Dialog::AddTrack(form)) = self.dialog.as_mut() {
            form.rack = rack;
            // The instrument picked so far is the first of the rack.
            if rack
                && form.picks.is_empty()
                && instruments::device(&form.instrument, &self.plugin_catalog).is_some()
            {
                form.picks.push(form.instrument.clone());
            }
        }
    }

    fn toggle_pick(&mut self, choice: InstrumentChoice) {
        self.pick_instrument(choice.clone());
        if let Some(Dialog::AddTrack(form)) = self.dialog.as_mut() {
            match form.picks.iter().position(|pick| *pick == choice) {
                Some(at) => {
                    form.picks.remove(at);
                }
                None => form.picks.push(choice),
            }
        }
    }

    /// A rescan can take away a picked plugin.
    pub(crate) fn drop_missing_picks(&mut self) {
        if let Some(Dialog::AddTrack(form)) = self.dialog.as_mut() {
            form.picks
                .retain(|pick| instruments::device(pick, &self.plugin_catalog).is_some());
        }
    }

    fn submit_pick(&mut self) {
        if let Some(Dialog::AddTrack(form)) = &self.dialog
            && form.kind == TrackKind::Instrument
            && form.rack
            && !self.view.modifiers.command()
        {
            let (rows, _) = instruments::rows(&self.plugin_catalog, &form.search, form.filter);
            if instruments::is_listed(&rows, &form.instrument) {
                let choice = form.instrument.clone();
                self.toggle_pick(choice);
            }
            return;
        }
        self.create_track_from_form();
    }

    /// Moves the card's pick up or down its list.
    pub(crate) fn step_instrument(&mut self, by: isize) -> Task<Message> {
        let Some(Dialog::AddTrack(form)) = &self.dialog else {
            return Task::none();
        };
        if form.kind != TrackKind::Instrument {
            return Task::none();
        }
        let (rows, _) = instruments::rows(&self.plugin_catalog, &form.search, form.filter);
        let choice = instruments::step(&rows, form.instrument.clone(), by);
        let task = instruments::follow(&rows, &choice);
        self.pick_instrument(choice);
        task
    }

    /// Picks `choice`, and names the track after it.
    fn pick_instrument(&mut self, choice: InstrumentChoice) {
        let Some(name) = instruments::device(&choice, &self.plugin_catalog)
            .map(|device| self.free_track_name(device.default_name()))
        else {
            return;
        };
        if let Some(Dialog::AddTrack(form)) = self.dialog.as_mut() {
            form.instrument = choice;
            form.instrument_name = name;
        }
    }

    fn import_into_new_audio_track(&mut self) {
        let Some(Dialog::AudioTrackNeeded { path, .. }) = &self.dialog else {
            return;
        };
        let path = path.clone();
        self.dialog = None;
        let start = self.playhead();
        self.import_audio_to(path, None, start);
    }

    fn cancel_start(&mut self) {
        if self.session.is_some() && matches!(self.dialog, Some(Dialog::NewProject(_))) {
            self.dialog = None;
        }
    }

    fn create_from_form(&mut self) -> Task<Message> {
        let Some(Dialog::NewProject(form)) = &self.dialog else {
            return Task::none();
        };
        let Some(bpm) = form.bpm() else {
            return Task::none();
        };
        let action = PendingAction::NewProject {
            sample_rate: form.sample_rate,
            bpm,
        };
        self.leave_project(action)
    }

    /// Restoring saves at once, unlike every other edit: the CLI must be able to edit the
    /// project again, and the restored work is what the user just asked to keep.
    fn restore_recovery(&mut self) {
        let Some(Dialog::Recover(recovery)) = self.dialog.clone() else {
            return;
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Some(autosave) = recovery.autosave
            && let Err(error) = session.recover(autosave)
        {
            self.add_status(format!("Could not restore: {error}"));
            return;
        }
        self.dialog = None;
        if recovery.autosave.is_some() {
            self.save();
        }
        // After the restore, which may bring back the device in question.
        if self.dialog.is_none() {
            self.dialog = self.plugin_crash_notice();
        }
        if recovery.takes > 0
            && let Some(session) = self.session.as_mut()
            && let Err(error) = session.recover_takes()
        {
            self.add_status(format!("Could not restore the takes: {error}"));
        }
    }

    fn set_recovery_aside(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if let Err(error) = session.discard_recovery() {
            self.add_status(format!("Could not set aside: {error}"));
            return;
        }
        self.dialog = self.plugin_crash_notice();
    }

    pub(crate) fn new_project(&mut self, sample_rate: u32, bpm: f64) {
        match new_project::create_untitled_project(&self.untitled_base, sample_rate, bpm) {
            Ok((session, folder)) => {
                self.status = None;
                self.install(session);
                self.untitled = Some(folder);
            }
            Err(error) => {
                self.dialog = Some(Dialog::NewProject(NewProjectForm {
                    error: Some(error),
                    sample_rate,
                    tempo_text: bpm.to_string(),
                }));
            }
        }
    }
}
