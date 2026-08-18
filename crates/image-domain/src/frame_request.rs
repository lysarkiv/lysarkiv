//! The validated request that asks for one rendered frame.

use crate::dimensions::Dimensions;
use crate::error::DomainError;
use crate::exposure::EditParameters;
use crate::ids::FrameIdentity;

/// A request to render one frame at a specific identity, output size, and
/// edit state.
///
/// This models only aspect-preserving "fit" framing: it carries the source
/// and output dimensions a renderer needs to compute a fit-to-output
/// transform, and intentionally has no separate crop, stretch, or fill mode.
/// Construction validates that both dimensions' pixel counts are
/// addressable, since a fit computation needs to reason about both.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameRequest {
    identity: FrameIdentity,
    output_dimensions: Dimensions,
    source_dimensions: Dimensions,
    edits: EditParameters,
}

impl FrameRequest {
    /// Validates and constructs a frame request. Fails if either the output
    /// or source dimensions' pixel count is not addressable.
    pub fn new(
        identity: FrameIdentity,
        output_dimensions: Dimensions,
        source_dimensions: Dimensions,
        edits: EditParameters,
    ) -> Result<Self, DomainError> {
        output_dimensions.pixel_count()?;
        source_dimensions.pixel_count()?;
        Ok(Self {
            identity,
            output_dimensions,
            source_dimensions,
            edits,
        })
    }

    pub const fn identity(self) -> FrameIdentity {
        self.identity
    }

    pub const fn output_dimensions(self) -> Dimensions {
        self.output_dimensions
    }

    pub const fn source_dimensions(self) -> Dimensions {
        self.source_dimensions
    }

    pub const fn edits(self) -> EditParameters {
        self.edits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exposure::ExposureEv;
    use crate::ids::{EditRevision, ImageId, Sequence};

    fn identity() -> FrameIdentity {
        FrameIdentity::new(ImageId::new(1), EditRevision::new(0), Sequence::new(0))
    }

    fn edits() -> EditParameters {
        EditParameters::new(ExposureEv::new(0.0).expect("valid exposure"))
    }

    #[test]
    fn accepts_valid_request_and_exposes_accessors() {
        let output = Dimensions::new(100, 50).expect("valid dimensions");
        let source = Dimensions::new(4000, 2000).expect("valid dimensions");
        let request =
            FrameRequest::new(identity(), output, source, edits()).expect("valid request");
        assert_eq!(request.identity(), identity());
        assert_eq!(request.output_dimensions(), output);
        assert_eq!(request.source_dimensions(), source);
        assert_eq!(request.edits(), edits());
    }
}
