mod batch;
mod commands;
mod device;
mod inspect;
mod library;
mod parts;
mod play;
mod plugin;

use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, bail};
use clap::Parser;
use daw_core::{
    OpenReport, ProcessKind, RenderOptions, Session, apply_overlap_spread, export_midi,
    lost_connections, read_project, render_mixdown_cancellable, spread_overlaps,
};
use daw_model::brand::{APP_NAME, CLI_NAME, PROJECT_EXTENSION};
use daw_model::{ClipId, EditCommand, ProjectState, TrackId};
use tracing_subscriber::filter::{EnvFilter, LevelFilter};

use commands::{
    Cli, Command, DeviceCommands, EditCommands, KitCommands, PROJECT_ENV, StateCommands,
    SubTrackCommands,
};

// Panics on any heap allocation inside `assert_no_alloc`, so `play` in a debug build
// catches an allocation in the audio callback.
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOCATOR: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

fn main() -> Result<()> {
    // Arc run again as the plugin scanner: nothing else may start first.
    if let Some(code) = daw_core::run_internal_plugin_scan(std::env::args_os()) {
        std::process::exit(code);
    }
    let cli = Cli::parse();
    init_logging();
    // For tests: keeps the lock files of the projects they open out of the user's folders.
    if let Some(dir) = std::env::var_os("DAW_STATE_DIR") {
        daw_core::set_state_dir(dir.into());
    }
    match &cli.command {
        Command::Devices { host, input } => return play::list_devices(host.as_deref(), *input),
        Command::Plugin(command) => return plugin::run(command),
        Command::Library(command) => return library::run(command),
        _ => {}
    }
    let project = cli.project.with_context(|| {
        format!(
            "no project given: pass --project <file.{PROJECT_EXTENSION}> or set the \
             {PROJECT_ENV} environment variable"
        )
    })?;

    match cli.command {
        Command::New { sample_rate, bpm } => new_project(&project, sample_rate, bpm),
        Command::Inspect { json } => inspect_project(&project, json),
        Command::Batch { script, force } => run_batch(&project, &script, force),
        Command::Render { out, no_plugins } => render(&project, &out, !no_plugins),
        Command::ExportMidi { clip, out, track } => export_midi_clip(&project, clip, track, &out),
        Command::Play {
            from,
            loop_range,
            host,
            device,
            buffer,
            no_plugins,
        } => play::play(
            &project,
            play::PlayArgs {
                from,
                loop_range,
                host,
                device,
                buffer,
                play_plugins: !no_plugins,
            },
        ),
        Command::Record {
            tracks,
            from,
            seconds,
            host,
            device,
            input_device,
            buffer,
        } => {
            let mut session = open_session(&project)?;
            play::record(
                &mut session,
                play::RecordArgs {
                    tracks,
                    from,
                    seconds,
                    host,
                    device,
                    input_device,
                    buffer,
                },
            )
        }
        Command::Devices { .. } | Command::Plugin(_) | Command::Library(_) => {
            unreachable!("handled before the project is required")
        }
        Command::Recover { discard } => recover(&project, discard),
        Command::Edit(EditCommands::Device(DeviceCommands::Params { device })) => {
            device::params(&project, device)
        }
        Command::Edit(EditCommands::Device(DeviceCommands::State(StateCommands::Export {
            device,
            file,
        }))) => device::export_state(&project, device, &file),
        Command::Edit(EditCommands::Device(DeviceCommands::State(StateCommands::Import {
            device,
            file,
        }))) => device::import_state(&project, device, &file),
        Command::Edit(EditCommands::Device(DeviceCommands::Kit(KitCommands::Load {
            device,
            folder,
        }))) => device::load_kit(&project, device, &folder),
        Command::Edit(EditCommands::SubTrack(SubTrackCommands::Spread { track })) => {
            spread_to_sub_tracks(&project, track)
        }
        Command::Edit(edit) => {
            let forced = edit.forced();
            run_edit(&project, edit.into_edit_command()?, forced)
        }
    }
}

fn new_project(project: &Path, sample_rate: u32, bpm: f64) -> Result<()> {
    Session::create(project, sample_rate, bpm, ProcessKind::Cli)
        .with_context(|| format!("creating {}", project.display()))?;
    println!("created {}", project.display());
    Ok(())
}

fn inspect_project(project: &Path, json: bool) -> Result<()> {
    let state = read_project(project).with_context(|| format!("reading {}", project.display()))?;
    print_to_stdout(|out| {
        if json {
            serde_json::to_writer_pretty(&mut *out, &state)?;
            writeln!(out)
        } else {
            inspect::print_summary(out, &state)
        }
    })
}

/// Writes to standard output. A reader that stops early, such as `head`, is not an error.
fn print_to_stdout(
    write: impl FnOnce(&mut io::StdoutLock<'static>) -> io::Result<()>,
) -> Result<()> {
    match write(&mut io::stdout().lock()) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        written => written.context("writing to standard output"),
    }
}

fn render(project: &Path, out: &Path, play_plugins: bool) -> Result<()> {
    let state = read_project(project).with_context(|| format!("reading {}", project.display()))?;
    let options = RenderOptions {
        play_plugins,
        ..RenderOptions::default()
    };
    let cancel = AtomicBool::new(false);
    let report = render_mixdown_cancellable(project, &state, out, &options, &cancel)
        .with_context(|| format!("rendering to {}", out.display()))?;
    for warning in &report.warnings {
        eprintln!("warning: {warning}");
    }
    let seconds = report.frames as f64 / f64::from(report.sample_rate);
    println!(
        "rendered {} frames ({seconds:.2} s at {} Hz) to {}",
        report.frames,
        report.sample_rate,
        out.display()
    );
    Ok(())
}

fn export_midi_clip(
    project: &Path,
    clip: ClipId,
    track: Option<TrackId>,
    out: &Path,
) -> Result<()> {
    let state = read_project(project).with_context(|| format!("reading {}", project.display()))?;
    export_midi(&state, clip, track, out)
        .with_context(|| format!("exporting to {}", out.display()))?;
    println!("exported clip {clip} to {}", out.display());
    Ok(())
}

fn run_edit(project: &Path, command: EditCommand, forced: bool) -> Result<()> {
    let mut session = open_session(project)?;
    let silent_before = parts::silent_parts(session.state());
    let dropped = device::dropped_mixer_warning(session.state(), &command);
    let missing_input = device::missing_input_warning(session.state(), &command);
    let before = session.state().clone();
    let applied = session.apply(command)?;
    if !forced {
        refuse_losses(&before, session.state())?;
    }
    save(&mut session)?;
    if let Some(warning) = missing_input {
        eprintln!("warning: {warning}");
    }
    if let Some(warning) = dropped {
        eprintln!("warning: {warning}");
    }
    parts::warn_about_new(&silent_before, session.state());
    if let Some(id) = applied.created {
        println!("{id}");
    }
    Ok(())
}

/// Moves a track's overlapping clips onto sub-tracks, all or nothing: it saves at the end.
fn spread_to_sub_tracks(project: &Path, track: TrackId) -> Result<()> {
    let mut session = open_session(project)?;
    let state = session.state();
    if !state.tracks.contains_key(&track) {
        bail!("there is no track {track}");
    }
    let spread = spread_overlaps(state, track);
    if spread.moves.is_empty() {
        eprintln!("no clips overlap on track {track}");
        return Ok(());
    }

    session.begin_transaction("Move overlapping clips to sub-tracks")?;
    let added = apply_overlap_spread(&mut session, track, &spread)?;
    session.commit_transaction()?;
    save(&mut session)?;
    for sub_track in added {
        println!("{sub_track}");
    }
    Ok(())
}

/// Fails when the edits disconnected something that is still there, naming each.
fn refuse_losses(before: &ProjectState, after: &ProjectState) -> Result<()> {
    let lost = lost_connections(before, after);
    if lost.is_empty() {
        return Ok(());
    }
    let lines: String = lost.iter().map(|lost| format!("\n  {lost}")).collect();
    bail!(
        "other parts of the project use it, so nothing was changed:{lines}\n\
         run it again with --force to go ahead"
    );
}

fn run_batch(project: &Path, script: &Path, forced: bool) -> Result<()> {
    let mut session = open_session(project)?;
    let silent_before = parts::silent_parts(session.state());
    let before = session.state().clone();
    let mut result = batch::run(&mut session, script);
    // The whole script counts: it may give a connection another end before it saves.
    if result.is_ok() && !forced {
        result = refuse_losses(&before, session.state());
    }
    if let Err(error) = result {
        // An import may have brought an older project up to date before the script failed.
        report_kept_original(&mut session);
        if let Err(cleanup) = session.discard_unsaved_imports() {
            eprintln!("warning: the imported audio stays in the project file: {cleanup}");
        }
        return Err(error);
    }
    save(&mut session)?;
    // Only now: a script may place a clip before it adds the instrument.
    parts::warn_about_new(&silent_before, session.state());
    Ok(())
}

fn recover(project: &Path, discard: bool) -> Result<()> {
    let (mut session, report) = open_with_report(project)?;
    if discard {
        session.discard_recovery()?;
        report_kept_original(&mut session);
        println!("pending autosaves set aside");
        return Ok(());
    }
    let takes = session.leftover_takes();
    if report.recovery.is_none() && takes == 0 {
        bail!("nothing to recover: there is no autosave newer than the last save");
    }
    if let Some(autosave) = report.recovery {
        session.recover(autosave)?;
        save(&mut session)?;
        println!("recovered {autosave}");
    }
    if takes > 0 {
        let added = session.recover_takes()?;
        println!("recovered {added} take(s)");
        report_kept_original(&mut session);
    }
    Ok(())
}

fn save(session: &mut Session) -> Result<()> {
    session.save()?;
    report_kept_original(session);
    Ok(())
}

/// Says where an older project's original was kept, if this command's writing made a copy.
fn report_kept_original(session: &mut Session) {
    if let Some(path) = session.take_kept_original() {
        eprintln!(
            "kept the original, from an older version of {APP_NAME}, as {}",
            path.display()
        );
    }
}

/// Opens the project for an edit. Refuses while an autosave is waiting to be recovered,
/// because saving would make that autosave older than the saved project and hide it.
fn open_session(project: &Path) -> Result<Session> {
    let (session, report) = open_with_report(project)?;
    if let Some(autosave) = report.recovery {
        bail!(
            "{} holds {autosave}, which is newer than the last save; run `{CLI_NAME} recover` \
             to restore it or `{CLI_NAME} recover --discard` to set it aside, then retry",
            project.display()
        );
    }
    warn_about_crash(&report);
    warn_about_plugins(&session, &report);
    let takes = session.leftover_takes();
    if takes > 0 {
        eprintln!(
            "warning: {takes} take(s) of an interrupted recording can be added back; run \
             `{CLI_NAME} recover` to add them or `{CLI_NAME} recover --discard` to set them aside"
        );
    }
    Ok(session)
}

fn open_with_report(project: &Path) -> Result<(Session, OpenReport)> {
    Session::open(project, ProcessKind::Cli)
        .with_context(|| format!("opening {}", project.display()))
}

fn warn_about_plugins(session: &Session, report: &OpenReport) {
    for suspect in &report.plugin_suspects {
        let name = session
            .state()
            .devices
            .get(&suspect.device)
            .map_or("a plugin", |device| device.name.as_str());
        if suspect.was_running {
            eprintln!("warning: the program closed while {name} was running");
        } else {
            eprintln!("warning: the program closed while the window of {name} was open");
        }
    }
}

fn warn_about_crash(report: &OpenReport) {
    if report.previous_session_crashed {
        eprintln!("warning: the previous session did not close cleanly");
    }
}

/// Writes `tracing` events to stderr, warnings and up unless `RUST_LOG` says otherwise.
fn init_logging() {
    let filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::WARN.into())
        .from_env_lossy();
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn every_argument_is_declared_the_way_clap_can_read_it() {
        Cli::command().debug_assert();
    }

    /// The binary name and the env var are literals that clap and Cargo need; they must follow
    /// the names in `daw_model::brand`.
    #[test]
    fn literal_names_match_the_brand() {
        assert_eq!(env!("CARGO_BIN_NAME"), CLI_NAME);
        assert_eq!(PROJECT_ENV, format!("{}_PROJECT", CLI_NAME.to_uppercase()));
    }
}
