use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use daw_core::{ProcessKind, Session};
use daw_model::brand::APP_NAME;
use daw_model::{DEFAULT_BPM, DEFAULT_SAMPLE_RATE};
use iced::widget::{Space, column, row, text_input};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::file_dialog::{FileDialog, Purpose};
use crate::save::PROJECT_EXTENSION;
use crate::theme::{self, Icon};
use crate::widgets::dropdown::dropdown;

use super::DialogMessage;
use super::parts;

pub(crate) const UNTITLED_NAME: &str = "Untitled";
const SAMPLE_RATES: [u32; 4] = [44_100, 48_000, 88_200, 96_000];

/// A sample rate as the dropdown shows it: "48 000 Hz".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateChoice(pub u32);

impl fmt::Display for RateChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {:03} Hz", self.0 / 1000, self.0 % 1000)
    }
}

/// What the New project card holds while it is open. The values survive a failed create and
/// the Unsaved card, so the user never types them twice.
#[derive(Debug, Clone)]
pub struct NewProjectForm {
    pub error: Option<String>,
    pub sample_rate: u32,
    pub tempo_text: String,
}

impl NewProjectForm {
    pub fn new() -> Self {
        Self {
            error: None,
            sample_rate: DEFAULT_SAMPLE_RATE,
            tempo_text: DEFAULT_BPM.to_string(),
        }
    }

    pub fn with_error(error: String) -> Self {
        Self {
            error: Some(error),
            ..Self::new()
        }
    }

    /// The tempo when the text is a positive number.
    pub fn bpm(&self) -> Option<f64> {
        let bpm: f64 = self.tempo_text.trim().parse().ok()?;
        (bpm.is_finite() && bpm > 0.0).then_some(bpm)
    }
}

pub fn view(form: &NewProjectForm, has_project: bool) -> Element<'_, Message> {
    let mut content = column![
        theme::title("New project"),
        theme::body("Choose how the project is set up. You pick where to save it later.")
            .color(theme::TEXT_MUTED),
    ]
    .spacing(8);
    if let Some(error) = &form.error {
        content = content.push(parts::notice_row(theme::RECORD, error.as_str(), false));
    }

    let rates = SAMPLE_RATES.map(RateChoice).to_vec();
    let rate_field = column![
        parts::field_label("Sample rate"),
        parts::field(
            dropdown(rates, Some(RateChoice(form.sample_rate)), |choice| {
                Message::Dialog(DialogMessage::SampleRateChanged(choice.0))
            })
            .text_size(theme::BODY_SIZE)
            .width(Length::Fill)
        ),
    ]
    .spacing(6)
    .width(228);
    let tempo_input = text_input("120", &form.tempo_text)
        .on_input(|text| Message::Dialog(DialogMessage::TempoChanged(text)))
        .on_submit_maybe(form.bpm().map(|_| Message::Dialog(DialogMessage::Create)))
        .size(theme::BODY_SIZE)
        .padding(0)
        .style(theme::display_input);
    let tempo_field = column![
        parts::field_label("Tempo"),
        parts::field(
            row![tempo_input, theme::body("BPM").color(theme::TEXT_MUTED)]
                .spacing(8)
                .align_y(Alignment::Center)
        ),
    ]
    .spacing(6)
    .width(Length::Fill);
    let fields = row![rate_field, tempo_field].spacing(16);

    let open = iced::widget::button(theme::centered(
        row![theme::icon(Icon::FolderOpen), theme::body("Open project…")]
            .spacing(8)
            .align_y(Alignment::Center),
    ))
    .height(32)
    .padding([0, 12])
    .style(theme::flat_button(false))
    .on_press(Message::Dialog(DialogMessage::ChooseProject));
    let cancel = has_project
        .then(|| parts::quiet_button("Cancel", Some(Message::Dialog(DialogMessage::Cancel))));
    let create = parts::primary_button(
        "Create",
        form.bpm().map(|_| Message::Dialog(DialogMessage::Create)),
    );
    let actions = row![open, Space::new().width(Length::Fill)]
        .extend(cancel)
        .push(create)
        .spacing(8)
        .align_y(Alignment::Center);
    content
        .push(Space::new().height(12))
        .push(fields)
        .push(Space::new().height(20))
        .push(actions)
        .into()
}

/// Asks the desktop for a project file.
pub(crate) fn project_picker() -> FileDialog {
    FileDialog {
        purpose: Purpose::Open,
        title: "Open project",
        filter_name: format!("{APP_NAME} project"),
        extensions: &[PROJECT_EXTENSION],
        folder: None,
        file_name: None,
    }
}

/// A new project in its own folder under `base`, where it stays until the first save moves it
/// somewhere the user chose. Returns the session and that folder.
pub fn create_untitled_project(
    base: &Path,
    sample_rate: u32,
    bpm: f64,
) -> Result<(Session, PathBuf), String> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let folder = base.join(format!("{}-{}", std::process::id(), elapsed.as_millis()));
    std::fs::create_dir_all(&folder)
        .map_err(|error| format!("Could not create {}: {error}", folder.display()))?;
    let file = folder.join(format!("{UNTITLED_NAME}.{PROJECT_EXTENSION}"));
    match Session::create(&file, sample_rate, bpm, ProcessKind::Gui) {
        Ok(session) => Ok((session, folder)),
        Err(error) => {
            // The folder is brand new, so nothing of the user's is removed.
            let _ = std::fs::remove_dir_all(&folder);
            Err(error.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_untitled_project_gets_a_folder_of_its_own() {
        let base = tempfile::tempdir().unwrap();
        let (first, first_folder) = create_untitled_project(base.path(), 44_100, 90.0).unwrap();
        assert_eq!(
            first.file(),
            first_folder.join(format!("Untitled.{PROJECT_EXTENSION}"))
        );
        assert!(first_folder.starts_with(base.path()));
        assert_eq!(first.state().project_sample_rate, 44_100);
        assert_eq!(first.state().tempo_map.bpm_at(daw_model::Tick(0)), 90.0);
    }
}
