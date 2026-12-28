//! The per-photo edit state machine: live preview, commits, and history.

use image_domain::Geometry;

use crate::error::SettingsError;
use crate::guides::PerspectiveGuides;
use crate::history::{Amended, EditHistory};
use crate::registry::{ControlSpec, Section};
use crate::settings::{
    Adjustments, BlackWhiteAdjustments, DevelopSettings, LutAdjustments, ProfileAdjustments,
    WhiteBalanceAdjustments, sanitized_geometry,
};
use crate::tone_curve::ToneCurveAdjustments;
use crate::transfer::{SettingsTransfer, guides_after};

/// One photo's committed settings, its in-progress live preview, and its
/// undo history.
///
/// Interactive input (a slider drag) updates only the live settings, which
/// the app renders through the existing revisioned exact-current admission
/// path. Releasing the control commits the whole interaction as one history
/// step holding the complete before/after snapshots. Every other action
/// (reset, paste, process update) is likewise exactly one step.
#[derive(Clone, Debug, PartialEq)]
pub struct EditDocument {
    committed: DevelopSettings,
    live: DevelopSettings,
    history: EditHistory,
}

impl EditDocument {
    pub fn new(committed: DevelopSettings, history: EditHistory) -> Self {
        Self {
            live: committed.clone(),
            committed,
            history,
        }
    }

    /// The last committed settings, which are what a catalog persists.
    pub const fn committed(&self) -> &DevelopSettings {
        &self.committed
    }

    /// The settings to render: the committed state plus any uncommitted
    /// interactive preview.
    pub const fn live(&self) -> &DevelopSettings {
        &self.live
    }

    pub const fn history(&self) -> &EditHistory {
        &self.history
    }

    /// Gives the LUT with fingerprint `id` the name `name` in the
    /// committed and live settings and the history, without a step: the
    /// LUT was renamed in the store (#368), and its look is unchanged.
    /// Whether anything changed.
    pub fn rename_lut(&mut self, id: &str, name: &str) -> bool {
        let mut changed = false;
        let mut rename = |settings: &mut DevelopSettings| {
            let lut = &mut settings.adjustments.lut;
            if lut.id.as_deref() == Some(id) && lut.name != name {
                lut.name = name.chars().take(LutAdjustments::MAX_NAME_CHARS).collect();
                changed = true;
            }
        };
        rename(&mut self.committed);
        rename(&mut self.live);
        for entry in self.history.entries_mut() {
            rename(&mut entry.before);
            rename(&mut entry.after);
        }
        changed
    }

    pub fn has_uncommitted_preview(&self) -> bool {
        self.live != self.committed
    }

    /// Updates the live preview of one control without recording history.
    /// Returns the stored (normalized) value.
    pub fn preview(&mut self, control: &ControlSpec, value: f32) -> Result<f32, SettingsError> {
        control.set(&mut self.live.adjustments, value)
    }

    /// Updates the live framing (the crop tool's preview) without recording
    /// history. Values are clamped into range; returns what was stored.
    pub fn preview_geometry(&mut self, geometry: Geometry) -> Result<Geometry, SettingsError> {
        let geometry = sanitized_geometry(geometry)?;
        self.live.adjustments.geometry = geometry;
        Ok(geometry)
    }

    /// Updates the live spots (#131, the spot tool's preview) without
    /// recording history. Spots are clamped into range and capped at
    /// [`image_domain::MAX_SPOTS`]; returns what was stored.
    pub fn preview_spots(&mut self, spots: &[image_domain::Spot]) -> Result<usize, SettingsError> {
        let spots = crate::settings::sanitized_spots(spots)?;
        let count = spots.len();
        self.live.adjustments.spots = spots;
        Ok(count)
    }

    /// Updates the live masks (#198, a mask drag's preview) without
    /// recording history. Masks are sanitised and capped at
    /// [`image_domain::MAX_MASKS`]; returns how many were stored.
    pub fn preview_masks(&mut self, masks: &[crate::Mask]) -> usize {
        self.live.adjustments.masks = crate::masks::sanitized_masks(masks);
        self.live.adjustments.masks.len()
    }

    /// Replaces the masks (#198: an added, edited, reshaped or removed
    /// mask) as one committed step labelled `label`, discarding any
    /// preview. Masks are sanitised and capped as
    /// [`Self::preview_masks`]. Returns `false` when nothing changed.
    pub fn set_masks(&mut self, masks: &[crate::Mask], label: impl Into<String>) -> bool {
        self.live = self.committed.clone();
        self.preview_masks(masks);
        self.commit(label)
    }

    /// Updates the live guided-perspective guides (#136, the crop tool's
    /// preview) without recording history. They are committed with the
    /// crop tool's other changes, as one "Crop" step.
    pub fn preview_guides(&mut self, guides: PerspectiveGuides) {
        self.live.guides = guides;
    }

    /// Turns the photo a quarter turn as one step, discarding any preview.
    /// The guides are kept: they live in the as-shot frame, which a turn
    /// (or a flip) does not change.
    pub fn rotate(&mut self, clockwise: bool) -> bool {
        self.live = self.committed.clone();
        let geometry = &mut self.live.adjustments.geometry;
        if clockwise {
            geometry.rotate_clockwise();
            self.commit("Rotate Right")
        } else {
            geometry.rotate_counter_clockwise();
            self.commit("Rotate Left")
        }
    }

    /// Mirrors the photo left to right as one step, discarding any preview.
    pub fn flip_horizontal(&mut self) -> bool {
        self.live = self.committed.clone();
        self.live.adjustments.geometry.flip();
        self.commit("Flip Horizontal")
    }

    /// Replaces the live white balance without recording history, for
    /// example to start a slider drag from the photo's resolved As Shot
    /// values.
    pub fn preview_white_balance(&mut self, white_balance: WhiteBalanceAdjustments) {
        self.live.adjustments.white_balance = white_balance;
    }

    /// Sets the white balance (a mode or an eyedropper pick) as one step.
    pub fn set_white_balance(
        &mut self,
        white_balance: WhiteBalanceAdjustments,
        label: impl Into<String>,
    ) -> bool {
        self.live = self.committed.clone();
        self.live.adjustments.white_balance = white_balance;
        self.commit(label)
    }

    /// Replaces the black & white settings (#130: the switch, or a filter
    /// preset's mix) as one committed step labelled `label`. Returns `false`
    /// when nothing changed.
    pub fn set_black_white(
        &mut self,
        black_white: BlackWhiteAdjustments,
        label: impl Into<String>,
    ) -> bool {
        self.live = self.committed.clone();
        self.live.adjustments.black_white = black_white;
        self.commit(label)
    }

    /// Replaces the LUT (#81: which LUT, its input or its strength) as one
    /// committed step labelled `label`. Returns `false` when nothing
    /// changed.
    pub fn set_lut(&mut self, lut: LutAdjustments, label: impl Into<String>) -> bool {
        self.live = self.committed.clone();
        self.live.adjustments.lut = lut;
        self.commit(label)
    }

    /// Sets or removes the film recipe as one undoable edit.
    pub fn set_film(
        &mut self,
        film: Option<crate::film::FilmLook>,
        label: impl Into<String>,
    ) -> bool {
        self.live = self.committed.clone();
        self.live.adjustments.film = film;
        self.commit(label)
    }

    /// Replaces the live film recipe (a Film slider drag) without recording
    /// history; [`Self::commit`] or [`Self::set_film`] records it.
    pub fn preview_film(&mut self, film: Option<crate::film::FilmLook>) {
        self.live.adjustments.film = film;
    }

    /// Chooses the camera profile (#254), or none, as one committed step
    /// labelled `label`. Returns `false` when nothing changed.
    pub fn set_profile(&mut self, profile: ProfileAdjustments, label: impl Into<String>) -> bool {
        self.live = self.committed.clone();
        self.live.adjustments.profile = profile.canonical();
        self.commit(label)
    }

    /// Replaces the live Tone Curve (#248: a point or split drag on the
    /// curve) without recording history; [`Self::commit`] records it when
    /// the drag ends. The amounts are clamped and the splits and points
    /// sanitised, as loading would.
    pub fn preview_tone_curve(&mut self, curve: ToneCurveAdjustments) -> Result<(), SettingsError> {
        self.live.adjustments.tone_curve = sanitized_tone_curve(curve)?;
        Ok(())
    }

    /// Replaces the Tone Curve (#248: a point added or removed, a channel
    /// reset) as one committed step labelled `label`, discarding any
    /// preview. Returns `false` when nothing changed.
    pub fn set_tone_curve(
        &mut self,
        curve: ToneCurveAdjustments,
        label: impl Into<String>,
    ) -> Result<bool, SettingsError> {
        let curve = sanitized_tone_curve(curve)?;
        self.live = self.committed.clone();
        self.live.adjustments.tone_curve = curve;
        Ok(self.commit(label))
    }

    /// Sets the post-crop vignette's style (#197) as one committed step,
    /// labelled `Post-Crop Vignette Style: <style>`. Returns `false` when
    /// it already was.
    pub fn set_vignette_style(&mut self, style: image_domain::VignetteStyle) -> bool {
        self.live = self.committed.clone();
        self.live.adjustments.effects.vignette_style = style;
        self.commit(format!("Post-Crop Vignette Style: {}", style.label()))
    }

    /// Turns the lens profile's corrections (#92) on or off as one step,
    /// labelled [`Self::PROFILE_CORRECTIONS`]. Returns `false` when they
    /// already were.
    pub fn set_profile_corrections(&mut self, enabled: bool) -> bool {
        self.live = self.committed.clone();
        self.live.adjustments.geometry.profile_corrections = enabled;
        self.commit(Self::PROFILE_CORRECTIONS)
    }

    /// Commits the live preview as one step labelled `label`. Returns `false`
    /// when the interaction ended where it started.
    pub fn commit(&mut self, label: impl Into<String>) -> bool {
        if !self
            .history
            .commit(label, self.committed.clone(), self.live.clone())
        {
            return false;
        }
        self.committed = self.live.clone();
        true
    }

    /// Commits the interaction on `control` (for example a slider release).
    pub fn commit_control(&mut self, control: &ControlSpec) -> bool {
        self.commit(control.label)
    }

    /// Discards an uncommitted preview.
    pub fn cancel_preview(&mut self) {
        self.live = self.committed.clone();
    }

    /// Resets one control to its default as one step. The photo keeps its
    /// own process version.
    pub fn reset_control(&mut self, control: &ControlSpec) -> bool {
        self.live = self.committed.clone();
        control.reset(&mut self.live.adjustments);
        self.commit(format!("Reset {}", control.label))
    }

    pub fn toggle_section(&mut self, switch: crate::SectionSwitch) -> bool {
        self.live = self.committed.clone();
        let enabled = !self.live.adjustments.section_enabled(switch);
        self.live.adjustments.set_section_enabled(switch, enabled);
        let action = if enabled { "on" } else { "off" };
        self.commit(format!("Turn {action} {}", switch.label()))
    }

    /// Resets every control in a section as one step, keeping the process.
    /// Resetting Crop & Rotate drops the guides too (#136); resetting one
    /// of its sliders keeps them.
    pub fn reset_section(&mut self, section: Section) -> bool {
        self.live = self.committed.clone();
        section.reset(&mut self.live.adjustments);
        if section == Section::Geometry {
            self.live.guides = PerspectiveGuides::default();
        }
        self.commit(format!("Reset {}", section.label()))
    }

    /// Reset Geometry (#169): the crop, aspect, straighten angle, guides,
    /// perspective and manual distortion back to as shot and the lens
    /// profile corrections back on, as one step labelled
    /// [`Self::RESET_GEOMETRY`]. The quarter turns and flip, and every
    /// other section, are kept. Returns `false` when the geometry already
    /// was reset.
    pub fn reset_geometry(&mut self) -> bool {
        self.live = self.committed.clone();
        self.live.adjustments.geometry = self.live.adjustments.geometry.reset_keeping_orientation();
        self.live.guides = PerspectiveGuides::default();
        self.commit(Self::RESET_GEOMETRY)
    }

    /// The undo label of [`Self::reset_geometry`].
    pub const RESET_GEOMETRY: &str = "Reset Geometry";

    /// Full reset (#118): every section back to its defaults under the
    /// latest process, as one step, so the photo renders exactly like a
    /// never-edited one. Whole [`DevelopSettings::default`], not field by
    /// field, so a field added to any section is reset too. The history is
    /// kept: undo restores the previous settings.
    pub fn reset_all(&mut self) -> bool {
        self.live = DevelopSettings::default();
        self.commit("Reset All")
    }

    /// Update to Current Process (#140): moves this photo to
    /// [`crate::ProcessVersion::LATEST`] as one step labelled
    /// [`Self::UPDATE_PROCESS`], keeping every adjustment exactly as
    /// stored and discarding any preview. Returns `false` when the photo is
    /// already on the latest process. Undo restores the old process.
    pub fn update_to_latest_process(&mut self) -> bool {
        self.live = self.committed.clone();
        self.live.process_version = crate::ProcessVersion::LATEST;
        self.commit(Self::UPDATE_PROCESS)
    }

    /// The undo label of [`Self::update_to_latest_process`].
    pub const UPDATE_PROCESS: &str = "Update Process";

    /// The undo label of [`Self::set_profile_corrections`].
    pub const PROFILE_CORRECTIONS: &str = "Profile Corrections";

    /// Applies transferred adjustments (paste, preset, or sync) as one step.
    /// The photo's own process version is never transferred, nor are
    /// guides; the photo keeps its own unless the values they were solved
    /// to change ([`crate::transfer::guides_after`]).
    pub fn apply_adjustments(
        &mut self,
        adjustments: Adjustments,
        label: impl Into<String>,
    ) -> bool {
        self.live = DevelopSettings {
            process_version: self.committed.process_version,
            guides: guides_after(&self.committed, &adjustments),
            adjustments,
        };
        self.commit(label)
    }

    /// Shows `adjustments` as the live preview without recording history
    /// (a preset under the pointer or its Amount being dragged, #188): the
    /// photo keeps its process, and guides follow as
    /// [`Self::apply_adjustments`] would commit them.
    pub fn preview_adjustments(&mut self, adjustments: Adjustments) {
        self.live = DevelopSettings {
            process_version: self.committed.process_version,
            guides: guides_after(&self.committed, &adjustments),
            adjustments,
        };
    }

    /// Pastes or syncs `transfer`'s sections as one step, keeping every
    /// other section and the photo's process version.
    pub fn paste(&mut self, transfer: &SettingsTransfer, label: impl Into<String>) -> bool {
        let adjustments = transfer.apply_to(&self.committed.adjustments);
        self.apply_adjustments(adjustments, label)
    }

    /// Replaces the latest step `seq` (one that [`Self::apply_adjustments`]
    /// committed) by one from the same settings to `adjustments`, labelled
    /// `label`, discarding any preview: a preset's Amount (#188) rescaling
    /// its "Apply Preset" step while it is on top. The process is kept and
    /// guides follow [`crate::transfer::guides_after`], as in the step it
    /// replaces. `None` (and nothing changes) when `seq` is not the latest
    /// step or something can be redone; see [`EditHistory::amend_latest`].
    pub fn amend_latest(
        &mut self,
        seq: u64,
        adjustments: Adjustments,
        label: impl Into<String>,
    ) -> Option<Amended> {
        let before = self
            .history
            .entries()
            .last()
            .filter(|entry| entry.seq == seq)?
            .before
            .clone();
        let after = DevelopSettings {
            process_version: self.committed.process_version,
            guides: guides_after(&before, &adjustments),
            adjustments,
        };
        let amended = self.history.amend_latest(seq, label, after.clone())?;
        self.committed = match amended {
            Amended::Replaced(_) => after,
            Amended::Removed => before,
        };
        self.live = self.committed.clone();
        Some(amended)
    }

    /// The as-shot look for before/after: neutral adjustments under this
    /// photo's own process, keeping its live framing so the view does not
    /// jump when toggling.
    pub fn before(&self) -> DevelopSettings {
        DevelopSettings {
            process_version: self.committed.process_version,
            adjustments: Adjustments {
                geometry: self.live.adjustments.for_render().geometry,
                ..Adjustments::default()
            },
            guides: PerspectiveGuides::default(),
        }
    }

    /// Undoes the step `seq` if it is the one undo would revert: one
    /// photo's part of a multi-photo undo. A photo edited since keeps its
    /// later steps and returns `false`.
    pub fn undo_step(&mut self, seq: u64) -> bool {
        self.history.undo_seq() == Some(seq) && self.undo()
    }

    /// Redoes the step `seq` if it is the one redo would reapply.
    pub fn redo_step(&mut self, seq: u64) -> bool {
        self.history.redo_seq() == Some(seq) && self.redo()
    }

    /// Undoes one step, discarding any uncommitted preview first. Returns
    /// whether the settings changed.
    pub fn undo(&mut self) -> bool {
        self.live = self.committed.clone();
        let Some(entry) = self.history.undo() else {
            return false;
        };
        self.committed = entry.before.clone();
        self.live = self.committed.clone();
        true
    }

    /// Redoes one step, discarding any uncommitted preview first.
    pub fn redo(&mut self) -> bool {
        self.live = self.committed.clone();
        let Some(entry) = self.history.redo() else {
            return false;
        };
        self.committed = entry.after.clone();
        self.live = self.committed.clone();
        true
    }
}

impl Default for EditDocument {
    fn default() -> Self {
        Self::new(DevelopSettings::default(), EditHistory::default())
    }
}

/// The curve as a loaded document would hold it: amounts in range, splits
/// in order, points sanitised.
fn sanitized_tone_curve(
    mut curve: ToneCurveAdjustments,
) -> Result<ToneCurveAdjustments, SettingsError> {
    for value in [
        &mut curve.highlights,
        &mut curve.lights,
        &mut curve.darks,
        &mut curve.shadows,
    ] {
        if !value.is_finite() {
            return Err(SettingsError::NonFiniteValue {
                control: "tone_curve",
            });
        }
        *value = value.clamp(
            image_domain::ParametricCurve::AMOUNT_MIN,
            image_domain::ParametricCurve::AMOUNT_MAX,
        );
    }
    curve.sanitized()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{CONTROLS, ControlId, ProcessVersion, control};

    fn exposure() -> &'static ControlSpec {
        control(ControlId::EXPOSURE.as_str()).expect("exposure")
    }

    fn drag(document: &mut EditDocument, values: &[f32]) -> bool {
        for value in values {
            document.preview(exposure(), *value).expect("preview");
        }
        document.commit_control(exposure())
    }

    #[test]
    fn a_drag_previews_live_and_commits_exactly_one_step() {
        let mut document = EditDocument::default();
        for value in [0.1, 0.4, 0.9, 1.3, 1.5] {
            document.preview(exposure(), value).expect("preview");
            assert_eq!(document.live().adjustments.light.exposure_ev, value);
            assert_eq!(document.committed(), &DevelopSettings::default());
            assert!(document.history().is_empty());
        }
        assert!(document.commit_control(exposure()));
        assert_eq!(document.history().len(), 1);
        assert_eq!(document.committed().adjustments.light.exposure_ev, 1.5);
        assert_eq!(document.history().undo_label(), Some("Exposure"));
    }

    #[test]
    fn a_white_balance_drag_from_as_shot_is_one_custom_step() {
        use crate::WhiteBalanceMode;
        use image_domain::TemperatureTint;

        let temperature = control(ControlId::TEMPERATURE.as_str()).expect("temperature");
        let mut document = EditDocument::default();
        // The drag starts from the photo's as-shot values.
        document.preview_white_balance(WhiteBalanceAdjustments::custom(TemperatureTint::new(
            4402.0, 15.8,
        )));
        for value in [4500.0, 4800.0, 5100.0] {
            document.preview(temperature, value).expect("preview");
        }
        assert!(document.history().is_empty());
        assert!(document.commit_control(temperature));
        assert_eq!(document.history().len(), 1);
        let white_balance = document.committed().adjustments.white_balance;
        assert_eq!(white_balance.mode, WhiteBalanceMode::Custom);
        assert_eq!(
            (white_balance.temperature_k, white_balance.tint),
            (5100.0, 16.0)
        );

        let daylight = WhiteBalanceAdjustments::default().with_mode(WhiteBalanceMode::Daylight);
        assert!(document.set_white_balance(daylight, "White Balance: Daylight"));
        assert!(!document.set_white_balance(daylight, "White Balance: Daylight"));
        assert_eq!(document.history().len(), 2);
        assert!(document.reset_control(temperature));
        assert!(document.committed().adjustments.white_balance.is_as_shot());
        assert!(document.undo());
        assert_eq!(document.committed().adjustments.white_balance, daylight);
    }

    #[test]
    fn a_curve_drag_is_one_step_and_set_tone_curve_skips_no_ops() {
        use crate::CurveChannel;

        let mut document = EditDocument::default();
        let mut curve = ToneCurveAdjustments::default();
        for y in [40.0, 45.0, 52.4] {
            curve
                .set_points(CurveChannel::Rgb, &[[0.0, 0.0], [36.0, y], [255.0, 255.0]])
                .expect("finite");
            document.preview_tone_curve(curve.clone()).expect("preview");
        }
        assert!(document.history().is_empty());
        assert!(document.commit("Tone Curve"));
        assert_eq!(
            document.committed().adjustments.tone_curve.point,
            vec![[0.0, 0.0], [36.0, 52.0], [255.0, 255.0]]
        );

        let committed = document.committed().adjustments.tone_curve.clone();
        assert!(
            !document
                .set_tone_curve(committed, "Tone Curve")
                .expect("set")
        );
        let mut wild = ToneCurveAdjustments {
            darks: 250.0,
            ..ToneCurveAdjustments::default()
        };
        wild.shadow_split = 90.0;
        assert!(document.set_tone_curve(wild, "Tone Curve").expect("set"));
        let curve = &document.committed().adjustments.tone_curve;
        assert_eq!(curve.darks, 100.0);
        assert!(curve.point.is_empty());
        assert_eq!(curve.splits(), [45.0, 50.0, 75.0]);
        let nan = ToneCurveAdjustments {
            lights: f32::NAN,
            ..ToneCurveAdjustments::default()
        };
        assert!(document.preview_tone_curve(nan).is_err());
        assert_eq!(document.history().len(), 2);
        assert!(document.reset_section(Section::ToneCurve));
        assert!(document.committed().adjustments.tone_curve.is_default());
    }

    #[test]
    fn black_white_switches_and_filters_are_one_step_each() {
        use crate::BlackWhiteFilter;

        let red = control(ControlId::BW_RED.as_str()).expect("red");
        let mut document = EditDocument::default();
        let on = BlackWhiteAdjustments {
            enabled: true,
            ..Default::default()
        };
        assert!(document.set_black_white(on.clone(), "Black & White"));
        assert!(!document.set_black_white(on, "Black & White"));
        let filter = BlackWhiteAdjustments::with_filter(BlackWhiteFilter::Yellow);
        assert!(document.set_black_white(filter.clone(), "Black & White: Yellow Filter"));
        assert_eq!(document.history().len(), 2);
        assert_eq!(
            document.history().undo_label(),
            Some("Black & White: Yellow Filter")
        );
        for value in [10.0, 30.0, 55.0] {
            document.preview(red, value).expect("preview");
        }
        assert!(document.commit_control(red));
        assert_eq!(document.history().undo_label(), Some("Red"));
        assert_eq!(document.committed().adjustments.black_white.filter(), None);
        assert!(document.reset_section(Section::BlackWhite));
        assert!(document.committed().adjustments.black_white.is_default());
        assert!(document.undo());
        assert!(document.undo());
        assert_eq!(document.committed().adjustments.black_white, filter);
    }

    #[test]
    fn a_drag_that_returns_to_its_start_records_nothing() {
        let mut document = EditDocument::default();
        assert!(!drag(&mut document, &[1.0, -1.0, 0.0]));
        assert!(document.history().is_empty());
    }

    #[test]
    fn a_reset_is_exactly_one_step_and_keeps_the_process() {
        let mut document = EditDocument::default();
        drag(&mut document, &[2.0]);
        assert!(document.reset_control(exposure()));
        assert_eq!(document.history().len(), 2);
        assert_eq!(document.history().undo_label(), Some("Reset Exposure"));
        assert!(exposure().is_default(&document.committed().adjustments));
        assert_eq!(document.committed().process_version, ProcessVersion::LATEST);
        assert!(!document.reset_control(exposure()), "already at default");
        assert_eq!(document.history().len(), 2);
    }

    #[test]
    fn undo_and_redo_restore_the_exact_settings() {
        let mut document = EditDocument::default();
        drag(&mut document, &[0.5, 1.25]);
        let after_first = document.committed().clone();
        drag(&mut document, &[-0.75, -2.33]);
        let after_second = document.committed().clone();
        document.reset_control(exposure());

        assert!(document.undo());
        assert_eq!(document.committed(), &after_second);
        assert!(document.undo());
        assert_eq!(document.committed(), &after_first);
        assert!(document.undo());
        assert_eq!(document.committed(), &DevelopSettings::default());
        assert!(!document.undo());
        assert!(document.redo());
        assert_eq!(document.live(), &after_first);
        assert!(document.redo());
        assert_eq!(document.live(), &after_second);
    }

    #[test]
    fn a_new_edit_after_undo_drops_the_redo_branch() {
        let mut document = EditDocument::default();
        drag(&mut document, &[1.0]);
        drag(&mut document, &[2.0]);
        document.undo();
        assert!(document.history().can_redo());
        drag(&mut document, &[-1.0]);
        assert!(!document.history().can_redo());
        assert!(!document.redo());
        assert_eq!(document.committed().adjustments.light.exposure_ev, -1.0);
        assert_eq!(document.history().len(), 2);
    }

    #[test]
    fn undo_during_a_drag_discards_the_preview() {
        let mut document = EditDocument::default();
        drag(&mut document, &[1.0]);
        document.preview(exposure(), 3.0).expect("preview");
        assert!(document.has_uncommitted_preview());
        assert!(document.undo());
        assert_eq!(document.live(), &DevelopSettings::default());
        assert!(!document.has_uncommitted_preview());
    }

    #[test]
    fn pasted_adjustments_are_one_step_and_never_carry_a_process() {
        let mut document = EditDocument::default();
        let mut pasted = Adjustments::default();
        for control in CONTROLS {
            control.set(&mut pasted, control.maximum).expect("set");
        }
        let process = document.committed().process_version;
        assert!(document.apply_adjustments(pasted.clone(), "Paste Settings"));
        assert_eq!(document.history().len(), 1);
        assert_eq!(document.committed().adjustments, pasted);
        assert_eq!(document.committed().process_version, process);
    }

    #[test]
    fn full_and_section_resets_are_single_steps() {
        let mut document = EditDocument::default();
        drag(&mut document, &[4.0]);
        assert!(document.reset_section(Section::Light));
        assert_eq!(document.history().undo_label(), Some("Reset Light"));
        document.undo();
        assert!(document.reset_all());
        assert_eq!(document.committed(), &DevelopSettings::default());
        assert_eq!(document.history().len(), 2);
        assert!(!document.update_to_latest_process(), "already latest");
    }

    /// Differs from a never-edited photo in every field of every section,
    /// and in the process.
    fn edited_everywhere() -> DevelopSettings {
        use crate::{CropRect, Geometry, WhiteBalanceMode};

        let mut adjustments = Adjustments::default();
        for control in CONTROLS {
            control.set(&mut adjustments, control.maximum).expect("set");
        }
        adjustments.white_balance = adjustments
            .white_balance
            .with_mode(WhiteBalanceMode::Custom);
        // Setting a mix slider turns black & white on; say so explicitly,
        // since no control maximum covers the flag itself.
        adjustments.black_white.enabled = true;
        // Texture and Clarity (#128) are registry controls, so the loop
        // above already sets them; pin them so the fixture keeps them.
        adjustments.detail.texture = 100.0;
        adjustments.detail.clarity = 100.0;
        // As are Texture ▸ Threshold and Clarity ▸ Size (#172).
        adjustments.detail.texture_threshold = 100.0;
        adjustments.detail.clarity_size = 100.0;
        // Lens ▸ Vignetting's Roundness (#189) is a circle at its maximum,
        // its default.
        adjustments.lens.vignetting_roundness = 0.0;
        // The post-crop vignette's style (#197) is no slider.
        adjustments.effects.vignette_style = image_domain::VignetteStyle::Paint;
        adjustments.film = Some(crate::film::tests::look());
        adjustments.geometry = Geometry {
            crop: Some(CropRect::new(0.1, 0.2, 0.5, 0.4)),
            straighten_degrees: 3.0,
            quarter_turns: 1,
            flip_horizontal: true,
            perspective_vertical: -40.0,
            perspective_horizontal: 15.0,
            distortion: 25.0,
            profile_corrections: false,
        };
        // Spot removal (#131): a heal and a clone.
        adjustments.spots = spots();
        // Masked local adjustments (#198): a linear and a radial mask.
        adjustments.masks = masks();
        // A LUT (#81), every field off its default (the strength control's
        // maximum is its default, so the loop above leaves it there).
        adjustments.lut = lut();
        // A camera profile (#254), chosen from a file.
        adjustments.profile = profile();
        // The Tone Curve's splits and points (#248); the loop above set
        // its region amounts.
        crate::tone_curve::tests::shape_like_preset(&mut adjustments.tone_curve);
        adjustments.set_section_enabled(crate::SectionSwitch::ToneCurve, false);
        DevelopSettings {
            process_version: ProcessVersion::V1,
            adjustments,
            // Guides (#136) are no adjustment, but they are committed state
            // that Reset All drops, so the fixture has them.
            guides: guides(),
        }
    }

    /// A camera profile chosen from a file, both fields set.
    pub(crate) fn profile() -> crate::ProfileAdjustments {
        crate::ProfileAdjustments::from_file("Lysarkiv Synthetic", &"cd".repeat(32))
    }

    /// A LUT reference, every field off its default.
    pub(crate) fn lut() -> crate::LutAdjustments {
        crate::LutAdjustments {
            strength: 40.0,
            ..crate::LutAdjustments::with_lut("ab".repeat(32), "Look", crate::LutInput::FLog2)
        }
    }

    /// A heal and a clone, every field set.
    pub(crate) fn spots() -> Vec<crate::Spot> {
        use crate::{Spot, SpotMode};
        vec![
            Spot {
                mode: SpotMode::Heal,
                x: 0.2,
                y: 0.3,
                source_x: 0.25,
                source_y: 0.35,
                radius: 0.01,
                feather: 0.6,
                opacity: 0.9,
            },
            Spot {
                mode: SpotMode::Clone,
                x: 0.7,
                y: 0.6,
                source_x: 0.65,
                source_y: 0.62,
                radius: 0.02,
                feather: 0.1,
                opacity: 0.8,
            },
        ]
    }

    /// A linear and a radial mask, every field off its default.
    pub(crate) fn masks() -> Vec<crate::Mask> {
        use crate::{Mask, MaskEdits, MaskPoint, MaskShape};
        vec![
            Mask {
                edits: MaskEdits {
                    exposure: -0.5,
                    contrast: 5.0,
                    highlights: -30.0,
                    shadows: -10.0,
                    temperature: 30.0,
                    tint: -12.0,
                    saturation: 20.0,
                    texture: -20.0,
                    clarity: 15.0,
                },
                ..Mask::new(
                    "Sky",
                    MaskShape::Linear {
                        start: MaskPoint::new(0.5, 0.05),
                        end: MaskPoint::new(0.45, 0.4),
                    },
                )
            },
            Mask {
                name: "Face".to_owned(),
                shape: MaskShape::Radial {
                    centre: MaskPoint::new(0.4, 0.6),
                    radius: MaskPoint::new(0.1, 0.15),
                    angle: 20.0,
                    feather: 70.0,
                    roundness: 80.0,
                },
                components: Vec::new(),
                visible: false,
                amount: 60.0,
                invert: true,
                edits: MaskEdits {
                    exposure: 0.3,
                    contrast: 10.0,
                    highlights: -5.0,
                    shadows: 25.0,
                    temperature: -40.0,
                    tint: 8.0,
                    saturation: -15.0,
                    texture: 35.0,
                    clarity: -25.0,
                },
            },
            Mask {
                edits: MaskEdits {
                    exposure: 0.4,
                    contrast: -8.0,
                    highlights: 12.0,
                    shadows: -6.0,
                    temperature: 15.0,
                    tint: -4.0,
                    saturation: -30.0,
                    texture: 10.0,
                    clarity: 5.0,
                },
                ..Mask::new("Brush 1", crate::masks::tests::strokes())
            },
            crate::masks::tests::combined(),
        ]
    }

    /// Two converging verticals over a non-zero base.
    pub(crate) fn guides() -> PerspectiveGuides {
        use crate::{GuideAxis, GuideBase, PerspectiveGuide};
        PerspectiveGuides::new(
            [
                PerspectiveGuide {
                    axis: GuideAxis::Vertical,
                    start: (0.25, 0.9),
                    end: (0.31, 0.1),
                },
                PerspectiveGuide {
                    axis: GuideAxis::Vertical,
                    start: (0.75, 0.9),
                    end: (0.69, 0.1),
                },
            ],
            GuideBase {
                vertical: 5.0,
                horizontal: -5.0,
                straighten_degrees: 1.0,
            },
        )
    }

    /// The `name: value` lines of a pretty `Debug`: every leaf field,
    /// whether or not serde writes it.
    fn leaves(settings: &DevelopSettings) -> Vec<String> {
        format!("{settings:#?}")
            .lines()
            .map(str::trim)
            .filter(|line| line.contains(": ") && !line.ends_with('{') && !line.ends_with('('))
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn the_reset_fixture_differs_from_the_defaults_in_every_field() {
        // Fails when a section gains a field `edited_everywhere` leaves at
        // its default, so the reset test below would not see it: set the
        // new field there too.
        let edited = leaves(&edited_everywhere());
        let defaults = leaves(&DevelopSettings::default());
        assert!(defaults.len() >= 16, "{defaults:?}");
        assert!(
            edited
                .iter()
                .any(|leaf| leaf.starts_with("sharpen_masking: ")),
            "the Detail section (#127) is in the fixture: {edited:?}"
        );
        assert!(
            edited.iter().any(|leaf| leaf.starts_with("axis: Vertical")),
            "the guides (#136) are in the fixture: {edited:?}"
        );
        assert!(
            edited.iter().any(|leaf| leaf.starts_with("source_x: ")),
            "the spots (#131) are in the fixture: {edited:?}"
        );
        assert!(
            edited.iter().any(|leaf| leaf.starts_with("input: FLog2")),
            "the LUT (#81) is in the fixture: {edited:?}"
        );
        for presence in [
            "texture: ",
            "clarity: ",
            "texture_threshold: ",
            "clarity_size: ",
        ] {
            assert!(
                edited.iter().any(|leaf| leaf.starts_with(presence)),
                "Presence (#128) is in the fixture: {edited:?}"
            );
        }
        // A named profile has no unnamed choice (#293), which only a
        // profile without a name has; Reset clears the whole section.
        for leaf in defaults.iter().filter(|leaf| *leaf != "embedded: None,") {
            assert!(
                !edited.contains(leaf),
                "`{leaf}` is the default in the reset fixture"
            );
        }
    }

    #[test]
    fn reset_all_returns_every_field_to_a_never_edited_photo_as_one_undoable_step() {
        let edited = edited_everywhere();
        let mut history = EditHistory::default();
        history.commit("Edits", DevelopSettings::default(), edited.clone());
        let mut document = EditDocument::new(edited.clone(), history);
        assert!(document.reset_all());

        let never_edited = DevelopSettings::default();
        assert_eq!(document.committed(), &never_edited);
        assert_eq!(document.live(), &never_edited);
        assert_eq!(document.committed().encode(), never_edited.encode());
        assert_eq!(document.committed().render_key(), never_edited.render_key());
        for section in Section::ALL {
            assert!(section.is_default(&document.committed().adjustments));
        }
        assert_eq!(document.history().len(), 2, "the history is kept");
        assert_eq!(document.history().undo_label(), Some("Reset All"));
        assert!(!document.reset_all(), "already reset");

        assert!(document.undo());
        assert_eq!(document.committed(), &edited);
        assert!(document.redo());
        assert_eq!(document.committed(), &never_edited);
    }

    #[test]
    fn reset_geometry_resets_only_the_framing_as_one_undoable_step() {
        let edited = edited_everywhere();
        let mut document = EditDocument::new(edited.clone(), EditHistory::default());
        document.preview(exposure(), -1.0).expect("preview");
        assert!(document.reset_geometry());

        let reset = document.committed();
        assert_eq!(
            reset.adjustments.geometry,
            Geometry {
                quarter_turns: 1,
                flip_horizontal: true,
                ..Geometry::default()
            },
            "the turn and flip stay"
        );
        assert!(reset.guides.is_empty());
        assert_eq!(
            Adjustments {
                geometry: edited.adjustments.geometry,
                ..reset.adjustments.clone()
            },
            edited.adjustments,
            "every other section stays, and the preview is dropped"
        );
        assert_eq!(reset.process_version, edited.process_version);
        assert_eq!(document.live(), document.committed());
        assert!(
            Section::Lens.is_default(&Adjustments {
                lens: crate::LensAdjustments::default(),
                ..reset.adjustments.clone()
            }),
            "the profile and Distortion reset; Lens ▸ Vignetting (#189) frames nothing and stays"
        );
        assert_eq!(reset.adjustments.lens, edited.adjustments.lens);
        assert_eq!(document.history().len(), 1);
        assert_eq!(
            document.history().undo_label(),
            Some(EditDocument::RESET_GEOMETRY)
        );
        assert!(!document.reset_geometry(), "already reset");

        assert!(document.undo());
        assert_eq!(document.committed(), &edited);
        assert!(document.redo());
        assert!(document.committed().guides.is_empty());
    }

    #[test]
    fn profile_corrections_toggle_as_one_undoable_step() {
        let mut document = EditDocument::new(DevelopSettings::default(), Default::default());
        assert!(!document.set_profile_corrections(true), "already on");
        assert!(document.set_profile_corrections(false));
        assert!(
            !document
                .committed()
                .adjustments
                .geometry
                .profile_corrections
        );
        assert_eq!(
            document.history().undo_label(),
            Some(EditDocument::PROFILE_CORRECTIONS)
        );
        assert!(document.undo());
        assert!(
            document
                .committed()
                .adjustments
                .geometry
                .profile_corrections
        );
    }

    /// Update to Current Process (#140) keeps every adjustment exactly and
    /// changes only the process, as one undoable step.
    #[test]
    fn updating_the_process_keeps_every_adjustment_as_one_undoable_step() {
        let edited = DevelopSettings {
            process_version: ProcessVersion::V2,
            ..edited_everywhere()
        };
        let mut history = EditHistory::default();
        history.commit("Edits", DevelopSettings::default(), edited.clone());
        let mut document = EditDocument::new(edited.clone(), history);
        document.preview(exposure(), -1.0).expect("preview");
        assert!(document.update_to_latest_process());

        let updated = document.committed().clone();
        assert_eq!(updated.process_version, ProcessVersion::LATEST);
        assert_eq!(
            updated.adjustments, edited.adjustments,
            "the preview is dropped"
        );
        assert_eq!(document.live(), &updated);
        assert_eq!(
            updated.encode(),
            edited.encode().replace(
                "\"process_version\":2,",
                &format!("\"process_version\":{},", ProcessVersion::LATEST.number())
            ),
            "the stored document differs only in its process"
        );
        assert_ne!(updated.render_key(), edited.render_key());
        assert_eq!(document.history().len(), 2);
        assert_eq!(
            document.history().undo_label(),
            Some(EditDocument::UPDATE_PROCESS)
        );
        assert!(!document.update_to_latest_process(), "already current");
        assert_eq!(document.history().len(), 2);

        assert!(document.undo());
        assert_eq!(document.committed(), &edited);
        assert!(document.redo());
        assert_eq!(document.committed(), &updated);
    }

    #[test]
    fn before_is_neutral_under_the_photos_process_with_its_framing() {
        let mut document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V1,
                ..DevelopSettings::default()
            },
            EditHistory::default(),
        );
        drag(&mut document, &[2.0]);
        document.rotate(true);
        let before = document.before();
        assert_eq!(before.process_version, ProcessVersion::V1);
        assert_eq!(before.adjustments.light, Default::default());
        assert_eq!(before.adjustments.geometry.quarter_turns, 1);
        assert_eq!(document.history().len(), 2, "before records nothing");
    }

    #[test]
    fn a_group_step_is_undone_only_while_it_is_the_latest() {
        let mut document = EditDocument::default();
        drag(&mut document, &[1.0]);
        let seq = document.history().undo_seq().expect("seq");
        assert!(!document.redo_step(seq), "nothing to redo");
        assert!(document.undo_step(seq));
        assert!(!document.undo_step(seq), "already undone");
        assert!(document.redo_step(seq));
        drag(&mut document, &[2.0]);
        assert!(!document.undo_step(seq), "edited since");
        assert_eq!(document.committed().adjustments.light.exposure_ev, 2.0);
    }

    #[test]
    fn crop_tool_previews_commit_once_and_cancel_cleanly() {
        let mut document = EditDocument::default();
        let crop = image_domain::CropRect::new(0.1, 0.1, 0.5, 0.5);
        for angle in [1.0, 2.0, 3.0] {
            document
                .preview_geometry(Geometry {
                    crop: Some(crop),
                    straighten_degrees: angle,
                    ..Geometry::default()
                })
                .expect("preview");
        }
        assert!(document.history().is_empty());
        assert_eq!(document.live().adjustments.geometry.straighten_degrees, 3.0);
        document.cancel_preview();
        assert!(document.live().adjustments.geometry.is_default());

        let stored = document
            .preview_geometry(Geometry {
                crop: Some(crop),
                straighten_degrees: 60.0,
                ..Geometry::default()
            })
            .expect("preview");
        assert_eq!(stored.straighten_degrees, 45.0);
        assert!(document.commit("Crop"));
        assert_eq!(document.history().len(), 1);
        assert!(document.rotate(true));
        assert_eq!(document.history().undo_label(), Some("Rotate Right"));
        assert_eq!(document.committed().adjustments.geometry.quarter_turns, 1);
        assert!(document.flip_horizontal());
        assert!(document.reset_section(Section::Geometry));
        assert!(document.committed().adjustments.geometry.is_default());
        assert_eq!(document.history().len(), 4);
        document.undo();
        document.undo();
        document.undo();
        assert_eq!(document.committed().adjustments.geometry.crop, Some(crop));
        assert!(
            document
                .preview_geometry(Geometry {
                    straighten_degrees: f32::NAN,
                    ..Geometry::default()
                })
                .is_err()
        );
    }

    /// Guides (#136) are committed with the crop tool's values as one
    /// step, undone and redone with them, kept by turns, flips and slider
    /// changes, and dropped by the Crop & Rotate reset.
    #[test]
    fn guides_are_one_step_with_the_crop_and_kept_until_reset() {
        let vertical = control(ControlId::PERSPECTIVE_VERTICAL.as_str()).expect("vertical");
        let mut document = EditDocument::default();
        document
            .preview_geometry(Geometry {
                perspective_vertical: -20.0,
                ..Geometry::default()
            })
            .expect("preview");
        document.preview_guides(guides());
        assert!(document.history().is_empty(), "a preview");
        assert!(document.commit("Crop"));
        assert_eq!(document.history().len(), 1);
        assert_eq!(document.committed().guides, guides());
        // Guides that change alone are a step too (a guide moved where it
        // solves the same values).
        document.preview_guides(PerspectiveGuides::default());
        assert!(document.commit("Crop"));
        assert!(document.undo());
        assert_eq!(document.committed().guides, guides());
        assert!(document.undo());
        assert!(document.committed().guides.is_empty());
        assert!(document.redo());
        assert_eq!(document.committed().guides, guides());
        // A cancelled preview drops them.
        document.preview_guides(PerspectiveGuides::default());
        document.cancel_preview();
        assert_eq!(document.live().guides, guides());

        assert!(document.rotate(true));
        assert!(document.flip_horizontal());
        document.preview(vertical, 30.0).expect("preview");
        assert!(document.commit_control(vertical));
        assert!(document.reset_control(vertical));
        assert_eq!(document.committed().guides, guides(), "kept so far");
        document.reset_section(Section::Light);
        assert_eq!(document.committed().guides, guides());
        assert!(document.reset_section(Section::Geometry));
        assert!(document.committed().guides.is_empty());
        assert!(document.undo());
        assert_eq!(document.committed().guides, guides());
        assert!(document.reset_all());
        assert!(document.committed().guides.is_empty());
    }

    /// Guides never travel (#136): a paste keeps the target's own unless it
    /// changes the values they were solved to.
    #[test]
    fn a_paste_keeps_the_targets_guides_unless_it_changes_their_values() {
        let solved = Geometry {
            perspective_vertical: -20.0,
            straighten_degrees: 0.5,
            ..Geometry::default()
        };
        let target = || {
            let mut settings = DevelopSettings::default();
            settings.adjustments.geometry = solved;
            settings.guides = guides();
            EditDocument::new(settings, EditHistory::default())
        };
        let mut source = Adjustments::default();
        source.light.exposure_ev = 1.0;
        source.geometry = Geometry {
            crop: Some(crate::CropRect::new(0.1, 0.1, 0.5, 0.5)),
            ..solved
        };

        // Light only: kept.
        let mut document = target();
        assert!(document.paste(
            &SettingsTransfer::new(source.clone(), [Section::Light]),
            "Paste"
        ));
        assert_eq!(document.committed().guides, guides());
        // Crop & Rotate with the same values and another crop: kept.
        let mut document = target();
        assert!(document.paste(
            &SettingsTransfer::new(source.clone(), [Section::Geometry]),
            "Paste"
        ));
        assert_eq!(
            document.committed().adjustments.geometry.crop,
            source.geometry.crop
        );
        assert_eq!(document.committed().guides, guides());
        // Crop & Rotate with other values: dropped, and undo brings them
        // back.
        source.geometry.perspective_vertical = 10.0;
        let mut document = target();
        assert!(document.paste(
            &SettingsTransfer::new(source.clone(), [Section::Geometry]),
            "Paste"
        ));
        assert!(document.committed().guides.is_empty());
        assert!(document.undo());
        assert_eq!(document.committed().guides, guides());
        // A turn or a flip pasted changes what the values mean: dropped.
        source.geometry = Geometry {
            quarter_turns: 1,
            ..solved
        };
        let mut document = target();
        assert!(document.paste(&SettingsTransfer::new(source, Section::ALL), "Paste"));
        assert!(document.committed().guides.is_empty());
    }

    /// Masks (#198) change as one undoable step each, sanitised; an
    /// unchanged list records nothing; a preview is not committed.
    #[test]
    fn masks_are_set_as_one_step_and_previewed_without_history() {
        let mut document = EditDocument::new(DevelopSettings::default(), EditHistory::default());
        let mut list = masks();
        list[0].amount = 500.0;
        assert!(document.set_masks(&list, "Add Linear Mask"));
        assert_eq!(document.committed().adjustments.masks[0].amount, 100.0);
        assert_eq!(document.committed().adjustments.masks[1], masks()[1]);
        assert!(!document.set_masks(&document.committed().adjustments.masks.clone(), "Same"));
        assert_eq!(document.preview_masks(&vec![masks()[1].clone(); 40]), 16);
        assert!(document.has_uncommitted_preview());
        assert_eq!(document.committed().adjustments.masks.len(), masks().len());
        assert!(document.set_masks(&[], "Remove Masks"));
        assert!(document.committed().adjustments.masks.is_empty());
        assert!(document.undo());
        assert_eq!(document.committed().adjustments.masks.len(), masks().len());
        assert_eq!(document.committed().adjustments.masks[2], masks()[2]);
    }
}
