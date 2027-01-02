//! The menu bar as data: what each menu holds, which items are enabled, and what they send.
//! Drawing lives in `menu_bar.rs`; nothing here knows about iced widgets.

use crate::dock::InsertAt;
use crate::groups::GroupMessage;
use crate::removal::Removal;
use crate::track_style::parent_choice;
use daw_core::{routing_targets, sends_from};
use daw_model::SubTrackId;
use daw_model::{
    ChainId, ClipId, DeviceCategory, DeviceId, DeviceKind, DeviceTarget, EditCommand, GainParams,
    GroupId, LayoutItem, MixerChannel, OutputTarget, ParametricEqParams, PartNumber, PlacementId,
    ProjectState, StockDevice, TrackId, TrackKind,
};
use iced::keyboard::{Key, Modifiers, key::Named};

use crate::app::{App, Message, Transport};
use crate::arrange_rows::RowKind;
use crate::context_menu::MenuSubject;
use crate::dialogs::DialogMessage;
use crate::dock::piano_roll::InstrumentMessage;
use crate::dock::piano_roll::instruments::{self, RenameTarget};
use crate::dock::piano_roll::shown_clip;
use crate::dock::{
    DockMessage, DockTab, add_beside, can_group, chain_of, generator_of, replaceable_generator,
    selected_device_slot, selected_devices, selected_effects, takes_container,
};
use crate::sub_tracks::{SubTrackMessage, sub_tracks_not_muted};

/// A key press, as the menus label it and `shortcut` recognises it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChordKey {
    Char(char),
    Space,
    Enter,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub key: ChordKey,
    pub command: bool,
    pub shift: bool,
}

impl Chord {
    const fn plain(key: ChordKey) -> Self {
        Self {
            key,
            command: false,
            shift: false,
        }
    }

    const fn command(key: ChordKey) -> Self {
        Self {
            key,
            command: true,
            shift: false,
        }
    }

    /// The text shown right-aligned in a menu, such as `Ctrl+Shift+Z`.
    pub fn label(&self) -> String {
        let mut label = String::new();
        if self.command {
            label.push_str("Ctrl+");
        }
        if self.shift {
            label.push_str("Shift+");
        }
        match self.key {
            ChordKey::Char(character) => label.push(character.to_ascii_uppercase()),
            ChordKey::Space => label.push_str("Space"),
            ChordKey::Enter => label.push_str("Enter"),
            ChordKey::Delete => label.push_str("Delete"),
        }
        label
    }
}

/// Every action that has a key. One table feeds the menu labels and `shortcut`, so a label
/// cannot advertise a key that does nothing. A command with two keys is labelled with its first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    NewProject,
    OpenProject,
    Save,
    SaveAs,
    ImportAudio,
    Export,
    Undo,
    Redo,
    Delete,
    AddAudioTrack,
    AddInstrumentTrack,
    Mute,
    Solo,
    Bypass,
    PlayStop,
    Loop,
    GoToStart,
    Record,
    TypingKeyboard,
}

pub const KEYED_COMMANDS: [(Command, Chord); 20] = [
    (Command::NewProject, Chord::command(ChordKey::Char('n'))),
    (Command::OpenProject, Chord::command(ChordKey::Char('o'))),
    (Command::Save, Chord::command(ChordKey::Char('s'))),
    (
        Command::SaveAs,
        Chord {
            key: ChordKey::Char('s'),
            command: true,
            shift: true,
        },
    ),
    (Command::ImportAudio, Chord::command(ChordKey::Char('i'))),
    (Command::Export, Chord::command(ChordKey::Char('e'))),
    (Command::Undo, Chord::command(ChordKey::Char('z'))),
    (
        Command::Redo,
        Chord {
            key: ChordKey::Char('z'),
            command: true,
            shift: true,
        },
    ),
    // The other common redo key on Windows and Linux.
    (Command::Redo, Chord::command(ChordKey::Char('y'))),
    (Command::Delete, Chord::plain(ChordKey::Delete)),
    (Command::AddAudioTrack, Chord::command(ChordKey::Char('t'))),
    (
        Command::AddInstrumentTrack,
        Chord {
            key: ChordKey::Char('t'),
            command: true,
            shift: true,
        },
    ),
    (Command::Mute, Chord::plain(ChordKey::Char('m'))),
    (Command::Solo, Chord::plain(ChordKey::Char('s'))),
    (Command::Bypass, Chord::plain(ChordKey::Char('b'))),
    (Command::PlayStop, Chord::plain(ChordKey::Space)),
    (Command::Loop, Chord::plain(ChordKey::Char('c'))),
    (Command::GoToStart, Chord::plain(ChordKey::Enter)),
    (Command::Record, Chord::plain(ChordKey::Char('r'))),
    (Command::TypingKeyboard, Chord::command(ChordKey::Char('k'))),
];

impl Command {
    pub fn message(self) -> Message {
        match self {
            Command::NewProject => Message::ShowNewProject,
            Command::OpenProject => Message::Dialog(DialogMessage::ChooseProject),
            Command::Save => Message::Save,
            Command::SaveAs => Message::SaveAs,
            Command::ImportAudio => Message::ImportAudio,
            Command::Export => Message::ShowExport,
            Command::Undo => Message::Undo,
            Command::Redo => Message::Redo,
            Command::Delete => Message::DeleteSelection,
            Command::AddAudioTrack => Message::AddTrack(TrackKind::Audio),
            Command::AddInstrumentTrack => Message::AddTrack(TrackKind::Instrument),
            Command::Mute => Message::ToggleMuteSelected,
            Command::Solo => Message::ToggleSoloSelected,
            Command::Bypass => Message::Dock(DockMessage::ToggleBypassSelected),
            Command::PlayStop => Message::Transport(Transport::TogglePlay),
            Command::Loop => Message::Transport(Transport::ToggleCycle),
            Command::GoToStart => Message::Transport(Transport::GoToStart),
            Command::Record => Message::Transport(Transport::ToggleRecord),
            Command::TypingKeyboard => Message::ToggleTypingKeyboard,
        }
    }

    pub fn chord(self) -> Chord {
        KEYED_COMMANDS
            .iter()
            .find(|(command, _)| *command == self)
            .map(|(_, chord)| *chord)
            .expect("every command has a row in KEYED_COMMANDS")
    }
}

/// The message for a key press, if some command has that key.
pub fn shortcut_message(key: &Key, modifiers: Modifiers) -> Option<Message> {
    if modifiers.alt() {
        return None;
    }
    let key = match key {
        Key::Named(Named::Space) => ChordKey::Space,
        Key::Named(Named::Enter) => ChordKey::Enter,
        Key::Named(Named::Delete | Named::Backspace) => ChordKey::Delete,
        Key::Character(text) => {
            let mut characters = text.chars();
            let first = characters.next()?;
            if characters.next().is_some() {
                return None;
            }
            ChordKey::Char(first.to_ascii_lowercase())
        }
        _ => return None,
    };
    let pressed = Chord {
        key,
        command: modifiers.command(),
        shift: modifiers.shift(),
    };
    KEYED_COMMANDS
        .iter()
        .find(|(_, chord)| *chord == pressed)
        .map(|(command, _)| command.message())
}

#[derive(Debug, Clone)]
pub struct Item {
    pub label: String,
    pub shortcut: Option<String>,
    /// `None` shows the item disabled.
    pub message: Option<Message>,
    pub checked: bool,
    /// Drawn in red: it removes something and asks nothing first.
    pub destructive: bool,
}

#[expect(
    clippy::large_enum_variant,
    reason = "a menu holds a few dozen entries and is rebuilt once per frame"
)]
#[derive(Debug, Clone)]
pub enum Entry {
    Item(Item),
    /// Disabled when none of its items is enabled.
    Submenu {
        label: &'static str,
        items: Vec<Item>,
    },
    Separator,
}

#[derive(Debug, Clone)]
pub struct Menu {
    pub title: &'static str,
    pub entries: Vec<Entry>,
}

fn item(label: impl Into<String>, message: Option<Message>) -> Item {
    Item {
        label: label.into(),
        shortcut: None,
        message,
        checked: false,
        destructive: false,
    }
}

fn keyed(label: impl Into<String>, command: Command, enabled: bool) -> Item {
    Item {
        label: label.into(),
        shortcut: Some(command.chord().label()),
        message: enabled.then(|| command.message()),
        checked: false,
        destructive: false,
    }
}

pub fn build(app: &App) -> Vec<Menu> {
    let Some(session) = app.session.as_ref() else {
        return vec![
            file_menu(app, false),
            Menu {
                title: "Edit",
                entries: vec![],
            },
            Menu {
                title: "Track",
                entries: vec![],
            },
            Menu {
                title: "Clip",
                entries: vec![],
            },
            Menu {
                title: "Device",
                entries: device_entries(None),
            },
            Menu {
                title: "Transport",
                entries: vec![],
            },
            help_menu(),
        ];
    };
    let selection = Selection::read(app, session.state());
    vec![
        file_menu(app, true),
        Menu {
            title: "Edit",
            entries: vec![
                Entry::Item(keyed("Undo", Command::Undo, session.can_undo())),
                Entry::Item(keyed("Redo", Command::Redo, session.can_redo())),
                Entry::Separator,
                Entry::Item(keyed(
                    "Delete",
                    Command::Delete,
                    selection.track.is_some()
                        || selection.group.is_some()
                        || selection.placement.is_some()
                        || !app.view.selected_placements.is_empty()
                        || selected_device_slot(app).is_some(),
                )),
            ],
        },
        track_menu(session.state(), &selection),
        clip_menu(&selection, session.state()),
        Menu {
            title: "Device",
            entries: device_entries(Some(app)),
        },
        transport_menu(app),
        help_menu(),
    ]
}

fn file_menu(app: &App, has_project: bool) -> Menu {
    let recovery = app.view.menu.as_ref().is_some_and(|menu| menu.can_recover);
    Menu {
        title: "File",
        entries: vec![
            Entry::Item(keyed("New Project…", Command::NewProject, true)),
            Entry::Item(keyed("Open Project…", Command::OpenProject, true)),
            Entry::Item(item(
                "Open Without Plugins…",
                Some(Message::Dialog(DialogMessage::ChooseProjectWithoutPlugins)),
            )),
            Entry::Separator,
            Entry::Item(keyed("Save", Command::Save, has_project)),
            Entry::Item(keyed("Save As…", Command::SaveAs, has_project)),
            Entry::Separator,
            Entry::Item(keyed("Import Audio…", Command::ImportAudio, has_project)),
            Entry::Item(item(
                "Import MIDI…",
                has_project.then_some(Message::ImportMidi),
            )),
            Entry::Item(keyed("Export Mix…", Command::Export, has_project)),
            Entry::Separator,
            Entry::Item(item(
                "Recover Unsaved Work…",
                recovery.then_some(Message::ShowRecover),
            )),
        ],
    }
}

/// What is selected, checked against the project so a stale id never reaches a menu.
struct Selection {
    /// The one selected track. `None` with several, which the one-track items do not act on.
    track: Option<TrackId>,
    /// How many tracks Group Track would take.
    tracks: usize,
    group: Option<GroupId>,
    placement: Option<PlacementId>,
}

impl Selection {
    fn read(app: &App, state: &ProjectState) -> Self {
        let selected = app
            .view
            .selected_track
            .filter(|id| state.tracks.contains_key(id));
        let several = app.view.selected_tracks.len();
        let track = selected.filter(|_| several == 0);
        let tracks = several.max(usize::from(selected.is_some()));
        let group = app
            .view
            .selected_group
            .filter(|id| state.groups.contains_key(id));
        let placement = app
            .view
            .selected_placement
            .filter(|id| state.placements.contains_key(id));
        Self {
            track,
            tracks,
            group,
            placement,
        }
    }
}

fn track_name(state: &ProjectState, id: TrackId) -> String {
    state.tracks[&id].name.clone()
}

/// Master and every bus `track` may output to, with the current one checked.
fn output_items(state: &ProjectState, track: TrackId) -> Vec<Item> {
    let current = state.tracks[&track].output;
    let choice = |label: String, output| Item {
        checked: current == output,
        ..item(
            label,
            Some(Message::Edit(EditCommand::TrackSetOutput { track, output })),
        )
    };
    let mut items = vec![choice(parent_choice(state, track), OutputTarget::Parent)];
    items.extend(
        routing_targets(state, MixerChannel::Track(track))
            .into_iter()
            .map(|bus| choice(track_name(state, bus), OutputTarget::Bus(bus))),
    );
    items
}

/// The buses `from` may still send to.
fn add_send_items(state: &ProjectState, from: TrackId) -> Vec<Item> {
    let channel = MixerChannel::Track(from);
    let sends = sends_from(state, channel);
    routing_targets(state, channel)
        .into_iter()
        .filter(|to| sends.iter().all(|send| send.to_bus != *to))
        .map(|to| {
            item(
                track_name(state, to),
                Some(Message::Edit(EditCommand::RoutingAddSend {
                    from: MixerChannel::Track(from),
                    to_bus: to,
                    gain_db: 0.0,
                    pre_fader: false,
                })),
            )
        })
        .collect()
}

fn remove_send_items(state: &ProjectState, from: TrackId) -> Vec<Item> {
    state
        .routing
        .sends
        .iter()
        .filter(|send| send.from == MixerChannel::Track(from))
        .map(|send| {
            item(
                track_name(state, send.to_bus),
                Some(Message::Edit(EditCommand::RoutingRemoveSend {
                    from: MixerChannel::Track(from),
                    to_bus: send.to_bus,
                })),
            )
        })
        .collect()
}

fn track_menu(state: &ProjectState, selection: &Selection) -> Menu {
    let selected = selection.track;
    let move_by = |step: isize| selected.and_then(|track| move_track(state, track, step));
    let output_items = selected.map_or_else(Vec::new, |track| output_items(state, track));
    let add_send_items = selected.map_or_else(Vec::new, |from| add_send_items(state, from));
    let remove_send_items = selected.map_or_else(Vec::new, |from| remove_send_items(state, from));

    Menu {
        title: "Track",
        entries: [
            vec![
                Entry::Item(item("New Track…", Some(Message::ShowAddTrack))),
                Entry::Item(keyed("Add Audio Track", Command::AddAudioTrack, true)),
                Entry::Item(keyed(
                    "Add Instrument Track",
                    Command::AddInstrumentTrack,
                    true,
                )),
                Entry::Item(rename_track(selected)),
                Entry::Separator,
                Entry::Item(group_tracks(selection.tracks)),
                Entry::Item(item("Add Group", Some(Message::Groups(GroupMessage::Add)))),
                Entry::Item(ungroup(
                    selection
                        .group
                        .or_else(|| selected.and_then(|track| state.group_of(track))),
                )),
                Entry::Separator,
            ],
            sub_track_entries(state, selected),
            vec![
                Entry::Separator,
                Entry::Item(item("Move Track Up", move_by(-1))),
                Entry::Item(item("Move Track Down", move_by(1))),
                Entry::Separator,
                Entry::Submenu {
                    label: "Output",
                    items: output_items,
                },
                Entry::Submenu {
                    label: "Add Send",
                    items: add_send_items,
                },
                Entry::Submenu {
                    label: "Remove Send",
                    items: remove_send_items,
                },
                Entry::Separator,
                Entry::Item(keyed(
                    "Mute",
                    Command::Mute,
                    selected.is_some() || selection.group.is_some(),
                )),
                Entry::Item(keyed(
                    "Solo",
                    Command::Solo,
                    selected.is_some() || selection.group.is_some(),
                )),
                Entry::Separator,
                Entry::Item(delete_track(selected)),
            ],
        ]
        .concat(),
    }
}

fn rename_track(track: Option<TrackId>) -> Item {
    let message = track.map(|track| Message::RenameStart(RowKind::Track(track)));
    item("Rename Track…", message)
}

fn delete_track(track: Option<TrackId>) -> Item {
    let message = track.map(|track| Message::Remove(Removal::Track(track)));
    item("Delete Track", message)
}

fn group_tracks(count: usize) -> Item {
    let label = if count > 1 {
        format!("Group {count} Tracks")
    } else {
        "Group Track".to_owned()
    };
    let message = (count > 0).then_some(Message::Groups(GroupMessage::GroupSelection));
    item(label, message)
}

fn ungroup(group: Option<GroupId>) -> Item {
    let message = group.map(|group| Message::Groups(GroupMessage::Ungroup(group)));
    item("Ungroup", message)
}

/// Where `index` goes `step` places on in a list of `len`, or `None` past either end.
fn stepped(index: usize, step: isize, len: usize) -> Option<usize> {
    index
        .checked_add_signed(step)
        .filter(|target| *target < len)
}

/// Moving `track` one place in its group, or among the loose tracks and the groups.
fn move_track(state: &ProjectState, track: TrackId, step: isize) -> Option<Message> {
    let group = state.group_of(track);
    let index = match group {
        Some(group) => {
            let tracks = &state.groups[&group].tracks;
            let at = tracks.iter().position(|id| *id == track)?;
            stepped(at, step, tracks.len())
        }
        None => {
            let wanted = LayoutItem::Track(track);
            let at = state.layout.iter().position(|item| *item == wanted)?;
            stepped(at, step, state.layout.len())
        }
    }?;
    Some(Message::Edit(EditCommand::TrackMove {
        track,
        index,
        group,
    }))
}

/// The menu of a right-clicked group header. The click selected the group.
fn group_header_entries(state: &ProjectState, group: GroupId) -> Vec<Entry> {
    let Some(found) = state.groups.get(&group) else {
        return Vec::new();
    };
    let wanted = LayoutItem::Group(group);
    let at = state.layout.iter().position(|item| *item == wanted);
    let move_by = |step: isize| {
        let index = stepped(at?, step, state.layout.len())?;
        Some(Message::Edit(EditCommand::GroupMove { group, index }))
    };
    let mixer = |label: &str, command, on: bool, mute, solo| Item {
        checked: on,
        shortcut: Some(Command::chord(command).label()),
        ..item(
            label,
            Some(Message::Edit(EditCommand::GroupSetMixer {
                group,
                gain_db: None,
                pan: None,
                mute,
                solo,
            })),
        )
    };
    let rename = Message::RenameStart(RowKind::Group(group));
    let delete = Message::Groups(GroupMessage::Delete(group));
    vec![
        Entry::Item(item("Rename Group\u{2026}", Some(rename))),
        Entry::Separator,
        Entry::Item(mixer(
            "Mute",
            Command::Mute,
            found.mute,
            Some(!found.mute),
            None,
        )),
        Entry::Item(mixer(
            "Solo",
            Command::Solo,
            found.solo,
            None,
            Some(!found.solo),
        )),
        Entry::Separator,
        Entry::Item(item("Move Up", move_by(-1))),
        Entry::Item(item("Move Down", move_by(1))),
        Entry::Separator,
        Entry::Item(ungroup(Some(group))),
        Entry::Item(Item {
            destructive: true,
            ..item("Delete Group and Tracks", Some(delete))
        }),
    ]
}

/// The sub-track items of a track, for the Track menu and the header's right-click.
fn sub_track_entries(state: &ProjectState, track: Option<TrackId>) -> Vec<Entry> {
    let send = |message: fn(TrackId) -> SubTrackMessage| {
        track.map(|track| Message::SubTracks(message(track)))
    };
    let mutable = track.filter(|track| sub_tracks_not_muted(state, *track).next().is_some());
    vec![
        Entry::Item(item("Add Sub-Track", send(SubTrackMessage::Add))),
        Entry::Item(item(
            "Move Overlapping Clips to Sub-Tracks",
            send(SubTrackMessage::Spread),
        )),
        Entry::Item(item(
            "Mute All Sub-Tracks",
            mutable.map(|track| Message::SubTracks(SubTrackMessage::MuteAll(track))),
        )),
    ]
}

/// The menu of a right-clicked track header. The click selected the track, or kept the
/// `selected` several it is one of.
fn track_header_entries(state: &ProjectState, track: TrackId, several: usize) -> Vec<Entry> {
    if !state.tracks.contains_key(&track) {
        return Vec::new();
    }
    let selected = Some(track);
    let group = vec![Entry::Item(group_tracks(several.max(1))), Entry::Separator];
    // With several, only what acts on all of them is on.
    if several > 1 {
        let off = |label: &str| Entry::Item(item(label, None));
        let rest = vec![
            off("Rename Track\u{2026}"),
            off("Add Sub-Track"),
            off("Delete Track"),
        ];
        return [group, rest].concat();
    }
    [
        group,
        vec![Entry::Item(rename_track(selected))],
        sub_track_entries(state, selected),
        vec![
            Entry::Separator,
            Entry::Item(item("Move Track Up", move_track(state, track, -1))),
            Entry::Item(item("Move Track Down", move_track(state, track, 1))),
            Entry::Separator,
            Entry::Item(keyed("Mute", Command::Mute, true)),
            Entry::Item(keyed("Solo", Command::Solo, true)),
            Entry::Separator,
            Entry::Item(delete_track(selected)),
        ],
    ]
    .concat()
}

/// The menu of a right-clicked sub-track header.
fn sub_track_header_entries(state: &ProjectState, sub_track: SubTrackId) -> Vec<Entry> {
    let (Some(found), Some(track)) = (
        state.sub_tracks.get(&sub_track),
        state.track_of_sub_track(sub_track),
    ) else {
        return Vec::new();
    };
    let rows = &state.tracks[&track].sub_tracks;
    let index = rows.iter().position(|id| *id == sub_track);
    let move_by = |step: isize| {
        let target = index?
            .checked_add_signed(step)
            .filter(|target| *target < rows.len())?;
        Some(Message::Edit(EditCommand::SubTrackMove {
            sub_track,
            index: target,
        }))
    };
    let mixer = |label: &str, on: bool, mute, solo| Item {
        checked: on,
        ..item(
            label,
            Some(Message::Edit(EditCommand::SubTrackSetMixer {
                sub_track,
                gain_db: None,
                mute,
                solo,
            })),
        )
    };
    let rename = Message::RenameStart(RowKind::SubTrack(sub_track));
    let delete = Message::SubTracks(SubTrackMessage::Delete(sub_track));
    vec![
        Entry::Item(item("Rename\u{2026}", Some(rename))),
        Entry::Separator,
        Entry::Item(mixer("Mute", found.mute, Some(!found.mute), None)),
        Entry::Item(mixer("Solo", found.solo, None, Some(!found.solo))),
        Entry::Separator,
        Entry::Item(item("Move Up", move_by(-1))),
        Entry::Item(item("Move Down", move_by(1))),
        Entry::Separator,
        Entry::Item(Item {
            destructive: true,
            ..item("Delete Sub-Track", Some(delete))
        }),
    ]
}

fn accepts(state: &ProjectState, track: TrackId, clip: ClipId) -> bool {
    state.tracks[&track].kind.accepts(&state.clips[&clip])
}

fn clip_menu(selection: &Selection, state: &ProjectState) -> Menu {
    let placement = selection.placement.map(|id| (id, &state.placements[&id]));

    let move_items = placement.map_or_else(Vec::new, |(id, current)| {
        state
            .tracks_in_order()
            .into_iter()
            .filter(|track| *track != current.track && accepts(state, *track, current.clip))
            .map(|track| {
                item(
                    state.tracks[&track].name.clone(),
                    Some(Message::Edit(EditCommand::PlacementMove {
                        placement: id,
                        start: current.range.start,
                        track: Some(track),
                        sub_track: None,
                    })),
                )
            })
            .collect()
    });
    let place = placement
        .zip(selection.track)
        .filter(|((_, current), track)| accepts(state, *track, current.clip))
        .map(|_| Message::PlaceOnSelectedTrack);
    // The Editor tab holds both the trim handles and the gain line.
    let open_editor = placement.map(|_| Message::Dock(DockMessage::Tab(DockTab::Editor)));

    Menu {
        title: "Clip",
        entries: vec![
            Entry::Item(item("Place on Selected Track", place)),
            Entry::Submenu {
                label: "Move to Track",
                items: move_items,
            },
            Entry::Item(item(
                "Remove from Track",
                placement
                    .map(|(id, _)| Message::Edit(EditCommand::PlacementRemove { placement: id })),
            )),
            Entry::Separator,
            Entry::Item(item("Trim…", open_editor.clone())),
            Entry::Item(item("Clip Gain…", open_editor)),
            Entry::Separator,
            Entry::Item(item(
                "Delete Clip",
                placement.map(|(_, found)| Message::DeleteClip(found.clip)),
            )),
        ],
    }
}

/// The Device menu. `app` is `None` when no project is open, which disables every item.
fn device_entries(app: Option<&App>) -> Vec<Entry> {
    let gain = StockDevice::Gain(GainParams::default());
    let eq = StockDevice::ParametricEq(ParametricEqParams::default());
    let add = |label: &str, target: Option<DeviceTarget>, device: StockDevice| {
        let message = target.map(|target| {
            let at = target.into();
            Message::Dock(DockMessage::AddDevice { at, device })
        });
        item(label, message)
    };
    // The chain of the selected device, or else the track's or the master's.
    let shown = app.and_then(|app| {
        let owner = selected_device_slot(app).map(|slot| slot.owner);
        owner.or(app.view.dock_target)
    });
    let master = app.map(|_| DeviceTarget::Master);
    // The generator of the dock's chain, if it has one: it takes the first place.
    let generator = app.and_then(|app| {
        let state = app.session.as_ref()?.state();
        generator_of(state, shown?)
    });
    let slot = app.and_then(selected_device_slot);
    // Only effects move or go away, and none goes ahead of the generator.
    let slot = slot.filter(|slot| generator != Some(slot.device));
    let first_effect = usize::from(generator.is_some());
    let move_by = |step: isize| -> Option<Message> {
        let slot = slot?;
        slot.index
            .checked_add_signed(step)
            .filter(|index| (first_effect..slot.chain_len).contains(index))?;
        Some(Message::Dock(DockMessage::MoveSelected(step)))
    };
    let selected = app.and_then(selected_device_slot).map(|slot| slot.device);
    let several = app.is_some_and(|app| selected_effects(app).len() > 1);
    let removable = slot.map(|slot| slot.device);
    let changeable = app.and_then(|app| {
        let state = app.session.as_ref()?.state();
        replaceable_generator(state, shown?).and(shown)
    });
    let change = changeable.map(|shown| Message::Dock(DockMessage::OpenGeneratorPicker(shown)));
    vec![
        Entry::Item(item("Change Instrument…", change)),
        Entry::Separator,
        Entry::Item(add("Add Gain", shown, gain.clone())),
        Entry::Item(add("Add Parametric EQ", shown, eq.clone())),
        Entry::Submenu {
            label: "Add to Master",
            items: vec![add("Gain", master, gain), add("Parametric EQ", master, eq)],
        },
        Entry::Separator,
        Entry::Item(keyed("Bypass", Command::Bypass, selected.is_some())),
        Entry::Item(item("Move Earlier", move_by(-1).filter(|_| !several))),
        Entry::Item(item("Move Later", move_by(1).filter(|_| !several))),
        Entry::Separator,
        Entry::Item(item("Group into Container", app.and_then(group_message))),
        Entry::Item(item(
            "Insert Effect Container",
            app.and_then(insert_message),
        )),
        Entry::Item(item("Unwrap", app.and_then(unwrap_message))),
        Entry::Separator,
        Entry::Item(item(
            "Delete Device",
            removable.map(|_| Message::Dock(DockMessage::DeleteSelected)),
        )),
    ]
}

fn group_message(app: &App) -> Option<Message> {
    can_group(app).then_some(Message::Dock(DockMessage::GroupSelected))
}

fn insert_message(app: &App) -> Option<Message> {
    let slot = selected_device_slot(app)?;
    let state = app.session.as_ref()?.state();
    let any = !selected_effects(app).is_empty();
    let allowed = any && takes_container(state, slot.owner);
    allowed.then_some(Message::Dock(DockMessage::InsertContainer))
}

/// Only a container with one chain left can be unwrapped.
fn unwrap_message(app: &App) -> Option<Message> {
    let [device] = selected_devices(app)[..] else {
        return None;
    };
    let found = app.session.as_ref()?.state().devices.get(&device)?;
    let DeviceKind::Container(container) = &found.kind else {
        return None;
    };
    (container.chains.len() == 1).then_some(Message::Dock(DockMessage::UnwrapSelected))
}

/// The menu of a device's card. The card is selected, alone or as part of a range.
fn card_entries(app: &App, device: DeviceId) -> Vec<Entry> {
    let Some(session) = app.session.as_ref() else {
        return Vec::new();
    };
    let Some(found) = session.state().devices.get(&device) else {
        return Vec::new();
    };
    let is_container = matches!(found.kind, DeviceKind::Container(_));
    let dock = |message| Some(Message::Dock(message));
    let bypass = Entry::Item(keyed("Bypass", Command::Bypass, true));
    let rename = Entry::Item(item(
        "Rename\u{2026}",
        dock(DockMessage::RenameStart(device)),
    ));
    let unwrap = Entry::Item(item("Unwrap", unwrap_message(app)));
    let fold = if app.view.folded_containers.contains(&device) {
        "Unfold"
    } else {
        "Fold"
    };
    let fold = Entry::Item(item(fold, dock(DockMessage::ToggleFold(device))));
    if found.category() == DeviceCategory::Generator {
        let add = add_beside(session.state(), device);
        let mut entries: Vec<Entry> = add
            .map(|add| Entry::Item(item("Add Instrument\u{2026}", Some(Message::Dock(add)))))
            .into_iter()
            .collect();
        if is_container {
            let mixer = app.view.mixer_containers.contains(&device);
            let view = |label: &str, as_mixer: bool| {
                let message = dock(DockMessage::SetMixerView(device, as_mixer));
                Entry::Item(Item {
                    checked: mixer == as_mixer,
                    ..item(label, message)
                })
            };
            let views = [view("Rack", false), view("Mixer", true)];
            entries.extend([bypass, fold, unwrap, rename]);
            entries.extend(views);
        } else {
            let change = Entry::Item(item(
                "Change Instrument\u{2026}",
                selected_device_slot(app)
                    .and_then(|slot| dock(DockMessage::OpenGeneratorPicker(slot.owner))),
            ));
            entries.extend([change, bypass, rename]);
        }
        return entries;
    }
    let step = |by: isize| {
        let slot = selected_device_slot(app)?;
        let index = slot.index.checked_add_signed(by)?;
        let chain = chain_of(session.state(), slot.owner)?;
        let target = session.state().devices.get(chain.get(index)?)?;
        // Nothing goes ahead of the instrument.
        let allowed = target.category() == DeviceCategory::Effect;
        (allowed && selected_effects(app).len() == 1)
            .then_some(Message::Dock(DockMessage::MoveSelected(by)))
    };
    let mut entries = vec![bypass];
    // Neither is offered where it would put a container inside another one.
    let contain = [
        ("Group into Container", group_message(app)),
        ("Insert Effect Container", insert_message(app)),
    ];
    entries.extend(
        contain
            .into_iter()
            .filter(|(_, message)| message.is_some())
            .map(|(label, message)| Entry::Item(item(label, message))),
    );
    if is_container {
        let split = app.view.split_containers.contains(&device);
        let view = |label: &str, as_split: bool| {
            let message = dock(DockMessage::SetSplitView(device, as_split));
            Entry::Item(Item {
                checked: split == as_split,
                ..item(label, message)
            })
        };
        entries.extend([
            fold,
            unwrap,
            view("Nested rack", false),
            view("Signal split", true),
        ]);
    }
    entries.extend([
        rename,
        Entry::Item(item("Move Earlier", step(-1))),
        Entry::Item(item("Move Later", step(1))),
        Entry::Separator,
        Entry::Item(Item {
            shortcut: Some("Del".to_owned()),
            ..item("Delete Device", dock(DockMessage::DeleteSelected))
        }),
    ]);
    entries
}

/// The menu of a chain's row on a container's card.
fn chain_entries(app: &App, chain: ChainId) -> Vec<Entry> {
    let Some(state) = app.session.as_ref().map(|session| session.state()) else {
        return Vec::new();
    };
    let found = state.container_of(chain).and_then(|container| {
        match &state.devices.get(&container)?.kind {
            DeviceKind::Container(found) => Some((container, found)),
            _ => None,
        }
    });
    let (Some((container, found)), Some(details)) = (found, state.chains.get(&chain)) else {
        return Vec::new();
    };
    let Some(at) = found.chains.iter().position(|id| *id == chain) else {
        return Vec::new();
    };
    let dock = |message| Some(Message::Dock(message));
    let entry = |label: &str, message| Entry::Item(item(label, message));
    let target = DeviceTarget::Chain(chain);
    let mut entries = vec![entry(
        "Rename\u{2026}",
        Some(Message::Instrument(InstrumentMessage::Rename(
            RenameTarget::Chain(chain),
        ))),
    )];
    if generator_of(state, target).is_some() {
        let change = replaceable_generator(state, target)
            .and_then(|_| dock(DockMessage::OpenGeneratorPicker(target)));
        entries.push(entry("Change Instrument\u{2026}", change));
    }
    // Only the chains of a track's own instrument container have a part.
    if details.part.is_some() && state.track_of_device(container).is_some() {
        let shared = found
            .chains
            .iter()
            .filter_map(|id| state.chains.get(id))
            .filter(|other| other.part == details.part)
            .count()
            > 1;
        // Only an old project, or `arc`, makes chains that share a part.
        if shared {
            let stop = dock(DockMessage::StopLayering(chain));
            entries.push(entry("Stop Layering", stop));
        }
    }
    let step = |by| Message::Dock(DockMessage::MoveChain { chain, by });
    let last = found.chains.len() - 1;
    let remove = (last > 0).then_some(Message::Dock(DockMessage::RemoveChain(chain)));
    entries.extend([
        Entry::Separator,
        entry("Move Up", (at > 0).then(|| step(-1))),
        entry("Move Down", (at < last).then(|| step(1))),
        Entry::Separator,
        entry("Remove", remove),
    ]);
    entries
}

/// What "+ Add chain" can start a chain with.
fn new_chain_entries(container: DeviceId) -> Vec<Entry> {
    let dock = |label: &str, message| Entry::Item(item(label, Some(Message::Dock(message))));
    let with = |label, device| dock(label, DockMessage::AddChain(container, device));
    vec![
        with("Empty Chain", None),
        Entry::Separator,
        with(
            "Chain with Gain",
            Some(StockDevice::Gain(GainParams::default())),
        ),
        with(
            "Chain with Parametric EQ",
            Some(StockDevice::ParametricEq(ParametricEqParams::default())),
        ),
        dock(
            "Chain with Plugin\u{2026}",
            DockMessage::NewPluginChain(container),
        ),
    ]
}

/// What a + in the row of cards adds.
fn add_to_entries(app: &App, at: InsertAt) -> Vec<Entry> {
    let dock = |label: &str, message| Entry::Item(item(label, Some(Message::Dock(message))));
    let add = |label, device| dock(label, DockMessage::AddDevice { at, device });
    let mut entries = vec![
        add("Add Gain", StockDevice::Gain(GainParams::default())),
        add(
            "Add Parametric EQ",
            StockDevice::ParametricEq(ParametricEqParams::default()),
        ),
        dock("Add Plugin\u{2026}", DockMessage::OpenPluginBrowser(at)),
    ];
    let state = app.session.as_ref().map(|session| session.state());
    if state.is_some_and(|state| takes_container(state, at.target)) {
        entries.push(dock("Add Effect Container", DockMessage::AddContainer(at)));
    }
    entries
}

pub(crate) fn context_entries(app: &App, subject: MenuSubject) -> Vec<Entry> {
    match subject {
        MenuSubject::Device(device) => return card_entries(app, device),
        MenuSubject::Chain(chain) => return chain_entries(app, chain),
        MenuSubject::AddTo(at) => return add_to_entries(app, at),
        MenuSubject::NewChain(container) => return new_chain_entries(container),
        MenuSubject::Track(track) => {
            return app.session.as_ref().map_or_else(Vec::new, |session| {
                track_header_entries(session.state(), track, app.view.selected_tracks.len())
            });
        }
        MenuSubject::SubTrack(sub_track) => {
            return app.session.as_ref().map_or_else(Vec::new, |session| {
                sub_track_header_entries(session.state(), sub_track)
            });
        }
        MenuSubject::Group(group) => {
            return app.session.as_ref().map_or_else(Vec::new, |session| {
                group_header_entries(session.state(), group)
            });
        }
        MenuSubject::Instrument(_) | MenuSubject::Unplayed(_) | MenuSubject::Notes => {}
    }
    if !app.piano_roll_is_shown() {
        return Vec::new();
    }
    let (Some(session), Some(shown)) = (app.session.as_ref(), shown_clip(app)) else {
        return Vec::new();
    };
    let state = session.state();
    match subject {
        MenuSubject::Instrument(part) => instrument_entries(state, shown.track, part, |part| {
            app.selected_would_move(part)
        }),
        MenuSubject::Unplayed(part) => unplayed_entries(state, shown.track, part),
        MenuSubject::Notes => note_entries(app, state, shown.track),
        MenuSubject::Device(_)
        | MenuSubject::Chain(_)
        | MenuSubject::AddTo(_)
        | MenuSubject::NewChain(_)
        | MenuSubject::Track(_)
        | MenuSubject::SubTrack(_)
        | MenuSubject::Group(_) => Vec::new(),
    }
}

/// The menu of the selected notes.
fn note_entries(app: &App, state: &ProjectState, track: TrackId) -> Vec<Entry> {
    let rows = instruments::rows(state, track);
    let to = |copy: bool| {
        let others = rows.iter().filter(|_| rows.len() > 1);
        others
            .filter(|row| app.selected_would_move(row.part))
            .map(|row| {
                let message = InstrumentMessage::SendSelected {
                    part: row.part,
                    copy,
                };
                item(row.name.clone(), Some(Message::Instrument(message)))
            })
            .collect()
    };
    let delete = Item {
        shortcut: Some("Del".to_owned()),
        ..item("Delete Notes", Some(Message::DeleteSelection))
    };
    vec![
        Entry::Submenu {
            label: "Move to",
            items: to(false),
        },
        Entry::Submenu {
            label: "Copy to",
            items: to(true),
        },
        Entry::Separator,
        Entry::Item(delete),
    ]
}

/// The menu of a "No instrument" row.
fn unplayed_entries(state: &ProjectState, track: TrackId, part: PartNumber) -> Vec<Entry> {
    if !instruments::unplayed(state, track).contains_key(&part) {
        return Vec::new();
    }
    let send = |message| Some(Message::Instrument(message));
    let targets = instruments::rows(state, track)
        .into_iter()
        .map(|row| {
            let message = InstrumentMessage::MoveUnplayed {
                from: part,
                to: row.part,
            };
            item(row.name, send(message))
        })
        .collect();
    vec![
        Entry::Item(item(
            "Add Instrument\u{2026}",
            send(InstrumentMessage::AddFor(part)),
        )),
        Entry::Submenu {
            label: "Move Notes to",
            items: targets,
        },
        Entry::Separator,
        Entry::Item(item(
            "Delete Notes",
            send(InstrumentMessage::DeleteUnplayed(part)),
        )),
    ]
}

/// The menu of one row of the piano roll's instrument list. A row of chains that share a part names
/// each chain where an item is about one of them.
pub(crate) fn instrument_entries(
    state: &ProjectState,
    track: TrackId,
    part: PartNumber,
    can_send: impl Fn(PartNumber) -> bool,
) -> Vec<Entry> {
    let rows = instruments::rows(state, track);
    let Some(row) = rows.iter().find(|row| row.part == part) else {
        return Vec::new();
    };
    let send = Message::Instrument;
    let container = instruments::instrument_container(state, track);
    let can_remove = container.is_some_and(|(_, found)| found.chains.len() > 1);
    // One item, or one per chain of a shared row.
    let per_chain = |label: &'static str,
                     submenu: &'static str,
                     message: &dyn Fn(ChainId) -> Option<Message>| {
        if let [chain] = row.chains[..] {
            return Entry::Item(item(label, message(chain)));
        }
        let items = row
            .chains
            .iter()
            .filter_map(|id| Some(item(state.chains.get(id)?.name.clone(), message(*id))))
            .collect();
        Entry::Submenu {
            label: submenu,
            items,
        }
    };
    let changeable = |target| {
        replaceable_generator(state, target)
            .map(|_| send(InstrumentMessage::ChangeInstrument(target)))
    };
    // A plain instrument has no chain: its items are about the device and the track.
    let (rename, change, stop_layering, remove) = if row.chains.is_empty() {
        let device = state
            .tracks
            .get(&track)
            .and_then(|track| track.device_chain.first());
        let rename =
            device.map(|&device| send(InstrumentMessage::Rename(RenameTarget::Device(device))));
        (
            Entry::Item(item("Rename\u{2026}", rename)),
            Entry::Item(item(
                "Change Instrument\u{2026}",
                changeable(DeviceTarget::Track(track)),
            )),
            None,
            Entry::Item(item("Remove Instrument", None)),
        )
    } else {
        let shared = row.chains.len() > 1;
        (
            per_chain("Rename\u{2026}", "Rename", &|chain| {
                Some(send(InstrumentMessage::Rename(RenameTarget::Chain(chain))))
            }),
            per_chain("Change Instrument\u{2026}", "Change Instrument", &|chain| {
                changeable(DeviceTarget::Chain(chain))
            }),
            shared.then(|| {
                per_chain("Stop Layering", "Stop Layering", &|chain| {
                    Some(send(InstrumentMessage::StopLayering(chain)))
                })
            }),
            per_chain("Remove Instrument", "Remove Instrument", &|chain| {
                can_remove.then(|| send(InstrumentMessage::Remove(chain)))
            }),
        )
    };
    let toggle = |label: &str, on: bool, message: InstrumentMessage| {
        Entry::Item(Item {
            checked: on,
            ..item(label, Some(send(message)))
        })
    };
    let move_item = |label: &str, can: bool, message: InstrumentMessage| {
        Entry::Item(item(label, can.then(|| send(message))))
    };
    let send_here = |label: &str, copy: bool| {
        let message = InstrumentMessage::SendSelected { part, copy };
        Entry::Item(item(label, can_send(part).then(|| send(message))))
    };
    let mut entries = vec![
        rename,
        change,
        Entry::Separator,
        send_here("Move Selected Notes Here", false),
        send_here("Copy Selected Notes Here", true),
        Entry::Separator,
    ];
    if let Some(stop_layering) = stop_layering {
        entries.extend([stop_layering, Entry::Separator]);
    }
    entries.extend([
        toggle("Mute", row.mute, InstrumentMessage::ToggleMute(part)),
        toggle("Solo", row.solo, InstrumentMessage::ToggleSolo(part)),
        Entry::Separator,
        move_item("Move Up", row.number > 1, InstrumentMessage::MoveUp(part)),
        move_item(
            "Move Down",
            row.number < rows.len(),
            InstrumentMessage::MoveDown(part),
        ),
        Entry::Separator,
        remove,
    ]);
    entries
}

fn help_menu() -> Menu {
    let about = item("About Arc Studio", Some(Message::ShowAbout));
    Menu {
        title: "Help",
        entries: vec![Entry::Item(about)],
    }
}

fn transport_menu(app: &App) -> Menu {
    let play_label = if app.is_playing() { "Stop" } else { "Play" };
    let record_label = if app.is_recording() {
        "Stop Recording"
    } else {
        "Record"
    };
    let loop_item = Item {
        checked: app.is_looping(),
        ..keyed("Loop", Command::Loop, true)
    };
    let typing_item = Item {
        checked: app.typing.on,
        ..keyed("Typing Keyboard", Command::TypingKeyboard, true)
    };
    Menu {
        title: "Transport",
        entries: vec![
            Entry::Item(keyed(play_label, Command::PlayStop, true)),
            Entry::Item(keyed(record_label, Command::Record, true)),
            Entry::Item(loop_item),
            Entry::Item(keyed("Go to Start", Command::GoToStart, true)),
            Entry::Item(typing_item),
            Entry::Separator,
            Entry::Item(item("Tempo…", Some(Message::FocusTempo))),
            Entry::Item(item("Time Signature…", Some(Message::FocusSignature))),
            Entry::Separator,
            Entry::Item(item("Audio Output…", Some(Message::ShowAudioOutput))),
        ],
    }
}
