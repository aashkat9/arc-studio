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
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, border};

use crate::app::{App, Message, MeterKey};
use crate::dock::device_card::mix;
use crate::dock::external_card::clipped;
use crate::dock::piano_roll::instruments::{self, InstrumentRow, instrument_container};
use crate::dock::{DockMessage, chain_of, clamped_scroll, generator_of, slot_edge};
use crate::layout;
use crate::theme::{self, Icon};
use crate::track_style::{clip_file_name, clip_label, track_color, track_icon};
use crate::widgets::dropdown::dropdown;
use crate::widgets::meter::small_bar_meter;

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

/// Characters that fit in a value that runs to the panel's edge, at the label size.
const VALUE_CHARS: usize = 22;
/// Characters that fit in a picker before its chevron.
const PICKER_CHARS: usize = 16;
/// Characters that fit in the header beside its icon, at the heading size.
const TITLE_CHARS: usize = 19;
const PADDING: f32 = 12.0;
/// What is inside the padding, less the rule at the panel's left.
const CONTENT_WIDTH: f32 = layout::INSPECTOR_WIDTH - 2.0 * PADDING;
/// The columns of a row: its label, its control and the control's value.
const LABEL_WIDTH: f32 = 50.0;
const VALUE_WIDTH: f32 = 50.0;
const COLUMN_GAP: f32 = 4.0;
const CONTROL_WIDTH: f32 = CONTENT_WIDTH - LABEL_WIDTH;
const SLIDER_WIDTH: f32 = CONTROL_WIDTH - COLUMN_GAP - VALUE_WIDTH;
const ROW_HEIGHT: f32 = 24.0;
const HEADER_HEIGHT: f32 = 24.0;
const TITLE_HEIGHT: f32 = 16.0;
const SEND_HEIGHT: f32 = 20.0;
/// Between two pickers, and between the last of them and what follows.
const PICKER_GAP: f32 = 6.0;
const GAP: f32 = 8.0;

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
    // What scrolls, and the removing that stays at the bottom.
    let (body, removing) = match inspected(app) {
        Some((state, Inspected::Placement(placement))) => placement_view(state, placement),
        Some((state, Inspected::Track(track))) => track_view(app, state, track),
        Some((state, Inspected::Group(group))) => (group_view(app, state, group), None),
        None => (theme::label("Nothing selected").into(), None),
    };
    // One pixel less on the right leaves room for the rule on the left.
    let sides = Padding {
        top: 0.0,
        right: PADDING - 1.0,
        bottom: 0.0,
        left: PADDING,
    };
    let padded = container(body).padding(Padding {
        top: 10.0,
        bottom: 9.0,
        ..sides
    });
    let thin = Scrollbar::new().width(4).scroller_width(4).margin(2);
    let mut content = column![
        scrollable(padded)
            .direction(Direction::Vertical(thin))
            .width(Length::Fill)
            .height(Length::Fill),
    ];
    if let Some(removing) = removing {
        content = content.push(container(removing).padding(Padding {
            bottom: 9.0,
            ..sides
        }));
    }
    let panel = container(content)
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

/// An icon on a tile of the inspected thing's color, and its name. `shown` is the name as it
/// fits, and a tooltip holds the whole of a shortened one.
fn header<'a>(icon: Icon, title: &str, shown: String, tint: Color) -> Element<'a, Message> {
    let name = with_full_text(
        theme::heading(shown.clone()).wrapping(text::Wrapping::None),
        title,
        &shown,
    );
    let glyph = theme::icon(icon)
        .size(theme::SMALL_GLYPH_SIZE)
        .color(theme::TEXT_ON_COLOR);
    let tile = container(glyph)
        .center(HEADER_HEIGHT)
        .style(theme::rounded(tint, 6.0));
    row![tile, container(name).width(Length::Fill).clip(true)]
        .spacing(GAP)
        .height(HEADER_HEIGHT)
        .align_y(Alignment::Center)
        .into()
}

/// A section title, with whatever stands at its right.
fn section<'a>(title: &'static str, note: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    row![
        text(title)
            .size(theme::LABEL_SIZE)
            .font(theme::SEMIBOLD_FONT),
        Space::new().width(Length::Fill),
        note.into()
    ]
    .height(TITLE_HEIGHT)
    .align_y(Alignment::Center)
    .into()
}

fn count<'a>(count: usize) -> Element<'a, Message> {
    theme::small(count.to_string()).into()
}

/// A white value.
fn value<'a>(content: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    text(content)
        .size(theme::LABEL_SIZE)
        .font(theme::BODY_FONT)
        .wrapping(text::Wrapping::None)
        .into()
}

/// A value that may be long: cut in the middle, full text in a tooltip.
fn long_value<'a>(full: &str) -> Element<'a, Message> {
    let shown = ellipsize_middle(full, VALUE_CHARS);
    with_full_text(value(shown.clone()), full, &shown)
}

/// A row with a muted label in the first column and `shown` in the second.
fn property_row<'a>(
    name: impl text::IntoFragment<'a>,
    shown: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    row![
        theme::label(name)
            .width(LABEL_WIDTH)
            .wrapping(text::Wrapping::None),
        shown.into()
    ]
    .height(ROW_HEIGHT)
    .align_y(Alignment::Center)
    .into()
}

/// A property row whose value is chosen from a list.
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
        .font(theme::BODY_FONT)
        .padding_of(theme::BOXED_PICKER_PADDING)
        .width(Length::Fill);
    property_row(name, theme::picker_box(picker, CONTROL_WIDTH))
}

/// A slider in the control column and what it reads at the panel's edge.
fn slider_row<'a>(
    name: impl text::IntoFragment<'a>,
    range: (f32, f32),
    current: f32,
    shown: String,
    on_change: impl Fn(f32) -> Message + 'a,
) -> Element<'a, Message> {
    let control = slider(
        range.0..=range.1,
        current.clamp(range.0, range.1),
        on_change,
    )
    .step(0.1_f32)
    .on_release(Message::EndGesture)
    .style(theme::inspector_slider)
    .width(SLIDER_WIDTH);
    let shown = container(value(shown)).align_right(VALUE_WIDTH);
    property_row(
        name,
        row![control, shown]
            .spacing(COLUMN_GAP)
            .align_y(Alignment::Center),
    )
}

/// The volume slider, the level under it and the pan slider of a channel.
fn mixer_rows<'a>(
    app: &App,
    meter: MeterKey,
    gain_db: f32,
    pan: f32,
    on_volume: impl Fn(f32) -> Message + 'a,
    on_pan: impl Fn(f32) -> Message + 'a,
) -> Element<'a, Message> {
    let levels = app.meters.get(&meter).copied().unwrap_or_default();
    column![
        slider_row(
            "Volume",
            layout::VOLUME_RANGE_DB,
            gain_db,
            gain_text(gain_db),
            on_volume,
        ),
        row![
            Space::new().width(LABEL_WIDTH),
            small_bar_meter(levels, SLIDER_WIDTH),
        ],
        Space::new().height(COLUMN_GAP),
        slider_row("Pan", (-1.0, 1.0), pan, pan_text(pan), on_pan),
    ]
    .into()
}

/// The 1 px line between two sections.
fn divider<'a>() -> Element<'a, Message> {
    container(
        container(Space::new())
            .width(Length::Fill)
            .height(1)
            .style(theme::zone(theme::LINE)),
    )
    .padding([9, 0])
    .into()
}

/// Removes something: red words, raised only under the pointer.
fn remove_button<'a>(label: &'static str, on_press: Option<Message>) -> Element<'a, Message> {
    button(theme::centered(text(label).size(theme::LABEL_SIZE)))
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .padding(0)
        .style(|_, status| {
            let text_color = match status {
                button::Status::Disabled => theme::TEXT_MUTED,
                _ => theme::RECORD,
            };
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: hovered.then_some(Background::Color(theme::RAISED)),
                text_color,
                border: border::rounded(6.0),
                ..button::Style::default()
            }
        })
        .on_press_maybe(on_press)
        .into()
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

fn track_view<'a>(
    app: &'a App,
    state: &'a ProjectState,
    id: TrackId,
) -> (Element<'a, Message>, Option<Element<'a, Message>>) {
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
    let mixer_rows = mixer_rows(
        app,
        MeterKey::Track(id),
        track.gain_db,
        track.pan,
        move |value| Message::DragEdit("Track volume".to_owned(), mixer(Some(value), None)),
        move |value| Message::DragEdit("Track pan".to_owned(), mixer(None, Some(value))),
    );
    let mut pickers = column![].spacing(PICKER_GAP);
    if track.kind == TrackKind::Audio {
        pickers = pickers.push(input_section(app, state, id));
    }
    pickers = pickers.push(picker_row(
        "Output",
        outputs,
        current_output,
        move |output| Message::Edit(EditCommand::TrackSetOutput { track: id, output }),
    ));

    let channel = MixerChannel::Track(id);
    let mut body = column![
        header(
            track_icon(state, id),
            &track.name,
            ellipsize_end(&track.name, TITLE_CHARS),
            track_color(state, id),
        ),
        Space::new().height(12),
        pickers,
        Space::new().height(GAP),
        mixer_rows,
        divider(),
        sends_section(state, channel),
    ];
    if !bus_sources(state, id).is_empty() {
        body = body.push(divider()).push(fed_by_section(state, id));
    }
    if !channel_feeds(state, channel).is_empty() {
        body = body.push(divider()).push(feeds_section(state, channel));
    }
    let body = body
        .push(divider())
        .push(chain_section(app, state, DeviceTarget::Track(id)));
    let remove = remove_button("Remove track", Some(Message::Remove(Removal::Track(id))));
    (body.into(), Some(remove))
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

    let mut body = column![
        header(
            Icon::Folder,
            &group.name,
            ellipsize_end(&group.name, TITLE_CHARS),
            theme::TEXT_MUTED,
        ),
        Space::new().height(12),
        picker_row("Output", outputs, current_output, move |output| {
            Message::Edit(EditCommand::GroupSetOutput { group: id, output })
        }),
        Space::new().height(GAP),
        mixer_rows(
            app,
            MeterKey::Group(id),
            group.gain_db,
            group.pan,
            move |value| Message::DragEdit("Group volume".to_owned(), mixer(Some(value), None)),
            move |value| Message::DragEdit("Group pan".to_owned(), mixer(None, Some(value))),
        ),
        divider(),
        sends_section(state, channel),
    ];
    if !channel_feeds(state, channel).is_empty() {
        body = body.push(divider()).push(feeds_section(state, channel));
    }
    body.push(divider())
        .push(chain_section(app, state, DeviceTarget::Group(id)))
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
    .map(|(mode, label)| theme::Segment {
        label,
        on: mode == track.monitor,
        on_press: Some(Message::Edit(EditCommand::TrackSetMonitor {
            track: id,
            mode,
        })),
        hint: None,
    });

    column![
        picker_row("Input", inputs, current_input, move |input| {
            Message::Edit(EditCommand::TrackSetInput { track: id, input })
        }),
        property_row("Monitor", theme::segmented(CONTROL_WIDTH, monitors)),
    ]
    .spacing(PICKER_GAP)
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

/// A row that names another channel or device and opens it. `detail` is a second, muted line.
fn link_row<'a>(
    name: String,
    place: String,
    detail: Option<String>,
    on_press: Message,
) -> Element<'a, Message> {
    let line = row![
        clipped(text(name).size(theme::LABEL_SIZE)),
        theme::small(place).color(theme::TEXT_SOFT),
    ]
    .spacing(GAP)
    .align_y(Alignment::Center);
    let height = if detail.is_some() { 36.0 } else { ROW_HEIGHT };
    let mut lines = column![line];
    if let Some(detail) = detail {
        lines = lines.push(theme::small(detail));
    }
    button(container(lines).center_y(Length::Fill))
        .width(Length::Fill)
        .height(height)
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 12.0,
        })
        .style(theme::chain_slot(false, theme::RAISED))
        .on_press(on_press)
        .into()
}

/// A title with its count over the rows it counts.
fn link_list<'a>(title: &'static str, rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    column![
        section(title, count(rows.len())),
        Space::new().height(PICKER_GAP),
        column(rows).spacing(COLUMN_GAP),
    ]
    .into()
}

/// The tracks that output or send to `id`, each a button that selects it.
fn fed_by_section(state: &ProjectState, id: TrackId) -> Element<'_, Message> {
    let rows = bus_sources(state, id)
        .into_iter()
        .map(|source| {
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
            let select = match source {
                MixerChannel::Track(track) => Message::SelectTrack(track),
                MixerChannel::Group(group) => Message::Groups(GroupMessage::Select(group)),
            };
            let name = channel_name(state, source).to_owned();
            link_row(name, how.to_owned(), None, select)
        })
        .collect();
    link_list("Fed by", rows)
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

/// The devices this channel triggers, each a button that shows it.
fn feeds_section(state: &ProjectState, channel: MixerChannel) -> Element<'_, Message> {
    let rows = channel_feeds(state, channel)
        .into_iter()
        .filter_map(|feed| {
            let target = state.chain_owner(feed.device)?;
            let show = DockMessage::ShowDevice {
                target,
                device: feed.device,
            };
            let chain = feed.chain.map(|chain| format!("from the {chain} chain"));
            Some(link_row(feed.name, feed.place, chain, Message::Dock(show)))
        })
        .collect();
    link_list("Feeds sidechains", rows)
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

    let words = if free_targets.is_empty() {
        "No bus to send to"
    } else {
        "Add send"
    };
    let any = !free_targets.is_empty();
    let add = dropdown(free_targets, None::<Choice<TrackId>>, move |choice| {
        Message::Edit(EditCommand::RoutingAddSend {
            from,
            to_bus: choice.value,
            gain_db: 0.0,
            pre_fader: false,
        })
    })
    .icon(Icon::Plus)
    .text_size(theme::LABEL_SIZE)
    .font(theme::BODY_FONT)
    .padding_of(Padding::ZERO)
    .enabled(any);
    let add = theme::hint(add, words, tooltip::Position::Left);

    let mut list = column![section("Sends", add)];
    for send in sends {
        list = list
            .push(Space::new().height(PICKER_GAP))
            .push(send_block(state, send));
    }
    list.into()
}

/// A send as its bus's name with its tap and removal, over its level.
fn send_block<'a>(state: &'a ProjectState, send: &SendEdge) -> Element<'a, Message> {
    let (from, bus, pre_fader) = (send.from, send.to_bus, send.pre_fader);
    let set_send = move |gain_db, pre_fader| EditCommand::RoutingSetSend {
        from,
        to_bus: bus,
        gain_db,
        pre_fader,
    };
    let tap = button(theme::centered(text("Pre").size(theme::SMALL_SIZE)))
        .width(30)
        .height(SEND_HEIGHT)
        .padding(0)
        .style(move |_, status| {
            let lit = pre_fader || matches!(status, button::Status::Hovered);
            button::Style {
                background: Some(Background::Color(if pre_fader {
                    theme::SELECTED_REST
                } else {
                    theme::RAISED
                })),
                text_color: if lit { theme::TEXT } else { theme::TEXT_MUTED },
                border: border::rounded(4.0),
                ..button::Style::default()
            }
        })
        .on_press(Message::Edit(set_send(None, Some(!pre_fader))));
    let words = if pre_fader {
        "Pre-fader: on"
    } else {
        "Pre-fader: off"
    };
    let glyph = theme::icon(Icon::X)
        .size(theme::SMALL_GLYPH_SIZE)
        .color(theme::TEXT_MUTED);
    let remove = button(theme::centered(glyph))
        .width(SEND_HEIGHT)
        .height(SEND_HEIGHT)
        .padding(0)
        .style(theme::flat_button(false))
        .on_press(Message::Edit(EditCommand::RoutingRemoveSend {
            from,
            to_bus: bus,
        }));
    let name = text(state.tracks[&bus].name.as_str()).size(theme::LABEL_SIZE);
    let top = row![
        clipped(name),
        theme::hint(tap, words, tooltip::Position::Top),
        remove,
    ]
    .spacing(COLUMN_GAP)
    .height(SEND_HEIGHT)
    .align_y(Alignment::Center);
    let level = slider_row(
        "",
        layout::VOLUME_RANGE_DB,
        send.gain_db,
        gain_text(send.gain_db),
        move |value| Message::DragEdit("Change send".to_owned(), set_send(Some(value), None)),
    );
    column![top, level].into()
}

/// Room beside the rows for the scrollbar, while the list scrolls.
const CHAIN_GUTTER: f32 = 12.0;
const CHAIN_ROW_GAP: f32 = 4.0;
pub(crate) const CHAIN_ROW_HEIGHT: f32 = 24.0;
const CHAIN_EDGE_WIDTH: f32 = 3.0;
/// How much of a track's color tints an instrument's row.
const INSTRUMENT_TINT: f32 = 0.2;
/// Five and a half rows, so that a longer list visibly goes on.
const CHAIN_MAX_HEIGHT: f32 = 5.5 * CHAIN_ROW_HEIGHT + 5.0 * CHAIN_ROW_GAP;
const CHAIN_FADE: f32 = 24.0;

pub fn chain_list_id() -> iced::widget::Id {
    iced::widget::Id::new("inspector-chain")
}

/// The top of the `index`th effect in the list.
pub(crate) fn chain_row_start(index: usize) -> f32 {
    index as f32 * (CHAIN_ROW_HEIGHT + CHAIN_ROW_GAP)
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
    let rows = usize::from(generator.is_some()) + instruments.len() + effects.len();
    let mut content = column![section(title, count(rows))];
    if rows > 0 {
        content = content.push(Space::new().height(PICKER_GAP));
    }
    let listed = !instruments.is_empty() || !effects.is_empty();
    if let Some(generator) = generator
        && let Some(track) = track
    {
        content = content.push(generator_row(app, state, track, generator));
        if listed {
            content = content.push(Space::new().height(CHAIN_ROW_GAP));
        }
    }
    if listed {
        content = content.push(effect_list(app, state, target, &instruments, &effects));
    }
    content.into()
}

fn show_device(target: DeviceTarget, device: &DeviceInstance) -> Message {
    Message::Dock(DockMessage::ShowDevice {
        target,
        device: device.id,
    })
}

/// What one row of the chain list shows.
struct ChainRow {
    name: String,
    off: bool,
    selected: bool,
    edge: Color,
    /// An instrument's row, tinted with its color and in bold.
    instrument: bool,
}

/// A device or instrument as a row: its color down the left edge, its name, and a dot that is
/// green while it is on.
fn chain_row<'a>(found: ChainRow, width: f32, on_press: Message) -> Element<'a, Message> {
    let ChainRow {
        name,
        off,
        selected,
        edge,
        instrument,
    } = found;
    let stripe = container(Space::new())
        .width(CHAIN_EDGE_WIDTH)
        .height(Length::Fill)
        .style(theme::rounded(edge, border::left(4.0)));
    let font = if instrument {
        theme::SEMIBOLD_FONT
    } else {
        theme::BODY_FONT
    };
    let label = text(name)
        .size(theme::LABEL_SIZE)
        .font(font)
        .wrapping(text::Wrapping::None);
    let dot_color = if off { theme::LINE } else { theme::PLAY };
    let dot = container(Space::new())
        .width(6)
        .height(6)
        .style(theme::rounded(dot_color, 3.0));
    let content = row![
        stripe,
        Space::new().width(9),
        container(label).width(Length::Fill).clip(true),
        dot,
        Space::new().width(8),
    ]
    .align_y(Alignment::Center);
    let fill = if instrument {
        mix(edge, theme::PANEL, INSTRUMENT_TINT)
    } else {
        theme::RAISED
    };
    button(content)
        .padding(0)
        .width(width)
        .height(CHAIN_ROW_HEIGHT)
        .style(move |_, status| {
            let line = match (selected, status) {
                (true, _) => edge,
                (false, button::Status::Hovered | button::Status::Pressed) => theme::LINE,
                (false, _) => fill,
            };
            button::Style {
                background: Some(Background::Color(fill)),
                text_color: theme::TEXT,
                border: Border {
                    color: line,
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..button::Style::default()
            }
        })
        .on_press(on_press)
        .into()
}

fn generator_row<'a>(
    app: &App,
    state: &ProjectState,
    track: TrackId,
    device: &'a DeviceInstance,
) -> Element<'a, Message> {
    let found = ChainRow {
        name: device.name.clone(),
        off: device.bypassed,
        selected: app.view.selected_device == Some(device.id),
        edge: track_color(state, track),
        instrument: true,
    };
    let on_press = show_device(DeviceTarget::Track(track), device);
    chain_row(found, CONTENT_WIDTH, on_press)
}

fn effect_list<'a>(
    app: &App,
    state: &ProjectState,
    target: DeviceTarget,
    instruments: &[InstrumentRow],
    effects: &[&DeviceInstance],
) -> Element<'a, Message> {
    let listed = instruments.len() + effects.len();
    let height = chain_list_height(listed);
    let content_height = chain_rows_height(listed);
    // Only a list that scrolls gives up room to its scrollbar.
    let row_width = if content_height > height {
        CONTENT_WIDTH - CHAIN_GUTTER
    } else {
        CONTENT_WIDTH
    };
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
        let found = ChainRow {
            name: format!("{}  {}", instrument.number, instrument.name),
            off: instrument.mute,
            selected: lit.is_some(),
            edge: instrument.color,
            instrument: true,
        };
        let on_press = Message::Dock(DockMessage::OpenChain(chain));
        rows = rows.push(chain_row(found, row_width, on_press));
    }
    for device in effects {
        let found = ChainRow {
            name: device.name.clone(),
            off: device.bypassed,
            selected: app.view.selected_device == Some(device.id),
            edge: slot_edge(state, device, target),
            instrument: false,
        };
        rows = rows.push(chain_row(found, row_width, show_device(target, device)));
    }
    let list = scrollable(rows)
        .id(chain_list_id())
        .on_scroll(|viewport| {
            Message::Dock(DockMessage::ChainScrolled(viewport.absolute_offset().y))
        })
        .direction(Direction::Vertical(
            Scrollbar::new().width(6).scroller_width(6).margin(3),
        ))
        .width(CONTENT_WIDTH)
        .height(height);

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
        .width(row_width)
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
            column![
                property_row(
                    "Length",
                    value(seconds_text(audio.source_length, asset.sample_rate))
                ),
                property_row(
                    "Offset",
                    value(seconds_text(audio.source_start, asset.sample_rate))
                ),
                slider_row(
                    "Gain",
                    CLIP_GAIN_RANGE,
                    audio.gain_db,
                    gain_text(audio.gain_db),
                    move |value| {
                        Message::DragEdit(
                            "Clip gain".to_owned(),
                            EditCommand::ClipSetGain {
                                clip: clip_id,
                                gain_db: value,
                            },
                        )
                    },
                ),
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

fn used_text(placements: usize) -> String {
    if placements == 1 {
        "Used once".to_owned()
    } else {
        format!("Used {placements} times")
    }
}

fn placement_view(
    state: &ProjectState,
    id: PlacementId,
) -> (Element<'_, Message>, Option<Element<'_, Message>>) {
    let placement = &state.placements[&id];
    let clip_id = placement.clip;
    let clip = &state.clips[&clip_id];
    // A file's name, whose extension says what it is, is cut in the middle.
    let clip_name = match clip {
        Clip::Audio(audio) => clip_label(&state.assets[&audio.asset].path).to_owned(),
        Clip::Midi(_) => "MIDI".to_owned(),
        Clip::Empty(_) => "Empty".to_owned(),
    };
    let full_name = match clip {
        Clip::Audio(audio) => clip_file_name(&state.assets[&audio.asset].path).to_owned(),
        Clip::Midi(_) | Clip::Empty(_) => clip_name.clone(),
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
    let remove_clip = remove_button(
        "Remove clip",
        (others == 0).then_some(Message::DeleteClip(clip_id)),
    );
    let remove_clip = if others == 0 {
        remove_clip
    } else {
        theme::hint(
            remove_clip,
            format!("Used by {others} other placement(s)"),
            tooltip::Position::Top,
        )
    };
    let remove_placement = remove_button(
        "Remove placement",
        Some(Message::Edit(EditCommand::PlacementRemove {
            placement: id,
        })),
    );

    let track_picker = picker_row("Track", tracks, current_track, move |track| {
        Message::Edit(EditCommand::PlacementMove {
            placement: id,
            start,
            track: Some(track),
            sub_track: placement.sub_track.filter(|_| track == placement.track),
        })
    });
    let mut body = column![
        header(
            clip_icon(clip),
            &full_name,
            ellipsize_middle(&clip_name, TITLE_CHARS),
            track_color(state, placement.track),
        ),
        Space::new().height(14),
        section("Clip", theme::small(used_text(others + 1))),
        Space::new().height(COLUMN_GAP),
        clip_properties(state, clip_id, clip),
        divider(),
        section("Placement", Space::new()),
        Space::new().height(PICKER_GAP),
        track_picker,
        Space::new().height(PICKER_GAP),
    ];
    // Only a clip on a sub-track says which row it is on.
    if let Some(sub_track) = placement
        .sub_track
        .and_then(|sub_track| state.sub_tracks.get(&sub_track))
    {
        body = body.push(property_row("Row", long_value(&sub_track.name)));
    }
    let body = body
        .push(property_row(
            "Start",
            value(bar_beat_sixteenth(signatures, placement.range.start).to_string()),
        ))
        .push(property_row(
            "End",
            value(bar_beat_sixteenth(signatures, placement.range.end).to_string()),
        ));
    (
        body.into(),
        Some(column![remove_placement, remove_clip].into()),
    )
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
        assert_eq!(super::chain_list_height(1), 24.0);
        assert_eq!(super::chain_list_height(5), 136.0);
        assert_eq!(super::chain_list_height(6), 152.0);
        assert_eq!(super::chain_list_height(20), 152.0);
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
