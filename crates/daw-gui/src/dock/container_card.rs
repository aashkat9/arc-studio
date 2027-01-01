//! The card of a container: a row for each chain, with its mixer, and a button that adds one.
//! The open chain's devices are shown beside the card (see `row_layout`).

use std::collections::BTreeMap;

use daw_model::{
    ChainId, Container, DeviceCategory, DeviceId, DeviceInstance, DeviceKind, EditCommand,
    ExternalDeviceStatus, ProjectState,
};
use iced::widget::{
    Space, button, column, container, mouse_area, row, slider, text_input, tooltip,
};
use iced::{Alignment, Color, Element, Length};

use crate::app::{App, Message, MeterKey};
use crate::layout;
use crate::theme::{self, Icon};
use crate::track_style::{chain_color, chain_number};
use crate::tracks::mute_solo_button;
use crate::widgets::knob::knob;
use crate::widgets::meter::level_meter;

use super::DockMessage;
use super::external_card::{clipped, problem};
use super::piano_roll::instruments::{InstrumentMessage, RenameTarget, rename_field_id};

pub(super) const CHAIN_ROW_HEIGHT: f32 = 43.0;
const ROW_GAP: f32 = 4.0;
const BAR_WIDTH: f32 = 3.0;
const NUMBER_WIDTH: f32 = 14.0;
const NUMBER_TILE: f32 = 20.0;
const METER_WIDTH: f32 = 44.0;
/// Narrower in an effect chain's row, which also holds its mute and solo.
const EFFECT_METER_WIDTH: f32 = 24.0;

/// One chain as the card lists it.
#[derive(Debug, PartialEq)]
pub(super) struct ChainRow {
    pub chain: ChainId,
    /// Which of the track's instruments it is, counted from 1. Layered chains share a number,
    /// and only the chains of a track's own instrument container have one.
    number: Option<usize>,
    color: Color,
    pub open: bool,
    /// Whether a container is among its devices.
    has_container: bool,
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
        .map(|(chain_id, chain)| {
            let has_container = chain.devices.iter().any(|device| {
                matches!(
                    state.devices.get(device).map(|device| &device.kind),
                    Some(DeviceKind::Container(_))
                )
            });
            ChainRow {
                chain: chain_id,
                number: chain_number(state, chain_id),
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

fn trouble_of(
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

pub(super) fn body<'a>(
    app: &'a App,
    state: &'a ProjectState,
    id: DeviceId,
    found: &'a Container,
) -> Element<'a, Message> {
    let tabs = found.category == DeviceCategory::Effect;
    let rows = chain_rows(app, state, id, found);
    let rows = rows.into_iter().enumerate().map(|(place, mut found)| {
        // An effect chain is numbered by its place in the list.
        if tabs {
            found.number = Some(place + 1);
        }
        chain_view(app, state, found, tabs)
    });
    let add = button(theme::body("+ Chain").color(theme::EFFECT))
        .padding([4, 9])
        .style(theme::flat_button(false))
        .on_press(Message::Dock(DockMessage::AddChain(id)));
    column(rows).push(add).spacing(ROW_GAP).into()
}

/// With `tab`, the open row takes the well's fill and runs into it.
pub(super) fn chain_view<'a>(
    app: &'a App,
    state: &'a ProjectState,
    found: ChainRow,
    tab: bool,
) -> Element<'a, Message> {
    let id = found.chain;
    let Some(chain) = state.chains.get(&id) else {
        return Space::new().into();
    };
    let mixer = move |gain_db, pan, mute, solo| EditCommand::ChainSetMixer {
        chain: id,
        gain_db,
        pan,
        mute,
        solo,
    };
    // A rack's row starts with its number in a tile; an effect chain's with a bar.
    let tile = found.number.filter(|_| !tab).map(|number| {
        let (fill, ink) = if found.open {
            (found.color, theme::TEXT_ON_COLOR)
        } else {
            (theme::RAISED, found.color)
        };
        container(theme::small(number.to_string()).color(ink))
            .center(NUMBER_TILE)
            .style(theme::rounded(fill, 4.0))
    });
    // Only the open effect chain has its bar, and the others keep the room for it.
    let bar = tile.is_none().then(|| {
        let color = if found.open {
            found.color
        } else {
            Color::TRANSPARENT
        };
        container(Space::new())
            .width(BAR_WIDTH)
            .height(Length::Fill)
            .style(theme::rounded(color, BAR_WIDTH / 2.0))
    });
    let number = found
        .number
        .filter(|_| tab)
        .map(|number| theme::small(number.to_string()).width(NUMBER_WIDTH));
    let nested = found
        .has_container
        .then(|| theme::icon(Icon::Boxes).size(theme::SMALL_GLYPH_SIZE));
    let renaming = app
        .view
        .instrument_list
        .renaming
        .as_ref()
        .filter(|(target, _)| *target == RenameTarget::Chain(id));
    let name: Element<'a, Message> = match renaming {
        Some((_, text)) => text_input("Chain name", text)
            .id(rename_field_id())
            .on_input(|text| Message::Instrument(InstrumentMessage::RenameChanged(text)))
            .on_submit(Message::Instrument(InstrumentMessage::RenameCommit))
            .size(theme::LABEL_SIZE)
            .padding([0, 2])
            .width(Length::Fill)
            .into(),
        None => clipped(theme::label(chain.name.as_str()).color(theme::TEXT)),
    };
    let trouble = found.trouble.map(|reason| {
        tooltip(
            theme::icon(Icon::TriangleAlert).color(theme::MUTE),
            container(theme::small(reason))
                .padding(6)
                .style(theme::card(theme::RAISED, 6.0)),
            tooltip::Position::Top,
        )
    });
    let rest = if tab {
        Color::TRANSPARENT
    } else {
        theme::RAISED
    };
    let mute = mute_solo_button(
        "M",
        chain.mute,
        theme::MUTE,
        rest,
        Message::Edit(mixer(None, None, Some(!chain.mute), None)),
    );
    let solo = mute_solo_button(
        "S",
        chain.solo,
        theme::CYCLE,
        rest,
        Message::Edit(mixer(None, None, None, Some(!chain.solo))),
    );
    let mut title = row![]
        .extend(number.map(Element::from))
        .extend(nested.map(Element::from))
        .push(name)
        .extend(trouble.map(Element::from))
        .spacing(layout::TOGGLE_GAP)
        .align_y(Alignment::Center);
    let toggles = row![mute, solo].spacing(layout::TOGGLE_GAP);
    // A rack's row has them beside the name, an effect chain's ahead of its volume.
    let mut controls = row![].spacing(6).align_y(Alignment::Center);
    if tab {
        controls = controls.push(toggles);
    } else {
        title = title.push(toggles);
    }

    let (low, high) = layout::VOLUME_RANGE_DB;
    let gain = slider(low..=high, chain.gain_db.clamp(low, high), move |gain| {
        Message::DragEdit(
            "Chain volume".to_owned(),
            mixer(Some(gain), None, None, None),
        )
    })
    .step(0.1_f32)
    .on_release(Message::EndGesture)
    .style(theme::thin_slider(theme::RAISED))
    .width(Length::Fill);
    let levels = app
        .meters
        .get(&MeterKey::Chain(id))
        .copied()
        .unwrap_or_default();
    let gain_db = theme::small(format!("{:.0} dB", chain.gain_db));
    let gain = row![gain, gain_db]
        .spacing(4)
        .align_y(Alignment::Center)
        .width(Length::Fill);
    // An effect chain's pan is on its strip in the Mixer.
    let controls = if tab {
        controls
            .push(gain)
            .push(level_meter(levels, EFFECT_METER_WIDTH))
    } else {
        let pan = knob(
            chain.pan,
            theme::RAISED,
            move |pan| {
                Message::DragEdit("Chain pan".to_owned(), mixer(None, Some(pan), None, None))
            },
            Message::EndGesture,
            Message::Edit(mixer(None, Some(0.0), None, None)),
        );
        controls
            .push(gain)
            .push(level_meter(levels, METER_WIDTH))
            .push(pan)
    };

    let lines = column![title, controls].width(Length::Fill);
    // Lit while open, and while a dragged card would drop on it.
    let dropping =
        app.view.device_drag.is_some() && app.view.hovered_chain_row == Some(found.chain);
    let fill = if dropping {
        theme::RAISED
    } else if found.open {
        if tab { theme::CANVAS } else { theme::RAISED }
    } else {
        Color::TRANSPARENT
    };
    let mut radius = iced::border::Radius::from(4.0);
    if tab {
        radius.top_right = 0.0;
        radius.bottom_right = 0.0;
    }
    let head = row![]
        .push(bar)
        .push(tile)
        .push(lines)
        .spacing(6)
        .align_y(Alignment::Center);
    let entry = container(head)
        .height(CHAIN_ROW_HEIGHT)
        .style(theme::rounded(fill, radius));
    mouse_area(entry)
        .on_press(Message::Dock(DockMessage::OpenChain(id)))
        .on_enter(Message::Dock(DockMessage::ChainRowEnter(id)))
        .on_exit(Message::Dock(DockMessage::ChainRowExit(id)))
        .into()
}

#[cfg(test)]
mod tests {
    use daw_model::DeviceTarget;
    use daw_model::{ExternalDevice, PartNumber, PluginFormat, StockDevice};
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
                (first, Some(1), false, true),
                (drums, Some(2), true, false),
                (sub, Some(1), false, false),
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
