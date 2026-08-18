//! An exact-current admission gate for frame identities.
//!
//! The gate remembers the most recently *requested* [`FrameIdentity`] and
//! only admits a result whose identity matches it exactly. This lets a
//! renderer or scheduler discard stale results from a superseded image,
//! revision, or interaction sequence without racing on shared mutable state.

use std::fmt;

use crate::ids::FrameIdentity;

/// Why a frame identity was not admitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdmissionError {
    /// No request has been recorded yet, so nothing can be current.
    NoCurrentRequest,
    /// The identity belongs to a different image than the current request.
    ObsoleteImage,
    /// The identity's revision is older than the current request's.
    ObsoleteRevision,
    /// The identity's sequence is older than the current request's, within
    /// the same image and revision.
    ObsoleteSequence,
    /// The identity is newer than the current request, so it was never
    /// requested by this gate.
    FutureSequence,
}

impl fmt::Display for AdmissionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::NoCurrentRequest => "no current frame request has been recorded",
            Self::ObsoleteImage => "frame belongs to an obsolete image",
            Self::ObsoleteRevision => "frame belongs to an obsolete edit revision",
            Self::ObsoleteSequence => "frame belongs to an obsolete request sequence",
            Self::FutureSequence => "frame was not requested by the current admission gate",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for AdmissionError {}

/// Records the current requested [`FrameIdentity`] and admits only an exact
/// match to it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AdmissionGate {
    current: Option<FrameIdentity>,
}

impl AdmissionGate {
    pub const fn new() -> Self {
        Self { current: None }
    }

    /// Records `identity` as the current request.
    ///
    /// Fails if `identity` would move backwards for the same image: an
    /// older revision, or an equal-or-older sequence within the same
    /// revision. A request for a different image always replaces the
    /// current one, since a new image resets monotonicity.
    pub fn request(&mut self, identity: FrameIdentity) -> Result<(), AdmissionError> {
        if let Some(current) = self.current
            && identity.image_id == current.image_id
        {
            if identity.revision < current.revision {
                return Err(AdmissionError::ObsoleteRevision);
            }
            if identity.revision == current.revision && identity.sequence <= current.sequence {
                return Err(AdmissionError::ObsoleteSequence);
            }
        }
        self.current = Some(identity);
        Ok(())
    }

    /// Admits `identity` only if it exactly matches the current request.
    pub fn admit(&self, identity: FrameIdentity) -> Result<(), AdmissionError> {
        let Some(current) = self.current else {
            return Err(AdmissionError::NoCurrentRequest);
        };
        if identity.image_id != current.image_id {
            return Err(AdmissionError::ObsoleteImage);
        }
        if identity.revision < current.revision {
            return Err(AdmissionError::ObsoleteRevision);
        }
        if identity.revision > current.revision || identity.sequence > current.sequence {
            return Err(AdmissionError::FutureSequence);
        }
        if identity.sequence < current.sequence {
            return Err(AdmissionError::ObsoleteSequence);
        }
        Ok(())
    }

    /// The currently requested identity, if any.
    pub const fn current(&self) -> Option<FrameIdentity> {
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{EditRevision, ImageId, Sequence};

    fn identity(image: u64, revision: u64, sequence: u64) -> FrameIdentity {
        FrameIdentity::new(
            ImageId::new(image),
            EditRevision::new(revision),
            Sequence::new(sequence),
        )
    }

    #[test]
    fn admit_without_a_request_is_rejected() {
        let gate = AdmissionGate::new();
        assert_eq!(
            gate.admit(identity(1, 0, 0)),
            Err(AdmissionError::NoCurrentRequest)
        );
    }

    #[test]
    fn admits_exact_match_to_current_request() {
        let mut gate = AdmissionGate::new();
        gate.request(identity(1, 0, 0)).expect("first request");
        assert_eq!(gate.admit(identity(1, 0, 0)), Ok(()));
    }

    #[test]
    fn rejects_obsolete_image_revision_and_sequence_on_admit() {
        let mut gate = AdmissionGate::new();
        gate.request(identity(1, 2, 3)).expect("request");
        assert_eq!(
            gate.admit(identity(2, 2, 3)),
            Err(AdmissionError::ObsoleteImage)
        );
        assert_eq!(
            gate.admit(identity(1, 1, 3)),
            Err(AdmissionError::ObsoleteRevision)
        );
        assert_eq!(
            gate.admit(identity(1, 2, 2)),
            Err(AdmissionError::ObsoleteSequence)
        );
    }

    #[test]
    fn rejects_future_identity_never_requested() {
        let mut gate = AdmissionGate::new();
        gate.request(identity(1, 2, 3)).expect("request");
        assert_eq!(
            gate.admit(identity(1, 3, 0)),
            Err(AdmissionError::FutureSequence)
        );
        assert_eq!(
            gate.admit(identity(1, 2, 4)),
            Err(AdmissionError::FutureSequence)
        );
    }

    #[test]
    fn request_enforces_monotonic_revision_and_sequence_for_same_image() {
        let mut gate = AdmissionGate::new();
        gate.request(identity(1, 2, 3)).expect("first request");
        assert_eq!(
            gate.request(identity(1, 1, 9)),
            Err(AdmissionError::ObsoleteRevision)
        );
        assert_eq!(
            gate.request(identity(1, 2, 3)),
            Err(AdmissionError::ObsoleteSequence)
        );
        assert_eq!(
            gate.request(identity(1, 2, 2)),
            Err(AdmissionError::ObsoleteSequence)
        );
        assert_eq!(gate.request(identity(1, 2, 4)), Ok(()));
        assert_eq!(gate.current(), Some(identity(1, 2, 4)));
    }

    #[test]
    fn request_for_a_different_image_resets_monotonicity() {
        let mut gate = AdmissionGate::new();
        gate.request(identity(1, 5, 5)).expect("first request");
        assert_eq!(gate.request(identity(2, 0, 0)), Ok(()));
        assert_eq!(gate.current(), Some(identity(2, 0, 0)));
    }
}
