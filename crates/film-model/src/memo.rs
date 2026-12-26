// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Small caches for plan parts that only depend on a few settings, so
//! building a plan again after a slider move skips them. A cached value is
//! the one the same inputs computed, so plans come out the same.

use std::sync::{Arc, Mutex};

/// The last few values of a pure function, keyed by its exact inputs.
pub(crate) struct Memo<K, V> {
    entries: Mutex<Vec<(K, Arc<V>)>>,
    keep: usize,
}

impl<K: PartialEq, V> Memo<K, V> {
    pub(crate) const fn new(keep: usize) -> Self {
        Memo {
            entries: Mutex::new(Vec::new()),
            keep,
        }
    }

    /// The value for `key`, made with `make` (outside the lock) when it is
    /// not kept. The newest values are kept.
    pub(crate) fn get(&self, key: K, make: impl FnOnce() -> V) -> Arc<V> {
        if let Ok(entries) = self.entries.lock()
            && let Some((_, v)) = entries.iter().find(|(k, _)| *k == key)
        {
            return v.clone();
        }
        let v = Arc::new(make());
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() >= self.keep {
                entries.remove(0);
            }
            entries.push((key, v.clone()));
        }
        v
    }
}

/// Exact bits of an `f64`, for keys (so -0.0 and 0.0 differ, and NaN
/// equals itself).
pub(crate) fn bits(v: f64) -> u64 {
    v.to_bits()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn keeps_the_newest_values() {
        let memo: Memo<u32, u32> = Memo::new(2);
        let made = Cell::new(0);
        let get = |k: u32| {
            *memo.get(k, || {
                made.set(made.get() + 1);
                k * 10
            })
        };
        assert_eq!((get(1), get(2), get(1)), (10, 20, 10));
        assert_eq!(made.get(), 2);
        assert_eq!(get(3), 30);
        assert_eq!(get(1), 10);
        assert_eq!(made.get(), 4, "1 was dropped for 3");
    }
}
