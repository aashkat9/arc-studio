//! The Mixer tab: one channel strip per track and group in layout order, then a divider and the
//! master.
//! Sizes, spacing and colours follow the "3 Mixer" frame of the FigCraft file.

use std::collections::HashSet;

use daw_core::sends_from;
use daw_model::{
    Chain, ChainId, DeviceId, DeviceKind, DeviceTarget, EditCommand, GroupId, LayoutItem,
    MixerChannel, OutputTarget, ProjectState, SendEdge, SidechainSource, TrackId,
};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{
    Space, button, column, container, hover, mouse_area, row, scrollable, stack, text, tooltip,
};
use iced::{Alignment, Color, Element, Length, Padding};

use crate::app::{App, Message, MeterKey};
use crate::groups::GroupMessage;
use crate::inspector::{Feed, feeds_from};
use crate::layout;
use crate::theme::{self, Icon};
use crate::track_style::{chain_color, chain_number, parent_name, track_color, track_icon};
use crate::tracks::mute_solo_button;
use crate::widgets::effect_slot::effect_slot;
use crate::widgets::fader::fader;
use crate::widgets::knob::knob;
use crate::widgets::meter::meter;
use crate::widgets::pan_hint::pan_hint;

use super::external_card::clipped;
use super::{DockMessage, chain_of, slot_edge};

const STRIP_WIDTH: f32 = 150.0;
const STRIP_PADDING: f32 = 10.0;
/// The space between the parts of a strip, from the title down to the buttons.
const STRIP_GAP: f32 = 8.0;
const COLOR_BAR_HEIGHT: f32 = 3.0;
const STRIP_SPACING: f32 = 8.0;
/// Between the last track and the master: 16 px, the 1 px divider, then 15 px.
const DIVIDER_BLOCK_WIDTH: f32 = 32.0;
const DIVIDER_OFFSET: f32 = 16.0;
const FOOTER_OFFSET: f32 = 42.0;
const FOOTER_BOTTOM: f32 = 16.0;
const SLOT_GAP: f32 = 4.0;
const OUT_ROW_HEIGHT: f32 = 22.0;
const SEND_ROW_HEIGHT: f32 = 22.0;
const FADER_METER_GAP: f32 = 12.0;
const BUTTON_GAP: f32 = layout::TOGGLE_GAP;
const TITLE_GAP: f32 = 6.0;
const TITLE_HEIGHT: f32 = 18.0;
/// A chain's strip, narrower than a track's.
const CHAIN_STRIP_WIDTH: f32 = 108.0;
/// How much further right each card behind a folded strip is, and how many show.
const STACK_STEP: f32 = 14.0;
const STACK_CARDS: usize = 3;
/// Between an unfolded strip's chains and the frame around them.
const FRAME_PADDING: f32 = 2.0;
/// Between an unfolded group's strips and the frame around them.
const GROUP_PADDING: f32 = 4.0;
/// How much shorter, at each end, each card behind a folded strip is than the one before.
const CARD_INSET: f32 = 8.0;
const CARD_RADIUS: f32 = 8.0;
/// The nearest card first: its fill, and how strong its border and top edge are in the color
/// of what it stands for.
const CARD_LOOKS: [(Color, f32, f32); STACK_CARDS] = [
    (Color::from_rgb8(0x2A, 0x2C, 0x30), 0.6, 1.0),
    (Color::from_rgb8(0x24, 0x26, 0x29), 0.5, 0.85),
    (Color::from_rgb8(0x1F, 0x21, 0x23), 0.4, 0.7),
];
/// The shortest fader and meter the device slots and sends leave room for.
const MIN_FADER_HEIGHT: f32 = 60.0;
const DB_TEXT_HEIGHT: f32 = 15.0;
const BUTTONS_HEIGHT: f32 = layout::TOGGLE_SIZE;

/// What a strip's controls change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    Track(TrackId),
    Chain(ChainId),
    Group(GroupId),
    Master,
}

impl Channel {
    fn target(self) -> DeviceTarget {
        match self {
            Channel::Track(track) => DeviceTarget::Track(track),
            Channel::Chain(chain) => DeviceTarget::Chain(chain),
            Channel::Group(group) => DeviceTarget::Group(group),
            Channel::Master => DeviceTarget::Master,
        }
    }

    fn meter_key(self) -> MeterKey {
        match self {
            Channel::Track(track) => MeterKey::Track(track),
            Channel::Chain(chain) => MeterKey::Chain(chain),
            Channel::Group(group) => MeterKey::Group(group),
            Channel::Master => MeterKey::Master,
        }
    }

    /// The command that sets what is given. The master has no pan and no solo.
    fn mixer(
        self,
        gain_db: Option<f32>,
        pan: Option<f32>,
        mute: Option<bool>,
        solo: Option<bool>,
    ) -> EditCommand {
        match self {
            Channel::Track(track) => EditCommand::TrackSetMixer {
                track,
                gain_db,
                pan,
                mute,
                solo,
            },
            Channel::Chain(chain) => EditCommand::ChainSetMixer {
                chain,
                gain_db,
                pan,
                mute,
                solo,
            },
            Channel::Group(group) => EditCommand::GroupSetMixer {
                group,
                gain_db,
                pan,
                mute,
                solo,
            },
            Channel::Master => EditCommand::MasterSetMixer { gain_db, mute },
        }
    }

    fn gain_command(self, gain_db: f32) -> EditCommand {
        self.mixer(Some(gain_db), None, None, None)
    }

    fn pan_command(self, pan: f32) -> EditCommand {
        self.mixer(None, Some(pan), None, None)
    }

    fn mute_command(self, mute: bool) -> EditCommand {
        self.mixer(None, None, Some(mute), None)
    }

    fn solo_command(self, solo: bool) -> EditCommand {
        self.mixer(None, None, None, Some(solo))
    }
}

/// The chains of the containers on `target`, in chain order, container by container.
fn child_chains(state: &ProjectState, target: DeviceTarget) -> Vec<ChainId> {
    let devices = chain_of(state, target).unwrap_or_default();
    devices
        .iter()
        .filter_map(|id| match &state.devices.get(id)?.kind {
            DeviceKind::Container(found) => Some(found.chains.iter().copied()),
            DeviceKind::Stock(_) | DeviceKind::External(_) => None,
        })
        .flatten()
        .collect()
}

/// The chain strips that follow the strip of `target`, those inside an unfolded one included.
fn shown_chains(
    state: &ProjectState,
    unfolded: &HashSet<DeviceTarget>,
    target: DeviceTarget,
) -> Vec<ChainId> {
    if !unfolded.contains(&target) {
        return Vec::new();
    }
    let mut shown = Vec::new();
    for chain in child_chains(state, target) {
        shown.push(chain);
        shown.extend(shown_chains(state, unfolded, DeviceTarget::Chain(chain)));
    }
    shown
}

/// Where a send's gain sits on its knob: -1 at the bottom of the volume range, 1 at the top.
fn send_to_knob(gain_db: f32) -> f32 {
    let (min, max) = layout::VOLUME_RANGE_DB;
    ((gain_db.clamp(min, max) - min) / (max - min)) * 2.0 - 1.0
}

/// The send gain for a knob position, inside the volume range.
fn knob_to_send(position: f32) -> f32 {
    let (min, max) = layout::VOLUME_RANGE_DB;
    min + f32::midpoint(position.clamp(-1.0, 1.0), 1.0) * (max - min)
}

fn send_command(from: MixerChannel, to_bus: TrackId, gain_db: f32) -> EditCommand {
    EditCommand::RoutingSetSend {
        from,
        to_bus,
        gain_db: Some(gain_db),
        pre_fader: None,
    }
}

/// The tracks of `group` whose strips follow its own: all of them when unfolded, else none.
fn shown_tracks<'a>(
    state: &'a ProjectState,
    unfolded: &HashSet<DeviceTarget>,
    group: GroupId,
) -> &'a [TrackId] {
    match state.groups.get(&group) {
        Some(found) if unfolded.contains(&DeviceTarget::Group(group)) => &found.tracks,
        _ => &[],
    }
}

/// The colors of the cards behind the folded strip of `group`, the nearest first.
fn group_cards(state: &ProjectState, group: GroupId) -> Vec<Color> {
    let tracks = state
        .groups
        .get(&group)
        .map(|found| found.tracks.as_slice());
    tracks
        .unwrap_or_default()
        .iter()
        .take(STACK_CARDS)
        .map(|&track| track_color(state, track))
        .collect()
}

/// Where a strip's signal goes, as its "Out" row shows it.
struct Out {
    name: String,
    /// The track is in a group and goes to a bus instead.
    skips_group: bool,
}

/// Everything one strip shows. `pan`, `solo` and `out` are `None` where the strip has none:
/// the master has no pan, solo or output choice, and only tracks and groups have an output and
/// sends.
struct Strip<'a> {
    channel: Channel,
    width: f32,
    name: &'a str,
    icon: Option<Icon>,
    /// A chain's place among its track's instruments.
    number: Option<usize>,
    color: Color,
    chain: &'a [DeviceId],
    out: Option<Out>,
    sends: Vec<&'a SendEdge>,
    /// The group the dock and the inspector show, lit up.
    selected: bool,
    /// What a group's frame takes from the strip's height, at each end.
    inset: f32,
    pan: Option<f32>,
    gain_db: f32,
    mute: bool,
    solo: Option<bool>,
}

/// "−4.2", with a real minus sign as in the design; zero has no sign.
fn db_number_text(db: f32) -> String {
    let rounded = (db * 10.0).round() / 10.0;
    if rounded.abs() < 0.05 {
        return "0.0".to_owned();
    }
    if rounded < 0.0 {
        return format!("−{:.1}", -rounded);
    }
    format!("+{rounded:.1}")
}

/// "−4.2 dB".
fn fader_db_text(db: f32) -> String {
    format!("{} dB", db_number_text(db))
}

/// The Mixer's part of the dock bar: its icon and name.
pub fn bar_items(_app: &App) -> Element<'_, Message> {
    row![
        theme::icon(Icon::SlidersVertical),
        theme::body("Mixer").font(theme::SEMIBOLD_FONT),
        Space::new().width(Length::Fill),
    ]
    .spacing(TITLE_GAP)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

pub fn body(app: &App) -> Element<'_, Message> {
    let Some(session) = app.session.as_ref() else {
        return container(theme::label("Open a project to see its mixer"))
            .center(Length::Fill)
            .into();
    };
    let state = session.state();

    let strips: Vec<Element<'_, Message>> = state
        .layout
        .iter()
        .map(|item| match *item {
            LayoutItem::Track(track) => mixed_track(app, state, track, 0.0),
            LayoutItem::Group(group) => mixed_group(app, state, group),
        })
        .collect();
    let has_strips = !strips.is_empty();

    let mut content = row![]
        .push(row(strips).spacing(STRIP_SPACING))
        .height(Length::Fill);
    if has_strips {
        content = content.push(divider());
    }
    let master = master_strip(app, state);
    let master = with_chains(
        app,
        state,
        DeviceTarget::Master,
        theme::TEXT_MUTED,
        master,
        0.0,
    );
    content = content
        .push(master)
        .push(Space::new().width(FOOTER_OFFSET))
        .push(footer(!state.chains.is_empty()));

    let scrollbar = Scrollbar::new().width(6).scroller_width(6).margin(2);
    scrollable(container(content).padding(Padding {
        left: layout::DOCK_PADDING,
        right: layout::DOCK_PADDING,
        ..Padding::ZERO
    }))
    .direction(Direction::Horizontal(scrollbar))
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// A track's strip with the chains of its containers.
fn mixed_track<'a>(
    app: &'a App,
    state: &'a ProjectState,
    id: TrackId,
    inset: f32,
) -> Element<'a, Message> {
    let strip = track_strip(app, state, id, inset);
    let color = track_color(state, id);
    with_chains(app, state, DeviceTarget::Track(id), color, strip, inset)
}

/// A group's strip: beside its tracks' strips inside one frame when unfolded, and else over
/// cards in their colors.
fn mixed_group<'a>(app: &'a App, state: &'a ProjectState, id: GroupId) -> Element<'a, Message> {
    let strip = group_strip(app, state, id);
    if !app.view.unfolded_strips.contains(&DeviceTarget::Group(id)) {
        let cards = group_cards(state, id);
        return stacked(&cards, STRIP_WIDTH, DeviceTarget::Group(id), strip);
    }
    let tracks = shown_tracks(state, &app.view.unfolded_strips, id)
        .iter()
        .map(|&track| mixed_track(app, state, track, GROUP_PADDING));
    container(row![strip].extend(tracks).spacing(STRIP_SPACING))
        .padding(GROUP_PADDING)
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(
                Color {
                    a: 0.1,
                    ..theme::TEXT_MUTED
                }
                .into(),
            ),
            border: iced::Border {
                color: Color {
                    a: 0.55,
                    ..theme::TEXT_MUTED
                },
                width: 1.0,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn divider<'a>() -> Element<'a, Message> {
    let line = container(Space::new())
        .width(1)
        .height(Length::Fill)
        .style(theme::zone(theme::LINE));
    container(line)
        .padding(Padding {
            top: layout::DOCK_PADDING,
            bottom: layout::DOCK_PADDING,
            left: DIVIDER_OFFSET,
            right: 0.0,
        })
        .width(DIVIDER_BLOCK_WIDTH)
        .height(Length::Fill)
        .into()
}

fn footer<'a>(has_chains: bool) -> Element<'a, Message> {
    let hint = has_chains.then(|| theme::small("Click a chain strip to open its devices."));
    column![
        Space::new().height(Length::Fill),
        column![].extend(hint.map(Element::from)),
        theme::small("Add sends and change the output in the inspector."),
        Space::new().height(FOOTER_BOTTOM),
    ]
    .height(Length::Fill)
    .into()
}

fn track_strip<'a>(
    app: &'a App,
    state: &'a ProjectState,
    id: TrackId,
    inset: f32,
) -> Element<'a, Message> {
    let track = &state.tracks[&id];
    let out = match track.output {
        OutputTarget::Parent => Out {
            name: parent_name(state, id),
            skips_group: false,
        },
        OutputTarget::Bus(bus) => Out {
            name: bus_name(state, bus),
            skips_group: state.group_of(id).is_some(),
        },
    };
    let sends = sends_from(state, MixerChannel::Track(id));
    strip(
        app,
        state,
        Strip {
            channel: Channel::Track(id),
            width: STRIP_WIDTH,
            name: &track.name,
            icon: Some(track_icon(state, id)),
            number: None,
            color: track_color(state, id),
            chain: &track.device_chain,
            out: Some(out),
            sends,
            selected: false,
            inset,
            pan: Some(track.pan),
            gain_db: track.gain_db,
            mute: track.mute,
            solo: Some(track.solo),
        },
    )
}

fn bus_name(state: &ProjectState, bus: TrackId) -> String {
    let found = state.tracks.get(&bus);
    found.map(|bus| bus.name.clone()).unwrap_or_default()
}

/// A group's strip. A press outside its controls opens its effects in the Devices tab.
fn group_strip<'a>(app: &'a App, state: &'a ProjectState, id: GroupId) -> Element<'a, Message> {
    let group = &state.groups[&id];
    let unfolded = app.view.unfolded_strips.contains(&DeviceTarget::Group(id));
    let name = match group.output {
        OutputTarget::Parent => "Master".to_owned(),
        OutputTarget::Bus(bus) => bus_name(state, bus),
    };
    let spec = Strip {
        channel: Channel::Group(id),
        width: STRIP_WIDTH,
        name: &group.name,
        icon: Some(if unfolded {
            Icon::FolderOpen
        } else {
            Icon::Folder
        }),
        number: None,
        color: theme::TEXT_MUTED,
        chain: &group.device_chain,
        out: Some(Out {
            name,
            skips_group: false,
        }),
        sends: sends_from(state, MixerChannel::Group(id)),
        selected: app.view.selected_group == Some(id),
        inset: if unfolded { GROUP_PADDING } else { 0.0 },
        pan: Some(group.pan),
        gain_db: group.gain_db,
        mute: group.mute,
        solo: Some(group.solo),
    };
    mouse_area(strip(app, state, spec))
        .on_press(Message::Groups(GroupMessage::Open(id)))
        .into()
}

fn master_strip<'a>(app: &'a App, state: &'a ProjectState) -> Element<'a, Message> {
    strip(
        app,
        state,
        Strip {
            channel: Channel::Master,
            width: STRIP_WIDTH,
            name: "Master",
            icon: Some(Icon::SlidersVertical),
            number: None,
            color: theme::TEXT_MUTED,
            chain: &state.master.device_chain,
            out: None,
            sends: Vec::new(),
            selected: false,
            inset: 0.0,
            pan: None,
            gain_db: state.master.gain_db,
            mute: state.master.mute,
            solo: None,
        },
    )
}

/// A chain's strip. A press outside its controls opens the chain in the Devices tab.
fn chain_strip<'a>(
    app: &'a App,
    state: &'a ProjectState,
    id: ChainId,
    chain: &'a Chain,
    inset: f32,
) -> Element<'a, Message> {
    let spec = Strip {
        channel: Channel::Chain(id),
        width: CHAIN_STRIP_WIDTH,
        name: &chain.name,
        icon: None,
        number: chain_number(state, id),
        color: chain_color(state, id),
        chain: &chain.devices,
        out: None,
        sends: Vec::new(),
        selected: false,
        inset,
        pan: Some(chain.pan),
        gain_db: chain.gain_db,
        mute: chain.mute,
        solo: Some(chain.solo),
    };
    mouse_area(strip(app, state, spec))
        .on_press(Message::Dock(DockMessage::OpenStrip(id)))
        .into()
}

/// `strip` with the chains of its containers: beside it inside one frame when unfolded, and
/// else as cards stacked behind it.
fn with_chains<'a>(
    app: &'a App,
    state: &'a ProjectState,
    target: DeviceTarget,
    color: Color,
    strip: Element<'a, Message>,
    inset: f32,
) -> Element<'a, Message> {
    let children = child_chains(state, target);
    if children.is_empty() {
        return strip;
    }
    if !app.view.unfolded_strips.contains(&target) {
        let cards = chain_cards(state, &children);
        return stacked(&cards, STRIP_WIDTH, target, strip);
    }
    let chains = shown_chains(state, &app.view.unfolded_strips, target)
        .into_iter()
        .filter_map(|id| {
            let chain = state.chains.get(&id)?;
            let found = chain_strip(app, state, id, chain, inset);
            let inside = DeviceTarget::Chain(id);
            let own = child_chains(state, inside);
            if own.is_empty() || app.view.unfolded_strips.contains(&inside) {
                Some(found)
            } else {
                let cards = chain_cards(state, &own);
                Some(stacked(&cards, CHAIN_STRIP_WIDTH, inside, found))
            }
        });
    let strips = row![strip].extend(chains).spacing(STRIP_SPACING);
    container(strips)
        .padding(FRAME_PADDING)
        .height(Length::Fill)
        .style(move |_| container::Style {
            border: iced::Border {
                color,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn chain_cards(state: &ProjectState, chains: &[ChainId]) -> Vec<Color> {
    chains.iter().map(|&id| chain_color(state, id)).collect()
}

/// A folded strip over a card for each of the first three `colors`. A press on the cards
/// unfolds `target`.
fn stacked<'a>(
    colors: &[Color],
    width: f32,
    target: DeviceTarget,
    strip: Element<'a, Message>,
) -> Element<'a, Message> {
    let count = colors.len().min(STACK_CARDS);
    if count == 0 {
        return strip;
    }
    let total = width + STACK_STEP * count as f32;
    // The furthest card is drawn first.
    let cards = colors[..count]
        .iter()
        .zip(CARD_LOOKS)
        .enumerate()
        .rev()
        .map(|(at, (&color, (fill, border, edge)))| {
            let top_edge = container(Space::new())
                .width(Length::Fill)
                .height(COLOR_BAR_HEIGHT)
                .style(theme::rounded(
                    Color { a: edge, ..color },
                    iced::border::top(CARD_RADIUS),
                ));
            let card = container(top_edge)
                .width(width)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(fill.into()),
                    border: iced::Border {
                        color: Color { a: border, ..color },
                        width: 1.0,
                        radius: CARD_RADIUS.into(),
                    },
                    ..container::Style::default()
                });
            let steps = (at + 1) as f32;
            let placed = Padding {
                top: CARD_INSET * steps,
                bottom: CARD_INSET * steps,
                left: STACK_STEP * steps,
                right: 0.0,
            };
            Element::from(container(card).padding(placed).height(Length::Fill))
        });
    let beside = Space::new()
        .width(STACK_STEP * count as f32)
        .height(Length::Fill);
    let unfold = mouse_area(beside)
        .on_press(Message::Dock(DockMessage::ToggleStrip(target)))
        .interaction(iced::mouse::Interaction::Pointer);
    // The first layer gives the stack its size, so it is an empty one as wide as the whole.
    stack![Space::new().width(total).height(Length::Fill)]
        .extend(cards)
        .push(strip)
        .push(container(unfold).padding(iced::padding::left(width)))
        .into()
}

fn strip<'a>(app: &'a App, state: &'a ProjectState, spec: Strip<'a>) -> Element<'a, Message> {
    let channel = spec.channel;
    // The selected strip is lighter, and so are the controls on it.
    let (background, rest) = if spec.selected {
        (theme::RAISED, theme::SELECTED_REST)
    } else {
        (theme::PANEL, theme::RAISED)
    };
    let body_height =
        app.dock_height() - 2.0 * (STRIP_PADDING + spec.inset) - TITLE_HEIGHT - STRIP_GAP;
    // Under the slots: the pan knob, fader, dB text and buttons, with a gap above each.
    let pan_height = if spec.pan.is_some() {
        layout::KNOB_SIZE + STRIP_GAP
    } else {
        0.0
    };
    let below_effects =
        pan_height + MIN_FADER_HEIGHT + DB_TEXT_HEIGHT + BUTTONS_HEIGHT + 3.0 * STRIP_GAP;
    let effects = effects(app, state, &spec, rest);
    let hidden = Scrollbar::new().width(0).scroller_width(0);
    let effects = container(scrollable(effects).direction(Direction::Vertical(hidden)))
        .max_height(body_height - below_effects);
    let mut content = column![effects]
        .spacing(STRIP_GAP)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .height(body_height);

    if let Some(pan) = spec.pan {
        content = content.push(pan_knob(channel, pan, rest));
    }

    let levels = app
        .meters
        .get(&channel.meter_key())
        .copied()
        .unwrap_or_default();
    let fader_and_meter = row![
        fader(
            spec.gain_db,
            move |db| Message::DragEdit(volume_label(channel), channel.gain_command(db)),
            Message::EndGesture,
            Message::Edit(channel.gain_command(0.0)),
        ),
        meter(levels),
    ]
    .spacing(FADER_METER_GAP)
    .height(Length::Fill);
    content = content
        .push(fader_and_meter)
        .push(
            text(fader_db_text(spec.gain_db))
                .size(text_size(channel, theme::LABEL_SIZE))
                .font(theme::BODY_FONT),
        )
        .push(buttons(channel, spec.mute, spec.solo, rest));

    let hidden_scrollbar = Scrollbar::new().width(0).scroller_width(0);
    let below_title = scrollable(content)
        .direction(Direction::Vertical(hidden_scrollbar))
        .width(Length::Fill)
        .height(Length::Fill);
    let title = title(app, state, channel, spec.icon, spec.number, spec.name);
    let body = container(column![title, below_title].spacing(STRIP_GAP))
        .width(spec.width)
        .height(Length::Fill)
        .padding(STRIP_PADDING)
        .style(theme::zone(background));
    // The colour bar is drawn over the strip's padding, not inside it.
    let color_bar = container(Space::new())
        .width(Length::Fill)
        .height(COLOR_BAR_HEIGHT)
        .style(theme::zone(spec.color));
    stack![body, color_bar]
        .width(spec.width)
        .height(Length::Fill)
        .into()
}

fn volume_label(channel: Channel) -> String {
    match channel {
        Channel::Track(_) => "Track volume".to_owned(),
        Channel::Chain(_) => "Chain volume".to_owned(),
        Channel::Group(_) => "Group volume".to_owned(),
        Channel::Master => "Master volume".to_owned(),
    }
}

/// The strip's icon or number and its name. One with chains, or a group with tracks, has the
/// arrow that unfolds them ahead of it, and while folded says how many there are.
fn title<'a>(
    app: &App,
    state: &ProjectState,
    channel: Channel,
    icon: Option<Icon>,
    number: Option<usize>,
    name: &'a str,
) -> Element<'a, Message> {
    let target = channel.target();
    let count = match channel {
        Channel::Group(group) => state
            .groups
            .get(&group)
            .map_or(0, |found| found.tracks.len()),
        Channel::Track(_) | Channel::Chain(_) | Channel::Master => {
            child_chains(state, target).len()
        }
    };
    let unfolded = app.view.unfolded_strips.contains(&target);
    let arrow = (count > 0).then(|| {
        let glyph = if unfolded {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        button(theme::icon(glyph))
            .padding(0)
            .style(theme::flat_button(false))
            .on_press(Message::Dock(DockMessage::ToggleStrip(target)))
    });
    let folded_count = (count > 0 && !unfolded).then(|| theme::small(count.to_string()));
    let feeds = source_of(channel).map_or_else(Vec::new, |source| feeds_from(state, source));
    row![]
        .extend(arrow.map(Element::from))
        .extend(icon.map(|icon| Element::from(theme::icon(icon))))
        .extend(number.map(|number| Element::from(theme::small(number.to_string()))))
        .push(clipped(
            theme::body(name).size(text_size(channel, theme::BODY_SIZE)),
        ))
        .extend((!feeds.is_empty()).then(|| feed_mark(&feeds)))
        .extend(folded_count.map(Element::from))
        .spacing(TITLE_GAP)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .height(TITLE_HEIGHT)
        .into()
}

/// What the channel is as a sidechain's source. The master is none.
fn source_of(channel: Channel) -> Option<SidechainSource> {
    match channel {
        Channel::Track(track) => Some(SidechainSource::Track(track)),
        Channel::Group(group) => Some(SidechainSource::Group(group)),
        Channel::Chain(chain) => Some(SidechainSource::Chain(chain)),
        Channel::Master => None,
    }
}

/// The icon of a strip that triggers something, which names what under the pointer.
fn feed_mark<'a>(feeds: &[Feed]) -> Element<'a, Message> {
    let glyph = |color| theme::icon(Icon::ArrowRightFromLine).color(color);
    let mut lines = column![theme::small("Feeds the sidechain of")].spacing(2);
    for feed in feeds {
        lines = lines.push(theme::small(format!("{} on {}", feed.name, feed.place)));
    }
    tooltip(
        hover(glyph(theme::TEXT_MUTED), glyph(theme::TEXT)),
        container(lines)
            .padding(6)
            .style(theme::card(theme::RAISED, 6.0)),
        tooltip::Position::Top,
    )
    .into()
}

/// `size`, or the small size on a chain's strip, which is narrow.
fn text_size(channel: Channel, size: f32) -> f32 {
    if matches!(channel, Channel::Chain(_)) {
        theme::SMALL_SIZE
    } else {
        size
    }
}

/// The device slots, the "Out" row and the sends.
fn effects<'a>(
    app: &'a App,
    state: &'a ProjectState,
    spec: &Strip<'a>,
    rest: Color,
) -> Element<'a, Message> {
    let (channel, chain, width) = (spec.channel, spec.chain, spec.width);
    let mut block = column![].spacing(SLOT_GAP).width(Length::Fill);
    if matches!(channel, Channel::Chain(_)) {
        let count = theme::small(chain.len().to_string());
        let heading = row![
            theme::small("Devices"),
            Space::new().width(Length::Fill),
            count
        ];
        block = block.push(heading);
    }

    let slots: Vec<Element<'a, Message>> = chain
        .iter()
        .filter_map(|id| state.devices.get(id).map(|device| (*id, device)))
        .map(|(id, device)| {
            effect_slot(
                &device.name,
                device.bypassed,
                app.view.selected_device == Some(id),
                width - 2.0 * STRIP_PADDING,
                slot_edge(state, device, channel.target()),
                rest,
                text_size(channel, theme::LABEL_SIZE),
                Message::Dock(DockMessage::ShowDevice {
                    target: channel.target(),
                    device: id,
                }),
            )
        })
        .collect();
    if !slots.is_empty() {
        block = block.push(column(slots).spacing(SLOT_GAP));
    }
    if let Some(out) = &spec.out {
        let color = if out.skips_group {
            theme::AMBER
        } else {
            theme::TEXT
        };
        block = block.push(
            row![
                theme::label("Out"),
                Space::new().width(Length::Fill),
                text(out.name.clone())
                    .color(color)
                    .size(theme::LABEL_SIZE)
                    .font(theme::BODY_FONT)
                    .wrapping(text::Wrapping::None),
            ]
            .height(OUT_ROW_HEIGHT)
            .align_y(Alignment::Center),
        );
    }
    if !spec.sends.is_empty() {
        let rows: Vec<Element<'a, Message>> = spec
            .sends
            .iter()
            .map(|send| send_row(state, send, rest))
            .collect();
        block = block.push(column(rows));
    }
    block.into()
}

/// One send: the bus it goes to, its gain, and a knob that turns the gain. A drag is one undo
/// step and a double-click resets the send to 0 dB, as on the inspector's slider.
fn send_row<'a>(state: &ProjectState, send: &SendEdge, rest: Color) -> Element<'a, Message> {
    let target = state
        .tracks
        .get(&send.to_bus)
        .map(|track| track.name.clone())
        .unwrap_or_default();
    // The strip is narrow: the unit is left off the readout, and a long name is cut before the
    // "Pre" tag is.
    let name = container(theme::small(target).wrapping(text::Wrapping::None))
        .width(Length::Fill)
        .clip(true);
    let mut readout = row![].spacing(4).align_y(Alignment::Center);
    if send.pre_fader {
        readout = readout.push(theme::small("Pre"));
    }
    readout = readout.push(
        text(db_number_text(send.gain_db))
            .size(theme::SMALL_SIZE)
            .font(theme::BODY_FONT),
    );

    let (from, to_bus) = (send.from, send.to_bus);
    let gain_knob = knob(
        send_to_knob(send.gain_db),
        rest,
        move |position| {
            Message::DragEdit(
                "Change send".to_owned(),
                send_command(from, to_bus, knob_to_send(position)),
            )
        },
        Message::EndGesture,
        Message::Edit(send_command(from, to_bus, 0.0)),
    );
    row![name, readout, gain_knob,]
        .spacing(4)
        .height(SEND_ROW_HEIGHT)
        .align_y(Alignment::Center)
        .into()
}

fn pan_knob<'a>(channel: Channel, pan: f32, rest: Color) -> Element<'a, Message> {
    let label = match channel {
        Channel::Chain(_) => "Chain pan",
        Channel::Group(_) => "Group pan",
        Channel::Track(_) | Channel::Master => "Track pan",
    };
    let dial = knob(
        pan,
        rest,
        move |value| Message::DragEdit(label.to_owned(), channel.pan_command(value)),
        Message::EndGesture,
        Message::Edit(channel.pan_command(0.0)),
    );
    pan_hint(dial, pan)
}

fn buttons<'a>(
    channel: Channel,
    mute: bool,
    solo: Option<bool>,
    rest: Color,
) -> Element<'a, Message> {
    let mute_button = mute_solo_button(
        "M",
        mute,
        theme::MUTE,
        rest,
        Message::Edit(channel.mute_command(!mute)),
    );
    let mut buttons = row![mute_button].spacing(BUTTON_GAP);
    if let Some(solo) = solo {
        buttons = buttons.push(mute_solo_button(
            "S",
            solo,
            theme::CYCLE,
            rest,
            Message::Edit(channel.solo_command(!solo)),
        ));
    }
    buttons.into()
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{add_chain, app_with_project, edit, wrap};
    use crate::dock::DockTab;

    #[test]
    fn the_readout_uses_a_real_minus_and_no_sign_on_zero() {
        assert_eq!(fader_db_text(-4.2), "−4.2 dB");
        assert_eq!(fader_db_text(-60.0), "−60.0 dB");
        assert_eq!(fader_db_text(0.0), "0.0 dB");
        assert_eq!(fader_db_text(-0.04), "0.0 dB");
        assert_eq!(fader_db_text(1.5), "+1.5 dB");
    }

    #[test]
    fn a_send_knob_covers_the_volume_range_and_round_trips() {
        let (min, max) = layout::VOLUME_RANGE_DB;
        assert_eq!(send_to_knob(min), -1.0);
        assert_eq!(send_to_knob(max), 1.0);
        for db in [min, -30.0, 0.0, max] {
            assert!((knob_to_send(send_to_knob(db)) - db).abs() < 1e-4);
        }
        assert_eq!(
            send_to_knob(-100.0),
            -1.0,
            "gains below the range stay on the knob"
        );
    }

    #[test]
    fn a_strip_edits_and_shows_the_devices_of_its_own_channel() {
        let track = TrackId::new(1);

        assert_eq!(Channel::Track(track).target(), DeviceTarget::Track(track));
        assert_eq!(Channel::Master.target(), DeviceTarget::Master);
        assert_eq!(volume_label(Channel::Track(track)), "Track volume");
        assert_eq!(volume_label(Channel::Master), "Master volume");
    }

    #[test]
    fn a_send_knob_changes_only_the_level() {
        let (from, to) = (TrackId::new(1), TrackId::new(2));

        assert_eq!(
            send_command(MixerChannel::Track(from), to, -6.0),
            EditCommand::RoutingSetSend {
                from: MixerChannel::Track(from),
                to_bus: to,
                gain_db: Some(-6.0),
                pre_fader: None,
            }
        );
    }

    #[test]
    fn a_strip_unfolds_to_its_chains_and_nested_ones_follow_their_own() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, first) = wrap(&mut app);
        let second = add_chain(&mut app, container, "Lead", None, None);
        let track = app.view.selected_track.unwrap();
        let command = EditCommand::ContainerAdd {
            target: DeviceTarget::Chain(first),
            index: None,
            name: None,
        };
        let nested = DeviceId::new(edit(&mut app, command).unwrap());
        let top = DeviceTarget::Track(track);
        let inside = DeviceTarget::Chain(first);
        let inner = child_chains(app.session.as_ref().unwrap().state(), inside);

        let shown = |app: &App| {
            let state = app.session.as_ref().unwrap().state();
            shown_chains(state, &app.view.unfolded_strips, top)
        };
        assert!(shown(&app).is_empty(), "strips start folded");
        drop(app.update(Message::Dock(DockMessage::Tab(DockTab::Mixer))));
        drop(app.view());
        drop(app.update(Message::Dock(DockMessage::ToggleStrip(top))));
        assert_eq!(shown(&app), [first, second]);
        drop(app.view());
        drop(app.update(Message::Dock(DockMessage::ToggleStrip(inside))));
        assert_eq!(shown(&app), [first, inner[0], second]);
        drop(app.view());

        // A chain strip's controls change the chain.
        assert_eq!(
            Channel::Chain(second).gain_command(-6.0),
            EditCommand::ChainSetMixer {
                chain: second,
                gain_db: Some(-6.0),
                pan: None,
                mute: None,
                solo: None,
            }
        );
        // A press on it goes to its devices, on its track, writing for its instrument.
        drop(app.update(Message::Dock(DockMessage::OpenStrip(second))));
        assert_eq!(app.view.dock_tab, DockTab::Devices);
        assert_eq!(app.view.dock_target, Some(top));
        assert_eq!(app.open_chain(container), Some(second));
        let part = app.instrument_pick(track).part;
        let state = app.session.as_ref().unwrap().state();
        assert_eq!(Some(part), state.chains[&second].part);
        assert!(state.devices.contains_key(&nested));
    }

    #[test]
    fn a_folded_group_has_cards_for_up_to_three_tracks_and_an_unfolded_one_their_strips() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        for count in [0, 1, 3, 8] {
            let tracks: Vec<TrackId> = (0..count)
                .map(|_| {
                    let command = EditCommand::TrackAdd {
                        name: "Part".to_owned(),
                        output: OutputTarget::Parent,
                        kind: daw_model::TrackKind::Audio,
                    };
                    TrackId::new(edit(&mut app, command).unwrap())
                })
                .collect();
            let command = EditCommand::GroupAdd {
                name: None,
                tracks: tracks.clone(),
            };
            let group = GroupId::new(edit(&mut app, command).unwrap());
            let target = DeviceTarget::Group(group);
            let state = app.session.as_ref().unwrap().state();

            let colors: Vec<Color> = tracks.iter().map(|&id| track_color(state, id)).collect();
            assert_eq!(group_cards(state, group), colors[..count.min(3)], "{count}");
            assert!(shown_tracks(state, &app.view.unfolded_strips, group).is_empty());

            drop(app.update(Message::Dock(DockMessage::ToggleStrip(target))));
            let state = app.session.as_ref().unwrap().state();
            assert_eq!(
                shown_tracks(state, &app.view.unfolded_strips, group),
                tracks
            );
            drop(app.update(Message::Dock(DockMessage::Tab(DockTab::Mixer))));
            drop(app.view());
        }
    }

    #[test]
    fn chains_unfold_inside_a_group_and_a_press_on_the_group_opens_its_effects() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, _) = wrap(&mut app);
        add_chain(&mut app, container, "Lead", None, None);
        let track = app.view.selected_track.unwrap();
        let command = EditCommand::GroupAdd {
            name: None,
            tracks: vec![track],
        };
        let group = GroupId::new(edit(&mut app, command).unwrap());

        drop(app.update(Message::Dock(DockMessage::Tab(DockTab::Mixer))));
        for target in [DeviceTarget::Group(group), DeviceTarget::Track(track)] {
            drop(app.update(Message::Dock(DockMessage::ToggleStrip(target))));
            drop(app.view());
        }
        let state = app.session.as_ref().unwrap().state();
        let chains = shown_chains(state, &app.view.unfolded_strips, DeviceTarget::Track(track));
        assert_eq!(chains.len(), 2);

        drop(app.update(Message::Groups(GroupMessage::Open(group))));
        assert_eq!(app.view.dock_tab, DockTab::Devices);
        assert_eq!(app.view.dock_target, Some(DeviceTarget::Group(group)));
        assert_eq!(app.view.selected_group, Some(group));
    }

    #[test]
    fn only_a_source_has_the_icon() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, chain) = wrap(&mut app);
        let other = add_chain(&mut app, container, "Bass", None, None);
        let state = app.session.as_ref().unwrap().state();
        let track = state.chain_owner(container).unwrap();
        let DeviceTarget::Track(track) = track else {
            panic!("on a track");
        };
        let info: daw_model::PluginInfo = serde_json::from_value(serde_json::json!({
            "id": "test.absent", "name": "Absent", "vendor": "", "version": "1",
            "description": "", "role": "effect", "features": [],
            "format": "clap", "bundle_path": "/x.clap", "audio_inputs": [], "audio_outputs": [],
            "receives_midi": false, "has_gui": false, "params": [],
        }))
        .unwrap();
        let device = daw_model::ExternalDevice::new(&info, daw_model::DeviceCategory::Effect);
        let insert = EditCommand::DeviceInsert {
            target: DeviceTarget::Master,
            index: None,
            name: None,
            device: DeviceKind::External(device),
        };
        let to_device = DeviceId::new(edit(&mut app, insert).unwrap());
        let set = EditCommand::RoutingSetSidechain {
            to_device,
            port: 1,
            from: SidechainSource::Chain(chain),
            pre_fader: true,
        };
        edit(&mut app, set);

        let state = app.session.as_ref().unwrap().state();
        let marked = |channel| {
            source_of(channel).is_some_and(|source| !feeds_from(state, source).is_empty())
        };
        assert!(marked(Channel::Chain(chain)));
        assert!(!marked(Channel::Chain(other)));
        assert!(
            !marked(Channel::Track(track)),
            "its chain has its own strip"
        );
        assert!(!marked(Channel::Master));
    }
}
