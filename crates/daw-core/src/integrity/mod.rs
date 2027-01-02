//! Project consistency checks.
//!
//! [`check`] looks at the whole project. It runs when a project loads, because `project.json`
//! is untrusted input. [`check_changes`] runs after every edit, which is what lets
//! [`crate::Session::apply`] undo a command that would leave the project broken. It looks only
//! at what the edit changed and what depends on it, so an edit costs time in proportion to
//! its size, not the project's.
//!
//! Both run the same per-entity checks. They differ only in the [`Scope`] they hand them.

mod devices;
pub(crate) mod lost;
mod media;
pub(crate) mod routing;
mod scope;
pub(crate) mod sidechain;
#[cfg(test)]
mod tests;

use crate::error::CoreError;
use daw_model::{ProjectState, SAMPLE_RATE_RANGE};
use devices::check_devices;
use devices::check_mixer_values;
use media::check_ids;
use media::check_media;
use media::check_timeline;
use routing::check_routing;
use routing::check_tracks;
use scope::Scope;

pub(super) fn broken(message: String) -> CoreError {
    CoreError::Inconsistent(message)
}

/// Checks the whole project.
pub(crate) fn check(state: &ProjectState) -> Result<(), CoreError> {
    check_scope(state, &Scope::everything())
}

/// Checks `after`, an edit of `before`. `before` must have passed a check itself: anything
/// the edit left alone is taken to be as valid as it was.
pub(crate) fn check_changes(before: &ProjectState, after: &ProjectState) -> Result<(), CoreError> {
    let result = check_scope(after, &Scope::of_changes(before, after));
    // The scope is the part that can be wrong, so every debug build, tests included, checks
    // the whole project as well and fails when the two disagree.
    #[cfg(debug_assertions)]
    debug_assert_eq!(
        result.is_ok(),
        check(after).is_ok(),
        "the incremental check disagrees with the full check: {result:?}"
    );
    result
}

fn check_scope(state: &ProjectState, scope: &Scope) -> Result<(), CoreError> {
    if !SAMPLE_RATE_RANGE.contains(&state.project_sample_rate) {
        return Err(broken(format!(
            "the project sample rate {} is outside {} to {}",
            state.project_sample_rate,
            SAMPLE_RATE_RANGE.start(),
            SAMPLE_RATE_RANGE.end()
        )));
    }
    check_ids(state)?;
    check_timeline(state)?;
    check_media(state, scope)?;
    check_tracks(state, scope)?;
    check_devices(state, scope)?;
    check_mixer_values(state, scope)?;
    check_routing(state, scope)
}
