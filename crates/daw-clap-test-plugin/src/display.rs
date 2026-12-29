//! An X server for tests that open windows, so none appear on the developer's desktop.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

/// Set for the runs that have their display.
const INNER: &str = "ARC_DISPLAY_TEST";

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts an X server and returns the display it chose.
fn start_server() -> (Server, String) {
    let mut server = Command::new("Xvfb")
        .args(["-displayfd", "1", "-screen", "0", "1280x800x24"])
        .args(["-nolisten", "tcp"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map(Server)
        .expect("these tests need Xvfb (Debian: xvfb, Arch: xorg-server-xvfb)");
    let stdout = server.0.stdout.take().expect("its output is piped");
    let mut number = String::new();
    BufReader::new(stdout)
        .read_line(&mut number)
        .expect("Xvfb did not name its display");
    let display = format!(":{}", number.trim());
    (server, display)
}

/// The `main` of a test without a harness. It runs the program again for each group, because
/// the display is read from the environment, which must not change while threads run.
///
/// # Panics
///
/// Panics when Xvfb is not installed or a test fails.
pub fn run_tests(with_display: &[(&str, fn())], without_display: &[(&str, fn())]) {
    let run = |tests: &[(&str, fn())]| {
        for (name, test) in tests {
            test();
            println!("test {name} ... ok");
        }
    };
    match std::env::var(INNER).as_deref() {
        Ok("with") => return run(with_display),
        Ok(_) => return run(without_display),
        Err(_) => {}
    }

    let (_server, display) = start_server();
    let run_again = |group: &str, display: Option<&str>| {
        let mut command = Command::new(std::env::current_exe().expect("this program has a path"));
        command.env(INNER, group).env_remove("DISPLAY");
        if let Some(display) = display {
            command.env("DISPLAY", display);
        }
        let status = command.status().expect("this program can be run");
        assert!(status.success(), "a test {group} a display failed");
    };
    run_again("with", Some(&display));
    run_again("without", None);
}
