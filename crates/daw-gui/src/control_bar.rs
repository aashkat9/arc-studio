use iced::alignment::Horizontal;
use iced::widget::{self, Space, column, container, row, text_input};
use iced::{Alignment, Element, Length};

use crate::app::{App, Message, MeterKey, Transport};
use crate::layout;
use crate::theme::{self, Icon};
use crate::widgets::meter;

const DISPLAY_HEIGHT: f32 = 32.0;

pub fn tempo_id() -> widget::Id {
    widget::Id::new("tempo-field")
}

pub fn signature_id() -> widget::Id {
    widget::Id::new("signature-field")
}

pub fn view(app: &App) -> Element<'_, Message> {
    // The centre group is as wide as it is, and both sides share what is left, so the
    // transport stays in the middle of the bar.
    let bar = row![
        container(project_group(app)).width(Length::FillPortion(1)),
        transport_group(app),
        container(view_group(app))
            .width(Length::FillPortion(1))
            .align_x(Horizontal::Right),
    ]
    .align_y(Alignment::Center);

    container(bar)
        .padding([0, 12])
        .width(Length::Fill)
        .height(layout::CONTROL_BAR_HEIGHT)
        .align_y(Alignment::Center)
        .style(theme::zone(theme::PANEL))
        .into()
}

fn project_group(app: &App) -> Element<'_, Message> {
    let can_undo = app
        .session
        .as_ref()
        .is_some_and(|session| session.can_undo());
    let can_redo = app
        .session
        .as_ref()
        .is_some_and(|session| session.can_redo());
    let name = match app.project_name() {
        Some(name) => theme::heading(name),
        None => theme::heading("No project"),
    };
    row![
        container(name).padding([0, 8]),
        theme::icon_button(
            Icon::Undo,
            theme::flat_button(false),
            can_undo.then_some(Message::Undo)
        ),
        theme::icon_button(
            Icon::Redo,
            theme::flat_button(false),
            can_redo.then_some(Message::Redo)
        ),
    ]
    .spacing(theme::SPACING)
    .align_y(Alignment::Center)
    .into()
}

fn transport_group(app: &App) -> Element<'_, Message> {
    let play_icon = if app.is_playing() {
        Icon::Pause
    } else {
        Icon::Play
    };
    row![
        theme::icon_button(
            Icon::SkipBack,
            theme::flat_button(false),
            Some(Message::Transport(Transport::GoToStart))
        ),
        theme::icon_button(
            play_icon,
            theme::play_button(app.is_playing()),
            Some(Message::Transport(Transport::TogglePlay)),
        ),
        record_button(app),
        theme::icon_button(
            Icon::Repeat,
            theme::transport_button(app.is_looping(), theme::CYCLE),
            Some(Message::Transport(Transport::ToggleCycle)),
        ),
        display(app),
    ]
    .spacing(theme::SPACING)
    .align_y(Alignment::Center)
    .into()
}

/// A red dot, the same size as the other transport buttons. Pressing it arms recording, and
/// Play then records the armed tracks. It is red-tinted while a take is running.
fn record_button(app: &App) -> Element<'_, Message> {
    let fill = if app.is_recording() {
        iced::Color {
            a: 0.35,
            ..theme::RECORD
        }
    } else {
        theme::RAISED
    };
    let dot = container(Space::new())
        .width(10)
        .height(10)
        .style(theme::rounded(theme::RECORD, 5.0));
    widget::button(widget::center(dot))
        .width(layout::ICON_BUTTON_SIZE)
        .height(layout::ICON_BUTTON_SIZE)
        .padding(0)
        .style(theme::transport_button(
            app.record_armed || app.is_recording(),
            fill,
        ))
        .on_press_maybe(
            app.session
                .is_some()
                .then_some(Message::Transport(Transport::ToggleRecord)),
        )
        .into()
}

/// The dark box with position, tempo and time signature, each a value over its label.
fn display(app: &App) -> Element<'_, Message> {
    let position = match app.position_text() {
        Some(position) => position,
        None => "–".to_owned(),
    };
    let cells = row![
        cell(theme::display(position).into(), "Position"),
        cell(tempo_field(app), "Tempo"),
        cell(signature_field(app), "Time"),
    ]
    .spacing(theme::SPACING);
    container(cells)
        .padding([0, 8])
        .width(300)
        .height(DISPLAY_HEIGHT)
        .align_y(Alignment::Center)
        .style(theme::rounded(theme::CANVAS, 8.0))
        .into()
}

fn cell<'a>(value: Element<'a, Message>, label: &'static str) -> Element<'a, Message> {
    column![value, theme::small(label).color(theme::TEXT_MUTED)]
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .into()
}

/// An editable value that is drawn like the other display values.
fn display_input<'a>(
    id: widget::Id,
    placeholder: &'static str,
    shown: &str,
    on_input: fn(String) -> Message,
    on_submit: Message,
) -> Element<'a, Message> {
    text_input(placeholder, shown)
        .id(id)
        .on_input(on_input)
        .on_submit(on_submit)
        .size(theme::DISPLAY_SIZE)
        .font(theme::SEMIBOLD_FONT)
        .padding(0)
        .align_x(Horizontal::Center)
        .width(Length::Fill)
        .style(theme::display_input)
        .into()
}

fn tempo_field(app: &App) -> Element<'_, Message> {
    let Some(session) = app.session.as_ref() else {
        return theme::display("–").into();
    };
    let current = session.state().tempo_map.bpm_at(app.playhead()).to_string();
    let shown = app.view.tempo_text.clone().unwrap_or(current);
    display_input(
        tempo_id(),
        "120",
        &shown,
        Message::TempoChanged,
        Message::TempoCommit,
    )
}

fn signature_field(app: &App) -> Element<'_, Message> {
    let Some(session) = app.session.as_ref() else {
        return theme::display("–").into();
    };
    let signature = session.state().time_signatures.signature_at(app.playhead());
    let current = format!("{}/{}", signature.numerator, signature.denominator);
    let shown = app.view.signature_text.clone().unwrap_or(current);
    display_input(
        signature_id(),
        "4/4",
        &shown,
        Message::SignatureChanged,
        Message::SignatureCommit,
    )
}

fn view_group(app: &App) -> Element<'_, Message> {
    row![typing_button(app), master_meter(app), export_button(app),]
        .spacing(theme::SPACING)
        .align_y(Alignment::Center)
        .into()
}

/// Lit while the computer's keyboard plays notes.
fn typing_button(app: &App) -> Element<'_, Message> {
    widget::button(theme::centered(theme::body("Keys")))
        .height(layout::ICON_BUTTON_SIZE)
        .padding([0, 10])
        .style(theme::flat_button(app.typing.on))
        .on_press(Message::ToggleTypingKeyboard)
        .into()
}

/// The raised "Export" button of the design; it does nothing without a project.
fn export_button(app: &App) -> Element<'_, Message> {
    let label = row![
        theme::icon(Icon::Share).size(theme::SMALL_GLYPH_SIZE),
        theme::body("Export")
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    widget::button(theme::centered(label))
        .height(layout::ICON_BUTTON_SIZE)
        .padding([0, 10])
        .style(|_, status| {
            let fill = match status {
                widget::button::Status::Hovered | widget::button::Status::Pressed => theme::LINE,
                _ => theme::RAISED,
            };
            widget::button::Style {
                background: Some(fill.into()),
                text_color: theme::TEXT,
                border: iced::Border {
                    radius: 6.0.into(),
                    ..iced::Border::default()
                },
                ..widget::button::Style::default()
            }
        })
        .on_press_maybe(app.session.is_some().then_some(Message::ShowExport))
        .into()
}

fn master_meter(app: &App) -> Element<'_, Message> {
    if app.session.is_none() {
        return Space::new().into();
    }
    let levels = app
        .meters
        .get(&MeterKey::Master)
        .copied()
        .unwrap_or_default();
    container(
        row![
            theme::label("Master"),
            meter::stereo_bar_meter(levels, meter::MASTER_METER_WIDTH)
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([0, 12])
    .into()
}
