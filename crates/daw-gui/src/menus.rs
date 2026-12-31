//! The menu bar as data: what each menu holds, which items are enabled, and what they send.
//! Drawing lives in `menu_bar.rs`; nothing here knows about iced widgets.

use daw_core::{routing_targets, sends_from};
use daw_model::{
    ClipId, DeviceTarget, EditCommand, GainParams, OutputTarget, ParametricEqParams, PlacementId,
    ProjectState, StockDevice, TrackId, TrackKind,
};
use iced::keyboard::{Key, Modifiers, key::Named};

use crate::app::{App, Message, Transport};
use crate::dialogs::DialogMessage;
use crate::dock::{
    DockMessage, DockTab, generator_of, replaceable_generator, selected_device_slot,
};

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
    }
}

fn keyed(label: impl Into<String>, command: Command, enabled: bool) -> Item {
    Item {
        label: label.into(),
        shortcut: Some(command.chord().label()),
        message: enabled.then(|| command.message()),
        checked: false,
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
    track: Option<TrackId>,
    track_index: Option<usize>,
    placement: Option<PlacementId>,
}

impl Selection {
    fn read(app: &App, state: &ProjectState) -> Self {
        let track = app
            .view
            .selected_track
            .filter(|id| state.tracks.contains_key(id));
        let track_index = track.and_then(|id| state.track_order.iter().position(|t| *t == id));
        let placement = app
            .view
            .selected_placement
            .filter(|id| state.placements.contains_key(id));
        Self {
            track,
            track_index,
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
    let mut items = vec![choice("Master".to_owned(), OutputTarget::Master)];
    items.extend(
        routing_targets(state, track)
            .into_iter()
            .map(|bus| choice(track_name(state, bus), OutputTarget::Bus(bus))),
    );
    items
}

/// The buses `from` may still send to.
fn add_send_items(state: &ProjectState, from: TrackId) -> Vec<Item> {
    let sends = sends_from(state, from);
    routing_targets(state, from)
        .into_iter()
        .filter(|to| sends.iter().all(|send| send.to_bus != *to))
        .map(|to| {
            item(
                track_name(state, to),
                Some(Message::Edit(EditCommand::RoutingAddSend {
                    from_track: from,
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
        .filter(|send| send.from_track == from)
        .map(|send| {
            item(
                track_name(state, send.to_bus),
                Some(Message::Edit(EditCommand::RoutingRemoveSend {
                    from_track: from,
                    to_bus: send.to_bus,
                })),
            )
        })
        .collect()
}

fn track_menu(state: &ProjectState, selection: &Selection) -> Menu {
    let selected = selection.track;
    let track_count = state.track_order.len();

    let move_by = |step: isize| -> Option<Message> {
        let (track, index) = (selected?, selection.track_index?);
        let target = index
            .checked_add_signed(step)
            .filter(|t| *t < track_count)?;
        Some(Message::Edit(EditCommand::TrackMove {
            track,
            index: target,
        }))
    };
    let output_items = selected.map_or_else(Vec::new, |track| output_items(state, track));
    let add_send_items = selected.map_or_else(Vec::new, |from| add_send_items(state, from));
    let remove_send_items = selected.map_or_else(Vec::new, |from| remove_send_items(state, from));

    Menu {
        title: "Track",
        entries: vec![
            Entry::Item(item("New Track…", Some(Message::ShowAddTrack))),
            Entry::Item(keyed("Add Audio Track", Command::AddAudioTrack, true)),
            Entry::Item(keyed(
                "Add Instrument Track",
                Command::AddInstrumentTrack,
                true,
            )),
            Entry::Item(item("Rename Track…", selected.map(Message::RenameStart))),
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
            Entry::Item(keyed("Mute", Command::Mute, selected.is_some())),
            Entry::Item(keyed("Solo", Command::Solo, selected.is_some())),
            Entry::Separator,
            Entry::Item(item(
                "Delete Track",
                selected.map(|track| Message::Edit(EditCommand::TrackRemove { track })),
            )),
        ],
    }
}

fn accepts(state: &ProjectState, track: TrackId, clip: ClipId) -> bool {
    state.tracks[&track].kind.accepts(&state.clips[&clip])
}

fn clip_menu(selection: &Selection, state: &ProjectState) -> Menu {
    let placement = selection.placement.map(|id| (id, &state.placements[&id]));

    let move_items = placement.map_or_else(Vec::new, |(id, current)| {
        state
            .track_order
            .iter()
            .copied()
            .filter(|track| *track != current.track && accepts(state, *track, current.clip))
            .map(|track| {
                item(
                    state.tracks[&track].name.clone(),
                    Some(Message::Edit(EditCommand::PlacementMove {
                        placement: id,
                        start: current.range.start,
                        track: Some(track),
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
        let message = target.map(|target| Message::Dock(DockMessage::AddDevice { target, device }));
        item(label, message)
    };
    let dock_target = app.and_then(|app| app.view.dock_target);
    let master = app.map(|_| DeviceTarget::Master);
    // The generator of the dock's chain, if it has one: it takes the first place.
    let generator = app.and_then(|app| {
        let state = app.session.as_ref()?.state();
        generator_of(state, app.view.dock_target?)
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
    let removable = slot.map(|slot| slot.device);
    let changeable = app.and_then(|app| {
        let state = app.session.as_ref()?.state();
        replaceable_generator(state, app.view.dock_target?)
    });
    let change = changeable.map(|_| Message::Dock(DockMessage::OpenGeneratorPicker));
    vec![
        Entry::Item(item("Change Instrument…", change)),
        Entry::Separator,
        Entry::Item(add("Add Gain", dock_target, gain.clone())),
        Entry::Item(add("Add Parametric EQ", dock_target, eq.clone())),
        Entry::Submenu {
            label: "Add to Master",
            items: vec![add("Gain", master, gain), add("Parametric EQ", master, eq)],
        },
        Entry::Separator,
        Entry::Item(keyed("Bypass", Command::Bypass, selected.is_some())),
        Entry::Item(item("Move Earlier", move_by(-1))),
        Entry::Item(item("Move Later", move_by(1))),
        Entry::Separator,
        Entry::Item(item(
            "Delete Device",
            removable.map(|device| Message::Edit(EditCommand::DeviceRemove { device })),
        )),
    ]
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
