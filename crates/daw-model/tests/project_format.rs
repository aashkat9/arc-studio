//! `project.json` is a file format, so the in-memory types behind it must not change what is
//! written. The fixture holds one clip of each kind.

use daw_model::ProjectState;

const FIXTURE: &str = include_str!("fixtures/project_v13.json");

#[test]
fn a_saved_project_round_trips_to_identical_bytes() {
    let state: ProjectState = serde_json::from_str(FIXTURE).unwrap();

    let mut written = serde_json::to_vec_pretty(&state).unwrap();
    written.push(b'\n');

    assert_eq!(String::from_utf8(written).unwrap(), FIXTURE);
}
