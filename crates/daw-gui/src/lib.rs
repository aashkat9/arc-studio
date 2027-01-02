//! The app window. It talks to the project only through `daw_core::Session`: commands
//! go down, `daw_model` telemetry comes up.

pub mod app;
mod arrange;
pub mod arrange_rows;
mod arrivals;
mod browser;
mod commands;
mod context_menu;
mod control_bar;
mod dialogs;
mod dock;
mod edit;
mod eq_math;
mod file_dialog;
mod groups;
mod import;
mod inspector;
mod instruments;
pub mod layout;
mod library_drag;
pub mod logging;
mod menu_bar;
mod menus;
mod meter_ballistics;
mod older_project;
pub mod piano_roll_math;
pub mod prefs;
mod removal;
mod save;
mod sub_tracks;
pub mod theme;
mod timeline;
pub mod timeline_hit;
pub mod timeline_math;
mod toolbar;
mod track_drag;
mod track_style;
mod tracks;
mod typing_keyboard;
mod wheel;
mod widgets;

pub use app::{App, Message};

#[cfg(test)]
mod test_support {
    /// Keeps test lock files and peak caches out of the real user data directory.
    pub(crate) fn init_state_dir() {
        daw_core::use_test_state_dir();
    }
}
