//! What the arrange zones do: selection, drags, tracks, tempo, scrolling and waveform loading.

use std::collections::BTreeSet;
use std::sync::Arc;

use daw_core::waveform_peaks;
use daw_model::{
    Clip, ClipId, DeviceKind, EditCommand, PlacementId, RuntimeAction, StockDevice, Tick,
    TickRange, TrackId, TrackKind, bar_beat_sixteenth, bar_start,
};
use iced::Task;
use iced::widget::operation;
use iced::widget::scrollable::AbsoluteOffset;

use std::time::Instant;

use crate::app::{App, ClipFade, ClipFadeKind, Message};
use crate::arrange_rows::{Lane, RowKind};
use crate::dialogs::{AddTrackForm, Dialog};
use crate::dock::DockTab;
use crate::instruments::InstrumentChoice;
use crate::layout::RULER_HEIGHT;
use crate::timeline_hit::drop_refusal;
use crate::track_drag::{Dragged, TrackDrag};
use crate::tracks::headers_id;
use daw_core::Applied;

/// Peaks builds that run at once. Each decodes a whole file, so more would only slow the
/// first waveforms down.
const MAX_PEAK_BUILDS: usize = 2;

impl App {
    /// One step of a drag. The first step opens the gesture; `EndGesture` closes and saves it.
    pub(crate) fn drag_edit(&mut self, label: String, command: EditCommand) -> Option<Applied> {
        if self.gesture.is_none() {
            self.begin_gesture(label);
        }
        self.apply_live_edit(command)
    }

    /// An error the user caused: it replaces the status line instead of adding to it.
    pub(crate) fn show_error(&mut self, message: impl Into<String>) {
        self.add_status(message);
    }

    pub(crate) fn select_placement(&mut self, placement: Option<PlacementId>) {
        self.view.selected_placement = placement;
        self.view.selected_placements.clear();
        // Delete now means the clip again, not the notes picked in it.
        self.view.piano_roll.selected.clear();
        let Some(id) = placement else {
            return;
        };
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Some(found) = session.state().placements.get(&id) else {
            return;
        };
        let (track, sub_track) = (found.track, found.sub_track);
        self.select_track(track);
        self.view.selected_sub_track = sub_track;
        // A clip is edited in the Editor; `select_track` showed the Devices tab.
        self.view.dock_tab = DockTab::Editor;
    }

    pub(crate) fn select_placements(&mut self, placements: BTreeSet<PlacementId>) {
        // Delete must mean these clips, not a device or notes picked earlier.
        self.view.selected_placement = None;
        self.view.selected_device = None;
        self.view.piano_roll.selected.clear();
        self.view.selected_placements = placements;
    }

    pub(crate) fn move_placement(&mut self, placement: PlacementId, start: Tick, lane: Lane) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Some(current) = session.state().placements.get(&placement) else {
            return;
        };
        if current.range.start == start && Lane::of(current) == lane {
            return;
        }
        // The project check runs only when the drag ends, so a wrong row is refused here.
        if drop_refusal(session.state(), placement, lane.track).is_some() {
            return;
        }
        let origin = Lane::of(current);
        self.drag_origins.entry(placement).or_insert(origin);
        self.drag_edit(
            "Move placement".to_owned(),
            EditCommand::PlacementMove {
                placement,
                start,
                track: Some(lane.track),
                sub_track: lane.sub_track,
            },
        );
        if self.view.selected_placement == Some(placement) {
            self.follow_selected_clip(lane);
        }
    }

    /// One step of dragging a placement's edge.
    pub(crate) fn resize_placement(&mut self, placement: PlacementId, start: Tick, end: Tick) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Some(current) = session.state().placements.get(&placement) else {
            return;
        };
        if current.range.start == start && current.range.end == end {
            return;
        }
        self.drag_edit(
            "Trim placement".to_owned(),
            EditCommand::PlacementResize {
                placement,
                start,
                end,
            },
        );
    }

    pub(crate) fn split_placements(&mut self, placements: Vec<PlacementId>, at: Tick) {
        if placements.is_empty() {
            return;
        }
        self.apply_edit(EditCommand::PlacementSplit { placements, at });
    }

    /// Stamps a copy of the selected clip when it is on this track, and otherwise a new clip
    /// one bar long: MIDI on an instrument track, an empty placeholder on an audio track. The
    /// new placement becomes the selection, so the next click on the same track stamps it
    /// again.
    pub(crate) fn pencil_click(&mut self, lane: Lane, tick: Tick) {
        let Lane { track, sub_track } = lane;
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let state = session.state();
        let Some(kind) = state.tracks.get(&track).map(|found| found.kind) else {
            return;
        };
        let template = self.view.selected_placement.filter(|id| {
            let Some(placement) = state.placements.get(id) else {
                return false;
            };
            let has_content = state
                .clips
                .get(&placement.clip)
                .is_some_and(|clip| !matches!(clip, Clip::Empty(_)));
            placement.track == track && has_content
        });
        let signatures = &state.time_signatures;
        let bar = bar_beat_sixteenth(signatures, tick).bar;
        let bar_ticks = bar_start(signatures, bar + 1).0 - bar_start(signatures, bar).0;
        let created = match (template, kind) {
            (Some(placement), _) => self.created_by(EditCommand::PlacementDuplicate {
                placement,
                track,
                start: tick,
                sub_track,
            }),
            (None, TrackKind::Audio) => self.created_by(EditCommand::PlacementAddEmpty {
                track,
                start: tick,
                end: Tick(tick.0 + bar_ticks),
                sub_track,
            }),
            (None, TrackKind::Instrument) => self.add_midi_placement(lane, tick, Tick(bar_ticks)),
        };
        if let Some(created) = created {
            let created = PlacementId::new(created);
            self.view.selected_placement = Some(created);
            self.view.selected_placements.clear();
            self.follow_selected_clip(lane);
            if template.is_none() && kind == TrackKind::Instrument {
                // A new MIDI clip is there to be written in.
                self.select_placement(Some(created));
            }
            self.clip_fades.push(ClipFade {
                kind: ClipFadeKind::In(created),
                started: Instant::now(),
            });
        }
    }

    /// The ID `command` made, or `None` when it failed.
    fn created_by(&mut self, command: EditCommand) -> Option<u64> {
        self.apply_edit(command)?.created
    }

    /// A new MIDI clip on `track`, as one undo step.
    fn add_midi_placement(&mut self, lane: Lane, start: Tick, length: Tick) -> Option<u64> {
        self.begin_gesture("Add MIDI clip".to_owned());
        self.gesture.as_ref()?;
        let placement = self
            .created_by(EditCommand::MidiClipAdd { length })
            .and_then(|clip| {
                self.created_by(EditCommand::PlacementAdd {
                    clip: ClipId::new(clip),
                    track: lane.track,
                    start,
                    end: None,
                    sub_track: lane.sub_track,
                })
            });
        self.end_gesture();
        placement
    }

    pub(crate) fn seek(&mut self, tick: Tick) {
        self.run_transport(&RuntimeAction::TransportSeek { tick });
        self.show_playhead_at(tick);
    }

    /// Moves the drawn playhead now. The engine applies a seek within a few milliseconds, but
    /// the GUI only reads it back on the next tick, which is up to 250 ms away while stopped.
    pub(crate) fn show_playhead_at(&mut self, tick: Tick) {
        if let Some(telemetry) = self.telemetry.as_mut() {
            telemetry.transport.position_tick = tick;
        }
    }

    pub(crate) fn clear_loop(&mut self) {
        self.view.loop_range = None;
        self.run_transport(&RuntimeAction::SetLoop { range: None });
    }

    pub(crate) fn set_loop_range(&mut self, range: TickRange) {
        self.view.loop_range = Some(range);
        self.run_transport(&RuntimeAction::SetLoop { range: Some(range) });
    }

    fn run_transport(&mut self, action: &RuntimeAction) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Err(error) = session.run(action).map(|_| ()) {
            self.add_status(error.to_string());
        }
    }

    /// Scrolls the canvas and keeps the header column level with it.
    pub(crate) fn scroll(&mut self, dx_px: f32, dy_px: f32) -> Task<Message> {
        // The last row may scroll up to the top, which needs no knowledge of the window height.
        let max_scroll_y = self.arrange_rows().rows().last().map_or(0.0, |row| row.top);
        self.view.viewport.scroll_by(dx_px, dy_px, max_scroll_y);
        operation::scroll_to(
            headers_id(),
            AbsoluteOffset {
                x: 0.0,
                y: self.view.viewport.scroll_y_px,
            },
        )
    }

    /// Queues each asset on the timeline or on a Drum Kit pad that has no peaks yet and starts as many builds as
    /// [`MAX_PEAK_BUILDS`] allows.
    pub(crate) fn request_missing_peaks(&mut self) -> Task<Message> {
        let Some(session) = self.session.as_ref() else {
            return Task::none();
        };
        let state = session.state();
        let clip_assets = state.placements.values().filter_map(|placement| {
            let clip = state.clips.get(&placement.clip).and_then(Clip::as_audio)?;
            Some(clip.asset)
        });
        let pad_assets = state
            .devices
            .values()
            .filter_map(|device| match &device.kind {
                DeviceKind::Stock(StockDevice::DrumKit(kit)) => Some(kit),
                _ => None,
            })
            .flat_map(|kit| kit.pads.values().flat_map(|pad| &pad.layers))
            .map(|layer| layer.asset);
        for asset_id in clip_assets.chain(pad_assets) {
            if self.view.peaks.contains_key(&asset_id)
                || !self.view.requested_peaks.insert(asset_id)
            {
                continue;
            }
            self.view.peaks_queue.push_back(asset_id);
        }
        self.start_peak_builds()
    }

    /// Opening a project with many uncached files would otherwise decode them all at once.
    fn start_peak_builds(&mut self) -> Task<Message> {
        let Some(session) = self.session.as_ref() else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        while self.view.peaks_in_flight < MAX_PEAK_BUILDS {
            let Some(asset_id) = self.view.peaks_queue.pop_front() else {
                break;
            };
            let Some(asset) = session.state().assets.get(&asset_id).cloned() else {
                continue;
            };
            let file = session.file().to_path_buf();
            self.view.peaks_in_flight += 1;
            let build = crate::dialogs::on_thread(move || {
                waveform_peaks(&file, &asset)
                    .map(Arc::new)
                    .map_err(|error| error.to_string())
            });
            tasks.push(Task::perform(build, move |result| {
                let result = result.unwrap_or_else(|| Err("the waveform build stopped".to_owned()));
                Message::PeaksLoaded(asset_id, result)
            }));
        }
        Task::batch(tasks)
    }

    /// Stores the peaks, and starts the next queued build now that one has finished.
    pub(crate) fn peaks_loaded(
        &mut self,
        asset: daw_model::AssetId,
        result: Result<Arc<daw_core::Peaks>, String>,
    ) -> Task<Message> {
        // A project opened meanwhile resets the count, so this can be a build from before it.
        self.view.peaks_in_flight = self.view.peaks_in_flight.saturating_sub(1);
        match result {
            Ok(peaks) => {
                self.view.peaks.insert(asset, peaks);
            }
            Err(error) => self.add_status(format!("No waveform: {error}")),
        }
        self.start_peak_builds()
    }

    /// "Audio N" or "Instrument N", counting the tracks of that kind.
    pub(crate) fn default_track_name(&self, kind: TrackKind) -> String {
        let count = self.session.as_ref().map_or(0, |session| {
            let tracks = session.state().tracks.values();
            tracks.filter(|track| track.kind == kind).count()
        });
        let word = match kind {
            TrackKind::Audio => "Audio",
            TrackKind::Instrument => "Instrument",
        };
        format!("{word} {}", count + 1)
    }

    /// `base`, or `base` with the first number that no track has.
    pub(crate) fn free_track_name(&self, base: &str) -> String {
        let taken = |name: &str| {
            self.session.as_ref().is_some_and(|session| {
                let tracks = session.state().tracks.values();
                tracks.into_iter().any(|track| track.name == name)
            })
        };
        let mut name = base.to_owned();
        let mut number = 1;
        while taken(&name) {
            number += 1;
            name = format!("{base} {number}");
        }
        name
    }

    pub(crate) fn add_default_track(&mut self, kind: TrackKind) -> Option<TrackId> {
        let name = self.default_track_name(kind);
        self.add_track_of(kind, name)
    }

    /// Adds a track and selects it. Inside a gesture that is already open, it joins that one.
    pub(crate) fn add_track_of(&mut self, kind: TrackKind, name: String) -> Option<TrackId> {
        let owns_gesture = self.gesture.is_none();
        if owns_gesture {
            self.begin_gesture("Add track".to_owned());
        }
        self.gesture.as_ref()?;
        let track = self
            .created_by(EditCommand::TrackAdd {
                name,
                output: Default::default(),
                kind,
            })
            .map(TrackId::new);
        if let Some(track) = track {
            self.select_track(track);
        }
        if owns_gesture {
            self.end_gesture();
        }
        track
    }

    pub(crate) fn show_add_track(&mut self) {
        if self.session.is_none() {
            return;
        }
        self.dialog = Some(Dialog::AddTrack(AddTrackForm {
            kind: TrackKind::Audio,
            name: None,
            audio_name: self.default_track_name(TrackKind::Audio),
            instrument_name: self.free_track_name(StockDevice::generators()[0].default_name()),
            instrument: InstrumentChoice::default(),
            search: String::new(),
            filter: Default::default(),
            layered: false,
            layers: Vec::new(),
            layers_name: self.free_track_name("Layers"),
        }));
    }

    pub(crate) fn start_rename(&mut self, row: RowKind) {
        let Some(name) = self.row_name(row) else {
            return;
        };
        self.view.renaming = Some((row, name));
    }

    fn row_name(&self, row: RowKind) -> Option<String> {
        let state = self.session.as_ref()?.state();
        match row {
            RowKind::Track(track) => Some(state.tracks.get(&track)?.name.clone()),
            RowKind::SubTrack(sub_track) => Some(state.sub_tracks.get(&sub_track)?.name.clone()),
            RowKind::Group(group) => Some(state.groups.get(&group)?.name.clone()),
        }
    }

    pub(crate) fn change_rename(&mut self, text: String) {
        if let Some((_, current)) = self.view.renaming.as_mut() {
            *current = text;
        }
    }

    pub(crate) fn commit_rename(&mut self) {
        let Some((row, text)) = self.view.renaming.clone() else {
            return;
        };
        let name = text.trim().to_owned();
        if name.is_empty() {
            self.show_error(match row {
                RowKind::Track(_) => "A track needs a name.",
                RowKind::SubTrack(_) => "A sub-track needs a name.",
                RowKind::Group(_) => "A group needs a name.",
            });
            return;
        }
        self.view.renaming = None;
        if self.row_name(row).is_none_or(|current| current == name) {
            return;
        }
        self.apply_edit(match row {
            RowKind::Track(track) => EditCommand::TrackRename { track, name },
            RowKind::SubTrack(sub_track) => EditCommand::SubTrackRename { sub_track, name },
            RowKind::Group(group) => EditCommand::GroupRename { group, name },
        });
    }

    pub(crate) fn change_tempo_text(&mut self, text: String) {
        if self.view.tempo_text.is_none() {
            self.view.tempo_edit_playhead = Some(self.playhead());
        }
        self.view.tempo_text = Some(text);
    }

    pub(crate) fn change_signature_text(&mut self, text: String) {
        if self.view.signature_text.is_none() {
            self.view.signature_edit_playhead = Some(self.playhead());
        }
        self.view.signature_text = Some(text);
    }

    /// Tempo and signature changes apply from the start of the project while there is only
    /// one, and otherwise from the start of the bar `playhead` is in.
    fn change_tick(&self, point_count: usize, playhead: Tick) -> Tick {
        let Some(session) = self.session.as_ref() else {
            return Tick(0);
        };
        if point_count <= 1 {
            return Tick(0);
        }
        let signatures = &session.state().time_signatures;
        bar_start(signatures, bar_beat_sixteenth(signatures, playhead).bar)
    }

    pub(crate) fn commit_tempo(&mut self) {
        let Some(text) = self.view.tempo_text.clone() else {
            return;
        };
        let Ok(bpm) = text.trim().parse::<f64>() else {
            self.show_error("The tempo must be a number, such as 120.");
            return;
        };
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let playhead = self
            .view
            .tempo_edit_playhead
            .unwrap_or_else(|| self.playhead());
        let tick = self.change_tick(session.state().tempo_map.points().count(), playhead);
        if self
            .apply_edit(EditCommand::SetTempo { tick, bpm })
            .is_some()
        {
            self.view.tempo_text = None;
            self.view.tempo_edit_playhead = None;
        }
    }

    pub(crate) fn commit_signature(&mut self) {
        let Some(text) = self.view.signature_text.clone() else {
            return;
        };
        let parsed = text
            .trim()
            .split_once('/')
            .and_then(|(numerator, denominator)| {
                Some((
                    numerator.trim().parse::<u8>().ok()?,
                    denominator.trim().parse::<u8>().ok()?,
                ))
            });
        let Some((numerator, denominator)) = parsed else {
            self.show_error("The time signature must look like 4/4.");
            return;
        };
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let playhead = self
            .view
            .signature_edit_playhead
            .unwrap_or_else(|| self.playhead());
        let tick = self.change_tick(session.state().time_signatures.points().count(), playhead);
        let applied = self.apply_edit(EditCommand::SetTimeSignature {
            tick,
            numerator,
            denominator,
        });
        if applied.is_some() {
            self.view.signature_text = None;
            self.view.signature_edit_playhead = None;
        }
    }

    pub(crate) fn cancel_text_edits(&mut self) {
        self.view.renaming = None;
        self.view.renaming_device = None;
        self.view.instrument_list.renaming = None;
        self.view.tempo_text = None;
        self.view.signature_text = None;
        self.view.tempo_edit_playhead = None;
        self.view.signature_edit_playhead = None;
    }

    /// A press on a track's or a group's header: selects, and may start a drag.
    pub(crate) fn press_header(&mut self, row: RowKind) {
        let modifiers = self.view.modifiers;
        let origin = self.view.header_pointer;
        let origin = iced::Point::new(origin.x, origin.y - RULER_HEIGHT);
        // Clicking a header shows it in the inspector, not the clip selected before.
        self.view.selected_placement = None;
        self.view.selected_placements.clear();
        let mut collapse = None;
        let dragged = match row {
            RowKind::Group(group) => {
                self.select_group(group);
                Dragged::Group(group)
            }
            RowKind::Track(track) if modifiers.command() => {
                self.toggle_in_selection(track);
                return;
            }
            RowKind::Track(track) if modifiers.shift() => {
                self.select_range(track);
                return;
            }
            RowKind::Track(track) => {
                // One of several is kept as it is, so that they can be dragged together.
                if self.view.selected_tracks.contains(&track) {
                    collapse = Some(track);
                } else {
                    self.select_track(track);
                }
                Dragged::Tracks(self.selected_track_list())
            }
            // A sub-track has a press of its own and does not move by dragging.
            RowKind::SubTrack(_) => return,
        };
        self.view.track_drag = Some(TrackDrag {
            dragged,
            pressed: row,
            origin,
            at: None,
            collapse,
        });
    }
}
