//! Which composed frame may replace what is on screen (#28).
//!
//! Every composed frame carries the edit identity it was made for, the view
//! generation it was planned for and its quality. A frame is presented only
//! if it is for the current edit state and is not older than what is shown:
//! a stale edit, an older view, or a draft after a settled frame of the same
//! view are all rejected, so the viewport never steps backwards.

use image_domain::{AdmissionError, FrameIdentity};

use crate::levels::Quality;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PresentationKey {
    pub identity: FrameIdentity,
    pub view_generation: u64,
    pub quality: Quality,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PresentationRejection {
    /// Not the current edit state (exact-current admission, #38).
    NotCurrent(AdmissionError),
    /// Older than the frame on screen.
    Older,
    /// A draft of the view a settled frame already shows.
    DraftAfterSettled,
}

/// Remembers the frame on screen.
#[derive(Clone, Copy, Debug, Default)]
pub struct PresentationGate {
    shown: Option<PresentationKey>,
}

impl PresentationGate {
    pub const fn new() -> Self {
        Self { shown: None }
    }

    pub const fn shown(&self) -> Option<PresentationKey> {
        self.shown
    }

    /// Checks `candidate` against the frame on screen. `admit` is the
    /// session's exact-current admission check.
    pub fn check(
        &self,
        candidate: PresentationKey,
        admit: impl FnOnce(FrameIdentity) -> Result<(), AdmissionError>,
    ) -> Result<(), PresentationRejection> {
        admit(candidate.identity).map_err(PresentationRejection::NotCurrent)?;
        let Some(shown) = self.shown else {
            return Ok(());
        };
        if candidate.identity.image_id == shown.identity.image_id
            && candidate.identity.sequence < shown.identity.sequence
        {
            return Err(PresentationRejection::Older);
        }
        if candidate.view_generation < shown.view_generation {
            return Err(PresentationRejection::Older);
        }
        if candidate.view_generation == shown.view_generation
            && candidate.identity == shown.identity
            && candidate.quality == Quality::Draft
            && shown.quality == Quality::Settled
        {
            return Err(PresentationRejection::DraftAfterSettled);
        }
        Ok(())
    }

    /// Checks `candidate` and records it as shown if it passes.
    pub fn present(
        &mut self,
        candidate: PresentationKey,
        admit: impl FnOnce(FrameIdentity) -> Result<(), AdmissionError>,
    ) -> Result<(), PresentationRejection> {
        self.check(candidate, admit)?;
        self.shown = Some(candidate);
        Ok(())
    }

    /// Forgets the frame on screen (a new image was opened).
    pub fn reset(&mut self) {
        self.shown = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image_domain::{EditRevision, ImageId, Sequence};

    fn key(sequence: u64, generation: u64, quality: Quality) -> PresentationKey {
        PresentationKey {
            identity: FrameIdentity::new(
                ImageId::new(1),
                EditRevision::new(0),
                Sequence::new(sequence),
            ),
            view_generation: generation,
            quality,
        }
    }

    fn current(_: FrameIdentity) -> Result<(), AdmissionError> {
        Ok(())
    }

    #[test]
    fn frames_never_step_backwards() {
        let mut gate = PresentationGate::new();
        gate.present(key(2, 5, Quality::Draft), current)
            .expect("first");
        gate.present(key(2, 5, Quality::Settled), current)
            .expect("settles");
        assert_eq!(
            gate.check(key(2, 5, Quality::Draft), current),
            Err(PresentationRejection::DraftAfterSettled)
        );
        assert_eq!(
            gate.check(key(2, 4, Quality::Settled), current),
            Err(PresentationRejection::Older)
        );
        assert_eq!(
            gate.check(key(1, 6, Quality::Settled), current),
            Err(PresentationRejection::Older)
        );
        // A new view starts with a draft again.
        gate.present(key(2, 6, Quality::Draft), current)
            .expect("new view");
        // So does a new edit of the same view.
        gate.present(key(3, 6, Quality::Settled), current)
            .expect("settled edit");
        gate.present(key(4, 6, Quality::Draft), current)
            .expect("draft of the next edit");
    }

    #[test]
    fn non_current_identities_are_rejected_first() {
        let gate = PresentationGate::new();
        let rejected = gate.check(key(1, 1, Quality::Settled), |_| {
            Err(AdmissionError::NoCurrentRequest)
        });
        assert_eq!(
            rejected,
            Err(PresentationRejection::NotCurrent(
                AdmissionError::NoCurrentRequest
            ))
        );
    }
}
