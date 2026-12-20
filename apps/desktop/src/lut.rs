//! The Develop panel's LUT section (#81): the catalog's LUT library, the
//! choice a LUT makes for a photo, and the section's menus.
//!
//! Importing copies a `.cube` file into `<catalog>.luts/` by content
//! (`develop_settings::luts`); a photo stores the LUT's hash, name, input
//! and strength, so its original can move or go.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use develop_settings::luts::{self, LutEntry};
use develop_settings::{LutAdjustments, LutInput};
use slint::{ComponentHandle, Model, SharedString, VecModel};

use crate::edits::EditController;
use crate::{AppWindow, Editor, LutState};

/// The catalog's LUT library, listed once and after each import.
#[derive(Debug, Default)]
pub struct LutLibrary {
    dir: Option<PathBuf>,
    entries: Vec<LutEntry>,
}

impl LutLibrary {
    /// The library of the catalog at `catalog`, registered so its LUTs
    /// render (in Develop, thumbnails and exports alike). Without a catalog
    /// nothing can be imported.
    pub fn new(catalog: Option<&Path>) -> Self {
        let dir = catalog.map(luts::library_dir_for);
        if let Some(dir) = &dir {
            luts::register_library(dir.clone());
        }
        let mut library = Self {
            dir,
            entries: Vec::new(),
        };
        library.refresh();
        library
    }

    /// Lists the library again, and looks again for missing LUTs.
    pub fn refresh(&mut self) {
        self.entries = self.dir.as_deref().map(luts::list).unwrap_or_default();
        luts::recheck_missing();
    }

    /// The library's folder, when there is a catalog.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    pub fn entries(&self) -> &[LutEntry] {
        &self.entries
    }

    /// Imports `source` into the library; its entry.
    pub fn import(&mut self, source: &Path) -> Result<LutEntry, String> {
        let dir = self
            .dir
            .clone()
            .ok_or("LUTs are imported into a catalog, and there is none")?;
        let entry = luts::import(&dir, source)
            .map_err(|error| format!("{} cannot be imported: {error}", source.display()))?;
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

    /// The library's LUTs, for `ui.inspect`.
    pub fn inspect(&self) -> serde_json::Value {
        serde_json::Value::Array(
            self.entries
                .iter()
                .map(|entry| {
                    serde_json::json!({
                        "id": entry.id,
                        "name": entry.name,
                        "input": entry.input.id(),
                        "present": entry.present,
                    })
                })
                .collect(),
        )
    }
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
    let lut = chosen(editor.edits.borrow().lut(), &entry);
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
    let current = editor.edits.borrow().lut().clone();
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

/// The section's menus and warning, for the photo's LUT: the library's
/// LUTs after "None", plus the photo's own LUT if the library lacks it.
pub fn sync(app: &AppWindow, edits: &EditController, library: &LutLibrary) {
    let state = app.global::<LutState>();
    let lut = edits.lut();
    let mut names: Vec<SharedString> = vec!["None".into()];
    // "none" clears (`develop.lut.set {"id": "none"}`).
    let mut ids: Vec<SharedString> = vec!["none".into()];
    for entry in library.entries() {
        names.push(entry.name.as_str().into());
        ids.push(entry.id.as_str().into());
    }
    let mut index = 0;
    if let Some(id) = &lut.id {
        index = match ids.iter().position(|known| known.as_str() == id) {
            Some(index) => index,
            None => {
                names.push(lut.name.as_str().into());
                ids.push(id.as_str().into());
                names.len() - 1
            }
        };
    }
    set_strings(&state.get_names(), &names, |model| state.set_names(model));
    set_strings(&state.get_ids(), &ids, |model| state.set_ids(model));
    let name = names[index].as_str();
    let (prefix, suffix) = name
        .char_indices()
        .rev()
        .nth(5)
        .map_or((name, ""), |(split, _)| name.split_at(split));
    state.set_name_prefix(prefix.into());
    state.set_name_suffix(suffix.into());
    state.set_index(i32::try_from(index).unwrap_or_default());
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

    fn entry(id: char, name: &str, input: LutInput) -> LutEntry {
        LutEntry {
            id: id.to_string().repeat(64),
            name: name.to_owned(),
            input,
            present: true,
        }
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
            dir: None,
            entries: vec![
                entry('a', "Warm", LutInput::Display),
                entry('b', "Twin", LutInput::Display),
                entry('c', "Twin", LutInput::Display),
            ],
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
            dir: None,
            entries: vec![
                entry('a', "Warm", LutInput::Display),
                entry('b', "ETERNA", LutInput::FLog2),
            ],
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
