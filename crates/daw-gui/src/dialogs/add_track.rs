//! The "Add a track" card: which kind, which instruments, and what to call it.

use daw_model::{PluginCatalog, TrackKind};
use iced::widget::{Space, button, column, container, row, scrollable, text_input};
use iced::{Alignment, Border, Color, Element, Length, Theme};

use crate::app::Message;
use crate::dock::external_card::clipped;
use crate::instruments::{self, InstrumentChoice, InstrumentFilter, number_badge};
use crate::theme::{self, Icon};
use crate::track_style::kind_color;
use crate::widgets::layers_icon::layers_icon;

use super::{DialogMessage, parts};

/// The height of the instrument list and of "Your track" beside it.
const BODY_HEIGHT: f32 = 340.0;
const YOUR_TRACK_WIDTH: f32 = 250.0;
const PREVIEW_HEIGHT: f32 = 120.0;

/// What the card holds while it is open.
#[derive(Debug, Clone)]
pub struct AddTrackForm {
    pub kind: TrackKind,
    /// What the user typed. `None` follows the default name of the picked kind.
    pub name: Option<String>,
    pub audio_name: String,
    /// The picked instrument's name, numbered if a track has it already.
    pub instrument_name: String,
    pub layers_name: String,
    /// The highlighted row of the list.
    pub instrument: InstrumentChoice,
    pub search: String,
    pub filter: InstrumentFilter,
    /// Whether the track starts with several instruments that play the same notes.
    pub layered: bool,
    /// The instruments of a layered track, in pick order.
    pub layers: Vec<InstrumentChoice>,
}

impl AddTrackForm {
    pub fn name(&self) -> &str {
        match (&self.name, self.kind) {
            (Some(name), _) => name,
            (None, TrackKind::Audio) => &self.audio_name,
            (None, TrackKind::Instrument) if self.layered => &self.layers_name,
            (None, TrackKind::Instrument) => &self.instrument_name,
        }
    }

    /// A track needs a name, and an instrument track a listed instrument or some layers.
    pub fn can_create(&self, catalog: &PluginCatalog) -> bool {
        let has_instrument = match self.kind {
            TrackKind::Audio => true,
            TrackKind::Instrument if self.layered => !self.layers.is_empty(),
            TrackKind::Instrument => instruments::is_listed(
                &instruments::rows(catalog, &self.search, self.filter).0,
                &self.instrument,
            ),
        };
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

    let create_message = form
        .can_create(catalog)
        .then_some(Message::Dialog(DialogMessage::CreateTrack));

    let mut content = column![title, switch].spacing(12);
    match form.kind {
        TrackKind::Audio => {
            content = content
                .push(theme::label(
                    "Record a mic or guitar, or import audio files.",
                ))
                .push(parts::field_label("Your track"))
                .push(name_field(form, create_message.clone()));
        }
        TrackKind::Instrument => {
            let body = row![
                instrument_list(form, catalog, scanning),
                your_track(form, catalog, create_message.clone()),
            ]
            .spacing(12)
            .height(BODY_HEIGHT);
            content = content.push(layering_switch(form)).push(body);
        }
    }

    let create_label = match form.kind {
        TrackKind::Audio => "Add audio track",
        TrackKind::Instrument if form.layered => "Add layered track",
        TrackKind::Instrument => "Add instrument track",
    };
    let line = container(Space::new())
        .width(Length::Fill)
        .height(1)
        .style(theme::rounded(theme::LINE, 0.0));
    let actions = row![
        Space::new().width(Length::Fill),
        parts::quiet_button("Cancel", Some(Message::Dialog(DialogMessage::CloseCard))),
        parts::accent_button(create_label, kind_color(form.kind), create_message),
    ]
    .spacing(8);
    content.push(line).push(actions).into()
}

/// "One instrument" or "Layered instruments", above the list they change.
fn layering_switch<'a>(form: &AddTrackForm) -> Element<'a, Message> {
    let color = kind_color(TrackKind::Instrument);
    let pill = |layered: bool, content: Element<'a, Message>| {
        let active = form.layered == layered;
        button(content)
            .padding([5, 16])
            .style(move |theme: &Theme, status| {
                let mut style = if active {
                    theme::accent_button(color)(theme, status)
                } else {
                    theme::outlined_button(theme::CANVAS)(theme, status)
                };
                style.border.radius = 16.0.into();
                style
            })
            .on_press(Message::Dialog(DialogMessage::LayeredPicked(layered)))
    };
    let icon_color = if form.layered {
        theme::TEXT_ON_COLOR
    } else {
        color
    };
    let one = theme::body("One instrument");
    let layered = row![layers_icon(icon_color), theme::body("Layered instruments")]
        .spacing(8)
        .align_y(Alignment::Center);
    let purpose = if form.layered {
        "Several instruments play the same notes."
    } else {
        "Play MIDI clips through one instrument."
    };
    row![
        pill(false, one.into()),
        pill(true, layered.into()),
        theme::label(purpose),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

/// The left column: search, filters, the list and "Rescan plugins".
fn instrument_list<'a>(
    form: &'a AddTrackForm,
    catalog: &'a PluginCatalog,
    scanning: bool,
) -> Element<'a, Message> {
    let filters = [
        (InstrumentFilter::All, "All"),
        (InstrumentFilter::BuiltIn, "Built in"),
        (InstrumentFilter::Plugins, "Plugins"),
    ];
    let chips = row(filters.map(|(filter, name)| {
        button(theme::label(name).color(if form.filter == filter {
            theme::TEXT_ON_COLOR
        } else {
            theme::TEXT
        }))
        .padding([3, 12])
        .style(theme::chip(form.filter == filter))
        .on_press(Message::Dialog(DialogMessage::InstrumentFilterPicked(
            filter,
        )))
        .into()
    }))
    .spacing(6);
    let on_pick: fn(InstrumentChoice) -> Message = if form.layered {
        |choice| Message::Dialog(DialogMessage::LayerToggled(choice))
    } else {
        |choice| Message::Dialog(DialogMessage::InstrumentPicked(choice))
    };
    let list = instruments::List {
        catalog,
        search: &form.search,
        filter: form.filter,
        picked: &form.instrument,
        picks: form.layered.then_some(form.layers.as_slice()),
        color: kind_color(TrackKind::Instrument),
        in_use: None,
        scanning,
        height: instruments::LIST_HEIGHT,
        on_search: |text| Message::Dialog(DialogMessage::InstrumentSearch(text)),
        on_pick,
        on_submit: Message::Dialog(DialogMessage::SubmitPick),
    };
    let rescan = button(theme::label("Rescan plugins"))
        .padding([4, 8])
        .style(theme::flat_button(false))
        .on_press_maybe((!scanning).then_some(Message::Dialog(DialogMessage::RescanPlugins)));
    column![instruments::view(list, Some(chips.into())), rescan]
        .spacing(8)
        .width(Length::Fill)
        .into()
}

/// The right column: the name, and what the track will play.
fn your_track<'a>(
    form: &'a AddTrackForm,
    catalog: &'a PluginCatalog,
    create_message: Option<Message>,
) -> Element<'a, Message> {
    let heading = if !form.layered {
        "Your track".to_owned()
    } else if form.layers.len() == 1 {
        "Your track \u{b7} 1 layer".to_owned()
    } else {
        format!("Your track \u{b7} {} layers", form.layers.len())
    };
    let plays = if form.layered {
        layer_list(form, catalog)
    } else {
        preview(form, catalog)
    };
    container(
        column![
            parts::field_label(heading),
            name_field(form, create_message),
            plays,
        ]
        .spacing(10),
    )
    .padding(12)
    .width(YOUR_TRACK_WIDTH)
    .height(Length::Fill)
    .style(theme::rounded(theme::WINDOW, 8.0))
    .into()
}

/// A small card of the instrument, as the dock will show it.
fn preview<'a>(form: &AddTrackForm, catalog: &PluginCatalog) -> Element<'a, Message> {
    let Some(device) = instruments::device(&form.instrument, catalog) else {
        return Space::new().into();
    };
    let color = kind_color(TrackKind::Instrument);
    let header = theme::label(device.default_name().to_owned()).color(theme::TEXT_ON_COLOR);
    let knob = || {
        container(Space::new())
            .width(28)
            .height(28)
            .style(outline(color, 14.0))
    };
    let knobs = container(row![knob(), knob(), knob()].spacing(20))
        .center(Length::Fill)
        .style(theme::rounded(theme::PANEL, 4.0));
    container(
        column![
            container(header).padding([3, 8]),
            container(knobs).padding(iced::padding::left(4)),
        ]
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(PREVIEW_HEIGHT)
    .style(theme::rounded(color, 8.0))
    .into()
}

/// The picked layers in order, each with a button that takes it out.
fn layer_list<'a>(form: &AddTrackForm, catalog: &PluginCatalog) -> Element<'a, Message> {
    let color = kind_color(TrackKind::Instrument);
    if form.layers.is_empty() {
        return container(theme::label("Pick at least one instrument"))
            .center_x(Length::Fill)
            .padding([20, 8])
            .style(outline(color, 6.0))
            .into();
    }
    let mut lines = column![]
        .spacing(4)
        .padding(iced::padding::right(theme::SCROLLBAR_ROOM));
    for (place, layer) in form.layers.iter().enumerate() {
        let Some(device) = instruments::device(layer, catalog) else {
            continue;
        };
        let line = row![
            number_badge(place + 1, color),
            container(clipped(theme::body(device.default_name().to_owned()))).width(Length::Fill),
            theme::icon_button(
                Icon::X,
                theme::flat_button(false),
                Some(Message::Dialog(DialogMessage::LayerToggled(layer.clone()))),
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        lines = lines.push(
            container(line)
                .padding([2, 6])
                .style(theme::rounded(theme::PANEL, 6.0)),
        );
    }
    let hint = theme::small("Click more in the list to add layers.");
    lines = lines.push(container(hint).padding(6));
    scrollable(lines).height(Length::Fill).into()
}

/// The track's name behind a bar of its colour.
fn name_field(form: &AddTrackForm, create_message: Option<Message>) -> Element<'_, Message> {
    let input = text_input("Track name", form.name())
        .on_input(|text| Message::Dialog(DialogMessage::TrackNameChanged(text)))
        .on_submit_maybe(create_message)
        .size(theme::BODY_SIZE)
        .padding(0)
        .style(theme::display_input);
    let bar = container(Space::new())
        .width(3)
        .height(parts::FIELD_HEIGHT)
        .style(theme::rounded(kind_color(form.kind), 2.0));
    row![bar, parts::field(input)]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
}

fn outline(color: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        border: Border {
            color,
            width: 1.0,
            radius: radius.into(),
        },
        ..container::Style::default()
    }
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
