//! The inspector: settings of the selected placement, or else of the selected track. Every
//! control sends an existing edit message, so nothing here edits the project directly.

use crate::groups::GroupMessage;
use crate::removal::Removal;
use crate::track_style::{channel_name, parent_choice};
use std::fmt;

use daw_core::{
    bus_sources, chains_within, device_place_name, routing_targets, sends_from, sidechains_from,
};
use daw_model::{
    Clip, ClipId, DeviceCategory, DeviceId, DeviceInstance, DeviceTarget, EditCommand, GroupId,
    MixerChannel, MonitorMode, OutputTarget, PlacementId, ProjectState, SendEdge, SidechainSource,
    TrackId, TrackInput, TrackKind, bar_beat_sixteenth,
};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{
    Space, button, column, container, row, scrollable, slider, stack, text, tooltip,
};
use iced::{Alignment, Color, Element, Length, Padding};

use crate::app::{App, Message, MeterKey};
use crate::dock::device_card::mix;
use crate::dock::external_card::clipped;
use crate::dock::piano_roll::instruments::{self, InstrumentRow, instrument_container};
use crate::dock::{DockMessage, chain_of, clamped_scroll, generator_of, slot_edge};
use crate::layout;
use crate::theme::{self, Icon};
use crate::track_style::{clip_file_name, clip_label, track_color, track_icon, track_kind_label};
use crate::widgets::dropdown::dropdown;
use crate::widgets::effect_slot::{SLOT_HEIGHT, effect_slot};
use crate::widgets::meter::stereo_bar_meter;

const CLIP_GAIN_RANGE: (f32, f32) = (-60.0, 24.0);

/// One entry of a picker: the value it stands for and the name shown.
#[derive(Debug, Clone)]
struct Choice<T> {
    value: T,
    label: String,
}

// Only the value counts: the picker shows a shortened label for the selected entry.
impl<T: PartialEq> PartialEq for Choice<T> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl<T> fmt::Display for Choice<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.label)
    }
}

/// Characters that fit beside a label in a property row, at the label size.
const VALUE_CHARS: usize = 18;
/// Characters that fit in a picker row before its chevron.
const PICKER_CHARS: usize = 14;
/// Characters that fit in the header title beside the kind tag, at the heading size.
const TITLE_CHARS: usize = 14;
const PADDING: f32 = 12.0;
const HEADER_HEIGHT: f32 = 24.0;
const ROW_HEIGHT: f32 = 22.0;

/// Cuts the middle out of `text` so the start and the file extension stay visible.
fn ellipsize_middle(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_owned();
    }
    let kept = max_chars.saturating_sub(1);
    let tail = kept / 2;
    let head = kept - tail;
    let start: String = chars[..head].iter().collect();
    let end: String = chars[chars.len() - tail..].iter().collect();
    format!("{start}\u{2026}{end}")
}

/// Cuts the end of `text`, for names where the start is what identifies them.
fn ellipsize_end(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_owned();
    }
    let kept: String = chars[..max_chars.saturating_sub(1)].iter().collect();
    format!("{kept}\u{2026}")
}

/// Shows `content` and, when `full` was shortened, the whole text in a tooltip.
fn with_full_text<'a>(
    content: impl Into<Element<'a, Message>>,
    full: &str,
    shortened: &str,
) -> Element<'a, Message> {
    if full == shortened {
        return content.into();
    }
    tooltip(
        content,
        container(theme::small(full.to_owned()))
            .padding(6)
            .style(theme::card(theme::RAISED, 6.0)),
        tooltip::Position::Top,
    )
    .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let body = match inspected(app) {
        Some((state, Inspected::Placement(placement))) => placement_view(state, placement),
        Some((state, Inspected::Track(track))) => track_view(app, state, track),
        Some((state, Inspected::Group(group))) => group_view(app, state, group),
        None => theme::label("Nothing selected").into(),
    };
    // One pixel less on the right leaves the chain list and its scrollbar their width.
    let padded = container(body).padding(Padding {
        right: PADDING - 1.0,
        ..Padding::new(PADDING)
    });
    let thin = Scrollbar::new().width(4).scroller_width(4).margin(2);
    let panel = container(
        scrollable(padded)
            .direction(Direction::Vertical(thin))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(layout::INSPECTOR_WIDTH - 1.0)
    .height(Length::Fill)
    .style(theme::zone(theme::PANEL));
    row![theme::rule_vertical(), panel].into()
}

enum Inspected {
    Placement(PlacementId),
    Track(TrackId),
    Group(GroupId),
}

/// A selected placement wins over its track, as in the wireframes.
fn inspected(app: &App) -> Option<(&ProjectState, Inspected)> {
    let state = app.session.as_ref()?.state();
    if let Some(placement) = app.view.selected_placement
        && state.placements.contains_key(&placement)
    {
        return Some((state, Inspected::Placement(placement)));
    }
    if let Some(group) = app.view.selected_group
        && state.groups.contains_key(&group)
    {
        return Some((state, Inspected::Group(group)));
    }
    let track = app.view.selected_track?;
    state
        .tracks
        .contains_key(&track)
        .then_some((state, Inspected::Track(track)))
}

/// The other placements that use `clip`; Remove clip is refused while there are any.
pub(crate) fn other_placements_of_clip(
    state: &ProjectState,
    clip: ClipId,
    placement: PlacementId,
) -> usize {
    state
        .placements
        .iter()
        .filter(|(id, found)| found.clip == clip && **id != placement)
        .count()
}

fn header<'a>(icon: Icon, title: &str, kind: &'static str, tint: Color) -> Element<'a, Message> {
    let shown = ellipsize_end(title, TITLE_CHARS);
    let name = with_full_text(
        theme::heading(shown.clone()).wrapping(text::Wrapping::None),
        title,
        &shown,
    );
    row![
        theme::icon(icon),
        container(name).width(Length::Fill),
        theme::small(kind).color(tint),
    ]
    .spacing(8)
    .height(HEADER_HEIGHT)
    .align_y(Alignment::Center)
    .into()
}

/// A section title with a muted note at the right; every group of rows starts with one.
fn section<'a>(title: &'static str, note: String) -> Element<'a, Message> {
    row![
        text(title)
            .size(theme::LABEL_SIZE)
            .font(theme::SEMIBOLD_FONT),
        Space::new().width(Length::Fill),
        theme::small(note),
    ]
    .height(HEADER_HEIGHT)
    .align_y(Alignment::Center)
    .into()
}

/// A white value, as in the wireframe's property rows.
fn value<'a>(content: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    text(content)
        .size(theme::LABEL_SIZE)
        .font(theme::BODY_FONT)
        .wrapping(text::Wrapping::None)
        .into()
}

/// A value that may be long, such as a file name: cut in the middle, full text in a tooltip.
fn long_value<'a>(full: &str) -> Element<'a, Message> {
    let shown = ellipsize_middle(full, VALUE_CHARS);
    with_full_text(value(shown.clone()), full, &shown)
}

/// A row with a muted label on the left and its value on the right.
fn property_row<'a>(
    name: impl text::IntoFragment<'a>,
    shown: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    row![
        theme::label(name).width(64).wrapping(text::Wrapping::None),
        Space::new().width(Length::Fill),
        shown.into()
    ]
    .spacing(8)
    .height(ROW_HEIGHT)
    .align_y(Alignment::Center)
    .into()
}

/// A property row whose value is chosen from a list: white text and a chevron, no box.
fn picker_row<'a, T: Clone + PartialEq + 'a>(
    name: &'static str,
    options: Vec<Choice<T>>,
    selected: Option<Choice<T>>,
    on_pick: impl Fn(T) -> Message + 'a,
) -> Element<'a, Message> {
    let selected = selected.map(|choice| Choice {
        label: ellipsize_end(&choice.label, PICKER_CHARS),
        value: choice.value,
    });
    let picker = dropdown(options, selected, move |choice| on_pick(choice.value))
        .text_size(theme::LABEL_SIZE)
        .font(theme::BODY_FONT);
    property_row(name, picker)
}

/// A slider that fills the panel's width, on the dark rest colour.
fn thin_slider<'a>(
    range: (f32, f32),
    current: f32,
    on_change: impl Fn(f32) -> Message + 'a,
) -> Element<'a, Message> {
    slider(
        range.0..=range.1,
        current.clamp(range.0, range.1),
        on_change,
    )
    .step(0.1_f32)
    .on_release(Message::EndGesture)
    .style(theme::thin_slider(theme::RAISED))
    .width(Length::Fill)
    .into()
}

fn divider<'a>() -> Element<'a, Message> {
    container(
        container(Space::new())
            .width(Length::Fill)
            .height(1)
            .style(theme::zone(theme::SUBTLE_LINE)),
    )
    .padding([8, 0])
    .into()
}

fn action_button<'a>(
    label: &'static str,
    on_press: Option<Message>,
) -> iced::widget::Button<'a, Message> {
    button(theme::centered(theme::body(label)))
        .height(layout::ICON_BUTTON_SIZE)
        .padding([0, 10])
        .style(theme::flat_button(false))
        .on_press_maybe(on_press)
}

/// A full-width button for removing something: always raised, red text.
fn destructive_button<'a>(
    label: &'static str,
    on_press: Option<Message>,
) -> iced::widget::Button<'a, Message> {
    button(container(theme::body(label)).center(Length::Fill))
        .width(Length::Fill)
        .height(layout::ICON_BUTTON_SIZE)
        .padding([0, 10])
        .style(|_, status| {
            let text_color = match status {
                button::Status::Disabled => theme::TEXT_MUTED,
                _ => theme::RECORD,
            };
            button::Style {
                background: Some(iced::Background::Color(theme::RAISED)),
                text_color,
                border: iced::Border {
                    radius: 6.0.into(),
                    ..iced::Border::default()
                },
                ..button::Style::default()
            }
        })
        .on_press_maybe(on_press)
}

fn seconds_text(frames: u64, sample_rate: u32) -> String {
    format!("{:.3} s", frames as f64 / f64::from(sample_rate))
}

pub(crate) fn gain_text(gain_db: f32) -> String {
    format!("{gain_db:+.1} dB")
}

pub(crate) fn pan_text(pan: f32) -> String {
    let percent = (pan.abs() * 100.0).round() as u32;
    if percent == 0 {
        "Center".to_owned()
    } else if pan < 0.0 {
        format!("L {percent}")
    } else {
        format!("R {percent}")
    }
}

fn track_view<'a>(app: &'a App, state: &'a ProjectState, id: TrackId) -> Element<'a, Message> {
    let track = &state.tracks[&id];

    let mut outputs = vec![Choice {
        value: OutputTarget::Parent,
        label: parent_choice(state, id),
    }];
    outputs.extend(
        routing_target_names(state, MixerChannel::Track(id)).map(|(other, name)| Choice {
            value: OutputTarget::Bus(other),
            label: name,
        }),
    );
    let current_output = outputs
        .iter()
        .find(|choice| choice.value == track.output)
        .cloned();

    let mixer = move |gain_db, pan| EditCommand::TrackSetMixer {
        track: id,
        gain_db,
        pan,
        mute: None,
        solo: None,
    };
    let volume = thin_slider(layout::VOLUME_RANGE_DB, track.gain_db, move |value| {
        Message::DragEdit("Track volume".to_owned(), mixer(Some(value), None))
    });
    let pan = thin_slider((-1.0, 1.0), track.pan, move |value| {
        Message::DragEdit("Track pan".to_owned(), mixer(None, Some(value)))
    });

    let levels = app
        .meters
        .get(&MeterKey::Track(id))
        .copied()
        .unwrap_or_default();

    column![
        header(
            track_icon(state, id),
            &track.name,
            track_kind_label(state, id),
            track_color(state, id),
        ),
        Space::new().height(6),
        picker_row("Output", outputs, current_output, move |output| {
            Message::Edit(EditCommand::TrackSetOutput { track: id, output })
        }),
        fed_by_section(state, id),
        match track.kind {
            TrackKind::Audio => input_section(app, state, id),
            TrackKind::Instrument => Space::new().into(),
        },
        property_row("Volume", value(gain_text(track.gain_db))),
        volume,
        property_row("Level", stereo_bar_meter(levels, 120)),
        property_row("Pan", value(pan_text(track.pan))),
        pan,
        divider(),
        sends_section(state, MixerChannel::Track(id)),
        feeds_section(state, MixerChannel::Track(id)),
        divider(),
        chain_section(app, state, DeviceTarget::Track(id)),
        divider(),
        destructive_button("Remove track", Some(Message::Remove(Removal::Track(id)))),
    ]
    .into()
}

fn group_view<'a>(app: &'a App, state: &'a ProjectState, id: GroupId) -> Element<'a, Message> {
    let group = &state.groups[&id];
    let channel = MixerChannel::Group(id);
    let mut outputs = vec![Choice {
        value: OutputTarget::Parent,
        label: "Master".to_owned(),
    }];
    outputs.extend(
        routing_target_names(state, channel).map(|(other, name)| Choice {
            value: OutputTarget::Bus(other),
            label: name,
        }),
    );
    let current_output = outputs
        .iter()
        .find(|choice| choice.value == group.output)
        .cloned();
    let mixer = move |gain_db, pan| EditCommand::GroupSetMixer {
        group: id,
        gain_db,
        pan,
        mute: None,
        solo: None,
    };
    let volume = thin_slider(layout::VOLUME_RANGE_DB, group.gain_db, move |value| {
        Message::DragEdit("Group volume".to_owned(), mixer(Some(value), None))
    });
    let pan = thin_slider((-1.0, 1.0), group.pan, move |value| {
        Message::DragEdit("Group pan".to_owned(), mixer(None, Some(value)))
    });
    let levels = app
        .meters
        .get(&MeterKey::Group(id))
        .copied()
        .unwrap_or_default();

    column![
        header(Icon::Folder, &group.name, "Group", theme::TEXT_MUTED),
        Space::new().height(6),
        picker_row("Output", outputs, current_output, move |output| {
            Message::Edit(EditCommand::GroupSetOutput { group: id, output })
        }),
        property_row("Volume", value(gain_text(group.gain_db))),
        volume,
        property_row("Level", stereo_bar_meter(levels, 120)),
        property_row("Pan", value(pan_text(group.pan))),
        pan,
        divider(),
        sends_section(state, channel),
        feeds_section(state, channel),
        divider(),
        chain_section(app, state, DeviceTarget::Group(id)),
    ]
    .into()
}

/// None, then each channel of the device on its own, then each pair.
fn input_choices(device_channels: u16) -> Vec<Choice<Option<TrackInput>>> {
    let mono = (0..device_channels).map(|channel| Choice {
        value: Some(TrackInput {
            first_channel: channel,
            stereo: false,
        }),
        label: format!("In {}", channel + 1),
    });
    let stereo = (0..device_channels.saturating_sub(1))
        .step_by(2)
        .map(|channel| Choice {
            value: Some(TrackInput {
                first_channel: channel,
                stereo: true,
            }),
            label: format!("In {}+{}", channel + 1, channel + 2),
        });
    let none = Choice {
        value: None,
        label: "None".to_owned(),
    };
    std::iter::once(none).chain(mono).chain(stereo).collect()
}

/// The sound card input of the track and when to hear it. Without an open input device only
/// "None" is offered.
fn input_section<'a>(app: &'a App, state: &'a ProjectState, id: TrackId) -> Element<'a, Message> {
    let track = &state.tracks[&id];
    let device_channels = app
        .telemetry
        .as_ref()
        .and_then(|telemetry| telemetry.input.as_ref())
        .map_or(0, |input| input.channels.len() as u16);

    let inputs = input_choices(device_channels);
    let current_input = match inputs.iter().find(|choice| choice.value == track.input) {
        Some(choice) => Some(choice.clone()),
        None => track.input.map(|input| Choice {
            value: Some(input),
            label: "Unavailable".to_owned(),
        }),
    };

    let monitors = [
        (MonitorMode::Off, "Off"),
        (MonitorMode::Auto, "Auto"),
        (MonitorMode::On, "On"),
    ]
    .map(|(mode, label)| Choice {
        value: mode,
        label: label.to_owned(),
    })
    .to_vec();
    let current_monitor = monitors
        .iter()
        .find(|choice| choice.value == track.monitor)
        .cloned();

    column![
        picker_row("Input", inputs, current_input, move |input| {
            Message::Edit(EditCommand::TrackSetInput { track: id, input })
        }),
        picker_row("Monitor", monitors, current_monitor, move |mode| {
            Message::Edit(EditCommand::TrackSetMonitor { track: id, mode })
        }),
    ]
    .into()
}

/// The buses `from` may output or send to, with their names. Tracks that would make the signal
/// flow in a circle are left out, because choosing one would only fail.
fn routing_target_names(
    state: &ProjectState,
    from: MixerChannel,
) -> impl Iterator<Item = (TrackId, String)> + '_ {
    routing_targets(state, from)
        .into_iter()
        .map(|other| (other, state.tracks[&other].name.clone()))
}

fn feeds_how(outputs: bool, sends: bool) -> &'static str {
    match (outputs, sends) {
        (true, true) => "output, send",
        (true, false) => "output",
        _ => "send",
    }
}

/// The tracks that output or send to `id`, each a button that selects it. Empty for a track
/// that no other track feeds.
fn fed_by_section(state: &ProjectState, id: TrackId) -> Element<'_, Message> {
    let sources = bus_sources(state, id);
    if sources.is_empty() {
        return column![].into();
    }

    let mut list = column![section("Fed by", String::new())];
    for source in sources {
        let output = match source {
            MixerChannel::Track(track) => state.tracks[&track].output,
            MixerChannel::Group(group) => state.groups[&group].output,
        };
        let sends_here = state
            .routing
            .sends
            .iter()
            .any(|send| send.from == source && send.to_bus == id);
        let how = feeds_how(output == OutputTarget::Bus(id), sends_here);
        let icon = match source {
            MixerChannel::Track(track) => track_icon(state, track),
            MixerChannel::Group(_) => Icon::Folder,
        };
        let source_row = row![
            theme::icon(icon),
            theme::body(channel_name(state, source).to_owned()),
            Space::new().width(Length::Fill),
            theme::small(how),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let select = match source {
            MixerChannel::Track(track) => Message::SelectTrack(track),
            MixerChannel::Group(group) => Message::Groups(GroupMessage::Select(group)),
        };
        list = list.push(
            button(source_row)
                .width(Length::Fill)
                .height(ROW_HEIGHT)
                .padding([0, 4])
                .style(theme::flat_button(false))
                .on_press(select),
        );
    }
    list.push(Space::new().height(6)).into()
}

/// A device whose sidechain something feeds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Feed {
    pub device: DeviceId,
    pub name: String,
    /// The channel the device is on.
    pub place: String,
    /// The chain that feeds it, when the channel itself does not.
    pub chain: Option<String>,
}

pub(crate) fn feeds_from(state: &ProjectState, source: SidechainSource) -> Vec<Feed> {
    let chain = match source {
        SidechainSource::Chain(chain) => state.chains.get(&chain).map(|found| found.name.clone()),
        SidechainSource::Track(_) | SidechainSource::Group(_) => None,
    };
    sidechains_from(state, source)
        .into_iter()
        .filter_map(|edge| {
            let device = state.devices.get(&edge.to_device)?;
            Some(Feed {
                device: edge.to_device,
                name: device.name.clone(),
                place: device_place_name(state, edge.to_device),
                chain: chain.clone(),
            })
        })
        .collect()
}

/// What `channel` and the chains on it feed.
fn channel_feeds(state: &ProjectState, channel: MixerChannel) -> Vec<Feed> {
    let target = match channel {
        MixerChannel::Track(track) => DeviceTarget::Track(track),
        MixerChannel::Group(group) => DeviceTarget::Group(group),
    };
    let chains = chains_within(state, target)
        .into_iter()
        .map(|(chain, _)| SidechainSource::Chain(chain));
    std::iter::once(SidechainSource::from(channel))
        .chain(chains)
        .flat_map(|source| feeds_from(state, source))
        .collect()
}

/// The devices this channel triggers, each a button that shows it. Empty when there are none.
fn feeds_section(state: &ProjectState, channel: MixerChannel) -> Element<'_, Message> {
    let feeds = channel_feeds(state, channel);
    if feeds.is_empty() {
        return column![].into();
    }
    let count = feeds.len().to_string();
    let mut list = column![divider(), section("Feeds sidechains", count)];
    for feed in feeds {
        let Some(target) = state.chain_owner(feed.device) else {
            continue;
        };
        let device_row = row![
            theme::icon(Icon::Plug),
            clipped(theme::body(feed.name)),
            theme::small(feed.place),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let mut entry = column![device_row].spacing(2);
        if let Some(chain) = feed.chain {
            entry = entry.push(theme::small(format!("from the {chain} chain")));
        }
        let show = DockMessage::ShowDevice {
            target,
            device: feed.device,
        };
        list = list.push(
            button(entry)
                .width(Length::Fill)
                .padding([4, 4])
                .style(theme::flat_button(false))
                .on_press(Message::Dock(show)),
        );
    }
    list.into()
}

fn sends_section(state: &ProjectState, from: MixerChannel) -> Element<'_, Message> {
    let sends = sends_from(state, from);

    let free_targets: Vec<Choice<TrackId>> = routing_target_names(state, from)
        .filter(|(other, _)| sends.iter().all(|send| send.to_bus != *other))
        .map(|(other, name)| Choice {
            value: other,
            label: name,
        })
        .collect();

    let mut title = row![
        text("Sends")
            .size(theme::LABEL_SIZE)
            .font(theme::SEMIBOLD_FONT),
        Space::new().width(Length::Fill)
    ]
    .height(HEADER_HEIGHT)
    .align_y(Alignment::Center);
    if !free_targets.is_empty() {
        title = title.push(
            dropdown(free_targets, None::<Choice<TrackId>>, move |choice| {
                Message::Edit(EditCommand::RoutingAddSend {
                    from,
                    to_bus: choice.value,
                    gain_db: 0.0,
                    pre_fader: false,
                })
            })
            .placeholder("Add send")
            .icon(Icon::Plus)
            .text_size(theme::LABEL_SIZE)
            .font(theme::BODY_FONT),
        );
    }

    let mut list = column![title];
    for send in sends {
        list = list.push(send_block(state, send));
    }
    list.into()
}

fn send_block<'a>(state: &'a ProjectState, send: &SendEdge) -> Element<'a, Message> {
    let (from, bus, pre_fader) = (send.from, send.to_bus, send.pre_fader);
    let set_send = move |gain_db, pre_fader| EditCommand::RoutingSetSend {
        from,
        to_bus: bus,
        gain_db,
        pre_fader,
    };
    let gain = thin_slider(layout::VOLUME_RANGE_DB, send.gain_db, move |value| {
        Message::DragEdit("Change send".to_owned(), set_send(Some(value), None))
    });
    let state_label = if pre_fader { "On" } else { "Off" };
    let pre_fader_toggle = action_button(
        state_label,
        Some(Message::Edit(set_send(None, Some(!pre_fader)))),
    );

    let remove = theme::icon_button(
        Icon::X,
        theme::flat_button(false),
        Some(Message::Edit(EditCommand::RoutingRemoveSend {
            from,
            to_bus: bus,
        })),
    );
    column![
        property_row(
            state.tracks[&bus].name.clone(),
            row![value(gain_text(send.gain_db)), remove]
                .spacing(4)
                .align_y(Alignment::Center),
        ),
        gain,
        row![
            theme::label("Pre-fader").width(Length::Fill),
            pre_fader_toggle,
        ]
        .align_y(Alignment::Center),
    ]
    .into()
}

/// The list's rows are one width, beside a gutter for its scrollbar.
const CHAIN_GUTTER: f32 = 12.0;
const CHAIN_ROW_WIDTH: f32 = layout::INSPECTOR_WIDTH - 2.0 * PADDING - CHAIN_GUTTER;
const CHAIN_ROW_GAP: f32 = 4.0;
/// Five and a half rows, so that a longer list visibly goes on.
const CHAIN_MAX_HEIGHT: f32 = 5.5 * SLOT_HEIGHT + 5.0 * CHAIN_ROW_GAP;
const CHAIN_FADE: f32 = 24.0;
const GENERATOR_ROW_HEIGHT: f32 = 24.0;

pub fn chain_list_id() -> iced::widget::Id {
    iced::widget::Id::new("inspector-chain")
}

/// The top of the `index`th effect in the list.
pub(crate) fn chain_row_start(index: usize) -> f32 {
    index as f32 * (SLOT_HEIGHT + CHAIN_ROW_GAP)
}

/// The height of every row of `effects` together.
pub(crate) fn chain_rows_height(effects: usize) -> f32 {
    (chain_row_start(effects) - CHAIN_ROW_GAP).max(0.0)
}

pub(crate) fn chain_list_height(effects: usize) -> f32 {
    chain_rows_height(effects).min(CHAIN_MAX_HEIGHT)
}

/// The instruments the list shows under a track's container: the rows of the piano roll's
/// list. A plain instrument has its own row above and lists none.
pub(crate) fn listed_instruments(state: &ProjectState, track: TrackId) -> Vec<InstrumentRow> {
    if instrument_container(state, track).is_none() {
        return Vec::new();
    }
    instruments::rows(state, track)
}

/// The generator of a track pinned above the effects, which scroll once there are many. A
/// group has effects only.
fn chain_section<'a>(
    app: &'a App,
    state: &'a ProjectState,
    target: DeviceTarget,
) -> Element<'a, Message> {
    let generator = generator_of(state, target).and_then(|found| state.devices.get(&found));
    let effects: Vec<&DeviceInstance> = chain_of(state, target)
        .unwrap_or_default()
        .iter()
        .filter_map(|found| state.devices.get(found))
        .filter(|device| device.category() == DeviceCategory::Effect)
        .collect();

    let (track, title) = match target {
        DeviceTarget::Track(track) => (Some(track), "Chain"),
        DeviceTarget::Master | DeviceTarget::Group(_) | DeviceTarget::Chain(_) => (None, "Effects"),
    };
    let instruments = track.map_or_else(Vec::new, |track| listed_instruments(state, track));
    let count = match (instruments.len(), effects.len()) {
        (several @ 2.., _) => format!("{several} instruments"),
        (_, 1) => "1 effect".to_owned(),
        (_, count) => format!("{count} effects"),
    };
    let mut content = column![section(title, count)];
    if let Some(generator) = generator
        && let Some(track) = track
    {
        content = content.push(generator_row(app, state, track, generator));
        content = content.push(Space::new().height(CHAIN_ROW_GAP));
    }
    if !instruments.is_empty() || !effects.is_empty() {
        content = content.push(effect_list(app, state, target, &instruments, &effects));
    }
    if effects.is_empty() {
        content = content.push(theme::label("No effects"));
    }
    content.into()
}

fn show_device(target: DeviceTarget, device: &DeviceInstance) -> Message {
    Message::Dock(DockMessage::ShowDevice {
        target,
        device: device.id,
    })
}

fn generator_row<'a>(
    app: &App,
    state: &ProjectState,
    track: TrackId,
    device: &'a DeviceInstance,
) -> Element<'a, Message> {
    let color = track_color(state, track);
    let (background, ink) = if device.bypassed {
        (mix(color, theme::PANEL, 0.36), theme::TEXT)
    } else {
        (color, theme::TEXT_ON_COLOR)
    };
    let selected = app.view.selected_device == Some(device.id);
    let name = container(
        text(device.name.as_str())
            .size(theme::LABEL_SIZE)
            .font(theme::SEMIBOLD_FONT)
            .color(ink)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true);
    let dot_color = if device.bypassed {
        theme::LINE
    } else {
        theme::PLAY
    };
    let dot = container(Space::new())
        .width(6)
        .height(6)
        .style(theme::rounded(dot_color, 3.0));
    let well = container(dot)
        .center(12)
        .style(theme::rounded(theme::TEXT_ON_COLOR, 6.0));
    let content = row![
        Space::new().width(layout::GENERATOR_EDGE_WIDTH),
        theme::icon(Icon::Piano).color(ink),
        name,
        well,
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    button(content)
        .padding(Padding {
            right: 8.0,
            ..Padding::ZERO
        })
        .width(CHAIN_ROW_WIDTH)
        .height(GENERATOR_ROW_HEIGHT)
        .style(move |_, _| button::Style {
            background: Some(background.into()),
            text_color: ink,
            border: iced::Border {
                color: theme::TEXT,
                width: if selected { 2.0 } else { 0.0 },
                radius: 6.0.into(),
            },
            ..button::Style::default()
        })
        .on_press(show_device(DeviceTarget::Track(track), device))
        .into()
}

fn effect_list<'a>(
    app: &App,
    state: &ProjectState,
    target: DeviceTarget,
    instruments: &[InstrumentRow],
    effects: &[&DeviceInstance],
) -> Element<'a, Message> {
    let mut rows = column![].spacing(CHAIN_ROW_GAP);
    // Only a track has instruments to open.
    let open = match target {
        DeviceTarget::Track(track) => {
            instrument_container(state, track).and_then(|(id, _)| app.open_chain(id))
        }
        DeviceTarget::Master | DeviceTarget::Group(_) | DeviceTarget::Chain(_) => None,
    };
    for instrument in instruments {
        let lit = open.filter(|chain| instrument.chains.contains(chain));
        let Some(chain) = lit.or_else(|| instrument.chains.first().copied()) else {
            continue;
        };
        rows = rows.push(effect_slot(
            &format!("{}  {}", instrument.number, instrument.name),
            instrument.mute,
            lit.is_some(),
            CHAIN_ROW_WIDTH,
            instrument.color,
            theme::RAISED,
            theme::LABEL_SIZE,
            Message::Dock(DockMessage::OpenChain(chain)),
        ));
    }
    for device in effects {
        rows = rows.push(effect_slot(
            &device.name,
            device.bypassed,
            app.view.selected_device == Some(device.id),
            CHAIN_ROW_WIDTH,
            slot_edge(state, device, target),
            theme::RAISED,
            theme::LABEL_SIZE,
            show_device(target, device),
        ));
    }
    let height = chain_list_height(instruments.len() + effects.len());
    let width = CHAIN_ROW_WIDTH + CHAIN_GUTTER;
    let list = scrollable(rows)
        .id(chain_list_id())
        .on_scroll(|viewport| {
            Message::Dock(DockMessage::ChainScrolled(viewport.absolute_offset().y))
        })
        .direction(Direction::Vertical(
            Scrollbar::new().width(6).scroller_width(6).margin(3),
        ))
        .width(width)
        .height(height);

    let content_height = chain_rows_height(instruments.len() + effects.len());
    let offset = clamped_scroll(app.view.chain_scroll, content_height, height);
    let more_above = offset > 0.5;
    let more_below = offset + height < content_height - 0.5;
    // Both fades are always stacked, so scrolling never rebuilds the list.
    stack![
        list,
        column![
            fade(more_above, true),
            Space::new().height(Length::Fill),
            fade(more_below, false),
        ]
        .width(CHAIN_ROW_WIDTH)
        .height(height),
    ]
    .into()
}

/// A shade into the panel over the edge of the list that has more rows beyond it.
fn fade<'a>(shown: bool, top: bool) -> Element<'a, Message> {
    let solid = if shown {
        theme::PANEL
    } else {
        Color::TRANSPARENT
    };
    let clear = Color { a: 0.0, ..solid };
    let (from, to) = if top { (solid, clear) } else { (clear, solid) };
    container(Space::new())
        .width(Length::Fill)
        .height(CHAIN_FADE)
        .style(move |_| container::Style {
            // Half a turn points the gradient downwards.
            background: Some(iced::Background::Gradient(
                iced::gradient::Linear::new(iced::Radians::PI)
                    .add_stop(0.0, from)
                    .add_stop(1.0, to)
                    .into(),
            )),
            ..container::Style::default()
        })
        .into()
}

/// What the inspector says about a clip. Only an audio clip has a gain to set.
fn clip_properties<'a>(state: &ProjectState, clip_id: ClipId, clip: &Clip) -> Element<'a, Message> {
    match clip {
        Clip::Audio(audio) => {
            let asset = &state.assets[&audio.asset];
            let clip_gain = thin_slider(CLIP_GAIN_RANGE, audio.gain_db, move |value| {
                Message::DragEdit(
                    "Clip gain".to_owned(),
                    EditCommand::ClipSetGain {
                        clip: clip_id,
                        gain_db: value,
                    },
                )
            });
            column![
                property_row("Source", long_value(clip_file_name(&asset.path))),
                property_row(
                    "Source start",
                    value(seconds_text(audio.source_start, asset.sample_rate))
                ),
                property_row(
                    "Length",
                    value(seconds_text(audio.source_length, asset.sample_rate))
                ),
                property_row("Clip gain", value(gain_text(audio.gain_db))),
                clip_gain,
            ]
            .into()
        }
        Clip::Midi(midi) => column![
            property_row("Length", value(format!("{} ticks", midi.length))),
            property_row(
                "Notes",
                value(
                    midi.parts
                        .values()
                        .map(|part| part.notes.len())
                        .sum::<usize>()
                        .to_string()
                )
            ),
        ]
        .into(),
        Clip::Empty(empty) => property_row(
            "Length",
            value(seconds_text(
                empty.length_samples,
                state.project_sample_rate,
            )),
        ),
    }
}

fn clip_icon(clip: &Clip) -> Icon {
    match clip {
        Clip::Midi(_) => Icon::Piano,
        Clip::Audio(_) | Clip::Empty(_) => Icon::AudioWaveform,
    }
}

fn placement_view(state: &ProjectState, id: PlacementId) -> Element<'_, Message> {
    let placement = &state.placements[&id];
    let clip_id = placement.clip;
    let clip = &state.clips[&clip_id];
    let clip_name = match clip {
        Clip::Audio(audio) => clip_label(&state.assets[&audio.asset].path).to_owned(),
        Clip::Midi(_) => "MIDI".to_owned(),
        Clip::Empty(_) => "Empty".to_owned(),
    };

    let tracks: Vec<Choice<TrackId>> = state
        .tracks_in_order()
        .iter()
        .filter(|track| state.tracks[*track].kind.accepts(clip))
        .map(|track| Choice {
            value: *track,
            label: state.tracks[track].name.clone(),
        })
        .collect();
    let current_track = tracks
        .iter()
        .find(|choice| choice.value == placement.track)
        .cloned();
    let start = placement.range.start;
    let signatures = &state.time_signatures;

    let others = other_placements_of_clip(state, clip_id, id);
    let remove_clip = destructive_button(
        "Remove clip",
        (other_placements_of_clip(state, clip_id, id) == 0).then_some(Message::DeleteClip(clip_id)),
    );
    let remove_clip: Element<'_, Message> = if others == 0 {
        remove_clip.into()
    } else {
        tooltip(
            remove_clip,
            container(theme::small(format!("Used by {others} other placement(s)")))
                .padding(6)
                .style(theme::card(theme::RAISED, 6.0)),
            tooltip::Position::Top,
        )
        .into()
    };

    column![
        header(clip_icon(clip), &clip_name, "Placement", theme::TEXT_MUTED),
        Space::new().height(6),
        section("Clip", format!("Used by {} placement(s)", others + 1)),
        clip_properties(state, clip_id, clip),
        divider(),
        section("Placement", "On track".to_owned()),
        picker_row("Track", tracks, current_track, move |track| {
            Message::Edit(EditCommand::PlacementMove {
                placement: id,
                start,
                track: Some(track),
                sub_track: placement.sub_track.filter(|_| track == placement.track),
            })
        }),
        // Only a clip on a sub-track says which row it is on.
        match placement
            .sub_track
            .and_then(|sub_track| state.sub_tracks.get(&sub_track))
        {
            Some(sub_track) => property_row("Row", long_value(&sub_track.name)),
            None => Space::new().into(),
        },
        property_row(
            "Start",
            value(bar_beat_sixteenth(signatures, placement.range.start).to_string())
        ),
        property_row(
            "End",
            value(bar_beat_sixteenth(signatures, placement.range.end).to_string())
        ),
        divider(),
        destructive_button(
            "Remove placement",
            Some(Message::Edit(EditCommand::PlacementRemove {
                placement: id
            })),
        ),
        Space::new().height(6),
        remove_clip,
    ]
    .into()
}

#[cfg(test)]
mod tests {
    use daw_model::{
        ChainId, DeviceId, DeviceKind, DeviceTarget, EditCommand, ExternalDevice, MixerChannel,
        OutputTarget, PluginInfo, ProjectState, Track, TrackId, TrackKind,
    };
    use tempfile::TempDir;

    use super::{channel_feeds, ellipsize_end, ellipsize_middle, routing_target_names};
    use crate::app::tests::{add_chain, app_with_project, edit};
    use crate::app::{App, Message};

    fn state(app: &App) -> &ProjectState {
        app.session.as_ref().unwrap().state()
    }

    fn add_track(app: &mut App, name: &str) -> TrackId {
        let command = EditCommand::TrackAdd {
            name: name.to_owned(),
            output: Default::default(),
            kind: TrackKind::Audio,
        };
        TrackId::new(edit(app, command).unwrap())
    }

    /// A plugin that is not installed, which takes a sidechain all the same.
    fn plugin(app: &mut App, target: DeviceTarget) -> DeviceId {
        let info: PluginInfo = serde_json::from_value(serde_json::json!({
            "id": "test.absent", "name": "Absent", "vendor": "", "version": "1",
            "description": "", "role": "effect", "features": [],
            "format": "clap", "bundle_path": "/x.clap", "audio_inputs": [], "audio_outputs": [],
            "receives_midi": false, "has_gui": false, "params": [],
        }))
        .unwrap();
        let device = ExternalDevice::new(&info, daw_model::DeviceCategory::Effect);
        let command = EditCommand::DeviceInsert {
            target,
            index: None,
            name: None,
            device: DeviceKind::External(device),
        };
        DeviceId::new(edit(app, command).unwrap())
    }

    /// A drum track with a container, whose chain and the track itself both trigger something
    /// on a bass track, the chain's receiver inside a folded container.
    fn triggering(app: &mut App) -> (TrackId, ChainId, DeviceId, DeviceId) {
        let drums = add_track(app, "Drums");
        let bass = add_track(app, "Bass");
        let container = |app: &mut App, track| {
            let command = EditCommand::ContainerAdd {
                target: DeviceTarget::Track(track),
                index: None,
                name: None,
            };
            DeviceId::new(edit(app, command).unwrap())
        };
        let kit = container(app, drums);
        let kick = add_chain(app, kit, "Kick", None, None);
        let rack = container(app, bass);
        let inside = add_chain(app, rack, "Wet", None, None);
        let deep = plugin(app, DeviceTarget::Chain(inside));
        let plain = plugin(app, DeviceTarget::Track(bass));
        for (to_device, from) in [
            (plain, daw_model::SidechainSource::Track(drums)),
            (deep, daw_model::SidechainSource::Chain(kick)),
        ] {
            let command = EditCommand::RoutingSetSidechain {
                to_device,
                port: 1,
                from,
                pre_fader: true,
            };
            edit(app, command);
        }
        (drums, kick, plain, deep)
    }

    #[test]
    fn the_inspector_lists_what_a_track_and_its_chains_feed() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (drums, _, plain, deep) = triggering(&mut app);

        let feeds = channel_feeds(state(&app), MixerChannel::Track(drums));

        let shown: Vec<_> = feeds
            .iter()
            .map(|feed| (feed.device, feed.place.as_str(), feed.chain.as_deref()))
            .collect();
        assert_eq!(shown[0], (plain, "Bass", None));
        assert_eq!((shown[1].0, shown[1].2), (deep, Some("Kick")));
        assert_eq!(shown.len(), 2);
        drop(app.update(Message::SelectTrack(drums)));
        drop(app.view());
    }

    #[test]
    fn pressing_an_entry_opens_the_device() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (drums, _, _, deep) = triggering(&mut app);
        drop(app.update(Message::SelectTrack(drums)));
        let target = state(&app).chain_owner(deep).unwrap();

        let show = crate::dock::DockMessage::ShowDevice {
            target,
            device: deep,
        };
        drop(app.update(Message::Dock(show)));

        let DeviceTarget::Chain(chain) = target else {
            panic!("inside a container");
        };
        let container = state(&app).container_of(chain).unwrap();
        let track = state(&app).chain_owner(container).unwrap();
        assert_eq!(app.view.dock_target, Some(track), "the bass track");
        assert_eq!(app.view.open_chains.get(&container), Some(&chain), "opened");
    }

    #[test]
    fn the_chain_list_grows_with_its_effects_up_to_five_and_a_half() {
        assert_eq!(super::chain_list_height(0), 0.0);
        assert_eq!(super::chain_list_height(1), 22.0);
        assert_eq!(super::chain_list_height(5), 126.0);
        assert_eq!(super::chain_list_height(6), 141.0);
        assert_eq!(super::chain_list_height(20), 141.0);
    }

    #[test]
    fn middle_ellipsis_keeps_the_extension() {
        assert_eq!(ellipsize_middle("short.wav", 20), "short.wav");
        let cut = ellipsize_middle("me_birds_offeather_rec_tuned.wav", 20);
        assert_eq!(cut.chars().count(), 20);
        assert!(cut.ends_with("tuned.wav"));
    }

    #[test]
    fn end_ellipsis_fits_the_limit() {
        assert_eq!(ellipsize_end("Track 1", 16), "Track 1");
        assert_eq!(
            ellipsize_end("Rhythm guitar left double", 16)
                .chars()
                .count(),
            16
        );
    }

    #[test]
    fn the_output_choices_leave_out_tracks_that_feed_the_track() {
        let mut state = ProjectState::new(48_000, 120.0).unwrap();
        let mut add = |name: &str| {
            let id = TrackId::new(state.allocate_id());
            state
                .tracks
                .insert(id, Track::new(name.to_owned(), OutputTarget::Parent));
            state.layout.push(daw_model::LayoutItem::Track(id));
            id
        };
        let (drums, bus, other) = (add("Drums"), add("Bus"), add("Other"));
        state.tracks.get_mut(&drums).unwrap().output = OutputTarget::Bus(bus);

        let names = |track| -> Vec<String> {
            routing_target_names(&state, daw_model::MixerChannel::Track(track))
                .map(|(_, name)| name)
                .collect()
        };

        assert_eq!(names(bus), ["Other"]);
        assert_eq!(names(drums), ["Bus", "Other"]);
        assert_eq!(names(other), ["Drums", "Bus"]);
    }

    #[test]
    fn inputs_offer_none_each_channel_and_each_whole_pair() {
        let labels = |channels| -> Vec<String> {
            super::input_choices(channels)
                .into_iter()
                .map(|choice| choice.label)
                .collect()
        };

        assert_eq!(labels(0), ["None"]);
        assert_eq!(labels(3), ["None", "In 1", "In 2", "In 3", "In 1+2"]);
    }

    #[test]
    fn a_feeding_track_says_how_it_feeds() {
        assert_eq!(super::feeds_how(true, true), "output, send");
        assert_eq!(super::feeds_how(true, false), "output");
        assert_eq!(super::feeds_how(false, true), "send");
    }

    #[test]
    fn pan_reads_as_a_side_and_a_percentage() {
        assert_eq!(super::pan_text(0.001), "Center");
        assert_eq!(super::pan_text(-0.5), "L 50");
        assert_eq!(super::pan_text(1.0), "R 100");
    }
}
