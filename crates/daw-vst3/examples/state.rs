//! Changes eight parameters of a VST3 plugin, saves its state as a `.vstpreset`, loads that into
//! a second instance and compares every parameter:
//! `cargo run -p daw-vst3 --release --example state -- <bundle> <out.vstpreset>`.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use daw_vst3::{
    ActivateConfig, BusDirection, BusKind, ClassId, Modules, ParamInfo, RenderMode, StateSource,
    Transport, Vst3Instance, Vst3Module,
};

const CONFIG: ActivateConfig = ActivateConfig {
    sample_rate: 48_000.0,
    max_frames: 512,
};
const CHANGED: usize = 8;
const TOLERANCE: f64 = 0.000_001;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let (Some(bundle), Some(out)) = (args.next(), args.next()) else {
        eprintln!("usage: state <bundle.vst3> <out.vstpreset>");
        return ExitCode::FAILURE;
    };
    match check(&bundle, &out) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(differences) => {
            eprintln!("{differences} parameters differ after loading");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn create(module: Vst3Module, class: ClassId) -> Result<Vst3Instance, Box<dyn Error>> {
    Ok(Vst3Instance::create(
        module,
        class,
        RenderMode::Offline,
        Arc::new(|| {}),
    )?)
}

/// The first class with a note input, or else the first class.
fn pick(module: Vst3Module) -> Result<ClassId, Box<dyn Error>> {
    let classes = module.classes();
    for class in &classes {
        let plays_notes = create(module, class.id)?
            .buses()
            .iter()
            .any(|bus| bus.kind == BusKind::Event && bus.direction == BusDirection::Input);
        if plays_notes {
            println!("instrument: {}", class.name);
            return Ok(class.id);
        }
    }
    let class = classes.first().ok_or("the bundle holds no plugin")?;
    println!("effect: {}", class.name);
    Ok(class.id)
}

/// A value away from the default, on a step if the parameter has steps.
fn new_value(param: &ParamInfo) -> f64 {
    let value = if param.default > 0.5 { 0.25 } else { 0.75 };
    if param.step_count == 0 {
        return value;
    }
    let steps = f64::from(param.step_count);
    (value * steps).round() / steps
}

/// Returns how many parameters differ.
fn check(bundle: &Path, out: &Path) -> Result<usize, Box<dyn Error>> {
    let module = Modules::default().load(bundle)?;
    let class = pick(module)?;

    let mut first = create(module, class)?;
    let params = first.params();
    let mut processor = first.activate(CONFIG, &[])?.processor;
    for param in params
        .iter()
        .filter(|param| param.automatable && !param.read_only && !param.bypass)
        .take(CHANGED)
    {
        let value = new_value(param);
        processor.set_param(0, param.id, value);
        println!("set {} to {value}", param.name);
    }
    // As in the application, audio runs on a thread other than the plugin's own.
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let (mut left, mut right) = ([0.0; 512], [0.0; 512]);
                processor.process(
                    &Transport::default(),
                    &mut left,
                    &mut right,
                    std::iter::empty(),
                )
            })
            .join()
    })
    .map_err(|_| "the audio thread panicked")??;
    first.update();
    let saved = first.param_values();
    let state = first.save_state()?.ok_or("the plugin has no state")?;
    std::fs::write(out, &state)?;
    println!(
        "{} parameters, {} bytes of preset",
        saved.len(),
        state.len()
    );

    let mut second = create(module, class)?;
    second.load_state(&state, StateSource::Preset)?;
    second.update();
    let loaded = second.param_values();

    let mut differences = 0;
    for (id, before) in saved {
        let after = loaded
            .iter()
            .find(|(other, _)| *other == id)
            .map(|(_, value)| *value);
        if after.is_some_and(|after| (after - before).abs() <= TOLERANCE) {
            continue;
        }
        let param = params.iter().find(|param| param.id == id);
        let name = param.map_or("?", |param| param.name.as_str());
        // A meter and the like are the plugin's to set.
        if param.is_some_and(|param| param.read_only) {
            println!("read-only {name}: {before} then {after:?}");
        } else {
            println!("differs {name}: {before} then {after:?}");
            differences += 1;
        }
    }
    drop(processor);
    Ok(differences)
}
