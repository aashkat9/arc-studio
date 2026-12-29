// Release builds on Windows are a GUI program, so no console window opens beside the app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
mod nvidia_egl;

use std::path::PathBuf;

use daw_gui::{App, layout, logging, prefs, theme};
use iced::window;

fn main() -> iced::Result {
    // Arc run again as the plugin scanner: nothing else may start first.
    if let Some(code) = daw_core::run_internal_plugin_scan(std::env::args_os()) {
        std::process::exit(code);
    }
    #[cfg(target_os = "linux")]
    nvidia_egl::restart_on_zink_if_needed();
    logging::init(prefs::log_folder().as_deref());
    let project = std::env::args_os().nth(1).map(PathBuf::from);
    // The boot closure must be `Fn`, so the argument is cloned on each call.
    iced::application(move || App::boot(project.clone()), App::update, App::view)
        .title(App::title)
        .subscription(App::subscription)
        .theme(|_: &App| theme::theme())
        .font(theme::SANS_REGULAR)
        .font(theme::SANS_MEDIUM)
        .font(theme::SANS_SEMIBOLD)
        .font(theme::LUCIDE)
        .default_font(theme::BODY_FONT)
        .window(window::Settings {
            size: layout::WINDOW_SIZE,
            min_size: Some(layout::MIN_WINDOW_SIZE),
            icon: window::icon::from_rgba(
                theme::ICON_RGBA.to_vec(),
                theme::ICON_SIZE,
                theme::ICON_SIZE,
            )
            .ok(),
            // Wayland docks find the icon through the .desktop file, which is named after this.
            #[cfg(target_os = "linux")]
            platform_specific: window::settings::PlatformSpecific {
                application_id: daw_model::brand::APP_NAME.to_lowercase(),
                ..Default::default()
            },
            ..window::Settings::default()
        })
        .centered()
        .exit_on_close_request(false)
        .run()
}

#[cfg(test)]
mod tests {
    /// Cargo needs the binary name as a literal; it must follow `daw_model::brand::CLI_NAME`.
    #[test]
    fn binary_name_follows_the_cli_name() {
        assert_eq!(
            env!("CARGO_BIN_NAME"),
            format!("{}-studio", daw_model::brand::CLI_NAME)
        );
    }
}
