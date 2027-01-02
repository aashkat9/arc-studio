//! `arc plugin …`: scanning for plugins and describing them. None of it needs a project.

use std::io::{self, Write};

use anyhow::Result;
use daw_core::{inspect_plugin, plugin_catalog, scan_plugins};
use daw_model::brand::CLI_NAME;
use daw_model::{DeviceCategory, PluginFormat, PluginInfo, PluginParamInfo, PluginRole};

use crate::commands::{FormatChoice, PluginCommands, PluginKind};
use crate::print_to_stdout;

pub fn run(command: &PluginCommands) -> Result<()> {
    match command {
        PluginCommands::Scan { force } => scan(*force),
        PluginCommands::List { kind, format, json } => list(*kind, *format, *json),
        PluginCommands::Inspect { plugin_id } => {
            let plugin = inspect_plugin(plugin_id)?;
            print_to_stdout(|out| print_details(out, &plugin))
        }
    }
}

fn scan(force: bool) -> Result<()> {
    let summary = scan_plugins(force)?;
    for blocked in plugin_catalog().blocked {
        eprintln!(
            "warning: skipped {}: {}",
            blocked.path.display(),
            blocked.reason
        );
    }
    print_to_stdout(|out| {
        writeln!(
            out,
            "found {} plugins ({} bundles cached, {} blocked)",
            summary.found, summary.cached, summary.blocked
        )
    })
}

fn list(kind: Option<PluginKind>, format: Option<FormatChoice>, json: bool) -> Result<()> {
    let wanted = kind.map(|kind| match kind {
        PluginKind::Effect => DeviceCategory::Effect,
        PluginKind::Generator => DeviceCategory::Generator,
    });
    let format = format.map(|format| match format {
        FormatChoice::Clap => PluginFormat::Clap,
        FormatChoice::Vst3 => PluginFormat::Vst3,
    });
    let mut plugins = plugin_catalog().plugins;
    plugins.retain(|plugin| format.is_none_or(|format| plugin.format == format));
    plugins.retain(|plugin| wanted.is_none_or(|category| plugin.role.allows(category)));
    print_to_stdout(|out| {
        if json {
            serde_json::to_writer_pretty(&mut *out, &plugins)?;
            return writeln!(out);
        }
        for plugin in &plugins {
            writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}",
                plugin.id,
                plugin.format,
                kind_name(plugin.role),
                plugin.name,
                plugin.vendor
            )?;
        }
        Ok(())
    })
}

fn kind_name(role: PluginRole) -> &'static str {
    match role {
        PluginRole::Effect => "effect",
        PluginRole::Generator => "generator",
        PluginRole::Both => "generator and effect",
    }
}

fn print_details(out: &mut impl Write, plugin: &PluginInfo) -> io::Result<()> {
    writeln!(out, "{} ({})", plugin.name, plugin.id)?;
    writeln!(out, "  format:  {}", plugin.format)?;
    writeln!(out, "  vendor:  {}", plugin.vendor)?;
    writeln!(out, "  version: {}", plugin.version)?;
    writeln!(out, "  kind:    {}", kind_name(plugin.role))?;
    writeln!(out, "  file:    {}", plugin.bundle_path.display())?;
    writeln!(
        out,
        "  audio channels per port: in {:?}, out {:?}",
        plugin.audio_inputs, plugin.audio_outputs
    )?;
    match &plugin.side_inputs {
        None => writeln!(
            out,
            "  side inputs: not known yet; `{CLI_NAME} plugin scan` will find them"
        )?,
        Some(inputs) => {
            for input in inputs {
                writeln!(
                    out,
                    "  side input {} {:?}, {} channels",
                    input.port, input.name, input.channels
                )?;
            }
        }
    }
    writeln!(out, "  takes notes: {}", yes_no(plugin.receives_midi))?;
    writeln!(out, "  own window:  {}", yes_no(plugin.has_gui))?;
    if !plugin.description.is_empty() {
        writeln!(out, "  {}", plugin.description)?;
    }
    writeln!(out, "parameters: {}", plugin.params.len())?;
    for param in &plugin.params {
        writeln!(
            out,
            "  {}\t{}\t{} to {}, default {}\t{}",
            param.id,
            param_name(param),
            param.min,
            param.max,
            param.default,
            flags(param)
        )?;
    }
    Ok(())
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn param_name(param: &PluginParamInfo) -> String {
    if param.module.is_empty() {
        param.name.clone()
    } else {
        format!("{}/{}", param.module, param.name)
    }
}

fn flags(param: &PluginParamInfo) -> String {
    [
        (param.step.is_some(), "stepped"),
        (param.read_only, "read-only"),
        (param.hidden, "hidden"),
        (param.automatable, "automatable"),
        (param.modulatable, "modulatable"),
    ]
    .into_iter()
    .filter_map(|(set, name)| set.then_some(name))
    .collect::<Vec<_>>()
    .join(", ")
}
