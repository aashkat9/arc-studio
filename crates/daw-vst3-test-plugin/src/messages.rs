//! Making, sending and reading the messages the two parts send each other.
#![allow(unsafe_code, non_snake_case)]

use std::ffi::CStr;

use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper};

/// A message made by the host, with the attribute `value`.
pub(crate) fn create(
    host: &ComPtr<IHostApplication>,
    id: &CStr,
    value: i64,
) -> Option<ComPtr<IMessage>> {
    let mut cid = IMessage_iid;
    let mut iid = IMessage_iid;
    let mut object = std::ptr::null_mut();
    // SAFETY: the IDs are 16 bytes each, and the result, if any, is ours to release.
    let message = unsafe {
        host.createInstance(&mut cid, &mut iid, &mut object);
        ComPtr::from_raw(object.cast::<IMessage>())
    }?;
    // SAFETY: the message is live, and the ID is a C string.
    unsafe { message.setMessageID(id.as_ptr()) };
    set_value(&message, value);
    Some(message)
}

fn set_value(message: &ComPtr<IMessage>, value: i64) {
    // SAFETY: the list lives as long as the message.
    unsafe {
        if let Some(attributes) = ComRef::from_raw(message.getAttributes()) {
            attributes.setInt(c"value".as_ptr(), value);
        }
    }
}

fn notify(peer: &ComPtr<IConnectionPoint>, message: &ComPtr<IMessage>) {
    // SAFETY: both are live.
    unsafe { peer.notify(message.as_ptr()) };
}

/// One message object, sent with 1 and then with 2.
pub(crate) fn send_twice(
    host: &ComPtr<IHostApplication>,
    peer: &ComPtr<IConnectionPoint>,
    id: &CStr,
) {
    if let Some(message) = create(host, id, 1) {
        notify(peer, &message);
        set_value(&message, 2);
        notify(peer, &message);
    }
}

/// A message with 9,000 bytes, one of the plugin's own, and 100 ordinary ones.
pub(crate) fn flood(host: &ComPtr<IHostApplication>, peer: &ComPtr<IConnectionPoint>) {
    if let Some(message) = create(host, c"big", 0) {
        let bytes = [0_u8; 9000];
        // SAFETY: the list lives as long as the message, and the bytes have the size given.
        let stored = unsafe {
            ComRef::from_raw(message.getAttributes()).map(|list| {
                list.setBinary(c"data".as_ptr(), bytes.as_ptr().cast(), bytes.len() as u32)
            })
        };
        if stored == Some(kResultOk) {
            notify(peer, &message);
        }
    }
    if let Some(message) = ComWrapper::new(OwnMessage).to_com_ptr::<IMessage>() {
        notify(peer, &message);
    }
    for number in 0..100 {
        let id = if number == 0 { c"restart" } else { c"fill" };
        if let Some(message) = create(host, id, number) {
            notify(peer, &message);
        }
    }
}

/// The ID and the attribute `value` of a message, `None` for a null one.
///
/// # Safety
///
/// `message` must be null or a live message.
pub(crate) unsafe fn read(message: *mut IMessage) -> Option<(String, i64)> {
    // SAFETY: the caller's promise; the ID and the list live as long as the message.
    unsafe {
        let message = ComRef::from_raw(message)?;
        let id = message.getMessageID();
        let id = if id.is_null() {
            String::new()
        } else {
            CStr::from_ptr(id).to_string_lossy().into_owned()
        };
        let mut value = 0;
        if let Some(attributes) = ComRef::from_raw(message.getAttributes()) {
            attributes.getInt(c"value".as_ptr(), &mut value);
        }
        Some((id, value))
    }
}

/// A message the plugin implements itself, which a host cannot copy.
struct OwnMessage;

impl Class for OwnMessage {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for OwnMessage {
    unsafe fn getMessageID(&self) -> FIDString {
        c"own".as_ptr()
    }

    unsafe fn setMessageID(&self, _: FIDString) {}

    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        std::ptr::null_mut()
    }
}
