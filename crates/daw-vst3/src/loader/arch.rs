//! Copied from `vst3-host` `src/internal/module_loader/mod.rs`, commit 1f47ed1dcbaf38556b4d57719b99b0cf39704ec2.
// Each system uses only its own half.
#![allow(dead_code)]

/// The architecture this host binary was built for.
#[cfg(target_arch = "aarch64")]
pub(crate) const HOST_ARCH: &str = "arm64";
#[cfg(target_arch = "x86_64")]
pub(crate) const HOST_ARCH: &str = "x86_64";
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
pub(crate) const HOST_ARCH: &str = "unknown";

// PE COFF machine values (always little-endian in the file).
pub(crate) const PE_MACHINE_I386: u16 = 0x014c;
pub(crate) const PE_MACHINE_AMD64: u16 = 0x8664;
pub(crate) const PE_MACHINE_ARM64: u16 = 0xaa64;

// ELF e_machine values.
pub(crate) const ELF_MACHINE_386: u16 = 3;
pub(crate) const ELF_MACHINE_X86_64: u16 = 62;
pub(crate) const ELF_MACHINE_AARCH64: u16 = 183;

/// Parse the COFF machine field of a PE image (a Windows `.dll`/`.vst3` binary).
///
/// Layout: `MZ` at 0, `e_lfanew` (u32 LE) at 0x3C, `PE\0\0` at `e_lfanew`, machine (u16 LE)
/// at `e_lfanew + 4`. Returns `None` if the magic is wrong or the data is truncated.
pub(crate) fn detect_pe_machine(data: &[u8]) -> Option<u16> {
    if data.len() < 0x40 || data[0] != b'M' || data[1] != b'Z' {
        return None;
    }
    let e_lfanew = u32::from_le_bytes([data[0x3C], data[0x3D], data[0x3E], data[0x3F]]) as usize;
    let machine_off = e_lfanew.checked_add(4)?;
    if machine_off.checked_add(2)? > data.len() {
        return None;
    }
    if &data[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return None;
    }
    Some(u16::from_le_bytes([
        data[machine_off],
        data[machine_off + 1],
    ]))
}

/// Parse the `e_machine` field of an ELF image (a Linux `.so` binary).
///
/// Honors `EI_DATA` (offset 5: 1 = little-endian, 2 = big-endian) when reading the u16 at
/// offset 18. Returns `None` on bad magic or truncation.
pub(crate) fn detect_elf_machine(data: &[u8]) -> Option<u16> {
    if data.len() < 20 || &data[0..4] != b"\x7fELF" {
        return None;
    }
    let bytes = [data[18], data[19]];
    Some(if data[5] == 2 {
        u16::from_be_bytes(bytes)
    } else {
        u16::from_le_bytes(bytes)
    })
}

/// Human name for a PE machine value, or `None` if we don't map it.
pub(crate) fn pe_machine_name(machine: u16) -> Option<&'static str> {
    match machine {
        PE_MACHINE_AMD64 => Some("x86_64"),
        PE_MACHINE_ARM64 => Some("arm64"),
        PE_MACHINE_I386 => Some("x86"),
        _ => None,
    }
}

/// Human name for an ELF machine value, or `None` if we don't map it.
pub(crate) fn elf_machine_name(machine: u16) -> Option<&'static str> {
    match machine {
        ELF_MACHINE_X86_64 => Some("x86_64"),
        ELF_MACHINE_AARCH64 => Some("arm64"),
        ELF_MACHINE_386 => Some("x86"),
        _ => None,
    }
}

/// If `binary_arch` is known and differs from the host, an actionable sentence; else `None`.
///
/// Returns `None` when the host arch is unknown (an exotic target we don't map) — we can't
/// reliably claim a mismatch or suggest a "universal/unknown" build.
pub(crate) fn mismatch_detail(kind: &str, binary_arch: Option<&str>) -> Option<String> {
    if HOST_ARCH == "unknown" {
        return None;
    }
    match binary_arch {
        Some(arch) if arch != HOST_ARCH => Some(format!(
            "Failed to load {kind}: plugin is {arch}-only but this host is {HOST_ARCH}. \
             Use a universal/{HOST_ARCH} build of the plugin."
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal PE: MZ, e_lfanew=0x80, PE\0\0 header, machine at +4.
    fn pe_fixture(machine: u16) -> Vec<u8> {
        let mut data = vec![0u8; 0x88];
        data[0] = b'M';
        data[1] = b'Z';
        data[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        data[0x80..0x84].copy_from_slice(b"PE\0\0");
        data[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        data
    }

    /// Minimal ELF: magic, EI_DATA endianness at 5, e_machine at 18.
    fn elf_fixture(machine: u16, big_endian: bool) -> Vec<u8> {
        let mut data = vec![0u8; 20];
        data[0..4].copy_from_slice(b"\x7fELF");
        data[5] = if big_endian { 2 } else { 1 };
        let m = if big_endian {
            machine.to_be_bytes()
        } else {
            machine.to_le_bytes()
        };
        data[18..20].copy_from_slice(&m);
        data
    }

    #[test]
    fn pe_machine_detected() {
        assert_eq!(
            detect_pe_machine(&pe_fixture(PE_MACHINE_AMD64)),
            Some(PE_MACHINE_AMD64)
        );
        assert_eq!(
            detect_pe_machine(&pe_fixture(PE_MACHINE_ARM64)),
            Some(PE_MACHINE_ARM64)
        );
        assert_eq!(pe_machine_name(PE_MACHINE_AMD64), Some("x86_64"));
        assert_eq!(pe_machine_name(PE_MACHINE_ARM64), Some("arm64"));
    }

    #[test]
    fn pe_rejects_garbage_and_truncation() {
        assert_eq!(detect_pe_machine(&[0u8; 4]), None);
        assert_eq!(
            detect_pe_machine(b"not a pe file at all..............."),
            None
        );
        let mut short = pe_fixture(PE_MACHINE_AMD64);
        short.truncate(0x82); // cut off the machine field
        assert_eq!(detect_pe_machine(&short), None);
    }

    #[test]
    fn elf_machine_detected_both_endians() {
        assert_eq!(
            detect_elf_machine(&elf_fixture(ELF_MACHINE_X86_64, false)),
            Some(ELF_MACHINE_X86_64)
        );
        assert_eq!(
            detect_elf_machine(&elf_fixture(ELF_MACHINE_AARCH64, false)),
            Some(ELF_MACHINE_AARCH64)
        );
        // Big-endian EI_DATA must be honored.
        assert_eq!(
            detect_elf_machine(&elf_fixture(ELF_MACHINE_AARCH64, true)),
            Some(ELF_MACHINE_AARCH64)
        );
        assert_eq!(elf_machine_name(ELF_MACHINE_X86_64), Some("x86_64"));
        assert_eq!(elf_machine_name(ELF_MACHINE_AARCH64), Some("arm64"));
    }

    #[test]
    fn elf_rejects_garbage() {
        assert_eq!(detect_elf_machine(&[0u8; 8]), None);
        assert_eq!(detect_elf_machine(b"\x7fELF"), None); // too short
    }

    #[test]
    fn mismatch_detail_is_actionable() {
        // A binary whose arch differs from the host yields a message naming both.
        let other = if HOST_ARCH == "arm64" {
            "x86_64"
        } else {
            "arm64"
        };
        let msg = mismatch_detail("DLL", Some(other)).expect("mismatch should produce a detail");
        assert!(msg.contains(other), "names the binary arch: {msg}");
        assert!(msg.contains(HOST_ARCH), "names the host arch: {msg}");
        // Matching arch (or unknown) yields nothing.
        assert_eq!(mismatch_detail("DLL", Some(HOST_ARCH)), None);
        assert_eq!(mismatch_detail("DLL", None), None);
    }
}
