//! A container of instruments, dark with its words in the track's color so that it does not
//! pass for an instrument: a rack of rows, or a strip for each instrument as in a mixer.

use daw_model::{
    Container, DeviceCategory, DeviceId, DeviceInstance, DeviceKind, EditCommand, ProjectState,
};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, slider, stack};
use iced::{Alignment, Color, Element, Length};

use crate::app::{App, Message, MeterKey};
use crate::layout;
use crate::theme::{self, Icon};
use crate::tracks::mute_solo_button;
use crate::widgets::fader::fader;
use crate::widgets::knob::sized_knob;
use crate::widgets::meter::rail_meter;
use crate::widgets::pan_hint::pan_hint;

use super::container_card::{ChainRow, chain_name, chain_rows, trouble_mark};
use super::device_card::mix;
use super::{DockMessage, add_beside};

const STRIP_WIDTH: f32 = 72.0;
const STRIP_GAP: f32 = 6.0;
/// Strips shown side by side before they scroll. Fewer than two leave the header no room.
const MAX_STRIPS: usize = 4;
const MIN_STRIPS: usize = 2;

impl App {
    pub(crate) fn is_mixer_rack(&self, id: DeviceId) -> bool {
        let state = self.session.as_ref().map(|session| session.state());
        state
            .and_then(|state| state.devices.get(&id))
            .is_some_and(|device| self.is_mixer(device))
    }

    /// Whether `device` is shown as mixer strips. A folded one is a stack either way.
    pub(crate) fn is_mixer(&self, device: &DeviceInstance) -> bool {
        matches!(device.kind, DeviceKind::Container(_))
            && device.category() == DeviceCategory::Generator
            && self.view.mixer_containers.contains(&device.id)
            && !self.view.folded_containers.contains(&device.id)
    }
}

/// The width of the card that shows `found` as strips, with the "Add" strip after them.
pub(super) fn mixer_width(found: &Container) -> f32 {
    let strips = found.chains.len().clamp(MIN_STRIPS, MAX_STRIPS) + 1;
    strips as f32 * (STRIP_WIDTH + STRIP_GAP) - STRIP_GAP + 2.0 * layout::CARD_PADDING
}

/// The number tile of a rack row, as wide as the gap to the name leaves it.
const NUMBER_TILE: f32 = 20.0;
const NAME_GAP: f32 = 8.0;
/// One width for every volume's value, so that the sliders are the same length.
const DB_WIDTH: f32 = 38.0;
const SLIDER_HEIGHT: f32 = 16.0;

pub(super) fn rows<'a>(
    app: &'a App,
    state: &'a ProjectState,
    id: DeviceId,
    found: &'a Container,
) -> Element<'a, Message> {
    let rows = chain_rows(app, state, id, found);
    // An effect chain's pan is on its strip in the Mixer.
    let pans = found.category == DeviceCategory::Generator;
    column(
        rows.into_iter()
            .map(|found| rack_row(app, state, found, pans)),
    )
    .spacing(4)
    .into()
}

/// One chain: its number, name, volume with the level inside, mute, solo and, for an
/// instrument, pan.
fn rack_row<'a>(
    app: &'a App,
    state: &'a ProjectState,
    found: ChainRow,
    pans: bool,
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
    // Darker on the open row, whose own fill is the usual one of these controls.
    let rest = if found.open {
        theme::CANVAS
    } else {
        theme::RAISED
    };
    let (tile_fill, ink) = if found.open {
        (found.color, theme::TEXT_ON_COLOR)
    } else {
        (theme::RAISED, found.color)
    };
    let tile = container(theme::small(found.number.to_string()).color(ink))
        .center(NUMBER_TILE)
        .style(theme::rounded(tile_fill, 4.0));
    let toggle = |letter, active, color, message| {
        container(mute_solo_button(letter, active, color, rest, message))
            .width(layout::RACK_CONTROL_SIZE)
            .height(layout::RACK_CONTROL_SIZE)
            .clip(true)
    };
    let mute = toggle(
        "M",
        chain.mute,
        theme::MUTE,
        Message::Edit(mixer(None, None, Some(!chain.mute), None)),
    );
    let solo = toggle(
        "S",
        chain.solo,
        theme::CYCLE,
        Message::Edit(mixer(None, None, None, Some(!chain.solo))),
    );
    let nested = found
        .has_container
        .then(|| theme::icon(Icon::Boxes).size(theme::SMALL_GLYPH_SIZE));
    let title = row![]
        .extend(nested.map(Element::from))
        .push(chain_name(app, id, chain))
        .extend(found.trouble.map(trouble_mark))
        .push(mute)
        .push(solo)
        .spacing(4)
        .height(layout::RACK_CONTROL_SIZE)
        .align_y(Alignment::Center);

    let levels = app
        .meters
        .get(&MeterKey::Chain(id))
        .copied()
        .unwrap_or_default();
    let (low, high) = layout::VOLUME_RANGE_DB;
    let gain = slider(low..=high, chain.gain_db.clamp(low, high), move |gain| {
        Message::DragEdit(
            "Chain volume".to_owned(),
            mixer(Some(gain), None, None, None),
        )
    })
    .step(0.1_f32)
    .on_release(Message::EndGesture)
    .style(theme::clear_slider)
    .width(Length::Fill);
    // The rail and the level lie under the slider, which draws only its fill and handle.
    let rail = container(Space::new())
        .width(Length::Fill)
        .height(4)
        .style(theme::rounded(rest, 2.0));
    let volume = stack![
        container(rail).center_y(SLIDER_HEIGHT),
        container(rail_meter(levels, Length::Fill)).center_y(SLIDER_HEIGHT),
        gain,
    ];
    let gain_db = theme::small(format!("{:.0} dB", chain.gain_db)).width(DB_WIDTH);
    let pan = pans.then(|| {
        let dial = sized_knob(
            layout::RACK_CONTROL_SIZE,
            chain.pan,
            rest,
            move |pan| {
                Message::DragEdit("Chain pan".to_owned(), mixer(None, Some(pan), None, None))
            },
            Message::EndGesture,
            Message::Edit(mixer(None, Some(0.0), None, None)),
        );
        pan_hint(dial, chain.pan)
    });
    let controls = row![volume, gain_db]
        .extend(pan)
        .spacing(4)
        .height(layout::RACK_CONTROL_SIZE)
        .align_y(Alignment::Center);

    let lines = column![title, controls].spacing(4).width(Length::Fill);
    // Lit while open, and while a dragged card would drop on it.
    let dropping = app.view.device_drag.is_some() && app.view.hovered_chain_row == Some(id);
    let fill = if found.open || dropping {
        theme::RAISED
    } else {
        Color::TRANSPARENT
    };
    let entry = container(row![tile, lines].spacing(NAME_GAP))
        .padding(layout::RACK_PADDING)
        .height(layout::RACK_ROW_HEIGHT)
        .style(theme::rounded(fill, 6.0));
    mouse_area(entry)
        .on_press(Message::Dock(DockMessage::OpenChain(id)))
        .on_enter(Message::Dock(DockMessage::ChainRowEnter(id)))
        .on_exit(Message::Dock(DockMessage::ChainRowExit(id)))
        .into()
}

/// Under a container's rows: "Collapse" or "Expand", and the button that adds a chain: an
/// instrument to a rack, or an effect chain. The mixer view has its own "Add" strip, so it
/// takes only the first.
pub(super) fn footer<'a>(
    app: &App,
    state: &ProjectState,
    id: DeviceId,
    color: Color,
) -> Element<'a, Message> {
    let of_effects = state
        .devices
        .get(&id)
        .is_some_and(|device| device.category() == DeviceCategory::Effect);
    let add = if of_effects {
        Some(("Add chain", DockMessage::AddChainMenu(id)))
    } else {
        add_beside(state, id)
            .filter(|_| !app.is_mixer_rack(id))
            .map(|message| ("Add instrument", message))
    };
    let add = add.map(|(label, message)| {
        let content = row![
            theme::icon(Icon::Plus)
                .size(theme::SMALL_GLYPH_SIZE)
                .color(color),
            theme::body(label).color(color),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        button(container(content).center(Length::Fill))
            .width(Length::Fill)
            .height(layout::CARD_BUTTON_HEIGHT)
            .padding(0)
            .style(theme::outlined_button(theme::CANVAS))
            .on_press(Message::Dock(message))
    });
    column![fold_link(app, id)]
        .extend(add.map(Element::from))
        .spacing(4)
        .into()
}

/// "Collapse" or "Expand", which turns green with white words under the pointer.
fn fold_link<'a>(app: &App, id: DeviceId) -> Element<'a, Message> {
    let label = if app.view.folded_containers.contains(&id) {
        "\u{bb} Expand"
    } else {
        "\u{ab} Collapse"
    };
    let lit = app.fold_hover_share(id);
    let ink = mix(Color::WHITE, theme::TEXT_MUTED, lit);
    let words = container(theme::label(label).color(ink)).center(Length::Fill);
    let link = button(words)
        .width(Length::Fill)
        .height(layout::FOLD_LINK_HEIGHT)
        .padding(0)
        .style(move |_, _| button::Style {
            background: Some(theme::FOLD_HOVER.scale_alpha(lit).into()),
            border: iced::border::rounded(4.0),
            ..button::Style::default()
        })
        .on_press(Message::Dock(DockMessage::ToggleFold(id)));
    mouse_area(link)
        .on_enter(Message::Dock(DockMessage::FoldHover(id, true)))
        .on_exit(Message::Dock(DockMessage::FoldHover(id, false)))
        .into()
}

pub(super) fn strips<'a>(
    app: &'a App,
    state: &'a ProjectState,
    id: DeviceId,
    found: &'a Container,
    color: Color,
) -> Element<'a, Message> {
    let rows = chain_rows(app, state, id, found);
    let add = add_beside(state, id).map(|message| {
        let content = column![
            theme::icon(Icon::Plus).color(color),
            theme::label("Add").color(theme::TEXT),
        ]
        .align_x(Alignment::Center);
        button(container(content).center(Length::Fill))
            .width(STRIP_WIDTH)
            .height(Length::Fill)
            .padding(0)
            .style(theme::outlined_button(theme::CANVAS))
            .on_press(Message::Dock(message))
    });
    let strips = row(rows.into_iter().map(|found| strip(app, state, found)))
        .push(add)
        .spacing(STRIP_GAP);
    let thin = Scrollbar::new().width(3).scroller_width(3).margin(0);
    scrollable(strips)
        .direction(Direction::Horizontal(thin))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// One instrument: its name, volume, mute and solo. A click opens it and a right-click gives
/// the chain menu, as on a rack row.
fn strip<'a>(app: &'a App, state: &'a ProjectState, found: ChainRow) -> Element<'a, Message> {
    let id = found.chain;
    let Some(chain) = state.chains.get(&id) else {
        return column![].into();
    };
    let mixer = move |gain_db, mute, solo| EditCommand::ChainSetMixer {
        chain: id,
        gain_db,
        pan: None,
        mute,
        solo,
    };
    let name = chain_name(app, id, chain);
    let trouble = found.trouble.map(trouble_mark);
    let volume = fader(
        chain.gain_db,
        move |db| Message::DragEdit("Chain volume".to_owned(), mixer(Some(db), None, None)),
        Message::EndGesture,
        Message::Edit(mixer(Some(0.0), None, None)),
    );
    let mute = mute_solo_button(
        "M",
        chain.mute,
        theme::MUTE,
        theme::RAISED,
        Message::Edit(mixer(None, Some(!chain.mute), None)),
    );
    let solo = mute_solo_button(
        "S",
        chain.solo,
        theme::CYCLE,
        theme::RAISED,
        Message::Edit(mixer(None, None, Some(!chain.solo))),
    );
    let content = column![name]
        .push(trouble)
        .push(container(volume).height(Length::Fill))
        .push(theme::small(format!("{:.0} dB", chain.gain_db)))
        .push(row![mute, solo].spacing(layout::TOGGLE_GAP))
        .spacing(4)
        .align_x(Alignment::Center);
    // Lit while open, and while a dragged card would drop on it.
    let dropping = app.view.device_drag.is_some() && app.view.hovered_chain_row == Some(id);
    let fill = if found.open || dropping {
        theme::RAISED
    } else {
        theme::PANEL
    };
    let entry = container(content)
        .padding(4)
        .width(STRIP_WIDTH)
        .height(Length::Fill)
        .style(theme::rounded(fill, 6.0));
    mouse_area(entry)
        .on_press(Message::Dock(DockMessage::OpenChain(id)))
        .on_enter(Message::Dock(DockMessage::ChainRowEnter(id)))
        .on_exit(Message::Dock(DockMessage::ChainRowExit(id)))
        .into()
}

#[cfg(test)]
mod tests {
    use daw_model::{DeviceTarget, TrackId};
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{add_chain, app_with_project, edit, wrap};
    use crate::context_menu::MenuSubject;
    use crate::menus::{self, Entry};

    fn send(app: &mut App, message: DockMessage) {
        let _ = app.update(Message::Dock(message));
    }

    fn width_of(app: &App, rack: DeviceId) -> f32 {
        app.device_row().unwrap().card(rack).unwrap().width
    }

    #[test]
    fn mixer_strips_widen_with_the_chains_up_to_four() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (rack, _) = wrap(&mut app);
        send(&mut app, DockMessage::SetMixerView(rack, true));
        let two = width_of(&app, rack);

        for name in ["B", "C"] {
            add_chain(&mut app, rack, name, None, None);
        }
        let three = width_of(&app, rack);
        assert_eq!(three, two + STRIP_WIDTH + STRIP_GAP);
        for name in ["D", "E", "F"] {
            add_chain(&mut app, rack, name, None, None);
        }
        assert_eq!(width_of(&app, rack), three + STRIP_WIDTH + STRIP_GAP);
        drop(app.view());
    }

    #[test]
    fn a_rack_inside_a_chain_takes_no_more_instruments() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (rack, chain) = wrap(&mut app);
        let track: TrackId = app
            .session
            .as_ref()
            .unwrap()
            .state()
            .track_of_device(rack)
            .unwrap();
        let instrument = app.session.as_ref().unwrap().state().chains[&chain].devices[0];
        let nest = EditCommand::DeviceWrap {
            devices: vec![instrument],
            name: None,
        };
        let nested = DeviceId::new(edit(&mut app, nest).unwrap());
        let state = app.session.as_ref().unwrap().state();

        assert!(
            matches!(add_beside(state, rack), Some(DockMessage::AddInstrument(found)) if found == track)
        );
        assert!(add_beside(state, nested).is_none());
        assert_eq!(state.chain_owner(nested), Some(DeviceTarget::Chain(chain)));
    }

    #[test]
    fn the_collapse_link_lights_under_the_pointer_and_folding_clears_it() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (rack, _) = wrap(&mut app);
        let lit = |app: &App| {
            let hover = app.view.fold_hover.as_ref();
            hover.map(|(found, animation)| (*found, animation.value()))
        };

        send(&mut app, DockMessage::FoldHover(rack, true));
        assert_eq!(lit(&app), Some((rack, true)));
        assert!(app.needs_frames());
        send(&mut app, DockMessage::FoldHover(rack, false));
        assert_eq!(lit(&app), Some((rack, false)));

        send(&mut app, DockMessage::FoldHover(rack, true));
        send(&mut app, DockMessage::ToggleFold(rack));
        assert_eq!(lit(&app), None);
        assert!(app.view.folded_containers.contains(&rack));
    }

    #[test]
    fn the_rack_menu_marks_the_view_it_is_in() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (rack, _) = wrap(&mut app);
        let checked = |app: &App| -> Vec<(String, bool)> {
            menus::context_entries(app, MenuSubject::Device(rack))
                .into_iter()
                .filter_map(|entry| match entry {
                    Entry::Item(item) => Some((item.label, item.checked)),
                    _ => None,
                })
                .filter(|(label, _)| label == "Rack" || label == "Mixer")
                .collect()
        };
        let marked = |rack, mixer| [("Rack".to_owned(), rack), ("Mixer".to_owned(), mixer)];

        assert_eq!(checked(&app), marked(true, false));
        send(&mut app, DockMessage::SetMixerView(rack, true));
        assert_eq!(checked(&app), marked(false, true));
    }
}
