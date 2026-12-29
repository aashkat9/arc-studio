//! Copied from `vst3-host` `src/plugin.rs`, `mod vstpreset`, commit 1f47ed1dcbaf38556b4d57719b99b0cf39704ec2.
//!
//! - Header (48 bytes): `VST3`, version 1 as `i32`, the class ID as 32 hex digits, and the
//!   `i64` offset of the chunk list.
//! - Body: `Comp`, the component's state, and optionally `Cont`, the controller's.
//! - Chunk list: `List`, the entry count as `i32`, then per entry a 4-byte ID, the `i64`
//!   offset and the `i64` size.

use crate::stream::MAX_STATE_BYTES;
use crate::{ClassId, Vst3Error};

const MAGIC: &[u8; 4] = b"VST3";
const LIST_MAGIC: &[u8; 4] = b"List";
const COMPONENT_CHUNK: &[u8; 4] = b"Comp";
const CONTROLLER_CHUNK: &[u8; 4] = b"Cont";
const VERSION: i32 = 1;
const CLASS_ID_LEN: usize = 32;
const HEADER_SIZE: usize = 4 + 4 + CLASS_ID_LEN + 8;
const LIST_HEADER_SIZE: usize = 8;
const ENTRY_SIZE: usize = 20;
/// Real presets have a handful of chunks. The cap bounds the overlap check, which is quadratic.
const MAX_CHUNKS: usize = 128;

/// A parsed `.vstpreset` file.
pub(crate) struct Parsed<'a> {
    pub(crate) class: ClassId,
    pub(crate) component: &'a [u8],
    pub(crate) controller: Option<&'a [u8]>,
}

fn error(reason: impl Into<String>) -> Vst3Error {
    Vst3Error::State(reason.into())
}

pub(crate) fn build(
    class: ClassId,
    component: &[u8],
    controller: Option<&[u8]>,
) -> Result<Vec<u8>, Vst3Error> {
    let controller_offset = HEADER_SIZE + component.len();
    let list_offset = controller_offset + controller.map_or(0, <[u8]>::len);
    let entry_count = if controller.is_some() { 2 } else { 1 };
    let size = list_offset + LIST_HEADER_SIZE + entry_count * ENTRY_SIZE;
    if size > MAX_STATE_BYTES {
        return Err(error("the state is larger than 256 MB"));
    }

    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(class.to_string().as_bytes());
    out.extend_from_slice(&(list_offset as i64).to_le_bytes());
    out.extend_from_slice(component);
    out.extend_from_slice(controller.unwrap_or_default());
    out.extend_from_slice(LIST_MAGIC);
    out.extend_from_slice(&(entry_count as i32).to_le_bytes());
    out.extend_from_slice(COMPONENT_CHUNK);
    out.extend_from_slice(&(HEADER_SIZE as i64).to_le_bytes());
    out.extend_from_slice(&(component.len() as i64).to_le_bytes());
    if let Some(controller) = controller {
        out.extend_from_slice(CONTROLLER_CHUNK);
        out.extend_from_slice(&(controller_offset as i64).to_le_bytes());
        out.extend_from_slice(&(controller.len() as i64).to_le_bytes());
    }
    Ok(out)
}

pub(crate) fn parse(bytes: &[u8]) -> Result<Parsed<'_>, Vst3Error> {
    if bytes.len() > MAX_STATE_BYTES {
        return Err(error("the preset is larger than 256 MB"));
    }
    if bytes.len() < HEADER_SIZE {
        return Err(error("the preset is too short for its header"));
    }
    if &bytes[0..4] != MAGIC {
        return Err(error("this is not a preset file"));
    }
    let version = read_i32(&bytes[4..8]);
    if version != VERSION {
        return Err(error(format!("unsupported preset version {version}")));
    }
    let class = std::str::from_utf8(&bytes[8..8 + CLASS_ID_LEN])
        .ok()
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| error("the preset's class id is not 32 hex digits"))?;
    let list_offset = usize::try_from(read_i64(&bytes[8 + CLASS_ID_LEN..HEADER_SIZE]))
        .ok()
        .filter(|offset| (HEADER_SIZE..=bytes.len()).contains(offset))
        .ok_or_else(|| error("the preset's chunk list is outside the file"))?;
    let list = &bytes[list_offset..];
    if list.len() < LIST_HEADER_SIZE || &list[0..4] != LIST_MAGIC {
        return Err(error("the preset's chunk list is missing"));
    }
    let count = usize::try_from(read_i32(&list[4..8]))
        .map_err(|_| error("the preset has a negative chunk count"))?;
    if count > MAX_CHUNKS {
        return Err(error("the preset has too many chunks"));
    }
    let list_size = count
        .checked_mul(ENTRY_SIZE)
        .and_then(|size| size.checked_add(LIST_HEADER_SIZE));
    if list_size.is_none_or(|size| list.len() < size) {
        return Err(error("the preset's chunk list is cut off"));
    }

    let mut component = None;
    let mut controller = None;
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let (entries, _) = list[LIST_HEADER_SIZE..].as_chunks::<ENTRY_SIZE>();
    for entry in entries.iter().take(count) {
        let start = usize::try_from(read_i64(&entry[4..12])).ok();
        let size = usize::try_from(read_i64(&entry[12..20])).ok();
        let range = start.zip(size).and_then(|(start, size)| {
            let end = start.checked_add(size)?;
            (start >= HEADER_SIZE && end <= list_offset).then_some((start, end))
        });
        let Some((start, end)) = range else {
            return Err(error("a chunk of the preset is outside its body"));
        };
        if ranges
            .iter()
            .any(|&(other_start, other_end)| start < other_end && other_start < end)
        {
            return Err(error("chunks of the preset overlap"));
        }
        ranges.push((start, end));

        let slot = match &entry[0..4] {
            id if id == COMPONENT_CHUNK => &mut component,
            id if id == CONTROLLER_CHUNK => &mut controller,
            _ => continue,
        };
        if slot.replace(&bytes[start..end]).is_some() {
            return Err(error("the preset has a chunk twice"));
        }
    }
    Ok(Parsed {
        class,
        component: component.ok_or_else(|| error("the preset has no component state"))?,
        controller,
    })
}

fn read_i32(bytes: &[u8]) -> i32 {
    i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn read_i64(bytes: &[u8]) -> i64 {
    i64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "0123456789ABCDEF0123456789ABCDEF";

    fn class() -> ClassId {
        TEXT.parse().unwrap()
    }

    #[test]
    fn build_parse_round_trip() {
        let state = b"opaque plugin state \x00\x01\x02\xff bytes";
        let bytes = build(class(), state, Some(b"controller-only state")).unwrap();

        assert_eq!(&bytes[0..4], b"VST3");
        assert_eq!(read_i32(&bytes[4..8]), 1);
        assert_eq!(&bytes[8..40], TEXT.as_bytes());
        let parsed = parse(&bytes).unwrap();
        assert_eq!(parsed.class, class());
        assert_eq!(parsed.component, state);
        assert_eq!(parsed.controller, Some(&b"controller-only state"[..]));
    }

    #[test]
    fn round_trip_empty_state() {
        let bytes = build(class(), &[], None).unwrap();

        let parsed = parse(&bytes).unwrap();

        assert!(parsed.component.is_empty());
        assert!(parsed.controller.is_none());
    }

    #[test]
    fn round_trip_empty_controller_state() {
        let bytes = build(class(), b"component", Some(&[])).unwrap();

        assert_eq!(parse(&bytes).unwrap().controller, Some(&[][..]));
    }

    #[test]
    fn parse_rejects_bad_magic() {
        let mut bytes = build(class(), b"x", None).unwrap();
        bytes[0] = b'X';

        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn parse_rejects_truncated_header() {
        assert!(parse(b"VST3").is_err());
    }

    #[test]
    fn parse_rejects_out_of_bounds_list_offset() {
        let mut bytes = build(class(), b"hello", None).unwrap();
        let bad = (bytes.len() as i64 + 100).to_le_bytes();
        bytes[40..48].copy_from_slice(&bad);

        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn every_cut_of_a_preset_is_an_error() {
        let bytes = build(class(), b"component", Some(b"controller")).unwrap();

        for length in 0..bytes.len() {
            assert!(parse(&bytes[..length]).is_err(), "cut to {length}");
        }
    }

    #[test]
    fn parser_accepts_unknown_chunk_and_controller_before_component() {
        let (comp, cont, unknown) = (&b"component"[..], &b"controller"[..], &b"metadata"[..]);
        let list_offset = HEADER_SIZE + comp.len() + cont.len() + unknown.len();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"VST3");
        bytes.extend_from_slice(&1_i32.to_le_bytes());
        bytes.extend_from_slice(TEXT.as_bytes());
        bytes.extend_from_slice(&(list_offset as i64).to_le_bytes());
        bytes.extend_from_slice(comp);
        bytes.extend_from_slice(cont);
        bytes.extend_from_slice(unknown);
        bytes.extend_from_slice(b"List");
        bytes.extend_from_slice(&3_i32.to_le_bytes());
        for (id, offset, state) in [
            (b"Cont", 48 + comp.len(), cont),
            (b"Info", 48 + comp.len() + cont.len(), unknown),
            (b"Comp", 48, comp),
        ] {
            bytes.extend_from_slice(id);
            bytes.extend_from_slice(&(offset as i64).to_le_bytes());
            bytes.extend_from_slice(&(state.len() as i64).to_le_bytes());
        }

        let parsed = parse(&bytes).unwrap();

        assert_eq!(parsed.component, comp);
        assert_eq!(parsed.controller, Some(cont));
    }

    #[test]
    fn parser_rejects_duplicate_or_overlapping_chunks() {
        let valid = build(class(), b"component", Some(b"controller")).unwrap();
        let list_offset = read_i64(&valid[40..48]) as usize;

        let mut duplicate = valid.clone();
        duplicate[list_offset + 28..list_offset + 32].copy_from_slice(b"Comp");
        assert!(parse(&duplicate).is_err());

        let mut overlap = valid;
        let comp_offset = read_i64(&overlap[list_offset + 12..list_offset + 20]);
        overlap[list_offset + 32..list_offset + 40]
            .copy_from_slice(&(comp_offset + 1).to_le_bytes());
        assert!(parse(&overlap).is_err());
    }

    /// A preset with an empty component and `count - 1` empty chunks of an unknown kind.
    fn preset_with_chunks(count: usize) -> Vec<u8> {
        let mut bytes = build(class(), &[], None).unwrap();
        bytes[HEADER_SIZE + 4..HEADER_SIZE + 8].copy_from_slice(&(count as i32).to_le_bytes());
        for _ in 1..count {
            bytes.extend_from_slice(b"Junk");
            bytes.extend_from_slice(&(HEADER_SIZE as i64).to_le_bytes());
            bytes.extend_from_slice(&0_i64.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn parse_limits_the_chunk_count() {
        assert!(parse(&preset_with_chunks(MAX_CHUNKS)).is_ok());
        assert!(parse(&preset_with_chunks(MAX_CHUNKS + 1)).is_err());
    }

    #[test]
    fn parse_rejects_chunks_outside_the_body() {
        let valid = build(class(), b"component", None).unwrap();
        let list_offset = read_i64(&valid[40..48]) as usize;
        let offset_at = list_offset + 12..list_offset + 20;

        let mut in_header = valid.clone();
        in_header[offset_at.clone()].copy_from_slice(&(HEADER_SIZE as i64 - 1).to_le_bytes());
        assert!(parse(&in_header).is_err());

        let mut past_body = valid;
        past_body[offset_at].copy_from_slice(&(HEADER_SIZE as i64 + 1).to_le_bytes());
        assert!(parse(&past_body).is_err());
    }
}
