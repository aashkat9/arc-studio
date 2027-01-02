//! The dock under the arrange view. The Devices tab shows the device chain of one track, or
//! of the master, as a row of cards. The Editor tab shows the clip of the selected placement.
//! The Mixer tab shows a channel strip for every track and the master.

mod actions;
mod add_card;
mod chain_list;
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
mod insert_handle;
mod instrument_rack;
mod mixer;
mod pan_layer;
mod param_dial;
pub mod piano_roll;
mod plugin_actions;
pub mod plugin_popup;
mod rack_list;
mod row_layout;
mod sidechain_row;
mod split_view;
pub(crate) mod synth_card;

use std::fmt;
use std::path::PathBuf;

use daw_model::{
    ChainId, DeviceCategory, DeviceId, DeviceInstance, DeviceKind, DeviceTarget, LayoutItem,
    PluginFormat, ProjectState, StockDevice, TrackId,
};
use iced::widget::canvas::{self, Canvas, Geometry, Path, Stroke};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{
    self, Space, button, column, container, float, mouse_area, row, scrollable, stack, tooltip,
};
use iced::{Alignment, Element, Length, Point, Rectangle, Renderer, Size, Theme, Vector, mouse};
use insert_handle::InsertHandle;
use pan_layer::{CardSpan, PanLayer};
use row_layout::{Frame, Item};

pub use actions::{DeviceDrag, DockResize};
pub(crate) use actions::{
    can_group, chain_of, selected_device_slot, selected_devices, selected_effects,
};
pub(crate) use actions::{clamped_scroll, scroll_into_view};
pub use drum_card::PadView;
pub use generator_picker::{GeneratorPicker, PickerPurpose};
pub use piano_roll::{PianoRollMessage, PianoRollState};
pub use plugin_popup::{Destination, EffectCategory, PluginPopup};

use crate::app::{App, Message};
use crate::instruments::InstrumentChoice;
use crate::layout;
use crate::theme::{self, Icon};
use crate::track_style::{chain_color, track_color, track_icon};
use crate::widgets::dropdown::dropdown;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DockTab {
    #[default]
    Devices,
    Editor,
    Mixer,
}

/// Where a new device goes: a chain, and the place in it. Without a place, at its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InsertAt {
    pub target: DeviceTarget,
    pub index: Option<usize>,
}

impl From<DeviceTarget> for InsertAt {
    fn from(target: DeviceTarget) -> Self {
        Self {
            target,
            index: None,
        }
    }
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
        at: InsertAt,
        device: StockDevice,
    },
    ToggleBypassSelected,
    OpenPluginBrowser(InsertAt),
    OpenPinList(DeviceId),
    SearchPlugins(String),
    PluginCategoryPicked(Option<EffectCategory>),
    /// `None` for every vendor.
    PluginVendorPicked(Option<String>),
    /// Up or down the effect browser's rows.
    PluginStep(isize),
    /// Enter: adds the highlighted effect.
    ConfirmPlugin,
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
    /// Shows the pop-up that swaps the generator of a chain.
    OpenGeneratorPicker(DeviceTarget),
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
    /// Shows a chain beside its container, and writes for its instrument.
    OpenChain(ChainId),
    /// A press on a chain's strip in the Mixer: its devices, in the Devices tab.
    OpenStrip(ChainId),
    /// Shows the chains of a mixer strip beside it, or folds them behind it.
    ToggleStrip(DeviceTarget),
    /// Shows only a container's list of chains, or its open chain again.
    ToggleFold(DeviceId),
    /// The pointer came onto a chain's row, or left it.
    ChainRowEnter(ChainId),
    ChainRowExit(ChainId),
    /// The pointer came onto a rack's "Collapse" or "Expand", or left it.
    FoldHover(DeviceId, bool),
    /// Where the pointer is in the row of cards, or that it left. It opens the strip of the
    /// frame there, and is where a + opens its menu.
    RowHover(Option<Point>),
    /// Shows an effect container as a signal split, or as a nested rack.
    SetSplitView(DeviceId, bool),
    /// A device's chip in a split view: shows it in the rack view.
    OpenChip(ChainId, DeviceId),
    /// Adds a chain to an effect container, with this device in it or none.
    AddChain(DeviceId, Option<StockDevice>),
    /// "+ Add chain": what the new chain can start with.
    AddChainMenu(DeviceId),
    /// Opens the plugin browser for a new chain's first device.
    NewPluginChain(DeviceId),
    /// A + in the row of cards: what it can add there.
    SlotMenu(InsertAt),
    /// Moves a chain up (-1) or down (1) in its container.
    MoveChain {
        chain: ChainId,
        by: isize,
    },
    RemoveChain(ChainId),
    StopLayering(ChainId),
    /// Shift+click on an effect's header: selects from the selected effect to this one.
    ExtendRange(DeviceId),
    /// Opens a card's menu, at the pointer or else under the card's header.
    CardMenu {
        device: DeviceId,
        at: Option<Point>,
    },
    /// Removes the selected effects.
    DeleteSelected,
    /// Puts the selected effects in a new container.
    GroupSelected,
    /// Adds an empty effect container after the selected effects.
    InsertContainer,
    /// Adds an empty effect container at the end of a chain.
    AddContainer(InsertAt),
    /// Puts the devices of the selected container's only chain in its place.
    UnwrapSelected,
    /// Opens the picker that adds an instrument to a track.
    AddInstrument(TrackId),
    /// Shows an instrument rack as mixer strips, or as a rack of rows.
    SetMixerView(DeviceId, bool),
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
        // A rack has no colored edge beside it.
        DeviceKind::Container(found) if found.category == DeviceCategory::Generator => {
            return layout::CONTAINER_CARD_WIDTH;
        }
        DeviceKind::Container(_) => layout::CONTAINER_CARD_WIDTH,
    };
    match device.category() {
        DeviceCategory::Generator => controls + layout::GENERATOR_EDGE_WIDTH,
        DeviceCategory::Effect => controls,
    }
}

/// Whether an effect container may go into `target`: not inside another one, however deep.
pub(crate) fn takes_container(state: &ProjectState, mut target: DeviceTarget) -> bool {
    while let DeviceTarget::Chain(chain) = target {
        let Some(container) = state.container_of(chain) else {
            break;
        };
        let around = state.devices.get(&container);
        if around.is_some_and(|device| device.category() == DeviceCategory::Effect) {
            return false;
        }
        let Some(owner) = state.chain_owner(container) else {
            break;
        };
        target = owner;
    }
    true
}

impl App {
    /// Whether `device` is an effect container shown open, with a frame around its card and
    /// the chain beside it.
    pub(crate) fn is_framed(&self, device: &DeviceInstance) -> bool {
        matches!(device.kind, DeviceKind::Container(_))
            && device.category() == DeviceCategory::Effect
            && !self.is_split(device)
            && !self.view.folded_containers.contains(&device.id)
            && self.open_chain(device.id).is_some()
    }

    /// The width of the card that shows `device` as it is shown now.
    pub(crate) fn card_width(&self, state: &ProjectState, device: &DeviceInstance) -> f32 {
        // An effect container with no chain open beside it draws its own frame.
        let frame = match device.category() {
            DeviceCategory::Effect if !self.is_framed(device) => 2.0 * layout::EFFECT_PADDING,
            DeviceCategory::Effect | DeviceCategory::Generator => 0.0,
        };
        match &device.kind {
            DeviceKind::Container(found) if self.is_split(device) => {
                split_view::split_card_width(state, found) + frame
            }
            DeviceKind::Container(found) if self.is_mixer(device) => {
                instrument_rack::mixer_width(found)
            }
            DeviceKind::Container(_) => card_width(device) + frame,
            DeviceKind::Stock(_) | DeviceKind::External(_) => card_width(device),
        }
    }
}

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
        if let DeviceTarget::Group(group) = target
            && let Some(found) = state.groups.get(&group)
        {
            let count = found.tracks.len();
            let plural = if count == 1 { "" } else { "s" };
            items = items.push(theme::label(format!("{count} track{plural}")));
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
    let track_choice = |track: TrackId| TargetChoice {
        target: DeviceTarget::Track(track),
        name: state.tracks[&track].name.clone(),
    };
    let mut choices = Vec::new();
    for item in &state.layout {
        match *item {
            LayoutItem::Track(track) => choices.push(track_choice(track)),
            LayoutItem::Group(id) => {
                let group = &state.groups[&id];
                choices.push(TargetChoice {
                    target: DeviceTarget::Group(id),
                    name: group.name.clone(),
                });
                choices.extend(group.tracks.iter().copied().map(track_choice));
            }
        }
    }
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
        Some(DeviceTarget::Group(_)) => Some(Icon::Folder),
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

/// What adds an instrument beside an instrument or instrument container: one of the track's
/// rack. A rack inside a chain takes no more.
pub(crate) fn add_beside(state: &ProjectState, device: DeviceId) -> Option<DockMessage> {
    let track = state.track_of_device(device)?;
    let is_container = matches!(state.devices.get(&device)?.kind, DeviceKind::Container(_));
    let around = match state.chain_owner(device)? {
        DeviceTarget::Chain(chain) => Some(state.container_of(chain)?),
        DeviceTarget::Track(_) | DeviceTarget::Master | DeviceTarget::Group(_) => None,
    };
    let nested = match around {
        Some(_) if is_container => true,
        Some(around) => matches!(state.chain_owner(around)?, DeviceTarget::Chain(_)),
        None => false,
    };
    (!nested).then_some(DockMessage::AddInstrument(track))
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

/// The cards of the dock target's chain and of its open chains, then the Add effect card. `None`
/// without a project or a target.
fn chain_cards(app: &App) -> Option<Element<'_, Message>> {
    let state = app.session.as_ref()?.state();
    let target = app.view.dock_target?;
    let device_row = app.device_row()?;
    let dock_height = app.dock_height();
    let card_height = layout::card_height(dock_height);
    let drag = app.view.device_drag.filter(|drag| drag.grab_x.is_some());
    // The gap the dragged card would land in, and the generator it may not go ahead of.
    let landing = app.drag_landing().and_then(|(owner, index)| {
        let dragged = drag?.device;
        let from = chain_of(state, owner)?.iter().position(|id| *id == dragged);
        let gap = match from {
            Some(from) if index > from => index + 1,
            _ => index,
        };
        Some((owner, gap))
    });
    let over_generator = drag.and_then(|drag| {
        let (owner, _) = app.drag_landing()?;
        let generator = generator_of(state, owner)?;
        let card = device_row.card(generator)?;
        (drag.pointer_x < card.right()).then_some(generator)
    });

    let mut cards: Vec<Element<'_, Message>> = Vec::new();
    for placed in &device_row.items {
        let (top, bottom) = device_row.insets(*placed);
        let height = card_height - top - bottom;
        let element = match placed.item {
            Item::Gap { owner, index } => {
                let handle = InsertHandle {
                    // Effects are not added between cards.
                    at: None,
                    // The lead space of a chain with a generator is never landed in.
                    marked: landing == Some((owner, index)),
                    shown: false,
                    boxed: false,
                };
                insert_handle::view(handle, placed.width, height)
            }
            Item::Card { device, owner, .. } => {
                let found = state.devices.get(&device)?;
                let lift = match drag {
                    Some(drag) if drag.device == device => drag.lift(placed.left),
                    _ => 0.0,
                };
                let dimmed = over_generator == Some(device);
                let accent = accent_of(state, owner);
                device_card::view(app, state, found, height, accent, lift, dimmed)
            }
            Item::InstrumentTab(track) => instrument_tab(state, track, placed.width, height),
            Item::Space => Space::new().width(placed.width).into(),
            Item::Slot(chain) => {
                let target = DeviceTarget::Chain(chain);
                let len = chain_of(state, target).map_or(0, <[DeviceId]>::len);
                let of_instrument = device_row
                    .frames
                    .iter()
                    .any(|frame| frame.chain == chain && frame.head.is_none());
                // A frame with devices has its strip over it instead, and here only the
                // place a dragged card would land after an instrument's last one.
                let handle = InsertHandle {
                    at: (drag.is_none() && len == 0).then_some(target.into()),
                    marked: of_instrument && landing == Some((target, len)),
                    // With no card beside it there is no gap to find, so the + stays.
                    shown: len == 0,
                    boxed: len == 0 && !of_instrument,
                };
                insert_handle::view(handle, placed.width, height)
            }
        };
        // The row keeps room above and below for a card that is its own pink frame.
        let inset = iced::Padding::ZERO
            .top(top + layout::EFFECT_PADDING)
            .bottom(bottom + layout::EFFECT_PADDING);
        cards.push(container(element).padding(inset).into());
    }
    if !device_row.ends_at_rack {
        let add = add_card::view(Some(target), card_height);
        let inset = iced::Padding::ZERO.top(layout::EFFECT_PADDING);
        cards.push(container(add).padding(inset).into());
    }

    let scrollbar = Scrollbar::new().width(6).scroller_width(6).margin(2);
    let edge = layout::DOCK_PADDING - layout::EFFECT_PADDING;
    let padding = iced::Padding {
        left: 0.0,
        ..iced::Padding::new(layout::DOCK_PADDING)
    }
    .top(edge)
    .bottom(edge);
    let panning = app.view.panning_devices;
    let selected = selected_devices(app);
    let mut frames = Vec::new();
    let mut strips = Vec::new();
    let mut headers = Vec::new();
    let mut header_spans = Vec::new();
    for frame in &device_row.frames {
        let card = device_row.card(frame.container)?;
        let (mut top, bottom) = device_row.insets(card);
        // The frame goes around its own header.
        if frame.head.is_some() {
            top -= layout::PANEL_HEADER;
        }
        let mut open = 0.0;
        let slot = device_row
            .items
            .iter()
            .find(|placed| placed.item == Item::Slot(frame.chain));
        if let Some(slot) = slot.filter(|_| frame.filled && drag.is_none()) {
            open = ((slot.width - frame.padding) / (layout::ADD_STRIP_WIDTH - frame.padding))
                .clamp(0.0, 1.0);
            let strip = add_strip(
                frame.chain,
                slot.width,
                card_height - top - bottom,
                open,
                app.view.context_menu.is_none(),
            );
            let at = iced::Padding::ZERO
                .top(layout::DOCK_PADDING + top)
                .left(slot.left);
            strips.push(Element::from(container(strip).padding(at)));
        }
        let Some((card_left, _)) = frame.head else {
            let color = chain_color(state, frame.chain);
            frames.push((*frame, color, color, top, bottom, open));
            continue;
        };
        let outline = if selected.contains(&frame.container) {
            theme::EFFECT
        } else {
            theme::EFFECT_LINE
        };
        frames.push((*frame, outline, theme::EFFECT, top, bottom, open));

        let found = state.devices.get(&frame.container)?;
        let header_top = layout::DOCK_PADDING + top;
        let width = frame.panel_right - card_left;
        let header = device_card::frame_header(app, found, width, layout::PANEL_HEADER, false);
        let lift = match drag {
            Some(drag) if drag.device == frame.container => drag.lift(card.left),
            _ => 0.0,
        };
        let header = float(header).translate(move |_, _| Vector::new(lift, 0.0));
        let placed = iced::Padding::ZERO.top(header_top).left(card_left);
        headers.push(Element::from(container(header).padding(placed)));
        header_spans.push(CardSpan {
            device: frame.container,
            left: card_left,
            right: frame.panel_right,
            top: header_top,
            bottom: header_top + layout::PANEL_HEADER,
            body_takes_right_click: false,
        });
    }
    let frames = Canvas::new(Frames {
        frames,
        card_height,
    })
    .width(device_row.width())
    .height(dock_height);
    // The frames are drawn behind the cards, reaching into the padding around them.
    let content = stack![frames, container(row(cards)).padding(padding)]
        .extend(strips)
        .extend(headers);
    // Inside the scrollable, so that the pointer is a place in the row.
    let content = mouse_area(content)
        .on_move(|point| Message::Dock(DockMessage::RowHover(Some(point))))
        .on_exit(Message::Dock(DockMessage::RowHover(None)));
    let row_of_cards = scrollable(content)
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
    let card_spans = device_row.cards().map(|(device, placed)| {
        let (top, bottom) = device_row.insets(placed);
        CardSpan {
            device,
            left: placed.left,
            right: placed.right(),
            top: layout::DOCK_PADDING + top,
            bottom: layout::DOCK_PADDING + card_height - bottom,
            // A drum pad is cleared by a right-click.
            body_takes_right_click: matches!(
                state.devices.get(&device).map(|device| &device.kind),
                Some(DeviceKind::Stock(StockDevice::DrumKit(_)))
            ),
        }
    });
    let pan = Canvas::new(PanLayer {
        content_width: device_row.width(),
        // A frame's header is first, as it lies over the cards under it.
        card_spans: header_spans.into_iter().chain(card_spans).collect(),
        scroll: device_row_scroll(app),
    })
    .width(Length::Fill)
    .height(Length::Fill);
    // The cursor of a drag. The card's own handle shows none meanwhile: a lifted card that
    // did would keep the pointer from the rows under it.
    let mut cursor = mouse_area(stack![row_of_cards, pan]);
    if app.view.device_drag.is_some() {
        cursor = cursor.interaction(iced::mouse::Interaction::Grabbing);
    }
    Some(cursor.into())
}

/// The right edge of a frame, which opens into a strip with a + while the pointer is in the
/// frame. A click asks which effect to add.
fn add_strip<'a>(
    chain: ChainId,
    width: f32,
    height: f32,
    open: f32,
    hinted: bool,
) -> Element<'a, Message> {
    let plus = (open > 0.0).then(|| thick_plus(theme::TEXT.scale_alpha(open)));
    let plus = container(plus).center_x(width);
    let target = DeviceTarget::Chain(chain);
    let area = mouse_area(container(plus.center_y(height)).clip(true))
        .on_press(Message::Dock(DockMessage::SlotMenu(target.into())))
        .interaction(iced::mouse::Interaction::Pointer);
    // The menu a click opens would be under the hint.
    let hint: Element<'a, Message> = if hinted {
        container(theme::small("Add effects"))
            .padding(6)
            .style(theme::card(theme::RAISED, 6.0))
            .into()
    } else {
        Space::new().into()
    };
    tooltip(area, hint, tooltip::Position::Top).into()
}

/// The strip's +, heavier than the icon font's.
fn thick_plus<'a>(color: iced::Color) -> Element<'a, Message> {
    let bar = |width, height| {
        let line = container(Space::new())
            .width(width)
            .height(height)
            .style(theme::rounded(color, PLUS_WEIGHT / 2.0));
        container(line).center(PLUS_SIZE)
    };
    iced::widget::stack![bar(PLUS_SIZE, PLUS_WEIGHT), bar(PLUS_WEIGHT, PLUS_SIZE)].into()
}

const PLUS_SIZE: f32 = 14.0;
const PLUS_WEIGHT: f32 = 2.5;

/// "+ Instrument", beside a track's only instrument.
fn instrument_tab<'a>(
    state: &ProjectState,
    track: TrackId,
    width: f32,
    height: f32,
) -> Element<'a, Message> {
    let label = column![
        theme::body("+").color(track_color(state, track)),
        theme::small("Instrument").color(theme::TEXT),
    ]
    .align_x(Alignment::Center);
    let tab = iced::widget::button(container(label).center(Length::Fill))
        .width(width - 6.0)
        .height(38)
        .padding(0)
        .style(theme::outlined_button(theme::CANVAS))
        .on_press(Message::Dock(DockMessage::AddInstrument(track)));
    container(tab)
        .width(width)
        .height(height)
        .align_y(Alignment::Center)
        .into()
}

/// How much darker than its color an "Add effects" strip is filled.
const STRIP_SHADE: f32 = 0.23;

/// `color` darker by the same step in each channel, which keeps it saturated.
fn deepen(color: iced::Color) -> iced::Color {
    let channel = |value: f32| (value - STRIP_SHADE).max(0.0);
    iced::Color::from_rgb(channel(color.r), channel(color.g), channel(color.b))
}

/// The frames around the open chains.
struct Frames {
    /// Each with its outline and fill colors, how far it sits in from the top and bottom of
    /// the cards, and how far its "Add effects" strip is open.
    frames: Vec<(Frame, iced::Color, iced::Color, f32, f32, f32)>,
    card_height: f32,
}

impl canvas::Program<Message> for Frames {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut canvas = canvas::Frame::new(renderer, bounds.size());
        for &(frame, line, color, top, bottom, open) in &self.frames {
            let height = self.card_height - top - bottom;
            let left = frame
                .head
                .map_or(frame.left, |(card_left, _)| card_left - frame.padding);
            let outline = Path::rounded_rectangle(
                Point::new(left + 0.5, layout::DOCK_PADDING + top - frame.padding + 0.5),
                Size::new(frame.right - left - 1.0, height + 2.0 * frame.padding - 1.0),
                (layout::CARD_RADIUS + frame.padding).into(),
            );
            // A tint at rest, and a solid shade of the color with the strip open.
            let shade = |channel: f32, solid: f32| channel + (solid - channel) * open;
            let solid = deepen(color);
            let fill = iced::Color::from_rgba(
                shade(color.r, solid.r),
                shade(color.g, solid.g),
                shade(color.b, solid.b),
                shade(0.1, 1.0),
            );
            canvas.fill(&outline, fill);
            canvas.stroke(&outline, Stroke::default().with_width(1.0).with_color(line));
            // An effect container's dark panel, with a line beside its list of chains.
            if let Some((card_left, card_right)) = frame.head {
                let panel_top = layout::DOCK_PADDING + top;
                let panel = Path::rounded_rectangle(
                    Point::new(card_left, panel_top),
                    Size::new(frame.panel_right - card_left, height),
                    layout::CARD_RADIUS.into(),
                );
                canvas.fill(&panel, theme::CANVAS);
                let divider = Path::rectangle(
                    Point::new(card_right, panel_top + layout::PANEL_HEADER),
                    Size::new(1.0, height - layout::PANEL_HEADER),
                );
                canvas.fill(&divider, theme::LINE);
            }
        }
        vec![canvas.into_geometry()]
    }
}

/// The space between two cards, with a rose line down its middle while a dragged card would
/// land there.
/// How far the row of cards is scrolled. The stored offset is stale once the row fits again,
/// because a scrollable only reports while its content overflows.
pub(crate) fn device_row_scroll(app: &App) -> f32 {
    let Some(row) = app.device_row() else {
        return 0.0;
    };
    actions::clamped_scroll(app.view.row_scroll, row.width(), app.dock_width())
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
        DeviceTarget::Master => theme::PLAY,
        DeviceTarget::Group(_) => theme::TEXT_MUTED,
        DeviceTarget::Chain(chain) => chain_color(state, chain),
    }
}
