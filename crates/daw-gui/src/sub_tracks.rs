//! What the Arrange view does with sub-tracks: folding, selecting, their menus and deleting.

use std::time::Instant;

use daw_core::{apply_overlap_spread, spread_overlaps};
use daw_model::{EditCommand, ProjectState, SubTrackId, TrackId};
use iced::Animation;

use crate::app::App;
use crate::arrange_rows::{ArrangeRows, Lane};
use crate::context_menu::MenuSubject;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubTrackMessage {
    ToggleFold(TrackId),
    /// A press on a sub-track's header.
    Select(SubTrackId),
    OpenTrackMenu(TrackId),
    OpenMenu(SubTrackId),
    Add(TrackId),
    /// Move Overlapping Clips to Sub-Tracks.
    Spread(TrackId),
    MuteAll(TrackId),
    Delete(SubTrackId),
    /// The button of the message that says a sub-track was deleted.
    UndoDelete,
}

impl App {
    pub(crate) fn arrange_rows(&self) -> ArrangeRows {
        self.session
            .as_ref()
            .map_or_else(ArrangeRows::default, |session| {
                let now = Instant::now();
                let grown = self
                    .view
                    .sub_track_rows
                    .iter()
                    .map(|(row, open)| (*row, open.interpolate(0.0, 1.0, now)))
                    .collect();
                ArrangeRows::grown(
                    session.state(),
                    &self.view.folded_tracks,
                    &self.view.folded_groups,
                    &grown,
                )
            })
    }

    /// Starts the selected sub-track's row growing and any other shrinking, and forgets the
    /// rows that are back to rest. While a press on the timeline is held the rows stay put:
    /// one shrinking above the pointer would slide another lane under a dragged clip.
    pub(crate) fn sync_sub_track_rows(&mut self) {
        if self.view.rows_held {
            return;
        }
        let now = Instant::now();
        let selected = self.view.selected_sub_track;
        let rows = &mut self.view.sub_track_rows;
        rows.retain(|(row, open)| Some(*row) == selected || open.value() || open.is_animating(now));
        for (row, open) in rows.iter_mut() {
            let wanted = Some(*row) == selected;
            if open.value() != wanted {
                open.go_mut(wanted, now);
            }
        }
        if let Some(selected) = selected
            && rows.iter().all(|(row, _)| *row != selected)
        {
            let open = Animation::new(false).quick().go(true, now);
            rows.push((selected, open));
        }
    }

    /// Whether a row is still growing or shrinking.
    pub(crate) fn sub_track_rows_moving(&self) -> bool {
        let now = Instant::now();
        self.view
            .sub_track_rows
            .iter()
            .any(|(_, open)| open.is_animating(now))
    }

    pub(crate) fn sub_track_message(&mut self, message: SubTrackMessage) {
        match message {
            SubTrackMessage::ToggleFold(track) => self.toggle_sub_tracks(track),
            SubTrackMessage::Select(sub_track) => self.select_sub_track(sub_track),
            SubTrackMessage::OpenTrackMenu(track) => {
                self.select_placement(None);
                // On one of several it keeps them all.
                if !self.view.selected_tracks.contains(&track) {
                    self.select_track(track);
                }
                self.open_header_menu(MenuSubject::Track(track));
            }
            SubTrackMessage::OpenMenu(sub_track) => {
                self.select_sub_track(sub_track);
                self.open_header_menu(MenuSubject::SubTrack(sub_track));
            }
            SubTrackMessage::Add(track) => {
                let added = self.apply_edit(EditCommand::SubTrackAdd { track, name: None });
                if added.is_some() {
                    self.view.folded_tracks.remove(&track);
                }
            }
            SubTrackMessage::Spread(track) => self.spread_to_sub_tracks(track),
            SubTrackMessage::MuteAll(track) => self.mute_all_sub_tracks(track),
            SubTrackMessage::Delete(sub_track) => self.delete_sub_track(sub_track),
            SubTrackMessage::UndoDelete => self.undo_delete(),
        }
    }

    fn state(&self) -> Option<&ProjectState> {
        Some(self.session.as_ref()?.state())
    }

    fn open_header_menu(&mut self, subject: MenuSubject) {
        let at = self.header_point_in_window(self.view.header_pointer);
        self.open_context_menu(subject, at);
    }

    fn toggle_sub_tracks(&mut self, track: TrackId) {
        if !self.view.folded_tracks.remove(&track) {
            self.view.folded_tracks.insert(track);
        }
    }

    /// The dock and inspector show the sub-track's track; only the sub-track's row is lit.
    fn select_sub_track(&mut self, sub_track: SubTrackId) {
        let Some(track) = self
            .state()
            .and_then(|state| state.track_of_sub_track(sub_track))
        else {
            return;
        };
        self.select_placement(None);
        self.select_track(track);
        self.view.selected_sub_track = Some(sub_track);
    }

    /// Keeps the lit row with the selected clip as it is dragged.
    pub(crate) fn follow_selected_clip(&mut self, lane: Lane) {
        self.view.selected_sub_track = lane
            .sub_track
            .filter(|_| self.view.selected_track == Some(lane.track));
    }

    fn spread_to_sub_tracks(&mut self, track: TrackId) {
        let Some(state) = self.state() else {
            return;
        };
        let spread = spread_overlaps(state, track);
        if spread.moves.is_empty() {
            self.add_status("No clips overlap on this track");
            return;
        }
        self.begin_gesture("Move overlapping clips to sub-tracks".to_owned());
        if self.gesture.is_none() {
            return;
        }
        self.drop_undo_offer();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Err(error) = apply_overlap_spread(session, track, &spread) {
            self.add_status(error.to_string());
        }
        self.end_gesture();
        self.view.folded_tracks.remove(&track);
    }

    /// Mutes every sub-track and clears their solo: a solo would keep the main row silent.
    fn mute_all_sub_tracks(&mut self, track: TrackId) {
        let Some(state) = self.state() else {
            return;
        };
        let rows: Vec<SubTrackId> = sub_tracks_not_muted(state, track).collect();
        if rows.is_empty() {
            return;
        }
        self.begin_gesture("Mute all sub-tracks".to_owned());
        if self.gesture.is_none() {
            return;
        }
        for sub_track in rows {
            self.apply_edit(EditCommand::SubTrackSetMixer {
                sub_track,
                gain_db: None,
                mute: Some(true),
                solo: Some(false),
            });
        }
        self.end_gesture();
    }

    pub(crate) fn delete_sub_track(&mut self, sub_track: SubTrackId) {
        let Some(state) = self.state() else {
            return;
        };
        let Some(found) = state.sub_tracks.get(&sub_track) else {
            return;
        };
        let name = found.name.clone();
        let clips = state
            .placements
            .values()
            .filter(|placement| placement.sub_track == Some(sub_track))
            .count();
        if self
            .apply_edit(EditCommand::SubTrackRemove { sub_track })
            .is_none()
        {
            return;
        }
        let message = match clips {
            0 => format!("{name} was deleted"),
            1 => format!("{name} and its 1 clip was deleted"),
            _ => format!("{name} and its {clips} clips were deleted"),
        };
        if let Some(after) = self.state().cloned() {
            self.offer_undo(message, after);
        }
    }

    /// Undoes the deletion, unless the project has changed since, for example in a plugin's
    /// window: the button must not undo anything else.
    fn undo_delete(&mut self) {
        let Some(after) = self.take_undo_offer() else {
            return;
        };
        if self.state() == Some(&*after) {
            self.undo();
        }
    }
}

/// The sub-tracks of `track` that Mute All would change.
pub(crate) fn sub_tracks_not_muted(
    state: &ProjectState,
    track: TrackId,
) -> impl Iterator<Item = SubTrackId> + '_ {
    let found = state.tracks.get(&track);
    found
        .into_iter()
        .flat_map(|track| track.sub_tracks.iter().copied())
        .filter(|id| {
            state
                .sub_tracks
                .get(id)
                .is_some_and(|sub| !sub.mute || sub.solo)
        })
}

#[cfg(test)]
mod tests {
    use daw_model::{PlacementId, Tick, TrackKind};
    use tempfile::TempDir;

    use super::*;
    use crate::app::Message;
    use crate::app::tests::{app_with_project, edit};
    use crate::arrange_rows::Lane;
    use crate::arrange_rows::RowKind;
    use crate::menus::{self, Entry, Item};
    use crate::timeline_hit::group_moves;

    const BEAT: u64 = 960;

    fn send(app: &mut App, message: Message) {
        drop(app.update(message));
    }

    fn act(app: &mut App, message: SubTrackMessage) {
        send(app, Message::SubTracks(message));
    }

    fn state(app: &App) -> &ProjectState {
        app.session.as_ref().unwrap().state()
    }

    fn add_track(app: &mut App) -> TrackId {
        let command = EditCommand::TrackAdd {
            name: "One".to_owned(),
            output: daw_model::OutputTarget::Parent,
            kind: TrackKind::Audio,
        };
        TrackId::new(edit(app, command).unwrap())
    }

    fn add_sub_track(app: &mut App, track: TrackId) -> SubTrackId {
        let command = EditCommand::SubTrackAdd { track, name: None };
        SubTrackId::new(edit(app, command).unwrap())
    }

    fn add_clip(
        app: &mut App,
        track: TrackId,
        sub_track: Option<SubTrackId>,
        beats: std::ops::Range<u64>,
    ) -> PlacementId {
        let command = EditCommand::PlacementAddEmpty {
            track,
            start: Tick(beats.start * BEAT),
            end: Tick(beats.end * BEAT),
            sub_track,
        };
        PlacementId::new(edit(app, command).unwrap())
    }

    fn row_of(app: &App, placement: PlacementId) -> Option<SubTrackId> {
        state(app).placements[&placement].sub_track
    }

    fn rows(app: &App, track: TrackId) -> Vec<SubTrackId> {
        state(app).tracks[&track].sub_tracks.clone()
    }

    fn menu_item(app: &App, subject: MenuSubject, label: &str) -> Item {
        menus::context_entries(app, subject)
            .into_iter()
            .find_map(|entry| match entry {
                Entry::Item(item) if item.label == label => Some(item),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {label} item"))
    }

    fn choose(app: &mut App, subject: MenuSubject, label: &str) {
        let message = menu_item(app, subject, label).message.expect("enabled");
        send(app, message);
    }

    #[test]
    fn a_selected_sub_track_grows_and_shrinks_again() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let track = add_track(&mut app);
        let sub = add_sub_track(&mut app, track);
        let growing = |app: &App| {
            let rows = &app.view.sub_track_rows;
            rows.iter()
                .map(|(row, open)| (*row, open.value()))
                .collect::<Vec<_>>()
        };

        act(&mut app, SubTrackMessage::Select(sub));
        assert_eq!(growing(&app), [(sub, true)]);
        send(&mut app, Message::SelectTrack(track));
        assert!(growing(&app).iter().all(|(_, open)| !open));
    }

    #[test]
    fn rows_stay_put_while_a_press_on_the_timeline_is_held() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let track = add_track(&mut app);
        let sub = add_sub_track(&mut app, track);
        let clip = add_clip(&mut app, track, Some(sub), 0..1);

        send(&mut app, Message::SelectPlacement(Some(clip)));
        assert!(app.view.sub_track_rows.is_empty());
        send(&mut app, Message::PointerReleased);
        assert_eq!(app.view.sub_track_rows.len(), 1);
    }

    #[test]
    fn a_clip_is_dragged_between_rows_and_the_drag_is_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let track = add_track(&mut app);
        let sub = add_sub_track(&mut app, track);
        let clip = add_clip(&mut app, track, None, 0..4);
        send(&mut app, Message::SelectPlacement(Some(clip)));
        let under = Lane {
            track,
            sub_track: Some(sub),
        };

        for lane in [under, Lane::main(track), under] {
            send(
                &mut app,
                Message::MovePlacement {
                    placement: clip,
                    start: Tick(0),
                    lane,
                },
            );
        }
        send(&mut app, Message::EndGesture);

        assert_eq!(row_of(&app, clip), Some(sub));
        assert_eq!(app.view.selected_sub_track, Some(sub));
        send(&mut app, Message::Undo);
        assert_eq!(row_of(&app, clip), None);
    }

    #[test]
    fn the_pencil_stamps_on_the_clicked_row() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let track = add_track(&mut app);
        let sub = add_sub_track(&mut app, track);
        let lane = Lane {
            track,
            sub_track: Some(sub),
        };

        send(
            &mut app,
            Message::PencilClick {
                lane,
                tick: Tick(0),
            },
        );

        let placed = app.view.selected_placement.unwrap();
        assert_eq!(row_of(&app, placed), Some(sub));
    }

    #[test]
    fn the_menu_items_are_one_undo_step_each_and_say_when_they_cannot_be_used() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let track = add_track(&mut app);
        let menu = MenuSubject::Track(track);
        app.view.quick_menu = Some(iced::Point::ORIGIN);
        act(&mut app, SubTrackMessage::OpenTrackMenu(track));
        assert_eq!(app.view.context_menu.map(|m| m.subject), Some(menu));
        assert_eq!(app.view.quick_menu, None);
        assert!(
            menu_item(&app, menu, "Mute All Sub-Tracks")
                .message
                .is_none()
        );

        choose(&mut app, menu, "Add Sub-Track");
        assert_eq!(rows(&app, track).len(), 1);
        send(&mut app, Message::Undo);
        assert!(rows(&app, track).is_empty());

        // Three clips on one row, spread over two new rows.
        let [a, b, c] = [0..3, 1..3, 2..3].map(|beats| add_clip(&mut app, track, None, beats));
        choose(&mut app, menu, "Move Overlapping Clips to Sub-Tracks");
        let added = rows(&app, track);
        assert_eq!(added.len(), 2);
        assert_eq!(
            [a, b, c].map(|clip| row_of(&app, clip)),
            [None, Some(added[0]), Some(added[1])]
        );
        send(&mut app, Message::Undo);
        assert!(rows(&app, track).is_empty());
        assert_eq!(row_of(&app, c), None);
        send(&mut app, Message::Redo);

        // A soloed row would keep the main row silent, so Mute All clears the solo too.
        send(
            &mut app,
            Message::Edit(EditCommand::SubTrackSetMixer {
                gain_db: None,
                sub_track: added[1],
                mute: Some(true),
                solo: Some(true),
            }),
        );
        choose(&mut app, menu, "Mute All Sub-Tracks");
        assert_eq!(
            state(&app)
                .rows_playing(track)
                .into_iter()
                .collect::<Vec<_>>(),
            [None]
        );
        assert!(
            menu_item(&app, menu, "Mute All Sub-Tracks")
                .message
                .is_none()
        );
        send(&mut app, Message::Undo);
        assert!(!state(&app).sub_tracks[&added[0]].mute);
        assert!(state(&app).sub_tracks[&added[1]].solo);

        app.toasts.clear();
        act(&mut app, SubTrackMessage::Spread(track));
        assert_eq!(app.toasts[0].message, "No clips overlap on this track");
    }

    #[test]
    fn a_sub_track_is_renamed_moved_and_deleted_from_its_menu() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let track = add_track(&mut app);
        let [first, second] = [(); 2].map(|()| add_sub_track(&mut app, track));
        let menu = MenuSubject::SubTrack(first);
        assert!(menu_item(&app, menu, "Move Up").message.is_none());
        assert!(menu_item(&app, menu, "Delete Sub-Track").destructive);

        choose(&mut app, menu, "Move Down");
        assert_eq!(rows(&app, track), [second, first]);
        assert!(menu_item(&app, menu, "Move Down").message.is_none());

        send(&mut app, Message::RenameStart(RowKind::SubTrack(first)));
        send(&mut app, Message::RenameChanged("  ".to_owned()));
        send(&mut app, Message::RenameCommit);
        assert!(app.view.renaming.is_some(), "a blank name is refused");
        send(&mut app, Message::RenameChanged(" Fills ".to_owned()));
        send(&mut app, Message::RenameCommit);
        assert_eq!(state(&app).sub_tracks[&first].name, "Fills");

        let clip = add_clip(&mut app, track, Some(first), 0..1);
        send(&mut app, Message::SelectPlacement(Some(clip)));
        choose(&mut app, menu, "Delete Sub-Track");
        assert_eq!(rows(&app, track), [second]);
        assert!(state(&app).placements.is_empty());
        assert_eq!(app.view.selected_placement, None);
        assert_eq!(app.view.selected_sub_track, None);
        assert_eq!(app.view.selected_track, Some(track));
    }

    #[test]
    fn the_delete_key_removes_the_selected_sub_track_and_keeps_the_track() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let track = add_track(&mut app);
        let sub = add_sub_track(&mut app, track);
        act(&mut app, SubTrackMessage::Select(sub));
        assert_eq!(app.view.selected_track, Some(track));

        send(&mut app, Message::DeleteSelection);

        assert!(rows(&app, track).is_empty());
        assert!(state(&app).tracks.contains_key(&track));
    }

    #[test]
    fn the_delete_message_undoes_the_deletion_and_nothing_else() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let track = add_track(&mut app);
        let sub = add_sub_track(&mut app, track);
        add_clip(&mut app, track, Some(sub), 0..1);
        add_clip(&mut app, track, Some(sub), 2..3);
        app.toasts.clear();

        act(&mut app, SubTrackMessage::Delete(sub));
        assert_eq!(
            app.toasts[0].message,
            "Sub-track 1 and its 2 clips were deleted"
        );
        act(&mut app, SubTrackMessage::UndoDelete);
        assert_eq!(rows(&app, track), [sub]);
        assert_eq!(state(&app).placements.len(), 2);
        assert!(app.toasts.is_empty());

        // After another edit the message is gone, and pressing late changes nothing.
        act(&mut app, SubTrackMessage::Delete(sub));
        add_clip(&mut app, track, None, 0..1);
        assert!(app.toasts.is_empty());
        act(&mut app, SubTrackMessage::UndoDelete);
        assert!(rows(&app, track).is_empty());

        // A change that did not come through the app, as from a plugin's window.
        let sub = add_sub_track(&mut app, track);
        act(&mut app, SubTrackMessage::Delete(sub));
        let session = app.session.as_mut().unwrap();
        session
            .apply(EditCommand::TrackRename {
                track,
                name: "Other".to_owned(),
            })
            .unwrap();
        act(&mut app, SubTrackMessage::UndoDelete);
        assert_eq!(state(&app).tracks[&track].name, "Other");
        assert!(rows(&app, track).is_empty());
    }

    #[test]
    fn delete_never_removes_a_sub_track_hidden_by_folding() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let track = add_track(&mut app);
        let sub = add_sub_track(&mut app, track);
        let [gone, kept] = [0..1, 2..3].map(|beats| add_clip(&mut app, track, Some(sub), beats));
        act(&mut app, SubTrackMessage::ToggleFold(track));
        send(&mut app, Message::SelectPlacement(Some(gone)));

        send(&mut app, Message::DeleteSelection);

        assert!(!state(&app).placements.contains_key(&gone));
        assert!(state(&app).placements.contains_key(&kept));
        assert_eq!(rows(&app, track), [sub]);
        assert_eq!(app.view.selected_sub_track, None);
        assert_eq!(app.view.selected_track, Some(track));

        act(&mut app, SubTrackMessage::ToggleFold(track));
        act(&mut app, SubTrackMessage::Select(sub));
        act(&mut app, SubTrackMessage::ToggleFold(track));
        assert_eq!(app.view.selected_sub_track, None);
    }

    #[test]
    fn a_group_dragged_away_and_back_returns_to_its_rows() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let track = add_track(&mut app);
        let other = add_track(&mut app);
        let [first, second] = [(); 2].map(|()| add_sub_track(&mut app, track));
        let clips = [first, second].map(|sub| add_clip(&mut app, track, Some(sub), 0..1));
        act(&mut app, SubTrackMessage::ToggleFold(track));
        send(
            &mut app,
            Message::SelectPlacements(clips.into_iter().collect()),
        );
        let drag_to = |app: &mut App, to: TrackId| {
            let list = app.arrange_rows();
            let row = list.slot(Lane::main(to)).unwrap().row;
            let moves = group_moves(
                state(app),
                &list,
                &app.view.selected_placements,
                &app.drag_origins,
                clips[0],
                Tick(0),
                row,
            );
            send(app, Message::MovePlacements(moves));
        };
        let lanes = |app: &App| clips.map(|clip| Lane::of(&state(app).placements[&clip]));
        let began = lanes(&app);

        drag_to(&mut app, other);
        assert_eq!(lanes(&app), [Lane::main(other); 2]);
        drag_to(&mut app, track);
        send(&mut app, Message::EndGesture);
        assert_eq!(lanes(&app), began);

        drag_to(&mut app, other);
        send(&mut app, Message::EndGesture);
        send(&mut app, Message::Undo);
        assert_eq!(lanes(&app), began);
    }

    #[test]
    fn folding_while_scrolled_to_the_end_keeps_the_scroll_in_range() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let track = add_track(&mut app);
        for _ in 0..5 {
            add_sub_track(&mut app, track);
        }
        send(
            &mut app,
            Message::Scrolled {
                dx_px: 0.0,
                dy_px: 10_000.0,
            },
        );
        assert!(app.view.viewport.scroll_y_px > 0.0);

        act(&mut app, SubTrackMessage::ToggleFold(track));

        assert_eq!(app.view.viewport.scroll_y_px, 0.0);
    }
}
