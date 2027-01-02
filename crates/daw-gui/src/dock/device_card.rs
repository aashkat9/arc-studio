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
use iced::{
    Alignment, Background, Border, Color, Element, Length, Radians, Renderer, Shadow, Theme,
    Vector, gradient, mouse,
};

use crate::app::{App, Message, MeterKey};
use crate::layout;
use crate::removal::Removal;
use crate::theme::{self, Icon};
use crate::widgets::meter::level_meter;

use super::external_card::clipped;
use super::{
    DockMessage, chain_list, drum_card, eq_card, external_card, gain_card, instrument_rack,
    rack_list, rename_device_id, selected_devices, split_view, synth_card,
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
/// Each of the three dots of an effect container's menu button, and the space between them.
const MENU_DOT: f32 = 3.5;
const MENU_DOT_GAP: f32 = 2.0;
/// The fade at the bottom of a collapsed list that scrolls.
const LIST_FADE: f32 = 18.0;

pub fn view<'a>(
    app: &'a App,
    state: &'a ProjectState,
    device: &'a DeviceInstance,
    full_height: f32,
    accent: Color,
    lift: f32,
    dimmed: bool,
) -> Element<'a, Message> {
    let folded = app.view.folded_containers.contains(&device.id);
    // A container of instruments, which sits on the dock's own dark.
    let rack = match &device.kind {
        DeviceKind::Container(found) if found.category == DeviceCategory::Generator => Some(found),
        _ => None,
    };
    let mixer = app.is_mixer(device);
    // An open effect container's header and outline are its frame's. One with no chain open
    // beside it draws its own, and is taller than a card by that frame.
    let framed = app.is_framed(device);
    let effects = match &device.kind {
        DeviceKind::Container(found) if found.category == DeviceCategory::Effect => Some(found),
        _ => None,
    };
    let panelled = effects.is_some() && !framed;
    let height = full_height;
    // The header and footer stay while the controls between them scroll in a short dock.
    let room = height - layout::CARD_HEADER_HEIGHT;
    let body_height = match &device.kind {
        DeviceKind::Stock(StockDevice::Gain(_)) => room.max(gain_card::BODY_HEIGHT),
        DeviceKind::Stock(_) => room.max(layout::MIN_CARD_BODY_HEIGHT),
        // As tall as what it shows, so there is no empty space to scroll through.
        DeviceKind::External(_) | DeviceKind::Container(_) => room,
    };
    // Mixer strips take the card's height, as stock controls do, less what is under them.
    let under_strips = layout::FOLD_LINK_HEIGHT + layout::RACK_PADDING;
    let strip_height = (room - under_strips).max(layout::MIN_STRIP_HEIGHT);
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
        DeviceKind::Container(found) if rack.is_some() && folded => {
            rack_list::rows(app, state, device.id, found)
        }
        DeviceKind::Container(found) if app.is_split(device) => {
            split_view::body(app, state, device.id, found)
        }
        DeviceKind::Container(found) if mixer => {
            instrument_rack::strips(app, state, device.id, found, accent)
        }
        DeviceKind::Container(found) if folded => chain_list::rows(app, state, device.id, found),
        DeviceKind::Container(found) => instrument_rack::rows(app, state, device.id, found),
    };
    let (scrolled_height, footer) = match &device.kind {
        DeviceKind::Stock(_) => (Length::Fixed(body_height), None),
        DeviceKind::Container(_) if mixer => (
            Length::Fixed(strip_height),
            Some(instrument_rack::footer(app, state, device.id, accent)),
        ),
        DeviceKind::Container(_) => {
            let color = if rack.is_some() {
                accent
            } else {
                theme::EFFECT
            };
            let footer = instrument_rack::footer(app, state, device.id, color);
            (Length::Shrink, Some(footer))
        }
        DeviceKind::External(external) => {
            let color = match external.category {
                DeviceCategory::Generator => accent,
                DeviceCategory::Effect => theme::EFFECT,
            };
            let footer = external_card::footer(app, device.id, external, color);
            (Length::Shrink, Some(footer))
        }
    };
    // A list of chains has the same room around it in a rack and in an effect container.
    let listed = rack.is_some() || (effects.is_some() && !app.is_split(device));
    let padding = if listed {
        layout::RACK_PADDING
    } else {
        layout::CARD_PADDING
    };
    // A plugin's card sets its own room above and under, to fit two rows of knobs.
    let plugin = matches!(device.kind, DeviceKind::External(_));
    let mut inset = iced::Padding::new(padding);
    if plugin {
        inset = inset.top(external_card::TOP).bottom(0.0);
    }
    let controls = container(controls)
        .padding(inset)
        .width(Length::Fill)
        .height(scrolled_height);
    let thin = Scrollbar::new().width(4).scroller_width(4).margin(1);
    let controls = scrollable(controls)
        .direction(Direction::Vertical(thin))
        .width(Length::Fill)
        .height(Length::Fill);
    // A long collapsed list fades out above the footer.
    let controls: Element<'a, Message> = if effects.is_some() && folded {
        stack![controls, bottom_fade()].into()
    } else {
        controls.into()
    };
    let mut controls = column![controls];
    if let Some(footer) = footer {
        let mut inset = iced::Padding::new(padding).top(0.0);
        if plugin {
            inset = inset.bottom(external_card::BOTTOM);
        }
        // A split view is wide, and its footer stays as wide as a list's.
        let width = if effects.is_some() {
            Length::Fixed(layout::CONTAINER_CARD_WIDTH)
        } else {
            Length::Fill
        };
        controls = controls.push(container(footer).padding(inset).width(width));
    }
    let width = app.card_width(state, device);
    let selected = selected_devices(app).contains(&device.id);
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
        DeviceCategory::Effect if panelled => (
            effect_panel(app, device, controls.into(), folded, selected),
            Color::TRANSPARENT,
        ),
        DeviceCategory::Effect => (effect_content(app, device, controls.into()), theme::PANEL),
    };
    let card = container::<Message, Theme, Renderer>(content)
        .width(width)
        .height(height)
        .style(theme::rounded(fill, radius));

    // Pressing anywhere that is not a control selects the card.
    let card = mouse_area(card).on_press(Message::Dock(DockMessage::SelectDevice(device.id)));
    let mut layers = stack![card];
    if effects.is_none() && selected {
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
    // Every card floats, at rest with no offset, so lifting one rebuilds nothing.
    float(Element::from(layers))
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

/// Opens the card's menu, which holds what a container can do. An effect container's three
/// dots are drawn, as the font's are too faint beside its name.
fn menu_button<'a>(device: &DeviceInstance, ink: Color) -> Element<'a, Message> {
    let glyph: Element<'a, Message> = match device.category() {
        DeviceCategory::Effect => {
            let dot = || {
                container(Space::new())
                    .width(MENU_DOT)
                    .height(MENU_DOT)
                    .style(theme::rounded(ink, MENU_DOT / 2.0))
            };
            row![dot(), dot(), dot()].spacing(MENU_DOT_GAP).into()
        }
        DeviceCategory::Generator => theme::label("\u{22ef}").color(ink).into(),
    };
    button(center(glyph))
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

fn bottom_fade<'a>() -> Element<'a, Message> {
    let fade = gradient::Linear::new(Radians(std::f32::consts::PI))
        .add_stop(0.0, theme::CANVAS.scale_alpha(0.0))
        .add_stop(1.0, theme::CANVAS);
    let fade = container(Space::new())
        .width(Length::Fill)
        .height(LIST_FADE)
        .style(move |_| container::Style {
            background: Some(Background::Gradient(fade.into())),
            ..container::Style::default()
        });
    container(fade).align_bottom(Length::Fill).into()
}

/// A folded or split effect container: its header and controls on a dark panel, in a pink
/// frame of its own.
fn effect_panel<'a>(
    app: &'a App,
    device: &'a DeviceInstance,
    controls: Element<'a, Message>,
    folded: bool,
    selected: bool,
) -> Element<'a, Message> {
    let header = frame_header(app, device, Length::Fill, layout::PANEL_HEADER, folded);
    let panel = container(column![header, controls])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::rounded(theme::CANVAS, layout::CARD_RADIUS));
    let line = if selected {
        theme::EFFECT
    } else {
        theme::EFFECT_LINE
    };
    container(panel)
        .padding(layout::EFFECT_PADDING)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(theme::EFFECT.scale_alpha(0.1).into()),
            border: Border {
                color: line,
                width: 1.0,
                radius: (layout::CARD_RADIUS + layout::EFFECT_PADDING).into(),
            },
            ..container::Style::default()
        })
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
        Some(Message::Remove(Removal::Devices(vec![id]))),
    );
    let content = row![
        power_button(device, background),
        theme::icon(Icon::SlidersVertical).color(theme::EFFECT),
        name(app, device, theme::TEXT, Some(reorder.clone())),
        remove,
    ]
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

/// The header of an effect container's panel, with an × while it is collapsed. It is the
/// container's drag handle.
pub(super) fn frame_header<'a>(
    app: &'a App,
    device: &'a DeviceInstance,
    width: impl Into<Length>,
    height: f32,
    removable: bool,
) -> Element<'a, Message> {
    let reorder = Message::Dock(DockMessage::ReorderStart(device.id));
    let remove = removable.then(|| {
        theme::card_icon_button(
            Icon::X,
            theme::flat_button(false),
            Some(Message::Remove(Removal::Devices(vec![device.id]))),
        )
    });
    let content = row![
        power_button(device, theme::CANVAS),
        name(app, device, theme::TEXT, Some(reorder.clone())),
        container_meter(app, device),
        menu_button(device, theme::TEXT),
    ]
    .extend(remove)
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
