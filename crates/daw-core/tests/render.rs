mod common;

use std::fs;
use std::path::{Path, PathBuf};

use std::sync::atomic::AtomicBool;

use common::project_path;
use daw_core::{
    ActionResult, CoreError, ProcessKind, RenderOptions, Session, render_mixdown,
    render_mixdown_cancellable, spread_overlaps,
};
use daw_model::{
    ClipId, DeviceId, DeviceKind, DeviceTarget, EditCommand, EqParam, GainParam, GainParams,
    MixerChannel, OutputTarget, ParamId, ParametricEqParams, PartNumber, RuntimeAction,
    StockDevice, SynthParam, Tick, TrackId, TrackKind,
};
use tempfile::TempDir;

const GOLDEN_TOLERANCE: f32 = 1e-5;

fn tone() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav")
}

fn golden_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/mix.wav")
}

fn created(session: &mut Session, command: EditCommand) -> u64 {
    session.apply(command).unwrap().created.unwrap()
}

fn add_instrument(session: &mut Session, name: &str) -> TrackId {
    TrackId::new(created(
        session,
        EditCommand::TrackAdd {
            name: name.to_owned(),
            output: OutputTarget::Parent,
            kind: TrackKind::Instrument,
        },
    ))
}

fn add_track(session: &mut Session, name: &str, output: OutputTarget) -> TrackId {
    let name = name.to_owned();
    TrackId::new(created(
        session,
        EditCommand::TrackAdd {
            name,
            output,
            kind: Default::default(),
        },
    ))
}

fn add_device(session: &mut Session, track: TrackId, device: StockDevice) -> DeviceId {
    let command = EditCommand::DeviceInsert {
        target: DeviceTarget::Track(track),
        index: None,
        name: None,
        device: DeviceKind::Stock(device),
    };
    DeviceId::new(created(session, command))
}

fn set_param(session: &mut Session, device: DeviceId, param: ParamId, value: f64) {
    session
        .apply(EditCommand::SetDeviceParam {
            device,
            param,
            value,
        })
        .unwrap();
}

/// The fixture tone on a track with Gain and an EQ boost, and again on a second track that
/// reaches the master through a bus and a post-fader send.
fn mix_project(dir: &TempDir) -> Session {
    let mut session = Session::create(
        &project_path(dir, "demo.arc"),
        48_000,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap();
    let clip = ClipId::new(created(
        &mut session,
        EditCommand::ClipImport { path: tone() },
    ));
    let vocals = add_track(&mut session, "Vocals", OutputTarget::Parent);
    let reverb = add_track(&mut session, "Reverb bus", OutputTarget::Parent);
    let guitar = add_track(&mut session, "Guitar", OutputTarget::Bus(reverb));

    for (track, start) in [(vocals, 0), (guitar, 480)] {
        session
            .apply(EditCommand::PlacementAdd {
                clip,
                track,
                start: Tick(start),
                end: None,
                sub_track: None,
            })
            .unwrap();
    }

    let gain = add_device(
        &mut session,
        vocals,
        StockDevice::Gain(GainParams::default()),
    );
    set_param(&mut session, gain, ParamId::Gain(GainParam::GainDb), -3.0);
    let eq = add_device(
        &mut session,
        vocals,
        StockDevice::ParametricEq(ParametricEqParams::default()),
    );
    for (param, value) in [
        (EqParam::Enabled, 1.0),
        (EqParam::FreqHz, 1_000.0),
        (EqParam::GainDb, 6.0),
    ] {
        set_param(&mut session, eq, ParamId::Eq { band: 0, param }, value);
    }
    session
        .apply(EditCommand::TrackSetMixer {
            track: guitar,
            gain_db: Some(-6.0),
            pan: Some(0.3),
            mute: None,
            solo: None,
        })
        .unwrap();
    session
        .apply(EditCommand::RoutingAddSend {
            from: MixerChannel::Track(vocals),
            to_bus: reverb,
            gain_db: -12.0,
            pre_fader: false,
        })
        .unwrap();
    session
}

fn read_wav(path: &Path) -> (hound::WavSpec, Vec<f32>) {
    let mut reader = hound::WavReader::open(path).unwrap();
    let samples = reader.samples::<f32>().map(Result::unwrap).collect();
    (reader.spec(), samples)
}

/// Compares a render with its golden file, or writes the file when `DAW_UPDATE_GOLDEN` is set.
fn assert_matches_golden(out: &Path, golden_file: &Path, frames: u64) {
    if std::env::var_os("DAW_UPDATE_GOLDEN").is_some() {
        fs::create_dir_all(golden_file.parent().unwrap()).unwrap();
        fs::copy(out, golden_file).unwrap();
    }
    let (spec, actual) = read_wav(out);
    let (golden_spec, golden) = read_wav(golden_file);
    assert_eq!(spec, golden_spec);
    assert_eq!(actual.len(), golden.len(), "length differs");
    assert_eq!(actual.len() as u64, frames * 2);
    for (index, (got, want)) in actual.iter().zip(&golden).enumerate() {
        assert!(
            (got - want).abs() <= GOLDEN_TOLERANCE,
            "sample {index}: got {got}, golden {want}"
        );
    }
}

#[test]
fn the_mix_matches_the_golden_render() {
    let dir = TempDir::new().unwrap();
    let mut session = mix_project(&dir);
    let out = dir.path().join("mix.wav");

    let result = session
        .run(&RuntimeAction::RenderMixdown { out: out.clone() })
        .unwrap();

    let ActionResult::Rendered(report) = result else {
        panic!("render_mixdown should report a render");
    };
    assert_eq!(report.sample_rate, 48_000);
    assert!(report.warnings.is_empty());

    assert_matches_golden(&out, &golden_path(), report.frames);
}

fn synth_golden_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/synth.wav")
}

/// A short chord and a following note through the synth, with the filter envelope moving.
fn synth_project(dir: &TempDir) -> Session {
    let mut session = Session::create(
        &project_path(dir, "synth.arc"),
        48_000,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap();
    let keys = add_instrument(&mut session, "Keys");
    let clip = ClipId::new(created(
        &mut session,
        EditCommand::MidiClipAdd { length: Tick(480) },
    ));
    for (start, length, pitch) in [(0, 240, 48), (0, 240, 55), (240, 120, 64)] {
        session
            .apply(EditCommand::MidiNoteAdd {
                part: PartNumber::FIRST,
                clip,
                start: Tick(start),
                length: Tick(length),
                pitch,
                velocity: 100,
                channel: 0,
            })
            .unwrap();
    }
    session
        .apply(EditCommand::PlacementAdd {
            clip,
            track: keys,
            start: Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();
    let synth = session.state().tracks[&keys].device_chain[0];
    for (param, value) in [
        (SynthParam::CutoffHz, 600.0),
        (SynthParam::Resonance, 0.5),
        (SynthParam::FilterEnv, 3.0),
        (SynthParam::AmpRelease, 0.1),
    ] {
        set_param(&mut session, synth, ParamId::Synth(param), value);
    }
    session
}

#[test]
fn the_synth_matches_the_golden_render() {
    let dir = TempDir::new().unwrap();
    let session = synth_project(&dir);
    let out = dir.path().join("synth.wav");

    let report = render_mixdown(&project_path(&dir, "synth.arc"), session.state(), &out).unwrap();

    assert!(report.warnings.is_empty());
    assert_matches_golden(&out, &synth_golden_path(), report.frames);
}

#[test]
fn rendering_twice_gives_identical_files() {
    let dir = TempDir::new().unwrap();
    let session = mix_project(&dir);
    let first = dir.path().join("first.wav");
    let second = dir.path().join("second.wav");

    render_mixdown(
        &project_path(&dir, "demo.arc"),
        session_state(&session),
        &first,
    )
    .unwrap();
    render_mixdown(
        &project_path(&dir, "demo.arc"),
        session_state(&session),
        &second,
    )
    .unwrap();

    assert_eq!(fs::read(first).unwrap(), fs::read(second).unwrap());
}

fn session_state(session: &Session) -> &daw_model::ProjectState {
    session.state()
}

#[test]
fn a_render_leaves_no_temporary_file_behind() {
    let dir = TempDir::new().unwrap();
    let mut session = mix_project(&dir);
    let out = dir.path().join("mix.wav");

    session
        .run(&RuntimeAction::RenderMixdown { out: out.clone() })
        .unwrap();

    assert!(out.is_file());
    assert!(!dir.path().join("mix.wav.tmp").exists());
}

fn render_to_samples(session: &Session, dir: &TempDir, name: &str) -> Vec<f32> {
    let out = dir.path().join(name);
    render_mixdown(&project_path(dir, "demo.arc"), session.state(), &out).unwrap();
    read_wav(&out).1
}

fn tone_on_new_track(session: &mut Session) -> (TrackId, daw_model::PlacementId) {
    let clip = ClipId::new(created(session, EditCommand::ClipImport { path: tone() }));
    let track = TrackId::new(created(
        session,
        EditCommand::TrackAdd {
            name: "A".to_owned(),
            output: OutputTarget::Parent,
            kind: Default::default(),
        },
    ));
    let placement = daw_model::PlacementId::new(created(
        session,
        EditCommand::PlacementAdd {
            clip,
            track,
            start: Tick(0),
            end: None,
            sub_track: None,
        },
    ));
    (track, placement)
}

#[test]
fn a_cut_plays_the_same_audio_as_the_clip_it_was_cut_from() {
    let dir = TempDir::new().unwrap();
    let mut session = Session::create(
        &project_path(&dir, "demo.arc"),
        48_000,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap();
    let (_, placement) = tone_on_new_track(&mut session);
    let whole = render_to_samples(&session, &dir, "whole.wav");

    // 240 ticks at 120 bpm is exactly 6,000 samples at 48 kHz.
    session
        .apply(EditCommand::PlacementSplit {
            placements: vec![placement],
            at: Tick(240),
        })
        .unwrap();
    let cut = render_to_samples(&session, &dir, "cut.wav");
    assert_eq!(
        whole[..12_000],
        cut[..12_000],
        "the first half is untouched"
    );

    assert_eq!(whole, cut);
}

/// The fixture is 44.1 kHz in a 48 kHz project, so most cut positions fall between source
/// frames. A cut anywhere must still join to the sample.
#[test]
fn a_cut_of_a_resampled_file_joins_to_the_sample_at_any_position() {
    let dir = TempDir::new().unwrap();
    let mut session = Session::create(
        &project_path(&dir, "demo.arc"),
        48_000,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap();
    let (_, placement) = tone_on_new_track(&mut session);
    let whole = render_to_samples(&session, &dir, "whole.wav");

    for at in [1, 7, 13, 99, 241, 333, 401, 479] {
        session
            .apply(EditCommand::PlacementSplit {
                placements: vec![placement],
                at: Tick(at),
            })
            .unwrap();
        let cut = render_to_samples(&session, &dir, "cut.wav");
        assert_eq!(whole, cut, "a cut at tick {at} changed the audio");
        assert!(session.undo().unwrap());
    }
}

#[test]
fn spreading_overlapping_clips_leaves_the_audio_as_it_was() {
    let dir = TempDir::new().unwrap();
    let mut session = Session::create(
        &project_path(&dir, "demo.arc"),
        48_000,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap();
    let (track, first) = tone_on_new_track(&mut session);
    let clip = session.state().placements[&first].clip;
    for start in [120, 240] {
        session
            .apply(EditCommand::PlacementAdd {
                clip,
                track,
                start: Tick(start),
                end: None,
                sub_track: None,
            })
            .unwrap();
    }
    let before = render_to_samples(&session, &dir, "before.wav");
    let spread = spread_overlaps(session.state(), track);
    assert_eq!(spread.new_rows.len(), 2);

    let rows: Vec<_> = spread
        .new_rows
        .iter()
        .map(|_| {
            let command = EditCommand::SubTrackAdd { track, name: None };
            daw_model::SubTrackId::new(created(&mut session, command))
        })
        .collect();
    for (placement, row) in spread.moves {
        let daw_core::SpreadRow::New(index) = row else {
            panic!("the track had no sub-track");
        };
        session
            .apply(EditCommand::PlacementMove {
                placement,
                start: session.state().placements[&placement].range.start,
                track: Some(track),
                sub_track: Some(rows[index]),
            })
            .unwrap();
    }

    assert_eq!(render_to_samples(&session, &dir, "after.wav"), before);
}

#[test]
fn trimming_the_clip_start_keeps_the_audio_of_a_cut_second_half() {
    let dir = TempDir::new().unwrap();
    let mut session = Session::create(
        &project_path(&dir, "demo.arc"),
        48_000,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap();
    let (_, placement) = tone_on_new_track(&mut session);
    session
        .apply(EditCommand::PlacementSplit {
            placements: vec![placement],
            at: Tick(240),
        })
        .unwrap();
    let before = render_to_samples(&session, &dir, "before.wav");
    let clip = session.state().placements[&placement].clip;
    let (start, length) = {
        let clip = session.state().clips[&clip].as_audio().unwrap();
        (clip.source_start, clip.source_length)
    };

    // Dropping 1,000 source frames from the front also shortens what the first half holds
    // at the front, so it starts later, while the second half keeps playing the same audio.
    session
        .apply(EditCommand::ClipSetTrim {
            clip,
            source_start: start + 1_000,
            source_length: length - 1_000,
        })
        .unwrap();
    let after = render_to_samples(&session, &dir, "after.wav");

    let second_half = 12_000 * 2;
    assert_eq!(before[second_half..], after[second_half..]);
    let head = (1_000.0_f64 * 48_000.0 / 44_100.0).round() as usize * 2;
    assert!(after[..head].iter().all(|sample| *sample == 0.0));
}

#[test]
fn a_trim_that_would_empty_a_placement_is_refused_and_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = Session::create(
        &project_path(&dir, "demo.arc"),
        48_000,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap();
    let (_, placement) = tone_on_new_track(&mut session);
    session
        .apply(EditCommand::PlacementSplit {
            placements: vec![placement],
            at: Tick(240),
        })
        .unwrap();
    let clip = session.state().placements[&placement].clip;
    let before = session.state().clone();

    // The clip would end inside the first half's range and before the second half starts.
    let result = session.apply(EditCommand::ClipSetTrim {
        clip,
        source_start: 0,
        source_length: 4_000,
    });

    assert!(matches!(
        result,
        Err(daw_core::CoreError::TrimEmptiesPlacement { .. })
    ));
    assert_eq!(session.state(), &before);
}

#[test]
fn a_placement_trimmed_from_the_left_plays_the_later_part_of_the_audio() {
    let dir = TempDir::new().unwrap();
    let mut session = Session::create(
        &project_path(&dir, "demo.arc"),
        48_000,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap();
    let (_, placement) = tone_on_new_track(&mut session);
    let whole = render_to_samples(&session, &dir, "whole.wav");

    session
        .apply(EditCommand::PlacementResize {
            placement,
            start: Tick(240),
            end: Tick(480),
        })
        .unwrap();
    let trimmed = render_to_samples(&session, &dir, "trimmed.wav");

    // The placement now starts 6,000 samples (12,000 interleaved values) in. What comes
    // before is silence, and what follows is the original audio from that point.
    assert!(trimmed[..12_000].iter().all(|sample| *sample == 0.0));
    assert_eq!(whole[12_000..], trimmed[12_000..whole.len()]);
}

#[test]
fn an_empty_placement_renders_silence() {
    let dir = TempDir::new().unwrap();
    let mut session = Session::create(
        &project_path(&dir, "demo.arc"),
        48_000,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap();
    let (track, _) = tone_on_new_track(&mut session);
    let silent_track = TrackId::new(created(
        &mut session,
        EditCommand::TrackAdd {
            name: "B".to_owned(),
            output: OutputTarget::Parent,
            kind: Default::default(),
        },
    ));
    session
        .apply(EditCommand::PlacementAddEmpty {
            track: silent_track,
            start: Tick(0),
            end: Tick(3_840),
            sub_track: None,
        })
        .unwrap();
    let with_empty = render_to_samples(&session, &dir, "with_empty.wav");
    session
        .apply(EditCommand::TrackSetMixer {
            track,
            gain_db: None,
            pan: None,
            mute: Some(true),
            solo: None,
        })
        .unwrap();
    let muted = render_to_samples(&session, &dir, "muted.wav");

    assert!(with_empty.iter().any(|sample| *sample != 0.0));
    assert!(muted.iter().all(|sample| *sample == 0.0));
}

#[test]
fn a_cancelled_render_returns_cancelled_and_writes_no_file() {
    let dir = TempDir::new().unwrap();
    let session = mix_project(&dir);
    let out = dir.path().join("out.wav");

    let result = render_mixdown_cancellable(
        &project_path(&dir, "demo.arc"),
        session.state(),
        &out,
        &RenderOptions::default(),
        &AtomicBool::new(true),
    );

    assert!(matches!(result, Err(CoreError::Cancelled)));
    assert!(!out.exists());
    assert!(!dir.path().join("out.wav.tmp").exists());
}
