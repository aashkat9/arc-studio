//! What the menus do that the zones do not already: deleting, placing, toggling, and opening
//! cards or fields. Each is built from the same `EditCommand`s the CLI uses.

use daw_model::{ClipId, DeviceCategory, DeviceTarget, EditCommand, GroupId, PlacementId};
use iced::Task;
use iced::widget::operation;

use std::time::Instant;

use crate::app::{App, ClipFade, ClipFadeKind, MenuMessage, MenuState, Message};
use crate::control_bar::{signature_id, tempo_id};
use crate::dialogs::{Dialog, Recovery};
use crate::dock::{chain_of, selected_device_slot, selected_effects};
use crate::removal::Removal;
use crate::track_drag::Dragged;

impl App {
    pub(crate) fn menu_message(&mut self, message: MenuMessage) {
        match message {
            MenuMessage::Open(index) => {
                if self
                    .view
                    .menu
                    .as_ref()
                    .is_some_and(|menu| menu.open == index)
                {
                    self.view.menu = None;
                    return;
                }
                let can_recover = self.session.as_ref().is_some_and(|session| {
                    session.pending_recovery().ok().flatten().is_some()
                        || session.leftover_takes() > 0
                });
                self.view.menu = Some(MenuState {
                    open: index,
                    submenu: None,
                    can_recover,
                });
            }
            MenuMessage::Hover(index) => {
                if let Some(menu) = self.view.menu.as_mut().filter(|menu| menu.open != index) {
                    menu.open = index;
                    menu.submenu = None;
                }
            }
            MenuMessage::Submenu(entry) => {
                if let Some(menu) = self.view.menu.as_mut() {
                    menu.submenu = entry;
                }
                if let Some(menu) = self.view.context_menu.as_mut() {
                    menu.submenu = entry;
                }
            }
        }
    }

    /// Forgets a selection whose track or placement is gone, after a delete or an undo.
    pub(crate) fn prune_selection(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let state = session.state();
        if self
            .view
            .selected_track
            .is_some_and(|track| !state.tracks.contains_key(&track))
        {
            self.view.selected_track = None;
        }
        if self
            .view
            .selected_group
            .is_some_and(|group| !state.groups.contains_key(&group))
        {
            self.view.selected_group = None;
        }
        // A drag draws what it drags, so it ends with it. With one of several gone it ends
        // too: moving only the rest would be a surprise.
        if self
            .view
            .track_drag
            .as_ref()
            .is_some_and(|drag| match &drag.dragged {
                Dragged::Tracks(tracks) => {
                    tracks.iter().any(|track| !state.tracks.contains_key(track))
                }
                Dragged::Group(group) => !state.groups.contains_key(group),
            })
        {
            self.view.track_drag = None;
        }
        // A folded group hides its tracks, and a hidden one is not among several.
        let folded = &self.view.folded_groups;
        self.view.selected_tracks.retain(|track| {
            state.tracks.contains_key(track)
                && state
                    .group_of(*track)
                    .is_none_or(|group| !folded.contains(&group))
        });
        if self.view.selected_tracks.len() < 2 {
            self.view.selected_tracks.clear();
        } else if self.view.selected_track.is_none() {
            self.view.selected_track = self.view.selected_tracks.first().copied();
        }
        if self
            .view
            .selected_placement
            .is_some_and(|placement| !state.placements.contains_key(&placement))
        {
            self.view.selected_placement = None;
        }
        // Delete must not remove what is not highlighted, and a folded track shows no
        // sub-track row.
        if self.view.selected_sub_track.is_some_and(|sub_track| {
            let track = state.track_of_sub_track(sub_track);
            track != self.view.selected_track
                || track.is_none_or(|track| self.view.folded_tracks.contains(&track))
        }) {
            self.view.selected_sub_track = None;
        }
        self.view
            .selected_placements
            .retain(|placement| state.placements.contains_key(placement));
        self.prune_dock_selection();
    }

    /// Drops a dock target or device that no longer exists, so the dock never shows a stale chain.
    fn prune_dock_selection(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let state = session.state();
        let target_exists = self
            .view
            .dock_target
            .is_some_and(|target| chain_of(state, target).is_some());
        if !target_exists {
            self.view.dock_target = self.view.selected_track.map(DeviceTarget::Track);
        }
        let device_shown = selected_device_slot(self).is_some();
        if !device_shown {
            self.view.selected_device = None;
        }
    }

    /// Removes `placement` whether or not it is selected.
    pub(crate) fn delete_placement(&mut self, placement: PlacementId) {
        let selected = self.view.selected_placement == Some(placement)
            || self.view.selected_placements.contains(&placement);
        if self.view.selected_placement == Some(placement) {
            self.view.selected_placement = None;
        }
        let removed = self
            .session
            .as_ref()
            .and_then(|session| session.state().placements.get(&placement).cloned());
        if self
            .apply_edit(EditCommand::PlacementRemove { placement })
            .is_none()
        {
            return;
        }
        if let Some(removed) = removed {
            self.clip_fades.push(ClipFade {
                kind: ClipFadeKind::Out {
                    placement: removed,
                    selected,
                },
                started: Instant::now(),
            });
        }
    }

    /// Deletes the selected notes, or else the selected device, or else the selected placement,
    /// or else the selected sub-track, or else the selected track.
    pub(crate) fn delete_selection(&mut self) {
        if self.delete_selected_notes() {
            return;
        }
        if selected_effects(self).len() > 1 {
            self.delete_selected_devices();
            return;
        }
        if let Some(device) = self.view.selected_device {
            // On a Drum Kit the key empties the selected pad.
            if self.clear_pad(device, self.pad_view(device).selected) {
                return;
            }
            // The generator cannot be deleted, and the key must not go on to the clip or track.
            let is_generator = self.session.as_ref().is_some_and(|session| {
                session
                    .state()
                    .devices
                    .get(&device)
                    .is_some_and(|device| device.category() == DeviceCategory::Generator)
            });
            if !is_generator {
                self.request_removal(Removal::Devices(vec![device]));
            }
            return;
        }
        if !self.view.selected_placements.is_empty() {
            self.delete_placements();
            return;
        }
        if let Some(placement) = self.view.selected_placement {
            self.apply_edit(EditCommand::PlacementRemove { placement });
            return;
        }
        // Before the track: only the sub-track's row is highlighted.
        if let Some(sub_track) = self.view.selected_sub_track {
            self.delete_sub_track(sub_track);
            return;
        }
        // The key does nothing with several tracks selected.
        if !self.view.selected_tracks.is_empty() {
            return;
        }
        if let Some(group) = self.view.selected_group {
            self.request_removal(Removal::Group(group));
            return;
        }
        // A clip selected in a folded group selects its track, which has no row to light.
        if let Some(track) = self.view.selected_track
            && !self.is_hidden(track)
        {
            self.request_removal(Removal::Track(track));
        }
    }

    /// Removes the boxed placements as one undo step.
    fn delete_placements(&mut self) {
        let placements = std::mem::take(&mut self.view.selected_placements);
        self.begin_gesture("Delete clips".to_owned());
        if self.gesture.is_none() {
            return;
        }
        for placement in placements {
            self.apply_edit(EditCommand::PlacementRemove { placement });
        }
        self.end_gesture();
    }

    /// Removes every placement of `clip`, then the clip, as one undo step.
    pub(crate) fn delete_clip(&mut self, clip: ClipId) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let placements: Vec<_> = session
            .state()
            .placements
            .iter()
            .filter(|(_, placement)| placement.clip == clip)
            .map(|(id, _)| *id)
            .collect();
        self.begin_gesture("Delete clip".to_owned());
        if self.gesture.is_none() {
            return;
        }
        for placement in placements {
            self.apply_edit(EditCommand::PlacementRemove { placement });
        }
        self.apply_edit(EditCommand::ClipRemove { clip });
        self.end_gesture();
    }

    /// Puts the selected placement's clip on the selected track at the playhead.
    pub(crate) fn place_on_selected_track(&mut self) {
        let (Some(placement), Some(track)) =
            (self.view.selected_placement, self.view.selected_track)
        else {
            return;
        };
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Some((clip, from)) = session
            .state()
            .placements
            .get(&placement)
            .map(|found| (found.clip, found.track))
        else {
            return;
        };
        let start = self.playhead();
        let applied = self.apply_edit(EditCommand::PlacementAdd {
            clip,
            track,
            start,
            end: None,
            sub_track: None,
        });
        if let Some(created) = applied.and_then(|applied| applied.created) {
            let created = daw_model::PlacementId::new(created);
            self.select_placement(Some(created));
            self.note_arrivals([(created, from)]);
        }
    }

    /// Flips mute (`mute` true) or solo on the selected track.
    pub(crate) fn toggle_selected_track(&mut self, mute: bool) {
        if !self.view.selected_tracks.is_empty() {
            return;
        }
        if let Some(group) = self.view.selected_group {
            self.toggle_group_mixer(group, mute);
            return;
        }
        let Some(track) = self.view.selected_track else {
            return;
        };
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Some(found) = session.state().tracks.get(&track) else {
            return;
        };
        let (mute, solo) = if mute {
            (Some(!found.mute), None)
        } else {
            (None, Some(!found.solo))
        };
        self.apply_edit(EditCommand::TrackSetMixer {
            track,
            gain_db: None,
            pan: None,
            mute,
            solo,
        });
    }

    fn toggle_group_mixer(&mut self, group: GroupId, mute: bool) {
        let found = self
            .session
            .as_ref()
            .and_then(|session| session.state().groups.get(&group));
        let Some(found) = found else {
            return;
        };
        let (mute, solo) = if mute {
            (Some(!found.mute), None)
        } else {
            (None, Some(!found.solo))
        };
        self.apply_edit(EditCommand::GroupSetMixer {
            group,
            gain_db: None,
            pan: None,
            mute,
            solo,
        });
    }

    pub(crate) fn focus_tempo(&mut self) -> Task<Message> {
        let Some(session) = self.session.as_ref() else {
            return Task::none();
        };
        let bpm = session.state().tempo_map.bpm_at(self.playhead());
        self.view.tempo_edit_playhead = Some(self.playhead());
        self.view.tempo_text = Some(bpm.to_string());
        operation::focus(tempo_id())
    }

    pub(crate) fn focus_signature(&mut self) -> Task<Message> {
        let Some(session) = self.session.as_ref() else {
            return Task::none();
        };
        let signature = session
            .state()
            .time_signatures
            .signature_at(self.playhead());
        self.view.signature_edit_playhead = Some(self.playhead());
        self.view.signature_text =
            Some(format!("{}/{}", signature.numerator, signature.denominator));
        operation::focus(signature_id())
    }

    pub(crate) fn show_recover(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let autosave = match session.pending_recovery() {
            Ok(autosave) => autosave,
            Err(error) => return self.show_error(error.to_string()),
        };
        match Recovery::new(autosave, session.leftover_takes()) {
            Some(recovery) => self.dialog = Some(Dialog::Recover(recovery)),
            None => self.show_error("There is no unsaved work to recover."),
        }
    }
}
