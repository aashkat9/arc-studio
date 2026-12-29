//! Copied from `vst3-host` `src/internal/com_implementations.rs`, `MemoryStream`, commit 1f47ed1dcbaf38556b4d57719b99b0cf39704ec2.
//!
//! The stream a plugin's state is written to and read from. Main thread only.
#![allow(unsafe_code, non_snake_case)]

use std::ffi::c_void;

use vst3::Steinberg::Vst::{
    IAttributeList, IAttributeListTrait, IStreamAttributes, IStreamAttributesTrait, String128,
};
use vst3::Steinberg::{
    IBStream, IBStreamTrait, int32, int64, kInvalidArgument, kOutOfMemory, kResultFalse, kResultOk,
    tresult,
};
use vst3::{Class, ComWrapper};

use crate::main_thread::MainThreadCell;
use crate::messages::HostAttributeList;

pub(crate) const MAX_STATE_BYTES: usize = 256 * 1024 * 1024;

/// The seek modes, fixed by the standard. 0 is "from the start".
const SEEK_CURRENT: int32 = 1;
const SEEK_END: int32 = 2;

struct Buffer {
    data: Vec<u8>,
    position: usize,
}

pub(crate) struct MemoryStream {
    buffer: MainThreadCell<Buffer>,
    attributes: ComWrapper<HostAttributeList>,
}

impl MemoryStream {
    /// A stream over `data` that tells the plugin its state is of the kind `state_type`.
    pub(crate) fn new(data: Vec<u8>, state_type: &str) -> Self {
        let attributes = ComWrapper::new(HostAttributeList::new());
        let text: Vec<u16> = state_type.encode_utf16().chain([0]).collect();
        if let Some(list) = attributes.as_com_ref::<IAttributeList>() {
            // SAFETY: the list is live, and both strings end in 0.
            unsafe { list.setString(c"StateType".as_ptr(), text.as_ptr()) };
        }
        Self {
            buffer: MainThreadCell::new(Buffer { data, position: 0 }),
            attributes,
        }
    }

    /// Everything written to the stream.
    pub(crate) fn take(&self) -> Vec<u8> {
        self.buffer
            .with(|buffer| std::mem::take(&mut buffer.data))
            .unwrap_or_default()
    }
}

impl Class for MemoryStream {
    type Interfaces = (IBStream, IStreamAttributes);
}

impl IBStreamTrait for MemoryStream {
    unsafe fn read(&self, to: *mut c_void, count: int32, read: *mut int32) -> tresult {
        let Ok(count) = usize::try_from(count) else {
            return kResultFalse;
        };
        if to.is_null() {
            return kResultFalse;
        }
        let copied = self.buffer.with(|buffer| {
            let start = buffer.position.min(buffer.data.len());
            let from = &buffer.data[start..];
            let length = from.len().min(count);
            // SAFETY: the plugin gives room for `count` bytes, and `length` is no more.
            unsafe { from.as_ptr().copy_to(to.cast::<u8>(), length) };
            buffer.position = start + length;
            length
        });
        let Some(copied) = copied else {
            return kResultFalse;
        };
        if !read.is_null() {
            // SAFETY: not null, and the plugin gives room for one count.
            unsafe { read.write(copied as int32) };
        }
        kResultOk
    }

    unsafe fn write(&self, from: *mut c_void, count: int32, written: *mut int32) -> tresult {
        let Ok(count) = usize::try_from(count) else {
            return kResultFalse;
        };
        if from.is_null() {
            return kResultFalse;
        }
        let fits = self.buffer.with(|buffer| {
            let end = buffer.position.checked_add(count)?;
            if end > MAX_STATE_BYTES {
                return None;
            }
            if end > buffer.data.len() {
                buffer.data.resize(end, 0);
            }
            // SAFETY: the plugin gives `count` bytes.
            let from = unsafe { std::slice::from_raw_parts(from.cast::<u8>(), count) };
            buffer.data[buffer.position..end].copy_from_slice(from);
            buffer.position = end;
            Some(())
        });
        let (result, stored) = match fits {
            Some(Some(())) => (kResultOk, count),
            Some(None) => (kOutOfMemory, 0),
            None => (kResultFalse, 0),
        };
        if !written.is_null() {
            // SAFETY: not null, and the plugin gives room for one count.
            unsafe { written.write(stored as int32) };
        }
        result
    }

    unsafe fn seek(&self, offset: int64, mode: int32, result: *mut int64) -> tresult {
        let moved = self.buffer.with(|buffer| {
            let base = match mode {
                SEEK_CURRENT => buffer.position,
                SEEK_END => buffer.data.len(),
                _ => 0,
            };
            // A position before the start is the start.
            let position = (base as i64).checked_add(offset)?.max(0);
            if position > MAX_STATE_BYTES as i64 {
                return None;
            }
            buffer.position = position as usize;
            Some(position)
        });
        match moved {
            Some(Some(position)) => {
                if !result.is_null() {
                    // SAFETY: not null, and the plugin gives room for one position.
                    unsafe { result.write(position) };
                }
                kResultOk
            }
            Some(None) => kInvalidArgument,
            None => kResultFalse,
        }
    }

    unsafe fn tell(&self, position: *mut int64) -> tresult {
        if position.is_null() {
            return kResultFalse;
        }
        let Some(at) = self.buffer.with(|buffer| buffer.position) else {
            return kResultFalse;
        };
        // SAFETY: not null, and the plugin gives room for one position.
        unsafe { position.write(at as int64) };
        kResultOk
    }
}

impl IStreamAttributesTrait for MemoryStream {
    unsafe fn getFileName(&self, name: *mut String128) -> tresult {
        // SAFETY: the plugin gives a `String128` or null.
        let Some(name) = (unsafe { name.as_mut() }) else {
            return kInvalidArgument;
        };
        // The host keeps no file of its own.
        name.fill(0);
        kResultFalse
    }

    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.attributes
            .as_com_ref::<IAttributeList>()
            .map_or(std::ptr::null_mut(), |list| list.as_ptr())
    }
}

#[cfg(test)]
mod tests {
    use vst3::ComPtr;

    use super::*;

    fn stream(data: &[u8]) -> (ComPtr<IBStream>, ComWrapper<MemoryStream>) {
        let stream = ComWrapper::new(MemoryStream::new(data.to_vec(), "Project"));
        (stream.to_com_ptr().unwrap(), stream)
    }

    fn write(stream: &ComPtr<IBStream>, bytes: &[u8]) -> tresult {
        let mut written = 0;
        // SAFETY: the bytes are live for the call, and the stream only reads them.
        unsafe {
            stream.write(
                bytes.as_ptr().cast_mut().cast(),
                bytes.len() as int32,
                &mut written,
            )
        }
    }

    fn read(stream: &ComPtr<IBStream>, count: usize) -> Vec<u8> {
        let mut bytes = vec![0_u8; count];
        let mut read = 0;
        // SAFETY: there is room for `count` bytes.
        unsafe { stream.read(bytes.as_mut_ptr().cast(), count as int32, &mut read) };
        bytes.truncate(read as usize);
        bytes
    }

    fn seek(stream: &ComPtr<IBStream>, offset: i64, mode: int32) -> Option<i64> {
        let mut position = 0;
        // SAFETY: there is room for one position.
        (unsafe { stream.seek(offset, mode, &mut position) } == kResultOk).then_some(position)
    }

    #[test]
    fn read_write_and_seek_work_from_all_three_places() {
        let (stream, _wrapper) = stream(b"abcdef");

        assert_eq!(read(&stream, 2), b"ab");
        assert_eq!(seek(&stream, 1, SEEK_CURRENT), Some(3));
        assert_eq!(read(&stream, 100), b"def");
        assert_eq!(seek(&stream, -2, SEEK_END), Some(4));
        assert_eq!(write(&stream, b"EFG"), kResultOk);
        assert_eq!(seek(&stream, -100, 0), Some(0));
        assert_eq!(read(&stream, 100), b"abcdEFG");
    }

    #[test]
    fn a_write_past_the_end_fills_with_zeros() {
        let (stream, wrapper) = stream(b"a");

        assert_eq!(seek(&stream, 3, 0), Some(3));
        assert_eq!(write(&stream, b"b"), kResultOk);

        assert_eq!(wrapper.take(), b"a\0\0b");
    }

    #[test]
    fn nothing_grows_past_the_limit() {
        let (stream, wrapper) = stream(b"");
        let limit = MAX_STATE_BYTES as i64;

        assert_eq!(seek(&stream, limit + 1, 0), None);
        assert_eq!(seek(&stream, limit, 0), Some(limit));
        assert_eq!(write(&stream, b"x"), kOutOfMemory);

        assert!(wrapper.take().is_empty());
    }

    #[test]
    fn another_thread_is_refused() {
        let (stream, _wrapper) = stream(b"abc");

        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert!(read(&stream, 3).is_empty());
                assert_eq!(write(&stream, b"x"), kResultFalse);
                assert_eq!(seek(&stream, 0, 0), None);
            });
        });

        assert_eq!(read(&stream, 3), b"abc");
    }
}
