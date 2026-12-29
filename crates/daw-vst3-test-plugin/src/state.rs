//! What the test classes keep as state: one number as 8 bytes.
#![allow(unsafe_code)]

use vst3::ComRef;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;

/// # Safety
///
/// `stream` must be null or a live stream.
pub(crate) unsafe fn read(stream: *mut IBStream) -> Option<f64> {
    // SAFETY: the caller's promise, and there is room for 8 bytes.
    unsafe {
        let stream = ComRef::from_raw(stream)?;
        let mut bytes = [0_u8; 8];
        let mut count = 0;
        let result = stream.read(bytes.as_mut_ptr().cast(), 8, &mut count);
        (result == kResultOk && count == 8).then(|| f64::from_le_bytes(bytes))
    }
}

/// # Safety
///
/// `stream` must be null or a live stream.
pub(crate) unsafe fn write(stream: *mut IBStream, value: f64) -> tresult {
    // SAFETY: the caller's promise; the stream only reads the bytes.
    unsafe {
        let Some(stream) = ComRef::from_raw(stream) else {
            return kInvalidArgument;
        };
        let mut bytes = value.to_le_bytes();
        let mut count = 0;
        stream.write(bytes.as_mut_ptr().cast(), 8, &mut count)
    }
}

/// The `StateType` the host puts on the stream, or nothing.
///
/// # Safety
///
/// `stream` must be null or a live stream.
pub(crate) unsafe fn kind(stream: *mut IBStream) -> String {
    // SAFETY: the caller's promise; `text` has the size given.
    unsafe {
        let attributes =
            ComRef::from_raw(stream).and_then(|stream| stream.cast::<IStreamAttributes>());
        let Some(list) = attributes
            .and_then(|a| ComRef::from_raw(a.getAttributes()).map(|list| list.to_com_ptr()))
        else {
            return String::new();
        };
        let mut text: String128 = [0; 128];
        list.getString(c"StateType".as_ptr(), text.as_mut_ptr(), 256);
        let length = text.iter().position(|unit| *unit == 0).unwrap_or(128);
        String::from_utf16_lossy(&text[..length])
    }
}
