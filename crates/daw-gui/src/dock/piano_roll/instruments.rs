//! The instrument list beside the piano roll's keys: what its rows are, which instrument is
//! being written for, what the list and its menu do to the project, and how it looks.

use std::collections::BTreeMap;

use daw_model::{
    ChainId, ClipId, Container, DeviceCategory, DeviceId, DeviceInstance, DeviceKind, DeviceTarget,
    EditCommand, MidiClip, PartNumber, ProjectState, TrackId,
};
use iced::keyboard::key::{Code, Physical};
use iced::keyboard::{Key, Modifiers};
use iced::widget::{
    self, Space, button, column, container, mouse_area, operation, row, scrollable, stack,
    text_input,
};
use iced::{Alignment, Color, Element, Length, Point, Task, mouse};

use super::shown_clip;
use crate::app::{App, Message, window_height};
use crate::context_menu::MenuSubject;
use crate::dock::DockTab;
use crate::dock::external_card::clipped;
use crate::dock::generator_picker::PickerPurpose;
use crate::layout;
use crate::theme::{self, Icon};
use crate::track_style::{instrument_color, track_color};
use crate::tracks::mute_solo_button;

const BAR_WIDTH: f32 = 3.0;
const BAR_HEIGHT: f32 = 18.0;
const NUMBER_WIDTH: f32 = 12.0;
const LIST_PADDING: f32 = 6.0;
const ROW_GAP: f32 = 2.0;
const HANDLE_WIDTH: f32 = 6.0;
const HANDLE_LINE: f32 = 2.0;
/// The name of the container that + Instrument makes.
const CONTAINER_NAME: &str = "Instrument rack";

/// Which instrument of a track the piano roll writes for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstrumentPick {
    /// The part drawn into, previewed and typed. In All it is the one chosen last.
    pub part: PartNumber,
    /// Every instrument's notes are shown and edited at once.
    pub all: bool,
}

/// One instrument, or several of an old project that share a part.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InstrumentRow {
    pub part: PartNumber,
    /// Its place in the list, from 1. Not the part number.
    pub number: usize,
    pub name: String,
    pub color: Color,
    /// The chains that play the part. Empty for a plain instrument, which has none.
    pub chains: Vec<ChainId>,
    /// Whether every chain of the row has it on.
    pub mute: bool,
    pub solo: bool,
}

/// The instrument container of `track`, if its instrument is one.
pub(crate) fn instrument_container(
    state: &ProjectState,
    track: TrackId,
) -> Option<(DeviceId, &Container)> {
    let id = *state.tracks.get(&track)?.device_chain.first()?;
    match &state.devices.get(&id)?.kind {
        DeviceKind::Container(found) if found.category == DeviceCategory::Generator => {
            Some((id, found))
        }
        DeviceKind::Container(_) | DeviceKind::Stock(_) | DeviceKind::External(_) => None,
    }
}

/// The rows of `track`, in the order of the parts its instruments play.
pub(crate) fn rows(state: &ProjectState, track: TrackId) -> Vec<InstrumentRow> {
    let parts = state.parts_played(track);
    let Some(found) = state.tracks.get(&track) else {
        return Vec::new();
    };
    let Some((_, container)) = instrument_container(state, track) else {
        let name = found
            .device_chain
            .first()
            .and_then(|id| state.devices.get(id))
            .map_or_else(String::new, |device| device.name.clone());
        return parts
            .first()
            .map(|&part| InstrumentRow {
                part,
                number: 1,
                name,
                color: track_color(state, track),
                chains: Vec::new(),
                mute: found.mute,
                solo: found.solo,
            })
            .into_iter()
            .collect();
    };
    parts
        .into_iter()
        .enumerate()
        .map(|(place, part)| {
            let chains: Vec<_> = container
                .chains
                .iter()
                .filter_map(|id| Some((*id, state.chains.get(id)?)))
                .filter(|(_, chain)| chain.part == Some(part))
                .collect();
            let names: Vec<&str> = chains
                .iter()
                .map(|(_, chain)| chain.name.as_str())
                .collect();
            InstrumentRow {
                part,
                number: place + 1,
                name: names.join(" + "),
                color: instrument_color(place),
                mute: chains.iter().all(|(_, chain)| chain.mute),
                solo: chains.iter().all(|(_, chain)| chain.solo),
                chains: chains.into_iter().map(|(id, _)| id).collect(),
            }
        })
        .collect()
}

/// The MIDI clips on `track`, each once.
fn clips_of(state: &ProjectState, track: TrackId) -> BTreeMap<ClipId, &MidiClip> {
    state
        .placements
        .values()
        .filter(|placement| placement.track == track)
        .filter_map(|placement| {
            let clip = state.clips.get(&placement.clip)?.as_midi()?;
            Some((placement.clip, clip))
        })
        .collect()
}

/// The parts in the track's clips that no instrument on it plays, with how many notes each
/// holds in all of them.
pub(crate) fn unplayed(state: &ProjectState, track: TrackId) -> BTreeMap<PartNumber, usize> {
    let mut unplayed = BTreeMap::new();
    for clip in clips_of(state, track).into_values() {
        for part in state.parts_not_played(track, clip) {
            *unplayed.entry(part).or_default() += clip.part(part).notes.len();
        }
    }
    unplayed
}

/// The stored choice for `track`, held to what the track has now. The choice itself is kept,
/// so that redoing a change brings it back.
pub(crate) fn pick(
    state: &ProjectState,
    picks: &BTreeMap<TrackId, InstrumentPick>,
    track: TrackId,
) -> InstrumentPick {
    let parts = state.parts_played(track);
    let stored = picks.get(&track);
    let part = stored
        .map(|pick| pick.part)
        .filter(|part| parts.contains(part))
        .or_else(|| parts.first().copied())
        .unwrap_or_default();
    InstrumentPick {
        part,
        all: stored.is_some_and(|pick| pick.all) && parts.len() > 1,
    }
}

/// What a row or the menu renames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameTarget {
    Chain(ChainId),
    /// A plain instrument, which has no chain yet.
    Device(DeviceId),
}

/// What the list is doing. Only `narrow` is kept, in the view preferences.
#[derive(Debug, Default)]
pub(crate) struct InstrumentList {
    pub narrow: bool,
    pub resizing: bool,
    pub resize_hover: bool,
    /// Where the pointer is over the list, from its top left, for the menu to open at.
    pub pointer: Point,
    /// The part of the row the pointer is on, for dragged notes to land on.
    pub hovered: Option<PartNumber>,
    pub renaming: Option<(RenameTarget, String)>,
}

impl InstrumentList {
    pub(crate) fn width(narrow: bool) -> f32 {
        if narrow {
            layout::NARROW_INSTRUMENT_LIST_WIDTH
        } else {
            layout::INSTRUMENT_LIST_WIDTH
        }
    }
}

/// Everything the list and its menu send. They act on the track of the clip on screen.
#[derive(Debug, Clone, PartialEq)]
pub enum InstrumentMessage {
    Show(PartNumber),
    ShowAll,
    /// A digit key: 0 is All and the rest are rows.
    Number(u8),
    ToggleMute(PartNumber),
    ToggleSolo(PartNumber),
    ResizeHover(bool),
    ResizeStart,
    /// The pointer's x in the window while the list's edge is dragged.
    ResizeTo(f32),
    ResizeEnd,
    Add,
    ChangeInstrument(DeviceTarget),
    Pointer(Point),
    /// The pointer came onto the row of a part, or left it.
    RowEnter(PartNumber),
    RowExit(PartNumber),
    OpenMenu(MenuSubject),
    /// Moves, or copies, the selected notes to the instrument that plays `part`.
    SendSelected {
        part: PartNumber,
        copy: bool,
    },
    /// Adds an instrument that plays a part nothing plays.
    AddFor(PartNumber),
    /// Moves all of a part nothing plays to another, in every clip of the track.
    MoveUnplayed {
        from: PartNumber,
        to: PartNumber,
    },
    DeleteUnplayed(PartNumber),
    Rename(RenameTarget),
    RenameChanged(String),
    RenameCommit,
    StopLayering(ChainId),
    MoveUp(PartNumber),
    MoveDown(PartNumber),
    Remove(ChainId),
}

pub(crate) fn rename_field_id() -> widget::Id {
    widget::Id::new("instrument-name-field")
}

/// The digit a key stands for. The digit row goes by where the key is, because some layouts
/// need Shift for digits there; the number pad goes by what it types.
pub(crate) fn number_key(key: &Key, physical: Physical, modifiers: Modifiers) -> Option<Message> {
    if modifiers.control() || modifiers.alt() || modifiers.logo() {
        return None;
    }
    let Physical::Code(code) = physical else {
        return None;
    };
    let number = match code {
        Code::Digit0 => 0,
        Code::Digit1 => 1,
        Code::Digit2 => 2,
        Code::Digit3 => 3,
        Code::Digit4 => 4,
        Code::Digit5 => 5,
        Code::Digit6 => 6,
        Code::Digit7 => 7,
        Code::Digit8 => 8,
        Code::Digit9 => 9,
        Code::Numpad0
        | Code::Numpad1
        | Code::Numpad2
        | Code::Numpad3
        | Code::Numpad4
        | Code::Numpad5
        | Code::Numpad6
        | Code::Numpad7
        | Code::Numpad8
        | Code::Numpad9 => match key {
            Key::Character(text) => text.parse().ok()?,
            _ => return None,
        },
        _ => return None,
    };
    Some(Message::Instrument(InstrumentMessage::Number(number)))
}

impl App {
    /// The instrument the piano roll writes for on `track`.
    pub(crate) fn instrument_pick(&self, track: TrackId) -> InstrumentPick {
        let picks = &self.view.piano_roll.picks;
        match self.session.as_ref() {
            Some(session) => pick(session.state(), picks, track),
            None => InstrumentPick {
                part: PartNumber::FIRST,
                all: false,
            },
        }
    }

    /// Writes for another instrument. The press and the held keys end, because they are on
    /// the one left behind.
    pub(crate) fn choose_instrument(&mut self, track: TrackId, chosen: InstrumentPick) {
        if self.instrument_pick(track) == chosen {
            return;
        }
        self.release_typed_keys();
        self.release_piano_roll();
        self.view.piano_roll.selected.clear();
        self.view.piano_roll.picks.insert(track, chosen);
    }

    /// Whether the digit keys choose an instrument now.
    pub(crate) fn number_keys_choose(&self) -> bool {
        self.piano_roll_is_shown()
            && self.dialog.is_none()
            && self.view.menu.is_none()
            && self.view.quick_menu.is_none()
            && self.view.context_menu.is_none()
            && self.view.generator_picker.is_none()
            && self.view.plugin_popup.is_none()
    }

    fn shown_track(&self) -> Option<TrackId> {
        shown_clip(self).map(|shown| shown.track)
    }

    fn rows_of(&self, track: TrackId) -> Vec<InstrumentRow> {
        self.session
            .as_ref()
            .map_or_else(Vec::new, |session| rows(session.state(), track))
    }

    pub(crate) fn instrument_message(&mut self, message: InstrumentMessage) -> Task<Message> {
        match message {
            InstrumentMessage::ResizeHover(hovered) => {
                self.view.instrument_list.resize_hover = hovered;
                return Task::none();
            }
            InstrumentMessage::ResizeStart => {
                self.view.instrument_list.resizing = true;
                return Task::none();
            }
            InstrumentMessage::ResizeTo(x) => {
                self.resize_instrument_list(x);
                return Task::none();
            }
            InstrumentMessage::ResizeEnd => {
                if std::mem::take(&mut self.view.instrument_list.resizing) {
                    self.save_view_prefs();
                }
                return Task::none();
            }
            // `apply_message` takes it before this.
            InstrumentMessage::Pointer(point) => {
                self.view.instrument_list.pointer = point;
                return Task::none();
            }
            // A chain's row in the Devices tab renames too, with no clip on screen.
            InstrumentMessage::Rename(target) => return self.start_instrument_rename(target),
            InstrumentMessage::RenameChanged(text) => {
                if let Some((_, current)) = self.view.instrument_list.renaming.as_mut() {
                    *current = text;
                }
                return Task::none();
            }
            InstrumentMessage::RenameCommit => {
                self.commit_instrument_rename();
                return Task::none();
            }
            _ => {}
        }
        let Some(track) = self.shown_track() else {
            return Task::none();
        };
        match message {
            InstrumentMessage::Show(part) => self.show_instrument(track, part),
            InstrumentMessage::ShowAll => self.show_all_instruments(track),
            InstrumentMessage::Number(0) => self.show_all_instruments(track),
            InstrumentMessage::Number(number) => {
                let row = self
                    .rows_of(track)
                    .into_iter()
                    .find(|row| row.number == usize::from(number));
                if let Some(row) = row {
                    self.show_instrument(track, row.part);
                }
            }
            InstrumentMessage::ToggleMute(part) => self.toggle_row(track, part, true),
            InstrumentMessage::ToggleSolo(part) => self.toggle_row(track, part, false),
            InstrumentMessage::Add => {
                return self.open_picker(track, PickerPurpose::Add);
            }
            InstrumentMessage::ChangeInstrument(target) => {
                return self.open_picker(track, PickerPurpose::Change(target));
            }
            InstrumentMessage::OpenMenu(subject) => self.open_row_menu(subject),
            InstrumentMessage::SendSelected { part, copy } => self.send_selected_notes(part, copy),
            InstrumentMessage::AddFor(part) => {
                return self.open_picker(track, PickerPurpose::ForPart(part));
            }
            InstrumentMessage::MoveUnplayed { from, to } => {
                let commands = self.edit_unplayed(track, from, |clip| EditCommand::MidiPartMove {
                    clip,
                    from,
                    to,
                    track: Some(track),
                });
                self.release_piano_roll();
                self.apply_as_one_step("Move notes to instrument", commands);
            }
            InstrumentMessage::DeleteUnplayed(part) => {
                let commands = self.edit_unplayed(track, part, |clip| EditCommand::MidiPartClear {
                    clip,
                    part,
                    track: Some(track),
                });
                self.release_piano_roll();
                self.apply_as_one_step("Delete notes", commands);
            }
            InstrumentMessage::StopLayering(chain) => {
                self.release_piano_roll();
                self.apply_edit(EditCommand::ChainSetPart { chain, part: None });
            }
            InstrumentMessage::MoveUp(part) => {
                let place = self.rows_of(track).iter().position(|row| row.part == part);
                if let Some(place) = place {
                    self.move_row_up(track, place);
                }
            }
            // Moving a row down is moving the one under it up.
            InstrumentMessage::MoveDown(part) => {
                let place = self.rows_of(track).iter().position(|row| row.part == part);
                if let Some(place) = place {
                    self.move_row_up(track, place + 1);
                }
            }
            InstrumentMessage::Remove(chain) => {
                self.release_piano_roll();
                self.apply_edit(EditCommand::ChainRemove { chain });
            }
            InstrumentMessage::ResizeHover(_)
            | InstrumentMessage::ResizeStart
            | InstrumentMessage::ResizeTo(_)
            | InstrumentMessage::ResizeEnd
            | InstrumentMessage::Pointer(_)
            | InstrumentMessage::RowEnter(_)
            | InstrumentMessage::RowExit(_)
            | InstrumentMessage::Rename(_)
            | InstrumentMessage::RenameChanged(_)
            | InstrumentMessage::RenameCommit => {}
        }
        Task::none()
    }

    pub(crate) fn show_instrument(&mut self, track: TrackId, part: PartNumber) {
        self.choose_instrument(track, InstrumentPick { part, all: false });
    }

    fn show_all_instruments(&mut self, track: TrackId) {
        if self.rows_of(track).len() < 2 {
            return;
        }
        let part = self.instrument_pick(track).part;
        self.choose_instrument(track, InstrumentPick { part, all: true });
    }

    /// The list is narrow when the pointer is nearer its narrow width than its wide one.
    fn resize_instrument_list(&mut self, window_x: f32) {
        if !self.view.instrument_list.resizing {
            return;
        }
        let halfway = (layout::INSTRUMENT_LIST_WIDTH + layout::NARROW_INSTRUMENT_LIST_WIDTH) / 2.0;
        self.view.instrument_list.narrow = window_x - self.browser_width() < halfway;
    }

    fn open_row_menu(&mut self, subject: MenuSubject) {
        let pointer = self.view.instrument_list.pointer;
        // The list fills the dock's body, which ends at the bottom of the window.
        let top = window_height(self) - self.dock_height();
        let at = Point::new(self.browser_width() + pointer.x, top + pointer.y);
        self.open_context_menu(subject, at);
    }

    /// One command for each clip of the track that holds `part`.
    fn edit_unplayed(
        &self,
        track: TrackId,
        part: PartNumber,
        command: impl Fn(ClipId) -> EditCommand,
    ) -> Vec<EditCommand> {
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return Vec::new();
        };
        clips_of(state, track)
            .into_iter()
            .filter(|(_, clip)| clip.parts.contains_key(&part))
            .map(|(id, _)| command(id))
            .collect()
    }

    /// Mute (`mute` true) or solo for every chain of a row, as one undo step.
    fn toggle_row(&mut self, track: TrackId, part: PartNumber, mute: bool) {
        let Some(row) = self.rows_of(track).into_iter().find(|row| row.part == part) else {
            return;
        };
        let on = if mute { !row.mute } else { !row.solo };
        let (mute, solo) = if mute {
            (Some(on), None)
        } else {
            (None, Some(on))
        };
        if row.chains.is_empty() {
            self.apply_edit(EditCommand::TrackSetMixer {
                track,
                gain_db: None,
                pan: None,
                mute,
                solo,
            });
            return;
        }
        let label = if mute.is_some() {
            "Mute instrument"
        } else {
            "Solo instrument"
        };
        let commands = row
            .chains
            .into_iter()
            .map(|chain| EditCommand::ChainSetMixer {
                chain,
                gain_db: None,
                pan: None,
                mute,
                solo,
            });
        self.apply_as_one_step(label, commands.collect());
    }

    /// Puts the chains of the row at `place` ahead of the row above it, as one undo step.
    fn move_row_up(&mut self, track: TrackId, place: usize) {
        let rows = self.rows_of(track);
        let Some((above, row)) = place
            .checked_sub(1)
            .and_then(|above| rows.get(above))
            .zip(rows.get(place))
        else {
            return;
        };
        let first_above = self.session.as_ref().and_then(|session| {
            let (_, container) = instrument_container(session.state(), track)?;
            let first = above.chains.first()?;
            container.chains.iter().position(|chain| chain == first)
        });
        let Some(first_above) = first_above else {
            return;
        };
        let commands =
            row.chains
                .iter()
                .enumerate()
                .map(|(offset, &chain)| EditCommand::ChainMove {
                    chain,
                    index: first_above + offset,
                });
        self.release_piano_roll();
        self.apply_as_one_step("Move instrument", commands.collect());
    }

    pub(crate) fn apply_as_one_step(&mut self, label: &str, commands: Vec<EditCommand>) {
        self.begin_gesture(label.to_owned());
        if self.gesture.is_none() {
            return;
        }
        for command in commands {
            self.apply_edit(command);
        }
        self.end_gesture();
    }

    /// Adds `device` to `track` as one undo step and chooses its row. With a `part` it plays
    /// those notes too; without, it starts with a part of its own. A plain instrument goes in
    /// a container first, with its effects.
    pub(crate) fn add_instrument(
        &mut self,
        track: TrackId,
        part: Option<PartNumber>,
        device: DeviceKind,
    ) {
        self.release_piano_roll();
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return;
        };
        let Some(found) = state.tracks.get(&track) else {
            return;
        };
        let existing = instrument_container(state, track).map(|(id, _)| id);
        let devices = found.device_chain.to_vec();
        let owns_gesture = self.gesture.is_none();
        if owns_gesture {
            self.begin_gesture("Add instrument".to_owned());
        }
        if self.gesture.is_none() {
            return;
        }
        let container = existing.or_else(|| {
            let wrap = EditCommand::DeviceWrap {
                devices,
                name: Some(CONTAINER_NAME.to_owned()),
            };
            self.apply_edit(wrap)?.created.map(DeviceId::new)
        });
        let added = container.and_then(|container| {
            let add = EditCommand::ChainAdd {
                container,
                name: None,
                part,
                device: Some(device),
            };
            self.apply_edit(add)?.created.map(ChainId::new)
        });
        if owns_gesture {
            self.end_gesture();
        }
        if let (Some(container), Some(added)) = (container, added) {
            // A layer plays a part that another chain already does: open the new one.
            self.view.open_chains.insert(container, added);
        }
        let Some(added) = added else {
            // No half-made container stays. Without the wrap the step is empty, and there is
            // nothing to take back.
            if owns_gesture && existing.is_none() && container.is_some() {
                self.undo();
            }
            return;
        };
        let new_part = self
            .session
            .as_ref()
            .and_then(|session| session.state().chains.get(&added)?.part);
        if let Some(new_part) = new_part {
            self.show_instrument(track, new_part);
        }
    }

    /// Puts a new track's only instrument in a rack, ready for more layers.
    pub(crate) fn wrap_in_rack(&mut self, track: TrackId) {
        let Some(devices) = self
            .session
            .as_ref()
            .and_then(|session| session.state().tracks.get(&track))
            .map(|track| track.device_chain.to_vec())
        else {
            return;
        };
        self.apply_edit(EditCommand::DeviceWrap {
            devices,
            name: Some(CONTAINER_NAME.to_owned()),
        });
    }

    fn start_instrument_rename(&mut self, target: RenameTarget) -> Task<Message> {
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return Task::none();
        };
        let name = match target {
            RenameTarget::Chain(chain) => state.chains.get(&chain).map(|chain| &chain.name),
            RenameTarget::Device(device) => state.devices.get(&device).map(|device| &device.name),
        };
        let Some(name) = name.cloned() else {
            return Task::none();
        };
        // The narrow list has no room for a name.
        if self.view.dock_tab == DockTab::Editor
            && std::mem::take(&mut self.view.instrument_list.narrow)
        {
            self.save_view_prefs();
        }
        self.view.instrument_list.renaming = Some((target, name));
        operation::focus(rename_field_id())
    }

    /// An empty name keeps the field open with a message; an unchanged one is not an edit.
    fn commit_instrument_rename(&mut self) {
        let Some((target, text)) = self.view.instrument_list.renaming.clone() else {
            return;
        };
        let name = text.trim().to_owned();
        if name.is_empty() {
            let of_effects = match target {
                RenameTarget::Chain(chain) => self.session.as_ref().is_some_and(|session| {
                    let state = session.state();
                    let container = state.container_of(chain);
                    let device = container.and_then(|id| state.devices.get(&id));
                    device.map(DeviceInstance::category) == Some(DeviceCategory::Effect)
                }),
                RenameTarget::Device(_) => false,
            };
            self.show_error(if of_effects {
                "A chain needs a name."
            } else {
                "An instrument needs a name."
            });
            return;
        }
        self.view.instrument_list.renaming = None;
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return;
        };
        let command = match target {
            RenameTarget::Chain(chain) => state
                .chains
                .get(&chain)
                .filter(|found| found.name != name)
                .map(|_| EditCommand::ChainRename { chain, name }),
            RenameTarget::Device(device) => state
                .devices
                .get(&device)
                .filter(|found| found.name != name)
                .map(|_| EditCommand::DeviceRename { device, name }),
        };
        if let Some(command) = command {
            self.apply_edit(command);
        }
    }
}

/// The list at the piano roll's left. It has the same shape wide or narrow, so the canvas
/// beside it is never rebuilt during a press.
pub(super) fn view<'a>(app: &'a App, track: TrackId) -> Element<'a, Message> {
    let narrow = app.view.instrument_list.narrow;
    let rows = app.rows_of(track);
    let chosen = app.instrument_pick(track);
    let mut lines = column![].spacing(ROW_GAP);
    if rows.len() > 1 {
        lines = lines.push(all_row(chosen.all, narrow));
    }
    let renaming = app.view.instrument_list.renaming.as_ref();
    let session = app.session.as_ref();
    for found in rows {
        let selected = !chosen.all && chosen.part == found.part;
        let edited = renaming.filter(|(target, _)| match target {
            RenameTarget::Chain(chain) => found.chains.contains(chain),
            RenameTarget::Device(device) => {
                found.chains.is_empty()
                    && session
                        .and_then(|session| session.state().tracks.get(&track))
                        .is_some_and(|track| track.device_chain.first() == Some(device))
            }
        });
        let dropping = app.dragged_notes_part() == Some(found.part);
        lines = lines.push(instrument_row(found, selected || dropping, narrow, edited));
    }
    if let Some(session) = session {
        for (part, notes) in unplayed(session.state(), track) {
            lines = lines.push(unplayed_row(part, notes, narrow));
        }
    }
    lines = lines.push(add_button(narrow));

    let hidden = scrollable::Scrollbar::new().width(0).scroller_width(0);
    let list = scrollable(lines.padding(LIST_PADDING))
        .direction(scrollable::Direction::Vertical(hidden))
        .height(Length::Fill);
    let list = mouse_area(
        container(list)
            .width(InstrumentList::width(narrow))
            .height(Length::Fill)
            .style(theme::zone(theme::PANEL)),
    )
    .on_move(|point| Message::Instrument(InstrumentMessage::Pointer(point)));
    stack![list, resize_handle(app, narrow)].into()
}

fn send(message: InstrumentMessage) -> Message {
    Message::Instrument(message)
}

/// A row's background, which is what shows that it is chosen.
fn row_box<'a>(content: impl Into<Element<'a, Message>>, selected: bool) -> Element<'a, Message> {
    let background = if selected {
        theme::RAISED
    } else {
        Color::TRANSPARENT
    };
    container(content)
        .width(Length::Fill)
        .height(layout::INSTRUMENT_ROW_HEIGHT)
        .align_y(Alignment::Center)
        .style(theme::rounded(background, 6.0))
        .into()
}

fn number_text<'a>(number: String) -> Element<'a, Message> {
    theme::small(number).width(NUMBER_WIDTH).into()
}

fn all_row<'a>(selected: bool, narrow: bool) -> Element<'a, Message> {
    let content: Element<'_, Message> = if narrow {
        container(theme::label("All")).center_x(Length::Fill).into()
    } else {
        row![
            Space::new().width(BAR_WIDTH),
            number_text("0".to_owned()),
            theme::label("All"),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    };
    mouse_area(row_box(content, selected))
        .on_press(send(InstrumentMessage::ShowAll))
        .into()
}

fn instrument_row<'a>(
    found: InstrumentRow,
    selected: bool,
    narrow: bool,
    renaming: Option<&'a (RenameTarget, String)>,
) -> Element<'a, Message> {
    let part = found.part;
    let bar = container(Space::new())
        .width(BAR_WIDTH)
        .height(BAR_HEIGHT)
        .style(theme::rounded(found.color, BAR_WIDTH / 2.0));
    let number = number_text(found.number.to_string());
    let content = if narrow {
        row![bar, Space::new().width(Length::Fill), number].push(Space::new().width(Length::Fill))
    } else {
        let name: Element<'_, Message> = match renaming {
            Some((_, text)) => text_input("Instrument name", text)
                .id(rename_field_id())
                .on_input(|text| send(InstrumentMessage::RenameChanged(text)))
                .on_submit(send(InstrumentMessage::RenameCommit))
                .size(theme::LABEL_SIZE)
                .padding([0, 2])
                .width(Length::Fill)
                .into(),
            None => clipped(theme::label(found.name).color(theme::TEXT)),
        };
        let rest = if selected {
            theme::WINDOW
        } else {
            theme::RAISED
        };
        row![bar, number, name]
            .push(mute_solo_button(
                "M",
                found.mute,
                theme::MUTE,
                rest,
                send(InstrumentMessage::ToggleMute(part)),
            ))
            .push(mute_solo_button(
                "S",
                found.solo,
                theme::CYCLE,
                rest,
                send(InstrumentMessage::ToggleSolo(part)),
            ))
            .push(Space::new().width(0))
    };
    let content = content
        .spacing(if narrow { 0.0 } else { layout::TOGGLE_GAP })
        .align_y(Alignment::Center);
    mouse_area(row_box(content, selected))
        .on_press(send(InstrumentMessage::Show(part)))
        .on_right_press(send(InstrumentMessage::OpenMenu(MenuSubject::Instrument(
            part,
        ))))
        .on_enter(send(InstrumentMessage::RowEnter(part)))
        .on_exit(send(InstrumentMessage::RowExit(part)))
        .into()
}

/// The row of a part that nothing plays: grey, with no number, mute or solo.
fn unplayed_row<'a>(part: PartNumber, notes: usize, narrow: bool) -> Element<'a, Message> {
    let open = send(InstrumentMessage::OpenMenu(MenuSubject::Unplayed(part)));
    let bar = container(Space::new())
        .width(BAR_WIDTH)
        .height(BAR_HEIGHT)
        .style(theme::rounded(theme::TEXT_MUTED, BAR_WIDTH / 2.0));
    let content = if narrow {
        row![bar, Space::new().width(Length::Fill)]
    } else {
        let count = match notes {
            0 => "Pedal and controllers only".to_owned(),
            1 => "1 note".to_owned(),
            count => format!("{count} notes"),
        };
        let text = column![
            clipped(theme::small("No instrument").color(theme::TEXT)),
            clipped(theme::small(count).color(theme::TEXT_MUTED)),
        ];
        let more = button(theme::label("\u{22ef}"))
            .padding([0, 4])
            .style(theme::flat_button(false))
            .on_press(open.clone());
        row![bar, Space::new().width(NUMBER_WIDTH), text, more].spacing(layout::TOGGLE_GAP)
    };
    mouse_area(row_box(content.align_y(Alignment::Center), false))
        .on_right_press(open)
        .into()
}

fn add_button<'a>(narrow: bool) -> Element<'a, Message> {
    let label: Element<'_, Message> = if narrow {
        theme::icon(Icon::Plus).into()
    } else {
        row![theme::icon(Icon::Plus), theme::label("Instrument")]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
    };
    button(container(label).center(Length::Fill))
        .width(Length::Fill)
        .height(layout::INSTRUMENT_ROW_HEIGHT)
        .padding(0)
        .style(theme::flat_button(true))
        .on_press(send(InstrumentMessage::Add))
        .into()
}

/// The strip over the list's right edge that switches between wide and narrow.
fn resize_handle<'a>(app: &App, narrow: bool) -> Element<'a, Message> {
    let state = &app.view.instrument_list;
    let color = if state.resizing || state.resize_hover {
        theme::TEXT_MUTED
    } else {
        Color::TRANSPARENT
    };
    let line = container(Space::new())
        .width(HANDLE_LINE)
        .height(Length::Fill)
        .style(theme::zone(color));
    let handle = mouse_area(container(line).align_right(HANDLE_WIDTH))
        .on_enter(send(InstrumentMessage::ResizeHover(true)))
        .on_exit(send(InstrumentMessage::ResizeHover(false)))
        .on_press(send(InstrumentMessage::ResizeStart))
        .interaction(mouse::Interaction::ResizingHorizontally);
    row![
        Space::new().width(InstrumentList::width(narrow) - HANDLE_WIDTH),
        handle
    ]
    .height(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use crate::arrange_rows::Lane;
    use daw_model::{
        ClipId, GainParams, MidiNote, NoteId, PPQN, PlacementId, StockDevice, Tick, TrackKind,
    };
    use tempfile::TempDir;

    use super::*;
    use crate::app::MenuMessage;
    use crate::app::tests::{add_chain, app_with_project, edit, wrap};
    use crate::dock::{DockMessage, DockTab, PianoRollMessage};
    use crate::instruments::choice_of;
    use crate::menus::{self, Entry};
    use crate::timeline_math::Snap;

    const BAR: u64 = 4 * PPQN;

    fn send(app: &mut App, message: Message) {
        drop(app.update(message));
    }

    fn list(app: &mut App, message: InstrumentMessage) {
        send(app, Message::Instrument(message));
    }

    fn roll(app: &mut App, message: PianoRollMessage) {
        send(app, Message::PianoRoll(message));
    }

    fn state(app: &App) -> &ProjectState {
        app.session.as_ref().unwrap().state()
    }

    fn part(number: &str) -> PartNumber {
        number.parse().unwrap()
    }

    fn synth() -> DeviceKind {
        DeviceKind::Stock(StockDevice::Synth(Default::default()))
    }

    /// A one-bar clip at the start of `track`, selected and shown.
    fn add_clip(app: &mut App, track: TrackId) -> (PlacementId, ClipId) {
        send(app, Message::SelectTrack(track));
        send(
            app,
            Message::PencilClick {
                lane: Lane::main(track),
                tick: Tick(0),
            },
        );
        let (id, placement) = state(app).placements.iter().next().unwrap();
        (*id, placement.clip)
    }

    /// A track "Keys" with a plain synth and a Gain, and a clip.
    fn plain(dir: &TempDir) -> (App, TrackId, ClipId) {
        let mut app = app_with_project(dir);
        let track = edit(
            &mut app,
            EditCommand::TrackAdd {
                name: "Keys".to_owned(),
                output: Default::default(),
                kind: TrackKind::Instrument,
            },
        );
        let track = TrackId::new(track.unwrap());
        edit(
            &mut app,
            EditCommand::DeviceInsert {
                target: DeviceTarget::Track(track),
                index: None,
                name: None,
                device: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
            },
        );
        let (_, clip) = add_clip(&mut app, track);
        (app, track, clip)
    }

    /// Two instruments in a container, on parts 1 and 2, each with a note at its own pitch.
    fn two(dir: &TempDir) -> (App, TrackId, ClipId) {
        let mut app = app_with_project(dir);
        let (container, _) = wrap(&mut app);
        add_chain(&mut app, container, "Sub", Some(part("2")), Some(synth()));
        let track = *state(&app).tracks_in_order().last().unwrap();
        let (_, clip) = add_clip(&mut app, track);
        for (number, pitch) in [("1", 60), ("2", 48)] {
            note(&mut app, clip, number, pitch);
        }
        (app, track, clip)
    }

    fn note(app: &mut App, clip: ClipId, number: &str, pitch: u8) -> NoteId {
        let id = edit(
            app,
            EditCommand::MidiNoteAdd {
                part: part(number),
                clip,
                start: Tick(0),
                length: Tick(PPQN),
                pitch,
                velocity: 100,
                channel: 0,
            },
        );
        NoteId::new(id.unwrap())
    }

    /// `(start, pitch, velocity)` of every note of a part.
    fn notes(app: &App, clip: ClipId, number: &str) -> Vec<(u64, u8, u8)> {
        let midi = state(app).clips[&clip].as_midi().unwrap();
        midi.part(part(number))
            .notes
            .values()
            .map(|note: &MidiNote| (note.start.0, note.pitch, note.velocity))
            .collect()
    }

    fn ids(app: &App, clip: ClipId, number: &str) -> Vec<NoteId> {
        let midi = state(app).clips[&clip].as_midi().unwrap();
        midi.part(part(number)).notes.keys().copied().collect()
    }

    fn names(app: &App, track: TrackId) -> Vec<String> {
        app.rows_of(track).into_iter().map(|row| row.name).collect()
    }

    fn draw(app: &mut App, start: u64, pitch: u8) {
        roll(
            app,
            PianoRollMessage::Draw {
                tick: start,
                pointer: start + 10,
                pitch,
            },
        );
        roll(app, PianoRollMessage::Released);
    }

    fn drag(app: &mut App, grabbed: NoteId, duplicate: bool, to: u64, pitch: u8) {
        roll(
            app,
            PianoRollMessage::Grab {
                note: grabbed,
                edge: None,
                tick: 0,
                duplicate,
            },
        );
        let origin = shown_clip(app).unwrap().origin;
        roll(
            app,
            PianoRollMessage::DragTo {
                tick: to,
                pitch,
                snap: Snap::Sixteenth,
                origin,
            },
        );
        roll(app, PianoRollMessage::Released);
    }

    #[test]
    fn a_plain_instrument_is_one_row_with_the_tracks_name_colour_and_mute() {
        let dir = TempDir::new().unwrap();
        let (app, track, _) = plain(&dir);

        let rows = app.rows_of(track);

        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].number, rows[0].part), (1, PartNumber::FIRST));
        assert_eq!(rows[0].color, track_color(state(&app), track));
        assert!(rows[0].chains.is_empty());
        assert!(!rows[0].mute && !rows[0].solo);
    }

    #[test]
    fn rows_follow_the_parts_and_chains_on_one_share_a_row() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, first) = wrap(&mut app);
        let track = *state(&app).tracks_in_order().last().unwrap();
        add_chain(&mut app, container, "Bass", Some(part("5")), Some(synth()));
        let sub = add_chain(&mut app, container, "Sub", Some(part("5")), Some(synth()));
        edit(
            &mut app,
            EditCommand::ChainSetMixer {
                chain: sub,
                gain_db: None,
                pan: None,
                mute: Some(true),
                solo: None,
            },
        );

        let rows = app.rows_of(track);

        assert_eq!(rows[0].chains, [first]);
        assert_eq!(rows[1].name, "Bass + Sub");
        assert_eq!((rows[1].number, rows[1].part), (2, part("5")));
        assert_eq!(rows[1].color, instrument_color(1));
        // Lit only when every chain of the row has it on.
        assert!(!rows[1].mute);

        list(&mut app, InstrumentMessage::Show(part("5")));
        add_clip(&mut app, track);
        list(&mut app, InstrumentMessage::ToggleMute(part("5")));
        assert!(app.rows_of(track)[1].mute);
        send(&mut app, Message::Undo);
        assert!(!app.rows_of(track)[1].mute);
        assert!(state(&app).chains[&sub].mute);
    }

    #[test]
    fn the_choice_is_kept_and_comes_back_after_redo() {
        let dir = TempDir::new().unwrap();
        let (mut app, track, _) = plain(&dir);
        app.add_instrument(track, None, synth());
        let second = app.rows_of(track)[1].part;
        assert_eq!(app.instrument_pick(track).part, second);

        send(&mut app, Message::Undo);
        assert_eq!(app.instrument_pick(track).part, PartNumber::FIRST);
        send(&mut app, Message::Redo);
        assert_eq!(app.instrument_pick(track).part, second);
    }

    #[test]
    fn a_drawn_note_lands_in_the_chosen_part() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = two(&dir);
        list(&mut app, InstrumentMessage::Show(part("2")));

        draw(&mut app, PPQN, 50);

        assert_eq!(notes(&app, clip, "1"), [(0, 60, 100)]);
        assert_eq!(notes(&app, clip, "2"), [(0, 48, 100), (PPQN, 50, 100)]);
    }

    #[test]
    fn all_edits_every_part_but_draws_nothing() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = two(&dir);
        list(&mut app, InstrumentMessage::ShowAll);
        let both: Vec<NoteId> = [ids(&app, clip, "1"), ids(&app, clip, "2")].concat();
        assert_eq!(shown_clip(&app).unwrap().contents().notes.len(), 2);

        roll(
            &mut app,
            PianoRollMessage::Select(both.iter().copied().collect()),
        );
        drag(&mut app, both[0], false, PPQN, 62);
        assert_eq!(notes(&app, clip, "1"), [(PPQN, 62, 100)]);
        assert_eq!(notes(&app, clip, "2"), [(PPQN, 50, 100)]);

        drag(&mut app, both[0], true, PPQN, 62);
        assert_eq!(notes(&app, clip, "1").len(), 2);
        assert_eq!(notes(&app, clip, "2").len(), 2);
        send(&mut app, Message::Undo);
        assert_eq!(notes(&app, clip, "1"), [(PPQN, 62, 100)]);

        let all = [ids(&app, clip, "1"), ids(&app, clip, "2")].concat();
        roll(&mut app, PianoRollMessage::Erase(all));
        assert!(notes(&app, clip, "1").is_empty() && notes(&app, clip, "2").is_empty());
    }

    #[test]
    fn dragging_the_second_instruments_note_past_the_end_grows_the_clip() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = two(&dir);
        list(&mut app, InstrumentMessage::Show(part("2")));
        let note = ids(&app, clip, "2")[0];

        drag(&mut app, note, false, 2 * BAR, 48);

        let shown = shown_clip(&app).unwrap();
        assert!(shown.range.end.0 > BAR, "the clip stayed one bar long");
    }

    #[test]
    fn the_number_keys_choose_rows_and_all() {
        let dir = TempDir::new().unwrap();
        let (mut app, track, _) = two(&dir);
        assert!(app.number_keys_choose());

        list(&mut app, InstrumentMessage::Number(2));
        assert_eq!(app.instrument_pick(track).part, part("2"));
        list(&mut app, InstrumentMessage::Number(0));
        assert!(app.instrument_pick(track).all);
        list(&mut app, InstrumentMessage::Number(9));
        assert!(app.instrument_pick(track).all);

        send(&mut app, Message::Dock(DockMessage::Tab(DockTab::Devices)));
        assert!(!app.number_keys_choose());
    }

    #[test]
    fn a_digit_is_read_from_the_key_and_the_number_pad_from_what_it_types() {
        let read = |key: &str, code: Code, modifiers: Modifiers| {
            number_key(&Key::Character(key.into()), Physical::Code(code), modifiers)
        };
        let number = |message: Option<Message>| match message {
            Some(Message::Instrument(InstrumentMessage::Number(number))) => Some(number),
            _ => None,
        };
        // AZERTY types "é" where the digit 2 is.
        assert_eq!(number(read("é", Code::Digit2, Modifiers::empty())), Some(2));
        assert_eq!(
            number(read("7", Code::Numpad7, Modifiers::empty())),
            Some(7)
        );
        assert_eq!(number(read("x", Code::KeyX, Modifiers::empty())), None);
        assert_eq!(number(read("2", Code::Digit2, Modifiers::CTRL)), None);
    }

    #[test]
    fn adding_to_a_plain_track_wraps_its_devices_in_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let (mut app, track, clip) = plain(&dir);
        let before = state(&app).tracks[&track].device_chain.clone();
        // A part with notes and no instrument is not reused.
        note(&mut app, clip, "2", 40);

        app.add_instrument(track, None, synth());

        let rows = app.rows_of(track);
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[1].part, part("2"));
        assert_eq!(app.instrument_pick(track).part, rows[1].part);
        let first = &state(&app).chains[&rows[0].chains[0]];
        assert_eq!(first.devices.len(), 2);
        let (container, _) = instrument_container(state(&app), track).unwrap();
        assert_eq!(state(&app).devices[&container].name, CONTAINER_NAME);

        send(&mut app, Message::Undo);
        assert_eq!(state(&app).tracks[&track].device_chain, before);
    }

    #[test]
    fn an_instrument_added_to_a_part_shares_its_row() {
        let dir = TempDir::new().unwrap();
        let (mut app, track, _) = two(&dir);

        app.add_instrument(track, Some(part("2")), synth());

        let rows = app.rows_of(track);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].chains.len(), 2);
        assert_eq!(app.instrument_pick(track).part, part("2"));
    }

    #[test]
    fn the_plus_button_opens_the_picker_without_leaving_the_editor_tab() {
        let dir = TempDir::new().unwrap();
        let (mut app, track, _) = two(&dir);

        list(&mut app, InstrumentMessage::Add);

        let picker = app.view.generator_picker.as_ref().unwrap();
        assert_eq!(picker.purpose, PickerPurpose::Add);
        assert_eq!(app.view.dock_tab, DockTab::Editor);
        assert!(!app.number_keys_choose());

        let choice = choice_of(&synth()).unwrap();
        send(
            &mut app,
            Message::Dock(DockMessage::ChooseGenerator(choice)),
        );
        assert_eq!(app.rows_of(track).len(), 3);
    }

    /// The labels of a row's menu, each with whether it can be chosen.
    fn menu(app: &App, track: TrackId, number: PartNumber) -> Vec<(String, bool)> {
        menus::instrument_entries(state(app), track, number, |part| {
            app.selected_would_move(part)
        })
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Item(item) => Some((item.label, item.message.is_some())),
            Entry::Submenu { label, items } => Some((
                format!("{label} >"),
                items.iter().any(|item| item.message.is_some()),
            )),
            Entry::Separator => None,
        })
        .collect()
    }

    fn off(app: &App, track: TrackId, number: PartNumber) -> Vec<String> {
        let entries = menu(app, track, number);
        let off = entries.into_iter().filter(|(_, on)| !on);
        off.map(|(label, _)| label).collect()
    }

    #[test]
    fn the_menu_turns_off_what_a_row_cannot_do() {
        let dir = TempDir::new().unwrap();
        let (app, track, _) = plain(&dir);
        assert_eq!(
            off(&app, track, PartNumber::FIRST),
            [
                "Move Selected Notes Here",
                "Copy Selected Notes Here",
                "Move Up",
                "Move Down",
                "Remove Instrument"
            ]
        );

        let dir = TempDir::new().unwrap();
        let (mut app, track, _) = two(&dir);
        assert_eq!(
            off(&app, track, PartNumber::FIRST),
            [
                "Move Selected Notes Here",
                "Copy Selected Notes Here",
                "Move Up"
            ]
        );
        // Layering is offered nowhere, and undoing it only on a shared part.
        let layering = |app: &App| -> Vec<String> {
            let labels = menu(app, track, part("2"))
                .into_iter()
                .map(|(label, _)| label);
            labels.filter(|label| label.contains("Layer")).collect()
        };
        assert!(layering(&app).is_empty());
        app.add_instrument(track, Some(part("2")), synth());
        assert_eq!(layering(&app), ["Stop Layering >"]);
        assert!(off(&app, track, part("2")).contains(&"Move Down".to_owned()));
        let shared = menu(&app, track, part("2"));
        for label in ["Rename >", "Change Instrument >", "Stop Layering >"] {
            assert!(shared.contains(&(label.to_owned(), true)), "{label}");
        }
    }

    #[test]
    fn the_menu_moves_renames_unlayers_and_removes() {
        let dir = TempDir::new().unwrap();
        let (mut app, track, _) = two(&dir);
        app.add_instrument(track, Some(part("2")), synth());
        let before = names(&app, track);

        list(&mut app, InstrumentMessage::MoveUp(part("2")));
        assert_eq!(names(&app, track), [before[1].clone(), before[0].clone()]);
        send(&mut app, Message::Undo);
        assert_eq!(names(&app, track), before);
        list(&mut app, InstrumentMessage::MoveDown(PartNumber::FIRST));
        assert_eq!(names(&app, track), [before[1].clone(), before[0].clone()]);
        send(&mut app, Message::Undo);

        let chain = app.rows_of(track)[1].chains[1];
        list(
            &mut app,
            InstrumentMessage::Rename(RenameTarget::Chain(chain)),
        );
        list(
            &mut app,
            InstrumentMessage::RenameChanged(" Air ".to_owned()),
        );
        list(&mut app, InstrumentMessage::RenameCommit);
        assert_eq!(state(&app).chains[&chain].name, "Air");

        list(&mut app, InstrumentMessage::StopLayering(chain));
        // It gets a part of its own, so a row of its own.
        assert_eq!(app.rows_of(track).len(), 3);
        assert_ne!(state(&app).chains[&chain].part, Some(part("2")));
        send(&mut app, Message::Undo);

        list(&mut app, InstrumentMessage::Remove(chain));
        assert!(!state(&app).chains.contains_key(&chain));
    }

    #[test]
    fn the_menu_opens_stays_for_its_submenu_and_closes_on_an_edit() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, _) = two(&dir);
        list(&mut app, InstrumentMessage::Pointer(Point::new(40.0, 60.0)));

        list(
            &mut app,
            InstrumentMessage::OpenMenu(MenuSubject::Instrument(part("2"))),
        );
        assert_eq!(
            app.view.context_menu.unwrap().subject,
            MenuSubject::Instrument(part("2"))
        );
        send(&mut app, Message::Menu(MenuMessage::Submenu(Some(0))));
        assert_eq!(app.view.context_menu.unwrap().submenu, Some(0));
        drop(app.view());

        list(&mut app, InstrumentMessage::ToggleSolo(part("2")));
        assert_eq!(app.view.context_menu, None);
    }

    #[test]
    fn changing_a_chains_instrument_renames_a_chain_named_after_the_old_one() {
        let dir = TempDir::new().unwrap();
        let (mut app, track, _) = plain(&dir);
        app.add_instrument(track, None, synth());
        let chain = app.rows_of(track)[1].chains[0];
        let old = state(&app).chains[&chain].name.clone();

        list(
            &mut app,
            InstrumentMessage::ChangeInstrument(DeviceTarget::Chain(chain)),
        );
        let kit = DeviceKind::Stock(StockDevice::DrumKit(Default::default()));
        let choice = choice_of(&kit).unwrap();
        send(
            &mut app,
            Message::Dock(DockMessage::ChooseGenerator(choice)),
        );
        let renamed = state(&app).chains[&chain].name.clone();
        assert_ne!(renamed, old);
        send(&mut app, Message::Undo);
        assert_eq!(state(&app).chains[&chain].name, old);
    }

    #[test]
    fn nested_instruments_are_one_row_per_part_of_the_tracks_container() {
        let dir = TempDir::new().unwrap();
        let (mut app, track, _) = two(&dir);
        let chain = app.rows_of(track)[1].chains[0];
        let devices = state(&app).chains[&chain].devices.clone();
        edit(
            &mut app,
            EditCommand::DeviceWrap {
                devices: devices.to_vec(),
                name: None,
            },
        );

        assert_eq!(app.rows_of(track).len(), 2);
    }

    #[test]
    fn each_track_keeps_its_own_choice_and_a_removed_row_falls_back() {
        let dir = TempDir::new().unwrap();
        let (mut app, track, _) = two(&dir);
        list(&mut app, InstrumentMessage::Show(part("2")));
        let other = edit(
            &mut app,
            EditCommand::TrackAdd {
                name: "Pad".to_owned(),
                output: Default::default(),
                kind: TrackKind::Instrument,
            },
        );
        let other = TrackId::new(other.unwrap());
        assert_eq!(app.instrument_pick(other).part, PartNumber::FIRST);
        assert_eq!(app.instrument_pick(track).part, part("2"));

        let chain = app.rows_of(track)[1].chains[0];
        list(&mut app, InstrumentMessage::Remove(chain));
        assert_eq!(app.instrument_pick(track).part, PartNumber::FIRST);
    }

    #[test]
    fn the_number_keys_are_off_under_a_dialog() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, _) = two(&dir);
        send(&mut app, Message::ShowNewProject);

        assert!(app.dialog.is_some());
        assert!(!app.number_keys_choose());
    }

    #[test]
    fn changing_the_instrument_from_the_list_selects_no_hidden_device() {
        let dir = TempDir::new().unwrap();
        let (mut app, track, _) = plain(&dir);
        list(
            &mut app,
            InstrumentMessage::ChangeInstrument(DeviceTarget::Track(track)),
        );
        let kit = DeviceKind::Stock(StockDevice::DrumKit(Default::default()));
        let choice = choice_of(&kit).unwrap();
        send(
            &mut app,
            Message::Dock(DockMessage::ChooseGenerator(choice)),
        );

        assert_eq!(names(&app, track), [kit.default_name()]);
        assert_eq!(app.view.selected_device, None);
    }

    #[test]
    fn the_narrow_list_is_saved_and_survives_another_project() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, _) = two(&dir);
        let file = dir.path().join("view.json");
        app.view_prefs_file = Some(file.clone());

        list(&mut app, InstrumentMessage::ResizeStart);
        let x = app.browser_width() + 60.0;
        list(&mut app, InstrumentMessage::ResizeTo(x));
        list(&mut app, InstrumentMessage::ResizeEnd);

        assert!(app.view.instrument_list.narrow);
        assert!(crate::prefs::load_view_prefs_from(&file).instrument_list_narrow);
        drop(app.view());
    }

    fn parts_in(app: &App, clip: ClipId) -> Vec<PartNumber> {
        let midi = state(app).clips[&clip].as_midi().unwrap();
        midi.parts.keys().copied().collect()
    }

    #[test]
    fn a_part_nothing_plays_is_counted_and_its_menu_moves_or_deletes_it() {
        let dir = TempDir::new().unwrap();
        let (mut app, track, clip) = plain(&dir);
        note(&mut app, clip, "2", 60);
        edit(
            &mut app,
            EditCommand::MidiControllerSet {
                clip,
                part: part("3"),
                tick: Tick(0),
                channel: 0,
                controller: 64,
                value: 127,
            },
        );
        let counts = unplayed(state(&app), track);
        assert_eq!(counts, BTreeMap::from([(part("2"), 1), (part("3"), 0)]));

        list(
            &mut app,
            InstrumentMessage::MoveUnplayed {
                from: part("2"),
                to: PartNumber::FIRST,
            },
        );
        list(&mut app, InstrumentMessage::DeleteUnplayed(part("3")));

        assert_eq!(parts_in(&app, clip), [PartNumber::FIRST]);
        send(&mut app, Message::Undo);
        assert_eq!(parts_in(&app, clip), [PartNumber::FIRST, part("3")]);
    }

    #[test]
    fn an_instrument_added_for_unplayed_notes_plays_them() {
        let dir = TempDir::new().unwrap();
        let (mut app, track, clip) = plain(&dir);
        note(&mut app, clip, "4", 60);

        list(&mut app, InstrumentMessage::AddFor(part("4")));
        send(
            &mut app,
            Message::Dock(DockMessage::ChooseGenerator(choice_of(&synth()).unwrap())),
        );

        assert_eq!(unplayed(state(&app), track), BTreeMap::new());
        assert_eq!(app.instrument_pick(track).part, part("4"));
    }

    #[test]
    fn the_row_menu_copies_and_moves_the_selected_notes() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, clip) = two(&dir);
        let selected = state(&app).clips[&clip].as_midi().unwrap().part(part("1"));
        let selected = selected.notes.keys().copied().collect();
        roll(&mut app, PianoRollMessage::Select(selected));
        let count = |app: &App, number| {
            let midi = state(app).clips[&clip].as_midi().unwrap();
            midi.part(part(number)).notes.len()
        };

        let copy = InstrumentMessage::SendSelected {
            part: part("2"),
            copy: true,
        };
        list(&mut app, copy);
        assert_eq!((count(&app, "1"), count(&app, "2")), (1, 2));
        send(&mut app, Message::Undo);

        let selected = state(&app).clips[&clip].as_midi().unwrap().part(part("1"));
        let selected = selected.notes.keys().copied().collect();
        roll(&mut app, PianoRollMessage::Select(selected));
        let moved = InstrumentMessage::SendSelected {
            part: part("2"),
            copy: false,
        };
        list(&mut app, moved);
        assert_eq!((count(&app, "1"), count(&app, "2")), (0, 2));
    }
}
