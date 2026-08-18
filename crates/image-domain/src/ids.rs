//! Project-owned frame identity: which image, which edit revision, and which
//! request within that revision a piece of work belongs to.

use std::fmt;

/// Identifies one project image.
///
/// `ImageId` is a plain newtype over `u64` with no arithmetic, ordering
/// operators shared with other identifiers, or implicit conversions: it is
/// only ever compared against another `ImageId`, so an image id can never be
/// interchanged with an [`EditRevision`], a [`Sequence`], or a raw integer by
/// accident.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ImageId(u64);

impl ImageId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for ImageId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "image-{}", self.0)
    }
}

/// A monotonically increasing edit revision for one image.
///
/// A revision only ever advances through [`EditRevision::next`], which
/// checks for overflow instead of wrapping, so a revision counter can never
/// silently cycle back to a smaller value.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EditRevision(u64);

impl EditRevision {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    /// Advances to the next revision. Fails rather than wraps once the
    /// counter is exhausted.
    pub fn next(self) -> Result<Self, CounterOverflow> {
        self.0.checked_add(1).map(Self).ok_or(CounterOverflow)
    }
}

impl fmt::Display for EditRevision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "revision-{}", self.0)
    }
}

/// A monotonically increasing request sequence within one edit revision.
///
/// Like [`EditRevision`], advancement is checked rather than wrapping: two
/// sequence numbers that would compare equal after a wrap could otherwise
/// let a stale request be admitted as if it were current.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Sequence(u64);

impl Sequence {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    /// Advances to the next sequence number. Fails rather than wraps once
    /// the counter is exhausted.
    pub fn next(self) -> Result<Self, CounterOverflow> {
        self.0.checked_add(1).map(Self).ok_or(CounterOverflow)
    }
}

impl fmt::Display for Sequence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "sequence-{}", self.0)
    }
}

/// A checked-advancement counter reached [`u64::MAX`] and cannot advance
/// further without wrapping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CounterOverflow;

impl fmt::Display for CounterOverflow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "counter reached its maximum value and cannot advance further"
        )
    }
}

impl std::error::Error for CounterOverflow {}

/// The full identity of one piece of frame work: an image, an edit
/// revision, and a request sequence within that revision.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FrameIdentity {
    pub image_id: ImageId,
    pub revision: EditRevision,
    pub sequence: Sequence,
}

impl FrameIdentity {
    pub const fn new(image_id: ImageId, revision: EditRevision, sequence: Sequence) -> Self {
        Self {
            image_id,
            revision,
            sequence,
        }
    }
}

impl fmt::Display for FrameIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} {} {}",
            self.image_id, self.revision, self.sequence
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revision_advances_by_one_and_checks_overflow() {
        let revision = EditRevision::new(0);
        let next = revision.next().expect("advances");
        assert_eq!(next.get(), 1);
        assert_eq!(EditRevision::new(u64::MAX).next(), Err(CounterOverflow));
    }

    #[test]
    fn sequence_advances_by_one_and_checks_overflow() {
        let sequence = Sequence::new(0);
        let next = sequence.next().expect("advances");
        assert_eq!(next.get(), 1);
        assert_eq!(Sequence::new(u64::MAX).next(), Err(CounterOverflow));
    }

    #[test]
    fn image_ids_with_equal_values_are_equal_but_not_interchangeable_with_other_ids() {
        assert_eq!(ImageId::new(1), ImageId::new(1));
        assert_ne!(ImageId::new(1), ImageId::new(2));
        // ImageId, EditRevision, and Sequence are distinct types: this would
        // not compile if any accidental interchange were possible:
        // assert_eq!(ImageId::new(1), EditRevision::new(1));
    }
}
