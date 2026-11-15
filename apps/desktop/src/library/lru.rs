//! A small bounded least-recently-used map for decoded thumbnails.

use std::collections::HashMap;
use std::hash::Hash;

/// Keeps at most `capacity` values; inserting past that evicts the least
/// recently inserted or read entry. Eviction scans the map, which is cheap
/// at the few hundred entries a grid needs.
pub struct Lru<K, V> {
    capacity: usize,
    tick: u64,
    entries: HashMap<K, (V, u64)>,
}

impl<K: Eq + Hash + Clone, V> Lru<K, V> {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            tick: 0,
            entries: HashMap::new(),
        }
    }

    #[cfg(test)]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Raises (never lowers) the capacity, e.g. when the window grows.
    pub fn grow_to(&mut self, capacity: usize) {
        self.capacity = self.capacity.max(capacity);
    }

    fn next_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    /// Reads a value and marks it most recently used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let tick = self.next_tick();
        let entry = self.entries.get_mut(key)?;
        entry.1 = tick;
        Some(&entry.0)
    }

    #[cfg(test)]
    pub fn contains(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    /// Inserts or replaces a value, evicting the least recently used entry
    /// when full. Returns the evicted key.
    pub fn insert(&mut self, key: K, value: V) -> Option<K> {
        let tick = self.next_tick();
        if let Some(entry) = self.entries.get_mut(&key) {
            *entry = (value, tick);
            return None;
        }
        let evicted = if self.entries.len() >= self.capacity {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(key, _)| key.clone());
            oldest.inspect(|key| {
                self.entries.remove(key);
            })
        } else {
            None
        };
        self.entries.insert(key, (value, tick));
        evicted
    }

    #[cfg(test)]
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_the_least_recently_used_entry() {
        let mut lru = Lru::new(2);
        assert_eq!(lru.insert("a", 1), None);
        assert_eq!(lru.insert("b", 2), None);
        assert_eq!(lru.get(&"a"), Some(&1));
        assert_eq!(lru.insert("c", 3), Some("b"), "b was used least recently");
        assert!(lru.contains(&"a") && lru.contains(&"c"));
        assert_eq!(lru.len(), 2);
        assert_eq!(lru.insert("d", 4), Some("a"));
    }

    #[test]
    fn replacing_a_key_does_not_evict() {
        let mut lru = Lru::new(2);
        lru.insert("a", 1);
        lru.insert("b", 2);
        assert_eq!(lru.insert("a", 10), None);
        assert_eq!(lru.get(&"a"), Some(&10));
        assert_eq!(lru.len(), 2);
        assert_eq!(lru.get(&"missing"), None);
    }

    #[test]
    fn capacity_is_bounded_and_only_grows() {
        let mut lru = Lru::new(0);
        assert_eq!(lru.capacity(), 1);
        for value in 0..100 {
            lru.insert(value, value);
        }
        assert_eq!(lru.len(), 1);
        lru.grow_to(8);
        lru.grow_to(4);
        assert_eq!(lru.capacity(), 8);
        for value in 0..100 {
            lru.insert(value, value);
        }
        assert_eq!(lru.len(), 8);
        assert!((92..100).all(|value| lru.contains(&value)));
        lru.clear();
        assert_eq!(lru.len(), 0);
    }
}
