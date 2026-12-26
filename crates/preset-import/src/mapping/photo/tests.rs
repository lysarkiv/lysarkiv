//! Per-photo conversion tests (#319) on synthetic develop settings. Every
//! value here is made up.

use develop_settings::{Adjustments, MaskMode, MaskShape, Section, SpotMode, WhiteBalanceMode};

use super::*;
use crate::fields::read_develop_text;
use crate::mapping::convert;

const LANDSCAPE: PhotoFrame = PhotoFrame {
    stored: Some((6000.0, 4000.0)),
    lightroom: 1,
    exif: None,
};

fn settings(fields: &str) -> LightroomSettings {
    read_develop_text(&format!("s = {{ {fields} }}")).expect("synthetic develop settings")
}

fn photo(fields: &str, frame: PhotoFrame) -> (Conversion, Adjustments) {
    let conversion = convert_photo("Photo", &settings(fields), &frame);
    let adjustments = conversion.photo_adjustments();
    (conversion, adjustments)
}

fn rows<'a>(conversion: &'a Conversion, prefix: &str) -> Vec<&'a FieldReport> {
    conversion
        .fields
        .iter()
        .filter(|report| report.field.starts_with(prefix))
        .collect()
}

fn outcome<'a>(conversion: &'a Conversion, field: &str) -> &'a Outcome {
    &conversion
        .fields
        .iter()
        .find(|report| report.field == field)
        .unwrap_or_else(|| panic!("{field} is reported: {:#?}", conversion.fields))
        .outcome
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

/// Lightroom's crop fields for a rectangle `size` (pixels) about the
/// stored frame's `centre`, turned `angle` degrees clockwise.
fn turned_crop(frame: (f64, f64), centre: (f64, f64), size: (f64, f64), angle: f64) -> String {
    let theta = angle.to_radians();
    let (half_w, half_h) = (size.0 / 2.0, size.1 / 2.0);
    let corner = (
        -half_w * theta.cos() + half_h * theta.sin(),
        -half_w * theta.sin() - half_h * theta.cos(),
    );
    format!(
        "HasCrop = true, CropLeft = {}, CropTop = {}, CropRight = {}, CropBottom = {}, CropAngle = {angle}",
        centre.0 + corner.0 / frame.0,
        centre.1 + corner.1 / frame.1,
        centre.0 - corner.0 / frame.0,
        centre.1 - corner.1 / frame.1,
    )
}

#[test]
fn turns_compose_and_invert() {
    let probes = [(0.1, 0.3), (0.8, 0.25)];
    for a in Turn::ALL {
        assert_eq!(a.then(a.inverse()), Turn::NONE, "{a:?}");
        for b in Turn::ALL {
            for probe in probes {
                let (x, y) = a.then(b).point(probe);
                let (u, v) = b.point(a.point(probe));
                assert!(
                    (x - u).abs() < 1e-9 && (y - v).abs() < 1e-9,
                    "{a:?} then {b:?}"
                );
            }
        }
    }
    // EXIF 6 turns the stored frame a quarter clockwise: its top left
    // corner shows at the top right.
    assert_eq!(Turn::of_exif(6).point((0.0, 0.0)), (1.0, 0.0));
    assert_eq!(Turn::of_exif(8).point((0.0, 0.0)), (0.0, 1.0));
    assert_eq!(Turn::of_exif(2).point((0.0, 0.0)), (1.0, 0.0));
    assert_eq!(Turn::of_exif(1), Turn::NONE);
}

#[test]
fn a_straight_crop_is_carried() {
    let (conversion, adjustments) = photo(
        "HasCrop = true, CropLeft = 0.1, CropTop = 0.2, CropRight = 0.9, CropBottom = 0.8, CropAngle = 0",
        LANDSCAPE,
    );
    let crop = adjustments.geometry.crop.expect("a crop");
    assert!(close(crop.x, 0.1) && close(crop.y, 0.2), "{crop:?}");
    assert!(
        close(crop.width, 0.8) && close(crop.height, 0.6),
        "{crop:?}"
    );
    assert_eq!(adjustments.geometry.straighten_degrees, 0.0);
    assert_eq!(adjustments.geometry.quarter_turns, 0);
    assert!(matches!(
        outcome(&conversion, "CropLeft"),
        Outcome::Mapped { to } if to == "Geometry ▸ Crop"
    ));
    assert_eq!(outcome(&conversion, "CropAngle"), &Outcome::Neutral);
    assert!(matches!(
        outcome(&conversion, "HasCrop"),
        Outcome::Ignored(_)
    ));
    assert!(conversion.preset.parts().contains(&Section::Geometry));
}

#[test]
fn an_angled_crop_straightens() {
    let fields = turned_crop((6000.0, 4000.0), (0.5, 0.5), (3000.0, 2000.0), 5.0);
    let (conversion, adjustments) = photo(&fields, LANDSCAPE);
    let crop = adjustments.geometry.crop.expect("a crop");
    assert!(
        close(crop.width, 0.5) && close(crop.height, 0.5),
        "{crop:?}"
    );
    assert!(close(crop.x, 0.25) && close(crop.y, 0.25), "{crop:?}");
    assert!(close(adjustments.geometry.straighten_degrees, -5.0));
    assert!(matches!(
        outcome(&conversion, "CropAngle"),
        Outcome::Mapped { to } if to == "Geometry ▸ Straighten"
    ));
}

#[test]
fn a_crop_follows_lightroom_s_orientation() {
    // Rotated a quarter counter-clockwise (EXIF 8): the stored frame's
    // left half shows as the bottom half.
    let frame = PhotoFrame {
        lightroom: 8,
        ..LANDSCAPE
    };
    let (_, adjustments) = photo(
        "CropLeft = 0, CropTop = 0, CropRight = 0.5, CropBottom = 1, CropAngle = 0",
        frame,
    );
    let crop = adjustments.geometry.crop.expect("a crop");
    assert!(close(crop.x, 0.0) && close(crop.y, 0.5), "{crop:?}");
    assert!(
        close(crop.width, 1.0) && close(crop.height, 0.5),
        "{crop:?}"
    );
    // The file shows the same way here: no turn of its own.
    assert_eq!(adjustments.geometry.quarter_turns, 0);
    assert!(!adjustments.geometry.flip_horizontal);
}

#[test]
fn a_mirrored_orientation_reverses_the_straighten() {
    let frame = PhotoFrame {
        lightroom: 2,
        ..LANDSCAPE
    };
    let fields = turned_crop((6000.0, 4000.0), (0.5, 0.5), (3000.0, 2000.0), 3.0);
    let (_, adjustments) = photo(&fields, frame);
    assert!(close(adjustments.geometry.straighten_degrees, 3.0));
}

#[test]
fn lightroom_s_rotation_is_carried_as_quarter_turns() {
    let frame = PhotoFrame {
        lightroom: 6,
        exif: Some(1),
        ..LANDSCAPE
    };
    let (conversion, adjustments) = photo("Exposure2012 = 0", frame);
    assert_eq!(adjustments.geometry.quarter_turns, 1);
    assert!(!adjustments.geometry.flip_horizontal);
    assert!(matches!(
        outcome(&conversion, "Orientation"),
        Outcome::Mapped { to } if to == "Geometry ▸ Rotate and Flip"
    ));
    // Turned back by the file's own orientation first.
    let frame = PhotoFrame {
        lightroom: 1,
        exif: Some(6),
        ..LANDSCAPE
    };
    let (_, adjustments) = photo("Exposure2012 = 0", frame);
    assert_eq!(adjustments.geometry.quarter_turns, 3);
}

#[test]
fn a_crop_switched_off_is_not_carried() {
    let (conversion, adjustments) = photo(
        "HasCrop = false, CropLeft = 0.1, CropTop = 0.2, CropRight = 0.9, CropBottom = 0.8",
        LANDSCAPE,
    );
    assert_eq!(adjustments.geometry.crop, None);
    assert!(matches!(
        outcome(&conversion, "CropLeft"),
        Outcome::Ignored(_)
    ));
}

#[test]
fn a_crop_beyond_the_frame_is_kept_inside() {
    let fields = turned_crop((6000.0, 4000.0), (0.3, 0.5), (4000.0, 2000.0), 10.0);
    let (conversion, adjustments) = photo(&fields, LANDSCAPE);
    let crop = adjustments.geometry.crop.expect("a crop");
    assert!(crop.x >= 0.0 && crop.y >= 0.0);
    assert!(crop.x + crop.width <= 1.0 + 1e-5 && crop.y + crop.height <= 1.0 + 1e-5);
    assert!(matches!(
        outcome(&conversion, "CropLeft"),
        Outcome::Approximated { note, .. } if note == "kept inside the frame"
    ));
}

#[test]
fn the_lens_profile_switch_is_carried() {
    let (conversion, adjustments) = photo(
        "LensProfileEnable = 1, LensProfileName = \"Some Lens\"",
        LANDSCAPE,
    );
    assert!(adjustments.geometry.profile_corrections);
    assert!(matches!(
        outcome(&conversion, "LensProfileEnable"),
        Outcome::Approximated { .. }
    ));
    assert!(matches!(
        outcome(&conversion, "LensProfileName"),
        Outcome::Ignored(_)
    ));
    assert!(conversion.preset.parts().contains(&Section::Lens));
    let (conversion, adjustments) = photo("LensProfileEnable = 0", LANDSCAPE);
    assert!(!adjustments.geometry.profile_corrections);
    assert!(matches!(
        outcome(&conversion, "LensProfileEnable"),
        Outcome::Mapped { .. }
    ));
}

#[test]
fn a_linear_gradient_becomes_a_linear_mask() {
    let (conversion, adjustments) = photo(
        "GradientBasedCorrections = { { What = \"Correction\", CorrectionActive = true, \
         CorrectionAmount = 1, LocalExposure2012 = -0.25, LocalClarity2012 = 0.2, \
         CorrectionMasks = { { What = \"Mask/Gradient\", ZeroX = 0.5, ZeroY = 0.6, \
         FullX = 0.5, FullY = 0.1, MaskValue = 1 } } } }",
        LANDSCAPE,
    );
    let [mask] = adjustments.masks.as_slice() else {
        panic!("one mask: {:?}", adjustments.masks);
    };
    let MaskShape::Linear { start, end } = mask.shape else {
        panic!("linear: {:?}", mask.shape);
    };
    assert!(close(start.x, 0.5) && close(start.y, 0.1), "{start:?}");
    assert!(close(end.x, 0.5) && close(end.y, 0.6), "{end:?}");
    assert!(close(mask.edits.exposure, -1.0), "{:?}", mask.edits);
    assert!(close(mask.edits.clarity, 20.0), "{:?}", mask.edits);
    assert!(!mask.invert && mask.visible);
    assert!(matches!(
        outcome(&conversion, "GradientBasedCorrections 1 “Mask 1”"),
        Outcome::Mapped { to } if to == "Masks ▸ Mask 1"
    ));
    assert!(conversion.preset.parts().contains(&Section::Masks));
}

#[test]
fn masks_follow_the_file_s_orientation() {
    // Stored landscape, shown a quarter clockwise by the file: a
    // gradient down the stored frame runs right to left as shot.
    let frame = PhotoFrame {
        lightroom: 6,
        exif: Some(6),
        ..LANDSCAPE
    };
    let (_, adjustments) = photo(
        "GradientBasedCorrections = { { What = \"Correction\", LocalExposure2012 = 0.1, \
         CorrectionMasks = { { What = \"Mask/Gradient\", ZeroX = 0.5, ZeroY = 0.8, \
         FullX = 0.5, FullY = 0.2 } } } }",
        frame,
    );
    let MaskShape::Linear { start, end } = adjustments.masks[0].shape else {
        panic!("linear");
    };
    assert!(close(start.x, 0.8) && close(start.y, 0.5), "{start:?}");
    assert!(close(end.x, 0.2) && close(end.y, 0.5), "{end:?}");
}

#[test]
fn a_radial_gradient_becomes_a_radial_mask() {
    let (conversion, adjustments) = photo(
        "CircularGradientBasedCorrections = { { What = \"Correction\", CorrectionAmount = 0.5, \
         CorrectionName = \"Vignette\", LocalExposure2012 = -0.2, LocalSaturation = -0.3, \
         LocalSharpness = 0.4, \
         CorrectionMasks = { { What = \"Mask/CircularGradient\", Left = 0.2, Right = 0.6, \
         Top = 0.3, Bottom = 0.7, Angle = 10, Feather = 40, Roundness = 0, Flipped = false } } } }",
        LANDSCAPE,
    );
    let [mask] = adjustments.masks.as_slice() else {
        panic!("one mask");
    };
    assert_eq!(mask.name, "Vignette");
    let MaskShape::Radial {
        centre,
        radius,
        angle,
        feather,
        ..
    } = mask.shape
    else {
        panic!("radial: {:?}", mask.shape);
    };
    assert!(close(centre.x, 0.4) && close(centre.y, 0.5), "{centre:?}");
    // Fractions of the long side.
    assert!(
        close(radius.x, 0.2) && close(radius.y, 0.4 / 3.0),
        "{radius:?}"
    );
    assert!(close(angle, 10.0) && close(feather, 40.0));
    // Lightroom's radial filter works outside unless flipped.
    assert!(mask.invert);
    assert!(close(mask.amount, 50.0));
    assert!(close(mask.edits.exposure, -0.8) && close(mask.edits.saturation, -30.0));
    let Outcome::Approximated { note, .. } =
        outcome(&conversion, "CircularGradientBasedCorrections 1 “Vignette”")
    else {
        panic!("approximated");
    };
    assert!(note.contains("Sharpness not carried"), "{note}");

    let (_, adjustments) = photo(
        "CircularGradientBasedCorrections = { { What = \"Correction\", LocalExposure2012 = 0.1, \
         CorrectionMasks = { { What = \"Mask/CircularGradient\", Left = 0.2, Right = 0.6, \
         Top = 0.3, Bottom = 0.7, Flipped = true } } } }",
        LANDSCAPE,
    );
    assert!(!adjustments.masks[0].invert);
}

#[test]
fn an_amount_beyond_full_scales_the_adjustments() {
    let (conversion, adjustments) = photo(
        "GradientBasedCorrections = { { What = \"Correction\", CorrectionAmount = 1.5, \
         LocalContrast2012 = 0.2, CorrectionMasks = { { What = \"Mask/Gradient\", \
         ZeroX = 0.5, ZeroY = 0.6, FullX = 0.5, FullY = 0.1 } } } }",
        LANDSCAPE,
    );
    let mask = &adjustments.masks[0];
    assert!(close(mask.amount, 100.0) && close(mask.edits.contrast, 30.0));
    assert!(matches!(
        outcome(&conversion, "GradientBasedCorrections 1 “Mask 1”"),
        Outcome::Approximated { note, .. } if note.contains("amount 150")
    ));
}

#[test]
fn a_mask_group_combines_its_parts() {
    let (_, adjustments) = photo(
        "MaskGroupBasedCorrections = { { What = \"Correction\", CorrectionName = \"Sky\", \
         LocalHighlights2012 = -0.5, CorrectionMasks = { \
         { What = \"Mask/Gradient\", ZeroX = 0.5, ZeroY = 0.6, FullX = 0.5, FullY = 0.1, \
           MaskBlendMode = 0 }, \
         { What = \"Mask/CircularGradient\", Left = 0.4, Right = 0.6, Top = 0.1, Bottom = 0.3, \
           Flipped = true, MaskBlendMode = 1, MaskValue = 0 } } } }",
        LANDSCAPE,
    );
    let mask = &adjustments.masks[0];
    assert!(matches!(mask.shape, MaskShape::Linear { .. }));
    assert_eq!(mask.components.len(), 1);
    assert_eq!(mask.components[0].mode, MaskMode::Subtract);
    assert!(close(mask.edits.highlights, -50.0));
}

#[test]
fn ai_masks_are_never_carried() {
    let (conversion, adjustments) = photo(
        "MaskGroupBasedCorrections = { { What = \"Correction\", CorrectionName = \"Subject\", \
         LocalExposure2012 = 0.2, CorrectionMasks = { { What = \"Mask/Image\", \
         MaskSubType = 1, MaskName = \"Subject 1\" } } }, \
         { What = \"Correction\", CorrectionName = \"Brushed\", LocalExposure2012 = 0.2, \
         CorrectionMasks = { { What = \"Mask/Paint\", Radius = 0.1 } } }, \
         { What = \"Correction\", CorrectionName = \"Top\", LocalExposure2012 = 0.2, \
         CorrectionMasks = { { What = \"Mask/Gradient\", ZeroX = 0.5, ZeroY = 0.6, \
         FullX = 0.5, FullY = 0.1 } } } }",
        LANDSCAPE,
    );
    assert_eq!(adjustments.masks.len(), 1);
    assert_eq!(adjustments.masks[0].name, "Top");
    let subject = rows(&conversion, "MaskGroupBasedCorrections 1");
    assert_eq!(subject[0].value, "AI mask “Subject 1”");
    assert!(matches!(
        subject[0].outcome,
        Outcome::Skipped(Skip::NoAi(_))
    ));
    assert!(
        subject[0]
            .outcome
            .detail()
            .contains("never carried, Lysarkiv uses no AI")
    );
    let brushed = rows(&conversion, "MaskGroupBasedCorrections 2");
    assert!(matches!(
        brushed[0].outcome,
        Outcome::Skipped(Skip::Unsupported(why)) if why.contains("brush")
    ));
    let lines: Vec<String> = conversion.fields.iter().filter_map(not_carried).collect();
    assert_eq!(
        lines,
        [
            "AI masks (never carried: no AI)",
            "Brush masks (not carried yet)"
        ]
    );
}

#[test]
fn an_ai_part_skips_the_whole_mask() {
    let (conversion, adjustments) = photo(
        "MaskGroupBasedCorrections = { { What = \"Correction\", LocalExposure2012 = 0.2, \
         CorrectionMasks = { { What = \"Mask/Gradient\", ZeroX = 0.5, ZeroY = 0.6, \
         FullX = 0.5, FullY = 0.1 }, { What = \"Mask/Image\", MaskBlendMode = 1, \
         MaskValue = 1, MaskName = \"Sky 1\" } } } }",
        LANDSCAPE,
    );
    assert!(adjustments.masks.is_empty());
    assert!(matches!(
        rows(&conversion, "MaskGroupBasedCorrections 1")[0].outcome,
        Outcome::Skipped(Skip::NoAi(_))
    ));
}

#[test]
fn ai_denoise_and_lens_blur_are_never_carried() {
    let (conversion, _) = photo(
        "EnhanceDenoiseLumaAmount = 50, EnhanceDenoiseAlreadyApplied = true, \
         EnhanceSuperResolution = 0, LensBlur = { Active = true, BlurAmount = 50 }",
        LANDSCAPE,
    );
    for field in [
        "EnhanceDenoiseLumaAmount",
        "EnhanceDenoiseAlreadyApplied",
        "LensBlur",
    ] {
        assert!(
            matches!(outcome(&conversion, field), Outcome::Skipped(Skip::NoAi(_))),
            "{field}"
        );
    }
    assert_eq!(
        outcome(&conversion, "EnhanceSuperResolution"),
        &Outcome::Neutral
    );
    let lines: Vec<String> = conversion.fields.iter().filter_map(not_carried).collect();
    assert!(lines.contains(&"AI Denoise and Enhance (never carried: no AI)".to_owned()));
    assert!(lines.contains(&"Lens Blur (never carried: no AI)".to_owned()));
}

#[test]
fn spots_are_carried() {
    let (conversion, adjustments) = photo(
        "RetouchAreas = { \
         { SpotType = \"heal\", Method = \"poisson\", Feather = 0.2, Opacity = 1, \
           SourceX = 0.3, OffsetY = 0.4, \
           Masks = { { What = \"Mask/Ellipse\", X = 0.5, Y = 0.6, SizeX = 0.01, SizeY = 0.01 } } }, \
         { SpotType = \"clone\", Method = \"gaussian\", Opacity = 0.5, \
           sourceX = 0.1, sourceY = 0.2, \
           Masks = { { What = \"Mask/Ellipse\", X = 0.15, Y = 0.25, SizeX = 0.02 } } }, \
         { SpotType = \"heal_patchmatch\", SourceX = 0.7, OffsetY = 0.7, \
           Masks = { { What = \"Mask/Ellipse\", X = 0.8, Y = 0.8, SizeX = 0.005 } } }, \
         { SpotType = \"heal\", SourceX = 0.7, OffsetY = 0.7, \
           Masks = { { What = \"Mask/Paint\" } } } }",
        LANDSCAPE,
    );
    let spots = &adjustments.spots;
    assert_eq!(spots.len(), 3);
    assert_eq!(spots[0].mode, SpotMode::Heal);
    assert!(close(spots[0].x, 0.5) && close(spots[0].y, 0.6));
    assert!(close(spots[0].source_x, 0.3) && close(spots[0].source_y, 0.4));
    assert!(close(spots[0].radius, 0.01) && close(spots[0].feather, 0.2));
    assert_eq!(spots[1].mode, SpotMode::Clone);
    assert!(close(spots[1].opacity, 0.5));
    assert_eq!(spots[2].mode, SpotMode::Heal);
    let rows = rows(&conversion, "RetouchAreas");
    assert_eq!(rows.len(), 2, "{rows:#?}");
    assert_eq!(rows[0].value, "3 spots");
    assert!(matches!(
        &rows[0].outcome,
        Outcome::Approximated { note, .. } if note.contains("content-aware")
    ));
    assert_eq!(rows[1].value, "1 spot");
    assert!(matches!(rows[1].outcome, Outcome::Skipped(_)));
    assert!(conversion.preset.parts().contains(&Section::Spots));
}

#[test]
fn older_retouch_info_spots_are_carried() {
    let (conversion, adjustments) = photo(
        "RetouchInfo = { \"centerX = 0.25, centerY = 0.5, radius = 0.02, sourceState = \
         sourceSetExplicitly, sourceX = 0.3, sourceY = 0.55, spotType = clone\" }",
        LANDSCAPE,
    );
    let [spot] = adjustments.spots.as_slice() else {
        panic!("one spot: {:#?}", conversion.fields);
    };
    assert_eq!(spot.mode, SpotMode::Clone);
    assert!(close(spot.x, 0.25) && close(spot.source_y, 0.55) && close(spot.radius, 0.02));
}

#[test]
fn a_custom_white_balance_is_carried() {
    let (conversion, adjustments) = photo(
        "WhiteBalance = \"Custom\", Temperature = 4950, Tint = 16, \
         CustomTemperature = 4950, CustomTint = 16",
        LANDSCAPE,
    );
    assert_eq!(adjustments.white_balance.mode, WhiteBalanceMode::Custom);
    assert!(matches!(
        outcome(&conversion, "CustomTemperature"),
        Outcome::Ignored(_)
    ));
    let (conversion, adjustments) = photo(
        "WhiteBalance = \"As Shot\", Temperature = 5250, Tint = 3",
        LANDSCAPE,
    );
    assert_eq!(adjustments.white_balance.mode, WhiteBalanceMode::AsShot);
    assert_eq!(
        outcome(&conversion, "Temperature"),
        &Outcome::Ignored("the white balance is not Custom")
    );
}

#[test]
fn process_2012_tone_is_approximated() {
    let (conversion, adjustments) = photo("Exposure2012 = 0.5, Contrast2012 = 0", LANDSCAPE);
    assert!(adjustments != Adjustments::default());
    assert!(matches!(
        outcome(&conversion, "Exposure2012"),
        Outcome::Approximated { .. }
    ));
    assert!(matches!(
        outcome(&conversion, "Contrast2012"),
        Outcome::Mapped { .. }
    ));
}

#[test]
fn catalog_information_is_not_reported_as_skipped() {
    let (conversion, _) = photo(
        "AutoWhiteVersion = 134348800, CompatibleVersion = 251920384, \
         CropConstrainAspectRatio = true, UprightVersion = 151388160, \
         UprightCenterMode = 0, PerspectiveUpright = 0, CurveRefineSaturation = 100, \
         ToneCurveRed = { 0, 0, 255, 255 }",
        LANDSCAPE,
    );
    assert_eq!(conversion.counts().skipped, 0, "{:#?}", conversion.fields);
}

#[test]
fn fields_skipped_for_one_reason_give_one_report_line() {
    let (conversion, _) = photo(
        "PerspectiveUpright = 2, UprightVersion = 151388160, UprightCenterMode = 0, \
         UprightFocalMode = 0, UprightTransformCount = 6, UprightFourSegments_0 = \"x\", \
         AutoLateralCA = 1, EnableColorAdjustments = false, HueAdjustmentRed = 30, \
         SaturationAdjustmentRed = 60",
        LANDSCAPE,
    );
    let mut lines: Vec<String> = conversion.fields.iter().filter_map(not_carried).collect();
    lines.dedup();
    assert_eq!(
        lines,
        [
            "Lightroom's Upright and Transform; level it with Geometry here",
            "Lightroom's chromatic aberration removal; Lysarkiv has Defringe",
            "HSL / Colour (turned off in Lightroom)",
        ]
    );
}

#[test]
fn a_photo_preserves_disabled_tone_curve_values() {
    let (conversion, mut adjustments) = photo(
        "EnableToneCurve = false, ToneCurvePV2012 = { 0, 0, 128, 150, 255, 255 }, \
         ParametricShadows = -20, Exposure2012 = 0.5",
        LANDSCAPE,
    );
    assert!(matches!(
        outcome(&conversion, "EnableToneCurve"),
        Outcome::Mapped { .. }
    ));
    assert_eq!(adjustments.tone_curve.point[1], [128.0, 150.0]);
    assert_eq!(adjustments.tone_curve.shadows, -20.0);
    assert!(!adjustments.section_enabled(SectionSwitch::ToneCurve));
    assert!(adjustments.for_render().tone_curve.is_default());
    assert_eq!(adjustments.for_render().light.exposure_ev, 0.5);
    adjustments.set_section_enabled(SectionSwitch::ToneCurve, true);
    assert_eq!(adjustments.for_render().tone_curve.point[1], [128.0, 150.0]);
}

#[test]
fn the_preset_path_still_skips_per_photo_fields() {
    let fields = "HasCrop = true, CropLeft = 0.1, CropTop = 0.2, CropRight = 0.9, \
                  CropBottom = 0.8, LensProfileEnable = 1, RetouchAreas = { { SpotType = \"heal\", \
                  SourceX = 0.3, OffsetY = 0.4, Masks = { { What = \"Mask/Ellipse\", X = 0.5, \
                  Y = 0.6, SizeX = 0.01 } } } }";
    let preset = convert("Preset", &settings(fields));
    assert_eq!(
        preset
            .fields
            .iter()
            .find(|report| report.field == "CropLeft")
            .map(|report| &report.outcome),
        Some(&Outcome::Skipped(Skip::PerPhoto))
    );
    let adjustments = preset.preset.apply_to(&Adjustments::default());
    assert_eq!(adjustments.geometry.crop, None);
    assert!(adjustments.spots.is_empty());
}

#[test]
fn each_lightroom_switch_turns_off_exactly_its_sections() {
    use SectionSwitch::*;
    let cases: &[(&str, &[SectionSwitch])] = &[
        ("EnableCalibration", &[Calibration]),
        ("EnableDetail", &[Sharpening, NoiseReduction]),
        ("EnableEffects", &[Effects]),
        ("EnableLensCorrections", &[Lens]),
        ("EnableSplitToning", &[ColorGrading]),
        ("EnableToneCurve", &[ToneCurve]),
        ("EnableTransform", &[Transform]),
        // Only part of this app's Colour section, so nothing turns off.
        ("EnableColorAdjustments", &[]),
        ("EnableGrayscaleMix", &[]),
    ];
    for &(flag, expected) in cases {
        let (_, adjustments) = photo(&format!("{flag} = false"), LANDSCAPE);
        let off: Vec<_> = SectionSwitch::ALL
            .into_iter()
            .filter(|&switch| !adjustments.section_enabled(switch))
            .collect();
        assert_eq!(off, expected, "{flag} = false");
        let (_, adjustments) = photo(&format!("{flag} = true"), LANDSCAPE);
        assert!(
            SectionSwitch::ALL
                .into_iter()
                .all(|switch| adjustments.section_enabled(switch)),
            "{flag} = true"
        );
    }
}

#[test]
fn detail_and_lens_switches_keep_their_values() {
    let (conversion, adjustments) = photo(
        "EnableDetail = false, Sharpness = 60, LuminanceSmoothing = 30, Clarity2012 = 25, \
         EnableLensCorrections = false, LensProfileEnable = 1, LensManualDistortionAmount = 10",
        LANDSCAPE,
    );
    assert_eq!(adjustments.detail.sharpen_amount, 60.0);
    assert_eq!(adjustments.detail.noise_luminance, 30.0);
    assert!(adjustments.geometry.profile_corrections);
    assert_ne!(adjustments.geometry.distortion, 0.0);
    assert!(adjustments.section_enabled(SectionSwitch::Presence));
    let defaults = Adjustments::default();
    let render = adjustments.for_render();
    assert_eq!(render.detail.sharpen_amount, defaults.detail.sharpen_amount);
    assert_eq!(
        render.detail.noise_luminance,
        defaults.detail.noise_luminance
    );
    assert_eq!(render.detail.clarity, 25.0);
    assert_eq!(render.geometry.distortion, defaults.geometry.distortion);
    assert!(matches!(
        outcome(&conversion, "EnableDetail"),
        Outcome::Mapped { to } if to == "Sharpening and Noise Reduction off"
    ));
}
