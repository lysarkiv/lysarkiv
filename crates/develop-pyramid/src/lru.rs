//! A byte-bounded least-recently-used cache.

use std::collections::HashMap;
use std::hash::Hash;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LruStats {
    pub entries: usize,
    pub bytes: u64,
    pub budget: u64,
    pub high_water: u64,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    /// Inserts refused because protected entries filled the budget.
    pub refused: u64,
}

struct Entry<V> {
    value: V,
    bytes: u64,
    last_use: u64,
}

/// The rank of an entry any insert may evict ([`ByteLru::insert_ranked`]).
pub const UNPROTECTED: u8 = u8::MAX;

/// Holds values up to a byte budget, evicting the least recently used.
///
/// Inserting never exceeds the budget: older unprotected entries are evicted
/// first, and an insert that still does not fit is refused (the value is
/// handed back), so the caller decides what to do without the cache ever
/// growing past what was promised.
pub struct ByteLru<K, V> {
    budget: u64,
    clock: u64,
    entries: HashMap<K, Entry<V>>,
    stats: LruStats,
}

impl<K: Eq + Hash + Clone, V> ByteLru<K, V> {
    pub fn new(budget: u64) -> Self {
        Self {
            budget,
            clock: 0,
            entries: HashMap::new(),
            stats: LruStats {
                budget,
                ..LruStats::default()
            },
        }
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Looks a value up and marks it used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let now = self.tick();
        match self.entries.get_mut(key) {
            Some(entry) => {
                entry.last_use = now;
                self.stats.hits += 1;
                Some(&entry.value)
            }
            None => {
                self.stats.misses += 1;
                None
            }
        }
    }

    /// Looks a value up without marking it used or counting.
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|entry| &entry.value)
    }

    pub fn contains(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    /// Marks `key` used, if present.
    pub fn touch(&mut self, key: &K) {
        let now = self.tick();
        if let Some(entry) = self.entries.get_mut(key) {
            entry.last_use = now;
        }
    }

    /// Inserts `value`, replacing any value under `key` and evicting
    /// unprotected least-recently-used entries to make room. Returns the
    /// replaced and evicted values, or `Err(value)` if it cannot fit (it is
    /// larger than the budget, or protected entries fill it). A refused
    /// insert changes nothing: the value already under `key` stays.
    pub fn insert(
        &mut self,
        key: K,
        value: V,
        bytes: u64,
        protected: impl Fn(&K) -> bool,
    ) -> Result<Vec<(K, V)>, V> {
        self.insert_ranked(key, value, bytes, |key| {
            if protected(key) { 0 } else { UNPROTECTED }
        })
    }

    /// [`Self::insert`] with ranks: `rank` says how much each key is
    /// needed, 0 most. A value may evict entries of a higher rank and
    /// [`UNPROTECTED`] ones, never those of its own rank or lower (more
    /// needed). Entries of the highest rank go first, least recently used
    /// first within a rank. So a visible tile can push out a tile only the
    /// film's margin reads, but not the other way round.
    pub fn insert_ranked(
        &mut self,
        key: K,
        value: V,
        bytes: u64,
        rank: impl Fn(&K) -> u8,
    ) -> Result<Vec<(K, V)>, V> {
        let own = rank(&key);
        let evictable = |other: &K| {
            let other = rank(other);
            other == UNPROTECTED || other > own
        };
        let replaced = self.entries.get(&key).map_or(0, |entry| entry.bytes);
        let room: u64 = self
            .entries
            .iter()
            .filter(|(other, _)| **other != key && evictable(other))
            .map(|(_, entry)| entry.bytes)
            .sum();
        if bytes > self.budget || self.stats.bytes - replaced - room + bytes > self.budget {
            self.stats.refused += 1;
            return Err(value);
        }
        let mut evicted = Vec::new();
        if let Some(old) = self.remove(&key) {
            evicted.push((key.clone(), old));
        }
        while self.stats.bytes + bytes > self.budget {
            let victim = self
                .entries
                .iter()
                .filter(|(key, _)| evictable(key))
                .max_by_key(|(key, entry)| (rank(key), std::cmp::Reverse(entry.last_use)))
                .map(|(key, _)| key.clone());
            // Counted above, so only a `rank` that changes its mind
            // between calls gets here.
            let Some(victim) = victim else {
                self.stats.refused += 1;
                return Err(value);
            };
            if let Some(old) = self.remove(&victim) {
                self.stats.evictions += 1;
                evicted.push((victim, old));
            }
        }
        let now = self.tick();
        self.entries.insert(
            key,
            Entry {
                value,
                bytes,
                last_use: now,
            },
        );
        self.stats.bytes += bytes;
        self.stats.entries = self.entries.len();
        self.stats.high_water = self.stats.high_water.max(self.stats.bytes);
        Ok(evicted)
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let entry = self.entries.remove(key)?;
        self.stats.bytes -= entry.bytes;
        self.stats.entries = self.entries.len();
        Some(entry.value)
    }

    /// Removes every entry for which `keep` is false.
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) -> Vec<(K, V)> {
        let doomed: Vec<K> = self
            .entries
            .keys()
            .filter(|key| !keep(key))
            .cloned()
            .collect();
        doomed
            .into_iter()
            .filter_map(|key| self.remove(&key).map(|value| (key, value)))
            .collect()
    }

    pub fn clear(&mut self) -> Vec<(K, V)> {
        self.retain(|_| false)
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.entries.keys()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn bytes(&self) -> u64 {
        self.stats.bytes
    }

    pub fn budget(&self) -> u64 {
        self.budget
    }

    pub fn stats(&self) -> LruStats {
        self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used_within_the_budget() {
        let mut lru = ByteLru::new(100);
        assert!(lru.insert(1, "a", 40, |_| false).expect("fits").is_empty());
        assert!(lru.insert(2, "b", 40, |_| false).expect("fits").is_empty());
        assert_eq!(lru.get(&1), Some(&"a"));
        let evicted = lru.insert(3, "c", 40, |_| false).expect("fits");
        assert_eq!(evicted, vec![(2, "b")]);
        assert_eq!(lru.bytes(), 80);
        let stats = lru.stats();
        assert_eq!((stats.hits, stats.evictions, stats.high_water), (1, 1, 80));
        assert_eq!(lru.get(&2), None);
        assert_eq!(lru.stats().misses, 1);
    }

    #[test]
    fn protected_entries_survive_and_refusals_keep_the_budget() {
        let mut lru = ByteLru::new(100);
        lru.insert(1, 1, 60, |_| false).expect("fits");
        assert_eq!(lru.insert(2, 2, 60, |key| *key == 1), Err(2));
        assert_eq!(lru.insert(3, 3, 101, |_| false), Err(3));
        assert_eq!(lru.stats().refused, 2);
        assert_eq!(lru.bytes(), 60);
        assert!(lru.contains(&1));
        let evicted = lru.insert(4, 4, 60, |_| false).expect("evicts 1");
        assert_eq!(evicted, vec![(1, 1)]);
    }

    #[test]
    fn a_ranked_insert_evicts_only_less_needed_entries() {
        // Ranks: 0 visible, 1 the film's margin, UNPROTECTED the rest.
        let rank = |key: &u32| match key {
            1..=9 => 0,
            10..=19 => 1,
            _ => UNPROTECTED,
        };
        let mut lru = ByteLru::new(100);
        lru.insert_ranked(1, "visible", 40, rank).expect("fits");
        lru.insert_ranked(10, "margin", 30, rank).expect("fits");
        lru.insert_ranked(20, "old", 20, rank).expect("fits");
        lru.insert_ranked(11, "margin", 10, rank).expect("fits");
        // A margin tile cannot push out a visible one, nor another margin
        // tile; only the unprotected entry goes.
        assert_eq!(lru.insert_ranked(12, "margin", 40, rank), Err("margin"));
        let evicted = lru.insert_ranked(13, "margin", 20, rank).expect("fits");
        assert_eq!(evicted, vec![(20, "old")]);
        // A visible tile pushes out margin tiles, least recently used
        // first, and never more than it needs.
        lru.get(&10);
        let evicted = lru.insert_ranked(2, "visible", 30, rank).expect("fits");
        assert_eq!(evicted, vec![(11, "margin"), (13, "margin")]);
        assert_eq!(lru.bytes(), 100);
        // Visible tiles never push out each other.
        assert_eq!(lru.insert_ranked(3, "visible", 31, rank), Err("visible"));
        assert!(lru.contains(&1) && lru.contains(&2) && lru.contains(&10));
        assert_eq!(lru.stats().refused, 2);
    }

    #[test]
    fn a_refused_replacement_keeps_the_old_value() {
        let mut lru = ByteLru::new(100);
        lru.insert(1, "protected", 60, |_| false).expect("fits");
        lru.insert(2, "old", 30, |_| false).expect("fits");
        // Replacing 2 needs 50 bytes; only its own 30 can be freed.
        assert_eq!(lru.insert(2, "new", 50, |key| *key == 1), Err("new"));
        assert_eq!(lru.peek(&2), Some(&"old"));
        assert_eq!((lru.bytes(), lru.stats().refused), (90, 1));
        assert_eq!(lru.insert(2, "big", 101, |_| false), Err("big"));
        assert_eq!(lru.peek(&2), Some(&"old"));
        // Unprotected, 1 is evicted to make room.
        let evicted = lru.insert(2, "new", 50, |_| false).expect("fits");
        assert_eq!(evicted, vec![(2, "old"), (1, "protected")]);
        assert_eq!(lru.bytes(), 50);
    }

    #[test]
    fn replacing_a_key_returns_the_old_value_and_retain_frees_bytes() {
        let mut lru = ByteLru::new(100);
        lru.insert(1, "old", 30, |_| false).expect("fits");
        let evicted = lru.insert(1, "new", 50, |_| false).expect("fits");
        assert_eq!(evicted, vec![(1, "old")]);
        assert_eq!(lru.bytes(), 50);
        lru.insert(2, "two", 10, |_| false).expect("fits");
        let removed = lru.retain(|key| *key == 2);
        assert_eq!(removed, vec![(1, "new")]);
        assert_eq!((lru.len(), lru.bytes()), (1, 10));
        assert_eq!(lru.stats().high_water, 60);
    }
}
