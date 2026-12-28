//! LUTs (#81, #368): the archive's LUT store, the choice a LUT makes for a
//! photo, the photo's LUT atop the LUTs section and (in [`panel`]) the LUTs
//! panel, which lists, previews, applies, renames, moves, duplicates and
//! deletes them.
//!
//! The store is `luts/` in the archive. Presets keep their own copies in
//! the per-user data folder so they can be used across archives. A photo stores the LUT's
//! fingerprint, name, input and strength, so a LUT's original can move or
//! go, and renaming or moving it in the store keeps every photo's look.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use develop_settings::luts::{self, LutEntry, LutFolder, LutStore, Renamed};
use develop_settings::presets::{LUT_SHELF_DIR, PresetStore};
use develop_settings::{LutAdjustments, LutInput};
use slint::{ComponentHandle, Model, SharedString, VecModel};

use crate::edits::EditController;
use crate::{AppWindow, Editor, LutState};

mod panel;

pub use panel::{inspect as inspect_panel, install as install_panel, publish_rows};

/// The archive's LUT store, listed once and after each change.
#[derive(Debug, Default)]
pub struct LutLibrary {
    catalog: Option<PathBuf>,
    store: Option<LutStore>,
    folders: Vec<LutFolder>,
    entries: Vec<LutEntry>,
    /// What moving older LUT folders into the store did (for `ui.inspect`).
    migration: Vec<String>,
    /// The LUTs panel's state.
    panel: panel::PanelState,
}

impl LutLibrary {
    /// The LUTs of the catalog at `catalog`; there are none until the store
    /// is set ([`Self::set_root`]).
    pub fn new(catalog: Option<&Path>) -> Self {
        Self {
            catalog: catalog.map(Path::to_path_buf),
            ..Self::default()
        }
    }

    /// Registers the archive's LUTs and the shared copies used by presets.
    pub fn set_root(&mut self, root: Option<&Path>) {
        let bundle = self
            .catalog
            .as_deref()
            .and_then(crate::catalogs::bundle::containing);
        let shared = root.map(LutStore::in_dir);
        self.store = bundle
            .map(|bundle| LutStore::new(bundle.join(crate::catalogs::bundle::LUTS)))
            .or_else(|| shared.clone());
        self.migration.clear();
        self.panel = panel::PanelState::default();
        if let Some(store) = &self.store {
            store.register();
        }
        if let (Some(root), Some(store)) = (root, &shared) {
            store.register();
            let legacy = self
                .catalog
                .as_deref()
                .filter(|_| bundle.is_none())
                .map(luts::library_dir_for)
                .into_iter()
                .chain(std::iter::once(root.join(LUT_SHELF_DIR)));
            for folder in legacy {
                let migration = store.migrate_library(&folder);
                if migration == luts::Migration::default() {
                    continue;
                }
                let note = migration_note(&folder, &migration);
                eprintln!("lysarkiv: {note}");
                self.migration.push(note);
            }
        }
        self.refresh();
        if let Some(root) = root {
            let presets = PresetStore::in_dir(root);
            if let Err(error) = self.rename_references(None, Some(&presets)) {
                eprintln!("lysarkiv warning: LUT names: {error}");
            }
        }
    }

    /// Keeps a copy for a shared preset when its LUT is held in this archive.
    pub(crate) fn keep_for_preset(
        &self,
        preset: &develop_settings::presets::Preset,
        presets: &PresetStore,
    ) -> Result<(), String> {
        if let Some(id) = preset.lut().and_then(|lut| lut.id.as_deref())
            && let Some(archive) = &self.store
        {
            Self::copy_lut(id, archive, presets.lut_store())?;
        }
        Ok(())
    }

    /// Keeps a preset's LUT with the photos to which the preset is applied.
    pub(crate) fn keep_for_archive(
        &mut self,
        preset: &develop_settings::presets::Preset,
        presets: &PresetStore,
    ) -> Result<bool, String> {
        if let Some(id) = preset.lut().and_then(|lut| lut.id.as_deref())
            && let Some(archive) = &self.store
            && Self::copy_lut(id, presets.lut_store(), archive)?
        {
            self.refresh();
            return Ok(true);
        }
        Ok(false)
    }

    /// Lists the store again, and looks again for missing LUTs.
    pub fn refresh(&mut self) {
        self.folders = self
            .store
            .as_ref()
            .map(LutStore::folders)
            .unwrap_or_default();
        self.entries = self
            .folders
            .iter()
            .flat_map(|folder| folder.luts.iter().cloned())
            .collect();
        luts::recheck_missing();
    }

    /// The store, when there is one.
    pub fn store(&self) -> Option<&LutStore> {
        self.store.as_ref()
    }

    /// The store's folder, when there is one.
    pub fn dir(&self) -> Option<&Path> {
        self.store.as_ref().map(LutStore::dir)
    }

    pub fn catalog(&self) -> Option<&Path> {
        self.catalog.as_deref()
    }

    pub fn entries(&self) -> &[LutEntry] {
        &self.entries
    }

    pub fn folders(&self) -> &[LutFolder] {
        &self.folders
    }

    fn require(&self) -> Result<&LutStore, String> {
        self.store
            .as_ref()
            .ok_or_else(|| "there is no LUT store (no archive is open)".to_owned())
    }

    fn copy_lut(id: &str, from: &LutStore, to: &LutStore) -> Result<bool, String> {
        if from == to || to.find_id(id).is_some() {
            return Ok(false);
        }
        if let Some(entry) = from.find_id(id) {
            return to
                .import(&entry.path, &entry.group)
                .map(|result| result.added)
                .map_err(|error| format!("Could not keep LUT “{}”: {error}", entry.name));
        }
        Ok(false)
    }

    /// Imports `source` (a `.cube` file) into the store's own folder; its
    /// entry (the one already there for a LUT the store has).
    pub fn import(&mut self, source: &Path) -> Result<LutEntry, String> {
        let entry = self
            .require()?
            .import(source, "")
            .map_err(|error| format!("{} cannot be imported: {error}", source.display()))?
            .entry;
        self.refresh();
        Ok(entry)
    }

    /// The LUT with this id, else this (unique) name, else this unique id
    /// prefix of at least [`MIN_ID_PREFIX`] characters.
    pub fn find(&self, key: &str) -> Option<&LutEntry> {
        let prefix = key.to_ascii_lowercase();
        self.entries
            .iter()
            .find(|entry| entry.id == key)
            .or_else(|| unique(&self.entries, |entry| entry.name == key))
            .or_else(|| {
                (prefix.len() >= MIN_ID_PREFIX)
                    .then(|| unique(&self.entries, |entry| entry.id.starts_with(&prefix)))
                    .flatten()
            })
    }

    /// The LUT named `name` in folder `group` (when given; else the only
    /// LUT of that name).
    pub fn find_named(&self, name: &str, group: Option<&str>) -> Result<LutEntry, String> {
        let matches: Vec<&LutEntry> = self
            .entries
            .iter()
            .filter(|entry| entry.name == name && group.is_none_or(|group| entry.group == group))
            .collect();
        match matches.as_slice() {
            [entry] => Ok((*entry).clone()),
            [] => Err(format!("no LUT “{name}”")),
            _ => Err(format!("several folders have a LUT “{name}”: pass `group`")),
        }
    }

    /// Brings stored LUT names in step with the store's: in the presets
    /// (when given) and in this catalog's photos, their history included,
    /// and in the photo open now (`renamed` is a LUT just renamed or
    /// moved). Nothing that renders changes. How many photos' versions
    /// and presets changed.
    pub fn rename_references(
        &self,
        renamed: Option<Renamed<'_>>,
        presets: Option<&PresetStore>,
    ) -> Result<(usize, usize), String> {
        let Some(store) = &self.store else {
            return Ok((0, 0));
        };
        let names: HashMap<String, Vec<String>> = store.names_by_id();
        let pick = |id: &str, current: &str| luts::pick_name(&names, renamed, id, current);
        let presets = match presets {
            Some(presets) => presets
                .rename_luts(pick)
                .map_err(|error| error.to_string())?,
            None => 0,
        };
        let photos = match &self.catalog {
            Some(catalog) if catalog.is_file() => catalog_sqlite::EditCatalog::open(catalog)
                .and_then(|mut catalog| catalog.rename_luts(pick))
                .map_err(|error| error.to_string())?,
            _ => 0,
        };
        Ok((photos, presets))
    }

    /// The store's LUTs, for `ui.inspect`.
    pub fn inspect(&self) -> serde_json::Value {
        serde_json::Value::Array(
            self.entries
                .iter()
                .map(|entry| {
                    serde_json::json!({
                        "id": entry.id,
                        "name": entry.name,
                        "group": entry.group,
                        "input": entry.input.id(),
                    })
                })
                .collect(),
        )
    }

    /// The store's folder and what moving older folders into it did, for
    /// `ui.inspect`'s `luts_store`.
    pub fn inspect_store(&self) -> serde_json::Value {
        serde_json::json!({
            "dir": self.dir().map(|dir| dir.display().to_string()),
            "migration": self.migration,
        })
    }
}

/// What moving the older LUT folder `folder` into the store did, in a
/// line.
fn migration_note(folder: &Path, migration: &luts::Migration) -> String {
    let mut parts = Vec::new();
    if !migration.moved.is_empty() {
        parts.push(format!("{} moved", migration.moved.len()));
    }
    if !migration.already.is_empty() {
        parts.push(format!("{} already in the store", migration.already.len()));
    }
    for (name, why) in &migration.failed {
        parts.push(format!("“{name}” kept in the old folder: {why}"));
    }
    format!(
        "LUTs from {} into the app's LUT store: {}",
        folder.display(),
        parts.join("; ")
    )
}

/// The one entry that passes `test`, if exactly one does.
fn unique(entries: &[LutEntry], test: impl Fn(&LutEntry) -> bool) -> Option<&LutEntry> {
    let mut matches = entries.iter().filter(|entry| test(entry));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

/// The shortest id prefix `develop.lut.set` accepts.
pub const MIN_ID_PREFIX: usize = 6;

/// The photo's LUT for `ui.inspect`: null for none.
pub fn inspect(lut: &LutAdjustments) -> serde_json::Value {
    match &lut.id {
        None => serde_json::Value::Null,
        Some(id) => serde_json::json!({
            "id": id,
            "name": lut.name,
            "strength": lut.strength,
            "input": lut.input.id(),
            "missing": lut.is_missing(),
        }),
    }
}

/// `develop.lut.import`: imports `path` (or a file the user picks) into
/// the catalog's library and applies it to the open photo as one step.
pub async fn import(editor: &Editor, path: Option<&Path>) -> Result<(), String> {
    let path = match path {
        Some(path) => path.to_path_buf(),
        None => match crate::library::picker::pick_lut_file().await? {
            Some(path) => path,
            None => return Ok(()),
        },
    };
    let entry = editor.luts.borrow_mut().import(&path)?;
    editor.finish_crop();
    let lut = chosen(editor.edits.borrow().committed_lut(), &entry);
    let label = format!("LUT: {}", entry.name);
    let change = editor.edits.borrow_mut().set_lut(lut, &label);
    editor.apply(Ok(change));
    Ok(())
}

/// What `develop.lut.set` asks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LutRequest<'a> {
    /// `Some(None)` clears the LUT; `None` keeps it.
    pub lut: Option<Option<&'a str>>,
    pub strength: Option<f32>,
    pub input: Option<LutInput>,
}

/// `develop.lut.set`: a LUT (or none), its strength and its input, as one
/// step.
pub fn set(editor: &Editor, request: &LutRequest<'_>) -> Result<(), String> {
    let current = editor.edits.borrow().committed_lut().clone();
    let (next, label) = resolve(&current, &editor.luts.borrow(), request)?;
    editor.finish_crop();
    let change = editor.edits.borrow_mut().set_lut(next, &label);
    editor.apply(Ok(change));
    Ok(())
}

/// The photo's LUT after `request`, and the step's label.
fn resolve(
    current: &LutAdjustments,
    library: &LutLibrary,
    request: &LutRequest<'_>,
) -> Result<(LutAdjustments, String), String> {
    let mut next = current.clone();
    let mut label = None;
    match request.lut {
        Some(None) => {
            next = LutAdjustments::default();
            label = Some("No LUT".to_owned());
        }
        Some(Some(key)) if current.id.as_deref() == Some(key) => {}
        Some(Some(key)) => {
            let entry = library.find(key).ok_or_else(|| {
                let known: Vec<&str> = library.entries().iter().map(|e| e.name.as_str()).collect();
                if known.is_empty() {
                    format!("no LUT `{key}`: none is imported")
                } else {
                    format!("no LUT `{key}`; imported: {}", known.join(", "))
                }
            })?;
            if current.id.as_deref() != Some(entry.id.as_str()) {
                next = chosen(current, entry);
                label = Some(format!("LUT: {}", entry.name));
            }
        }
        None => {}
    }
    if (request.strength.is_some() || request.input.is_some()) && next.id.is_none() {
        return Err("no LUT is chosen: pass an `id` too".into());
    }
    if let Some(input) = request.input
        && next.input != input
    {
        next.input = input;
        label.get_or_insert_with(|| format!("LUT Input: {}", input.label()));
    }
    if let Some(strength) = request.strength {
        let strength = strength.clamp(0.0, LutAdjustments::FULL_STRENGTH);
        if next.strength != strength {
            next.strength = strength;
            // As the slider's own steps are labelled.
            label.get_or_insert_with(|| "Strength".to_owned());
        }
    }
    Ok((next, label.unwrap_or_else(|| "LUT".to_owned())))
}

/// The photo's LUT once `entry` is chosen: its input as guessed at import,
/// and the strength the photo's previous LUT had (full for a first one).
pub fn chosen(current: &LutAdjustments, entry: &LutEntry) -> LutAdjustments {
    LutAdjustments {
        strength: if current.id.is_some() {
            current.strength
        } else {
            LutAdjustments::FULL_STRENGTH
        },
        ..LutAdjustments::with_lut(&entry.id, &entry.name, entry.input)
    }
}

/// The LUTs section's state for the photo's LUT (#437): its name (split so
/// a long one elides in the middle), the input menu, and whether it is
/// missing. LUTs are chosen in the LUTs panel.
pub fn sync(app: &AppWindow, edits: &EditController, _library: &LutLibrary) {
    let state = app.global::<LutState>();
    let lut = edits.lut_for_controls();
    let name = if lut.id.is_some() {
        lut.name.as_str()
    } else {
        ""
    };
    state.set_name(name.into());
    let (prefix, suffix) = name
        .char_indices()
        .rev()
        .nth(5)
        .map_or((name, ""), |(split, _)| name.split_at(split));
    state.set_name_prefix(prefix.into());
    state.set_name_suffix(suffix.into());
    let inputs: Vec<SharedString> = LutInput::ALL
        .iter()
        .map(|input| input.label().into())
        .collect();
    set_strings(&state.get_inputs(), &inputs, |model| {
        state.set_inputs(model)
    });
    let input_ids: Vec<SharedString> = LutInput::ALL
        .iter()
        .map(|input| input.id().into())
        .collect();
    set_strings(&state.get_input_ids(), &input_ids, |model| {
        state.set_input_ids(model);
    });
    let input = LutInput::ALL
        .iter()
        .position(|input| *input == lut.input)
        .unwrap_or_default();
    state.set_input_index(i32::try_from(input).unwrap_or_default());
    state.set_has_lut(lut.id.is_some());
    state.set_missing(lut.is_missing());
}

/// Replaces a string model only when its contents change, so an open menu
/// is not rebuilt under the pointer on every sync.
fn set_strings(
    current: &slint::ModelRc<SharedString>,
    wanted: &[SharedString],
    set: impl FnOnce(slint::ModelRc<SharedString>),
) {
    let same = current.row_count() == wanted.len()
        && current.iter().zip(wanted).all(|(have, want)| have == *want);
    if !same {
        set(Rc::new(VecModel::from(wanted.to_vec())).into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_preset_keeps_its_lut_in_each_archive_where_it_is_applied() {
        use develop_settings::presets::{Preset, PresetGroup};

        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("First.lysarkiv");
        let second = dir.path().join("Second.lysarkiv");
        let root = dir.path().join("user");
        let cube = image_domain::Lut3d::from_fn(2, |[r, g, b]| [b, g, r])
            .unwrap()
            .to_cube();
        let source = dir.path().join("Look.cube");
        std::fs::write(&source, &cube).unwrap();
        let presets = PresetStore::in_dir(&root);
        let mut library = LutLibrary::new(Some(&crate::catalogs::bundle::database(&first)));
        library.set_root(Some(&root));
        let entry = library.import(&source).unwrap();
        assert!(entry.path.starts_with(first.join("luts")));
        assert!(presets.lut_store().find_id(&entry.id).is_none());
        let adjustment = develop_settings::Adjustments {
            lut: LutAdjustments::with_lut(&entry.id, &entry.name, entry.input),
            ..develop_settings::Adjustments::default()
        };
        let preset = Preset::capture(
            "Look",
            &adjustment,
            &[PresetGroup::Section(develop_settings::Section::Lut)],
        );
        library.keep_for_preset(&preset, &presets).unwrap();
        assert!(presets.lut_store().find_id(&entry.id).is_some());

        let mut library = LutLibrary::new(Some(&crate::catalogs::bundle::database(&second)));
        library.set_root(Some(&root));
        assert!(library.keep_for_archive(&preset, &presets).unwrap());
        let copied = library.store().unwrap().find_id(&entry.id).unwrap();
        assert!(copied.path.starts_with(second.join("luts")));
        assert_eq!(std::fs::read(copied.path).unwrap(), cube.as_bytes());
        assert!(!library.keep_for_archive(&preset, &presets).unwrap());
    }

    fn entry(id: char, name: &str, input: LutInput) -> LutEntry {
        LutEntry {
            id: id.to_string().repeat(64),
            name: name.to_owned(),
            group: String::new(),
            input,
            path: PathBuf::new(),
        }
    }

    /// A photo in `catalog` (from the file `name` in `dir`) whose LUT is
    /// `id` named `lut_name`.
    fn photo_with_lut(catalog: &Path, dir: &Path, name: &str, id: &str, lut_name: &str) {
        let source = dir.join(name);
        std::fs::write(&source, b"raw").expect("source");
        let mut catalog = catalog_sqlite::EditCatalog::open(catalog).expect("catalog");
        let photo = catalog.photo_for_source(&source).expect("photo");
        let mut document = develop_settings::EditDocument::default();
        let adjustments = develop_settings::Adjustments {
            lut: LutAdjustments::with_lut(id, lut_name, LutInput::Display),
            ..develop_settings::Adjustments::default()
        };
        assert!(document.apply_adjustments(adjustments, "LUT"));
        catalog.save(&photo, &document).expect("save");
    }

    fn lut_name(catalog: &Path, dir: &Path, name: &str) -> String {
        let mut catalog = catalog_sqlite::EditCatalog::open(catalog).expect("catalog");
        let photo = catalog.photo_for_source(&dir.join(name)).expect("photo");
        catalog
            .load(&photo)
            .expect("load")
            .committed()
            .adjustments
            .lut
            .name
            .clone()
    }

    #[test]
    fn a_second_catalog_follows_a_rename_made_while_it_was_closed() {
        let dir =
            std::env::temp_dir().join(format!("lysarkiv368-lut-catalogs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let root = dir.join("user");
        let cube = image_domain::Lut3d::from_fn(2, |[r, g, b]| [g, b, r])
            .expect("lut")
            .to_cube();
        // Catalog B still has its pre-#368 library holding the LUT.
        let first = dir.join("first.sqlite3");
        let second = dir.join("second.sqlite3");
        let ids = luts::write_legacy_library(
            &luts::library_dir_for(&second),
            &[("Teal", cube.as_bytes(), LutInput::Display)],
        )
        .expect("legacy");
        let id = ids[0].clone();
        photo_with_lut(&first, &dir, "a.pef", &id, "Teal");
        photo_with_lut(&second, &dir, "b.pef", &id, "Teal");
        let source = dir.join("Teal.cube");
        std::fs::write(&source, &cube).expect("cube");

        let mut library = LutLibrary::new(Some(&first));
        library.set_root(Some(&root));
        let entry = library.import(&source).expect("import");
        let store = library.store().cloned().expect("store");
        let renamed = store.rename(&entry, "Teal Night", None).expect("rename");
        library.refresh();
        let counts = library
            .rename_references(
                Some(Renamed {
                    id: &id,
                    from: "Teal",
                    to: &renamed.name,
                }),
                None,
            )
            .expect("references");
        assert_eq!(counts, (1, 0));
        assert_eq!(lut_name(&first, &dir, "a.pef"), "Teal Night");
        assert_eq!(lut_name(&second, &dir, "b.pef"), "Teal", "closed");

        // Opening the second catalog later moves its old library in (the
        // LUT is already in the store, so the old copy goes) and brings
        // its photo's name in step; the look never changed.
        let mut later = LutLibrary::new(Some(&second));
        later.set_root(Some(&root));
        assert_eq!(lut_name(&second, &dir, "b.pef"), "Teal Night");
        assert!(!luts::library_dir_for(&second).exists());
        assert_eq!(later.entries().len(), 1);
        assert_eq!(later.entries()[0].id, id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_choice_keeps_the_previous_strength_and_takes_the_guessed_input() {
        let first = chosen(
            &LutAdjustments::default(),
            &entry('a', "Look", LutInput::Display),
        );
        assert_eq!(first.strength, 100.0);
        assert_eq!(first.name, "Look");
        let weaker = LutAdjustments {
            strength: 40.0,
            ..first
        };
        let second = chosen(&weaker, &entry('b', "ETERNA F-Log2", LutInput::FLog2));
        assert_eq!(second.strength, 40.0);
        assert_eq!(second.input, LutInput::FLog2);
        assert_eq!(second.id.as_deref(), Some("b".repeat(64).as_str()));
    }

    #[test]
    fn luts_are_found_by_id_or_a_unique_name() {
        let library = LutLibrary {
            entries: vec![
                entry('a', "Warm", LutInput::Display),
                entry('b', "Twin", LutInput::Display),
                entry('c', "Twin", LutInput::Display),
            ],
            ..LutLibrary::default()
        };
        assert_eq!(library.find("Warm").map(|e| &e.id), Some(&"a".repeat(64)));
        assert_eq!(
            library.find(&"c".repeat(64)).map(|e| e.name.as_str()),
            Some("Twin")
        );
        assert!(library.find("Twin").is_none(), "ambiguous");
        assert!(library.find("nope").is_none());
        assert_eq!(
            library.find("AAAAAA").map(|e| e.name.as_str()),
            Some("Warm")
        );
        assert!(library.find("aaaaa").is_none(), "too short a prefix");
    }

    #[test]
    fn requests_change_the_lut_as_one_labelled_step() {
        let library = LutLibrary {
            entries: vec![
                entry('a', "Warm", LutInput::Display),
                entry('b', "ETERNA", LutInput::FLog2),
            ],
            ..LutLibrary::default()
        };
        let none = LutAdjustments::default();
        let (warm, label) = resolve(
            &none,
            &library,
            &LutRequest {
                lut: Some(Some("Warm")),
                strength: Some(60.0),
                ..LutRequest::default()
            },
        )
        .unwrap();
        assert_eq!(label, "LUT: Warm");
        assert_eq!((warm.name.as_str(), warm.strength), ("Warm", 60.0));
        let (stronger, label) = resolve(
            &warm,
            &library,
            &LutRequest {
                strength: Some(150.0),
                ..LutRequest::default()
            },
        )
        .unwrap();
        assert_eq!((label.as_str(), stronger.strength), ("Strength", 100.0));
        let (log, label) = resolve(
            &warm,
            &library,
            &LutRequest {
                input: Some(LutInput::FLog),
                ..LutRequest::default()
            },
        )
        .unwrap();
        assert_eq!(
            (label.as_str(), log.input),
            ("LUT Input: F-Log", LutInput::FLog)
        );
        let (cleared, label) = resolve(
            &warm,
            &library,
            &LutRequest {
                lut: Some(None),
                ..LutRequest::default()
            },
        )
        .unwrap();
        assert_eq!(
            (label.as_str(), cleared),
            ("No LUT", LutAdjustments::default())
        );
        assert!(
            resolve(
                &none,
                &library,
                &LutRequest {
                    strength: Some(50.0),
                    ..LutRequest::default()
                }
            )
            .is_err(),
            "strength without a LUT"
        );
        let error = resolve(
            &none,
            &library,
            &LutRequest {
                lut: Some(Some("Cold")),
                ..LutRequest::default()
            },
        )
        .unwrap_err();
        assert!(error.contains("Warm, ETERNA"), "{error}");
    }
}
