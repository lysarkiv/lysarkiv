use crate::{
    AdmissionError, AdmissionGate, CounterOverflow, Dimensions, DomainError, EditParameters,
    EditRevision, ExposureEv, FrameIdentity, FrameRequest, ImageId, Sequence,
};
use std::fmt;

/// Request and admission state for one selected image.
pub struct FrameSession {
    image_id: ImageId,
    revision: EditRevision,
    sequence: Sequence,
    edits: EditParameters,
    source_dimensions: Option<Dimensions>,
    output_dimensions: Option<Dimensions>,
    gate: AdmissionGate,
}

impl FrameSession {
    pub fn new(image_id: ImageId) -> Result<Self, FrameSessionError> {
        Self::with_exposure(image_id, ExposureEv::new(0.0)?)
    }

    pub fn with_exposure(
        image_id: ImageId,
        exposure: ExposureEv,
    ) -> Result<Self, FrameSessionError> {
        Ok(Self::with_edits(image_id, EditParameters::new(exposure)))
    }

    /// Starts a session from persisted edits without inventing a revision:
    /// the first request uses revision zero.
    pub fn with_edits(image_id: ImageId, edits: EditParameters) -> Self {
        Self {
            image_id,
            revision: EditRevision::new(0),
            sequence: Sequence::new(0),
            edits,
            source_dimensions: None,
            output_dimensions: None,
            gate: AdmissionGate::new(),
        }
    }

    pub fn source_ready(
        &mut self,
        source_dimensions: Dimensions,
        output_dimensions: Dimensions,
    ) -> Result<FrameRequest, FrameSessionError> {
        self.source_dimensions = Some(source_dimensions);
        self.output_dimensions = Some(output_dimensions);
        self.advance_sequence()
    }

    pub fn change_exposure(
        &mut self,
        value: f32,
        output_dimensions: Dimensions,
    ) -> Result<Option<FrameRequest>, FrameSessionError> {
        let exposure = ExposureEv::new(value)?;
        self.change_edits(
            EditParameters::with_process(self.edits.process, exposure),
            output_dimensions,
        )
    }

    /// Replaces the complete edit state. Any difference, including a
    /// process-version change, advances the edit revision exactly once;
    /// identical edits are a no-op.
    pub fn change_edits(
        &mut self,
        edits: EditParameters,
        output_dimensions: Dimensions,
    ) -> Result<Option<FrameRequest>, FrameSessionError> {
        if edits == self.edits {
            return Ok(None);
        }
        self.edits = edits;
        self.revision = self.revision.next()?;
        self.output_dimensions = Some(output_dimensions);
        if self.source_dimensions.is_none() {
            return Ok(None);
        }
        self.advance_sequence().map(Some)
    }

    pub fn resize(
        &mut self,
        output_dimensions: Dimensions,
    ) -> Result<Option<FrameRequest>, FrameSessionError> {
        if self.source_dimensions.is_none() || self.output_dimensions == Some(output_dimensions) {
            return Ok(None);
        }
        self.output_dimensions = Some(output_dimensions);
        self.advance_sequence().map(Some)
    }

    pub fn admit(&self, identity: FrameIdentity) -> Result<(), AdmissionError> {
        self.gate.admit(identity)
    }

    pub fn current_identity(&self) -> Option<FrameIdentity> {
        self.gate.current()
    }

    pub const fn image_id(&self) -> ImageId {
        self.image_id
    }

    pub const fn exposure(&self) -> ExposureEv {
        self.edits.exposure
    }

    pub const fn edits(&self) -> EditParameters {
        self.edits
    }

    fn advance_sequence(&mut self) -> Result<FrameRequest, FrameSessionError> {
        let source_dimensions = self
            .source_dimensions
            .ok_or(FrameSessionError::SourceNotReady)?;
        let output_dimensions = self
            .output_dimensions
            .ok_or(FrameSessionError::OutputNotReady)?;
        self.sequence = self.sequence.next()?;
        let identity = FrameIdentity::new(self.image_id, self.revision, self.sequence);
        self.gate.request(identity)?;
        FrameRequest::new(identity, output_dimensions, source_dimensions, self.edits)
            .map_err(FrameSessionError::Domain)
    }
}

#[derive(Debug)]
pub enum FrameSessionError {
    Domain(DomainError),
    Counter(CounterOverflow),
    Admission(AdmissionError),
    SourceNotReady,
    OutputNotReady,
}

impl fmt::Display for FrameSessionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Domain(error) => write!(formatter, "{error}"),
            Self::Counter(error) => write!(formatter, "{error}"),
            Self::Admission(error) => write!(formatter, "{error}"),
            Self::SourceNotReady => write!(formatter, "RAW source is not ready"),
            Self::OutputNotReady => write!(formatter, "viewport dimensions are not ready"),
        }
    }
}

impl std::error::Error for FrameSessionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Domain(error) => Some(error),
            Self::Counter(error) => Some(error),
            Self::Admission(error) => Some(error),
            Self::SourceNotReady | Self::OutputNotReady => None,
        }
    }
}

impl From<DomainError> for FrameSessionError {
    fn from(error: DomainError) -> Self {
        Self::Domain(error)
    }
}

impl From<CounterOverflow> for FrameSessionError {
    fn from(error: CounterOverflow) -> Self {
        Self::Counter(error)
    }
}

impl From<AdmissionError> for FrameSessionError {
    fn from(error: AdmissionError) -> Self {
        Self::Admission(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProcessVersion;

    fn dimensions(width: u32, height: u32) -> Dimensions {
        Dimensions::new(width, height).expect("valid dimensions")
    }

    #[test]
    fn exposure_changes_revision_while_resize_changes_only_sequence() {
        let mut state = FrameSession::new(ImageId::new(1)).expect("state");
        let initial = state
            .source_ready(dimensions(4000, 3000), dimensions(800, 600))
            .expect("initial");
        assert_eq!(initial.identity().revision, EditRevision::new(0));

        let exposed = state
            .change_exposure(0.5, dimensions(800, 600))
            .expect("change")
            .expect("request");
        assert_eq!(exposed.identity().revision, EditRevision::new(1));
        assert!(exposed.identity().sequence > initial.identity().sequence);

        let resized = state
            .resize(dimensions(900, 600))
            .expect("resize")
            .expect("request");
        assert_eq!(resized.identity().revision, EditRevision::new(1));
        assert!(resized.identity().sequence > exposed.identity().sequence);
    }

    #[test]
    fn stale_result_never_matches_current_request() {
        let mut state = FrameSession::new(ImageId::new(1)).expect("state");
        let stale = state
            .source_ready(dimensions(4000, 3000), dimensions(800, 600))
            .expect("initial");
        let current = state
            .change_exposure(1.0, dimensions(800, 600))
            .expect("change")
            .expect("request");

        assert_eq!(
            state.admit(stale.identity()),
            Err(AdmissionError::ObsoleteRevision)
        );
        assert_eq!(state.admit(current.identity()), Ok(()));
    }

    #[test]
    fn exposure_can_change_before_source_is_ready() {
        let mut state = FrameSession::new(ImageId::new(1)).expect("state");
        assert!(
            state
                .change_exposure(1.25, dimensions(800, 600))
                .expect("change")
                .is_none()
        );
        let initial = state
            .source_ready(dimensions(4000, 3000), dimensions(800, 600))
            .expect("initial");
        assert_eq!(initial.edits().exposure.stops(), 1.25);
        assert_eq!(initial.identity().revision, EditRevision::new(1));
    }

    #[test]
    fn persisted_exposure_initializes_first_request_without_fake_revision() {
        let exposure = ExposureEv::new(-1.5).expect("exposure");
        let mut state = FrameSession::with_exposure(ImageId::new(7), exposure).expect("state");
        let initial = state
            .source_ready(dimensions(4000, 3000), dimensions(800, 600))
            .expect("initial");
        assert_eq!(initial.edits().exposure, exposure);
        assert_eq!(initial.identity().revision, EditRevision::new(0));
    }

    #[test]
    fn complete_edit_changes_advance_one_revision_and_carry_the_process() {
        let mut state = FrameSession::new(ImageId::new(3)).expect("state");
        state
            .source_ready(dimensions(4000, 3000), dimensions(800, 600))
            .expect("initial");
        let edits = EditParameters::with_process(
            ProcessVersion::LATEST,
            ExposureEv::new(2.0).expect("exposure"),
        );
        let request = state
            .change_edits(edits, dimensions(800, 600))
            .expect("change")
            .expect("request");
        assert_eq!(request.identity().revision, EditRevision::new(1));
        assert_eq!(request.edits(), edits);
        assert_eq!(request.edits().process, ProcessVersion::LATEST);
        assert!(
            state
                .change_edits(edits, dimensions(800, 600))
                .expect("unchanged")
                .is_none()
        );
        assert_eq!(state.edits(), edits);
    }
}
