//! The shell of a device's card: a header over the device's own controls. A generator's wears
//! its track's color, which also runs down its left edge, with a button to change it. An effect's is rose,
//! with a remove button, and is dragged by its header.

use daw_model::{
    DeviceCategory, DeviceInstance, DeviceKind, EditCommand, ProjectState, StockDevice,
};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{
    Row, Space, button, center, column, container, float, mouse_area, row, scrollable, stack,
    text_input, tooltip,
};
use iced::{Alignment, Color, Element, Length, Renderer, Shadow, Theme, Vector, mouse};

use crate::app::{App, Message, MeterKey};
use crate::layout;
use crate::theme::{self, Icon};
use crate::widgets::meter::level_meter;

use super::external_card::clipped;
use super::{
    DockMessage, card_width, container_card, drum_card, eq_card, external_card, gain_card,
    instrument_rack, rename_device_id, selected_devices, split_view, stack_card, synth_card,
};

/// Around a button in the header, the same on all four sides.
pub(super) const HEADER_MARGIN: f32 =
    (layout::CARD_HEADER_HEIGHT - layout::CARD_ICON_BUTTON_SIZE) / 2.0;
/// The shade over the generator while an effect is dragged onto it.
const DIM_ALPHA: f32 = 0.7;
const SHADOW_ALPHA: f32 = 0.45;
const POWER_DOT: f32 = 7.0;
const POWER_WELL: f32 = 17.0;
/// The rose line along the top of an effect's card.
const EFFECT_EDGE: f32 = 3.0;
/// How much of the track color is left in a switched-off generator's header.
const OFF_TINT: f32 = 0.36;
/// How far the Change button is darkened from the header, so its light icon reads on every
/// track color.
const CHANGE_SHADE: f32 = 0.6;
const CONTAINER_METER_WIDTH: f32 = 44.0;

pub fn view<'a>(
    app: &'a App,
    state: &'a ProjectState,
    device: &'a DeviceInstance,
    full_height: f32,
    accent: Color,
    lift: f32,
    dimmed: bool,
) -> Element<'a, Message> {
    // A folded container is a stack: its own card, shorter by the cards peeking above it.
    let stacked = match &device.kind {
        DeviceKind::Container(found) if app.view.folded_containers.contains(&device.id) => {
            Some(found)
        }
        _ => None,
    };
    let height = full_height - stacked.map_or(0.0, stack_card::depth);
    // A container of instruments, which is drawn outlined.
    let rack = match &device.kind {
        DeviceKind::Container(found) if found.category == DeviceCategory::Generator => Some(found),
        _ => None,
    };
    let mixer = app.is_mixer(device);
    // An open effect container's header and outline are its frame's.
    let framed = app.is_framed(device);
    // The header and footer stay while the controls between them scroll in a short dock.
    let room = height - layout::CARD_HEADER_HEIGHT;
    let body_height = match &device.kind {
        DeviceKind::Stock(StockDevice::Gain(_)) => room.max(gain_card::BODY_HEIGHT),
        DeviceKind::Stock(_) => room.max(layout::MIN_CARD_BODY_HEIGHT),
        // As tall as what it shows, so there is no empty space to scroll through.
        DeviceKind::External(_) | DeviceKind::Container(_) => room,
    };
    // Mixer strips take the card's height, as stock controls do.
    let strip_height = room.max(layout::MIN_CARD_BODY_HEIGHT);
    let controls = match &device.kind {
        DeviceKind::Stock(stock) => match stock {
            StockDevice::Gain(params) => gain_card::body(device, params),
            StockDevice::ParametricEq(params) => {
                eq_card::body(app, device, params, state.project_sample_rate)
            }
            StockDevice::Synth(_) => synth_card::body(device.id, stock, accent, body_height),
            StockDevice::DrumKit(kit) => drum_card::body(app, device.id, kit, accent),
        },
        DeviceKind::External(external) => {
            let color = match external.category {
                DeviceCategory::Generator => accent,
                DeviceCategory::Effect => theme::EFFECT,
            };
            external_card::body(app, device, external, color)
        }
        DeviceKind::Container(found) if stacked.is_some() => {
            let count = found.chains.len();
            let summary = match found.category {
                DeviceCategory::Generator => {
                    format!("{count} layer{}", if count == 1 { "" } else { "s" })
                }
                DeviceCategory::Effect => {
                    let effects: usize = found
                        .chains
                        .iter()
                        .filter_map(|id| state.chains.get(id))
                        .map(|chain| chain.devices.len())
                        .sum();
                    format!(
                        "{count} chain{} \u{b7} {effects} effect{}",
                        if count == 1 { "" } else { "s" },
                        if effects == 1 { "" } else { "s" },
                    )
                }
            };
            theme::label(summary).into()
        }
        DeviceKind::Container(found) if app.is_split(device) => {
            split_view::body(app, state, device.id, found)
        }
        DeviceKind::Container(found) if mixer => {
            instrument_rack::strips(app, state, device.id, found, accent)
        }
        DeviceKind::Container(found) if rack.is_some() => {
            instrument_rack::rows(app, state, device.id, found)
        }
        DeviceKind::Container(found) => container_card::body(app, state, device.id, found),
    };
    let (scrolled_height, footer) = match &device.kind {
        DeviceKind::Stock(_) => (Length::Fixed(body_height), None),
        DeviceKind::Container(_) if mixer => (Length::Fixed(strip_height), None),
        DeviceKind::Container(_) => (
            Length::Shrink,
            // An effect container's "+ Chain" is under its rows or its boxes.
            rack.filter(|_| stacked.is_none())
                .map(|_| instrument_rack::footer(state, device.id, accent)),
        ),
        DeviceKind::External(_) => (Length::Shrink, Some(external_card::footer(device.id))),
    };
    // An open chain's row lines up with the top of the well and runs into it.
    let inset = if framed {
        iced::Padding::ZERO.left(2.0).bottom(layout::CARD_PADDING)
    } else {
        iced::Padding::new(layout::CARD_PADDING)
    };
    let controls = container(controls)
        .padding(inset)
        .width(Length::Fill)
        .height(scrolled_height);
    let thin = Scrollbar::new().width(4).scroller_width(4).margin(1);
    let controls = scrollable(controls)
        .direction(Direction::Vertical(thin))
        .width(Length::Fill)
        .height(Length::Fill);
    let mut controls = column![controls];
    if let Some(footer) = footer {
        let inset = iced::Padding::new(layout::CARD_PADDING).top(0.0);
        controls = controls.push(container(footer).padding(inset));
    }
    let width = match stacked {
        Some(_) => card_width(device),
        None => app.card_width(state, device),
    };
    let mut radius = iced::border::Radius::from(layout::CARD_RADIUS);
    let (content, fill) = match device.category() {
        DeviceCategory::Generator if rack.is_some() => {
            let header = rack_header(app, device, accent);
            let content: Element<'a, Message> = column![header, controls].into();
            (content, theme::CANVAS)
        }
        // The card is the header's color, and the dark body sits on it, in from the left.
        DeviceCategory::Generator => {
            // Rounded more than the body over it, or its color shows around that corner.
            radius.bottom_right += 2.0;
            // Square where the body runs off the header and the edge, so no color shows
            // behind a rounded corner there.
            let corners = iced::border::Radius {
                top_left: layout::CARD_RADIUS,
                top_right: 0.0,
                bottom_right: layout::CARD_RADIUS,
                bottom_left: 0.0,
            };
            let body = container(controls).style(theme::rounded(theme::PANEL, corners));
            let edge = Space::new().width(layout::GENERATOR_EDGE_WIDTH);
            let content = column![
                generator_header(app, state, device, accent),
                row![edge, body],
            ];
            (content.into(), generator_colors(device, accent).0)
        }
        DeviceCategory::Effect if framed => (controls.into(), Color::TRANSPARENT),
        DeviceCategory::Effect => (effect_content(app, device, controls.into()), theme::PANEL),
    };
    let card = container::<Message, Theme, Renderer>(content)
        .width(width)
        .height(height)
        .style(move |theme| {
            let mut style = theme::rounded(fill, radius)(theme);
            if rack.is_some() {
                style.border.color = accent;
                style.border.width = 1.0;
            }
            style
        });

    // Pressing anywhere that is not a control selects the card.
    let card = mouse_area(card).on_press(Message::Dock(DockMessage::SelectDevice(device.id)));
    let mut layers = stack![card];
    if !framed && selected_devices(app).contains(&device.id) {
        let outline = container(Space::new())
            .width(width)
            .height(height)
            .style(theme::outline(layout::CARD_RADIUS));
        layers = layers.push(outline);
    }
    if dimmed {
        let message = theme::body("The generator always comes first");
        let shade = container(message)
            .center_x(width)
            .center_y(height)
            .style(theme::rounded(
                Color {
                    a: DIM_ALPHA,
                    ..theme::CANVAS
                },
                layout::CARD_RADIUS,
            ));
        layers = layers.push(shade);
    }
    let layers: Element<'a, Message> = match stacked {
        Some(found) => {
            let color = match found.category {
                DeviceCategory::Generator => accent,
                DeviceCategory::Effect => theme::EFFECT_LINE,
            };
            let entries = stack_card::entries(state, found);
            stack_card::view(entries, layers.into(), width, height, color)
        }
        None => layers.into(),
    };
    // Every card floats, at rest with no offset, so lifting one rebuilds nothing.
    float(layers)
        .translate(move |_, _| Vector::new(lift, 0.0))
        .style(move |_| float::Style {
            shadow: lift_shadow(lift),
            shadow_border_radius: layout::CARD_RADIUS.into(),
        })
        .into()
}

/// A float paints its shadow even at rest, which would blacken every card that is not lifted.
fn lift_shadow(lift: f32) -> Shadow {
    if lift == 0.0 {
        return Shadow::default();
    }
    Shadow {
        // A float also fills its bounds with this color, which the software renderer shows
        // over the card when it is opaque.
        color: Color {
            a: SHADOW_ALPHA,
            ..Color::BLACK
        },
        offset: Vector::new(0.0, 8.0),
        blur_radius: 24.0,
    }
}

fn power_button<'a>(device: &DeviceInstance, well: Color) -> Element<'a, Message> {
    let dot_color = if device.bypassed {
        theme::LINE
    } else {
        theme::PLAY
    };
    let dot = container(Space::new())
        .width(POWER_DOT)
        .height(POWER_DOT)
        .style(theme::rounded(dot_color, POWER_DOT / 2.0));
    let well = container(center(dot))
        .width(POWER_WELL)
        .height(POWER_WELL)
        .style(theme::rounded(well, POWER_WELL / 2.0));
    button(center(well))
        .width(layout::CARD_ICON_BUTTON_SIZE)
        .height(layout::CARD_ICON_BUTTON_SIZE)
        .padding(0)
        .style(theme::flat_button(false))
        .on_press(Message::Edit(EditCommand::DeviceSetBypass {
            device: device.id,
            bypassed: !device.bypassed,
        }))
        .into()
}

pub(crate) fn mix(color: Color, base: Color, share: f32) -> Color {
    let channel = |top: f32, bottom: f32| top * share + bottom * (1.0 - share);
    Color::from_rgb(
        channel(color.r, base.r),
        channel(color.g, base.g),
        channel(color.b, base.b),
    )
}

/// The generator's header color, faded while it is off, and the ink on it.
fn generator_colors(device: &DeviceInstance, accent: Color) -> (Color, Color) {
    if device.bypassed {
        (mix(accent, theme::PANEL, OFF_TINT), theme::TEXT)
    } else {
        (accent, theme::TEXT_ON_COLOR)
    }
}

fn generator_header<'a>(
    app: &'a App,
    state: &'a ProjectState,
    device: &'a DeviceInstance,
    accent: Color,
) -> Element<'a, Message> {
    let (background, ink) = generator_colors(device, accent);
    let tag = container(theme::small("Generator").color(ink))
        .padding([1, 7])
        .style(theme::rounded(
            mix(theme::TEXT_ON_COLOR, background, 0.18),
            8.0,
        ));
    // Only an instrument on a track, however deep, can be changed.
    let owner = state
        .chain_owner(device.id)
        .filter(|_| state.track_of_device(device.id).is_some());
    let change = theme::card_icon_button(
        Icon::ArrowLeftRight,
        theme::filled_button(mix(theme::TEXT_ON_COLOR, background, CHANGE_SHADE)),
        owner.map(|owner| Message::Dock(DockMessage::OpenGeneratorPicker(owner))),
    );
    let change = tooltip(
        change,
        container(theme::small("Change instrument"))
            .padding(6)
            .style(theme::card(theme::RAISED, 6.0)),
        // The picker opens above the button.
        tooltip::Position::Bottom,
    );
    let content = row![
        power_button(device, theme::TEXT_ON_COLOR),
        theme::icon(Icon::Piano).color(ink),
        name(app, device, ink, None),
        tag,
        change,
    ];
    generator_bar(content, background)
}

/// The header of an instrument rack: no fill, its words in the track's color.
fn rack_header<'a>(
    app: &'a App,
    device: &'a DeviceInstance,
    accent: Color,
) -> Element<'a, Message> {
    let content = row![
        power_button(device, theme::CANVAS),
        fold_button(app, device, accent),
        name(app, device, accent, None),
        container_meter(app, device),
        menu_button(device, theme::TEXT),
    ];
    generator_bar(content, theme::CANVAS)
}

/// The header of a generator's card around `content`.
fn generator_bar(content: Row<'_, Message>, background: Color) -> Element<'_, Message> {
    let content = content
        .spacing(HEADER_MARGIN * 2.0)
        .align_y(Alignment::Center);
    container(content)
        .padding(HEADER_MARGIN)
        .width(Length::Fill)
        .height(layout::CARD_HEADER_HEIGHT)
        .style(theme::rounded_top(background, layout::CARD_RADIUS))
        .into()
}

/// Opens the card's menu, which holds what a container can do.
fn menu_button<'a>(device: &DeviceInstance, ink: Color) -> Element<'a, Message> {
    button(center(theme::label("\u{22ef}").color(ink)))
        .width(layout::CARD_ICON_BUTTON_SIZE)
        .height(layout::CARD_ICON_BUTTON_SIZE)
        .padding(0)
        .style(theme::flat_button(false))
        .on_press(Message::Dock(DockMessage::CardMenu {
            device: device.id,
            at: None,
        }))
        .into()
}

/// Shows only a container's list of chains, or its open chain again.
fn fold_button<'a>(app: &App, device: &DeviceInstance, ink: Color) -> Element<'a, Message> {
    let glyph = if app.view.folded_containers.contains(&device.id) {
        "\u{bb}"
    } else {
        "\u{ab}"
    };
    button(center(theme::label(glyph).color(ink)))
        .width(layout::CARD_ICON_BUTTON_SIZE)
        .height(layout::CARD_ICON_BUTTON_SIZE)
        .padding(0)
        .style(theme::flat_button(false))
        .on_press(Message::Dock(DockMessage::ToggleFold(device.id)))
        .into()
}

/// The level of what a container's chains add up to.
fn container_meter<'a>(app: &App, device: &DeviceInstance) -> Element<'a, Message> {
    let key = MeterKey::Container(device.id);
    let levels = app.meters.get(&key).copied().unwrap_or_default();
    let meter = container(level_meter(levels, CONTAINER_METER_WIDTH));
    meter.padding([0.0, HEADER_MARGIN]).into()
}

fn effect_content<'a>(
    app: &'a App,
    device: &'a DeviceInstance,
    controls: Element<'a, Message>,
) -> Element<'a, Message> {
    let id = device.id;
    let (background, edge) = if device.bypassed {
        (theme::RAISED, theme::EFFECT_LINE)
    } else {
        (theme::EFFECT_HEADER, theme::EFFECT)
    };
    let reorder = Message::Dock(DockMessage::ReorderStart(id));
    let remove = theme::card_icon_button(
        Icon::X,
        theme::flat_button(false),
        Some(Message::Edit(EditCommand::DeviceRemove { device: id })),
    );
    let is_container = matches!(device.kind, DeviceKind::Container(_));
    let icon = if is_container {
        Icon::Boxes
    } else {
        Icon::SlidersVertical
    };
    let meter = is_container.then(|| container_meter(app, device));
    let fold = is_container.then(|| fold_button(app, device, theme::TEXT));
    let menu = is_container.then(|| menu_button(device, theme::TEXT));
    let content = row![
        power_button(device, background),
        theme::icon(icon).color(theme::EFFECT),
        name(app, device, theme::TEXT, Some(reorder.clone())),
    ]
    .extend(meter)
    .extend(fold)
    .extend(menu)
    .push(remove)
    .spacing(HEADER_MARGIN)
    .align_y(Alignment::Center);
    let header = container(content)
        .padding([0.0, HEADER_MARGIN])
        .width(Length::Fill)
        .height(layout::CARD_HEADER_HEIGHT - EFFECT_EDGE)
        .align_y(Alignment::Center)
        .style(theme::rounded_top(
            background,
            layout::CARD_RADIUS - EFFECT_EDGE,
        ));
    let header = container(header)
        .padding(iced::Padding {
            top: EFFECT_EDGE,
            ..iced::Padding::ZERO
        })
        .style(theme::rounded_top(edge, layout::CARD_RADIUS));
    // The whole header is the handle; its buttons take their own presses first.
    let mut header = mouse_area(header).on_press(reorder);
    // No cursor of its own during a drag: see the row of cards.
    if app.view.device_drag.is_none() {
        header = header.interaction(mouse::Interaction::Grab);
    }
    column![header, controls].into()
}

/// The header across an open effect container's frame. It is the container's drag handle.
pub(super) fn frame_header<'a>(
    app: &'a App,
    device: &'a DeviceInstance,
    width: f32,
    height: f32,
) -> Element<'a, Message> {
    let reorder = Message::Dock(DockMessage::ReorderStart(device.id));
    let content = row![
        power_button(device, theme::CANVAS),
        fold_button(app, device, theme::TEXT),
        name(app, device, theme::TEXT, Some(reorder.clone())),
        container_meter(app, device),
        menu_button(device, theme::TEXT),
    ]
    .spacing(HEADER_MARGIN)
    .align_y(Alignment::Center);
    let header = container(content)
        .padding([0.0, HEADER_MARGIN])
        .width(width)
        .height(height)
        .align_y(Alignment::Center);
    let mut header = mouse_area(header).on_press(reorder);
    if app.view.device_drag.is_none() {
        header = header.interaction(mouse::Interaction::Grab);
    }
    header.into()
}

/// The device's name; a double-click swaps it for a text field.
fn name<'a>(
    app: &'a App,
    device: &'a DeviceInstance,
    ink: Color,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    if let Some((renaming, text)) = &app.view.renaming_device
        && *renaming == device.id
    {
        return text_input("Device name", text)
            .id(rename_device_id())
            .on_input(|text| Message::Dock(DockMessage::RenameChanged(text)))
            .on_submit(Message::Dock(DockMessage::RenameCommit))
            .size(theme::BODY_SIZE)
            .padding([0, 2])
            .width(Length::Fill)
            .into();
    }
    // It takes the room left, so a long name never pushes the buttons off the card.
    let mut area = mouse_area(clipped(theme::body(breadcrumb(app, device)).color(ink)))
        .on_double_click(Message::Dock(DockMessage::RenameStart(device.id)));
    // A double-click keeps the press from the header, so a drag by the name is passed on.
    if let Some(on_press) = on_press {
        area = area.on_press(on_press);
        if app.view.device_drag.is_none() {
            area = area.interaction(mouse::Interaction::Grab);
        }
    }
    area.into()
}

/// The device's name, and for an open effect container the chain shown beside it, or for a
/// rack how many instruments it holds.
fn breadcrumb(app: &App, device: &DeviceInstance) -> String {
    if let DeviceKind::Container(found) = &device.kind
        && found.category == DeviceCategory::Generator
    {
        return format!("{} \u{b7} {}", device.name, found.chains.len());
    }
    let chain = (matches!(device.kind, DeviceKind::Container(_))
        && device.category() == DeviceCategory::Effect
        && !app.view.folded_containers.contains(&device.id)
        && !app.is_split(device))
    .then(|| app.open_chain(device.id))
    .flatten()
    .and_then(|chain| {
        let state = app.session.as_ref()?.state();
        state.chains.get(&chain)
    });
    match chain {
        Some(chain) => format!("{} \u{203a} {}", device.name, chain.name),
        None => device.name.clone(),
    }
}

/// A toggle that fills the width it is given: raised while on, flat while off.
pub fn toggle<'a>(label: &'static str, on: bool, on_press: Message) -> Element<'a, Message> {
    button(container(theme::body(label)).center(Length::Fill))
        .width(Length::Fill)
        .height(layout::CARD_BUTTON_HEIGHT)
        .padding(0)
        .style(theme::flat_button(on))
        .on_press(on_press)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lifted_card_casts_a_shadow() {
        assert_eq!(lift_shadow(0.0).color.a, 0.0);
        assert!(lift_shadow(-40.0).color.a > 0.0);
    }
}
