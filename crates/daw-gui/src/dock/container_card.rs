//! The card of a container: its chains and what is in them. It can only be read, because the
//! CLI is what edits chains for now.

use std::collections::BTreeMap;

use daw_model::brand::CLI_NAME;
use daw_model::{
    Chain, Container, DeviceCategory, DeviceId, DeviceInstance, DeviceKind, DeviceTarget,
    ExternalDeviceStatus, PartNumber, ProjectState,
};
use iced::widget::{Space, column, container, row, text};
use iced::{Color, Element, Length};

use crate::app::{App, Message};
use crate::inspector::{gain_text, pan_text};
use crate::theme;
use crate::track_style::instrument_color;

use super::external_card::problem;

const CHAIN_GAP: f32 = 12.0;
/// How much further in the chains of a nested container are.
const NESTED_INDENT: f32 = 12.0;
const BAR_WIDTH: f32 = 3.0;
const NUMBER_WIDTH: f32 = 14.0;

/// One chain as the card lists it.
#[derive(Debug, PartialEq)]
struct ChainRow<'a> {
    /// How many containers deep it is inside this card's container.
    depth: u8,
    /// Which of the track's instruments it is, counted from 1. Layered chains share a number,
    /// and only the chains of a track's own instrument container have one.
    number: Option<usize>,
    color: Color,
    name: &'a str,
    /// Its mixer settings that are not at their default.
    settings: String,
    devices: String,
}

/// What the rows are read from, besides the container itself.
struct Source<'a> {
    state: &'a ProjectState,
    /// What each plugin is doing. `None` while the audio is off, when none is loaded, which says
    /// nothing about any one of them.
    plugins: Option<&'a BTreeMap<DeviceId, ExternalDeviceStatus>>,
    /// The parts the track plays. A chain's number is the place of its part.
    parts: Vec<PartNumber>,
}

impl<'a> Source<'a> {
    /// The rows of `found` and of the containers in it. `color` is for instrument chains that
    /// have no number.
    fn add_rows(
        &self,
        rows: &mut Vec<ChainRow<'a>>,
        found: &'a Container,
        color: Color,
        depth: u8,
    ) {
        for chain in found
            .chains
            .iter()
            .filter_map(|id| self.state.chains.get(id))
        {
            let place = chain
                .part
                .and_then(|part| self.parts.iter().position(|played| *played == part));
            let color = match (found.category, place) {
                (DeviceCategory::Effect, _) => theme::EFFECT,
                (DeviceCategory::Generator, Some(place)) => instrument_color(place),
                (DeviceCategory::Generator, None) => color,
            };
            let devices: Vec<&DeviceInstance> = chain
                .devices
                .iter()
                .filter_map(|id| self.state.devices.get(id))
                .collect();
            rows.push(ChainRow {
                depth,
                number: place.map(|place| place + 1),
                color,
                name: &chain.name,
                settings: settings_text(chain),
                devices: self.devices_text(&devices),
            });
            for device in devices {
                if let DeviceKind::Container(nested) = &device.kind {
                    self.add_rows(rows, nested, color, depth + 1);
                }
            }
        }
    }

    fn devices_text(&self, devices: &[&DeviceInstance]) -> String {
        if devices.is_empty() {
            return "No devices".to_owned();
        }
        let names: Vec<String> = devices
            .iter()
            .map(|device| self.device_text(device))
            .collect();
        names.join(", ")
    }

    /// The device's name, and why it makes no sound if it does not.
    fn device_text(&self, device: &DeviceInstance) -> String {
        if device.bypassed {
            return format!("{} (off)", device.name);
        }
        let trouble = match (&device.kind, self.plugins) {
            (DeviceKind::External(external), Some(plugins)) => {
                problem(plugins.get(&device.id), true, &external.plugin_id)
            }
            _ => None,
        };
        match trouble {
            Some(trouble) => format!("{} ({})", device.name, trouble.title.to_lowercase()),
            None => device.name.clone(),
        }
    }
}

fn settings_text(chain: &Chain) -> String {
    let mut settings = Vec::new();
    if chain.mute {
        settings.push("Muted".to_owned());
    }
    if chain.solo {
        settings.push("Solo".to_owned());
    }
    if chain.gain_db != 0.0 {
        settings.push(gain_text(chain.gain_db));
    }
    if chain.pan != 0.0 {
        settings.push(pan_text(chain.pan));
    }
    settings.join(" \u{b7} ")
}

pub(super) fn body<'a>(
    app: &'a App,
    state: &'a ProjectState,
    found: &'a Container,
    accent: Color,
) -> Element<'a, Message> {
    let parts = match app.view.dock_target {
        Some(DeviceTarget::Track(track)) => state.parts_played(track),
        _ => Vec::new(),
    };
    let source = Source {
        state,
        plugins: app.telemetry.as_ref().map(|telemetry| &telemetry.plugins),
        parts,
    };
    let mut rows = Vec::new();
    source.add_rows(&mut rows, found, accent, 0);
    column(rows.into_iter().map(chain_view))
        .spacing(CHAIN_GAP)
        .into()
}

/// Where chains are edited, kept at the bottom of the card.
pub(super) fn footer<'a>() -> Element<'a, Message> {
    theme::small(format!("Edit with the {CLI_NAME} command for now.")).into()
}

fn chain_view(chain: ChainRow<'_>) -> Element<'_, Message> {
    let bar = container(Space::new())
        .width(BAR_WIDTH)
        .height(Length::Fill)
        .style(theme::rounded(chain.color, BAR_WIDTH / 2.0));
    // Long names wrap, so that nothing in the chain is cut off.
    let wrapped = |content: iced::widget::Text<'static>| {
        content
            .width(Length::Fill)
            .wrapping(text::Wrapping::WordOrGlyph)
    };
    let title = row![
        wrapped(theme::label(chain.name.to_owned()).color(theme::TEXT)),
        theme::small(chain.settings),
    ]
    .spacing(6);
    let lines = column![title, wrapped(theme::small(chain.devices))].spacing(2);
    let number = chain
        .number
        .map(|number| theme::small(number.to_string()).width(NUMBER_WIDTH));
    let indent = Space::new().width(f32::from(chain.depth) * NESTED_INDENT);
    let entry = row![bar].extend(number.map(Element::from)).push(lines);
    // The bar fills the height of the text. Without this the entry would fill the card, which
    // comes to nothing in a list that scrolls.
    let entry = entry.spacing(6).height(Length::Shrink);
    row![indent, entry].into()
}

#[cfg(test)]
mod tests {
    use daw_model::{EditCommand, ExternalDevice, PluginFormat, StockDevice};
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{add_chain, app_with_project, edit, wrap};

    /// The rows of the first device on the only track.
    fn rows_of<'a>(
        state: &'a ProjectState,
        plugins: &'a BTreeMap<DeviceId, ExternalDeviceStatus>,
    ) -> Vec<ChainRow<'a>> {
        let track = state.track_order[0];
        let device = &state.devices[&state.tracks[&track].device_chain[0]];
        let DeviceKind::Container(found) = &device.kind else {
            panic!("{} is not a container", device.name);
        };
        let source = Source {
            state,
            plugins: Some(plugins),
            parts: state.parts_played(track),
        };
        let mut rows = Vec::new();
        source.add_rows(&mut rows, found, theme::PLAY, 0);
        rows
    }

    #[test]
    fn the_card_lists_every_chain_and_why_a_device_is_silent() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, first) = wrap(&mut app);
        edit(
            &mut app,
            EditCommand::ChainRename {
                chain: first,
                name: "Bass".to_owned(),
            },
        );
        let kit = DeviceKind::Stock(StockDevice::DrumKit(Default::default()));
        let drums = add_chain(&mut app, container, "Drums", None, Some(kit));
        let one = PartNumber::FIRST;
        add_chain(&mut app, container, "Sub", Some(one), None);
        // A plugin, and an effect container with an empty chain, after the Drum Kit.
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
        let verb = edit(
            &mut app,
            EditCommand::DeviceInsert {
                target,
                index: None,
                device: DeviceKind::External(plugin),
                name: None,
            },
        );
        let verb = DeviceId::new(verb.unwrap());
        edit(
            &mut app,
            EditCommand::ContainerAdd {
                target,
                index: None,
                name: Some("Parallel".to_owned()),
            },
        );
        edit(
            &mut app,
            EditCommand::ChainSetMixer {
                chain: drums,
                gain_db: Some(-6.0),
                pan: Some(-0.5),
                mute: Some(true),
                solo: None,
            },
        );
        let state = app.session.as_ref().unwrap().state();
        let synth = state.chains[&first].devices[0];
        edit(
            &mut app,
            EditCommand::DeviceSetBypass {
                device: synth,
                bypassed: true,
            },
        );
        let missing = BTreeMap::from([(verb, ExternalDeviceStatus::Missing)]);

        let state = app.session.as_ref().unwrap().state();
        let rows = rows_of(state, &missing);

        let texts: Vec<_> = rows
            .iter()
            .map(|row| {
                let (settings, devices) = (row.settings.as_str(), row.devices.as_str());
                (row.depth, row.number, row.name, settings, devices)
            })
            .collect();
        assert_eq!(
            texts,
            [
                (0, Some(1), "Bass", "", "Basic Synth (off)"),
                (
                    0,
                    Some(2),
                    "Drums",
                    "Muted \u{b7} -6.0 dB \u{b7} L 50",
                    "Drum Kit, Verb (not installed), Parallel"
                ),
                (1, None, "Chain 1", "", "No devices"),
                // Layered with the first instrument.
                (0, Some(1), "Sub", "", "Basic Synth"),
            ]
        );
        assert_eq!(rows[0].color, rows[3].color);
        assert_ne!(rows[0].color, rows[1].color);
        assert_eq!(rows[2].color, theme::EFFECT);
    }
}
