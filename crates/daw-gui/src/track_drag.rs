//! Dragging track and group headers to a new place. Nothing is edited until the release:
//! meanwhile a copy of the header follows the pointer and a line or an outline shows where
//! the drop lands.

use std::collections::HashSet;

use daw_core::can_join_group;
use daw_model::{EditCommand, GroupId, LayoutItem, ProjectState, TrackId};
use iced::widget::{Space, column, container, row, stack};
use iced::{Alignment, Color, Element, Length, Padding, Point};

use crate::app::{App, Message};
use crate::arrange_rows::{ArrangeRows, RowKind};
use crate::layout::{self, GROUP_INDENT, RULER_HEIGHT, TRACK_HEADER_WIDTH};
use crate::theme::{self, Icon};
use crate::track_style::{track_color, track_icon};

/// How far the pointer moves before a press becomes a drag, so that a click moves nothing.
const DRAG_THRESHOLD_PX: f32 = 4.0;
const GHOST_WIDTH: f32 = 196.0;
const GHOST_ALPHA: f32 = 0.96;
/// Where the ghost's top left corner is from the pointer.
const GHOST_OFFSET: (f32, f32) = (-40.0, -16.0);
const LINE_WIDTH: f32 = 2.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dragged {
    /// In the order they are listed.
    Tracks(Vec<TrackId>),
    Group(GroupId),
}

/// Where a drop lands: in `group`, or at the top level, before item `before` of that list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackDrop {
    pub group: Option<GroupId>,
    pub before: usize,
}

/// What shows where the drop lands. `y` is measured from the top of the first row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    Line { y: f32, inside: bool },
    Outline(GroupId),
}

#[derive(Debug, Clone)]
pub struct TrackDrag {
    pub dragged: Dragged,
    /// The row the press was on, which the ghost copies.
    pub pressed: RowKind,
    /// Where the press was, from the top left of the header list.
    pub origin: Point,
    /// Where the pointer is, once it has moved far enough to drag.
    pub at: Option<Point>,
    /// A press on one of several selected tracks: a release without a drag selects only it.
    pub collapse: Option<TrackId>,
}

impl TrackDrag {
    pub fn move_to(&mut self, point: Point) {
        if self.at.is_some() || point.distance(self.origin) > DRAG_THRESHOLD_PX {
            self.at = Some(point);
        }
    }
}

/// Where `dragged` lands with the pointer at `y`, and the mark that shows it.
#[must_use]
pub fn drop_at(
    state: &ProjectState,
    rows: &ArrangeRows,
    folded_groups: &HashSet<GroupId>,
    dragged: &Dragged,
    y: f32,
) -> Option<(TrackDrop, Mark)> {
    if y >= rows.height() {
        let drop = TrackDrop {
            group: None,
            before: state.layout.len(),
        };
        let mark = Mark::Line {
            y: rows.height(),
            inside: false,
        };
        return Some((drop, mark));
    }
    let row = rows.rows()[rows.nearest_row(y)?];
    let top_level = |item: LayoutItem| state.layout.iter().position(|found| *found == item);
    // Above the middle of `block` is before item `index` of its list, and below is after it.
    let beside = |group: Option<GroupId>, index: usize, (top, bottom): (f32, f32)| {
        let after = y >= (top + bottom) / 2.0;
        let drop = TrackDrop {
            group,
            before: index + usize::from(after),
        };
        let mark = Mark::Line {
            y: if after { bottom } else { top },
            inside: group.is_some(),
        };
        Some((drop, mark))
    };
    // A group only lands between the items of the top level.
    let around = row.group.or(match row.kind {
        RowKind::Group(group) => Some(group),
        RowKind::Track(_) | RowKind::SubTrack(_) => None,
    });
    if let (Dragged::Group(_), Some(group)) = (dragged, around) {
        let index = top_level(LayoutItem::Group(group))?;
        return beside(None, index, rows.group_block(group)?);
    }
    match row.kind {
        RowKind::Group(group) => {
            let index = top_level(LayoutItem::Group(group))?;
            let quarter = row.height / 4.0;
            let tracks = state.groups.get(&group)?.tracks.len();
            let folded = folded_groups.contains(&group);
            let (drop_group, before, mark) = if y < row.top + quarter {
                let mark = Mark::Line {
                    y: row.top,
                    inside: false,
                };
                (None, index, mark)
            } else if folded && y >= row.bottom() - quarter {
                let mark = Mark::Line {
                    y: row.bottom(),
                    inside: false,
                };
                (None, index + 1, mark)
            } else {
                (Some(group), tracks, Mark::Outline(group))
            };
            let drop = TrackDrop {
                group: drop_group,
                before,
            };
            Some((drop, mark))
        }
        RowKind::Track(_) | RowKind::SubTrack(_) => {
            let track = row.lane?.track;
            let index = match row.group {
                Some(group) => state.groups[&group]
                    .tracks
                    .iter()
                    .position(|id| *id == track),
                None => top_level(LayoutItem::Track(track)),
            }?;
            beside(row.group, index, rows.track_block(track)?)
        }
    }
}

/// The first item from `drop.before` on that does not move: the drop goes before it, or at
/// the end of the list without one.
#[must_use]
pub fn anchor(state: &ProjectState, dragged: &Dragged, drop: TrackDrop) -> Option<LayoutItem> {
    let stays = |item: &LayoutItem| match (dragged, item) {
        (Dragged::Tracks(tracks), LayoutItem::Track(track)) => !tracks.contains(track),
        (Dragged::Group(group), LayoutItem::Group(found)) => group != found,
        _ => true,
    };
    let list = list_of(state, drop.group);
    list.into_iter().skip(drop.before).find(stays)
}

/// The top level, or the tracks of `group`, as items.
fn list_of(state: &ProjectState, group: Option<GroupId>) -> Vec<LayoutItem> {
    match group {
        Some(group) => state.groups.get(&group).map_or_else(Vec::new, |found| {
            found
                .tracks
                .iter()
                .copied()
                .map(LayoutItem::Track)
                .collect()
        }),
        None => state.layout.to_vec(),
    }
}

/// Where `moving` goes to stand before `anchor` in `list`, counted without `moving`, or
/// `None` when it is there already.
fn index_before(
    mut list: Vec<LayoutItem>,
    moving: LayoutItem,
    anchor: Option<LayoutItem>,
) -> Option<usize> {
    let current = list.iter().position(|item| *item == moving);
    list.retain(|item| *item != moving);
    let index = anchor
        .and_then(|anchor| list.iter().position(|item| *item == anchor))
        .unwrap_or(list.len());
    (current != Some(index)).then_some(index)
}

/// The command that puts `track` before `anchor` in `group` or the top level, if it moves it.
#[must_use]
pub fn track_move(
    state: &ProjectState,
    track: TrackId,
    group: Option<GroupId>,
    anchor: Option<LayoutItem>,
) -> Option<EditCommand> {
    let index = index_before(list_of(state, group), LayoutItem::Track(track), anchor)?;
    Some(EditCommand::TrackMove {
        track,
        index,
        group,
    })
}

#[must_use]
pub fn group_move(
    state: &ProjectState,
    group: GroupId,
    anchor: Option<LayoutItem>,
) -> Option<EditCommand> {
    let index = index_before(list_of(state, None), LayoutItem::Group(group), anchor)?;
    Some(EditCommand::GroupMove { group, index })
}

/// Why the tracks cannot all go where `drop` puts them, if one of them cannot.
fn refusal(state: &ProjectState, dragged: &Dragged, drop: TrackDrop) -> Option<String> {
    let (Dragged::Tracks(tracks), Some(group)) = (dragged, drop.group) else {
        return None;
    };
    tracks
        .iter()
        .find_map(|&track| can_join_group(state, track, group).err())
        .map(|error| error.to_string())
}

impl App {
    /// The release of a header: moves what was dragged, as one undo step.
    pub(crate) fn drop_tracks(&mut self) {
        let Some(drag) = self.view.track_drag.take() else {
            return;
        };
        let Some(point) = drag.at else {
            if let Some(track) = drag.collapse {
                self.select_track(track);
            }
            return;
        };
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let state = session.state();
        let y = point.y + self.view.viewport.scroll_y_px;
        let folded = &self.view.folded_groups;
        let found = drop_at(state, &self.arrange_rows(), folded, &drag.dragged, y);
        let Some((drop, _)) = found else {
            return;
        };
        if let Some(reason) = refusal(state, &drag.dragged, drop) {
            self.show_error(reason);
            return;
        }
        let anchor = anchor(state, &drag.dragged, drop);
        match drag.dragged {
            Dragged::Group(group) => {
                if let Some(command) = group_move(state, group, anchor) {
                    self.apply_edit(command);
                }
            }
            Dragged::Tracks(tracks) => self.move_tracks(&tracks, drop.group, anchor),
        }
    }

    fn move_tracks(
        &mut self,
        tracks: &[TrackId],
        group: Option<GroupId>,
        anchor: Option<LayoutItem>,
    ) {
        let label = if tracks.len() == 1 {
            "Move track"
        } else {
            "Move tracks"
        };
        for &track in tracks {
            // Each index is read from the project as the moves before it left it.
            let Some(session) = self.session.as_ref() else {
                break;
            };
            let Some(command) = track_move(session.state(), track, group, anchor) else {
                continue;
            };
            self.begin_gesture(label.to_owned());
            self.apply_edit(command);
        }
        self.end_gesture();
    }
}

/// The dragged header and the mark of the drop. It takes no events, and is always there so
/// that a drag never rebuilds the widgets below.
pub(crate) fn layer(app: &App) -> Element<'_, Message> {
    drawn(app).unwrap_or_else(|| Space::new().into())
}

fn drawn(app: &App) -> Option<Element<'_, Message>> {
    let drag = app.view.track_drag.as_ref()?;
    let point = drag.at?;
    let state = app.session.as_ref()?.state();
    let rows = app.arrange_rows();
    let scroll = app.view.viewport.scroll_y_px;
    // Window coordinates of a point of the list's rows.
    let in_window =
        |x: f32, y: f32| app.header_point_in_window(Point::new(x, RULER_HEIGHT + y - scroll));
    let placed = |content: Element<'static, Message>, at: Point| {
        container(content).padding(Padding {
            left: at.x.max(0.0),
            top: at.y.max(0.0),
            ..Padding::ZERO
        })
    };

    let mut layers = stack![Space::new().width(Length::Fill).height(Length::Fill)];
    let dim = Color {
        a: 0.6,
        ..theme::PANEL
    };
    let dimmed: Vec<(f32, f32)> = match &drag.dragged {
        Dragged::Tracks(tracks) => tracks
            .iter()
            .filter_map(|&track| rows.track_block(track))
            .collect(),
        Dragged::Group(group) => rows.group_block(*group).into_iter().collect(),
    };
    for (top, bottom) in dimmed {
        let cover = container(Space::new().width(TRACK_HEADER_WIDTH).height(bottom - top))
            .style(theme::zone(dim));
        layers = layers.push(placed(cover.into(), in_window(0.0, top)));
    }
    let y = point.y + scroll;
    match drop_at(state, &rows, &app.view.folded_groups, &drag.dragged, y) {
        Some((drop, _)) if refusal(state, &drag.dragged, drop).is_some() => {}
        Some((_, Mark::Line { y, inside })) => {
            let x = if inside { GROUP_INDENT } else { 0.0 };
            let line = container(
                Space::new()
                    .width(TRACK_HEADER_WIDTH - x)
                    .height(LINE_WIDTH),
            )
            .style(theme::zone(theme::TEXT));
            layers = layers.push(placed(line.into(), in_window(x, y - LINE_WIDTH / 2.0)));
        }
        Some((_, Mark::Outline(group))) => {
            let (top, _) = rows.group_block(group)?;
            let outline = container(
                Space::new()
                    .width(TRACK_HEADER_WIDTH)
                    .height(layout::GROUP_ROW_HEIGHT),
            )
            .style(outlined(None, LINE_WIDTH));
            layers = layers.push(placed(outline.into(), in_window(0.0, top)));
        }
        None => {}
    }
    let at = app.header_point_in_window(Point::new(
        point.x + GHOST_OFFSET.0,
        RULER_HEIGHT + point.y + GHOST_OFFSET.1,
    ));
    Some(layers.push(placed(ghost(state, drag), at)).into())
}

/// A header's name line, drawn without controls so that it takes no events.
fn ghost(state: &ProjectState, drag: &TrackDrag) -> Element<'static, Message> {
    let (icon, name, color) = match drag.pressed {
        RowKind::Track(track) => (
            track_icon(state, track),
            state.tracks[&track].name.clone(),
            track_color(state, track),
        ),
        RowKind::Group(group) => (
            Icon::Folder,
            state.groups[&group].name.clone(),
            theme::TEXT_MUTED,
        ),
        RowKind::SubTrack(_) => return Space::new().into(),
    };
    let others = match &drag.dragged {
        Dragged::Tracks(tracks) => tracks.len().saturating_sub(1),
        Dragged::Group(_) => 0,
    };
    let more = (others > 0).then(|| Element::from(theme::small(format!("+{others}"))));
    let bar = container(Space::new())
        .width(4)
        .height(Length::Fill)
        .style(theme::zone(color));
    let line = row![theme::icon(icon), theme::body(name)]
        .extend(more)
        .spacing(6)
        .align_y(Alignment::Center);
    let content = row![bar, column![line].padding([0, 10])]
        .height(Length::Fill)
        .align_y(Alignment::Center);
    let background = Color {
        a: GHOST_ALPHA,
        ..theme::PANEL
    };
    container(content)
        .width(GHOST_WIDTH)
        .height(layout::GROUP_ROW_HEIGHT)
        .style(outlined(Some(background), 1.0))
        .into()
}

fn outlined(background: Option<Color>, width: f32) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style {
        background: background.map(Into::into),
        text_color: Some(theme::TEXT),
        border: iced::Border {
            color: theme::TEXT,
            width,
            radius: 4.0.into(),
        },
        ..container::Style::default()
    }
}

#[cfg(test)]
mod tests {
    use daw_model::{MixerChannel, TrackKind};
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{app_with_project, choose, edit, is_enabled};
    use crate::groups::GroupMessage;

    /// A, then the group Kit with B and C, then D.
    struct Rig {
        app: App,
        tracks: [TrackId; 4],
        group: GroupId,
        _dir: TempDir,
    }

    fn rig() -> Rig {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let tracks = ["A", "B", "C", "D"].map(|name| {
            let command = EditCommand::TrackAdd {
                name: name.to_owned(),
                output: Default::default(),
                kind: TrackKind::Audio,
            };
            TrackId::new(edit(&mut app, command).unwrap())
        });
        let command = EditCommand::GroupAdd {
            name: Some("Kit".to_owned()),
            tracks: vec![tracks[1], tracks[2]],
        };
        let group = GroupId::new(edit(&mut app, command).unwrap());
        Rig {
            app,
            tracks,
            group,
            _dir: dir,
        }
    }

    fn send(app: &mut App, message: Message) {
        drop(app.update(message));
    }

    fn state(app: &App) -> &ProjectState {
        app.session.as_ref().unwrap().state()
    }

    /// The layout as names, a group's tracks in brackets.
    fn listed(app: &App) -> String {
        let state = state(app);
        let name = |track: &TrackId| state.tracks[track].name.clone();
        let items = state.layout.iter().map(|item| match item {
            LayoutItem::Track(track) => name(track),
            LayoutItem::Group(group) => {
                let inside: Vec<String> = state.groups[group].tracks.iter().map(name).collect();
                format!("[{}]", inside.join(" "))
            }
        });
        items.collect::<Vec<_>>().join(" ")
    }

    /// A height a quarter, half or three quarters down the header of `row`.
    fn at(app: &App, row: RowKind, part: f32) -> f32 {
        let rows = app.arrange_rows();
        let found = rows.rows().iter().find(|found| found.kind == row);
        let found = found.expect("the row shows");
        found.top + found.height * part
    }

    fn drag(app: &mut App, row: RowKind, y: f32) {
        send(app, Message::ReorderStart(row));
        send(app, Message::ReorderMove(Point::new(20.0, y)));
        send(app, Message::ReorderEnd);
    }

    #[test]
    fn a_drop_lands_where_the_pointer_shows() {
        let mut rig = rig();
        let [a, b, c, d] = rig.tracks.map(RowKind::Track);
        let kit = RowKind::Group(rig.group);
        let cases = [
            (d, a, 0.25, "D A [B C]"),
            (d, a, 0.75, "A D [B C]"),
            (d, b, 0.25, "A [D B C]"),
            (d, b, 0.75, "A [B D C]"),
            (d, kit, 0.1, "A D [B C]"),
            (d, kit, 0.6, "A [B C D]"),
            (a, c, 0.75, "[B C A] D"),
            (kit, a, 0.25, "[B C] A D"),
            (kit, d, 0.75, "A D [B C]"),
        ];
        for (dragged, over, part, expected) in cases {
            let y = at(&rig.app, over, part);
            drag(&mut rig.app, dragged, y);
            assert_eq!(
                listed(&rig.app),
                expected,
                "{dragged:?} on {over:?} at {part}"
            );
            assert_eq!(state(&rig.app).tracks_in_order().len(), 4);
            send(&mut rig.app, Message::Undo);
            assert_eq!(listed(&rig.app), "A [B C] D", "one undo step");
        }
        let below = rig.app.arrange_rows().height() + 40.0;
        drag(&mut rig.app, a, below);
        assert_eq!(listed(&rig.app), "[B C] D A");
        drag(&mut rig.app, b, below + 100.0);
        assert_eq!(listed(&rig.app), "[C] D A B");
    }

    #[test]
    fn a_folded_group_takes_a_drop_in_its_middle_and_is_passed_at_its_bottom() {
        let mut rig = rig();
        let [a, _, _, d] = rig.tracks.map(RowKind::Track);
        let kit = RowKind::Group(rig.group);
        send(
            &mut rig.app,
            Message::Groups(GroupMessage::ToggleFold(rig.group)),
        );

        let y = at(&rig.app, kit, 0.5);
        drag(&mut rig.app, d, y);
        assert_eq!(listed(&rig.app), "A [B C D]");
        let y = at(&rig.app, kit, 0.9);
        drag(&mut rig.app, a, y);
        assert_eq!(listed(&rig.app), "[B C D] A");

        // A group with no tracks folds too, which its header has to be told.
        let command = EditCommand::GroupAdd {
            name: None,
            tracks: Vec::new(),
        };
        let empty = GroupId::new(edit(&mut rig.app, command).unwrap());
        send(
            &mut rig.app,
            Message::Groups(GroupMessage::ToggleFold(empty)),
        );
        let empty = RowKind::Group(empty);
        let y = at(&rig.app, empty, 0.5);
        drag(&mut rig.app, a, y);
        assert_eq!(listed(&rig.app), "[B C D] [A]");
        send(&mut rig.app, Message::Undo);
        let y = at(&rig.app, empty, 0.9);
        drag(&mut rig.app, a, y);
        assert_eq!(listed(&rig.app), "[B C D] [] A");
    }

    #[test]
    fn a_drag_ends_when_what_it_drags_is_gone() {
        type Row = fn(&Rig) -> RowKind;
        let track: Row = |rig| RowKind::Track(rig.tracks[3]);
        let group: Row = |rig| RowKind::Group(rig.group);
        let cases = [
            (track, Message::DeleteSelection),
            (group, Message::DeleteSelection),
            // Undoes the grouping, the last edit of the rig.
            (group, Message::Undo),
        ];
        for (dragged, removal) in cases {
            let mut rig = rig();
            let row = dragged(&rig);
            send(&mut rig.app, Message::ReorderStart(row));
            send(&mut rig.app, Message::ReorderMove(Point::new(20.0, 200.0)));

            send(&mut rig.app, removal.clone());

            drop(rig.app.view());
            assert!(rig.app.view.track_drag.is_none(), "{row:?} {removal:?}");
            let before = listed(&rig.app);
            send(&mut rig.app, Message::ReorderEnd);
            assert_eq!(listed(&rig.app), before);
        }
    }

    #[test]
    fn a_drop_that_changes_nothing_or_is_refused_edits_nothing() {
        let mut rig = rig();
        let [a, _, _, d] = rig.tracks.map(RowKind::Track);
        let kit = RowKind::Group(rig.group);
        let before = rig
            .app
            .session
            .as_ref()
            .unwrap()
            .undo_label()
            .map(str::to_owned);
        for (dragged, over, part) in [(a, a, 0.75), (kit, d, 0.25)] {
            let y = at(&rig.app, over, part);
            drag(&mut rig.app, dragged, y);
        }
        let after = rig.app.session.as_ref().unwrap().undo_label();
        assert_eq!(after, before.as_deref());

        // The group sends to D, so D cannot join it, and A stays put with it.
        let send_to_bus = EditCommand::RoutingAddSend {
            from: MixerChannel::Group(rig.group),
            to_bus: rig.tracks[3],
            gain_db: 0.0,
            pre_fader: false,
        };
        edit(&mut rig.app, send_to_bus);
        send(
            &mut rig.app,
            Message::ModifiersChanged(iced::keyboard::Modifiers::CTRL),
        );
        send(&mut rig.app, Message::SelectTrack(rig.tracks[0]));
        send(&mut rig.app, Message::ReorderStart(d));
        send(&mut rig.app, Message::ReorderEnd);
        send(&mut rig.app, Message::ModifiersChanged(Default::default()));
        let y = at(&rig.app, kit, 0.6);
        drag(&mut rig.app, a, y);
        assert_eq!(listed(&rig.app), "A [B C] D");
        assert!(rig.app.status.as_deref().unwrap().contains("sends to"));
        assert!(rig.app.view.track_drag.is_none());
    }

    #[test]
    fn several_tracks_land_together_in_list_order_as_one_undo_step() {
        let mut rig = rig();
        let [_, b, _, d] = rig.tracks;
        send(&mut rig.app, Message::SelectTrack(d));
        send(
            &mut rig.app,
            Message::ModifiersChanged(iced::keyboard::Modifiers::CTRL),
        );
        send(&mut rig.app, Message::ReorderStart(RowKind::Track(b)));
        send(&mut rig.app, Message::ModifiersChanged(Default::default()));

        let y = at(&rig.app, RowKind::Track(rig.tracks[0]), 0.25);
        drag(&mut rig.app, RowKind::Track(d), y);
        assert_eq!(listed(&rig.app), "B D A [C]");
        send(&mut rig.app, Message::Undo);
        assert_eq!(listed(&rig.app), "A [B C] D");
    }

    #[test]
    fn move_up_and_down_go_one_place_in_their_own_list() {
        let mut rig = rig();
        let [a, _, c, _] = rig.tracks;
        send(&mut rig.app, Message::SelectTrack(a));
        choose(&mut rig.app, "Track", "Move Track Down");
        assert_eq!(listed(&rig.app), "[B C] A D", "past the whole group");

        send(&mut rig.app, Message::SelectTrack(c));
        assert!(!is_enabled(&rig.app, "Track", "Move Track Down"));
        choose(&mut rig.app, "Track", "Move Track Up");
        assert_eq!(listed(&rig.app), "[C B] A D");
    }

    #[test]
    fn a_track_that_triggers_its_group_cannot_join_it() {
        let mut rig = rig();
        let [_, _, _, d] = rig.tracks;
        let info: daw_model::PluginInfo = serde_json::from_value(serde_json::json!({
            "id": "test.absent", "name": "Absent", "vendor": "", "version": "1",
            "description": "", "role": "effect", "features": [],
            "format": "clap", "bundle_path": "/x.clap", "audio_inputs": [], "audio_outputs": [],
            "receives_midi": false, "has_gui": false, "params": [],
        }))
        .unwrap();
        let external = daw_model::ExternalDevice::new(&info, daw_model::DeviceCategory::Effect);
        let insert = EditCommand::DeviceInsert {
            target: daw_model::DeviceTarget::Track(d),
            index: None,
            name: None,
            device: daw_model::DeviceKind::External(external),
        };
        let to_device = daw_model::DeviceId::new(edit(&mut rig.app, insert).unwrap());
        let set = EditCommand::RoutingSetSidechain {
            to_device,
            port: 1,
            from: daw_model::SidechainSource::Group(rig.group),
            pre_fader: true,
        };
        edit(&mut rig.app, set);

        let y = at(&rig.app, RowKind::Group(rig.group), 0.6);
        send(&mut rig.app, Message::ReorderStart(RowKind::Track(d)));
        send(&mut rig.app, Message::ReorderMove(Point::new(20.0, y)));
        let drag = rig.app.view.track_drag.as_ref().unwrap();
        let scrolled = y + rig.app.view.viewport.scroll_y_px;
        let (drop, _) = drop_at(
            state(&rig.app),
            &rig.app.arrange_rows(),
            &rig.app.view.folded_groups,
            &drag.dragged,
            scrolled,
        )
        .expect("over the group");
        assert!(
            refusal(state(&rig.app), &drag.dragged, drop).is_some(),
            "while dragging"
        );
        send(&mut rig.app, Message::ReorderEnd);

        assert_eq!(listed(&rig.app), "A [B C] D", "when dropped");
        assert!(rig.app.status.as_deref().unwrap().contains("sidechain"));
    }
}
