//! The photo sequence: the photos the user steps through, in grid order.
//!
//! The Library publishes one [`PhotoSequence`] for its open folder. It is
//! what the grid shows (after #47, the photos that pass the current
//! filter), and what Develop steps through: auto-advance after culling,
//! left/right stepping and the filmstrip, and the order in which neighbours
//! are prefetched. A sequence is an immutable, cheaply cloned snapshot
//! (`Send`, so it can go to a worker thread); the Library replaces it with
//! a new one, with a higher [`PhotoSequence::generation`], whenever the
//! folder, the filter or the rows change.

// Part of the API is for the stepping, filmstrip and prefetch work (#47,
// #52) that builds on this module.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use catalog_sqlite::{PhotoId, VersionId};

/// One photo in a [`PhotoSequence`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SequenceEntry {
    pub id: PhotoId,
    /// The exact version of an open stack's cell (#320 step 3); `None` for
    /// a photo shown once, as its current version.
    pub version: Option<VersionId>,
    pub path: PathBuf,
    /// Whether Develop (or the Loupe) can open it: not missing.
    pub developable: bool,
    /// Its original is offline (#227, step 3), or the decoder does not
    /// support it (#282): it opens read-only from its offline or embedded
    /// preview and is never decoded or prefetched.
    pub offline: bool,
    /// Its original is on a network drive (#526): Develop reads it only
    /// after a short pause on it.
    pub network: bool,
}

#[derive(Clone, Debug, Default)]
pub struct PhotoSequence {
    entries: Arc<[SequenceEntry]>,
    positions: Arc<HashMap<PhotoId, usize>>,
    /// The cells of open stacks, by version.
    versions: Arc<HashMap<VersionId, usize>>,
    generation: u64,
}

impl PhotoSequence {
    pub fn new(entries: Vec<SequenceEntry>, generation: u64) -> Self {
        let mut positions = HashMap::new();
        for (index, entry) in entries.iter().enumerate() {
            positions.entry(entry.id.clone()).or_insert(index);
        }
        let versions = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| Some((entry.version.clone()?, index)))
            .collect();
        Self {
            entries: entries.into(),
            positions: Arc::new(positions),
            versions: Arc::new(versions),
            generation,
        }
    }

    /// Changes whenever the entries (or their order) may have changed.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[SequenceEntry] {
        &self.entries
    }

    pub fn get(&self, index: usize) -> Option<&SequenceEntry> {
        self.entries.get(index)
    }

    /// The photo's first cell.
    pub fn position(&self, id: &PhotoId) -> Option<usize> {
        self.positions.get(id).copied()
    }

    /// The cell showing `version` of `id` when its stack is open, else the
    /// photo's first cell.
    pub fn position_of(&self, id: &PhotoId, version: Option<&VersionId>) -> Option<usize> {
        version
            .and_then(|version| self.versions.get(version).copied())
            .or_else(|| self.position(id))
    }

    /// The photo `delta` places from `from` (negative is backwards), or
    /// `None` past either end or when `from` is not in the sequence.
    pub fn step(&self, from: &PhotoId, delta: isize) -> Option<&SequenceEntry> {
        let index = self.position(from)?.checked_add_signed(delta)?;
        self.entries.get(index)
    }

    /// The nearest developable photo after (`forward`) or before `from`,
    /// skipping those that cannot open (missing ones) and the other cells
    /// of `from`'s own open stack.
    pub fn next_developable(&self, from: &PhotoId, forward: bool) -> Option<&SequenceEntry> {
        let start = self.position(from)?;
        let other = |entry: &&SequenceEntry| entry.developable && entry.id != *from;
        if forward {
            self.entries[start + 1..].iter().find(other)
        } else {
            self.entries[..start].iter().rev().find(other)
        }
    }

    /// Neighbours of `around` nearest first, alternating forward and back
    /// (+1, −1, +2, −2, …) up to `radius` places away: a prefetch order.
    pub fn neighbours(
        &self,
        around: &PhotoId,
        radius: usize,
    ) -> impl Iterator<Item = &SequenceEntry> + '_ {
        let centre = self.position(around);
        (1..=radius)
            .flat_map(|distance| [distance as isize, -(distance as isize)])
            .filter_map(move |delta| {
                let index = centre?.checked_add_signed(delta)?;
                self.entries.get(index)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sequence(developable: &[bool]) -> PhotoSequence {
        let entries = developable
            .iter()
            .enumerate()
            .map(|(index, developable)| SequenceEntry {
                id: PhotoId::from_catalog(index.to_string()),
                version: None,
                path: PathBuf::from(format!("/photos/{index}.raf")),
                developable: *developable,
                offline: false,
                network: false,
            })
            .collect();
        PhotoSequence::new(entries, 7)
    }

    fn ids<'a>(entries: impl Iterator<Item = &'a SequenceEntry>) -> Vec<&'a str> {
        entries.map(|entry| entry.id.as_str()).collect()
    }

    #[test]
    fn steps_and_positions() {
        let sequence = sequence(&[true; 4]);
        let id = |text: &str| PhotoId::from_catalog(text);
        assert_eq!(sequence.len(), 4);
        assert_eq!(sequence.generation(), 7);
        assert_eq!(sequence.position(&id("2")), Some(2));
        assert_eq!(sequence.step(&id("2"), 1).map(|e| e.id.as_str()), Some("3"));
        assert_eq!(
            sequence.step(&id("2"), -2).map(|e| e.id.as_str()),
            Some("0")
        );
        assert!(sequence.step(&id("3"), 1).is_none());
        assert!(sequence.step(&id("0"), -1).is_none());
        assert!(sequence.step(&id("missing"), 1).is_none());
        assert!(PhotoSequence::default().is_empty());
    }

    #[test]
    fn developable_steps_skip_photos_that_cannot_open() {
        let sequence = sequence(&[true, false, false, true, false]);
        let id = |text: &str| PhotoId::from_catalog(text);
        assert_eq!(
            sequence
                .next_developable(&id("0"), true)
                .map(|e| e.id.as_str()),
            Some("3")
        );
        assert_eq!(
            sequence
                .next_developable(&id("3"), false)
                .map(|e| e.id.as_str()),
            Some("0")
        );
        assert!(sequence.next_developable(&id("3"), true).is_none());
    }

    #[test]
    fn neighbours_alternate_nearest_first_and_stop_at_the_ends() {
        let sequence = sequence(&[true; 6]);
        let id = |text: &str| PhotoId::from_catalog(text);
        assert_eq!(
            ids(sequence.neighbours(&id("2"), 3)),
            ["3", "1", "4", "0", "5"]
        );
        assert_eq!(ids(sequence.neighbours(&id("0"), 2)), ["1", "2"]);
        assert!(sequence.neighbours(&id("missing"), 2).next().is_none());
    }
}
