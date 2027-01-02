//! A project with the two test plugins, and an engine without a sound card.

#![allow(dead_code)]

use daw_test_plugins::{CLAP, Editor, Fault, TestPlugins, VST3};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use daw_audio::{AudioEngine, offline_config};
use daw_core::{EngineHandle, ProcessKind, Session};
use daw_model::{
    AudioEvent, AuditionNote, DeviceId, DeviceTarget, EditCommand, ExternalDeviceStatus, ParamId,
    PluginFormat, RuntimeAction, TrackId, TrackKind,
};
use tempfile::TempDir;

use super::{Listed, project_path, test_plugin, write_catalog};

/// The level of the synth's note at velocity 127, on each side of a centred track.
pub const NOTE: f32 = 0.25;

/// Callbacks a note is held for. A note struck on an idle engine resets it, and it then plays
/// silence until the plugins' tails are used up. How fast that goes depends on the machine, so
/// this outlasts the engine's 3 s limit for it, about 71 callbacks.
const HELD_BLOCKS: usize = 80;

struct Bundles {
    clap: PathBuf,
    vst3: PathBuf,
}

static BUNDLES: OnceLock<Bundles> = OnceLock::new();

/// The file name to install under and the gain to ask for, to get `fault`.
fn pick(plugins: &TestPlugins, fault: Option<Fault>) -> Pick {
    fault.map_or(("test", plugins.gain), |fault| plugins.fault(fault))
}

/// A file name to install under and the gain to ask for.
type Pick = (&'static str, &'static str);

/// One catalog for the whole binary, naming bundles of both formats that outlive every test.
/// The first call picks the gains.
fn catalog(clap_pick: Pick, vst3_pick: Pick) {
    BUNDLES.get_or_init(|| {
        // In the state folder, which a later run removes: a static is never dropped.
        let dir = super::state_dir().join("bundles");
        let install = |plugins: &TestPlugins, folder: &str, (stem, _): Pick| {
            plugins.install(&dir, &format!("{folder}/{stem}")).unwrap()
        };
        let clap = install(&CLAP, "clap", clap_pick);
        let vst3 = install(&VST3, "vst3", vst3_pick);
        // "Side Input", which for CLAP is only in a bundle with that name.
        let side_input = CLAP.side_input(2);
        let clap_side = install(&CLAP, "clap", side_input);
        write_catalog(&[
            Listed {
                plugins: &CLAP,
                gain: clap_pick.1,
                bundle: &clap,
            },
            Listed {
                plugins: &VST3,
                gain: vst3_pick.1,
                bundle: &vst3,
            },
            Listed {
                plugins: &CLAP,
                gain: side_input.1,
                bundle: &clap_side,
            },
            Listed {
                plugins: &VST3,
                gain: VST3.side_input(2).1,
                bundle: &vst3,
            },
        ]);
        Bundles { clap, vst3 }
    });
}

/// The bundle [`catalog`] installed for `plugins`.
pub fn bundle(plugins: &TestPlugins) -> PathBuf {
    let bundles = BUNDLES.get().unwrap();
    match plugins.format {
        PluginFormat::Clap => bundles.clap.clone(),
        PluginFormat::Vst3 => bundles.vst3.clone(),
    }
}

pub struct Setup {
    pub session: Session,
    pub track: TrackId,
    pub gain: DeviceId,
    pub dir: TempDir,
    pub plugins: &'static TestPlugins,
    /// The ID of the gain, which picks its fault for VST3.
    pub gain_id: &'static str,
}

/// An instrument track with the test synth and the test gain.
pub fn setup(plugins: &'static TestPlugins, fault: Option<Fault>) -> Setup {
    setup_with(plugins, pick(&CLAP, fault), pick(&VST3, fault))
}

/// With the gain that has a window.
pub fn setup_editor(plugins: &'static TestPlugins) -> Setup {
    let (clap, vst3) = (CLAP.editor(Editor::Plain), VST3.editor(Editor::Plain));
    setup_with(plugins, clap, vst3)
}

fn setup_with(plugins: &'static TestPlugins, clap_pick: Pick, vst3_pick: Pick) -> Setup {
    catalog(clap_pick, vst3_pick);
    let (_, gain_id) = match plugins.format {
        PluginFormat::Clap => clap_pick,
        PluginFormat::Vst3 => vst3_pick,
    };
    let dir = TempDir::new().unwrap();
    let file = project_path(&dir, "live.arc");
    let mut session = Session::create(&file, 48_000, 120.0, ProcessKind::Cli).unwrap();
    let add = EditCommand::TrackAdd {
        name: "Synth".to_owned(),
        output: Default::default(),
        kind: TrackKind::Instrument,
    };
    let track = TrackId::new(session.apply(add).unwrap().created.unwrap());
    let generator = EditCommand::GeneratorReplace {
        target: DeviceTarget::Track(track),
        device: test_plugin(plugins, plugins.synth),
    };
    session.apply(generator).unwrap();
    let effect = EditCommand::DeviceInsert {
        target: DeviceTarget::Track(track),
        index: None,
        name: None,
        device: test_plugin(plugins, gain_id),
    };
    let gain = DeviceId::new(session.apply(effect).unwrap().created.unwrap());
    // No delay, so the output does not trail the note.
    let delay = EditCommand::SetDeviceParam {
        device: gain,
        param: ParamId::Plugin(plugins.latency_param()),
        value: plugins.latency_value(0),
    };
    session.apply(delay).unwrap();
    Setup {
        session,
        track,
        gain,
        dir,
        plugins,
        gain_id,
    }
}

impl Setup {
    pub fn start(&mut self) -> (AudioEngine, Vec<AudioEvent>) {
        let engine = self.attach();
        (engine, self.settle())
    }

    /// Attaches a new engine without waiting for the plugins.
    pub fn attach(&mut self) -> AudioEngine {
        let (handle, engine) = EngineHandle::start_manual(
            self.session.file(),
            self.session.state(),
            offline_config(48_000),
            48_000,
            None,
        )
        .unwrap();
        self.session.attach_engine(handle).unwrap();
        engine
    }

    pub fn settle(&mut self) -> Vec<AudioEvent> {
        self.session
            .wait_for_plugins(Instant::now() + Duration::from_secs(60))
            .unwrap()
    }

    pub fn status(&mut self) -> Option<ExternalDeviceStatus> {
        self.session.telemetry().unwrap().plugins.remove(&self.gain)
    }

    /// The loudest sample while a note is held on the track.
    pub fn peak(&mut self, engine: &mut AudioEngine) -> f32 {
        let note = AuditionNote {
            track: self.track,
            part: Default::default(),
            pitch: 69,
            velocity: 127,
        };
        self.session
            .run(&RuntimeAction::AuditionNote { note: Some(note) })
            .unwrap();
        let mut out = vec![0.0_f32; 4096];
        let mut peak = 0.0_f32;
        for _ in 0..HELD_BLOCKS {
            // Shown when a level is wrong: a plugin that failed says so here.
            let events = self.session.poll_audio().unwrap();
            if !events.is_empty() {
                println!("{events:?}");
            }
            engine.fill(&mut out, 2);
            peak = out.iter().fold(peak, |peak, sample| peak.max(sample.abs()));
        }
        self.session
            .run(&RuntimeAction::AuditionNote { note: None })
            .unwrap();
        for _ in 0..4 {
            engine.fill(&mut out, 2);
        }
        peak
    }
}

/// Centre pan leaves each side at this share of the note.
pub fn centred(level: f32) -> f32 {
    level * std::f32::consts::FRAC_1_SQRT_2
}

#[track_caller]
pub fn assert_level(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 0.01,
        "{actual} is not {expected}"
    );
}
