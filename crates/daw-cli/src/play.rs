//! `play`, `record` and `devices`: hear a project through the sound card, and
//! record into it, before the GUI exists.

use std::io::BufRead;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use daw_core::{ActionResult, Session, audio_devices, audio_input_devices};
use daw_model::{
    AudioEvent, AudioOutputSettings, RuntimeAction, Tick, TickRange, TrackId, bar_beat_sixteenth,
};

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const REPORT_INTERVAL: Duration = Duration::from_secs(1);
/// How long loading all of a project's plugins may take.
const PLUGIN_DEADLINE: Duration = Duration::from_secs(60);

pub struct PlayArgs {
    pub from: u64,
    pub loop_range: Option<String>,
    pub host: Option<String>,
    pub device: Option<String>,
    pub buffer: u32,
    pub play_plugins: bool,
}

pub struct RecordArgs {
    pub tracks: Vec<TrackId>,
    pub from: u64,
    pub seconds: Option<f64>,
    pub host: Option<String>,
    pub device: Option<String>,
    pub input_device: Option<String>,
    pub buffer: u32,
}

pub fn list_devices(host: Option<&str>, input: bool) -> Result<()> {
    let (kind, found) = if input {
        ("input", audio_input_devices(host))
    } else {
        ("output", audio_devices(host))
    };
    let found = found.with_context(|| format!("listing {kind} devices"))?;
    if found.is_empty() {
        println!("no {kind} devices");
    }
    for device in found {
        let rates: Vec<String> = device
            .rates
            .iter()
            .map(|(low, high)| {
                if low == high {
                    low.to_string()
                } else {
                    format!("{low}-{high}")
                }
            })
            .collect();
        println!(
            "{}: up to {} channels, {} Hz",
            device.name,
            device.channels,
            rates.join(", ")
        );
    }
    Ok(())
}

pub fn play(project: &Path, args: PlayArgs) -> Result<()> {
    let mut session = Session::open_read_only(project)
        .with_context(|| format!("reading {}", project.display()))?;
    let loop_range = args.loop_range.as_deref().map(parse_loop).transpose()?;
    let settings = AudioOutputSettings {
        host: args.host,
        device: args.device,
        input_device: None,
        buffer_frames: args.buffer,
    };
    session.set_play_plugins(args.play_plugins)?;
    session
        .run(&RuntimeAction::StartAudio(settings))
        .context("starting the audio engine")?;
    for warning in session.audio_warnings() {
        eprintln!("warning: {warning}");
    }
    load_plugins(&mut session)?;

    session.run(&RuntimeAction::SetLoop { range: loop_range })?;
    session.run(&RuntimeAction::TransportSeek {
        tick: Tick(args.from),
    })?;
    session.run(&RuntimeAction::TransportPlay)?;
    let output_rate = session
        .telemetry()
        .context("the audio engine stopped")?
        .health
        .output_rate_hz;
    println!(
        "playing {} ({output_rate} Hz output), Ctrl+C to stop",
        project.display(),
    );

    let sample_rate = f64::from(session.state().project_sample_rate);
    let mut last_report = Instant::now();
    // Reading telemetry resets the peak, and this polls more often than it reports.
    let mut master_peak = 0.0_f32;
    loop {
        thread::sleep(POLL_INTERVAL);
        for event in session.poll_audio()? {
            println!("{}", describe_event(&event));
            match event {
                AudioEvent::DeviceLost => bail!("the output device went away"),
                AudioEvent::AudioTooSlow { .. } => bail!("playback stopped"),
                _ => {}
            }
        }
        let telemetry = session.telemetry().context("the audio engine stopped")?;
        master_peak = master_peak.max(telemetry.master.peak());
        let transport = telemetry.transport;
        let finished =
            loop_range.is_none() && transport.position_samples >= transport.length_samples;
        if last_report.elapsed() >= REPORT_INTERVAL || finished {
            last_report = Instant::now();
            let position =
                bar_beat_sixteenth(&session.state().time_signatures, transport.position_tick);
            println!(
                "{}.{}  {:6.2} s  master {:6.1} dB  xruns {}  cpu {:4.1}%",
                position.bar,
                position.beat,
                transport.position_samples as f64 / sample_rate,
                to_db(master_peak),
                telemetry.health.xrun_count,
                telemetry.health.cpu_load_pct
            );
            master_peak = 0.0;
        }
        if finished {
            return Ok(());
        }
    }
}

/// Waits for the project's plugins, so playback starts with all of them.
fn load_plugins(session: &mut Session) -> Result<()> {
    let events = session
        .wait_for_plugins(Instant::now() + PLUGIN_DEADLINE)
        .context("loading plugins")?;
    for event in events {
        eprintln!("warning: {}", describe_event(&event));
    }
    Ok(())
}

/// Records the given tracks until Enter is pressed or `--seconds` have passed, then adds the
/// takes to the project and saves it.
pub fn record(session: &mut Session, args: RecordArgs) -> Result<()> {
    let input_device = match args.input_device {
        Some(name) => name,
        None => default_input_device(args.host.as_deref())?,
    };
    let settings = AudioOutputSettings {
        host: args.host,
        device: args.device,
        input_device: Some(input_device.clone()),
        buffer_frames: args.buffer,
    };
    session
        .run(&RuntimeAction::StartAudio(settings))
        .context("starting the audio engine")?;
    load_plugins(session)?;
    for track in &args.tracks {
        session
            .run(&RuntimeAction::TrackArm {
                track: *track,
                armed: true,
            })
            .with_context(|| format!("arming track {track}"))?;
    }
    session.run(&RuntimeAction::TransportSeek {
        tick: Tick(args.from),
    })?;
    session.run(&RuntimeAction::RecordStart)?;
    match args.seconds {
        Some(seconds) => println!("recording from {input_device} for {seconds} s"),
        None => println!("recording from {input_device}, press Enter to stop"),
    }

    let enter = args.seconds.is_none().then(wait_for_enter);
    wait_while_recording(session, args.seconds, enter.as_ref())?;
    stop_and_save(session)
}

fn default_input_device(host: Option<&str>) -> Result<String> {
    let devices = audio_input_devices(host).context("listing input devices")?;
    let chosen = devices
        .iter()
        .find(|device| device.is_default)
        .or(devices.first())
        .context("there is no input device")?;
    Ok(chosen.name.clone())
}

/// A thread that sends once a line has been read from standard input.
fn wait_for_enter() -> Receiver<()> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        let _ = sender.send(());
    });
    receiver
}

/// Polls the engine until the recording should end: the time is up, Enter was pressed, or the
/// device was lost (which has already ended the recording).
fn wait_while_recording(
    session: &mut Session,
    seconds: Option<f64>,
    enter: Option<&Receiver<()>>,
) -> Result<()> {
    let started = Instant::now();
    let mut last_report = Instant::now();
    let mut input_peak = 0.0_f32;
    loop {
        thread::sleep(POLL_INTERVAL);
        for event in session.poll_audio()? {
            println!("{}", describe_event(&event));
        }
        if !session.is_recording() {
            return Ok(());
        }
        if let Some(seconds) = seconds
            && started.elapsed().as_secs_f64() >= seconds
        {
            return Ok(());
        }
        if let Some(enter) = enter
            && !matches!(enter.try_recv(), Err(TryRecvError::Empty))
        {
            return Ok(());
        }
        let telemetry = session.telemetry().context("the audio engine stopped")?;
        let Some(input) = telemetry.input else {
            bail!("the sound card input is not open");
        };
        for level in &input.channels {
            input_peak = input_peak.max(level.peak());
        }
        if last_report.elapsed() >= REPORT_INTERVAL {
            last_report = Instant::now();
            let frames = input.recording.map_or(0, |progress| progress.frames);
            let seconds = frames as f64 / f64::from(session.state().project_sample_rate);
            println!("{seconds:6.2} s  input {:6.1} dB", to_db(input_peak));
            input_peak = 0.0;
        }
    }
}

fn stop_and_save(session: &mut Session) -> Result<()> {
    if session.is_recording() {
        let ActionResult::Recorded(report) = session.run(&RuntimeAction::RecordStop)? else {
            bail!("the recording did not report what it recorded");
        };
        if report.lost_frames > 0 {
            eprintln!(
                "warning: the disk was too slow and {} frames were lost",
                report.lost_frames
            );
        }
        if let Some(error) = &report.write_error {
            eprintln!("warning: writing a take failed: {error}");
        }
        println!("recorded {} take(s)", report.takes_added);
    }
    crate::save(session).context("saving the project")?;
    // Saving may have found a plugin that could not give its state.
    for event in session.poll_audio()? {
        println!("{}", describe_event(&event));
    }
    Ok(())
}

/// Reads `START..END` in ticks.
fn parse_loop(text: &str) -> Result<TickRange> {
    let (start, end) = text
        .split_once("..")
        .with_context(|| format!("loop {text:?} is not START..END in ticks"))?;
    let start = start
        .trim()
        .parse()
        .context("loop start is not a tick number")?;
    let end = end
        .trim()
        .parse()
        .context("loop end is not a tick number")?;
    if end <= start {
        bail!("the loop must end after it starts");
    }
    Ok(TickRange {
        start: Tick(start),
        end: Tick(end),
    })
}

fn describe_event(event: &AudioEvent) -> String {
    match event {
        AudioEvent::Glitch => "audio glitch: the device ran out of data".to_owned(),
        AudioEvent::StreamError(message) => format!("stream error: {message}"),
        AudioEvent::DeviceLost => "the output device was lost".to_owned(),
        AudioEvent::DiskTooSlow => "the disk is too slow to stream audio".to_owned(),
        AudioEvent::AudioTooSlow { plugin, stuck } => {
            let what = plugin.as_deref().unwrap_or("something");
            if *stuck {
                format!("{what} stopped the sound and does not return")
            } else {
                format!("{what} held up the sound, so playback stopped")
            }
        }
        AudioEvent::InputDropout => {
            "the input and the output drifted apart, a few frames were skipped".to_owned()
        }
        AudioEvent::RecordingDropout => {
            "the disk is too slow to record, part of the take was lost".to_owned()
        }
        AudioEvent::RecordingSaved { takes } => {
            format!("the recording stopped and {takes} take(s) were kept")
        }
        AudioEvent::PluginFailed { name, reason } => {
            format!("the plugin {name} is not playing: {reason}")
        }
        AudioEvent::PluginEditorFailed { name, reason } => {
            format!("the window of the plugin {name} did not open: {reason}")
        }
        AudioEvent::PluginStateNotSaved { name, reason } => {
            format!("the newest state of the plugin {name} was not saved: {reason}")
        }
        AudioEvent::PluginKey { key, pressed, .. } => {
            let way = if *pressed { "pressed" } else { "released" };
            format!("{key} was {way} in a plugin window")
        }
    }
}

fn to_db(linear: f32) -> f32 {
    if linear <= 0.0 {
        return -120.0;
    }
    (20.0 * linear.log10()).max(-120.0)
}
