//! The import's dry run and writing, on the synthetic fixtures in
//! `tests/fixtures` (#175): made-up values with a film look's structure.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use develop_settings::presets::{MAX_NAME_CHARS, Preset, PresetStore};
use develop_settings::{Adjustments, ProfileAdjustments, Section};
use preset_import::{
    Action, Existing, FALLBACK_GROUP, Format, Tool, apply, apply_with, find_files, plan,
    plan_found, read_file, read_preset, remove_written, report, restore_written, to_write,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// The mixed pack (#255): a template named `.json`, one that returns its
/// table, a classic template, a Camera Raw preset, a Lysarkiv preset, JSON that
/// is no preset, and a text file the folder walk leaves out.
fn mixed() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/mixed/Synthetic Mixed Pack")
}

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "lysarkiv175-preset-import-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        Self(path)
    }

    fn store(&self) -> PresetStore {
        PresetStore::in_dir(&self.0)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_review_without_catalog_cameras_keeps_available_film_and_can_restore_a_missing_reference() {
    use preset_import::profiles::{Choice, Inventory, Problem, ProfileReview};

    let workspace = Workspace::new("profile-options");
    let store = workspace.store();
    let source = workspace.0.join("pack");
    fs::create_dir(&source).expect("pack");
    let film = source.join("Film.dcp");
    let parts = camera_profiles::synthetic_parts("Synthetic Film", "Test Camera", 1.0);
    fs::write(&film, camera_profiles::write(&parts)).expect("profile");
    for (name, profile) in [("A", "Synthetic Film"), ("B", "Absent")] {
        fs::write(
            source.join(format!("{name}.lrtemplate")),
            format!(
                "s = {{ title = \"{name}\", type = \"Develop\", value = {{ settings = \
                 {{ Contrast2012 = 7, CameraProfile = \"{profile}\" }} }} }}"
            ),
        )
        .expect("preset");
    }
    let mut plan = plan(&source, &store, None).expect("plan");
    let inventory = Inventory::read(Vec::new(), [], [film.clone()]);
    let mut review = ProfileReview::new(&plan, &inventory, true);
    assert_eq!(review.rows[&Problem::Uncovered].choice, Choice::Keep);
    let existing = Existing::read(&store);
    plan.regroup_reviewed(&existing, None, &review);
    assert_eq!(
        inventory
            .needed_sources(&plan)
            .into_iter()
            .collect::<Vec<_>>(),
        [film.as_path()]
    );
    let target = Adjustments {
        profile: ProfileAdjustments::embedded(),
        ..Adjustments::default()
    };
    let preset = &plan.items[1]
        .conversion
        .as_ref()
        .expect("conversion")
        .preset;
    let edits = preset.apply_to(&target);
    assert_eq!(
        edits.profile, target.profile,
        "omit the missing profile rather than clearing the photo's choice"
    );
    assert_ne!(edits, target, "keep the preset's other edits");

    review.choose("missing", "keep").expect("choice");
    plan.regroup_reviewed(&existing, None, &review);
    assert_eq!(
        plan.items[1]
            .conversion
            .as_ref()
            .expect("conversion")
            .preset
            .profile()
            .expect("named")
            .name,
        "Absent"
    );
}

#[test]
fn defaults_do_not_duplicate_presets_imported_with_the_original_profile() {
    use preset_import::profiles::{Inventory, ProfileReview};

    let workspace = Workspace::new("old-profile-references");
    let store = workspace.store();
    for (name, profile) in [("Colour", "Adobe Standard"), ("Film", "Absent")] {
        fs::write(
            workspace.0.join(format!("{name}.lrtemplate")),
            format!(
                "s = {{ title = \"{name}\", type = \"Develop\", value = {{ settings = \
                 {{ Contrast2012 = 7, CameraProfile = \"{profile}\" }} }} }}"
            ),
        )
        .expect("preset");
    }
    let mut import = plan(&workspace.0, &store, None).expect("plan");
    let (saved, error) = apply(&import, &store);
    assert_eq!(saved.len(), 2);
    assert!(error.is_none());

    let review = ProfileReview::new(&import, &Inventory::default(), true);
    assert_eq!(review.rows.len(), 2);
    import.regroup_reviewed(&Existing::read(&store), None, &review);
    assert_eq!(import.to_import(), 0);
    assert!(
        import
            .items
            .iter()
            .all(|item| item.action == Action::AlreadyImported)
    );
}

#[test]
fn a_template_and_its_camera_raw_twin_convert_alike() {
    let template =
        read_file(&fixtures().join("Synthetic Pack/Synthetic Film.lrtemplate")).expect("template");
    let xmp = read_file(&fixtures().join("xmp/Synthetic Film.xmp")).expect("xmp");
    let from_template = preset_import::convert("x", &template);
    let from_xmp = preset_import::convert("x", &xmp);
    assert_eq!(from_template.preset, from_xmp.preset);
    assert_eq!(from_template.counts(), from_xmp.counts());
    assert!(from_template.missing_tools().is_empty());
    assert_eq!(
        from_template
            .preset
            .apply_to(&Default::default())
            .profile
            .name,
        "Adobe Standard"
    );
    assert_eq!(xmp.group.as_deref(), Some("Synthetic Camera Raw Pack"));
}

#[test]
fn the_dry_run_names_groups_and_writes_nothing() {
    let workspace = Workspace::new("dry-run");
    let store = workspace.store();
    let plan = plan(&fixtures(), &store, None).expect("plan");
    let summary: Vec<(&str, &str, &Action)> = plan
        .items
        .iter()
        .map(|item| (item.group.as_str(), item.name.as_str(), &item.action))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("Synthetic Pack", "Synthetic Fade", &Action::Import),
            ("Synthetic Pack", "Synthetic Film", &Action::Import),
            ("Synthetic Pack", "Synthetic Haze", &Action::Empty),
            (
                "Synthetic Camera Raw Pack",
                "Synthetic Film",
                &Action::Import
            ),
        ]
    );
    assert_eq!(plan.items[3].format, Some(Format::Xmp));
    assert_eq!(plan.to_import(), 3);
    assert_eq!(
        plan.groups(),
        vec![
            "Synthetic Pack".to_owned(),
            "Synthetic Camera Raw Pack".to_owned()
        ]
    );
    let tools: Vec<(Tool, usize)> = plan
        .missing_tools()
        .into_iter()
        .map(|usage| (usage.tool, usage.presets))
        .collect();
    assert_eq!(tools, vec![(Tool::Dehaze, 1)]);
    let text = report(&plan, true);
    assert!(
        text.contains("4 presets found, 3 to import into 2 groups"),
        "{text}"
    );
    assert!(
        text.contains("Synthetic Haze [lrtemplate] nothing to import"),
        "{text}"
    );
    assert!(
        // Mapped, or approximated where no Adobe Standard is installed.
        text.contains("CameraProfile = “Adobe Standard”: Profile ▸ Adobe Standard"),
        "{text}"
    );
    assert!(!store.presets_dir().exists(), "a dry run writes nothing");
}

#[test]
fn a_single_pack_plans_without_writing_and_imports_only_once() {
    let workspace = Workspace::new("single-pack");
    let store = workspace.store();
    let source = fixtures().join("Synthetic Pack");
    let dry_run = plan(&source, &store, None).unwrap();
    assert_eq!(dry_run.items.len(), 3);
    assert_eq!(dry_run.to_import(), 2);
    assert_eq!(dry_run.groups(), ["Synthetic Pack"]);
    assert_eq!(dry_run.missing_tools()[0].tool, Tool::Dehaze);
    assert!(!store.presets_dir().exists(), "planning writes nothing");

    let (written, failed) = apply(&dry_run, &store);
    assert_eq!(failed, None);
    assert_eq!(written.len(), 2);
    let group = store.presets_dir().join("Synthetic Pack");
    assert!(group.join("Synthetic Film.json").is_file());
    assert!(group.join("Synthetic Fade.json").is_file());
    assert_eq!(plan(&source, &store, None).unwrap().to_import(), 0);
}

#[test]
fn importing_writes_presets_once_and_renames_clashes() {
    let workspace = Workspace::new("write");
    let store = workspace.store();
    let first = plan(&fixtures(), &store, Some("My Looks")).expect("plan");
    assert_eq!(first.groups(), vec!["My Looks".to_owned()]);
    // The template and its twin are the same preset by the same name.
    assert_eq!(first.items[3].action, Action::AlreadyImported);
    let (written, failed) = apply(&first, &store);
    assert_eq!(failed, None);
    assert_eq!(written.len(), 2);
    for file in &written {
        assert_eq!(fs::read_to_string(&file.path).expect("written"), file.text);
    }
    let names: Vec<String> = store
        .list()
        .into_iter()
        .flat_map(|folder| folder.presets.into_iter().map(|entry| entry.name))
        .collect();
    assert_eq!(names, vec!["Synthetic Fade", "Synthetic Film"]);

    let again = plan(&fixtures(), &store, Some("My Looks")).expect("plan again");
    assert_eq!(
        again.to_import(),
        0,
        "the same presets are not imported twice"
    );

    // A different preset already by that name: the import is renamed.
    let fade = written
        .iter()
        .find(|file| file.name == "Synthetic Fade")
        .expect("fade");
    fs::write(&fade.path, fade.text.replace("236", "200")).expect("edit");
    let renamed = plan(&fixtures(), &store, Some("My Looks")).expect("plan renamed");
    assert_eq!(renamed.items[0].name, "Synthetic Fade 2");
    assert_eq!(
        renamed.items[0].action,
        Action::Rename {
            from: "Synthetic Fade".to_owned()
        }
    );
}

#[test]
fn a_profile_typo_in_a_saved_preset_does_not_duplicate_on_import() {
    let workspace = Workspace::new("profile-typo");
    let store = workspace.store();
    let source = workspace.0.join("Synthetic.lrtemplate");
    fs::write(
        &source,
        br#"s = { title = "Synthetic", type = "Develop", value = { settings = { CameraProfile = "KAdobe Standard" } } }"#,
    )
    .expect("synthetic Lightroom preset");
    let old = Preset::from_parts(
        "Synthetic",
        &[],
        &[Section::Profile],
        &Adjustments {
            profile: ProfileAdjustments::named("KAdobe Standard"),
            ..Adjustments::default()
        },
    );
    let saved = store.save("My Looks", &old, false).expect("old preset");

    let again = plan(&source, &store, Some("My Looks")).expect("re-import plan");
    assert_eq!(again.items[0].action, Action::AlreadyImported);
    let (written, failed) = apply(&again, &store);
    assert_eq!(failed, None);
    assert!(written.is_empty());
    assert_eq!(
        fs::read_to_string(saved).expect("saved preset"),
        old.encode()
    );
}

#[test]
fn unreadable_and_foreign_files_are_reported_not_imported() {
    let workspace = Workspace::new("foreign");
    let source = workspace.0.join("source");
    fs::create_dir_all(source.join(".hidden")).expect("source");
    fs::write(source.join("broken.lrtemplate"), "s = { title = ").expect("broken");
    fs::write(
        source.join("export.lrtemplate"),
        "s = { title = \"Web\", type = \"Export\", value = {} }",
    )
    .expect("export");
    fs::write(source.join("script.lrtemplate"), "s = os.execute(\"true\")").expect("script");
    fs::write(source.join("notes.txt"), "not a preset").expect("notes");
    fs::write(source.join(".hidden/x.lrtemplate"), "s = {}").expect("hidden");
    let store = PresetStore::in_dir(&workspace.0.join("lysarkiv"));
    let plan = plan(&source, &store, None).expect("plan");
    assert_eq!(plan.items.len(), 3);
    assert!(
        plan.items
            .iter()
            .all(|item| matches!(item.action, Action::Unreadable(_)))
    );
    assert!(plan.items.iter().all(|item| item.group == "source"));
    assert_eq!(apply(&plan, &store).0.len(), 0);

    assert_eq!(blank_group(&workspace.0), FALLBACK_GROUP);
}

/// The group a preset goes into when the group asked for is blank.
fn blank_group(root: &Path) -> String {
    let file = root.join("Lone.lrtemplate");
    fs::write(
        &file,
        "s = { title = \"Lone\", type = \"Develop\", value = { settings = { Saturation = 5 } } }",
    )
    .expect("lone");
    let store = PresetStore::in_dir(&root.join("lysarkiv-lone"));
    let plan = plan(&file, &store, Some("  ")).expect("plan");
    plan.items[0].group.clone()
}

#[test]
fn regrouping_equals_planning_into_that_group() {
    let workspace = Workspace::new("regroup");
    let store = workspace.store();
    let mut regrouped = plan(&fixtures(), &store, None).expect("plan");
    regrouped.regroup(&store, Some("My Looks"));
    assert_eq!(
        regrouped,
        plan(&fixtures(), &store, Some("My Looks")).expect("plan into")
    );
    regrouped.regroup(&store, None);
    assert_eq!(
        regrouped,
        plan(&fixtures(), &store, None).expect("plan again")
    );
    assert_eq!(regrouped.items[3].pack, "Synthetic Camera Raw Pack");
}

#[test]
fn an_import_is_taken_back_and_put_back_whole() {
    let workspace = Workspace::new("undo");
    let store = workspace.store();
    fs::create_dir_all(store.presets_dir().join("Synthetic Pack")).expect("group");
    let plan = plan(&fixtures().join("Synthetic Pack"), &store, None).expect("plan");
    let (written, failed) = apply(&plan, &store);
    assert_eq!((written.len(), failed), (2, None));

    assert_eq!(remove_written(&written), 0);
    assert!(written.iter().all(|file| !file.path.exists()));
    assert!(!store.presets_dir().join("Synthetic Pack").exists());
    assert_eq!(restore_written(&written), Ok(0));
    for file in &written {
        assert_eq!(fs::read_to_string(&file.path).expect("back"), file.text);
    }

    // A preset changed since is kept by the undo, and not overwritten by
    // the redo.
    fs::write(&written[0].path, "{}").expect("change");
    assert_eq!(remove_written(&written), 1);
    assert!(written[0].path.exists() && !written[1].path.exists());
    assert_eq!(restore_written(&written), Ok(1));
    assert_eq!(fs::read_to_string(&written[0].path).expect("kept"), "{}");
    assert_eq!(
        fs::read_to_string(&written[1].path).expect("back"),
        written[1].text
    );
}

/// A one-control Develop preset titled `title` (a Lua string body).
fn titled(dir: &Path, file: &str, title: &str, saturation: i32) -> PathBuf {
    let path = dir.join(file);
    fs::write(
        &path,
        format!(
            "s = {{ title = \"{title}\", type = \"Develop\", \
             value = {{ settings = {{ Saturation = {saturation} }} }} }}"
        ),
    )
    .expect("preset");
    path
}

/// A preset of `saturation` saved as `name` in group "Pack" of `store`.
fn save_existing(store: &PresetStore, name: &str, saturation: f32) {
    let preset = Preset::from_parts(
        name,
        &[("color.saturation", saturation)],
        &[],
        &Default::default(),
    );
    store.save("Pack", &preset, false).expect("existing");
}

/// Plans `source` into "Pack" of `store`, checks every planned name is the
/// one written, and that nothing stopped the batch.
fn import_as_planned(source: &Path, store: &PresetStore) -> Vec<String> {
    let plan = plan(source, store, Some("Pack")).expect("plan");
    let (written, failed) = apply(&plan, store);
    assert_eq!(failed, None);
    let planned: Vec<&str> = plan
        .items
        .iter()
        .filter(|item| item.action.imports())
        .map(|item| item.name.as_str())
        .collect();
    let names: Vec<String> = written.iter().map(|file| file.name.clone()).collect();
    assert_eq!(names, planned, "written as the dry run said");
    names
}

#[test]
fn names_differing_only_in_unicode_case_are_one_name() {
    let workspace = Workspace::new("unicode-case");
    let store = PresetStore::in_dir(&workspace.0.join("lysarkiv"));
    save_existing(&store, "Été", 30.0);
    let source = workspace.0.join("source");
    fs::create_dir_all(&source).expect("source");
    titled(&source, "a.lrtemplate", "ÉTÉ", 12);
    titled(&source, "b.lrtemplate", "Later", 5);
    assert_eq!(import_as_planned(&source, &store), ["ÉTÉ 2", "Later"]);

    // The same values under a name differing only in case: already there.
    let again = plan(&source, &store, Some("Pack")).expect("plan again");
    assert_eq!(again.to_import(), 0);
}

#[test]
fn a_long_title_keeps_its_number_within_the_name_limit() {
    let workspace = Workspace::new("long-title");
    let store = PresetStore::in_dir(&workspace.0.join("lysarkiv"));
    let long = "L".repeat(MAX_NAME_CHARS + 20);
    let stored: String = long.chars().take(MAX_NAME_CHARS).collect();
    save_existing(&store, &stored, 30.0);
    let source = workspace.0.join("source");
    fs::create_dir_all(&source).expect("source");
    titled(&source, "a.lrtemplate", &long, 12);
    titled(&source, "b.lrtemplate", &long, 13);
    titled(&source, "c.lrtemplate", "Later", 5);
    let names = import_as_planned(&source, &store);
    let base: String = long.chars().take(MAX_NAME_CHARS - 2).collect();
    assert_eq!(
        names,
        [format!("{base} 2"), format!("{base} 3"), "Later".to_owned()]
    );
    assert!(
        names
            .iter()
            .all(|name| name.chars().count() <= MAX_NAME_CHARS)
    );
}

#[test]
fn a_title_of_control_characters_takes_the_file_name() {
    let workspace = Workspace::new("control-title");
    let store = PresetStore::in_dir(&workspace.0.join("lysarkiv"));
    let source = workspace.0.join("source");
    fs::create_dir_all(&source).expect("source");
    titled(&source, "Bell.lrtemplate", "\\a\\t", 12);
    titled(&source, "~~ .lrtemplate", "\\a", 13);
    titled(&source, "Later.lrtemplate", "Later", 5);
    assert_eq!(
        import_as_planned(&source, &store),
        ["Bell", "Later", "Preset"]
    );
}

#[test]
fn a_name_taken_after_the_dry_run_is_numbered_on() {
    let workspace = Workspace::new("taken-since");
    let store = PresetStore::in_dir(&workspace.0.join("lysarkiv"));
    let source = workspace.0.join("source");
    fs::create_dir_all(&source).expect("source");
    titled(&source, "a.lrtemplate", "Taken", 12);
    titled(&source, "b.lrtemplate", "Later", 5);
    let plan = plan(&source, &store, Some("Pack")).expect("plan");
    save_existing(&store, "TAKEN", 30.0);
    let (written, failed) = apply(&plan, &store);
    assert_eq!(failed, None);
    let names: Vec<&str> = written.iter().map(|file| file.name.as_str()).collect();
    assert_eq!(names, ["Taken 2", "Later"]);
}

#[test]
fn the_format_is_read_from_the_content_not_the_name() {
    for (text, format) in [
        (&b"s = { title = \"x\" }"[..], Some(Format::Lrtemplate)),
        (b"\xEF\xBB\xBF\n\t s={", Some(Format::Lrtemplate)),
        (b"return {", Some(Format::Lrtemplate)),
        (b"local s = {", Some(Format::Lrtemplate)),
        (b"-- note\n--[[ more\n]] s = {", Some(Format::Lrtemplate)),
        (b"s = os.execute(\"true\")", None),
        (b"returned = 1", None),
        (b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">", Some(Format::Xmp)),
        (b"<?xpacket begin=\"\"?>", Some(Format::Xmp)),
        (
            b"<?xml version=\"1.0\"?>\n<!-- c -->\n<x:xmpmeta>",
            Some(Format::Xmp),
        ),
        (b"<html></html>", None),
        (
            b"  {\"format\": \"photo-workflow-lab-preset\"}",
            Some(Format::Lysarkiv),
        ),
        (b"not a preset", None),
        (b"", None),
    ] {
        assert_eq!(
            Format::sniff(text),
            format,
            "{}",
            String::from_utf8_lossy(text)
        );
    }
}

#[test]
fn a_template_named_json_is_read_as_a_template() {
    let file = mixed().join("Synthetic Json Template.json");
    assert_eq!(Format::of(&file), Some(Format::Lrtemplate));
    let settings = read_file(&file).expect("template");
    assert_eq!(settings.name.as_deref(), Some("Synthetic Json Template"));
    let (format, conversion) = read_preset(&file, "fallback").expect("preset");
    assert_eq!(format, Format::Lrtemplate);
    assert_eq!(conversion.preset.name(), "Synthetic Json Template");
    assert_eq!(conversion.counts().mapped, 4);

    // Chosen on its own, it goes into its folder's group, like a
    // template.
    let workspace = Workspace::new("json-template");
    let plan = plan(&file, &workspace.store(), None).expect("plan");
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].format, Some(Format::Lrtemplate));
    assert_eq!(plan.items[0].group, "Synthetic Mixed Pack");
    assert_eq!(plan.items[0].action, Action::Import);
}

#[test]
fn a_mixed_folder_imports_each_file_by_its_content() {
    let workspace = Workspace::new("mixed");
    let store = workspace.store();
    let plan = plan(&mixed(), &store, None).expect("plan");
    let summary: Vec<(String, &str, String)> = plan
        .items
        .iter()
        .map(|item| {
            (
                item.source
                    .file_name()
                    .expect("name")
                    .to_string_lossy()
                    .into_owned(),
                item.format_label(),
                item.action.label(),
            )
        })
        .collect();
    let expected: Vec<(String, &str, String)> = [
        ("Synthetic Camera Raw.xmp", "XMP", "import"),
        ("Synthetic Classic.lrtemplate", "lrtemplate", "import"),
        ("Synthetic Json Template.json", "lrtemplate", "import"),
        ("Synthetic Look.json", "Lysarkiv", "import"),
        ("Synthetic Returned.json", "lrtemplate", "import"),
        (
            "notes.json",
            "unknown",
            "cannot read: JSON, but not a preset",
        ),
    ]
    .into_iter()
    .map(|(file, format, action)| (file.to_owned(), format, action.to_owned()))
    .collect();
    assert_eq!(summary, expected);
    assert_eq!(plan.groups(), ["Synthetic Mixed Pack"]);
    let look = &plan.items[3];
    assert_eq!(look.name, "Synthetic Look");
    assert_eq!(
        look.conversion
            .as_ref()
            .map(|conversion| conversion.fields.len()),
        Some(0),
        "a Lysarkiv preset has no Lightroom fields"
    );
    let text = report(&plan, false);
    assert!(text.contains("Synthetic Look [Lysarkiv] import"), "{text}");
    assert!(
        text.contains("Synthetic Json Template [lrtemplate] import"),
        "{text}"
    );

    let (written, failed) = apply(&plan, &store);
    assert_eq!((written.len(), failed), (5, None));
    let group = store.presets_dir().join("Synthetic Mixed Pack");
    let (look, _) =
        Preset::decode(&fs::read_to_string(group.join("Synthetic Look.json")).expect("written"))
            .expect("a Lysarkiv preset");
    assert_eq!(look.controls().len(), 2);
    let again = preset_import::plan(&mixed(), &store, None).expect("again");
    assert_eq!(again.to_import(), 0, "{}", report(&again, false));
}

#[test]
fn a_lysarkiv_preset_chosen_alone_goes_into_my_looks() {
    let workspace = Workspace::new("lysarkiv-alone");
    let store = workspace.store();
    let plan = plan(&mixed().join("Synthetic Look.json"), &store, None).expect("plan");
    assert_eq!(plan.items[0].format, Some(Format::Lysarkiv));
    assert_eq!(
        plan.items[0].group,
        develop_settings::presets::DEFAULT_GROUP
    );

    // A file of no known format is listed, not refused, so the review
    // can say why.
    let plan = preset_import::plan(&mixed().join("readme.txt"), &store, None).expect("plan");
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].format, None);
    assert!(matches!(plan.items[0].action, Action::Unreadable(_)));
}

#[test]
fn reading_and_writing_report_progress_and_stop_when_asked() {
    let workspace = Workspace::new("progress");
    let source = workspace.0.join("Pack");
    fs::create_dir_all(&source).expect("pack");
    for number in 0..5 {
        titled(
            &source,
            &format!("Look {number}.lrtemplate"),
            &format!("Look {number}"),
            number + 1,
        );
    }
    let store = workspace.store();
    let (files, truncated) = find_files(&source).expect("files");
    let mut seen = Vec::new();
    let partial = plan_found(
        &source,
        files.clone(),
        truncated,
        &Existing::read(&store),
        None,
        &mut |done, total| {
            seen.push((done, total));
            done < 3
        },
    );
    assert_eq!(seen, [(0, 5), (1, 5), (2, 5), (3, 5)]);
    assert_eq!(partial.items.len(), 3, "stops before the fourth file");

    let whole = plan_found(
        &source,
        files,
        truncated,
        &Existing::read(&store),
        None,
        &mut |_, _| true,
    );
    assert_eq!(to_write(&whole), 5);
    let mut asked = 0;
    let (written, failed) = apply_with(&whole, &store, &mut || {
        asked += 1;
        asked <= 2
    });
    assert_eq!(
        (written.len(), failed),
        (2, None),
        "stops before the third preset"
    );
    assert_eq!(store.list()[0].presets.len(), 2);
}

fn set_control(adjustments: &mut Adjustments, assignment: &str) {
    let (id, value) = assignment.split_once('=').unwrap();
    develop_settings::control(id)
        .unwrap()
        .set(adjustments, value.parse().unwrap())
        .unwrap();
}

fn set_curve(adjustments: &mut Adjustments, curve: &str) {
    let (channel, points) = curve.split_once('=').unwrap();
    adjustments
        .tone_curve
        .set_points(
            develop_settings::CurveChannel::from_id(channel).unwrap(),
            &develop_settings::parse_curve_points(points).unwrap(),
        )
        .unwrap();
}

/// A photo's own edits, as in #248: Basic values and a custom white
/// balance, which a look preset leaves alone.
fn edited_photo() -> Adjustments {
    let mut settings = Adjustments::default();
    for assignment in [
        "light.exposure=0.75",
        "light.whites=15",
        "detail.texture=4",
        "white_balance.temperature=5050",
        "white_balance.tint=19",
    ] {
        set_control(&mut settings, assignment);
    }
    settings
}

#[test]
fn an_imported_preset_equals_the_equivalent_registry_edits() {
    let mut typed = edited_photo();
    for assignment in [
        "light.contrast=10",
        "light.highlights=-30",
        "light.shadows=20",
        "light.blacks=15",
        "color.vibrance=-5",
        "color.saturation=8",
        "detail.clarity=5",
        "detail.sharpen_amount=35",
        "detail.sharpen_radius=1.1",
        "detail.sharpen_detail=20",
        "detail.sharpen_masking=10",
        "tone_curve.shadows=-10",
        "tone_curve.darks=5",
        "tone_curve.lights=-5",
        "tone_curve.highlights=10",
        "color_mixer.red_hue=6",
        "color_mixer.orange_hue=-4",
        "color_mixer.yellow_hue=-12",
        "color_mixer.green_hue=18",
        "color_mixer.blue_hue=-8",
        "color_mixer.red_saturation=-6",
        "color_mixer.orange_saturation=4",
        "color_mixer.yellow_saturation=-15",
        "color_mixer.green_saturation=-22",
        "color_mixer.aqua_saturation=-10",
        "color_mixer.blue_saturation=12",
        "color_mixer.red_luminance=-12",
        "color_mixer.orange_luminance=6",
        "color_mixer.yellow_luminance=3",
        "color_mixer.green_luminance=-8",
        "color_mixer.blue_luminance=-14",
        "calibration.red_hue=7",
        "calibration.red_saturation=9",
        "calibration.green_hue=-6",
        "calibration.green_saturation=4",
        "calibration.blue_hue=-3",
        "calibration.blue_saturation=11",
        "calibration.shadows_tint=-4",
    ] {
        set_control(&mut typed, assignment);
    }
    for curve in [
        "rgb=0:20,64:60,128:132,192:200,255:245",
        "red=0:0,128:134,255:255",
        "green=0:5,255:255",
        "blue=0:0,100:92,255:250",
    ] {
        set_curve(&mut typed, curve);
    }
    typed.tone_curve.set_splits([20.0, 45.0, 80.0]);
    typed.profile = ProfileAdjustments::named("Adobe Standard");

    for file in [
        "Synthetic Pack/Synthetic Film.lrtemplate",
        "xmp/Synthetic Film.xmp",
    ] {
        let (_, conversion) = read_preset(&fixtures().join(file), "Film").expect(file);
        let imported = conversion.preset.apply_to(&edited_photo());
        assert_eq!(imported, typed, "{file}");
    }
}

#[test]
fn a_partial_preset_changes_only_what_it_holds() {
    let mut before = edited_photo();
    set_curve(&mut before, "blue=0:0,128:120,255:255");
    let (_, conversion) = read_preset(
        &fixtures().join("Synthetic Pack/Synthetic Fade.lrtemplate"),
        "Fade",
    )
    .unwrap();
    let imported = conversion.preset.apply_to(&before);
    let mut expected = before;
    set_curve(&mut expected, "rgb=0:24,255:236");
    assert_eq!(imported, expected);
    assert!(read_preset(&fixtures().join("missing.lrtemplate"), "Missing").is_err());
}
