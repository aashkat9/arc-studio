//! Told after opening a project that a plugin crashed, or may have.

use std::collections::BTreeMap;

use daw_core::PluginSuspect;
use daw_model::{DeviceId, ExternalDeviceStatus, ProjectState};
use iced::Element;
use iced::widget::{Space, button, column, row};

use crate::app::Message;
use crate::theme;

use super::{Dialog, DialogMessage};

/// The names of the devices that a crash turned off, in the order of their IDs.
pub(crate) fn crashed(
    state: &ProjectState,
    statuses: &BTreeMap<DeviceId, ExternalDeviceStatus>,
) -> Vec<String> {
    statuses
        .iter()
        .filter(|(_, status)| {
            matches!(status, ExternalDeviceStatus::Disabled { crashed: true, .. })
        })
        .filter_map(|(id, _)| Some(state.devices.get(id)?.name.clone()))
        .collect()
}

pub(super) fn view<'a>(names: &[String]) -> Element<'a, Message> {
    let names = names.join(", ");
    let without = button(theme::body("Open without plugins"))
        .padding([8, 14])
        .style(theme::flat_button(true))
        .on_press(Message::Dialog(DialogMessage::TurnPluginsOff));
    let go_on = button(theme::body("Continue"))
        .padding([8, 14])
        .style(theme::flat_button(true))
        .on_press(Message::Dialog(DialogMessage::CloseCard));
    column![
        theme::heading("A plugin crashed Arc"),
        theme::body(format!("{names} crashed Arc, so it is off.")),
        theme::label("Use Try again on its card to load it once more."),
        theme::label("If Arc keeps crashing, open without plugins."),
        row![Space::new().width(iced::Length::Fill), without, go_on].spacing(8),
    ]
    .spacing(10)
    .into()
}

/// The notice for `suspects` that are still in the project. Those that were being called go
/// first: an open window is only a guess.
pub(crate) fn suspect_notice(state: &ProjectState, suspects: &[PluginSuspect]) -> Option<Dialog> {
    let was_running = suspects.iter().any(|suspect| suspect.was_running);
    let (devices, names): (Vec<DeviceId>, Vec<String>) = suspects
        .iter()
        .filter(|suspect| suspect.was_running == was_running)
        .filter_map(|suspect| {
            let name = state.devices.get(&suspect.device)?.name.clone();
            Some((suspect.device, name))
        })
        .unzip();
    (!devices.is_empty()).then_some(Dialog::PluginSuspect {
        devices,
        names,
        was_running,
    })
}

pub(super) fn suspect_view<'a>(names: &[String], was_running: bool) -> Element<'a, Message> {
    let names = names.join(", ");
    let what = if was_running {
        format!("Arc closed while {names} was running.")
    } else {
        format!("Arc closed while the window of {names} was open. It may be the cause.")
    };
    let turn_off = button(theme::body("Turn it off"))
        .padding([8, 14])
        .style(theme::flat_button(true))
        .on_press(Message::Dialog(DialogMessage::TurnSuspectsOff));
    let keep = button(theme::body("Keep it on"))
        .padding([8, 14])
        .style(theme::flat_button(true))
        .on_press(Message::Dialog(DialogMessage::CloseCard));
    column![
        theme::heading("A plugin may have crashed Arc"),
        theme::body(what),
        theme::label("If you force quit Arc, keep it on."),
        row![Space::new().width(iced::Length::Fill), turn_off, keep].spacing(8),
    ]
    .spacing(10)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_crash_notice_shows_only_after_a_crash() {
        let mut state = ProjectState::new(48_000, 120.0).unwrap();
        let id = DeviceId::new(1);
        let device = daw_model::DeviceInstance {
            id,
            name: "Echo".to_owned(),
            bypassed: false,
            kind: daw_model::DeviceKind::Stock(daw_model::StockDevice::Gain(Default::default())),
        };
        state.devices.insert(id, device);
        let status = |crashed| {
            BTreeMap::from([(
                id,
                ExternalDeviceStatus::Disabled {
                    reason: String::new(),
                    crashed,
                },
            )])
        };

        assert_eq!(crashed(&state, &status(false)), Vec::<String>::new());
        assert_eq!(crashed(&state, &status(true)), ["Echo"]);
    }

    #[test]
    fn the_suspect_notice_prefers_the_plugin_that_was_running() {
        let mut state = ProjectState::new(48_000, 120.0).unwrap();
        for (id, name) in [(1, "Echo"), (2, "Synth")] {
            let device = daw_model::DeviceInstance {
                id: DeviceId::new(id),
                name: name.to_owned(),
                bypassed: false,
                kind: daw_model::DeviceKind::Stock(
                    daw_model::StockDevice::Gain(Default::default()),
                ),
            };
            state.devices.insert(device.id, device);
        }
        let suspect = |id, was_running| PluginSuspect {
            device: DeviceId::new(id),
            was_running,
        };
        let told = |suspects: &[PluginSuspect]| match suspect_notice(&state, suspects) {
            Some(Dialog::PluginSuspect { names, .. }) => names,
            _ => Vec::new(),
        };

        assert_eq!(told(&[suspect(1, false), suspect(2, true)]), ["Synth"]);
        assert_eq!(told(&[suspect(1, false)]), ["Echo"]);
        // Removed from the project since.
        assert_eq!(told(&[suspect(9, true)]), Vec::<String>::new());
    }
}
