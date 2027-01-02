//! Renders projects that play the test plugins.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use common::project_path;
use daw_core::{ProcessKind, RenderOptions, RenderReport, Session, render_mixdown_cancellable};
use daw_model::{
    ClipId, DeviceCategory, DeviceId, DeviceKind, DeviceTarget, EditCommand, ExternalDevice,
    ExternalParam, GroupId, OutputTarget, PartNumber, PluginCatalog, PluginInfo, PluginParamInfo,
    PluginRole, PluginStateRef, SidechainSource, Tick, TrackId, TrackKind,
};
use daw_test_plugins::{CLAP, Fault, TestPlugins, VST3, both_formats};
use tempfile::TempDir;

const CLICK_FRAME: usize = 1000;

struct Setup {
    dir: TempDir,
    session: Session,
    bundle: PathBuf,
    plugins: &'static TestPlugins,
    /// The ID of the gain, which picks its fault for VST3.
    gain: &'static str,
}

/// A project, and the test plugins with a gain that has `fault`.
fn setup(plugins: &'static TestPlugins, fault: Option<Fault>) -> Setup {
    let dir = TempDir::new().unwrap();
    let (stem, gain) = fault.map_or(("test", plugins.gain), |fault| plugins.fault(fault));
    let bundle = plugins.install(dir.path(), stem).unwrap();
    let file = project_path(&dir, "render.arc");
    let session = Session::create(&file, 48_000, 120.0, ProcessKind::Cli).unwrap();
    Setup {
        dir,
        session,
        bundle,
        plugins,
        gain,
    }
}

impl Setup {
    fn created(&mut self, command: EditCommand) -> u64 {
        self.session.apply(command).unwrap().created.unwrap()
    }

    fn created_none(&mut self, command: EditCommand) {
        self.session.apply(command).unwrap();
    }

    fn add_track(&mut self, kind: TrackKind) -> TrackId {
        TrackId::new(self.created(EditCommand::TrackAdd {
            name: "Track".to_owned(),
            output: OutputTarget::Parent,
            kind,
        }))
    }

    /// A track playing one sample of 0.25 at [`CLICK_FRAME`].
    fn add_click_track(&mut self) -> TrackId {
        let path = self.dir.path().join("click.wav");
        if !path.exists() {
            write_click(&path);
        }
        let clip = ClipId::new(self.created(EditCommand::ClipImport { path }));
        let track = self.add_track(TrackKind::default());
        self.session
            .apply(EditCommand::PlacementAdd {
                clip,
                track,
                start: Tick(0),
                end: None,
                sub_track: None,
            })
            .unwrap();
        track
    }

    fn add_plugin(&mut self, track: TrackId, plugin_id: &str, values: &[(u32, f64)]) -> DeviceId {
        let device = plugin(self.plugins, plugin_id, values);
        DeviceId::new(self.created(EditCommand::DeviceInsert {
            target: DeviceTarget::Track(track),
            index: None,
            name: None,
            device,
        }))
    }

    fn catalog(&self) -> PluginCatalog {
        let plugin = |id: &str, role| PluginInfo {
            format: self.plugins.format,
            id: id.to_owned(),
            name: "Test Plugin".to_owned(),
            vendor: String::new(),
            version: "1.0".to_owned(),
            description: String::new(),
            role,
            features: Vec::new(),
            bundle_path: self.bundle.clone(),
            bridged: false,
            audio_inputs: Vec::new(),
            audio_outputs: vec![2],
            side_inputs: Some(Vec::new()),
            receives_midi: false,
            has_gui: false,
            params: Vec::new(),
        };
        PluginCatalog {
            plugins: vec![
                plugin(self.gain, PluginRole::Effect),
                plugin(self.plugins.synth, PluginRole::Generator),
            ],
            blocked: Vec::new(),
        }
    }

    /// The report and the left channel.
    fn render(&self) -> (RenderReport, Vec<f32>) {
        self.render_with(self.catalog())
    }

    fn render_with(&self, catalog: PluginCatalog) -> (RenderReport, Vec<f32>) {
        let out = self.dir.path().join("out.wav");
        let options = RenderOptions {
            states: self.session.plugin_states(),
            catalog: Some(catalog),
            ..RenderOptions::default()
        };
        let report = render_mixdown_cancellable(
            self.session.file(),
            self.session.state(),
            &out,
            &options,
            &AtomicBool::new(false),
        )
        .unwrap();
        (report, left_channel(&out))
    }
}

fn plugin(plugins: &TestPlugins, plugin_id: &str, values: &[(u32, f64)]) -> DeviceKind {
    let category = if plugin_id == plugins.synth {
        DeviceCategory::Generator
    } else {
        DeviceCategory::Effect
    };
    DeviceKind::External(ExternalDevice {
        format: plugins.format,
        plugin_id: plugin_id.to_owned(),
        plugin_name: "Test Plugin".to_owned(),
        vendor: String::new(),
        plugin_version: "1.0".to_owned(),
        category,
        bundle_hint: None,
        state: PluginStateRef::default(),
        params: values
            .iter()
            .map(|&(id, value)| (id, param(id, value)))
            .collect(),
        pinned_params: Vec::new(),
        overlapping_notes: None,
    })
}

fn param(id: u32, value: f64) -> ExternalParam {
    ExternalParam {
        info: PluginParamInfo {
            id,
            name: format!("P{id}"),
            module: String::new(),
            min: -60.0,
            max: 4096.0,
            default: 0.0,
            step: None,
            read_only: false,
            hidden: false,
            automatable: true,
            modulatable: false,
        },
        value: Some(value),
    }
}

fn write_click(path: &Path) {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    for frame in 0..4000 {
        let sample: f32 = if frame == CLICK_FRAME { 0.25 } else { 0.0 };
        writer.write_sample(sample).unwrap();
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
}

fn left_channel(path: &Path) -> Vec<f32> {
    let mut reader = hound::WavReader::open(path).unwrap();
    reader
        .samples::<f32>()
        .step_by(2)
        .map(Result::unwrap)
        .collect()
}

fn dry_peak(plugins: &'static TestPlugins) -> f32 {
    let mut setup = setup(plugins, None);
    setup.add_click_track();
    setup.render().1[CLICK_FRAME]
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

fn a_delayed_plugin_track_stays_aligned(plugins: &'static TestPlugins) {
    let dry = dry_peak(plugins);
    let mut setup = setup(plugins, None);
    setup.add_click_track();
    let delayed = setup.add_click_track();
    setup.add_plugin(
        delayed,
        setup.gain,
        &[(plugins.latency_param(), plugins.latency_value(64))],
    );

    let (report, left) = setup.render();

    assert_eq!(report.warnings, Vec::<String>::new());
    assert!(close(left[CLICK_FRAME], 2.0 * dry), "{}", left[CLICK_FRAME]);
    let elsewhere = left
        .iter()
        .enumerate()
        .filter(|(frame, sample)| *frame != CLICK_FRAME && sample.abs() > 1e-6)
        .count();
    assert_eq!(elsewhere, 0);
}

fn a_synth_note_is_heard_and_its_release_is_not_cut(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    let track = setup.add_track(TrackKind::Instrument);
    let device = plugin(plugins, plugins.synth, &[]);
    setup
        .session
        .apply(EditCommand::GeneratorReplace {
            target: DeviceTarget::Track(track),
            device,
        })
        .unwrap();
    let clip = ClipId::new(setup.created(EditCommand::MidiClipAdd { length: Tick(960) }));
    setup
        .session
        .apply(EditCommand::MidiNoteAdd {
            part: PartNumber::FIRST,
            clip,
            start: Tick(0),
            length: Tick(960),
            pitch: 69,
            velocity: 127,
            channel: 0,
        })
        .unwrap();
    setup
        .session
        .apply(EditCommand::PlacementAdd {
            clip,
            track,
            start: Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();

    let (report, left) = setup.render();

    let clip_frames = 24_000;
    assert_eq!(report.warnings, Vec::<String>::new());
    assert!(left.len() >= clip_frames + 480, "{}", left.len());
    assert!(left[..clip_frames].iter().any(|sample| sample.abs() > 0.1));
    let release = &left[clip_frames..clip_frames + 480];
    assert!(release.iter().any(|sample| sample.abs() > 0.05));
}

fn two_instances_keep_their_own_gain(plugins: &'static TestPlugins) {
    let dry = dry_peak(plugins);
    let mut setup = setup(plugins, None);
    for gain_db in [0.0, -6.0] {
        let track = setup.add_click_track();
        setup.add_plugin(
            track,
            setup.gain,
            &[
                (plugins.gain_param(), plugins.gain_value(gain_db)),
                (plugins.latency_param(), plugins.latency_value(0)),
            ],
        );
    }

    let (_, left) = setup.render();

    let expected = dry * (1.0 + 10.0_f32.powf(-6.0 / 20.0));
    assert!(close(left[CLICK_FRAME], expected), "{}", left[CLICK_FRAME]);
}

fn the_sessions_unsaved_state_is_the_one_exported(plugins: &'static TestPlugins) {
    let dry = dry_peak(plugins);
    let mut setup = setup(plugins, None);
    let track = setup.add_click_track();
    let device = setup.add_plugin(track, setup.gain, &[]);
    setup
        .session
        .load_state(device, plugins.state(setup.gain, 0.0, 0, true))
        .unwrap();

    let (report, left) = setup.render();

    assert_eq!(report.warnings, Vec::<String>::new());
    assert!(close(left[CLICK_FRAME], -dry), "{}", left[CLICK_FRAME]);
}

fn a_missing_plugin_and_a_bad_state_are_named_in_warnings(plugins: &'static TestPlugins) {
    let dry = dry_peak(plugins);
    let mut setup = setup(plugins, None);
    let track = setup.add_click_track();
    setup.add_plugin(track, "test.missing", &[]);
    let bad = setup.add_plugin(track, setup.gain, &[]);
    setup.session.load_state(bad, b"junk".to_vec()).unwrap();

    let (report, left) = setup.render();

    assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
    assert!(report.warnings.iter().any(|warning| warning.ends_with(
        "uses Test Plugin, which is not installed or not scanned, so the export leaves it out"
    )));
    assert!(report.warnings.iter().any(|warning| {
        warning.contains("could not be loaded (its saved state could not be restored:")
    }));
    assert!(close(left[CLICK_FRAME], dry), "{}", left[CLICK_FRAME]);
}

fn a_nan_plugin_leaves_a_finite_file_and_a_warning(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, Some(Fault::Nan));
    let track = setup.add_click_track();
    setup.add_plugin(track, setup.gain, &[]);

    let (report, left) = setup.render();

    assert!(left.iter().all(|sample| sample.is_finite()));
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert!(
        report.warnings[0].ends_with("stopped working during the export, so part of it is missing")
    );
}

fn a_render_with_plugins_off_says_which_it_left_out(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    let track = setup.add_click_track();
    setup.add_plugin(track, setup.gain, &[]);
    let options = RenderOptions {
        play_plugins: false,
        ..RenderOptions::default()
    };

    let report = render_mixdown_cancellable(
        setup.session.file(),
        setup.session.state(),
        &setup.dir.path().join("off.wav"),
        &options,
        &AtomicBool::new(false),
    )
    .unwrap();

    assert!(
        report.warnings[0].ends_with("is a third-party plugin, left out because plugins are off")
    );
}

/// A click through the test gain of one format, turned down and delayed.
fn exported(plugins: &'static TestPlugins) -> Vec<f32> {
    let mut setup = setup(plugins, None);
    let track = setup.add_click_track();
    let values = [
        (plugins.gain_param(), plugins.gain_value(-6.0)),
        (plugins.latency_param(), plugins.latency_value(64)),
    ];
    setup.add_plugin(track, setup.gain, &values);
    let (report, left) = setup.render();
    assert_eq!(report.warnings, Vec::<String>::new());
    left
}

#[test]
fn both_formats_export_the_same_audio() {
    let (clap, vst3) = (exported(&CLAP), exported(&VST3));

    assert!(clap.iter().any(|sample| sample.abs() > 0.05));
    assert_eq!(clap.len(), vst3.len());
    for (frame, (a, b)) in clap.iter().zip(&vst3).enumerate() {
        assert!((a - b).abs() < 1e-6, "frame {frame}: {a} and {b}");
    }
}

fn a_plugin_in_a_bypassed_container_is_not_loaded(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    let track = setup.add_click_track();
    let device = setup.add_plugin(track, "test.missing", &[]);
    let container = DeviceId::new(setup.created(EditCommand::DeviceWrap {
        devices: vec![device],
        name: None,
    }));
    let switch = |bypassed| EditCommand::DeviceSetBypass {
        device: container,
        bypassed,
    };

    setup.session.apply(switch(true)).unwrap();
    let (off, _) = setup.render();
    setup.session.apply(switch(false)).unwrap();
    let (on, _) = setup.render();

    assert_eq!(off.warnings, Vec::<String>::new());
    assert_eq!(on.warnings.len(), 1, "{:?}", on.warnings);
}

fn a_plugin_on_a_group_is_exported(plugins: &'static TestPlugins) {
    let dry = dry_peak(plugins);
    let mut setup = setup(plugins, None);
    let track = setup.add_click_track();
    let group = GroupId::new(setup.created(EditCommand::GroupAdd {
        name: None,
        tracks: vec![track],
    }));
    let values = [(plugins.gain_param(), plugins.gain_value(-6.0))];
    let device = plugin(plugins, setup.gain, &values);
    setup.created(EditCommand::DeviceInsert {
        target: DeviceTarget::Group(group),
        index: None,
        name: None,
        device,
    });

    let (report, left) = setup.render();

    assert_eq!(report.warnings, Vec::<String>::new());
    let expected = dry * 10.0_f32.powf(-6.0 / 20.0);
    assert!(close(left[CLICK_FRAME], expected), "{}", left[CLICK_FRAME]);
}

fn a_rendered_side_signal_is_the_source(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    let (stem, side_id) = plugins.side_input(2);
    // The CLAP "Side Input" is in a bundle of its own name.
    let side_dir = setup.dir.path().join("side");
    std::fs::create_dir(&side_dir).unwrap();
    let side_bundle = plugins.install(&side_dir, stem).unwrap();
    let kick = setup.add_click_track();
    let (_, source) = setup.render();

    let bass = setup.add_track(TrackKind::default());
    let delay = (plugins.latency_param(), plugins.latency_value(64));
    let device = setup.add_plugin(bass, side_id, &[delay]);
    setup.created_none(EditCommand::RoutingSetSidechain {
        to_device: device,
        port: 1,
        from: SidechainSource::Track(kick),
        pre_fader: true,
    });
    setup.created_none(EditCommand::TrackSetMixer {
        track: kick,
        gain_db: None,
        pan: None,
        mute: Some(true),
        solo: None,
    });
    let mut catalog = setup.catalog();
    let mut side = catalog.plugins[0].clone();
    side.id = side_id.to_owned();
    side.bundle_path = side_bundle;
    catalog.plugins.push(side);

    let (report, bounced) = setup.render_with(catalog);

    assert_eq!(report.warnings, Vec::<String>::new());
    assert!(source.iter().any(|&sample| sample != 0.0));
    // The plugin's delay is made up for, so the bounce lines up with the source.
    let frames = source.len().min(bounced.len());
    assert_eq!(bounced[..frames], source[..frames]);
    assert!(bounced[frames..].iter().all(|&sample| sample == 0.0));
}

both_formats!(
    a_rendered_side_signal_is_the_source,
    a_plugin_on_a_group_is_exported,
    a_plugin_in_a_bypassed_container_is_not_loaded,
    a_delayed_plugin_track_stays_aligned,
    a_synth_note_is_heard_and_its_release_is_not_cut,
    two_instances_keep_their_own_gain,
    the_sessions_unsaved_state_is_the_one_exported,
    a_missing_plugin_and_a_bad_state_are_named_in_warnings,
    a_nan_plugin_leaves_a_finite_file_and_a_warning,
    a_render_with_plugins_off_says_which_it_left_out,
);

#[test]
fn a_render_gives_overlapping_notes_to_a_plugin_that_tells_them_apart() {
    // The synth of `overlap.clap` says it can; the user can still say no.
    for (allowed, voices) in [(None, 2.0), (Some(false), 1.0)] {
        let mut setup = setup(&CLAP, None);
        setup.bundle = CLAP.install(setup.dir.path(), "overlap").unwrap();
        let track = setup.add_track(TrackKind::Instrument);
        let device = plugin(&CLAP, CLAP.synth, &[]);
        let device = DeviceId::new(setup.created(EditCommand::GeneratorReplace {
            target: DeviceTarget::Track(track),
            device,
        }));
        setup
            .session
            .apply(EditCommand::DeviceSetOverlappingNotes { device, allowed })
            .unwrap();
        let clip = ClipId::new(setup.created(EditCommand::MidiClipAdd { length: Tick(960) }));
        setup.created(EditCommand::MidiNoteAdd {
            part: PartNumber::FIRST,
            clip,
            start: Tick(0),
            length: Tick(960),
            pitch: 69,
            velocity: 127,
            channel: 0,
        });
        // A quarter of a second later, a whole number of the note's cycles.
        for start in [Tick(0), Tick(480)] {
            setup.created(EditCommand::PlacementAdd {
                clip,
                track,
                start,
                end: None,
                sub_track: None,
            });
        }

        let left = setup.render().1;

        // From after the release of the note that a held key is struck again over.
        let peak = left[13_000..24_000]
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        // The centre of the pan law takes 3 dB.
        let voice = 0.25 * std::f32::consts::FRAC_1_SQRT_2;
        assert!((peak - voice * voices).abs() < 0.01, "{allowed:?}: {peak}");
    }
}
