//! Arc run again as the plugin scanner, and the parent's side of that. A plugin that
//! crashes or hangs takes only the child process with it.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use process_wrap::std::CommandWrap;

use crate::ScanError;
use crate::format::Module;
use crate::scan::{ChildResult, ScanLine};

/// The hidden first argument that makes Arc scan one bundle and exit.
pub const SCAN_FLAG: &str = "--internal-plugin-scan";

const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// How often one bundle's scan is started again after a plugin crashed or hung it.
const MAX_RESTARTS: usize = 8;

/// Does the scanner child's work when `args`, the program's whole command line, asks for it,
/// and returns the exit code to end with. Returns `None` for any other command line.
pub fn run_scan_child(args: impl IntoIterator<Item = OsString>) -> Option<i32> {
    let mut args = args.into_iter().skip(1);
    if args.next()? != SCAN_FLAG {
        return None;
    }
    let (Some(bundle), Some(result_file)) = (args.next(), args.next()) else {
        return Some(2);
    };
    #[cfg(target_os = "linux")]
    isolate_child();
    let written = scan_one(Path::new(&bundle), Path::new(&result_file));
    Some(i32::from(written.is_err()))
}

/// Best effort: a failure only means a core dump is kept, or a child outlives its parent.
#[cfg(target_os = "linux")]
fn isolate_child() {
    use rustix::process::{DumpableBehavior, Signal};

    // A plugin that crashes the scanner is expected, so it leaves no core dump.
    let _ = rustix::process::set_dumpable_behavior(DumpableBehavior::NotDumpable);
    // The child has a process group of its own, so Ctrl+C on the parent does not reach it.
    let _ = rustix::process::set_parent_process_death_signal(Some(Signal::KILL));
}

/// Appends the bundle's plugins to `result_file`, leaving out those an earlier run started on.
fn scan_one(bundle: &Path, result_file: &Path) -> io::Result<()> {
    let skip: BTreeSet<String> = read_lines(result_file)
        .into_iter()
        .filter_map(|line| match line {
            ScanLine::Reading(id) => Some(id),
            _ => None,
        })
        .collect();
    let mut file = OpenOptions::new().append(true).open(result_file)?;
    let mut written = Ok(());
    let mut report = |line: ScanLine| {
        if written.is_ok() {
            written = write_line(&mut file, &line);
        }
    };
    match Module::load(bundle) {
        Ok(module) => {
            match module.read_plugins(bundle, &skip, &mut report) {
                Ok(()) => report(ScanLine::Done),
                Err(error) => report(ScanLine::Failed(error.to_string())),
            }
            // Arc never unloads a plugin library, so the scanner does not either: a library
            // that only crashes while unloading works in Arc.
            std::mem::forget(module);
        }
        Err(error) => report(ScanLine::Failed(error.to_string())),
    }
    written
}

fn write_line(file: &mut fs::File, line: &ScanLine) -> io::Result<()> {
    let mut json = serde_json::to_vec(line)?;
    json.push(b'\n');
    file.write_all(&json)
}

/// The whole lines of the result file. A child that died may have left half of the last one.
fn read_lines(result_file: &Path) -> Vec<ScanLine> {
    fs::read(result_file)
        .unwrap_or_default()
        .split(|&byte| byte == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect()
}

/// Scans `bundle` in child processes. `Ok(Err(reason))` means the bundle is at fault and
/// nothing in it could be read. `timeout` is how long a child may go without reporting.
pub(crate) fn scan_in_child(
    scanner: &Path,
    bundle: &Path,
    timeout: Duration,
) -> Result<ChildResult, ScanError> {
    let scanner_error = |source| ScanError::Scanner {
        scanner: scanner.to_path_buf(),
        source,
    };
    // Plugins print to stdout, so the answer comes back in a file.
    let result_file = tempfile::NamedTempFile::new()
        .map_err(scanner_error)?
        .into_temp_path();

    let mut started_on = 0;
    let mut restarts = 0;
    let mut last_fault = None;
    loop {
        let fault = run_child(scanner, bundle, &result_file, timeout).map_err(scanner_error)?;

        let mut plugins = Vec::new();
        let mut reading = 0;
        let mut done = false;
        let mut failed = None;
        for line in read_lines(&result_file) {
            match line {
                ScanLine::Reading(_) => reading += 1,
                ScanLine::Plugin(plugin) => plugins.push(*plugin),
                ScanLine::Done => done = true,
                ScanLine::Failed(reason) => failed = Some(reason),
            }
        }

        if !done && failed.is_none() {
            let fault = fault.unwrap_or_else(|| "gave no readable result".to_owned());
            // Another run helps only when this one reached a plugin that can now be skipped.
            if reading > started_on && restarts < MAX_RESTARTS {
                tracing::warn!(bundle = %bundle.display(), %fault, "leaving out a plugin");
                started_on = reading;
                restarts += 1;
                last_fault = Some(fault);
                continue;
            }
            last_fault = Some(fault);
        }

        return Ok(match failed.or(last_fault) {
            Some(reason) if plugins.is_empty() => Err(reason),
            _ => Ok(plugins),
        });
    }
}

/// Runs one scanner child to its end, then ends whatever processes its plugins left running.
/// Returns why the child failed, if it did.
fn run_child(
    scanner: &Path,
    bundle: &Path,
    result_file: &Path,
    timeout: Duration,
) -> io::Result<Option<String>> {
    let mut command = Command::new(scanner);
    command
        .arg(SCAN_FLAG)
        .arg(bundle)
        .arg(result_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut command = CommandWrap::from(command);
    #[cfg(unix)]
    command.wrap(process_wrap::std::ProcessGroup::leader());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command
            .wrap(process_wrap::std::CreationFlags(CREATE_NO_WINDOW))
            .wrap(process_wrap::std::JobObject);
    }
    let mut child = command.spawn()?;

    let length = || fs::metadata(result_file).map_or(0, |metadata| metadata.len());
    let mut last_length = length();
    let mut last_report = Instant::now();
    let status = loop {
        // The child itself, not its group or job: a process a plugin started may outlive it.
        if let Some(status) = child.inner_mut().try_wait()? {
            break Some(status);
        }
        let length = length();
        if length != last_length {
            last_length = length;
            last_report = Instant::now();
        }
        if last_report.elapsed() >= timeout {
            break None;
        }
        thread::sleep(POLL_INTERVAL);
    };
    // Fails when nothing is left to end, which is the usual case.
    let _ = child.start_kill();
    child.wait()?;

    Ok(match status {
        Some(status) if status.success() => None,
        Some(status) => Some(format!("crashed the scanner ({status})")),
        None => Some(format!("did not finish within {} s", timeout.as_secs())),
    })
}
