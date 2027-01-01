//! Dragging a sound or a kit out of the library, and dropping it on a pad, a Drum Kit's card
//! or the empty timeline.

use std::path::{Path, PathBuf};

use daw_core::{check_kit, load_sample};
use daw_model::{
    DeviceId, DeviceKind, DeviceTarget, DrumKit, EditCommand, StockDevice, Tick, TrackId, TrackKind,
};
use iced::widget::{Space, container, text};
use iced::{Element, Padding, Point, Task};

use crate::app::{App, Message};
use crate::arrange_rows::{ArrangeRows, Lane};
use crate::browser::{BrowserMessage, Cursor};
use crate::layout::RULER_HEIGHT;
use crate::theme;
use crate::timeline_hit::dragged_tick;
use crate::timeline_math::effective_snap;

/// How far the pointer moves with the button held before a press becomes a drag.
const DRAG_THRESHOLD_PX: f32 = 4.0;
/// Where the dragged name sits from the pointer, clear of what is under it.
const LABEL_OFFSET_PX: f32 = 12.0;

/// Something a library row can be dropped on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropTarget {
    Pad {
        device: DeviceId,
        note: u8,
    },
    /// The layer list of a pad, which takes one more sound.
    Layers {
        device: DeviceId,
        note: u8,
    },
    /// A Drum Kit's card, which takes a whole kit. Its pads and layer list lie inside it.
    Card(DeviceId),
}

/// What a drag would do where it is over the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineDrop {
    /// A sound becomes a clip on `track`, or on a new audio track for `None`.
    AudioClip { lane: Option<Lane>, start: Tick },
    /// A sound over an instrument track, which plays only MIDI.
    Refused { track: TrackId },
    /// A kit becomes a new Drum Kit track.
    KitTrack,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DragMessage {
    RowEnter(Cursor),
    RowExit(Cursor),
    /// The button went down on a row.
    Press(Cursor),
    /// The pointer moved, in window coordinates, with a row held.
    Move(Point),
    Release,
    Enter(DropTarget),
    Leave(DropTarget),
    /// The drag is over the timeline, at this point of it.
    OverTimeline(Point),
    LeaveTimeline,
    /// Alt went down or up.
    Alt(bool),
}

/// What is being dragged.
#[derive(Debug)]
enum Source {
    Row(Cursor),
    Pad { device: DeviceId, note: u8 },
}

/// A row or a pad the button is held on.
#[derive(Debug)]
struct Held {
    source: Source,
    /// Where the pointer first moved from.
    from: Option<Point>,
    at: Point,
    dragging: bool,
    /// How long a dragged sound is, read when the drag starts.
    seconds: Option<f64>,
}

#[derive(Debug, Default)]
pub struct LibraryDrag {
    /// The library row under the pointer.
    hovered: Option<Cursor>,
    held: Option<Held>,
    pad: Option<(DeviceId, u8)>,
    card: Option<DeviceId>,
    layers: Option<(DeviceId, u8)>,
    /// Where on the timeline the pointer is.
    timeline: Option<Point>,
    alt: bool,
}

impl LibraryDrag {
    pub(crate) fn hovers(&self, row: &Cursor) -> bool {
        self.hovered.as_ref() == Some(row)
    }

    pub(crate) fn is_held(&self) -> bool {
        self.held.is_some()
    }

    fn dragged(&self) -> Option<&Held> {
        self.held.as_ref().filter(|held| held.dragging)
    }

    /// Whether a whole kit is being dragged.
    pub(crate) fn drags_kit(&self) -> bool {
        matches!(
            self.dragged(),
            Some(Held {
                source: Source::Row(Cursor::Folder(_) | Cursor::UserFolder(_)),
                ..
            })
        )
    }

    /// The note of `device`'s pad that a drop would land on.
    pub(crate) fn pad_under(&self, device: DeviceId) -> Option<u8> {
        self.dragged()?;
        let (over, note) = self.pad?;
        (over == device).then_some(note)
    }

    /// Whether a sound is being dragged over the layer list of this pad.
    pub(crate) fn over_layers(&self, device: DeviceId, note: u8) -> bool {
        let sound = matches!(
            self.dragged(),
            Some(Held {
                source: Source::Row(Cursor::Sound(_)),
                ..
            })
        );
        sound && self.layers == Some((device, note))
    }

    pub(crate) fn kit_over_card(&self, device: DeviceId) -> bool {
        self.drags_kit() && self.card == Some(device)
    }

    pub(crate) fn is_dragging(&self) -> bool {
        self.dragged().is_some()
    }

    pub(crate) fn timeline_pointer(&self) -> Option<Point> {
        self.timeline
    }

    pub(crate) fn dragged_seconds(&self) -> Option<f64> {
        self.dragged()?.seconds
    }

    /// Lets go of the held row without dropping it. Returns whether one was held.
    pub(crate) fn cancel(&mut self) -> bool {
        self.held.take().is_some()
    }

    fn press(&mut self, row: Cursor) {
        // The pointer is over the library, so whatever is left of an earlier target is stale.
        self.pad = None;
        self.card = None;
        self.layers = None;
        self.timeline = None;
        self.hovered = Some(row.clone());
        self.hold(Source::Row(row));
    }

    /// Holds a filled pad, which the pointer is on.
    pub(crate) fn press_pad(&mut self, device: DeviceId, note: u8) {
        self.pad = Some((device, note));
        self.card = None;
        self.layers = None;
        self.timeline = None;
        self.hold(Source::Pad { device, note });
    }

    fn hold(&mut self, source: Source) {
        self.held = Some(Held {
            source,
            from: None,
            at: Point::ORIGIN,
            dragging: false,
            seconds: None,
        });
    }

    /// Follows the pointer. Sounds, kits and the user's folders can be dragged; the folders
    /// inside a kit and the top of the user's library cannot. Returns the sound whose drag has just started.
    fn move_to(&mut self, at: Point, user_root: Option<&Path>) -> Option<&mut Held> {
        let held = self.held.as_mut()?;
        held.at = at;
        let from = *held.from.get_or_insert(at);
        let draggable = match &held.source {
            Source::Row(Cursor::Folder(key)) => !key.contains('/'),
            Source::Row(Cursor::UserFolder(path)) => Some(path.as_path()) != user_root,
            Source::Row(Cursor::Sound(_)) | Source::Pad { .. } => true,
        };
        if held.dragging || !draggable || from.distance(at) < DRAG_THRESHOLD_PX {
            return None;
        }
        held.dragging = true;
        Some(held)
    }

    fn enter(&mut self, target: DropTarget) {
        match target {
            DropTarget::Pad { device, note } => self.pad = Some((device, note)),
            DropTarget::Card(device) => self.card = Some(device),
            DropTarget::Layers { device, note } => self.layers = Some((device, note)),
        }
    }

    /// Only forgets `target` itself: the next one may have been entered first.
    fn leave(&mut self, target: DropTarget) {
        match target {
            DropTarget::Pad { device, note } if self.pad == Some((device, note)) => self.pad = None,
            DropTarget::Card(device) if self.card == Some(device) => self.card = None,
            DropTarget::Layers { device, note } if self.layers == Some((device, note)) => {
                self.layers = None;
            }
            DropTarget::Pad { .. } | DropTarget::Card(_) | DropTarget::Layers { .. } => {}
        }
    }
}

impl App {
    pub(crate) fn drag_message(&mut self, message: DragMessage) -> Task<Message> {
        let drag = &mut self.browser.drag;
        match message {
            DragMessage::RowEnter(row) => drag.hovered = Some(row),
            DragMessage::RowExit(row) => {
                if drag.hovered == Some(row) {
                    drag.hovered = None;
                }
            }
            DragMessage::Press(row) => {
                drag.press(row);
                self.browser.focused = true;
            }
            DragMessage::Move(at) => {
                let user_root = self.browser.user_root();
                if let Some(held) = self.browser.drag.move_to(at, user_root.as_deref())
                    && let Source::Row(Cursor::Sound(path)) = &held.source
                {
                    // For the length of its ghost. A sound that cannot be read says so when
                    // it is dropped.
                    held.seconds = load_sample(path).ok().map(|sample| sample.seconds());
                }
            }
            DragMessage::Release => return self.release_row(),
            DragMessage::Enter(target) => drag.enter(target),
            DragMessage::Leave(target) => {
                drag.leave(target);
                if matches!(target, DropTarget::Pad { .. }) {
                    self.release_pad();
                }
            }
            DragMessage::OverTimeline(at) => drag.timeline = Some(at),
            DragMessage::LeaveTimeline => drag.timeline = None,
            DragMessage::Alt(alt) => drag.alt = alt,
        }
        Task::none()
    }

    /// Where the drag is over the timeline and what letting go there would do. The timeline
    /// draws this and the release does it.
    pub(crate) fn timeline_drop(&self) -> Option<TimelineDrop> {
        let held = self.browser.drag.dragged()?;
        let at = self.browser.drag.timeline?;
        let Source::Row(row) = &held.source else {
            return None;
        };
        if at.y < RULER_HEIGHT {
            return None;
        }
        let state = self.session.as_ref()?.state();
        let rows = self.arrange_rows();
        let under = rows
            .row_at(ArrangeRows::content_y(&self.view.viewport, at.y))
            .map(|index| rows.rows()[index]);
        if matches!(row, Cursor::Folder(_) | Cursor::UserFolder(_)) {
            return under.is_none().then_some(TimelineDrop::KitTrack);
        }
        // A row that holds no clips takes nothing.
        let lane = match under {
            Some(row) => Some(row.lane?),
            None => None,
        };
        let instrument = lane.map(|lane| lane.track).filter(|id| {
            state
                .tracks
                .get(id)
                .is_some_and(|track| track.kind == TrackKind::Instrument)
        });
        if let Some(track) = instrument {
            return Some(TimelineDrop::Refused { track });
        }
        let snap = effective_snap(self.view.snap.effective(), self.browser.drag.alt);
        let start = dragged_tick(&state.time_signatures, &self.view.viewport, at.x, 0, snap);
        Some(TimelineDrop::AudioClip { lane, start })
    }

    /// Drops a dragged row, or else clicks the row if the pointer is still on it.
    fn release_row(&mut self) -> Task<Message> {
        // Worked out while the row is still held.
        let on_timeline = self.timeline_drop();
        let Some(held) = self.browser.drag.held.take() else {
            return Task::none();
        };
        let row = match held.source {
            Source::Row(row) if held.dragging => {
                self.drop_row(row, on_timeline);
                return Task::none();
            }
            Source::Row(row) => row,
            Source::Pad { device, note } => {
                if held.dragging {
                    self.drop_pad(device, note);
                }
                return Task::none();
            }
        };
        if !self.browser.drag.hovers(&row) {
            return Task::none();
        }
        self.browser_message(match row {
            Cursor::Sound(path) => BrowserMessage::Pick(path),
            Cursor::Folder(key) => BrowserMessage::Folder(key),
            Cursor::UserFolder(path) => BrowserMessage::UserFolder(path),
        })
    }

    /// Swaps the dragged pad with the pad of the same kit it was let go on.
    fn drop_pad(&mut self, device: DeviceId, note: u8) {
        let Some((target, to)) = self.browser.drag.pad else {
            return;
        };
        if target == device && to != note {
            self.swap_pads(device, note, to);
        }
    }

    fn drop_row(&mut self, row: Cursor, on_timeline: Option<TimelineDrop>) {
        let LibraryDrag {
            pad, card, layers, ..
        } = self.browser.drag;
        match row {
            Cursor::Sound(path) => {
                if let Some((device, note)) = pad {
                    self.fill_pad(device, note, path);
                } else if let Some((device, note)) = layers {
                    self.add_layer(device, note, path);
                } else if let Some(TimelineDrop::AudioClip { lane, start }) = on_timeline {
                    self.import_audio_to(path, lane, start);
                }
            }
            row @ (Cursor::Folder(_) | Cursor::UserFolder(_)) => {
                let Some(folder) = self.kit_folder(&row) else {
                    return;
                };
                if let Some(device) = pad.map(|(device, _)| device).or(card) {
                    self.load_kit(device, &folder);
                } else if on_timeline == Some(TimelineDrop::KitTrack) {
                    self.add_kit_track(&folder);
                }
            }
        }
    }

    /// The folder a dragged folder row loads as a kit.
    fn kit_folder(&self, row: &Cursor) -> Option<PathBuf> {
        match row {
            Cursor::Folder(name) => {
                let kit = self.browser.kits().iter().find(|kit| kit.name == *name)?;
                Some(kit.path.clone())
            }
            Cursor::UserFolder(path) => Some(path.clone()),
            Cursor::Sound(_) => None,
        }
    }

    /// A new instrument track that plays the kit in `folder`, as one undo step.
    fn add_kit_track(&mut self, folder: &Path) {
        // Checked first, so that a kit that cannot load leaves no empty track behind.
        if let Err(error) = check_kit(folder) {
            self.show_error(error.to_string());
            return;
        }
        self.begin_gesture("Add Drum Kit track".to_owned());
        if self.gesture.is_none() {
            return;
        }
        let kit = DeviceKind::Stock(StockDevice::DrumKit(DrumKit::default()));
        let name = self.free_track_name(kit.default_name());
        if let Some(track) = self.add_track_of(TrackKind::Instrument, name) {
            self.apply_edit(EditCommand::GeneratorReplace {
                target: DeviceTarget::Track(track),
                device: kit,
            });
            let device = self
                .session
                .as_ref()
                .and_then(|session| session.state().tracks.get(&track))
                .and_then(|track| track.device_chain.first().copied());
            if let Some(device) = device {
                self.load_kit(device, folder);
            }
        }
        self.end_gesture();
    }
}

/// The name of what is being dragged, at the pointer. It takes no events.
pub fn layer(app: &App) -> Element<'_, Message> {
    let Some(held) = app.browser.drag.dragged() else {
        return Space::new().into();
    };
    let name = match &held.source {
        Source::Row(Cursor::Sound(path)) => path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        Source::Row(Cursor::Folder(kit)) => kit.clone(),
        Source::Row(Cursor::UserFolder(path)) => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        Source::Pad { device, note } => app.pad_name(*device, *note).unwrap_or_default(),
    };
    let label = container(text(name).size(theme::LABEL_SIZE))
        .padding([4, 8])
        .style(theme::rounded(theme::RAISED, 4.0));
    container(label)
        .padding(Padding {
            left: held.at.x + LABEL_OFFSET_PX,
            top: held.at.y + LABEL_OFFSET_PX,
            ..Padding::ZERO
        })
        .into()
}

#[cfg(test)]
mod tests {
    use daw_model::EditCommand;
    use std::fs;

    use daw_model::{ProjectState, TrackId};
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::app_with_project;
    use crate::browser::test_library;
    use crate::dock::DockMessage;
    use crate::layout::TRACK_ROW_HEIGHT;

    fn send(app: &mut App, message: Message) {
        drop(app.update(message));
    }

    fn drag(app: &mut App, message: DragMessage) {
        send(app, Message::Drag(message));
    }

    /// Presses `row` and pulls it past the threshold.
    fn pull(app: &mut App, row: Cursor) {
        drag(app, DragMessage::Press(row));
        drag(app, DragMessage::Move(Point::new(10.0, 10.0)));
        drag(app, DragMessage::Move(Point::new(200.0, 200.0)));
    }

    fn state(app: &App) -> &ProjectState {
        app.session.as_ref().unwrap().state()
    }

    /// An app with the test library: a kit "Rusty" of two kicks and a snare.
    fn app_with_library(dir: &TempDir) -> (App, PathBuf) {
        let mut app = app_with_project(dir);
        let root = dir.path().join("library");
        app.browser.set_library(test_library(&root));
        (app, root.join("Rusty"))
    }

    fn add_drum_kit(app: &mut App) -> (TrackId, DeviceId) {
        let track = app
            .add_track_of(TrackKind::Instrument, "Drums".to_owned())
            .unwrap();
        app.apply_edit(EditCommand::GeneratorReplace {
            target: DeviceTarget::Track(track),
            device: DeviceKind::Stock(StockDevice::DrumKit(DrumKit::default())),
        });
        (track, state(app).tracks[&track].device_chain[0])
    }

    fn pads(app: &App, device: DeviceId) -> Vec<u8> {
        match &state(app).devices[&device].kind {
            DeviceKind::Stock(StockDevice::DrumKit(kit)) => kit.pads.keys().copied().collect(),
            _ => Vec::new(),
        }
    }

    fn snare(folder: &Path) -> Cursor {
        Cursor::Sound(folder.join("Snares/Snare.wav"))
    }

    #[test]
    fn a_sound_dragged_onto_a_pad_fills_it_in_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);
        let (_, device) = add_drum_kit(&mut app);

        pull(&mut app, snare(&folder));
        let target = DropTarget::Pad { device, note: 40 };
        drag(&mut app, DragMessage::Enter(target));
        assert_eq!(app.browser.drag.pad_under(device), Some(40));
        drag(&mut app, DragMessage::Release);

        assert_eq!(pads(&app, device), [40]);
        assert_eq!(app.pad_view(device).selected, 40);
        app.undo();
        assert!(pads(&app, device).is_empty());
    }

    #[test]
    fn a_press_and_release_on_a_row_still_clicks_it() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);

        drag(&mut app, DragMessage::Press(snare(&folder)));
        drag(&mut app, DragMessage::Move(Point::new(10.0, 10.0)));
        drag(&mut app, DragMessage::Move(Point::new(12.0, 10.0)));
        drag(&mut app, DragMessage::Release);
        assert_eq!(crate::browser::loaded_name(&app.browser), Some("Snare"));

        // A folder inside a kit cannot be dragged, however far the pointer goes.
        let kicks = Cursor::Folder("Rusty/Kicks".to_owned());
        let shown = app.browser.rows().len();
        pull(&mut app, kicks);
        drag(&mut app, DragMessage::Release);
        assert_eq!(app.browser.rows().len(), shown - 2);
    }

    #[test]
    fn escape_and_a_drop_elsewhere_change_nothing() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);
        let (_, device) = add_drum_kit(&mut app);
        app.browser.search = "snare".to_owned();

        pull(&mut app, snare(&folder));
        let target = DropTarget::Pad { device, note: 40 };
        drag(&mut app, DragMessage::Enter(target));
        send(&mut app, Message::CancelEdits);
        drag(&mut app, DragMessage::Release);
        assert_eq!(app.browser.search, "snare");
        assert!(pads(&app, device).is_empty());

        pull(&mut app, snare(&folder));
        drag(&mut app, DragMessage::Enter(target));
        drag(&mut app, DragMessage::Leave(target));
        drag(&mut app, DragMessage::Release);
        assert!(pads(&app, device).is_empty());
    }

    #[test]
    fn a_sound_dropped_on_the_layer_list_is_added_to_the_pad() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);
        let (_, device) = add_drum_kit(&mut app);
        app.fill_pad(device, 40, folder.join("Snares/Snare.wav"));

        pull(
            &mut app,
            Cursor::Sound(folder.join("Kicks/Kick (hard).wav")),
        );
        let target = DropTarget::Layers { device, note: 40 };
        drag(&mut app, DragMessage::Enter(target));
        drag(&mut app, DragMessage::Release);

        let DeviceKind::Stock(StockDevice::DrumKit(kit)) = &state(&app).devices[&device].kind
        else {
            panic!("not a Drum Kit");
        };
        assert_eq!(kit.pads[&40].layers.len(), 2);
    }

    #[test]
    fn a_pad_dragged_onto_another_swaps_with_it_and_a_click_does_not() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);
        let (_, device) = add_drum_kit(&mut app);
        app.fill_pad(device, 36, folder.join("Snares/Snare.wav"));

        app.press_pad(device, 36);
        drag(&mut app, DragMessage::Release);
        assert_eq!(pads(&app, device), [36]);

        app.press_pad(device, 36);
        drag(&mut app, DragMessage::Move(Point::new(10.0, 10.0)));
        drag(&mut app, DragMessage::Move(Point::new(60.0, 10.0)));
        let target = DropTarget::Pad { device, note: 40 };
        drag(&mut app, DragMessage::Enter(target));
        drag(&mut app, DragMessage::Release);

        assert_eq!(pads(&app, device), [40]);
        app.undo();
        assert_eq!(pads(&app, device), [36]);
    }

    #[test]
    fn stepping_takes_the_next_sound_of_the_folder_and_all_its_layers() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);
        let (_, device) = add_drum_kit(&mut app);
        for name in ["Kick 2 (soft)", "Kick 2 (hard)"] {
            fs::copy(
                folder.join("Kicks/Kick (soft).wav"),
                folder.join(format!("Kicks/{name}.wav")),
            )
            .unwrap();
        }
        app.browser
            .set_library(daw_core::scan_library(folder.parent().unwrap()));
        app.fill_pad(device, 36, folder.join("Kicks/Kick (hard).wav"));
        let pad = |app: &App| app.pad_name(device, 36).unwrap();

        app.step_pad(device, 36, 1);
        assert_eq!(pad(&app), "Kick 2");
        let DeviceKind::Stock(StockDevice::DrumKit(kit)) = &state(&app).devices[&device].kind
        else {
            panic!("not a Drum Kit");
        };
        assert_eq!(kit.pads[&36].layers.len(), 2);
        // The last of its folder: there is nothing further.
        app.step_pad(device, 36, 1);
        assert_eq!(pad(&app), "Kick 2");
        app.undo();
        assert_eq!(pad(&app), "Kick (hard)");
    }

    #[test]
    fn a_kit_dropped_on_a_card_loads_it() {
        let dir = TempDir::new().unwrap();
        let (mut app, _) = app_with_library(&dir);
        let (_, device) = add_drum_kit(&mut app);

        pull(&mut app, Cursor::Folder("Rusty".to_owned()));
        drag(&mut app, DragMessage::Enter(DropTarget::Card(device)));
        drag(&mut app, DragMessage::Release);

        assert_eq!(pads(&app, device), [36, 37]);
    }

    #[test]
    fn a_kit_dropped_under_the_tracks_makes_a_track_in_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let (mut app, _) = app_with_library(&dir);
        let tracks = state(&app).tracks.len();

        pull(&mut app, Cursor::Folder("Rusty".to_owned()));
        drag(&mut app, DragMessage::OverTimeline(Point::new(10.0, 600.0)));
        drag(&mut app, DragMessage::Release);

        assert_eq!(state(&app).tracks.len(), tracks + 1);
        let track = state(&app).tracks_in_order()[tracks];
        let device = state(&app).tracks[&track].device_chain[0];
        assert_eq!(pads(&app, device), [36, 37]);
        app.undo();
        assert_eq!(state(&app).tracks.len(), tracks);
        assert!(!state(&app).devices.contains_key(&device));
    }

    #[test]
    fn a_kit_that_cannot_load_makes_no_track() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);
        fs::write(
            folder.join("kit.json"),
            r#"{"pads":[{"note":36,"file":"Kicks/Gone.wav","name":"Kick"}]}"#,
        )
        .unwrap();
        let tracks = state(&app).tracks.len();

        pull(&mut app, Cursor::Folder("Rusty".to_owned()));
        drag(&mut app, DragMessage::OverTimeline(Point::new(10.0, 600.0)));
        drag(&mut app, DragMessage::Release);

        assert_eq!(state(&app).tracks.len(), tracks);
        assert!(app.status.is_some());
    }

    /// Where the pointer is in the row at `index`, `x` into the timeline.
    fn in_row(index: usize, x: f32) -> Point {
        Point::new(x, RULER_HEIGHT + (index as f32 + 0.5) * TRACK_ROW_HEIGHT)
    }

    fn drop_on_timeline(app: &mut App, folder: &Path, at: Point) {
        pull(app, snare(folder));
        drag(app, DragMessage::OverTimeline(at));
        drag(app, DragMessage::Release);
    }

    fn placements(app: &App) -> Vec<(TrackId, Tick)> {
        state(app)
            .placements
            .values()
            .map(|placement| (placement.track, placement.range.start))
            .collect()
    }

    #[test]
    fn a_sound_dropped_on_an_audio_track_snaps_unless_alt_is_held() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);
        let track = app
            .add_track_of(TrackKind::Audio, "Audio".to_owned())
            .unwrap();
        let at = in_row(0, 6.0);
        let exact = app.view.viewport.x_to_tick(at.x);

        drop_on_timeline(&mut app, &folder, at);
        assert_eq!(placements(&app), [(track, Tick(0))]);
        app.undo();
        assert!(placements(&app).is_empty());

        drag(&mut app, DragMessage::Alt(true));
        drop_on_timeline(&mut app, &folder, at);
        assert_eq!(placements(&app), [(track, exact)]);
        assert_ne!(exact, Tick(0));
    }

    #[test]
    fn a_sound_dropped_on_a_sub_track_row_goes_to_that_row() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);
        let track = app
            .add_track_of(TrackKind::Audio, "Audio".to_owned())
            .unwrap();
        app.apply_edit(EditCommand::SubTrackAdd { track, name: None })
            .unwrap();
        let row = state(&app).tracks[&track].sub_tracks[0];
        // Below the track's row, in the middle of the 28 px one under it.
        let at = Point::new(0.0, RULER_HEIGHT + TRACK_ROW_HEIGHT + 14.0);

        drop_on_timeline(&mut app, &folder, at);

        let placed: Vec<_> = state(&app)
            .placements
            .values()
            .map(|p| p.sub_track)
            .collect();
        assert_eq!(placed, [Some(row)]);
    }

    #[test]
    fn a_sound_dropped_under_the_tracks_makes_an_audio_track_in_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);
        let tracks = state(&app).tracks.len();

        drop_on_timeline(&mut app, &folder, in_row(tracks, 0.0));

        assert_eq!(state(&app).tracks.len(), tracks + 1);
        let track = state(&app).tracks_in_order()[tracks];
        assert_eq!(state(&app).tracks[&track].kind, TrackKind::Audio);
        assert_eq!(placements(&app), [(track, Tick(0))]);
        app.undo();
        assert_eq!(state(&app).tracks.len(), tracks);
        assert!(placements(&app).is_empty());
    }

    #[test]
    fn an_instrument_track_and_the_ruler_take_no_sound() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);
        let (track, _) = add_drum_kit(&mut app);
        let before = state(&app).clone();

        pull(&mut app, snare(&folder));
        drag(&mut app, DragMessage::OverTimeline(in_row(0, 50.0)));
        assert_eq!(app.timeline_drop(), Some(TimelineDrop::Refused { track }));
        drag(&mut app, DragMessage::Release);
        drop_on_timeline(&mut app, &folder, Point::new(50.0, 5.0));

        assert_eq!(state(&app), &before);
    }

    #[test]
    fn enter_puts_the_sound_in_the_song_when_no_pad_is_shown() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);
        let pick = Message::Browser(BrowserMessage::Pick(folder.join("Snares/Snare.wav")));
        send(&mut app, pick);

        // With no track selected it gets one of its own, and then goes on that one.
        app.view.selected_track = None;
        send(&mut app, Message::Browser(BrowserMessage::Use));
        assert_eq!(placements(&app).len(), 1);
        let track = placements(&app)[0].0;
        assert_eq!(state(&app).tracks[&track].kind, TrackKind::Audio);

        // An instrument track cannot take it, so the app asks.
        add_drum_kit(&mut app);
        app.view.dock_tab = crate::dock::DockTab::Mixer;
        send(&mut app, Message::Browser(BrowserMessage::Use));
        assert!(app.dialog.is_some());
        assert_eq!(placements(&app).len(), 1);
    }

    #[test]
    fn the_panel_is_dragged_between_its_limits_and_a_double_click_resets_it() {
        let dir = TempDir::new().unwrap();
        let (mut app, _) = app_with_library(&dir);
        send(
            &mut app,
            Message::WindowResized(iced::Size::new(1_920.0, 900.0)),
        );
        let resize = |app: &mut App, to: f32| {
            for message in [
                BrowserMessage::ResizeStart,
                BrowserMessage::ResizeTo(crate::layout::DEFAULT_BROWSER_WIDTH),
                BrowserMessage::ResizeTo(to),
                BrowserMessage::ResizeEnd,
            ] {
                send(app, Message::Browser(message));
            }
        };

        resize(&mut app, 300.0);
        assert_eq!(app.browser_width(), 300.0);
        resize(&mut app, 900.0);
        assert_eq!(app.browser_width(), 360.0);
        resize(&mut app, 0.0);
        assert_eq!(app.browser_width(), 200.0);
        send(&mut app, Message::Browser(BrowserMessage::ResizeReset));
        assert_eq!(app.browser_width(), crate::layout::DEFAULT_BROWSER_WIDTH);
    }

    #[test]
    fn enter_and_double_click_fill_the_selected_pad_only_when_one_is_shown() {
        let dir = TempDir::new().unwrap();
        let (mut app, folder) = app_with_library(&dir);
        send(
            &mut app,
            Message::Browser(BrowserMessage::Pick(folder.join("Snares/Snare.wav"))),
        );
        app.browser.focused = true;
        assert!(app.enter_uses_sound());

        let (_, device) = add_drum_kit(&mut app);
        send(
            &mut app,
            Message::Dock(DockMessage::PadPress { device, note: 41 }),
        );
        // Pressing the pad used the dock; going back to the list takes the focus again.
        app.browser.focused = true;
        assert!(app.enter_uses_sound());
        send(&mut app, Message::Browser(BrowserMessage::Use));

        assert_eq!(pads(&app, device), [41]);
    }
}
