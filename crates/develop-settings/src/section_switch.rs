use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::{Adjustments, Section, controls_in};

/// A switchable heading in the Develop panel. Some transfer sections
/// contain several headings, and Colour includes the nested Colour Mixer.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionSwitch {
    WhiteBalance,
    Light,
    Color,
    ToneCurve,
    ColorGrading,
    BlackWhite,
    Lut,
    Sharpening,
    Presence,
    NoiseReduction,
    Transform,
    Lens,
    Effects,
    Calibration,
    Profile,
}

impl SectionSwitch {
    pub const ALL: [Self; 15] = [
        Self::WhiteBalance,
        Self::Light,
        Self::Color,
        Self::ToneCurve,
        Self::ColorGrading,
        Self::BlackWhite,
        Self::Lut,
        Self::Sharpening,
        Self::Presence,
        Self::NoiseReduction,
        Self::Transform,
        Self::Lens,
        Self::Effects,
        Self::Calibration,
        Self::Profile,
    ];

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|switch| switch.id() == id)
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Sharpening => "sharpening",
            Self::Presence => "presence",
            Self::NoiseReduction => "noise_reduction",
            Self::Transform => "transform",
            _ => self.section().id(),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Sharpening => "Sharpening",
            Self::Presence => "Presence",
            Self::NoiseReduction => "Noise Reduction",
            Self::Transform => "Transform",
            _ => self.section().label(),
        }
    }

    const fn section(self) -> Section {
        match self {
            Self::WhiteBalance => Section::WhiteBalance,
            Self::Light => Section::Light,
            Self::Color => Section::Color,
            Self::ToneCurve => Section::ToneCurve,
            Self::ColorGrading => Section::ColorGrading,
            Self::BlackWhite => Section::BlackWhite,
            Self::Lut => Section::Lut,
            Self::Sharpening | Self::Presence | Self::NoiseReduction => Section::Detail,
            Self::Transform => Section::Geometry,
            Self::Lens => Section::Lens,
            Self::Effects => Section::Effects,
            Self::Calibration => Section::Calibration,
            Self::Profile => Section::Profile,
        }
    }

    pub(crate) fn for_transfer(section: Section) -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(move |switch| {
            switch.section() == section
                || (section == Section::ColorMixer && *switch == Self::Color)
        })
    }

    fn reset(self, adjustments: &mut Adjustments) {
        match self {
            Self::Sharpening | Self::Presence | Self::NoiseReduction | Self::Transform => {
                for control in controls_in(self.section()).filter(|spec| spec.group == self.label())
                {
                    control.reset(adjustments);
                }
            }
            Self::Color => {
                Section::Color.reset(adjustments);
                Section::ColorMixer.reset(adjustments);
            }
            _ => self.section().reset(adjustments),
        }
    }
}

impl Adjustments {
    pub fn section_enabled(&self, switch: SectionSwitch) -> bool {
        !self.disabled_sections.contains(&switch)
    }

    pub fn set_section_enabled(&mut self, switch: SectionSwitch, enabled: bool) {
        if enabled {
            self.disabled_sections.remove(&switch);
        } else {
            self.disabled_sections.insert(switch);
        }
    }

    /// Whether `switch` is the only section on.
    pub fn is_solo(&self, switch: SectionSwitch) -> bool {
        SectionSwitch::ALL
            .into_iter()
            .all(|other| self.section_enabled(other) == (other == switch))
    }

    /// Render the defaults for off sections without changing stored edits.
    pub fn for_render(&self) -> Cow<'_, Self> {
        if self.disabled_sections.is_empty() {
            return Cow::Borrowed(self);
        }
        let mut effective = self.clone();
        for switch in &self.disabled_sections {
            switch.reset(&mut effective);
        }
        effective.disabled_sections.clear();
        Cow::Owned(effective)
    }
}

#[cfg(test)]
mod tests {
    use crate::{DevelopSettings, EditDocument, EditHistory, SettingsTransfer};

    use super::*;

    #[test]
    fn saved_switches_keep_values_and_render_like_defaults() {
        let original = DevelopSettings::decode(
                r#"{"schema_version":26,"process_version":18,"adjustments":{"tone_curve":{"shadows":-30}}}"#,
            )
            .unwrap();
        let mut document = EditDocument::new(original.clone(), EditHistory::default());
        assert!(document.toggle_section(SectionSwitch::ToneCurve));
        assert_eq!(document.history().undo_label(), Some("Turn off Tone Curve"));
        let saved = DevelopSettings::decode(&document.committed().encode()).unwrap();
        assert_eq!(saved, *document.committed());
        assert_eq!(
            saved.adjustments.tone_curve,
            original.adjustments.tone_curve
        );
        let neutral = DevelopSettings {
            process_version: original.process_version,
            ..DevelopSettings::default()
        };
        assert_eq!(saved.render_key(), neutral.render_key());
        assert_ne!(saved.render_key(), original.render_key());
        assert!(document.undo());
        assert_eq!(*document.committed(), original);
        assert!(document.redo());
        assert!(document.toggle_section(SectionSwitch::ToneCurve));
        assert_eq!(*document.committed(), original);
    }

    #[test]
    fn solo_turns_off_the_others_and_again_turns_all_on() {
        let mut edited = DevelopSettings::default();
        edited
            .adjustments
            .set_section_enabled(SectionSwitch::Light, false);
        let mut document = EditDocument::new(edited.clone(), EditHistory::default());
        assert!(document.solo_section(SectionSwitch::Light));
        assert_eq!(document.history().undo_label(), Some("Solo Light"));
        let adjustments = &document.committed().adjustments;
        assert!(adjustments.is_solo(SectionSwitch::Light));
        assert!(!adjustments.section_enabled(SectionSwitch::ToneCurve));
        assert!(document.solo_section(SectionSwitch::Light));
        assert_eq!(
            document.history().undo_label(),
            Some("Turn on All Sections")
        );
        assert!(
            SectionSwitch::ALL
                .into_iter()
                .all(|switch| document.committed().adjustments.section_enabled(switch))
        );
        assert!(document.undo());
        assert!(document.undo());
        assert_eq!(*document.committed(), edited);
    }

    #[test]
    fn transfer_carries_switches_for_selected_sections_only() {
        let mut source = Adjustments::default();
        source.detail.sharpen_amount = 70.0;
        source.set_section_enabled(SectionSwitch::Sharpening, false);
        let mut target = Adjustments::default();
        target.set_section_enabled(SectionSwitch::Presence, false);
        target.set_section_enabled(SectionSwitch::Effects, false);

        let result = SettingsTransfer::new(source, [Section::Detail]).apply_to(&target);
        assert!(!result.section_enabled(SectionSwitch::Sharpening));
        assert!(result.section_enabled(SectionSwitch::Presence));
        assert!(!result.section_enabled(SectionSwitch::Effects));
        assert_eq!(result.detail.sharpen_amount, 70.0);
        assert_eq!(result.for_render().detail, Adjustments::default().detail);
    }

    #[test]
    fn transform_and_lens_take_their_own_defaults_without_resetting_crop() {
        let mut adjustments = Adjustments::default();
        adjustments.geometry.crop = Some(crate::CropRect::new(0.1, 0.1, 0.5, 0.5));
        adjustments.geometry.perspective_vertical = 20.0;
        adjustments.geometry.distortion = 15.0;
        adjustments.geometry.profile_corrections = false;
        adjustments.set_section_enabled(SectionSwitch::Transform, false);
        let geometry = adjustments.for_render().geometry;
        assert_eq!(geometry.crop, adjustments.geometry.crop);
        assert_eq!(geometry.perspective_vertical, 0.0);
        assert_eq!(geometry.distortion, 15.0);
        assert!(!geometry.profile_corrections);
        adjustments.set_section_enabled(SectionSwitch::Lens, false);
        let geometry = adjustments.for_render().geometry;
        assert_eq!(geometry.crop, adjustments.geometry.crop);
        assert_eq!(geometry.distortion, 0.0);
        assert!(geometry.profile_corrections);
    }
}
