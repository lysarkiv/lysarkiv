//! The lab's content, from the Develop control registry: real labels,
//! ranges, defaults and value formats, with the values of a typical edit
//! (Exposure +0.35, Temp 5600 K, …).

use std::rc::Rc;

use develop_settings::{BlackWhiteFilter, CONTROLS, ControlId, ControlSpec, Section, control};
use slint::{ModelRc, SharedString, VecModel};

use crate::{DropdownItem, LabControl, LabData, LabSectionData};

/// A typical edit's values; every other control stays at its default.
const EDIT: &[(ControlId, f32)] = &[
    (ControlId::TEMPERATURE, 5600.0),
    (ControlId::TINT, 12.0),
    (ControlId::EXPOSURE, 0.35),
    (ControlId::CONTRAST, 18.0),
    (ControlId::HIGHLIGHTS, -42.0),
    (ControlId::SHADOWS, 27.0),
    (ControlId::BLACKS, -8.0),
    (ControlId::VIBRANCE, 14.0),
    (ControlId::MIXER_RED_HUE, 8.0),
    (ControlId::CLARITY, 10.0),
    (ControlId::SHARPEN_AMOUNT, 60.0),
];

/// The sections the panel mocks open, as a photo being edited would have.
const OPEN: &[Section] = &[Section::WhiteBalance, Section::Light, Section::Color];

fn value_of(spec: &ControlSpec) -> f32 {
    EDIT.iter()
        .find(|(id, _)| *id == spec.id)
        .map_or(spec.default, |(_, value)| *value)
}

/// The slider's track, as the app names them (`edits::slider_track`): a
/// mixer band's Hue is "hue-<band>".
fn track_of(spec: &ControlSpec) -> String {
    match spec.id {
        ControlId::TEMPERATURE => "temp".into(),
        ControlId::TINT => "tint".into(),
        id if spec.section == Section::ColorMixer => id
            .as_str()
            .strip_prefix("color_mixer.")
            .and_then(|rest| rest.strip_suffix("_hue"))
            .map_or_else(|| "plain".into(), |band| format!("hue-{band}")),
        _ => "plain".into(),
    }
}

fn lab_control(spec: &ControlSpec) -> LabControl {
    LabControl {
        id: spec.id.as_str().into(),
        label: spec.label.into(),
        minimum: spec.minimum,
        maximum: spec.maximum,
        step: spec.step,
        default_value: spec.default,
        value: value_of(spec),
        track: track_of(spec).into(),
    }
}

fn spec(id: ControlId) -> &'static ControlSpec {
    control(id.as_str()).expect("a registry control")
}

fn controls(ids: impl IntoIterator<Item = &'static ControlSpec>) -> ModelRc<LabControl> {
    ModelRc::from(Rc::new(VecModel::from(
        ids.into_iter().map(lab_control).collect::<Vec<_>>(),
    )))
}

/// A Phosphor icon for a section's heading (the icon variants).
fn icon_of(section: Section, group: &str) -> &'static str {
    match section {
        Section::Profile => "aperture",
        Section::WhiteBalance => "thermometer-simple",
        Section::Light => "sun",
        Section::Color => "drop-half",
        Section::ColorMixer | Section::ColorGrading => "palette",
        Section::ToneCurve => "chart-line",
        Section::BlackWhite => "circle-half",
        Section::Lut | Section::Film => "squares-four",
        Section::Detail if group == "Sharpening" => "crosshair-simple",
        Section::Detail if group == "Presence" => "gradient",
        Section::Detail if group == "Noise Reduction" => "circle-dashed",
        Section::Detail => "magnifying-glass-plus",
        Section::Geometry => "ruler",
        Section::Lens if group == "Lens" => "aperture",
        Section::Lens => "ruler",
        Section::Effects => "sparkle",
        Section::Calibration => "sliders-horizontal",
        Section::Spots | Section::Masks => "circle-half",
    }
}

/// The Develop panel's slider sections in order, one per heading. The
/// Colour Mixer shows one band (Red) and Colour Grading one range
/// (Shadows), as the panel does by default; spots and masks have their own
/// tools.
pub fn sections() -> Vec<(String, Section, Vec<&'static ControlSpec>)> {
    let mut sections: Vec<(String, Section, Vec<&'static ControlSpec>)> = Vec::new();
    for spec in CONTROLS.iter() {
        if matches!(spec.section, Section::Spots | Section::Masks) {
            continue;
        }
        if spec.section == Section::ColorMixer && !spec.id.as_str().starts_with("color_mixer.red_")
        {
            continue;
        }
        if spec.section == Section::ColorGrading
            && ["midtone_", "highlight_", "global_"]
                .iter()
                .any(|range| spec.id.as_str()["color_grading.".len()..].starts_with(range))
        {
            continue;
        }
        match sections.last_mut() {
            Some((group, _, rows)) if group == spec.group => rows.push(spec),
            _ => sections.push((spec.group.to_string(), spec.section, vec![spec])),
        }
    }
    sections
}

pub fn install(data: &LabData<'_>) {
    data.set_white_balance(controls([
        spec(ControlId::TEMPERATURE),
        spec(ControlId::TINT),
    ]));
    data.set_light(controls(
        [
            ControlId::EXPOSURE,
            ControlId::CONTRAST,
            ControlId::HIGHLIGHTS,
            ControlId::SHADOWS,
            ControlId::WHITES,
            ControlId::BLACKS,
        ]
        .map(spec),
    ));
    data.set_colour(controls([
        spec(ControlId::VIBRANCE),
        spec(ControlId::SATURATION),
    ]));
    data.set_red_hue(lab_control(spec(ControlId::MIXER_RED_HUE)));

    let panel = sections();
    data.set_section_count(i32::try_from(panel.len()).unwrap_or(i32::MAX));
    data.set_row_count(
        i32::try_from(panel.iter().map(|(_, _, rows)| rows.len()).sum::<usize>())
            .unwrap_or(i32::MAX),
    );
    let sections: Vec<LabSectionData> = panel
        .into_iter()
        .map(|(group, section, rows)| LabSectionData {
            title: group.to_uppercase().into(),
            icon: icon_of(section, &group).into(),
            open: OPEN.contains(&section),
            controls: controls(rows),
        })
        .collect();
    data.set_sections(ModelRc::from(Rc::new(VecModel::from(sections))));

    let filters: Vec<SharedString> = BlackWhiteFilter::ALL
        .iter()
        .map(|filter| filter.label().into())
        .collect();
    let items: Vec<DropdownItem> = BlackWhiteFilter::ALL
        .iter()
        .map(|filter| DropdownItem {
            label: filter.label().into(),
            id: filter.id().into(),
            removable: false,
        })
        .collect();
    data.set_filters(ModelRc::from(Rc::new(VecModel::from(filters))));
    data.set_filter_items(ModelRc::from(Rc::new(VecModel::from(items))));
    data.on_format(|id, value| {
        control(id.as_str())
            .map(|spec| spec.format(value))
            .unwrap_or_default()
            .into()
    });
}

/// Sets the feel lines the Motion page shows (A, B, C).
pub fn set_feel(data: &LabData<'_>, feel: &[String]) {
    let lines: Vec<SharedString> = feel.iter().map(|line| line.as_str().into()).collect();
    data.set_feel(ModelRc::from(Rc::new(VecModel::from(lines))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_edit_names_real_controls_within_range() {
        for (id, value) in EDIT {
            let spec = spec(*id);
            assert!(
                (spec.minimum..=spec.maximum).contains(value),
                "{}",
                id.as_str()
            );
            assert_ne!(spec.default, *value, "{} is changed", id.as_str());
        }
    }

    #[test]
    fn the_panel_starts_with_white_balance_light_and_colour() {
        let sections = sections();
        let groups: Vec<&str> = sections
            .iter()
            .take(3)
            .map(|(g, _, _)| g.as_str())
            .collect();
        assert_eq!(groups, ["White Balance", "Light", "Colour"]);
        assert!(sections.iter().all(|(_, _, rows)| !rows.is_empty()));
    }

    #[test]
    fn values_format_as_the_panel_shows_them() {
        assert_eq!(spec(ControlId::EXPOSURE).format(0.35), "+0.35 EV");
        assert_eq!(spec(ControlId::TEMPERATURE).format(5600.0), "5600 K");
    }
}
