use std::fmt;

use image_domain::{
    AdmissionError, AdmissionGate, CounterOverflow, Dimensions, DomainError, EditParameters,
    EditRevision, ExposureEv, FrameIdentity, FrameRequest, ImageId, Sequence,
};

pub struct AppState {
    image_id: ImageId,
    revision: EditRevision,
    sequence: Sequence,
    exposure: ExposureEv,
    source_dimensions: Option<Dimensions>,
    output_dimensions: Option<Dimensions>,
    gate: AdmissionGate,
}

impl AppState {
    pub fn new(image_id: ImageId) -> Result<Self, StateError> {
        Ok(Self {
            image_id,
            revision: EditRevision::new(0),
            sequence: Sequence::new(0),
            exposure: ExposureEv::new(0.0)?,
            source_dimensions: None,
            output_dimensions: None,
            gate: AdmissionGate::new(),
        })
    }

    pub fn source_ready(
        &mut self,
        source_dimensions: Dimensions,
        output_dimensions: Dimensions,
    ) -> Result<FrameRequest, StateError> {
        self.source_dimensions = Some(source_dimensions);
        self.output_dimensions = Some(output_dimensions);
        self.advance_sequence()
    }

    pub fn change_exposure(
        &mut self,
        value: f32,
        output_dimensions: Dimensions,
    ) -> Result<Option<FrameRequest>, StateError> {
        let exposure = ExposureEv::new(value)?;
        if exposure == self.exposure || self.source_dimensions.is_none() {
            return Ok(None);
        }
        self.exposure = exposure;
        self.revision = self.revision.next()?;
        self.output_dimensions = Some(output_dimensions);
        self.advance_sequence().map(Some)
    }

    pub fn resize(
        &mut self,
        output_dimensions: Dimensions,
    ) -> Result<Option<FrameRequest>, StateError> {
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

    pub fn exposure(&self) -> ExposureEv {
        self.exposure
    }

    fn advance_sequence(&mut self) -> Result<FrameRequest, StateError> {
        let source_dimensions = self.source_dimensions.ok_or(StateError::SourceNotReady)?;
        let output_dimensions = self.output_dimensions.ok_or(StateError::OutputNotReady)?;
        self.sequence = self.sequence.next()?;
        let identity = FrameIdentity::new(self.image_id, self.revision, self.sequence);
        self.gate.request(identity)?;
        FrameRequest::new(
            identity,
            output_dimensions,
            source_dimensions,
            EditParameters::new(self.exposure),
        )
        .map_err(StateError::Domain)
    }
}

#[derive(Debug)]
pub enum StateError {
    Domain(DomainError),
    Counter(CounterOverflow),
    Admission(AdmissionError),
    SourceNotReady,
    OutputNotReady,
}

impl fmt::Display for StateError {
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

impl std::error::Error for StateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Domain(error) => Some(error),
            Self::Counter(error) => Some(error),
            Self::Admission(error) => Some(error),
            Self::SourceNotReady | Self::OutputNotReady => None,
        }
    }
}

impl From<DomainError> for StateError {
    fn from(error: DomainError) -> Self {
        Self::Domain(error)
    }
}

impl From<CounterOverflow> for StateError {
    fn from(error: CounterOverflow) -> Self {
        Self::Counter(error)
    }
}

impl From<AdmissionError> for StateError {
    fn from(error: AdmissionError) -> Self {
        Self::Admission(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dimensions(width: u32, height: u32) -> Dimensions {
        Dimensions::new(width, height).expect("valid dimensions")
    }

    #[test]
    fn exposure_changes_revision_while_resize_changes_only_sequence() {
        let mut state = AppState::new(ImageId::new(1)).expect("state");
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
        let mut state = AppState::new(ImageId::new(1)).expect("state");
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
    fn unchanged_exposure_does_not_create_a_revision() {
        let mut state = AppState::new(ImageId::new(1)).expect("state");
        state
            .source_ready(dimensions(4000, 3000), dimensions(800, 600))
            .expect("initial");
        assert!(
            state
                .change_exposure(0.0, dimensions(800, 600))
                .expect("unchanged")
                .is_none()
        );
    }
}
