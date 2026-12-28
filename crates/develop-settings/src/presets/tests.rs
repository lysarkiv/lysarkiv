use std::time::Instant;

use super::*;
use crate::document::tests::lut;
use crate::history::EditHistory;
use crate::transfer::tests::edited;
use crate::{Geometry, Mask};
use image_domain::{Lut3d, VignetteStyle};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lysarkiv188-presets-{name}-{}-{:?}",
        std::process::id(),
        Instant::now()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// The transfer tests' fully edited settings, with the structured values
/// they leave at their defaults set too.
fn fully_edited() -> Adjustments {
    let mut adjustments = edited();
    adjustments.effects.vignette_style = VignetteStyle::Paint;
    adjustments
}

fn every_group() -> Vec<PresetGroup> {
    PresetGroup::all()
}

fn spec(id: &str) -> &'static ControlSpec {
    control(id).expect("registered")
}

fn no_resolve(_: &WhiteBalanceAdjustments) -> Option<TemperatureTint> {
    None
}

fn document(adjustments: Adjustments) -> EditDocument {
    EditDocument::new(
        DevelopSettings {
            process_version: crate::ProcessVersion::V6,
            adjustments,
            guides: crate::PerspectiveGuides::default(),
        },
        EditHistory::default(),
    )
}

fn preset_json(body: serde_json::Value) -> String {
    let mut value = serde_json::json!({
        "format": FORMAT,
        "version": 1,
        "name": "Look",
        "settings_schema": SETTINGS_SCHEMA_VERSION,
    });
    value
        .as_object_mut()
        .expect("object")
        .extend(body.as_object().expect("object").clone());
    value.to_string()
}

#[test]
fn a_legacy_preset_is_written_with_the_lysarkiv_format() {
    let text = preset_json(serde_json::json!({
        "format": "photo-workflow-lab-preset",
        "controls": {"light.exposure": 0.5},
    }));
    let (preset, warnings) = Preset::decode(&text).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let written = preset.encode();
    let json: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(json["format"], "lysarkiv-preset");
    assert_eq!(json["controls"]["light.exposure"], 0.5);
    assert_eq!(Preset::decode(&written).unwrap().0.encode(), written);
}

#[test]
fn a_preset_of_every_group_reproduces_every_value() {
    // Fails when a control or a section's structured value is added that a
    // preset does not carry: both come from the registry and Section::copy.
    let preset = Preset::capture("All", &fully_edited(), &every_group());
    assert_eq!(preset.apply_to(&Adjustments::default()), fully_edited());
    let (loaded, warnings) = Preset::decode(&preset.encode()).expect("decode");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(loaded, preset);
    assert_eq!(loaded.apply_to(&Adjustments::default()), fully_edited());
    // Every section has a group, and every group shows up in a row's summary.
    assert_eq!(loaded.groups(), every_group());
    for section in Section::ALL {
        assert!(
            every_group().iter().any(|group| group.section() == section),
            "{section:?}"
        );
    }
}

#[test]
fn structured_values_match_what_section_copy_copies() {
    // A section has structured values exactly when copying its controls
    // alone does not copy it whole.
    for section in Section::ALL {
        let mut controls_only = Adjustments::default();
        for spec in controls_in(section) {
            spec.store_clamped(&mut controls_only, spec.get(&fully_edited()));
        }
        let mut copied = Adjustments::default();
        section.copy(&fully_edited(), &mut copied);
        assert_eq!(
            section.has_structured_values(),
            controls_only != copied,
            "{section:?}"
        );
    }
}

#[test]
fn a_partial_preset_touches_only_its_groups() {
    for group in every_group() {
        let preset = Preset::capture("One", &fully_edited(), &[group]);
        let applied = preset.apply_to(&Adjustments::default());
        for spec in CONTROLS {
            let carried = spec.get(&fully_edited()) != spec.default
                && (group.includes(spec)
                    || (group == PresetGroup::Section(Section::WhiteBalance)
                        && spec.section == Section::WhiteBalance));
            assert_eq!(
                spec.get(&applied) != spec.default,
                carried,
                "{group:?} → {}",
                spec.id.as_str()
            );
        }
        for section in Section::ALL {
            if section != group.section() {
                assert!(section.is_default(&applied), "{group:?} set {section:?}");
            }
        }
    }
    // Onto an edited photo, the rest of it is kept.
    let mut photo = fully_edited();
    photo.light.exposure_ev = 1.5;
    let tone = Preset::capture("Tone", &Adjustments::default(), &[PresetGroup::Tone]);
    let applied = tone.apply_to(&photo);
    assert_eq!(applied.light.exposure_ev, 1.5, "Exposure is its own group");
    assert_eq!(applied.light.contrast, 0.0, "Tone resets Contrast to 0");
    assert_eq!(applied.color, photo.color);
    assert_eq!(applied.geometry, photo.geometry);
}

#[test]
fn default_groups_are_the_look_not_the_photo() {
    let defaults: Vec<&str> = PresetGroup::defaults()
        .iter()
        .map(|group| group.id())
        .collect();
    assert!(defaults.contains(&"tone"));
    assert!(defaults.contains(&"color"));
    assert!(defaults.contains(&"lut"));
    for id in [
        "exposure",
        "white_balance",
        "lens",
        "geometry",
        "spots",
        "masks",
    ] {
        assert!(!defaults.contains(&id), "{id}");
    }
    assert_eq!(
        PresetGroup::from_id("light"),
        Some(vec![PresetGroup::Exposure, PresetGroup::Tone])
    );
    assert_eq!(PresetGroup::from_id("tone"), Some(vec![PresetGroup::Tone]));
    assert_eq!(PresetGroup::from_id("nope"), None);
}

#[test]
fn values_without_their_part_behave_like_sliders() {
    let file = preset_json(serde_json::json!({
        "controls": { "black_white.red": 30, "white_balance.temperature": 3000, "white_balance.tint": 5 },
    }));
    let (preset, warnings) = Preset::decode(&file).expect("decode");
    assert!(warnings.is_empty(), "{warnings:?}");
    let applied = preset.apply_to(&Adjustments::default());
    assert!(applied.black_white.enabled);
    assert_eq!(applied.black_white.red, 30.0);
    assert_eq!(applied.white_balance.mode, WhiteBalanceMode::Custom);
    assert_eq!(applied.white_balance.temperature_k, 3000.0);
    // With its part, the part's switch wins.
    let mut off = edited();
    off.black_white.enabled = false;
    let preset = Preset::capture("Mix", &off, &[PresetGroup::Section(Section::BlackWhite)]);
    let applied = preset.apply_to(&Adjustments::default());
    assert!(!applied.black_white.enabled);
    assert_eq!(
        applied.black_white.red, off.black_white.red,
        "the mix is kept while off"
    );
}

#[test]
fn the_file_is_readable_json_in_panel_order() {
    let preset = Preset::capture(
        "Warm Fade",
        &edited(),
        &[PresetGroup::Tone, PresetGroup::Section(Section::Lut)],
    );
    let text = preset.encode();
    let value: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(value["format"], FORMAT);
    assert_eq!(value["version"], 1, "version 2 only for a partial curve");
    assert_eq!(value["settings_schema"], SETTINGS_SCHEMA_VERSION);
    assert_eq!(value["parts"], serde_json::json!(["lut"]));
    assert_eq!(value["adjustments"]["lut"]["id"], "ab".repeat(32));
    assert!(
        value["adjustments"].get("light").is_none(),
        "no default groups"
    );
    let mut ids: Vec<&str> = value["controls"]
        .as_object()
        .expect("controls")
        .keys()
        .map(String::as_str)
        .collect();
    ids.sort_by_key(|id| text.find(&format!("\"{id}\"")));
    assert_eq!(
        ids,
        [
            "light.contrast",
            "light.highlights",
            "light.shadows",
            "light.whites",
            "light.blacks",
            "lut.strength"
        ]
    );
    assert!(text.ends_with('\n') && text.contains("\n  \"name\""));
    assert!(value.get("recipe").is_none());
    // A recipe is kept as written.
    let mut with_recipe = preset.clone();
    with_recipe.set_recipe(Some(
        serde_json::json!({"film_simulation": "Classic Chrome", "x": [1, 2]}),
    ));
    let (loaded, _) = Preset::decode(&with_recipe.encode()).expect("decode");
    assert_eq!(loaded.recipe(), with_recipe.recipe());
}

#[test]
fn unknown_ids_are_skipped_values_clamped_and_newer_files_refused() {
    let file = preset_json(serde_json::json!({
        "controls": { "light.exposure": 99, "light.future": 3, "color.vibrance": "x" },
        "parts": ["future", "light", "spots"],
        "adjustments": { "spots": [] },
        "ignored": true,
    }));
    let (preset, warnings) = Preset::decode(&file).expect("decode");
    assert_eq!(
        preset.controls().collect::<Vec<_>>(),
        [(ControlId::EXPOSURE, spec("light.exposure").maximum)]
    );
    assert_eq!(
        preset.parts(),
        [Section::Spots],
        "an empty list of spots is a part"
    );
    assert_eq!(warnings.len(), 3, "{warnings:?}");

    let newer_format = preset_json(serde_json::json!({ "version": FORMAT_VERSION + 1 }));
    assert!(matches!(
        Preset::decode(&newer_format),
        Err(PresetError::NewerFormat { .. })
    ));
    let newer_schema =
        preset_json(serde_json::json!({ "settings_schema": SETTINGS_SCHEMA_VERSION + 1 }));
    assert!(matches!(
        Preset::decode(&newer_schema),
        Err(PresetError::Settings(SettingsError::NewerSchema { .. }))
    ));
    assert!(matches!(
        Preset::decode(r#"{"schema_version": 17}"#),
        Err(PresetError::NotAPreset)
    ));
    assert!(matches!(
        Preset::decode("{"),
        Err(PresetError::Malformed(_))
    ));
    let nameless = preset_json(serde_json::json!({ "name": "  " }));
    assert!(matches!(
        Preset::decode(&nameless),
        Err(PresetError::Malformed(_))
    ));
    let bad_lut = preset_json(serde_json::json!({
        "parts": ["lut"], "adjustments": { "lut": { "id": "not a hash" } },
    }));
    assert!(Preset::decode(&bad_lut).is_err());
}

#[test]
fn older_presets_migrate_like_photos() {
    // Schema 14: a vignette was Paint, so it keeps its look (#199), and
    // the style joins the preset as its Effects part.
    let schema_14 = preset_json(serde_json::json!({
        "settings_schema": 14,
        "controls": { "effects.vignette": -30, "light.contrast": 20 },
    }));
    let (preset, warnings) = Preset::decode(&schema_14).expect("decode");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(preset.parts(), [Section::Effects]);
    let applied = preset.apply_to(&Adjustments::default());
    assert_eq!(applied.effects.vignette_style, VignetteStyle::Paint);
    assert_eq!(applied.effects.vignette, -30.0);
    assert_eq!(applied.light.contrast, 20.0);
    // Re-saved at the current schema, it reads the same.
    let (again, _) = Preset::decode(&preset.encode()).expect("decode");
    assert_eq!(again, preset);

    // Schema 15 read the amounts within ±100.
    let schema_15 = preset_json(serde_json::json!({
        "settings_schema": 15,
        "controls": { "lens.vignetting": 150, "effects.vignette": -180 },
        "parts": ["effects"],
        "adjustments": { "effects": { "vignette_style": "paint" } },
    }));
    let (preset, _) = Preset::decode(&schema_15).expect("decode");
    let applied = preset.apply_to(&Adjustments::default());
    assert_eq!(applied.lens.vignetting, 100.0);
    assert_eq!(applied.effects.vignette, -100.0);

    // Schema 13 had no vignetting, so a value for it is a stray, and so
    // are masks before schema 17.
    let schema_13 = preset_json(serde_json::json!({
        "settings_schema": 13,
        "controls": { "lens.vignetting": 40, "light.whites": 10 },
        "parts": ["masks"],
        "adjustments": { "masks": serde_json::to_value(crate::document::tests::masks()).expect("masks") },
    }));
    let (preset, warnings) = Preset::decode(&schema_13).expect("decode");
    assert_eq!(
        preset.controls().collect::<Vec<_>>(),
        [(ControlId::WHITES, 10.0)]
    );
    assert!(preset.parts().is_empty());
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    // Schema 17 keeps them.
    let masks: Vec<Mask> = crate::document::tests::masks();
    let schema_17 = preset_json(serde_json::json!({
        "settings_schema": 17,
        "parts": ["masks"],
        "adjustments": { "masks": serde_json::to_value(&masks).expect("masks") },
    }));
    let (preset, _) = Preset::decode(&schema_17).expect("decode");
    assert_eq!(preset.apply_to(&Adjustments::default()).masks, masks);
}

#[test]
fn a_preset_never_carries_the_process_or_guides() {
    let mut document = document(edited());
    let preset = Preset::capture("Flat", &Adjustments::default(), &PresetGroup::defaults());
    let application = PresetApplication::apply(&mut document, &preset, FULL_AMOUNT, &no_resolve)
        .expect("changed");
    assert_eq!(
        document.committed().process_version,
        crate::ProcessVersion::V6
    );
    assert_eq!(application.step(), document.history().undo_seq());
    assert_eq!(document.history().undo_label(), Some("Apply Preset ‘Flat’"));
    // Applying it again changes nothing and records nothing.
    assert!(PresetApplication::apply(&mut document, &preset, FULL_AMOUNT, &no_resolve).is_none());
    assert_eq!(document.history().len(), 1);
}

#[test]
fn amount_interpolates_values_and_fades_a_lut() {
    let mut before = Adjustments::default();
    before.light.contrast = 10.0;
    before.lut = LutAdjustments {
        strength: 80.0,
        ..LutAdjustments::with_lut("cd".repeat(32), "Old", crate::LutInput::Display)
    };
    let mut full = before.clone();
    full.light.contrast = 50.0;
    full.light.exposure_ev = 1.0;
    full.black_white.enabled = true;
    full.lut = lut();
    full.geometry = Geometry {
        flip_horizontal: true,
        ..Geometry::default()
    };
    assert_eq!(blend(&before, &full, 0.0, &no_resolve), before);
    assert_eq!(blend(&before, &full, 100.0, &no_resolve), full);
    assert_eq!(blend(&before, &full, f32::NAN, &no_resolve), full);
    let half = blend(&before, &full, 50.0, &no_resolve);
    assert_eq!(half.light.contrast, 30.0);
    assert_eq!(half.light.exposure_ev, 0.5);
    assert!(
        half.black_white.enabled,
        "switches are the preset's above 0"
    );
    assert!(half.geometry.flip_horizontal);
    assert_eq!(
        half.lut.id, full.lut.id,
        "another LUT at a share of its strength"
    );
    assert_eq!(half.lut.strength, 20.0);
    // The same LUT: its strength interpolates.
    let mut same = full.clone();
    same.lut.strength = 100.0;
    let mut start = before.clone();
    start.lut = LutAdjustments {
        strength: 0.0,
        ..lut()
    };
    assert_eq!(blend(&start, &same, 25.0, &no_resolve).lut.strength, 25.0);
    // A preset that removes the LUT fades the photo's out.
    let mut none = full.clone();
    none.lut = LutAdjustments::default();
    let faded = blend(&before, &none, 25.0, &no_resolve);
    assert_eq!(faded.lut.id, before.lut.id);
    assert_eq!(faded.lut.strength, 60.0);
}

#[test]
fn amount_interpolates_white_balance_in_mireds() {
    let before = Adjustments::default();
    let mut full = before.clone();
    full.white_balance = WhiteBalanceAdjustments::custom(TemperatureTint::new(2500.0, 20.0));
    let resolve = |white_balance: &WhiteBalanceAdjustments| {
        resolve_white_balance(white_balance, Some(TemperatureTint::new(5000.0, 0.0)), None)
    };
    let half = blend(&before, &full, 50.0, &resolve);
    assert_eq!(half.white_balance.mode, WhiteBalanceMode::Custom);
    // Halfway between 200 and 400 mireds is 300: 3333 K.
    assert!(
        (half.white_balance.temperature_k - 3333.3).abs() < 1.0,
        "{half:?}"
    );
    assert!((half.white_balance.tint - 10.0).abs() < 0.01);
    // Unresolved (no As Shot), the preset's applies.
    assert_eq!(
        blend(&before, &full, 50.0, &no_resolve).white_balance,
        full.white_balance
    );
}

fn curved() -> (Adjustments, Adjustments) {
    let before = Adjustments::default();
    let mut full = before.clone();
    full.tone_curve = crate::tone_curve::tests::preset();
    (before, full)
}

/// How far `channel`'s blended curve is from the curve at `share` of the
/// way from `before`'s to `full`'s, in code values, at every input.
fn curve_error(
    blended: &Adjustments,
    before: &Adjustments,
    full: &Adjustments,
    channel: CurveChannel,
    share: f32,
) -> f32 {
    let curve = |adjustments: &Adjustments| {
        *adjustments
            .tone_curve
            .curves()
            .point_curve(channel)
            .expect("a point curve")
    };
    let (blended, before, full) = (curve(blended), curve(before), curve(full));
    (0..=255)
        .map(|x| {
            let x = x as f32 / 255.0;
            let (from, to) = (before.evaluate(x), full.evaluate(x));
            (255.0 * (blended.evaluate(x) - from - share * (to - from))).abs()
        })
        .fold(0.0, f32::max)
}

#[test]
fn amount_fades_the_point_curves() {
    let (before, full) = curved();
    assert_eq!(blend(&before, &full, 0.0, &no_resolve), before);
    assert_eq!(blend(&before, &full, 100.0, &no_resolve), full);
    let half = blend(&before, &full, 50.0, &no_resolve);
    // The union of both ends' inputs; outputs half way, rounded.
    assert_eq!(
        half.tone_curve.points(CurveChannel::Red),
        &[
            [0.0, 0.0],
            [44.0, 34.0],
            [110.0, 113.0],
            [180.0, 189.0],
            [255.0, 255.0]
        ]
    );
    for amount in [1.0, 10.0, 25.0, 50.0, 75.0, 99.0] {
        let blended = blend(&before, &full, amount, &no_resolve);
        for channel in POINT_CHANNELS {
            let error = curve_error(&blended, &before, &full, channel, amount / 100.0);
            assert!(error <= 1.0, "{amount} % {channel:?}: off by {error}");
        }
    }
    // 1 % is within rounding of the photo's straight line.
    let one = blend(&before, &full, 1.0, &no_resolve);
    assert!(one.tone_curve.is_channel_identity(CurveChannel::Red));
    assert!(one.tone_curve.points(CurveChannel::Red).is_empty());
    // And the other way: a preset that straightens a curve fades it out.
    let back = blend(&full, &before, 25.0, &no_resolve);
    for channel in POINT_CHANNELS {
        let error = curve_error(&back, &full, &before, channel, 0.25);
        assert!(error <= 1.0, "{channel:?}: off by {error}");
    }
}

#[test]
fn point_curves_with_many_points_fade_through_sixteen_samples() {
    let mut before = Adjustments::default();
    let mut full = before.clone();
    let wave = |phase: f32| -> Vec<[f32; 2]> {
        (0..12)
            .map(|index| {
                let x = 5.0 + 11.0 * phase + 20.0 * index as f32;
                [x, x + 8.0 * (x / 30.0 + phase).sin()]
            })
            .collect()
    };
    before
        .tone_curve
        .set_points(CurveChannel::Green, &wave(0.0))
        .unwrap();
    full.tone_curve
        .set_points(CurveChannel::Green, &wave(1.0))
        .unwrap();
    let half = blend(&before, &full, 50.0, &no_resolve);
    let points = half.tone_curve.points(CurveChannel::Green);
    assert_eq!(points.len(), MAX_CURVE_POINTS);
    assert_eq!(points[0][0], 0.0);
    assert_eq!(points[1][0], 17.0);
    assert_eq!(points[MAX_CURVE_POINTS - 1][0], 255.0);
    let error = curve_error(&half, &before, &full, CurveChannel::Green, 0.5);
    assert!(error <= 3.0, "off by {error}");
}

#[test]
fn amount_fades_the_splits_in_order() {
    let mut before = Adjustments::default();
    before.tone_curve.set_splits([5.0, 10.0, 15.0]);
    before.tone_curve.shadows = 30.0;
    let mut full = before.clone();
    full.tone_curve.set_splits([85.0, 90.0, 95.0]);
    for amount in 0..=100 {
        let blended = blend(&before, &full, amount as f32, &no_resolve);
        let splits = blended.tone_curve.splits();
        assert!(
            splits.iter().all(|split| split.fract() == 0.0)
                && splits[1] - splits[0] >= image_domain::ParametricCurve::SPLIT_GAP
                && splits[2] - splits[1] >= image_domain::ParametricCurve::SPLIT_GAP,
            "{amount} %: {splits:?}"
        );
        assert_eq!(splits[0], (5.0 + 0.8 * amount as f32).round(), "{amount} %");
    }
    let (before, full) = curved();
    assert_eq!(
        blend(&before, &full, 50.0, &no_resolve).tone_curve.splits(),
        [23.0, 46.0, 74.0]
    );
}

#[test]
fn grading_hues_blend_the_short_way_round_and_only_where_both_ends_tint() {
    let mut before = Adjustments::default();
    before.color_grading.shadow_hue = 350.0;
    before.color_grading.shadow_saturation = 20.0;
    before.color_grading.highlight_hue = 200.0;
    before.color_grading.global_hue = 90.0;
    let mut full = Adjustments::default();
    full.color_grading.shadow_hue = 30.0;
    full.color_grading.shadow_saturation = 40.0;
    full.color_grading.highlight_hue = 60.0;
    full.color_grading.highlight_saturation = 30.0;
    full.color_grading.midtone_hue = 120.0;
    full.color_grading.blending = 100.0;
    let at = |amount: f32| blend(&before, &full, amount, &no_resolve).color_grading;
    assert_eq!(at(0.0), before.color_grading);
    assert_eq!(at(100.0), full.color_grading);
    let half = at(50.0);
    // 350 → 30 through 0, not through 190.
    assert_eq!(half.shadow_hue, 10.0);
    assert_eq!(at(25.0).shadow_hue, 0.0);
    assert_eq!(at(10.0).shadow_hue, 354.0);
    assert_eq!(half.shadow_saturation, 30.0);
    // The photo's highlights have no saturation, so their hue means
    // nothing: the preset's hue applies while its saturation fades in.
    assert_eq!(half.highlight_hue, 60.0);
    assert_eq!(half.highlight_saturation, 15.0);
    // Neither end tints the midtones or the global range: the preset's.
    assert_eq!(half.midtone_hue, 120.0);
    assert_eq!(half.global_hue, 0.0);
    assert_eq!(half.blending, 75.0);
    // Fading a tint out keeps its hue.
    let out = blend(&full, &before, 50.0, &no_resolve).color_grading;
    assert_eq!(out.highlight_hue, 60.0);
    assert_eq!(out.highlight_saturation, 15.0);
    // And the arc is the short one the other way round too.
    assert_eq!(out.shadow_hue, 10.0);
}

#[test]
fn black_and_white_switches_and_its_mix_blends() {
    let mut before = Adjustments::default();
    before.color.saturation = 20.0;
    let mut full = before.clone();
    full.black_white = crate::BlackWhiteAdjustments::with_filter(crate::BlackWhiteFilter::Red);
    let at = |amount: f32| blend(&before, &full, amount, &no_resolve);
    assert_eq!(at(0.0), before);
    assert_eq!(at(100.0), full);
    let one = at(1.0);
    assert!(one.black_white.enabled, "on at any Amount above 0");
    assert_eq!(one.color.saturation, 20.0, "no pre-fade through Saturation");
    let half = at(50.0);
    assert!(half.black_white.enabled);
    assert_eq!(half.black_white.red, (full.black_white.red / 2.0).round());
    // Turning it off switches too.
    assert!(!blend(&full, &before, 1.0, &no_resolve).black_white.enabled);
}

#[test]
fn the_vignette_takes_the_style_of_its_larger_share() {
    let before = Adjustments::default();
    let mut full = before.clone();
    full.effects.vignette = -40.0;
    full.effects.vignette_style = VignetteStyle::Paint;
    assert_eq!(
        blend(&before, &full, 1.0, &no_resolve)
            .effects
            .vignette_style,
        VignetteStyle::Paint,
        "the photo has no vignette"
    );
    let mut vignetted = before.clone();
    vignetted.effects.vignette = -40.0;
    let style = |amount| {
        blend(&vignetted, &full, amount, &no_resolve)
            .effects
            .vignette_style
    };
    assert_eq!(style(25.0), VignetteStyle::default());
    assert_eq!(style(50.0), VignetteStyle::Paint);
}

/// Film grain (#265) fades in and out by its Amount alone: the grain that
/// shows keeps its Size and Roughness; between two grains every control
/// blends.
#[test]
fn grain_fades_by_its_amount_and_keeps_its_character() {
    let before = Adjustments::default();
    let mut full = before.clone();
    full.effects.grain_amount = 40.0;
    full.effects.grain_size = 75.0;
    full.effects.grain_roughness = 10.0;
    let half = blend(&before, &full, 50.0, &no_resolve).effects.grain();
    assert_eq!(
        (half.amount, half.size, half.roughness),
        (20.0, 75.0, 10.0),
        "a preset's grain fades in"
    );
    let half = blend(&full, &before, 50.0, &no_resolve).effects.grain();
    assert_eq!(
        (half.amount, half.size, half.roughness),
        (20.0, 75.0, 10.0),
        "the photo's grain fades out"
    );
    let mut grained = before.clone();
    grained.effects.grain_amount = 20.0;
    let half = blend(&grained, &full, 50.0, &no_resolve).effects.grain();
    assert_eq!((half.amount, half.size, half.roughness), (30.0, 50.0, 30.0));
    assert!(switched_parts(&before, &full).is_empty());
}

/// Grain (#265) travels with Effects: a preset holding Effects, and Copy
/// Settings or Sync with Effects ticked, carry all three controls.
#[test]
fn grain_travels_with_effects() {
    let mut photo = Adjustments::default();
    photo.effects.grain_amount = 35.0;
    photo.effects.grain_size = 60.0;
    photo.effects.grain_roughness = 80.0;
    let effects = PresetGroup::Section(Section::Effects);
    assert!(effects.saved_by_default());
    let preset = Preset::capture("Grain", &photo, &[effects]);
    let applied = preset.apply_to(&Adjustments::default()).effects.grain();
    assert_eq!(
        (applied.amount, applied.size, applied.roughness),
        (35.0, 60.0, 80.0)
    );
    let copied = crate::SettingsTransfer::new(photo.clone(), [Section::Effects])
        .apply_to(&Adjustments::default())
        .effects
        .grain();
    assert_eq!(
        (copied.amount, copied.size, copied.roughness),
        (35.0, 60.0, 80.0)
    );
    assert!(crate::SettingsTransfer::default_sections().contains(&Section::Effects));
    let light = crate::SettingsTransfer::new(photo, [Section::Light])
        .apply_to(&Adjustments::default())
        .effects
        .grain();
    assert!(!light.is_active(), "grain stays with Effects");
}

#[test]
fn switched_parts_name_what_does_not_fade() {
    let photo = Adjustments::default();
    let (_, curved) = curved();
    let mut black_white = photo.clone();
    black_white.black_white.enabled = true;
    black_white.light.contrast = 20.0;
    assert!(switched_parts(&photo, &curved).is_empty());
    assert_eq!(switched_parts(&photo, &black_white), ["Black & White"]);
    assert_eq!(switched_parts(&black_white, &photo), ["Black & White"]);
    let mut mixed = black_white.clone();
    mixed.black_white.red = 30.0;
    assert!(
        switched_parts(&black_white, &mixed).is_empty(),
        "the mix blends"
    );
    let mut framed = curved.clone();
    framed.geometry.flip_horizontal = true;
    framed.geometry.profile_corrections = !photo.geometry.profile_corrections;
    framed.masks = fully_edited().masks;
    assert_eq!(
        switched_parts(&photo, &framed),
        ["Crop & Rotate", "Profile Corrections", "Masks"]
    );
    // A LUT fades in, but replaces another at once.
    let mut looked = photo.clone();
    looked.lut = lut();
    assert!(switched_parts(&photo, &looked).is_empty());
    let mut other = photo.clone();
    other.lut = LutAdjustments::with_lut("cd".repeat(32), "Old", crate::LutInput::Display);
    assert_eq!(switched_parts(&other, &looked), ["LUT"]);
    // A camera profile (#254) is a choice: the preset's at any Amount.
    let mut profiled = photo.clone();
    profiled.profile = crate::ProfileAdjustments::named("Adobe Standard");
    assert_eq!(switched_parts(&photo, &profiled), ["Profile"]);
    assert_eq!(
        blend(&photo, &profiled, 1.0, &|_| None).profile,
        profiled.profile
    );
    assert_eq!(
        blend(&profiled, &photo, 1.0, &|_| None).profile,
        photo.profile
    );
}

#[test]
fn the_amount_amends_one_step_while_it_is_the_latest() {
    let mut document = document(Adjustments::default());
    let mut photo = document.committed().adjustments.clone();
    photo.color.saturation = 10.0;
    document.apply_adjustments(photo, "Saturation");
    let mut source = Adjustments::default();
    source.light.contrast = 40.0;
    let preset = Preset::capture("Punch", &source, &[PresetGroup::Tone]);
    let mut application =
        PresetApplication::apply(&mut document, &preset, FULL_AMOUNT, &no_resolve)
            .expect("applied");
    let steps = document.history().len();
    assert_eq!(
        application.set_amount(&mut document, 50.0, &no_resolve),
        Ok(true)
    );
    assert_eq!(document.history().len(), steps, "still one step");
    assert_eq!(document.committed().adjustments.light.contrast, 20.0);
    assert_eq!(
        document.history().undo_label(),
        Some("Apply Preset ‘Punch’ 50 %")
    );
    // 0 % removes the step; raising it again records it again.
    assert_eq!(
        application.set_amount(&mut document, 0.0, &no_resolve),
        Ok(true)
    );
    assert_eq!(document.history().len(), steps - 1);
    assert_eq!(document.history().undo_label(), Some("Saturation"));
    assert!(application.is_latest(&document));
    assert_eq!(
        application.set_amount(&mut document, 75.0, &no_resolve),
        Ok(true)
    );
    assert_eq!(document.history().len(), steps);
    assert_eq!(document.committed().adjustments.light.contrast, 30.0);
    // Undo takes the whole application back.
    assert!(document.undo());
    assert_eq!(document.committed().adjustments.light.contrast, 0.0);
    assert_eq!(document.committed().adjustments.color.saturation, 10.0);
    assert!(!application.is_latest(&document));
    assert_eq!(
        application.set_amount(&mut document, 100.0, &no_resolve),
        Err(NotLatest)
    );
    // Another edit after it ends the Amount too.
    assert!(document.redo());
    let mut other = document.committed().adjustments.clone();
    other.light.exposure_ev = 0.3;
    document.apply_adjustments(other, "Exposure");
    assert_eq!(
        application.set_amount(&mut document, 100.0, &no_resolve),
        Err(NotLatest)
    );
    assert_eq!(apply_label("A", 100.0), "Apply Preset ‘A’");
    assert_eq!(apply_label("A", 70.4), "Apply Preset ‘A’ 70 %");
}

#[test]
fn amending_keeps_guides_as_the_step_did() {
    let mut adjustments = Adjustments::default();
    adjustments.geometry.perspective_vertical = 10.0;
    let mut document = EditDocument::new(
        DevelopSettings {
            process_version: crate::ProcessVersion::LATEST,
            adjustments,
            guides: crate::document::tests::guides(),
        },
        EditHistory::default(),
    );
    let mut source = Adjustments::default();
    source.geometry.perspective_vertical = 30.0;
    source.light.contrast = 30.0;
    let preset = Preset::capture(
        "Upright",
        &source,
        &[PresetGroup::Tone, PresetGroup::Section(Section::Geometry)],
    );
    let mut application =
        PresetApplication::apply(&mut document, &preset, FULL_AMOUNT, &no_resolve)
            .expect("applied");
    assert!(
        document.committed().guides.is_empty(),
        "the framing changed"
    );
    assert_eq!(
        application.set_amount(&mut document, 50.0, &no_resolve),
        Ok(true)
    );
    assert_eq!(
        document
            .committed()
            .adjustments
            .geometry
            .perspective_vertical,
        20.0
    );
    assert!(document.committed().guides.is_empty());
    assert!(document.undo());
    assert!(
        !document.committed().guides.is_empty(),
        "undo restores them"
    );
}

fn store(root: &Path) -> PresetStore {
    PresetStore::in_dir(root)
}

#[test]
fn a_batch_saves_like_save_reading_each_group_once() {
    let root = temp_dir("batch");
    let store = store(&root);
    store
        .save(
            DEFAULT_GROUP,
            &Preset::capture("Kept", &edited(), &[PresetGroup::Tone]),
            false,
        )
        .expect("save");
    let mut batch = store.batch();
    let preset = Preset::capture("Warm / Fade: 1", &edited(), &PresetGroup::defaults());
    let path = batch.save(DEFAULT_GROUP, &preset).expect("save");
    assert_eq!(path, root.join("Presets/My Looks/Warm - Fade- 1.json"));
    // Its own earlier preset and one already there are both taken.
    for name in ["warm / fade: 1", "KEPT"] {
        let mut again = preset.clone();
        again.set_name(name);
        assert!(
            matches!(
                batch.save(DEFAULT_GROUP, &again),
                Err(PresetError::Exists { .. })
            ),
            "{name}"
        );
    }
    // Another name with the same file name gets its own file.
    let other = Preset::capture("Warm : Fade- 1", &edited(), &[PresetGroup::Tone]);
    let other_path = batch.save(DEFAULT_GROUP, &other).expect("other");
    assert_eq!(
        other_path,
        root.join("Presets/My Looks/Warm - Fade- 1 2.json")
    );
    let listed: Vec<String> = store.list()[0]
        .presets
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    assert_eq!(listed, ["Kept", "Warm / Fade: 1", "Warm : Fade- 1"]);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn the_store_saves_lists_renames_and_deletes() {
    let root = temp_dir("store");
    let store = store(&root);
    assert!(store.list().is_empty(), "no folder yet");
    let preset = Preset::capture("Warm / Fade: 1", &edited(), &PresetGroup::defaults());
    let path = store.save(DEFAULT_GROUP, &preset, false).expect("save");
    assert_eq!(path, root.join("Presets/My Looks/Warm - Fade- 1.json"));
    assert!(matches!(
        store.save(DEFAULT_GROUP, &preset, false),
        Err(PresetError::Exists { .. })
    ));
    let replaced = store.save(DEFAULT_GROUP, &preset, true).expect("replace");
    assert_eq!(replaced, path);
    // Another name with the same file name gets its own file.
    let other = Preset::capture("Warm : Fade- 1", &edited(), &[PresetGroup::Tone]);
    let other_path = store.save(DEFAULT_GROUP, &other, false).expect("save");
    assert_eq!(
        other_path,
        root.join("Presets/My Looks/Warm - Fade- 1 2.json")
    );
    // A file directly in the folder, and an unreadable one.
    fs::write(
        root.join("Presets/Loose.json"),
        Preset::capture("Loose", &edited(), &[]).encode(),
    )
    .expect("write");
    fs::write(root.join("Presets/My Looks/Broken.json"), "{").expect("write");
    fs::write(root.join("Presets/My Looks/notes.txt"), "x").expect("write");
    let folders = store.list();
    assert_eq!(folders.len(), 2);
    assert_eq!(folders[0].group, "");
    assert_eq!(folders[1].group, DEFAULT_GROUP);
    let names: Vec<&str> = folders[1]
        .presets
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(names, ["Broken", "Warm / Fade: 1", "Warm : Fade- 1"]);
    let broken = &folders[1].presets[0];
    assert!(broken.preset.is_err());
    assert!(matches!(
        store.rename(broken, "Fixed", None),
        Err(PresetError::Unreadable(_))
    ));
    assert_eq!(fs::read_to_string(&broken.path).expect("kept"), "{");

    let entry = store.find("Warm / Fade: 1", None).expect("found");
    assert!(matches!(
        store.rename(&entry, "warm : fade- 1", None),
        Err(PresetError::Exists { .. })
    ));
    let moved = store
        .rename(&entry, "Sunset", Some("Travel"))
        .expect("rename");
    assert_eq!(moved, root.join("Presets/Travel/Sunset.json"));
    assert!(!entry.path.exists());
    let sunset = store.find("Sunset", Some("Travel")).expect("found");
    assert_eq!(
        sunset
            .preset
            .as_ref()
            .expect("readable")
            .apply_to(&Adjustments::default()),
        preset.apply_to(&Adjustments::default())
    );
    assert!(matches!(
        store.find("Sunset", Some("My Looks")),
        Err(PresetError::NotFound(_))
    ));
    store.delete(&sunset).expect("delete");
    store
        .delete(broken)
        .expect("an unreadable file can be deleted");
    assert!(matches!(
        store.find("Sunset", None),
        Err(PresetError::NotFound(_))
    ));
    // No temporary files are left behind.
    let leftovers: Vec<_> = walk(&root)
        .into_iter()
        .filter(|path| path.to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_favourite_is_kept_in_its_file_through_renames_moves_and_updates() {
    let root = temp_dir("favourite");
    let store = store(&root);
    let preset = Preset::capture("Warm", &edited(), &PresetGroup::defaults());
    let path = store.save(DEFAULT_GROUP, &preset, false).expect("save");
    assert!(
        !fs::read_to_string(&path)
            .expect("file")
            .contains("favourite")
    );
    let favourite = |name: &str| {
        store
            .find(name, None)
            .expect("found")
            .preset
            .expect("readable")
            .is_favourite()
    };
    let entry = store.find("Warm", None).expect("found");
    store.set_favourite(&entry, true).expect("favourite");
    assert!(
        fs::read_to_string(&path)
            .expect("file")
            .contains("\"favourite\": true")
    );
    assert!(favourite("Warm"));
    // The flag is the preset's own: a rename and a move carry it.
    let entry = store.find("Warm", None).expect("found");
    store
        .rename(&entry, "Sunset", Some("Travel"))
        .expect("move");
    assert!(favourite("Sunset"));
    // Update replaces the settings but keeps the favourite.
    let again = Preset::capture("Sunset", &Adjustments::default(), &[PresetGroup::Tone]);
    store.save("Travel", &again, true).expect("update");
    assert!(favourite("Sunset"));
    // A copy, an export and an import are new presets: not favourites.
    let entry = store.find("Sunset", None).expect("found");
    let (copy, _) = store.duplicate(&entry).expect("duplicate");
    assert!(!copy.is_favourite());
    let exported = store.export(&entry, &root).expect("export");
    assert!(
        !fs::read_to_string(&exported)
            .expect("file")
            .contains("favourite")
    );
    store.set_favourite(&entry, false).expect("remove");
    assert!(!favourite("Sunset"));
    store.set_favourite(&entry, true).expect("again");
    let entry = store.find("Sunset", None).expect("found");
    let (imported, _) = store.import(&entry.path, "Travel").expect("import");
    assert!(!imported.is_favourite());
    // An unreadable preset is never rewritten.
    fs::write(root.join("Presets/Travel/Broken.json"), "{").expect("write");
    let broken = store.find("Broken", None).expect("found");
    assert!(matches!(
        store.set_favourite(&broken, true),
        Err(PresetError::Unreadable(_))
    ));
    let _ = fs::remove_dir_all(&root);
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for item in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = item.path();
        if path.is_dir() {
            paths.extend(walk(&path));
        }
        paths.push(path);
    }
    paths
}

#[test]
fn import_makes_names_unique_and_export_writes_json() {
    let root = temp_dir("import");
    let store = store(&root);
    let preset = Preset::capture("Look", &edited(), &[PresetGroup::Tone]);
    store.save(DEFAULT_GROUP, &preset, false).expect("save");
    let outside = root.join("outside");
    fs::create_dir_all(&outside).expect("dir");
    let entry = store.find("Look", None).expect("found");
    let exported = store.export(&entry, &outside).expect("export");
    assert_eq!(exported, outside.join("Look.json"));
    let (imported, path) = store.import(&exported, DEFAULT_GROUP).expect("import");
    assert_eq!(imported.name(), "Look 2");
    assert_eq!(path, root.join("Presets/My Looks/Look 2.json"));
    let (third, _) = store.import(&exported, DEFAULT_GROUP).expect("import");
    assert_eq!(third.name(), "Look 3");
    let (elsewhere, _) = store.import(&exported, "Shared").expect("import");
    assert_eq!(elsewhere.name(), "Look");
    // A newer preset is refused and nothing is written.
    let newer = outside.join("Newer.json");
    fs::write(&newer, preset_json(serde_json::json!({"version": 99}))).expect("write");
    assert!(store.import(&newer, DEFAULT_GROUP).is_err());
    assert_eq!(
        store
            .list()
            .iter()
            .map(|folder| folder.presets.len())
            .sum::<usize>(),
        4
    );
    let named = store
        .export(&entry, &outside.join("Mine.json"))
        .expect("export");
    assert!(Preset::decode(&fs::read_to_string(named).expect("read")).is_ok());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn file_names_are_safe() {
    assert_eq!(
        file_stem_for("a/b\\c:d*e?f\"g<h>i|j"),
        "a-b-c-d-e-f-g-h-i-j"
    );
    assert_eq!(file_stem_for("..hidden. "), "hidden");
    assert_eq!(file_stem_for("  "), "Preset");
    assert_eq!(file_stem_for("tab\tname"), "tab-name");
    assert_eq!(file_stem_for(&"x".repeat(500)).chars().count(), 100);
    assert_eq!(file_stem_for("Ærø ▸ Look"), "Ærø ▸ Look");
}

#[test]
fn a_presets_lut_is_app_wide_and_follows_a_rename() {
    let root = temp_dir("app-wide-lut");
    let store = store(&root.join("user"));
    let cube = Lut3d::from_fn(5, |[r, g, b]| [g, b, r])
        .expect("lut")
        .to_cube();
    let source = root.join("Teal.cube");
    fs::write(&source, &cube).expect("write");
    let imported = store.lut_store().import(&source, "").expect("import").entry;
    let photo = Adjustments {
        lut: LutAdjustments {
            strength: 70.0,
            ..LutAdjustments::with_lut(imported.id.clone(), "Teal", crate::LutInput::FLog2)
        },
        ..Adjustments::default()
    };
    let preset = Preset::capture("Teal", &photo, &[PresetGroup::Section(Section::Lut)]);
    store.save("Looks", &preset, false).expect("save");
    let plain = Preset::capture("Plain", &photo, &[PresetGroup::Tone]);
    store.save("Looks", &plain, false).expect("save");
    assert!(store.lut_available(&preset));
    assert!(store.lut_available(&plain));
    assert_eq!(store.prepare_lut(&preset), LutOutcome::Present);
    assert_eq!(store.prepare_lut(&plain), LutOutcome::None);
    assert_eq!(
        store.using_lut(&imported.id),
        vec![("Looks".to_owned(), "Teal".to_owned())]
    );

    // Renamed in the store: the preset is matched by fingerprint and only
    // its stored name changes.
    let renamed = store
        .lut_store()
        .rename(&imported, "Teal Film", Some("Film"))
        .expect("rename");
    let names = |id: &str, _: &str| (id == renamed.id).then(|| renamed.name.clone());
    assert_eq!(store.rename_luts(names).expect("rename"), 1);
    assert_eq!(store.rename_luts(names).expect("again"), 0);
    let reread = store
        .find("Teal", Some("Looks"))
        .expect("find")
        .preset
        .expect("read");
    let lut = reread.lut().expect("lut");
    assert_eq!(lut.name, "Teal Film");
    assert_eq!(lut.id.as_deref(), Some(imported.id.as_str()));
    assert!(store.lut_available(&reread));

    // A LUT the store lacks: the rest applies without it.
    let mut stranger = photo.clone();
    stranger.lut.id = Some("ef".repeat(32));
    let orphan = Preset::capture(
        "Orphan",
        &stranger,
        &[PresetGroup::Section(Section::Lut), PresetGroup::Tone],
    );
    assert!(!store.lut_available(&orphan));
    assert!(matches!(
        store.prepare_lut(&orphan),
        LutOutcome::Missing { .. }
    ));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn an_amount_drag_previews_without_recording() {
    let mut document = document(Adjustments::default());
    let mut source = Adjustments::default();
    source.light.contrast = 40.0;
    let preset = Preset::capture("Punch", &source, &[PresetGroup::Tone]);
    let application = PresetApplication::apply(&mut document, &preset, FULL_AMOUNT, &no_resolve)
        .expect("applied");
    let steps = document.history().len();
    assert!(application.preview_amount(&mut document, 25.0, &no_resolve));
    assert_eq!(document.live().adjustments.light.contrast, 10.0);
    assert_eq!(document.committed().adjustments.light.contrast, 40.0);
    assert_eq!(document.history().len(), steps);
    document.cancel_preview();
    assert_eq!(document.live().adjustments.light.contrast, 40.0);
    assert!(document.undo());
    assert!(!application.preview_amount(&mut document, 25.0, &no_resolve));
    assert_eq!(document.live().adjustments.light.contrast, 0.0);
}

#[test]
fn a_hover_preview_keeps_the_process_and_records_nothing() {
    let mut document = document(Adjustments::default());
    let mut look = Adjustments::default();
    look.color.saturation = 30.0;
    document.preview_adjustments(look);
    assert_eq!(document.live().adjustments.color.saturation, 30.0);
    assert_eq!(document.live().process_version, crate::ProcessVersion::V6);
    assert!(document.history().is_empty());
    document.cancel_preview();
    assert_eq!(document.live().adjustments.color.saturation, 0.0);
}

#[test]
fn every_group_has_a_distinct_short_label() {
    let labels: Vec<&str> = PresetGroup::all()
        .into_iter()
        .map(PresetGroup::short_label)
        .collect();
    let mut unique = labels.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), labels.len(), "{labels:?}");
    assert!(
        labels
            .iter()
            .all(|label| !label.is_empty() && label.len() <= 8)
    );
}

#[test]
fn duplicates_and_unique_names_stay_in_the_group() {
    let root = temp_dir("duplicate");
    let store = store(&root);
    let preset = Preset::capture("Look", &edited(), &[PresetGroup::Tone]);
    store.save("Film", &preset, false).expect("save");
    assert_eq!(store.unique_name("Film", "Look"), "Look 2");
    assert_eq!(store.unique_name("Film", "look"), "look 2");
    assert_eq!(store.unique_name("Other", "Look"), "Look");
    let entry = store.find("Look", Some("Film")).expect("found");
    let (copy, path) = store.duplicate(&entry).expect("duplicate");
    assert_eq!(copy.name(), "Look 2");
    assert_eq!(path, root.join("Presets/Film/Look 2.json"));
    assert_eq!(copy.groups(), preset.groups());
    assert_eq!(store.unique_name("Film", "Look"), "Look 3");
    let _ = fs::remove_dir_all(&root);
}

fn curve(points: &[[f32; 2]]) -> crate::CurvePoints {
    crate::sanitized_points(points).expect("points")
}

#[test]
fn a_partial_tone_curve_sets_only_its_curves() {
    let mut source = Adjustments::default();
    source.tone_curve.point = curve(&[[0.0, 20.0], [128.0, 140.0], [255.0, 255.0]]);
    source.tone_curve.red = curve(&[[0.0, 0.0], [255.0, 230.0]]);
    source.tone_curve.set_splits([30.0, 50.0, 70.0]);
    let mut preset = Preset::from_parts(
        "Curve",
        &[("tone_curve.darks", 12.0), ("light.contrast", 500.0)],
        &[Section::ToneCurve],
        &source,
    );
    preset.set_tone_curve_parts(Some(&[CurveChannel::Rgb, CurveChannel::Parametric]));
    assert_eq!(
        preset.controls().collect::<Vec<_>>(),
        [
            (ControlId::CONTRAST, spec("light.contrast").maximum),
            (control("tone_curve.darks").expect("darks").id, 12.0)
        ],
        "clamped, in panel order"
    );

    let mut target = Adjustments::default();
    target.tone_curve.blue = curve(&[[0.0, 10.0], [255.0, 255.0]]);
    target.tone_curve.red = curve(&[[0.0, 5.0], [255.0, 255.0]]);
    let applied = preset.apply_to(&target);
    assert_eq!(applied.tone_curve.point, source.tone_curve.point);
    assert_eq!(applied.tone_curve.splits(), [30.0, 50.0, 70.0]);
    assert_eq!(applied.tone_curve.red, target.tone_curve.red, "not held");
    assert_eq!(applied.tone_curve.blue, target.tone_curve.blue);
    assert_eq!(applied.tone_curve.darks, 12.0);

    // Version 2 on disk, and back the same.
    let text = preset.encode();
    let value: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(value["version"], 2);
    assert_eq!(
        value["tone_curve_parts"],
        serde_json::json!(["parametric", "rgb"])
    );
    let (decoded, warnings) = Preset::decode(&text).expect("decode");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(decoded, preset);
    assert_eq!(decoded.apply_to(&target), applied);

    // Every curve is the whole part: version 1, as before.
    preset.set_tone_curve_parts(Some(&CurveChannel::ALL));
    assert_eq!(preset.tone_curve_parts(), None);
    let whole: Value = serde_json::from_str(&preset.encode()).expect("json");
    assert_eq!(whole["version"], 1);
    assert!(whole.get("tone_curve_parts").is_none());
    assert_eq!(
        preset.apply_to(&target).tone_curve.red,
        source.tone_curve.red
    );
}

#[test]
fn unknown_tone_curve_parts_are_skipped() {
    let file = preset_json(serde_json::json!({
        "version": 2,
        "parts": ["tone_curve"],
        "tone_curve_parts": ["red", "ultraviolet"],
        "adjustments": { "tone_curve": { "red": [[0, 0], [255, 200]] } },
    }));
    let (preset, warnings) = Preset::decode(&file).expect("decode");
    assert_eq!(preset.tone_curve_parts(), Some(&[CurveChannel::Red][..]));
    assert_eq!(warnings.len(), 1, "{warnings:?}");

    let nothing = preset_json(serde_json::json!({
        "version": 2,
        "parts": ["tone_curve"],
        "tone_curve_parts": ["ultraviolet"],
    }));
    let (preset, _) = Preset::decode(&nothing).expect("decode");
    assert!(
        preset.parts().is_empty(),
        "a part holding nothing is dropped"
    );
    let malformed = preset_json(serde_json::json!({
        "version": 2, "parts": ["tone_curve"], "tone_curve_parts": "red",
    }));
    assert!(matches!(
        Preset::decode(&malformed),
        Err(PresetError::Malformed(_))
    ));
}

/// Renaming "dodge" to "Dodge" (or its group "film" to "Film") is the same
/// file on a case-insensitive disk: the rename must keep it, not write
/// the new name over it and then delete it.
#[test]
fn a_case_only_rename_keeps_the_preset() {
    let root = temp_dir("case-rename");
    let store = store(&root);
    let preset = Preset::capture("dodge", &edited(), &PresetGroup::defaults());
    store.save("film", &preset, false).expect("save");
    let entry = store.find("dodge", Some("film")).expect("found");
    let renamed = store.rename(&entry, "Dodge", None).expect("rename");
    assert_eq!(
        renamed.file_name().and_then(|name| name.to_str()),
        Some("Dodge.json")
    );
    let entry = store.find("Dodge", Some("film")).expect("kept");
    assert_eq!(entry.name, "Dodge");
    assert!(entry.preset.is_ok(), "still readable");
    let moved = store
        .rename(&entry, "Dodge", Some("Film"))
        .expect("regroup");
    assert!(moved.exists(), "the group's case changes, the file stays");
    let names: Vec<String> = store
        .list()
        .into_iter()
        .flat_map(|folder| folder.presets)
        .map(|entry| entry.name)
        .collect();
    assert_eq!(names, ["Dodge"]);
    let _ = fs::remove_dir_all(&root);
}

/// "Café" typed with "é" (NFC) and with a combining accent (NFD) is one
/// name, as it is one file on macOS's APFS: saving or renaming another
/// preset to the other spelling is refused, never written over the first.
#[test]
fn a_name_differing_only_in_unicode_form_is_the_same_name() {
    let root = temp_dir("nfd");
    let store = store(&root);
    let nfd = "Cafe\u{301}";
    let nfc = "Caf\u{e9}";
    assert!(same_name(nfd, &nfc.to_uppercase()));
    let first = Preset::capture(nfd, &edited(), &PresetGroup::defaults());
    let first_path = store.save(DEFAULT_GROUP, &first, false).expect("first");
    let second = Preset::capture(nfc, &edited(), &[PresetGroup::Tone]);
    assert!(matches!(
        store.save(DEFAULT_GROUP, &second, false),
        Err(PresetError::Exists { .. })
    ));
    assert_eq!(store.find(nfd, None).expect("found").path, first_path);
    let other = Preset::capture("Other", &edited(), &[PresetGroup::Tone]);
    store.save(DEFAULT_GROUP, &other, false).expect("other");
    let entry = store.find("Other", None).expect("found");
    assert!(matches!(
        store.rename(&entry, nfc, None),
        Err(PresetError::Exists { .. })
    ));
    let (read, _) =
        Preset::decode(&fs::read_to_string(&first_path).expect("kept")).expect("readable");
    assert_eq!(read.name(), nfd, "the first is untouched");
    assert!(entry.path.exists(), "the refused rename keeps Other");
    assert_eq!(store.unique_name(DEFAULT_GROUP, nfc), format!("{nfc} 2"));
    // Replacing on purpose writes the first preset's own file.
    let replaced = store.save(DEFAULT_GROUP, &second, true).expect("replace");
    assert_eq!(replaced, first_path);
    let count = store
        .list()
        .into_iter()
        .map(|folder| folder.presets.len())
        .sum::<usize>();
    assert_eq!(count, 2);
    let _ = fs::remove_dir_all(&root);
}

/// A file name in the other Unicode form is taken whatever the disk does
/// with it (a case- and form-sensitive disk keeps both files).
#[test]
fn unique_path_takes_a_file_name_in_another_unicode_form() {
    let root = temp_dir("nfd-path");
    fs::create_dir_all(&root).expect("dir");
    fs::write(root.join("Cafe\u{301}.json"), "{}").expect("write");
    let path = super::unique_path(&root, "CAF\u{c9}", None);
    assert_eq!(path, root.join("CAF\u{c9} 2.json"));
    let own = root.join("Cafe\u{301}.json");
    assert_eq!(
        super::unique_path(&root, "Caf\u{e9}", Some(&own)),
        root.join("Caf\u{e9}.json"),
        "its own file name may be reused"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_preset_carries_a_film_look_whole_and_switches_it_at_any_amount() {
    // #478: like a LUT reference, the film look travels by its hashes and
    // names, also when its data is not installed.
    let source = Adjustments {
        film: Some(crate::film::tests::look()),
        ..Adjustments::default()
    };
    let film = PresetGroup::Section(Section::Film);
    assert!(PresetGroup::defaults().contains(&film));
    let preset = Preset::capture("Portra", &source, &[film]);
    assert!(preset.parts().contains(&Section::Film));
    let (loaded, warnings) = Preset::decode(&preset.encode()).expect("decode");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(loaded.apply_to(&Adjustments::default()).film, source.film);
    assert_eq!(preset.groups(), [film]);

    // A preset without the Film group keeps the photo's film look.
    let tone = Preset::capture("Tone", &Adjustments::default(), &[PresetGroup::Tone]);
    assert_eq!(tone.apply_to(&source).film, source.film);

    let full = loaded.apply_to(&Adjustments::default());
    let half = blend(&Adjustments::default(), &full, 50.0, &no_resolve);
    assert_eq!(half.film, source.film);
    assert_eq!(switched_parts(&Adjustments::default(), &full), ["Film"]);
}
