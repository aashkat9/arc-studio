//! `arc library …`: the sounds that ship with the app. It needs no project.

use std::io::Write;

use anyhow::{Result, bail};
use daw_core::{library_dir, library_search_dirs, scan_library};

use crate::commands::LibraryCommands;
use crate::print_to_stdout;

pub fn run(command: &LibraryCommands) -> Result<()> {
    match command {
        LibraryCommands::List { json } => list(*json),
    }
}

fn list(json: bool) -> Result<()> {
    let Some(dir) = library_dir() else {
        let looked: Vec<String> = library_search_dirs()
            .iter()
            .map(|dir| dir.display().to_string())
            .collect();
        bail!("no sound library found, looked in: {}", looked.join(", "));
    };
    let library = scan_library(&dir);
    print_to_stdout(|out| {
        if json {
            serde_json::to_writer_pretty(&mut *out, &library)?;
            return writeln!(out);
        }
        for kit in &library.kits {
            for category in &kit.categories {
                for sound in &category.sounds {
                    writeln!(
                        out,
                        "{}\t{}\t{}\t{}",
                        kit.name,
                        category.name,
                        sound.name,
                        sound.path.display()
                    )?;
                }
            }
        }
        Ok(())
    })
}
