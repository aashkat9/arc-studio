//! The one way the app removes something others may depend on, so that it can ask first.

use daw_model::{ChainId, DeviceId, DeviceKind, EditCommand, GroupId, ProjectState, TrackId};

use crate::app::App;
use crate::dialogs::Dialog;

/// What the user asked to remove.
#[derive(Debug, Clone, PartialEq)]
pub enum Removal {
    Track(TrackId),
    /// The group with its tracks.
    Group(GroupId),
    Ungroup(GroupId),
    Chain(ChainId),
    Unwrap(DeviceId),
    Devices(Vec<DeviceId>),
}

impl Removal {
    /// The edits it takes.
    fn commands(&self, state: &ProjectState) -> Vec<EditCommand> {
        match self {
            Removal::Track(track) => vec![EditCommand::TrackRemove { track: *track }],
            Removal::Group(group) => {
                let tracks = state.groups.get(group).map(|found| found.tracks.as_slice());
                let tracks = tracks.unwrap_or_default().iter();
                let mut commands: Vec<EditCommand> = tracks
                    .map(|&track| EditCommand::TrackRemove { track })
                    .collect();
                commands.push(EditCommand::GroupRemove { group: *group });
                commands
            }
            Removal::Ungroup(group) => vec![EditCommand::GroupRemove { group: *group }],
            Removal::Chain(chain) => vec![EditCommand::ChainRemove { chain: *chain }],
            Removal::Unwrap(container) => vec![EditCommand::ContainerUnwrap {
                container: *container,
            }],
            Removal::Devices(devices) => devices
                .iter()
                .map(|&device| EditCommand::DeviceRemove { device })
                .collect(),
        }
    }

    /// The title of the card that asks.
    pub(crate) fn question(&self, state: &ProjectState) -> String {
        let device_name = |id: &DeviceId| state.devices.get(id).map(|device| device.name.as_str());
        let group_name = |id: &GroupId| state.groups.get(id).map(|group| group.name.as_str());
        let (verb, name) = match self {
            Removal::Track(id) => (
                "Delete",
                state.tracks.get(id).map(|track| track.name.as_str()),
            ),
            Removal::Group(id) => ("Delete", group_name(id)),
            Removal::Ungroup(id) => ("Ungroup", group_name(id)),
            Removal::Chain(id) => (
                "Delete",
                state.chains.get(id).map(|chain| chain.name.as_str()),
            ),
            Removal::Unwrap(id) => ("Unwrap", device_name(id)),
            Removal::Devices(devices) => match devices.as_slice() {
                [device] => ("Delete", device_name(device)),
                _ => return format!("Delete {} devices?", devices.len()),
            },
        };
        format!("{verb} “{}”?", name.unwrap_or_default())
    }

    /// The button that goes ahead.
    pub(crate) fn button(&self) -> &'static str {
        match self {
            Removal::Ungroup(_) => "Ungroup anyway",
            Removal::Unwrap(_) => "Unwrap anyway",
            Removal::Track(_) | Removal::Group(_) | Removal::Chain(_) | Removal::Devices(_) => {
                "Delete anyway"
            }
        }
    }
}

impl App {
    /// The only way the app removes something others may depend on: does it, or asks first.
    pub(crate) fn request_removal(&mut self, removal: Removal) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let commands = removal.commands(session.state());
        match session.lost_connections(&commands) {
            Ok(lost) if !lost.is_empty() => {
                self.dialog = Some(Dialog::ConfirmRemoval { removal, lost });
            }
            // On an error the edit itself fails too, and says why.
            Ok(_) | Err(_) => self.remove(removal),
        }
    }

    pub(crate) fn remove(&mut self, removal: Removal) {
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return;
        };
        let commands = removal.commands(state);
        match removal {
            Removal::Track(_) => self.apply_each(commands),
            Removal::Group(group) => self.remove_group(group, commands),
            Removal::Ungroup(group) => self.ungroup(group, commands),
            Removal::Chain(_) => {
                self.release_piano_roll();
                self.apply_each(commands);
            }
            Removal::Unwrap(container) => self.unwrap_container(container, commands),
            Removal::Devices(devices) if devices.len() > 1 => {
                self.apply_as_one_step("Delete devices", commands);
            }
            Removal::Devices(_) => self.apply_each(commands),
        }
    }

    /// Applies commands that are already one undo step, or are part of one.
    fn apply_each(&mut self, commands: Vec<EditCommand>) {
        for command in commands {
            self.apply_edit(command);
        }
    }

    fn remove_group(&mut self, group: GroupId, commands: Vec<EditCommand>) {
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return;
        };
        let Some(found) = state.groups.get(&group) else {
            return;
        };
        let name = found.name.clone();
        let message = match found.tracks.len() {
            0 => format!("{name} was deleted"),
            1 => format!("{name} and its 1 track were deleted"),
            count => format!("{name} and its {count} tracks were deleted"),
        };
        self.begin_gesture("Delete group".to_owned());
        if self.gesture.is_none() {
            return;
        }
        self.apply_each(commands);
        self.end_gesture();
        self.offer_to_undo(message);
    }

    fn ungroup(&mut self, group: GroupId, commands: Vec<EditCommand>) {
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return;
        };
        let Some(found) = state.groups.get(&group) else {
            return;
        };
        let (name, effects) = (found.name.clone(), found.device_chain.len());
        let message = match effects {
            0 => None,
            1 => Some(format!("{name} was ungrouped and its 1 effect was removed")),
            _ => Some(format!(
                "{name} was ungrouped and its {effects} effects were removed"
            )),
        };
        let applied = commands
            .into_iter()
            .all(|command| self.apply_edit(command).is_some());
        if let Some(message) = message.filter(|_| applied) {
            self.offer_to_undo(message);
        }
    }

    fn offer_to_undo(&mut self, message: String) {
        if let Some(session) = self.session.as_ref() {
            let after = session.state().clone();
            self.offer_undo(message, after);
        }
    }

    fn unwrap_container(&mut self, container: DeviceId, commands: Vec<EditCommand>) {
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return;
        };
        let Some(DeviceKind::Container(found)) =
            state.devices.get(&container).map(|device| &device.kind)
        else {
            return;
        };
        let mixer_lost = found
            .chains
            .iter()
            .filter_map(|id| state.chains.get(id))
            .any(|chain| !chain.has_default_mixer());
        let applied = commands
            .into_iter()
            .all(|command| self.apply_edit(command).is_some());
        if applied && mixer_lost {
            self.add_status("The chain's fader, pan and mute were dropped.");
        }
    }
}

#[cfg(test)]
mod tests {
    use daw_core::LostConnection;
    use daw_model::{
        DeviceCategory, DeviceTarget, ExternalDevice, GainParams, PluginInfo, SidechainSource,
        StockDevice, TrackKind,
    };
    use tempfile::TempDir;

    use super::*;
    use crate::app::Message;
    use crate::app::tests::app_with_project;
    use crate::dialogs::DialogMessage;

    fn send(app: &mut App, message: Message) {
        drop(app.update(message));
    }

    fn state(app: &App) -> &ProjectState {
        app.session.as_ref().unwrap().state()
    }

    fn edit(app: &mut App, command: EditCommand) -> u64 {
        let applied = app.session.as_mut().unwrap().apply(command).unwrap();
        applied.created.unwrap_or_default()
    }

    fn add_track(app: &mut App, name: &str) -> TrackId {
        TrackId::new(edit(
            app,
            EditCommand::TrackAdd {
                name: name.to_owned(),
                output: Default::default(),
                kind: TrackKind::Audio,
            },
        ))
    }

    fn insert(app: &mut App, target: DeviceTarget, device: DeviceKind) -> DeviceId {
        DeviceId::new(edit(
            app,
            EditCommand::DeviceInsert {
                target,
                index: None,
                name: None,
                device,
            },
        ))
    }

    /// An effect that is not installed, so nothing loads, but which can have a sidechain.
    fn plugin() -> DeviceKind {
        let info: PluginInfo = serde_json::from_value(serde_json::json!({
            "id": "test.absent", "name": "Absent", "vendor": "", "version": "1",
            "description": "", "role": "effect", "features": [],
            "format": "clap", "bundle_path": "/x.clap", "audio_inputs": [], "audio_outputs": [],
            "receives_midi": false, "has_gui": false, "params": [],
        }))
        .unwrap();
        DeviceKind::External(ExternalDevice::new(&info, DeviceCategory::Effect))
    }

    fn container(app: &mut App, target: DeviceTarget) -> (DeviceId, ChainId) {
        let container = DeviceId::new(edit(
            app,
            EditCommand::ContainerAdd {
                target,
                index: None,
                name: None,
            },
        ));
        let DeviceKind::Container(found) = &state(app).devices[&container].kind else {
            panic!("a container");
        };
        (container, found.chains[0])
    }

    /// Kick, in a group, holds a container with two chains and one with one. Bass has two
    /// plugins to receive.
    struct Fixture {
        app: App,
        kick: TrackId,
        group: GroupId,
        chain: ChainId,
        single: DeviceId,
        single_chain: ChainId,
        receiver: DeviceId,
        _dir: TempDir,
    }

    fn fixture() -> Fixture {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let kick = add_track(&mut app, "Kick");
        let bass = add_track(&mut app, "Bass");
        let group = GroupId::new(edit(
            &mut app,
            EditCommand::GroupAdd {
                name: Some("Drums".to_owned()),
                tracks: vec![kick],
            },
        ));
        let (pair, chain) = container(&mut app, DeviceTarget::Track(kick));
        edit(
            &mut app,
            EditCommand::ChainAdd {
                container: pair,
                name: None,
                part: None,
                device: None,
            },
        );
        let (single, single_chain) = container(&mut app, DeviceTarget::Track(kick));
        let receiver = insert(&mut app, DeviceTarget::Track(bass), plugin());
        Fixture {
            app,
            kick,
            group,
            chain,
            single,
            single_chain,
            receiver,
            _dir: dir,
        }
    }

    /// Every kind of removal, with a source that it would take away.
    fn cases(f: &Fixture) -> Vec<(Removal, SidechainSource)> {
        vec![
            (Removal::Track(f.kick), SidechainSource::Track(f.kick)),
            (Removal::Group(f.group), SidechainSource::Track(f.kick)),
            (Removal::Ungroup(f.group), SidechainSource::Group(f.group)),
            (Removal::Chain(f.chain), SidechainSource::Chain(f.chain)),
            (
                Removal::Unwrap(f.single),
                SidechainSource::Chain(f.single_chain),
            ),
            (
                Removal::Devices(vec![f.single]),
                SidechainSource::Chain(f.single_chain),
            ),
        ]
    }

    fn feed(app: &mut App, receiver: DeviceId, from: SidechainSource) {
        edit(
            app,
            EditCommand::RoutingSetSidechain {
                to_device: receiver,
                port: 1,
                from,
                pre_fader: true,
            },
        );
    }

    fn asked(app: &App) -> Option<(&Removal, &[LostConnection])> {
        match &app.dialog {
            Some(Dialog::ConfirmRemoval { removal, lost }) => Some((removal, lost)),
            _ => None,
        }
    }

    #[test]
    fn nothing_in_use_goes_at_once() {
        for case in 0..cases(&fixture()).len() {
            let mut f = fixture();
            let (removal, _) = cases(&f).swap_remove(case);
            let before = state(&f.app).clone();

            f.app.request_removal(removal.clone());

            assert!(f.app.dialog.is_none(), "{removal:?}");
            assert_ne!(state(&f.app), &before, "{removal:?}");
        }
    }

    #[test]
    fn something_in_use_asks_and_cancel_changes_nothing() {
        for case in 0..cases(&fixture()).len() {
            for answer in [DialogMessage::CloseCard, DialogMessage::Confirm] {
                let mut f = fixture();
                let (removal, source) = cases(&f).swap_remove(case);
                feed(&mut f.app, f.receiver, source);
                let before = state(&f.app).clone();

                f.app.request_removal(removal.clone());
                assert!(asked(&f.app).is_some(), "{removal:?}");
                drop(f.app.view());
                send(&mut f.app, Message::Dialog(answer));

                assert!(f.app.dialog.is_none(), "{removal:?}");
                assert_eq!(state(&f.app), &before, "{removal:?}");
                // The last undo step is still the sidechain, so nothing was added after it.
                send(&mut f.app, Message::Undo);
                assert!(state(&f.app).routing.sidechains.is_empty(), "{removal:?}");
            }
        }
    }

    #[test]
    fn delete_anyway_is_one_undo_step() {
        for case in 0..cases(&fixture()).len() {
            let mut f = fixture();
            let (removal, source) = cases(&f).swap_remove(case);
            feed(&mut f.app, f.receiver, source);
            let before = state(&f.app).clone();

            f.app.request_removal(removal.clone());
            send(&mut f.app, Message::Dialog(DialogMessage::RemoveAnyway));

            assert!(f.app.dialog.is_none(), "{removal:?}");
            assert!(state(&f.app).routing.sidechains.is_empty(), "{removal:?}");
            send(&mut f.app, Message::Undo);
            assert_eq!(state(&f.app), &before, "{removal:?}");
        }
    }

    #[test]
    fn deleting_several_devices_asks_once() {
        let mut f = fixture();
        let gain = DeviceKind::Stock(StockDevice::Gain(GainParams::default()));
        let gain = insert(&mut f.app, DeviceTarget::Track(f.kick), gain);
        feed(
            &mut f.app,
            f.receiver,
            SidechainSource::Chain(f.single_chain),
        );
        let before = state(&f.app).clone();

        f.app
            .request_removal(Removal::Devices(vec![f.single, gain]));

        let (removal, lost) = asked(&f.app).expect("asks");
        assert_eq!(removal.question(state(&f.app)), "Delete 2 devices?");
        assert_eq!(lost.len(), 1);
        send(&mut f.app, Message::Dialog(DialogMessage::RemoveAnyway));
        assert!(!state(&f.app).devices.contains_key(&gain));
        send(&mut f.app, Message::Undo);
        assert_eq!(state(&f.app), &before);
    }

    #[test]
    fn undo_and_redo_never_ask() {
        let mut f = fixture();
        let late = add_track(&mut f.app, "Late");
        feed(&mut f.app, f.receiver, SidechainSource::Track(late));

        // Undoing takes the sidechain, and then the track it came from.
        for message in [Message::Undo, Message::Undo, Message::Redo, Message::Redo] {
            send(&mut f.app, message);
            assert!(f.app.dialog.is_none());
        }
    }
}
