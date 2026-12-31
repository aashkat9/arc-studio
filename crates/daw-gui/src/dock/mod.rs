//! The dock under the arrange view. The Devices tab shows the device chain of one track, or
//! of the master, as a row of cards. The Editor tab shows the clip of the selected placement.
//! The Mixer tab shows a channel strip for every track and the master.

mod actions;
mod add_card;
mod container_card;
pub mod device_card;
pub(crate) mod drum_card;
mod editor;
mod editor_canvas;
mod editor_math;
pub mod eq_canvas;
pub mod eq_card;
pub(crate) mod external_card;
pub(crate) mod gain_card;
pub mod generator_picker;
mod mixer;
mod pan_layer;
mod param_dial;
pub mod piano_roll;
mod plugin_actions;
pub mod plugin_popup;
pub(crate) mod synth_card;

use std::fmt;
use std::path::PathBuf;

use daw_model::{
    DeviceCategory, DeviceId, DeviceInstance, DeviceKind, DeviceTarget, PluginFormat, ProjectState,
    StockDevice,
};
use iced::widget::canvas::Canvas;
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{self, Space, button, column, container, mouse_area, row, scrollable, stack};
use iced::{Alignment, Element, Length};
use pan_layer::PanLayer;

pub use actions::{DeviceDrag, DockResize};
pub(crate) use actions::{chain_of, selected_device_slot};
pub(crate) use actions::{clamped_scroll, scroll_into_view};
pub use drum_card::PadView;
pub use generator_picker::GeneratorPicker;
pub use piano_roll::{PianoRollMessage, PianoRollState};
pub use plugin_popup::PluginPopup;

use crate::app::{App, Message};
use crate::instruments::InstrumentChoice;
use crate::layout;
use crate::theme::{self, Icon};
use crate::track_style::{track_color, track_icon};
use crate::widgets::dropdown::dropdown;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DockTab {
    #[default]
    Devices,
    Editor,
    Mixer,
}

/// Everything the dock sends that is not an edit command.
#[derive(Debug, Clone)]
pub enum DockMessage {
    Tab(DockTab),
    /// The picker in the dock bar.
    Target(DeviceTarget),
    SelectDevice(DeviceId),
    /// A row of the inspector's chain: show that chain with the device selected.
    ShowDevice {
        target: DeviceTarget,
        device: DeviceId,
    },
    AddDevice {
        target: DeviceTarget,
        device: StockDevice,
    },
    ToggleBypassSelected,
    OpenPluginBrowser(DeviceTarget),
    OpenPinList(DeviceId),
    SearchPlugins(String),
    /// A row of the plugin browser, by plugin ID.
    ChoosePlugin(PluginFormat, String),
    ClosePluginPopup,
    RescanPlugins,
    /// Tries a plugin that failed, or that a crash turned off, once more.
    RetryPlugin(DeviceId),
    OpenPluginEditor(DeviceId),
    ClosePluginEditor(DeviceId),
    LoadPluginState(DeviceId),
    SavePluginState(DeviceId),
    /// Shows the pop-up that swaps the dock target's generator.
    OpenGeneratorPicker,
    /// The text in the picker's search field.
    SearchGenerators(String),
    /// A row of the picker was clicked.
    ChooseGenerator(InstrumentChoice),
    /// Chooses the highlighted tile.
    ConfirmGenerator,
    CloseGeneratorPicker,
    /// How far the row of cards is scrolled.
    RowScrolled(f32),
    /// How far the inspector's chain list is scrolled.
    ChainScrolled(f32),
    /// Scrolls the row of cards by this much, during a middle-button drag.
    PanBy(f32),
    PanEnded,
    /// Scrolls the row of cards by this much, from the wheel.
    ScrollRow(f32),
    /// The pointer came onto or left the dock's top edge.
    ResizeHover(bool),
    ResizeStart,
    /// The pointer's y in the window while the dock's edge is dragged.
    ResizeTo(f32),
    ResizeEnd,
    ResizeReset,
    /// Moves the selected device earlier (-1) or later (1) in its chain.
    MoveSelected(isize),
    SelectBand {
        device: DeviceId,
        band: u8,
    },
    /// One step of dragging an EQ node. A pass filter has no gain, so it sends `None`.
    MoveBand {
        device: DeviceId,
        band: u8,
        freq_hz: f32,
        gain_db: Option<f32>,
    },
    /// A Drum Kit pad was pressed: it is selected and heard.
    PadPress {
        device: DeviceId,
        note: u8,
    },
    /// The pointer came up or left a pad.
    PadRelease,
    /// The drum before or after the pad's, from the library.
    PadStep {
        device: DeviceId,
        note: u8,
        by: i8,
    },
    PadTab {
        device: DeviceId,
        layers: bool,
    },
    LayerPress {
        device: DeviceId,
        note: u8,
        layer: usize,
    },
    PadClear {
        device: DeviceId,
        note: u8,
    },
    DrumBank {
        device: DeviceId,
        bank: i8,
    },
    /// Replaces the pads with the kit in a folder.
    LoadKit {
        device: DeviceId,
        folder: PathBuf,
    },
    ReorderStart(DeviceId),
    /// The pointer's x in the window while a card is dragged.
    ReorderMove(f32),
    ReorderEnd,
    /// Hides the dock body, or shows it again.
    ToggleCollapsed,
    RenameStart(DeviceId),
    RenameChanged(String),
    RenameCommit,
}

pub fn device_row_id() -> widget::Id {
    widget::Id::new("device-row")
}

pub fn rename_device_id() -> widget::Id {
    widget::Id::new("device-name-field")
}

/// One entry of the dock's target picker.
#[derive(Debug, Clone)]
struct TargetChoice {
    target: DeviceTarget,
    name: String,
}

impl PartialEq for TargetChoice {
    fn eq(&self, other: &Self) -> bool {
        self.target == other.target
    }
}

impl fmt::Display for TargetChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.name)
    }
}

/// The width of the card that shows `device`.
pub(crate) fn card_width(device: &DeviceInstance) -> f32 {
    let controls = match &device.kind {
        DeviceKind::Stock(StockDevice::Gain(_)) => layout::GAIN_CARD_WIDTH,
        DeviceKind::Stock(StockDevice::DrumKit(_)) => layout::DRUM_CARD_WIDTH,
        DeviceKind::External(external) => match external.category {
            DeviceCategory::Generator => layout::PLUGIN_GENERATOR_CARD_WIDTH,
            DeviceCategory::Effect => layout::PLUGIN_EFFECT_CARD_WIDTH,
        },
        DeviceKind::Stock(StockDevice::ParametricEq(_)) => layout::EQ_CARD_WIDTH,
        DeviceKind::Stock(StockDevice::Synth(_)) => layout::SYNTH_CARD_WIDTH,
        DeviceKind::Container(_) => layout::CONTAINER_CARD_WIDTH,
    };
    match device.category() {
        DeviceCategory::Generator => controls + layout::GENERATOR_EDGE_WIDTH,
        DeviceCategory::Effect => controls,
    }
}

const LANDING_LINE_WIDTH: f32 = 2.5;

/// The dock bar above the cards.
pub fn view(app: &App) -> Element<'_, Message> {
    if app.view.dock_collapsed {
        return column![theme::rule_horizontal(), bar(app)].into();
    }
    let dock = column![theme::rule_horizontal(), bar(app), body(app)];
    stack![dock, resize_handle(app)].into()
}

const HANDLE_HEIGHT: f32 = 8.0;
const HANDLE_LINE: f32 = 2.0;

/// The strip over the dock's top edge that resizes it: a line and a grip while the pointer is
/// on it, and the height while it is dragged.
fn resize_handle(app: &App) -> Element<'_, Message> {
    let dragging = app.view.dock_resize.is_some();
    let color = if dragging || app.view.resize_hover {
        theme::TEXT_MUTED
    } else {
        iced::Color::TRANSPARENT
    };
    let line = container(Space::new())
        .width(Length::Fill)
        .height(HANDLE_LINE)
        .style(theme::zone(color));
    let grip = container(Space::new())
        .width(40)
        .height(HANDLE_HEIGHT - HANDLE_LINE)
        .style(theme::rounded(color, 3.0));
    let handle =
        mouse_area(column![line, container(grip).center_x(Length::Fill)].height(HANDLE_HEIGHT))
            .on_enter(Message::Dock(DockMessage::ResizeHover(true)))
            .on_exit(Message::Dock(DockMessage::ResizeHover(false)))
            .on_press(Message::Dock(DockMessage::ResizeStart))
            .on_double_click(Message::Dock(DockMessage::ResizeReset))
            .interaction(iced::mouse::Interaction::ResizingVertically);
    let mut layer = column![handle].width(Length::Fill);
    if dragging {
        let chip = container(theme::small(format!("{:.0} px", app.dock_height())))
            .padding([2, 8])
            .style(theme::card(theme::RAISED, 6.0));
        layer = layer.push(container(chip).center_x(Length::Fill));
    }
    layer.into()
}

fn bar(app: &App) -> Element<'_, Message> {
    let items = match app.view.dock_tab {
        DockTab::Devices => devices_bar_items(app),
        DockTab::Editor => editor::bar_items(app),
        DockTab::Mixer => mixer::bar_items(app),
    };
    let content = row![
        tabs(app.view.dock_tab),
        Space::new().width(12),
        items,
        Space::new().width(Length::Fill),
        Space::new().width(8),
        collapse_button(app.view.dock_collapsed),
    ]
    .align_y(Alignment::Center);

    container(content)
        .padding([0.0, layout::DOCK_PADDING])
        .width(Length::Fill)
        .height(layout::DOCK_BAR_HEIGHT - 1.0)
        .align_y(Alignment::Center)
        .style(theme::zone(theme::WINDOW))
        .into()
}

/// The chevron points where the dock's edge will go: down to hide it, up to show it.
fn collapse_button(collapsed: bool) -> Element<'static, Message> {
    let icon = if collapsed {
        Icon::ChevronUp
    } else {
        Icon::ChevronDown
    };
    theme::icon_button(
        icon,
        theme::flat_button(false),
        Some(Message::Dock(DockMessage::ToggleCollapsed)),
    )
}

fn tabs(active: DockTab) -> Element<'static, Message> {
    let tab = |name: &'static str, target: DockTab| {
        button(container(theme::label(name)).center(Length::Fill))
            .width(58)
            .height(20)
            .padding(0)
            .style(theme::dock_tab(target == active))
            .on_press(Message::Dock(DockMessage::Tab(target)))
    };
    container(
        row![
            tab("Devices", DockTab::Devices),
            tab("Editor", DockTab::Editor),
            tab("Mixer", DockTab::Mixer),
        ]
        .spacing(0),
    )
    .padding(2)
    .style(theme::rounded(theme::CANVAS, 6.0))
    .into()
}

/// The target picker and what its chain holds, on the left of the Devices bar.
fn devices_bar_items(app: &App) -> Element<'_, Message> {
    let Some(session) = app.session.as_ref() else {
        return Space::new().width(Length::Fill).into();
    };
    let state = session.state();
    let mut items = row![target_picker(app, state)]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill);
    if let Some(target) = app.view.dock_target
        && let Some(chain) = chain_of(state, target)
    {
        let generator = generator_of(state, target).and_then(|id| state.devices.get(&id));
        if let Some(generator) = generator {
            let (count, word) = match &generator.kind {
                DeviceKind::Container(found) => (found.chains.len(), "instrument"),
                DeviceKind::Stock(_) | DeviceKind::External(_) => (1, "generator"),
            };
            items = items.push(count_key(accent_of(state, target), count, word));
        }
        let effects = chain.len() - usize::from(generator.is_some());
        items = items.push(count_key(theme::EFFECT, effects, "effect"));
    }
    items.into()
}

/// A square of the category's color beside how many of it the chain has.
fn count_key<'a>(color: iced::Color, count: usize, word: &str) -> Element<'a, Message> {
    let square = container(Space::new())
        .width(9)
        .height(9)
        .style(theme::rounded(color, 2.0));
    let plural = if count == 1 { "" } else { "s" };
    row![square, theme::label(format!("{count} {word}{plural}"))]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
}

/// The icon of the target and a picker over every track and the master.
fn target_picker<'a>(app: &'a App, state: &'a ProjectState) -> Element<'a, Message> {
    let mut choices: Vec<TargetChoice> = state
        .track_order
        .iter()
        .map(|track| TargetChoice {
            target: DeviceTarget::Track(*track),
            name: state.tracks[track].name.clone(),
        })
        .collect();
    choices.push(TargetChoice {
        target: DeviceTarget::Master,
        name: "Master".to_owned(),
    });
    let current = app
        .view
        .dock_target
        .and_then(|target| choices.iter().find(|choice| choice.target == target))
        .cloned();
    let icon = match current.as_ref().map(|choice| choice.target) {
        Some(DeviceTarget::Track(track)) => Some(track_icon(state, track)),
        Some(DeviceTarget::Master) => Some(Icon::SlidersVertical),
        // The dock does not open a chain yet.
        Some(DeviceTarget::Chain(_)) | None => None,
    };
    let picker = dropdown(choices, current, |choice| {
        Message::Dock(DockMessage::Target(choice.target))
    })
    .placeholder("Choose a track")
    .text_size(theme::LABEL_SIZE)
    .font(theme::SEMIBOLD_FONT);
    row![]
        .extend(icon.map(|icon| Element::from(theme::icon(icon))))
        .push(picker)
        .align_y(Alignment::Center)
        .into()
}

fn body(app: &App) -> Element<'_, Message> {
    let content = match app.view.dock_tab {
        DockTab::Devices => devices_body(app),
        DockTab::Editor => editor::body(app),
        DockTab::Mixer => mixer::body(app),
    };
    container(content)
        .width(Length::Fill)
        .height(app.dock_height())
        .style(theme::zone(theme::CANVAS))
        .into()
}

/// The generator of `target`'s chain. Only an instrument track has one.
pub(crate) fn generator_of(state: &ProjectState, target: DeviceTarget) -> Option<DeviceId> {
    chain_of(state, target)?.iter().copied().find(|id| {
        state
            .devices
            .get(id)
            .is_some_and(|device| device.category() == DeviceCategory::Generator)
    })
}

/// The generator of `target`'s chain when another can take its place. Changing a container
/// for another instrument would delete its chains, so it is refused.
pub(crate) fn replaceable_generator(
    state: &ProjectState,
    target: DeviceTarget,
) -> Option<DeviceId> {
    generator_of(state, target)
        .filter(|id| !matches!(state.devices[id].kind, DeviceKind::Container(_)))
}

fn devices_body(app: &App) -> Element<'_, Message> {
    match chain_cards(app) {
        Some(cards) => cards,
        None => container(theme::label("Select a track to see its devices"))
            .center(Length::Fill)
            .into(),
    }
}

/// The cards of the dock target's chain, then the Add effect card. `None`
/// without a project or a target.
fn chain_cards(app: &App) -> Option<Element<'_, Message>> {
    let state = app.session.as_ref()?.state();
    let target = app.view.dock_target?;
    let chain = chain_of(state, target)?;
    let card_height = layout::card_height(app.dock_height());
    let accent = accent_of(state, target);
    let devices: Vec<&DeviceInstance> = chain
        .iter()
        .filter_map(|id| state.devices.get(id))
        .collect();

    let has_generator = generator_of(state, target).is_some();
    let widths: Vec<f32> = devices.iter().copied().map(card_width).collect();
    let drag = app.view.device_drag.and_then(|drag| {
        let index = devices.iter().position(|device| device.id == drag.device)?;
        Some((index, drag))
    });
    // The gap the dragged card would land in, counted as the gap before that card.
    let first = usize::from(has_generator);
    let landing = drag.and_then(|(dragged, drag)| {
        drag.grab_x?;
        let index = actions::drop_index(&widths, first, dragged, drag.pointer_x);
        Some(if index <= dragged { index } else { index + 1 })
    });
    let over_generator = has_generator
        && drag.is_some_and(|(_, drag)| {
            drag.grab_x.is_some() && drag.pointer_x < layout::DOCK_PADDING + widths[0]
        });

    let lead = if has_generator {
        Space::new().width(layout::DOCK_PADDING).into()
    } else {
        card_gap(layout::DOCK_PADDING, card_height, landing == Some(0))
    };
    let mut cards: Vec<Element<'_, Message>> = vec![lead];
    for (index, device) in devices.iter().copied().enumerate() {
        if index > 0 {
            let marked = landing == Some(index);
            cards.push(card_gap(layout::CARD_GAP, card_height, marked));
        }
        let lift = match drag {
            Some((dragged, drag)) if dragged == index => drag.lift(&widths, index),
            _ => 0.0,
        };
        let dimmed = over_generator && index == 0;
        cards.push(device_card::view(app, state, device, accent, lift, dimmed));
    }
    if !devices.is_empty() {
        let marked = landing == Some(widths.len());
        cards.push(card_gap(layout::CARD_GAP, card_height, marked));
    }
    cards.push(add_card::view(Some(target), card_height));

    let scrollbar = Scrollbar::new().width(6).scroller_width(6).margin(2);
    let padding = iced::Padding {
        left: 0.0,
        ..iced::Padding::new(layout::DOCK_PADDING)
    };
    let panning = app.view.panning_devices;
    let row_of_cards = scrollable(container(row(cards)).padding(padding))
        .id(device_row_id())
        .on_scroll(|viewport| Message::Dock(DockMessage::RowScrolled(viewport.absolute_offset().x)))
        .direction(Direction::Horizontal(scrollbar))
        .style(move |theme, status| {
            let mut style = scrollable::default(theme, status);
            if panning {
                style.horizontal_rail.scroller.background = theme::TEXT_MUTED.into();
            }
            style
        })
        .width(Length::Fill)
        .height(Length::Fill);
    let card_spans = widths.iter().enumerate().map(|(index, width)| {
        let start = actions::card_start(&widths, index);
        (start, start + width)
    });
    let pan = Canvas::new(PanLayer {
        content_width: row_content_width(&widths),
        card_spans: card_spans.collect(),
        scroll: device_row_scroll(app),
    })
    .width(Length::Fill)
    .height(Length::Fill);
    Some(stack![row_of_cards, pan].into())
}

/// The space between two cards, with a rose line down its middle while a dragged card would
/// land there.
fn card_gap<'a>(width: f32, height: f32, marked: bool) -> Element<'a, Message> {
    let line = marked.then(|| {
        container(Space::new())
            .width(LANDING_LINE_WIDTH)
            .height(Length::Fill)
            .style(theme::rounded(theme::EFFECT, 0.0))
    });
    let gap = container(line.map_or_else(|| Element::from(Space::new()), Element::from))
        .center_x(width)
        .height(height);
    gap.into()
}

/// The width of the row: the padding at both ends, every card with the gap after it, and the
/// Add effect card.
fn row_content_width(widths: &[f32]) -> f32 {
    let cards: f32 = widths.iter().map(|width| width + layout::CARD_GAP).sum();
    2.0 * layout::DOCK_PADDING + cards + layout::ADD_CARD_WIDTH
}

/// How far the row of cards is scrolled. The stored offset is stale once the row fits again,
/// because a scrollable only reports while its content overflows.
pub(crate) fn device_row_scroll(app: &App) -> f32 {
    let chain_widths = app.session.as_ref().and_then(|session| {
        let state = session.state();
        let chain = chain_of(state, app.view.dock_target?)?;
        let widths: Vec<f32> = chain
            .iter()
            .filter_map(|id| state.devices.get(id))
            .map(card_width)
            .collect();
        Some(widths)
    });
    let Some(widths) = chain_widths else {
        return 0.0;
    };
    actions::clamped_scroll(
        app.view.row_scroll,
        row_content_width(&widths),
        app.dock_width(),
    )
}

/// The stripe of a device's row in the inspector and the mixer: rose for an effect, the
/// track's color for its generator.
pub(crate) fn slot_edge(
    state: &ProjectState,
    device: &DeviceInstance,
    target: DeviceTarget,
) -> iced::Color {
    match device.category() {
        DeviceCategory::Generator => accent_of(state, target),
        DeviceCategory::Effect => theme::EFFECT,
    }
}

/// The color of a track's generator; the master has no track color.
fn accent_of(state: &ProjectState, target: DeviceTarget) -> iced::Color {
    match target {
        DeviceTarget::Track(track) => track_color(state, track),
        DeviceTarget::Master | DeviceTarget::Chain(_) => theme::PLAY,
    }
}
