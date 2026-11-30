use std::time::Instant;

use super::*;
use crate::document::tests::lut;
use crate::history::EditHistory;
use crate::transfer::tests::edited;
use crate::{Geometry, Mask};
use image_domain::{Lut3d, VignetteStyle};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pwl188-presets-{name}-{}-{:?}",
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
        .filter(|path| path.to_string_lossy().contains(".partial"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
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
fn a_presets_lut_follows_it_to_another_catalog() {
    let root = temp_dir("shelf");
    let store = store(&root.join("user"));
    let catalog_a = root.join("a.luts");
    let catalog_b = root.join("b.luts");
    let cube = Lut3d::from_fn(5, |[r, g, b]| [g, b, r])
        .expect("lut")
        .to_cube();
    let source = root.join("Teal.cube");
    fs::write(&source, &cube).expect("write");
    let imported = luts::import(&catalog_a, &source).expect("import");
    let photo = Adjustments {
        lut: LutAdjustments {
            strength: 70.0,
            ..LutAdjustments::with_lut(imported.id.clone(), "Teal", crate::LutInput::FLog2)
        },
        ..Adjustments::default()
    };
    let preset = Preset::capture("Teal", &photo, &[PresetGroup::Section(Section::Lut)]);
    store.shelve_lut(&preset, &catalog_a).expect("shelve");
    store
        .shelve_lut(&preset, &catalog_a)
        .expect("once per hash");
    let shelf = luts::list(store.shelf_dir());
    assert_eq!(shelf.len(), 1);
    assert_eq!(shelf[0].name, "Teal");
    assert_eq!(shelf[0].input, crate::LutInput::FLog2);

    assert_eq!(
        store.prepare_lut(&preset, Some(&catalog_a)),
        LutOutcome::Present
    );
    assert_eq!(
        store.prepare_lut(&preset, Some(&catalog_b)),
        LutOutcome::Imported {
            name: "Teal".to_owned()
        }
    );
    assert_eq!(
        store.prepare_lut(&preset, Some(&catalog_b)),
        LutOutcome::Present
    );
    assert_eq!(luts::list(&catalog_b).len(), 1, "imported once");
    assert!(luts::has_lut(&catalog_b, &imported.id));

    // Neither the library nor the shelf: the rest applies without it.
    let mut stranger = photo.clone();
    stranger.lut.id = Some("ef".repeat(32));
    let orphan = Preset::capture(
        "Orphan",
        &stranger,
        &[PresetGroup::Section(Section::Lut), PresetGroup::Tone],
    );
    assert!(matches!(
        store.prepare_lut(&orphan, Some(&catalog_b)),
        LutOutcome::Missing { .. }
    ));
    let own = Adjustments {
        lut: lut(),
        ..Adjustments::default()
    };
    let applied = orphan.without_lut().apply_to(&own);
    assert_eq!(applied.lut, own.lut, "the photo keeps its own LUT");
    assert!(orphan.without_lut().lut().is_none());
    assert!(store.shelve_lut(&orphan, &catalog_a).is_err());
    assert_eq!(
        store.prepare_lut(&Preset::capture("None", &photo, &[PresetGroup::Tone]), None),
        LutOutcome::None
    );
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

#[test]
fn lut_availability_reads_without_importing() {
    let root = temp_dir("available");
    let store = store(&root.join("user"));
    let catalog_a = root.join("a.luts");
    let catalog_b = root.join("b.luts");
    let source = root.join("Warm.cube");
    fs::write(
        &source,
        Lut3d::from_fn(5, |[r, g, b]| [b, r, g])
            .expect("lut")
            .to_cube(),
    )
    .expect("write");
    let imported = luts::import(&catalog_a, &source).expect("import");
    let photo = Adjustments {
        lut: LutAdjustments::with_lut(imported.id.clone(), "Warm", crate::LutInput::Display),
        ..Adjustments::default()
    };
    let preset = Preset::capture("Warm", &photo, &[PresetGroup::Section(Section::Lut)]);
    assert!(store.lut_available(&preset, Some(&catalog_a)));
    assert!(!store.lut_available(&preset, Some(&catalog_b)));
    store.shelve_lut(&preset, &catalog_a).expect("shelve");
    assert!(store.lut_available(&preset, Some(&catalog_b)));
    assert!(luts::list(&catalog_b).is_empty(), "nothing imported");
    let plain = Preset::capture("Plain", &photo, &[PresetGroup::Tone]);
    assert!(store.lut_available(&plain, Some(&catalog_b)));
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
