//! The import's dry run and writing, on the synthetic fixtures in
//! `tests/fixtures` (#175): made-up values with a film look's structure.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use develop_settings::presets::{MAX_NAME_CHARS, Preset, PresetStore};
use preset_import::{
    Action, FALLBACK_GROUP, Format, Tool, apply, plan, read_file, remove_written, report,
    restore_written,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "pwl175-preset-import-{name}-{}-{}",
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
            ("Synthetic Pack", "Synthetic Grain", &Action::Empty),
            (
                "Synthetic Camera Raw Pack",
                "Synthetic Film",
                &Action::Import
            ),
        ]
    );
    assert_eq!(plan.items[3].format, Format::Xmp);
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
    assert_eq!(tools, vec![(Tool::ColourGrading, 1), (Tool::Grain, 1)]);
    let text = report(&plan, true);
    assert!(
        text.contains("4 presets found, 3 to import into 2 groups"),
        "{text}"
    );
    assert!(
        text.contains("Synthetic Grain [lrtemplate] nothing to import"),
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
    let store = PresetStore::in_dir(&workspace.0.join("pwl"));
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
    let store = PresetStore::in_dir(&root.join("pwl-lone"));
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
    let store = PresetStore::in_dir(&workspace.0.join("pwl"));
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
    let store = PresetStore::in_dir(&workspace.0.join("pwl"));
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
    let store = PresetStore::in_dir(&workspace.0.join("pwl"));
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
    let store = PresetStore::in_dir(&workspace.0.join("pwl"));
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
