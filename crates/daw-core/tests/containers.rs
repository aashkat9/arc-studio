//! Containers and their chains, edited through `Session::apply`.

mod common;

use daw_core::{ProcessKind, Session};
use daw_model::{
    Chain, ChainId, ClipId, DeviceCategory, DeviceId, DeviceKind, DeviceTarget, EditCommand,
    GainParams, OutputTarget, PartNumber, ProjectState, SidechainSource, StockDevice, Tick,
    TrackId, TrackKind,
};
use tempfile::TempDir;

fn new_session(dir: &TempDir) -> Session {
    let path = common::project_path(dir, "containers.arc");
    Session::create(&path, 48_000, 120.0, ProcessKind::Cli).unwrap()
}

fn created(session: &mut Session, command: EditCommand) -> u64 {
    session.apply(command).unwrap().created.unwrap()
}

fn add_track(session: &mut Session, name: &str, kind: TrackKind) -> TrackId {
    TrackId::new(created(
        session,
        EditCommand::TrackAdd {
            name: name.to_owned(),
            output: OutputTarget::Parent,
            kind,
        },
    ))
}

fn gain() -> DeviceKind {
    DeviceKind::Stock(StockDevice::Gain(GainParams::default()))
}

fn add_gain(session: &mut Session, target: DeviceTarget) -> DeviceId {
    DeviceId::new(created(
        session,
        EditCommand::DeviceInsert {
            target,
            index: None,
            name: None,
            device: gain(),
        },
    ))
}

fn add_plugin(session: &mut Session, target: DeviceTarget) -> DeviceId {
    DeviceId::new(created(
        session,
        EditCommand::DeviceInsert {
            target,
            index: None,
            name: None,
            device: common::absent_plugin(DeviceCategory::Effect),
        },
    ))
}

fn feed(session: &mut Session, from: SidechainSource, to_device: DeviceId) {
    session
        .apply(EditCommand::RoutingSetSidechain {
            to_device,
            port: 1,
            from,
            pre_fader: true,
        })
        .unwrap();
}

fn wrap(session: &mut Session, devices: &[DeviceId]) -> DeviceId {
    DeviceId::new(created(
        session,
        EditCommand::DeviceWrap {
            devices: devices.to_vec(),
            name: None,
        },
    ))
}

fn add_chain(session: &mut Session, container: DeviceId, part: Option<PartNumber>) -> ChainId {
    ChainId::new(created(
        session,
        EditCommand::ChainAdd {
            container,
            name: None,
            part,
            device: None,
        },
    ))
}

fn chains_of(state: &ProjectState, container: DeviceId) -> Vec<ChainId> {
    let DeviceKind::Container(container) = &state.devices[&container].kind else {
        panic!("not a container");
    };
    container.chains.clone()
}

fn chain(session: &Session, id: ChainId) -> &Chain {
    &session.state().chains[&id]
}

fn part(number: u16) -> PartNumber {
    number.to_string().parse().unwrap()
}

/// An instrument track whose instrument is wrapped in a container.
fn layered(session: &mut Session) -> (TrackId, DeviceId) {
    let track = add_track(session, "Keys", TrackKind::Instrument);
    let synth = session.state().tracks[&track].device_chain[0];
    (track, wrap(session, &[synth]))
}

/// A clip on `track` with one note in `part`.
fn clip_with_note(session: &mut Session, track: TrackId, part: PartNumber) -> ClipId {
    let clip = ClipId::new(created(
        session,
        EditCommand::MidiClipAdd {
            length: Tick(3_840),
        },
    ));
    session
        .apply(EditCommand::MidiNoteAdd {
            clip,
            part,
            start: Tick(0),
            length: Tick(480),
            pitch: 60,
            velocity: 100,
            channel: 0,
        })
        .unwrap();
    session
        .apply(EditCommand::PlacementAdd {
            clip,
            track,
            start: Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();
    clip
}

#[track_caller]
fn refused(session: &mut Session, command: EditCommand, reason: &str) {
    let before = session.state().clone();
    let error = session.apply(command).unwrap_err().to_string();
    assert!(error.contains(reason), "{error}");
    assert_eq!(session.state(), &before);
}

#[test]
fn adding_an_instrument_is_one_undo_step() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "Keys", TrackKind::Instrument);
    let effect = add_gain(&mut session, DeviceTarget::Track(track));
    let synth = session.state().tracks[&track].device_chain[0];
    let before = session.state().clone();

    session.begin_transaction("Add instrument").unwrap();
    let container = wrap(&mut session, &[synth, effect]);
    let second = add_chain(&mut session, container, None);
    session.commit_transaction().unwrap();

    let state = session.state();
    assert_eq!(state.tracks[&track].device_chain, [container]);
    let first = chains_of(state, container)[0];
    assert_eq!(state.chains[&first].devices, [synth, effect]);
    assert_eq!(state.chains[&first].name, "Basic Synth");
    assert_eq!(state.chains[&first].part, Some(PartNumber::FIRST));
    assert_eq!(state.chains[&second].part, Some(part(2)));
    assert_eq!(state.chains[&second].devices.len(), 1);
    assert_eq!(
        state.devices[&container].category(),
        DeviceCategory::Generator
    );
    assert_eq!(state.devices[&container].name, "Instrument container");

    assert!(session.undo().unwrap());
    let undone = session.state();
    assert_eq!(undone.devices, before.devices);
    assert_eq!(undone.chains, before.chains);
    assert_eq!(undone.tracks, before.tracks);
}

#[test]
fn a_new_chain_skips_a_part_that_only_a_clip_uses() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (track, container) = layered(&mut session);
    clip_with_note(&mut session, track, part(5));

    let added = add_chain(&mut session, container, None);

    assert_eq!(chain(&session, added).part, Some(part(6)));
}

#[test]
fn layering_shares_a_part_until_it_is_stopped() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (_, container) = layered(&mut session);
    let layer = add_chain(&mut session, container, Some(PartNumber::FIRST));
    assert_eq!(chain(&session, layer).part, Some(PartNumber::FIRST));

    session
        .apply(EditCommand::ChainSetPart {
            chain: layer,
            part: None,
        })
        .unwrap();

    assert_eq!(chain(&session, layer).part, Some(part(2)));
}

#[test]
fn chains_are_moved_renamed_and_filled() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let container = DeviceId::new(created(
        &mut session,
        EditCommand::ContainerAdd {
            target: DeviceTarget::Master,
            index: None,
            name: None,
        },
    ));
    let first = chains_of(session.state(), container)[0];
    let second = add_chain(&mut session, container, None);
    assert_eq!(chain(&session, second).name, "Chain 2");
    assert!(chain(&session, second).devices.is_empty());

    let device = add_gain(&mut session, DeviceTarget::Chain(second));
    let other = add_gain(&mut session, DeviceTarget::Chain(second));
    session
        .apply(EditCommand::DeviceMove {
            device: other,
            index: 0,
            target: None,
        })
        .unwrap();
    session
        .apply(EditCommand::ChainMove {
            chain: second,
            index: 0,
        })
        .unwrap();
    session
        .apply(EditCommand::ChainRename {
            chain: first,
            name: "Dry".to_owned(),
        })
        .unwrap();

    assert_eq!(chain(&session, second).devices, [other, device]);
    assert_eq!(chains_of(session.state(), container), [second, first]);
    assert_eq!(chain(&session, first).name, "Dry");
}

#[test]
fn removing_a_chain_keeps_the_notes_of_its_part() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (track, container) = layered(&mut session);
    let second = add_chain(&mut session, container, None);
    let clip = clip_with_note(&mut session, track, part(2));
    let clips = session.state().clips.clone();

    session
        .apply(EditCommand::ChainRemove { chain: second })
        .unwrap();

    assert!(!session.state().chains.contains_key(&second));
    assert_eq!(session.state().clips, clips);
    assert!(session.state().clips.contains_key(&clip));
}

#[test]
fn removing_a_container_or_its_track_leaves_nothing_behind() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (track, _) = layered(&mut session);
    let effect = add_gain(&mut session, DeviceTarget::Track(track));
    let outer = wrap(&mut session, &[effect]);
    let inner = wrap(&mut session, &[effect]);
    assert_ne!(outer, inner);
    let master_gain = add_gain(&mut session, DeviceTarget::Master);
    let on_master = wrap(&mut session, &[master_gain]);

    session
        .apply(EditCommand::DeviceRemove { device: on_master })
        .unwrap();
    assert!(!session.state().devices.contains_key(&master_gain));
    session.apply(EditCommand::TrackRemove { track }).unwrap();

    assert!(session.state().devices.is_empty());
    assert!(session.state().chains.is_empty());
}

#[test]
fn removing_a_chain_drops_the_sidechains_into_it() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let source = add_track(&mut session, "Kick", TrackKind::Audio);
    let plugin = add_plugin(&mut session, DeviceTarget::Master);
    let container = wrap(&mut session, &[plugin]);
    let first = chains_of(session.state(), container)[0];
    add_chain(&mut session, container, None);
    feed(&mut session, SidechainSource::Track(source), plugin);

    session
        .apply(EditCommand::ChainRemove { chain: first })
        .unwrap();

    assert!(session.state().routing.sidechains.is_empty());
}

#[test]
fn refusals_give_their_reason_and_change_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (track, container) = layered(&mut session);
    let only = chains_of(session.state(), container)[0];
    let first = add_gain(&mut session, DeviceTarget::Track(track));
    let second = add_gain(&mut session, DeviceTarget::Track(track));
    let third = add_gain(&mut session, DeviceTarget::Track(track));
    let on_master = add_gain(&mut session, DeviceTarget::Master);
    let wrap_of = |devices: &[DeviceId]| EditCommand::DeviceWrap {
        devices: devices.to_vec(),
        name: None,
    };
    let session = &mut session;

    refused(
        session,
        EditCommand::ChainRemove { chain: only },
        "at least one chain",
    );
    refused(session, wrap_of(&[]), "no devices");
    refused(session, wrap_of(&[first, first]), "listed twice");
    refused(session, wrap_of(&[first, third]), "next to each other");
    refused(session, wrap_of(&[first, on_master]), "next to each other");
    refused(
        session,
        wrap_of(&[container]),
        "cannot go in another container",
    );
    let inserted = DeviceKind::Container(daw_model::Container {
        category: DeviceCategory::Effect,
        chains: Vec::new(),
    });
    let insert = EditCommand::DeviceInsert {
        target: DeviceTarget::Master,
        index: None,
        name: None,
        device: inserted,
    };
    refused(session, insert, "its own command");
    let replace = EditCommand::GeneratorReplace {
        target: DeviceTarget::Track(track),
        device: DeviceKind::Stock(StockDevice::generators().swap_remove(0)),
    };
    refused(session, replace, "name one of its chains");
    refused(
        session,
        EditCommand::DeviceRemove { device: container },
        "only be unwrapped",
    );
    let effect_first = EditCommand::ChainAdd {
        container,
        name: None,
        part: None,
        device: Some(gain()),
    };
    refused(session, effect_first, "starts with an instrument");
    let not_a_container = EditCommand::ChainAdd {
        container: second,
        name: None,
        part: None,
        device: None,
    };
    refused(session, not_a_container, "not a container");

    let effects = wrap(session, &[first]);
    let inner = chains_of(session.state(), effects)[0];
    let with_part = EditCommand::ChainAdd {
        container: effects,
        name: None,
        part: Some(PartNumber::FIRST),
        device: None,
    };
    refused(session, with_part, "have parts");
    let set_part = EditCommand::ChainSetPart {
        chain: inner,
        part: None,
    };
    refused(session, set_part, "have parts");
}

#[test]
fn containers_nest_eight_deep_at_most() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let gain = add_gain(&mut session, DeviceTarget::Master);
    for _ in 0..8 {
        wrap(&mut session, &[gain]);
    }

    let ninth = EditCommand::DeviceWrap {
        devices: vec![gain],
        name: None,
    };

    refused(&mut session, ninth, "8 deep");
}

#[test]
fn a_live_gain_drag_is_one_undo_step_and_is_saved() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (_, container) = layered(&mut session);
    let chain_id = chains_of(session.state(), container)[0];
    let drag = |gain_db| EditCommand::ChainSetMixer {
        chain: chain_id,
        gain_db: Some(gain_db),
        pan: None,
        mute: None,
        solo: None,
    };

    session.begin_transaction("Chain gain").unwrap();
    session.apply_live(drag(-3.0)).unwrap();
    session.apply_live(drag(-200.0)).unwrap();
    assert!(session.apply_live(drag(f32::NAN)).is_err());
    session.commit_transaction().unwrap();
    assert_eq!(chain(&session, chain_id).gain_db, -100.0);

    session.save().unwrap();
    let path = common::project_path(&dir, "containers.arc");
    let saved = daw_core::read_project(&path).unwrap();
    assert_eq!(&saved, session.state());

    assert!(session.undo().unwrap());
    assert_eq!(chain(&session, chain_id).gain_db, 0.0);
}

fn move_to(device: DeviceId, target: DeviceTarget, index: usize) -> EditCommand {
    EditCommand::DeviceMove {
        device,
        index,
        target: Some(target),
    }
}

fn unwrap_it(session: &mut Session, container: DeviceId) {
    session
        .apply(EditCommand::ContainerUnwrap { container })
        .unwrap();
}

/// The parts of a clip that hold a note.
fn parts_of(session: &Session, clip: ClipId) -> Vec<PartNumber> {
    let midi = session.state().clips[&clip].as_midi().unwrap();
    midi.parts.keys().copied().collect()
}

#[test]
fn an_effect_moves_between_chains_tracks_and_the_master() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (keys, container) = layered(&mut session);
    let first = chains_of(session.state(), container)[0];
    let audio = add_track(&mut session, "Audio", TrackKind::Audio);
    let resident = add_gain(&mut session, DeviceTarget::Track(audio));
    let effect = add_gain(&mut session, DeviceTarget::Track(keys));
    let before = session.state().clone();

    session
        .apply(move_to(effect, DeviceTarget::Chain(first), 1))
        .unwrap();
    assert_eq!(session.state().tracks[&keys].device_chain, [container]);
    assert_eq!(chain(&session, first).devices[1], effect);
    assert!(session.undo().unwrap());
    assert_eq!(session.state().tracks, before.tracks);
    assert_eq!(session.state().chains, before.chains);

    session
        .apply(move_to(effect, DeviceTarget::Track(audio), 0))
        .unwrap();
    assert_eq!(
        session.state().tracks[&audio].device_chain,
        [effect, resident]
    );
    session
        .apply(move_to(effect, DeviceTarget::Master, 0))
        .unwrap();
    assert_eq!(session.state().master.device_chain, [effect]);
    // Naming the chain it is in is the same as naming none.
    refused(
        &mut session,
        move_to(effect, DeviceTarget::Master, 1),
        "out of range",
    );
}

#[test]
fn a_moved_device_keeps_its_sidechain() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let source = add_track(&mut session, "Kick", TrackKind::Audio);
    let bass = add_track(&mut session, "Bass", TrackKind::Audio);
    let plugin = add_plugin(&mut session, DeviceTarget::Master);
    feed(&mut session, SidechainSource::Track(source), plugin);

    session
        .apply(move_to(plugin, DeviceTarget::Track(bass), 0))
        .unwrap();

    assert_eq!(session.state().routing.sidechains[0].to_device, plugin);
}

#[test]
fn moves_that_break_a_rule_are_refused() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let session = &mut session;
    let (keys, container) = layered(session);
    let first = chains_of(session.state(), container)[0];
    let synth = chain(session, first).devices[0];
    let effect = add_gain(session, DeviceTarget::Track(keys));
    let gain = add_gain(session, DeviceTarget::Master);
    let mut outermost = gain;
    for _ in 0..8 {
        outermost = wrap(session, &[gain]);
    }
    // Each wrap goes around the gain, so the last container is the deepest.
    let deepest = chains_of(session.state(), outermost)[0];
    let top = session.state().master.device_chain[0];
    let top_chain = chains_of(session.state(), top)[0];

    for target in [
        DeviceTarget::Track(keys),
        DeviceTarget::Chain(deepest),
        DeviceTarget::Master,
    ] {
        refused(session, move_to(synth, target, 0), "stays in its place");
    }
    refused(
        session,
        move_to(container, DeviceTarget::Master, 0),
        "stays in its place",
    );
    for inside in [top_chain, deepest] {
        let into_itself = move_to(top, DeviceTarget::Chain(inside), 0);
        refused(session, into_itself, "inside itself");
    }
    refused(
        session,
        move_to(effect, DeviceTarget::Chain(first), 0),
        "comes first",
    );
    refused(
        session,
        move_to(effect, DeviceTarget::Chain(first), 2),
        "out of range",
    );
    let wrapped = wrap(session, &[effect]);
    refused(
        session,
        move_to(wrapped, DeviceTarget::Chain(deepest), 0),
        "8 deep",
    );
}

#[test]
fn an_instrument_is_replaced_inside_its_chain() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (_, container) = layered(&mut session);
    let second = add_chain(&mut session, container, None);
    let effect = add_gain(&mut session, DeviceTarget::Chain(second));
    session
        .apply(EditCommand::ChainSetMixer {
            chain: second,
            gain_db: Some(-6.0),
            pan: None,
            mute: None,
            solo: None,
        })
        .unwrap();
    let before = chain(&session, second).clone();
    let replace = |target| EditCommand::GeneratorReplace {
        target,
        device: DeviceKind::Stock(StockDevice::DrumKit(Default::default())),
    };

    let new = DeviceId::new(created(&mut session, replace(DeviceTarget::Chain(second))));

    // The chain takes the new instrument's name.
    let expected = Chain {
        name: session.state().devices[&new].name.clone(),
        devices: vec![new, effect],
        ..before.clone()
    };
    assert_eq!(chain(&session, second), &expected);
    assert!(!session.state().devices.contains_key(&before.devices[0]));

    refused(&mut session, replace(DeviceTarget::Master), "generator");
    wrap(&mut session, &[new]);
    refused(
        &mut session,
        replace(DeviceTarget::Chain(second)),
        "name one of its chains",
    );
}

#[test]
fn unwrapping_puts_the_devices_where_the_container_was() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let devices: Vec<DeviceId> = (0..4)
        .map(|_| add_gain(&mut session, DeviceTarget::Master))
        .collect();
    let outer = wrap(&mut session, &devices[1..3]);
    let inner = wrap(&mut session, &devices[1..2]);
    let outer_chain = chains_of(session.state(), outer)[0];

    let second = add_chain(&mut session, outer, None);
    refused(
        &mut session,
        EditCommand::ContainerUnwrap { container: outer },
        "one chain left",
    );
    session
        .apply(EditCommand::ChainRemove { chain: second })
        .unwrap();
    refused(
        &mut session,
        EditCommand::ContainerUnwrap {
            container: devices[0],
        },
        "not a container",
    );

    unwrap_it(&mut session, inner);
    assert_eq!(chain(&session, outer_chain).devices, devices[1..3]);
    unwrap_it(&mut session, outer);
    assert_eq!(session.state().master.device_chain, devices);
    assert!(session.state().chains.is_empty());

    let empty = DeviceId::new(created(
        &mut session,
        EditCommand::ContainerAdd {
            target: DeviceTarget::Master,
            index: Some(1),
            name: None,
        },
    ));
    unwrap_it(&mut session, empty);
    assert_eq!(session.state().master.device_chain, devices);
}

#[test]
fn unwrapping_a_bypassed_container_leaves_its_devices_off() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let gain = add_gain(&mut session, DeviceTarget::Master);
    let container = wrap(&mut session, &[gain]);
    session
        .apply(EditCommand::DeviceSetBypass {
            device: container,
            bypassed: true,
        })
        .unwrap();

    unwrap_it(&mut session, container);

    assert!(session.state().devices[&gain].bypassed);
}

#[test]
fn unwrapping_an_instrument_makes_its_part_the_first() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (track, container) = layered(&mut session);
    let first = chains_of(session.state(), container)[0];
    let second = add_chain(&mut session, container, None);
    let other_track = add_track(&mut session, "Other", TrackKind::Instrument);
    let own = clip_with_note(&mut session, track, part(2));
    session
        .apply(EditCommand::MidiNoteAdd {
            clip: own,
            part: PartNumber::FIRST,
            start: Tick(960),
            length: Tick(480),
            pitch: 72,
            velocity: 100,
            channel: 0,
        })
        .unwrap();
    let shared = clip_with_note(&mut session, track, part(2));
    let unrelated = clip_with_note(&mut session, track, part(3));
    session
        .apply(EditCommand::PlacementAdd {
            clip: shared,
            track: other_track,
            start: Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();
    session
        .apply(EditCommand::ChainRemove { chain: first })
        .unwrap();
    let instrument = chain(&session, second).devices[0];
    let before = session.state().clone();

    unwrap_it(&mut session, container);

    let state = session.state();
    assert_eq!(state.tracks[&track].device_chain, [instrument]);
    // The two parts of the clip changed places, and nothing is lost.
    let old = before.clips[&own].as_midi().unwrap();
    let new = state.clips[&own].as_midi().unwrap();
    assert_eq!(new.part(PartNumber::FIRST), old.part(part(2)));
    assert_eq!(new.part(part(2)), old.part(PartNumber::FIRST));
    assert_eq!(parts_of(&session, unrelated), [part(3)]);
    // The other track keeps the clip as it was, and this one plays a copy.
    assert_eq!(state.clips[&shared], before.clips[&shared]);
    let copies: Vec<ClipId> = state
        .placements
        .values()
        .filter(|placement| placement.track == track)
        .map(|placement| placement.clip)
        .filter(|clip| !before.clips.contains_key(clip))
        .collect();
    assert_eq!(copies.len(), 1);
    assert_eq!(parts_of(&session, copies[0]), [PartNumber::FIRST]);
    assert!(
        state
            .placements
            .values()
            .any(|placement| placement.track == other_track && placement.clip == shared)
    );

    assert!(session.undo().unwrap());
    assert_eq!(session.state().clips, before.clips);
    assert_eq!(session.state().placements, before.placements);
}

#[test]
fn unwrapping_around_a_layered_sound_puts_its_layers_on_part_one() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (track, container) = layered(&mut session);
    let first = chains_of(session.state(), container)[0];
    let second = add_chain(&mut session, container, None);
    session
        .apply(EditCommand::ChainRemove { chain: first })
        .unwrap();
    let instrument = chain(&session, second).devices[0];
    let inner = wrap(&mut session, &[instrument]);
    add_chain(&mut session, inner, None);
    let clip = clip_with_note(&mut session, track, part(2));
    let before = session.state().clone();

    unwrap_it(&mut session, container);

    let state = session.state();
    assert_eq!(state.tracks[&track].device_chain, [inner]);
    for layer in chains_of(state, inner) {
        assert_eq!(state.chains[&layer].part, Some(PartNumber::FIRST));
    }
    assert_eq!(parts_of(&session, clip), [PartNumber::FIRST]);

    assert!(session.undo().unwrap());
    assert_eq!(session.state().devices, before.devices);
    assert_eq!(session.state().chains, before.chains);
    assert_eq!(session.state().clips, before.clips);
}

fn place(session: &mut Session, clip: ClipId, track: TrackId) {
    session
        .apply(EditCommand::PlacementAdd {
            clip,
            track,
            start: Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();
}

fn add_note(session: &mut Session, clip: ClipId, part: PartNumber, pitch: u8) {
    session
        .apply(EditCommand::MidiNoteAdd {
            clip,
            part,
            start: Tick(0),
            length: Tick(480),
            pitch,
            velocity: 100,
            channel: 0,
        })
        .unwrap();
}

fn set_pedal(session: &mut Session, clip: ClipId, part: PartNumber, tick: u64, value: u8) {
    session
        .apply(EditCommand::MidiControllerSet {
            clip,
            part,
            tick: Tick(tick),
            channel: 0,
            controller: 64,
            value,
        })
        .unwrap();
}

fn midi(session: &Session, clip: ClipId) -> &daw_model::MidiClip {
    session.state().clips[&clip].as_midi().unwrap()
}

fn move_part(clip: ClipId, from: u16, to: u16, track: Option<TrackId>) -> EditCommand {
    EditCommand::MidiPartMove {
        clip,
        from: part(from),
        to: part(to),
        track,
    }
}

fn clear_part(clip: ClipId, number: u16, track: Option<TrackId>) -> EditCommand {
    EditCommand::MidiPartClear {
        clip,
        part: part(number),
        track,
    }
}

#[test]
fn a_moved_part_keeps_both_sets_of_notes_and_their_ids() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (track, _) = layered(&mut session);
    let clip = clip_with_note(&mut session, track, part(2));
    add_note(&mut session, clip, part(3), 72);
    set_pedal(&mut session, clip, part(2), 0, 127);
    set_pedal(&mut session, clip, part(3), 0, 10);
    set_pedal(&mut session, clip, part(3), 960, 20);
    let ids = |session: &Session, number| {
        let notes = &midi(session, clip).part(part(number)).notes;
        notes.keys().copied().collect::<Vec<_>>()
    };
    let mut expected = ids(&session, 2);
    expected.extend(ids(&session, 3));
    expected.sort();
    let before = session.state().clone();

    let applied = session.apply(move_part(clip, 2, 3, None)).unwrap();

    assert_eq!(applied.created, None);
    assert_eq!(parts_of(&session, clip), [part(3)]);
    assert_eq!(ids(&session, 3), expected);
    let controllers: Vec<(u64, u8)> = midi(&session, clip)
        .part(part(3))
        .controllers
        .iter()
        .map(|point| (point.tick.0, point.value))
        .collect();
    // Both set the pedal at tick 0: the moved value wins.
    assert_eq!(controllers, [(0, 127), (960, 20)]);

    assert!(session.undo().unwrap());
    assert_eq!(session.state().clips, before.clips);
}

#[test]
fn moving_or_clearing_a_part_of_a_shared_clip_copies_it_for_the_track() {
    for command in [move_part, |clip, from, _, track| {
        clear_part(clip, from, track)
    }] {
        let dir = TempDir::new().unwrap();
        let mut session = new_session(&dir);
        let (track, _) = layered(&mut session);
        let other = add_track(&mut session, "Other", TrackKind::Instrument);
        let shared = clip_with_note(&mut session, track, part(2));
        add_note(&mut session, shared, part(1), 72);
        place(&mut session, shared, other);
        let before = session.state().clone();

        let applied = session.apply(command(shared, 2, 3, Some(track))).unwrap();

        let copy = ClipId::new(applied.created.unwrap());
        let state = session.state();
        assert_eq!(state.clips[&shared], before.clips[&shared]);
        assert_ne!(parts_of(&session, copy), parts_of(&session, shared));
        for placement in state.placements.values() {
            let expected = if placement.track == track {
                copy
            } else {
                shared
            };
            assert_eq!(placement.clip, expected);
        }
        assert!(session.undo().unwrap());
        assert_eq!(session.state().clips, before.clips);
        assert_eq!(session.state().placements, before.placements);
    }
}

#[test]
fn clearing_a_part_takes_its_notes_and_controllers() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (track, _) = layered(&mut session);
    let clip = clip_with_note(&mut session, track, part(1));
    set_pedal(&mut session, clip, part(2), 0, 127);

    session.apply(clear_part(clip, 2, Some(track))).unwrap();

    assert_eq!(parts_of(&session, clip), [part(1)]);
}

#[test]
fn part_edits_that_cannot_run_say_why_and_change_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (track, _) = layered(&mut session);
    let other = add_track(&mut session, "Other", TrackKind::Instrument);
    let clip = clip_with_note(&mut session, track, part(1));
    let empty = ClipId::new(created(
        &mut session,
        EditCommand::PlacementAddEmpty {
            track,
            start: Tick(0),
            end: Tick(960),
            sub_track: None,
        },
    ));
    let empty = session.state().placements[&daw_model::PlacementId::new(empty.get())].clip;

    refused(&mut session, move_part(clip, 2, 1, None), "part 2");
    refused(&mut session, clear_part(clip, 2, None), "part 2");
    refused(&mut session, move_part(empty, 1, 2, None), "MIDI clip");
    refused(&mut session, clear_part(empty, 1, None), "MIDI clip");
    refused(
        &mut session,
        move_part(clip, 1, 2, Some(other)),
        "not on track",
    );
    refused(
        &mut session,
        clear_part(clip, 1, Some(other)),
        "not on track",
    );

    let before = session.state().clone();
    session.apply(move_part(clip, 1, 1, Some(track))).unwrap();
    assert_eq!(session.state().clips, before.clips);
}

#[test]
fn a_track_does_not_play_the_parts_no_instrument_has() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (track, container) = layered(&mut session);
    let clip = clip_with_note(&mut session, track, part(1));
    add_note(&mut session, clip, part(4), 72);
    let state = session.state();
    let midi = state.clips[&clip].as_midi().unwrap();
    assert_eq!(state.parts_not_played(track, midi), [part(4)]);

    let first = chains_of(state, container)[0];
    assert!(state.chains[&first].has_default_mixer());
    let mut moved = state.chains[&first].clone();
    moved.solo = true;
    assert!(moved.has_default_mixer());
    moved.pan = 0.5;
    assert!(!moved.has_default_mixer());
}

/// A rack of one synth: its chain and the synth in it.
fn rack(session: &mut Session) -> (DeviceId, ChainId, DeviceId) {
    let track = add_track(session, "Keys", TrackKind::Instrument);
    let synth = session.state().tracks[&track].device_chain[0];
    let container = wrap(session, &[synth]);
    let only = chains_of(session.state(), container)[0];
    (container, only, synth)
}

fn names(session: &Session, id: ChainId, device: DeviceId) -> (String, String) {
    (
        chain(session, id).name.clone(),
        session.state().devices[&device].name.clone(),
    )
}

fn both(name: &str) -> (String, String) {
    (name.to_owned(), name.to_owned())
}

#[test]
fn renaming_an_instrument_renames_its_chain_and_back() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (_, only, synth) = rack(&mut session);
    let original = names(&session, only, synth);

    let rename = EditCommand::DeviceRename {
        device: synth,
        name: "Helo".to_owned(),
    };
    session.apply(rename).unwrap();
    assert_eq!(names(&session, only, synth), both("Helo"));
    session.undo().unwrap();
    assert_eq!(names(&session, only, synth), original);

    let rename = EditCommand::ChainRename {
        chain: only,
        name: "Air".to_owned(),
    };
    session.apply(rename).unwrap();
    assert_eq!(names(&session, only, synth), both("Air"));
    session.undo().unwrap();
    assert_eq!(names(&session, only, synth), original);
}

#[test]
fn a_swapped_instrument_names_its_chain() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (_, only, _) = rack(&mut session);
    let kit = StockDevice::DrumKit(Default::default());
    let expected = kit.default_name().to_owned();

    let swap = EditCommand::GeneratorReplace {
        target: DeviceTarget::Chain(only),
        device: DeviceKind::Stock(kit),
    };
    session.apply(swap).unwrap();

    assert_eq!(chain(&session, only).name, expected);
}

#[test]
fn a_chain_added_with_a_name_names_its_instrument() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (container, _, _) = rack(&mut session);

    let add = EditCommand::ChainAdd {
        container,
        name: Some("Pad".to_owned()),
        part: None,
        device: None,
    };
    let added = ChainId::new(created(&mut session, add));

    let instrument = chain(&session, added).devices[0];
    assert_eq!(names(&session, added, instrument), both("Pad"));
}

#[test]
fn an_effect_chain_keeps_its_own_name() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "Vox", TrackKind::Audio);
    let effect = add_gain(&mut session, DeviceTarget::Track(track));
    let container = wrap(&mut session, &[effect]);
    let only = chains_of(session.state(), container)[0];

    let rename = EditCommand::ChainRename {
        chain: only,
        name: "Dry".to_owned(),
    };
    session.apply(rename).unwrap();
    let rename = EditCommand::DeviceRename {
        device: effect,
        name: "Trim".to_owned(),
    };
    session.apply(rename).unwrap();

    let kept = ("Dry".to_owned(), "Trim".to_owned());
    assert_eq!(names(&session, only, effect), kept);
}

#[test]
fn removing_a_source_removes_its_sidechains() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let kick = add_track(&mut session, "Kick", TrackKind::Audio);
    let snare = add_track(&mut session, "Snare", TrackKind::Audio);
    let group = daw_model::GroupId::new(created(
        &mut session,
        EditCommand::GroupAdd {
            name: None,
            tracks: vec![snare],
        },
    ));
    // The receiver is on the master, which everything may feed.
    let receiver = add_plugin(&mut session, DeviceTarget::Master);
    let effect = add_gain(&mut session, DeviceTarget::Track(kick));
    let inner = wrap(&mut session, &[effect]);
    let chain = chains_of(session.state(), inner)[0];
    let outer = wrap(&mut session, &[inner]);
    // A container with two chains, as it keeps at least one.
    let other = add_gain(&mut session, DeviceTarget::Track(kick));
    let pair = wrap(&mut session, &[other]);
    session
        .apply(EditCommand::ChainAdd {
            container: pair,
            name: None,
            part: None,
            device: None,
        })
        .unwrap();
    let spare = chains_of(session.state(), pair)[0];

    let cases = [
        (
            SidechainSource::Track(kick),
            EditCommand::TrackRemove { track: kick },
        ),
        (
            SidechainSource::Group(group),
            EditCommand::GroupRemove { group },
        ),
        (
            SidechainSource::Chain(spare),
            EditCommand::ChainRemove { chain: spare },
        ),
        (
            SidechainSource::Chain(chain),
            EditCommand::DeviceRemove { device: outer },
        ),
        (
            SidechainSource::Chain(chain),
            EditCommand::ContainerUnwrap { container: inner },
        ),
    ];
    for (source, removal) in cases {
        feed(&mut session, source, receiver);
        let before = session.state().clone();

        session.apply(removal).unwrap();

        assert!(session.state().routing.sidechains.is_empty(), "{source}");
        assert!(session.undo().unwrap());
        assert_eq!(session.state(), &before, "{source}");
    }
}

#[test]
fn moving_either_end_keeps_the_sidechain() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let drums = add_track(&mut session, "Drums", TrackKind::Audio);
    let bass = add_track(&mut session, "Bass", TrackKind::Audio);
    let effect = add_gain(&mut session, DeviceTarget::Track(drums));
    let container = wrap(&mut session, &[effect]);
    let chain = chains_of(session.state(), container)[0];
    add_chain(&mut session, container, None);
    let receiver = add_plugin(&mut session, DeviceTarget::Track(bass));
    feed(&mut session, SidechainSource::Chain(chain), receiver);
    let edge = session.state().routing.sidechains.clone();

    for command in [
        move_to(receiver, DeviceTarget::Master, 0),
        EditCommand::ChainMove { chain, index: 1 },
        EditCommand::TrackMove {
            track: drums,
            index: 1,
            group: None,
        },
        EditCommand::DeviceWrap {
            devices: vec![receiver],
            name: None,
        },
    ] {
        session.apply(command).unwrap();
        assert_eq!(session.state().routing.sidechains, edge);
    }
}

#[test]
fn setting_an_input_again_replaces_its_source() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let kick = add_track(&mut session, "Kick", TrackKind::Audio);
    let snare = add_track(&mut session, "Snare", TrackKind::Audio);
    let receiver = add_plugin(&mut session, DeviceTarget::Master);
    feed(&mut session, SidechainSource::Track(kick), receiver);
    let first = session.state().routing.sidechains.clone();

    feed(&mut session, SidechainSource::Track(snare), receiver);

    let sidechains = &session.state().routing.sidechains;
    assert_eq!(sidechains.len(), 1);
    assert_eq!(sidechains[0].from, SidechainSource::Track(snare));
    assert!(session.undo().unwrap());
    assert_eq!(session.state().routing.sidechains, first);
    assert!(session.undo().unwrap());
    assert!(session.state().routing.sidechains.is_empty());
}

#[test]
fn an_input_without_a_source_cannot_be_disconnected() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let receiver = add_plugin(&mut session, DeviceTarget::Master);

    let refused = session.apply(EditCommand::RoutingRemoveSidechain {
        to_device: receiver,
        port: 1,
    });

    assert_eq!(
        refused.unwrap_err().to_string(),
        "sidechain 1 does not exist"
    );
}

#[test]
fn a_sidechain_into_a_built_in_device_is_refused() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let kick = add_track(&mut session, "Kick", TrackKind::Audio);
    let built_in = add_gain(&mut session, DeviceTarget::Master);

    let refused = session.apply(EditCommand::RoutingSetSidechain {
        to_device: built_in,
        port: 1,
        from: SidechainSource::Track(kick),
        pre_fader: true,
    });

    assert!(
        matches!(refused, Err(daw_core::CoreError::NotAPlugin(_))),
        "{refused:?}"
    );
}
