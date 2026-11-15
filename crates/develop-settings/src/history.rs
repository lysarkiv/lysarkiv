//! Bounded, snapshot-based undo history for one photo.

use std::collections::VecDeque;

use crate::error::SettingsError;
use crate::settings::DevelopSettings;

/// The number of steps retained per photo unless a catalog chooses
/// otherwise.
pub const DEFAULT_HISTORY_CAPACITY: usize = 100;

/// One committed edit.
///
/// Each entry stores complete settings snapshots. Its inverse is simply the
/// previous snapshot, so no control needs its own undo logic, and the same
/// mechanism covers future curves, masks, and geometry.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    /// A per-photo sequence number that is never reused, even after the
    /// redo branch it belonged to was discarded.
    pub seq: u64,
    pub label: String,
    pub before: DevelopSettings,
    pub after: DevelopSettings,
}

/// A bounded per-photo history with a cursor.
///
/// Entries `[0, cursor)` are applied and can be undone; entries
/// `[cursor, len)` were undone and can be redone. A new commit discards the
/// redo branch. When the capacity is exceeded, the oldest step is dropped.
#[derive(Clone, Debug, PartialEq)]
pub struct EditHistory {
    entries: VecDeque<HistoryEntry>,
    cursor: usize,
    next_seq: u64,
    capacity: usize,
}

impl EditHistory {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            cursor: 0,
            next_seq: 1,
            capacity: capacity.max(1),
        }
    }

    /// Restores persisted history. Sequence numbers must strictly increase
    /// and the cursor must lie within the entries. Histories longer than
    /// `capacity` (for example after a capacity reduction) drop their oldest
    /// steps.
    pub fn from_parts(
        entries: Vec<HistoryEntry>,
        cursor: usize,
        next_seq: u64,
        capacity: usize,
    ) -> Result<Self, SettingsError> {
        if cursor > entries.len() {
            return Err(SettingsError::InvalidHistory(
                "cursor is past the last entry",
            ));
        }
        if entries.windows(2).any(|pair| pair[0].seq >= pair[1].seq) {
            return Err(SettingsError::InvalidHistory(
                "sequence numbers do not strictly increase",
            ));
        }
        if entries.last().is_some_and(|last| last.seq >= next_seq) || next_seq == 0 {
            return Err(SettingsError::InvalidHistory(
                "next sequence number is already used",
            ));
        }
        let mut history = Self {
            entries: entries.into(),
            cursor,
            next_seq,
            capacity: capacity.max(1),
        };
        history.evict_oldest();
        Ok(history)
    }

    /// Records one step from `before` to `after`. Returns `false` and records
    /// nothing when the snapshots are equal.
    pub fn commit(
        &mut self,
        label: impl Into<String>,
        before: DevelopSettings,
        after: DevelopSettings,
    ) -> bool {
        if before == after {
            return false;
        }
        self.entries.truncate(self.cursor);
        self.entries.push_back(HistoryEntry {
            seq: self.next_seq,
            label: label.into(),
            before,
            after,
        });
        self.next_seq += 1;
        self.cursor = self.entries.len();
        self.evict_oldest();
        true
    }

    /// Steps back once and returns the entry whose `before` snapshot is now
    /// current.
    pub fn undo(&mut self) -> Option<&HistoryEntry> {
        self.cursor = self.cursor.checked_sub(1)?;
        self.entries.get(self.cursor)
    }

    /// Steps forward once and returns the entry whose `after` snapshot is now
    /// current.
    pub fn redo(&mut self) -> Option<&HistoryEntry> {
        let entry = self.entries.get(self.cursor)?;
        self.cursor += 1;
        Some(entry)
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor < self.entries.len()
    }

    /// The sequence number of the step that undo would revert.
    pub fn undo_seq(&self) -> Option<u64> {
        self.cursor
            .checked_sub(1)
            .and_then(|index| self.entries.get(index))
            .map(|entry| entry.seq)
    }

    /// The sequence number of the step that redo would reapply.
    pub fn redo_seq(&self) -> Option<u64> {
        self.entries.get(self.cursor).map(|entry| entry.seq)
    }

    /// The label of the step that undo would revert.
    pub fn undo_label(&self) -> Option<&str> {
        self.cursor
            .checked_sub(1)
            .and_then(|index| self.entries.get(index))
            .map(|entry| entry.label.as_str())
    }

    /// The label of the step that redo would reapply.
    pub fn redo_label(&self) -> Option<&str> {
        self.entries
            .get(self.cursor)
            .map(|entry| entry.label.as_str())
    }

    pub fn entries(&self) -> impl ExactSizeIterator<Item = &HistoryEntry> {
        self.entries.iter()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    pub const fn next_seq(&self) -> u64 {
        self.next_seq
    }

    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    fn evict_oldest(&mut self) {
        while self.entries.len() > self.capacity {
            self.entries.pop_front();
            self.cursor = self.cursor.saturating_sub(1);
        }
    }
}

impl Default for EditHistory {
    fn default() -> Self {
        Self::new(DEFAULT_HISTORY_CAPACITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Adjustments, LightAdjustments};

    fn exposure(value: f32) -> DevelopSettings {
        DevelopSettings {
            adjustments: Adjustments {
                light: LightAdjustments {
                    exposure_ev: value,
                    ..LightAdjustments::default()
                },
                ..Adjustments::default()
            },
            ..DevelopSettings::default()
        }
    }

    #[test]
    fn equal_snapshots_record_nothing() {
        let mut history = EditHistory::default();
        assert!(!history.commit("Exposure", exposure(1.0), exposure(1.0)));
        assert!(history.is_empty());
        assert!(!history.can_undo());
    }

    #[test]
    fn undo_and_redo_walk_the_cursor_and_return_exact_snapshots() {
        let mut history = EditHistory::default();
        assert!(history.commit("Exposure", exposure(0.0), exposure(1.0)));
        assert!(history.commit("Exposure", exposure(1.0), exposure(2.5)));
        assert_eq!(history.undo_label(), Some("Exposure"));
        assert_eq!(
            history.undo().map(|entry| &entry.before),
            Some(&exposure(1.0))
        );
        assert_eq!(
            history.undo().map(|entry| &entry.before),
            Some(&exposure(0.0))
        );
        assert!(history.undo().is_none());
        assert_eq!(history.cursor(), 0);
        assert_eq!(
            history.redo().map(|entry| &entry.after),
            Some(&exposure(1.0))
        );
        assert_eq!(
            history.redo().map(|entry| &entry.after),
            Some(&exposure(2.5))
        );
        assert!(history.redo().is_none());
    }

    #[test]
    fn a_new_commit_after_undo_drops_the_redo_branch_without_reusing_seq() {
        let mut history = EditHistory::default();
        history.commit("A", exposure(0.0), exposure(1.0));
        history.commit("B", exposure(1.0), exposure(2.0));
        history.undo();
        assert!(history.can_redo());
        history.commit("C", exposure(1.0), exposure(-1.0));
        assert!(!history.can_redo());
        let labels: Vec<_> = history
            .entries()
            .map(|entry| entry.label.as_str())
            .collect();
        assert_eq!(labels, ["A", "C"]);
        let seqs: Vec<_> = history.entries().map(|entry| entry.seq).collect();
        assert_eq!(seqs, [1, 3]);
    }

    #[test]
    fn capacity_drops_the_oldest_steps() {
        let mut history = EditHistory::new(2);
        for step in 1..=3 {
            history.commit(
                format!("step {step}"),
                exposure(step as f32 - 1.0),
                exposure(step as f32),
            );
        }
        assert_eq!(history.len(), 2);
        assert_eq!(history.cursor(), 2);
        assert_eq!(
            history.undo().map(|entry| entry.label.as_str()),
            Some("step 3")
        );
        assert_eq!(
            history.undo().map(|entry| entry.label.as_str()),
            Some("step 2")
        );
        assert!(history.undo().is_none());
    }

    #[test]
    fn persisted_parts_are_validated_and_trimmed() {
        let mut history = EditHistory::new(3);
        history.commit("A", exposure(0.0), exposure(1.0));
        history.commit("B", exposure(1.0), exposure(2.0));
        history.undo();
        let entries: Vec<_> = history.entries().cloned().collect();
        let restored =
            EditHistory::from_parts(entries.clone(), history.cursor(), history.next_seq(), 3)
                .expect("restore");
        assert_eq!(restored, history);

        assert!(EditHistory::from_parts(entries.clone(), 3, 3, 3).is_err());
        assert!(EditHistory::from_parts(entries.clone(), 1, 2, 3).is_err());
        let reversed: Vec<_> = entries.iter().rev().cloned().collect();
        assert!(EditHistory::from_parts(reversed, 1, 3, 3).is_err());

        let trimmed = EditHistory::from_parts(entries, 2, 3, 1).expect("trim");
        assert_eq!(trimmed.len(), 1);
        assert_eq!(trimmed.cursor(), 1);
        assert_eq!(trimmed.undo_label(), Some("B"));
    }
}
