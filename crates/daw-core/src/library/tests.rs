use super::kit::KIT_FILE;
use super::kit::kit_device_name;
use super::kit::read_kit;
use super::sample::PEAK_COUNT;
use super::sample::load_sample;
use super::scan::scan_library;
use super::scan::scan_user_library;
use super::scan::search_dirs;
use super::user::add_to_library;
use super::user::create_folder;
use std::fs;

use super::*;
use crate::error::CoreError;
use std::ffi::OsString;

fn touch(root: &Path, file: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, b"").unwrap();
}

fn write_wav(path: &Path, frames: u32, sample_rate: u32) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    for frame in 0..frames {
        writer
            .write_sample(if frame == 0 { 16_384_i16 } else { 0 })
            .unwrap();
    }
    writer.finalize().unwrap();
}

#[test]
fn a_scan_lists_audio_by_kit_and_category_in_name_order() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for file in [
        "Rusty/Snares/Snare.flac",
        "Rusty/Kicks/Kick 2.WAV",
        "Rusty/Kicks/Kick.flac",
        "Brass/Toms/Tom.ogg",
        "Rusty/Kicks/notes.txt",
        "Rusty/LICENSE.txt",
        "Rusty/Kicks/deeper/Hidden.flac",
        "loose.flac",
    ] {
        touch(root, file);
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("loose.flac"), root.join("Rusty/Kicks/Link.flac"))
        .unwrap();

    let library = scan_library(root);

    let listed: Vec<String> = library
        .kits
        .iter()
        .flat_map(|kit| {
            kit.categories.iter().flat_map(move |category| {
                category
                    .sounds
                    .iter()
                    .map(move |sound| format!("{}/{}/{}", kit.name, category.name, sound.name))
            })
        })
        .collect();
    assert_eq!(
        listed,
        [
            "Brass/Toms/Tom",
            "Rusty/Kicks/Kick",
            "Rusty/Kicks/Kick 2",
            "Rusty/Snares/Snare",
        ]
    );
    assert_eq!(scan_library(&root.join("missing")), Library::default());
}

#[test]
fn the_users_library_is_a_tree_that_keeps_empty_folders() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    for file in [
        "loose.wav",
        "Mine/Deep/Clap.flac",
        "Mine/notes.txt",
        ".hidden.wav",
    ] {
        touch(&root, file);
    }
    fs::create_dir_all(root.join("Empty")).unwrap();

    let library = scan_user_library(&root);

    let names = |folder: &Folder| -> Vec<String> {
        let folders = folder.folders.iter().map(|folder| folder.name.clone());
        folders
            .chain(folder.sounds.iter().map(|sound| sound.name.clone()))
            .collect()
    };
    assert_eq!(names(&library), ["Empty", "Mine", "loose"]);
    assert_eq!(names(&library.folders[1]), ["Deep"]);
    assert_eq!(names(&library.folders[1].folders[0]), ["Clap"]);
}

#[test]
fn a_new_folder_takes_one_plain_name_that_is_free() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");

    assert_eq!(create_folder(&root, " Claps ").unwrap(), root.join("Claps"));
    for bad in ["", "..", ".", "a/b", "/abs", ".hidden", "Claps"] {
        assert!(create_folder(&root, bad).is_err(), "{bad}");
    }
}

#[test]
fn adding_copies_audio_and_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("from");
    let into = dir.path().join("library");
    for file in ["kick.wav", "Kit 1.5/Snares/snare.wav", "Kit 1.5/readme.txt"] {
        touch(&from, file);
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(from.join("kick.wav"), from.join("Kit 1.5/link.wav")).unwrap();
    let sources = [from.join("kick.wav"), from.join("Kit 1.5")];

    let first = add_to_library(&sources, &into);
    fs::write(into.join("kick.wav"), b"mine").unwrap();
    let second = add_to_library(&sources, &into);

    assert_eq!((first.copied, second.copied), (2, 2));
    assert_eq!(first.skipped, if cfg!(unix) { 2 } else { 1 });
    assert!(first.failed.is_empty() && second.failed.is_empty());
    assert_eq!(fs::read(into.join("kick.wav")).unwrap(), b"mine");
    assert!(into.join("kick 2.wav").is_file());
    assert!(into.join("Kit 1.5 2/Snares/snare.wav").is_file());
    assert!(from.join("kick.wav").is_file());
}

#[test]
fn a_folder_holding_the_library_is_not_copied_into_it() {
    let dir = tempfile::tempdir().unwrap();
    touch(dir.path(), "kick.wav");
    let into = dir.path().join("library");

    let added = add_to_library(&[dir.path().to_path_buf()], &into);

    assert_eq!(added.copied, 0);
    assert_eq!(added.failed.len(), 1);
    assert_eq!(fs::read_dir(&into).unwrap().count(), 0);
}

#[test]
fn a_chosen_folder_is_looked_at_before_the_program_folders() {
    let program = Path::new("/opt/app/bin");

    let dirs = search_dirs(Some("/sounds".into()), Some(program));
    assert_eq!(
        dirs[..3],
        [
            PathBuf::from("/sounds"),
            PathBuf::from("/opt/app/bin/library"),
            PathBuf::from("/opt/app/share/arc/library"),
        ]
    );
    assert_eq!(
        search_dirs(Some(OsString::new()), Some(program))[0],
        PathBuf::from("/opt/app/bin/library")
    );
}

#[test]
fn a_kit_file_must_stay_inside_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let write = |pads: &str| {
        fs::write(dir.path().join(KIT_FILE), format!(r#"{{"pads":[{pads}]}}"#)).unwrap();
    };
    let pad = |note: u8, file: &str, choke: u8| {
        format!(r#"{{"note":{note},"file":"{file}","name":"A","choke":{choke}}}"#)
    };

    write(&pad(36, "Kicks/Kick.flac", 1));
    assert_eq!(read_kit(dir.path()).unwrap().len(), 1);
    for wrong in [
        pad(36, "../Kick.flac", 0),
        pad(36, "/etc/passwd", 0),
        pad(128, "Kick.flac", 0),
        pad(36, "Kick.flac", 5),
        [pad(36, "a.flac", 0), pad(36, "b.flac", 0)].join(","),
        String::new(),
    ] {
        write(&wrong);
        assert!(
            matches!(read_kit(dir.path()), Err(CoreError::BadKit { .. })),
            "{wrong}"
        );
    }
}

#[test]
fn a_folder_without_a_kit_file_fills_the_pads_in_order() {
    let dir = tempfile::tempdir().unwrap();
    touch(dir.path(), "Snares/Snare.flac");
    touch(dir.path(), "Kicks/Kick.flac");
    touch(dir.path(), "LICENSE.txt");

    let pads = read_kit(dir.path()).unwrap();

    let listed: Vec<(u8, &str)> = pads.iter().map(|p| (p.note, p.name.as_str())).collect();
    assert_eq!(listed, [(36, "Kick"), (37, "Snare")]);
}

#[test]
fn the_shipped_kit_names_sounds_that_exist() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library/Big Rusty");

    let pads = read_kit(&folder).unwrap();

    assert_eq!(pads.len(), 21);
    for pad in &pads {
        assert_eq!(pad.layers.len(), 3, "{}", pad.name);
        assert!(
            pad.layers
                .iter()
                .all(|layer| folder.join(&layer.file).is_file())
        );
    }
    assert_eq!(pads.iter().filter(|pad| pad.choke == 1).count(), 4);
}

#[test]
fn soft_medium_and_hard_files_are_one_drum() {
    let dir = tempfile::tempdir().unwrap();
    for file in [
        "Kicks/Kick (hard).wav",
        "Kicks/Kick (soft).wav",
        "Kicks/Kick (medium).wav",
        "Kicks/Kick 2 (hard).wav",
        "Kicks/Kick 2 (soft).wav",
        "Snares/Snare.wav",
    ] {
        touch(dir.path(), file);
    }

    let pads = read_kit(dir.path()).unwrap();

    let drums: Vec<(&str, Vec<(String, u8)>)> = pads
        .iter()
        .map(|pad| {
            let layers = pad.layers.iter().map(|layer| {
                let stem = layer.file.file_stem().unwrap().to_string_lossy();
                (stem.into_owned(), layer.from)
            });
            (pad.name.as_str(), layers.collect())
        })
        .collect();
    let layer = |name: &str, from| (name.to_owned(), from);
    assert_eq!(
        drums,
        [
            (
                "Kick",
                vec![
                    layer("Kick (soft)", 1),
                    layer("Kick (medium)", 60),
                    layer("Kick (hard)", 100)
                ]
            ),
            (
                "Kick 2",
                vec![layer("Kick 2 (soft)", 1), layer("Kick 2 (hard)", 100)]
            ),
            ("Snare", vec![layer("Snare", 1)]),
        ]
    );
}

#[test]
fn a_kit_names_its_device_unless_the_user_did() {
    let folder = Path::new("/kits/Big Rusty");
    let named = Some("Drum Kit · Big Rusty".to_owned());

    assert_eq!(kit_device_name("Drum Kit", folder), named);
    assert_eq!(kit_device_name("Drum Kit · Other", folder), named);
    assert_eq!(kit_device_name("Drum Kit · Big Rusty", folder), None);
    assert_eq!(kit_device_name("My beat", folder), None);
}

#[test]
fn a_sample_has_a_length_and_peaks_and_a_long_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let short = dir.path().join("short.wav");
    write_wav(&short, 1_080, 1_000);
    let sample = load_sample(&short).unwrap();
    assert!((sample.seconds() - 1.08).abs() < 1e-9);
    assert_eq!(sample.peaks().len(), PEAK_COUNT);
    assert_eq!(sample.peaks()[0], PeakBucket { min: 0.0, max: 0.5 });

    let long = dir.path().join("long.wav");
    write_wav(&long, 31_000, 1_000);
    assert!(matches!(
        load_sample(&long),
        Err(CoreError::SampleTooLong { seconds: 30, .. })
    ));
}
