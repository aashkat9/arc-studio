//! The event and parameter lists a plugin calls back into. They are made once with fixed room
//! and never grow. After Steinberg's `eventlist.cpp` and `parameterchanges.cpp`.
#![allow(unsafe_code, non_snake_case)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use vst3::Steinberg::Vst::{
    Event, IEventList, IEventListTrait, IParamValueQueue, IParamValueQueueTrait, IParameterChanges,
    IParameterChangesTrait, ParamID, ParamValue,
};
use vst3::Steinberg::{int32, kInvalidArgument, kResultFalse, kResultOk, tresult};
use vst3::{Class, ComWrapper};

use crate::try_cell::TryCell;

pub(crate) const MAX_EVENTS: usize = 2048;
pub(crate) const MAX_PARAMS: usize = 1024;
/// For one parameter in one block.
const MAX_POINTS: usize = 16;

/// Counts what the lists of one plugin refused, because they were full or in use.
type Refused = Arc<AtomicU32>;

pub(crate) struct EventList {
    events: TryCell<Vec<Event>>,
    refused: Refused,
}

impl EventList {
    pub(crate) fn new(refused: Refused) -> Self {
        Self {
            events: TryCell::new(Vec::with_capacity(MAX_EVENTS)),
            refused,
        }
    }

    pub(crate) fn push(&self, event: Event) -> bool {
        let stored = self.events.with(|events| {
            if events.len() == MAX_EVENTS {
                return false;
            }
            events.push(event);
            true
        });
        if stored != Some(true) {
            self.refused.fetch_add(1, Ordering::Relaxed);
        }
        stored == Some(true)
    }

    /// `false` while a stray thread of the plugin holds the list.
    pub(crate) fn clear(&self) -> bool {
        self.events.with(Vec::clear).is_some()
    }

    /// `false` also while a stray thread of the plugin holds the list.
    pub(crate) fn is_empty(&self) -> bool {
        self.events.with(|events| events.is_empty()) == Some(true)
    }

    pub(crate) fn limit_offsets(&self, last: i32) {
        self.events.with(|events| {
            for event in events {
                event.sampleOffset = event.sampleOffset.min(last);
            }
        });
    }
}

impl Class for EventList {
    type Interfaces = (IEventList,);
}

impl IEventListTrait for EventList {
    unsafe fn getEventCount(&self) -> int32 {
        self.events
            .with(|events| events.len() as int32)
            .unwrap_or(0)
    }

    unsafe fn getEvent(&self, index: int32, event: *mut Event) -> tresult {
        if event.is_null() {
            return kInvalidArgument;
        }
        let found = usize::try_from(index)
            .ok()
            .and_then(|index| self.events.with(|events| events.get(index).copied())?);
        let Some(found) = found else {
            return kInvalidArgument;
        };
        // SAFETY: `event` is not null, and the plugin gives room for one.
        unsafe { event.write(found) };
        kResultOk
    }

    unsafe fn addEvent(&self, event: *mut Event) -> tresult {
        // SAFETY: the plugin gives an event or null.
        match unsafe { event.as_ref() } {
            Some(event) if event.sampleOffset >= 0 => {
                if self.push(*event) {
                    kResultOk
                } else {
                    kResultFalse
                }
            }
            _ => kInvalidArgument,
        }
    }
}

struct QueueData {
    id: ParamID,
    /// Offset and value, in time order. Only the first `len` are in use.
    points: [(i32, ParamValue); MAX_POINTS],
    len: usize,
}

impl QueueData {
    /// The point's index. A full queue replaces its last point, so the final value arrives.
    fn add(&mut self, offset: i32, value: ParamValue) -> Option<usize> {
        let used = &self.points[..self.len];
        let at = used
            .iter()
            .position(|point| point.0 >= offset)
            .unwrap_or(self.len);
        if used.get(at).is_some_and(|point| point.0 == offset) {
            self.points[at].1 = value;
            return Some(at);
        }
        if self.len == MAX_POINTS {
            if at < self.len {
                return None;
            }
            self.points[MAX_POINTS - 1] = (offset, value);
            return Some(MAX_POINTS - 1);
        }
        self.points.copy_within(at..self.len, at + 1);
        self.points[at] = (offset, value);
        self.len += 1;
        Some(at)
    }

    /// Moves points past `last` onto it, keeping one point per offset.
    fn limit_offsets(&mut self, last: i32) {
        let mut kept = 0;
        for index in 0..self.len {
            let (offset, value) = self.points[index];
            let offset = offset.min(last);
            if kept > 0 && self.points[kept - 1].0 == offset {
                self.points[kept - 1].1 = value;
            } else {
                self.points[kept] = (offset, value);
                kept += 1;
            }
        }
        self.len = kept;
    }
}

struct ParamQueue {
    data: TryCell<QueueData>,
    refused: Refused,
}

impl ParamQueue {
    /// Writes the point's index to `index`, unless it is null.
    fn add_point(&self, offset: i32, value: ParamValue, index: *mut int32) -> bool {
        let Some(at) = self.data.with(|data| data.add(offset, value)).flatten() else {
            self.refused.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        if !index.is_null() {
            // SAFETY: not null, and the caller gives room for one index.
            unsafe { index.write(at as int32) };
        }
        true
    }
}

impl Class for ParamQueue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for ParamQueue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.data.with(|data| data.id).unwrap_or(0)
    }

    unsafe fn getPointCount(&self) -> int32 {
        self.data.with(|data| data.len as int32).unwrap_or(0)
    }

    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        if offset.is_null() || value.is_null() {
            return kInvalidArgument;
        }
        let point = usize::try_from(index).ok().and_then(|index| {
            self.data
                .with(|data| data.points[..data.len].get(index).copied())?
        });
        let Some(point) = point else {
            return kInvalidArgument;
        };
        // SAFETY: neither is null, and the plugin gives room for one of each.
        unsafe {
            offset.write(point.0);
            value.write(point.1);
        }
        kResultOk
    }

    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        if offset < 0 || !value.is_finite() {
            return kInvalidArgument;
        }
        if self.add_point(offset, value, index) {
            kResultOk
        } else {
            kResultFalse
        }
    }
}

pub(crate) struct ParameterChanges {
    /// The parameters of this block, in the order of their queues. One plain array, so that a
    /// search touches no queue.
    ids: TryCell<Vec<ParamID>>,
    queues: Vec<ComWrapper<ParamQueue>>,
    refused: Refused,
}

impl ParameterChanges {
    pub(crate) fn new(refused: Refused) -> Self {
        let queue = || {
            ComWrapper::new(ParamQueue {
                data: TryCell::new(QueueData {
                    id: 0,
                    points: [(0, 0.0); MAX_POINTS],
                    len: 0,
                }),
                refused: refused.clone(),
            })
        };
        Self {
            ids: TryCell::new(Vec::with_capacity(MAX_PARAMS)),
            queues: std::iter::repeat_with(queue).take(MAX_PARAMS).collect(),
            refused,
        }
    }

    /// The index of the queue of parameter `id`, taking a new one if it has none yet.
    fn queue_index(&self, id: ParamID) -> Option<usize> {
        let index = self
            .ids
            .with(|ids| {
                if let Some(index) = ids.iter().position(|known| *known == id) {
                    return Some(index);
                }
                let index = ids.len();
                if index == MAX_PARAMS {
                    return None;
                }
                self.queues[index].data.with(|data| {
                    data.id = id;
                    data.len = 0;
                })?;
                ids.push(id);
                Some(index)
            })
            .flatten();
        if index.is_none() {
            self.refused.fetch_add(1, Ordering::Relaxed);
        }
        index
    }

    pub(crate) fn add_point(&self, id: ParamID, offset: i32, value: ParamValue) -> bool {
        self.queue_index(id)
            .is_some_and(|index| self.queues[index].add_point(offset, value, std::ptr::null_mut()))
    }

    /// `false` while a stray thread of the plugin holds the list.
    pub(crate) fn clear(&self) -> bool {
        self.ids.with(Vec::clear).is_some()
    }

    /// As [`EventList::is_empty`].
    pub(crate) fn is_empty(&self) -> bool {
        self.ids.with(|ids| ids.is_empty()) == Some(true)
    }

    pub(crate) fn limit_offsets(&self, last: i32) {
        self.ids.with(|ids| {
            for queue in &self.queues[..ids.len()] {
                queue.data.with(|data| data.limit_offsets(last));
            }
        });
    }

    /// The last value of every parameter that has one.
    pub(crate) fn for_each_last(&self, mut each: impl FnMut(ParamID, ParamValue)) {
        self.ids.with(|ids| {
            for queue in &self.queues[..ids.len()] {
                let last = queue
                    .data
                    .with(|data| Some((data.id, data.points[..data.len].last()?.1)))
                    .flatten();
                if let Some((id, value)) = last {
                    each(id, value);
                }
            }
        });
    }

    /// The queue at `index`, without a reference of its own: the list keeps it alive.
    fn queue_pointer(&self, index: usize) -> *mut IParamValueQueue {
        self.queues[index]
            .as_com_ref::<IParamValueQueue>()
            .map_or(std::ptr::null_mut(), |queue| queue.as_ptr())
    }
}

impl Class for ParameterChanges {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for ParameterChanges {
    unsafe fn getParameterCount(&self) -> int32 {
        self.ids.with(|ids| ids.len() as int32).unwrap_or(0)
    }

    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        let count = self.ids.with(|ids| ids.len()).unwrap_or(0);
        match usize::try_from(index) {
            Ok(index) if index < count => self.queue_pointer(index),
            _ => std::ptr::null_mut(),
        }
    }

    unsafe fn addParameterData(
        &self,
        id: *const ParamID,
        index: *mut int32,
    ) -> *mut IParamValueQueue {
        // SAFETY: the plugin gives an ID or null.
        let Some(&id) = (unsafe { id.as_ref() }) else {
            return std::ptr::null_mut();
        };
        let Some(found) = self.queue_index(id) else {
            return std::ptr::null_mut();
        };
        if !index.is_null() {
            // SAFETY: not null, and the plugin gives room for one index.
            unsafe { index.write(found as int32) };
        }
        self.queue_pointer(found)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use vst3::{ComPtr, ComRef};

    use super::*;

    fn event_list() -> (ComPtr<IEventList>, ComWrapper<EventList>, Arc<AtomicU32>) {
        let refused = Arc::new(AtomicU32::new(0));
        let list = ComWrapper::new(EventList::new(refused.clone()));
        (list.to_com_ptr().unwrap(), list, refused)
    }

    fn changes() -> (ComPtr<IParameterChanges>, Arc<AtomicU32>) {
        let refused = Arc::new(AtomicU32::new(0));
        let list = ComWrapper::new(ParameterChanges::new(refused.clone()));
        // The pointer keeps the list alive.
        (list.to_com_ptr().unwrap(), refused)
    }

    fn event(offset: i32) -> Event {
        // SAFETY: an event is plain data, and all zeros is one.
        let mut event: Event = unsafe { std::mem::zeroed() };
        event.sampleOffset = offset;
        event.busIndex = offset;
        event
    }

    fn add(list: &ComPtr<IEventList>, mut event: Event) -> bool {
        // SAFETY: the list and the event are live.
        unsafe { list.addEvent(&mut event) == kResultOk }
    }

    fn get(list: &ComPtr<IEventList>, index: i32) -> Option<Event> {
        let mut out = event(0);
        // SAFETY: there is room for one event.
        (unsafe { list.getEvent(index, &mut out) } == kResultOk).then_some(out)
    }

    fn count(list: &ComPtr<IEventList>) -> i32 {
        // SAFETY: the list is live.
        unsafe { list.getEventCount() }
    }

    fn queue(changes: &ComPtr<IParameterChanges>, id: u32) -> Option<ComRef<'_, IParamValueQueue>> {
        let mut index = -1;
        // SAFETY: both pointers are live, and the list owns the queue it returns.
        unsafe { ComRef::from_raw(changes.addParameterData(&id, &mut index)) }
    }

    fn points(queue: ComRef<'_, IParamValueQueue>) -> Vec<(i32, f64)> {
        // SAFETY: the queue is live, and there is room for one point.
        unsafe {
            (0..queue.getPointCount())
                .map(|index| {
                    let (mut offset, mut value) = (0, 0.0);
                    assert_eq!(queue.getPoint(index, &mut offset, &mut value), kResultOk);
                    (offset, value)
                })
                .collect()
        }
    }

    fn add_point(queue: ComRef<'_, IParamValueQueue>, offset: i32, value: f64) -> bool {
        let mut index = -1;
        // SAFETY: the queue and the index are live.
        unsafe { queue.addPoint(offset, value, &mut index) == kResultOk }
    }

    #[test]
    fn a_full_event_list_refuses() {
        let (list, _wrapper, refused) = event_list();

        for offset in 0..MAX_EVENTS as i32 {
            assert!(add(&list, event(offset)));
        }

        assert!(!add(&list, event(9999)));
        assert_eq!(refused.load(Ordering::Relaxed), 1);
        assert_eq!(count(&list), MAX_EVENTS as i32);
        assert!((0..MAX_EVENTS as i32).all(|i| get(&list, i).unwrap().sampleOffset == i));
    }

    #[test]
    fn points_stay_in_time_order() {
        let (changes, _) = changes();
        let queue = queue(&changes, 7).unwrap();

        assert!(add_point(queue, 5, 0.1));
        assert!(add_point(queue, 2, 0.2));
        assert!(add_point(queue, 5, 0.3));

        assert_eq!(points(queue), [(2, 0.2), (5, 0.3)]);
    }

    #[test]
    fn a_full_queue_keeps_the_final_value() {
        let (changes, _) = changes();
        let queue = queue(&changes, 7).unwrap();

        for offset in 1..=20 {
            assert!(add_point(queue, offset, f64::from(offset) / 20.0));
        }
        assert!(!add_point(queue, 17, 0.5), "earlier than the last point");

        let points = points(queue);
        assert_eq!(points.len(), MAX_POINTS);
        assert_eq!(points[MAX_POINTS - 1], (20, 1.0));
    }

    #[test]
    fn a_parameter_has_one_queue_per_block() {
        let (changes, _) = changes();

        let first = queue(&changes, 7).unwrap().as_ptr();

        assert_eq!(queue(&changes, 7).unwrap().as_ptr(), first);
        assert_ne!(queue(&changes, 8).unwrap().as_ptr(), first);
        // SAFETY: the list is live.
        assert_eq!(unsafe { changes.getParameterCount() }, 2);
    }

    #[test]
    fn parameter_1025_is_refused() {
        let (changes, refused) = changes();

        for id in 0..MAX_PARAMS as u32 {
            assert!(queue(&changes, id).is_some());
        }

        assert!(queue(&changes, 5000).is_none());
        assert!(queue(&changes, 0).is_some(), "a known one is still found");
        assert_eq!(refused.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn bad_arguments_are_refused() {
        let (list, _wrapper, _) = event_list();
        let (changes, _) = changes();
        let queue = queue(&changes, 7).unwrap();

        // SAFETY: every object is live; the null pointers are what is tested.
        unsafe {
            assert_ne!(list.addEvent(std::ptr::null_mut()), kResultOk);
            assert_ne!(list.getEvent(0, std::ptr::null_mut()), kResultOk);
            let added = changes.addParameterData(std::ptr::null(), std::ptr::null_mut());
            assert!(added.is_null());
            assert!(changes.getParameterData(-1).is_null());
            assert!(changes.getParameterData(1).is_null());
            let point = queue.getPoint(0, std::ptr::null_mut(), std::ptr::null_mut());
            assert_ne!(point, kResultOk);
        }
        assert!(get(&list, -1).is_none());
        assert!(!add(&list, event(-1)));
        assert!(!add_point(queue, -1, 0.5));
        assert!(!add_point(queue, 0, f64::NAN));
        assert!(points(queue).is_empty());
    }

    #[test]
    fn two_threads_never_corrupt_a_list() {
        const EACH: i32 = 10_000;
        let (list, wrapper, refused) = event_list();
        let done = AtomicBool::new(false);
        let accepted = std::thread::scope(|scope| {
            let writers: Vec<_> = (0..2)
                .map(|writer| {
                    let list = &list;
                    scope.spawn(move || {
                        (0..EACH)
                            .filter(|i| add(list, event(writer * EACH + i)))
                            .count()
                    })
                })
                .collect();
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    if let Some(stored) = get(&list, 0) {
                        assert_eq!(stored.sampleOffset, stored.busIndex);
                    }
                    wrapper.clear();
                }
            });
            let accepted: usize = writers.into_iter().map(|w| w.join().unwrap()).sum();
            done.store(true, Ordering::Relaxed);
            accepted
        });

        // The reader can make a writer's call be refused, so only the sum is fixed.
        assert_eq!(
            accepted + refused.load(Ordering::Relaxed) as usize,
            2 * EACH as usize
        );
    }
}
