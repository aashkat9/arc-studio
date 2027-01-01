//! `project.json` is a file format, so the in-memory types behind it must not change what is
//! written. The fixture holds one clip of each kind.

use daw_model::{ChainId, DeviceTarget, PartNumber, ProjectState};

const FIXTURE: &str = include_str!("fixtures/project_v16.json");

#[test]
fn a_saved_project_round_trips_to_identical_bytes() {
    let state: ProjectState = serde_json::from_str(FIXTURE).unwrap();

    let mut written = serde_json::to_vec_pretty(&state).unwrap();
    written.push(b'\n');

    assert_eq!(String::from_utf8(written).unwrap(), FIXTURE);
}

#[test]
fn a_chain_target_reads_as_text_and_json() {
    assert_eq!("chain:5".parse(), Ok(DeviceTarget::Chain(ChainId::new(5))));
    assert!("chain:x".parse::<DeviceTarget>().is_err());
    assert_eq!(
        serde_json::from_str::<DeviceTarget>(r#"{"chain":5}"#).unwrap(),
        DeviceTarget::Chain(ChainId::new(5))
    );
}

#[test]
fn no_part_comes_after_the_last() {
    let last: PartNumber = "65535".parse().unwrap();

    assert_eq!(last.next(), None);
    assert_eq!(PartNumber::FIRST.next(), "2".parse().ok());
}
