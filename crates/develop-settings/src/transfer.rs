//! Copy, paste and sync of develop settings between photos (#58).
//!
//! Guided perspective's guides (#136) never travel: they trace what one
//! photo shows. Only the values they solved (Vertical, Horizontal and the
//! straighten angle, in Crop & Rotate) do. A paste that changes the
//! values a target's guides were solved to leaves those guides describing
//! a correction the photo no longer has, so it drops them
//! ([`guides_after`]).

use crate::guides::PerspectiveGuides;
use crate::registry::Section;
use crate::settings::{Adjustments, DevelopSettings};

/// Settings taken from one photo to paste or sync onto others: its
/// adjustments and the sections chosen to transfer.
///
/// A transfer never carries a process version. Each target keeps its own
/// process ([`crate::EditDocument::apply_adjustments`]), so pasting from a
/// photo under a newer process does not silently re-render the target.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsTransfer {
    adjustments: Adjustments,
    sections: Vec<Section>,
}

impl SettingsTransfer {
    /// `sections` of `adjustments`, in panel order and without duplicates.
    pub fn new(adjustments: Adjustments, sections: impl IntoIterator<Item = Section>) -> Self {
        let chosen: Vec<Section> = sections.into_iter().collect();
        let sections = Section::ALL
            .into_iter()
            .filter(|section| chosen.contains(section))
            .collect();
        Self {
            adjustments,
            sections,
        }
    }

    /// The sections copy and sync choose until the user changes them.
    pub fn default_sections() -> Vec<Section> {
        Section::ALL
            .into_iter()
            .filter(|section| section.copied_by_default())
            .collect()
    }

    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    pub const fn adjustments(&self) -> &Adjustments {
        &self.adjustments
    }

    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }

    /// `target` with the transferred sections replaced and every other
    /// section kept.
    pub fn apply_to(&self, target: &Adjustments) -> Adjustments {
        let mut adjustments = target.clone();
        for section in &self.sections {
            section.copy(&self.adjustments, &mut adjustments);
            for switch in crate::SectionSwitch::for_transfer(*section) {
                adjustments.set_section_enabled(switch, self.adjustments.section_enabled(switch));
            }
        }
        adjustments
    }
}

/// The guides `target` keeps when its adjustments become `adjustments`
/// by a paste, sync or preset: its own, unless the framing the guides were
/// solved in changed (Vertical, Horizontal, straighten, distortion, the
/// quarter turns or the flip; a crop alone keeps them). The source's guides
/// never come along.
pub fn guides_after(target: &DevelopSettings, adjustments: &Adjustments) -> PerspectiveGuides {
    let before = target.adjustments.geometry;
    let after = image_domain::Geometry {
        crop: before.crop,
        ..adjustments.geometry
    };
    if after == before {
        target.guides.clone()
    } else {
        PerspectiveGuides::default()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use image_domain::{CropRect, Geometry};

    use super::*;
    use crate::{
        BlackWhiteFilter, CONTROLS, DevelopSettings, EditDocument, ProcessVersion, WhiteBalanceMode,
    };

    /// Every control at its maximum and a non-default framing: differs
    /// from the defaults in every section.
    pub(crate) fn edited() -> Adjustments {
        let mut adjustments = Adjustments::default();
        for control in CONTROLS {
            control.set(&mut adjustments, control.maximum).expect("set");
        }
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
        adjustments.spots = crate::document::tests::spots();
        adjustments.masks = crate::document::tests::masks();
        adjustments.lut = crate::document::tests::lut();
        adjustments.film = Some(crate::film::tests::look());
        adjustments.profile = crate::document::tests::profile();
        crate::tone_curve::tests::shape_like_preset(&mut adjustments.tone_curve);
        adjustments
    }

    #[test]
    fn copying_every_section_transfers_every_adjustment() {
        // Fails when a section gains a value that `Section::copy` misses.
        let transfer = SettingsTransfer::new(edited(), Section::ALL);
        assert_eq!(transfer.apply_to(&Adjustments::default()), edited());
        // Including the Detail section's sharpening (#127).
        let detail = SettingsTransfer::new(edited(), [Section::Detail]);
        assert_eq!(
            detail.apply_to(&Adjustments::default()).detail.sharpening(),
            image_domain::SharpeningControls {
                amount: 150.0,
                radius: 3.0,
                detail: 100.0,
                masking: 100.0
            }
        );
        // And its Presence controls, Texture and Clarity (#128) with
        // Texture ▸ Threshold and Clarity ▸ Size (#172).
        assert_eq!(
            detail.apply_to(&Adjustments::default()).detail.presence(),
            image_domain::PresenceControls {
                texture: 100.0,
                clarity: 100.0,
                texture_threshold: 100.0,
                clarity_size: 100.0
            }
        );
        for section in Section::ALL {
            assert!(!section.is_default(&edited()), "{section:?}");
        }
    }

    #[test]
    fn only_the_chosen_sections_are_transferred() {
        for chosen in Section::ALL {
            let transfer = SettingsTransfer::new(edited(), [chosen]);
            let pasted = transfer.apply_to(&Adjustments::default());
            for section in Section::ALL {
                assert_eq!(
                    section.is_default(&pasted),
                    section != chosen,
                    "{chosen:?} pasted into {section:?}"
                );
            }
        }
        let nothing = SettingsTransfer::new(edited(), []);
        assert!(nothing.is_empty());
        assert_eq!(
            nothing.apply_to(&Adjustments::default()),
            Adjustments::default()
        );
    }

    #[test]
    fn crop_is_opt_in_and_sections_keep_panel_order() {
        let defaults = SettingsTransfer::default_sections();
        assert!(!defaults.contains(&Section::Geometry));
        assert!(defaults.contains(&Section::Light));
        let transfer = SettingsTransfer::new(
            edited(),
            [Section::Geometry, Section::Light, Section::Geometry],
        );
        assert_eq!(transfer.sections(), &[Section::Light, Section::Geometry]);
        let pasted =
            SettingsTransfer::new(edited(), defaults.clone()).apply_to(&Adjustments::default());
        assert!(Section::Geometry.is_default(&pasted));
        // Lens corrections (#92) travel by default; they live beside the
        // crop in the geometry.
        assert!(defaults.contains(&Section::Lens));
        assert_eq!(pasted.geometry.distortion, edited().geometry.distortion);
        assert!(!pasted.geometry.profile_corrections);
        for section in Section::ALL {
            assert_eq!(Section::from_id(section.id()), Some(section));
        }
        assert_eq!(Section::from_id("nope"), None);
    }

    #[test]
    fn spots_are_opt_in_and_travel_whole_in_the_sensor_frame() {
        // Dust sits on the sensor (#131): a paste puts the same spots on
        // the same stored-frame points of the target, replacing its own.
        assert!(!Section::Spots.copied_by_default());
        assert!(!SettingsTransfer::default_sections().contains(&Section::Spots));
        let mut target = Adjustments {
            spots: vec![crate::document::tests::spots()[1]],
            ..Adjustments::default()
        };
        let pasted = SettingsTransfer::new(edited(), [Section::Spots]).apply_to(&target);
        assert_eq!(pasted.spots, edited().spots);
        let kept =
            SettingsTransfer::new(edited(), SettingsTransfer::default_sections()).apply_to(&target);
        assert_eq!(kept.spots, target.spots, "not copied unless ticked");
        Section::Spots.reset(&mut target);
        assert!(target.spots.is_empty());
    }

    #[test]
    fn white_balance_copies_its_mode_so_per_photo_modes_resolve_on_the_target() {
        let target = edited();
        assert_eq!(target.white_balance.mode, WhiteBalanceMode::Custom);
        for mode in [WhiteBalanceMode::AsShot, WhiteBalanceMode::Auto] {
            let mut source = Adjustments::default();
            source.white_balance = source.white_balance.with_mode(mode);
            let pasted =
                SettingsTransfer::new(source.clone(), [Section::WhiteBalance]).apply_to(&target);
            assert_eq!(pasted.white_balance, source.white_balance, "{mode:?}");
            assert_eq!(pasted.light, target.light, "other sections untouched");
        }
        let custom = SettingsTransfer::new(target.clone(), [Section::WhiteBalance])
            .apply_to(&Adjustments::default());
        assert_eq!(custom.white_balance, target.white_balance);
    }

    #[test]
    fn black_white_copies_whether_it_is_on_with_its_mix() {
        // A colour source pastes colour: its kept mix and its off switch
        // both travel, so a black and white target turns back to colour.
        let target = edited();
        assert!(target.black_white.enabled);
        let colour = Adjustments {
            black_white: crate::BlackWhiteAdjustments {
                enabled: false,
                ..crate::BlackWhiteAdjustments::with_filter(BlackWhiteFilter::Red)
            },
            ..Adjustments::default()
        };
        let pasted = SettingsTransfer::new(colour.clone(), [Section::BlackWhite]).apply_to(&target);
        assert_eq!(pasted.black_white, colour.black_white);
        assert_eq!(pasted.color, target.color, "other sections untouched");
        // A black and white source turns a colour target grey.
        let grey = Adjustments {
            black_white: crate::BlackWhiteAdjustments::with_filter(BlackWhiteFilter::Green),
            ..Adjustments::default()
        };
        let pasted = SettingsTransfer::new(grey.clone(), SettingsTransfer::default_sections())
            .apply_to(&Adjustments::default());
        assert_eq!(pasted.black_white.filter(), Some(BlackWhiteFilter::Green));
        assert!(pasted.black_white.enabled);
        assert!(Section::BlackWhite.copied_by_default());
        // Neutral but on is not the section default.
        let mut neutral = Adjustments::default();
        neutral.black_white.enabled = true;
        assert!(!Section::BlackWhite.is_default(&neutral));
        Section::BlackWhite.reset(&mut neutral);
        assert_eq!(neutral, Adjustments::default());
    }

    #[test]
    fn a_paste_keeps_the_targets_process_and_is_one_step() {
        let mut target = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V1,
                adjustments: Adjustments::default(),
                ..DevelopSettings::default()
            },
            Default::default(),
        );
        let transfer = SettingsTransfer::new(edited(), Section::ALL);
        assert!(target.paste(&transfer, "Paste Settings"));
        assert_eq!(target.committed().process_version, ProcessVersion::V1);
        assert_eq!(target.committed().adjustments, edited());
        assert_eq!(target.history().len(), 1);
        assert!(!target.paste(&transfer, "Paste Settings"), "no change");
    }
}
