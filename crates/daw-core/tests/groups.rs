//! Track groups: the commands, the loops they refuse, and what is saved.

mod common;

use std::path::PathBuf;

use common::init_state_dir;
use daw_core::{CoreError, ProcessKind, Session, read_project};
use daw_model::{
    DeviceKind, DeviceTarget, EditCommand, GainParams, GroupId, LayoutItem, MixerChannel,
    OutputTarget, StockDevice, SynthParams, TrackId,
};
use tempfile::TempDir;

struct Rig {
    session: Session,
    /// "Drums", "Bass", "Vocals" and "Reverb", top to bottom.
    tracks: [TrackId; 4],
    path: PathBuf,
    _dir: TempDir,
}

fn rig() -> Rig {
    init_state_dir();
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("groups.arc");
    let mut session = Session::create(&path, 48_000, 120.0, ProcessKind::Cli).unwrap();
    let tracks = ["Drums", "Bass", "Vocals", "Reverb"].map(|name| {
        let command = EditCommand::TrackAdd {
            name: name.to_owned(),
            output: OutputTarget::Parent,
            kind: Default::default(),
        };
        TrackId::new(session.apply(command).unwrap().created.unwrap())
    });
    Rig {
        session,
        tracks,
        path,
        _dir: dir,
    }
}

impl Rig {
    /// Applies `command`, then checks that one undo restores the exact state and that saving
    /// keeps the result. Returns what the command made.
    fn apply(&mut self, command: EditCommand) -> Option<u64> {
        let before = self.session.state().clone();
        let applied = self.session.apply(command).unwrap();
        let after = self.session.state().clone();
        assert_ne!(before, after);
        self.session.undo().unwrap();
        assert_eq!(*self.session.state(), before);
        self.session.redo().unwrap();
        assert_eq!(*self.session.state(), after);
        self.session.save().unwrap();
        assert_eq!(read_project(&self.path).unwrap(), after);
        applied.created
    }

    fn refused(&mut self, command: EditCommand) -> CoreError {
        let before = self.session.state().clone();
        let error = self.session.apply(command).unwrap_err();
        assert_eq!(*self.session.state(), before);
        error
    }

    fn group(&mut self, tracks: &[TrackId]) -> GroupId {
        let command = EditCommand::GroupAdd {
            name: None,
            tracks: tracks.to_vec(),
        };
        GroupId::new(self.apply(command).unwrap())
    }

    fn move_track(&mut self, track: TrackId, index: usize, group: Option<GroupId>) {
        self.apply(EditCommand::TrackMove {
            track,
            index,
            group,
        });
    }

    fn members(&self, group: GroupId) -> Vec<TrackId> {
        self.session.state().groups[&group].tracks.clone()
    }

    fn layout(&self) -> Vec<LayoutItem> {
        self.session.state().layout.clone()
    }
}

#[test]
fn a_new_group_takes_its_tracks_in_project_order() {
    let mut rig = rig();
    let [drums, bass, vocals, reverb] = rig.tracks;
    use LayoutItem::{Group, Track};

    // Scattered, and named in another order.
    let first = rig.group(&[vocals, bass]);
    assert_eq!(rig.members(first), [bass, vocals]);
    assert_eq!(rig.session.state().groups[&first].name, "Group 1");
    assert_eq!(rig.layout(), [Track(drums), Group(first), Track(reverb)]);

    // From another group, the new one goes below it.
    let second = rig.group(&[vocals, reverb]);
    assert_eq!(rig.members(first), [bass]);
    assert_eq!(rig.members(second), [vocals, reverb]);
    assert_eq!(rig.layout(), [Track(drums), Group(first), Group(second)]);

    let empty = rig.group(&[]);
    assert_eq!(rig.layout().last(), Some(&Group(empty)));
    assert_eq!(rig.session.state().groups[&empty].name, "Group 3");

    rig.refused(EditCommand::GroupAdd {
        name: None,
        tracks: vec![drums, TrackId::new(999)],
    });
    rig.refused(EditCommand::GroupRename {
        group: empty,
        name: " ".to_owned(),
    });
}

#[test]
fn a_track_moves_into_within_and_out_of_a_group() {
    let mut rig = rig();
    let [drums, bass, vocals, reverb] = rig.tracks;
    use LayoutItem::{Group, Track};
    let group = rig.group(&[bass]);

    // In, at the end of the group.
    rig.move_track(drums, 1, Some(group));
    assert_eq!(rig.members(group), [bass, drums]);
    // Within it.
    rig.move_track(drums, 0, Some(group));
    assert_eq!(rig.members(group), [drums, bass]);
    // Out, to the end of the top level, and then up.
    rig.move_track(drums, 3, None);
    assert_eq!(
        rig.layout(),
        [Group(group), Track(vocals), Track(reverb), Track(drums)]
    );
    rig.move_track(drums, 0, None);
    assert_eq!(
        rig.layout(),
        [Track(drums), Group(group), Track(vocals), Track(reverb)]
    );

    for (track, index, target) in [
        (drums, 4, None),
        (drums, 2, Some(group)),
        (bass, 1, Some(group)),
        (bass, 5, None),
    ] {
        let error = rig.refused(EditCommand::TrackMove {
            track,
            index,
            group: target,
        });
        assert!(
            matches!(error, CoreError::IndexOutOfRange { .. }),
            "{error}"
        );
    }

    rig.apply(EditCommand::GroupMove { group, index: 3 });
    assert_eq!(rig.layout().last(), Some(&Group(group)));
    rig.refused(EditCommand::GroupMove { group, index: 4 });
}

#[test]
fn ungrouping_leaves_the_tracks_and_nothing_else_behind() {
    let mut rig = rig();
    let [drums, bass, vocals, reverb] = rig.tracks;
    let group = rig.group(&[drums, bass]);
    let target = DeviceTarget::Group(group);
    rig.apply(EditCommand::ContainerAdd {
        target,
        index: None,
        name: None,
    });
    rig.apply(EditCommand::DeviceInsert {
        target,
        index: None,
        name: None,
        device: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
    });
    rig.apply(EditCommand::RoutingAddSend {
        from: MixerChannel::Group(group),
        to_bus: reverb,
        gain_db: -6.0,
        pre_fader: false,
    });
    rig.apply(EditCommand::GroupSetMixer {
        group,
        gain_db: Some(-3.0),
        pan: Some(0.5),
        mute: Some(true),
        solo: Some(true),
    });
    rig.apply(EditCommand::GroupSetOutput {
        group,
        output: OutputTarget::Bus(reverb),
    });

    rig.apply(EditCommand::GroupRemove { group });

    let state = rig.session.state();
    assert_eq!(state.tracks_in_order(), [drums, bass, vocals, reverb]);
    assert!(state.groups.is_empty());
    assert!(state.devices.is_empty());
    assert!(state.chains.is_empty());
    assert!(state.routing.sends.is_empty());
}

#[test]
fn a_track_the_group_feeds_cannot_join_it() {
    let mut rig = rig();
    let [drums, bass, vocals, reverb] = rig.tracks;
    let group = rig.group(&[drums]);
    let join = EditCommand::TrackMove {
        track: reverb,
        index: 1,
        group: Some(group),
    };

    rig.apply(EditCommand::RoutingAddSend {
        from: MixerChannel::Group(group),
        to_bus: reverb,
        gain_db: 0.0,
        pre_fader: false,
    });
    assert_eq!(
        rig.refused(join.clone()).to_string(),
        "Group 1 sends to Reverb, so Reverb cannot be in Group 1"
    );

    rig.apply(EditCommand::GroupSetOutput {
        group,
        output: OutputTarget::Bus(reverb),
    });
    assert_eq!(
        rig.refused(join.clone()).to_string(),
        "Group 1 outputs to Reverb, so Reverb cannot be in Group 1"
    );

    // Through another bus.
    rig.apply(EditCommand::GroupSetOutput {
        group,
        output: OutputTarget::Bus(vocals),
    });
    rig.apply(EditCommand::RoutingRemoveSend {
        from: MixerChannel::Group(group),
        to_bus: reverb,
    });
    rig.apply(EditCommand::TrackSetOutput {
        track: vocals,
        output: OutputTarget::Bus(reverb),
    });
    assert_eq!(
        rig.refused(join).to_string(),
        "Group 1 feeds Reverb, so Reverb cannot be in Group 1"
    );
    assert!(rig.session.state().group_of(bass).is_none());
}

#[test]
fn removing_a_bus_never_closes_a_loop_through_a_group() {
    let mut rig = rig();
    let [drums, _, _, bus] = rig.tracks;
    let group = rig.group(&[drums]);
    rig.apply(EditCommand::TrackSetOutput {
        track: drums,
        output: OutputTarget::Bus(bus),
    });

    // The member still counts as feeding its group.
    let error = rig.refused(EditCommand::GroupSetOutput {
        group,
        output: OutputTarget::Bus(drums),
    });
    assert!(matches!(error, CoreError::RoutingCycle), "{error}");

    rig.apply(EditCommand::GroupSetOutput {
        group,
        output: OutputTarget::Bus(bus),
    });
    rig.apply(EditCommand::TrackRemove { track: bus });

    let state = rig.session.state();
    assert_eq!(state.groups[&group].output, OutputTarget::Parent);
    assert_eq!(
        state.output_of(MixerChannel::Track(drums)),
        Some(MixerChannel::Group(group))
    );
}

#[test]
fn a_group_takes_effects_and_containers_but_no_instrument() {
    let mut rig = rig();
    let [drums, ..] = rig.tracks;
    let group = rig.group(&[drums]);
    let target = DeviceTarget::Group(group);
    let gain = DeviceKind::Stock(StockDevice::Gain(GainParams::default()));
    let effect = rig
        .apply(EditCommand::DeviceInsert {
            target,
            index: None,
            name: None,
            device: gain,
        })
        .map(daw_model::DeviceId::new)
        .unwrap();
    let container = rig
        .apply(EditCommand::ContainerAdd {
            target,
            index: None,
            name: None,
        })
        .map(daw_model::DeviceId::new)
        .unwrap();

    for device in [effect, container] {
        for to in [DeviceTarget::Track(drums), target] {
            rig.apply(EditCommand::DeviceMove {
                device,
                index: 0,
                target: Some(to),
            });
        }
    }

    let synth = DeviceKind::Stock(StockDevice::Synth(SynthParams::default()));
    let error = rig.refused(EditCommand::DeviceInsert {
        target,
        index: None,
        name: None,
        device: synth,
    });
    assert!(matches!(error, CoreError::InvalidChain(_)), "{error}");
}
