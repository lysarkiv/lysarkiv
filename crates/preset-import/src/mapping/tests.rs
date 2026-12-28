//! Mapping tests on synthetic presets (#175). Every value here is made up.

use develop_settings::presets::Preset;
use develop_settings::{Adjustments, ControlId, CurveChannel, Section, WhiteBalanceMode};
use image_domain::VignetteStyle;

use super::*;
use crate::fields::read_lrtemplate;

/// A develop preset holding `settings` (Lua table fields).
fn preset(settings: &str) -> Conversion {
    let text = format!(
        "s = {{ title = \"Test\", type = \"Develop\", value = {{ settings = {{ {settings} }} }} }}"
    );
    convert(
        "Fallback",
        &read_lrtemplate(&text).expect("synthetic preset"),
    )
}

fn outcome<'a>(conversion: &'a Conversion, field: &str) -> &'a Outcome {
    &conversion
        .fields
        .iter()
        .find(|report| report.field == field)
        .unwrap_or_else(|| panic!("{field} is reported"))
        .outcome
}

fn value(preset: &Preset, id: &str) -> Option<f32> {
    preset
        .controls()
        .find(|(control, _)| control.as_str() == id)
        .map(|(_, value)| value)
}

#[test]
fn only_the_fields_a_preset_holds_are_carried() {
    let conversion = preset("Exposure2012 = 0.5, HueAdjustmentAqua = -20");
    let controls: Vec<(ControlId, f32)> = conversion.preset.controls().collect();
    assert_eq!(controls.len(), 2);
    assert_eq!(value(&conversion.preset, "light.exposure"), Some(0.5));
    assert_eq!(
        value(&conversion.preset, "color_mixer.aqua_hue"),
        Some(-20.0)
    );
    assert!(conversion.preset.parts().is_empty());
    assert_eq!(conversion.preset.name(), "Test");

    let mut photo = Adjustments::default();
    photo.light.contrast = 30.0;
    let applied = conversion.preset.apply_to(&photo);
    assert_eq!(applied.light.contrast, 30.0, "a field it lacks stays");
    assert_eq!(applied.light.exposure_ev, 0.5);
}

#[test]
fn versioned_fields_reach_their_controls() {
    let conversion = preset(
        "Highlights2012 = -10, Clarity2012 = 4, Texture = 3, Sharpness = 30, \
         SharpenRadius = 1.3, SaturationAdjustmentOrange = 7, \
         LuminanceAdjustmentMagenta = -2, RedHue = 5, BlueSaturation = -6, \
         ShadowTint = 2, ParametricHighlights = -8, VignetteMidpoint = 40, \
         PostCropVignetteFeather = 60",
    );
    for (id, expected) in [
        ("light.highlights", -10.0),
        ("detail.clarity", 4.0),
        ("detail.texture", 3.0),
        ("detail.sharpen_amount", 30.0),
        ("detail.sharpen_radius", 1.3),
        ("color_mixer.orange_saturation", 7.0),
        ("color_mixer.magenta_luminance", -2.0),
        ("calibration.red_hue", 5.0),
        ("calibration.blue_saturation", -6.0),
        ("calibration.shadows_tint", 2.0),
        ("tone_curve.highlights", -8.0),
        ("lens.vignetting_midpoint", 40.0),
        ("effects.vignette_feather", 60.0),
    ] {
        assert_eq!(value(&conversion.preset, id), Some(expected), "{id}");
    }
    assert_eq!(conversion.counts().mapped, 13);
}

#[test]
fn curves_are_stored_one_to_one_and_only_those_present() {
    let conversion = preset(
        "ToneCurvePV2012 = { 0, 10, 128, 120, 255, 250 }, \
         ToneCurvePV2012Blue = { 0, 0, 255, 240 }",
    );
    let preset = &conversion.preset;
    assert_eq!(preset.parts(), &[Section::ToneCurve]);
    assert_eq!(
        preset.tone_curve_parts(),
        Some(&[CurveChannel::Rgb, CurveChannel::Blue][..])
    );
    let mut photo = Adjustments::default();
    photo
        .tone_curve
        .set_points(
            CurveChannel::Red,
            &[[0.0, 0.0], [100.0, 110.0], [255.0, 255.0]],
        )
        .expect("red");
    photo.tone_curve.set_splits([20.0, 50.0, 70.0]);
    let applied = preset.apply_to(&photo);
    assert_eq!(
        applied.tone_curve.point,
        vec![[0.0, 10.0], [128.0, 120.0], [255.0, 250.0]]
    );
    assert_eq!(applied.tone_curve.blue, vec![[0.0, 0.0], [255.0, 240.0]]);
    assert_eq!(applied.tone_curve.red, photo.tone_curve.red, "red stays");
    assert_eq!(
        applied.tone_curve.splits(),
        [20.0, 50.0, 70.0],
        "splits stay"
    );
}

#[test]
fn a_missing_split_is_lightrooms_default() {
    let conversion = preset("ParametricShadowSplit = 15, ParametricShadows = -20");
    assert_eq!(
        conversion.preset.tone_curve_parts(),
        Some(&[CurveChannel::Parametric][..])
    );
    let mut photo = Adjustments::default();
    photo.tone_curve.set_splits([30.0, 60.0, 85.0]);
    let applied = conversion.preset.apply_to(&photo);
    assert_eq!(applied.tone_curve.splits(), [15.0, 50.0, 75.0]);
    assert_eq!(applied.tone_curve.shadows, -20.0);
}

#[test]
fn process_2010_fields_fill_in_only_without_their_2012_ones() {
    let old =
        preset("Exposure = 0.3, Clarity = 12, ToneCurve = { 0, 0, 255, 230 }, Brightness = 50");
    assert_eq!(value(&old.preset, "light.exposure"), Some(0.3));
    assert_eq!(value(&old.preset, "detail.clarity"), Some(12.0));
    assert!(matches!(
        outcome(&old, "ToneCurve"),
        Outcome::Approximated { .. }
    ));
    assert!(matches!(
        outcome(&old, "Brightness"),
        Outcome::Skipped(Skip::Unsupported(_))
    ));

    // Lightroom keeps process 2010's defaults beside a process 2012
    // preset's values; they are not part of its look.
    let current = preset("ProcessVersion = \"15.4\", Brightness = 50, Shadows = 5");
    assert!(matches!(
        outcome(&current, "Brightness"),
        Outcome::Ignored(_)
    ));
    assert!(matches!(outcome(&current, "Shadows"), Outcome::Ignored(_)));

    let both = preset(
        "Exposure = 0.3, Exposure2012 = -0.2, ToneCurve = { 0, 0, 255, 230 }, \
         ToneCurvePV2012 = { 0, 5, 255, 255 }",
    );
    assert_eq!(value(&both.preset, "light.exposure"), Some(-0.2));
    assert!(matches!(outcome(&both, "Exposure"), Outcome::Ignored(_)));
    assert!(matches!(outcome(&both, "ToneCurve"), Outcome::Ignored(_)));
    let applied = both.preset.apply_to(&Adjustments::default());
    assert_eq!(applied.tone_curve.point, vec![[0.0, 5.0], [255.0, 255.0]]);
}

#[test]
fn a_switched_off_panel_is_not_carried() {
    let conversion = preset(
        "EnableCalibration = false, RedHue = 20, EnableColorAdjustments = true, \
         HueAdjustmentRed = 5",
    );
    assert!(matches!(
        outcome(&conversion, "RedHue"),
        Outcome::Skipped(Skip::PanelOff("Calibration"))
    ));
    assert_eq!(value(&conversion.preset, "calibration.red_hue"), None);
    assert_eq!(value(&conversion.preset, "color_mixer.red_hue"), Some(5.0));
    assert!(matches!(
        outcome(&conversion, "EnableCalibration"),
        Outcome::Ignored(_)
    ));
}

#[test]
fn white_balance_is_a_mode_or_a_custom_pair() {
    let daylight = preset("WhiteBalance = \"Daylight\", Temperature = 5500, Tint = 10");
    assert_eq!(daylight.preset.parts(), &[Section::WhiteBalance]);
    assert_eq!(value(&daylight.preset, "white_balance.temperature"), None);
    let applied = daylight.preset.apply_to(&Adjustments::default());
    assert_eq!(applied.white_balance.mode, WhiteBalanceMode::Daylight);

    let custom = preset("WhiteBalance = \"Custom\", Temperature = 4800, Tint = -12");
    let applied = custom.preset.apply_to(&Adjustments::default());
    assert_eq!(applied.white_balance.mode, WhiteBalanceMode::Custom);
    assert_eq!(
        value(&custom.preset, "white_balance.temperature"),
        Some(4800.0)
    );
    assert_eq!(value(&custom.preset, "white_balance.tint"), Some(-12.0));
}

#[test]
fn black_and_white_mix_waits_for_the_treatment() {
    let mix_only = preset("GrayMixerRed = 20");
    assert!(matches!(
        outcome(&mix_only, "GrayMixerRed"),
        Outcome::Skipped(Skip::Unsupported(_))
    ));
    assert!(mix_only.is_empty());

    let treated = preset("ConvertToGrayscale = true, GrayMixerRed = 20");
    let applied = treated.preset.apply_to(&Adjustments::default());
    assert!(applied.black_white.enabled);
    assert_eq!(value(&treated.preset, "black_white.red"), Some(20.0));

    let colour = preset("ConvertToGrayscale = false");
    let mut photo = Adjustments::default();
    photo.black_white.enabled = true;
    assert!(!colour.preset.apply_to(&photo).black_white.enabled);
}

#[test]
fn vignette_styles_and_out_of_range_values_are_approximated() {
    let paint = preset("PostCropVignetteStyle = 3, PostCropVignetteAmount = -20");
    let applied = paint.preset.apply_to(&Adjustments::default());
    assert_eq!(applied.effects.vignette_style, VignetteStyle::Paint);
    assert!(matches!(
        outcome(&paint, "PostCropVignetteAmount"),
        Outcome::Approximated { .. }
    ));
    let highlight = preset("PostCropVignetteStyle = 1");
    assert!(matches!(
        outcome(&highlight, "PostCropVignetteStyle"),
        Outcome::Approximated { .. }
    ));

    let wild = preset("Exposure2012 = 7, Temperature = 60000");
    assert_eq!(value(&wild.preset, "light.exposure"), Some(5.0));
    assert!(matches!(
        outcome(&wild, "Exposure2012"),
        Outcome::Approximated { note, .. } if note.contains("+5")
    ));
}

#[test]
fn missing_tools_are_reported_unless_neutral() {
    let neutral = preset(
        "Dehaze = 0, CropTop = 0, \
         LensProfileEnable = 0, LensProfileName = \"Some Lens\"",
    );
    assert!(neutral.missing_tools().is_empty());
    assert_eq!(neutral.counts().neutral, 4);
    assert!(neutral.is_empty());

    let used = preset(
        "GrainAmount = 20, GrainSize = 25, Dehaze = 10, \
         Look = { Name = \"Synthetic Look\", Amount = 1 }, AutoExposure = true, \
         ChromaticAberrationR = 5, CropAngle = 2, MysteryField = 3",
    );
    assert_eq!(
        used.missing_tools(),
        vec![
            Tool::CreativeProfiles,
            Tool::Dehaze,
            Tool::AutoTone,
            Tool::ManualChromaticAberration,
        ]
    );
    assert!(matches!(
        outcome(&used, "CropAngle"),
        Outcome::Skipped(Skip::PerPhoto)
    ));
    assert!(matches!(
        outcome(&used, "MysteryField"),
        Outcome::Skipped(Skip::Unknown)
    ));
    assert!(matches!(
        outcome(&used, "GrainSize"),
        Outcome::Mapped { .. }
    ));
}

/// Effects ▸ Grain (#265): Amount and Size on the same scale, Frequency as
/// Roughness (the slider Lightroom shows for it), all three into Effects;
/// a preset at Amount 0 turns a photo's grain off, as in Lightroom.
#[test]
fn grain_is_carried_into_effects() {
    let grained = preset("GrainAmount = 35, GrainSize = 60, GrainFrequency = 80");
    assert_eq!(value(&grained.preset, "effects.grain_amount"), Some(35.0));
    assert_eq!(value(&grained.preset, "effects.grain_size"), Some(60.0));
    assert_eq!(
        value(&grained.preset, "effects.grain_roughness"),
        Some(80.0)
    );
    assert!(matches!(
        outcome(&grained, "GrainAmount"),
        Outcome::Mapped { to } if to.contains("Grain Amount")
    ));
    assert!(matches!(
        outcome(&grained, "GrainFrequency"),
        Outcome::Approximated { to, .. } if to.contains("Grain Roughness")
    ));
    assert!(grained.missing_tools().is_empty());
    assert_eq!(grained.preset.controls().count(), 3);

    let off = preset("GrainAmount = 0, GrainSize = 25, GrainFrequency = 50");
    assert_eq!(value(&off.preset, "effects.grain_amount"), Some(0.0));
    assert!(!off.is_empty());

    let panel_off = preset("EnableEffects = false, GrainAmount = 35");
    assert!(matches!(
        outcome(&panel_off, "GrainAmount"),
        Outcome::Skipped(Skip::PanelOff(_))
    ));
}

/// Detail ▸ Noise Reduction (#321): Lightroom's six sliders onto Lysarkiv's
/// on the same scale and defaults, Approximated (Lysarkiv's own filter, which
/// renders from process 17), into Detail; the Detail panel switch still
/// governs them.
#[test]
fn noise_reduction_is_carried_into_detail() {
    let denoised = preset(
        "LuminanceSmoothing = 40, LuminanceNoiseReductionDetail = 60, \
         LuminanceNoiseReductionContrast = 10, ColorNoiseReduction = 30, \
         ColorNoiseReductionDetail = 45, ColorNoiseReductionSmoothness = 70",
    );
    for (field, id, expected) in [
        ("LuminanceSmoothing", "detail.noise_luminance", 40.0),
        (
            "LuminanceNoiseReductionDetail",
            "detail.noise_luminance_detail",
            60.0,
        ),
        (
            "LuminanceNoiseReductionContrast",
            "detail.noise_luminance_contrast",
            10.0,
        ),
        ("ColorNoiseReduction", "detail.noise_color", 30.0),
        (
            "ColorNoiseReductionDetail",
            "detail.noise_color_detail",
            45.0,
        ),
        (
            "ColorNoiseReductionSmoothness",
            "detail.noise_color_smoothness",
            70.0,
        ),
    ] {
        assert_eq!(value(&denoised.preset, id), Some(expected), "{field}");
        assert!(
            matches!(
                outcome(&denoised, field),
                Outcome::Approximated { note, .. } if note.contains("process 17")
            ),
            "{field}"
        );
    }
    assert!(denoised.missing_tools().is_empty());
    assert_eq!(denoised.preset.controls().count(), 6);

    let panel_off = preset("EnableDetail = false, LuminanceSmoothing = 40");
    assert!(matches!(
        outcome(&panel_off, "LuminanceSmoothing"),
        Outcome::Skipped(Skip::PanelOff(_))
    ));
}

#[test]
fn a_curve_with_too_many_points_is_skipped_not_bent() {
    let points: Vec<String> = (0..20)
        .flat_map(|index| {
            let x = index * 13;
            [x.to_string(), x.to_string()]
        })
        .collect();
    let conversion = preset(&format!("ToneCurvePV2012 = {{ {} }}", points.join(", ")));
    assert!(matches!(
        outcome(&conversion, "ToneCurvePV2012"),
        Outcome::Skipped(Skip::Unsupported(_))
    ));
    assert!(conversion.is_empty());
}

/// `CameraProfile` (#254) carries a DCP by name; the review says whether
/// one of that name is installed. "Embedded" is the explicit *Embedded*
/// choice (#293); Lightroom's built-in legacy profiles are no DCP file.
#[test]
fn camera_profiles_are_carried_by_name() {
    let dir = std::env::temp_dir().join(format!(
        "lysarkiv-preset-import-profiles-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(
        dir.join("synthetic.dcp"),
        camera_profiles::write(&camera_profiles::synthetic_parts(
            "Lysarkiv Synthetic",
            "Lysarkiv Test Camera",
            1.0,
        )),
    )
    .expect("writes");
    camera_profiles::set_dirs(vec![dir.clone()]);

    let installed = preset("CameraProfile = \"Lysarkiv Synthetic\"");
    assert_eq!(
        outcome(&installed, "CameraProfile"),
        &Outcome::Mapped {
            to: "Profile ▸ Lysarkiv Synthetic".to_owned()
        }
    );
    assert_eq!(installed.preset.parts(), [Section::Profile]);
    let applied = installed.preset.apply_to(&Adjustments::default());
    assert_eq!(
        applied.profile,
        ProfileAdjustments::named("Lysarkiv Synthetic")
    );
    assert!(installed.missing_tools().is_empty());

    let absent = preset("CameraProfile = \"Synthetic Film - F\"");
    assert!(matches!(
        outcome(&absent, "CameraProfile"),
        Outcome::Approximated { .. }
    ));
    assert_eq!(
        absent.preset.apply_to(&Adjustments::default()).profile.name,
        "Synthetic Film - F"
    );

    let embedded = preset("CameraProfile = \"Embedded\"");
    assert!(matches!(
        outcome(&embedded, "CameraProfile"),
        Outcome::Approximated { to, .. } if to == "Profile ▸ Embedded"
    ));
    assert_eq!(embedded.preset.parts(), [Section::Profile]);
    let without = Adjustments {
        profile: ProfileAdjustments::none(),
        ..Adjustments::default()
    };
    assert_eq!(
        embedded.preset.apply_to(&without).profile,
        ProfileAdjustments::embedded()
    );
    assert!(embedded.missing_tools().is_empty());

    for name in ["ACR 4.4", ""] {
        let skipped = preset(&format!("CameraProfile = \"{name}\""));
        assert!(
            matches!(outcome(&skipped, "CameraProfile"), Outcome::Skipped(_)),
            "{name}"
        );
        assert!(skipped.preset.parts().is_empty(), "{name}");
    }
    assert!(!is_legacy_acr("ACR Look"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Lightroom shows Adobe's raw profiles (Adobe Color…) as a Look on top
/// of Adobe Standard (#368): the Look's name is kept as the profile, so
/// Develop says calmly that Lightroom used it; another Look is a creative
/// profile Lysarkiv cannot read.
#[test]
fn an_adobe_look_is_kept_by_name_as_the_profile() {
    let adobe = preset(
        "CameraProfile = \"Adobe Standard\", \
         Look = { Name = \"Adobe Color\", Amount = 1 }",
    );
    assert!(matches!(
        outcome(&adobe, "LookName"),
        Outcome::Approximated { to, .. } if to == "Profile ▸ Adobe Color"
    ));
    assert!(matches!(
        outcome(&adobe, "CameraProfile"),
        Outcome::Ignored(_)
    ));
    assert!(matches!(outcome(&adobe, "Look"), Outcome::Ignored(_)));
    assert_eq!(
        adobe.preset.apply_to(&Adjustments::default()).profile,
        ProfileAdjustments::named("Adobe Color")
    );
    assert!(adobe.missing_tools().is_empty());

    let creative = preset("Look = { Name = \"Synthetic Look\", Amount = 1 }");
    assert!(matches!(
        outcome(&creative, "LookName"),
        Outcome::Skipped(Skip::MissingTool(Tool::CreativeProfiles))
    ));
    assert!(creative.preset.parts().is_empty());

    let xmp = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:Exposure2012="+0.20">
   <crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Synthetic</rdf:li></rdf:Alt></crs:Name>
   <crs:Look><rdf:Description crs:Name="Adobe Color" crs:Amount="1"/></crs:Look>
  </rdf:Description></rdf:RDF></x:xmpmeta>"#;
    let settings = crate::fields::read_xmp_preset(xmp).expect("xmp");
    assert_eq!(
        settings.get("LookName"),
        Some(&crate::fields::FieldValue::Text("Adobe Color".to_owned()))
    );
}

#[test]
fn adobe_standard_typo_is_corrected_in_a_profile_or_look() {
    let direct = preset("CameraProfile = \"KAdobe Standard\"");
    let look = preset(
        "CameraProfile = \"Synthetic Film\", Look = { Name = \"KAdobe Standard\", Amount = 1 }",
    );
    assert!(matches!(
        outcome(&look, "CameraProfile"),
        Outcome::Ignored(_)
    ));
    for (conversion, field) in [(&direct, "CameraProfile"), (&look, "LookName")] {
        assert!(matches!(
            outcome(conversion, field),
            Outcome::Mapped { to } | Outcome::Approximated { to, .. } if to == "Profile ▸ Adobe Standard"
        ));
        assert_eq!(
            conversion.preset.apply_to(&Adjustments::default()).profile,
            ProfileAdjustments::named("Adobe Standard")
        );
        assert!(conversion.missing_tools().is_empty());
    }
}

#[test]
fn colour_grading_and_split_toning_reach_the_grading_controls() {
    let graded = preset(
        "SplitToningShadowHue = 200, SplitToningShadowSaturation = 15, \
         SplitToningHighlightHue = 40, SplitToningHighlightSaturation = 10, \
         SplitToningBalance = -20, ColorGradeShadowLum = -5, \
         ColorGradeMidtoneHue = 120, ColorGradeMidtoneSat = 8, ColorGradeMidtoneLum = 3, \
         ColorGradeHighlightLum = 4, ColorGradeGlobalHue = 30, ColorGradeGlobalSat = 6, \
         ColorGradeGlobalLum = -2, ColorGradeBlending = 70",
    );
    assert!(graded.missing_tools().is_empty());
    for (id, expected) in [
        ("shadow_hue", 200.0),
        ("shadow_saturation", 15.0),
        ("shadow_luminance", -5.0),
        ("midtone_hue", 120.0),
        ("midtone_saturation", 8.0),
        ("midtone_luminance", 3.0),
        ("highlight_hue", 40.0),
        ("highlight_saturation", 10.0),
        ("highlight_luminance", 4.0),
        ("global_hue", 30.0),
        ("global_saturation", 6.0),
        ("global_luminance", -2.0),
        ("blending", 70.0),
        ("balance", -20.0),
    ] {
        let id = format!("color_grading.{id}");
        assert_eq!(value(&graded.preset, &id), Some(expected), "{id}");
    }
    assert!(matches!(
        outcome(&graded, "SplitToningBalance"),
        Outcome::Mapped { to } if to == "Colour Grading ▸ Balance"
    ));
    let applied = graded.preset.apply_to(&Adjustments::default());
    assert_eq!(applied.color_grading.global_saturation, 6.0);

    let legacy = preset(
        "SplitToningShadowHue = 200, SplitToningShadowSaturation = 15, \
         SplitToningBalance = 10",
    );
    assert_eq!(
        value(&legacy.preset, "color_grading.blending"),
        Some(100.0),
        "Split Toning blends across the whole range"
    );
    let unblended = preset("ColorGradeMidtoneSat = 8");
    assert_eq!(value(&unblended.preset, "color_grading.blending"), None);
    let untinted = preset(
        "SplitToningShadowHue = 200, SplitToningShadowSaturation = 0, \
         SplitToningHighlightSaturation = 0, SplitToningBalance = 0",
    );
    assert_eq!(
        value(&untinted.preset, "color_grading.blending"),
        None,
        "split toning left at 0 keeps Blending 50"
    );

    let off = preset("EnableSplitToning = false, SplitToningShadowSaturation = 15");
    assert!(matches!(
        outcome(&off, "SplitToningShadowSaturation"),
        Outcome::Skipped(Skip::PanelOff(_))
    ));
    assert!(off.is_empty());
}
