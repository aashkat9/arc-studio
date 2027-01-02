//! What the Arrange view does with groups: selecting headers, folding, their menus, grouping,
//! ungrouping and deleting.

use std::collections::BTreeSet;

use daw_model::{DeviceTarget, EditCommand, GroupId, ProjectState, TrackId};

use crate::app::App;
use crate::arrange_rows::RowKind;
use crate::context_menu::MenuSubject;
use crate::dock::DockTab;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupMessage {
    ToggleFold(GroupId),
    Select(GroupId),
    /// A press on its strip in the Mixer: its effects, in the Devices tab.
    Open(GroupId),
    OpenMenu(GroupId),
    /// Group Track, or Group N Tracks: the selected tracks go into a new group.
    GroupSelection,
    /// An empty group.
    Add,
    Ungroup(GroupId),
    /// Delete Group and Tracks.
    Delete(GroupId),
}

impl App {
    pub(crate) fn group_message(&mut self, message: GroupMessage) {
        match message {
            GroupMessage::ToggleFold(group) => self.toggle_group(group),
            GroupMessage::Select(group) => {
                self.view.rows_held = true;
                self.select_group(group);
            }
            GroupMessage::Open(group) => self.open_group(group),
            GroupMessage::OpenMenu(group) => {
                self.select_group(group);
                let at = self.header_point_in_window(self.view.header_pointer);
                self.open_context_menu(MenuSubject::Group(group), at);
            }
            GroupMessage::GroupSelection => self.add_group(self.selected_track_list()),
            GroupMessage::Add => self.add_group(Vec::new()),
            GroupMessage::Ungroup(group) => self.ungroup(group),
            GroupMessage::Delete(group) => self.delete_group(group),
        }
    }

    fn project(&self) -> Option<&ProjectState> {
        Some(self.session.as_ref()?.state())
    }

    /// The selected tracks in the order they are listed: all of them, or the one.
    pub(crate) fn selected_track_list(&self) -> Vec<TrackId> {
        let Some(state) = self.project() else {
            return Vec::new();
        };
        let mut tracks = state.tracks_in_order();
        tracks.retain(|track| self.is_selected(*track));
        tracks
    }

    pub(crate) fn is_selected(&self, track: TrackId) -> bool {
        self.view.selected_tracks.contains(&track) || self.view.selected_track == Some(track)
    }

    /// Whether `track` is inside a folded group, so that it has no row of its own.
    pub(crate) fn is_hidden(&self, track: TrackId) -> bool {
        self.project()
            .and_then(|state| state.group_of(track))
            .is_some_and(|group| self.view.folded_groups.contains(&group))
    }

    /// Selects a group, which shows its effects. No track, clip or device stays selected.
    pub(crate) fn select_group(&mut self, group: GroupId) {
        self.select_placement(None);
        if self.view.dock_tab == DockTab::Editor {
            self.view.dock_tab = DockTab::Devices;
        }
        self.view.selected_track = None;
        self.view.selected_tracks.clear();
        self.view.selected_sub_track = None;
        self.view.selected_device = None;
        self.view.selected_group = Some(group);
        self.view.dock_target = Some(daw_model::DeviceTarget::Group(group));
    }

    /// Ctrl+click: adds `track` to the selection or takes it out. The last one stays.
    pub(crate) fn toggle_in_selection(&mut self, track: TrackId) {
        let mut selected: BTreeSet<TrackId> = self.selected_track_list().into_iter().collect();
        let mut clicked = Some(track);
        if !selected.insert(track) {
            if selected.len() == 1 {
                return;
            }
            selected.remove(&track);
            // Another one becomes the track the inspector and the dock follow.
            clicked = self
                .view
                .selected_track
                .filter(|found| *found != track)
                .or_else(|| selected.first().copied());
        }
        let Some(clicked) = clicked else {
            return;
        };
        self.select_several(clicked, selected);
        self.view.select_anchor = Some(track);
    }

    /// Shift+click: every track row from the anchor to `track`. Tracks in a folded group have
    /// no row, so they are not taken.
    pub(crate) fn select_range(&mut self, track: TrackId) {
        let shown: Vec<TrackId> = self
            .arrange_rows()
            .rows()
            .iter()
            .filter_map(|row| match row.kind {
                RowKind::Track(id) => Some(id),
                RowKind::SubTrack(_) | RowKind::Group(_) => None,
            })
            .collect();
        let anchor = self.view.select_anchor.or(self.view.selected_track);
        let position = |wanted: Option<TrackId>| shown.iter().position(|id| Some(*id) == wanted);
        let (Some(from), Some(to)) = (position(anchor), position(Some(track))) else {
            self.select_track(track);
            return;
        };
        let range = shown[from.min(to)..=from.max(to)].iter().copied().collect();
        self.select_several(track, range);
        self.view.select_anchor = anchor;
    }

    fn select_several(&mut self, clicked: TrackId, selected: BTreeSet<TrackId>) {
        self.select_track(clicked);
        if selected.len() > 1 {
            self.view.selected_tracks = selected;
        }
    }

    fn open_group(&mut self, group: GroupId) {
        self.view.dock_tab = DockTab::Devices;
        self.view.dock_collapsed = false;
        self.select_group(group);
    }

    fn toggle_group(&mut self, group: GroupId) {
        if self.view.folded_groups.remove(&group) {
            return;
        }
        self.view.folded_groups.insert(group);
        // Delete must never remove what folding hid.
        if self
            .view
            .selected_track
            .is_some_and(|track| self.is_hidden(track))
        {
            self.select_group(group);
        }
    }

    fn add_group(&mut self, tracks: Vec<TrackId>) {
        let command = EditCommand::GroupAdd { name: None, tracks };
        let created = self.apply_edit(command).and_then(|applied| applied.created);
        if let Some(id) = created {
            let group = GroupId::new(id);
            // An undone group gives its ID back, so this one may be another's that was folded.
            self.view.folded_groups.remove(&group);
            self.view
                .unfolded_strips
                .remove(&DeviceTarget::Group(group));
            self.select_group(group);
        }
    }

    fn ungroup(&mut self, group: GroupId) {
        let Some(found) = self.project().and_then(|state| state.groups.get(&group)) else {
            return;
        };
        let (name, effects) = (found.name.clone(), found.device_chain.len());
        if self
            .apply_edit(EditCommand::GroupRemove { group })
            .is_none()
        {
            return;
        }
        let message = match effects {
            0 => return,
            1 => format!("{name} was ungrouped and its 1 effect was removed"),
            _ => format!("{name} was ungrouped and its {effects} effects were removed"),
        };
        if let Some(after) = self.project().cloned() {
            self.offer_undo(message, after);
        }
    }

    pub(crate) fn delete_group(&mut self, group: GroupId) {
        let Some(found) = self.project().and_then(|state| state.groups.get(&group)) else {
            return;
        };
        let name = found.name.clone();
        let tracks = found.tracks.clone();
        let message = match tracks.len() {
            0 => format!("{name} was deleted"),
            1 => format!("{name} and its 1 track were deleted"),
            count => format!("{name} and its {count} tracks were deleted"),
        };
        self.begin_gesture("Delete group".to_owned());
        if self.gesture.is_none() {
            return;
        }
        for track in tracks {
            self.apply_edit(EditCommand::TrackRemove { track });
        }
        self.apply_edit(EditCommand::GroupRemove { group });
        self.end_gesture();
        if let Some(after) = self.project().cloned() {
            self.offer_undo(message, after);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use daw_model::{DeviceKind, GainParams, PlacementId, StockDevice, Tick, TrackKind};
    use iced::keyboard::Modifiers;
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{app_with_project, choose, edit, is_enabled};
    use crate::app::{Message, Toast};
    use crate::arrange_rows::Lane;
    use crate::timeline_hit::group_moves;

    fn send(app: &mut App, message: Message) {
        drop(app.update(message));
    }

    fn state(app: &App) -> &ProjectState {
        app.session.as_ref().unwrap().state()
    }

    fn three_tracks() -> (App, [TrackId; 3], TempDir) {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let tracks = ["A", "B", "C"].map(|name| {
            let command = EditCommand::TrackAdd {
                name: name.to_owned(),
                output: Default::default(),
                kind: TrackKind::Audio,
            };
            TrackId::new(edit(&mut app, command).unwrap())
        });
        (app, tracks, dir)
    }

    fn click(app: &mut App, track: TrackId, modifiers: Modifiers) {
        send(app, Message::ModifiersChanged(modifiers));
        send(app, Message::ReorderStart(RowKind::Track(track)));
        send(app, Message::ReorderEnd);
        send(app, Message::ModifiersChanged(Modifiers::empty()));
    }

    fn only_group(app: &App) -> GroupId {
        *state(app).groups.keys().next().expect("a group")
    }

    fn offers_undo(app: &App) -> bool {
        app.toasts.iter().any(Toast::offers_undo)
    }

    #[test]
    fn ctrl_and_shift_clicks_select_several_and_a_plain_click_selects_one() {
        let (mut app, [a, b, c], _dir) = three_tracks();
        click(&mut app, a, Modifiers::empty());
        click(&mut app, c, Modifiers::SHIFT);
        assert_eq!(app.selected_track_list(), [a, b, c]);
        click(&mut app, b, Modifiers::CTRL);
        assert_eq!(app.selected_track_list(), [a, c]);

        // A press keeps them all, for a drag; the release without one selects the track.
        send(&mut app, Message::ReorderStart(RowKind::Track(c)));
        assert_eq!(app.selected_track_list(), [a, c]);
        send(&mut app, Message::ReorderEnd);
        assert_eq!(app.selected_track_list(), [c]);

        click(&mut app, c, Modifiers::CTRL);
        assert_eq!(app.selected_track_list(), [c], "the last one stays");
    }

    #[test]
    fn the_menu_groups_the_selection_and_ungrouping_undoes_in_one_step() {
        let (mut app, [a, b, c], _dir) = three_tracks();
        click(&mut app, a, Modifiers::empty());
        click(&mut app, b, Modifiers::CTRL);
        assert!(!is_enabled(&app, "Track", "Delete Track"));
        app.delete_selection();
        assert_eq!(
            state(&app).tracks.len(),
            3,
            "Delete does nothing on several"
        );

        choose(&mut app, "Track", "Group 2 Tracks");
        let group = only_group(&app);
        assert_eq!(state(&app).groups[&group].tracks, [a, b]);
        assert_eq!(app.view.selected_group, Some(group));
        assert!(app.selected_track_list().is_empty());

        choose(&mut app, "Track", "Ungroup");
        assert!(state(&app).groups.is_empty());
        assert!(!offers_undo(&app), "no effects were lost");
        send(&mut app, Message::Undo);
        assert_eq!(state(&app).groups[&group].tracks, [a, b]);

        let command = EditCommand::DeviceInsert {
            target: DeviceTarget::Group(group),
            index: None,
            name: None,
            device: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
        };
        edit(&mut app, command);
        send(&mut app, Message::Groups(GroupMessage::Ungroup(group)));
        assert!(offers_undo(&app));

        send(&mut app, Message::Undo);
        send(&mut app, Message::Groups(GroupMessage::Delete(group)));
        assert_eq!(state(&app).tracks_in_order(), [c]);
        assert!(state(&app).groups.is_empty());
        send(&mut app, Message::Undo);
        assert_eq!(state(&app).tracks_in_order(), [a, b, c]);
    }

    #[test]
    fn folding_over_the_selected_track_selects_the_group_and_delete_keeps_what_it_hid() {
        let (mut app, [a, b, _], _dir) = three_tracks();
        click(&mut app, a, Modifiers::empty());
        click(&mut app, b, Modifiers::CTRL);
        send(&mut app, Message::Groups(GroupMessage::GroupSelection));
        let group = only_group(&app);
        click(&mut app, a, Modifiers::empty());

        send(&mut app, Message::Groups(GroupMessage::ToggleFold(group)));
        assert_eq!(app.view.selected_group, Some(group));
        assert!(app.selected_track_list().is_empty());
        send(&mut app, Message::Groups(GroupMessage::ToggleFold(group)));
        assert!(!app.view.folded_groups.contains(&group));
    }

    #[test]
    fn clips_dragged_out_of_a_folded_group_move_in_time_only() {
        let (mut app, [a, b, c], _dir) = three_tracks();
        let [inside, outside] = [a, c].map(|track| {
            let command = EditCommand::PlacementAddEmpty {
                track,
                start: Tick(0),
                end: Tick(960),
                sub_track: None,
            };
            PlacementId::new(edit(&mut app, command).unwrap())
        });
        click(&mut app, a, Modifiers::empty());
        click(&mut app, b, Modifiers::CTRL);
        send(&mut app, Message::Groups(GroupMessage::GroupSelection));
        let group = only_group(&app);
        send(&mut app, Message::Groups(GroupMessage::ToggleFold(group)));

        let rows = app.arrange_rows();
        // The pointer is over C's row, two lanes further down.
        let over = rows.rows().len() - 1;
        for selected in [vec![inside], vec![inside, outside]] {
            let selected: BTreeSet<PlacementId> = selected.into_iter().collect();
            let origins = BTreeMap::new();
            let moves = group_moves(
                state(&app),
                &rows,
                &selected,
                &origins,
                inside,
                Tick(960),
                over,
            );
            assert_eq!(moves.len(), selected.len());
            for (id, start, lane) in moves {
                assert_eq!(start, Tick(960));
                assert_eq!(lane, Lane::of(&state(&app).placements[&id]));
            }
        }
    }

    #[test]
    fn a_new_group_starts_open_when_it_gets_the_id_of_a_folded_one() {
        let (mut app, _, _dir) = three_tracks();
        send(&mut app, Message::Groups(GroupMessage::Add));
        let group = only_group(&app);
        send(&mut app, Message::Groups(GroupMessage::ToggleFold(group)));
        app.view.unfolded_strips.insert(DeviceTarget::Group(group));

        send(&mut app, Message::Undo);
        send(&mut app, Message::Redo);
        assert!(app.view.folded_groups.contains(&group), "it was not new");

        send(&mut app, Message::Undo);
        send(&mut app, Message::Groups(GroupMessage::Add));

        assert_eq!(only_group(&app), group, "the ID is given out again");
        assert!(!app.view.folded_groups.contains(&group));
        assert!(
            !app.view
                .unfolded_strips
                .contains(&DeviceTarget::Group(group))
        );
    }

    #[test]
    fn a_right_click_on_a_group_header_leaves_its_menu_open() {
        let (mut app, _, _dir) = three_tracks();
        send(&mut app, Message::Groups(GroupMessage::Add));
        let group = only_group(&app);

        send(&mut app, Message::Groups(GroupMessage::OpenMenu(group)));

        // The menu covers the header list, which then reports that the pointer left it.
        send(&mut app, Message::ReorderLeave);
        send(&mut app, Message::ReorderMove(iced::Point::new(1.0, 1.0)));

        let menu = app.view.context_menu.expect("open");
        assert_eq!(menu.subject, MenuSubject::Group(group));
    }
}
