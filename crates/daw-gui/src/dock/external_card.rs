//! The card of a third-party plugin: what it is doing, a dial for each pinned parameter, and
//! its state as a file. Its header is the same as every other device's.

use daw_model::{
    DeviceId, DeviceInstance, EditCommand, EditorState, ExternalDevice, ExternalDeviceStatus,
    MAX_PINNED_PARAMS, NoteMode, NoteSupport, PluginInfo,
};
use iced::widget::{Space, button, column, container, row, text, toggler, tooltip};
use iced::{Alignment, Color, Element, Length};

use crate::app::{App, Message};
use crate::layout;
use crate::theme;

use super::DockMessage;
use super::param_dial::plugin_dial;
use super::sidechain_row;

const DIALS_PER_ROW: usize = 4;
const GAP: f32 = 6.0;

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

fn overlap_view<'a>(device: DeviceId, switch: OverlapSwitch) -> Element<'a, Message> {
    let set = move |allowed| {
        Message::Edit(EditCommand::DeviceSetOverlappingNotes {
            device,
            allowed: Some(allowed),
        })
    };
    let label = clipped(theme::body("Allow overlapping notes"));
    let toggle = toggler(switch.on).on_toggle_maybe(switch.can_toggle.then_some(set));
    let line = row![label, toggle].spacing(GAP).align_y(Alignment::Center);
    column![line, theme::small(switch.hint)].spacing(2).into()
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
    let vendor = clipped(theme::label(external.vendor.as_str()));
    let content = match problem(status, app.telemetry.is_some(), &external.plugin_id) {
        Some(problem) => problem_view(device.id, problem),
        None => dials(app, device, external, accent),
    };
    let format = theme::small(external.format.to_string());
    let mut top = row![vendor, format].spacing(GAP).align_y(Alignment::Center);
    let mut overlap = None;
    if let Some(ExternalDeviceStatus::Loaded {
        editor,
        note_support,
        ..
    }) = status
    {
        top = top.push(editor_button(device.id, *editor));
        overlap = overlap_switch(*note_support, external.overlapping_notes);
    }
    // Above a problem too, so a plugin that is missing still shows what feeds it.
    let mut body = column![top]
        .extend(sidechain_row::view(app, device, external))
        .push(content)
        .spacing(GAP);
    if let Some(switch) = overlap {
        body = body.push(overlap_view(device.id, switch));
    }
    body.into()
}

/// The buttons for the plugin's state as a file, kept at the bottom of the card.
pub(super) fn footer<'a>(device: DeviceId) -> Element<'a, Message> {
    let state_button = |label, message| wide_button(label, Some(Message::Dock(message)));
    row![
        state_button("Load state\u{2026}", DockMessage::LoadPluginState(device)),
        state_button("Save state\u{2026}", DockMessage::SavePluginState(device)),
    ]
    .spacing(GAP)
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
        button(theme::body(label))
            .padding([3, 8])
            .style(theme::flat_button(true))
            .on_press_maybe(on_press)
    };
    let reason = match action {
        Ok(message) => return show(Some(Message::Dock(message))).into(),
        Err(reason) => reason,
    };
    tooltip(
        show(None),
        container(theme::small(reason))
            .padding(6)
            .style(theme::card(theme::RAISED, 6.0)),
        tooltip::Position::Top,
    )
    .into()
}

fn problem_view<'a>(device: DeviceId, problem: Problem) -> Element<'a, Message> {
    let color = match problem.title {
        "Not installed" | "Plugins are off" => theme::CYCLE,
        "Disabled after a crash" | "Failed to load" => theme::RECORD,
        _ => theme::TEXT,
    };
    let centered = |content: iced::widget::Text<'a>| content.width(Length::Fill).center();
    let mut content = column![
        Space::new().height(16),
        centered(theme::heading(problem.title).color(color)),
    ]
    .spacing(GAP);
    for line in problem.lines {
        content = content.push(centered(theme::label(line)));
    }
    if let Some(action) = problem.action {
        let retry = Message::Dock(DockMessage::RetryPlugin(device));
        content = content.push(wide_button(action, Some(retry)));
    }
    content.into()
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
    let mut content = column![].spacing(GAP);
    if pinned == 0 {
        content = content
            .push(theme::body("No knobs yet."))
            .push(theme::label(format!(
                "Pin up to {MAX_PINNED_PARAMS} parameters."
            )))
            .align_x(Alignment::Center);
    }
    let mut dials = dials.into_iter().peekable();
    while dials.peek().is_some() {
        let mut line = row![];
        for _ in 0..DIALS_PER_ROW {
            line = line.push(match dials.next() {
                Some(dial) => dial,
                None => Space::new().width(Length::Fill).into(),
            });
        }
        content = content.push(line);
    }
    let label = if pinned < MAX_PINNED_PARAMS {
        "+ Pin parameter".to_owned()
    } else {
        format!("{pinned} of {MAX_PINNED_PARAMS} pinned")
    };
    let open = Message::Dock(DockMessage::OpenPinList(device.id));
    content.push(wide_button(label, Some(open))).into()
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
