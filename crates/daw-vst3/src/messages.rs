//! The messages a plugin's two parts send each other. A plugin may make and send one from any
//! thread, also from inside `process`, so they come from a pool made in advance, and a message
//! sent off the main thread is copied and delivered by the next update.
//!
//! Only the main thread may let a message grow or allocate one.
#![allow(unsafe_code, non_snake_case)]

use std::ffi::{CStr, c_void};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use vst3::Steinberg::Vst::IAttributeList_::AttrID;
use vst3::Steinberg::Vst::{
    IAttributeList, IAttributeListTrait, IConnectionPoint, IConnectionPointTrait, IMessage,
    IMessageTrait, TChar,
};
use vst3::Steinberg::{FIDString, FUnknown, kInvalidArgument, kResultFalse, kResultOk, tresult};
use vst3::{Class, ComPtr, ComWrapper};

use crate::main_thread::MainThreadCell;
use crate::shared::Shared;
use crate::try_cell::TryCell;

const POOL_SIZE: usize = 64;
/// The room of a message's memory, and of each further piece the main thread adds.
const BLOCK_BYTES: usize = 8192;
const MAX_ATTRIBUTES: usize = 64;

/// A piece of a message's memory. It never moves, so pointers into it stay good.
struct Block {
    /// In words, so that whatever a plugin reads from it is aligned.
    words: Box<[u64]>,
    used: usize,
}

impl Block {
    fn new(words: usize) -> Self {
        Self {
            words: vec![0; words].into_boxed_slice(),
            used: 0,
        }
    }
}

/// Bytes inside a block.
#[derive(Clone, Copy)]
struct Span {
    block: usize,
    word: usize,
    bytes: usize,
    /// How many bytes fit here.
    room: usize,
}

#[derive(Clone, Copy)]
enum Value {
    Int(i64),
    Float(f64),
    /// UTF-16 units without the end.
    Text(Span),
    Binary(Span),
}

#[derive(Clone, Copy)]
struct Attribute {
    /// With its end.
    name: Span,
    value: Value,
}

/// Everything a message holds, in memory reserved in advance.
struct Store {
    blocks: Vec<Block>,
    attributes: Vec<Attribute>,
    id: Option<Span>,
}

impl Store {
    fn new() -> Self {
        Self {
            blocks: vec![Block::new(BLOCK_BYTES / 8)],
            attributes: Vec::with_capacity(MAX_ATTRIBUTES),
            id: None,
        }
    }

    /// Empties the message. Pieces the main thread added are kept, so that nothing is freed
    /// here.
    fn clear(&mut self) {
        for block in &mut self.blocks {
            block.used = 0;
        }
        self.attributes.clear();
        self.id = None;
    }

    fn bytes(&self, span: Span) -> &[u8] {
        let words = &self.blocks[span.block].words[span.word..];
        // SAFETY: a `u64` is eight bytes of any value, and the span lies inside the block.
        unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), span.bytes) }
    }

    /// Room for `bytes`, or `None` when they do not fit and the memory may not grow.
    fn reserve(&mut self, bytes: usize, may_grow: bool) -> Option<Span> {
        let words = bytes.div_ceil(8);
        let found = self
            .blocks
            .iter()
            .position(|block| block.words.len() - block.used >= words);
        let block = match found {
            Some(block) if block == 0 || may_grow => block,
            _ if may_grow => {
                self.blocks.push(Block::new(words.max(BLOCK_BYTES / 8)));
                self.blocks.len() - 1
            }
            _ => return None,
        };
        let word = self.blocks[block].used;
        self.blocks[block].used += words;
        Some(Span {
            block,
            word,
            bytes,
            room: words * 8,
        })
    }

    /// Stores `bytes`, over `old` if they fit there.
    fn write(&mut self, old: Option<Span>, bytes: &[u8], may_grow: bool) -> Option<Span> {
        let span = match old.filter(|old| old.room >= bytes.len()) {
            Some(old) => Span {
                bytes: bytes.len(),
                ..old
            },
            None => self.reserve(bytes.len(), may_grow)?,
        };
        let words = &mut self.blocks[span.block].words[span.word..];
        // SAFETY: the span has room for the bytes, inside the block.
        unsafe {
            words
                .as_mut_ptr()
                .cast::<u8>()
                .copy_from(bytes.as_ptr(), bytes.len());
        }
        Some(span)
    }

    fn find(&self, name: &CStr) -> Option<usize> {
        let name = name.to_bytes_with_nul();
        self.attributes
            .iter()
            .position(|attribute| self.bytes(attribute.name) == name)
    }

    /// Sets the attribute `name` to what `make` returns; it gets the room of the old value.
    fn set(
        &mut self,
        name: &CStr,
        may_grow: bool,
        make: impl FnOnce(&mut Self, Option<Span>) -> Option<Value>,
    ) -> bool {
        let found = self.find(name);
        if found.is_none() && self.attributes.len() >= MAX_ATTRIBUTES && !may_grow {
            return false;
        }
        let old = found.and_then(|index| match self.attributes[index].value {
            Value::Text(span) | Value::Binary(span) => Some(span),
            Value::Int(_) | Value::Float(_) => None,
        });
        let Some(value) = make(self, old) else {
            return false;
        };
        match found {
            Some(index) => self.attributes[index].value = value,
            None => {
                let Some(name) = self.write(None, name.to_bytes_with_nul(), may_grow) else {
                    return false;
                };
                self.attributes.push(Attribute { name, value });
            }
        }
        true
    }

    /// Becomes a copy of `from`, without growing. `false` when that does not fit.
    fn copy_from(&mut self, from: &Self) -> bool {
        self.clear();
        if from.attributes.len() > MAX_ATTRIBUTES {
            return false;
        }
        if let Some(id) = from.id {
            let Some(id) = self.write(None, from.bytes(id), false) else {
                return false;
            };
            self.id = Some(id);
        }
        for attribute in &from.attributes {
            let Some(name) = self.write(None, from.bytes(attribute.name), false) else {
                return false;
            };
            let value = match attribute.value {
                Value::Int(value) => Some(Value::Int(value)),
                Value::Float(value) => Some(Value::Float(value)),
                Value::Text(span) => self.write(None, from.bytes(span), false).map(Value::Text),
                Value::Binary(span) => self.write(None, from.bytes(span), false).map(Value::Binary),
            };
            let Some(value) = value else {
                return false;
            };
            self.attributes.push(Attribute { name, value });
        }
        true
    }
}

pub(crate) struct HostAttributeList {
    store: TryCell<Store>,
    /// Says whether this is the thread that made the list, which alone may let it grow.
    home: MainThreadCell<()>,
    /// Counts the values that did not fit; `None` for a list outside any instance.
    shared: Option<Arc<Shared>>,
}

impl HostAttributeList {
    pub(crate) fn new() -> Self {
        Self::counted(None)
    }

    fn counted(shared: Option<Arc<Shared>>) -> Self {
        Self {
            store: TryCell::new(Store::new()),
            home: MainThreadCell::new(()),
            shared,
        }
    }

    /// # Safety
    ///
    /// `id` is null or a C string.
    unsafe fn set(
        &self,
        id: AttrID,
        make: impl FnOnce(&mut Store, Option<Span>, bool) -> Option<Value>,
    ) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: not null, so a C string.
        let id = unsafe { CStr::from_ptr(id) };
        let may_grow = self.home.is_here();
        let stored = self
            .store
            .with(|store| store.set(id, may_grow, |store, old| make(store, old, may_grow)));
        if stored == Some(true) {
            return kResultOk;
        }
        if let Some(shared) = &self.shared {
            shared.lose_message();
        }
        kResultFalse
    }

    /// Runs `read` on the attribute. `read` says whether the value had the type it wanted.
    ///
    /// # Safety
    ///
    /// `id` is null or a C string.
    unsafe fn get(&self, id: AttrID, read: impl FnOnce(&Store, Value) -> bool) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: not null, so a C string.
        let id = unsafe { CStr::from_ptr(id) };
        let read = self.store.with(|store| {
            store
                .find(id)
                .is_some_and(|index| read(store, store.attributes[index].value))
        });
        match read {
            Some(true) => kResultOk,
            _ => kResultFalse,
        }
    }
}

impl Class for HostAttributeList {
    type Interfaces = (IAttributeList,);
}

impl IAttributeListTrait for HostAttributeList {
    unsafe fn setInt(&self, id: AttrID, value: i64) -> tresult {
        // SAFETY: the plugin passes a C string.
        unsafe { self.set(id, |_, _, _| Some(Value::Int(value))) }
    }

    unsafe fn getInt(&self, id: AttrID, out: *mut i64) -> tresult {
        if out.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the plugin passes a C string, and `out` is not null.
        unsafe {
            self.get(id, |_, value| match value {
                Value::Int(value) => {
                    out.write(value);
                    true
                }
                _ => false,
            })
        }
    }

    unsafe fn setFloat(&self, id: AttrID, value: f64) -> tresult {
        // SAFETY: the plugin passes a C string.
        unsafe { self.set(id, |_, _, _| Some(Value::Float(value))) }
    }

    unsafe fn getFloat(&self, id: AttrID, out: *mut f64) -> tresult {
        if out.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the plugin passes a C string, and `out` is not null.
        unsafe {
            self.get(id, |_, value| match value {
                Value::Float(value) => {
                    out.write(value);
                    true
                }
                _ => false,
            })
        }
    }

    unsafe fn setString(&self, id: AttrID, string: *const TChar) -> tresult {
        if string.is_null() {
            return kInvalidArgument;
        }
        let mut length = 0;
        // SAFETY: the plugin passes a string that ends in 0, so its units up to there are its
        // own, and they are read as bytes.
        unsafe {
            while *string.add(length) != 0 {
                length += 1;
            }
            let bytes = std::slice::from_raw_parts(string.cast::<u8>(), length * 2);
            self.set(id, |store, old, may_grow| {
                store.write(old, bytes, may_grow).map(Value::Text)
            })
        }
    }

    unsafe fn getString(&self, id: AttrID, out: *mut TChar, size_in_bytes: u32) -> tresult {
        let room = size_in_bytes as usize / size_of::<TChar>();
        if out.is_null() || room == 0 {
            return kResultFalse;
        }
        // SAFETY: the plugin passes a C string, and `out` with room for `room` units. At most
        // that many are written, the last of them the end.
        unsafe {
            self.get(id, |store, value| match value {
                Value::Text(span) => {
                    let length = (span.bytes / 2).min(room - 1);
                    out.cast::<u8>()
                        .copy_from_nonoverlapping(store.bytes(span).as_ptr(), length * 2);
                    out.add(length).write(0);
                    true
                }
                _ => false,
            })
        }
    }

    unsafe fn setBinary(&self, id: AttrID, data: *const c_void, size: u32) -> tresult {
        if data.is_null() && size != 0 {
            return kInvalidArgument;
        }
        let bytes: &[u8] = if size == 0 {
            &[]
        } else {
            // SAFETY: the plugin passes `size` bytes.
            unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size as usize) }
        };
        // SAFETY: the plugin passes a C string.
        unsafe {
            self.set(id, |store, old, may_grow| {
                store.write(old, bytes, may_grow).map(Value::Binary)
            })
        }
    }

    unsafe fn getBinary(&self, id: AttrID, data: *mut *const c_void, size: *mut u32) -> tresult {
        if data.is_null() || size.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the plugin passes a C string, and both places are not null. The bytes stay
        // where they are until the attribute is set again.
        unsafe {
            self.get(id, |store, value| match value {
                Value::Binary(span) => {
                    data.write(store.bytes(span).as_ptr().cast());
                    size.write(span.bytes as u32);
                    true
                }
                _ => false,
            })
        }
    }
}

pub(crate) struct HostMessage {
    /// Holds the ID too.
    attributes: ComWrapper<HostAttributeList>,
}

impl HostMessage {
    pub(crate) fn new() -> Self {
        Self::counted(None)
    }

    fn counted(shared: Option<Arc<Shared>>) -> Self {
        Self {
            attributes: ComWrapper::new(HostAttributeList::counted(shared)),
        }
    }
}

impl Class for HostMessage {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for HostMessage {
    unsafe fn getMessageID(&self) -> FIDString {
        // The text stays where it is until the ID is set again.
        self.attributes
            .store
            .with(|store| store.id.map(|id| store.bytes(id).as_ptr().cast()))
            .flatten()
            .unwrap_or(ptr::null())
    }

    unsafe fn setMessageID(&self, new: FIDString) {
        // SAFETY: the plugin passes a C string or null.
        let new = (!new.is_null()).then(|| unsafe { CStr::from_ptr(new) });
        let may_grow = self.attributes.home.is_here();
        self.attributes.store.with(|store| {
            let old = store.id.take();
            store.id = new.and_then(|new| store.write(old, new.to_bytes_with_nul(), may_grow));
        });
    }

    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        // Lent, not given: the list lives as long as the message.
        self.attributes
            .as_com_ref::<IAttributeList>()
            .map_or(ptr::null_mut(), |list| list.as_ptr())
    }
}

/// How many references an object of ours has. The pool's own is one of them.
fn references<C: Class>(object: &ComWrapper<C>) -> u32 {
    let Some(unknown) = object.as_com_ref::<FUnknown>() else {
        return 0;
    };
    let unknown = unknown.as_ptr();
    // SAFETY: the object is live, and the reference added is released at once.
    unsafe {
        ((*(*unknown).vtbl).addRef)(unknown);
        ((*(*unknown).vtbl).release)(unknown)
    }
}

struct Slot {
    message: ComWrapper<HostMessage>,
    /// One thread at a time may look whether the message is free, and take it.
    claimed: AtomicBool,
    waiting: AtomicBool,
    /// The place of a waiting message in the order of sending.
    number: AtomicU64,
    to_controller: AtomicBool,
}

impl Slot {
    /// Claims the slot if its message is in no one's hands.
    fn claim(&self) -> Option<Claim<'_>> {
        self.claimed
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()?;
        let claim = Claim(self);
        let free = !self.waiting.load(Ordering::Acquire)
            && references(&self.message) == 1
            && references(&self.message.attributes) == 1;
        free.then_some(claim)
    }
}

struct Claim<'a>(&'a Slot);

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.claimed.store(false, Ordering::Release);
    }
}

/// The messages of one instance.
pub(crate) struct MessagePool {
    slots: Box<[Slot]>,
    sent: AtomicU64,
    shared: Arc<Shared>,
}

/// A message on its way, and which part it goes to.
pub(crate) struct Waiting {
    slot: usize,
    pub(crate) to_controller: bool,
}

impl MessagePool {
    pub(crate) fn new(shared: &Arc<Shared>) -> Arc<Self> {
        let slot = || Slot {
            message: ComWrapper::new(HostMessage::counted(Some(Arc::clone(shared)))),
            claimed: AtomicBool::new(false),
            waiting: AtomicBool::new(false),
            number: AtomicU64::new(0),
            to_controller: AtomicBool::new(false),
        };
        Arc::new(Self {
            slots: std::iter::repeat_with(slot).take(POOL_SIZE).collect(),
            sent: AtomicU64::new(0),
            shared: Arc::clone(shared),
        })
    }

    /// An empty message with a reference for the caller, or `None` when all are in use.
    pub(crate) fn take(&self) -> Option<ComPtr<IMessage>> {
        self.slots.iter().find_map(|slot| {
            let _claim = slot.claim()?;
            slot.message.attributes.store.with(Store::clear)?;
            slot.message.to_com_ptr::<IMessage>()
        })
    }

    pub(crate) fn lose(&self) {
        self.shared.lose_message();
    }

    /// Copies a message of the pool, sent off the main thread, to be delivered later.
    ///
    /// # Safety
    ///
    /// `message` is a live message or null.
    unsafe fn post(&self, message: *mut IMessage, to_controller: bool) -> tresult {
        // Found by address: only a message of ours can be read without calling the plugin.
        let source = self.slots.iter().find(|slot| {
            slot.message
                .as_com_ref::<IMessage>()
                .is_some_and(|own| own.as_ptr() == message)
        });
        let posted = source.is_some_and(|source| {
            self.slots.iter().any(|slot| {
                let Some(_claim) = slot.claim() else {
                    return false;
                };
                let copied = source
                    .message
                    .attributes
                    .store
                    .with(|from| slot.message.attributes.store.with(|to| to.copy_from(from)));
                if copied.flatten() != Some(true) {
                    return false;
                }
                slot.to_controller.store(to_controller, Ordering::Relaxed);
                let number = self.sent.fetch_add(1, Ordering::Relaxed);
                slot.number.store(number, Ordering::Relaxed);
                slot.waiting.store(true, Ordering::Release);
                true
            })
        });
        if !posted {
            self.lose();
            return kResultFalse;
        }
        self.shared.wake();
        kResultOk
    }

    /// The messages that wait now, oldest first.
    pub(crate) fn waiting(&self) -> Vec<Waiting> {
        let mut waiting: Vec<_> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.waiting.load(Ordering::Acquire))
            .map(|(index, slot)| {
                let to_controller = slot.to_controller.load(Ordering::Relaxed);
                let number = slot.number.load(Ordering::Relaxed);
                (
                    number,
                    Waiting {
                        slot: index,
                        to_controller,
                    },
                )
            })
            .collect();
        waiting.sort_by_key(|(number, _)| *number);
        waiting.into_iter().map(|(_, waiting)| waiting).collect()
    }

    /// Hands a waiting message to `deliver` and frees its place.
    pub(crate) fn deliver(&self, waiting: &Waiting, deliver: impl FnOnce(*mut IMessage)) {
        let slot = &self.slots[waiting.slot];
        if let Some(message) = slot.message.to_com_ptr::<IMessage>() {
            deliver(message.as_ptr());
        }
        slot.waiting.store(false, Ordering::Release);
    }

    /// How many hold each message and its attribute list.
    #[cfg(test)]
    pub(crate) fn references(&self) -> Vec<(u32, u32)> {
        self.slots
            .iter()
            .map(|slot| {
                let attributes = &slot.message.attributes;
                (references(&slot.message), references(attributes))
            })
            .collect()
    }

    pub(crate) fn drop_waiting(&self) {
        for slot in &self.slots {
            slot.waiting.store(false, Ordering::Release);
        }
    }
}

/// Stands between the two parts, so that neither keeps a pointer to the other.
pub(crate) struct ConnectionProxy {
    target: MainThreadCell<Option<ComPtr<IConnectionPoint>>>,
    pool: Arc<MessagePool>,
    /// Whether the target is the controller.
    to_controller: bool,
}

impl ConnectionProxy {
    pub(crate) fn new(
        target: Option<ComPtr<IConnectionPoint>>,
        pool: Arc<MessagePool>,
        to_controller: bool,
    ) -> Self {
        Self {
            target: MainThreadCell::new(target),
            pool,
            to_controller,
        }
    }

    /// Lets go of the target.
    pub(crate) fn close(&self) {
        // Released outside the borrow, since releasing runs plugin code.
        drop(self.target.with(Option::take));
    }

    /// Passes a message on to the target. Main thread only.
    pub(crate) fn pass_on(&self, message: *mut IMessage) -> tresult {
        // Copied out first, so a plugin can answer from inside `notify`.
        let Some(target) = self.target.with(|target| target.clone()).flatten() else {
            return kResultFalse;
        };
        // SAFETY: `target` is a live connection point, and the message is passed straight on.
        unsafe { target.notify(message) }
    }
}

impl Class for ConnectionProxy {
    type Interfaces = (IConnectionPoint,);
}

impl IConnectionPointTrait for ConnectionProxy {
    unsafe fn connect(&self, _: *mut IConnectionPoint) -> tresult {
        kResultOk
    }

    unsafe fn disconnect(&self, _: *mut IConnectionPoint) -> tresult {
        kResultOk
    }

    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        if self.target.is_here() {
            return self.pass_on(message);
        }
        // SAFETY: the plugin passes a live message or null.
        unsafe { self.pool.post(message, self.to_controller) }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{CStr, c_void};

    use vst3::ComWrapper;
    use vst3::Steinberg::Vst::{IAttributeList, IAttributeListTrait, IMessage, IMessageTrait};
    use vst3::Steinberg::{kResultFalse, kResultOk};

    use super::*;

    #[test]
    fn every_attribute_type_is_read_back() {
        let list = ComWrapper::new(HostAttributeList::new())
            .to_com_ptr::<IAttributeList>()
            .unwrap();
        let id = c"a".as_ptr();
        // SAFETY: every pointer is to a live local of the size given.
        unsafe {
            let mut int = 0;
            assert_eq!(list.setInt(id, 42), kResultOk);
            assert_eq!(list.getInt(id, &mut int), kResultOk);
            assert_eq!(int, 42);

            let mut float = 0.0;
            assert_eq!(
                list.getFloat(id, &mut float),
                kResultFalse,
                "it is an integer"
            );
            assert_eq!(list.setFloat(id, 1.5), kResultOk);
            assert_eq!(list.getFloat(id, &mut float), kResultOk);
            assert_eq!(float, 1.5);

            let text = [u16::from(b'h'), u16::from(b'i'), u16::from(b'!'), 0];
            let mut out = [0xFFFF_u16; 4];
            assert_eq!(list.setString(id, text.as_ptr()), kResultOk);
            assert_eq!(list.getString(id, out.as_mut_ptr(), 8), kResultOk);
            assert_eq!(out, text);
            // Room for three units: two letters and the end.
            let mut short = [0xFFFF_u16; 4];
            assert_eq!(list.getString(id, short.as_mut_ptr(), 6), kResultOk);
            assert_eq!(short, [text[0], text[1], 0, 0xFFFF]);
            assert_eq!(list.getString(id, short.as_mut_ptr(), 1), kResultFalse);

            let bytes = [1_u8, 2, 3];
            let (mut data, mut size) = (std::ptr::null::<c_void>(), 0);
            assert_eq!(list.setBinary(id, bytes.as_ptr().cast(), 3), kResultOk);
            assert_eq!(list.getBinary(id, &mut data, &mut size), kResultOk);
            assert_eq!(std::slice::from_raw_parts(data.cast::<u8>(), 3), bytes);
            assert_eq!(size, 3);
            assert_eq!(list.getInt(c"missing".as_ptr(), &mut int), kResultFalse);
        }
    }

    fn pool() -> Arc<MessagePool> {
        MessagePool::new(&Shared::new(Arc::new(|| {})))
    }

    /// The value of the message's attribute `a`.
    fn value(message: *mut IMessage) -> i64 {
        // SAFETY: the message is live for the call.
        unsafe {
            let message = vst3::ComRef::from_raw(message).unwrap();
            let list = vst3::ComRef::from_raw(message.getAttributes()).unwrap();
            let mut value = 0;
            assert_eq!(list.getInt(c"a".as_ptr(), &mut value), kResultOk);
            value
        }
    }

    fn set_value(message: &ComPtr<IMessage>, value: i64) -> tresult {
        // SAFETY: the message and its list are live.
        unsafe {
            let list = vst3::ComRef::from_raw(message.getAttributes()).unwrap();
            list.setInt(c"a".as_ptr(), value)
        }
    }

    #[test]
    fn a_message_made_on_the_main_thread_is_filled_and_sent_from_another() {
        let pool = pool();
        let proxy = ComWrapper::new(ConnectionProxy::new(None, Arc::clone(&pool), true));
        let message = pool.take().unwrap();

        std::thread::scope(|scope| {
            scope.spawn(|| {
                // SAFETY: the message is live.
                unsafe { message.setMessageID(c"late".as_ptr()) };
                assert_eq!(set_value(&message, 7), kResultOk);
                // SAFETY: as above.
                assert_eq!(unsafe { proxy.notify(message.as_ptr()) }, kResultOk);
                assert_eq!(set_value(&message, 8), kResultOk);
            });
        });

        let waiting = pool.waiting();
        assert_eq!(waiting.len(), 1);
        let mut delivered = 0;
        pool.deliver(&waiting[0], |copy| {
            assert_ne!(copy, message.as_ptr());
            // SAFETY: the copy is live, and its ID is a C string.
            unsafe {
                let copy = vst3::ComRef::from_raw(copy).unwrap();
                assert_eq!(CStr::from_ptr(copy.getMessageID()), c"late");
            }
            delivered = value(copy);
        });
        assert_eq!(delivered, 7);
        assert!(pool.waiting().is_empty());
    }

    #[test]
    fn two_threads_never_get_the_same_message() {
        let pool = pool();

        let taken = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..2)
                .map(|_| scope.spawn(|| std::iter::from_fn(|| pool.take()).collect::<Vec<_>>()))
                .collect();
            threads
                .into_iter()
                .flat_map(|thread| thread.join().unwrap())
                .collect::<Vec<_>>()
        });

        let mut addresses: Vec<_> = taken.iter().map(|message| message.as_ptr()).collect();
        addresses.sort_unstable();
        addresses.dedup();
        assert_eq!(addresses.len(), taken.len());
        assert!(taken.len() <= POOL_SIZE);
        drop(taken);
        assert_eq!(std::iter::from_fn(|| pool.take()).take(100).count(), 100);
    }

    #[test]
    fn a_grown_message_is_not_copied() {
        let pool = pool();
        let proxy = ComWrapper::new(ConnectionProxy::new(None, Arc::clone(&pool), true));
        let message = pool.take().unwrap();
        let bytes = [1_u8; BLOCK_BYTES + 1];
        // SAFETY: the list is live, and the bytes have the size given.
        let stored = unsafe {
            let list = vst3::ComRef::from_raw(message.getAttributes()).unwrap();
            list.setBinary(c"big".as_ptr(), bytes.as_ptr().cast(), bytes.len() as u32)
        };
        assert_eq!(stored, kResultOk, "the main thread may let it grow");

        std::thread::scope(|scope| {
            scope.spawn(|| {
                // SAFETY: the message is live.
                assert_eq!(unsafe { proxy.notify(message.as_ptr()) }, kResultFalse);
            });
        });

        assert!(pool.waiting().is_empty());
    }

    #[test]
    fn a_value_set_again_uses_the_same_room() {
        let message = ComWrapper::new(HostMessage::new())
            .to_com_ptr::<IMessage>()
            .unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // SAFETY: the list is live, and the bytes have the size given.
                unsafe {
                    let list = vst3::ComRef::from_raw(message.getAttributes()).unwrap();
                    let bytes = [1_u8; 1000];
                    for _ in 0..100 {
                        let stored = list.setBinary(c"a".as_ptr(), bytes.as_ptr().cast(), 1000);
                        assert_eq!(stored, kResultOk);
                    }
                }
            });
        });
    }
}
