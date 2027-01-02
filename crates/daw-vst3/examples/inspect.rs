//! Prints what a VST3 bundle holds: `cargo run -p daw-vst3 --example inspect -- <bundle>`.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use daw_vst3::{
    ActivateConfig, ClassInfo, Modules, RenderMode, Vst3Error, Vst3Instance, Vst3Module,
};

const CONFIG: ActivateConfig = ActivateConfig {
    sample_rate: 48_000.0,
    max_frames: 512,
};

fn main() -> ExitCode {
    let Some(bundle) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: inspect <bundle.vst3>");
        return ExitCode::FAILURE;
    };
    let module = match Modules::default().load(&bundle) {
        Ok(module) => module,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let mut code = ExitCode::SUCCESS;
    for class in module.classes() {
        println!("{} ({})", class.name, class.id);
        println!("  vendor: {}, version: {}", class.vendor, class.version);
        println!("  sub-categories: {}", class.sub_categories.join(", "));
        if let Err(error) = describe(module, &class) {
            println!("  {error}");
            code = ExitCode::FAILURE;
        }
    }
    code
}

fn describe(module: Vst3Module, class: &ClassInfo) -> Result<(), Vst3Error> {
    let mut instance = Vst3Instance::create(module, class.id, RenderMode::Live, Arc::new(|| {}))?;
    for bus in instance.buses() {
        println!(
            "  bus: {:?} {:?} \"{}\", {} channels{}",
            bus.kind,
            bus.direction,
            bus.name,
            bus.channels,
            if bus.main { ", main" } else { "" },
        );
    }
    let params = instance.params();
    println!("  {} parameters", params.len());
    for param in params {
        println!(
            "    {}: {} [{}], default {}",
            param.id, param.name, param.units, param.default
        );
    }
    let activation = instance.activate(CONFIG, &[])?;
    println!(
        "  latency: {} samples, tail: {:?}",
        activation.latency, activation.tail
    );
    Ok(())
}
