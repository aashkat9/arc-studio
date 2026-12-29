//! A way around an NVIDIA driver bug. Since 610, its EGL cannot give an X11 program under XWayland
//! a surface for a config whose visual differs from the window's. Vital asks for one on the root
//! window and calls `abort`, which takes Arc with it. Mesa's Zink draws OpenGL through
//! NVIDIA's Vulkan driver instead, still on the card.

use std::ffi::OsStr;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

// shortcut: no upper bound, because no fixed driver exists yet. Add one when NVIDIA ships it.
const FIRST_BROKEN_DRIVER: u32 = 610;
const DRIVER_VERSION: &str = "/sys/module/nvidia/version";
const MESA_EGL: &str = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";
const VENDOR_VARIABLE: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";
const DRIVER_VARIABLE: &str = "MESA_LOADER_DRIVER_OVERRIDE";

/// Starts Arc again with Zink as its EGL driver, where the bug applies. It returns when the
/// bug does not apply, or when the restart failed. Has to run before anything else starts.
pub fn restart_on_zink_if_needed() {
    let driver = std::fs::read_to_string(DRIVER_VERSION).ok();
    // A choice the user made stands, and it is also what stops a second restart.
    let chosen = [VENDOR_VARIABLE, DRIVER_VARIABLE]
        .iter()
        .any(|name| std::env::var_os(name).is_some());
    let wayland = std::env::var_os("WAYLAND_DISPLAY");
    if chosen || !is_needed(driver.as_deref(), wayland.as_deref()) || !Path::new(MESA_EGL).exists()
    {
        return;
    }
    let Ok(program) = std::env::current_exe() else {
        return;
    };
    // `exec` only returns when it fails, and then Arc runs as it is.
    let _ = Command::new(program)
        .args(std::env::args_os().skip(1))
        .env(VENDOR_VARIABLE, MESA_EGL)
        .env(DRIVER_VARIABLE, "zink")
        .exec();
}

fn is_needed(driver: Option<&str>, wayland: Option<&OsStr>) -> bool {
    let major = driver.and_then(|version| version.split('.').next()?.parse::<u32>().ok());
    wayland.is_some() && major.is_some_and(|major| major >= FIRST_BROKEN_DRIVER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_broken_driver_under_wayland_needs_zink() {
        let wayland = Some(OsStr::new("wayland-1"));

        assert!(is_needed(Some("620.85.02\n"), wayland));
        assert!(is_needed(Some("610.57.04"), wayland));
        assert!(!is_needed(Some("595.84"), wayland));
        assert!(!is_needed(Some("620.85.02"), None));
        assert!(!is_needed(Some("nonsense"), wayland));
        assert!(!is_needed(None, wayland));
    }
}
