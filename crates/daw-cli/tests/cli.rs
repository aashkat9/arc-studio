use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use daw_clap_test_plugin::{GAIN_ID, SYNTH_ID, install};
use daw_core::{ProcessKind, Session};
use daw_model::brand::{APP_NAME, CLI_NAME};
use daw_model::{EditCommand, OutputTarget};
use daw_test_plugins::VST3;
use serde_json::{Value, json};
use tempfile::TempDir;

fn tone() -> String {
    concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../daw-core/tests/fixtures/tone.wav"
    )
    .to_owned()
}

/// Keeps the lock files of every project these tests open, here and in the CLI processes
/// they start, out of the user's folders. Both sides must agree on the folder.
fn state_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(daw_core::use_test_state_dir)
}

fn open_session(project_file: &Path) -> (Session, daw_core::OpenReport) {
    state_dir();
    Session::open(project_file, ProcessKind::Gui).unwrap()
}

fn run(project_file: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_arc"))
        .env("DAW_STATE_DIR", state_dir())
        .arg("--project")
        .arg(project_file)
        .args(args)
        .output()
        .unwrap()
}

/// Runs a command that must succeed and returns its trimmed stdout.
fn ok(project_file: &Path, args: &[&str]) -> String {
    let output = run(project_file, args);
    assert!(
        output.status.success(),
        "CLI {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn failure_text(project_file: &Path, args: &[&str]) -> String {
    let output = run(project_file, args);
    assert!(!output.status.success(), "CLI {args:?} should have failed");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn new_project_file(dir: &TempDir) -> PathBuf {
    let project_file = dir.path().join("demo.arc");
    ok(&project_file, &["new"]);
    project_file
}

fn inspect_json(project_file: &Path) -> Value {
    serde_json::from_str(&ok(project_file, &["inspect", "--json"])).unwrap()
}

#[test]
fn library_list_shows_the_sounds_of_the_chosen_folder() {
    let dir = TempDir::new().unwrap();
    let kicks = dir.path().join("Rusty/Kicks");
    std::fs::create_dir_all(&kicks).unwrap();
    std::fs::write(kicks.join("Kick.flac"), b"").unwrap();
    let list = |json: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_arc"))
            .args(["library", "list"])
            .args(json)
            .env("ARC_LIBRARY", dir.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };

    assert!(list(&[]).starts_with("Rusty\tKicks\tKick\t"));
    let listed: Value = serde_json::from_str(&list(&["--json"])).unwrap();
    assert_eq!(
        listed["kits"][0]["categories"][0]["sounds"][0]["name"],
        "Kick"
    );
}

#[test]
fn building_a_small_project_from_the_command_line() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);

    let track = ok(&project_file, &["track", "add", "--name", "Drums"]);
    let clip = ok(&project_file, &["clip", "import", &tone()]);
    let placement = ok(&project_file, &["place", "add", &clip, &track, "960"]);
    let device = ok(&project_file, &["device", "insert", &track, "eq"]);
    ok(
        &project_file,
        &["device", "set", &device, "eq.2.freq_hz", "1200"],
    );
    ok(
        &project_file,
        &["device", "set", &device, "eq.2.gain_db", "-3.5"],
    );
    ok(
        &project_file,
        &[
            "track",
            "mixer",
            &track,
            "--gain-db",
            "-6",
            "--mute",
            "true",
        ],
    );

    let project = inspect_json(&project_file);
    assert_eq!(project["tracks"][&track]["name"], "Drums");
    assert_eq!(project["tracks"][&track]["gain_db"], -6.0);
    assert_eq!(project["tracks"][&track]["mute"], true);
    assert_eq!(project["placements"][&placement]["range"]["start"], 960);
    let band = &project["devices"][&device]["kind"]["stock"]["parametric_eq"]["bands"][2];
    assert_eq!(band["freq_hz"], 1200.0);
    assert_eq!(band["gain_db"], -3.5);
    assert!(
        ok(&project_file, &["inspect"]).contains("Drums"),
        "the plain summary names the track"
    );
}

#[test]
fn a_synth_plays_a_midi_clip_from_the_command_line() {
    let dir = TempDir::new().unwrap();
    let project = new_project_file(&dir);
    let track = ok(
        &project,
        &["track", "add", "--name", "Keys", "--kind", "instrument"],
    );
    let clip = ok(&project, &["clip", "add-midi", "960"]);
    ok(&project, &["note", "add", &clip, "0", "960", "60"]);
    ok(&project, &["place", "add", &clip, &track, "0"]);
    let synth = inspect_json(&project)["tracks"][&track]["device_chain"][0].to_string();

    ok(
        &project,
        &["device", "set", &synth, "synth.osc1_octave", "-1"],
    );
    ok(
        &project,
        &["device", "set", &synth, "synth.amp_release", "0.5"],
    );
    let out = dir.path().join("synth.wav");
    let report = ok(&project, &["render", "--out", out.to_str().unwrap()]);

    let device = &inspect_json(&project)["devices"][&synth];
    assert_eq!(device["name"], "Basic Synth");
    assert_eq!(device["kind"]["stock"]["synth"]["osc1"]["octave"], -1);
    // Half a second of note and half a second of release, plus one frame.
    assert!(report.contains("48001 frames"), "{report}");
}

#[test]
fn a_drum_kit_built_from_the_command_line_is_heard_in_a_render() {
    let dir = TempDir::new().unwrap();
    let project = new_project_file(&dir);
    let kit = dir.path().join("kit");
    std::fs::create_dir_all(kit.join("Kicks")).unwrap();
    std::fs::copy(tone(), kit.join("Kicks/Kick.wav")).unwrap();
    let track = ok(
        &project,
        &["track", "add", "--name", "Drums", "--kind", "instrument"],
    );
    let device = ok(&project, &["device", "change", &track, "drum-kit"]);

    ok(
        &project,
        &["device", "kit", "load", &device, kit.to_str().unwrap()],
    );
    ok(&project, &["device", "set", &device, "drum.36.choke", "2"]);
    ok(&project, &["device", "pad", "set", &device, "37", &tone()]);
    ok(&project, &["device", "pad", "clear", &device, "37"]);
    assert!(failure_text(&project, &["device", "pad", "clear", &device, "37"]).contains("empty"));
    let params = ok(&project, &["device", "params", &device]);
    assert!(params.contains("drum.36.choke  2  0..4"), "{params}");
    ok(
        &project,
        &[
            "device",
            "pad",
            "layer",
            "add",
            &device,
            "36",
            &tone(),
            "--from",
            "100",
        ],
    );
    ok(
        &project,
        &["device", "pad", "layer", "split", &device, "36", "1", "90"],
    );
    ok(
        &project,
        &["device", "pad", "layer", "move", &device, "36", "0", "1"],
    );
    let pad =
        &inspect_json(&project)["devices"][&device]["kind"]["stock"]["drum_kit"]["pads"]["36"];
    assert_eq!(pad["layers"][1]["from"], 90, "{pad}");
    ok(
        &project,
        &["device", "pad", "layer", "remove", &device, "36", "1"],
    );

    let clip = ok(&project, &["clip", "add-midi", "960"]);
    ok(&project, &["note", "add", &clip, "0", "120", "36"]);
    ok(&project, &["place", "add", &clip, &track, "0"]);
    let wav = dir.path().join("out.wav");
    ok(&project, &["render", "--out", wav.to_str().unwrap()]);

    let loudest = hound::WavReader::open(&wav)
        .unwrap()
        .samples::<f32>()
        .map(|sample| sample.unwrap().abs())
        .fold(0.0, f32::max);
    assert!(loudest > 0.05, "{loudest}");
}

#[test]
fn send_set_changes_only_the_settings_it_is_given() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let track = ok(&project_file, &["track", "add", "--name", "Guitar"]);
    let bus = ok(&project_file, &["track", "add", "--name", "Reverb"]);
    ok(&project_file, &["send", "add", &track, &bus, "--pre-fader"]);

    ok(
        &project_file,
        &["send", "set", &track, &bus, "--gain-db", "-6"],
    );

    let project = inspect_json(&project_file);
    let send = &project["routing"]["sends"][0];
    assert_eq!(send["gain_db"], -6.0);
    assert_eq!(send["pre_fader"], true);
}

#[test]
fn send_set_on_a_missing_send_says_why() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let track = ok(&project_file, &["track", "add", "--name", "Guitar"]);
    let bus = ok(&project_file, &["track", "add", "--name", "Reverb"]);

    let reason = failure_text(
        &project_file,
        &["send", "set", &track, &bus, "--gain-db", "-6"],
    );

    assert!(reason.contains("send"), "{reason}");
}

#[test]
fn device_rename_changes_the_name_and_refuses_an_empty_one() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let track = ok(&project_file, &["track", "add", "--name", "Drums"]);
    let device = ok(&project_file, &["device", "insert", &track, "eq"]);

    ok(&project_file, &["device", "rename", &device, "Air boost"]);
    assert_eq!(
        inspect_json(&project_file)["devices"][&device]["name"],
        "Air boost"
    );

    let reason = failure_text(&project_file, &["device", "rename", &device, ""]);
    assert!(reason.contains("a name cannot be empty"), "{reason}");
    assert_eq!(
        inspect_json(&project_file)["devices"][&device]["name"],
        "Air boost"
    );
}

#[test]
fn a_track_cannot_be_renamed_to_nothing() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let track = ok(&project_file, &["track", "add", "--name", "Drums"]);

    let reason = failure_text(&project_file, &["track", "rename", &track, ""]);

    assert!(reason.contains("a name cannot be empty"), "{reason}");
    assert_eq!(
        inspect_json(&project_file)["tracks"][&track]["name"],
        "Drums"
    );
}

fn write_script(dir: &TempDir, script: &Value) -> String {
    let path = dir.path().join("script.json");
    fs::write(&path, script.to_string()).unwrap();
    path.to_str().unwrap().to_owned()
}

/// Reads the `$alias=id` lines a batch prints.
fn bound_ids(stdout: &str) -> std::collections::HashMap<String, String> {
    stdout
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, id)| (name.to_owned(), id.to_owned()))
        .collect()
}

#[test]
fn a_batch_script_can_refer_to_what_earlier_entries_created() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let gain = serde_json::json!({"stock": {"gain": {
        "gain_db": -3.0, "pan": 0.0, "invert_left": false, "invert_right": false, "mute": false
    }}});
    let script = write_script(
        &dir,
        &serde_json::json!([
            {"cmd": "track_add", "name": "Drums", "bind": "$drums"},
            {"cmd": "track_add", "name": "Bass", "bind": "$bass"},
            {"cmd": "clip_import", "path": tone(), "bind": "$loop"},
            {"cmd": "placement_add", "clip": "$loop", "track": "$drums", "start": 0},
            {"cmd": "device_insert", "target": {"track": "$bass"}, "device": gain, "bind": "$gain"},
            {"cmd": "track_set_output", "track": "$drums", "output": {"bus": "$bass"}},
        ]),
    );

    let printed = bound_ids(&ok(&project_file, &["batch", &script]));

    let project = inspect_json(&project_file);
    let (drums, bass) = (&printed["$drums"], &printed["$bass"]);
    assert_eq!(project["tracks"][drums]["output"]["bus"].to_string(), *bass);
    assert_eq!(
        project["tracks"][bass]["device_chain"][0].to_string(),
        printed["$gain"]
    );
    let placement = project["placements"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert_eq!(placement["track"].to_string(), *drums);
    assert_eq!(placement["clip"].to_string(), printed["$loop"]);
}

#[test]
fn a_batch_script_can_add_a_group_with_an_effect_and_a_send() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let gain = serde_json::json!({"stock": {"gain": {
        "gain_db": -3.0, "pan": 0.0, "invert_left": false, "invert_right": false, "mute": false
    }}});
    let script = write_script(
        &dir,
        &serde_json::json!([
            {"cmd": "track_add", "name": "Kick", "bind": "$kick"},
            {"cmd": "track_add", "name": "Reverb", "bind": "$reverb"},
            {"cmd": "group_add", "name": "Drums", "tracks": ["$kick"], "bind": "$g"},
            {"cmd": "device_insert", "target": {"group": "$g"}, "device": gain, "bind": "$gain"},
            {"cmd": "routing_add_send", "from": {"group": "$g"}, "to_bus": "$reverb"},
        ]),
    );

    let printed = bound_ids(&ok(&project_file, &["batch", &script]));

    let project = inspect_json(&project_file);
    let group = &project["groups"][&printed["$g"]];
    assert_eq!(group["tracks"][0].to_string(), printed["$kick"]);
    assert_eq!(group["device_chain"][0].to_string(), printed["$gain"]);
    let send = &project["routing"]["sends"][0];
    assert_eq!(send["from"]["group"].to_string(), printed["$g"]);
    assert_eq!(send["to_bus"].to_string(), printed["$reverb"]);
    let text = ok(&project_file, &["inspect"]);
    assert!(
        text.contains(&format!("group {} -> track", printed["$g"])),
        "{text}"
    );
}

#[test]
fn a_batch_script_can_write_a_midi_clip() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let script = write_script(
        &dir,
        &serde_json::json!([
            {"cmd": "track_add", "name": "Keys", "kind": "instrument", "bind": "$keys"},
            {"cmd": "midi_clip_add", "length": 3840, "bind": "$riff"},
            {"cmd": "midi_note_add", "clip": "$riff", "start": 0, "length": 480,
             "pitch": 60, "velocity": 100, "bind": "$note"},
            {"cmd": "midi_note_set", "clip": "$riff", "note": "$note", "pitch": 64},
            {"cmd": "midi_controller_set", "clip": "$riff", "tick": 0, "controller": 64,
             "value": 127},
            {"cmd": "placement_add", "clip": "$riff", "track": "$keys", "start": 960},
        ]),
    );

    let printed = bound_ids(&ok(&project_file, &["batch", &script]));

    let project = inspect_json(&project_file);
    let midi = &project["clips"][&printed["$riff"]]["midi"];
    assert_eq!(midi["parts"]["1"]["notes"][&printed["$note"]]["pitch"], 64);
    assert_eq!(midi["parts"]["1"]["controllers"][0]["value"], 127);
    let text = ok(&project_file, &["inspect"]);
    assert!(
        text.contains("midi  3840 ticks, 1 notes, 1 controller points"),
        "{text}"
    );
}

#[test]
fn a_failing_batch_saves_nothing() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let script = write_script(
        &dir,
        &serde_json::json!([
            {"cmd": "track_add", "name": "Drums"},
            {"cmd": "track_remove", "track": 4242},
        ]),
    );
    let before = inspect_json(&project_file);

    let error = failure_text(&project_file, &["batch", &script]);

    assert!(error.contains("script entry 2"), "{error}");
    assert_eq!(inspect_json(&project_file), before);
}

#[test]
fn a_batch_rejects_bad_entries_with_a_reason() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let cases = [
        (
            serde_json::json!([{"cmd": "track_remove", "track": "$nobody"}]),
            "$nobody is not bound",
        ),
        (
            serde_json::json!([{"cmd": "track_add", "name": "x", "surprise": 1}]),
            "unknown field",
        ),
        (
            serde_json::json!([{"cmd": "track_add", "name": "x", "bind": "drums"}]),
            "starting with $",
        ),
        (
            serde_json::json!([{"cmd": "track_add", "name": "x", "bind": "$a"},
                               {"cmd": "track_add", "name": "y", "bind": "$a"}]),
            "already bound",
        ),
        (
            serde_json::json!([{"cmd": "track_add", "name": "x"}, {"cmd": "track_rename",
                               "track": 1, "name": "y", "bind": "$r"}]),
            "creates nothing",
        ),
        (serde_json::json!([{"cmd": "undo"}]), "nothing to undo"),
        (
            serde_json::json!({"cmd": "track_add", "name": "x"}),
            "JSON array",
        ),
    ];

    for (script, expected) in cases {
        let error = failure_text(&project_file, &["batch", &write_script(&dir, &script)]);
        assert!(error.contains(expected), "{script}: {error}");
    }
}

#[test]
fn undo_inside_a_batch_reverts_the_previous_entry() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let script = write_script(
        &dir,
        &serde_json::json!([
            {"cmd": "track_add", "name": "Keep"},
            {"cmd": "track_add", "name": "Drop"},
            {"cmd": "undo"},
        ]),
    );

    ok(&project_file, &["batch", &script]);

    let tracks = inspect_json(&project_file)["tracks"].clone();
    assert_eq!(tracks.as_object().unwrap().len(), 1);
}

#[test]
fn editing_a_project_another_process_has_open_is_refused_but_inspecting_works() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let _holder = open_session(&project_file);

    let error = failure_text(&project_file, &["track", "add", "--name", "Nope"]);

    assert!(error.contains("locked by gui process"), "{error}");
    assert!(ok(&project_file, &["inspect"]).contains("sample rate"));
}

/// Leaves an unsaved track in an autosave, as a GUI session that crashed would.
fn leave_unsaved_autosave(project_file: &Path) {
    let (mut session, _) = open_session(project_file);
    session
        .apply(EditCommand::TrackAdd {
            name: "Unsaved".to_owned(),
            output: OutputTarget::Parent,
            kind: Default::default(),
        })
        .unwrap();
    session.autosave().unwrap().unwrap();
}

#[test]
fn recover_restores_an_autosave_that_was_never_saved() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    leave_unsaved_autosave(&project_file);

    ok(&project_file, &["recover"]);

    let tracks = inspect_json(&project_file)["tracks"].clone();
    assert_eq!(tracks.as_object().unwrap().len(), 1);
}

#[test]
fn commands_that_cannot_run_say_why() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let missing = dir.path().join("missing.arc");
    let out = dir.path().join("mix.wav");

    let error = failure_text(&project_file, &["recover"]);
    assert!(error.contains("nothing to recover"), "{error}");

    let error = failure_text(&project_file, &["new"]);
    assert!(error.contains("already exists"), "{error}");

    let error = failure_text(&missing, &["inspect"]);
    assert!(
        error.contains(&format!("not an {APP_NAME} project file")),
        "{error}"
    );

    let error = failure_text(&missing, &["render", "--out", out.to_str().unwrap()]);
    assert!(error.contains("missing.arc"), "{error}");
    assert!(!out.exists());
}

#[test]
fn edits_are_refused_while_an_autosave_waits_to_be_recovered() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    leave_unsaved_autosave(&project_file);
    let before = inspect_json(&project_file);

    let error = failure_text(&project_file, &["track", "add", "--name", "Drums"]);

    assert!(
        error.contains(&format!("{CLI_NAME} recover --discard")),
        "{error}"
    );
    assert_eq!(inspect_json(&project_file), before);
    assert!(ok(&project_file, &["inspect"]).contains("sample rate"));
}

#[test]
fn discarding_the_recovery_stops_offering_it_and_allows_edits_again() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    leave_unsaved_autosave(&project_file);

    ok(&project_file, &["recover", "--discard"]);
    ok(&project_file, &["track", "add", "--name", "Drums"]);

    let (_session, report) = open_session(&project_file);
    assert!(
        report.recovery.is_none(),
        "the autosave is not offered again"
    );
    let tracks = inspect_json(&project_file)["tracks"].clone();
    let names: Vec<&str> = tracks
        .as_object()
        .unwrap()
        .values()
        .map(|track| track["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Drums"]);
}

#[test]
fn a_doubled_dollar_in_a_batch_is_stored_as_a_literal_dollar() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let script = write_script(
        &dir,
        &serde_json::json!([{"cmd": "track_add", "name": "$$$"}]),
    );

    ok(&project_file, &["batch", &script]);

    let tracks = inspect_json(&project_file)["tracks"].clone();
    let track = tracks.as_object().unwrap().values().next().unwrap();
    assert_eq!(track["name"], "$$");
}

#[test]
fn render_writes_a_wav_even_while_another_process_holds_the_project() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let track = ok(&project_file, &["track", "add", "--name", "Tone"]);
    let clip = ok(&project_file, &["clip", "import", &tone()]);
    ok(&project_file, &["place", "add", &clip, &track, "0"]);
    let _holder = open_session(&project_file);
    let out = dir.path().join("mix.wav");

    let summary = ok(&project_file, &["render", "--out", out.to_str().unwrap()]);

    let reader = hound::WavReader::open(&out).unwrap();
    let spec = reader.spec();
    assert_eq!(spec.channels, 2);
    assert_eq!(spec.sample_rate, 48_000);
    assert_eq!(spec.sample_format, hound::SampleFormat::Float);
    // The 0.25 s fixture at 44.1 kHz, resampled to 48 kHz.
    assert_eq!(reader.duration(), 12_000);
    assert!(summary.contains("rendered 12000 frames"), "{summary}");
}

/// Importing stores the audio at once, so a failed batch has to take it out again.
#[test]
fn a_failing_batch_leaves_no_imported_audio_in_the_file() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let script = write_script(
        &dir,
        &serde_json::json!([
            {"cmd": "clip_import", "path": tone()},
            {"cmd": "track_remove", "track": 4242},
        ]),
    );

    failure_text(&project_file, &["batch", &script]);

    assert!(
        daw_core::stored_asset_paths(&project_file)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn inspect_into_a_closed_pipe_succeeds() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    for args in [&["inspect"][..], &["inspect", "--json"]] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_arc"))
            .env("DAW_STATE_DIR", state_dir())
            .arg("--project")
            .arg(&project_file)
            .args(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stdout.take());

        let output = child.wait_with_output().unwrap();

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{args:?}: {stderr}");
    }
}

#[test]
fn a_midi_clip_goes_out_to_a_mid_file_and_back() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let script = dir.path().join("notes.json");
    fs::write(
        &script,
        r#"[
            {"cmd": "midi_clip_add", "length": 1920, "bind": "$clip"},
            {"cmd": "midi_note_add", "clip": "$clip", "start": 0, "length": 480,
             "pitch": 60, "velocity": 100, "channel": 0}
        ]"#,
    )
    .unwrap();
    ok(&project_file, &["batch", script.to_str().unwrap()]);
    let state = inspect_json(&project_file);
    let clip = state["clips"].as_object().unwrap().keys().next().unwrap();
    let out = dir.path().join("out.mid");
    let out = out.to_str().unwrap();

    ok(&project_file, &["export-midi", clip, out]);
    let copy = ok(&project_file, &["clip", "import-midi", out]);

    let state = inspect_json(&project_file);
    assert_eq!(
        state["clips"][&copy]["midi"]["parts"]["1"]["notes"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(state["clips"][&copy]["midi"]["length"], 1920);
    assert!(failure_text(&project_file, &["export-midi", "99", out]).contains("99"));
}

#[test]
fn midi_clips_notes_and_controllers_can_be_edited_one_command_at_a_time() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let midi_of = |clip: &str| inspect_json(&project_file)["clips"][clip]["midi"].clone();
    let track = ok(
        &project_file,
        &["track", "add", "--name", "Keys", "--kind", "instrument"],
    );
    let clip = ok(&project_file, &["clip", "add-midi", "1920"]);
    ok(&project_file, &["place", "add", &clip, &track, "0"]);

    let note = ok(&project_file, &["note", "add", &clip, "0", "480", "60"]);
    let added = &midi_of(&clip)["parts"]["1"]["notes"][&note];
    assert_eq!(
        *added,
        json!({"start": 0, "length": 480, "pitch": 60, "velocity": 100, "channel": 0})
    );

    ok(
        &project_file,
        &[
            "note", "set", &clip, &note, "--pitch", "64", "--start", "240",
        ],
    );
    let changed = &midi_of(&clip)["parts"]["1"]["notes"][&note];
    assert_eq!(
        *changed,
        json!({"start": 240, "length": 480, "pitch": 64, "velocity": 100, "channel": 0})
    );

    ok(
        &project_file,
        &["cc", "set", &clip, "480", "64", "127", "--channel", "2"],
    );
    assert_eq!(
        midi_of(&clip)["parts"]["1"]["controllers"],
        json!([{"tick": 480, "channel": 2, "controller": 64, "value": 127}])
    );

    let before = midi_of(&clip);
    let error = failure_text(&project_file, &["note", "add", &clip, "0", "480", "128"]);
    assert!(error.contains("pitch"), "{error}");
    assert_eq!(midi_of(&clip), before);

    ok(&project_file, &["note", "remove", &clip, &note]);
    ok(
        &project_file,
        &["cc", "remove", &clip, "480", "64", "--channel", "2"],
    );
    ok(&project_file, &["clip", "set-length", &clip, "960"]);
    assert_eq!(midi_of(&clip), json!({"length": 960, "parts": {}}));
}

#[test]
fn a_script_that_puts_midi_on_an_audio_track_is_refused_and_saves_nothing() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let script = write_script(
        &dir,
        &serde_json::json!([
            {"cmd": "track_add", "name": "Drums", "bind": "$drums"},
            {"cmd": "midi_clip_add", "length": 960, "bind": "$riff"},
            {"cmd": "placement_add", "clip": "$riff", "track": "$drums", "start": 0},
        ]),
    );

    let message = failure_text(&project_file, &["batch", &script]);

    assert!(message.contains("audio track"), "{message}");
    assert!(
        inspect_json(&project_file)["tracks"]
            .as_object()
            .unwrap()
            .is_empty()
    );
}

/// An instrument track's ID and its generator's.
fn instrument_track(project_file: &Path) -> (String, String) {
    let track = ok(
        project_file,
        &["track", "add", "--name", "Keys", "--kind", "instrument"],
    );
    let generator = inspect_json(project_file)["tracks"][&track]["device_chain"][0].to_string();
    (track, generator)
}

#[test]
fn device_change_swaps_the_generator_and_prints_its_id() {
    let dir = TempDir::new().unwrap();
    let project = new_project_file(&dir);
    let (track, generator) = instrument_track(&project);

    let changed = ok(&project, &["device", "change", &track, "synth"]);

    assert_ne!(changed, generator);
    ok(
        &project,
        &["device", "set", &changed, "synth.osc1_octave", "1"],
    );
    let refused = failure_text(&project, &["device", "insert", &track, "synth"]);
    assert!(refused.contains("eq"), "{refused}");
}

#[test]
fn the_generator_cannot_be_removed_or_moved_from_the_command_line() {
    let dir = TempDir::new().unwrap();
    let project = new_project_file(&dir);
    let (track, generator) = instrument_track(&project);
    ok(&project, &["device", "insert", &track, "gain"]);

    let removed = failure_text(&project, &["device", "remove", &generator]);
    assert!(removed.contains("always has a generator"), "{removed}");
    let moved = failure_text(&project, &["device", "move", &generator, "1"]);
    assert!(moved.contains("always comes first"), "{moved}");
}

#[test]
fn a_batch_script_can_set_a_new_tracks_sound() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let synth = daw_model::DeviceKind::Stock(daw_model::StockDevice::Synth(Default::default()));
    let synth = serde_json::to_value(synth).unwrap();
    let script = write_script(
        &dir,
        &serde_json::json!([
            {"cmd": "track_add", "name": "Keys", "kind": "instrument", "bind": "$keys"},
            {"cmd": "generator_replace", "target": {"track": "$keys"}, "device": synth, "bind": "$synth"},
            {"cmd": "set_device_param", "device": "$synth",
             "param": "synth.cutoff_hz", "value": 500.0},
        ]),
    );

    let printed = bound_ids(&ok(&project_file, &["batch", &script]));

    let device = &inspect_json(&project_file)["devices"][&printed["$synth"]];
    assert_eq!(device["kind"]["stock"]["synth"]["cutoff_hz"], 500.0);
}

/// A folder holding the test plugins as a `.clap` file, and a place for the catalog.
struct PluginSetup {
    dir: TempDir,
}

impl PluginSetup {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("plugins")).unwrap();
        install(&dir.path().join("plugins"), "test").unwrap();
        VST3.install(&dir.path().join("plugins"), "test").unwrap();
        Self { dir }
    }

    /// Runs `arc plugin …`, which needs no project.
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_arc"))
            .env("DAW_STATE_DIR", self.dir.path().join("state"))
            .env("CLAP_PATH", self.dir.path().join("plugins"))
            .env_remove("ARC_PROJECT")
            .arg("plugin")
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "CLI plugin {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
}

// Plugins installed on this machine are scanned too, so only the test plugins are checked.
#[test]
fn plugins_can_be_scanned_listed_and_inspected_without_a_project() {
    let setup = PluginSetup::new();

    let summary = setup.ok(&["scan"]);
    assert!(summary.starts_with("found "), "{summary}");

    let all = setup.ok(&["list"]);
    assert!(all.contains(GAIN_ID) && all.contains(SYNTH_ID), "{all}");
    let generators = setup.ok(&["list", "--kind", "generator"]);
    assert!(generators.contains(SYNTH_ID), "{generators}");
    assert!(!generators.contains(GAIN_ID), "{generators}");

    let json: Value = serde_json::from_str(&setup.ok(&["list", "--json"])).unwrap();
    let ids: Vec<&str> = json
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|plugin| plugin["id"].as_str())
        .collect();
    assert!(ids.contains(&GAIN_ID), "{ids:?}");

    let details = setup.ok(&["inspect", GAIN_ID]);
    for expected in ["Test Gain", "gain", "latency", "-60", "automatable"] {
        assert!(details.contains(expected), "{expected} not in {details}");
    }

    for (id, format) in [(GAIN_ID, "CLAP"), (VST3.gain, "VST3"), (VST3.synth, "VST3")] {
        let line = all.lines().find(|line| line.starts_with(id)).unwrap_or("");
        assert_eq!(line.split('\t').nth(1), Some(format), "{id} in {all}");
        let details = setup.ok(&["inspect", id]);
        let expected = format!("format:  {format}");
        assert!(details.contains(&expected), "{details}");
    }
    let vst3 = json.as_array().unwrap().iter();
    assert!(
        vst3.clone()
            .any(|p| p["id"] == VST3.gain && p["format"] == "vst3"),
        "{json}"
    );

    let unknown = setup.run(&["inspect", "no.such.plugin"]);
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("no.such.plugin"));
}

impl PluginSetup {
    /// Runs the CLI on a project, seeing the plugin catalog in `state_dir`.
    fn project_run(&self, state_dir: &str, project: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_arc"))
            .env("DAW_STATE_DIR", self.dir.path().join(state_dir))
            .arg("--project")
            .arg(project)
            .args(args)
            .output()
            .unwrap()
    }
}

#[test]
fn plugin_devices_are_edited_without_loading_them() {
    let setup = PluginSetup::new();
    setup.ok(&["scan"]);
    let project = setup.dir.path().join("plugins.arc");
    let run = |args: &[&str]| {
        let output = setup.project_run("state", &project, args);
        assert!(
            output.status.success(),
            "CLI {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    run(&["new"]);
    let effect = run(&["device", "insert", "master", "--clap", GAIN_ID]);

    run(&["device", "set", &effect, "plugin.0", "100"]);
    run(&["device", "pin", &effect, "plugin.0"]);
    let params = run(&["device", "params", &effect]);
    assert!(
        params.contains("plugin.0") && params.contains("12  -60..12  pinned"),
        "{params}"
    );
    run(&["device", "unpin", &effect, "plugin.0"]);
    assert!(!run(&["device", "params", &effect]).contains("pinned"));
    assert!(run(&["inspect"]).contains(GAIN_ID));

    assert!(!run(&["inspect"]).contains("overlapping notes"));
    run(&["device", "overlap", &effect, "off"]);
    assert!(run(&["inspect"]).contains("(overlapping notes off)"));
    run(&["device", "overlap", &effect, "on"]);
    assert!(run(&["inspect"]).contains("(overlapping notes on)"));
    run(&["device", "overlap", &effect, "auto"]);
    assert!(!run(&["inspect"]).contains("overlapping notes"));

    let track = run(&["track", "add", "--name", "Keys", "--kind", "instrument"]);
    let synth = run(&["device", "change", &track, "--clap", SYNTH_ID]);
    assert_eq!(
        inspect_json(&project)["devices"][&synth]["kind"]["external"]["plugin_id"],
        SYNTH_ID
    );

    let state = setup.dir.path().join("state.bin");
    let exported = setup.dir.path().join("exported.bin");
    fs::write(&state, b"a preset").unwrap();
    let state = state.to_str().unwrap();
    run(&["device", "state", "import", &effect, state]);
    run(&[
        "device",
        "state",
        "export",
        &effect,
        exported.to_str().unwrap(),
    ]);
    assert_eq!(fs::read(&exported).unwrap(), b"a preset");

    let script = write_script(
        &setup.dir,
        &serde_json::json!([
            {"cmd": "set_device_param", "device": effect.parse::<u64>().unwrap(), "param": "plugin.0", "value": -6},
            {"cmd": "device_pin_param", "device": effect.parse::<u64>().unwrap(), "param": "plugin.0"},
        ]),
    );
    run(&["batch", &script]);

    let out = setup.dir.path().join("out.wav");
    let render_args = ["render", "--out", out.to_str().unwrap()];
    let warnings = |state: &str, extra: &[&str]| {
        let args: Vec<&str> = render_args.iter().chain(extra).copied().collect();
        let render = setup.project_run(state, &project, &args);
        assert!(render.status.success());
        String::from_utf8(render.stderr).unwrap()
    };
    // The synth plays. The effect's state is not one its plugin can read.
    let played = warnings("state", &[]);
    assert_eq!(played.matches("warning:").count(), 1, "{played}");
    assert!(
        played.contains("its saved state could not be restored"),
        "{played}"
    );
    let off = warnings("state", &["--no-plugins"]);
    assert_eq!(off.matches("left out because plugins are off").count(), 2);
    let unscanned = warnings("empty", &[]);
    assert!(
        unscanned.contains("not installed or not scanned"),
        "{unscanned}"
    );

    // Without a catalog, as on a machine that lacks the plugins.
    let elsewhere = |args: &[&str]| setup.project_run("empty", &project, args);
    assert!(
        elsewhere(&["device", "set", &effect, "plugin.0", "1"])
            .status
            .success()
    );
    let unknown = elsewhere(&["device", "set", &effect, "plugin.1", "1"]);
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("plugin.1"));
    let insert = elsewhere(&["device", "insert", "master", "--clap", GAIN_ID]);
    assert!(String::from_utf8_lossy(&insert.stderr).contains("scan"));

    let both = elsewhere(&["device", "insert", "master", "gain", "--clap", GAIN_ID]);
    assert!(!both.status.success());
    assert!(!elsewhere(&["device", "insert", "master"]).status.success());
}

#[test]
fn vst3_plugins_are_added_heard_and_keep_their_state() {
    let setup = PluginSetup::new();
    setup.ok(&["scan"]);
    let listed = setup.ok(&["list", "--format", "vst3"]);
    assert!(
        listed.contains(VST3.gain) && !listed.contains(GAIN_ID),
        "{listed}"
    );
    let listed = setup.ok(&["list", "--format", "clap"]);
    assert!(
        listed.contains(GAIN_ID) && !listed.contains(VST3.gain),
        "{listed}"
    );
    let project = setup.dir.path().join("vst3.arc");
    let cli = |args: &[&str]| setup.project_run("state", &project, args);
    let run = |args: &[&str]| {
        let output = cli(args);
        assert!(
            output.status.success(),
            "CLI {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    run(&["new"]);

    let effect = run(&["device", "insert", "master", "--vst3", VST3.gain]);
    let track = run(&["track", "add", "--name", "Keys", "--kind", "instrument"]);
    let synth = run(&["device", "change", &track, "--vst3", VST3.synth]);
    let external = inspect_json(&project)["devices"][&synth]["kind"]["external"].clone();
    assert_eq!(external["plugin_id"], VST3.synth);
    assert_eq!(external["format"], "vst3");
    run(&["device", "set", &effect, "plugin.0", "0.75"]);

    let state = setup.dir.path().join("state.vstpreset");
    let exported = setup.dir.path().join("exported.vstpreset");
    fs::write(&state, VST3.state(VST3.gain, -6.0, 0, false)).unwrap();
    run(&[
        "device",
        "state",
        "import",
        &effect,
        state.to_str().unwrap(),
    ]);
    let exported_path = exported.to_str().unwrap();
    run(&["device", "state", "export", &effect, exported_path]);
    assert_eq!(fs::read(&exported).unwrap(), fs::read(&state).unwrap());

    let out = setup.dir.path().join("out.wav");
    let render = cli(&["render", "--out", out.to_str().unwrap()]);
    let warnings = String::from_utf8_lossy(&render.stderr);
    assert!(render.status.success(), "{warnings}");
    assert!(!warnings.contains("warning:"), "{warnings}");

    let both = cli(&[
        "device", "insert", "master", "--clap", GAIN_ID, "--vst3", VST3.gain,
    ]);
    assert!(!both.status.success());
    let other = cli(&["device", "insert", "master", "--clap", VST3.gain]);
    assert!(!other.status.success());
    let error = String::from_utf8_lossy(&other.stderr);
    assert!(error.contains("no installed plugin"), "{error}");
}

#[test]
fn the_first_edit_of_an_older_project_says_where_the_original_went() {
    let dir = TempDir::new().unwrap();
    state_dir();
    let project_file = dir.path().join("Song.arc");
    let sample = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../daw-core/tests/fixtures/format_12.arc"
    );
    fs::copy(sample, &project_file).unwrap();

    // The sample holds an autosave, which has to be settled before an edit.
    let discarded = run(&project_file, &["recover", "--discard"]);
    let again = run(&project_file, &["tempo", "100"]);

    let first = String::from_utf8_lossy(&discarded.stderr);
    assert!(discarded.status.success(), "{first}");
    assert!(first.contains("Song (format 12).arc"), "{first}");
    assert!(again.status.success());
    assert_eq!(String::from_utf8_lossy(&again.stderr), "");
}

#[test]
fn notes_and_controllers_go_in_the_part_the_command_line_names() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let midi_of = |clip: &str| inspect_json(&project_file)["clips"][clip]["midi"].clone();
    let clip = ok(&project_file, &["clip", "add-midi", "1920"]);

    let note = ok(
        &project_file,
        &["note", "add", &clip, "0", "480", "60", "--part", "2"],
    );
    ok(
        &project_file,
        &["cc", "set", &clip, "480", "64", "127", "--part", "2"],
    );
    let parts = midi_of(&clip)["parts"].clone();
    assert_eq!(parts["2"]["notes"][&note]["pitch"], 60);
    assert_eq!(parts["2"]["controllers"][0]["value"], 127);
    assert!(parts.get("1").is_none(), "{parts}");

    ok(&project_file, &["note", "set", &clip, &note, "--part", "3"]);
    let parts = midi_of(&clip)["parts"].clone();
    assert_eq!(parts["3"]["notes"][&note]["pitch"], 60);
    assert!(
        parts["2"]
            .get("notes")
            .is_none_or(|notes| notes == &json!({})),
        "{parts}"
    );

    ok(
        &project_file,
        &["cc", "remove", &clip, "480", "64", "--part", "2"],
    );
    assert!(midi_of(&clip)["parts"].get("2").is_none());

    let before = midi_of(&clip);
    failure_text(
        &project_file,
        &["note", "add", &clip, "0", "480", "60", "--part", "0"],
    );
    assert_eq!(midi_of(&clip), before);

    let out = dir.path().join("out.mid");
    let out = out.to_str().unwrap();
    ok(&project_file, &["export-midi", &clip, out]);
    let copy = ok(&project_file, &["clip", "import-midi", out, "--part", "4"]);
    let parts = midi_of(&copy)["parts"].clone();
    assert_eq!(parts.as_object().unwrap().len(), 1, "{parts}");
    assert_eq!(parts["4"]["notes"].as_object().unwrap().len(), 1);
}

/// What a successful command wrote to standard error.
#[track_caller]
fn warnings(project_file: &Path, args: &[&str]) -> String {
    let output = run(project_file, args);
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{args:?}: {text}");
    text
}

/// The container and its two chains, on a new track whose instruments play parts 1 and 2.
fn two_instruments(project_file: &Path) -> (String, String, [String; 2]) {
    let (track, synth) = instrument_track(project_file);
    let container = ok(project_file, &["container", "wrap", &synth]);
    let second = ok(
        project_file,
        &["chain", "add", &container, "synth", "--name", "Bass"],
    );
    let chains = &inspect_json(project_file)["devices"][&container]["kind"]["container"]["chains"];
    let first = chains[0].to_string();
    (track, container, [first, second])
}

#[test]
fn two_instruments_on_one_track_are_built_inspected_and_heard() {
    let dir = TempDir::new().unwrap();
    let project = new_project_file(&dir);
    let (track, _, [first, second]) = two_instruments(&project);
    let clip = ok(&project, &["clip", "add-midi", "960"]);
    ok(&project, &["note", "add", &clip, "0", "480", "72"]);
    let low = ["note", "add", &clip, "480", "480", "48", "--part", "2"];
    ok(&project, &low);
    assert_eq!(
        warnings(&project, &["place", "add", &clip, &track, "0"]),
        ""
    );

    let summary = ok(&project, &["inspect"]);
    for line in [
        "\"Instrument container\" instrument container\n".to_owned(),
        format!("      chain {first} \"Basic Synth\"  part 1, 0 dB, pan 0\n"),
        format!("      chain {second} \"Bass\"  part 2, 0 dB, pan 0\n        device "),
        "    part 2  1 notes, 0 controller points\n".to_owned(),
    ] {
        assert!(summary.contains(&line), "{line:?} in {summary}");
    }
    assert!(!summary.contains("no instrument for"), "{summary}");

    // The peak of each half of the clip: part 1 plays in the first, part 2 in the second.
    let halves = |name: &str| {
        let out = dir.path().join(name);
        ok(&project, &["render", "--out", out.to_str().unwrap()]);
        let mut reader = hound::WavReader::open(out).unwrap();
        let samples: Vec<f32> = reader.samples().map(Result::unwrap).collect();
        // 480 ticks are 12,000 frames of 2 samples. The release of part 1 is left out.
        let peak = |part: &[f32]| part.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
        (peak(&samples[..24_000]), peak(&samples[44_000..48_000]))
    };
    let (high, low) = halves("both.wav");
    assert!(high > 0.01 && low > 0.01, "{high} {low}");
    ok(&project, &["chain", "mixer", &second, "--mute", "true"]);
    let (high, low) = halves("first.wav");
    assert!(high > 0.01 && low < 0.001, "{high} {low}");
}

#[test]
fn chains_and_containers_are_edited_one_command_at_a_time() {
    let dir = TempDir::new().unwrap();
    let project = new_project_file(&dir);
    let (track, container, [first, second]) = two_instruments(&project);
    let chain = |id: &str| inspect_json(&project)["chains"][id].clone();

    let layer = ok(&project, &["chain", "add", &container, "--part", "1"]);
    assert_eq!(chain(&layer)["part"], 1);
    assert_eq!(chain(&layer)["devices"].as_array().unwrap().len(), 1);
    ok(&project, &["chain", "part", &layer]);
    assert_eq!(chain(&layer)["part"], 3);
    ok(&project, &["chain", "part", &layer, "2"]);
    assert_eq!(chain(&layer)["part"], 2);
    ok(&project, &["chain", "rename", &layer, "Pad"]);
    ok(
        &project,
        &["chain", "mixer", &layer, "--gain-db", "-3", "--pan", "-0.5"],
    );
    let edited = chain(&layer);
    assert_eq!(edited["name"], "Pad");
    assert_eq!(edited["gain_db"], -3.0);
    assert_eq!(edited["pan"], -0.5);
    ok(&project, &["chain", "move", &layer, "0"]);
    let order =
        inspect_json(&project)["devices"][&container]["kind"]["container"]["chains"].clone();
    let order: Vec<String> = order
        .as_array()
        .unwrap()
        .iter()
        .map(Value::to_string)
        .collect();
    assert_eq!(order, [layer.as_str(), &first, &second]);

    failure_text(&project, &["container", "unwrap", &container]);
    ok(&project, &["chain", "remove", &layer]);
    ok(&project, &["chain", "remove", &second]);
    ok(&project, &["container", "unwrap", &container]);
    assert_eq!(inspect_json(&project)["chains"], json!({}));

    // An effect container starts with an empty chain, and an added one is empty too.
    let effects = ok(
        &project,
        &["container", "add", &track, "--name", "Parallel"],
    );
    let wet = ok(&project, &["chain", "add", &effects]);
    assert_eq!(chain(&wet)["devices"], json!([]));
    ok(
        &project,
        &["device", "insert", &format!("chain:{wet}"), "gain"],
    );
    assert_eq!(chain(&wet)["devices"].as_array().unwrap().len(), 1);
}

#[test]
fn an_edit_that_leaves_notes_without_an_instrument_warns() {
    let dir = TempDir::new().unwrap();
    let project = new_project_file(&dir);
    let (track, _, [_, second]) = two_instruments(&project);
    let clip = ok(&project, &["clip", "add-midi", "960"]);
    let note = |part| ["note", "add", &clip, "0", "480", "60", "--part", part];
    let silent = |part: &str| {
        format!(
            "warning: part {part} of clip {clip} has no instrument on track {track} \"Keys\", so \
             it is silent\n"
        )
    };
    let place = ["place", "add", &clip, &track, "0"];

    // Nobody can say yet what plays a clip that is on no track.
    assert_eq!(warnings(&project, &note("3")), "");
    assert_eq!(warnings(&project, &place), silent("3"));
    assert_eq!(warnings(&project, &place), "", "nothing new");
    assert_eq!(warnings(&project, &note("3")), silent("3"));
    assert_eq!(warnings(&project, &note("1")), "");
    assert_eq!(warnings(&project, &note("2")), "");
    assert_eq!(
        warnings(&project, &["chain", "remove", &second]),
        silent("2")
    );
    // The edit is saved all the same.
    assert!(inspect_json(&project)["chains"].get(&second).is_none());
    let summary = ok(&project, &["inspect"]);
    let placed = ", no instrument for part 2, no instrument for part 3\n";
    assert!(summary.contains(placed), "{summary}");
}

#[test]
fn a_batch_warns_about_silent_notes_only_when_it_is_done() {
    let dir = TempDir::new().unwrap();
    let project = new_project_file(&dir);
    let (track, synth) = instrument_track(&project);
    let number = |id: &str| id.parse::<u64>().unwrap();
    let mut script = vec![
        json!({"cmd": "device_wrap", "devices": [number(&synth)], "bind": "$box"}),
        json!({"cmd": "midi_clip_add", "length": 960, "bind": "$clip"}),
        json!({"cmd": "midi_note_add", "clip": "$clip", "part": 2, "start": 0, "length": 480,
               "pitch": 60, "velocity": 100}),
        json!({"cmd": "placement_add", "clip": "$clip", "track": number(&track), "start": 0}),
    ];
    let without = write_script(&dir, &json!(script));
    assert_eq!(
        warnings(&project, &["batch", &without]).lines().count(),
        1,
        "nothing plays part 2"
    );

    script[0] = json!({"cmd": "track_set_mixer", "track": number(&track), "gain_db": -1.0});
    script.push(json!({"cmd": "chain_add", "container": 0, "part": 2}));
    let devices = inspect_json(&project)["tracks"][&track]["device_chain"].clone();
    script[4]["container"] = devices[0].clone();
    let with = write_script(&dir, &json!(script));
    assert_eq!(warnings(&project, &["batch", &with]), "");
}

#[test]
fn an_exported_file_names_the_instruments_of_the_track_asked_for() {
    let dir = TempDir::new().unwrap();
    let project = new_project_file(&dir);
    let (first, _, _) = two_instruments(&project);
    let (second, _) = instrument_track(&project);
    let clip = ok(&project, &["clip", "add-midi", "960"]);
    ok(&project, &["note", "add", &clip, "0", "480", "72"]);
    let low = ["note", "add", &clip, "0", "480", "48", "--part", "2"];
    ok(&project, &low);
    ok(&project, &["place", "add", &clip, &first, "0"]);
    let out = dir.path().join("out.mid");
    let out = out.to_str().unwrap();
    let has = |name: &str| {
        let bytes = fs::read(out).unwrap();
        bytes
            .windows(name.len())
            .any(|part| part == name.as_bytes())
    };

    ok(&project, &["export-midi", &clip, out]);
    assert!(has("Bass") && !has("Part 2"));

    let on_second = ["export-midi", &clip, out, "--track", &second];
    assert!(failure_text(&project, &on_second).contains("is not on track"));
    ok(&project, &["place", "add", &clip, &second, "0"]);
    ok(&project, &on_second);
    assert!(has("Part 2") && !has("Bass"));
}

#[test]
fn a_container_is_bypassed_and_switched_on_again() {
    let dir = TempDir::new().unwrap();
    let project = new_project_file(&dir);
    let (_, container, _) = two_instruments(&project);
    let bypassed = || inspect_json(&project)["devices"][&container]["bypassed"].clone();

    ok(&project, &["device", "bypass", &container, "true"]);
    assert_eq!(bypassed(), true);
    ok(&project, &["device", "bypass", &container, "false"]);
    assert_eq!(bypassed(), false);
}

#[test]
fn an_unwrap_that_drops_a_chains_mixer_settings_warns() {
    let dir = TempDir::new().unwrap();
    let project = new_project_file(&dir);
    let (_, container, [_, second]) = two_instruments(&project);
    ok(&project, &["chain", "remove", &second]);
    let chain =
        inspect_json(&project)["devices"][&container]["kind"]["container"]["chains"][0].to_string();
    let unwrap = ["container", "unwrap", &container];
    let untouched = dir.path().join("untouched.arc");
    std::fs::copy(&project, &untouched).unwrap();
    assert_eq!(warnings(&untouched, &unwrap), "");

    ok(
        &project,
        &[
            "chain",
            "mixer",
            &chain,
            "--gain-db",
            "-12",
            "--mute",
            "true",
        ],
    );
    let in_batch = dir.path().join("batch.arc");
    std::fs::copy(&project, &in_batch).unwrap();
    let expected =
        format!("warning: unwrapping drops chain {chain}'s settings: -12 dB, pan 0, muted\n");
    assert_eq!(warnings(&project, &unwrap), expected);
    let script = write_script(
        &dir,
        &json!([{"cmd": "container_unwrap", "container": container.parse::<u64>().unwrap()}]),
    );
    assert_eq!(warnings(&in_batch, &["batch", &script]), expected);
}

#[test]
fn a_part_is_moved_and_cleared_from_the_command_line_and_a_batch() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let keys = ok(
        &project_file,
        &["track", "add", "--name", "Keys", "--kind", "instrument"],
    );
    let other = ok(
        &project_file,
        &["track", "add", "--name", "Other", "--kind", "instrument"],
    );
    let clip = ok(&project_file, &["clip", "add-midi", "3840"]);
    ok(
        &project_file,
        &["note", "add", &clip, "0", "480", "60", "--part", "2"],
    );
    ok(&project_file, &["place", "add", &clip, &keys, "0"]);
    ok(&project_file, &["place", "add", &clip, &other, "0"]);

    let copy = ok(
        &project_file,
        &["part", "move", &clip, "2", "3", "--track", &keys],
    );
    ok(&project_file, &["part", "clear", &clip, "2"]);

    let project = inspect_json(&project_file);
    assert_eq!(
        project["clips"][&clip]["midi"]["parts"],
        serde_json::json!({})
    );
    assert!(project["clips"][&copy]["midi"]["parts"]["3"].is_object());

    let copy: u64 = copy.parse().unwrap();
    let script = write_script(
        &dir,
        &serde_json::json!([
            {"cmd": "midi_part_move", "clip": copy, "from": 3, "to": 1},
            {"cmd": "midi_part_clear", "clip": copy, "part": 1},
        ]),
    );
    ok(&project_file, &["batch", &script]);

    let project = inspect_json(&project_file);
    assert_eq!(
        project["clips"][copy.to_string()]["midi"]["parts"],
        serde_json::json!({})
    );
}

/// A track with two clips of one bar that start a beat apart. Returns the track, the clip and
/// the two placements.
fn two_overlapping_clips(project_file: &Path) -> (String, String, [String; 2]) {
    let (track, _) = instrument_track(project_file);
    let clip = ok(project_file, &["clip", "add-midi", "3840"]);
    let first = ok(project_file, &["place", "add", &clip, &track, "0"]);
    let second = ok(project_file, &["place", "add", &clip, &track, "960"]);
    (track, clip, [first, second])
}

#[test]
fn sub_tracks_are_edited_one_command_at_a_time() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let (track, _) = instrument_track(&project_file);
    let first = ok(&project_file, &["sub-track", "add", &track]);
    let second = ok(
        &project_file,
        &["sub-track", "add", &track, "--name", "Fills"],
    );
    let number = |id: &str| id.parse::<u64>().unwrap();
    let rows = |project: &Value| project["tracks"][&track]["sub_tracks"].clone();

    ok(&project_file, &["sub-track", "move", &second, "0"]);
    ok(&project_file, &["sub-track", "rename", &first, "Counter"]);
    ok(
        &project_file,
        &["sub-track", "mixer", &first, "--mute", "true"],
    );
    ok(
        &project_file,
        &["sub-track", "mixer", &first, "--solo", "true"],
    );

    let project = inspect_json(&project_file);
    assert_eq!(rows(&project), json!([number(&second), number(&first)]));
    assert_eq!(
        project["sub_tracks"][&first],
        json!({ "name": "Counter", "mute": true, "solo": true, "gain_db": 0.0 })
    );
    let summary = ok(&project_file, &["inspect"]);
    assert!(
        summary.contains(&format!(
            "    sub-track {second} \"Fills\"\n    sub-track {first} \"Counter\"  muted, solo"
        )),
        "{summary}"
    );

    ok(&project_file, &["sub-track", "remove", &first]);
    let project = inspect_json(&project_file);
    assert_eq!(rows(&project), json!([number(&second)]));
}

#[test]
fn groups_are_made_edited_routed_and_listed() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let add = |args: &[&str]| ok(&project_file, args);
    let kick = add(&["track", "add", "--name", "Kick"]);
    let snare = add(&["track", "add", "--name", "Snare"]);
    let hat = add(&["track", "add", "--name", "Hat"]);
    let verb = add(&["track", "add", "--name", "Verb"]);
    let number = |id: &str| id.parse::<u64>().unwrap();

    let kit = add(&["group", "add", &kick, &snare, "--name", "Kit"]);
    let empty = add(&["group", "add"]);
    add(&["group", "move", &empty, "0"]);
    add(&["group", "rename", &empty, "Spare"]);
    add(&["group", "mixer", &kit, "--gain-db", "-3", "--pan", "0.5"]);
    add(&["group", "mixer", &kit, "--mute", "true", "--solo", "true"]);
    add(&["group", "output", &kit, &verb]);
    add(&["group", "output", &kit, "parent"]);
    add(&["track", "move", &hat, "0", "--group", &kit]);
    let target = format!("group:{kit}");
    add(&["send", "add", &target, &verb]);
    add(&["send", "set", &target, &verb, "--gain-db", "-6"]);
    let effect = add(&["device", "insert", &target, "gain"]);

    let project = inspect_json(&project_file);
    let found = &project["groups"][&kit];
    assert_eq!(
        found["tracks"],
        json!([number(&hat), number(&kick), number(&snare)])
    );
    assert_eq!(found["gain_db"], json!(-3.0));
    assert_eq!(found["device_chain"], json!([number(&effect)]));
    assert_eq!(project["groups"][&empty]["name"], "Spare");

    let refused = failure_text(
        &project_file,
        &["track", "move", &verb, "0", "--group", &kit],
    );
    assert!(
        refused.contains("Kit sends to Verb, so Verb cannot be in Kit"),
        "{refused}"
    );

    let summary = add(&["inspect"]);
    let tree = format!(
        "  group {empty} \"Spare\"  0 dB, pan 0, output parent\n  \
         group {kit} \"Kit\"  -3 dB, pan 0.5, muted, solo, output parent\n    \
         device {effect} \"Gain\"\n    \
         {hat} \"Hat\"  audio track, 0 dB, pan 0, output parent\n    \
         {kick} \"Kick\""
    );
    assert!(summary.contains(&tree), "{summary}");
    assert!(
        summary.contains(&format!("group {kit} -> track {verb}  -6 dB")),
        "{summary}"
    );

    add(&["send", "remove", &target, &verb]);
    // Without --group a grouped track goes back to the top level.
    add(&["track", "move", &hat, "0"]);
    add(&["group", "remove", &kit]);
    let project = inspect_json(&project_file);
    assert!(project["groups"].get(&kit).is_none());
    assert!(project["tracks"].get(&kick).is_some(), "the tracks stay");
}

#[test]
fn clips_are_placed_on_sub_tracks_and_moved_back() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let (track, clip, [placement, _]) = two_overlapping_clips(&project_file);
    let row = ok(&project_file, &["sub-track", "add", &track]);
    let on_row = ["--sub-track", row.as_str()];
    let added = ok(
        &project_file,
        &[&["place", "add", &clip, &track, "3840"], &on_row[..]].concat(),
    );
    let copy = ok(
        &project_file,
        &[
            &["place", "duplicate", &placement, &track, "7680"],
            &on_row[..],
        ]
        .concat(),
    );
    let empty = ok(
        &project_file,
        &[
            &["place", "add-empty", &track, "11520", "15360"],
            &on_row[..],
        ]
        .concat(),
    );
    ok(
        &project_file,
        &[&["place", "move", &placement, "15360"], &on_row[..]].concat(),
    );

    let project = inspect_json(&project_file);
    for id in [&added, &copy, &empty, &placement] {
        let on = &project["placements"][id]["sub_track"];
        assert_eq!(on.to_string(), row, "placement {id}");
    }
    let summary = ok(&project_file, &["inspect"]);
    let line = format!("on track {track}, sub-track {row}  ticks 15360..19200");
    assert!(summary.contains(&line), "{summary}");

    ok(
        &project_file,
        &["place", "move", &placement, "0", "--track", &track],
    );
    let project = inspect_json(&project_file);
    assert_eq!(project["placements"][&placement]["sub_track"], Value::Null);

    let other = ok(&project_file, &["track", "add", "--name", "Other"]);
    let refused = failure_text(
        &project_file,
        &[&["place", "add", &clip, &other, "0"], &on_row[..]].concat(),
    );
    assert!(refused.contains("sub-track"), "{refused}");
}

#[test]
fn spread_gives_overlapping_clips_their_own_rows() {
    let dir = TempDir::new().unwrap();
    let project_file = new_project_file(&dir);
    let (track, _, [first, second]) = two_overlapping_clips(&project_file);

    let row = ok(&project_file, &["sub-track", "spread", &track]);

    let project = inspect_json(&project_file);
    assert_eq!(project["placements"][&first]["sub_track"], Value::Null);
    let moved = &project["placements"][&second]["sub_track"];
    assert_eq!(moved.to_string(), row);

    let again = run(&project_file, &["sub-track", "spread", &track]);
    assert!(again.status.success());
    assert!(again.stdout.is_empty());
    let said = String::from_utf8_lossy(&again.stderr);
    assert!(said.contains("no clips overlap on track"), "{said}");
    assert_eq!(inspect_json(&project_file), project);

    let unknown = failure_text(&project_file, &["sub-track", "spread", "999"]);
    assert!(unknown.contains("track 999"), "{unknown}");
}

/// A project with a third-party effect on a track called Bass, which a sidechain can go into.
/// The test gain has no side input, so every sidechain also warns about that.
struct Sidechains {
    setup: PluginSetup,
    project: PathBuf,
    effect: String,
}

impl Sidechains {
    fn new() -> Self {
        let setup = PluginSetup::new();
        setup.ok(&["scan"]);
        let project = setup.dir.path().join("sidechains.arc");
        let mut this = Self {
            setup,
            project,
            effect: String::new(),
        };
        this.ok(&["new"]);
        let bass = this.ok(&["track", "add", "--name", "Bass"]);
        this.effect = this.ok(&["device", "insert", &bass, "--clap", GAIN_ID]);
        this
    }

    fn output(&self, args: &[&str]) -> Output {
        self.setup.project_run("state", &self.project, args)
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.output(args);
        assert!(
            output.status.success(),
            "CLI {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn track(&self, name: &str) -> String {
        self.ok(&["track", "add", "--name", name])
    }

    /// A new track with a gain wrapped in a container, and the container's only chain.
    fn container(&self) -> (String, String) {
        let track = self.track("Layered");
        let gain = self.ok(&["device", "insert", &track, "gain"]);
        let container = self.ok(&["container", "wrap", &gain]);
        let state = inspect_json(&self.project);
        let chain = state["devices"][&container]["kind"]["container"]["chains"][0]
            .as_u64()
            .unwrap();
        (container, chain.to_string())
    }
}

#[test]
fn a_sidechain_is_set_shown_and_removed() {
    let project = Sidechains::new();
    let effect = project.effect.clone();
    let kick = project.track("Kick");
    let snare = project.track("Snare");
    let group = project.ok(&["group", "add", &snare, "--name", "Drums"]);
    let (_, chain) = project.container();

    let set = project.output(&["sidechain", "set", &effect, &kick]);
    assert!(set.status.success(), "{set:?}");
    let warning = String::from_utf8_lossy(&set.stderr).into_owned();
    assert!(
        warning.contains("warning: Test Gain has no input 1"),
        "{warning}"
    );
    let group_source = format!("group:{group}");
    project.ok(&[
        "sidechain",
        "set",
        &effect,
        &group_source,
        "--port",
        "2",
        "--post-fader",
    ]);

    let text = project.ok(&["inspect"]);
    let from_kick = format!("sidechain 1: Kick (track {kick}), pre-fader");
    let from_group = format!("sidechain 2: Drums (group {group}), post-fader");
    assert!(text.contains(&from_kick), "{text}");
    assert!(text.contains(&from_group), "{text}");
    let sidechains = &inspect_json(&project.project)["routing"]["sidechains"];
    assert_eq!(sidechains[0]["to_device"].to_string(), effect);
    assert_eq!(sidechains[1]["port"], 2);
    assert_eq!(sidechains[1]["pre_fader"], false);

    // Setting the same input again replaces its source.
    let chain_source = format!("chain:{chain}");
    project.ok(&["sidechain", "set", &effect, &chain_source]);
    let text = project.ok(&["inspect"]);
    assert!(
        text.contains(&format!("(chain {chain}), pre-fader")),
        "{text}"
    );

    project.ok(&["sidechain", "remove", &effect]);
    project.ok(&["sidechain", "remove", &effect, "--port", "2"]);
    assert!(!project.ok(&["inspect"]).contains("sidechain"));
}

#[test]
fn removing_what_others_use_needs_force() {
    let project = Sidechains::new();
    let kick = project.track("Kick");
    let snare = project.track("Snare");
    let group = project.ok(&["group", "add", &snare, "--name", "Drums"]);
    let (removed, removed_chain) = project.container();
    let (unwrapped, unwrapped_chain) = project.container();
    let (paired, paired_chain) = project.container();
    project.ok(&["chain", "add", &paired]);

    let cases = [
        (vec!["track", "remove", &kick], kick.clone()),
        (vec!["group", "remove", &group], format!("group:{group}")),
        (
            vec!["device", "remove", &removed],
            format!("chain:{removed_chain}"),
        ),
        (
            vec!["container", "unwrap", &unwrapped],
            format!("chain:{unwrapped_chain}"),
        ),
        (
            vec!["chain", "remove", &paired_chain],
            format!("chain:{paired_chain}"),
        ),
    ];
    for (mut command, source) in cases {
        project.ok(&["sidechain", "set", &project.effect, &source]);
        let before = fs::read(&project.project).unwrap();

        let refused = project.output(&command);

        assert!(!refused.status.success(), "{command:?}");
        let text = String::from_utf8_lossy(&refused.stderr).into_owned();
        for line in [
            "other parts of the project use it, so nothing was changed:",
            "\n  Test Gain on Bass loses its sidechain",
            "run it again with --force to go ahead",
        ] {
            assert!(text.contains(line), "{command:?}: {text}");
        }
        assert_eq!(fs::read(&project.project).unwrap(), before, "{command:?}");

        command.push("--force");
        project.ok(&command);
        assert!(
            !project.ok(&["inspect"]).contains("sidechain"),
            "{command:?}"
        );
    }
}

#[test]
fn a_batch_that_loses_connections_needs_force() {
    let project = Sidechains::new();
    let effect: u64 = project.effect.parse().unwrap();
    let connect = write_script(
        &project.setup.dir,
        &serde_json::json!([
            {"cmd": "track_add", "name": "Kick", "bind": "$kick"},
            {"cmd": "routing_set_sidechain", "to_device": effect, "port": 1,
             "from": {"track": "$kick"}},
        ]),
    );
    let bound = project.ok(&["batch", &connect]);
    let kick: u64 = bound.split_once('=').unwrap().1.parse().unwrap();

    let remove = write_script(
        &project.setup.dir,
        &serde_json::json!([{"cmd": "track_remove", "track": kick}]),
    );
    let before = fs::read(&project.project).unwrap();
    let refused = project.output(&["batch", &remove]);
    assert!(!refused.status.success());
    let text = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(text.contains("loses its sidechain"), "{text}");
    assert_eq!(fs::read(&project.project).unwrap(), before);

    // A script that gives the input another source first loses nothing.
    let moved = write_script(
        &project.setup.dir,
        &serde_json::json!([
            {"cmd": "track_add", "name": "Snare", "bind": "$snare"},
            {"cmd": "routing_set_sidechain", "to_device": effect, "port": 1,
             "from": {"track": "$snare"}},
            {"cmd": "track_remove", "track": kick},
        ]),
    );
    project.ok(&["batch", &moved]);

    let snare = project.ok(&["inspect"]);
    assert!(snare.contains("sidechain 1: Snare"), "{snare}");
    let track = inspect_json(&project.project)["routing"]["sidechains"][0]["from"]["track"]
        .as_u64()
        .unwrap();
    let remove = write_script(
        &project.setup.dir,
        &serde_json::json!([{"cmd": "track_remove", "track": track}]),
    );
    project.ok(&["batch", &remove, "--force"]);
    assert!(!project.ok(&["inspect"]).contains("sidechain"));
}
