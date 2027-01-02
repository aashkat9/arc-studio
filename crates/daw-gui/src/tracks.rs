use daw_model::{EditCommand, GroupId, ProjectState, SubTrackId, Track, TrackId, TrackKind};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{
    self, Space, button, center, column, container, mouse_area, row, scrollable, slider, text,
    text_input, tooltip,
};
use iced::{Alignment, Color, Element, Length};

use crate::app::{App, Message};
use crate::arrange_rows::RowKind;
use crate::dock::external_card::clipped;
use crate::groups::GroupMessage;
use crate::inspector::gain_text;
use crate::layout;
use crate::sub_tracks::SubTrackMessage;
use crate::theme::{self, Icon};
use crate::track_style::{is_bus, track_color, track_icon};
use crate::widgets::knob::{knob, sized_knob};
use crate::widgets::pan_hint::pan_hint;

const AUDIO_BAR_WIDTH: f32 = 4.0;
/// Wider than an audio track's, so the two kinds are told apart at a glance.
const INSTRUMENT_BAR_WIDTH: f32 = 10.0;
/// The name line and the volume line of a header.
const LINE_HEIGHT: f32 = 20.0;
const LINE_GAP: f32 = 4.0;
/// Centres the two lines, with the line under the row left out.
const LINES_TOP: f32 = (layout::TRACK_ROW_HEIGHT - 1.0 - 2.0 * LINE_HEIGHT - LINE_GAP) / 2.0;
const _: () = assert!(LINES_TOP >= 0.0, "both lines fit their row");
const ARROW_SIZE: f32 = 14.0;
/// A sub-track's header: the color bar continues faintly, and a branch line ties the row to
/// its track.
const SUB_BAR_ALPHA: f32 = 0.45;
const BRANCH_X: f32 = 24.0;
const BRANCH_WIDTH: f32 = 8.0;
const BRANCH_COLOR: Color = Color::from_rgb8(0x5A, 0x5D, 0x63);
const SUB_NAME_X: f32 = 40.0;
const SUB_NAME_SIZE: f32 = 11.5;
const GROUP_LINE_ALPHA: f32 = 0.7;
/// The pan knob, the toggles and the icons of a group's lower row, all smaller than a
/// track's.
const GROUP_CONTROL_SIZE: f32 = 14.0;
const GROUP_LETTER_SIZE: f32 = 9.0;

pub fn headers_id() -> widget::Id {
    widget::Id::new("track-headers")
}

pub fn view(app: &App) -> Element<'_, Message> {
    let add = theme::icon_button(
        Icon::Plus,
        theme::flat_button(false),
        app.session.is_some().then_some(Message::ShowAddTrack),
    );
    let top = container(
        row![
            theme::label("Tracks"),
            Space::new().width(Length::Fill),
            add
        ]
        .align_y(Alignment::Center),
    )
    .padding(iced::Padding {
        left: 12.0,
        right: 6.0,
        ..iced::Padding::ZERO
    })
    .width(Length::Fill)
    .height(layout::RULER_HEIGHT)
    .align_y(Alignment::Center);

    let rows: Vec<Element<'_, Message>> = match &app.session {
        Some(session) => {
            let state = session.state();
            app.arrange_rows()
                .rows()
                .iter()
                .filter_map(|row| {
                    let header = match row.kind {
                        RowKind::Track(id) => header_row(app, state, id),
                        RowKind::SubTrack(id) => {
                            sub_header(app, state, row.lane?.track, id, row.height)
                        }
                        RowKind::Group(id) => return Some(group_header(app, state, id)),
                    };
                    Some(match row.group {
                        Some(_) => indented(header, row.height),
                        None => header,
                    })
                })
                .collect()
        }
        None => Vec::new(),
    };
    let list: Element<'_, Message> = if rows.is_empty() {
        container(theme::label("No tracks yet")).padding(12).into()
    } else {
        let hidden_scrollbar = Scrollbar::new().width(0).scroller_width(0);
        let headers = scrollable(column(rows))
            .id(headers_id())
            .direction(Direction::Vertical(hidden_scrollbar))
            .on_scroll(|viewport| Message::HeaderScrolled(viewport.absolute_offset().y))
            .height(Length::Fill);
        mouse_area(headers)
            .on_move(Message::ReorderMove)
            .on_exit(Message::ReorderLeave)
            .on_release(Message::ReorderEnd)
            .into()
    };

    let column = container(column![top, list])
        .width(layout::TRACK_HEADER_WIDTH)
        .height(Length::Fill)
        .style(theme::zone(theme::PANEL));
    if app.session.is_none() {
        return column.into();
    }
    mouse_area(column)
        .on_move(Message::HeaderPointer)
        .on_right_press(Message::OpenQuickMenu)
        .into()
}

fn header_row<'a>(app: &'a App, state: &'a ProjectState, id: TrackId) -> Element<'a, Message> {
    let track = &state.tracks[&id];
    // With one of its sub-tracks selected, only that row is lit.
    let selected = app.is_selected(id) && app.view.selected_sub_track.is_none();
    // Controls sit on a darker grey than the row, and a selected row is the lighter one.
    let (background, rest) = if selected {
        (theme::RAISED, theme::WINDOW)
    } else {
        (theme::PANEL, theme::RAISED)
    };

    let color = track_color(state, id);
    let (bar_width, left_padding) = match track.kind {
        TrackKind::Audio => (AUDIO_BAR_WIDTH, 10.0),
        // The wider bar starts the content beside it a little further in.
        TrackKind::Instrument => (INSTRUMENT_BAR_WIDTH, 6.0),
    };
    let bar = container(Space::new())
        .width(bar_width)
        .height(Length::Fill)
        .style(theme::zone(color));

    let top = name_row(app, state, id, rest);
    let bottom = mixer_row(track, id, rest);

    let content = column![top, bottom].spacing(LINE_GAP);
    let body = container(row![
        bar,
        container(content)
            .padding(iced::Padding {
                top: LINES_TOP,
                right: 8.0,
                bottom: 0.0,
                left: left_padding,
            })
            .width(Length::Fill)
    ])
    .height(layout::TRACK_ROW_HEIGHT)
    .style(theme::zone(background));
    mouse_area(body)
        .on_press(Message::ReorderStart(RowKind::Track(id)))
        .on_right_press(Message::SubTracks(SubTrackMessage::OpenTrackMenu(id)))
        .into()
}

/// The branch from the track, the name, mute and solo. A row grown by being selected also
/// holds a volume slider, on an audio track.
fn sub_header<'a>(
    app: &'a App,
    state: &'a ProjectState,
    track: TrackId,
    id: SubTrackId,
    height: f32,
) -> Element<'a, Message> {
    let sub_track = &state.sub_tracks[&id];
    let (background, rest) = if app.view.selected_sub_track == Some(id) {
        (theme::RAISED, theme::WINDOW)
    } else {
        (theme::PANEL, theme::RAISED)
    };
    let kind = state.tracks[&track].kind;
    let bar_width = match kind {
        TrackKind::Audio => AUDIO_BAR_WIDTH,
        TrackKind::Instrument => INSTRUMENT_BAR_WIDTH,
    };
    // An audio row keeps its name where it was and shows the slider under it. An instrument
    // row has nothing to add, so its one line stays centred.
    let name_height = match kind {
        TrackKind::Audio => layout::SUB_TRACK_ROW_HEIGHT,
        TrackKind::Instrument => height,
    };
    let color = Color {
        a: SUB_BAR_ALPHA,
        ..track_color(state, track)
    };
    let select = Message::SubTracks(SubTrackMessage::Select(id));
    let name_color = if sub_track.mute {
        theme::TEXT_MUTED
    } else {
        theme::TEXT
    };
    let name: Element<'_, Message> = match &app.view.renaming {
        Some((RowKind::SubTrack(renaming), text)) if *renaming == id => {
            rename_field("Sub-track name", text)
        }
        _ => mouse_area(clipped(
            theme::body(sub_track.name.as_str())
                .size(SUB_NAME_SIZE)
                .color(name_color),
        ))
        .on_press(select.clone())
        .on_double_click(Message::RenameStart(RowKind::SubTrack(id)))
        .into(),
    };
    let line = |width: f32, height: f32| {
        container(Space::new())
            .width(width)
            .height(height)
            .style(theme::zone(BRANCH_COLOR))
    };
    let branch = column![line(1.0, name_height / 2.0), line(BRANCH_WIDTH, 1.0)]
        .width(SUB_NAME_X - BRANCH_X)
        .height(Length::Fill);
    let mixer = |mute, solo| {
        Message::Edit(EditCommand::SubTrackSetMixer {
            sub_track: id,
            gain_db: None,
            mute,
            solo,
        })
    };
    let buttons = row![
        mute_solo_button(
            "M",
            sub_track.mute,
            theme::MUTE,
            rest,
            mixer(Some(!sub_track.mute), None),
        ),
        mute_solo_button(
            "S",
            sub_track.solo,
            theme::CYCLE,
            rest,
            mixer(None, Some(!sub_track.solo)),
        ),
    ]
    .spacing(layout::TOGGLE_GAP);
    let bar = container(Space::new())
        .width(bar_width)
        .height(Length::Fill)
        .style(theme::zone(color));
    let name_line = row![
        container(name).width(Length::Fill).center_y(Length::Fill),
        container(buttons)
            .padding(iced::Padding {
                right: 8.0,
                ..iced::Padding::ZERO
            })
            .center_y(Length::Fill),
    ]
    .height(name_height);
    // Clipped by the row, so the slider comes into view as the row grows.
    let has_volume = kind == TrackKind::Audio && height > layout::SUB_TRACK_ROW_HEIGHT;
    let volume = has_volume.then(|| {
        let slider = volume_slider(sub_track.gain_db, rest, 1.0, move |value| {
            Message::DragEdit(
                "Sub-track volume".to_owned(),
                EditCommand::SubTrackSetMixer {
                    sub_track: id,
                    gain_db: Some(value),
                    mute: None,
                    solo: None,
                },
            )
        });
        container(slider)
            .padding(iced::Padding {
                right: 8.0,
                ..iced::Padding::ZERO
            })
            .height(LINE_HEIGHT)
            .center_y(LINE_HEIGHT)
    });
    let content = row![
        bar,
        Space::new().width(BRANCH_X - bar_width),
        branch,
        column![name_line].extend(volume.map(Element::from)),
    ];
    let body = container(content)
        .height(height)
        .width(Length::Fill)
        .clip(true)
        .style(theme::zone(background));
    mouse_area(body)
        .on_press(select)
        .on_right_press(Message::SubTracks(SubTrackMessage::OpenMenu(id)))
        .into()
}

/// A grey strip and line beside the header of a track in a group.
fn indented<'a>(header: Element<'a, Message>, height: f32) -> Element<'a, Message> {
    let line = container(Space::new())
        .width(3)
        .height(Length::Fill)
        .style(theme::zone(Color {
            a: GROUP_LINE_ALPHA,
            ..theme::TEXT_MUTED
        }));
    let strip = container(row![Space::new().width(3), line])
        .width(layout::GROUP_INDENT)
        .height(height)
        .style(theme::zone(theme::GROUP));
    row![strip, header].into()
}

/// The fold arrow, folder, name and track count, mute and solo, above the volume and pan.
fn group_header<'a>(app: &'a App, state: &'a ProjectState, id: GroupId) -> Element<'a, Message> {
    let group = &state.groups[&id];
    let (background, rest) = if app.view.selected_group == Some(id) {
        (theme::RAISED, theme::WINDOW)
    } else {
        (theme::GROUP, theme::PANEL)
    };
    let folded = app.view.folded_groups.contains(&id);
    let (arrow, folder) = if folded {
        (Icon::ChevronRight, Icon::Folder)
    } else {
        (Icon::ChevronDown, Icon::FolderOpen)
    };
    let press = Message::ReorderStart(RowKind::Group(id));
    let name: Element<'_, Message> = match &app.view.renaming {
        Some((RowKind::Group(renaming), text)) if *renaming == id => {
            rename_field("Group name", text)
        }
        _ => {
            let title = row![
                theme::body(group.name.as_str())
                    .font(theme::SEMIBOLD_FONT)
                    .wrapping(text::Wrapping::None),
                theme::small(group.tracks.len().to_string()).color(theme::TEXT_FAINT),
            ]
            .spacing(4)
            .align_y(Alignment::Center);
            mouse_area(container(title).width(Length::Fill).clip(true))
                .on_press(press.clone())
                .on_double_click(Message::RenameStart(RowKind::Group(id)))
                .into()
        }
    };
    let mixer = move |gain_db, pan, mute, solo| EditCommand::GroupSetMixer {
        group: id,
        gain_db,
        pan,
        mute,
        solo,
    };
    let top = row![
        mouse_area(
            theme::icon(arrow)
                .size(GROUP_CONTROL_SIZE)
                .color(theme::TEXT_MUTED)
        )
        .on_press(Message::Groups(GroupMessage::ToggleFold(id))),
        theme::icon(folder).size(GROUP_CONTROL_SIZE),
        name,
        group_toggle(
            "M",
            group.mute,
            theme::MUTE,
            rest,
            Message::Edit(mixer(None, None, Some(!group.mute), None)),
        ),
        group_toggle(
            "S",
            group.solo,
            theme::CYCLE,
            rest,
            Message::Edit(mixer(None, None, None, Some(!group.solo))),
        ),
    ]
    .spacing(layout::TOGGLE_GAP)
    .height(LINE_HEIGHT)
    .align_y(Alignment::Center);

    // The rail and handle shrink as much as the toggles beside them do.
    let scale = GROUP_CONTROL_SIZE / layout::TOGGLE_SIZE;
    let volume = volume_slider(group.gain_db, rest, scale, move |value| {
        Message::DragEdit(
            "Group volume".to_owned(),
            mixer(Some(value), None, None, None),
        )
    });
    let pan = sized_knob(
        GROUP_CONTROL_SIZE,
        group.pan,
        rest,
        move |value| {
            Message::DragEdit("Group pan".to_owned(), mixer(None, Some(value), None, None))
        },
        Message::EndGesture,
        Message::Edit(mixer(None, Some(0.0), None, None)),
    );
    let bottom = row![volume, pan_hint(pan, group.pan)]
        .spacing(8)
        .height(GROUP_CONTROL_SIZE)
        .align_y(Alignment::Center);

    let bar = container(Space::new())
        .width(10)
        .height(Length::Fill)
        .style(theme::zone(theme::TEXT_MUTED));
    let content = container(column![top, bottom].spacing(1))
        .padding(iced::Padding {
            top: 3.0,
            right: 8.0,
            bottom: 0.0,
            left: 8.0,
        })
        .width(Length::Fill);
    // The line under the row is the group's own.
    let line = container(Space::new())
        .width(Length::Fill)
        .height(1)
        .style(theme::zone(theme::SUBTLE_LINE));
    let body = container(column![row![bar, content].height(Length::Fill), line])
        .height(layout::GROUP_ROW_HEIGHT)
        .style(theme::zone(background));
    mouse_area(body)
        .on_press(press)
        .on_right_press(Message::Groups(GroupMessage::OpenMenu(id)))
        .into()
}

fn rename_field<'a>(placeholder: &'static str, text: &str) -> Element<'a, Message> {
    text_input(placeholder, text)
        .on_input(Message::RenameChanged)
        .on_submit(Message::RenameCommit)
        .size(theme::BODY_SIZE)
        .padding([0, 2])
        .width(Length::Fill)
        .into()
}

fn mixer_edit(
    track: TrackId,
    gain_db: Option<f32>,
    pan: Option<f32>,
    mute: Option<bool>,
    solo: Option<bool>,
) -> EditCommand {
    EditCommand::TrackSetMixer {
        track,
        gain_db,
        pan,
        mute,
        solo,
    }
}

/// The icon, the name (or the box renaming it) and the arm, mute and solo buttons.
fn name_row<'a>(
    app: &'a App,
    state: &'a ProjectState,
    id: TrackId,
    rest: iced::Color,
) -> Element<'a, Message> {
    let track = &state.tracks[&id];
    let name: Element<'_, Message> = match &app.view.renaming {
        Some((RowKind::Track(renaming), text)) if *renaming == id => {
            rename_field("Track name", text)
        }
        _ => mouse_area(clipped(theme::body(track.name.as_str())))
            .on_press(Message::ReorderStart(RowKind::Track(id)))
            .on_double_click(Message::RenameStart(RowKind::Track(id)))
            .into(),
    };
    let armed = app.is_armed(id);
    let arm_message = track.input.is_some().then_some(Message::ToggleArm(id));
    let arm_hint = if track.input.is_some() {
        "Arm for recording"
    } else {
        "Choose an input in the inspector to arm"
    };
    // An instrument track records nothing, and neither does a bus with no input.
    let can_arm = track.kind == TrackKind::Audio && (track.input.is_some() || !is_bus(state, id));
    let arm: Option<Element<'_, Message>> = can_arm.then(|| {
        tooltip(
            arm_button(armed, rest, arm_message),
            container(theme::small(arm_hint))
                .padding(6)
                .style(theme::card(theme::RAISED, 6.0)),
            tooltip::Position::Top,
        )
        .into()
    });
    // Only a track with sub-tracks can be folded.
    let arrow: Option<Element<'_, Message>> = (!track.sub_tracks.is_empty()).then(|| {
        let icon = if app.view.folded_tracks.contains(&id) {
            Icon::ChevronRight
        } else {
            Icon::ChevronDown
        };
        mouse_area(theme::icon(icon).size(ARROW_SIZE).color(theme::TEXT_MUTED))
            .on_press(Message::SubTracks(SubTrackMessage::ToggleFold(id)))
            .into()
    });
    row![]
        .extend(arrow)
        .push(theme::icon(track_icon(state, id)))
        .push(name)
        .extend(arm)
        .push(mute_solo_button(
            "M",
            track.mute,
            theme::MUTE,
            rest,
            Message::Edit(mixer_edit(id, None, None, Some(!track.mute), None)),
        ))
        .push(mute_solo_button(
            "S",
            track.solo,
            theme::CYCLE,
            rest,
            Message::Edit(mixer_edit(id, None, None, None, Some(!track.solo))),
        ))
        .spacing(layout::TOGGLE_GAP)
        .height(LINE_HEIGHT)
        .align_y(Alignment::Center)
        .into()
}

/// A header's volume slider, with the gain in its tooltip.
fn volume_slider<'a>(
    gain_db: f32,
    rest: Color,
    scale: f32,
    on_change: impl Fn(f32) -> Message + 'a,
) -> Element<'a, Message> {
    let (low, high) = layout::VOLUME_RANGE_DB;
    let volume = slider(low..=high, gain_db.clamp(low, high), on_change)
        .step(0.1_f32)
        .on_release(Message::EndGesture)
        .style(theme::scaled_slider(rest, scale))
        .width(Length::Fill);
    // The thumb stops at the slider's ends, so the tooltip is where a gain beyond them, which
    // the CLI can set, shows its true value.
    tooltip(
        volume,
        container(theme::small(gain_text(gain_db)))
            .padding(6)
            .style(theme::card(theme::RAISED, 6.0)),
        tooltip::Position::Top,
    )
    .into()
}

/// The volume slider and the pan knob.
fn mixer_row<'a>(track: &Track, id: TrackId, rest: iced::Color) -> Element<'a, Message> {
    let volume = volume_slider(track.gain_db, rest, 1.0, move |value| {
        Message::DragEdit(
            "Track volume".to_owned(),
            mixer_edit(id, Some(value), None, None, None),
        )
    });
    let pan = knob(
        track.pan,
        rest,
        move |value| {
            Message::DragEdit(
                "Track pan".to_owned(),
                mixer_edit(id, None, Some(value), None, None),
            )
        },
        Message::EndGesture,
        Message::Edit(mixer_edit(id, None, Some(0.0), None, None)),
    );
    row![volume, pan_hint(pan, track.pan)]
        .spacing(8)
        .height(LINE_HEIGHT)
        .align_y(Alignment::Center)
        .into()
}

/// The record-arm "R" button, which is disabled until the track has an input.
fn arm_button(
    armed: bool,
    rest: iced::Color,
    message: Option<Message>,
) -> Element<'static, Message> {
    button(center(
        text("R").size(theme::SMALL_SIZE).font(theme::BODY_FONT),
    ))
    .width(layout::TOGGLE_SIZE)
    .height(layout::TOGGLE_SIZE)
    .padding(0)
    .style(theme::toggle_button(armed, theme::RECORD, rest))
    .on_press_maybe(message)
    .into()
}

pub(crate) fn mute_solo_button(
    letter: &'static str,
    active: bool,
    color: iced::Color,
    rest: iced::Color,
    message: Message,
) -> Element<'static, Message> {
    let sizes = (layout::TOGGLE_SIZE, theme::SMALL_SIZE);
    toggle(letter, sizes, active, color, rest, message)
}

/// A [`mute_solo_button`] the size of a group header's pan knob.
fn group_toggle(
    letter: &'static str,
    active: bool,
    color: iced::Color,
    rest: iced::Color,
    message: Message,
) -> Element<'static, Message> {
    let sizes = (GROUP_CONTROL_SIZE, GROUP_LETTER_SIZE);
    toggle(letter, sizes, active, color, rest, message)
}

fn toggle(
    letter: &'static str,
    (size, letter_size): (f32, f32),
    active: bool,
    color: iced::Color,
    rest: iced::Color,
    message: Message,
) -> Element<'static, Message> {
    button(center(
        text(letter).size(letter_size).font(theme::BODY_FONT),
    ))
    .width(size)
    .height(size)
    .padding(0)
    .style(theme::toggle_button(active, color, rest))
    .on_press(message)
    .into()
}

/// "Bus: X and Y send here", with commas for three or more.
pub(crate) fn bus_hint(sources: &[&str]) -> String {
    match sources {
        [] => String::new(),
        [only] => format!("Bus: {only} sends here"),
        [first, second] => format!("Bus: {first} and {second} send here"),
        [rest @ .., last] => format!("Bus: {} and {last} send here", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::bus_hint;

    #[test]
    fn the_bus_hint_lists_its_sources() {
        assert_eq!(bus_hint(&["Drums"]), "Bus: Drums sends here");
        assert_eq!(
            bus_hint(&["Drums", "Bass"]),
            "Bus: Drums and Bass send here"
        );
        assert_eq!(
            bus_hint(&["Drums", "Bass", "Keys"]),
            "Bus: Drums, Bass and Keys send here"
        );
    }
}
