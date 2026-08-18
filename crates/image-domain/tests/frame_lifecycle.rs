//! Integration test exercising the public API surface end to end: building
//! a validated frame request, advancing identity, and running it through
//! the admission gate.

use image_domain::{
    AdmissionError, AdmissionGate, Dimensions, EditParameters, EditRevision, ExposureEv,
    FrameIdentity, FrameRequest, ImageId, Sequence, WorkingLinearRgb,
};

#[test]
fn frame_request_lifecycle_through_the_admission_gate() {
    let image_id = ImageId::new(42);
    let revision = EditRevision::new(0);
    let sequence = Sequence::new(0);
    let identity = FrameIdentity::new(image_id, revision, sequence);

    let output = Dimensions::new(200, 100).expect("valid output dimensions");
    let source = Dimensions::new(4000, 2000).expect("valid source dimensions");
    let edits = EditParameters::new(ExposureEv::new(0.5).expect("valid exposure"));
    let request = FrameRequest::new(identity, output, source, edits).expect("valid request");

    let mut gate = AdmissionGate::new();
    gate.request(request.identity()).expect("first request");
    assert_eq!(gate.admit(request.identity()), Ok(()));

    // A superseded interaction sequence within the same revision is
    // rejected as obsolete, never silently accepted.
    let next_sequence = sequence.next().expect("sequence advances");
    let superseding = FrameIdentity::new(image_id, revision, next_sequence);
    gate.request(superseding).expect("newer request");
    assert_eq!(
        gate.admit(request.identity()),
        Err(AdmissionError::ObsoleteSequence)
    );
    assert_eq!(gate.admit(superseding), Ok(()));

    // A new edit revision must advance the counter explicitly; wrapping is
    // never silently allowed to happen.
    let next_revision = revision.next().expect("revision advances");
    assert!(next_revision > revision);

    // WorkingLinearRgb carries the developed pixels for this frame's output
    // dimensions and produces a stable checksum for identical content.
    let pixel_count = output.pixel_count().expect("addressable pixel count");
    let pixels = vec![[0.2_f32, 0.3, 0.4]; pixel_count];
    let working = WorkingLinearRgb::new(output, pixels.clone()).expect("valid working image");
    let repeated = WorkingLinearRgb::new(output, pixels).expect("valid working image");
    assert_eq!(working.checksum(), repeated.checksum());
    assert_eq!(working.pixel_count(), pixel_count);
}
