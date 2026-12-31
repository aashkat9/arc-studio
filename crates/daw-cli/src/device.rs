//! The `arc device` commands that do more than one edit: listing parameters and moving a
//! plugin's state in and out of files. None of them loads a plugin.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use daw_core::{MAX_STATE_BYTES, Session, drum_kit_commands, read_project};
use daw_model::{
    DeviceId, DeviceInstance, DeviceKind, EditCommand, ParamId, ProjectState, get_param,
    param_descriptors,
};

use crate::{open_session, print_to_stdout};

/// What unwrapping would drop: the chain's volume, pan and mute.
pub(crate) fn dropped_mixer_warning(state: &ProjectState, command: &EditCommand) -> Option<String> {
    let EditCommand::ContainerUnwrap { container } = command else {
        return None;
    };
    let DeviceKind::Container(container) = &state.devices.get(container)?.kind else {
        return None;
    };
    // With more chains the edit itself says why it cannot run.
    let &[id] = container.chains.as_slice() else {
        return None;
    };
    let chain = state.chains.get(&id)?;
    if chain.gain_db == 0.0 && chain.pan == 0.0 && !chain.mute {
        return None;
    }
    let muted = if chain.mute { ", muted" } else { "" };
    Some(format!(
        "unwrapping drops chain {id}'s settings: {} dB, pan {}{muted}",
        chain.gain_db, chain.pan
    ))
}

pub fn params(project: &Path, device: DeviceId) -> Result<()> {
    let state = read_project(project).with_context(|| format!("reading {}", project.display()))?;
    let instance = state
        .devices
        .get(&device)
        .with_context(|| format!("there is no device {device}"))?;
    print_to_stdout(|out| print_params(out, instance))
}

fn print_params(out: &mut impl Write, device: &DeviceInstance) -> io::Result<()> {
    match &device.kind {
        DeviceKind::Stock(stock) => {
            for descriptor in param_descriptors(stock) {
                let Some(value) = get_param(stock, descriptor.id) else {
                    continue;
                };
                let spec = descriptor.spec;
                writeln!(
                    out,
                    "{}  {value}  {}..{}",
                    descriptor.id, spec.min, spec.max
                )?;
            }
        }
        DeviceKind::External(external) => {
            for (id, param) in &external.params {
                let value = match param.value {
                    Some(value) => value.to_string(),
                    None => "-".to_owned(),
                };
                let pinned = if external.pinned_params.contains(id) {
                    "  pinned"
                } else {
                    ""
                };
                writeln!(
                    out,
                    "{}  {}  {value}  {}..{}{pinned}",
                    ParamId::Plugin(*id),
                    param.info.name,
                    param.info.min,
                    param.info.max
                )?;
            }
        }
        // A container has no parameters of its own.
        DeviceKind::Container(_) => {}
    }
    Ok(())
}

pub fn load_kit(project: &Path, device: DeviceId, folder: &Path) -> Result<()> {
    let mut session = open_session(project)?;
    let loaded = drum_kit_commands(session.state(), device, folder).and_then(|commands| {
        commands
            .into_iter()
            .try_for_each(|command| session.apply(command).map(drop))
    });
    // A kit goes in whole or not at all.
    if let Err(error) = loaded {
        crate::report_kept_original(&mut session);
        if let Err(cleanup) = session.discard_unsaved_imports() {
            eprintln!("warning: the imported audio stays in the project file: {cleanup}");
        }
        return Err(error.into());
    }
    crate::save(&mut session)?;
    Ok(())
}

pub fn export_state(project: &Path, device: DeviceId, file: &Path) -> Result<()> {
    let session = Session::open_read_only(project)
        .with_context(|| format!("reading {}", project.display()))?;
    let state = session.device_state(device)?;
    fs::write(file, state).with_context(|| format!("writing {}", file.display()))
}

pub fn import_state(project: &Path, device: DeviceId, file: &Path) -> Result<()> {
    let reading = || format!("reading {}", file.display());
    // Checked first, so a huge file is never read into memory.
    let size = fs::metadata(file).with_context(reading)?.len();
    if size > MAX_STATE_BYTES {
        bail!(
            "{} is {size} bytes, more than a plugin state may be",
            file.display()
        );
    }
    let bytes = fs::read(file).with_context(reading)?;

    let mut session = open_session(project)?;
    session.load_state(device, bytes)?;
    crate::save(&mut session)?;
    Ok(())
}
