use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use daw_core::{Peaks, ProcessKind, Session};
use daw_model::brand::APP_NAME;
use daw_model::{
    AssetId, AudioEvent, AudioOutputSettings, ChainId, ClipId, DeviceId, DeviceKind, DeviceTarget,
    EditCommand, EditorState, ExternalDeviceStatus, GroupId, PartNumber, PlacementId,
    PluginCatalog, ProjectState, RuntimeAction, SubTrackId, Telemetry, Tick, TickRange, TrackId,
    TrackKind, bar_beat_sixteenth, bar_start,
};
use iced::keyboard::{
    self, Key, Modifiers,
    key::{Named, Physical},
};
use iced::widget::canvas::Cache;
use iced::widget::{Space, button, column, container, row};
use iced::{Alignment, Animation, Element, Length, Subscription, Task, event, mouse, time, window};

use crate::arrange_rows::{Lane, RowKind};
use crate::arrivals;
use crate::browser::{self, Browser, BrowserMessage};
use crate::context_menu::{self, ContextMenu};
use crate::dialogs::{
    self, Dialog, DialogMessage, NewProjectForm, PendingAction, Recovery, crashed, suspect_notice,
};
use crate::dock::piano_roll;
use crate::dock::piano_roll::InstrumentMessage;
use crate::dock::piano_roll::instruments::{self, InstrumentList};
use crate::dock::{
    DeviceDrag, DockMessage, DockResize, DockTab, GeneratorPicker, PadView, PianoRollMessage,
    PianoRollState, PluginPopup, generator_picker, plugin_popup, scroll_into_view,
    selected_device_slot,
};
use crate::groups::GroupMessage;
use crate::layout;
use crate::library_drag::{self, DragMessage};
use crate::menus;
use crate::meter_ballistics::StereoMeter;
use crate::removal::Removal;
use crate::sub_tracks::SubTrackMessage;
use crate::timeline_math::{EXIT_SECONDS, Snap, SnapSetting, Viewport};
use crate::toolbar::Tool;
use crate::track_drag::{self, TrackDrag};
use crate::typing_keyboard::{TypingKeyboard, typing_key};
use crate::{
    control_bar, dock, inspector, menu_bar, prefs, save, theme, timeline, toolbar, tracks,
};

/// The default cycle: bars 1 to 4, which ends where bar 5 starts.
const DEFAULT_LOOP_END_BAR: u64 = 5;
const IDLE_TICK: Duration = Duration::from_millis(250);
/// While a plugin's own window is open, so the card follows what the user does in it.
const EDITOR_TICK: Duration = Duration::from_millis(33);
const TYPING_TICK: Duration = Duration::from_millis(5);
/// How often unsaved work is written to `backups/` in case the app dies before the next save.
const NO_ARMED_TRACK: &str = "No track is armed. Arm one with its R button to record.";
/// How long a message card stays on screen.
const TOAST_DURATION: Duration = Duration::from_millis(2500);
/// A message with a button stays long enough to reach it.
const UNDO_TOAST_DURATION: Duration = Duration::from_secs(6);
const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);

/// How long a clip takes to fade in when stamped.
pub(crate) const CLIP_FADE: Duration = Duration::from_millis(160);

/// A clip that is fading in, or the copy of a right-clicked clip or note that is shrinking
/// away.
#[derive(Debug, Clone)]
pub(crate) enum ClipFadeKind {
    In(PlacementId),
    Out {
        placement: daw_model::Placement,
        selected: bool,
    },
    /// A note erased from `part` of `clip`.
    Note {
        clip: daw_model::ClipId,
        part: daw_model::PartNumber,
        note: daw_model::MidiNote,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct ClipFade {
    pub(crate) kind: ClipFadeKind,
    pub(crate) started: Instant,
}

impl ClipFade {
    /// 0 when it starts, 1 when it is over.
    pub(crate) fn progress(&self, now: Instant) -> f32 {
        let length = match self.kind {
            ClipFadeKind::In(_) => CLIP_FADE.as_secs_f32(),
            ClipFadeKind::Out { .. } | ClipFadeKind::Note { .. } => EXIT_SECONDS,
        };
        (self.seconds(now) / length).clamp(0.0, 1.0)
    }

    pub(crate) fn seconds(&self, now: Instant) -> f32 {
        now.duration_since(self.started).as_secs_f32()
    }
}

/// A message card at the bottom right.
#[derive(Debug, Clone)]
pub(crate) struct Toast {
    pub(crate) message: String,
    expires: Instant,
    icon: theme::Icon,
    /// For a deletion: the project right after it, which the message's Undo button checks.
    undo: Option<Box<ProjectState>>,
}

#[cfg(test)]
impl Toast {
    pub(crate) fn offers_undo(&self) -> bool {
        self.undo.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    GoToStart,
    TogglePlay,
    ToggleCycle,
    ToggleRecord,
}

#[derive(Debug, Clone)]
pub enum Message {
    Tick,
    /// A key of the typing keyboard, in Arc's own window.
    TypedKey {
        key: char,
        pressed: bool,
    },
    ToggleTypingKeyboard,
    ReleaseTypedKeys,
    /// Leaves the silent parts of arrived clips as they are.
    KeepArrivals,
    /// Moves the silent parts of arrived clips into this instrument's part.
    PlayArrivalsOn(PartNumber),
    /// The two buttons of the notice about an older project's original.
    ShowKeptOriginal,
    DismissKeptOriginal,
    Autosave,
    Transport(Transport),
    /// Arms or disarms a track for recording.
    ToggleArm(TrackId),
    Undo,
    Redo,
    Edit(EditCommand),
    /// Removes something others may depend on, asking first when they do.
    Remove(Removal),
    EndGesture,
    /// One step of a drag: the first one opens the gesture, `EndGesture` closes it.
    DragEdit(String, EditCommand),
    /// One notch of a mouse wheel. Notches in quick succession share one undo step, which
    /// ends when the wheel rests or anything else happens.
    WheelEdit(String, EditCommand),
    SelectTrack(TrackId),
    SelectPlacement(Option<PlacementId>),
    /// What a selection box on the timeline holds.
    SelectPlacements(BTreeSet<PlacementId>),
    /// One step of dragging several placements together.
    MovePlacements(Vec<(PlacementId, Tick, Lane)>),
    /// A press on a track's empty space: clears the placement selection and selects the track.
    SelectEmptyTrackSpace(Lane),
    /// A right-click on a placement: removes it, as one undo step.
    DeletePlacement(PlacementId),
    MovePlacement {
        placement: PlacementId,
        start: Tick,
        lane: Lane,
    },
    SetSnap(Snap),
    /// The magnet: snapping on or off.
    ToggleSnap,
    SetTool(Tool),
    /// One step of an edge drag. The core keeps the edges inside the clip's audio.
    ResizePlacement {
        placement: PlacementId,
        start: Tick,
        end: Tick,
    },
    SplitPlacements {
        placements: Vec<PlacementId>,
        at: Tick,
    },
    /// A click with the pencil on empty space in a track.
    PencilClick {
        lane: Lane,
        tick: Tick,
    },
    Seek(Tick),
    /// The left button was let go, wherever the pointer is.
    PointerReleased,
    SetLoopRange(TickRange),
    /// A double-click on the ruler removes the loop range.
    ClearLoop,
    Scrolled {
        dx_px: f32,
        dy_px: f32,
    },
    Zoomed {
        factor: f64,
        anchor_x: f32,
    },
    HeaderScrolled(f32),
    PeaksLoaded(AssetId, Result<Arc<Peaks>, String>),
    /// Opens the "Add a track" card.
    ShowAddTrack,
    /// Adds a track with its default name, without the card.
    AddTrack(TrackKind),
    ImportMidi,
    ImportMidiPicked(Option<PathBuf>),
    /// Where the pointer is over the track headers, for the quick menu to open at.
    HeaderPointer(iced::Point),
    OpenQuickMenu,
    RenameStart(RowKind),
    RenameChanged(String),
    RenameCommit,
    TempoChanged(String),
    TempoCommit,
    SignatureChanged(String),
    SignatureCommit,
    CancelEdits,
    /// Dragging out of the library.
    Drag(DragMessage),
    ToggleInspector,
    /// A press on a track's or a group's header, which a drag can follow.
    ReorderStart(RowKind),
    /// The pointer over the header list, from its top left.
    ReorderMove(iced::Point),
    /// The pointer left the header list: a release now drops nothing.
    ReorderLeave,
    ReorderEnd,
    /// The keys held, for Ctrl and Shift clicks on headers.
    ModifiersChanged(Modifiers),
    Groups(GroupMessage),
    SubTracks(SubTrackMessage),
    WindowResized(iced::Size),
    Save,
    SaveAs,
    ImportAudio,
    ImportPicked(Option<PathBuf>),
    /// A file picker closed; this is what it has to say.
    FileDialogClosed(Box<Message>),
    Dialog(DialogMessage),
    /// Up or Down in an open instrument list.
    InstrumentStep(isize),
    DeleteSelection,
    DeleteClip(ClipId),
    PlaceOnSelectedTrack,
    ToggleMuteSelected,
    ToggleSoloSelected,
    FocusTempo,
    FocusSignature,
    ShowNewProject,
    ShowRecover,
    ShowExport,
    ShowAudioOutput,
    ShowAbout,
    Menu(MenuMessage),
    Dock(DockMessage),
    Browser(BrowserMessage),
    PianoRoll(PianoRollMessage),
    /// The instrument list beside the piano roll.
    Instrument(InstrumentMessage),
    /// A click outside an open menu.
    CloseMenu,
    /// A plugin scan finished, or why it could not run.
    PluginsScanned(Result<(), String>),
    /// The state file picked to load into `App::state_file_device`.
    PluginStateChosen(Option<PathBuf>),
    /// Where to save the state of `App::state_file_device`.
    PluginStateTarget(Option<PathBuf>),
    CloseRequested,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuMessage {
    /// A click on a menu title: opens it, or closes it when it is the open one.
    Open(usize),
    /// The pointer moved onto a title; only switches menus while one is open.
    Hover(usize),
    Submenu(Option<usize>),
}

/// Which menu is open, read from the project when it opened.
#[derive(Debug, Clone, Default)]
pub struct MenuState {
    pub open: usize,
    pub submenu: Option<usize>,
    /// Whether File > Recover Unsaved Work has anything to offer.
    pub can_recover: bool,
}

impl Message {
    /// A modal dialog blocks every message except these, so nothing edits behind it.
    fn passes_through_dialog(&self) -> bool {
        matches!(
            self,
            Message::Tick
                | Message::Autosave
                | Message::Dialog(_)
                | Message::CloseRequested
                | Message::PluginsScanned(_)
                | Message::InstrumentStep(_)
                // Ctrl+Enter in a card's text field is told from Enter by this.
                | Message::ModifiersChanged(_)
        )
    }
}

/// Whether handling `message` opens a context menu, which it must then not close.
fn opens_context_menu(message: &Message) -> bool {
    match message {
        Message::Instrument(InstrumentMessage::OpenMenu(_))
        | Message::Dock(
            DockMessage::CardMenu { .. } | DockMessage::SlotMenu(_) | DockMessage::AddChainMenu(_),
        ) => true,
        Message::PianoRoll(PianoRollMessage::OpenNoteMenu { .. }) => true,
        Message::SubTracks(SubTrackMessage::OpenTrackMenu(_) | SubTrackMessage::OpenMenu(_)) => {
            true
        }
        Message::Groups(GroupMessage::OpenMenu(_)) => true,
        // The notes are those of another clip, which is switched to first.
        Message::PianoRoll(PianoRollMessage::On { then, .. }) => {
            matches!(**then, PianoRollMessage::OpenNoteMenu { .. })
        }
        _ => false,
    }
}

/// What the user is looking at. None of it is saved in the project.
#[derive(Debug, Default)]
pub struct ViewState {
    pub selected_track: Option<TrackId>,
    /// The sub-track of the selected track whose row is selected.
    pub selected_sub_track: Option<SubTrackId>,
    /// The sub-track rows that are grown, growing or shrinking.
    pub(crate) sub_track_rows: Vec<(SubTrackId, Animation<bool>)>,
    /// A press on the timeline has not been let go yet, so the rows must not move.
    pub(crate) rows_held: bool,
    /// The last tick found a row moving, so the next one still redraws.
    rows_were_moving: bool,
    /// Tracks showing their sub-tracks as thin strips.
    pub folded_tracks: HashSet<TrackId>,
    pub selected_placement: Option<PlacementId>,
    /// The placements boxed together. While it has any, `selected_placement` is `None`.
    pub selected_placements: BTreeSet<PlacementId>,
    pub snap: SnapSetting,
    pub tool: Tool,
    pub viewport: Viewport,
    /// The cycle range; telemetry says whether cycling is on but not where.
    pub loop_range: Option<TickRange>,
    pub inspector_open: bool,
    pub peaks: HashMap<AssetId, Arc<Peaks>>,
    /// Assets whose peaks were asked for. A failed one stays here so it is not retried.
    pub requested_peaks: HashSet<AssetId>,
    /// Assets waiting for a peaks build, and how many builds are running.
    pub peaks_queue: VecDeque<AssetId>,
    pub peaks_in_flight: usize,
    pub renaming: Option<(RowKind, String)>,
    pub tempo_text: Option<String>,
    pub signature_text: Option<String>,
    /// Where the playhead was when the tempo or signature edit began. The change goes to that
    /// bar even if playback has moved on by the time Enter is pressed.
    pub tempo_edit_playhead: Option<Tick>,
    pub signature_edit_playhead: Option<Tick>,
    /// The header being pressed or dragged to a new place.
    pub track_drag: Option<TrackDrag>,
    /// Every selected track when there are several, `selected_track` among them. Else empty.
    pub selected_tracks: BTreeSet<TrackId>,
    /// Where a Shift+click range starts.
    pub select_anchor: Option<TrackId>,
    /// Set instead of `selected_track`.
    pub selected_group: Option<GroupId>,
    /// The keys held now.
    pub modifiers: Modifiers,
    /// Groups showing one row in place of their tracks.
    pub folded_groups: HashSet<GroupId>,
    pub dock_tab: DockTab,
    /// Only the dock bar shows. Choosing a tab opens the dock again.
    pub dock_collapsed: bool,
    pub renaming_device: Option<(DeviceId, String)>,
    /// Whose device chain the dock shows. Follows the selected track; Master is picked by hand.
    pub dock_target: Option<DeviceTarget>,
    pub selected_device: Option<DeviceId>,
    /// The chain chosen in each container, read through [`App::open_chain`].
    pub(crate) open_chains: HashMap<DeviceId, ChainId>,
    /// Containers showing only their list of chains.
    pub(crate) folded_containers: HashSet<DeviceId>,
    /// Effect containers shown as a signal split.
    pub(crate) split_containers: HashSet<DeviceId>,
    /// Instrument racks shown as mixer strips.
    pub(crate) mixer_containers: HashSet<DeviceId>,
    /// The chains whose "Add effects" strip is open, opening or closing.
    pub(crate) effect_strips: Vec<(ChainId, Animation<bool>)>,
    /// Where the pointer last was in the row of cards, kept while a menu covers the row.
    pub(crate) row_pointer: Option<iced::Point>,
    /// The rack whose "Collapse" or "Expand" is turning green, or back.
    pub(crate) fold_hover: Option<(DeviceId, Animation<bool>)>,
    /// Mixer strips showing their chains.
    pub(crate) unfolded_strips: HashSet<DeviceTarget>,
    /// The chain row of a container card under the pointer, where a dragged device can drop.
    pub(crate) hovered_chain_row: Option<ChainId>,
    /// The first and last effect of a Shift+click range. It counts only while the first is
    /// still the selected device.
    pub(crate) device_range: Option<(DeviceId, DeviceId)>,
    /// The band each EQ shows its controls for.
    pub eq_bands: HashMap<DeviceId, u8>,
    /// The selected pad and bank of each Drum Kit card.
    pub drum_pads: HashMap<DeviceId, PadView>,
    /// The open generator picker.
    pub generator_picker: Option<GeneratorPicker>,
    /// The plugin browser or a card's pin list.
    pub plugin_popup: Option<PluginPopup>,
    /// How far the row of device cards is scrolled, as it last reported.
    pub row_scroll: f32,
    /// How far the inspector's chain list is scrolled, as it last reported.
    pub chain_scroll: f32,
    /// The device card being dragged to a new place in its chain.
    pub device_drag: Option<DeviceDrag>,
    /// Set while a middle-button drag pans the row of device cards.
    pub panning_devices: bool,
    /// The window's size, zero until the window reports it.
    pub window_size: iced::Size,
    /// The dock height the user chose. `App::dock_height` holds it to the window.
    pub dock_height: f32,
    /// Set while the dock's edge is dragged.
    pub dock_resize: Option<DockResize>,
    pub resize_hover: bool,
    pub menu: Option<MenuState>,
    /// Where the add-track quick menu is open, from the top left of the header column.
    pub quick_menu: Option<iced::Point>,
    pub header_pointer: iced::Point,
    pub piano_roll: PianoRollState,
    pub(crate) instrument_list: InstrumentList,
    pub(crate) context_menu: Option<ContextMenu>,
}

/// What a meter belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MeterKey {
    Track(TrackId),
    Group(GroupId),
    /// A container, whose card shows its level.
    Container(DeviceId),
    /// A chain, whose row and strip show its level.
    Chain(ChainId),
    Master,
}

/// The two cached canvas layers. The playhead is cheap and is drawn fresh every frame.
#[derive(Default)]
pub struct TimelineCaches {
    pub grid: Cache,
    pub placements: Cache,
    /// The piano roll's keyboard, rows and grid lines, and above them its notes.
    pub roll_grid: Cache,
    pub roll_notes: Cache,
}

impl TimelineCaches {
    fn clear(&self) {
        self.grid.clear();
        self.placements.clear();
        self.roll_grid.clear();
        self.roll_notes.clear();
    }
}

pub struct App {
    pub(crate) session: Option<Session>,
    pub(crate) typing: TypingKeyboard,
    pub(crate) view: ViewState,
    /// The library panel, which stays as it is from one project to the next.
    pub(crate) browser: Browser,
    pub(crate) caches: TimelineCaches,
    pub(crate) dialog: Option<Dialog>,
    pub(crate) telemetry: Option<Telemetry>,
    /// The bars and hold lines drawn for each track and the master, which fall between ticks.
    pub(crate) meters: HashMap<MeterKey, StereoMeter>,
    last_tick: Option<Instant>,
    /// The latest message. `toasts` is what is on screen.
    pub(crate) status: Option<String>,
    /// Where the original of an older project was kept, shown until dismissed.
    pub(crate) kept_original: Option<PathBuf>,
    /// Placements that reached a track which cannot play all their parts, with that track.
    pub(crate) arrivals: Vec<(PlacementId, TrackId)>,
    /// The row each placement of the open drag was on when the drag began.
    pub(crate) drag_origins: BTreeMap<PlacementId, Lane>,
    pub(crate) toasts: Vec<Toast>,
    /// Plugins that may have crashed an earlier session, not yet told about.
    plugin_suspects: Vec<daw_core::PluginSuspect>,
    /// The record button: Play records while it and a track are armed. Not saved.
    pub(crate) record_armed: bool,
    pub(crate) clip_fades: Vec<ClipFade>,
    /// The label of the open transaction while a drag is in progress.
    pub(crate) gesture: Option<String>,
    /// When the last wheel notch arrived, while the gesture it opened is still open.
    pub(crate) wheel_gesture_last: Option<Instant>,
    pub(crate) save_failed: bool,
    pub(crate) autosave_failed: bool,
    /// The scratch folder of a project that has never been saved. Set for a new project, and
    /// cleared when it is saved somewhere or discarded.
    pub(crate) untitled: Option<PathBuf>,
    /// Where scratch folders for new projects are made.
    pub(crate) untitled_base: PathBuf,
    pub(crate) audio_settings: AudioOutputSettings,
    /// Where the dock height is kept. Set only by `boot`, so tests leave the user\'s file alone.
    pub(crate) view_prefs_file: Option<PathBuf>,
    /// A system file picker is up, so no other is opened.
    pub(crate) file_dialog_open: bool,
    /// The plugins found by the last scan, read when a project is opened.
    pub(crate) plugin_catalog: PluginCatalog,
    /// A plugin scan is running. It outlives a change of project.
    pub(crate) scanning: bool,
    /// Whether this run has filled in what an older plugin list lacks.
    pub(crate) side_inputs_looked_for: bool,
    /// The device a state file picker was opened for.
    pub(crate) state_file_device: Option<DeviceId>,
}

impl App {
    #[must_use]
    pub fn new(audio_settings: AudioOutputSettings) -> Self {
        #[cfg(test)]
        crate::test_support::init_state_dir();
        Self {
            session: None,
            view: ViewState {
                inspector_open: true,
                dock_height: layout::DEFAULT_DOCK_HEIGHT,
                ..ViewState::default()
            },
            browser: Browser::default(),
            caches: TimelineCaches::default(),
            dialog: Some(Dialog::NewProject(NewProjectForm::new())),
            telemetry: None,
            meters: HashMap::new(),
            last_tick: None,
            typing: TypingKeyboard::default(),
            status: None,
            kept_original: None,
            arrivals: Vec::new(),
            drag_origins: BTreeMap::new(),
            toasts: Vec::new(),
            plugin_suspects: Vec::new(),
            record_armed: false,
            clip_fades: Vec::new(),
            gesture: None,
            wheel_gesture_last: None,
            save_failed: false,
            autosave_failed: false,
            untitled: None,
            untitled_base: prefs::untitled_projects_folder().unwrap_or_else(|| {
                std::env::temp_dir().join(format!("{}-untitled", APP_NAME.to_lowercase()))
            }),
            audio_settings,
            view_prefs_file: None,
            file_dialog_open: false,
            plugin_catalog: PluginCatalog::default(),
            scanning: false,
            side_inputs_looked_for: false,
            state_file_device: None,
        }
    }

    pub fn boot(project: Option<PathBuf>) -> (Self, Task<Message>) {
        let mut app = Self::new(prefs::load_audio_settings());
        save::remove_stale_untitled_folders(&app.untitled_base);
        app.view_prefs_file = prefs::view_prefs_file();
        if let Some(file) = &app.view_prefs_file {
            let prefs = prefs::load_view_prefs_from(file);
            app.view.dock_height = prefs.dock_height;
            app.browser.open = prefs.browser_open;
            app.browser.preview_on = prefs.preview_on;
            app.browser.volume_db = prefs.preview_volume_db;
            app.browser.width = prefs.browser_width;
            app.view.instrument_list.narrow = prefs.instrument_list_narrow;
        }
        app.browser.scan();
        let mut task = Task::none();
        if let Some(file) = project {
            app.open(&file);
            task = app.request_missing_peaks();
        }
        (app, task)
    }

    pub fn title(&self) -> String {
        let Some(name) = self.project_name() else {
            return APP_NAME.to_owned();
        };
        if self.has_unsaved_changes() {
            return format!("• {name} – {APP_NAME}");
        }
        format!("{name} – {APP_NAME}")
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.session.as_ref().is_some_and(Session::is_dirty)
    }

    pub fn project_name(&self) -> Option<String> {
        let file = self.session.as_ref()?.file();
        Some(file.file_stem()?.to_string_lossy().into_owned())
    }

    /// Opens the project file `file`, replacing whatever was open. A failure puts the reason on
    /// the Start card.
    pub fn open(&mut self, file: &Path) {
        self.open_with(file, true);
    }

    /// Opens `file` and leaves every third-party plugin unloaded, its settings kept.
    pub(crate) fn open_without_plugins(&mut self, file: &Path) {
        self.open_with(file, false);
    }

    fn open_with(&mut self, file: &Path, play_plugins: bool) {
        self.session = None;
        self.telemetry = None;
        self.gesture = None;
        self.wheel_gesture_last = None;
        self.arrivals.clear();
        self.drag_origins.clear();
        self.status = None;
        self.toasts.clear();
        self.plugin_suspects.clear();
        self.clip_fades.clear();
        self.view = ViewState {
            inspector_open: self.view.inspector_open,
            // The window and the dock keep their sizes across projects.
            window_size: self.view.window_size,
            dock_height: self.view.dock_height,
            instrument_list: InstrumentList {
                narrow: self.view.instrument_list.narrow,
                ..InstrumentList::default()
            },
            ..ViewState::default()
        };

        let (mut session, report) = match Session::open(file, ProcessKind::Gui) {
            Ok(opened) => opened,
            Err(error) => {
                self.dialog = Some(Dialog::NewProject(NewProjectForm::with_error(
                    error.to_string(),
                )));
                return;
            }
        };
        let takes = session.leftover_takes();
        // Before the engine starts, so that nothing is loaded at all.
        if !play_plugins && let Err(error) = session.set_play_plugins(false) {
            self.add_status(format!("Plugins: {error}"));
        }
        self.install(session);
        self.plugin_suspects = report.plugin_suspects;
        if report.previous_session_crashed {
            self.add_status("The previous session did not close cleanly.");
        }
        self.dialog = Recovery::new(report.recovery, takes).map(Dialog::Recover);
        if self.dialog.is_none() {
            self.dialog = self.plugin_crash_notice();
        }
    }

    /// What to tell about plugins that a crash involved. Each thing is told once.
    pub(crate) fn plugin_crash_notice(&mut self) -> Option<Dialog> {
        let suspects = std::mem::take(&mut self.plugin_suspects);
        let session = self.session.as_mut()?;
        let telemetry = session.telemetry()?;
        let names = crashed(session.state(), &telemetry.plugins);
        if !names.is_empty() {
            return Some(Dialog::PluginCrash(names));
        }
        suspect_notice(session.state(), &suspects)
    }

    pub(crate) fn turn_suspects_off(&mut self) {
        let Some(Dialog::PluginSuspect { devices, .. }) = self.dialog.take() else {
            return;
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        for device in devices {
            if let Err(error) = session.turn_plugin_off(device) {
                self.add_status(format!("Plugins: {error}"));
                return;
            }
        }
    }

    pub(crate) fn turn_plugins_off(&mut self) {
        self.dialog = None;
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Err(error) = session.set_play_plugins(false) {
            self.add_status(format!("Plugins: {error}"));
        }
    }

    /// Takes a session that is already open and starts its sound.
    pub(crate) fn install(&mut self, session: Session) {
        self.session = Some(session);
        self.reread_plugin_list();
        self.dialog = None;
        self.meters.clear();
        self.last_tick = None;
        self.start_audio();
        self.caches.clear();
    }

    fn start_audio(&mut self) {
        if self.audio_settings.input_device.is_none() {
            self.audio_settings.input_device =
                default_input_device(self.audio_settings.host.as_deref());
        }
        let Err(error) = self.run_start_audio() else {
            return;
        };
        if self.audio_settings.input_device.is_some() {
            // The input may be what failed (a rate mismatch, say), so try for sound alone.
            self.add_status(format!("No input: {error}"));
            self.audio_settings.input_device = None;
            if self.run_start_audio().is_ok() {
                return;
            }
        }
        self.add_status(format!("No sound: {error}"));
    }

    fn run_start_audio(&mut self) -> Result<(), daw_core::CoreError> {
        let Some(session) = self.session.as_mut() else {
            return Ok(());
        };
        let settings = self.audio_settings.clone();
        session
            .run(&RuntimeAction::StartAudio(settings))
            .map(|_| ())
    }

    pub(crate) fn add_status(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.status = Some(message.clone());
        let now = Instant::now();
        // The same message again only restarts the one on screen.
        match self
            .toasts
            .iter_mut()
            .find(|toast| toast.message == message)
        {
            Some(toast) => toast.expires = now + TOAST_DURATION,
            None => self.toasts.push(Toast {
                message,
                expires: now + TOAST_DURATION,
                icon: theme::Icon::TriangleAlert,
                undo: None,
            }),
        }
    }

    /// A message with an Undo button, for a deletion that asked nothing first.
    pub(crate) fn offer_undo(&mut self, message: String, after: ProjectState) {
        self.drop_undo_offer();
        self.toasts.push(Toast {
            message,
            expires: Instant::now() + UNDO_TOAST_DURATION,
            icon: theme::Icon::Trash,
            undo: Some(Box::new(after)),
        });
    }

    /// Removes the message with the Undo button: any later change would make it undo that.
    pub(crate) fn drop_undo_offer(&mut self) {
        self.toasts.retain(|toast| toast.undo.is_none());
    }

    pub(crate) fn take_undo_offer(&mut self) -> Option<Box<ProjectState>> {
        let at = self.toasts.iter().position(|toast| toast.undo.is_some())?;
        self.toasts.remove(at).undo
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        // Showing a device scrolls to it even when it was already selected. Pressing in the
        // EQ graph or on a drag handle must not move the card under the pointer.
        let shows = matches!(message, Message::Dock(DockMessage::ShowDevice { .. }));
        let holds_still = matches!(
            message,
            Message::Dock(
                DockMessage::SelectBand { .. }
                    | DockMessage::MoveBand { .. }
                    | DockMessage::PadPress { .. }
                    | DockMessage::PadTab { .. }
                    | DockMessage::LayerPress { .. }
                    | DockMessage::ReorderStart(_)
                    | DockMessage::ExtendRange(_)
                    | DockMessage::CardMenu { .. }
                    | DockMessage::SlotMenu(_)
                    | DockMessage::AddChainMenu(_)
                    | DockMessage::FoldHover(..)
                    | DockMessage::RowHover(_)
                    | DockMessage::ReorderMove(_)
            )
        );
        let before = self.selected_device_place();
        let rows_before = self.arrangement_rows_height();
        let list_before = self.arrange_rows().height();
        let dock_before = self.dock_height();
        let mut task = self.apply_message(message);
        self.note_kept_original();
        if self.dock_height() != dock_before {
            self.clamp_piano_roll_scroll();
        }
        if self.arrangement_rows_height() < rows_before {
            task = Task::batch([task, self.reveal_selected_track()]);
        }
        // A shorter list can leave the canvas scrolled past its end, out of step with the
        // headers.
        if self.arrange_rows().height() < list_before {
            task = Task::batch([task, self.scroll(0.0, 0.0)]);
        }
        let moved = self.selected_device_place() != before;
        if !shows && (holds_still || !moved) {
            return task;
        }
        Task::batch([task, self.reveal_selected_device()])
    }

    /// The dock's width: the window but for the library. Zero until the window reports its size.
    pub(crate) fn dock_width(&self) -> f32 {
        (self.view.window_size.width - self.browser_width()).max(0.0)
    }

    /// The chosen dock height, held to what the window can take now.
    pub(crate) fn dock_height(&self) -> f32 {
        self.view.dock_height.clamp(
            layout::MIN_DOCK_HEIGHT,
            layout::max_dock_height(window_height(self)),
        )
    }

    /// How much of the window the arrangement's track rows get.
    fn arrangement_rows_height(&self) -> f32 {
        let dock = if self.view.dock_collapsed {
            0.0
        } else {
            self.dock_height()
        };
        let bars = layout::MENU_BAR_HEIGHT
            + layout::CONTROL_BAR_HEIGHT
            + layout::TOOLBAR_HEIGHT
            + layout::DOCK_BAR_HEIGHT
            + layout::RULER_HEIGHT;
        window_height(self) - bars - dock
    }

    fn reveal_selected_track(&mut self) -> Task<Message> {
        let Some(track) = self.view.selected_track else {
            return Task::none();
        };
        let rows = self.arrange_rows();
        let lane = Lane {
            track,
            sub_track: self.view.selected_sub_track,
        };
        let Some(row) = rows.slot(lane).map(|slot| rows.rows()[slot.row]) else {
            return Task::none();
        };
        // A row still growing is revealed at the height it will have.
        let bottom = match row.kind {
            RowKind::SubTrack(_) => row.top + layout::TRACK_ROW_HEIGHT,
            RowKind::Track(_) | RowKind::Group(_) => row.bottom(),
        };
        let offset = scroll_into_view(
            self.view.viewport.scroll_y_px,
            self.arrangement_rows_height(),
            row.top,
            bottom,
        );
        self.scroll(0.0, offset - self.view.viewport.scroll_y_px)
    }

    /// The selected device and its place in the chain the dock shows.
    fn selected_device_place(&self) -> Option<(DeviceId, usize)> {
        selected_device_slot(self).map(|slot| (slot.device, slot.index))
    }

    fn apply_message(&mut self, message: Message) -> Task<Message> {
        if let Message::FileDialogClosed(answer) = message {
            self.file_dialog_open = false;
            return self.update(*answer);
        }
        if self.dialog.is_some() && !message.passes_through_dialog() {
            return Task::none();
        }
        // Held keys change nothing until a click, and one let go behind a dialog must be heard.
        if let Message::ModifiersChanged(modifiers) = message {
            self.view.modifiers = modifiers;
            return Task::none();
        }
        // Every release is reported, and it is no action of its own.
        if let Message::PointerReleased = message {
            if std::mem::take(&mut self.view.rows_held) {
                self.sync_sub_track_rows();
                self.caches.clear();
            }
            return Task::none();
        }
        // Following the pointer changes nothing on screen.
        if let Message::HeaderPointer(point) = message {
            self.view.header_pointer = point;
            return Task::none();
        }
        // The header list reports these all the time, also as a menu opens over it, which must
        // stay open.
        if let Message::ReorderMove(point) = message {
            if let Some(drag) = self.view.track_drag.as_mut() {
                drag.move_to(point);
            }
            return Task::none();
        }
        if let Message::ReorderLeave = message {
            if let Some(drag) = self.view.track_drag.as_mut() {
                drag.at = None;
                drag.collapse = None;
            }
            return Task::none();
        }
        if let Message::Instrument(InstrumentMessage::Pointer(point)) = message {
            self.view.instrument_list.pointer = point;
            return Task::none();
        }
        // The rows report the pointer for a dragged note, which must go on.
        if let Message::Instrument(InstrumentMessage::RowEnter(part)) = message {
            self.view.instrument_list.hovered = Some(part);
            return Task::none();
        }
        // Only forgets the row itself: the next one may have been entered first.
        if let Message::Instrument(InstrumentMessage::RowExit(part)) = message {
            if self.view.instrument_list.hovered == Some(part) {
                self.view.instrument_list.hovered = None;
            }
            return Task::none();
        }
        // Chain rows report the pointer for a dragged card and for their menu. That is no
        // action, so it must not close an open menu.
        if matches!(
            message,
            Message::Dock(
                DockMessage::ChainRowEnter(_)
                    | DockMessage::ChainRowExit(_)
                    | DockMessage::FoldHover(..)
                    | DockMessage::RowHover(_)
            )
        ) {
            return self.dispatch(message);
        }
        let is_background = matches!(message, Message::Tick | Message::Autosave);
        // None of these is the user doing something else: a resize edge reports the pointer
        // passing over it, the library reports every release and Alt press, the click that opens
        // a menu included, and the row of cards reports its scroll whenever its width changes,
        // as when a strip closes under that menu.
        let is_passive = matches!(
            message,
            Message::Drag(_)
                | Message::Browser(BrowserMessage::ResizeHover(_))
                | Message::Dock(DockMessage::ResizeHover(_) | DockMessage::RowScrolled(_))
                | Message::Instrument(InstrumentMessage::ResizeHover(_))
        );
        if !is_background && !is_passive {
            self.view.quick_menu = None;
        }
        if !keeps_browser_focus(&message) {
            self.browser.focused = false;
        }
        if !keeps_generator_picker(&message) {
            self.view.generator_picker = None;
        }
        // Choosing an item, or doing anything else, closes the open menu.
        let closes_menu = !is_background && !is_passive && !matches!(message, Message::Menu(_));
        // Only the wheel and the clock keep a wheel gesture going: a later edit must not join it.
        let continues_wheel_gesture = matches!(
            message,
            Message::WheelEdit(..) | Message::Tick | Message::Autosave
        );
        if !continues_wheel_gesture {
            self.end_wheel_gesture();
        }
        let opens_context_menu = opens_context_menu(&message);
        let task = self.dispatch(message);
        if closes_menu {
            self.view.menu = None;
            if !opens_context_menu {
                self.view.context_menu = None;
            }
        }
        if is_background {
            return task;
        }
        self.prune_selection();
        self.sync_sub_track_rows();
        self.sync_piano_roll();
        // Anything but a tick may have moved the view or changed the project.
        self.caches.clear();
        Task::batch([task, self.request_missing_peaks()])
    }

    /// Up and Down move through whichever instrument list is open.
    fn step_instrument_list(&mut self, by: isize) -> Task<Message> {
        if self.dialog.is_some() {
            return self.step_instrument(by);
        }
        self.step_generator(by)
    }

    fn dispatch(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => return self.tick(),
            Message::TypedKey { key, pressed } => self.typed_key(key, pressed),
            Message::ToggleTypingKeyboard => self.toggle_typing_keyboard(),
            Message::ReleaseTypedKeys => self.release_typed_keys(),
            Message::Autosave => self.autosave(),
            Message::ShowKeptOriginal => self.show_kept_original(),
            Message::DismissKeptOriginal => self.kept_original = None,
            Message::KeepArrivals => self.arrivals.clear(),
            Message::PlayArrivalsOn(part) => self.play_arrivals_on(part),
            Message::Transport(action) => self.transport(action),
            Message::ToggleArm(track) => self.toggle_arm(track),
            Message::Undo => {
                self.release_piano_roll();
                self.undo();
            }
            Message::Redo => {
                self.release_piano_roll();
                self.redo();
            }
            Message::Edit(command) => self.apply_noting_arrival(command),
            Message::Remove(removal) => self.request_removal(removal),
            Message::EndGesture => self.end_gesture(),
            Message::DragEdit(label, command) => {
                self.drag_edit(label, command);
            }
            Message::WheelEdit(label, command) => self.wheel_edit(label, command),
            Message::SelectTrack(track) => self.select_track(track),
            // Sent by the timeline's presses, which `PointerReleased` follows.
            Message::SelectPlacement(placement) => {
                self.view.rows_held = true;
                self.select_placement(placement);
            }
            Message::SelectPlacements(placements) => self.select_placements(placements),
            Message::MovePlacements(moves) => {
                for (placement, start, lane) in moves {
                    self.move_placement(placement, start, lane);
                }
            }
            Message::SelectEmptyTrackSpace(lane) => {
                self.view.rows_held = true;
                self.select_placement(None);
                self.select_track(lane.track);
                self.view.selected_sub_track = lane.sub_track;
            }
            Message::DeletePlacement(placement) => self.delete_placement(placement),
            Message::MovePlacement {
                placement,
                start,
                lane,
            } => self.move_placement(placement, start, lane),
            Message::SetSnap(step) => self.view.snap.step = step,
            Message::ToggleSnap => self.view.snap.on = !self.view.snap.on,
            Message::SetTool(tool) => self.view.tool = tool,
            Message::ResizePlacement {
                placement,
                start,
                end,
            } => self.resize_placement(placement, start, end),
            Message::SplitPlacements { placements, at } => self.split_placements(placements, at),
            Message::PencilClick { lane, tick } => self.pencil_click(lane, tick),
            Message::Seek(tick) => self.seek(tick),
            Message::SetLoopRange(range) => self.set_loop_range(range),
            Message::ClearLoop => self.clear_loop(),
            Message::Scrolled { dx_px, dy_px } => return self.scroll(dx_px, dy_px),
            Message::Zoomed { factor, anchor_x } => {
                self.view.viewport.zoom_at(anchor_x, factor);
            }
            Message::PianoRoll(message) => self.piano_roll_message(message),
            Message::Instrument(message) => return self.instrument_message(message),
            Message::HeaderScrolled(y) => self.view.viewport.scroll_y_px = y,
            Message::PeaksLoaded(asset, result) => return self.peaks_loaded(asset, result),
            Message::ShowAddTrack => self.show_add_track(),
            Message::AddTrack(kind) => {
                self.add_default_track(kind);
            }
            Message::ImportMidi => return self.choose_midi_file(),
            Message::ImportMidiPicked(Some(path)) => self.import_midi(path),
            Message::ImportMidiPicked(None) => {}
            // `update` takes it before this.
            Message::HeaderPointer(_) => {}
            Message::OpenQuickMenu => self.view.quick_menu = Some(self.view.header_pointer),
            Message::RenameStart(row) => self.start_rename(row),
            Message::RenameChanged(text) => self.change_rename(text),
            Message::RenameCommit => self.commit_rename(),
            Message::TempoChanged(text) => self.change_tempo_text(text),
            Message::TempoCommit => self.commit_tempo(),
            Message::SignatureChanged(text) => self.change_signature_text(text),
            Message::SignatureCommit => self.commit_signature(),
            Message::Drag(message) => return self.drag_message(message),
            // Escape during a drag only drops it.
            Message::CancelEdits if self.browser.drag.cancel() => {}
            Message::CancelEdits => {
                self.browser.search.clear();
                self.browser.new_folder = None;
                self.cancel_text_edits();
                self.view.device_drag = None;
                self.view.track_drag = None;
            }
            Message::ToggleInspector => self.view.inspector_open = !self.view.inspector_open,
            Message::ReorderStart(row) => self.press_header(row),
            Message::ReorderEnd => self.drop_tracks(),
            Message::Groups(message) => self.group_message(message),
            // `update` takes these before this.
            Message::ModifiersChanged(_)
            | Message::PointerReleased
            | Message::ReorderMove(_)
            | Message::ReorderLeave => {}
            Message::SubTracks(message) => self.sub_track_message(message),
            Message::WindowResized(size) => self.view.window_size = size,
            Message::Save => return self.save_message(),
            Message::SaveAs => return self.save_as_message(),
            Message::ImportAudio => return self.choose_audio_file(),
            Message::ImportPicked(Some(path)) => self.import_audio(path),
            Message::ImportPicked(None) => {}
            // `update` unwraps it before anything else sees it.
            Message::FileDialogClosed(_) => {}
            Message::DeleteSelection => self.delete_selection(),
            Message::DeleteClip(clip) => self.delete_clip(clip),
            Message::PlaceOnSelectedTrack => self.place_on_selected_track(),
            Message::ToggleMuteSelected => self.toggle_selected_track(true),
            Message::ToggleSoloSelected => self.toggle_selected_track(false),
            Message::FocusTempo => return self.focus_tempo(),
            Message::FocusSignature => return self.focus_signature(),
            Message::ShowNewProject => {
                self.dialog = Some(Dialog::NewProject(NewProjectForm::new()))
            }
            Message::ShowRecover => self.show_recover(),
            Message::ShowExport => self.show_export(),
            Message::ShowAudioOutput => return self.show_audio_output(None),
            Message::ShowAbout => self.dialog = Some(Dialog::About),
            Message::Menu(message) => self.menu_message(message),
            Message::Dock(message) => return self.dock_message(message),
            Message::Browser(message) => return self.browser_message(message),
            Message::PluginsScanned(result) => self.plugins_scanned(result),
            Message::PluginStateChosen(path) => self.load_plugin_state(path),
            Message::PluginStateTarget(path) => self.save_plugin_state(path),
            Message::CloseMenu => {}
            Message::Dialog(message) => return self.dialog_message(message),
            Message::InstrumentStep(by) => return self.step_instrument_list(by),
            Message::CloseRequested => return self.leave_project(PendingAction::Close),
        }
        Task::none()
    }

    /// One read of the engine per tick: telemetry resets the meter peaks.
    fn tick(&mut self) -> Task<Message> {
        // The plugin list is read on the way in, where no task can be returned.
        let scan = if self.side_inputs_looked_for {
            Task::none()
        } else {
            self.complete_plugin_list()
        };
        let Some(session) = self.session.as_mut() else {
            return scan;
        };
        let events = match session.poll_audio() {
            Ok(events) => events,
            Err(error) => {
                self.add_status(format!("Audio: {error}"));
                Vec::new()
            }
        };
        self.telemetry = self.session.as_mut().and_then(Session::telemetry);
        let mut follow_up = Task::none();
        for event in events {
            if let AudioEvent::PluginKey {
                device,
                key,
                pressed,
            } = event
            {
                self.typed_in_plugin(device, key, pressed);
                continue;
            }
            if event == AudioEvent::DeviceLost {
                follow_up = self.device_lost();
                continue;
            }
            self.add_status(describe_audio_event(&event));
        }
        let now = Instant::now();
        self.toasts.retain(|toast| toast.expires > now);
        // A pasted clip fades in inside the cached drawing, so each step redraws it. Deleted
        // clips and notes shrink on layers that are drawn fresh every frame anyway.
        let fading_in = self
            .clip_fades
            .iter()
            .any(|fade| matches!(fade.kind, ClipFadeKind::In(_)));
        if fading_in {
            self.caches.placements.clear();
        }
        let fades_before = self.clip_fades.len();
        self.clip_fades.retain(|fade| fade.progress(now) < 1.0);
        // One full redraw when something finishes: the software renderer repaints only what
        // changed, and can leave the edge of a shrunken ghost behind.
        if self.clip_fades.len() < fades_before {
            self.caches.clear();
        }
        let mut follow_up = follow_up;
        let rows_moving = self.sub_track_rows_moving();
        if rows_moving || self.view.rows_were_moving {
            self.caches.clear();
            // A list that got shorter must not leave the canvas scrolled past its end.
            follow_up = Task::batch([follow_up, self.scroll(0.0, 0.0)]);
        }
        self.view.rows_were_moving = rows_moving;
        let seconds = self
            .last_tick
            .map_or(0.0, |last| now.duration_since(last).as_secs_f32());
        self.last_tick = Some(now);
        self.update_meters(seconds);
        self.end_wheel_gesture_if_idle(now);
        // The release never arrives if the piano roll goes away under the pointer.
        if self.piano_roll_is_busy() && (self.dialog.is_some() || !self.piano_roll_is_shown()) {
            self.release_piano_roll();
            self.caches.clear();
        }
        Task::batch([scan, follow_up])
    }

    /// Moves every meter on by `seconds`, with the peaks of the latest telemetry. A track the
    /// engine did not report is silent, so its meter falls.
    pub(crate) fn update_meters(&mut self, seconds: f32) {
        let Some(session) = self.session.as_ref() else {
            self.meters.clear();
            return;
        };
        let state = session.state();
        self.meters.retain(|key, _| match key {
            MeterKey::Track(track) => state.tracks.contains_key(track),
            MeterKey::Group(group) => state.groups.contains_key(group),
            MeterKey::Container(device) => state.devices.contains_key(device),
            MeterKey::Chain(chain) => state.chains.contains_key(chain),
            MeterKey::Master => true,
        });
        for track in &state.tracks_in_order() {
            let level = self
                .telemetry
                .as_ref()
                .and_then(|telemetry| telemetry.tracks.get(track))
                .copied()
                .unwrap_or_default();
            self.meters
                .entry(MeterKey::Track(*track))
                .or_default()
                .update(level.left, level.right, level.rms, seconds);
        }
        for id in state.groups.keys() {
            let level = self
                .telemetry
                .as_ref()
                .and_then(|telemetry| telemetry.groups.get(id))
                .copied()
                .unwrap_or_default();
            self.meters.entry(MeterKey::Group(*id)).or_default().update(
                level.left,
                level.right,
                level.rms,
                seconds,
            );
        }
        for (id, device) in &state.devices {
            if !matches!(device.kind, DeviceKind::Container(_)) {
                continue;
            }
            let level = self
                .telemetry
                .as_ref()
                .and_then(|telemetry| telemetry.devices.get(id))
                .copied()
                .unwrap_or_default();
            self.meters
                .entry(MeterKey::Container(*id))
                .or_default()
                .update(level.left, level.right, level.rms, seconds);
        }
        for id in state.chains.keys() {
            let level = self
                .telemetry
                .as_ref()
                .and_then(|telemetry| telemetry.chains.get(id))
                .copied()
                .unwrap_or_default();
            self.meters.entry(MeterKey::Chain(*id)).or_default().update(
                level.left,
                level.right,
                level.rms,
                seconds,
            );
        }
        let master = self
            .telemetry
            .as_ref()
            .map(|telemetry| telemetry.master)
            .unwrap_or_default();
        self.meters.entry(MeterKey::Master).or_default().update(
            master.left,
            master.right,
            master.rms,
            seconds,
        );
    }

    /// Meters still moving need a frame at a time, as playback does, so they finish falling
    /// after Stop instead of freezing until the next idle tick.
    pub(crate) fn needs_frames(&self) -> bool {
        self.is_playing()
            || self.is_recording()
            || !self.clip_fades.is_empty()
            || self.view.piano_roll.audition.is_some()
            || self.sub_track_rows_moving()
            || self.view.rows_were_moving
            || self
                .view
                .effect_strips
                .iter()
                .any(|(_, open)| open.is_animating(Instant::now()))
            || self
                .view
                .fold_hover
                .as_ref()
                .is_some_and(|(_, lit)| lit.is_animating(Instant::now()))
            || self.meters.values().any(|meter| !meter.is_resting())
    }

    /// Whether a plugin's own window is open.
    fn has_open_editor(&self) -> bool {
        let is_open = |status: &ExternalDeviceStatus| {
            matches!(
                status,
                ExternalDeviceStatus::Loaded {
                    editor: EditorState::Open,
                    ..
                }
            )
        };
        self.telemetry
            .as_ref()
            .is_some_and(|telemetry| telemetry.plugins.values().any(is_open))
    }

    fn transport(&mut self, action: Transport) {
        let (playing, looping) = (self.is_playing(), self.is_looping());
        let recording = self.is_recording();
        let loop_range = self.view.loop_range;
        let nothing_armed = self
            .session
            .as_ref()
            .is_some_and(|session| session.armed_tracks().is_empty());
        let arming = action == Transport::ToggleRecord && !self.record_armed;
        let playing_to_record = action == Transport::TogglePlay && self.record_armed && !playing;
        if nothing_armed && (arming || playing_to_record) {
            self.add_status(NO_ARMED_TRACK);
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let runtime_action = match action {
            Transport::GoToStart => RuntimeAction::TransportSeek { tick: Tick(0) },
            Transport::TogglePlay if playing => RuntimeAction::TransportPause,
            // Play records only when both the record button and a track are armed.
            Transport::TogglePlay if self.record_armed && !session.armed_tracks().is_empty() => {
                RuntimeAction::RecordStart
            }
            Transport::TogglePlay => RuntimeAction::TransportPlay,
            Transport::ToggleRecord => {
                self.record_armed = !self.record_armed;
                if recording {
                    RuntimeAction::RecordStop
                } else {
                    return;
                }
            }
            Transport::ToggleCycle if looping => RuntimeAction::SetLoop { range: None },
            Transport::ToggleCycle => {
                let range = loop_range.unwrap_or_else(|| default_loop(session));
                self.view.loop_range = Some(range);
                RuntimeAction::SetLoop { range: Some(range) }
            }
        };
        if let Err(error) = session.run(&runtime_action).map(|_| ()) {
            self.add_status(error.to_string());
        }
        if action == Transport::GoToStart {
            self.show_playhead_at(Tick(0));
        }
    }

    pub(crate) fn is_playing(&self) -> bool {
        self.telemetry
            .as_ref()
            .is_some_and(|telemetry| telemetry.transport.playing)
    }

    pub(crate) fn is_recording(&self) -> bool {
        self.session.as_ref().is_some_and(Session::is_recording)
    }

    pub(crate) fn is_armed(&self, track: TrackId) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.armed_tracks().contains(&track))
    }

    fn toggle_arm(&mut self, track: TrackId) {
        let armed = !self.is_armed(track);
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Err(error) = session.run(&RuntimeAction::TrackArm { track, armed }) {
            self.add_status(error.to_string());
        }
    }

    pub(crate) fn is_looping(&self) -> bool {
        self.telemetry
            .as_ref()
            .is_some_and(|telemetry| telemetry.transport.looping)
    }

    /// The playhead, or the start of the project when there is no engine.
    pub(crate) fn playhead(&self) -> Tick {
        self.telemetry
            .as_ref()
            .map(|telemetry| telemetry.transport.position_tick)
            .unwrap_or_default()
    }

    /// `bar.beat.sixteenth` at the playhead, or `None` without a project.
    pub(crate) fn position_text(&self) -> Option<String> {
        let session = self.session.as_ref()?;
        Some(bar_beat_sixteenth(&session.state().time_signatures, self.playhead()).to_string())
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let ticks = if self.needs_frames() {
            window::frames().map(|_| Message::Tick)
        } else if self.has_open_editor() {
            // Keys typed in a plugin's window are read by the tick, so it sets their delay.
            let tick = if self.typing.on {
                TYPING_TICK
            } else {
                EDITOR_TICK
            };
            time::every(tick).map(|_| Message::Tick)
        } else {
            time::every(IDLE_TICK).map(|_| Message::Tick)
        };
        let keys = if self.dialog.is_some() {
            keyboard::listen().filter_map(|event| match event {
                keyboard::Event::KeyPressed {
                    key,
                    modifiers,
                    repeat,
                    ..
                } => dialog_shortcut(&key, modifiers, repeat),
                _ => None,
            })
        } else if self.view.generator_picker.is_some() {
            keyboard::listen().filter_map(|event| match event {
                keyboard::Event::KeyPressed { key, modifiers, .. } => picker_key(&key, modifiers),
                _ => None,
            })
        } else if matches!(self.view.plugin_popup, Some(PluginPopup::Browser { .. })) {
            keyboard::listen().filter_map(|event| match event {
                keyboard::Event::KeyPressed { key, modifiers, .. } => effect_key(&key, modifiers),
                _ => None,
            })
        } else if self.typing.on && self.enter_uses_sound() {
            keyboard::listen().filter_map(|event| match event {
                keyboard::Event::KeyPressed {
                    key,
                    physical_key,
                    modifiers,
                    repeat,
                    ..
                } => typed(physical_key, modifiers, repeat)
                    .unwrap_or_else(|| sound_shortcut(&key, modifiers, repeat)),
                _ => None,
            })
        } else if self.typing.on {
            keyboard::listen().filter_map(|event| match event {
                keyboard::Event::KeyPressed {
                    key,
                    physical_key,
                    modifiers,
                    repeat,
                    ..
                } => typed(physical_key, modifiers, repeat)
                    .unwrap_or_else(|| shortcut(&key, modifiers)),
                _ => None,
            })
        } else if self.enter_uses_sound() {
            keyboard::listen().filter_map(|event| match event {
                keyboard::Event::KeyPressed {
                    key,
                    modifiers,
                    repeat,
                    ..
                } => sound_shortcut(&key, modifiers, repeat),
                _ => None,
            })
        } else {
            keyboard::listen().filter_map(|event| match event {
                keyboard::Event::KeyPressed { key, modifiers, .. } => shortcut(&key, modifiers),
                _ => None,
            })
        };
        // Unlike `keys`, this also receives keys a text field has captured.
        let escape = event::listen_with(|event, _status, _window| match event {
            iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                escape_message(&key, modifiers)
            }
            _ => None,
        });
        // Read like Escape, so that a focused search field cannot keep the arrows.
        let has_instrument_list = self.view.generator_picker.is_some()
            || matches!(self.dialog, Some(Dialog::AddTrack(_)));
        let arrows = if has_instrument_list {
            event::listen_with(|event, _status, _window| match event {
                iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                    instrument_step(&key, modifiers)
                }
                _ => None,
            })
        } else {
            Subscription::none()
        };
        let effect_browser = matches!(self.view.plugin_popup, Some(PluginPopup::Browser { .. }));
        let effect_arrows = if effect_browser {
            event::listen_with(|event, _status, _window| match event {
                iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                    effect_step(&key, modifiers)
                }
                _ => None,
            })
        } else {
            Subscription::none()
        };
        let browsing = self.browser.open
            && self.browser.focused
            && self.dialog.is_none()
            && !has_instrument_list
            && !effect_browser
            && self.browser.new_folder.is_none();
        let browser_arrows = if browsing {
            event::listen_with(|event, _status, _window| match event {
                iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                    browser_key(&key, modifiers)
                }
                _ => None,
            })
        } else {
            Subscription::none()
        };
        // Read like Escape: a release must arrive whatever took the focus meanwhile.
        let typed_releases = if self.typing.on {
            event::listen_with(|event, _status, _window| match event {
                iced::Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
                    typing_key(physical_key).map(|key| Message::TypedKey {
                        key,
                        pressed: false,
                    })
                }
                // A key let go in another window is never heard of.
                iced::Event::Window(window::Event::Focused | window::Event::Unfocused) => {
                    Some(Message::ReleaseTypedKeys)
                }
                _ => None,
            })
        } else {
            Subscription::none()
        };
        // A text field captures its keys, so this never hears a digit typed in one.
        let numbers = if self.number_keys_choose() {
            keyboard::listen().filter_map(|event| match event {
                keyboard::Event::KeyPressed {
                    key,
                    physical_key,
                    modifiers,
                    ..
                } => instruments::number_key(&key, physical_key, modifiers),
                _ => None,
            })
        } else {
            Subscription::none()
        };
        let close = window::close_requests().map(|_| Message::CloseRequested);
        // Not reported on Wayland, where the library's buttons add files instead.
        let resized = window::events().filter_map(|(_, event)| match event {
            window::Event::FileDropped(path) => {
                Some(Message::Browser(BrowserMessage::Dropped(path)))
            }
            window::Event::Opened { size, .. } | window::Event::Resized(size) => {
                Some(Message::WindowResized(size))
            }
            _ => None,
        });
        let autosave = time::every(AUTOSAVE_INTERVAL).map(|_| Message::Autosave);
        let mut subscriptions = vec![
            ticks,
            keys,
            arrows,
            browser_arrows,
            effect_arrows,
            escape,
            typed_releases,
            numbers,
            close,
            autosave,
            resized,
            // `keyboard::listen` misses keys that a canvas captured.
            event::listen_with(|event, _status, _window| match event {
                iced::Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                    Some(Message::ModifiersChanged(modifiers))
                }
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    Some(Message::PointerReleased)
                }
                // A key let go in another window is never heard of.
                iced::Event::Window(window::Event::Unfocused) => {
                    Some(Message::ModifiersChanged(Modifiers::default()))
                }
                _ => None,
            }),
        ];
        // Pads can be dragged too, with or without the library.
        if self.browser.open || self.shown_pad().is_some() {
            // Listening before any press, so that a quick click cannot be released unheard.
            subscriptions.push(event::listen_with(|event, _status, _window| match event {
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    Some(Message::Drag(DragMessage::Release))
                }
                // Alt turns the snap of a dragged sound off.
                iced::Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                    Some(Message::Drag(DragMessage::Alt(modifiers.alt())))
                }
                _ => None,
            }));
        }
        if self.browser.resize.is_some() {
            subscriptions.push(event::listen_with(|event, _status, _window| match event {
                iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::Browser(BrowserMessage::ResizeTo(position.x)))
                }
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    Some(Message::Browser(BrowserMessage::ResizeEnd))
                }
                _ => None,
            }));
        }
        if self.browser.drag.is_held() {
            subscriptions.push(event::listen_with(|event, _status, _window| match event {
                iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::Drag(DragMessage::Move(position)))
                }
                _ => None,
            }));
        }
        if self.view.track_drag.is_some() {
            // A header drag can end outside the header column, where its own area sees nothing.
            subscriptions.push(event::listen_with(|event, _status, _window| match event {
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    Some(Message::ReorderEnd)
                }
                _ => None,
            }));
        }
        if self.view.dock_resize.is_some() {
            // The pointer leaves the dock's edge as soon as it moves.
            subscriptions.push(event::listen_with(|event, _status, _window| match event {
                iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::Dock(DockMessage::ResizeTo(position.y)))
                }
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    Some(Message::Dock(DockMessage::ResizeEnd))
                }
                _ => None,
            }));
        }
        if self.view.instrument_list.resizing {
            subscriptions.push(event::listen_with(|event, _status, _window| match event {
                iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::Instrument(InstrumentMessage::ResizeTo(position.x)))
                }
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    Some(Message::Instrument(InstrumentMessage::ResizeEnd))
                }
                _ => None,
            }));
        }
        if self.view.device_drag.is_some() {
            // The window reports the drag, so it carries on outside the dock and under the
            // lifted card.
            subscriptions.push(event::listen_with(|event, _status, _window| match event {
                iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::Dock(DockMessage::ReorderMove(position.x)))
                }
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    Some(Message::Dock(DockMessage::ReorderEnd))
                }
                _ => None,
            }));
        }
        Subscription::batch(subscriptions)
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mut arrangement = row![tracks::view(self), timeline::view(self)].height(Length::Fill);
        if self.view.inspector_open {
            arrangement = arrangement.push(inspector::view(self));
        }
        // The same shape open or closed, so iced keeps the canvases.
        let library: Element<'_, Message> = if self.browser.open {
            browser::view(self)
        } else {
            Space::new().into()
        };
        let song = column![toolbar::view(self), arrangement, dock::view(self)];
        let page = container(column![
            menu_bar::view(self),
            control_bar::view(self),
            row![library, song].height(Length::Fill),
        ])
        .style(theme::zone(theme::WINDOW))
        .width(Length::Fill)
        .height(Length::Fill);

        let page: Element<'_, Message> = match menu_bar::dropdown_layer(self) {
            Some(layer) => iced::widget::stack![page, layer].into(),
            None => page.into(),
        };
        let page: Element<'_, Message> = match menu_bar::quick_menu_layer(self) {
            Some(layer) => iced::widget::stack![page, layer].into(),
            None => page,
        };
        // Stacked even with no message cards: a change of shape would make iced rebuild the
        // canvases, which drops the press they are in.
        let page: Element<'_, Message> = iced::widget::stack![
            page,
            generator_picker::layer(self),
            plugin_popup::layer(self),
            library_drag::layer(self),
            track_drag::layer(self),
            arrivals::layer(self),
            piano_roll::drag_layer(self),
            context_menu::layer(self)
        ]
        .into();
        let page: Element<'_, Message> =
            iced::widget::stack![page, toast_layer(&self.toasts)].into();
        match &self.dialog {
            Some(dialog) => {
                let project_name = self.project_name().unwrap_or_default();
                let card = dialogs::card(dialog, self, &project_name);
                dialogs::modal(page, card)
            }
            None => page,
        }
    }
}

/// The message cards, oldest on top, newest nearest the corner.
fn toast_layer(toasts: &[Toast]) -> Element<'_, Message> {
    let cards = column(toasts.iter().map(|toast| {
        let undo = toast.undo.as_ref().map(|_| {
            button(theme::body("Undo"))
                .padding([2, 10])
                .style(theme::flat_button(false))
                .on_press(Message::SubTracks(SubTrackMessage::UndoDelete))
        });
        container(
            row![
                theme::icon(toast.icon),
                theme::label(toast.message.as_str())
            ]
            .extend(undo.map(Element::from))
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([8, 12])
        .style(theme::card(theme::RAISED, 8.0))
        .into()
    }))
    .spacing(8)
    .align_x(Alignment::End);
    container(cards)
        .padding(16)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(iced::alignment::Horizontal::Right)
        .align_y(iced::alignment::Vertical::Bottom)
        .into()
}

pub(crate) fn default_loop(session: &Session) -> TickRange {
    let signatures = &session.state().time_signatures;
    TickRange {
        start: bar_start(signatures, 1),
        end: bar_start(signatures, DEFAULT_LOOP_END_BAR),
    }
}

/// The name of the host's default input device, or the first one, if there is any.
fn default_input_device(host: Option<&str>) -> Option<String> {
    let devices = daw_core::audio_input_devices(host).ok()?;
    let chosen = devices
        .iter()
        .find(|device| device.is_default)
        .or(devices.first())?;
    Some(chosen.name.clone())
}

fn describe_audio_event(event: &AudioEvent) -> String {
    match event {
        AudioEvent::Glitch => "Audio glitch".to_owned(),
        AudioEvent::StreamError(message) => format!("Audio error: {message}"),
        AudioEvent::DeviceLost => "The audio device was lost".to_owned(),
        AudioEvent::DiskTooSlow => "The disk is too slow to stream audio".to_owned(),
        AudioEvent::AudioTooSlow { plugin, stuck } => {
            let what = plugin.as_deref().unwrap_or("Something");
            if *stuck {
                format!("{what} stopped the sound. Save, then restart Arc.")
            } else {
                format!("{what} held up the sound, so playback stopped")
            }
        }
        AudioEvent::InputDropout => {
            "The input drifted from the output, frames were skipped".to_owned()
        }
        AudioEvent::RecordingDropout => {
            "The disk is too slow to record, part of the take was lost".to_owned()
        }
        AudioEvent::RecordingSaved { takes } => format!("Recording stopped, {takes} take(s) kept"),
        AudioEvent::PluginFailed { name, reason } => format!("{name} is not playing: {reason}"),
        AudioEvent::PluginEditorFailed { name, reason } => {
            format!("The window of {name} did not open: {reason}")
        }
        AudioEvent::PluginStateNotSaved { name, reason } => {
            format!("The newest state of {name} was not saved: {reason}")
        }
        // The tick plays it, and it is not a status.
        AudioEvent::PluginKey { .. } => String::new(),
    }
}

/// The window's height, or the one it opens with until it has reported its own.
pub(crate) fn window_height(app: &App) -> f32 {
    if app.view.window_size.height > 0.0 {
        app.view.window_size.height
    } else {
        layout::WINDOW_SIZE.height
    }
}

/// What a key does as a note. `None` leaves it to the shortcuts, which keep every key with a
/// modifier.
fn typed(physical: Physical, modifiers: Modifiers, repeat: bool) -> Option<Option<Message>> {
    if !modifiers.is_empty() {
        return None;
    }
    let key = typing_key(physical)?;
    Some((!repeat).then_some(Message::TypedKey { key, pressed: true }))
}

fn instrument_step(key: &Key, modifiers: Modifiers) -> Option<Message> {
    if !modifiers.is_empty() {
        return None;
    }
    match key {
        Key::Named(Named::ArrowUp) => Some(Message::InstrumentStep(-1)),
        Key::Named(Named::ArrowDown) => Some(Message::InstrumentStep(1)),
        _ => None,
    }
}

/// Up and Down move the effect browser's highlight, from its search field too.
fn effect_step(key: &Key, modifiers: Modifiers) -> Option<Message> {
    let by = match instrument_step(key, modifiers)? {
        Message::InstrumentStep(by) => by,
        _ => return None,
    };
    Some(Message::Dock(DockMessage::PluginStep(by)))
}

/// Enter with the effect browser open and no field focused.
fn effect_key(key: &Key, modifiers: Modifiers) -> Option<Message> {
    if instrument_step(key, modifiers).is_some() {
        return None;
    }
    if matches!(key, Key::Named(Named::Enter)) && modifiers.is_empty() {
        return Some(Message::Dock(DockMessage::ConfirmPlugin));
    }
    shortcut(key, modifiers)
}

/// The open picker takes Enter, which a focused search field answers itself, and leaves the
/// arrows to [`instrument_step`].
fn picker_key(key: &Key, modifiers: Modifiers) -> Option<Message> {
    if instrument_step(key, modifiers).is_some() {
        return None;
    }
    if matches!(key, Key::Named(Named::Enter)) && modifiers.is_empty() {
        return Some(Message::Dock(DockMessage::ConfirmGenerator));
    }
    shortcut(key, modifiers)
}

/// The library's own keys, while it has the focus.
fn browser_key(key: &Key, modifiers: Modifiers) -> Option<Message> {
    if !modifiers.is_empty() {
        return None;
    }
    let message = match key {
        Key::Named(Named::ArrowUp) => BrowserMessage::Step(-1),
        Key::Named(Named::ArrowDown) => BrowserMessage::Step(1),
        Key::Named(Named::ArrowRight) => BrowserMessage::Expand(true),
        Key::Named(Named::ArrowLeft) => BrowserMessage::Expand(false),
        _ => return None,
    };
    Some(Message::Browser(message))
}

/// Using anything else takes the arrows away from the library. What happens by itself, or as
/// the pointer only passes over, does not.
fn keeps_browser_focus(message: &Message) -> bool {
    match message {
        Message::Tick
        | Message::Autosave
        | Message::PeaksLoaded(..)
        | Message::WindowResized(_)
        | Message::PluginsScanned(_)
        | Message::TypedKey { .. }
        | Message::ReleaseTypedKeys
        | Message::Browser(_)
        | Message::Drag(_) => true,
        Message::Dock(dock) => matches!(
            dock,
            DockMessage::RowScrolled(_)
                | DockMessage::ChainScrolled(_)
                | DockMessage::ResizeHover(_)
        ),
        _ => false,
    }
}

/// Doing anything else closes the generator picker, but its own messages, the clock and a
/// scroll report do not.
fn keeps_generator_picker(message: &Message) -> bool {
    match message {
        Message::Tick
        | Message::Autosave
        | Message::PeaksLoaded(..)
        | Message::WindowResized(_)
        | Message::PluginsScanned(_)
        | Message::InstrumentStep(_)
        | Message::TypedKey { .. }
        | Message::ReleaseTypedKeys
        | Message::Drag(_)
        | Message::Browser(BrowserMessage::ResizeHover(_))
        | Message::Instrument(InstrumentMessage::ResizeHover(_)) => true,
        Message::Dock(dock) => matches!(
            dock,
            DockMessage::OpenGeneratorPicker(_)
                | DockMessage::SearchGenerators(_)
                | DockMessage::RescanPlugins
                | DockMessage::ChooseGenerator(_)
                | DockMessage::ConfirmGenerator
                | DockMessage::RowScrolled(_)
                | DockMessage::ChainScrolled(_)
                | DockMessage::ResizeHover(_)
        ),
        _ => false,
    }
}

/// Every key but Escape belongs to a menu command. Escape is read apart, by `escape_message`,
/// because a focused text field captures it and this listener never sees captured keys.
pub(crate) fn shortcut(key: &Key, modifiers: Modifiers) -> Option<Message> {
    menus::shortcut_message(key, modifiers)
}

/// With a card up, Enter presses its primary button. A held key is ignored, so it cannot walk
/// from one card into the next.
pub(crate) fn dialog_shortcut(key: &Key, modifiers: Modifiers, repeat: bool) -> Option<Message> {
    // Ctrl+Enter makes the track while Enter picks its instruments.
    if matches!(key, Key::Named(Named::Enter)) && modifiers == Modifiers::COMMAND {
        return (!repeat).then_some(Message::Dialog(DialogMessage::CreateTrack));
    }
    if matches!(key, Key::Named(Named::Enter)) && modifiers.is_empty() {
        return (!repeat).then_some(Message::Dialog(DialogMessage::Confirm));
    }
    shortcut(key, modifiers)
}

/// [`shortcut`], except that Enter puts the library's sound in the song, or on the pad shown,
/// instead of going to the start.
fn sound_shortcut(key: &Key, modifiers: Modifiers, repeat: bool) -> Option<Message> {
    if matches!(key, Key::Named(Named::Enter)) && modifiers.is_empty() {
        return (!repeat).then_some(Message::Browser(BrowserMessage::Use));
    }
    shortcut(key, modifiers)
}

/// Escape cancels text edits, whether or not a text field also used the key.
pub(crate) fn escape_message(key: &Key, modifiers: Modifiers) -> Option<Message> {
    if matches!(key, Key::Named(Named::Escape)) && !modifiers.command() {
        return Some(Message::CancelEdits);
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::dialogs::AddTrackForm;
    use crate::dock::PianoRollMessage;
    use crate::instruments::InstrumentChoice;
    use crate::layout;
    use daw_core::read_project;
    use daw_model::{AudioClip, ChainId, Clip, GainParam, ParamId, PartNumber, StockDevice};

    use std::fs;
    use tempfile::TempDir;

    fn audio_clip(app: &App, clip: ClipId) -> AudioClip {
        state(app).clips[&clip].as_audio().unwrap().clone()
    }

    /// An app with a fresh project and no sound: the preferences name a host that does not exist.
    /// An app whose audio always fails to start, so no test opens a sound card.
    fn app_without_sound() -> App {
        App::new(AudioOutputSettings {
            host: Some("no-such-host".to_owned()),
            ..AudioOutputSettings::default()
        })
    }

    pub(crate) fn app_with_project(dir: &TempDir) -> App {
        let mut app = app_without_sound();
        let session = Session::create_default(&dir.path().join("p.arc"), ProcessKind::Gui).unwrap();
        app.install(session);
        app
    }

    #[test]
    fn the_same_message_twice_is_one_card() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        app.toasts.clear();
        app.add_status("Nothing to record");
        app.add_status("Nothing to record");
        app.add_status("Something else");
        assert_eq!(app.toasts.len(), 2);
    }

    #[test]
    fn a_message_card_keeps_the_shape_of_the_view() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        // A different shape would make iced rebuild the canvases, which drops a press.
        let shape = |app: &App| {
            iced::advanced::widget::Tree::new(app.view().as_widget())
                .children
                .len()
        };
        app.toasts.clear();
        let without = shape(&app);
        app.add_status("Audio glitch");

        assert_eq!(shape(&app), without);
    }

    #[test]
    fn the_record_button_arms_recording_without_playing() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        assert!(!app.record_armed);
        send(&mut app, Message::Transport(Transport::ToggleRecord));
        assert!(app.record_armed);
        assert!(!app.is_recording());
        send(&mut app, Message::Transport(Transport::ToggleRecord));
        assert!(!app.record_armed);
    }

    fn send(app: &mut App, message: Message) {
        drop(app.update(message));
    }

    /// Applies an edit and returns the ID it made.
    pub(crate) fn edit(app: &mut App, command: EditCommand) -> Option<u64> {
        app.apply_edit(command).expect("the edit applies").created
    }

    /// A new instrument track whose instrument is in a container: the container and its chain.
    pub(crate) fn wrap(app: &mut App) -> (DeviceId, ChainId) {
        let track = edit(
            app,
            EditCommand::TrackAdd {
                name: "Keys".to_owned(),
                output: Default::default(),
                kind: TrackKind::Instrument,
            },
        );
        let track = TrackId::new(track.unwrap());
        send(app, Message::SelectTrack(track));
        let devices = state(app).tracks[&track].device_chain.to_vec();
        let name = None;
        let container = edit(app, EditCommand::DeviceWrap { devices, name });
        let container = DeviceId::new(container.unwrap());
        let DeviceKind::Container(found) = &state(app).devices[&container].kind else {
            panic!("wrapping makes a container");
        };
        (container, found.chains[0])
    }

    pub(crate) fn add_chain(
        app: &mut App,
        container: DeviceId,
        name: &str,
        part: Option<PartNumber>,
        device: Option<DeviceKind>,
    ) -> ChainId {
        let command = EditCommand::ChainAdd {
            container,
            name: Some(name.to_owned()),
            part,
            device,
        };
        ChainId::new(edit(app, command).unwrap())
    }

    #[test]
    fn a_container_is_counted_metered_and_not_changed_for_another_instrument() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, _) = wrap(&mut app);
        add_chain(&mut app, container, "Bass", None, None);
        for tab in [DockTab::Devices, DockTab::Mixer] {
            send(&mut app, Message::Dock(DockMessage::Tab(tab)));
            drop(app.view());
        }

        let shown = app.view.dock_target.unwrap();
        send(
            &mut app,
            Message::Dock(DockMessage::OpenGeneratorPicker(shown)),
        );
        assert!(app.view.generator_picker.is_none());
        let menus = crate::menus::build(&app);
        let entries = menus.iter().flat_map(|menu| &menu.entries);
        let change = entries
            .filter_map(|entry| match entry {
                crate::menus::Entry::Item(item) => Some(item),
                _ => None,
            })
            .find(|item| item.label.starts_with("Change Instrument"));
        assert!(change.unwrap().message.is_none());

        app.update_meters(0.1);
        assert!(app.meters.contains_key(&MeterKey::Container(container)));
        send(&mut app, Message::Undo);
        send(&mut app, Message::Undo);
        app.update_meters(0.1);
        assert!(!app.meters.contains_key(&MeterKey::Container(container)));
    }

    #[test]
    fn a_midi_file_goes_to_the_first_instrument_of_the_track() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (_, chain) = wrap(&mut app);
        let part = "2".parse().unwrap();
        edit(
            &mut app,
            EditCommand::ChainSetPart {
                chain,
                part: Some(part),
            },
        );
        let file = write_midi_file(&dir, ONE_NOTE_MIDI);
        let parts = |app: &App| -> Vec<Vec<PartNumber>> {
            let clips = state(app).clips.values();
            clips
                .map(|clip| clip.as_midi().unwrap().parts.keys().copied().collect())
                .collect()
        };

        send(&mut app, Message::ImportMidiPicked(Some(file.clone())));
        assert_eq!(parts(&app), [[part]]);

        // With no track selected it makes a plain one, which plays part 1.
        app.view.selected_track = None;
        send(&mut app, Message::ImportMidiPicked(Some(file)));
        assert_eq!(parts(&app), [[part], [PartNumber::FIRST]]);
    }

    fn add_track(app: &mut App, name: &str) {
        send(
            app,
            Message::Edit(EditCommand::TrackAdd {
                name: name.to_owned(),
                output: Default::default(),
                kind: Default::default(),
            }),
        );
    }

    fn track_names(app: &App) -> Vec<String> {
        let state = app.session.as_ref().unwrap().state();
        state
            .tracks_in_order()
            .iter()
            .map(|id| state.tracks[id].name.clone())
            .collect()
    }

    fn first_track(app: &App) -> TrackId {
        app.session.as_ref().unwrap().state().tracks_in_order()[0]
    }

    fn rename(app: &mut App, name: &str) {
        let track = first_track(app);
        send(
            app,
            Message::Edit(EditCommand::TrackRename {
                track,
                name: name.to_owned(),
            }),
        );
    }

    /// Saves with Ctrl+S's message, then says whether the file holds what the session holds.
    fn saves_the_current_state(app: &mut App) -> bool {
        send(app, Message::Save);
        saved_state_matches(app)
    }

    fn saved_state_matches(app: &App) -> bool {
        let session = app.session.as_ref().unwrap();
        read_project(session.file()).unwrap() == *session.state()
    }

    fn press(key: Key, modifiers: Modifiers) -> Option<Message> {
        shortcut(&key, modifiers)
    }

    #[test]
    fn a_failed_audio_start_leaves_the_project_open_with_a_status() {
        let dir = TempDir::new().unwrap();
        let app = app_with_project(&dir);
        assert!(app.session.is_some());
        assert!(app.dialog.is_none());
        assert!(app.status.as_deref().unwrap().starts_with("No sound"));
    }

    #[test]
    fn an_edit_stays_in_memory_until_the_project_is_saved() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "Drums");

        assert_eq!(track_names(&app), ["Drums"]);
        assert!(app.has_unsaved_changes());
        assert!(!saved_state_matches(&app));
        assert_eq!(app.title(), format!("• p – {APP_NAME}"));

        send(&mut app, Message::Save);
        assert!(!app.has_unsaved_changes());
        assert!(saved_state_matches(&app));
        assert_eq!(app.title(), format!("p – {APP_NAME}"));
    }

    #[test]
    fn dragging_a_sub_track_clip_sideways_keeps_its_row() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let session = app.session.as_mut().unwrap();
        let mut created = |command| session.apply(command).unwrap().created.unwrap();
        let track = TrackId::new(created(EditCommand::TrackAdd {
            name: "One".to_owned(),
            output: daw_model::OutputTarget::Parent,
            kind: TrackKind::Audio,
        }));
        let row =
            daw_model::SubTrackId::new(created(EditCommand::SubTrackAdd { track, name: None }));
        let placement = PlacementId::new(created(EditCommand::PlacementAddEmpty {
            track,
            start: Tick(0),
            end: Tick(960),
            sub_track: Some(row),
        }));

        app.move_placement(
            placement,
            Tick(1_920),
            Lane {
                track,
                sub_track: Some(row),
            },
        );

        let moved = &app.session.as_ref().unwrap().state().placements[&placement];
        assert_eq!(moved.range.start, Tick(1_920));
        assert_eq!(moved.sub_track, Some(row));
    }

    #[test]
    fn a_drag_is_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");

        app.begin_gesture("Rename".to_owned());
        rename(&mut app, "B");
        rename(&mut app, "C");
        send(&mut app, Message::EndGesture);

        assert_eq!(track_names(&app), ["C"]);
        send(&mut app, Message::Undo);
        assert_eq!(track_names(&app), ["A"]);
        assert!(saves_the_current_state(&mut app));
        send(&mut app, Message::Redo);
        assert_eq!(track_names(&app), ["C"]);
        assert!(app.has_unsaved_changes(), "redo is an unsaved change too");
    }

    #[test]
    fn saving_in_the_middle_of_a_drag_ends_it_and_saves_what_it_did() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");

        app.begin_gesture("Rename".to_owned());
        rename(&mut app, "B");
        send(&mut app, Message::Save);

        assert!(app.gesture.is_none());
        assert!(!app.has_unsaved_changes());
        assert!(saved_state_matches(&app));
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_save_keeps_the_project_dirty_and_the_next_save_retries() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        // SQLite needs a journal file beside the project to save, so a read-only folder fails it.
        let folder = app
            .session
            .as_ref()
            .unwrap()
            .file()
            .parent()
            .unwrap()
            .to_path_buf();
        let set_mode =
            |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
        add_track(&mut app, "A");

        set_mode(0o555);
        send(&mut app, Message::Save);
        set_mode(0o755);
        assert!(app.save_failed);
        assert!(app.has_unsaved_changes());
        assert!(app.status.as_deref().unwrap().contains("save"));

        assert!(saves_the_current_state(&mut app));
        assert!(!app.save_failed);
        assert!(!app.has_unsaved_changes());
    }

    /// An app with the format 12 sample open, in `folder`.
    fn app_with_older_project(folder: &std::path::Path) -> (App, PathBuf) {
        let base = TempDir::new().unwrap();
        let mut app = app_with_project(&base);
        let path = folder.join("Song.arc");
        let sample = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../daw-core/tests/fixtures/format_12.arc");
        fs::copy(sample, &path).unwrap();
        app.open(&path);
        app.dialog = None;
        (app, path)
    }

    #[test]
    fn the_first_save_of_an_older_project_says_where_the_original_went() {
        let dir = TempDir::new().unwrap();
        let (mut app, _) = app_with_older_project(dir.path());
        assert_eq!(app.kept_original, None, "opening changes nothing");
        add_track(&mut app, "A");

        send(&mut app, Message::Save);

        assert_eq!(
            app.kept_original,
            Some(dir.path().join("Song (format 12).arc"))
        );
        send(&mut app, Message::DismissKeptOriginal);
        assert_eq!(app.kept_original, None);
    }

    #[cfg(unix)]
    #[test]
    fn a_save_that_cannot_keep_the_original_asks_what_to_do() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().unwrap();
        let (mut app, _) = app_with_older_project(dir.path());
        let set_mode =
            |mode| fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
        add_track(&mut app, "A");
        set_mode(0o555);

        send(&mut app, Message::CloseRequested);
        send(&mut app, Message::Dialog(DialogMessage::SaveAndContinue));
        assert!(matches!(
            app.dialog,
            Some(Dialog::SaveFailed {
                then: Some(PendingAction::Close),
                ..
            })
        ));
        send(&mut app, Message::Dialog(DialogMessage::RetrySave));
        assert!(matches!(app.dialog, Some(Dialog::SaveFailed { .. })));
        assert!(app.has_unsaved_changes());
        set_mode(0o755);
        send(&mut app, Message::Dialog(DialogMessage::RetrySave));

        assert!(app.dialog.is_none());
        assert!(app.session.is_none(), "closing went on after the save");
    }

    #[test]
    fn closing_with_unsaved_changes_asks_first() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");

        send(&mut app, Message::CloseRequested);
        assert!(matches!(
            app.dialog,
            Some(Dialog::Unsaved(PendingAction::Close))
        ));
        assert!(app.session.is_some());

        send(&mut app, Message::Dialog(DialogMessage::CancelUnsaved));
        assert!(app.dialog.is_none());
        assert!(app.session.is_some());
        assert!(app.has_unsaved_changes());
    }

    #[test]
    fn save_on_the_unsaved_card_writes_the_project_and_closes_it() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let root = app.session.as_ref().unwrap().file().to_path_buf();

        send(&mut app, Message::CloseRequested);
        send(&mut app, Message::Dialog(DialogMessage::SaveAndContinue));

        assert!(app.session.is_none());
        assert_eq!(read_project(&root).unwrap().tracks.len(), 1);
    }

    #[test]
    fn dont_save_on_the_unsaved_card_closes_without_writing() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let root = app.session.as_ref().unwrap().file().to_path_buf();

        send(&mut app, Message::CloseRequested);
        send(&mut app, Message::Dialog(DialogMessage::DiscardAndContinue));

        assert!(app.session.is_none());
        assert!(read_project(&root).unwrap().tracks.is_empty());
    }

    #[test]
    fn opening_another_project_asks_first_and_a_clean_project_does_not() {
        let dir = TempDir::new().unwrap();
        let other = {
            let other_dir = dir.path().join("other.arc");
            drop(Session::create_default(&other_dir, ProcessKind::Gui).unwrap());
            other_dir
        };
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");

        send(
            &mut app,
            Message::Dialog(DialogMessage::Picked(Some(other.clone()))),
        );
        assert!(matches!(
            app.dialog,
            Some(Dialog::Unsaved(PendingAction::Open(_)))
        ));
        assert_eq!(track_names(&app), ["A"]);

        send(&mut app, Message::Dialog(DialogMessage::DiscardAndContinue));
        assert_eq!(app.session.as_ref().unwrap().file(), other);

        send(
            &mut app,
            Message::Dialog(DialogMessage::Picked(Some(dir.path().join("p.arc")))),
        );
        assert!(
            app.dialog.is_none(),
            "a clean project is left without asking"
        );
        assert_eq!(
            app.session.as_ref().unwrap().file(),
            dir.path().join("p.arc")
        );
    }

    fn app_with_untitled_project(dir: &TempDir) -> App {
        let mut app = app_without_sound();
        app.untitled_base = dir.path().join("untitled");
        app.dialog = Some(Dialog::NewProject(NewProjectForm::new()));
        send(&mut app, Message::Dialog(DialogMessage::Create));
        app
    }

    #[test]
    fn a_new_project_is_untitled_and_saving_as_moves_it_out_of_the_scratch_folder() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_untitled_project(&dir);
        let scratch = app.untitled.clone().unwrap();
        assert!(scratch.starts_with(dir.path().join("untitled")));
        add_track(&mut app, "A");

        let saved = dir.path().join("Song");
        send(
            &mut app,
            Message::Dialog(DialogMessage::SaveAsPicked(Some(saved.clone()))),
        );

        let saved = dir.path().join("Song.arc");
        assert_eq!(app.session.as_ref().unwrap().file(), saved);
        assert!(app.untitled.is_none());
        assert!(!scratch.exists());
        assert!(!app.has_unsaved_changes());
        assert_eq!(read_project(&saved).unwrap().tracks.len(), 1);
    }

    #[test]
    fn dont_save_removes_the_scratch_folder_of_an_untitled_project() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_untitled_project(&dir);
        let scratch = app.untitled.clone().unwrap();
        add_track(&mut app, "A");

        send(&mut app, Message::CloseRequested);
        assert!(
            scratch.exists(),
            "nothing is deleted before the user chooses"
        );
        send(&mut app, Message::Dialog(DialogMessage::DiscardAndContinue));

        assert!(!scratch.exists());
        assert!(app.untitled.is_none());
    }

    #[test]
    fn closing_an_untitled_project_with_no_edits_asks_nothing() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_untitled_project(&dir);
        let scratch = app.untitled.clone().unwrap();

        send(&mut app, Message::CloseRequested);

        assert!(app.dialog.is_none());
        assert!(!scratch.exists());
    }

    #[test]
    fn save_as_on_a_saved_project_keeps_editing_the_copy() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let copy = dir.path().join("copy.arc");

        send(
            &mut app,
            Message::Dialog(DialogMessage::SaveAsPicked(Some(copy.clone()))),
        );

        assert_eq!(app.title(), format!("copy – {APP_NAME}"));
        assert!(
            read_project(&dir.path().join("p.arc"))
                .unwrap()
                .tracks
                .is_empty()
        );
        add_track(&mut app, "B");
        assert!(saves_the_current_state(&mut app));
        assert_eq!(read_project(&copy).unwrap().tracks.len(), 2);
    }

    #[test]
    fn the_autosave_timer_backs_up_unsaved_work_and_a_save_makes_it_stale() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);

        send(&mut app, Message::Autosave);
        assert!(
            app.session
                .as_ref()
                .unwrap()
                .pending_recovery()
                .unwrap()
                .is_none(),
            "a clean project writes nothing"
        );

        add_track(&mut app, "A");
        send(&mut app, Message::Autosave);
        assert!(
            app.session
                .as_ref()
                .unwrap()
                .pending_recovery()
                .unwrap()
                .is_some()
        );
        assert!(app.has_unsaved_changes(), "an autosave is not a save");

        send(&mut app, Message::Save);
        assert!(
            app.session
                .as_ref()
                .unwrap()
                .pending_recovery()
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn dont_save_sets_the_autosaves_aside_so_the_next_open_offers_nothing() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let root = app.session.as_ref().unwrap().file().to_path_buf();
        add_track(&mut app, "A");
        send(&mut app, Message::Autosave);

        send(&mut app, Message::CloseRequested);
        send(&mut app, Message::Dialog(DialogMessage::DiscardAndContinue));

        let (_session, report) = Session::open(&root, ProcessKind::Gui).unwrap();
        assert!(report.recovery.is_none());
    }

    #[test]
    fn an_autosave_waits_for_a_drag_to_finish() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        app.begin_gesture("Rename".to_owned());
        rename(&mut app, "B");
        send(&mut app, Message::Autosave);
        assert!(
            app.session
                .as_ref()
                .unwrap()
                .pending_recovery()
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn saving_an_untitled_project_from_the_unsaved_card_finishes_the_close() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_untitled_project(&dir);
        let scratch = app.untitled.clone().unwrap();
        add_track(&mut app, "A");
        send(&mut app, Message::CloseRequested);
        assert!(matches!(app.dialog, Some(Dialog::Unsaved(_))));

        // The picker returns while the card is still up.
        let saved = dir.path().join("Song.arc");
        send(
            &mut app,
            Message::Dialog(DialogMessage::SaveAsPicked(Some(saved.clone()))),
        );

        assert!(app.session.is_none(), "the pending close ran");
        assert!(app.dialog.is_none());
        assert!(!scratch.exists());
        assert_eq!(read_project(&saved).unwrap().tracks.len(), 1);
    }

    #[test]
    fn a_closed_save_picker_leaves_the_unsaved_card_and_the_project_alone() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_untitled_project(&dir);
        add_track(&mut app, "A");
        send(&mut app, Message::CloseRequested);

        send(&mut app, Message::Dialog(DialogMessage::SaveAsPicked(None)));

        assert!(matches!(app.dialog, Some(Dialog::Unsaved(_))));
        assert!(app.has_unsaved_changes());
    }

    #[test]
    fn nothing_edits_behind_a_dialog() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        app.dialog = Some(Dialog::NewProject(NewProjectForm::new()));

        add_track(&mut app, "Ignored");
        send(&mut app, Message::Undo);
        assert!(track_names(&app).is_empty());

        send(&mut app, Message::Dialog(DialogMessage::Picked(None)));
        assert!(app.dialog.is_some(), "dialog messages are still handled");
    }

    fn crashed_project_with_unsaved_track(dir: &TempDir) -> PathBuf {
        let root = dir.path().join("p.arc");
        let mut session = Session::create_default(&root, ProcessKind::Gui).unwrap();
        session
            .apply(EditCommand::TrackAdd {
                name: "Unsaved".to_owned(),
                output: Default::default(),
                kind: Default::default(),
            })
            .unwrap();
        session.autosave().unwrap().unwrap();
        drop(session);
        root
    }

    #[test]
    fn restoring_a_recovery_applies_the_autosave_and_saves_it_at_once() {
        let dir = TempDir::new().unwrap();
        let root = crashed_project_with_unsaved_track(&dir);
        let mut app = app_without_sound();
        app.open(&root);
        assert!(matches!(app.dialog, Some(Dialog::Recover(_))));

        send(&mut app, Message::Dialog(DialogMessage::Restore));
        assert!(app.dialog.is_none());
        assert_eq!(track_names(&app), ["Unsaved"]);
        assert!(!app.has_unsaved_changes());
        assert!(saved_state_matches(&app));
    }

    #[test]
    fn setting_a_recovery_aside_keeps_the_saved_project() {
        let dir = TempDir::new().unwrap();
        let root = crashed_project_with_unsaved_track(&dir);
        let mut app = app_without_sound();
        app.open(&root);

        send(&mut app, Message::Dialog(DialogMessage::SetAside));
        assert!(app.dialog.is_none());
        assert!(track_names(&app).is_empty());
        assert_eq!(
            app.session.as_ref().unwrap().pending_recovery().unwrap(),
            None
        );
    }

    #[test]
    fn opening_a_missing_project_shows_the_reason_on_the_start_card() {
        let dir = TempDir::new().unwrap();
        let mut app = App::new(AudioOutputSettings::default());
        app.open(&dir.path().join("nothing.arc"));
        assert!(matches!(
            app.dialog,
            Some(Dialog::NewProject(NewProjectForm { error: Some(_), .. }))
        ));
        assert!(app.session.is_none());
    }

    #[test]
    fn a_project_open_elsewhere_is_refused_with_its_lock_error() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let root = app.session.as_ref().unwrap().file().to_path_buf();

        let mut second = App::new(AudioOutputSettings::default());
        second.open(&root);
        assert!(matches!(
            second.dialog,
            Some(Dialog::NewProject(NewProjectForm { error: Some(_), .. }))
        ));
        send(&mut app, Message::CloseRequested);
    }

    #[test]
    fn shortcuts_map_to_the_same_messages_as_the_buttons() {
        let none = Modifiers::empty();
        let ctrl = Modifiers::CTRL;
        assert!(matches!(
            press(Key::Named(Named::Space), none),
            Some(Message::Transport(Transport::TogglePlay))
        ));
        assert!(matches!(
            press(Key::Named(Named::Enter), none),
            Some(Message::Transport(Transport::GoToStart))
        ));
        assert!(matches!(
            press(Key::Character("c".into()), none),
            Some(Message::Transport(Transport::ToggleCycle))
        ));
        assert!(matches!(
            press(Key::Character("z".into()), ctrl),
            Some(Message::Undo)
        ));
        assert!(matches!(
            press(Key::Character("z".into()), ctrl | Modifiers::SHIFT),
            Some(Message::Redo)
        ));
        assert!(press(Key::Character("c".into()), ctrl).is_none());
        assert!(press(Key::Character("x".into()), none).is_none());

        // Save and Save As have their own keys, and plain S stays solo.
        let character = |text: &str| Key::Character(text.into());
        assert!(matches!(press(character("s"), ctrl), Some(Message::Save)));
        assert!(matches!(
            press(character("S"), ctrl | Modifiers::SHIFT),
            Some(Message::SaveAs)
        ));
        assert!(matches!(
            press(character("s"), Modifiers::empty()),
            Some(Message::ToggleSoloSelected)
        ));

        let key = Key::Character("t".into());
        assert!(matches!(
            press(key.clone(), Modifiers::CTRL),
            Some(Message::AddTrack(TrackKind::Audio))
        ));
        assert!(matches!(
            press(key, Modifiers::CTRL | Modifiers::SHIFT),
            Some(Message::AddTrack(TrackKind::Instrument))
        ));
    }

    #[test]
    fn the_title_names_the_project() {
        let dir = TempDir::new().unwrap();
        let app = app_with_project(&dir);
        assert_eq!(app.title(), format!("p – {APP_NAME}"));
        assert_eq!(App::new(AudioOutputSettings::default()).title(), APP_NAME);
    }

    const TONE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../daw-core/tests/fixtures/tone.wav"
    );

    fn state(app: &App) -> &daw_model::ProjectState {
        app.session.as_ref().unwrap().state()
    }

    fn import_tone(app: &mut App) -> Task<Message> {
        app.update(Message::ImportPicked(Some(PathBuf::from(TONE))))
    }

    fn mixer(track: TrackId, gain_db: Option<f32>) -> EditCommand {
        EditCommand::TrackSetMixer {
            track,
            gain_db,
            pan: None,
            mute: None,
            solo: None,
        }
    }

    #[test]
    fn importing_audio_makes_a_track_a_clip_and_a_placement_in_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));

        assert_eq!(track_names(&app), ["Audio 1"]);
        assert_eq!(state(&app).clips.len(), 1);
        let placement = state(&app).placements.values().next().unwrap().clone();
        assert_eq!(placement.range.start, Tick(0));
        assert!(app.view.selected_placement.is_some());
        assert!(saves_the_current_state(&mut app));

        send(&mut app, Message::Undo);
        assert!(track_names(&app).is_empty());
        assert!(state(&app).clips.is_empty() && state(&app).placements.is_empty());
    }

    #[test]
    fn importing_with_a_selected_track_uses_it() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        add_track(&mut app, "B");
        let first = state(&app).tracks_in_order()[0];
        send(&mut app, Message::SelectTrack(first));
        drop(import_tone(&mut app));

        assert_eq!(track_names(&app), ["A", "B"]);
        assert_eq!(state(&app).placements.values().next().unwrap().track, first);
    }

    #[test]
    fn a_missing_audio_file_leaves_no_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(app.update(Message::ImportPicked(Some(dir.path().join("nothing.wav")))));

        assert!(app.status.as_deref().unwrap().contains("not imported"));
        assert!(!app.session.as_ref().unwrap().can_undo());
        assert!(app.gesture.is_none());
    }

    #[test]
    fn moving_a_placement_across_tracks_is_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        add_track(&mut app, "B");
        let (a, b) = (
            state(&app).tracks_in_order()[0],
            state(&app).tracks_in_order()[1],
        );
        send(&mut app, Message::SelectTrack(a));
        drop(import_tone(&mut app));
        let placement = *state(&app).placements.keys().next().unwrap();

        for start in [Tick(960), Tick(1920), Tick(3840)] {
            send(
                &mut app,
                Message::MovePlacement {
                    placement,
                    start,
                    lane: Lane::main(b),
                },
            );
        }
        send(&mut app, Message::EndGesture);

        let moved = &state(&app).placements[&placement];
        assert_eq!((moved.track, moved.range.start), (b, Tick(3840)));
        assert!(saves_the_current_state(&mut app));
        send(&mut app, Message::Undo);
        let restored = &state(&app).placements[&placement];
        assert_eq!((restored.track, restored.range.start), (a, Tick(0)));
    }

    #[test]
    fn a_dragged_placement_shows_at_the_pointer_before_the_drag_ends() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = state(&app).tracks_in_order()[0];
        send(&mut app, Message::SelectTrack(track));
        drop(import_tone(&mut app));
        let placement = *state(&app).placements.keys().next().unwrap();

        send(
            &mut app,
            Message::MovePlacement {
                placement,
                start: Tick(1920),
                lane: Lane::main(track),
            },
        );

        assert!(app.gesture.is_some(), "the drag is still open");
        assert_eq!(state(&app).placements[&placement].range.start, Tick(1920));
    }

    #[test]
    fn closing_the_window_in_the_middle_of_a_drag_keeps_the_dragged_value() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = state(&app).tracks_in_order()[0];
        send(&mut app, Message::SelectTrack(track));
        drop(import_tone(&mut app));
        let placement = *state(&app).placements.keys().next().unwrap();
        send(
            &mut app,
            Message::MovePlacement {
                placement,
                start: Tick(1920),
                lane: Lane::main(track),
            },
        );

        send(&mut app, Message::CloseRequested);

        assert!(app.gesture.is_none(), "the drag was committed");
        assert_eq!(state(&app).placements[&placement].range.start, Tick(1920));
        assert_eq!(
            app.session.as_ref().unwrap().undo_label(),
            Some("Move placement")
        );
    }

    #[test]
    fn added_tracks_are_named_in_order() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        send(&mut app, Message::AddTrack(TrackKind::Audio));
        send(&mut app, Message::AddTrack(TrackKind::Audio));
        assert_eq!(track_names(&app), ["Audio 1", "Audio 2"]);
        assert_eq!(
            app.view.selected_track,
            Some(state(&app).tracks_in_order()[1])
        );
    }

    #[test]
    fn a_rename_commits_and_an_empty_name_is_refused() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);

        send(&mut app, Message::RenameStart(RowKind::Track(track)));
        send(&mut app, Message::RenameChanged("   ".to_owned()));
        send(&mut app, Message::RenameCommit);
        assert_eq!(track_names(&app), ["A"]);
        assert!(app.view.renaming.is_some(), "still editing after a refusal");
        assert!(app.status.is_some());

        send(&mut app, Message::RenameChanged(" Lead ".to_owned()));
        send(&mut app, Message::RenameCommit);
        assert_eq!(track_names(&app), ["Lead"]);
        assert!(app.view.renaming.is_none());
        assert!(saves_the_current_state(&mut app));
    }

    #[test]
    fn dragging_a_header_moves_the_track_in_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        for name in ["A", "B", "C"] {
            add_track(&mut app, name);
        }
        let first = state(&app).tracks_in_order()[0];

        send(&mut app, Message::ReorderStart(RowKind::Track(first)));
        send(&mut app, Message::ReorderMove(iced::Point::new(0.0, 80.0)));
        send(&mut app, Message::ReorderMove(iced::Point::new(0.0, 160.0)));
        assert_eq!(track_names(&app), ["A", "B", "C"], "not before the release");
        send(&mut app, Message::ReorderEnd);

        assert_eq!(track_names(&app), ["B", "C", "A"]);
        assert!(app.view.track_drag.is_none() && app.gesture.is_none());
        assert!(saves_the_current_state(&mut app));
        send(&mut app, Message::Undo);
        assert_eq!(track_names(&app), ["A", "B", "C"]);
    }

    #[test]
    fn the_loop_range_is_remembered_and_the_cycle_button_reuses_it() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let range = TickRange {
            start: Tick(3840),
            end: Tick(7680),
        };

        send(&mut app, Message::SetLoopRange(range));
        assert_eq!(app.view.loop_range, Some(range));
        send(&mut app, Message::Transport(Transport::ToggleCycle));
        assert_eq!(app.view.loop_range, Some(range));
    }

    #[test]
    fn the_cycle_button_starts_with_bars_one_to_four() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        send(&mut app, Message::Transport(Transport::ToggleCycle));
        assert_eq!(
            app.view.loop_range,
            Some(TickRange {
                start: Tick(0),
                end: Tick(4 * 3840)
            })
        );
    }

    #[test]
    fn a_tempo_is_applied_and_bad_text_is_refused() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);

        send(&mut app, Message::TempoChanged("90".to_owned()));
        send(&mut app, Message::TempoCommit);
        assert_eq!(state(&app).tempo_map.bpm_at(Tick(0)), 90.0);
        assert!(app.view.tempo_text.is_none());
        assert!(saves_the_current_state(&mut app));

        for bad in ["abc", "0", "-5"] {
            send(&mut app, Message::TempoChanged(bad.to_owned()));
            send(&mut app, Message::TempoCommit);
            assert_eq!(state(&app).tempo_map.bpm_at(Tick(0)), 90.0, "{bad}");
            assert!(app.view.tempo_text.is_some(), "{bad} stays in the field");
            assert!(app.status.is_some(), "{bad}");
        }
    }

    #[test]
    fn a_tempo_edit_lands_at_the_bar_where_it_began() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let bar = 4 * daw_model::PPQN;
        app.apply_edit(EditCommand::SetTempo {
            tick: Tick(bar),
            bpm: 100.0,
        });

        app.telemetry = Some(telemetry_at(Tick(2 * bar), false));
        send(&mut app, Message::TempoChanged("140".to_owned()));
        app.telemetry = Some(telemetry_at(Tick(4 * bar), false));
        send(&mut app, Message::TempoCommit);

        let tempo = &state(&app).tempo_map;
        assert_eq!(tempo.bpm_at(Tick(2 * bar)), 140.0);
        assert_eq!(tempo.bpm_at(Tick(4 * bar)), 140.0);
        assert!(app.view.tempo_edit_playhead.is_none());
    }

    #[test]
    fn a_time_signature_is_applied_and_bad_text_is_refused() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);

        send(&mut app, Message::SignatureChanged("3/4".to_owned()));
        send(&mut app, Message::SignatureCommit);
        assert_eq!(
            state(&app).time_signatures.signature_at(Tick(0)).numerator,
            3
        );

        for bad in ["3/5", "x", "0/4"] {
            send(&mut app, Message::SignatureChanged(bad.to_owned()));
            send(&mut app, Message::SignatureCommit);
            assert_eq!(
                state(&app).time_signatures.signature_at(Tick(0)).numerator,
                3,
                "{bad}"
            );
            assert!(app.view.signature_text.is_some(), "{bad}");
        }
    }

    #[test]
    fn peaks_build_two_at_a_time_and_each_finished_build_starts_the_next() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        // Five different files, so five assets, none with cached peaks.
        for index in 0..5_i16 {
            let path = dir.path().join(format!("tone{index}.wav"));
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut writer = hound::WavWriter::create(&path, spec).unwrap();
            for frame in 0..1_000_i16 {
                writer.write_sample(frame + index * 100).unwrap();
            }
            writer.finalize().unwrap();
            drop(app.update(Message::ImportPicked(Some(path))));
        }
        assert_eq!(state(&app).assets.len(), 5);
        assert_eq!(app.view.peaks_in_flight, 2);
        assert_eq!(app.view.peaks_queue.len(), 3);

        let assets: Vec<AssetId> = state(&app).assets.keys().copied().collect();
        for (finished, waiting) in [(0, 2), (1, 1), (2, 0)] {
            let peaks = daw_core::waveform_peaks(
                app.session.as_ref().unwrap().file(),
                &state(&app).assets[&assets[finished]],
            )
            .unwrap();
            send(
                &mut app,
                Message::PeaksLoaded(assets[finished], Ok(Arc::new(peaks))),
            );
            assert_eq!(app.view.peaks_queue.len(), waiting);
        }
        assert_eq!(
            app.view.peaks_in_flight, 2,
            "the last two are still running"
        );
    }

    #[test]
    fn each_asset_asks_for_its_peaks_once() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        let asset = *state(&app).assets.keys().next().unwrap();
        assert!(app.view.requested_peaks.contains(&asset));
        assert_eq!(app.request_missing_peaks().units(), 0, "already asked for");

        let peaks = daw_core::waveform_peaks(
            app.session.as_ref().unwrap().file(),
            &state(&app).assets[&asset],
        )
        .unwrap();
        send(&mut app, Message::PeaksLoaded(asset, Ok(Arc::new(peaks))));
        assert!(app.view.peaks.contains_key(&asset));
    }

    #[test]
    fn arrange_messages_are_ignored_behind_a_dialog() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        app.dialog = Some(Dialog::NewProject(NewProjectForm::new()));

        send(&mut app, Message::AddTrack(TrackKind::Audio));
        drop(import_tone(&mut app));
        send(&mut app, Message::TempoChanged("90".to_owned()));
        send(&mut app, Message::ToggleInspector);

        assert!(track_names(&app).is_empty());
        assert!(state(&app).clips.is_empty());
        assert!(app.view.tempo_text.is_none());
        assert!(app.view.inspector_open);
    }

    #[test]
    fn escape_cancels_every_text_edit() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);
        send(&mut app, Message::RenameStart(RowKind::Track(track)));
        send(&mut app, Message::TempoChanged("1".to_owned()));
        send(&mut app, Message::SignatureChanged("1/4".to_owned()));

        send(&mut app, Message::CancelEdits);
        assert!(app.view.renaming.is_none());
        assert!(app.view.tempo_text.is_none() && app.view.signature_text.is_none());
        assert!(matches!(
            escape_message(&Key::Named(Named::Escape), Modifiers::empty()),
            Some(Message::CancelEdits)
        ));
        assert!(press(Key::Named(Named::Escape), Modifiers::empty()).is_none());
        assert!(escape_message(&Key::Named(Named::Escape), Modifiers::CTRL).is_none());
    }

    // ---- M1b: menus ----

    use crate::menus::{self, Entry, Item, KEYED_COMMANDS};
    use daw_model::{HealthTelemetry, MeterLevel, TransportTelemetry};

    fn find_item(app: &App, menu: &str, label: &str) -> Item {
        let menus = menus::build(app);
        let menu = menus.iter().find(|m| m.title == menu).expect("a menu");
        menu.entries
            .iter()
            .find_map(|entry| match entry {
                Entry::Item(item) if item.label == label => Some(item.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no item {label} in {}", menu.title))
    }

    fn submenu_items(app: &App, menu: &str, label: &str) -> Vec<Item> {
        let menus = menus::build(app);
        let menu = menus.iter().find(|m| m.title == menu).expect("a menu");
        menu.entries
            .iter()
            .find_map(|entry| match entry {
                Entry::Submenu {
                    label: found,
                    items,
                } if *found == label => Some(items.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no submenu {label}"))
    }

    pub(crate) fn is_enabled(app: &App, menu: &str, label: &str) -> bool {
        find_item(app, menu, label).message.is_some()
    }

    pub(crate) fn choose(app: &mut App, menu: &str, label: &str) {
        let message = find_item(app, menu, label)
            .message
            .unwrap_or_else(|| panic!("{label} is disabled"));
        send(app, message);
    }

    fn choose_sub(app: &mut App, menu: &str, submenu: &str, label: &str) {
        let item = submenu_items(app, menu, submenu)
            .into_iter()
            .find(|item| item.label == label)
            .unwrap_or_else(|| panic!("no {label} in {submenu}"));
        send(app, item.message.expect("enabled"));
    }

    fn labels(items: &[Item]) -> Vec<&str> {
        items.iter().map(|item| item.label.as_str()).collect()
    }

    fn three_tracks(app: &mut App) -> (TrackId, TrackId, TrackId) {
        for name in ["A", "B", "C"] {
            add_track(app, name);
        }
        let order = &state(app).tracks_in_order();
        (order[0], order[1], order[2])
    }

    #[test]
    fn without_a_project_only_new_and_open_are_enabled() {
        let app = App::new(AudioOutputSettings::default());
        assert!(is_enabled(&app, "File", "New Project…"));
        assert!(is_enabled(&app, "File", "Open Project…"));
        assert!(!is_enabled(&app, "File", "Import Audio…"));
        assert!(!is_enabled(&app, "File", "Recover Unsaved Work…"));
        let menus = menus::build(&app);
        for title in ["Edit", "Track", "Clip", "Transport"] {
            let menu = menus.iter().find(|m| m.title == title).unwrap();
            assert!(menu.entries.is_empty(), "{title}");
        }
    }

    #[test]
    fn with_nothing_selected_only_the_general_items_are_enabled() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        app.view.selected_track = None;

        for (menu, label) in [
            ("Edit", "Delete"),
            ("Track", "Rename Track…"),
            ("Track", "Move Track Up"),
            ("Track", "Move Track Down"),
            ("Track", "Mute"),
            ("Track", "Solo"),
            ("Track", "Delete Track"),
            ("Clip", "Place on Selected Track"),
            ("Clip", "Remove from Track"),
            ("Clip", "Delete Clip"),
        ] {
            assert!(!is_enabled(&app, menu, label), "{menu} > {label}");
        }
        assert!(submenu_items(&app, "Track", "Output").is_empty());
        assert!(submenu_items(&app, "Clip", "Move to Track").is_empty());
        for (menu, label) in [
            ("File", "Import Audio…"),
            ("Track", "New Track…"),
            ("Transport", "Tempo…"),
            ("Transport", "Time Signature…"),
            ("Transport", "Play"),
            ("Transport", "Go to Start"),
        ] {
            assert!(is_enabled(&app, menu, label), "{menu} > {label}");
        }
    }

    #[test]
    fn about_is_in_the_help_menu_with_and_without_a_project() {
        let dir = TempDir::new().unwrap();
        for mut app in [
            App::new(AudioOutputSettings::default()),
            app_with_project(&dir),
        ] {
            app.dialog = None;

            choose(&mut app, "Help", "About Arc Studio");

            assert!(matches!(app.dialog, Some(Dialog::About)));
            send(&mut app, Message::Dialog(DialogMessage::Confirm));
            assert!(app.dialog.is_none());
        }
    }

    #[test]
    fn undo_and_redo_follow_the_history() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        assert!(!is_enabled(&app, "Edit", "Undo") && !is_enabled(&app, "Edit", "Redo"));
        add_track(&mut app, "A");
        assert!(is_enabled(&app, "Edit", "Undo") && !is_enabled(&app, "Edit", "Redo"));
        choose(&mut app, "Edit", "Undo");
        assert!(!is_enabled(&app, "Edit", "Undo") && is_enabled(&app, "Edit", "Redo"));
    }

    #[test]
    fn export_and_audio_output_are_enabled_with_a_project() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        for (menu, label) in [("File", "Export Mix…"), ("Transport", "Audio Output…")] {
            assert!(is_enabled(&app, menu, label), "{menu} > {label}");
        }
        let chord = press(Key::Character("e".into()), Modifiers::COMMAND);
        assert!(matches!(chord, Some(Message::ShowExport)));
        send(&mut app, Message::ShowExport);
        assert!(matches!(app.dialog, Some(Dialog::Export(_))));
    }

    fn export_form(app: &App) -> &dialogs::ExportForm {
        match &app.dialog {
            Some(Dialog::Export(form)) => form,
            other => panic!("expected the Export card, found {other:?}"),
        }
    }

    fn export_form_mut(app: &mut App) -> &mut dialogs::ExportForm {
        match &mut app.dialog {
            Some(Dialog::Export(form)) => form,
            other => panic!("expected the Export card, found {other:?}"),
        }
    }

    #[test]
    fn a_deleted_source_is_listed_and_stops_the_export() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        let file = app.session.as_ref().unwrap().file().to_path_buf();
        rusqlite::Connection::open(&file)
            .unwrap()
            .execute("DELETE FROM assets", [])
            .unwrap();

        send(&mut app, Message::ShowExport);
        assert_eq!(export_form(&app).missing, ["tone"]);
        let out = dir.path().join("mix.wav");
        send(
            &mut app,
            Message::Dialog(DialogMessage::ExportFilePicked(Some(out.clone()))),
        );
        send(&mut app, Message::Dialog(DialogMessage::StartExport));
        assert!(!out.exists(), "Export is disabled, so nothing renders");
    }

    #[test]
    fn export_results_close_or_keep_the_card() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        send(&mut app, Message::ShowExport);
        send(
            &mut app,
            Message::Dialog(DialogMessage::ExportDone(Ok(vec!["clipped".into()]))),
        );
        assert!(matches!(
            export_form(&app).phase,
            dialogs::ExportPhase::Done(_)
        ));
        send(
            &mut app,
            Message::Dialog(DialogMessage::ExportDone(Err(
                dialogs::ExportError::Failed("disk full".into()),
            ))),
        );
        assert!(matches!(
            export_form(&app).phase,
            dialogs::ExportPhase::Failed(_)
        ));
        send(
            &mut app,
            Message::Dialog(DialogMessage::ExportDone(Ok(Vec::new()))),
        );
        assert!(app.dialog.is_none());
        assert!(app.status.as_deref().unwrap().starts_with("Exported"));
    }

    #[test]
    fn cancelling_a_running_export_asks_it_to_stop_and_closes_when_it_answers() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        send(&mut app, Message::ShowExport);
        export_form_mut(&mut app).phase = dialogs::ExportPhase::Busy;

        send(&mut app, Message::Dialog(DialogMessage::CloseExport));
        assert!(
            export_form(&app)
                .cancel
                .load(std::sync::atomic::Ordering::Relaxed),
            "the render is told to stop"
        );
        assert!(app.dialog.is_some(), "the card waits for the render");

        send(
            &mut app,
            Message::Dialog(DialogMessage::ExportDone(Err(
                dialogs::ExportError::Cancelled,
            ))),
        );
        assert!(app.dialog.is_none());
        assert_eq!(app.status.as_deref(), Some("Export cancelled"));
    }

    #[test]
    fn exporting_writes_a_wav_and_closes_the_card() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        send(&mut app, Message::ShowExport);
        let out = dir.path().join("out").join("mix.wav");
        send(
            &mut app,
            Message::Dialog(DialogMessage::ExportFilePicked(Some(out.clone()))),
        );
        let session = app.session.as_ref().unwrap();
        let warnings = dialogs::render_to_file(
            session.file(),
            session.state(),
            &out,
            &daw_core::RenderOptions::default(),
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
        assert!(warnings.is_empty());
        assert!(fs::metadata(&out).unwrap().len() > 44);
    }

    #[test]
    fn the_new_project_card_keeps_its_values() {
        let dir = TempDir::new().unwrap();
        let mut app = app_without_sound();
        app.untitled_base = dir.path().join("untitled");
        send(
            &mut app,
            Message::Dialog(DialogMessage::TempoChanged("abc".into())),
        );
        send(&mut app, Message::Dialog(DialogMessage::Create));
        assert!(app.session.is_none(), "an invalid tempo creates nothing");

        send(
            &mut app,
            Message::Dialog(DialogMessage::TempoChanged("90".into())),
        );
        send(
            &mut app,
            Message::Dialog(DialogMessage::SampleRateChanged(44_100)),
        );
        send(&mut app, Message::Dialog(DialogMessage::Create));
        let state = state(&app);
        assert_eq!(state.project_sample_rate, 44_100);
        assert_eq!(state.tempo_map.bpm_at(daw_model::Tick(0)), 90.0);
    }

    #[test]
    fn a_lost_device_opens_the_audio_card_with_a_banner() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        app.audio_settings.device = Some("USB Audio".to_owned());
        drop(app.device_lost());
        match &app.dialog {
            Some(Dialog::AudioOutput(form)) => assert_eq!(
                form.banner.as_deref(),
                Some("USB Audio was disconnected. Playback stopped.")
            ),
            other => panic!("expected the Audio output card, found {other:?}"),
        }
    }

    #[test]
    fn track_moves_are_disabled_at_the_ends_and_work_between() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (a, b, c) = three_tracks(&mut app);

        send(&mut app, Message::SelectTrack(a));
        assert!(!is_enabled(&app, "Track", "Move Track Up"));
        assert!(is_enabled(&app, "Track", "Move Track Down"));
        send(&mut app, Message::SelectTrack(c));
        assert!(is_enabled(&app, "Track", "Move Track Up"));
        assert!(!is_enabled(&app, "Track", "Move Track Down"));

        send(&mut app, Message::SelectTrack(b));
        choose(&mut app, "Track", "Move Track Up");
        assert_eq!(track_names(&app), ["B", "A", "C"]);
        choose(&mut app, "Track", "Move Track Down");
        assert_eq!(track_names(&app), ["A", "B", "C"]);
        assert!(saves_the_current_state(&mut app));
    }

    #[test]
    fn the_output_submenu_lists_master_and_the_other_tracks() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (a, b, _) = three_tracks(&mut app);
        send(&mut app, Message::SelectTrack(a));

        let items = submenu_items(&app, "Track", "Output");
        assert_eq!(labels(&items), ["Master", "B", "C"]);
        assert!(items[0].checked && !items[1].checked);

        choose_sub(&mut app, "Track", "Output", "B");
        assert_eq!(
            state(&app).tracks[&a].output,
            daw_model::OutputTarget::Bus(b)
        );
        let items = submenu_items(&app, "Track", "Output");
        assert!(!items[0].checked && items[1].checked);
    }

    #[test]
    fn sends_are_added_and_removed_from_their_submenus() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (a, _, _) = three_tracks(&mut app);
        send(&mut app, Message::SelectTrack(a));

        assert_eq!(
            labels(&submenu_items(&app, "Track", "Add Send")),
            ["B", "C"]
        );
        assert!(submenu_items(&app, "Track", "Remove Send").is_empty());
        choose_sub(&mut app, "Track", "Add Send", "B");
        assert_eq!(state(&app).routing.sends.len(), 1);
        assert_eq!(labels(&submenu_items(&app, "Track", "Add Send")), ["C"]);
        assert_eq!(labels(&submenu_items(&app, "Track", "Remove Send")), ["B"]);

        choose_sub(&mut app, "Track", "Remove Send", "B");
        assert!(state(&app).routing.sends.is_empty());
        assert!(saves_the_current_state(&mut app));
    }

    #[test]
    fn the_menus_leave_out_tracks_that_would_make_the_signal_flow_in_a_circle() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (a, b, _) = three_tracks(&mut app);
        send(&mut app, Message::SelectTrack(a));
        choose_sub(&mut app, "Track", "Output", "B");

        send(&mut app, Message::SelectTrack(b));

        assert_eq!(
            labels(&submenu_items(&app, "Track", "Output")),
            ["Master", "C"]
        );
        assert_eq!(labels(&submenu_items(&app, "Track", "Add Send")), ["C"]);
    }

    #[test]
    fn removing_a_send_with_the_inspector_button_is_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (a, b, _) = three_tracks(&mut app);
        add_send(&mut app, a, b);

        send(
            &mut app,
            Message::Edit(EditCommand::RoutingRemoveSend {
                from: daw_model::MixerChannel::Track(a),
                to_bus: b,
            }),
        );
        assert!(state(&app).routing.sends.is_empty());

        send(&mut app, Message::Undo);
        assert_eq!(state(&app).routing.sends.len(), 1);
    }

    #[test]
    fn mute_and_solo_toggle_the_selected_track_from_the_menu_and_the_keys() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));

        choose(&mut app, "Track", "Mute");
        assert!(state(&app).tracks[&track].mute);
        let m = shortcut(&Key::Character("m".into()), Modifiers::empty()).unwrap();
        send(&mut app, m);
        assert!(!state(&app).tracks[&track].mute);
        let s = shortcut(&Key::Character("s".into()), Modifiers::empty()).unwrap();
        send(&mut app, s);
        assert!(state(&app).tracks[&track].solo);
    }

    #[test]
    fn delete_removes_the_placement_first_and_then_the_track() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        assert!(app.view.selected_track.is_some());

        choose(&mut app, "Edit", "Delete");
        assert!(state(&app).placements.is_empty());
        assert_eq!(track_names(&app), ["Audio 1"], "the track stays");
        assert!(app.view.selected_placement.is_none());

        choose(&mut app, "Edit", "Delete");
        assert!(track_names(&app).is_empty());
        assert!(
            app.view.selected_track.is_none(),
            "a deleted selection is forgotten"
        );
        assert!(!is_enabled(&app, "Edit", "Delete"));
        assert!(saves_the_current_state(&mut app));

        send(&mut app, Message::Undo);
        assert_eq!(track_names(&app), ["Audio 1"]);
        send(&mut app, Message::Undo);
        assert_eq!(state(&app).placements.len(), 1);
    }

    #[test]
    fn delete_clip_removes_every_placement_in_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        add_track(&mut app, "B");
        let (a, b) = (
            state(&app).tracks_in_order()[0],
            state(&app).tracks_in_order()[1],
        );
        send(&mut app, Message::SelectTrack(a));
        drop(import_tone(&mut app));
        send(&mut app, Message::SelectTrack(b));
        choose(&mut app, "Clip", "Place on Selected Track");
        assert_eq!(state(&app).placements.len(), 2);
        let second = state(&app)
            .placements
            .values()
            .find(|p| p.track == b)
            .unwrap();
        assert_eq!(second.range.start, Tick(0), "at the playhead");

        choose(&mut app, "Clip", "Delete Clip");
        assert!(state(&app).placements.is_empty() && state(&app).clips.is_empty());
        assert!(saves_the_current_state(&mut app));
        send(&mut app, Message::Undo);
        assert_eq!(state(&app).placements.len(), 2);
        assert_eq!(state(&app).clips.len(), 1);
    }

    #[test]
    fn move_to_track_keeps_the_start() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        add_track(&mut app, "B");
        let (a, b) = (
            state(&app).tracks_in_order()[0],
            state(&app).tracks_in_order()[1],
        );
        send(&mut app, Message::SelectTrack(a));
        drop(import_tone(&mut app));
        let placement = *state(&app).placements.keys().next().unwrap();
        send(
            &mut app,
            Message::MovePlacement {
                placement,
                start: Tick(960),
                lane: Lane::main(a),
            },
        );
        send(&mut app, Message::EndGesture);

        assert_eq!(labels(&submenu_items(&app, "Clip", "Move to Track")), ["B"]);
        choose_sub(&mut app, "Clip", "Move to Track", "B");
        let moved = &state(&app).placements[&placement];
        assert_eq!((moved.track, moved.range.start), (b, Tick(960)));

        choose(&mut app, "Clip", "Remove from Track");
        assert!(state(&app).placements.is_empty());
    }

    #[test]
    fn the_transport_menu_follows_playback() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        assert!(is_enabled(&app, "Transport", "Play"));
        assert!(!find_item(&app, "Transport", "Loop").checked);

        app.telemetry = Some(daw_model::Telemetry {
            groups: Default::default(),
            transport: TransportTelemetry {
                playing: true,
                looping: true,
                position_tick: Tick(0),
                position_samples: 0,
                length_samples: 0,
            },
            health: HealthTelemetry {
                xrun_count: 0,
                cpu_load_pct: 0.0,
                output_rate_hz: 48_000,
                buffer_frames: None,
            },
            tracks: Default::default(),
            chains: Default::default(),
            master: MeterLevel::default(),
            devices: Default::default(),
            spectra: Default::default(),
            plugins: Default::default(),
            plugin_texts: Default::default(),
            input: None,
        });
        assert!(is_enabled(&app, "Transport", "Stop"));
        assert!(find_item(&app, "Transport", "Loop").checked);
    }

    #[test]
    fn tempo_and_signature_items_fill_their_fields() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        choose(&mut app, "Transport", "Tempo…");
        assert_eq!(app.view.tempo_text.as_deref(), Some("120"));
        choose(&mut app, "Transport", "Time Signature…");
        assert_eq!(app.view.signature_text.as_deref(), Some("4/4"));
    }

    #[test]
    fn recovery_is_offered_only_when_an_autosave_is_newer() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        send(&mut app, Message::Menu(MenuMessage::Open(0)));
        assert!(!is_enabled(&app, "File", "Recover Unsaved Work…"));
        send(&mut app, Message::ShowRecover);
        assert!(app.dialog.is_none());
        assert!(app.status.is_some(), "it says why nothing happened");

        let dir = TempDir::new().unwrap();
        let root = crashed_project_with_unsaved_track(&dir);
        let mut crashed = app_without_sound();
        crashed.open(&root);
        crashed.dialog = None;
        send(&mut crashed, Message::Menu(MenuMessage::Open(0)));
        assert!(is_enabled(&crashed, "File", "Recover Unsaved Work…"));
        choose(&mut crashed, "File", "Recover Unsaved Work…");
        assert!(matches!(crashed.dialog, Some(Dialog::Recover(_))));
    }

    #[test]
    fn a_menu_survives_the_release_and_alt_the_library_listens_for() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        // With the library open, the click that opens a menu also reports its release.
        send(&mut app, Message::Menu(MenuMessage::Open(0)));
        send(&mut app, Message::Drag(DragMessage::Release));
        send(&mut app, Message::Drag(DragMessage::Alt(true)));
        assert!(app.view.menu.is_some());
        // Passing over a resize edge is not doing something else either.
        send(
            &mut app,
            Message::Browser(BrowserMessage::ResizeHover(true)),
        );
        send(&mut app, Message::Dock(DockMessage::ResizeHover(true)));
        assert!(app.view.menu.is_some());
    }

    #[test]
    fn menus_open_close_and_switch() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let open = |app: &App| app.view.menu.as_ref().map(|menu| menu.open);

        send(&mut app, Message::Menu(MenuMessage::Hover(2)));
        assert_eq!(open(&app), None, "hover alone opens nothing");
        send(&mut app, Message::Menu(MenuMessage::Open(2)));
        assert_eq!(open(&app), Some(2));
        send(&mut app, Message::Menu(MenuMessage::Open(2)));
        assert_eq!(open(&app), None, "a second click closes it");

        send(&mut app, Message::Menu(MenuMessage::Open(1)));
        send(&mut app, Message::Menu(MenuMessage::Hover(3)));
        assert_eq!(open(&app), Some(3));
        send(&mut app, Message::Menu(MenuMessage::Submenu(Some(2))));
        assert_eq!(app.view.menu.as_ref().unwrap().submenu, Some(2));
        send(&mut app, Message::Menu(MenuMessage::Hover(4)));
        assert_eq!(app.view.menu.as_ref().unwrap().submenu, None);

        send(&mut app, Message::CloseMenu);
        assert_eq!(open(&app), None);
        send(&mut app, Message::Menu(MenuMessage::Open(1)));
        send(&mut app, Message::CancelEdits);
        assert_eq!(open(&app), None, "Esc closes it");

        send(&mut app, Message::Menu(MenuMessage::Open(2)));
        choose(&mut app, "Track", "Add Audio Track");
        assert_eq!(open(&app), None, "choosing an item closes it");
        assert_eq!(track_names(&app), ["Audio 1"]);
    }

    #[test]
    fn menus_cannot_open_behind_a_dialog() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        app.dialog = Some(Dialog::NewProject(NewProjectForm::new()));
        send(&mut app, Message::Menu(MenuMessage::Open(0)));
        assert!(app.view.menu.is_none());
    }

    #[test]
    fn the_start_card_can_be_cancelled_only_with_a_project_open() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        choose(&mut app, "File", "New Project…");
        assert!(matches!(app.dialog, Some(Dialog::NewProject(_))));
        send(&mut app, Message::Dialog(DialogMessage::Cancel));
        assert!(app.dialog.is_none());

        let mut empty = App::new(AudioOutputSettings::default());
        send(&mut empty, Message::Dialog(DialogMessage::Cancel));
        assert!(empty.dialog.is_some(), "nothing to go back to");
    }

    fn press_chord(chord: menus::Chord) -> Option<Message> {
        let key = match chord.key {
            menus::ChordKey::Char(character) => Key::Character(character.to_string().into()),
            menus::ChordKey::Space => Key::Named(Named::Space),
            menus::ChordKey::Enter => Key::Named(Named::Enter),
            menus::ChordKey::Delete => Key::Named(Named::Delete),
        };
        let mut modifiers = Modifiers::empty();
        if chord.command {
            modifiers |= Modifiers::CTRL;
        }
        if chord.shift {
            modifiers |= Modifiers::SHIFT;
        }
        shortcut(&key, modifiers)
    }

    #[test]
    fn the_menus_offer_only_what_a_tracks_kind_takes() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        send(
            &mut app,
            Message::Edit(EditCommand::TrackAdd {
                name: "Keys".to_owned(),
                output: Default::default(),
                kind: TrackKind::Instrument,
            }),
        );
        add_track(&mut app, "B");
        let [audio, keys, _] = [0, 1, 2].map(|row| state(&app).tracks_in_order()[row]);
        let placement = *state(&app).placements.keys().next().unwrap();
        send(&mut app, Message::SelectPlacement(Some(placement)));

        assert_eq!(labels(&submenu_items(&app, "Clip", "Move to Track")), ["B"]);
        send(&mut app, Message::SelectTrack(keys));
        assert!(is_enabled(&app, "Device", "Change Instrument…"));
        send(&mut app, Message::SelectTrack(audio));
        assert!(!is_enabled(&app, "Device", "Change Instrument…"));
    }

    fn chain(app: &App, track: TrackId) -> Vec<DeviceId> {
        state(app).tracks[&track].device_chain.clone()
    }

    fn add_gain_to(app: &mut App, track: TrackId) -> DeviceId {
        send(
            app,
            Message::Dock(DockMessage::AddDevice {
                at: DeviceTarget::Track(track).into(),
                device: StockDevice::Gain(Default::default()),
            }),
        );
        *chain(app, track).last().unwrap()
    }

    #[test]
    fn delete_does_nothing_while_the_generator_is_selected() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        let keys = add_instrument(&mut app);
        let placement = *state(&app).placements.keys().next().unwrap();
        send(&mut app, Message::SelectPlacement(Some(placement)));
        send(&mut app, Message::SelectTrack(keys));
        let generator = chain(&app, keys)[0];
        send(
            &mut app,
            Message::Dock(DockMessage::SelectDevice(generator)),
        );
        let before = state(&app).clone();
        app.status = None;

        send(&mut app, Message::DeleteSelection);

        assert_eq!(state(&app), &before);
        assert_eq!(app.status, None, "it is ignored, not refused");
    }

    #[test]
    fn the_device_menu_keeps_the_generator_in_place() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let keys = add_instrument(&mut app);
        send(&mut app, Message::SelectTrack(keys));
        let first = add_gain_to(&mut app, keys);
        let second = add_gain_to(&mut app, keys);
        let generator = chain(&app, keys)[0];
        let items = ["Move Earlier", "Move Later", "Delete Device"];
        let enabled = |app: &App| items.map(|label| is_enabled(app, "Device", label));

        send(
            &mut app,
            Message::Dock(DockMessage::SelectDevice(generator)),
        );
        assert_eq!(enabled(&app), [false, false, false]);
        send(&mut app, Message::Dock(DockMessage::SelectDevice(first)));
        assert_eq!(enabled(&app), [false, true, true]);
        send(&mut app, Message::Dock(DockMessage::SelectDevice(second)));
        assert_eq!(enabled(&app), [true, false, true]);

        add_track(&mut app, "Vocal");
        let audio = *state(&app).tracks_in_order().last().unwrap();
        send(&mut app, Message::SelectTrack(audio));
        let only = add_gain_to(&mut app, audio);
        send(&mut app, Message::Dock(DockMessage::SelectDevice(only)));
        assert_eq!(enabled(&app), [false, false, true]);
    }

    #[test]
    fn only_instrument_tracks_have_a_generator_and_every_chain_builds() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let keys = add_instrument(&mut app);
        add_track(&mut app, "Vocal");
        let audio = *state(&app).tracks_in_order().last().unwrap();
        let of = |app: &App, target| crate::dock::generator_of(state(app), target);

        assert_eq!(
            of(&app, DeviceTarget::Track(keys)),
            Some(chain(&app, keys)[0])
        );
        assert_eq!(of(&app, DeviceTarget::Track(audio)), None);
        assert_eq!(of(&app, DeviceTarget::Master), None);
        for target in [
            DeviceTarget::Track(keys),
            DeviceTarget::Track(audio),
            DeviceTarget::Master,
        ] {
            send(&mut app, Message::Dock(DockMessage::Target(target)));
            drop(crate::dock::view(&app));
        }
    }

    fn open_picker(app: &mut App, keys: TrackId) {
        send(app, Message::SelectTrack(keys));
        send(
            app,
            Message::Dock(DockMessage::OpenGeneratorPicker(
                app.view.dock_target.unwrap(),
            )),
        );
    }

    fn picker_choice(app: &App) -> Option<InstrumentChoice> {
        let picker = app.view.generator_picker.as_ref();
        picker.map(|picker| picker.choice.clone())
    }

    /// Two instrument plugins that are not really installed, so nothing loads.
    fn install_plugins(app: &mut App) {
        app.plugin_catalog = crate::instruments::tests::catalog();
    }

    fn wobble() -> InstrumentChoice {
        InstrumentChoice::Plugin(daw_model::PluginFormat::Clap, "Wobble".to_owned())
    }

    fn generator_name(app: &App, track: TrackId) -> String {
        let generator = chain(app, track)[0];
        state(app).devices[&generator]
            .kind
            .default_name()
            .to_owned()
    }

    fn open_instrument_card(app: &mut App) {
        send(app, Message::ShowAddTrack);
        dialog(app, DialogMessage::TrackKindPicked(TrackKind::Instrument));
    }

    fn dialog(app: &mut App, message: DialogMessage) {
        send(app, Message::Dialog(message));
    }

    fn card(app: &App) -> &AddTrackForm {
        let Some(Dialog::AddTrack(form)) = &app.dialog else {
            panic!("the card is not open");
        };
        form
    }

    #[test]
    fn a_track_added_with_a_plugin_is_named_after_it_and_undone_at_once() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        install_plugins(&mut app);
        let before = state(&app).clone();

        for expected in ["Wobble", "Wobble 2"] {
            open_instrument_card(&mut app);
            dialog(&mut app, DialogMessage::InstrumentPicked(wobble()));
            drop(app.view());
            dialog(&mut app, DialogMessage::CreateTrack);

            let added = *state(&app).tracks_in_order().last().unwrap();
            assert_eq!(state(&app).tracks[&added].name, expected);
            assert_eq!(generator_name(&app, added), "Wobble");
        }
        send(&mut app, Message::Undo);
        send(&mut app, Message::Undo);

        assert_eq!(state(&app).layout, before.layout);
        assert_eq!(state(&app).devices, before.devices);
    }

    fn open_rack_card(app: &mut App) {
        open_instrument_card(app);
        dialog(app, DialogMessage::RackPicked(true));
    }

    /// The instruments of the last track's rack, one per chain, with their parts.
    fn rack_of_last_track(app: &App) -> Vec<(String, Option<daw_model::PartNumber>)> {
        let track = *state(app).tracks_in_order().last().unwrap();
        let [rack] = chain(app, track)[..] else {
            panic!("the track holds one rack");
        };
        let DeviceKind::Container(container) = &state(app).devices[&rack].kind else {
            panic!("not a rack");
        };
        container
            .chains
            .iter()
            .map(|id| {
                let chain = &state(app).chains[id];
                let device = &state(app).devices[&chain.devices[0]];
                (device.kind.default_name().to_owned(), chain.part)
            })
            .collect()
    }

    #[test]
    fn a_rack_track_needs_an_instrument() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        open_rack_card(&mut app);
        assert!(card(&app).can_create(&app.plugin_catalog));

        dialog(
            &mut app,
            DialogMessage::PickToggled(InstrumentChoice::default()),
        );

        assert!(card(&app).picks.is_empty());
        assert!(!card(&app).can_create(&app.plugin_catalog));
    }

    #[test]
    fn clicking_a_picked_instrument_removes_it() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        install_plugins(&mut app);
        open_rack_card(&mut app);
        dialog(&mut app, DialogMessage::PickToggled(wobble()));
        assert_eq!(card(&app).picks, [InstrumentChoice::default(), wobble()]);
        assert_eq!(card(&app).name(), "Rack");

        dialog(
            &mut app,
            DialogMessage::PickToggled(InstrumentChoice::default()),
        );

        assert_eq!(card(&app).picks, [wobble()]);
    }

    #[test]
    fn switching_to_a_rack_keeps_the_picked_instrument() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        install_plugins(&mut app);
        open_instrument_card(&mut app);
        dialog(&mut app, DialogMessage::InstrumentPicked(wobble()));

        dialog(&mut app, DialogMessage::RackPicked(true));

        assert_eq!(card(&app).picks, [wobble()]);
    }

    #[test]
    fn a_pick_gone_after_a_rescan_is_dropped() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        install_plugins(&mut app);
        open_rack_card(&mut app);
        dialog(&mut app, DialogMessage::PickToggled(wobble()));

        app.plugin_catalog = Default::default();
        app.drop_missing_picks();

        assert_eq!(card(&app).picks, [InstrumentChoice::default()]);
    }

    #[test]
    fn enter_picks_instruments_and_ctrl_enter_creates_the_track() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        open_rack_card(&mut app);
        let tracks = state(&app).tracks.len();

        dialog(&mut app, DialogMessage::Confirm);
        assert!(card(&app).picks.is_empty());
        send(&mut app, Message::ModifiersChanged(Modifiers::COMMAND));
        dialog(&mut app, DialogMessage::Confirm);
        assert!(app.dialog.is_some(), "no pick, no track");

        send(&mut app, Message::ModifiersChanged(Modifiers::empty()));
        dialog(&mut app, DialogMessage::Confirm);
        send(&mut app, Message::ModifiersChanged(Modifiers::COMMAND));
        dialog(&mut app, DialogMessage::SubmitPick);

        assert!(app.dialog.is_none());
        assert_eq!(state(&app).tracks.len(), tracks + 1);
    }

    #[test]
    fn a_rack_track_gives_each_instrument_its_own_part() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let part = |number: &str| number.parse::<daw_model::PartNumber>().ok();
        let synth = ("Basic Synth".to_owned(), part("1"));

        open_rack_card(&mut app);
        dialog(&mut app, DialogMessage::CreateTrack);
        assert_eq!(rack_of_last_track(&app), std::slice::from_ref(&synth));

        install_plugins(&mut app);
        open_rack_card(&mut app);
        for choice in [InstrumentChoice::Stock(1), wobble()] {
            dialog(&mut app, DialogMessage::PickToggled(choice));
        }
        drop(app.view());
        dialog(&mut app, DialogMessage::CreateTrack);

        let drums = ("Drum Kit".to_owned(), part("2"));
        let wobble = ("Wobble".to_owned(), part("3"));
        assert_eq!(rack_of_last_track(&app), [synth, drums, wobble]);
        let track = *state(&app).tracks_in_order().last().unwrap();
        assert_eq!(
            app.instrument_pick(track).part,
            daw_model::PartNumber::FIRST
        );
    }

    #[test]
    fn undo_removes_the_whole_rack_track() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let before = state(&app).clone();
        open_rack_card(&mut app);
        dialog(
            &mut app,
            DialogMessage::PickToggled(InstrumentChoice::Stock(1)),
        );
        dialog(&mut app, DialogMessage::CreateTrack);

        send(&mut app, Message::Undo);

        assert_eq!(state(&app).layout, before.layout);
        assert_eq!(state(&app).devices, before.devices);
        assert_eq!(state(&app).chains, before.chains);
    }

    #[test]
    fn up_and_down_stop_at_both_ends_and_enter_adds_the_highlighted_effect() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        install_plugins(&mut app);
        add_track(&mut app, "Drums");
        let track = *state(&app).tracks_in_order().last().unwrap();
        let at = daw_model::DeviceTarget::Track(track).into();
        send(&mut app, Message::Dock(DockMessage::OpenPluginBrowser(at)));
        drop(app.view());

        for by in [-1, 9] {
            send(&mut app, Message::Dock(DockMessage::PluginStep(by)));
        }
        send(&mut app, Message::Dock(DockMessage::ConfirmPlugin));

        assert!(app.view.plugin_popup.is_none());
        let added = *chain(&app, track).last().unwrap();
        assert_eq!(state(&app).devices[&added].kind.default_name(), "organ");
    }

    #[test]
    fn a_typed_track_name_outlasts_a_new_pick() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        install_plugins(&mut app);
        open_instrument_card(&mut app);
        assert_eq!(card(&app).name(), "Basic Synth");

        dialog(&mut app, DialogMessage::InstrumentPicked(wobble()));
        assert_eq!(card(&app).name(), "Wobble");
        dialog(&mut app, DialogMessage::TrackNameChanged("Lead".to_owned()));
        send(&mut app, Message::InstrumentStep(-1));

        assert_eq!(card(&app).name(), "Lead");
        assert_ne!(card(&app).instrument, wobble());
    }

    #[test]
    fn searching_the_card_moves_the_pick_and_no_match_blocks_the_track() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        install_plugins(&mut app);
        open_instrument_card(&mut app);

        dialog(&mut app, DialogMessage::InstrumentSearch("wob".to_owned()));
        assert_eq!(card(&app).instrument, wobble());
        dialog(&mut app, DialogMessage::InstrumentSearch("zzz".to_owned()));
        drop(app.view());
        dialog(&mut app, DialogMessage::CreateTrack);

        assert!(app.dialog.is_some());
        app.scanning = true;
        dialog(&mut app, DialogMessage::RescanPlugins);
        send(&mut app, Message::PluginsScanned(Err("stopped".to_owned())));
        assert!(app.dialog.is_some());
    }

    #[test]
    fn the_picker_swaps_to_a_plugin_in_one_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        install_plugins(&mut app);
        let keys = add_instrument(&mut app);
        let before = state(&app).clone();
        open_picker(&mut app, keys);

        send(
            &mut app,
            Message::Dock(DockMessage::SearchGenerators("wob".to_owned())),
        );
        drop(app.view());
        send(&mut app, Message::Dock(DockMessage::ConfirmGenerator));

        assert_eq!(generator_name(&app, keys), "Wobble");
        assert_eq!(app.view.generator_picker, None);
        open_picker(&mut app, keys);
        assert_eq!(picker_choice(&app), Some(wobble()));
        send(
            &mut app,
            Message::Dock(DockMessage::ChooseGenerator(wobble())),
        );
        send(&mut app, Message::Undo);
        assert_eq!(state(&app).devices, before.devices);
    }

    #[test]
    fn the_picker_opens_from_the_menu_on_the_devices_tab() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let keys = add_instrument(&mut app);
        send(&mut app, Message::SelectTrack(keys));
        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Mixer)));
        send(&mut app, Message::Dock(DockMessage::ToggleCollapsed));

        choose(&mut app, "Device", "Change Instrument…");

        assert_eq!(app.view.dock_tab, DockTab::Devices);
        assert!(!app.view.dock_collapsed);
        assert_eq!(picker_choice(&app), Some(InstrumentChoice::default()));
        drop(app.view());
    }

    #[test]
    fn choosing_the_generator_in_use_only_closes_the_picker() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let keys = add_instrument(&mut app);
        open_picker(&mut app, keys);
        let before = state(&app).clone();

        send(&mut app, Message::Dock(DockMessage::ConfirmGenerator));

        assert_eq!(app.view.generator_picker, None);
        assert_eq!(state(&app), &before);
    }

    #[test]
    fn the_picker_closes_on_anything_but_the_clock() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let keys = add_instrument(&mut app);
        for closing in [
            Message::CancelEdits,
            Message::Dock(DockMessage::CloseGeneratorPicker),
            Message::SelectTrack(keys),
        ] {
            open_picker(&mut app, keys);
            send(&mut app, Message::Tick);
            app.scanning = true;
            send(&mut app, Message::Dock(DockMessage::RescanPlugins));
            assert!(app.view.generator_picker.is_some());
            send(&mut app, closing);
            assert_eq!(app.view.generator_picker, None);
        }
    }

    #[test]
    fn the_arrows_stop_at_both_ends_of_the_picker() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        install_plugins(&mut app);
        let keys = add_instrument(&mut app);
        open_picker(&mut app, keys);

        send(&mut app, Message::InstrumentStep(-1));
        assert_eq!(picker_choice(&app), Some(InstrumentChoice::default()));
        send(&mut app, Message::InstrumentStep(9));
        assert_eq!(picker_choice(&app), Some(wobble()));
    }

    #[test]
    fn replacing_the_generator_selects_the_new_one() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let keys = add_instrument(&mut app);
        send(&mut app, Message::SelectTrack(keys));
        let old = chain(&app, keys)[0];
        let synth = daw_model::SynthParams {
            cutoff_hz: 500.0,
            ..Default::default()
        };

        app.replace_generator(keys, DeviceKind::Stock(StockDevice::Synth(synth.clone())));

        let new = chain(&app, keys)[0];
        assert_ne!(new, old);
        assert_eq!(app.view.selected_device, Some(new));
        assert_eq!(
            state(&app).devices[&new].kind,
            DeviceKind::Stock(StockDevice::Synth(synth))
        );
    }

    fn add_instrument(app: &mut App) -> TrackId {
        send(
            app,
            Message::Edit(EditCommand::TrackAdd {
                name: "Keys".to_owned(),
                output: Default::default(),
                kind: TrackKind::Instrument,
            }),
        );
        *state(app).tracks_in_order().last().unwrap()
    }

    #[test]
    fn a_pencil_click_on_an_instrument_track_makes_a_one_bar_midi_clip() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let keys = add_instrument(&mut app);

        send(
            &mut app,
            Message::PencilClick {
                lane: Lane::main(keys),
                tick: Tick(3_840),
            },
        );

        let placement = state(&app).placements.values().next().unwrap().clone();
        assert_eq!(
            (placement.range.start, placement.range.end),
            (Tick(3_840), Tick(7_680))
        );
        assert!(matches!(state(&app).clips[&placement.clip], Clip::Midi(_)));
        send(&mut app, Message::Undo);
        assert!(state(&app).placements.is_empty() && state(&app).clips.is_empty());
    }

    /// A one-bar MIDI clip at bar 5 of a new instrument track, drawn with the Pencil.
    fn app_with_midi_clip(dir: &TempDir) -> (App, PlacementId, ClipId) {
        let mut app = app_with_project(dir);
        let keys = add_instrument(&mut app);
        send(
            &mut app,
            Message::PencilClick {
                lane: Lane::main(keys),
                tick: Tick(15_360),
            },
        );
        let (placement, found) = state(&app).placements.iter().next().unwrap();
        let (placement, clip) = (*placement, found.clip);
        (app, placement, clip)
    }

    #[test]
    fn a_new_midi_clip_opens_the_editor_at_its_start() {
        let dir = TempDir::new().unwrap();
        let (app, placement, _) = app_with_midi_clip(&dir);

        assert_eq!(app.view.dock_tab, DockTab::Editor);
        assert_eq!(app.view.piano_roll.shown, Some((placement, 15_360)));
        assert_eq!(app.view.piano_roll.viewport.scroll_x_ticks, 15_360.0);
        drop(crate::dock::view(&app));
    }

    #[test]
    fn moving_the_clip_keeps_its_notes_in_view() {
        let dir = TempDir::new().unwrap();
        let (mut app, placement, _) = app_with_midi_clip(&dir);
        let track = state(&app).placements[&placement].track;
        send(
            &mut app,
            Message::PianoRoll(PianoRollMessage::Scrolled {
                dx_px: 96.0,
                dy_px: 0.0,
            }),
        );
        let scrolled = app.view.piano_roll.viewport.scroll_x_ticks;

        send(
            &mut app,
            Message::MovePlacement {
                placement,
                start: Tick(19_200),
                lane: Lane::main(track),
            },
        );
        send(&mut app, Message::EndGesture);

        assert_eq!(
            app.view.piano_roll.viewport.scroll_x_ticks,
            scrolled + 3_840.0
        );
    }

    #[test]
    fn a_selected_note_is_forgotten_when_it_goes() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = app_with_midi_clip(&dir);
        send(
            &mut app,
            Message::Edit(EditCommand::MidiNoteAdd {
                part: daw_model::PartNumber::FIRST,
                clip,
                start: Tick(0),
                length: Tick(960),
                pitch: 84,
                velocity: 100,
                channel: 0,
            }),
        );
        let midi = state(&app).clips[&clip].as_midi().unwrap();
        let note = *midi
            .part(daw_model::PartNumber::FIRST)
            .notes
            .keys()
            .next()
            .unwrap();
        app.view.piano_roll.selected.insert(note);

        send(&mut app, Message::Undo);

        assert!(app.view.piano_roll.selected.is_empty());
    }

    #[test]
    fn the_piano_roll_builds_with_a_cut_clip_and_without_a_clip() {
        let dir = TempDir::new().unwrap();
        let (mut app, placement, _) = app_with_midi_clip(&dir);
        send(
            &mut app,
            Message::SplitPlacements {
                placements: vec![placement],
                at: Tick(16_320),
            },
        );
        let second = *state(&app).placements.keys().next_back().unwrap();
        send(&mut app, Message::SelectPlacement(Some(second)));
        // The second half starts one beat into the clip, so project and clip time still agree.
        assert_eq!(app.view.piano_roll.shown, Some((second, 15_360)));
        drop(crate::dock::view(&app));

        send(&mut app, Message::SelectPlacement(None));
        assert_eq!(app.view.piano_roll.shown, None);
        drop(crate::dock::view(&app));
    }

    #[test]
    fn a_drag_onto_the_other_kind_of_track_leaves_the_clip_where_it_was() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        let keys = add_instrument(&mut app);
        let (id, before) = state(&app).placements.iter().next().unwrap();
        let (id, before) = (*id, before.clone());

        send(
            &mut app,
            Message::MovePlacement {
                placement: id,
                start: Tick(1_920),
                lane: Lane::main(keys),
            },
        );

        assert_eq!(state(&app).placements[&id], before);
        assert!(app.gesture.is_none());
    }

    fn tracks_of(app: &App) -> Vec<(String, TrackKind)> {
        let state = state(app);
        state
            .tracks_in_order()
            .iter()
            .map(|id| (state.tracks[id].name.clone(), state.tracks[id].kind))
            .collect()
    }

    fn write_midi_file(dir: &TempDir, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join("riff.mid");
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// One middle C, a quarter note long.
    const ONE_NOTE_MIDI: &[u8] = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0\
        MTrk\0\0\0\x0d\0\x90\x3c\x64\x83\x60\x80\x3c\0\0\xff\x2f\0";

    #[test]
    fn an_instrument_track_arrives_with_a_synth_as_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);

        send(&mut app, Message::AddTrack(TrackKind::Instrument));

        assert_eq!(
            tracks_of(&app),
            [("Instrument 1".to_owned(), TrackKind::Instrument)]
        );
        assert_eq!(state(&app).devices.len(), 1);
        send(&mut app, Message::Undo);
        assert!(state(&app).tracks.is_empty() && state(&app).devices.is_empty());
    }

    #[test]
    fn the_add_track_card_names_the_track_after_its_instrument_until_typed_over() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        send(&mut app, Message::ShowAddTrack);
        send(
            &mut app,
            Message::Dialog(DialogMessage::TrackKindPicked(TrackKind::Instrument)),
        );
        send(&mut app, Message::Dialog(DialogMessage::Confirm));
        send(&mut app, Message::ShowAddTrack);
        send(
            &mut app,
            Message::Dialog(DialogMessage::TrackNameChanged("Vox".to_owned())),
        );
        send(&mut app, Message::Dialog(DialogMessage::Confirm));

        assert_eq!(
            tracks_of(&app),
            [
                ("Basic Synth".to_owned(), TrackKind::Instrument),
                ("Vox".to_owned(), TrackKind::Audio),
            ]
        );
        assert!(app.dialog.is_none());
    }

    #[test]
    fn audio_imported_onto_an_instrument_track_asks_for_an_audio_track() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        send(&mut app, Message::AddTrack(TrackKind::Instrument));
        let before = state(&app).clone();

        drop(import_tone(&mut app));

        assert!(matches!(app.dialog, Some(Dialog::AudioTrackNeeded { .. })));
        send(&mut app, Message::Dialog(DialogMessage::CloseCard));
        assert_eq!(*state(&app), before);

        drop(import_tone(&mut app));
        send(&mut app, Message::Dialog(DialogMessage::Confirm));
        let audio = *state(&app).tracks_in_order().last().unwrap();
        assert_eq!(state(&app).tracks[&audio].kind, TrackKind::Audio);
        assert_eq!(state(&app).placements.values().next().unwrap().track, audio);
        send(&mut app, Message::Undo);
        assert_eq!(state(&app).layout, before.layout);
        assert!(state(&app).placements.is_empty() && state(&app).assets.is_empty());
    }

    #[test]
    fn a_midi_file_lands_on_the_selected_instrument_track_or_a_new_one() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "Drums");
        let drums = first_track(&app);
        send(&mut app, Message::SelectTrack(drums));
        let file = write_midi_file(&dir, ONE_NOTE_MIDI);

        send(&mut app, Message::ImportMidiPicked(Some(file.clone())));
        send(&mut app, Message::ImportMidiPicked(Some(file)));

        assert_eq!(state(&app).tracks.len(), 2);
        let keys = state(&app).tracks_in_order()[1];
        assert_eq!(state(&app).tracks[&keys].kind, TrackKind::Instrument);
        assert_eq!(state(&app).placements.len(), 2);
        assert!(
            state(&app)
                .placements
                .values()
                .all(|found| found.track == keys)
        );
    }

    #[test]
    fn a_midi_file_that_cannot_be_read_adds_no_track() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let file = write_midi_file(&dir, b"not midi");

        send(&mut app, Message::ImportMidiPicked(Some(file)));

        assert!(state(&app).tracks.is_empty());
        assert!(!app.session.as_ref().unwrap().can_undo());
    }

    #[test]
    fn the_quick_menu_closes_on_the_next_action_but_not_when_the_pointer_moves() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        send(
            &mut app,
            Message::HeaderPointer(iced::Point::new(30.0, 90.0)),
        );
        send(&mut app, Message::OpenQuickMenu);
        send(
            &mut app,
            Message::HeaderPointer(iced::Point::new(40.0, 99.0)),
        );

        assert_eq!(app.view.quick_menu, Some(iced::Point::new(30.0, 90.0)));
        send(&mut app, Message::CancelEdits);
        assert_eq!(app.view.quick_menu, None);
    }

    #[test]
    fn every_menu_shortcut_label_is_a_key_that_works() {
        let dir = TempDir::new().unwrap();
        let app = app_with_project(&dir);
        let shown: Vec<String> = menus::build(&app)
            .iter()
            .flat_map(|menu| menu.entries.iter())
            .filter_map(|entry| match entry {
                Entry::Item(item) => item.shortcut.clone(),
                _ => None,
            })
            .collect();

        for (command, chord) in KEYED_COMMANDS {
            let message = press_chord(chord).expect("the key maps to a message");
            assert_eq!(
                format!("{message:?}"),
                format!("{:?}", command.message()),
                "{command:?}"
            );
            // A command with a second key is labelled with its first.
            let (_, first) = KEYED_COMMANDS
                .iter()
                .find(|(other, _)| *other == command)
                .unwrap();
            assert!(
                shown.contains(&first.label()),
                "{command:?} is labelled {}",
                first.label()
            );
        }
        assert!(matches!(
            press(Key::Character("y".into()), Modifiers::CTRL),
            Some(Message::Redo)
        ));
    }

    #[test]
    fn shortcut_labels_read_naturally() {
        let labels: Vec<String> = KEYED_COMMANDS
            .iter()
            .map(|(_, chord)| chord.label())
            .collect();
        for expected in ["Ctrl+N", "Ctrl+Shift+Z", "Delete", "M", "Space", "Enter"] {
            assert!(labels.iter().any(|label| label == expected), "{expected}");
        }
    }

    #[test]
    fn enter_presses_the_primary_button_of_a_card_once_per_press() {
        let enter = Key::Named(Named::Enter);
        let none = Modifiers::empty();
        assert!(matches!(
            dialog_shortcut(&enter, none, false),
            Some(Message::Dialog(DialogMessage::Confirm))
        ));
        assert!(dialog_shortcut(&enter, none, true).is_none());

        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "Drums");
        send(
            &mut app,
            Message::Dialog(DialogMessage::Picked(Some(dir.path().join("other.arc")))),
        );
        assert!(matches!(app.dialog, Some(Dialog::Unsaved(_))));
        // The Unsaved card's Enter is Save.
        send(&mut app, Message::Dialog(DialogMessage::Confirm));
        assert!(!matches!(app.dialog, Some(Dialog::Unsaved(_))));
        assert_eq!(
            read_project(&dir.path().join("p.arc"))
                .unwrap()
                .tracks
                .len(),
            1
        );
    }

    #[test]
    fn only_one_file_picker_is_open_at_a_time() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        assert!(app.update(Message::ImportAudio).units() > 0);
        assert!(app.file_dialog_open);
        assert_eq!(app.update(Message::ImportAudio).units(), 0);

        send(
            &mut app,
            Message::FileDialogClosed(Box::new(Message::ImportPicked(None))),
        );
        assert!(!app.file_dialog_open);
    }

    #[test]
    fn a_picker_answers_past_the_card_that_opened_it() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        send(&mut app, Message::ShowExport);
        send(&mut app, Message::Dialog(DialogMessage::ChooseExportFile));
        let chosen = dir.path().join("mix.wav");
        send(
            &mut app,
            Message::FileDialogClosed(Box::new(Message::Dialog(DialogMessage::ExportFilePicked(
                Some(chosen.clone()),
            )))),
        );
        assert!(!app.file_dialog_open);
        assert!(matches!(&app.dialog, Some(Dialog::Export(form)) if form.file == chosen));
    }

    #[test]
    fn keys_nobody_owns_do_nothing() {
        let none = Modifiers::empty();
        assert!(shortcut(&Key::Character("q".into()), none).is_none());
        assert!(shortcut(&Key::Character("m".into()), Modifiers::SHIFT).is_none());
        assert!(shortcut(&Key::Character("m".into()), Modifiers::ALT).is_none());
        assert!(shortcut(&Key::Character("ab".into()), none).is_none());
    }

    fn telemetry_at(tick: Tick, looping: bool) -> daw_model::Telemetry {
        daw_model::Telemetry {
            groups: Default::default(),
            transport: daw_model::TransportTelemetry {
                playing: false,
                looping,
                position_tick: tick,
                position_samples: 0,
                length_samples: 0,
            },
            health: daw_model::HealthTelemetry {
                xrun_count: 0,
                cpu_load_pct: 0.0,
                output_rate_hz: 48_000,
                buffer_frames: None,
            },
            tracks: Default::default(),
            chains: Default::default(),
            master: daw_model::MeterLevel::default(),
            devices: Default::default(),
            spectra: Default::default(),
            plugins: Default::default(),
            plugin_texts: Default::default(),
            input: None,
        }
    }

    #[test]
    fn a_seek_moves_the_drawn_playhead_without_waiting_for_the_next_tick() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        app.telemetry = Some(telemetry_at(Tick(0), false));

        send(&mut app, Message::Seek(Tick(1920)));
        assert_eq!(app.playhead(), Tick(1920));
        send(&mut app, Message::Transport(Transport::GoToStart));
        assert_eq!(app.playhead(), Tick(0));
    }

    #[test]
    fn a_double_click_on_the_ruler_clears_the_loop_range() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let range = TickRange {
            start: Tick(3840),
            end: Tick(7680),
        };
        send(&mut app, Message::SetLoopRange(range));

        send(&mut app, Message::ClearLoop);
        assert_eq!(app.view.loop_range, None);
        send(&mut app, Message::Transport(Transport::ToggleCycle));
        assert_eq!(
            app.view.loop_range,
            Some(TickRange {
                start: Tick(0),
                end: Tick(4 * 3840)
            }),
            "the next cycle starts from the default bars"
        );
    }

    fn set_send(
        track: TrackId,
        to_bus: TrackId,
        gain_db: f32,
        pre_fader: bool,
        dragging: bool,
    ) -> Message {
        let command = EditCommand::RoutingSetSend {
            from: daw_model::MixerChannel::Track(track),
            to_bus,
            gain_db: Some(gain_db),
            pre_fader: Some(pre_fader),
        };
        if dragging {
            Message::DragEdit("Change send".to_owned(), command)
        } else {
            Message::Edit(command)
        }
    }

    fn add_send(app: &mut App, from_track: TrackId, to_bus: TrackId) {
        send(
            app,
            Message::Edit(EditCommand::RoutingAddSend {
                from: daw_model::MixerChannel::Track(from_track),
                to_bus,
                gain_db: 0.0,
                pre_fader: false,
            }),
        );
    }

    #[test]
    fn a_send_gain_drag_is_one_undo_step_and_keeps_the_pre_fader_flag() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (a, b, _) = three_tracks(&mut app);
        send(
            &mut app,
            Message::Edit(EditCommand::RoutingAddSend {
                from: daw_model::MixerChannel::Track(a),
                to_bus: b,
                gain_db: 0.0,
                pre_fader: true,
            }),
        );

        for gain in [-3.0, -6.0] {
            send(&mut app, set_send(a, b, gain, true, true));
        }
        send(&mut app, Message::EndGesture);

        let sends = &state(&app).routing.sends;
        assert_eq!(
            (sends.len(), sends[0].gain_db, sends[0].pre_fader),
            (1, -6.0, true)
        );
        assert!(saves_the_current_state(&mut app));
        send(&mut app, Message::Undo);
        assert_eq!(state(&app).routing.sends[0].gain_db, 0.0);
        assert_eq!(state(&app).routing.sends.len(), 1);

        // The mixer's send knob leaves the flag out of its command.
        for gain_db in [-3.0, -12.0] {
            let command = EditCommand::RoutingSetSend {
                from: daw_model::MixerChannel::Track(a),
                to_bus: b,
                gain_db: Some(gain_db),
                pre_fader: None,
            };
            send(
                &mut app,
                Message::DragEdit("Change send".to_owned(), command),
            );
        }
        send(&mut app, Message::EndGesture);
        let sends = &state(&app).routing.sends;
        assert_eq!((sends[0].gain_db, sends[0].pre_fader), (-12.0, true));
        send(&mut app, Message::Undo);
        assert_eq!(state(&app).routing.sends[0].gain_db, 0.0);
    }

    #[test]
    fn toggling_pre_fader_is_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (a, b, _) = three_tracks(&mut app);
        add_send(&mut app, a, b);

        send(&mut app, set_send(a, b, 0.0, true, false));
        assert!(state(&app).routing.sends[0].pre_fader);
        assert!(app.gesture.is_none());
        assert!(saves_the_current_state(&mut app));
        send(&mut app, Message::Undo);
        assert!(!state(&app).routing.sends[0].pre_fader);
        assert_eq!(state(&app).routing.sends.len(), 1);
    }

    #[test]
    fn the_inspector_picks_change_the_output_and_the_placement_track() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        let first = first_track(&app);
        add_track(&mut app, "Other");
        let other = state(&app).tracks_in_order()[1];
        let placement = *state(&app).placements.keys().next().unwrap();
        let start = state(&app).placements[&placement].range.start;

        send(
            &mut app,
            Message::Edit(EditCommand::TrackSetOutput {
                track: first,
                output: daw_model::OutputTarget::Bus(other),
            }),
        );
        assert_eq!(
            state(&app).tracks[&first].output,
            daw_model::OutputTarget::Bus(other)
        );
        send(
            &mut app,
            Message::Edit(EditCommand::PlacementMove {
                placement,
                start,
                track: Some(other),
                sub_track: None,
            }),
        );
        assert_eq!(state(&app).placements[&placement].track, other);
        assert_eq!(state(&app).placements[&placement].range.start, start);
        assert!(saves_the_current_state(&mut app));
    }

    #[test]
    fn remove_clip_is_blocked_while_another_placement_uses_the_clip() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        let first = *state(&app).placements.keys().next().unwrap();
        let clip = state(&app).placements[&first].clip;
        assert_eq!(
            crate::inspector::other_placements_of_clip(state(&app), clip, first),
            0
        );

        send(&mut app, Message::PlaceOnSelectedTrack);
        assert_eq!(state(&app).placements.len(), 2);
        assert_eq!(
            crate::inspector::other_placements_of_clip(state(&app), clip, first),
            1
        );
    }

    #[test]
    fn the_dock_and_inspector_build_for_every_kind_of_selection() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(crate::dock::view(&app));
        drop(import_tone(&mut app));
        let a = first_track(&app);
        add_track(&mut app, "Bus");
        let bus = state(&app).tracks_in_order()[1];
        add_send(&mut app, a, bus);
        // A placement, then its track, then nothing.
        drop(crate::inspector::view(&app));
        send(&mut app, Message::SelectPlacement(None));
        drop(crate::inspector::view(&app));
        app.view.selected_track = None;
        drop(crate::inspector::view(&app));

        send(&mut app, Message::SelectTrack(a));
        choose(&mut app, "Device", "Add Gain");
        choose(&mut app, "Device", "Add Parametric EQ");
        drop(crate::dock::view(&app));
        drop(crate::inspector::view(&app));
        choose_sub(&mut app, "Device", "Add to Master", "Gain");
        drop(crate::dock::view(&app));

        // No, few and many effects.
        let keys = add_instrument(&mut app);
        for effects in [0, 5, 20] {
            while chain(&app, keys).len() <= effects {
                send(&mut app, Message::SelectTrack(keys));
                choose(&mut app, "Device", "Add Gain");
            }
            send(&mut app, Message::SelectTrack(keys));
            drop(crate::inspector::view(&app));
        }
    }

    #[test]
    fn pressing_a_tracks_empty_space_selects_that_track() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        add_track(&mut app, "Bus");
        let bus = state(&app).tracks_in_order()[1];
        send(&mut app, Message::SelectEmptyTrackSpace(Lane::main(bus)));
        assert_eq!(app.view.selected_track, Some(bus));
        assert_eq!(app.view.selected_placement, None);
    }

    #[test]
    fn clicking_a_track_header_clears_the_placement_selection() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        let track = first_track(&app);
        assert!(app.view.selected_placement.is_some());

        send(&mut app, Message::ReorderStart(RowKind::Track(track)));
        assert_eq!(app.view.selected_track, Some(track));
        assert!(app.view.selected_placement.is_none());
    }

    fn dock_chain(app: &App, track: TrackId) -> Vec<DeviceId> {
        state(app).tracks[&track].device_chain.clone()
    }

    #[test]
    fn add_gain_inserts_on_the_selected_track_and_selects_it() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        choose(&mut app, "Device", "Add Gain");
        let chain = dock_chain(&app, track);
        assert_eq!(chain.len(), 1);
        assert_eq!(app.view.selected_device, Some(chain[0]));
        assert_eq!(app.view.dock_target, Some(DeviceTarget::Track(track)));
        send(&mut app, Message::Undo);
        assert!(app.view.selected_device.is_none());
    }

    #[test]
    fn add_to_master_shows_the_master_chain() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        choose_sub(&mut app, "Device", "Add to Master", "Parametric EQ");
        assert_eq!(state(&app).master.device_chain.len(), 1);
        assert_eq!(app.view.dock_target, Some(DeviceTarget::Master));
        assert!(app.view.selected_device.is_some());
    }

    #[test]
    fn the_b_key_bypasses_the_selected_device() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        choose(&mut app, "Device", "Add Gain");
        let device = app.view.selected_device.unwrap();
        let message = shortcut(&Key::Character("b".into()), Modifiers::empty()).unwrap();
        send(&mut app, message);
        assert!(state(&app).devices[&device].bypassed);
    }

    #[test]
    fn move_earlier_and_later_follow_the_chain_ends() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        choose(&mut app, "Device", "Add Gain");
        choose(&mut app, "Device", "Add Parametric EQ");
        let chain = dock_chain(&app, track);
        assert!(!is_enabled(&app, "Device", "Move Later"));
        choose(&mut app, "Device", "Move Earlier");
        assert_eq!(dock_chain(&app, track), [chain[1], chain[0]]);
        assert!(!is_enabled(&app, "Device", "Move Earlier"));
    }

    #[test]
    fn delete_removes_only_the_selected_device() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        let track = first_track(&app);
        choose(&mut app, "Device", "Add Gain");
        send(&mut app, Message::DeleteSelection);
        assert!(dock_chain(&app, track).is_empty());
        assert!(!state(&app).placements.is_empty());
        assert!(state(&app).tracks.contains_key(&track));
    }

    #[test]
    fn selecting_a_track_lets_go_of_the_device() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        three_tracks(&mut app);
        let order = state(&app).tracks_in_order();
        send(&mut app, Message::SelectTrack(order[0]));
        choose(&mut app, "Device", "Add Gain");
        send(&mut app, Message::SelectTrack(order[1]));
        assert!(app.view.selected_device.is_none());
        assert_eq!(app.view.dock_target, Some(DeviceTarget::Track(order[1])));
    }

    #[test]
    fn dragging_the_gain_dial_is_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        choose(&mut app, "Device", "Add Gain");
        let device = app.view.selected_device.unwrap();
        for value in [1.0, 2.0, 3.0] {
            send(
                &mut app,
                Message::DragEdit(
                    "Change Gain".to_owned(),
                    EditCommand::SetDeviceParam {
                        device,
                        param: ParamId::Gain(GainParam::GainDb),
                        value,
                    },
                ),
            );
        }
        send(&mut app, Message::EndGesture);
        send(&mut app, Message::Undo);
        assert!(state(&app).devices.contains_key(&device));
    }

    fn wheel_gain(app: &mut App, device: DeviceId, value: f64) {
        send(
            app,
            Message::WheelEdit(
                "Change Gain".to_owned(),
                EditCommand::SetDeviceParam {
                    device,
                    param: ParamId::Gain(GainParam::GainDb),
                    value,
                },
            ),
        );
    }

    fn app_with_gain_device(dir: &TempDir) -> (App, DeviceId) {
        let mut app = app_with_project(dir);
        add_track(&mut app, "A");
        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        choose(&mut app, "Device", "Add Gain");
        let device = app.view.selected_device.unwrap();
        (app, device)
    }

    fn gain_db(app: &App, device: DeviceId) -> f32 {
        let DeviceKind::Stock(StockDevice::Gain(gain)) = &state(app).devices[&device].kind else {
            panic!("a gain device");
        };
        gain.gain_db
    }

    #[test]
    fn wheel_notches_in_a_burst_are_one_undo_step_that_ends_when_the_wheel_rests() {
        let dir = TempDir::new().unwrap();
        let (mut app, device) = app_with_gain_device(&dir);

        for value in [1.0, 2.0, 3.0] {
            wheel_gain(&mut app, device, value);
        }
        assert!(app.gesture.is_some(), "the burst is still open");

        send(&mut app, Message::Tick);
        assert!(
            app.gesture.is_some(),
            "a tick right after a notch leaves it open"
        );

        app.wheel_gesture_last = Some(Instant::now() - Duration::from_secs(1));
        send(&mut app, Message::Tick);
        assert!(app.gesture.is_none(), "a resting wheel closes it");

        assert_eq!(gain_db(&app, device), 3.0);
        send(&mut app, Message::Undo);
        assert_eq!(
            gain_db(&app, device),
            0.0,
            "all three notches undo together"
        );
    }

    #[test]
    fn an_unrelated_edit_does_not_join_a_wheel_gesture() {
        let dir = TempDir::new().unwrap();
        let (mut app, device) = app_with_gain_device(&dir);

        wheel_gain(&mut app, device, 3.0);
        rename(&mut app, "B");
        assert!(app.gesture.is_none());

        send(&mut app, Message::Undo);
        assert_eq!(track_names(&app), ["A"], "the rename is its own step");
        assert_eq!(gain_db(&app, device), 3.0, "the wheel edit is still there");
        send(&mut app, Message::Undo);
        assert_eq!(gain_db(&app, device), 0.0);
    }

    #[test]
    fn a_wheel_notch_during_a_drag_leaves_the_drag_to_end_itself() {
        let dir = TempDir::new().unwrap();
        let (mut app, device) = app_with_gain_device(&dir);
        app.begin_gesture("Drag".to_owned());

        wheel_gain(&mut app, device, 3.0);
        assert!(app.wheel_gesture_last.is_none());
        send(&mut app, Message::Tick);
        assert!(app.gesture.is_some(), "the drag is still open");
    }

    #[test]
    fn the_chevron_collapses_the_dock_and_only_choosing_a_tab_opens_it_again() {
        let dir = TempDir::new().unwrap();
        let (mut app, _) = app_with_gain_device(&dir);
        assert!(!app.view.dock_collapsed);

        send(&mut app, Message::Dock(DockMessage::ToggleCollapsed));
        assert!(app.view.dock_collapsed);

        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        assert!(
            app.view.dock_collapsed,
            "selecting a track leaves it hidden"
        );

        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Mixer)));
        assert!(!app.view.dock_collapsed);

        send(&mut app, Message::Dock(DockMessage::ToggleCollapsed));
        send(&mut app, Message::Dock(DockMessage::ToggleCollapsed));
        assert!(!app.view.dock_collapsed, "the chevron toggles");
    }

    fn device_name(app: &App, device: DeviceId) -> String {
        state(app).devices[&device].name.clone()
    }

    #[test]
    fn renaming_a_device_is_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let (mut app, device) = app_with_gain_device(&dir);
        assert_eq!(device_name(&app, device), "Gain");

        send(&mut app, Message::Dock(DockMessage::RenameStart(device)));
        assert_eq!(
            app.view.renaming_device,
            Some((device, "Gain".to_owned())),
            "the field starts with the current name"
        );
        send(
            &mut app,
            Message::Dock(DockMessage::RenameChanged("  Vocal trim ".to_owned())),
        );
        send(&mut app, Message::Dock(DockMessage::RenameCommit));

        assert!(app.view.renaming_device.is_none());
        assert_eq!(device_name(&app, device), "Vocal trim");
        send(&mut app, Message::Undo);
        assert_eq!(device_name(&app, device), "Gain");
    }

    #[test]
    fn an_empty_device_name_keeps_the_field_open_and_escape_cancels_it() {
        let dir = TempDir::new().unwrap();
        let (mut app, device) = app_with_gain_device(&dir);

        send(&mut app, Message::Dock(DockMessage::RenameStart(device)));
        send(
            &mut app,
            Message::Dock(DockMessage::RenameChanged("   ".to_owned())),
        );
        send(&mut app, Message::Dock(DockMessage::RenameCommit));
        assert!(app.view.renaming_device.is_some());
        assert_eq!(app.status.as_deref(), Some("A device needs a name."));
        assert_eq!(device_name(&app, device), "Gain");

        send(&mut app, Message::CancelEdits);
        assert!(app.view.renaming_device.is_none());
    }

    #[test]
    fn committing_an_unchanged_device_name_is_not_an_edit() {
        let dir = TempDir::new().unwrap();
        let (mut app, device) = app_with_gain_device(&dir);

        send(&mut app, Message::Dock(DockMessage::RenameStart(device)));
        send(&mut app, Message::Dock(DockMessage::RenameCommit));
        send(&mut app, Message::Undo);

        assert!(
            !state(&app).devices.contains_key(&device),
            "the undo removed the device, so the rename added no step"
        );
    }

    #[test]
    fn dragging_an_eq_node_is_one_undo_step_that_sets_frequency_and_gain() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        choose(&mut app, "Device", "Add Parametric EQ");
        let device = app.view.selected_device.unwrap();
        for (freq_hz, gain_db) in [(500.0, 2.0), (800.0, 4.0), (1_200.0, 6.0)] {
            send(
                &mut app,
                Message::Dock(DockMessage::MoveBand {
                    device,
                    band: 1,
                    freq_hz,
                    gain_db: Some(gain_db),
                }),
            );
        }
        send(&mut app, Message::EndGesture);
        let DeviceKind::Stock(StockDevice::ParametricEq(moved)) =
            &state(&app).devices[&device].kind
        else {
            panic!("an EQ");
        };
        assert_eq!(moved.bands[1].freq_hz, 1_200.0);
        assert_eq!(moved.bands[1].gain_db, 6.0);
        send(&mut app, Message::Undo);
        let DeviceKind::Stock(StockDevice::ParametricEq(restored)) =
            &state(&app).devices[&device].kind
        else {
            panic!("an EQ");
        };
        assert_ne!(restored.bands[1].freq_hz, 1_200.0);
    }

    #[test]
    fn dragging_a_device_card_past_its_neighbour_is_one_move_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        choose(&mut app, "Device", "Add Gain");
        choose(&mut app, "Device", "Add Gain");
        let chain = dock_chain(&app, track);
        send(&mut app, Message::Dock(DockMessage::ReorderStart(chain[0])));
        // The pointer's place in the window, which the library pushes the dock along.
        let x = app.browser_width() + 450.0;
        send(&mut app, Message::Dock(DockMessage::ReorderMove(x)));
        send(&mut app, Message::Dock(DockMessage::ReorderEnd));
        assert_eq!(dock_chain(&app, track), [chain[1], chain[0]]);
        assert!(app.view.device_drag.is_none() && app.gesture.is_none());
    }

    #[test]
    fn an_effect_dropped_on_the_generator_stays_right_after_it() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let keys = add_instrument(&mut app);
        send(&mut app, Message::SelectTrack(keys));
        choose(&mut app, "Device", "Add Gain");
        choose(&mut app, "Device", "Add Gain");
        let before = chain(&app, keys);

        send(
            &mut app,
            Message::Dock(DockMessage::ReorderStart(before[2])),
        );
        send(&mut app, Message::Dock(DockMessage::ReorderMove(900.0)));
        send(&mut app, Message::Dock(DockMessage::ReorderMove(20.0)));
        assert_eq!(chain(&app, keys), before, "nothing moves until release");
        send(&mut app, Message::Dock(DockMessage::ReorderEnd));

        assert_eq!(chain(&app, keys), [before[0], before[2], before[1]]);
        send(&mut app, Message::Undo);
        assert_eq!(chain(&app, keys), before);
    }

    #[test]
    fn escape_drops_a_dragged_card() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let keys = add_instrument(&mut app);
        send(&mut app, Message::SelectTrack(keys));
        choose(&mut app, "Device", "Add Gain");
        let before = chain(&app, keys);

        send(
            &mut app,
            Message::Dock(DockMessage::ReorderStart(before[1])),
        );
        send(&mut app, Message::CancelEdits);

        assert!(app.view.device_drag.is_none());
    }

    #[test]
    fn selecting_a_device_scrolls_the_row_to_show_it() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let keys = add_instrument(&mut app);
        send(&mut app, Message::SelectTrack(keys));
        send(
            &mut app,
            Message::WindowResized(iced::Size::new(800.0, 600.0)),
        );

        choose(&mut app, "Device", "Add Gain");
        choose(&mut app, "Device", "Add Gain");
        assert!(app.view.row_scroll > 0.0, "the new card is off the right");

        let generator = chain(&app, keys)[0];
        send(
            &mut app,
            Message::Dock(DockMessage::SelectDevice(generator)),
        );
        assert_eq!(app.view.row_scroll, 0.0);
    }

    fn resize_window(app: &mut App, height: f32) {
        send(
            app,
            Message::WindowResized(iced::Size::new(1_440.0, height)),
        );
    }

    /// Drags the dock's edge from the pointer's `from` to `to`, in window coordinates.
    fn drag_dock_edge(app: &mut App, from: f32, to: f32) {
        send(app, Message::Dock(DockMessage::ResizeStart));
        send(app, Message::Dock(DockMessage::ResizeTo(from)));
        send(app, Message::Dock(DockMessage::ResizeTo(to)));
        send(app, Message::Dock(DockMessage::ResizeEnd));
    }

    #[test]
    fn dragging_the_dock_edge_stops_at_both_limits() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        resize_window(&mut app, 900.0);

        drag_dock_edge(&mut app, 500.0, 450.0);
        assert_eq!(
            app.dock_height(),
            layout::DEFAULT_DOCK_HEIGHT + 50.0,
            "the first move sets the anchor"
        );
        drag_dock_edge(&mut app, 500.0, -1_000.0);
        assert_eq!(app.dock_height(), layout::max_dock_height(900.0));
        drag_dock_edge(&mut app, 500.0, 5_000.0);
        assert_eq!(app.dock_height(), layout::MIN_DOCK_HEIGHT);
    }

    #[test]
    fn a_smaller_window_clamps_the_dock_without_forgetting_its_height() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        resize_window(&mut app, 900.0);
        drag_dock_edge(&mut app, 500.0, 160.0);

        resize_window(&mut app, 800.0);
        assert_eq!(app.dock_height(), layout::max_dock_height(800.0));
        resize_window(&mut app, 900.0);
        assert_eq!(app.dock_height(), layout::DEFAULT_DOCK_HEIGHT + 340.0);

        send(&mut app, Message::Dock(DockMessage::ToggleCollapsed));
        send(&mut app, Message::Dock(DockMessage::ToggleCollapsed));
        assert_eq!(app.dock_height(), layout::DEFAULT_DOCK_HEIGHT + 340.0);
        send(&mut app, Message::Dock(DockMessage::ResizeReset));
        assert_eq!(app.dock_height(), layout::DEFAULT_DOCK_HEIGHT);
    }

    #[test]
    fn a_press_after_a_lost_release_starts_from_the_height_then() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        resize_window(&mut app, 900.0);
        send(&mut app, Message::Dock(DockMessage::ResizeStart));
        send(&mut app, Message::Dock(DockMessage::ResizeTo(500.0)));
        send(&mut app, Message::Dock(DockMessage::ResizeTo(400.0)));

        drag_dock_edge(&mut app, 700.0, 690.0);

        assert_eq!(app.dock_height(), layout::DEFAULT_DOCK_HEIGHT + 110.0);
    }

    #[test]
    fn the_library_keeps_the_arrows_until_something_else_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with_project(&dir);
        let library = tempfile::tempdir().unwrap();
        app.browser
            .set_library(crate::browser::test_library(library.path()));
        let browse = |app: &mut App, message| send(app, Message::Browser(message));

        // Down from the kick folder lands on the first sound, which is loaded.
        browse(&mut app, BrowserMessage::Folder("Rusty/Kicks".to_owned()));
        browse(&mut app, BrowserMessage::Expand(true));
        browse(&mut app, BrowserMessage::Step(1));
        assert!(app.browser.focused);
        assert_eq!(
            crate::browser::loaded_name(&app.browser),
            Some("Kick (hard)")
        );

        // Left closes the folder around the sound.
        browse(&mut app, BrowserMessage::Expand(false));
        browse(&mut app, BrowserMessage::Step(1));
        assert_eq!(
            app.browser.cursor,
            Some(crate::browser::Cursor::Folder("Rusty/Snares".to_owned()))
        );

        send(&mut app, Message::Tick);
        assert!(app.browser.focused);
        send(&mut app, Message::SetTool(Tool::Pencil));
        assert!(!app.browser.focused);

        browse(&mut app, BrowserMessage::Search("kick".to_owned()));
        send(&mut app, Message::CancelEdits);
        assert_eq!(app.browser.search, "");

        browse(&mut app, BrowserMessage::Toggle);
        assert!(!app.browser.open);
        assert_eq!(app.browser_width(), 0.0);
    }

    #[test]
    fn opening_a_project_keeps_the_window_and_dock_sizes() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        resize_window(&mut app, 900.0);
        drag_dock_edge(&mut app, 500.0, 400.0);
        let file = dir.path().join("p.arc");

        app.open(&file);

        assert_eq!(app.view.window_size.height, 900.0);
        assert_eq!(app.dock_height(), layout::DEFAULT_DOCK_HEIGHT + 100.0);
    }

    #[test]
    fn a_resized_dock_is_saved_to_the_view_preferences() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let file = dir.path().join("view.json");
        app.view_prefs_file = Some(file.clone());
        resize_window(&mut app, 900.0);

        drag_dock_edge(&mut app, 500.0, 400.0);

        let saved = std::fs::read_to_string(file).unwrap();
        let height = (layout::DEFAULT_DOCK_HEIGHT + 100.0).to_string();
        assert!(saved.contains(&height), "{saved}");
    }

    #[test]
    fn a_growing_dock_keeps_the_selected_track_in_view() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        resize_window(&mut app, 900.0);
        for name in ["A", "B", "C", "D", "E"] {
            add_track(&mut app, name);
        }
        let last = *state(&app).tracks_in_order().last().unwrap();
        send(&mut app, Message::SelectTrack(last));

        drag_dock_edge(&mut app, 500.0, 0.0);

        // One row is left, so the fifth track is the one at the top.
        assert_eq!(
            app.view.viewport.scroll_y_px,
            4.0 * layout::TRACK_ROW_HEIGHT
        );
    }

    fn imported_clip(app: &App) -> (ClipId, PlacementId) {
        let (placement_id, placement) = state(app).placements.iter().next().unwrap();
        (placement.clip, *placement_id)
    }

    #[test]
    fn selecting_a_placement_opens_the_editor_and_selecting_a_track_goes_back() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        assert_eq!(app.view.dock_tab, DockTab::Devices);

        drop(import_tone(&mut app));
        assert_eq!(app.view.dock_tab, DockTab::Editor);

        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        assert_eq!(app.view.dock_tab, DockTab::Devices);

        let (_, placement) = imported_clip(&app);
        send(&mut app, Message::SelectPlacement(Some(placement)));
        assert_eq!(app.view.dock_tab, DockTab::Editor);
    }

    #[test]
    fn deleting_a_placement_is_one_undo_step_and_clears_its_selection() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        let (_, placement) = imported_clip(&app);
        send(&mut app, Message::SelectPlacement(Some(placement)));

        send(&mut app, Message::DeletePlacement(placement));
        assert!(state(&app).placements.is_empty());
        assert_eq!(app.view.selected_placement, None);

        send(&mut app, Message::Undo);
        assert_eq!(state(&app).placements.len(), 1);
    }

    #[test]
    fn the_mixer_tab_stays_open_when_a_track_is_selected_and_builds() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Mixer)));
        assert_eq!(app.view.dock_tab, DockTab::Mixer);
        drop(crate::dock::view(&app));

        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        assert_eq!(app.view.dock_tab, DockTab::Mixer);

        drop(import_tone(&mut app));
        assert_eq!(app.view.dock_tab, DockTab::Editor);
    }

    #[test]
    fn a_mixer_fader_drag_is_one_undo_step_for_a_track_and_the_master() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);

        for gain in [-3.0, -6.0, -9.0] {
            send(
                &mut app,
                Message::DragEdit("Track volume".to_owned(), mixer(track, Some(gain))),
            );
        }
        send(&mut app, Message::EndGesture);
        assert_eq!(state(&app).tracks[&track].gain_db, -9.0);

        for gain in [-2.0, -4.0] {
            send(
                &mut app,
                Message::DragEdit(
                    "Master volume".to_owned(),
                    EditCommand::MasterSetMixer {
                        gain_db: Some(gain),
                        mute: None,
                    },
                ),
            );
        }
        send(&mut app, Message::EndGesture);
        assert_eq!(state(&app).master.gain_db, -4.0);
        assert!(saves_the_current_state(&mut app));

        send(&mut app, Message::Undo);
        assert_eq!(state(&app).master.gain_db, 0.0);
        assert_eq!(state(&app).tracks[&track].gain_db, -9.0);
        send(&mut app, Message::Undo);
        assert_eq!(state(&app).tracks[&track].gain_db, 0.0);
        assert_eq!(
            track_names(&app),
            ["A"],
            "the undos reverted the drags only"
        );
    }

    #[test]
    fn the_master_mute_button_edit_toggles_the_master() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        send(
            &mut app,
            Message::Edit(EditCommand::MasterSetMixer {
                gain_db: None,
                mute: Some(true),
            }),
        );
        assert!(state(&app).master.mute);
    }

    #[test]
    fn an_effect_slot_click_opens_the_devices_tab_on_that_device() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        choose(&mut app, "Device", "Add Gain");
        let device = dock_chain(&app, track)[0];
        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Mixer)));
        assert!(app.view.selected_device.is_none());

        send(
            &mut app,
            Message::Dock(DockMessage::ShowDevice {
                target: daw_model::DeviceTarget::Track(track),
                device,
            }),
        );
        assert_eq!(app.view.dock_tab, DockTab::Devices);
        assert_eq!(app.view.selected_device, Some(device));
    }

    #[test]
    fn the_frame_tick_keeps_running_until_the_meters_have_fallen_to_rest() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);
        let mut telemetry = telemetry_at(Tick(0), false);
        telemetry.tracks.insert(
            track,
            daw_model::MeterLevel {
                left: 1.0,
                right: 1.0,
                rms: 0.5,
            },
        );
        app.telemetry = Some(telemetry);
        app.update_meters(0.016);
        assert!(app.needs_frames());

        app.telemetry = Some(telemetry_at(Tick(0), false));
        app.update_meters(0.016);
        assert!(app.needs_frames(), "the bar is still falling");

        for _ in 0..400 {
            app.update_meters(0.1);
        }
        assert!(!app.needs_frames());
    }

    #[test]
    fn opening_the_editor_by_hand_lets_go_of_the_device() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);
        send(&mut app, Message::SelectTrack(track));
        choose(&mut app, "Device", "Add Gain");
        let device = app.view.selected_device.unwrap();

        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Editor)));
        assert_eq!(app.view.dock_tab, DockTab::Editor);
        assert!(app.view.selected_device.is_none());
        let message = shortcut(&Key::Character("b".into()), Modifiers::empty()).unwrap();
        send(&mut app, message);
        assert!(!state(&app).devices[&device].bypassed);
        assert_eq!(dock_chain(&app, track), [device]);

        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Devices)));
        assert_eq!(app.view.dock_tab, DockTab::Devices);
    }

    #[test]
    fn trim_and_clip_gain_in_the_menu_need_a_clip_and_open_the_editor() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        assert!(!is_enabled(&app, "Clip", "Trim…"));
        assert!(!is_enabled(&app, "Clip", "Clip Gain…"));

        drop(import_tone(&mut app));
        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Devices)));
        assert!(is_enabled(&app, "Clip", "Trim…"));
        choose(&mut app, "Clip", "Trim…");
        assert_eq!(app.view.dock_tab, DockTab::Editor);

        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Devices)));
        choose(&mut app, "Clip", "Clip Gain…");
        assert_eq!(app.view.dock_tab, DockTab::Editor);
    }

    #[test]
    fn a_trim_drag_is_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        let (clip, _) = imported_clip(&app);
        let whole = audio_clip(&app, clip);

        for source_start in [1_000, 2_000, 3_000] {
            let trim = EditCommand::ClipSetTrim {
                clip,
                source_start,
                source_length: whole.source_length - source_start,
            };
            send(&mut app, Message::DragEdit("Trim clip".to_owned(), trim));
        }
        send(&mut app, Message::EndGesture);

        assert_eq!(audio_clip(&app, clip).source_start, 3_000);
        assert_eq!(
            app.session.as_ref().unwrap().undo_label(),
            Some("Trim clip")
        );
        send(&mut app, Message::Undo);
        assert_eq!(audio_clip(&app, clip), whole);
    }

    #[test]
    fn a_clip_gain_drag_is_one_undo_step_and_a_double_click_resets_it() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        let (clip, _) = imported_clip(&app);

        for gain_db in [3.0, 6.0, 9.0] {
            let gain = EditCommand::ClipSetGain { clip, gain_db };
            send(&mut app, Message::DragEdit("Clip gain".to_owned(), gain));
        }
        send(&mut app, Message::EndGesture);
        assert_eq!(audio_clip(&app, clip).gain_db, 9.0);
        assert!(saves_the_current_state(&mut app));

        // The double click: one edit of its own, undone back to the dragged value.
        let reset = EditCommand::ClipSetGain { clip, gain_db: 0.0 };
        send(&mut app, Message::Edit(reset));
        assert_eq!(audio_clip(&app, clip).gain_db, 0.0);
        send(&mut app, Message::Undo);
        assert_eq!(audio_clip(&app, clip).gain_db, 9.0);
        send(&mut app, Message::Undo);
        assert_eq!(audio_clip(&app, clip).gain_db, 0.0);
    }

    #[test]
    fn the_timeline_editor_and_inspector_build_with_every_kind_of_clip() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Editor)));
        drop(crate::dock::view(&app));
        drop(import_tone(&mut app));
        drop(crate::dock::view(&app));
        send(&mut app, Message::SelectPlacement(None));
        drop(crate::dock::view(&app));

        // An empty clip, with another tool chosen.
        assert_eq!(app.view.tool, Tool::Select);
        send(&mut app, Message::SetTool(Tool::Pencil));
        assert_eq!(app.view.tool, Tool::Pencil);
        add_track(&mut app, "A");
        let track = *state(&app).tracks_in_order().last().unwrap();
        send(
            &mut app,
            Message::PencilClick {
                lane: Lane::main(track),
                tick: Tick(0),
            },
        );
        send(&mut app, Message::SetTool(Tool::Cut));
        assert_eq!(app.view.tool, Tool::Cut);
        drop(crate::toolbar::view(&app));
        drop(crate::timeline::view(&app));
        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Editor)));
        drop(crate::dock::view(&app));
        drop(crate::inspector::view(&app));

        // A MIDI clip.
        let keys = add_instrument(&mut app);
        let session = app.session.as_mut().unwrap();
        let length = Tick(3_840);
        let applied = session.apply(EditCommand::MidiClipAdd { length }).unwrap();
        let clip = ClipId::new(applied.created.unwrap());
        let applied = session
            .apply(EditCommand::PlacementAdd {
                clip,
                track: keys,
                start: Tick(0),
                end: None,
                sub_track: None,
            })
            .unwrap();
        app.view.selected_placement = Some(PlacementId::new(applied.created.unwrap()));

        drop(crate::timeline::view(&app));
        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Editor)));
        drop(crate::dock::view(&app));
        drop(crate::inspector::view(&app));
    }
    #[test]
    fn a_pencil_click_on_an_empty_track_adds_a_one_bar_empty_clip() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        add_track(&mut app, "A");
        let track = first_track(&app);

        send(
            &mut app,
            Message::PencilClick {
                lane: Lane::main(track),
                tick: Tick(3_840),
            },
        );

        let placement = state(&app).placements.values().next().unwrap().clone();
        assert_eq!(placement.track, track);
        assert_eq!(
            (placement.range.start, placement.range.end),
            (Tick(3_840), Tick(7_680))
        );
        assert!(matches!(state(&app).clips[&placement.clip], Clip::Empty(_)));
        assert_eq!(
            app.view.selected_placement,
            state(&app).placements.keys().next().copied()
        );

        send(&mut app, Message::Undo);
        assert!(state(&app).placements.is_empty() && state(&app).clips.is_empty());
    }

    #[test]
    fn a_pencil_click_copies_the_selected_clip_only_on_its_own_track() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        add_track(&mut app, "Other");
        let (own, other) = (
            state(&app).tracks_in_order()[0],
            state(&app).tracks_in_order()[1],
        );
        let original = *state(&app).placements.keys().next().unwrap();
        let clip = state(&app).placements[&original].clip;

        send(
            &mut app,
            Message::PencilClick {
                lane: Lane::main(own),
                tick: Tick(3_840),
            },
        );
        assert_eq!(state(&app).placements.len(), 2);
        assert_eq!(state(&app).clips.len(), 1, "a copy shares the clip");
        let copy = &state(&app).placements[&app.view.selected_placement.unwrap()];
        assert_eq!((copy.clip, copy.range.start), (clip, Tick(3_840)));

        send(
            &mut app,
            Message::PencilClick {
                lane: Lane::main(other),
                tick: Tick(0),
            },
        );
        assert_eq!(state(&app).placements.len(), 3);
        assert_eq!(
            state(&app).clips.len(),
            2,
            "the other track got an empty clip"
        );
        let stamped = &state(&app).placements[&app.view.selected_placement.unwrap()];
        assert!(matches!(state(&app).clips[&stamped.clip], Clip::Empty(_)));
    }

    #[test]
    fn an_edge_drag_is_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        let placement = *state(&app).placements.keys().next().unwrap();
        let before = state(&app).placements[&placement].clone();

        for end in [Tick(400), Tick(300), Tick(240)] {
            send(
                &mut app,
                Message::ResizePlacement {
                    placement,
                    start: before.range.start,
                    end,
                },
            );
        }
        assert!(app.gesture.is_some(), "the drag is still open");
        send(&mut app, Message::EndGesture);

        assert_eq!(state(&app).placements[&placement].range.end, Tick(240));
        assert!(saves_the_current_state(&mut app));
        send(&mut app, Message::Undo);
        assert_eq!(state(&app).placements[&placement], before);
    }

    #[test]
    fn a_cut_splits_every_listed_placement_in_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        drop(import_tone(&mut app));
        add_track(&mut app, "B");
        let second = state(&app).tracks_in_order()[1];
        let first_placement = *state(&app).placements.keys().next().unwrap();
        send(&mut app, Message::SelectTrack(second));
        drop(import_tone(&mut app));
        let second_placement = *state(&app).placements.keys().next_back().unwrap();

        send(
            &mut app,
            Message::SplitPlacements {
                placements: vec![first_placement, second_placement],
                at: Tick(240),
            },
        );
        assert_eq!(state(&app).placements.len(), 4);

        send(
            &mut app,
            Message::SplitPlacements {
                placements: vec![],
                at: Tick(100),
            },
        );
        assert_eq!(state(&app).placements.len(), 4, "an empty cut does nothing");

        send(&mut app, Message::Undo);
        assert_eq!(state(&app).placements.len(), 2);
    }
}
