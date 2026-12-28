//! The keyword tree in the grid (#228 step 2): the sidebar's KEYWORDS
//! section, with counts and the selection's checkboxes; the keyword
//! dialogs (New Keyword…, Rename…, Edit Keyword…, Move to…, Merge Into…,
//! Delete… and Add Keywords…, Cmd-K); the Info panel's Keywords field and
//! the filter bar's keyword chips, both by keyword id; and the undo steps.
//!
//! The tree lives in the catalog (`catalog_sqlite::KeywordTree`); this
//! holds a copy with each keyword's photo count, read again after every
//! change. Every change is one [`KeywordStep`] on the Library's undo
//! stack. Rows carry their photo's assigned keywords and the scope a
//! keyword filter matches; after a change the changed photos' keywords are
//! read again (and, when names changed, every row is annotated again), so
//! the grid, the filter, the Info panel and the checkboxes follow without
//! reading the source again.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use catalog_sqlite::{
    CatalogError, KeywordChange, KeywordEdit, KeywordId, KeywordTarget, KeywordTree,
    KeywordsOrigin, PATH_SEPARATORS, PhotoId, TYPED_SEPARATOR, name_key, parse_keyword_path,
};
use photo_metadata::{EditField, parse_keywords};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, SharedString, VecModel};

use super::collections::{RowKey, Source};
use super::describe::{self, FieldState};
use super::{LibraryController, LibraryStep, group_digits, set_strings};
use crate::{AppWindow, KeywordPick, KeywordState, SidebarRow};

/// Paths listed under the Info panel's Keywords field.
const HINT_PATHS: usize = 4;
/// Keywords only some photos have, listed under the field.
const HINT_SOME: usize = 8;
/// Suggestions under Add Keywords…'s field.
const ADD_SUGGESTIONS: usize = 6;

/// The keyword dialog showing, and what it applies to.
#[derive(Clone, Debug, PartialEq)]
enum KeywordDialog {
    New { parent: Option<KeywordId> },
    Rename(KeywordId),
    Edit(KeywordId),
    Move(KeywordId),
    Merge(KeywordId),
    Delete(KeywordId),
    Add { photos: Vec<PhotoId> },
}

impl KeywordDialog {
    fn name(&self) -> &'static str {
        match self {
            Self::New { .. } => "new",
            Self::Rename(_) => "rename",
            Self::Edit(_) => "edit",
            Self::Move(_) => "move",
            Self::Merge(_) => "merge",
            Self::Delete(_) => "delete",
            Self::Add { .. } => "add",
        }
    }
}

/// One keyword change on the Library's undo stack.
#[derive(Clone, Debug, PartialEq)]
pub struct KeywordStep {
    pub label: String,
    change: KeywordChange,
}

/// The tree, its counts and the sidebar's and dialogs' keyword state.
pub(super) struct Keywords {
    pub(super) tree: KeywordTree,
    /// Photos per keyword, its descendants' included; unused keywords are
    /// missing.
    counts: HashMap<KeywordId, u64>,
    /// Photos' keywords written this session: like `described`, an index
    /// event read before a write must not bring the old ones back.
    written: HashMap<PhotoId, (KeywordsOrigin, Vec<KeywordId>)>,
    /// The sidebar's filter text, and whether its field shows.
    filter: String,
    filtering: bool,
    dialog: Option<KeywordDialog>,
    /// Move to…'s and Merge Into…'s choices as listed (`None`: Top Level).
    picks: Vec<Option<KeywordId>>,
    pick_filter: String,
    picks_model: Rc<VecModel<KeywordPick>>,
    suggestions: Rc<VecModel<SharedString>>,
    /// The filter bar's keyword suggestions, as listed, with their labels.
    pub(super) filter_suggestions: Vec<(KeywordId, String)>,
}

impl Keywords {
    pub(super) fn new(app: &AppWindow) -> Self {
        let picks_model = Rc::new(VecModel::default());
        let suggestions = Rc::new(VecModel::default());
        let state = app.global::<KeywordState>();
        state.set_picks(picks_model.clone().into());
        state.set_suggestions(suggestions.clone().into());
        Self {
            tree: KeywordTree::default(),
            counts: HashMap::new(),
            written: HashMap::new(),
            filter: String::new(),
            filtering: false,
            dialog: None,
            picks: Vec::new(),
            pick_filter: String::new(),
            picks_model,
            suggestions,
            filter_suggestions: Vec::new(),
        }
    }

    /// The keywords `text` matches by name or synonym (by [`name_key`]),
    /// those starting with it first.
    fn matching(&self, text: &str) -> Vec<KeywordId> {
        let typed = name_key(text.trim());
        if typed.is_empty() {
            return Vec::new();
        }
        let mut starting = Vec::new();
        let mut containing = Vec::new();
        for keyword in self.tree.keywords() {
            let name = name_key(&keyword.name);
            if name.starts_with(&typed) {
                starting.push(keyword.id);
            } else if name.contains(&typed)
                || keyword
                    .synonyms
                    .iter()
                    .any(|synonym| name_key(synonym).contains(&typed))
            {
                containing.push(keyword.id);
            }
        }
        let by_name = |left: &KeywordId, right: &KeywordId| {
            catalog_sqlite::compare_names(self.tree.name(*left), self.tree.name(*right)).then_with(
                || {
                    catalog_sqlite::compare_names(
                        &self.tree.typed_path(*left),
                        &self.tree.typed_path(*right),
                    )
                },
            )
        };
        starting.sort_by(by_name);
        containing.sort_by(by_name);
        starting.extend(containing);
        starting
    }

    /// What a keyword is typed as where it must be unambiguous: its name
    /// when no other keyword has it, else its path.
    fn typed(&self, id: KeywordId) -> String {
        let name = self.tree.name(id);
        if self.tree.named(name).len() > 1 {
            self.tree.typed_path(id)
        } else {
            name.to_owned()
        }
    }

    /// A filter chip's label: the name, with the levels above it when
    /// another keyword has the name ("Georgia (Places)").
    pub(super) fn label(&self, id: KeywordId) -> String {
        let name = self.tree.name(id);
        if self.tree.named(name).len() <= 1 {
            return name.to_owned();
        }
        let path = self.tree.path(id);
        match path.len() {
            0 | 1 => format!("{name} (Top Level)"),
            levels => format!(
                "{name} ({})",
                path[..levels - 1].join(catalog_sqlite::SHOWN_SEPARATOR)
            ),
        }
    }
}

/// " (3 Photos)", or nothing for one photo.
fn photos_suffix(photos: usize) -> String {
    match photos {
        1 => String::new(),
        count => format!(" ({count} Photos)"),
    }
}

fn failed(error: CatalogError) -> String {
    match error {
        CatalogError::KeywordNameTaken(_) => {
            "a keyword with that name is already there (names are compared ignoring case)"
                .to_owned()
        }
        error => format!("could not change the keywords: {error}"),
    }
}

/// The keyword being typed at the end of a comma-separated list.
fn last_keyword(text: &str) -> &str {
    text.rsplit([',', ';', '\n'])
        .next()
        .unwrap_or_default()
        .trim()
}

impl LibraryController {
    fn catalog_for_keywords(&mut self) -> Result<&mut catalog_sqlite::Library, String> {
        self.catalog
            .as_mut()
            .map_err(|error| format!("keywords are unavailable: {error}"))
    }

    /// Reads the tree (with `tree`) and the counts again.
    pub(super) fn load_keywords(&mut self, tree: bool) {
        let Ok(catalog) = &self.catalog else {
            return;
        };
        let started = Instant::now();
        if tree {
            match catalog.keyword_tree() {
                Ok(read) => self.keywords.tree = read,
                Err(error) => eprintln!("library: could not read the keywords: {error}"),
            }
        }
        let read = Instant::now();
        match catalog.keyword_counts(&self.keywords.tree) {
            Ok(counts) => self.keywords.counts = counts,
            Err(error) => eprintln!("library: could not count the keywords' photos: {error}"),
        }
        eprintln!(
            "library: {} keywords read in {} µs, counted in {} µs",
            self.keywords.tree.len(),
            read.duration_since(started).as_micros(),
            read.elapsed().as_micros()
        );
    }

    /// Incoming rows: those with keywords this tree has not seen (a scan
    /// placed a file's new keywords) read the tree again; keywords written
    /// this session win over what an older read says.
    pub(super) fn adopt_row_keywords(&mut self, photos: &mut [super::Row]) {
        let unknown = photos.iter().any(|photo| {
            photo
                .keywords
                .assigned
                .iter()
                .any(|id| !self.keywords.tree.contains(*id))
        });
        if unknown {
            self.load_keywords(true);
        }
        // Annotating copies a shared descriptive value: rows with the same
        // share one again (#520).
        let mut shared = super::rows::Shared::default();
        for photo in photos.iter_mut() {
            if let Some((origin, ids)) = self.keywords.written.get(&photo.id) {
                photo.keywords.origin = *origin;
                photo.keywords.assigned.clone_from(ids);
                self.keywords
                    .tree
                    .annotate_parts(&mut photo.keywords, &mut photo.descriptive);
                shared.share(&mut photo.descriptive);
                photo.sync();
            }
        }
    }

    /// The keyword `text` names, for the commands and the filter: `#<id>`,
    /// a path or a name that is only in one place.
    pub fn keyword_named(&self, text: &str) -> Result<KeywordId, String> {
        let text = text.trim();
        if let Some(id) = text.strip_prefix('#') {
            let id = id
                .parse::<i64>()
                .map(KeywordId::from_catalog)
                .map_err(|_| format!("{text} is not a keyword id"))?;
            return self
                .keywords
                .tree
                .contains(id)
                .then_some(id)
                .ok_or_else(|| format!("there is no keyword {text}"));
        }
        match self.keywords.tree.resolve(text) {
            Ok(KeywordTarget::Existing(id)) => Ok(id),
            Ok(KeywordTarget::Path(_)) => Err(format!("there is no keyword {text}")),
            Err(error) => Err(error.to_string()),
        }
    }

    /// The keyword `id`, if the tree has it.
    pub fn known_keyword(&self, id: i64) -> Result<KeywordId, String> {
        let id = KeywordId::from_catalog(id);
        self.keywords
            .tree
            .contains(id)
            .then_some(id)
            .ok_or_else(|| format!("there is no keyword {}", id.value()))
    }

    /// Records `change` as one undo step and shows it. `None` when it
    /// changed nothing.
    fn keyword_step(&mut self, label: String, change: KeywordChange) -> Option<String> {
        if change.is_empty() {
            return None;
        }
        self.keywords_changed(&change);
        self.history.record(LibraryStep::Keywords(KeywordStep {
            label: label.clone(),
            change,
        }));
        self.update_ui();
        Some(label)
    }

    /// Undoes or redoes a keyword step.
    pub(super) fn replay_keywords(&mut self, step: &KeywordStep, redo: bool) -> Result<(), String> {
        let catalog = self.catalog_for_keywords()?;
        let replayed = if redo {
            catalog.redo_keywords(&step.change)
        } else {
            catalog.undo_keywords(&step.change)
        };
        replayed.map_err(failed)?;
        self.keywords_changed(&step.change);
        Ok(())
    }

    /// After keywords or assignments changed: the tree and counts, the
    /// changed photos' rows (every row when names changed), the filter,
    /// the shown keyword and the Info panel.
    pub(super) fn keywords_changed(&mut self, change: &KeywordChange) {
        self.reread_photo_keywords(change.photos(), change.tree_changed());
    }

    pub(super) fn refresh_sidecar_keywords(&mut self, ids: &[PhotoId]) {
        for id in ids {
            self.keywords.written.remove(id);
        }
        self.load_keywords(true);
    }

    /// After something else wrote `photos`' keywords by name (a Lightroom
    /// import, or its undo).
    pub(super) fn reread_keywords(&mut self, photos: Vec<PhotoId>) {
        self.reread_photo_keywords(photos, true);
    }

    fn reread_photo_keywords(&mut self, photos: Vec<PhotoId>, tree_changed: bool) {
        let started = Instant::now();
        self.load_keywords(tree_changed);
        let read = match &self.catalog {
            Ok(catalog) => catalog.photo_keywords(&photos).unwrap_or_else(|error| {
                eprintln!("library: could not read the photos' keywords: {error}");
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        let mut shared = super::rows::Shared::default();
        for (id, origin, ids) in read {
            if let Some(&row) = self.row_of.get(&id) {
                let photo = &mut self.rows[row];
                photo.keywords.origin = origin;
                photo.keywords.assigned.clone_from(&ids);
                if !tree_changed {
                    self.keywords
                        .tree
                        .annotate_parts(&mut photo.keywords, &mut photo.descriptive);
                    shared.share(&mut photo.descriptive);
                }
                photo.sync();
            }
            self.keywords.written.insert(id, (origin, ids));
        }
        if tree_changed {
            let annotated = Instant::now();
            for photo in &mut self.rows {
                self.keywords
                    .tree
                    .annotate_parts(&mut photo.keywords, &mut photo.descriptive);
                shared.share(&mut photo.descriptive);
                photo.sync();
            }
            eprintln!(
                "library: {} rows annotated in {} µs",
                self.rows.len(),
                annotated.elapsed().as_micros()
            );
        }
        let tree = &self.keywords.tree;
        self.filter.keywords.retain(|id| tree.contains(*id));
        for filter in self.filters.values_mut() {
            filter.photos.keywords.retain(|id| tree.contains(*id));
        }
        self.filters
            .retain(|source, _| !matches!(source, Source::Keyword(id) if !tree.contains(*id)));
        if let Some(source) = &self.source {
            self.filters.entry(source.clone()).or_default().photos = self.filter.clone();
        }
        match self.source {
            Some(Source::Keyword(id)) if !self.keywords.tree.contains(id) => {
                // Its keyword was deleted or merged: All Photos shows.
                if let Err(error) = self.show_source(Source::All) {
                    eprintln!("library: {error}");
                }
            }
            Some(Source::Keyword(_)) => self.reload_source(),
            _ => self.refilter(),
        }
        self.descriptive_changed();
        self.update_filter_suggestions();
        self.write_sidecars(photos.iter());
        eprintln!(
            "library: keywords of {} photos changed, shown after {} µs",
            photos.len(),
            started.elapsed().as_micros()
        );
    }

    /// The sidebar's KEYWORDS section: its heading, the filter field when
    /// it shows, and the tree's open levels (every match and the levels
    /// above it while filtering).
    pub(super) fn keyword_rows(&self, current: Option<&RowKey>) -> Vec<(RowKey, SidebarRow)> {
        let section = RowKey::Section("keywords");
        let open = self.is_row_open(&section, true);
        let mut rows = vec![(
            section.clone(),
            SidebarRow {
                kind: "section".into(),
                key: section.text().into(),
                name: "Keywords".into(),
                expandable: true,
                expanded: open,
                addable: true,
                filterable: true,
                ..SidebarRow::default()
            },
        )];
        if !open {
            return rows;
        }
        if self.keywords.filtering {
            rows.push((
                RowKey::KeywordFilter,
                SidebarRow {
                    kind: "filter".into(),
                    key: RowKey::KeywordFilter.text().into(),
                    name: "Filter Keywords".into(),
                    depth: 1,
                    ..SidebarRow::default()
                },
            ));
        }
        let tree = &self.keywords.tree;
        let filtering = !self.keywords.filter.trim().is_empty();
        let shown: Option<HashSet<KeywordId>> = filtering.then(|| {
            let mut shown = HashSet::new();
            for id in self.keywords.matching(&self.keywords.filter) {
                shown.insert(id);
                shown.extend(tree.ancestors(id));
            }
            shown
        });
        let (targets, checks) = self.keyword_checks();
        let visible = |id: &KeywordId| shown.as_ref().is_none_or(|shown| shown.contains(id));
        let mut stack: Vec<(KeywordId, usize)> = tree
            .children(None)
            .iter()
            .rev()
            .filter(|id| visible(id))
            .map(|id| (*id, 1))
            .collect();
        while let Some((id, depth)) = stack.pop() {
            let Some(keyword) = tree.get(id) else {
                continue;
            };
            let key = RowKey::Keyword(id);
            let children: Vec<KeywordId> = tree
                .children(Some(id))
                .iter()
                .copied()
                .filter(|id| visible(id))
                .collect();
            let expanded = !children.is_empty() && (filtering || self.is_row_open(&key, false));
            if expanded {
                stack.extend(children.iter().rev().map(|child| (*child, depth + 1)));
            }
            let count = self.keywords.counts.get(&id).copied();
            let check = match (targets, checks.get(&id).copied().unwrap_or(0)) {
                (0, _) => "",
                (_, 0) => "none",
                (all, some) if some >= all => "all",
                _ => "some",
            };
            rows.push((
                key.clone(),
                SidebarRow {
                    kind: "keyword".into(),
                    key: key.text().into(),
                    id: i32::try_from(id.value()).unwrap_or(0),
                    name: keyword.name.as_str().into(),
                    count: group_digits(usize::try_from(count.unwrap_or(0)).unwrap_or(usize::MAX))
                        .into(),
                    depth: depth as i32,
                    expandable: !children.is_empty(),
                    expanded,
                    current: current == Some(&key),
                    check: check.into(),
                    dimmed: count.unwrap_or(0) == 0,
                    locked: !keyword.export,
                    ..SidebarRow::default()
                },
            ));
        }
        rows
    }

    /// How many of the edit targets have each keyword (or one below it),
    /// and how many targets there are.
    fn keyword_checks(&self) -> (usize, HashMap<KeywordId, usize>) {
        let targets = self.edit_targets();
        let mut checks: HashMap<KeywordId, usize> = HashMap::new();
        let mut found = 0;
        for id in &targets {
            if let Some(&row) = self.row_of.get(id) {
                found += 1;
                for keyword in &self.rows[row].keywords.scope {
                    *checks.entry(*keyword).or_default() += 1;
                }
            }
        }
        (found, checks)
    }

    /// The keyword sidebar row `index` names, if it names one.
    pub fn row_keyword(&self, index: usize) -> Option<KeywordId> {
        match self.sidebar_key(index)? {
            RowKey::Keyword(id) => Some(id),
            _ => None,
        }
    }

    /// The checkbox on sidebar row `index`: assigns its keyword to every
    /// edit target, or removes it (and the keywords below it) from all
    /// when they all have it.
    pub fn check_keyword_row(&mut self, index: usize) -> Result<String, String> {
        let Some(id) = self.row_keyword(index) else {
            return Ok(String::new());
        };
        let targets = self.edit_targets();
        self.toggle_keyword(id, &targets, None)
    }

    /// Assigns `id` to `photos` (`on`), removes it and the keywords below
    /// it from them, or without `on` assigns it unless they all have it.
    pub fn toggle_keyword(
        &mut self,
        id: KeywordId,
        photos: &[PhotoId],
        on: Option<bool>,
    ) -> Result<String, String> {
        if !self.keywords.tree.contains(id) {
            return Err(format!("there is no keyword {}", id.value()));
        }
        let name = self.keywords.tree.name(id).to_owned();
        if photos.is_empty() {
            return Err(format!("select photos to assign {name} to"));
        }
        let all = photos.iter().all(|photo| {
            self.row_of
                .get(photo)
                .is_some_and(|&row| self.rows[row].keywords.within(id))
        });
        let on = on.unwrap_or(!all);
        let (add, remove) = if on {
            (vec![KeywordTarget::Existing(id)], Vec::new())
        } else {
            (Vec::new(), self.keywords.tree.subtree(id))
        };
        let (change, _) = self
            .catalog_for_keywords()?
            .assign_keywords(photos, &add, &remove)
            .map_err(failed)?;
        let changed = change.photos().len();
        let verb = if on { "Assign" } else { "Remove" };
        let label = format!("{verb} {name}{}", photos_suffix(changed));
        Ok(self.keyword_step(label, change).unwrap_or_default())
    }

    /// Adds the comma-separated keywords `text` (names or paths, created
    /// when missing) to `photos`, as Add Keywords… does.
    pub fn add_keywords(&mut self, photos: &[PhotoId], text: &str) -> Result<String, String> {
        if photos.is_empty() {
            return Err("select photos to add keywords to".to_owned());
        }
        let mut add = Vec::new();
        for token in parse_keywords(text) {
            add.push(if token.starts_with('#') {
                KeywordTarget::Existing(self.keyword_named(&token)?)
            } else {
                self.keywords
                    .tree
                    .resolve(&token)
                    .map_err(|error| error.to_string())?
            });
        }
        if add.is_empty() {
            return Err("type the keywords to add".to_owned());
        }
        let (change, _) = self
            .catalog_for_keywords()?
            .assign_keywords(photos, &add, &[])
            .map_err(failed)?;
        let label = format!("Add Keywords{}", photos_suffix(change.photos().len()));
        let created = change.created();
        let message = self
            .keyword_step(label, change)
            .unwrap_or_else(|| "The photos have these keywords already".to_owned());
        self.show_created(&created);
        Ok(message)
    }

    /// Opens the levels above keywords just made, so they show.
    fn show_created(&mut self, created: &[KeywordId]) {
        if created.is_empty() {
            return;
        }
        for id in created {
            for ancestor in self.keywords.tree.ancestors(*id) {
                self.open_keyword_level(ancestor);
            }
        }
        self.publish_sidebar();
    }

    /// Removes the keywords `text` names (with those below them) from
    /// `photos`.
    pub fn remove_keywords(&mut self, photos: &[PhotoId], text: &str) -> Result<String, String> {
        let mut remove = Vec::new();
        for token in parse_keywords(text) {
            let id = self.keyword_named(&token)?;
            remove.extend(self.keywords.tree.subtree(id));
        }
        let (change, _) = self
            .catalog_for_keywords()?
            .assign_keywords(photos, &[], &remove)
            .map_err(failed)?;
        let label = format!("Remove Keywords{}", photos_suffix(change.photos().len()));
        Ok(self.keyword_step(label, change).unwrap_or_default())
    }

    /// Creates the keyword at `text` (a name or a `>` path) inside
    /// `parent`, with any missing level.
    pub fn create_keyword(
        &mut self,
        parent: Option<KeywordId>,
        text: &str,
    ) -> Result<(KeywordId, String), String> {
        let levels = parse_keyword_path(text).map_err(|error| error.to_string())?;
        let (id, change) = self
            .catalog_for_keywords()?
            .create_keyword(parent, &levels)
            .map_err(failed)?;
        if change.is_empty() {
            return Err(format!(
                "{} is there already",
                self.keywords.tree.shown_path(id)
            ));
        }
        let label = format!("New Keyword {}", levels.last().map_or("", String::as_str));
        let message = self.keyword_step(label, change).unwrap_or_default();
        // The levels above it open, so it shows.
        for ancestor in self.keywords.tree.ancestors(id) {
            self.open_keyword_level(ancestor);
        }
        self.publish_sidebar();
        Ok((id, message))
    }

    fn open_keyword_level(&mut self, id: KeywordId) {
        self.set_row_open(&RowKey::Keyword(id), false, true);
    }

    /// Renames, moves or edits `id`'s synonyms and export flags.
    pub fn edit_keyword(&mut self, id: KeywordId, edit: &KeywordEdit) -> Result<String, String> {
        if !self.keywords.tree.contains(id) {
            return Err(format!("there is no keyword {}", id.value()));
        }
        if let Some(Some(parent)) = edit.parent
            && self.keywords.tree.is_within(parent, id)
        {
            return Err("a keyword cannot move into itself or a keyword below it".to_owned());
        }
        let before = self.keywords.tree.name(id).to_owned();
        let change = self
            .catalog_for_keywords()?
            .edit_keyword(id, edit)
            .map_err(failed)?;
        let label = match (&edit.name, &edit.parent) {
            (Some(name), None)
                if edit.synonyms.is_none()
                    && edit.export.is_none()
                    && edit.export_parents.is_none()
                    && edit.export_synonyms.is_none() =>
            {
                format!("Rename {before} to {name}")
            }
            (None, Some(_)) => format!("Move {before}"),
            _ => format!("Edit Keyword {before}"),
        };
        if let Some(Some(parent)) = edit.parent {
            self.open_keyword_level(parent);
            for ancestor in self.keywords.tree.ancestors(parent) {
                self.open_keyword_level(ancestor);
            }
        }
        Ok(self.keyword_step(label, change).unwrap_or_default())
    }

    /// Merges `id` into `into`: its photos and children move there, and
    /// its name becomes a synonym.
    pub fn merge_keyword(&mut self, id: KeywordId, into: KeywordId) -> Result<String, String> {
        if !self.keywords.tree.contains(id) || !self.keywords.tree.contains(into) {
            return Err("there is no such keyword".to_owned());
        }
        if self.keywords.tree.is_within(into, id) {
            return Err("a keyword cannot be merged into itself or a keyword below it".to_owned());
        }
        let label = format!(
            "Merge {} Into {}",
            self.keywords.tree.name(id),
            self.keywords.tree.name(into)
        );
        let change = self
            .catalog_for_keywords()?
            .merge_keyword(id, into)
            .map_err(failed)?;
        Ok(self.keyword_step(label, change).unwrap_or_default())
    }

    /// Deletes `id` and the keywords below it, removing them from their
    /// photos.
    pub fn delete_keyword(&mut self, id: KeywordId) -> Result<String, String> {
        if !self.keywords.tree.contains(id) {
            return Err(format!("there is no keyword {}", id.value()));
        }
        let label = format!("Delete Keyword {}", self.keywords.tree.name(id));
        let change = self
            .catalog_for_keywords()?
            .delete_keyword(id)
            .map_err(failed)?;
        Ok(self.keyword_step(label, change).unwrap_or_default())
    }

    /// Deletes every keyword no photo has (nor any keyword below it).
    pub fn purge_keywords(&mut self) -> Result<String, String> {
        let change = self
            .catalog_for_keywords()?
            .purge_unused_keywords()
            .map_err(failed)?;
        let label = match change.deleted().len() {
            1 => "Purge 1 Unused Keyword".to_owned(),
            count => format!("Purge {count} Unused Keywords"),
        };
        Ok(self
            .keyword_step(label, change)
            .unwrap_or_else(|| "No unused keywords".to_owned()))
    }

    /// The sidebar's 🔍: shows its filter field, or hides it and clears
    /// the filter.
    pub fn toggle_keyword_filter(&mut self, shown: Option<bool>) {
        let shown = shown.unwrap_or(!self.keywords.filtering);
        self.keywords.filtering = shown;
        if !shown {
            self.keywords.filter.clear();
        }
        if let Some(app) = self.app.upgrade() {
            app.global::<KeywordState>()
                .set_filter(self.keywords.filter.as_str().into());
        }
        if shown && !self.is_row_open(&RowKey::Section("keywords"), true) {
            let _ = self.expand_key("section.keywords", Some(true));
        }
        self.publish_sidebar();
    }

    /// The sidebar's keyword filter now reads `text`.
    pub fn filter_keywords(&mut self, text: &str) {
        if !self.keywords.filtering {
            self.toggle_keyword_filter(Some(true));
        }
        self.keywords.filter = text.to_owned();
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<KeywordState>();
            if state.get_filter() != text {
                state.set_filter(text.into());
            }
        }
        let started = Instant::now();
        self.publish_sidebar();
        eprintln!(
            "library: keyword filter {text:?} shown after {} µs",
            started.elapsed().as_micros()
        );
    }

    // The dialogs.

    /// Opens New Keyword… (inside `parent`), Rename…, Edit Keyword…, Move
    /// to…, Merge Into… or Delete… for `id`.
    pub fn open_keyword_dialog(
        &mut self,
        dialog: &str,
        id: Option<KeywordId>,
    ) -> Result<(), String> {
        let need = || id.ok_or_else(|| format!("`{dialog}` needs a keyword"));
        let dialog = match dialog {
            "new" => KeywordDialog::New { parent: id },
            "rename" => KeywordDialog::Rename(need()?),
            "edit" => KeywordDialog::Edit(need()?),
            "move" => KeywordDialog::Move(need()?),
            "merge" => KeywordDialog::Merge(need()?),
            "delete" => KeywordDialog::Delete(need()?),
            other => return Err(format!("unknown keyword dialog {other}")),
        };
        if let Some(id) = id
            && !self.keywords.tree.contains(id)
        {
            return Err(format!("there is no keyword {}", id.value()));
        }
        self.show_keyword_dialog(dialog);
        Ok(())
    }

    /// Opens Add Keywords… (Cmd-K) for `photos`.
    pub fn open_add_keywords(&mut self, photos: Vec<PhotoId>) -> Result<(), String> {
        if photos.is_empty() {
            return Err("select photos to add keywords to".to_owned());
        }
        self.show_keyword_dialog(KeywordDialog::Add { photos });
        Ok(())
    }

    fn show_keyword_dialog(&mut self, dialog: KeywordDialog) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<KeywordState>();
        let tree = &self.keywords.tree;
        let (title, note, confirm) = match &dialog {
            KeywordDialog::New { parent } => (
                "New Keyword".to_owned(),
                parent.map_or_else(String::new, |parent| {
                    format!("Inside {}", tree.shown_path(parent))
                }),
                "Create",
            ),
            KeywordDialog::Rename(id) => {
                ("Rename Keyword".to_owned(), tree.shown_path(*id), "Rename")
            }
            KeywordDialog::Edit(id) => ("Edit Keyword".to_owned(), tree.shown_path(*id), "Save"),
            KeywordDialog::Move(id) => (
                format!("Move {} To", tree.name(*id)),
                format!("Now {}", tree.shown_path(*id)),
                "Move",
            ),
            KeywordDialog::Merge(id) => (
                format!("Merge {} Into", tree.name(*id)),
                "Its photos and the keywords below it move to the keyword chosen, and its \
                 name becomes one of that keyword's synonyms."
                    .to_owned(),
                "Merge",
            ),
            KeywordDialog::Delete(id) => {
                let below = tree.subtree(*id).len() - 1;
                let photos = self.keywords.counts.get(id).copied().unwrap_or(0);
                let mut note = format!("Delete {}", tree.shown_path(*id));
                match below {
                    0 => {}
                    1 => note.push_str(" and the keyword below it"),
                    count => note.push_str(&format!(" and the {count} keywords below it")),
                }
                match photos {
                    0 => note.push_str("? No photo has it."),
                    1 => note.push_str("? It is removed from 1 photo."),
                    count => note.push_str(&format!(
                        "? It is removed from {} photos.",
                        group_digits(usize::try_from(count).unwrap_or(usize::MAX))
                    )),
                }
                note.push_str(" Edit ▸ Undo puts it back.");
                ("Delete Keyword".to_owned(), note, "Delete")
            }
            KeywordDialog::Add { photos } => (
                "Add Keywords".to_owned(),
                match photos.len() {
                    1 => "To this photo".to_owned(),
                    count => format!("To the {count} selected photos"),
                },
                "Add",
            ),
        };
        state.set_dialog_title(title.into());
        state.set_dialog_note(note.into());
        state.set_confirm_label(confirm.into());
        state.set_dialog_error(SharedString::new());
        state.set_add_text(SharedString::new());
        set_strings(&self.keywords.suggestions, Vec::new());
        let keyword = match &dialog {
            KeywordDialog::Rename(id)
            | KeywordDialog::Edit(id)
            | KeywordDialog::Move(id)
            | KeywordDialog::Merge(id)
            | KeywordDialog::Delete(id) => tree.get(*id),
            _ => None,
        };
        state.set_name(keyword.map_or("", |keyword| keyword.name.as_str()).into());
        state.set_synonyms(
            keyword
                .map(|keyword| keyword.synonyms.join(", "))
                .unwrap_or_default()
                .into(),
        );
        state.set_export(keyword.is_none_or(|keyword| keyword.export));
        state.set_export_parents(keyword.is_none_or(|keyword| keyword.export_parents));
        state.set_export_synonyms(keyword.is_none_or(|keyword| keyword.export_synonyms));
        let name = dialog.name();
        self.keywords.dialog = Some(dialog);
        self.keywords.pick_filter.clear();
        self.list_picks();
        state.set_dialog(name.into());
    }

    /// Move to…'s and Merge Into…'s choices for the pick filter: every
    /// keyword but the one moving and those below it (and for Move to…,
    /// Top Level first).
    fn list_picks(&mut self) {
        let moving = match &self.keywords.dialog {
            Some(KeywordDialog::Move(id) | KeywordDialog::Merge(id)) => *id,
            _ => {
                self.keywords.picks.clear();
                self.keywords.picks_model.set_vec(Vec::new());
                return;
            }
        };
        let tree = &self.keywords.tree;
        let filter = self.keywords.pick_filter.trim();
        let mut picks: Vec<Option<KeywordId>> = Vec::new();
        if matches!(self.keywords.dialog, Some(KeywordDialog::Move(_))) && filter.is_empty() {
            picks.push(None);
        }
        let candidates = if filter.is_empty() {
            tree.in_order()
        } else {
            self.keywords.matching(filter)
        };
        picks.extend(
            candidates
                .into_iter()
                .filter(|id| !tree.is_within(*id, moving))
                .map(Some),
        );
        let items: Vec<KeywordPick> = picks
            .iter()
            .map(|pick| match pick {
                None => KeywordPick {
                    id: 0,
                    name: "Top Level".into(),
                    path: SharedString::new(),
                },
                Some(id) => {
                    let path = tree.path(*id);
                    KeywordPick {
                        id: i32::try_from(id.value()).unwrap_or(0),
                        name: tree.name(*id).into(),
                        path: path[..path.len() - 1]
                            .join(catalog_sqlite::SHOWN_SEPARATOR)
                            .into(),
                    }
                }
            })
            .collect();
        self.keywords.picks = picks;
        self.keywords.picks_model.set_vec(items);
        if let Some(app) = self.app.upgrade() {
            app.global::<KeywordState>().set_pick_highlighted(0);
        }
    }

    /// Move to…'s and Merge Into…'s filter now reads `text`.
    pub fn filter_keyword_picks(&mut self, text: &str) {
        self.keywords.pick_filter = text.to_owned();
        self.list_picks();
    }

    /// Chooses the pick at `index` and confirms.
    pub fn choose_keyword_pick(&mut self, index: usize) -> Result<String, String> {
        if let Some(app) = self.app.upgrade() {
            app.global::<KeywordState>()
                .set_pick_highlighted(i32::try_from(index).unwrap_or(0));
        }
        self.confirm_keyword_dialog()
    }

    /// Add Keywords…'s field now reads `text`: suggests completions.
    pub fn stage_add_keywords(&mut self, text: &str) {
        let suggestions = self.keyword_suggestions(text, ADD_SUGGESTIONS);
        set_strings(&self.keywords.suggestions, suggestions);
    }

    /// Completes Add Keywords…'s keyword being typed with `keyword`.
    pub fn complete_add_keyword(&mut self, keyword: &str) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<KeywordState>();
        let text = describe::complete_keyword(&state.get_add_text(), keyword);
        state.set_add_text(text.as_str().into());
        self.stage_add_keywords(&text);
    }

    /// Confirms the dialog. A refusal shows in it, and it stays open.
    pub fn confirm_keyword_dialog(&mut self) -> Result<String, String> {
        let Some(dialog) = self.keywords.dialog.clone() else {
            return Ok(String::new());
        };
        let Some(app) = self.app.upgrade() else {
            return Ok(String::new());
        };
        let state = app.global::<KeywordState>();
        let name = state.get_name().to_string();
        let picked = || {
            usize::try_from(state.get_pick_highlighted())
                .ok()
                .and_then(|index| self.keywords.picks.get(index).copied())
                .ok_or_else(|| "choose a keyword".to_owned())
        };
        let outcome = match dialog {
            KeywordDialog::New { parent } => self
                .create_keyword(parent, &name)
                .map(|(_, message)| message),
            KeywordDialog::Rename(id) => self.edit_keyword(
                id,
                &KeywordEdit {
                    name: Some(name),
                    ..KeywordEdit::default()
                },
            ),
            KeywordDialog::Edit(id) => {
                let synonyms = parse_keywords(&state.get_synonyms());
                self.edit_keyword(
                    id,
                    &KeywordEdit {
                        name: Some(name),
                        synonyms: Some(synonyms),
                        export: Some(state.get_export()),
                        export_parents: Some(state.get_export_parents()),
                        export_synonyms: Some(state.get_export_synonyms()),
                        ..KeywordEdit::default()
                    },
                )
            }
            KeywordDialog::Move(id) => picked().and_then(|parent| {
                self.edit_keyword(
                    id,
                    &KeywordEdit {
                        parent: Some(parent),
                        ..KeywordEdit::default()
                    },
                )
            }),
            KeywordDialog::Merge(id) => picked().and_then(|into| match into {
                Some(into) => self.merge_keyword(id, into),
                None => Err("choose a keyword".to_owned()),
            }),
            KeywordDialog::Delete(id) => self.delete_keyword(id),
            KeywordDialog::Add { photos } => {
                let text = state.get_add_text().to_string();
                self.add_keywords(&photos, &text)
            }
        };
        match outcome {
            Ok(message) => {
                self.close_keyword_dialog();
                Ok(message)
            }
            Err(error) => {
                let mut chars = error.chars();
                let shown: String = chars
                    .next()
                    .map(|first| first.to_uppercase().chain(chars).collect())
                    .unwrap_or_default();
                state.set_dialog_error(shown.into());
                Err(error)
            }
        }
    }

    pub fn close_keyword_dialog(&mut self) {
        self.keywords.dialog = None;
        self.keywords.picks.clear();
        self.keywords.picks_model.set_vec(Vec::new());
        set_strings(&self.keywords.suggestions, Vec::new());
        if let Some(app) = self.app.upgrade() {
            app.global::<KeywordState>().set_dialog(SharedString::new());
        }
    }

    // The Info panel's Keywords field.

    /// The assigned keywords every target has (by name) and those only
    /// some have.
    fn keyword_split(&self, targets: &[PhotoId]) -> (Vec<KeywordId>, Vec<KeywordId>) {
        // A target outside the source (a draft held through a refresh)
        // has its keywords read from the catalog.
        let absent: Vec<PhotoId> = targets
            .iter()
            .filter(|id| !self.row_of.contains_key(*id))
            .cloned()
            .collect();
        let stored: Vec<Vec<KeywordId>> = if absent.is_empty() {
            Vec::new()
        } else {
            self.catalog
                .as_ref()
                .ok()
                .and_then(|catalog| catalog.photo_keywords(&absent).ok())
                .map(|rows| rows.into_iter().map(|(_, _, ids)| ids).collect())
                .unwrap_or_default()
        };
        let lists: Vec<&[KeywordId]> = targets
            .iter()
            .filter_map(|id| self.row_of.get(id))
            .map(|&row| self.rows[row].keywords.assigned.as_slice())
            .chain(stored.iter().map(Vec::as_slice))
            .collect();
        let Some((first, rest)) = lists.split_first() else {
            return (Vec::new(), Vec::new());
        };
        let mut common: Vec<KeywordId> = first
            .iter()
            .copied()
            .filter(|id| rest.iter().all(|list| list.contains(id)))
            .collect();
        let mut some: Vec<KeywordId> = lists
            .iter()
            .flat_map(|list| list.iter().copied())
            .filter(|id| !common.contains(id))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let tree = &self.keywords.tree;
        let by_name = |left: &KeywordId, right: &KeywordId| {
            catalog_sqlite::compare_names(tree.name(*left), tree.name(*right)).then_with(|| {
                catalog_sqlite::compare_names(&tree.typed_path(*left), &tree.typed_path(*right))
            })
        };
        common.sort_by(by_name);
        some.sort_by(by_name);
        (common, some)
    }

    /// The Keywords field for `targets`: the keywords they all have, each
    /// by its name (its path when another listed keyword has the name),
    /// with the paths of those in a hierarchy and those only some have
    /// listed below it.
    pub(super) fn keyword_field(&self, targets: &[PhotoId]) -> FieldState {
        let (common, some) = self.keyword_split(targets);
        let tree = &self.keywords.tree;
        let listed: Vec<KeywordId> = common.iter().chain(&some).copied().collect();
        let token = |id: KeywordId| {
            let key = name_key(tree.name(id));
            let clash = listed
                .iter()
                .any(|other| *other != id && name_key(tree.name(*other)) == key);
            if clash {
                tree.typed_path(id)
            } else {
                tree.name(id).to_owned()
            }
        };
        let mut hint: Vec<String> = Vec::new();
        let paths: Vec<String> = common
            .iter()
            .filter(|id| {
                tree.get(**id)
                    .is_some_and(|keyword| keyword.parent.is_some())
            })
            .map(|id| tree.shown_path(*id))
            .collect();
        if !paths.is_empty() {
            let mut line = paths
                .iter()
                .take(HINT_PATHS)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            if paths.len() > HINT_PATHS {
                line.push_str(", …");
            }
            hint.push(line);
        }
        if !some.is_empty() {
            let mut line = format!(
                "On some: {}",
                some.iter()
                    .take(HINT_SOME)
                    .map(|id| token(*id))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            if some.len() > HINT_SOME {
                line.push_str(", …");
            }
            hint.push(line);
        }
        FieldState {
            field: EditField::Keywords,
            value: common
                .iter()
                .map(|id| token(*id))
                .collect::<Vec<_>>()
                .join(", "),
            mixed: !some.is_empty(),
            hint: hint.join("\n"),
        }
    }

    /// Commits the Keywords field typed as `text` for `targets`: a bare
    /// name the field lists is that keyword; others are resolved in the
    /// tree (paths created when missing; a name in several places is
    /// refused). Keywords all targets had that are gone are removed.
    pub(super) fn commit_keyword_field(
        &mut self,
        targets: &[PhotoId],
        text: &str,
    ) -> Result<Option<String>, String> {
        let (common, some) = self.keyword_split(targets);
        let tree = &self.keywords.tree;
        let mut kept: HashSet<KeywordId> = HashSet::new();
        let mut add: Vec<KeywordTarget> = Vec::new();
        for token in parse_keywords(text) {
            let target = if token.contains(PATH_SEPARATORS) {
                None
            } else {
                let key = name_key(&token);
                let mut listed = common
                    .iter()
                    .chain(&some)
                    .filter(|id| name_key(tree.name(**id)) == key);
                match (listed.next(), listed.next()) {
                    (Some(id), None) => Some(KeywordTarget::Existing(*id)),
                    _ => None,
                }
            };
            let target = match target {
                Some(target) => target,
                None => tree.resolve(&token).map_err(|error| error.to_string())?,
            };
            if let KeywordTarget::Existing(id) = target {
                kept.insert(id);
                if common.contains(&id) {
                    continue;
                }
            }
            add.push(target);
        }
        let remove: Vec<KeywordId> = common
            .iter()
            .copied()
            .filter(|id| !kept.contains(id))
            .collect();
        if add.is_empty() && remove.is_empty() {
            return Ok(None);
        }
        let (change, _) = self
            .catalog_for_keywords()?
            .assign_keywords(targets, &add, &remove)
            .map_err(failed)?;
        let label = describe::step_label(EditField::Keywords, change.photos().len().max(1));
        let created = change.created();
        let message = self.keyword_step(label, change);
        self.show_created(&created);
        Ok(message)
    }

    /// Keywords completing the last one typed in `text`: by name (the path
    /// for a name in several places), or by path once a level separator
    /// is typed; those already listed are left out.
    pub(super) fn keyword_suggestions(&self, text: &str, limit: usize) -> Vec<String> {
        let typed = last_keyword(text);
        if typed.is_empty() {
            return Vec::new();
        }
        let listed: HashSet<String> = parse_keywords(text)
            .iter()
            .map(|token| path_key(token))
            .collect();
        let tree = &self.keywords.tree;
        let candidates: Vec<String> = if typed.contains(PATH_SEPARATORS) {
            let query = path_key(typed);
            let mut starting = Vec::new();
            let mut containing = Vec::new();
            for id in tree.in_order() {
                let key = path_key(&tree.typed_path(id));
                if key.starts_with(&query) {
                    starting.push(tree.typed_path(id));
                } else if key.contains(&query) {
                    containing.push(tree.typed_path(id));
                }
            }
            starting.extend(containing);
            starting
        } else {
            self.keywords
                .matching(typed)
                .into_iter()
                .map(|id| self.keywords.typed(id))
                .collect()
        };
        let mut seen = HashSet::new();
        candidates
            .into_iter()
            .filter(|candidate| {
                let key = path_key(candidate);
                !listed.contains(&key) && seen.insert(key)
            })
            .take(limit)
            .collect()
    }

    /// The filter bar's keyword suggestions for the search text: keywords
    /// matching it by name or synonym, without those filtered on.
    pub(super) fn keyword_filter_suggestions(&self, text: &str) -> Vec<(KeywordId, String)> {
        self.keywords
            .matching(text)
            .into_iter()
            .filter(|id| !self.filter.keywords.contains(id))
            .take(describe::FILTER_SUGGESTIONS)
            .map(|id| (id, self.keywords.label(id)))
            .collect()
    }

    /// The keyword a filter chip or suggestion labelled `label` is.
    pub(super) fn keyword_for_label(&self, label: &str) -> Option<KeywordId> {
        self.keywords
            .filter_suggestions
            .iter()
            .find(|(_, shown)| shown == label)
            .map(|(id, _)| *id)
            .or_else(|| {
                self.filter
                    .keywords
                    .iter()
                    .copied()
                    .find(|id| self.keywords.label(*id) == label)
            })
            .or_else(|| self.keyword_named(label).ok())
    }

    /// A filter chip's label.
    pub(super) fn keyword_label(&self, id: KeywordId) -> String {
        self.keywords.label(id)
    }

    // ui.inspect.

    /// `ui.inspect`'s `keywords`: the tree with counts, and how many edit
    /// targets have each keyword; the sidebar filter and the dialog.
    pub fn inspect_keywords(&self) -> Value {
        let tree = &self.keywords.tree;
        let (targets, checks) = self.keyword_checks();
        fn level(
            controller: &LibraryController,
            parent: Option<KeywordId>,
            checks: &HashMap<KeywordId, usize>,
        ) -> Vec<Value> {
            let tree = &controller.keywords.tree;
            tree.children(parent)
                .iter()
                .filter_map(|id| tree.get(*id))
                .map(|keyword| {
                    let mut entry = json!({
                        "id": keyword.id.value(),
                        "name": keyword.name,
                        "path": tree.shown_path(keyword.id),
                        "photos": controller.keywords.counts.get(&keyword.id).copied().unwrap_or(0),
                        "selected": checks.get(&keyword.id).copied().unwrap_or(0),
                    });
                    if !keyword.synonyms.is_empty() {
                        entry["synonyms"] = json!(keyword.synonyms);
                    }
                    if !(keyword.export && keyword.export_parents && keyword.export_synonyms) {
                        entry["export"] = json!({
                            "include": keyword.export,
                            "parents": keyword.export_parents,
                            "synonyms": keyword.export_synonyms,
                        });
                    }
                    let children = level(controller, Some(keyword.id), checks);
                    if !children.is_empty() {
                        entry["children"] = json!(children);
                    }
                    entry
                })
                .collect()
        }
        let app = self.app.upgrade();
        let dialog = self.keywords.dialog.as_ref().map(|dialog| {
            let state = app.as_ref().map(|app| app.global::<KeywordState>());
            let mut entry = json!({ "kind": dialog.name() });
            if let Some(state) = state {
                entry["title"] = json!(state.get_dialog_title().as_str());
                entry["error"] = json!(state.get_dialog_error().as_str());
                if matches!(dialog, KeywordDialog::Move(_) | KeywordDialog::Merge(_)) {
                    entry["picks"] = json!(
                        self.keywords
                            .picks_model
                            .iter()
                            .map(|pick| pick.name.to_string())
                            .collect::<Vec<_>>()
                    );
                }
                if matches!(dialog, KeywordDialog::Add { .. }) {
                    entry["text"] = json!(state.get_add_text().as_str());
                    entry["suggestions"] = json!(
                        self.keywords
                            .suggestions
                            .iter()
                            .map(|text| text.to_string())
                            .collect::<Vec<_>>()
                    );
                }
            }
            entry
        });
        json!({
            "count": tree.len(),
            "targets": targets,
            "tree": level(self, None, &checks),
            "filter": self.keywords.filtering.then(|| self.keywords.filter.clone()),
            "dialog": dialog,
        })
    }

    /// `ui.inspect`'s `info.keywords`: the Info photo's keywords as paths.
    pub fn info_keyword_paths(&self, photo: &PhotoId) -> Vec<String> {
        self.row_of
            .get(photo)
            .map(|&row| {
                self.rows[row]
                    .keywords
                    .assigned
                    .iter()
                    .map(|id| self.keywords.tree.shown_path(*id))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// A typed path compared ignoring case and the separator used.
fn path_key(text: &str) -> String {
    text.split(PATH_SEPARATORS)
        .map(|level| name_key(level.trim()))
        .collect::<Vec<_>>()
        .join(TYPED_SEPARATOR)
}
