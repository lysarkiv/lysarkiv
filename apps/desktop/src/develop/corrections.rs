//! Publish lens and dynamic range controls to the Develop panel.

use slint::ComponentHandle;

use crate::edits::{self, EditController};
use crate::{AppWindow, DynamicRangeState, LensState, NoiseReductionState};

/// The Lens panel's profile corrections checkbox (#92): on or off, and
/// whether the photo can use it (and why not); and what the collapsed Lens
/// heading says is changed (#204).
pub(crate) fn sync_lens(
    app: &AppWindow,
    edits: &EditController,
    profiles: Option<edits::LensProfiles>,
) {
    let state = app.global::<LensState>();
    let on = edits.profile_corrections();
    state.set_on(on);
    state.set_checked(on);
    state.set_summary(edits.lens_summary().into());
    let reason = edits::lens_profile_unavailable(profiles, edits.process_version());
    state.set_available(reason.is_none());
    state.set_reason(reason.unwrap_or_default().into());
}

/// The Light heading's as-shot dynamic range note (#174), shown for files
/// recording DR 200 % or 400 %.
pub(crate) fn sync_dynamic_range(
    app: &AppWindow,
    edits: &EditController,
    dynamic_range: Option<raw_loader::AsShotDynamicRange>,
) {
    let state = app.global::<DynamicRangeState>();
    let note = edits::dynamic_range_note(dynamic_range, edits.process_version());
    state.set_shown(note.is_some());
    state.set_applied(note.as_ref().is_some_and(|note| note.applied));
    state.set_text(
        note.as_ref()
            .map(|note| note.text.as_str())
            .unwrap_or_default()
            .into(),
    );
    state.set_description(
        note.as_ref()
            .map(|note| note.description.as_str())
            .unwrap_or_default()
            .into(),
    );
}

/// What the collapsed Noise Reduction heading says is changed (#321).
pub(crate) fn sync_noise_reduction(app: &AppWindow, edits: &EditController) {
    app.global::<NoiseReductionState>()
        .set_summary(edits.noise_reduction_summary().into());
}
