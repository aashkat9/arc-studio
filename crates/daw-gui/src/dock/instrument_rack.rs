//! A container of instruments, outlined in the track's color so that it does not pass for an
//! instrument: a rack of rows, or a strip for each instrument as in a mixer.

use daw_model::{
    Container, DeviceCategory, DeviceId, DeviceInstance, DeviceKind, EditCommand, ProjectState,
};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{button, column, container, mouse_area, row, scrollable, text_input, tooltip};
use iced::{Alignment, Color, Element, Length};

use crate::app::{App, Message};
use crate::layout;
use crate::theme::{self, Icon};
use crate::tracks::mute_solo_button;
use crate::widgets::fader::fader;

use super::container_card::{ChainRow, chain_rows, chain_view};
use super::external_card::clipped;
use super::piano_roll::instruments::{InstrumentMessage, RenameTarget, rename_field_id};
use super::{DockMessage, add_beside};

const STRIP_WIDTH: f32 = 72.0;
const STRIP_GAP: f32 = 6.0;
/// Strips shown side by side before they scroll. Fewer than two leave the header no room.
const MAX_STRIPS: usize = 4;
const MIN_STRIPS: usize = 2;

impl App {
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

/// What "Add" sends: an instrument with its own notes for a track's rack, and a layer of a
/// rack inside a chain.
fn add_message(state: &ProjectState, id: DeviceId) -> DockMessage {
    add_beside(state, id).unwrap_or(DockMessage::AddLayer(id))
}

fn add_label(message: &DockMessage) -> &'static str {
    if matches!(message, DockMessage::AddLayer(_)) {
        "Add layer"
    } else {
        "Add instrument"
    }
}

pub(super) fn rows<'a>(
    app: &'a App,
    state: &'a ProjectState,
    id: DeviceId,
    found: &'a Container,
) -> Element<'a, Message> {
    let rows = chain_rows(app, state, id, found);
    column(
        rows.into_iter()
            .map(|found| chain_view(app, state, found, false)),
    )
    .spacing(4)
    .into()
}

/// The slot under the rack's rows.
pub(super) fn footer<'a>(state: &ProjectState, id: DeviceId, color: Color) -> Element<'a, Message> {
    let message = add_message(state, id);
    let content = row![
        theme::icon(Icon::Plus)
            .size(theme::SMALL_GLYPH_SIZE)
            .color(color),
        theme::body(add_label(&message)).color(color),
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    button(container(content).center(Length::Fill))
        .width(Length::Fill)
        .height(layout::CARD_BUTTON_HEIGHT)
        .padding(0)
        .style(theme::outlined_button(theme::CANVAS))
        .on_press(Message::Dock(message))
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
    let message = add_message(state, id);
    let add_content = column![
        theme::icon(Icon::Plus).color(color),
        theme::label("Add").color(theme::TEXT),
    ]
    .align_x(Alignment::Center);
    let add = button(container(add_content).center(Length::Fill))
        .width(STRIP_WIDTH)
        .height(Length::Fill)
        .padding(0)
        .style(theme::outlined_button(theme::CANVAS))
        .on_press(Message::Dock(message));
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
    fn add_makes_an_instrument_on_the_track_and_a_layer_inside_a_chain() {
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
            matches!(add_message(state, rack), DockMessage::AddInstrument(found) if found == track)
        );
        assert!(
            matches!(add_message(state, nested), DockMessage::AddLayer(found) if found == nested)
        );
        assert_eq!(state.chain_owner(nested), Some(DeviceTarget::Chain(chain)));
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
