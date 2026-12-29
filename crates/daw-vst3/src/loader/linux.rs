//! Copied from `vst3-host` `src/internal/module_loader/linux.rs`, commit 1f47ed1dcbaf38556b4d57719b99b0cf39704ec2.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::path::Path;

use libloading::os::unix::Library;
use vst3::Steinberg::IPluginFactory;

use super::arch;

/// `bool ModuleEntry (void* sharedLibraryHandle)`
type ModuleEntry = unsafe extern "C" fn(*mut c_void) -> bool;
type ModuleExit = unsafe extern "C" fn() -> bool;
type GetPluginFactory = unsafe extern "C" fn() -> *mut IPluginFactory;

/// Says when the library's ELF header names another processor.
fn arch_mismatch_detail(binary: &Path) -> Option<String> {
    let data = std::fs::read(binary).ok()?;
    let name = arch::elf_machine_name(arch::detect_elf_machine(&data)?);
    arch::mismatch_detail("shared object", name)
}

/// The order of the standard: `dlopen`, `ModuleEntry`, `GetPluginFactory`. `ModuleExit` must
/// exist, but it is never called, because the library stays loaded.
///
/// Also says whether a bridge to a Windows plugin made the library.
pub(super) fn factory(binary: &Path) -> Result<(*mut IPluginFactory, bool), String> {
    // SAFETY: opening a library runs its initialisers. Loading a plugin the user chose is what a
    // host does; a fault there cannot be guarded against in this process.
    let library = unsafe { Library::new(binary) }.map_err(|error| {
        arch_mismatch_detail(binary).unwrap_or_else(|| format!("failed to load: {error}"))
    })?;
    // `ModuleEntry` receives the `dlopen` handle, which only the raw form hands out.
    let handle = library.into_raw();
    // SAFETY: `handle` is the one just taken from this library. `ManuallyDrop` leaks it, so no
    // later failure can unload code the plugin may already have started.
    let library = ManuallyDrop::new(unsafe { Library::from_raw(handle) });

    // SAFETY: the three types are the signatures the VST3 standard gives these symbols.
    unsafe {
        let entry = library
            .get::<ModuleEntry>(b"ModuleEntry")
            .map_err(|_| "it does not export the required 'ModuleEntry' function")?;
        library
            .get::<ModuleExit>(b"ModuleExit")
            .map_err(|_| "it does not export the required 'ModuleExit' function")?;
        if !entry(handle) {
            return Err("ModuleEntry returned false".to_owned());
        }
        let get_factory = library
            .get::<GetPluginFactory>(b"GetPluginFactory")
            .map_err(|error| format!("failed to find GetPluginFactory: {error}"))?;
        // The version functions of vstbridge and yabridge. Only looked up, never called.
        let bridged = [&b"vstbridge_version"[..], b"yabridge_version"]
            .iter()
            .any(|name| library.get::<unsafe extern "C" fn()>(name).is_ok());
        Ok((get_factory(), bridged))
    }
}
