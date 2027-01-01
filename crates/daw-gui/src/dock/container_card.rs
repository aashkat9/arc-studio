//! What every view of a container reads about its chains, and a chain's name and trouble mark.

use std::collections::BTreeMap;

use daw_model::{
    Chain, ChainId, Container, DeviceId, DeviceInstance, DeviceKind, ExternalDeviceStatus,
    ProjectState,
};
use iced::widget::{container, text_input, tooltip};
use iced::{Color, Element, Length};

use crate::app::{App, Message};
use crate::theme::{self, Icon};
use crate::track_style::chain_color;

use super::external_card::{clipped, problem};
use super::piano_roll::instruments::{InstrumentMessage, RenameTarget, rename_field_id};

/// One chain as the card lists it.
#[derive(Debug, PartialEq)]
pub(super) struct ChainRow {
    pub chain: ChainId,
    /// Its place in the list, counted from 1.
    pub number: usize,
    pub color: Color,
    pub open: bool,
    /// Whether a container is among its devices.
    pub has_container: bool,
    /// Why a plugin in it makes no sound.
    pub trouble: Option<String>,
}

pub(super) fn chain_rows(
    app: &App,
    state: &ProjectState,
    id: DeviceId,
    found: &Container,
) -> Vec<ChainRow> {
    let open = app.open_chain(id);
    let plugins = app.telemetry.as_ref().map(|telemetry| &telemetry.plugins);
    found
        .chains
        .iter()
        .filter_map(|id| Some((*id, state.chains.get(id)?)))
        .enumerate()
        .map(|(place, (chain_id, chain))| {
            let has_container = chain.devices.iter().any(|device| {
                matches!(
                    state.devices.get(device).map(|device| &device.kind),
                    Some(DeviceKind::Container(_))
                )
            });
            ChainRow {
                chain: chain_id,
                number: place + 1,
                color: chain_color(state, chain_id),
                open: open == Some(chain_id),
                has_container,
                trouble: trouble_in(state, plugins, &chain.devices),
            }
        })
        .collect()
}

/// The first plugin among `devices`, or inside them, that makes no sound, and why. `plugins`
/// is `None` while the audio is off, when none is loaded, which says nothing about any one.
fn trouble_in(
    state: &ProjectState,
    plugins: Option<&BTreeMap<DeviceId, ExternalDeviceStatus>>,
    devices: &[DeviceId],
) -> Option<String> {
    let devices = devices.iter().filter_map(|id| state.devices.get(id));
    devices
        .filter(|device| !device.bypassed)
        .find_map(|device| trouble_of(state, plugins, device))
}

pub(super) fn trouble_of(
    state: &ProjectState,
    plugins: Option<&BTreeMap<DeviceId, ExternalDeviceStatus>>,
    device: &DeviceInstance,
) -> Option<String> {
    match &device.kind {
        DeviceKind::External(external) => {
            let found = problem(plugins?.get(&device.id), true, &external.plugin_id)?;
            Some(format!("{}: {}", device.name, found.title.to_lowercase()))
        }
        DeviceKind::Container(found) => found
            .chains
            .iter()
            .filter_map(|id| state.chains.get(id))
            .find_map(|chain| trouble_in(state, plugins, &chain.devices)),
        DeviceKind::Stock(_) => None,
    }
}

/// A chain's name, or the field that renames it.
pub(super) fn chain_name<'a>(app: &'a App, id: ChainId, chain: &'a Chain) -> Element<'a, Message> {
    let renaming = app
        .view
        .instrument_list
        .renaming
        .as_ref()
        .filter(|(target, _)| *target == RenameTarget::Chain(id));
    match renaming {
        Some((_, text)) => text_input("Chain name", text)
            .id(rename_field_id())
            .on_input(|text| Message::Instrument(InstrumentMessage::RenameChanged(text)))
            .on_submit(Message::Instrument(InstrumentMessage::RenameCommit))
            .size(theme::LABEL_SIZE)
            .padding([0, 2])
            .width(Length::Fill)
            .into(),
        None => clipped(theme::label(chain.name.as_str()).color(theme::TEXT)),
    }
}

/// The mark of a plugin that makes no sound, which says why under the pointer.
pub(super) fn trouble_mark<'a>(reason: String) -> Element<'a, Message> {
    tooltip(
        theme::icon(Icon::TriangleAlert).color(theme::MUTE),
        container(theme::small(reason))
            .padding(6)
            .style(theme::card(theme::RAISED, 6.0)),
        tooltip::Position::Top,
    )
    .into()
}

#[cfg(test)]
mod tests {
    use daw_model::DeviceTarget;
    use daw_model::{
        DeviceCategory, EditCommand, ExternalDevice, PartNumber, PluginFormat, StockDevice,
    };
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{add_chain, app_with_project, edit, wrap};

    #[test]
    fn the_card_numbers_its_chains_and_says_why_one_is_silent() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, first) = wrap(&mut app);
        let kit = DeviceKind::Stock(StockDevice::DrumKit(Default::default()));
        let drums = add_chain(&mut app, container, "Drums", None, Some(kit));
        let sub = add_chain(&mut app, container, "Sub", Some(PartNumber::FIRST), None);
        let plugin = ExternalDevice {
            format: PluginFormat::Clap,
            plugin_id: "org.example.verb".to_owned(),
            plugin_name: "Verb".to_owned(),
            vendor: String::new(),
            plugin_version: String::new(),
            category: DeviceCategory::Effect,
            bundle_hint: None,
            state: Default::default(),
            params: Default::default(),
            pinned_params: Vec::new(),
            overlapping_notes: None,
        };
        let target = DeviceTarget::Chain(drums);
        // The plugin is one container further in.
        let command = EditCommand::ContainerAdd {
            target,
            index: None,
            name: None,
        };
        let nested = DeviceId::new(edit(&mut app, command).unwrap());
        let inner = app.open_chain(nested).unwrap();
        let command = EditCommand::DeviceInsert {
            target: DeviceTarget::Chain(inner),
            index: None,
            device: DeviceKind::External(plugin),
            name: None,
        };
        let verb = DeviceId::new(edit(&mut app, command).unwrap());
        let missing = BTreeMap::from([(verb, ExternalDeviceStatus::Missing)]);

        let state = app.session.as_ref().unwrap().state();
        let DeviceKind::Container(found) = &state.devices[&container].kind else {
            panic!("a container");
        };
        let rows = chain_rows(&app, state, container, found);

        let listed: Vec<_> = rows
            .iter()
            .map(|row| (row.chain, row.number, row.has_container, row.open))
            .collect();
        assert_eq!(
            listed,
            [
                (first, 1, false, true),
                (drums, 2, true, false),
                (sub, 3, false, false),
            ]
        );
        assert_eq!(rows[0].color, rows[2].color);
        assert_ne!(rows[0].color, rows[1].color);
        let devices = &state.chains[&drums].devices;
        assert_eq!(
            trouble_in(state, Some(&missing), devices).as_deref(),
            Some("Verb: not installed")
        );
        // With the audio off, nothing is loaded and nothing is wrong with it.
        assert_eq!(trouble_in(state, None, devices), None);
    }
}
