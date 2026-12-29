//! Copied from `vst3-host` `src/internal/utils.rs`, commit 1f47ed1dcbaf38556b4d57719b99b0cf39704ec2.

use std::ffi::c_char;
use std::fmt;
use std::str::FromStr;

use vst3::Steinberg::TUID;

/// The ID of a plugin class. Its text is the same on every system.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClassId(TUID);

/// The text is not 32 hex digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a class id is 32 hex digits")]
pub struct ParseClassIdError;

impl ClassId {
    pub(crate) fn from_tuid(tuid: &TUID) -> Self {
        Self(*tuid)
    }

    pub(crate) fn tuid(&self) -> TUID {
        self.0
    }
}

impl fmt::Display for ClassId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&format_class_uid(&self.0))
    }
}

impl fmt::Debug for ClassId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClassId({self})")
    }
}

impl FromStr for ClassId {
    type Err = ParseClassIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        parse_class_uid(text).map(Self).ok_or(ParseClassIdError)
    }
}

/// Format a raw VST3 `TUID` as the canonical 32-character FUID text used in preset files.
///
/// VST3 uses COM-compatible GUID byte order for the first three GUID fields on Windows. The
/// textual representation is platform-independent, so those fields must be put back into
/// network/display order before hex encoding.
pub fn format_class_uid(cid: &[c_char; 16]) -> String {
    format_class_uid_for_platform(cid, cfg!(target_os = "windows"))
}

#[allow(clippy::unnecessary_cast)]
fn format_class_uid_for_platform(cid: &[c_char; 16], com_compatible: bool) -> String {
    const COM_TO_CANONICAL: [usize; 16] = [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15];
    let order = if com_compatible {
        &COM_TO_CANONICAL
    } else {
        &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]
    };
    order
        .iter()
        .map(|&index| format!("{:02X}", cid[index] as u8))
        .collect()
}

/// Parse canonical 32-character FUID text into the platform-native `TUID` byte layout.
///
/// The public API deliberately accepts only the canonical, separator-free spelling. On
/// Windows the first three GUID fields are converted to COM-compatible little-endian order
/// before being passed to a VST3 interface.
fn parse_class_uid(uid: &str) -> Option<TUID> {
    parse_class_uid_for_platform(uid, cfg!(target_os = "windows"))
}

fn parse_class_uid_for_platform(uid: &str, com_compatible: bool) -> Option<TUID> {
    if !is_class_uid(uid) {
        return None;
    }

    let mut canonical = [0_u8; 16];
    for (index, slot) in canonical.iter_mut().enumerate() {
        let offset = index * 2;
        *slot = u8::from_str_radix(&uid[offset..offset + 2], 16).ok()?;
    }

    const COM_TO_CANONICAL: [usize; 16] = [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15];
    let order = if com_compatible {
        &COM_TO_CANONICAL
    } else {
        &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]
    };
    let mut native = [0 as c_char; 16];
    for (native_index, &canonical_index) in order.iter().enumerate() {
        native[native_index] = canonical[canonical_index] as c_char;
    }
    Some(native)
}

fn is_class_uid(uid: &str) -> bool {
    uid.len() == 32 && uid.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_class_id_survives_text_and_back() {
        let text = "123456789ABCDEF01122334455667788";
        let id: ClassId = text.parse().unwrap();
        assert_eq!(id.to_string(), text);
        assert_eq!(ClassId::from_tuid(&id.tuid()), id);
        assert!("1234".parse::<ClassId>().is_err());
    }

    #[test]
    fn class_uid_format_is_canonical_on_com_platforms() {
        let raw = [
            0x78u8 as c_char,
            0x56u8 as c_char,
            0x34u8 as c_char,
            0x12u8 as c_char,
            0xBCu8 as c_char,
            0x9Au8 as c_char,
            0xF0u8 as c_char,
            0xDEu8 as c_char,
            0x11u8 as c_char,
            0x22u8 as c_char,
            0x33u8 as c_char,
            0x44u8 as c_char,
            0x55u8 as c_char,
            0x66u8 as c_char,
            0x77u8 as c_char,
            0x88u8 as c_char,
        ];
        assert_eq!(
            format_class_uid_for_platform(&raw, true),
            "123456789ABCDEF01122334455667788"
        );
        assert_eq!(
            format_class_uid_for_platform(&raw, false),
            "78563412BC9AF0DE1122334455667788"
        );
    }

    #[test]
    fn class_uid_parser_is_strict_and_uses_native_com_order() {
        let canonical = "123456789ABCDEF01122334455667788";
        let plain = parse_class_uid_for_platform(canonical, false).unwrap();
        let com = parse_class_uid_for_platform(canonical, true).unwrap();
        #[allow(clippy::unnecessary_cast)]
        let bytes = |uid: TUID| uid.map(|byte| byte as u8);

        assert_eq!(
            bytes(plain),
            [
                0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF0, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66,
                0x77, 0x88,
            ]
        );
        assert_eq!(
            bytes(com),
            [
                0x78, 0x56, 0x34, 0x12, 0xBC, 0x9A, 0xF0, 0xDE, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66,
                0x77, 0x88,
            ]
        );

        assert!(parse_class_uid_for_platform("", false).is_none());
        assert!(parse_class_uid_for_platform("1234", false).is_none());
        assert!(
            parse_class_uid_for_platform("12345678-9ABC-DEF0-1122-334455667788", false).is_none()
        );
        assert!(parse_class_uid_for_platform("123456789ABCDEF0112233445566778G", false).is_none());
        assert!(
            parse_class_uid_for_platform("123456789ABCDEF0112233445566778800", false).is_none()
        );
    }
}
