//! The isolated scanner, with real child processes and real `.clap` files. This test has its
//! own `main` (`harness = false`), so that the test binary can be the scanner child.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use daw_clap_test_plugin::{GAIN_ID, SYNTH_ID};
use daw_model::{PluginFormat, PluginInfo, PluginRole, ScanSummary, SideInput};
use daw_plugin_host::{ScanRequest, load_catalog, run_scan_child, scan};
use daw_test_plugins::{CLAP, TestPlugins, VST3};
use daw_vst3_test_plugin as vst3;
use tempfile::TempDir;

fn main() {
    if let Some(code) = run_scan_child(std::env::args_os()) {
        std::process::exit(code);
    }
    for (name, test) in [
        (
            "a_scan_lists_the_side_inputs",
            a_scan_lists_the_side_inputs as fn(),
        ),
        (
            "a_list_without_side_inputs_still_offers_its_plugins_and_one_scan_completes_it",
            a_list_without_side_inputs_still_offers_its_plugins_and_one_scan_completes_it as fn(),
        ),
        (
            "a_bundle_is_scanned_once_until_forced",
            a_bundle_is_scanned_once_until_forced as fn(),
        ),
        (
            "crashing_and_hanging_bundles_are_blocked",
            crashing_and_hanging_bundles_are_blocked,
        ),
        (
            "a_plugin_that_crashes_or_hangs_is_left_out",
            a_plugin_that_crashes_or_hangs_is_left_out,
        ),
        (
            "the_timeout_is_for_one_plugin",
            the_timeout_is_for_one_plugin,
        ),
        ("bundles_are_read_at_once", bundles_are_read_at_once),
        #[cfg(target_os = "linux")]
        (
            "a_process_a_plugin_started_is_ended",
            a_process_a_plugin_started_is_ended,
        ),
        (
            "output_on_stdout_does_no_harm",
            output_on_stdout_does_no_harm,
        ),
        (
            "an_unusable_catalog_is_scanned_again",
            an_unusable_catalog_is_scanned_again,
        ),
        (
            "the_first_folder_wins_a_duplicate_plugin",
            the_first_folder_wins_a_duplicate_plugin,
        ),
        (
            "a_missing_scanner_is_an_error",
            a_missing_scanner_is_an_error,
        ),
        ("both_formats_are_listed", both_formats_are_listed),
        (
            "an_updated_vst3_library_is_read_again",
            an_updated_vst3_library_is_read_again,
        ),
        (
            "a_vst3_class_that_crashes_is_left_out",
            a_vst3_class_that_crashes_is_left_out,
        ),
        (
            "a_bundle_without_a_library_is_blocked",
            a_bundle_without_a_library_is_blocked,
        ),
        (
            "vst3_descriptions_are_limited",
            vst3_descriptions_are_limited,
        ),
        (
            "vst3_parameters_are_described",
            vst3_parameters_are_described,
        ),
    ] {
        test();
        println!("test {name} ... ok");
    }
}

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
        }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn catalog_file(&self) -> PathBuf {
        self.folder().join("state").join("plugin_cache.json")
    }

    /// Installs the CLAP test plugins as `<name>.clap`; the name picks a fault.
    fn install(&self, name: &str) -> PathBuf {
        self.install_as(&CLAP, name)
    }

    fn install_as(&self, plugins: &TestPlugins, name: &str) -> PathBuf {
        plugins.install(&self.folder(), name).unwrap()
    }

    fn scan_folders(&self, folders: &[PathBuf], force: bool) -> ScanSummary {
        self.scan_with(folders, force, Duration::from_secs(5))
    }

    fn scan_with(&self, folders: &[PathBuf], force: bool, timeout: Duration) -> ScanSummary {
        let scanner = std::env::current_exe().unwrap();
        scan(&ScanRequest {
            scanner: &scanner,
            catalog_file: &self.catalog_file(),
            folders,
            force,
            timeout,
        })
        .unwrap()
    }

    fn scan(&self) -> ScanSummary {
        self.scan_folders(&[self.folder()], false)
    }

    fn ids(&self) -> Vec<String> {
        self.plugins().into_iter().map(|p| p.id).collect()
    }

    fn plugins(&self) -> Vec<PluginInfo> {
        load_catalog(&self.catalog_file()).plugins
    }

    fn plugin(&self, format: PluginFormat, id: &str) -> PluginInfo {
        self.plugins()
            .into_iter()
            .find(|plugin| plugin.format == format && plugin.id == id)
            .unwrap_or_else(|| panic!("{format} plugin {id} is not listed"))
    }
}

fn summary(found: usize, cached: usize, blocked: usize) -> ScanSummary {
    ScanSummary {
        found,
        cached,
        blocked,
    }
}

fn a_scan_lists_the_side_inputs() {
    for plugins in [CLAP, VST3] {
        let fixture = Fixture::new();
        // The CLAP "Side Input" is only in a bundle with that name.
        let (stem, id) = plugins.side_input(2);
        let stem = match plugins.format {
            PluginFormat::Clap => stem,
            PluginFormat::Vst3 => "good",
        };
        fixture.install_as(&plugins, stem);

        fixture.scan();

        let side = fixture.plugin(plugins.format, id);
        assert_eq!(
            side.side_inputs,
            Some(vec![SideInput {
                port: 1,
                name: "Sidechain".to_owned(),
                channels: 2,
            }]),
            "{}",
            plugins.format
        );
        let gain = fixture.plugin(plugins.format, plugins.gain);
        assert_eq!(gain.side_inputs, Some(Vec::new()), "{}", plugins.format);
    }
}

fn a_list_without_side_inputs_still_offers_its_plugins_and_one_scan_completes_it() {
    let fixture = Fixture::new();
    fixture.install("good");
    let found = fixture.scan().found;
    let before = fixture.ids();

    let written = std::fs::read(fixture.catalog_file()).unwrap();
    let mut list: serde_json::Value = serde_json::from_slice(&written).unwrap();
    for bundle in list["bundles"].as_array_mut().unwrap() {
        for plugin in bundle["plugins"]["Ok"].as_array_mut().unwrap() {
            assert!(
                plugin
                    .as_object_mut()
                    .unwrap()
                    .remove("side_inputs")
                    .is_some()
            );
        }
    }
    std::fs::write(fixture.catalog_file(), serde_json::to_vec(&list).unwrap()).unwrap();

    assert_eq!(fixture.ids(), before);
    assert_eq!(fixture.scan(), summary(found, 0, 0), "read again");
    assert_eq!(fixture.scan(), summary(found, 1, 0));
}

fn a_bundle_is_scanned_once_until_forced() {
    for plugins in [CLAP, VST3] {
        let fixture = Fixture::new();
        fixture.install_as(&plugins, "good");

        let first = fixture.scan();
        let found = first.found;
        assert_eq!(first, summary(found, 0, 0), "{}", plugins.format);
        let ids = fixture.ids();
        for id in [plugins.gain, plugins.synth] {
            assert!(ids.iter().any(|listed| listed == id), "{id}: {ids:?}");
        }
        assert_eq!(fixture.scan(), summary(found, 1, 0));
        let forced = fixture.scan_folders(&[fixture.folder()], true);
        assert_eq!(forced, summary(found, 0, 0));
    }
}

fn crashing_and_hanging_bundles_are_blocked() {
    let fixture = Fixture::new();
    let crash = fixture.install("crash");
    let hang = fixture.install("hang");
    fixture.install("good");

    assert_eq!(fixture.scan(), summary(2, 0, 2));
    let blocked = load_catalog(&fixture.catalog_file()).blocked;
    assert_eq!(blocked[0].path, crash);
    assert!(
        blocked[0].reason.contains("crashed"),
        "{}",
        blocked[0].reason
    );
    assert_eq!(blocked[1].path, hang);
    assert!(
        blocked[1].reason.contains("did not finish"),
        "{}",
        blocked[1].reason
    );

    // A blocked bundle is left alone until the file changes.
    assert_eq!(fixture.scan(), summary(2, 3, 2));
    File::options()
        .write(true)
        .open(&crash)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    assert_eq!(fixture.scan(), summary(2, 2, 2));
}

/// Two hanging bundles read one after the other would take two timeouts.
fn bundles_are_read_at_once() {
    // One core reads one bundle at a time.
    if std::thread::available_parallelism().map_or(1, usize::from) < 2 {
        return;
    }
    let fixture = Fixture::new();
    // The name picks the fault, so the two need a folder each.
    let folders = ["first", "second"].map(|name| fixture.folder().join(name));
    for folder in &folders {
        fs::create_dir(folder).unwrap();
        CLAP.install(folder, "hang").unwrap();
    }
    let timeout = Duration::from_secs(4);
    let started = Instant::now();

    let found = fixture.scan_with(&folders, false, timeout);

    assert_eq!(found.blocked, 2);
    assert!(started.elapsed() < timeout * 2, "{:?}", started.elapsed());
}

fn a_plugin_that_crashes_or_hangs_is_left_out() {
    for (name, listed) in [("crashcreate", SYNTH_ID), ("hangcreate", GAIN_ID)] {
        let fixture = Fixture::new();
        fixture.install(name);

        assert_eq!(fixture.scan(), summary(1, 0, 0), "{name}");
        assert_eq!(fixture.ids(), [listed], "{name}");
    }
}

/// Each plugin takes 1.5 s, so the bundle as a whole takes longer than the timeout.
fn the_timeout_is_for_one_plugin() {
    let fixture = Fixture::new();
    fixture.install("slowcreate");

    let found = fixture.scan_with(&[fixture.folder()], false, Duration::from_millis(2500));

    assert_eq!(found, summary(2, 0, 0));
}

#[cfg(target_os = "linux")]
fn a_process_a_plugin_started_is_ended() {
    let fixture = Fixture::new();
    let bundle = fixture.install("spawner");

    assert_eq!(fixture.scan(), summary(2, 0, 0));

    let pid = fs::read_to_string(bundle.with_extension("pid")).unwrap();
    // Gone, or a zombie that its new parent has yet to reap.
    let running =
        || fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| !stat.contains(") Z "));
    let started = Instant::now();
    while running() && started.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!running(), "process {pid} is still running");
}

fn output_on_stdout_does_no_harm() {
    let fixture = Fixture::new();
    fixture.install("noisy");

    assert_eq!(fixture.scan(), summary(2, 0, 0));
}

fn an_unusable_catalog_is_scanned_again() {
    let fixture = Fixture::new();
    fixture.install("good");
    fixture.scan();

    for contents in ["not json", r#"{"version":999,"bundles":[]}"#] {
        fs::write(fixture.catalog_file(), contents).unwrap();
        assert_eq!(load_catalog(&fixture.catalog_file()).plugins, []);
        assert_eq!(fixture.scan(), summary(2, 0, 0), "{contents}");
    }
}

fn the_first_folder_wins_a_duplicate_plugin() {
    for plugins in [CLAP, VST3] {
        let fixture = Fixture::new();
        let first = fixture.install_as(&plugins, "b/copy");
        fixture.install_as(&plugins, "a/copy");
        let folders = [fixture.folder().join("b"), fixture.folder().join("a")];

        let found = fixture.scan_folders(&folders, false).found;

        let listed = fixture.plugins();
        assert_eq!(listed.len(), found, "{}", plugins.format);
        assert!(listed.iter().all(|p| p.bundle_path == first));
    }
}

fn a_missing_scanner_is_an_error() {
    let fixture = Fixture::new();
    fixture.install("good");

    let result = scan(&ScanRequest {
        scanner: Path::new("/no/such/scanner"),
        catalog_file: &fixture.catalog_file(),
        folders: &[fixture.folder()],
        force: false,
        timeout: Duration::from_secs(5),
    });

    assert!(result.is_err());
}

fn both_formats_are_listed() {
    let fixture = Fixture::new();
    fixture.install_as(&CLAP, "good");
    fixture.install_as(&VST3, "good");

    assert_eq!(fixture.scan().blocked, 0);

    for plugins in [CLAP, VST3] {
        let gain = fixture.plugin(plugins.format, plugins.gain);
        let synth = fixture.plugin(plugins.format, plugins.synth);
        assert_eq!(gain.role, PluginRole::Effect, "{}", plugins.format);
        assert_eq!(synth.role, PluginRole::Generator, "{}", plugins.format);
    }
}

/// The one file in a VST3 bundle's `Contents/<arch>` folder.
fn library_of(bundle: &Path) -> PathBuf {
    let folder = fs::read_dir(bundle.join("Contents")).unwrap().next();
    let file = fs::read_dir(folder.unwrap().unwrap().path())
        .unwrap()
        .next();
    file.unwrap().unwrap().path()
}

fn set_modified(file: &Path, time: SystemTime) {
    File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn an_updated_vst3_library_is_read_again() {
    let fixture = Fixture::new();
    let library = library_of(&fixture.install_as(&VST3, "good"));
    let found = fixture.scan().found;

    set_modified(&library, SystemTime::UNIX_EPOCH);
    assert_eq!(fixture.scan(), summary(found, 0, 0), "only the time");

    let mut file = File::options().append(true).open(&library).unwrap();
    file.write_all(&[0]).unwrap();
    drop(file);
    set_modified(&library, SystemTime::UNIX_EPOCH);
    assert_eq!(fixture.scan(), summary(found, 0, 0), "only the size");

    assert_eq!(fixture.scan(), summary(found, 1, 0));
}

fn a_vst3_class_that_crashes_is_left_out() {
    let fixture = Fixture::new();
    fixture.install_as(&VST3, "good");

    assert_eq!(fixture.scan().blocked, 0);

    let ids = fixture.ids();
    assert!(!ids.iter().any(|id| id == vst3::CRASHES), "{ids:?}");
    assert!(ids.iter().any(|id| id == vst3::MESSAGE_FLOOD), "{ids:?}");
}

fn a_bundle_without_a_library_is_blocked() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.folder().join("later.vst3").join("Contents")).unwrap();

    assert_eq!(fixture.scan(), summary(0, 0, 1));
    assert_eq!(fixture.scan(), summary(0, 1, 1));

    fixture.install_as(&VST3, "later");

    let found = fixture.scan();
    assert_eq!(found.blocked, 0);
    assert!(found.found > 0);
}

fn vst3_descriptions_are_limited() {
    let fixture = Fixture::new();
    fixture.install_as(&VST3, "good");
    fixture.scan();

    let wild = fixture.plugin(PluginFormat::Vst3, vst3::WILD_COUNTS);

    assert!(wild.params.len() <= 10_000, "{}", wild.params.len());
    let texts = wild
        .params
        .iter()
        .flat_map(|param| [&param.name, &param.module])
        .chain([&wild.name, &wild.vendor, &wild.version])
        .chain(&wild.features);
    for text in texts {
        assert!(text.chars().count() <= 256, "{text:?}");
        assert!(!text.chars().any(char::is_control), "{text:?}");
    }
}

fn vst3_parameters_are_described() {
    let fixture = Fixture::new();
    fixture.install_as(&VST3, "good");
    fixture.scan();

    let gain = fixture.plugin(PluginFormat::Vst3, vst3::GAIN);

    let param = |name: &str| gain.params.iter().find(|p| p.name == name).unwrap();
    let mode = param("Mode");
    assert_eq!((mode.min, mode.max), (0.0, 1.0));
    assert_eq!(mode.step, Some(1.0 / 3.0));
    assert_eq!(mode.module, "Outer/Inner");
    assert!(!mode.hidden);
    // Only the MIDI map uses it, and the plugin does not mark it hidden.
    assert!(param("CC 3").hidden);
    assert!(!param("Gain").hidden);
}
