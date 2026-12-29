use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use daw_core::{CoreError, RenderOptions, Session, render_mixdown_cancellable};
use daw_model::brand::APP_NAME;
use daw_model::{Clip, ProjectState, Tick, bar_beat_sixteenth};
use iced::widget::{Space, column, row, text_input};
use iced::{Alignment, Element, Length};

use crate::app::{App, Message};
use crate::file_dialog::{FileDialog, Purpose};
use crate::theme;
use crate::track_style::clip_label;

use super::new_project::RateChoice;
use super::{Dialog, DialogMessage, parts};

/// Why an export ended without a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportError {
    Cancelled,
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum ExportPhase {
    Ready,
    Busy,
    /// The render finished with these warnings, which the user reads before closing.
    Done(Vec<String>),
    Failed(String),
}

/// What the Export card holds: where the file goes and what the project looks like now.
#[derive(Debug, Clone)]
pub struct ExportForm {
    pub file: PathBuf,
    /// Sources of placed clips that are no longer on disk. Any of them stops the export.
    pub missing: Vec<String>,
    pub phase: ExportPhase,
    pub range: String,
    pub sample_rate: u32,
    /// Set by Cancel while the render runs. The render checks it between blocks.
    pub cancel: Arc<AtomicBool>,
}

impl ExportForm {
    pub fn new(session: &Session, file: PathBuf) -> Self {
        let state = session.state();
        Self {
            file,
            missing: missing_sources(session.file(), state),
            phase: ExportPhase::Ready,
            range: range_label(state),
            sample_rate: state.project_sample_rate,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    fn can_export(&self) -> bool {
        !self.file.as_os_str().is_empty()
            && self.missing.is_empty()
            && matches!(self.phase, ExportPhase::Ready | ExportPhase::Failed(_))
    }
}

/// The names of the placed clips whose audio is gone from the project file.
fn missing_sources(project: &Path, state: &ProjectState) -> Vec<String> {
    // A project file that cannot be read holds no audio at all.
    let stored = daw_core::stored_asset_paths(project).unwrap_or_default();
    let mut names = Vec::new();
    for placement in state.placements.values() {
        let Some(clip) = state.clips.get(&placement.clip).and_then(Clip::as_audio) else {
            continue;
        };
        let Some(asset) = state.assets.get(&clip.asset) else {
            continue;
        };
        if stored.contains(&asset.path) {
            continue;
        }
        let name = clip_label(&asset.path).to_owned();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// "1.1.1 – 17.1.1, whole project": from the start to the end of the last placement.
fn range_label(state: &ProjectState) -> String {
    let end = state
        .placements
        .values()
        .map(|placement| placement.range.end)
        .max()
        .unwrap_or(Tick(0));
    let start = bar_beat_sixteenth(&state.time_signatures, Tick(0));
    let end = bar_beat_sixteenth(&state.time_signatures, end);
    format!("{start} – {end}, whole project")
}

/// The file path as editable text, with a button on its right that opens the file picker.
fn file_field(file_text: &str, busy: bool) -> Element<'_, Message> {
    let mut input = text_input("Where to save the mix", file_text)
        .size(theme::BODY_SIZE)
        .padding(0)
        .width(Length::Fill)
        .style(theme::display_input);
    if !busy {
        input = input.on_input(|text| Message::Dialog(DialogMessage::ExportFileEdited(text)));
    }
    let choose = theme::icon_button(
        theme::Icon::FolderOpen,
        theme::flat_button(false),
        (!busy).then_some(Message::Dialog(DialogMessage::ChooseExportFile)),
    );
    parts::field(row![input, choose].spacing(8).align_y(Alignment::Center))
}

pub fn view(form: &ExportForm) -> Element<'_, Message> {
    let busy = matches!(form.phase, ExportPhase::Busy);
    // shortcut: a path that is not UTF-8 shows as empty, until the user types a new one.
    let file_text = form.file.to_str().unwrap_or_default();
    let mut content = column![
        theme::title("Export mix"),
        theme::body("Renders the whole project offline, faster than real time.")
            .color(theme::TEXT_MUTED),
        Space::new().height(8),
        column![parts::field_label("File"), file_field(file_text, busy),].spacing(6),
        Space::new().height(8),
        parts::property_line("Format", "WAV"),
        parts::property_line("Sample format", "32-bit float"),
        parts::property_line("Channels", "Stereo"),
        parts::property_line(
            "Sample rate",
            format!("{} (project)", RateChoice(form.sample_rate))
        ),
        parts::property_line("Range", form.range.as_str()),
    ]
    .spacing(8);

    for name in &form.missing {
        content = content.push(parts::notice_row(
            theme::RECORD,
            format!("{name}: source file missing"),
            false,
        ));
    }
    match &form.phase {
        ExportPhase::Done(warnings) => {
            for warning in warnings {
                content = content.push(parts::notice_row(theme::CYCLE, warning.as_str(), false));
            }
        }
        ExportPhase::Failed(error) => {
            content = content.push(parts::notice_row(theme::RECORD, error.as_str(), false));
        }
        ExportPhase::Ready | ExportPhase::Busy => {}
    }

    let actions = match &form.phase {
        ExportPhase::Done(_) => row![
            Space::new().width(Length::Fill),
            parts::primary_button("Done", Some(Message::Dialog(DialogMessage::CloseExport))),
        ],
        _ => {
            let cancel = Some(Message::Dialog(DialogMessage::CloseExport));
            let label = if busy { "Exporting…" } else { "Export" };
            let start = form
                .can_export()
                .then_some(Message::Dialog(DialogMessage::StartExport));
            row![
                Space::new().width(Length::Fill),
                parts::quiet_button("Cancel", cancel),
                parts::primary_button(label, start),
            ]
        }
    }
    .spacing(8)
    .align_y(Alignment::Center);
    content.push(Space::new().height(8)).push(actions).into()
}

/// Asks for the file to write. The picker adds nothing to a name the user typed, so `.wav` is
/// added afterwards by [`with_wav_extension`].
fn mix_picker(start: &Path) -> FileDialog {
    FileDialog {
        purpose: Purpose::Save,
        title: "Export mix",
        filter_name: "WAV audio".to_owned(),
        extensions: &["wav"],
        folder: start
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty())
            .map(Path::to_path_buf),
        file_name: start
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
    }
}

pub fn with_wav_extension(path: &Path) -> PathBuf {
    let is_wav = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("wav"));
    if is_wav {
        return path.to_path_buf();
    }
    let mut name = path.as_os_str().to_owned();
    name.push(".wav");
    PathBuf::from(name)
}

/// `<Music>/<app name>/<project>.wav`, or just the file name when the Music folder is unknown.
fn default_file(project_name: &str) -> PathBuf {
    let file_name = format!("{project_name}.wav");
    match crate::prefs::music_folder() {
        Some(music) => music.join(APP_NAME).join(file_name),
        None => PathBuf::from(file_name),
    }
}

impl App {
    pub(crate) fn show_export(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let name = self.project_name().unwrap_or_default();
        self.dialog = Some(Dialog::Export(ExportForm::new(
            session,
            default_file(&name),
        )));
    }

    pub(crate) fn choose_export_file(&mut self) -> iced::Task<Message> {
        let Some(Dialog::Export(form)) = &self.dialog else {
            return iced::Task::none();
        };
        let dialog = mix_picker(&form.file);
        self.show_file_dialog(dialog, |picked| {
            let picked = picked.map(|path| with_wav_extension(&path));
            Message::Dialog(DialogMessage::ExportFilePicked(picked))
        })
    }

    pub(crate) fn export_file_edited(&mut self, text: String) {
        if let Some(Dialog::Export(form)) = self.dialog.as_mut() {
            form.file = PathBuf::from(text);
            form.phase = ExportPhase::Ready;
        }
    }

    pub(crate) fn export_file_picked(&mut self, picked: Option<PathBuf>) {
        let (Some(file), Some(Dialog::Export(form))) = (picked, self.dialog.as_mut()) else {
            return;
        };
        form.file = file;
        form.phase = ExportPhase::Ready;
    }

    pub(crate) fn start_export(&mut self) -> iced::Task<Message> {
        let (Some(Dialog::Export(form)), Some(session)) =
            (self.dialog.as_mut(), self.session.as_mut())
        else {
            return iced::Task::none();
        };
        if !form.can_export() {
            return iced::Task::none();
        }
        form.phase = ExportPhase::Busy;
        form.cancel = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&form.cancel);
        let project = session.file().to_path_buf();
        // First, because it takes in what was done in the plugins' own windows.
        let options = session.render_options();
        let state = session.state().clone();
        let file = with_wav_extension(&form.file);
        iced::Task::perform(
            super::on_thread(move || render_to_file(&project, &state, &file, &options, &cancel)),
            |result| {
                let result = result.unwrap_or_else(|| {
                    Err(ExportError::Failed(
                        "The export stopped unexpectedly".to_owned(),
                    ))
                });
                Message::Dialog(DialogMessage::ExportDone(result))
            },
        )
    }

    pub(crate) fn export_done(&mut self, result: Result<Vec<String>, ExportError>) {
        let Some(Dialog::Export(form)) = self.dialog.as_mut() else {
            return;
        };
        match result {
            Ok(warnings) if warnings.is_empty() => {
                let file = form.file.display().to_string();
                self.dialog = None;
                self.add_status(format!("Exported {file}"));
            }
            Ok(warnings) => form.phase = ExportPhase::Done(warnings),
            Err(ExportError::Cancelled) => {
                self.dialog = None;
                self.add_status("Export cancelled");
            }
            Err(ExportError::Failed(error)) => form.phase = ExportPhase::Failed(error),
        }
    }

    /// Cancel. While the render runs it only asks the render to stop: the dialog closes when
    /// the render answers, so the file is known to be gone by then.
    pub(crate) fn close_export(&mut self) {
        let Some(Dialog::Export(form)) = &self.dialog else {
            return;
        };
        if matches!(form.phase, ExportPhase::Busy) {
            form.cancel.store(true, Ordering::Relaxed);
            return;
        }
        self.dialog = None;
    }
}

pub(crate) fn render_to_file(
    project: &Path,
    state: &ProjectState,
    file: &Path,
    options: &RenderOptions,
    cancel: &AtomicBool,
) -> Result<Vec<String>, ExportError> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|error| {
            ExportError::Failed(format!("Could not create {}: {error}", folder.display()))
        })?;
    }
    render_mixdown_cancellable(project, state, file, options, cancel)
        .map(|report| report.warnings)
        .map_err(|error| match error {
            CoreError::Cancelled => ExportError::Cancelled,
            other => ExportError::Failed(other.to_string()),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_render_with_the_cancel_flag_set_is_cancelled() {
        let state = ProjectState::new(48_000, 120.0).unwrap();
        let dir = std::env::temp_dir();
        let result = render_to_file(
            &dir,
            &state,
            &dir.join("never.wav"),
            &RenderOptions::default(),
            &AtomicBool::new(true),
        );
        assert_eq!(result, Err(ExportError::Cancelled));
    }

    #[test]
    fn a_name_without_wav_gets_the_extension() {
        assert_eq!(
            with_wav_extension(Path::new("/a/mix")),
            Path::new("/a/mix.wav")
        );
        assert_eq!(
            with_wav_extension(Path::new("/a/mix.WAV")),
            Path::new("/a/mix.WAV")
        );
        assert_eq!(
            with_wav_extension(Path::new("/a/v1.2")),
            Path::new("/a/v1.2.wav")
        );
    }
}
