mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use daw_audio::{AudioEngine, AudioStatusEvent, InputFeed, offline_config, simulated_input};
use daw_core::{ActionResult, CoreError, EngineHandle, ProcessKind, Session};
use daw_model::{
    AudioEvent, AudioOutputSettings, AuditionNote, ClipId, DeviceId, DeviceKind, DeviceTarget,
    EditCommand, GainParam, GainParams, OutputTarget, ParamId, PartNumber, PlacementId,
    RuntimeAction, StockDevice, SubTrackId, Tick, TrackId, TrackInput, TrackKind,
};
use tempfile::TempDir;

const RATE: u32 = 48_000;
const BLOCK: usize = 512;

fn tone() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav")
}

struct Rig {
    session: Session,
    engine: AudioEngine,
    track: TrackId,
    gain: DeviceId,
    _dir: TempDir,
}

fn created(session: &mut Session, command: EditCommand) -> u64 {
    session.apply(command).unwrap().created.unwrap()
}

/// One track playing the tone from tick 0 through a Gain device, with a manual engine
/// attached.
fn rig() -> Rig {
    let dir = TempDir::new().unwrap();
    let mut session = Session::create(
        &common::project_path(&dir, "live.arc"),
        RATE,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap();
    let clip = ClipId::new(created(
        &mut session,
        EditCommand::ClipImport { path: tone() },
    ));
    let track = TrackId::new(created(
        &mut session,
        EditCommand::TrackAdd {
            name: "Tone".to_owned(),
            output: OutputTarget::Master,
            kind: Default::default(),
        },
    ));
    session
        .apply(EditCommand::PlacementAdd {
            clip,
            track,
            start: Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();
    let gain = DeviceId::new(created(
        &mut session,
        EditCommand::DeviceInsert {
            target: DeviceTarget::Track(track),
            index: None,
            name: None,
            device: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
        },
    ));

    let (handle, engine) = EngineHandle::start_manual(
        session.file(),
        session.state(),
        offline_config(RATE),
        RATE,
        None,
    )
    .unwrap();
    session.attach_engine(handle).unwrap();
    Rig {
        session,
        engine,
        track,
        gain,
        _dir: dir,
    }
}

/// Renders `blocks` blocks and returns the largest sample of the last one.
fn peak_after(engine: &mut AudioEngine, blocks: usize) -> f32 {
    let mut out = vec![0.0; BLOCK * 2];
    for _ in 0..blocks {
        engine.fill(&mut out, 2);
    }
    out.iter()
        .fold(0.0, |peak, sample| f32::max(peak, sample.abs()))
}

fn run(session: &mut Session, action: RuntimeAction) {
    assert!(matches!(session.run(&action).unwrap(), ActionResult::Done));
}

#[test]
fn transport_actions_start_and_stop_the_engine() {
    let mut rig = rig();

    assert_eq!(peak_after(&mut rig.engine, 4), 0.0);
    run(&mut rig.session, RuntimeAction::TransportPlay);
    assert!(peak_after(&mut rig.engine, 4) > 0.01);

    run(&mut rig.session, RuntimeAction::TransportPause);
    peak_after(&mut rig.engine, 2);
    assert_eq!(peak_after(&mut rig.engine, 2), 0.0);
}

#[test]
fn a_parameter_edit_reaches_the_playing_engine() {
    let mut rig = rig();
    run(&mut rig.session, RuntimeAction::TransportPlay);
    let loud = peak_after(&mut rig.engine, 4);

    rig.session
        .apply(EditCommand::SetDeviceParam {
            device: rig.gain,
            param: ParamId::Gain(GainParam::GainDb),
            value: -20.0,
        })
        .unwrap();
    let quiet = peak_after(&mut rig.engine, 4);

    assert!(quiet < loud * 0.2, "loud {loud}, quiet {quiet}");
}

#[test]
fn a_mixer_edit_reaches_the_playing_engine() {
    let mut rig = rig();
    run(&mut rig.session, RuntimeAction::TransportPlay);
    let loud = peak_after(&mut rig.engine, 4);

    rig.session
        .apply(EditCommand::TrackSetMixer {
            track: rig.track,
            gain_db: Some(-20.0),
            pan: None,
            mute: None,
            solo: None,
        })
        .unwrap();
    let quiet = peak_after(&mut rig.engine, 4);

    assert!(quiet < loud * 0.2, "loud {loud}, quiet {quiet}");
}

#[test]
fn a_live_parameter_step_reaches_the_playing_engine_before_the_drag_ends() {
    let mut rig = rig();
    run(&mut rig.session, RuntimeAction::TransportPlay);
    let loud = peak_after(&mut rig.engine, 4);

    rig.session.begin_transaction("Gain").unwrap();
    rig.session
        .apply_live(EditCommand::SetDeviceParam {
            device: rig.gain,
            param: ParamId::Gain(GainParam::GainDb),
            value: -20.0,
        })
        .unwrap();
    let quiet = peak_after(&mut rig.engine, 4);
    rig.session.commit_transaction().unwrap();

    assert!(quiet < loud * 0.2, "loud {loud}, quiet {quiet}");
}

#[test]
fn a_live_clip_move_reaches_the_engine_when_the_drag_ends() {
    let mut rig = rig();
    let placement = *rig.session.state().placements.keys().next().unwrap();
    run(&mut rig.session, RuntimeAction::TransportPlay);
    assert!(peak_after(&mut rig.engine, 4) > 0.01);

    rig.session.begin_transaction("Move").unwrap();
    rig.session
        .apply_live(EditCommand::PlacementMove {
            placement,
            start: Tick(960 * 20),
            track: None,
            sub_track: None,
        })
        .unwrap();
    let during = peak_after(&mut rig.engine, 2);
    rig.session.commit_transaction().unwrap();
    let after = peak_after(&mut rig.engine, 2);

    assert!(during > 0.01, "the engine kept the old graph mid-drag");
    assert_eq!(after, 0.0, "the commit rebuilt the graph");
}

#[test]
fn undo_rebuilds_the_engine_graph() {
    let mut rig = rig();
    rig.session
        .apply(EditCommand::TrackSetMixer {
            track: rig.track,
            gain_db: None,
            pan: None,
            mute: Some(true),
            solo: None,
        })
        .unwrap();
    run(&mut rig.session, RuntimeAction::TransportPlay);
    assert_eq!(peak_after(&mut rig.engine, 4), 0.0);

    assert!(rig.session.undo().unwrap());

    assert!(peak_after(&mut rig.engine, 4) > 0.01);
}

#[test]
fn transport_without_an_engine_is_unavailable() {
    let mut rig = rig();
    drop(rig.session.detach_engine());

    assert!(matches!(
        rig.session.run(&RuntimeAction::TransportPlay),
        Err(CoreError::EngineUnavailable("transport_play"))
    ));
}

#[test]
fn telemetry_reports_the_playing_engine() {
    let mut rig = rig();
    let idle = rig.session.telemetry().unwrap();
    assert!(!idle.transport.playing);
    assert!(idle.transport.length_samples > 0);

    run(&mut rig.session, RuntimeAction::TransportPlay);
    peak_after(&mut rig.engine, 4);
    let playing = rig.session.telemetry().unwrap();

    assert!(playing.transport.playing);
    assert!(playing.transport.position_samples > 0);
    assert_eq!(
        playing.transport.length_samples,
        idle.transport.length_samples
    );
    assert!(playing.tracks[&rig.track].peak() > 0.01);
    assert!(playing.master.peak() > 0.01);
    assert!(playing.devices.contains_key(&rig.gain));
    assert_eq!(playing.health.output_rate_hz, RATE);
    assert_eq!(
        playing.health.buffer_frames, None,
        "no sound card, so no buffer size"
    );

    drop(rig.session.detach_engine());
    assert!(rig.session.telemetry().is_none());
}

#[test]
fn a_lost_device_is_reported_and_stops_the_engine() {
    let mut rig = rig();
    let mut sink = rig.engine.take_error_sink().unwrap();
    sink.report(daw_audio::AudioStatusEvent::DeviceLost);
    sink.report(daw_audio::AudioStatusEvent::XrunDetected);

    let events = rig.session.poll_audio().unwrap();

    assert_eq!(events, [AudioEvent::DeviceLost, AudioEvent::Glitch]);
    assert!(rig.session.telemetry().is_none());
    assert_eq!(rig.session.poll_audio().unwrap(), []);
}

/// Needs a sound card: `cargo test -p daw-core --locked -- --ignored`
#[test]
#[ignore = "opens the default output device"]
fn a_failed_start_brings_the_previous_output_back() {
    let mut rig = rig();
    drop(rig.session.detach_engine());
    let good = daw_model::AudioOutputSettings::default();
    rig.session
        .run(&RuntimeAction::StartAudio(good.clone()))
        .unwrap();
    assert!(rig.session.telemetry().is_some());

    let bad = daw_model::AudioOutputSettings {
        host: Some("no-such-host".to_owned()),
        ..Default::default()
    };
    let result = rig.session.run(&RuntimeAction::StartAudio(bad));

    assert!(matches!(result, Err(CoreError::Engine(_))));
    assert_eq!(rig.session.audio_settings(), Some(&good));
    assert!(rig.session.telemetry().is_some());
}

/// One armed-able track listening to a mono input, with a manual engine that has one.
struct RecordingRig {
    session: Session,
    engine: AudioEngine,
    feed: InputFeed,
    track: TrackId,
    _dir: TempDir,
}

fn recording_rig() -> RecordingRig {
    let dir = TempDir::new().unwrap();
    let mut session = Session::create(
        &common::project_path(&dir, "rec.arc"),
        RATE,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap();
    let track = TrackId::new(created(
        &mut session,
        EditCommand::TrackAdd {
            name: "Vocals".to_owned(),
            output: OutputTarget::Master,
            kind: Default::default(),
        },
    ));
    session
        .apply(EditCommand::TrackSetInput {
            track,
            input: Some(TrackInput {
                first_channel: 0,
                stereo: false,
            }),
        })
        .unwrap();
    let (feed, input) = simulated_input(1, 0, RATE);
    let (handle, engine) = EngineHandle::start_manual(
        session.file(),
        session.state(),
        offline_config(RATE),
        RATE,
        Some(input),
    )
    .unwrap();
    session.attach_engine(handle).unwrap();
    RecordingRig {
        session,
        engine,
        feed,
        track,
        _dir: dir,
    }
}

impl RecordingRig {
    fn arm(&mut self) {
        let track = self.track;
        run(
            &mut self.session,
            RuntimeAction::TrackArm { track, armed: true },
        );
    }

    fn record_one_block(&mut self) {
        self.feed.write(&[0.25; BLOCK]);
        peak_after(&mut self.engine, 1);
    }
}

#[test]
fn only_a_track_with_an_input_can_be_armed_and_deleting_it_disarms_it() {
    let mut rig = rig();
    let arm = |track, armed| RuntimeAction::TrackArm { track, armed };

    assert!(matches!(
        rig.session.run(&arm(rig.track, true)),
        Err(CoreError::TrackHasNoInput(_))
    ));
    assert!(matches!(
        rig.session.run(&arm(TrackId::new(999), true)),
        Err(CoreError::NotFound { .. })
    ));
    assert!(rig.session.armed_tracks().is_empty());

    let mut rig = recording_rig();
    rig.arm();
    rig.arm();
    assert_eq!(rig.session.armed_tracks().len(), 1);
    rig.session
        .apply(EditCommand::TrackRemove { track: rig.track })
        .unwrap();
    assert!(rig.session.armed_tracks().is_empty());
}

#[test]
fn recording_needs_an_engine_an_armed_track_and_no_open_transaction() {
    let mut rig = recording_rig();
    assert!(rig.session.run(&RuntimeAction::RecordStart).is_err());
    rig.arm();
    rig.session.begin_transaction("drag").unwrap();
    assert!(matches!(
        rig.session.run(&RuntimeAction::RecordStart),
        Err(CoreError::TransactionActive)
    ));
    rig.session.commit_transaction().unwrap();

    rig.session.detach_engine();
    assert!(matches!(
        rig.session.run(&RuntimeAction::RecordStart),
        Err(CoreError::EngineUnavailable("record_start"))
    ));
    assert!(!rig.session.is_recording());
}

#[test]
fn a_recording_shows_its_progress_and_becomes_one_undo_step() {
    let mut rig = recording_rig();
    let input = rig.session.telemetry().unwrap().input.unwrap();
    assert_eq!(input.channels.len(), 1);
    assert_eq!(input.recording, None);

    rig.arm();
    run(&mut rig.session, RuntimeAction::RecordStart);
    for _ in 0..4 {
        rig.record_one_block();
    }
    let input = rig.session.telemetry().unwrap().input.unwrap();
    let progress = input.recording.unwrap();
    assert_eq!(
        progress.frames,
        4 * BLOCK as u64 - u64::from(input.round_trip_frames)
    );

    // A stop with a transaction open is refused, and the recording goes on.
    rig.session.begin_transaction("drag").unwrap();
    assert!(matches!(
        rig.session.run(&RuntimeAction::RecordStop),
        Err(CoreError::TransactionActive)
    ));
    assert!(rig.session.is_recording());
    rig.session.commit_transaction().unwrap();

    // Moving the transport ends the recording and keeps the take.
    run(&mut rig.session, RuntimeAction::TransportStop);

    assert!(!rig.session.is_recording());
    assert_eq!(rig.session.state().assets.len(), 1);
    assert_eq!(rig.session.state().placements.len(), 1);
    assert_eq!(rig.session.undo_label(), Some("record"));
}

#[test]
fn a_take_leaves_a_sub_track_clip_whole() {
    let mut rig = recording_rig();
    let track = rig.track;
    let sub_track = SubTrackId::new(created(
        &mut rig.session,
        EditCommand::SubTrackAdd { track, name: None },
    ));
    let clip = EditCommand::PlacementAddEmpty {
        track,
        start: Tick(0),
        end: Tick(3_840),
        sub_track: Some(sub_track),
    };
    let placement = PlacementId::new(created(&mut rig.session, clip));
    let before = rig.session.state().placements[&placement].clone();

    rig.arm();
    run(&mut rig.session, RuntimeAction::RecordStart);
    for _ in 0..4 {
        rig.record_one_block();
    }
    run(&mut rig.session, RuntimeAction::TransportStop);

    assert_eq!(rig.session.state().assets.len(), 1);
    assert_eq!(rig.session.state().placements.len(), 2);
    assert_eq!(rig.session.state().placements[&placement], before);
}

#[test]
fn a_take_survives_losing_the_device() {
    let mut rig = recording_rig();
    let mut errors = rig.engine.take_error_sink().unwrap();
    rig.arm();
    run(&mut rig.session, RuntimeAction::RecordStart);
    rig.record_one_block();

    errors.report(AudioStatusEvent::DeviceLost);
    let events = rig.session.poll_audio().unwrap();

    assert_eq!(
        events,
        [
            AudioEvent::RecordingSaved { takes: 1 },
            AudioEvent::DeviceLost
        ]
    );
    assert_eq!(rig.session.state().placements.len(), 1);
    assert!(rig.session.telemetry().is_none());
    assert!(rig.session.audio_warnings().is_empty());
}

#[test]
fn a_sound_card_that_does_not_exist_is_an_error_and_leaves_no_engine() {
    let mut rig = recording_rig();
    let settings = AudioOutputSettings {
        host: Some("no-such-host".to_owned()),
        ..AudioOutputSettings::default()
    };

    assert!(
        rig.session
            .run(&RuntimeAction::StartAudio(settings))
            .is_err()
    );
    assert!(rig.session.telemetry().is_none());
    assert_eq!(rig.session.audio_settings(), None);
}

#[test]
fn moving_the_transport_and_the_master_fader_reaches_the_engine() {
    let mut rig = rig();
    run(
        &mut rig.session,
        RuntimeAction::SetLoop {
            range: Some(daw_model::TickRange {
                start: Tick(0),
                end: Tick(960),
            }),
        },
    );
    run(
        &mut rig.session,
        RuntimeAction::TransportSeek { tick: Tick(1) },
    );
    run(&mut rig.session, RuntimeAction::TransportPlay);
    assert!(peak_after(&mut rig.engine, 4) > 0.01);
    assert!(rig.session.telemetry().unwrap().transport.looping);

    rig.session.begin_transaction("master").unwrap();
    rig.session
        .apply_live(EditCommand::MasterSetMixer {
            gain_db: Some(-100.0),
            mute: None,
        })
        .unwrap();
    rig.session.commit_transaction().unwrap();
    peak_after(&mut rig.engine, 8);
    assert!(peak_after(&mut rig.engine, 2) < 0.001);

    let engine = rig.session.engine().unwrap();
    assert!(engine.asset_warnings().is_empty());
    assert!(format!("{engine:?}").starts_with("EngineHandle"));
    assert!(rig.session.undo().unwrap());
    assert!(rig.session.redo().unwrap());
    assert!(!rig.session.redo().unwrap(), "nothing left to redo");
}

/// A crash leaves the takes on disk. The next session puts them where they were recorded.
#[test]
fn takes_left_by_an_interrupted_recording_are_offered_back() {
    let mut rig = recording_rig();
    rig.arm();
    rig.session.save().unwrap();
    run(&mut rig.session, RuntimeAction::RecordStart);
    for _ in 0..4 {
        rig.record_one_block();
    }
    rig.session.poll_audio().unwrap();
    assert_eq!(rig.session.leftover_takes(), 0, "a running recording");
    let RecordingRig {
        session,
        track,
        _dir,
        ..
    } = rig;
    let file = session.file().to_path_buf();
    // Dropping the session without stopping leaves what a crash would. The recorder thread
    // finishes the file on its own, so wait for it.
    drop(session);
    let (mut reopened, _) = Session::open(&file, ProcessKind::Cli).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while reopened.leftover_takes() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }

    assert_eq!(reopened.recover_takes().unwrap(), 1);

    let placement = reopened.state().placements.values().next().unwrap();
    assert_eq!(placement.track, track);
    assert!(!reopened.is_dirty());
    assert_eq!(reopened.leftover_takes(), 0);
}

#[test]
fn an_audition_with_a_bad_pitch_or_velocity_is_refused() {
    let mut rig = rig();
    let note = |pitch, velocity| RuntimeAction::AuditionNote {
        note: Some(AuditionNote {
            track: rig.track,
            part: Default::default(),
            pitch,
            velocity,
        }),
    };
    let bad = [note(128, 100), note(60, 0), note(60, 128)];
    let good = note(60, 100);

    for action in bad {
        assert!(rig.session.run(&action).is_err(), "{action:?}");
    }
    assert!(rig.session.run(&good).is_ok());
    assert!(
        rig.session
            .run(&RuntimeAction::AuditionNote { note: None })
            .is_ok()
    );
}

#[test]
fn replacing_the_generator_leaves_no_hung_note() {
    let mut rig = rig();
    rig.session
        .apply(EditCommand::TrackRemove { track: rig.track })
        .unwrap();
    let keys = TrackId::new(created(
        &mut rig.session,
        EditCommand::TrackAdd {
            name: "Keys".to_owned(),
            output: OutputTarget::Master,
            kind: TrackKind::Instrument,
        },
    ));
    let clip = ClipId::new(created(
        &mut rig.session,
        EditCommand::MidiClipAdd {
            length: Tick(9_600),
        },
    ));
    rig.session
        .apply(EditCommand::MidiNoteAdd {
            part: PartNumber::FIRST,
            clip,
            start: Tick(0),
            length: Tick(9_600),
            pitch: 60,
            velocity: 100,
            channel: 0,
        })
        .unwrap();
    rig.session
        .apply(EditCommand::PlacementAdd {
            clip,
            track: keys,
            start: Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();
    let replace = |session: &mut Session| {
        session
            .apply(EditCommand::GeneratorReplace {
                target: DeviceTarget::Track(keys),
                device: DeviceKind::Stock(StockDevice::Synth(Default::default())),
            })
            .unwrap();
    };
    // Longer than the synth's release.
    let tail = 200;

    let audition = |note| RuntimeAction::AuditionNote { note };
    run(
        &mut rig.session,
        audition(Some(AuditionNote {
            track: keys,
            part: Default::default(),
            pitch: 72,
            velocity: 100,
        })),
    );
    assert!(peak_after(&mut rig.engine, 4) > 0.0);
    replace(&mut rig.session);
    run(&mut rig.session, audition(None));
    assert_eq!(peak_after(&mut rig.engine, tail), 0.0);

    run(&mut rig.session, RuntimeAction::TransportPlay);
    assert!(peak_after(&mut rig.engine, 4) > 0.0);
    replace(&mut rig.session);
    run(&mut rig.session, RuntimeAction::TransportStop);
    assert_eq!(peak_after(&mut rig.engine, tail), 0.0);
}

#[test]
fn a_project_with_both_kinds_of_container_plays() {
    let mut rig = rig();
    let wrap = |session: &mut Session, device| {
        created(
            session,
            EditCommand::DeviceWrap {
                devices: vec![device],
                name: None,
            },
        )
    };
    wrap(&mut rig.session, rig.gain);
    let keys = TrackId::new(created(
        &mut rig.session,
        EditCommand::TrackAdd {
            name: "Keys".to_owned(),
            output: OutputTarget::Master,
            kind: TrackKind::Instrument,
        },
    ));
    let synth = rig.session.state().tracks[&keys].device_chain[0];
    wrap(&mut rig.session, synth);

    run(&mut rig.session, RuntimeAction::TransportPlay);

    // The effect container passes the tone through.
    assert!(peak_after(&mut rig.engine, 4) > 0.01);
}

#[test]
fn a_live_chain_fader_reaches_the_playing_engine_before_the_drag_ends() {
    let mut rig = rig();
    let wrap = EditCommand::DeviceWrap {
        devices: vec![rig.gain],
        name: None,
    };
    created(&mut rig.session, wrap);
    let chain = *rig.session.state().chains.keys().next().unwrap();
    run(&mut rig.session, RuntimeAction::TransportPlay);
    let loud = peak_after(&mut rig.engine, 4);
    assert!(rig.session.telemetry().unwrap().chains[&chain].peak() > 0.0);

    rig.session.begin_transaction("Chain gain").unwrap();
    rig.session
        .apply_live(EditCommand::ChainSetMixer {
            chain,
            gain_db: Some(-20.0),
            pan: None,
            mute: None,
            solo: None,
        })
        .unwrap();
    let quiet = peak_after(&mut rig.engine, 4);
    rig.session.commit_transaction().unwrap();

    assert!(quiet < loud * 0.2, "loud {loud}, quiet {quiet}");
}
