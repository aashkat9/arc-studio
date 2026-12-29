//! The Mixer tab: one channel strip per track in track order, then a divider and the master.
//! Sizes, spacing and colours follow the "3 Mixer" frame of the FigCraft file.

use daw_core::sends_from;
use daw_model::{
    DeviceId, DeviceTarget, EditCommand, OutputTarget, ProjectState, SendEdge, TrackId,
};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{Space, column, container, row, scrollable, stack, text};
use iced::{Alignment, Color, Element, Length, Padding};

use crate::app::{App, Message, MeterKey};
use crate::layout;
use crate::theme::{self, Icon};
use crate::track_style::{track_color, track_icon};
use crate::tracks::mute_solo_button;
use crate::widgets::effect_slot::effect_slot;
use crate::widgets::fader::fader;
use crate::widgets::knob::knob;
use crate::widgets::meter::meter;

use super::external_card::clipped;
use super::{DockMessage, slot_edge};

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
/// The shortest fader and meter the device slots and sends leave room for.
const MIN_FADER_HEIGHT: f32 = 60.0;
const DB_TEXT_HEIGHT: f32 = 15.0;
const BUTTONS_HEIGHT: f32 = layout::TOGGLE_SIZE;

/// What a strip's controls change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    Track(TrackId),
    Master,
}

impl Channel {
    fn target(self) -> DeviceTarget {
        match self {
            Channel::Track(track) => DeviceTarget::Track(track),
            Channel::Master => DeviceTarget::Master,
        }
    }

    fn meter_key(self) -> MeterKey {
        match self {
            Channel::Track(track) => MeterKey::Track(track),
            Channel::Master => MeterKey::Master,
        }
    }

    fn gain_command(self, gain_db: f32) -> EditCommand {
        match self {
            Channel::Track(track) => EditCommand::TrackSetMixer {
                track,
                gain_db: Some(gain_db),
                pan: None,
                mute: None,
                solo: None,
            },
            Channel::Master => EditCommand::MasterSetMixer {
                gain_db: Some(gain_db),
                mute: None,
            },
        }
    }

    fn mute_command(self, mute: bool) -> EditCommand {
        match self {
            Channel::Track(track) => EditCommand::TrackSetMixer {
                track,
                gain_db: None,
                pan: None,
                mute: Some(mute),
                solo: None,
            },
            Channel::Master => EditCommand::MasterSetMixer {
                gain_db: None,
                mute: Some(mute),
            },
        }
    }
}

fn pan_command(track: TrackId, pan: f32) -> EditCommand {
    EditCommand::TrackSetMixer {
        track,
        gain_db: None,
        pan: Some(pan),
        mute: None,
        solo: None,
    }
}

fn solo_command(track: TrackId, solo: bool) -> EditCommand {
    EditCommand::TrackSetMixer {
        track,
        gain_db: None,
        pan: None,
        mute: None,
        solo: Some(solo),
    }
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

fn send_command(from_track: TrackId, to_bus: TrackId, gain_db: f32) -> EditCommand {
    EditCommand::RoutingSetSend {
        from_track,
        to_bus,
        gain_db: Some(gain_db),
        pre_fader: None,
    }
}

/// Everything one strip shows. `pan`, `solo` and `out` are `None` on the master strip, which
/// has no pan, no solo and no output choice, and it has no sends.
struct Strip<'a> {
    channel: Channel,
    name: &'a str,
    icon: Icon,
    color: Color,
    chain: &'a [DeviceId],
    out: Option<String>,
    sends: Vec<&'a SendEdge>,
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

    let track_strips: Vec<Element<'_, Message>> = state
        .track_order
        .iter()
        .map(|id| track_strip(app, state, *id))
        .collect();
    let has_tracks = !track_strips.is_empty();

    let mut content = row![]
        .push(row(track_strips).spacing(STRIP_SPACING))
        .height(Length::Fill);
    if has_tracks {
        content = content.push(divider());
    }
    content = content
        .push(master_strip(app, state))
        .push(Space::new().width(FOOTER_OFFSET))
        .push(footer());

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

fn footer<'a>() -> Element<'a, Message> {
    column![
        Space::new().height(Length::Fill),
        theme::small("Add sends and change the output in the inspector."),
        Space::new().height(FOOTER_BOTTOM),
    ]
    .height(Length::Fill)
    .into()
}

fn track_strip<'a>(app: &'a App, state: &'a ProjectState, id: TrackId) -> Element<'a, Message> {
    let track = &state.tracks[&id];
    let out = match track.output {
        OutputTarget::Master => "Master".to_owned(),
        OutputTarget::Bus(bus) => state
            .tracks
            .get(&bus)
            .map(|found| found.name.clone())
            .unwrap_or_default(),
    };
    let sends = sends_from(state, id);
    strip(
        app,
        state,
        Strip {
            channel: Channel::Track(id),
            name: &track.name,
            icon: track_icon(state, id),
            color: track_color(state, id),
            chain: &track.device_chain,
            out: Some(out),
            sends,
            pan: Some(track.pan),
            gain_db: track.gain_db,
            mute: track.mute,
            solo: Some(track.solo),
        },
    )
}

fn master_strip<'a>(app: &'a App, state: &'a ProjectState) -> Element<'a, Message> {
    strip(
        app,
        state,
        Strip {
            channel: Channel::Master,
            name: "Master",
            icon: Icon::SlidersVertical,
            color: theme::TEXT_MUTED,
            chain: &state.master.device_chain,
            out: None,
            sends: Vec::new(),
            pan: None,
            gain_db: state.master.gain_db,
            mute: state.master.mute,
            solo: None,
        },
    )
}

fn strip<'a>(app: &'a App, state: &'a ProjectState, spec: Strip<'a>) -> Element<'a, Message> {
    let channel = spec.channel;
    let body_height = app.dock_height() - 2.0 * STRIP_PADDING - TITLE_HEIGHT - STRIP_GAP;
    // Under the slots: the pan knob, fader, dB text and buttons, with a gap above each.
    let pan_height = if spec.pan.is_some() {
        layout::KNOB_SIZE + STRIP_GAP
    } else {
        0.0
    };
    let below_effects =
        pan_height + MIN_FADER_HEIGHT + DB_TEXT_HEIGHT + BUTTONS_HEIGHT + 3.0 * STRIP_GAP;
    let effects = effects(app, state, channel, spec.chain, spec.out, &spec.sends);
    let hidden = Scrollbar::new().width(0).scroller_width(0);
    let effects = container(scrollable(effects).direction(Direction::Vertical(hidden)))
        .max_height(body_height - below_effects);
    let mut content = column![effects]
        .spacing(STRIP_GAP)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .height(body_height);

    if let (Some(pan), Channel::Track(track)) = (spec.pan, channel) {
        content = content.push(pan_knob(track, pan));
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
                .size(theme::LABEL_SIZE)
                .font(theme::BODY_FONT),
        )
        .push(buttons(channel, spec.mute, spec.solo));

    let hidden_scrollbar = Scrollbar::new().width(0).scroller_width(0);
    let below_title = scrollable(content)
        .direction(Direction::Vertical(hidden_scrollbar))
        .width(Length::Fill)
        .height(Length::Fill);
    let body = container(column![title(spec.icon, spec.name), below_title].spacing(STRIP_GAP))
        .width(STRIP_WIDTH)
        .height(Length::Fill)
        .padding(STRIP_PADDING)
        .style(theme::zone(theme::PANEL));
    // The colour bar is drawn over the strip's padding, not inside it.
    let color_bar = container(Space::new())
        .width(Length::Fill)
        .height(COLOR_BAR_HEIGHT)
        .style(theme::zone(spec.color));
    stack![body, color_bar]
        .width(STRIP_WIDTH)
        .height(Length::Fill)
        .into()
}

fn volume_label(channel: Channel) -> String {
    match channel {
        Channel::Track(_) => "Track volume".to_owned(),
        Channel::Master => "Master volume".to_owned(),
    }
}

fn title<'a>(icon: Icon, name: &'a str) -> Element<'a, Message> {
    row![theme::icon(icon), clipped(theme::body(name))]
        .spacing(TITLE_GAP)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .height(TITLE_HEIGHT)
        .into()
}

/// The device slots, the "Out" row and the sends.
fn effects<'a>(
    app: &'a App,
    state: &'a ProjectState,
    channel: Channel,
    chain: &'a [DeviceId],
    out: Option<String>,
    sends: &[&SendEdge],
) -> Element<'a, Message> {
    let mut block = column![].spacing(SLOT_GAP).width(Length::Fill);

    let slots: Vec<Element<'a, Message>> = chain
        .iter()
        .filter_map(|id| state.devices.get(id).map(|device| (*id, device)))
        .map(|(id, device)| {
            effect_slot(
                &device.name,
                device.bypassed,
                app.view.selected_device == Some(id),
                STRIP_WIDTH - 2.0 * STRIP_PADDING,
                slot_edge(state, device, channel.target()),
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
    if let Some(out) = out {
        block = block.push(
            row![
                theme::label("Out"),
                Space::new().width(Length::Fill),
                text(out)
                    .size(theme::LABEL_SIZE)
                    .font(theme::BODY_FONT)
                    .wrapping(text::Wrapping::None),
            ]
            .height(OUT_ROW_HEIGHT)
            .align_y(Alignment::Center),
        );
    }
    if !sends.is_empty() {
        let rows: Vec<Element<'a, Message>> =
            sends.iter().map(|send| send_row(state, send)).collect();
        block = block.push(column(rows));
    }
    block.into()
}

/// One send: the bus it goes to, its gain, and a knob that turns the gain. A drag is one undo
/// step and a double-click resets the send to 0 dB, as on the inspector's slider.
fn send_row<'a>(state: &ProjectState, send: &SendEdge) -> Element<'a, Message> {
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

    let (from_track, to_bus) = (send.from_track, send.to_bus);
    let gain_knob = knob(
        send_to_knob(send.gain_db),
        theme::RAISED,
        move |position| {
            Message::DragEdit(
                "Change send".to_owned(),
                send_command(from_track, to_bus, knob_to_send(position)),
            )
        },
        Message::EndGesture,
        Message::Edit(send_command(from_track, to_bus, 0.0)),
    );
    row![name, readout, gain_knob,]
        .spacing(4)
        .height(SEND_ROW_HEIGHT)
        .align_y(Alignment::Center)
        .into()
}

fn pan_knob<'a>(track: TrackId, pan: f32) -> Element<'a, Message> {
    knob(
        pan,
        theme::RAISED,
        move |value| Message::DragEdit("Track pan".to_owned(), pan_command(track, value)),
        Message::EndGesture,
        Message::Edit(pan_command(track, 0.0)),
    )
}

fn buttons<'a>(channel: Channel, mute: bool, solo: Option<bool>) -> Element<'a, Message> {
    let mute_button = mute_solo_button(
        "M",
        mute,
        theme::MUTE,
        theme::RAISED,
        Message::Edit(channel.mute_command(!mute)),
    );
    let mut buttons = row![mute_button].spacing(BUTTON_GAP);
    if let (Some(solo), Channel::Track(track)) = (solo, channel) {
        buttons = buttons.push(mute_solo_button(
            "S",
            solo,
            theme::CYCLE,
            theme::RAISED,
            Message::Edit(solo_command(track, !solo)),
        ));
    }
    buttons.into()
}

#[cfg(test)]
mod tests {
    use super::*;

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
            send_command(from, to, -6.0),
            EditCommand::RoutingSetSend {
                from_track: from,
                to_bus: to,
                gain_db: Some(-6.0),
                pre_fader: None,
            }
        );
    }
}
