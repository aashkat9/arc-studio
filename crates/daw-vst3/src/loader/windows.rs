//! Copied from `vst3-host` `src/internal/module_loader/windows.rs`, commit 1f47ed1dcbaf38556b4d57719b99b0cf39704ec2.
#![allow(unsafe_code)]

use std::mem::ManuallyDrop;
use std::path::Path;

use libloading::os::windows::Library;
use vst3::Steinberg::IPluginFactory;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use super::arch;

type InitDll = unsafe extern "C" fn() -> bool;
type GetPluginFactory = unsafe extern "C" fn() -> *mut IPluginFactory;

/// Says when the library's PE header names another processor.
fn arch_mismatch_detail(binary: &Path) -> Option<String> {
    let data = std::fs::read(binary).ok()?;
    let machine = arch::detect_pe_machine(&data)?;
    // An x64 process on Arm64 Windows loads Arm64X binaries, whose header says ARM64, so there
    // the header can't show a mismatch.
    if machine == arch::PE_MACHINE_ARM64 && runs_on_arm64_windows() {
        return None;
    }
    arch::mismatch_detail("DLL", arch::pe_machine_name(machine))
}

/// Whether this process runs on Arm64 Windows, where an x64 process is emulated and can load
/// Arm64EC and Arm64X binaries as well as x64 ones.
///
/// `IsWow64Process2` is looked up at run time: Windows before 10 1709 lacks it, and also
/// predates x64 emulation on Arm64, so its absence means "no".
pub(super) fn runs_on_arm64_windows() -> bool {
    type IsWow64Process2 =
        unsafe extern "system" fn(*mut std::ffi::c_void, *mut u16, *mut u16) -> i32;
    let Ok(kernel32) = Library::open_already_loaded("kernel32.dll") else {
        return false;
    };
    // SAFETY: the signature matches the documented `IsWow64Process2`, and `kernel32` is held
    // for the duration of the call.
    unsafe {
        let Ok(is_wow64_process2) = kernel32.get::<IsWow64Process2>(b"IsWow64Process2\0") else {
            return false;
        };
        let (mut process_machine, mut native_machine) = (0, 0);
        is_wow64_process2(
            GetCurrentProcess(),
            &mut process_machine,
            &mut native_machine,
        ) != 0
            && native_machine == arch::PE_MACHINE_ARM64
    }
}

/// The order of the standard: `LoadLibrary`, the optional `InitDll`, `GetPluginFactory`.
pub(super) fn factory(binary: &Path) -> Result<*mut IPluginFactory, String> {
    // SAFETY: opening a library runs its initialisers. Loading a plugin the user chose is what a
    // host does; a fault there cannot be guarded against in this process.
    let library = unsafe { Library::new(binary) }.map_err(|error| {
        arch_mismatch_detail(binary).unwrap_or_else(|| format!("failed to load: {error}"))
    })?;
    // Never unloaded, whatever happens next.
    let library = ManuallyDrop::new(library);

    // SAFETY: both types are the signatures the VST3 standard gives these symbols.
    unsafe {
        if let Ok(init) = library.get::<InitDll>(b"InitDll")
            && !init()
        {
            return Err("InitDll returned false".to_owned());
        }
        let get_factory = library
            .get::<GetPluginFactory>(b"GetPluginFactory")
            .map_err(|error| format!("failed to find GetPluginFactory: {error}"))?;
        Ok(get_factory())
    }
}
