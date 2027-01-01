//! The pop-up that picks an instrument: to swap a track's or a chain's, or to add one. It sits
//! above the Change button of the generator's card, or above the piano roll's instrument list.

use daw_model::{DeviceId, DeviceTarget, PartNumber, TrackId};
use iced::widget::{Space, button, column, container, mouse_area, opaque, row, stack};
use iced::{Alignment, Color, Element, Length, Padding, Theme};

use crate::app::{App, Message, window_height};
use crate::dock::piano_roll::instruments::instrument_container;
use crate::dock::{DockTab, generator_of};
use crate::instruments::InstrumentFilter;
use crate::instruments::{self, InstrumentChoice};
use crate::layout;
use crate::theme::{self, Icon};
use crate::track_style::track_color;

use super::device_card::HEADER_MARGIN;
use super::{DockMessage, device_row_scroll};

const PANEL_WIDTH: f32 = 420.0;
const PANEL_PADDING: f32 = 16.0;
const GAP: f32 = 8.0;
/// Between the panel and the button under it.
const PANEL_LIFT: f32 = 4.0;
/// The panel's title, search field, footer and padding, which surround the list.
const PANEL_CHROME: f32 = 170.0;
/// From the top of the dock's body to the top of the Change button.
const BUTTON_TOP: f32 = layout::DOCK_PADDING + HEADER_MARGIN;

/// What the picked instrument is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerPurpose {
    /// Takes the place of the track's or the chain's instrument.
    Change(DeviceTarget),
    /// Joins the track's instruments, with a part of its own.
    Add,
    /// Joins the track's instruments, playing this part too.
    Layer(PartNumber),
    /// Joins a nested instrument container, playing the notes its chains do.
    LayerIn(DeviceId),
    /// Joins the track's instruments, to play this part, which nothing plays.
    ForPart(PartNumber),
}

/// An open picker: what it is for, the row the keyboard is on and the search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratorPicker {
    pub track: TrackId,
    pub purpose: PickerPurpose,
    pub choice: InstrumentChoice,
    pub search: String,
}

/// Always present over the page, empty while the picker is closed, so opening it never
/// rebuilds the widgets below.
pub fn layer(app: &App) -> Element<'_, Message> {
    open_layer(app).unwrap_or_else(|| Space::new().into())
}

fn open_layer(app: &App) -> Option<Element<'_, Message>> {
    let picker = app.view.generator_picker.as_ref()?;
    let state = app.session.as_ref()?.state();
    let track = state.tracks.get(&picker.track)?;
    let generator = track
        .device_chain
        .first()
        .and_then(|id| state.devices.get(id))?;
    let in_use = match picker.purpose {
        PickerPurpose::Change(target) => {
            let id = generator_of(state, target)?;
            instruments::choice_of(&state.devices.get(&id)?.kind)
        }
        PickerPurpose::Add
        | PickerPurpose::Layer(_)
        | PickerPurpose::LayerIn(_)
        | PickerPurpose::ForPart(_) => None,
    };
    let hint = match picker.purpose {
        PickerPurpose::Change(_) => {
            "Notes and effects stay. The sound's settings reset; Undo restores them."
        }
        PickerPurpose::Add if instrument_container(state, picker.track).is_none() => {
            "It starts with no notes. The track's effects stay with the first instrument."
        }
        PickerPurpose::Add => "It starts with no notes. Undo removes it.",
        PickerPurpose::Layer(_) | PickerPurpose::LayerIn(_) => {
            "It plays the same notes. Undo removes it."
        }
        PickerPurpose::ForPart(_) => "It will play these notes. Undo removes it.",
    };
    let color = track_color(state, picker.track);

    let close = theme::icon_button(
        Icon::X,
        theme::flat_button(false),
        Some(Message::Dock(DockMessage::CloseGeneratorPicker)),
    );
    let title = row![
        theme::heading("Choose an instrument"),
        Space::new().width(Length::Fill),
        close,
    ]
    .align_y(Alignment::Center);

    let list = instruments::List {
        catalog: &app.plugin_catalog,
        search: &picker.search,
        filter: InstrumentFilter::All,
        picked: &picker.choice,
        picks: None,
        color,
        in_use,
        scanning: app.scanning,
        height: list_height(app),
        on_search: |text| Message::Dock(DockMessage::SearchGenerators(text)),
        on_pick: |choice| Message::Dock(DockMessage::ChooseGenerator(choice)),
        on_submit: Message::Dock(DockMessage::ConfirmGenerator),
    };
    let list = instruments::view(list, None);

    let rescan = button(theme::body("Rescan"))
        .padding([5, 14])
        .style(theme::flat_button(true))
        .on_press_maybe((!app.scanning).then_some(Message::Dock(DockMessage::RescanPlugins)));
    let footer = row![theme::small(hint).width(Length::Fill), rescan,]
        .spacing(GAP)
        .align_y(Alignment::Center);

    let panel = opaque(
        container(column![title, list, footer].spacing(GAP))
            .padding(PANEL_PADDING)
            .width(PANEL_WIDTH)
            .style(picker_panel(color)),
    );

    let dock_height = app.dock_height();
    // Opened from the Editor tab, it sits above the instrument list and the tab stays.
    let (left, bottom) = if app.view.dock_tab == DockTab::Editor {
        (app.browser_width() + GAP, dock_height + PANEL_LIFT)
    } else {
        // The panel's right edge lines up with the button's, at the end of the card it is for.
        let card = match picker.purpose {
            PickerPurpose::Change(target) => generator_of(state, target)?,
            PickerPurpose::LayerIn(container) => container,
            PickerPurpose::Add | PickerPurpose::Layer(_) | PickerPurpose::ForPart(_) => {
                generator.id
            }
        };
        let right = app
            .device_row()
            .and_then(|row| row.card(card))
            .map_or(0.0, |card| card.right());
        let button_right = right - HEADER_MARGIN;
        let past_row = (button_right - device_row_scroll(app) - PANEL_WIDTH).max(GAP);
        (
            app.browser_width() + past_row,
            dock_height - BUTTON_TOP + PANEL_LIFT,
        )
    };
    let placed = container(panel)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_bottom(Length::Fill)
        .padding(Padding {
            left,
            bottom,
            ..Padding::ZERO
        });
    let catcher = mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
        .on_press(Message::Dock(DockMessage::CloseGeneratorPicker));
    Some(stack![catcher, placed].into())
}

/// The list's usual height, or what the window leaves above the dock, and always two rows.
fn list_height(app: &App) -> f32 {
    let above_dock = window_height(app) - app.dock_height();
    instruments::LIST_HEIGHT
        .min(above_dock - PANEL_CHROME)
        .max(instruments::MIN_LIST_HEIGHT)
}

fn picker_panel(border: Color) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let mut style = theme::card(theme::RAISED, 8.0)(theme);
        style.border.color = border;
        style.border.width = 1.0;
        style
    }
}
