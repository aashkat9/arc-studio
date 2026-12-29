//! The "Add a track" card: which kind, which instrument, and what to call it.

use daw_model::{PluginCatalog, TrackKind};
use iced::widget::{Space, button, column, container, row, text_input};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::instruments::{self, InstrumentChoice};
use crate::theme::{self, Icon};
use crate::track_style::kind_color;

use super::{DialogMessage, parts};

const LABEL_WIDTH: f32 = 80.0;

/// What the card holds while it is open.
#[derive(Debug, Clone)]
pub struct AddTrackForm {
    pub kind: TrackKind,
    /// What the user typed. `None` follows the default name of the picked kind.
    pub name: Option<String>,
    pub audio_name: String,
    /// The picked instrument's name, numbered if a track has it already.
    pub instrument_name: String,
    pub instrument: InstrumentChoice,
    pub search: String,
}

impl AddTrackForm {
    pub fn name(&self) -> &str {
        match (&self.name, self.kind) {
            (Some(name), _) => name,
            (None, TrackKind::Audio) => &self.audio_name,
            (None, TrackKind::Instrument) => &self.instrument_name,
        }
    }

    /// A track needs a name, and an instrument track one of the listed instruments.
    pub fn can_create(&self, catalog: &PluginCatalog) -> bool {
        let has_instrument = self.kind == TrackKind::Audio
            || instruments::is_listed(
                &instruments::rows(catalog, &self.search).0,
                &self.instrument,
            );
        has_instrument && !self.name().trim().is_empty()
    }
}

pub fn view<'a>(
    form: &'a AddTrackForm,
    catalog: &'a PluginCatalog,
    scanning: bool,
) -> Element<'a, Message> {
    let title = row![
        theme::title("Add a track"),
        Space::new().width(Length::Fill),
        theme::icon_button(
            Icon::X,
            theme::flat_button(false),
            Some(Message::Dialog(DialogMessage::CloseCard)),
        ),
    ]
    .align_y(Alignment::Center);
    let switch = container(
        row![
            kind_button(form, TrackKind::Audio, Icon::AudioWaveform, "Audio"),
            kind_button(form, TrackKind::Instrument, Icon::Piano, "Instrument"),
        ]
        .spacing(4),
    )
    .padding(4)
    .style(theme::rounded(theme::CANVAS, 8.0));
    let purpose = match form.kind {
        TrackKind::Audio => "Record a mic or guitar, or import audio files.",
        TrackKind::Instrument => "Play MIDI clips through an instrument.",
    };
    let mut content = column![title, switch, theme::label(purpose)].spacing(12);

    if form.kind == TrackKind::Instrument {
        content = content.push(instruments::view(instruments::List {
            catalog,
            search: &form.search,
            picked: &form.instrument,
            in_use: None,
            scanning,
            height: instruments::LIST_HEIGHT,
            on_search: |text| Message::Dialog(DialogMessage::InstrumentSearch(text)),
            on_pick: |choice| Message::Dialog(DialogMessage::InstrumentPicked(choice)),
            on_submit: Message::Dialog(DialogMessage::CreateTrack),
        }));
        let rescan = button(theme::label("Rescan plugins"))
            .padding([4, 8])
            .style(theme::flat_button(false))
            .on_press_maybe((!scanning).then_some(Message::Dialog(DialogMessage::RescanPlugins)));
        content = content.push(rescan);
    }

    let create_message = form
        .can_create(catalog)
        .then_some(Message::Dialog(DialogMessage::CreateTrack));
    let name_input = text_input("Track name", form.name())
        .on_input(|text| Message::Dialog(DialogMessage::TrackNameChanged(text)))
        .on_submit_maybe(create_message.clone())
        .size(theme::BODY_SIZE)
        .padding(0)
        .style(theme::display_input);
    let name = row![
        container(parts::field_label("Name")).width(LABEL_WIDTH),
        parts::field(name_input)
    ]
    .align_y(Alignment::Center);

    let create_label = match form.kind {
        TrackKind::Audio => "Add audio track",
        TrackKind::Instrument => "Add instrument track",
    };
    let actions = row![
        Space::new().width(Length::Fill),
        parts::quiet_button("Cancel", Some(Message::Dialog(DialogMessage::CloseCard))),
        parts::accent_button(create_label, kind_color(form.kind), create_message),
    ]
    .spacing(8);
    content.push(name).push(actions).into()
}

/// One half of the Audio or Instrument switch.
fn kind_button<'a>(
    form: &AddTrackForm,
    kind: TrackKind,
    icon: Icon,
    name: &'static str,
) -> Element<'a, Message> {
    let content = row![theme::icon(icon), theme::body(name)]
        .spacing(8)
        .align_y(Alignment::Center);
    button(container(content).center_x(Length::Fill))
        .width(Length::Fill)
        .padding(6)
        .style(theme::flat_button(form.kind == kind))
        .on_press(Message::Dialog(DialogMessage::TrackKindPicked(kind)))
        .into()
}
