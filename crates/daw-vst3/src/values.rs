//! Parameter values on their way from one thread to another. A table holds the newest value of
//! each parameter, so it cannot overflow. Nothing here allocates, locks or waits.

use std::sync::atomic::{AtomicU64, Ordering};

/// The parameters of one plugin, found by ID. A value's place in the tables is its index here.
pub(crate) struct ParamIds(Box<[u32]>);

impl ParamIds {
    pub(crate) fn new(mut ids: Vec<u32>) -> Self {
        ids.sort_unstable();
        ids.dedup();
        Self(ids.into_boxed_slice())
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn index(&self, id: u32) -> Option<usize> {
        self.0.binary_search(&id).ok()
    }

    pub(crate) fn id(&self, index: usize) -> u32 {
        self.0[index]
    }
}

pub(crate) struct LatestValues {
    values: Box<[AtomicU64]>,
    /// One bit per value that has not been taken.
    changed: Box<[AtomicU64]>,
}

impl LatestValues {
    pub(crate) fn new(len: usize) -> Self {
        let zeros = |len| {
            std::iter::repeat_with(AtomicU64::default)
                .take(len)
                .collect()
        };
        Self {
            values: zeros(len),
            changed: zeros(len.div_ceil(64)),
        }
    }

    pub(crate) fn set(&self, index: usize, value: f64) {
        self.values[index].store(value.to_bits(), Ordering::Relaxed);
        self.mark(index);
    }

    pub(crate) fn get(&self, index: usize) -> f64 {
        f64::from_bits(self.values[index].load(Ordering::Relaxed))
    }

    pub(crate) fn is_set(&self, index: usize) -> bool {
        self.changed[index / 64].load(Ordering::Acquire) & (1 << (index % 64)) != 0
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.changed
            .iter()
            .all(|word| word.load(Ordering::Acquire) == 0)
    }

    pub(crate) fn clear(&self, index: usize) {
        self.changed[index / 64].fetch_and(!(1 << (index % 64)), Ordering::AcqRel);
    }

    pub(crate) fn clear_all(&self) {
        for word in &self.changed {
            word.store(0, Ordering::Release);
        }
    }

    /// Takes each waiting value that `ready` allows, and puts it back when `each` returns
    /// `false`. A value is claimed only after `ready` has said yes, so that what `ready` saw
    /// is older than the value read with [`Self::get`].
    pub(crate) fn take(
        &self,
        mut ready: impl FnMut(usize) -> bool,
        mut each: impl FnMut(usize) -> bool,
    ) {
        for (word_index, word) in self.changed.iter().enumerate() {
            let mut waiting = word.load(Ordering::Acquire);
            while waiting != 0 {
                let bit = waiting.trailing_zeros();
                waiting &= waiting - 1;
                let index = word_index * 64 + bit as usize;
                if !ready(index) {
                    continue;
                }
                let claimed = word.fetch_and(!(1 << bit), Ordering::AcqRel) & (1 << bit) != 0;
                if claimed && !each(index) {
                    self.mark(index);
                }
            }
        }
    }

    fn mark(&self, index: usize) {
        self.changed[index / 64].fetch_or(1 << (index % 64), Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    fn taken(values: &LatestValues) -> Vec<(usize, f64)> {
        let mut taken = Vec::new();
        values.take(
            |_| true,
            |index| {
                taken.push((index, values.get(index)));
                true
            },
        );
        taken
    }

    #[test]
    fn unknown_ids_have_no_place() {
        let ids = ParamIds::new(vec![9, 3, 9]);

        assert_eq!(ids.len(), 2);
        assert_eq!((ids.index(3), ids.index(9)), (Some(0), Some(1)));
        assert_eq!(ids.index(4), None);
    }

    #[test]
    fn the_newest_value_wins() {
        let values = LatestValues::new(100);

        values.set(70, 0.1);
        values.set(70, 0.2);
        values.set(0, 0.3);

        assert_eq!(taken(&values), [(0, 0.3), (70, 0.2)]);
        assert!(taken(&values).is_empty());
        assert!(values.is_empty());
    }

    #[test]
    fn a_refused_value_stays() {
        let values = LatestValues::new(2);
        values.set(1, 0.5);

        values.take(|_| false, |_| panic!("not ready"));
        values.take(|_| true, |_| false);

        assert_eq!(taken(&values), [(1, 0.5)]);
    }

    #[test]
    fn two_threads_never_lose_the_last_value() {
        const LAST: u32 = 10_000;
        let values = LatestValues::new(1);
        let done = AtomicBool::new(false);
        let mut seen = 0.0;

        std::thread::scope(|scope| {
            scope.spawn(|| {
                for value in 1..=LAST {
                    values.set(0, f64::from(value));
                }
                done.store(true, Ordering::Release);
            });
            while !done.load(Ordering::Acquire) {
                for (_, value) in taken(&values) {
                    assert!(value >= seen);
                    seen = value;
                }
            }
        });
        for (_, value) in taken(&values) {
            seen = value;
        }

        assert_eq!(seen, f64::from(LAST));
    }
}
