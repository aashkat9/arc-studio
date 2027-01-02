//! The card of a third-party plugin: what it is doing, a dial for each pinned parameter, and
//! its state as a file. Its header is the same as every other device's.
//!
//! The heights and gaps are those of section 29 of the wireframes, where two rows of knobs and
//! one sidechain fit a card at the default dock height.

use daw_model::{
    DeviceId, DeviceInstance, EditCommand, EditorState, ExternalDevice, ExternalDeviceStatus,
    MAX_PINNED_PARAMS, NoteMode, NoteSupport, PluginInfo,
};
use iced::widget::canvas::{self, Canvas, Geometry, LineDash, Path, Stroke};
use iced::widget::{Space, button, center, column, container, row, stack, text, tooltip};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme,
    alignment, mouse,
};

use crate::app::{App, Message};
use crate::layout;
use crate::theme::{self, Icon};

use super::DockMessage;
use super::param_dial::{PLUGIN_CELL_HEIGHT, plugin_dial};
use super::sidechain_row;

const DIALS_PER_ROW: usize = 4;
const GAP: f32 = 6.0;

/// Between the header and the line with the vendor.
pub(super) const TOP: f32 = 8.0;
/// Under the footer.
pub(super) const BOTTOM: f32 = 6.0;
const IDENTITY_HEIGHT: f32 = 22.0;
const ABOVE_RULE: f32 = 8.0;
const ABOVE_SIDECHAIN: f32 = 7.0;
const UNDER_SIDECHAIN: f32 = 9.0;
/// Over the knobs' caption, under a sidechain and under the vendor's line.
const ABOVE_KNOBS: f32 = 7.0;
const ABOVE_KNOBS_ALONE: f32 = 9.0;
pub(super) const CAPTION_HEIGHT: f32 = 13.0;
const UNDER_CAPTION: f32 = 4.0;
/// Two rows of dials.
const KNOB_AREA_HEIGHT: f32 = 108.0;
const ABOVE_PROBLEM: f32 = 39.0;
const FOOTER_ROW_HEIGHT: f32 = 22.0;
const UNDER_FOOTER_RULE: f32 = 5.0;

/// What the card says instead of its dials, and the button that may mend it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Problem {
    pub(super) title: &'static str,
    lines: [String; 2],
    action: Option<&'static str>,
}

/// `None` while the plugin is playing. `audio_is_on` is false without an engine, which is
/// when nothing is loaded.
pub(super) fn problem(
    status: Option<&ExternalDeviceStatus>,
    audio_is_on: bool,
    plugin_id: &str,
) -> Option<Problem> {
    let kept = "Its settings are kept.".to_owned();
    let problem = |title, first: &str, action| Problem {
        title,
        lines: [first.to_owned(), kept.clone()],
        action,
    };
    if !audio_is_on {
        return Some(problem(
            "Audio is off",
            "Plugins load when audio starts.",
            None,
        ));
    }
    match status {
        Some(ExternalDeviceStatus::Loaded { .. }) => None,
        // A device the engine has not heard of yet is about to be loaded.
        Some(ExternalDeviceStatus::Loading) | None => Some(Problem {
            title: "Loading\u{2026}",
            lines: [
                "The plugin is being set up.".to_owned(),
                "This can take a moment.".to_owned(),
            ],
            action: None,
        }),
        Some(ExternalDeviceStatus::Missing) => Some(problem("Not installed", plugin_id, None)),
        Some(ExternalDeviceStatus::Disabled { crashed: true, .. }) => Some(problem(
            "Disabled after a crash",
            "It crashed Arc.",
            Some("Try again"),
        )),
        Some(ExternalDeviceStatus::Disabled { .. }) => Some(problem(
            "Plugins are off",
            "Reopen the project to turn them on.",
            None,
        )),
        Some(ExternalDeviceStatus::Failed { reason }) => {
            Some(problem("Failed to load", reason, Some("Reload")))
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct OverlapSwitch {
    on: bool,
    can_toggle: bool,
    /// Why it is on or off.
    hint: &'static str,
}

/// `None` for a plugin that takes no notes.
fn overlap_switch(support: NoteSupport, setting: Option<bool>) -> Option<OverlapSwitch> {
    let hint = match (support, setting) {
        (NoteSupport::None, _) => return None,
        (NoteSupport::Midi, _) => "Takes plain MIDI only",
        (_, Some(true)) => "On: your choice",
        (NoteSupport::Overlapping, None) => "On: the plugin supports it",
        (NoteSupport::Overlapping, Some(false)) => "Off: your choice",
        (NoteSupport::Ids, _) => "Off: may leave notes hanging",
    };
    Some(OverlapSwitch {
        on: support.mode(setting) == NoteMode::Layered,
        can_toggle: support != NoteSupport::Midi,
        hint,
    })
}

fn overlap_view<'a>(device: DeviceId, found: OverlapSwitch, accent: Color) -> Element<'a, Message> {
    let toggled = Message::Edit(EditCommand::DeviceSetOverlappingNotes {
        device,
        allowed: Some(!found.on),
    });
    let line = row![
        theme::small("Overlap notes"),
        switch(found.on, accent, found.can_toggle.then_some(toggled)),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    theme::hint(line, found.hint, tooltip::Position::Top)
}

/// A switch as low as a line of small text. `None` for `on_press` dims it.
fn switch<'a>(on: bool, accent: Color, on_press: Option<Message>) -> Element<'a, Message> {
    let alpha = if on_press.is_some() { 1.0 } else { 0.4 };
    let knob = container(Space::new())
        .width(10)
        .height(10)
        .style(theme::rounded(theme::TEXT.scale_alpha(alpha), 5.0));
    let side = if on {
        alignment::Horizontal::Right
    } else {
        alignment::Horizontal::Left
    };
    let fill = if on { accent } else { theme::SELECTED_REST };
    let fill = fill.scale_alpha(alpha);
    button(container(knob).width(Length::Fill).align_x(side))
        .width(26)
        .height(14)
        .padding(2)
        .style(move |_, _| button::Style {
            background: Some(Background::Color(fill)),
            border: Border {
                radius: 7.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        })
        .on_press_maybe(on_press)
        .into()
}

/// Whether the installed version of the plugin no longer has this parameter. Without a scan
/// entry to compare with, it is taken to be there.
fn is_gone(info: Option<&PluginInfo>, param: u32) -> bool {
    info.is_some_and(|info| {
        !info.params.is_empty() && info.params.iter().all(|known| known.id != param)
    })
}

pub(super) fn body<'a>(
    app: &'a App,
    device: &'a DeviceInstance,
    external: &'a ExternalDevice,
    accent: Color,
) -> Element<'a, Message> {
    let status = app
        .telemetry
        .as_ref()
        .and_then(|telemetry| telemetry.plugins.get(&device.id));
    let format = external.format.to_string();
    let maker = if external.vendor.is_empty() {
        format
    } else {
        format!("{} \u{b7} {format}", external.vendor)
    };
    let mut identity = row![clipped(theme::small(maker))]
        .spacing(GAP)
        .height(IDENTITY_HEIGHT)
        .align_y(Alignment::Center);
    if let Some(ExternalDeviceStatus::Loaded { editor, .. }) = status {
        identity = identity.push(editor_button(device.id, *editor));
    }
    let mut body = column![identity, Space::new().height(ABOVE_RULE), divider()];
    // Above a problem too, so a plugin that is missing still shows what feeds it.
    let sidechain = sidechain_row::view(app, device, external);
    let above_knobs = if sidechain.is_some() {
        ABOVE_KNOBS
    } else {
        ABOVE_KNOBS_ALONE
    };
    if let Some(sidechain) = sidechain {
        body = body
            .push(Space::new().height(ABOVE_SIDECHAIN))
            .push(sidechain)
            .push(Space::new().height(UNDER_SIDECHAIN))
            .push(divider());
    }
    match problem(status, app.telemetry.is_some(), &external.plugin_id) {
        Some(problem) => body.push(problem_view(device.id, problem)),
        None => body
            .push(Space::new().height(above_knobs))
            .push(dials(app, device, external, accent)),
    }
    .into()
}

/// The overlap switch and the plugin's state as a file, kept at the bottom of the card.
pub(super) fn footer<'a>(
    app: &App,
    device: DeviceId,
    external: &ExternalDevice,
    accent: Color,
) -> Element<'a, Message> {
    let status = app
        .telemetry
        .as_ref()
        .and_then(|telemetry| telemetry.plugins.get(&device));
    let overlap = match status {
        Some(ExternalDeviceStatus::Loaded { note_support, .. }) => {
            overlap_switch(*note_support, external.overlapping_notes)
        }
        _ => None,
    };
    let overlap = match overlap {
        Some(found) => overlap_view(device, found, accent),
        None => Space::new().into(),
    };
    let state_button = |icon, words, message| {
        let glyph = theme::icon(icon).size(theme::SMALL_GLYPH_SIZE);
        let pressed = button(center(glyph))
            .width(23)
            .height(FOOTER_ROW_HEIGHT)
            .padding(0)
            .style(theme::flat_button(true))
            .on_press(Message::Dock(message));
        theme::hint(pressed, words, tooltip::Position::Top)
    };
    let line = row![
        overlap,
        Space::new().width(Length::Fill),
        state_button(
            Icon::FolderOpen,
            "Load state\u{2026}",
            DockMessage::LoadPluginState(device)
        ),
        state_button(
            Icon::Download,
            "Save state\u{2026}",
            DockMessage::SavePluginState(device)
        ),
    ]
    .spacing(4)
    .height(FOOTER_ROW_HEIGHT)
    .align_y(Alignment::Center);
    column![divider(), Space::new().height(UNDER_FOOTER_RULE), line].into()
}

/// The 1 px line between the card's parts.
fn divider<'a>() -> Element<'a, Message> {
    container(Space::new())
        .width(Length::Fill)
        .height(1)
        .style(theme::zone(theme::LINE))
        .into()
}

/// What the button for the plugin's own window says and does, and why it does nothing.
fn editor_action(
    device: DeviceId,
    editor: EditorState,
) -> (&'static str, Result<DockMessage, &'static str>) {
    match editor {
        EditorState::Absent => ("Open UI", Err("This plugin has no window")),
        EditorState::Unavailable => ("Open UI", Err("No X11 display for plugin windows")),
        EditorState::Closed => ("Open UI", Ok(DockMessage::OpenPluginEditor(device))),
        EditorState::Open => ("Close UI", Ok(DockMessage::ClosePluginEditor(device))),
    }
}

fn editor_button<'a>(device: DeviceId, editor: EditorState) -> Element<'a, Message> {
    let (label, action) = editor_action(device, editor);
    let show = |on_press| {
        button(center(text(label).size(theme::LABEL_SIZE)))
            .width(60)
            .height(IDENTITY_HEIGHT)
            .padding(0)
            .style(theme::flat_button(true))
            .on_press_maybe(on_press)
    };
    match action {
        Ok(message) => show(Some(Message::Dock(message))).into(),
        Err(reason) => theme::hint(show(None), reason, tooltip::Position::Top),
    }
}

fn problem_view<'a>(device: DeviceId, problem: Problem) -> Element<'a, Message> {
    let color = match problem.title {
        "Not installed" | "Plugins are off" => theme::CYCLE,
        "Disabled after a crash" | "Failed to load" => theme::RECORD,
        _ => theme::TEXT,
    };
    let centered = |content: iced::widget::Text<'a>| content.width(Length::Fill).center();
    let mut content = column![
        Space::new().height(ABOVE_PROBLEM),
        centered(theme::heading(problem.title).color(color)),
        Space::new().height(2),
    ]
    .spacing(4);
    for line in problem.lines {
        content = content.push(centered(theme::label(line)));
    }
    if let Some(action) = problem.action {
        let retry = Message::Dock(DockMessage::RetryPlugin(device));
        content = content
            .push(Space::new().height(0))
            .push(wide_button(action, Some(retry)));
    }
    content.into()
}

/// The count beside "Knobs", and whether "+ Pin" stands after it. With no knob the empty
/// box holds that button, and a full card has no room for another.
fn pin_header(pinned: usize) -> (String, bool) {
    let count = format!("{pinned}/{MAX_PINNED_PARAMS}");
    (count, (1..MAX_PINNED_PARAMS).contains(&pinned))
}

fn dials<'a>(
    app: &'a App,
    device: &'a DeviceInstance,
    external: &'a ExternalDevice,
    accent: Color,
) -> Element<'a, Message> {
    let info = app.plugin_info(external.format, &external.plugin_id);
    let texts = app
        .telemetry
        .as_ref()
        .map(|telemetry| &telemetry.plugin_texts);
    let dials: Vec<Element<'a, Message>> = external
        .pinned_params
        .iter()
        .filter_map(|id| Some((*id, external.params.get(id)?)))
        .map(|(id, param)| {
            plugin_dial(
                device.id,
                &param.info,
                app.session
                    .as_ref()
                    .and_then(|session| session.plugin_value(device.id, id)),
                texts.and_then(|texts| texts.get(&(device.id, id))),
                !is_gone(info, id),
                accent,
            )
        })
        .collect();

    let pinned = dials.len();
    let open = Message::Dock(DockMessage::OpenPinList(device.id));
    let (count, can_add) = pin_header(pinned);
    let link = |words: iced::widget::Text<'a>| {
        button(words)
            .padding(0)
            .style(theme::flat_button(false))
            .on_press(open.clone())
    };
    // The count opens the list at any number, which is where a knob is unpinned.
    let mut caption = row![
        theme::small("Knobs").font(theme::SEMIBOLD_FONT),
        Space::new().width(Length::Fill),
        link(theme::small(count)),
    ]
    .spacing(8)
    .height(CAPTION_HEIGHT);
    if can_add {
        let add = text("+ Pin")
            .size(theme::SMALL_SIZE)
            .font(theme::SEMIBOLD_FONT);
        caption = caption.push(link(add));
    }

    let area: Element<'a, Message> = if pinned == 0 {
        no_knobs(open.clone())
    } else {
        let mut lines = column![].spacing(KNOB_AREA_HEIGHT - 2.0 * PLUGIN_CELL_HEIGHT);
        let mut dials = dials.into_iter().peekable();
        while dials.peek().is_some() {
            let mut line = row![];
            for _ in 0..DIALS_PER_ROW {
                line = line.push(match dials.next() {
                    Some(dial) => dial,
                    None => Space::new().width(Length::Fill).into(),
                });
            }
            lines = lines.push(line.height(PLUGIN_CELL_HEIGHT));
        }
        lines.into()
    };
    column![caption, Space::new().height(UNDER_CAPTION), area].into()
}

/// The dashed box where the knobs will be.
fn no_knobs<'a>(open: Message) -> Element<'a, Message> {
    let pin = button(center(text("+ Pin parameter").size(theme::LABEL_SIZE)))
        .width(120)
        .height(layout::CARD_BUTTON_HEIGHT)
        .padding(0)
        .style(theme::flat_button(true))
        .on_press(open);
    let limit = theme::small(format!("Up to {MAX_PINNED_PARAMS} knobs"));
    let content = column![
        Space::new().height(34),
        container(pin).center_x(Length::Fill),
        Space::new().height(8),
        container(limit).center_x(Length::Fill),
    ];
    let frame = Canvas::new(DashedBox)
        .width(Length::Fill)
        .height(KNOB_AREA_HEIGHT);
    stack![frame, content].into()
}

/// A dashed outline, which a container's border cannot draw.
struct DashedBox;

impl<Message> canvas::Program<Message> for DashedBox {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let path = Path::rounded_rectangle(
            Point::new(0.5, 0.5),
            Size::new(bounds.width - 1.0, bounds.height - 1.0),
            6.0.into(),
        );
        let stroke = Stroke {
            line_dash: LineDash {
                segments: &[4.0, 3.0],
                offset: 0,
            },
            ..Stroke::default()
                .with_width(1.0)
                .with_color(theme::SELECTED_REST)
        };
        frame.stroke(&path, stroke);
        vec![frame.into_geometry()]
    }
}

/// One line that is cut off rather than wrapped.
pub(crate) fn clipped<'a>(content: iced::widget::Text<'a>) -> Element<'a, Message> {
    container(content.wrapping(text::Wrapping::None))
        .width(Length::Fill)
        .clip(true)
        .into()
}

fn wide_button<'a>(
    label: impl text::IntoFragment<'a>,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    button(container(theme::body(label)).center(Length::Fill))
        .width(Length::Fill)
        .height(layout::CARD_BUTTON_HEIGHT)
        .padding(0)
        .style(theme::flat_button(true))
        .on_press_maybe(on_press)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_editor_button_follows_the_window() {
        let device = DeviceId::new(1);
        let works = |editor| {
            let (label, action) = editor_action(device, editor);
            (label, action.is_ok())
        };

        assert_eq!(works(EditorState::Absent), ("Open UI", false));
        assert_eq!(works(EditorState::Unavailable), ("Open UI", false));
        assert_eq!(works(EditorState::Closed), ("Open UI", true));
        assert_eq!(works(EditorState::Open), ("Close UI", true));
        let why = editor_action(device, EditorState::Absent).1.err();
        assert_eq!(why, Some("This plugin has no window"));
    }

    #[test]
    fn the_overlap_switch_says_why_it_is_on_or_off() {
        let row = |support, setting| overlap_switch(support, setting);
        let free = |on, hint| {
            Some(OverlapSwitch {
                on,
                can_toggle: true,
                hint,
            })
        };

        assert_eq!(row(NoteSupport::None, None), None);
        assert_eq!(
            row(NoteSupport::Midi, Some(true)),
            Some(OverlapSwitch {
                on: false,
                can_toggle: false,
                hint: "Takes plain MIDI only",
            })
        );
        assert_eq!(
            row(NoteSupport::Overlapping, None),
            free(true, "On: the plugin supports it")
        );
        assert_eq!(
            row(NoteSupport::Overlapping, Some(false)),
            free(false, "Off: your choice")
        );
        assert_eq!(
            row(NoteSupport::Ids, None),
            free(false, "Off: may leave notes hanging")
        );
        assert_eq!(
            row(NoteSupport::Ids, Some(true)),
            free(true, "On: your choice")
        );
    }

    #[test]
    fn two_rows_of_knobs_and_a_sidechain_fit_at_the_default_dock_height() {
        let sidechain = CAPTION_HEIGHT + 5.0 + layout::CARD_BUTTON_HEIGHT;
        let body = TOP
            + IDENTITY_HEIGHT
            + ABOVE_RULE
            + 1.0
            + ABOVE_SIDECHAIN
            + sidechain
            + UNDER_SIDECHAIN
            + 1.0
            + ABOVE_KNOBS
            + CAPTION_HEIGHT
            + UNDER_CAPTION
            + KNOB_AREA_HEIGHT;
        let footer = 1.0 + UNDER_FOOTER_RULE + FOOTER_ROW_HEIGHT + BOTTOM;
        let room = layout::card_height(layout::DEFAULT_DOCK_HEIGHT) - layout::CARD_HEADER_HEIGHT;
        assert!(body + footer <= room, "{body} + {footer} in {room}");
        const { assert!(2.0 * PLUGIN_CELL_HEIGHT <= KNOB_AREA_HEIGHT) };
    }

    #[test]
    fn a_card_offers_another_knob_between_one_and_the_limit() {
        assert_eq!(pin_header(0), ("0/8".to_owned(), false));
        assert_eq!(pin_header(3), ("3/8".to_owned(), true));
        assert_eq!(pin_header(8), ("8/8".to_owned(), false));
    }

    #[test]
    fn every_status_has_a_message_and_action() {
        let title = |status| {
            problem(Some(&status), true, "id").map(|problem| (problem.title, problem.action))
        };
        let disabled = |crashed| ExternalDeviceStatus::Disabled {
            reason: String::new(),
            crashed,
        };

        assert_eq!(
            title(ExternalDeviceStatus::Loaded {
                latency_samples: 0,
                note_support: NoteSupport::None,
                editor: EditorState::Closed,
            }),
            None
        );
        assert_eq!(
            title(ExternalDeviceStatus::Loading),
            Some(("Loading\u{2026}", None))
        );
        assert_eq!(
            title(ExternalDeviceStatus::Missing),
            Some(("Not installed", None))
        );
        assert_eq!(
            title(disabled(true)),
            Some(("Disabled after a crash", Some("Try again")))
        );
        assert_eq!(title(disabled(false)), Some(("Plugins are off", None)));
        assert_eq!(
            title(ExternalDeviceStatus::Failed {
                reason: "no".to_owned()
            }),
            Some(("Failed to load", Some("Reload")))
        );
        assert_eq!(
            problem(None, false, "id").map(|problem| problem.title),
            Some("Audio is off")
        );
    }
}
