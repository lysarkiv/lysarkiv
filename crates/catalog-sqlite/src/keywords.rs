//! The keyword tree (#228, step 2): one tree of keywords, each a name and a
//! parent, and the keywords assigned to each photo. A photo's ancestors of
//! an assigned keyword are implied (filtering by `Denmark` finds a photo
//! tagged `Places › Denmark › Copenhagen`), never stored per photo, so
//! moving a keyword moves its photos with it.
//!
//! A photo's keywords are adopted from its file when it is indexed and
//! follow the file (`keywords_origin = 'file'`) until they are changed in
//! the catalog (`'catalog'`); see [`place_file_keywords`].
//!
//! Every change returns a [`KeywordChange`]: what undo needs to put it back
//! and redo to make it again, under the same ids.

use std::collections::{HashMap, HashSet};

use icu_normalizer::ComposingNormalizerBorrowed;
use photo_metadata::{Descriptive, DescriptiveRecord, ExportKeywords};
use rusqlite::types::ToSql;
use rusqlite::{Connection, ErrorCode, OptionalExtension, params};

use crate::collections::{compare_names, name_key};
use crate::library::{Library, LibraryPhoto, PhotoFilter};
use crate::sidecars::mark_edited;
use crate::{CatalogError, PhotoId, unix_time_ms};

/// How a path is written when typed (`>`), shown (`›`) and exported or
/// pasted (`|`). None of them can be part of a name, nor can `,`, the
/// keyword field's separator.
pub const PATH_SEPARATORS: [char; 3] = ['>', '›', '|'];
/// How the UI shows a path between levels.
pub const SHOWN_SEPARATOR: &str = " › ";
/// How a path is typed between levels.
pub const TYPED_SEPARATOR: &str = " > ";

/// A keyword's catalog id, stable while the catalog lives (ids are not
/// reused after a delete, so an undo restores one under its old id).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct KeywordId(i64);

impl KeywordId {
    pub const fn value(self) -> i64 {
        self.0
    }

    /// Wraps an id previously read from this catalog. Unknown ids are
    /// reported by the operations that use them.
    pub const fn from_catalog(value: i64) -> Self {
        Self(value)
    }
}

/// Who a photo's keywords belong to.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum KeywordsOrigin {
    /// Still the file's: adopted again when the file's keywords change.
    #[default]
    File,
    /// Changed in the catalog: the file's keywords no longer apply.
    Catalog,
}

impl KeywordsOrigin {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Catalog => "catalog",
        }
    }

    pub(crate) fn from_sql(value: &str) -> Result<Self, CatalogError> {
        match value {
            "file" => Ok(Self::File),
            "catalog" => Ok(Self::Catalog),
            _ => Err(CatalogError::Corrupt("photos.keywords_origin")),
        }
    }
}

/// One keyword of the tree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Keyword {
    pub id: KeywordId,
    pub uuid: String,
    pub parent: Option<KeywordId>,
    pub name: String,
    /// Other words for the same thing, which search matches.
    pub synonyms: Vec<String>,
    /// Include on export (off for private keywords).
    pub export: bool,
    /// Export its ancestors with it.
    pub export_parents: bool,
    /// Export its synonyms with it.
    pub export_synonyms: bool,
}

/// A photo's keywords, as a row carries them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PhotoKeywords {
    pub origin: KeywordsOrigin,
    /// The keywords assigned to it, by id.
    pub assigned: Vec<KeywordId>,
    /// The assigned keywords and their ancestors, sorted: what a keyword
    /// filter or source matches.
    pub scope: Vec<KeywordId>,
    /// Lower-case names of `scope` and synonyms of `assigned`, one per
    /// line: what the search field matches.
    pub text: String,
}

impl PhotoKeywords {
    /// Whether the photo has `keyword` or a keyword below it.
    pub fn within(&self, keyword: KeywordId) -> bool {
        self.scope.binary_search(&keyword).is_ok()
    }
}

/// A keyword to assign: one that exists, or a path whose missing levels
/// are created.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum KeywordTarget {
    Existing(KeywordId),
    Path(Vec<String>),
}

/// A change to one keyword; `None` leaves that part alone.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct KeywordEdit {
    pub name: Option<String>,
    /// The new parent: `Some(None)` moves it to the top level.
    pub parent: Option<Option<KeywordId>>,
    pub synonyms: Option<Vec<String>>,
    pub export: Option<bool>,
    pub export_parents: Option<bool>,
    pub export_synonyms: Option<bool>,
}

/// Why a typed keyword does not name one keyword.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeywordLookupError {
    /// The name or a level is empty, or has a character names cannot have.
    Invalid(String),
    /// The bare name is at several places: these paths.
    Ambiguous { name: String, paths: Vec<String> },
}

impl std::fmt::Display for KeywordLookupError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(reason) => formatter.write_str(reason),
            Self::Ambiguous { name, paths } => write!(
                formatter,
                "\"{name}\" is in several places; type its path, e.g. {}",
                paths.first().map_or("", String::as_str)
            ),
        }
    }
}

/// The levels of a typed (`>`), shown (`›`) or pasted (`|`) path, each
/// trimmed and checked. A bare name is a path of one level.
pub fn parse_keyword_path(text: &str) -> Result<Vec<String>, KeywordLookupError> {
    let levels: Vec<&str> = text.split(PATH_SEPARATORS).map(str::trim).collect();
    if levels.iter().all(|level| level.is_empty()) {
        return Err(KeywordLookupError::Invalid(
            "a keyword needs a name".to_owned(),
        ));
    }
    levels
        .into_iter()
        .map(|level| {
            checked_keyword_name(level)
                .map_err(|error| KeywordLookupError::Invalid(error.to_string()))
        })
        .collect()
}

/// A keyword name as stored: trimmed, NFC, without the characters paths
/// and keyword lists use.
pub fn checked_keyword_name(name: &str) -> Result<String, CatalogError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CatalogError::InvalidKeyword(
            "a keyword needs a name (a path has an empty level)",
        ));
    }
    if name.contains(PATH_SEPARATORS) || name.contains([',', ';', '\n']) {
        return Err(CatalogError::InvalidKeyword(
            "a keyword name cannot contain , ; > › or |",
        ));
    }
    Ok(nfc(name))
}

pub(crate) fn nfc(name: &str) -> String {
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(name.trim())
        .into_owned()
}

/// The keyword tree as read from the catalog, with lookups by id, name and
/// path. Children are in [`compare_names`] order.
#[derive(Clone, Debug, Default)]
pub struct KeywordTree {
    keywords: Vec<Keyword>,
    index: HashMap<KeywordId, usize>,
    parents: Vec<Option<usize>>,
    children: HashMap<Option<KeywordId>, Vec<KeywordId>>,
    by_key: HashMap<String, Vec<KeywordId>>,
}

impl KeywordTree {
    fn new(mut keywords: Vec<Keyword>) -> Self {
        keywords.sort_by_key(|keyword| keyword.id);
        let index: HashMap<KeywordId, usize> = keywords
            .iter()
            .enumerate()
            .map(|(position, keyword)| (keyword.id, position))
            .collect();
        let parents = keywords
            .iter()
            .map(|keyword| {
                keyword
                    .parent
                    .and_then(|parent| index.get(&parent).copied())
            })
            .collect();
        let mut children: HashMap<Option<KeywordId>, Vec<KeywordId>> = HashMap::new();
        let mut by_key: HashMap<String, Vec<KeywordId>> = HashMap::new();
        for keyword in &keywords {
            children.entry(keyword.parent).or_default().push(keyword.id);
            by_key
                .entry(name_key(&keyword.name))
                .or_default()
                .push(keyword.id);
        }
        let mut tree = Self {
            keywords,
            index,
            parents,
            children,
            by_key,
        };
        let mut children = std::mem::take(&mut tree.children);
        for siblings in children.values_mut() {
            siblings.sort_by(|left, right| {
                let (left, right) = (tree.name(*left), tree.name(*right));
                compare_names(left, right).then_with(|| left.cmp(right))
            });
        }
        tree.children = children;
        tree
    }

    pub fn len(&self) -> usize {
        self.keywords.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keywords.is_empty()
    }

    pub fn get(&self, id: KeywordId) -> Option<&Keyword> {
        self.index
            .get(&id)
            .map(|&position| &self.keywords[position])
    }

    pub fn contains(&self, id: KeywordId) -> bool {
        self.index.contains_key(&id)
    }

    /// Every keyword, in id order.
    pub fn keywords(&self) -> &[Keyword] {
        &self.keywords
    }

    /// `id`'s name; empty for an unknown id.
    pub fn name(&self, id: KeywordId) -> &str {
        self.get(id).map_or("", |keyword| keyword.name.as_str())
    }

    /// The children of `parent` (the top level for `None`), in order.
    pub fn children(&self, parent: Option<KeywordId>) -> &[KeywordId] {
        self.children.get(&parent).map_or(&[], Vec::as_slice)
    }

    /// The ancestors of `id`, its parent first.
    pub fn ancestors(&self, id: KeywordId) -> Vec<KeywordId> {
        let mut ancestors = Vec::new();
        let mut at = self.index.get(&id).copied();
        while let Some(position) = at.and_then(|position| self.parents[position]) {
            ancestors.push(self.keywords[position].id);
            at = Some(position);
            if ancestors.len() > self.keywords.len() {
                break;
            }
        }
        ancestors
    }

    /// The names from the top level down to `id`.
    pub fn path(&self, id: KeywordId) -> Vec<&str> {
        let mut path: Vec<&str> = self
            .ancestors(id)
            .into_iter()
            .rev()
            .map(|ancestor| self.name(ancestor))
            .collect();
        path.push(self.name(id));
        path
    }

    /// `Places › Denmark › Copenhagen`.
    pub fn shown_path(&self, id: KeywordId) -> String {
        self.path(id).join(SHOWN_SEPARATOR)
    }

    /// `Places > Denmark > Copenhagen`, as it is typed.
    pub fn typed_path(&self, id: KeywordId) -> String {
        self.path(id).join(TYPED_SEPARATOR)
    }

    /// `id` and every keyword below it, `id` first.
    pub fn subtree(&self, id: KeywordId) -> Vec<KeywordId> {
        let mut out = vec![id];
        let mut next = 0;
        while next < out.len() {
            let at = out[next];
            out.extend_from_slice(self.children(Some(at)));
            next += 1;
        }
        out
    }

    /// Whether `id` is `ancestor` or below it.
    pub fn is_within(&self, id: KeywordId, ancestor: KeywordId) -> bool {
        id == ancestor || self.ancestors(id).contains(&ancestor)
    }

    /// The keywords named `name` (compared by [`name_key`]), anywhere.
    pub fn named(&self, name: &str) -> &[KeywordId] {
        self.by_key.get(&name_key(name)).map_or(&[], Vec::as_slice)
    }

    /// The child of `parent` named `name`.
    pub fn child_named(&self, parent: Option<KeywordId>, name: &str) -> Option<KeywordId> {
        let key = name_key(name);
        self.children(parent)
            .iter()
            .copied()
            .find(|child| name_key(self.name(*child)) == key)
    }

    /// The keyword at `levels`, from the top level.
    pub fn find_path<S: AsRef<str>>(&self, levels: &[S]) -> Option<KeywordId> {
        let mut at = None;
        for level in levels {
            at = Some(self.child_named(at, level.as_ref())?);
        }
        at
    }

    /// What a typed keyword names: a path (with `>`, `›` or `|`) is that
    /// keyword, created if missing; a bare name is the one keyword with
    /// that name, a new top-level keyword if there is none, and an error
    /// naming the places if there are several.
    pub fn resolve(&self, typed: &str) -> Result<KeywordTarget, KeywordLookupError> {
        let levels = parse_keyword_path(typed)?;
        if levels.len() > 1 {
            return Ok(match self.find_path(&levels) {
                Some(id) => KeywordTarget::Existing(id),
                None => KeywordTarget::Path(levels),
            });
        }
        match self.named(&levels[0]) {
            [] => Ok(KeywordTarget::Path(levels)),
            [id] => Ok(KeywordTarget::Existing(*id)),
            several => {
                let mut paths: Vec<String> =
                    several.iter().map(|id| self.typed_path(*id)).collect();
                paths.sort_by(|left, right| compare_names(left, right));
                Err(KeywordLookupError::Ambiguous {
                    name: levels[0].clone(),
                    paths,
                })
            }
        }
    }

    /// Every keyword in sidebar order: depth first, siblings by name.
    pub fn in_order(&self) -> Vec<KeywordId> {
        let mut out = Vec::with_capacity(self.keywords.len());
        let mut stack: Vec<KeywordId> = self.children(None).iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            out.push(id);
            stack.extend(self.children(Some(id)).iter().rev());
        }
        out
    }

    /// Fills in a photo row's keyword scope, search text and effective
    /// descriptive keywords from its assigned keywords.
    pub fn annotate(&self, photo: &mut LibraryPhoto) {
        let (names, hierarchical) = self.annotate_keywords(&mut photo.keywords);
        match &mut photo.descriptive {
            Some(record) => record.set_keywords(names, hierarchical),
            None if !names.is_empty() => {
                let mut record = DescriptiveRecord::new(Descriptive::default(), Default::default());
                record.set_keywords(names, hierarchical);
                photo.descriptive = Some(Box::new(record));
            }
            None => {}
        }
    }

    /// [`Self::annotate`] for a row kept as its parts, with only its
    /// effective descriptive metadata, maybe shared with other rows.
    pub fn annotate_parts(
        &self,
        keywords: &mut PhotoKeywords,
        descriptive: &mut Option<std::sync::Arc<Descriptive>>,
    ) {
        let (names, hierarchical) = self.annotate_keywords(keywords);
        match descriptive {
            Some(effective) => {
                if effective.keywords != names || effective.hierarchical_keywords != hierarchical {
                    let effective = std::sync::Arc::make_mut(effective);
                    effective.keywords = names;
                    effective.hierarchical_keywords = hierarchical;
                }
            }
            None if !names.is_empty() => {
                *descriptive = Some(std::sync::Arc::new(Descriptive {
                    keywords: names,
                    hierarchical_keywords: hierarchical,
                    ..Descriptive::default()
                }));
            }
            None => {}
        }
    }

    /// Fills in `keywords`' scope and search text; returns the effective
    /// keyword names and `|`-separated paths.
    fn annotate_keywords(&self, keywords: &mut PhotoKeywords) -> (Vec<String>, Vec<String>) {
        keywords.assigned.retain(|id| self.contains(*id));
        keywords.assigned.sort();
        keywords.assigned.dedup();
        let mut scope: Vec<KeywordId> = Vec::with_capacity(keywords.assigned.len() * 3);
        let mut text = String::new();
        for &id in &keywords.assigned {
            scope.push(id);
            scope.extend(self.ancestors(id));
            if let Some(keyword) = self.get(id) {
                for synonym in &keyword.synonyms {
                    text.push_str(&synonym.to_lowercase());
                    text.push('\n');
                }
            }
        }
        scope.sort();
        scope.dedup();
        for id in &scope {
            text.push_str(&self.name(*id).to_lowercase());
            text.push('\n');
        }
        keywords.scope = scope;
        keywords.text = text;
        let mut assigned = keywords.assigned.clone();
        assigned.sort_by(|left, right| {
            compare_names(self.name(*left), self.name(*right))
                .then_with(|| compare_names(&self.typed_path(*left), &self.typed_path(*right)))
        });
        let names: Vec<String> = assigned
            .iter()
            .map(|id| self.name(*id).to_owned())
            .collect();
        let hierarchical: Vec<String> = assigned
            .iter()
            .filter(|id| {
                self.get(**id)
                    .is_some_and(|keyword| keyword.parent.is_some())
            })
            .map(|id| self.path(*id).join("|"))
            .collect();
        (names, hierarchical)
    }

    /// The keywords an export writes for a photo with `assigned`, for both
    /// of the export dialog's Keywords choices (#228, step 3):
    ///
    /// - only keywords marked *Include on export* are written, each once
    ///   (compared case-insensitively), in the Info panel's order;
    /// - with hierarchy, the flat list is those keywords, then the included
    ///   ancestors of the ones marked *Export parents*, then the synonyms
    ///   of the ones marked *Export synonyms*, so shortening from the end
    ///   drops synonyms and parents before assigned keywords;
    /// - each path runs from the top level down to the keyword and is cut
    ///   at its first excluded level (`Clients|ACME|Brief` with ACME
    ///   excluded is `Clients`), so an excluded keyword is never written.
    pub fn export_keywords(&self, assigned: &[KeywordId]) -> ExportKeywords {
        let mut included: Vec<&Keyword> = assigned
            .iter()
            .filter_map(|id| self.get(*id))
            .filter(|keyword| keyword.export)
            .collect();
        included.sort_by(|left, right| {
            compare_names(&left.name, &right.name)
                .then_with(|| compare_names(&self.typed_path(left.id), &self.typed_path(right.id)))
        });
        let mut leaves = UniqueNames::default();
        for keyword in &included {
            leaves.push(&keyword.name);
        }
        let mut with_hierarchy = leaves.clone();
        for keyword in included.iter().filter(|keyword| keyword.export_parents) {
            for ancestor in self.ancestors(keyword.id) {
                if let Some(ancestor) = self.get(ancestor).filter(|ancestor| ancestor.export) {
                    with_hierarchy.push(&ancestor.name);
                }
            }
        }
        for keyword in included.iter().filter(|keyword| keyword.export_synonyms) {
            for synonym in &keyword.synonyms {
                with_hierarchy.push(synonym);
            }
        }
        let mut paths = UniqueNames::default();
        for keyword in &included {
            let mut levels: Vec<KeywordId> = self.ancestors(keyword.id);
            levels.reverse();
            levels.push(keyword.id);
            let path: Vec<&str> = levels
                .iter()
                .map_while(|id| self.get(*id).filter(|level| level.export))
                .map(|level| level.name.as_str())
                .collect();
            if !path.is_empty() {
                paths.push(&path.join("|"));
            }
        }
        ExportKeywords {
            with_hierarchy: with_hierarchy.names,
            paths: paths.names,
            leaves: leaves.names,
        }
    }
}

/// Names in the order first pushed, without blank ones or repeats compared
/// by [`name_key`].
#[derive(Clone, Default)]
struct UniqueNames {
    names: Vec<String>,
    seen: HashSet<String>,
}

impl UniqueNames {
    fn push(&mut self, name: &str) {
        let name = name.trim();
        if !name.is_empty() && self.seen.insert(name_key(name)) {
            self.names.push(name.to_owned());
        }
    }
}

/// A stored keyword row, exactly, for undo.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StoredKeyword {
    pub(crate) id: i64,
    pub(crate) uuid: String,
    pub(crate) parent_id: Option<i64>,
    pub(crate) name: String,
    pub(crate) name_key: String,
    pub(crate) synonyms_json: String,
    pub(crate) export: bool,
    pub(crate) export_parents: bool,
    pub(crate) export_synonyms: bool,
    pub(crate) created_unix_ms: i64,
}

/// Some keywords' rows (parents first) and, when `pairs` is set, every
/// photo assigned to them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct TreeState {
    rows: Vec<StoredKeyword>,
    pairs: Option<Vec<(String, i64)>>,
}

/// What one keyword change did, for undo and redo: the keywords it
/// touched before and after, the assignments it added and removed, and
/// the photos whose keywords became the catalog's.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct KeywordChange {
    scope: Vec<i64>,
    before: TreeState,
    after: TreeState,
    added: Vec<(PhotoId, KeywordId)>,
    removed: Vec<(PhotoId, KeywordId)>,
    origins: Vec<(PhotoId, KeywordsOrigin, KeywordsOrigin)>,
    affected: Vec<PhotoId>,
}

impl KeywordChange {
    /// Whether it changed nothing.
    pub fn is_empty(&self) -> bool {
        self.before == self.after
            && self.added.is_empty()
            && self.removed.is_empty()
            && self.origins.is_empty()
    }

    /// Whether keywords were created, changed or deleted (not only
    /// assigned).
    pub fn tree_changed(&self) -> bool {
        self.before.rows != self.after.rows
    }

    /// The keywords it created.
    pub fn created(&self) -> Vec<KeywordId> {
        let before: HashSet<i64> = self.before.rows.iter().map(|row| row.id).collect();
        self.after
            .rows
            .iter()
            .filter(|row| !before.contains(&row.id))
            .map(|row| KeywordId(row.id))
            .collect()
    }

    /// The keywords it deleted.
    pub fn deleted(&self) -> Vec<KeywordId> {
        let after: HashSet<i64> = self.after.rows.iter().map(|row| row.id).collect();
        self.before
            .rows
            .iter()
            .filter(|row| !after.contains(&row.id))
            .map(|row| KeywordId(row.id))
            .collect()
    }

    /// Assignments added and removed.
    pub fn assignments(&self) -> (usize, usize) {
        (self.added.len(), self.removed.len())
    }

    /// Every photo whose keywords it changed.
    pub fn photos(&self) -> Vec<PhotoId> {
        let mut photos: HashSet<PhotoId> = self.affected.iter().cloned().collect();
        for (photo, _) in self.added.iter().chain(&self.removed) {
            photos.insert(photo.clone());
        }
        for (photo, _, _) in &self.origins {
            photos.insert(photo.clone());
        }
        let before: HashSet<&(String, i64)> = self.before.pairs.iter().flatten().collect();
        let after: HashSet<&(String, i64)> = self.after.pairs.iter().flatten().collect();
        for (photo, _) in before.symmetric_difference(&after) {
            photos.insert(PhotoId::from_catalog(photo.clone()));
        }
        let mut photos: Vec<PhotoId> = photos.into_iter().collect();
        photos.sort();
        photos
    }
}

const KEYWORD_COLUMNS: &str = "id, uuid, parent_id, name, name_key, synonyms_json, export, \
     export_parents, export_synonyms, created_unix_ms";

fn stored_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredKeyword> {
    Ok(StoredKeyword {
        id: row.get(0)?,
        uuid: row.get(1)?,
        parent_id: row.get(2)?,
        name: row.get(3)?,
        name_key: row.get(4)?,
        synonyms_json: row.get(5)?,
        export: row.get(6)?,
        export_parents: row.get(7)?,
        export_synonyms: row.get(8)?,
        created_unix_ms: row.get(9)?,
    })
}

fn keyword_of(row: &StoredKeyword) -> Keyword {
    Keyword {
        id: KeywordId(row.id),
        uuid: row.uuid.clone(),
        parent: row.parent_id.map(KeywordId),
        name: row.name.clone(),
        synonyms: decode_synonyms(&row.synonyms_json),
        export: row.export,
        export_parents: row.export_parents,
        export_synonyms: row.export_synonyms,
    }
}

pub(crate) fn decode_synonyms(json: &str) -> Vec<String> {
    serde_json::from_str(json).unwrap_or_default()
}

pub(crate) fn encode_synonyms(synonyms: &[String]) -> String {
    serde_json::to_string(synonyms).unwrap_or_else(|_| "[]".to_owned())
}

/// Synonyms trimmed, NFC, without empty ones, duplicates or `name` itself.
pub(crate) fn clean_synonyms(name: &str, synonyms: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::from([name_key(name)]);
    let mut out = Vec::new();
    for synonym in synonyms {
        let synonym = nfc(synonym);
        if !synonym.is_empty() && seen.insert(name_key(&synonym)) {
            out.push(synonym);
        }
    }
    out
}

/// The whole tree.
pub(crate) fn read_tree(connection: &Connection) -> Result<KeywordTree, CatalogError> {
    let mut statement =
        connection.prepare_cached(&format!("SELECT {KEYWORD_COLUMNS} FROM keywords"))?;
    let keywords = statement
        .query_map([], stored_from_row)?
        .map(|row| row.map(|row| keyword_of(&row)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(KeywordTree::new(keywords))
}

/// The keywords `ids` and their ancestors: enough of the tree to annotate
/// a few photos.
pub(crate) fn read_branches(
    connection: &Connection,
    ids: &[KeywordId],
) -> Result<KeywordTree, CatalogError> {
    if ids.is_empty() {
        return Ok(KeywordTree::default());
    }
    let list = format!(
        "[{}]",
        ids.iter()
            .map(|id| id.0.to_string())
            .collect::<Vec<_>>()
            .join(",")
    );
    let mut statement = connection.prepare_cached(&format!(
        "WITH RECURSIVE up(id) AS (
             SELECT value FROM json_each(?1)
             UNION SELECT k.parent_id FROM keywords k JOIN up ON k.id = up.id
                 WHERE k.parent_id IS NOT NULL
         ) SELECT {KEYWORD_COLUMNS} FROM keywords WHERE id IN (SELECT id FROM up)"
    ))?;
    let keywords = statement
        .query_map([list], stored_from_row)?
        .map(|row| row.map(|row| keyword_of(&row)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(KeywordTree::new(keywords))
}

/// Annotates rows read with their assigned ids (see [`KeywordTree::annotate`]),
/// reading the tree once.
pub(crate) fn annotate_rows(
    connection: &Connection,
    photos: &mut [LibraryPhoto],
) -> Result<(), CatalogError> {
    if photos
        .iter()
        .all(|photo| photo.keywords.assigned.is_empty())
    {
        for photo in photos.iter_mut() {
            clear_keywords(photo);
        }
        return Ok(());
    }
    let tree = if photos.len() <= 16 {
        let ids: Vec<KeywordId> = photos
            .iter()
            .flat_map(|photo| photo.keywords.assigned.iter().copied())
            .collect();
        read_branches(connection, &ids)?
    } else {
        read_tree(connection)?
    };
    for photo in photos.iter_mut() {
        tree.annotate(photo);
    }
    Ok(())
}

/// A photo with no keywords shows none, whatever its file says.
fn clear_keywords(photo: &mut LibraryPhoto) {
    photo.keywords.scope.clear();
    photo.keywords.text.clear();
    if let Some(record) = &mut photo.descriptive {
        record.set_keywords(Vec::new(), Vec::new());
    }
}

/// The ids of `id` and every keyword below it, as a SQL subquery binding
/// `id` as `?{index}`.
pub(crate) fn keyword_subtree_sql(index: usize) -> String {
    format!(
        "WITH RECURSIVE subtree(id) AS (
             SELECT ?{index}
             UNION ALL SELECT k.id FROM keywords k JOIN subtree s ON k.parent_id = s.id
         ) SELECT id FROM subtree"
    )
}

/// The child of `parent` named `name`, created if missing; the second
/// value says whether it was.
fn ensure_child(
    connection: &Connection,
    parent: Option<i64>,
    name: &str,
    now: i64,
) -> Result<(i64, bool), CatalogError> {
    let name = nfc(name);
    let key = name_key(&name);
    let existing: Option<i64> = connection
        .prepare_cached(
            "SELECT id FROM keywords WHERE COALESCE(parent_id, 0) = COALESCE(?1, 0)
             AND name_key = ?2",
        )?
        .query_row(params![parent, key], |row| row.get(0))
        .optional()?;
    if let Some(id) = existing {
        return Ok((id, false));
    }
    connection
        .prepare_cached(
            "INSERT INTO keywords (uuid, parent_id, name, name_key, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute(params![
            uuid::Uuid::new_v4().to_string(),
            parent,
            name,
            key,
            now
        ])?;
    Ok((connection.last_insert_rowid(), true))
}

/// The keyword at `levels`, creating the missing ones (recorded in
/// `created`).
fn ensure_path<S: AsRef<str>>(
    connection: &Connection,
    levels: &[S],
    created: &mut Vec<i64>,
    now: i64,
) -> Result<Option<i64>, CatalogError> {
    let mut at = None;
    for level in levels {
        let level = level.as_ref().trim();
        if level.is_empty() {
            continue;
        }
        let (id, new) = ensure_child(connection, at, level, now)?;
        if new {
            created.push(id);
        }
        at = Some(id);
    }
    Ok(at)
}

/// Places keywords from a file in the tree, creating what is missing, and
/// returns their ids: a keyword that is the last level of one of the
/// file's `|`-separated hierarchical keywords goes at that path; any other
/// goes on the one existing keyword of that name, or at the top level when
/// there is none or several. Names keep their spelling (trimmed, NFC).
pub(crate) fn place_file_keywords(
    connection: &Connection,
    keywords: &[String],
    hierarchical: &[String],
    created: &mut Vec<i64>,
) -> Result<Vec<i64>, CatalogError> {
    let now = unix_time_ms();
    let paths: Vec<Vec<&str>> = hierarchical
        .iter()
        .map(|path| {
            path.split('|')
                .map(str::trim)
                .filter(|level| !level.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|levels| !levels.is_empty())
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    let names: Vec<&str> = keywords
        .iter()
        .map(|keyword| keyword.trim())
        .filter(|keyword| !keyword.is_empty() && seen.insert(name_key(keyword)))
        .collect();
    let mut ids: Vec<i64> = Vec::new();
    let mut rest: Vec<&str> = Vec::new();
    for name in names {
        let key = name_key(name);
        let path = paths
            .iter()
            .find(|levels| levels.last().is_some_and(|last| name_key(last) == key));
        match path {
            Some(levels) => {
                let (parents, _) = levels.split_at(levels.len() - 1);
                let mut full: Vec<&str> = parents.to_vec();
                // The keyword's own spelling, not the path's.
                full.push(name);
                if let Some(id) = ensure_path(connection, &full, created, now)? {
                    ids.push(id);
                }
            }
            None => rest.push(name),
        }
    }
    let mut named = connection.prepare_cached("SELECT id FROM keywords WHERE name_key = ?1")?;
    for name in rest {
        let found: Vec<i64> = named
            .query_map([name_key(name)], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let id = match found.as_slice() {
            [one] => *one,
            _ => {
                let (id, new) = ensure_child(connection, None, name, now)?;
                if new {
                    created.push(id);
                }
                id
            }
        };
        ids.push(id);
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// Replaces a photo's assignments with `ids`.
pub(crate) fn replace_assignments(
    connection: &Connection,
    photo: &str,
    ids: &[i64],
) -> Result<(), CatalogError> {
    connection
        .prepare_cached("DELETE FROM photo_keywords WHERE photo_id = ?1")?
        .execute([photo])?;
    let mut insert = connection.prepare_cached(
        "INSERT OR IGNORE INTO photo_keywords (photo_id, keyword_id) VALUES (?1, ?2)",
    )?;
    for id in ids {
        insert.execute(params![photo, id])?;
    }
    Ok(())
}

/// Adopts the keywords of a photo's file, unless they are the catalog's:
/// at its first index, and again whenever the file's keywords change.
pub(crate) fn adopt_file_keywords(
    connection: &Connection,
    photo: &PhotoId,
    previous: Option<&Descriptive>,
    file: Option<&Descriptive>,
    first: bool,
) -> Result<(), CatalogError> {
    fn lists(descriptive: Option<&Descriptive>) -> (&[String], &[String]) {
        descriptive.map_or((&[][..], &[][..]), |descriptive| {
            (
                &descriptive.keywords[..],
                &descriptive.hierarchical_keywords[..],
            )
        })
    }
    if !first && lists(previous) == lists(file) {
        return Ok(());
    }
    let origin: String = connection
        .prepare_cached("SELECT keywords_origin FROM photos WHERE id = ?1")?
        .query_row([photo.as_str()], |row| row.get(0))?;
    if KeywordsOrigin::from_sql(&origin)? != KeywordsOrigin::File {
        return Ok(());
    }
    let (keywords, hierarchical) = lists(file);
    let ids = place_file_keywords(connection, keywords, hierarchical, &mut Vec::new())?;
    replace_assignments(connection, photo.as_str(), &ids)
}

/// Sets every photo of `photos` whose origin differs to `origin`, and
/// returns those changed with their previous origin.
fn set_origins<'a>(
    connection: &Connection,
    photos: impl IntoIterator<Item = &'a PhotoId>,
    origin: KeywordsOrigin,
) -> Result<Vec<(PhotoId, KeywordsOrigin, KeywordsOrigin)>, CatalogError> {
    let mut update = connection.prepare_cached(
        "UPDATE photos SET keywords_origin = ?2 WHERE id = ?1 AND keywords_origin != ?2",
    )?;
    let mut changed = Vec::new();
    let mut seen = HashSet::new();
    for photo in photos {
        if !seen.insert(photo) {
            continue;
        }
        if update.execute(params![photo.as_str(), origin.as_str()])? > 0 {
            let before = match origin {
                KeywordsOrigin::Catalog => KeywordsOrigin::File,
                KeywordsOrigin::File => KeywordsOrigin::Catalog,
            };
            changed.push((photo.clone(), before, origin));
        }
    }
    Ok(changed)
}

/// The rows of `ids` that exist, parents first, and with `pairs` every
/// assignment of them.
fn read_state(
    connection: &Connection,
    ids: &[i64],
    pairs: bool,
) -> Result<TreeState, CatalogError> {
    let mut rows: Vec<StoredKeyword> = Vec::with_capacity(ids.len());
    {
        let mut statement = connection.prepare_cached(&format!(
            "SELECT {KEYWORD_COLUMNS} FROM keywords WHERE id = ?1"
        ))?;
        for id in ids {
            if let Some(row) = statement.query_row([id], stored_from_row).optional()? {
                rows.push(row);
            }
        }
    }
    // Parents first, so they are inserted before their children.
    let mut ordered: Vec<StoredKeyword> = Vec::with_capacity(rows.len());
    let mut placed: HashSet<i64> = HashSet::new();
    let pending_ids: HashSet<i64> = rows.iter().map(|row| row.id).collect();
    while !rows.is_empty() {
        let before = rows.len();
        let mut index = 0;
        while index < rows.len() {
            let ready = rows[index]
                .parent_id
                .is_none_or(|parent| !pending_ids.contains(&parent) || placed.contains(&parent));
            if ready {
                let row = rows.remove(index);
                placed.insert(row.id);
                ordered.push(row);
            } else {
                index += 1;
            }
        }
        if rows.len() == before {
            ordered.append(&mut rows);
        }
    }
    let pairs = if pairs {
        let mut statement = connection.prepare_cached(
            "SELECT photo_id, keyword_id FROM photo_keywords WHERE keyword_id = ?1",
        )?;
        let mut all = Vec::new();
        for id in ids {
            let found = statement
                .query_map([id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            all.extend(found);
        }
        all.sort();
        Some(all)
    } else {
        None
    };
    Ok(TreeState {
        rows: ordered,
        pairs,
    })
}

/// Writes `state` back over `scope`: its rows (others in `scope` are
/// deleted) and, when it holds them, its assignments.
fn apply_state(
    connection: &Connection,
    scope: &[i64],
    state: &TreeState,
) -> Result<(), CatalogError> {
    if state.pairs.is_some() {
        let mut delete =
            connection.prepare_cached("DELETE FROM photo_keywords WHERE keyword_id = ?1")?;
        for id in scope {
            delete.execute([id])?;
        }
    }
    {
        let mut upsert = connection.prepare_cached(
            "INSERT INTO keywords (id, uuid, parent_id, name, name_key, synonyms_json, export,
                 export_parents, export_synonyms, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                 uuid = excluded.uuid, parent_id = excluded.parent_id, name = excluded.name,
                 name_key = excluded.name_key, synonyms_json = excluded.synonyms_json,
                 export = excluded.export, export_parents = excluded.export_parents,
                 export_synonyms = excluded.export_synonyms,
                 created_unix_ms = excluded.created_unix_ms",
        )?;
        for row in &state.rows {
            upsert
                .execute(params![
                    row.id,
                    row.uuid,
                    row.parent_id,
                    row.name,
                    row.name_key,
                    row.synonyms_json,
                    row.export,
                    row.export_parents,
                    row.export_synonyms,
                    row.created_unix_ms
                ])
                .map_err(|error| name_conflict(error, &row.name))?;
        }
    }
    let kept: HashSet<i64> = state.rows.iter().map(|row| row.id).collect();
    let mut delete = connection.prepare_cached("DELETE FROM keywords WHERE id = ?1")?;
    for id in scope.iter().rev() {
        if !kept.contains(id) {
            delete.execute([id])?;
        }
    }
    if let Some(pairs) = &state.pairs {
        insert_pairs(
            connection,
            pairs.iter().map(|(photo, id)| (photo.as_str(), *id)),
        )?;
    }
    Ok(())
}

/// Inserts assignments whose photo and keyword still exist.
pub(crate) fn insert_pairs<'a>(
    connection: &Connection,
    pairs: impl IntoIterator<Item = (&'a str, i64)>,
) -> Result<(), CatalogError> {
    let mut insert = connection.prepare_cached(
        "INSERT OR IGNORE INTO photo_keywords (photo_id, keyword_id)
         SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM photos WHERE id = ?1)
             AND EXISTS (SELECT 1 FROM keywords WHERE id = ?2)",
    )?;
    for (photo, id) in pairs {
        insert.execute(params![photo, id])?;
    }
    Ok(())
}

fn delete_pairs<'a>(
    connection: &Connection,
    pairs: impl IntoIterator<Item = &'a (PhotoId, KeywordId)>,
) -> Result<(), CatalogError> {
    let mut delete = connection
        .prepare_cached("DELETE FROM photo_keywords WHERE photo_id = ?1 AND keyword_id = ?2")?;
    for (photo, id) in pairs {
        delete.execute(params![photo.as_str(), id.0])?;
    }
    Ok(())
}

fn write_origins(
    connection: &Connection,
    origins: impl IntoIterator<Item = (PhotoId, KeywordsOrigin)>,
) -> Result<(), CatalogError> {
    let mut update =
        connection.prepare_cached("UPDATE photos SET keywords_origin = ?2 WHERE id = ?1")?;
    for (photo, origin) in origins {
        update.execute(params![photo.as_str(), origin.as_str()])?;
    }
    Ok(())
}

/// A sibling with the same name shows as [`CatalogError::KeywordNameTaken`].
pub(crate) fn name_conflict(error: rusqlite::Error, name: &str) -> CatalogError {
    match &error {
        rusqlite::Error::SqliteFailure(failure, _)
            if failure.code == ErrorCode::ConstraintViolation =>
        {
            CatalogError::KeywordNameTaken(name.to_owned())
        }
        _ => error.into(),
    }
}

/// A keyword's stored row, when it exists.
pub(crate) fn stored_keyword(
    connection: &Connection,
    id: i64,
) -> Result<Option<StoredKeyword>, CatalogError> {
    Ok(connection
        .prepare_cached(&format!(
            "SELECT {KEYWORD_COLUMNS} FROM keywords WHERE id = ?1"
        ))?
        .query_row([id], stored_from_row)
        .optional()?)
}

/// Writes a keyword row back under its id, inserting or updating it.
pub(crate) fn write_keyword_row(
    connection: &Connection,
    row: &StoredKeyword,
) -> Result<(), CatalogError> {
    connection
        .prepare_cached(
            "INSERT INTO keywords (id, uuid, parent_id, name, name_key, synonyms_json, export,
                 export_parents, export_synonyms, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                 uuid = excluded.uuid, parent_id = excluded.parent_id, name = excluded.name,
                 name_key = excluded.name_key, synonyms_json = excluded.synonyms_json,
                 export = excluded.export, export_parents = excluded.export_parents,
                 export_synonyms = excluded.export_synonyms,
                 created_unix_ms = excluded.created_unix_ms",
        )?
        .execute(params![
            row.id,
            row.uuid,
            row.parent_id,
            row.name,
            row.name_key,
            row.synonyms_json,
            row.export,
            row.export_parents,
            row.export_synonyms,
            row.created_unix_ms
        ])
        .map_err(|error| name_conflict(error, &row.name))?;
    Ok(())
}

fn require_keyword(connection: &Connection, id: KeywordId) -> Result<StoredKeyword, CatalogError> {
    connection
        .prepare_cached(&format!(
            "SELECT {KEYWORD_COLUMNS} FROM keywords WHERE id = ?1"
        ))?
        .query_row([id.0], stored_from_row)
        .optional()?
        .ok_or(CatalogError::UnknownKeyword(id))
}

fn subtree_ids(connection: &Connection, id: KeywordId) -> Result<Vec<i64>, CatalogError> {
    let mut statement = connection.prepare_cached(&keyword_subtree_sql(1))?;
    let ids = statement
        .query_map([id.0], |row| row.get(0))?
        .collect::<Result<Vec<i64>, _>>()?;
    Ok(ids)
}

fn photos_of(connection: &Connection, ids: &[i64]) -> Result<Vec<PhotoId>, CatalogError> {
    let mut statement =
        connection.prepare_cached("SELECT photo_id FROM photo_keywords WHERE keyword_id = ?1")?;
    let mut photos: HashSet<String> = HashSet::new();
    for id in ids {
        for photo in statement.query_map([id], |row| row.get::<_, String>(0))? {
            photos.insert(photo?);
        }
    }
    let mut photos: Vec<PhotoId> = photos.into_iter().map(PhotoId::from_catalog).collect();
    photos.sort();
    Ok(photos)
}

impl Library {
    /// The whole keyword tree.
    pub fn keyword_tree(&self) -> Result<KeywordTree, CatalogError> {
        read_tree(&self.connection)
    }

    /// How many photos have each keyword or a keyword below it, each photo
    /// counted once per keyword. Keywords without photos are left out.
    pub fn keyword_counts(
        &self,
        tree: &KeywordTree,
    ) -> Result<HashMap<KeywordId, u64>, CatalogError> {
        let mut counts = vec![0_u64; tree.keywords.len()];
        let mut stamps = vec![0_u32; tree.keywords.len()];
        let mut stamp = 0_u32;
        let mut last: Vec<u8> = Vec::new();
        let mut statement = self
            .connection
            // In photo order (the primary key's), which the stamps rely on:
            // without it SQLite may scan the keyword index instead.
            .prepare_cached("SELECT photo_id, keyword_id FROM photo_keywords ORDER BY photo_id")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let photo = row
                .get_ref(0)?
                .as_bytes()
                .map_err(|_| CatalogError::Corrupt("photo_keywords.photo_id"))?;
            if stamp == 0 || photo != last.as_slice() {
                stamp += 1;
                last.clear();
                last.extend_from_slice(photo);
            }
            let id = KeywordId(row.get(1)?);
            let mut at = tree.index.get(&id).copied();
            while let Some(position) = at {
                if stamps[position] == stamp {
                    break;
                }
                stamps[position] = stamp;
                counts[position] += 1;
                at = tree.parents[position];
            }
        }
        Ok(tree
            .keywords
            .iter()
            .zip(counts)
            .filter(|(_, count)| *count > 0)
            .map(|(keyword, count)| (keyword.id, count))
            .collect())
    }

    /// The photos with `keyword` or a keyword below it that match
    /// `filter`, in path order: a keyword as the grid's source.
    pub fn keyword_photos(
        &self,
        keyword: KeywordId,
        filter: &PhotoFilter,
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        let condition = format!(
            "p.id IN (SELECT photo_id FROM photo_keywords WHERE keyword_id IN ({}))",
            keyword_subtree_sql(1)
        );
        let values: Vec<Box<dyn ToSql>> = vec![Box::new(keyword.0)];
        self.photos_where(&condition, values, filter)
    }

    /// Creates the keyword at `levels` (a path from the top level, each
    /// level checked) and any missing level above it. Returns it; the
    /// change is empty when it existed already.
    pub fn create_keyword(
        &mut self,
        parent: Option<KeywordId>,
        levels: &[String],
    ) -> Result<(KeywordId, KeywordChange), CatalogError> {
        let levels = levels
            .iter()
            .map(|level| checked_keyword_name(level))
            .collect::<Result<Vec<_>, _>>()?;
        if levels.is_empty() {
            return Err(CatalogError::InvalidKeyword("a keyword needs a name"));
        }
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        let mut at = match parent {
            Some(parent) => Some(require_keyword(&transaction, parent)?.id),
            None => None,
        };
        let mut created = Vec::new();
        for level in &levels {
            let (id, new) = ensure_child(&transaction, at, level, now)?;
            if new {
                created.push(id);
            }
            at = Some(id);
        }
        let after = read_state(&transaction, &created, false)?;
        transaction.commit()?;
        Ok((
            KeywordId(at.unwrap_or_default()),
            KeywordChange {
                scope: created,
                after,
                ..KeywordChange::default()
            },
        ))
    }

    /// Assigns `add` (creating any path not in the tree yet) to every photo
    /// of `photos` and removes `remove` from them, as one change. Photos
    /// whose keywords change become the catalog's.
    pub fn assign_keywords(
        &mut self,
        photos: &[PhotoId],
        add: &[KeywordTarget],
        remove: &[KeywordId],
    ) -> Result<(KeywordChange, Vec<KeywordId>), CatalogError> {
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        let mut created = Vec::new();
        let mut add_ids: Vec<i64> = Vec::new();
        for target in add {
            let id = match target {
                KeywordTarget::Existing(id) => require_keyword(&transaction, *id)?.id,
                KeywordTarget::Path(levels) => {
                    let levels = levels
                        .iter()
                        .map(|level| checked_keyword_name(level))
                        .collect::<Result<Vec<_>, _>>()?;
                    ensure_path(&transaction, &levels, &mut created, now)?
                        .ok_or(CatalogError::InvalidKeyword("a keyword needs a name"))?
                }
            };
            if !add_ids.contains(&id) {
                add_ids.push(id);
            }
        }
        let mut added = Vec::new();
        let mut removed = Vec::new();
        {
            let mut exists = transaction.prepare_cached("SELECT 1 FROM photos WHERE id = ?1")?;
            let mut insert = transaction.prepare_cached(
                "INSERT OR IGNORE INTO photo_keywords (photo_id, keyword_id) VALUES (?1, ?2)",
            )?;
            let mut delete = transaction.prepare_cached(
                "DELETE FROM photo_keywords WHERE photo_id = ?1 AND keyword_id = ?2",
            )?;
            for photo in photos {
                if !exists.exists([photo.as_str()])? {
                    return Err(CatalogError::UnknownPhoto(photo.clone()));
                }
                for id in &add_ids {
                    if insert.execute(params![photo.as_str(), id])? > 0 {
                        added.push((photo.clone(), KeywordId(*id)));
                    }
                }
                for id in remove {
                    if add_ids.contains(&id.0) {
                        continue;
                    }
                    if delete.execute(params![photo.as_str(), id.0])? > 0 {
                        removed.push((photo.clone(), *id));
                    }
                }
            }
        }
        let origins = set_origins(
            &transaction,
            added.iter().chain(&removed).map(|(photo, _)| photo),
            KeywordsOrigin::Catalog,
        )?;
        let after = read_state(&transaction, &created, false)?;
        let change = KeywordChange {
            scope: created,
            after,
            added,
            removed,
            origins,
            ..KeywordChange::default()
        };
        mark_edited(&transaction, &change.photos())?;
        transaction.commit()?;
        Ok((change, add_ids.into_iter().map(KeywordId).collect()))
    }

    /// Renames, moves or edits one keyword. A keyword cannot move into
    /// itself or below itself, and siblings keep distinct names.
    pub fn edit_keyword(
        &mut self,
        id: KeywordId,
        edit: &KeywordEdit,
    ) -> Result<KeywordChange, CatalogError> {
        let transaction = self.connection.transaction()?;
        let before = read_state(&transaction, &[id.0], false)?;
        let mut row = require_keyword(&transaction, id)?;
        if let Some(name) = &edit.name {
            row.name = checked_keyword_name(name)?;
            row.name_key = name_key(&row.name);
        }
        if let Some(parent) = edit.parent {
            if let Some(parent) = parent {
                require_keyword(&transaction, parent)?;
                if subtree_ids(&transaction, id)?.contains(&parent.0) {
                    return Err(CatalogError::InvalidKeyword(
                        "a keyword cannot move into itself or below itself",
                    ));
                }
            }
            row.parent_id = parent.map(KeywordId::value);
        }
        if let Some(synonyms) = &edit.synonyms {
            row.synonyms_json = encode_synonyms(&clean_synonyms(&row.name, synonyms));
        } else if edit.name.is_some() {
            let synonyms = decode_synonyms(&row.synonyms_json);
            row.synonyms_json = encode_synonyms(&clean_synonyms(&row.name, &synonyms));
        }
        if let Some(export) = edit.export {
            row.export = export;
        }
        if let Some(export) = edit.export_parents {
            row.export_parents = export;
        }
        if let Some(export) = edit.export_synonyms {
            row.export_synonyms = export;
        }
        let after = TreeState {
            rows: vec![row],
            pairs: None,
        };
        let affected = if before == after {
            Vec::new()
        } else {
            photos_of(&transaction, &subtree_ids(&transaction, id)?)?
        };
        apply_state(&transaction, &[id.0], &after)?;
        let change = KeywordChange {
            scope: vec![id.0],
            before,
            after,
            affected,
            ..KeywordChange::default()
        };
        mark_edited(&transaction, &change.photos())?;
        transaction.commit()?;
        Ok(change)
    }

    /// Moves the photos of `id` to `into` and deletes `id`; its children
    /// move under `into` (a child whose name `into` already has is merged
    /// into that one), and its name and synonyms become synonyms of
    /// `into`.
    pub fn merge_keyword(
        &mut self,
        id: KeywordId,
        into: KeywordId,
    ) -> Result<KeywordChange, CatalogError> {
        let transaction = self.connection.transaction()?;
        require_keyword(&transaction, id)?;
        require_keyword(&transaction, into)?;
        let source = subtree_ids(&transaction, id)?;
        if source.contains(&into.0) {
            return Err(CatalogError::InvalidKeyword(
                "a keyword cannot be merged into itself or a keyword below it",
            ));
        }
        let mut scope = source.clone();
        for target in subtree_ids(&transaction, into)? {
            if !scope.contains(&target) {
                scope.push(target);
            }
        }
        let before = read_state(&transaction, &scope, true)?;
        let photos = photos_of(&transaction, &source)?;
        let affected = photos_of(&transaction, &scope)?;
        merge_into(&transaction, id.0, into.0)?;
        let after = read_state(&transaction, &scope, true)?;
        let origins = set_origins(&transaction, &photos, KeywordsOrigin::Catalog)?;
        let change = KeywordChange {
            scope,
            before,
            after,
            origins,
            affected,
            ..KeywordChange::default()
        };
        mark_edited(&transaction, &change.photos())?;
        transaction.commit()?;
        Ok(change)
    }

    /// Deletes a keyword and every keyword below it, removing them from
    /// their photos.
    pub fn delete_keyword(&mut self, id: KeywordId) -> Result<KeywordChange, CatalogError> {
        let transaction = self.connection.transaction()?;
        require_keyword(&transaction, id)?;
        let scope = subtree_ids(&transaction, id)?;
        let before = read_state(&transaction, &scope, true)?;
        let photos = photos_of(&transaction, &scope)?;
        let after = TreeState {
            rows: Vec::new(),
            pairs: Some(Vec::new()),
        };
        apply_state(&transaction, &scope, &after)?;
        let origins = set_origins(&transaction, &photos, KeywordsOrigin::Catalog)?;
        let change = KeywordChange {
            scope,
            before,
            after,
            origins,
            ..KeywordChange::default()
        };
        mark_edited(&transaction, &change.photos())?;
        transaction.commit()?;
        Ok(change)
    }

    /// Deletes every keyword that neither it nor any keyword below it has
    /// photos.
    pub fn purge_unused_keywords(&mut self) -> Result<KeywordChange, CatalogError> {
        let tree = self.keyword_tree()?;
        let counts = self.keyword_counts(&tree)?;
        let scope: Vec<i64> = tree
            .in_order()
            .into_iter()
            .filter(|id| !counts.contains_key(id))
            .map(KeywordId::value)
            .collect();
        if scope.is_empty() {
            return Ok(KeywordChange::default());
        }
        let transaction = self.connection.transaction()?;
        let before = read_state(&transaction, &scope, false)?;
        let after = TreeState::default();
        apply_state(&transaction, &scope, &after)?;
        transaction.commit()?;
        Ok(KeywordChange {
            scope,
            before,
            after,
            ..KeywordChange::default()
        })
    }

    /// Puts back what `change` changed.
    pub fn undo_keywords(&mut self, change: &KeywordChange) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        delete_pairs(&transaction, &change.added)?;
        apply_state(&transaction, &change.scope, &change.before)?;
        insert_pairs(
            &transaction,
            change
                .removed
                .iter()
                .map(|(photo, id)| (photo.as_str(), id.0)),
        )?;
        write_origins(
            &transaction,
            change
                .origins
                .iter()
                .map(|(photo, before, _)| (photo.clone(), *before)),
        )?;
        mark_edited(&transaction, &change.photos())?;
        transaction.commit()?;
        Ok(())
    }

    /// Makes `change` again after [`Self::undo_keywords`].
    pub fn redo_keywords(&mut self, change: &KeywordChange) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        delete_pairs(&transaction, &change.removed)?;
        apply_state(&transaction, &change.scope, &change.after)?;
        insert_pairs(
            &transaction,
            change
                .added
                .iter()
                .map(|(photo, id)| (photo.as_str(), id.0)),
        )?;
        write_origins(
            &transaction,
            change
                .origins
                .iter()
                .map(|(photo, _, after)| (photo.clone(), *after)),
        )?;
        mark_edited(&transaction, &change.photos())?;
        transaction.commit()?;
        Ok(())
    }

    /// The photos' current keyword rows: for rows the UI holds after a
    /// change.
    pub fn photo_keywords(
        &self,
        photos: &[PhotoId],
    ) -> Result<Vec<(PhotoId, KeywordsOrigin, Vec<KeywordId>)>, CatalogError> {
        let mut origin = self
            .connection
            .prepare_cached("SELECT keywords_origin FROM photos WHERE id = ?1")?;
        let mut assigned = self
            .connection
            .prepare_cached("SELECT keyword_id FROM photo_keywords WHERE photo_id = ?1")?;
        let mut out = Vec::with_capacity(photos.len());
        for photo in photos {
            let Some(found) = origin
                .query_row([photo.as_str()], |row| row.get::<_, String>(0))
                .optional()?
            else {
                continue;
            };
            let ids = assigned
                .query_map([photo.as_str()], |row| row.get(0).map(KeywordId))?
                .collect::<Result<Vec<_>, _>>()?;
            out.push((photo.clone(), KeywordsOrigin::from_sql(&found)?, ids));
        }
        Ok(out)
    }
}

/// Merges `source` into `target` (see [`Library::merge_keyword`]).
fn merge_into(connection: &Connection, source: i64, target: i64) -> Result<(), CatalogError> {
    let children: Vec<(i64, String)> = connection
        .prepare_cached("SELECT id, name_key FROM keywords WHERE parent_id = ?1")?
        .query_map([source], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (child, key) in children {
        let same: Option<i64> = connection
            .prepare_cached("SELECT id FROM keywords WHERE parent_id = ?1 AND name_key = ?2")?
            .query_row(params![target, key], |row| row.get(0))
            .optional()?;
        match same {
            Some(same) => merge_into(connection, child, same)?,
            None => {
                connection
                    .prepare_cached("UPDATE keywords SET parent_id = ?2 WHERE id = ?1")?
                    .execute(params![child, target])?;
            }
        }
    }
    connection
        .prepare_cached(
            "INSERT OR IGNORE INTO photo_keywords (photo_id, keyword_id)
             SELECT photo_id, ?2 FROM photo_keywords WHERE keyword_id = ?1",
        )?
        .execute(params![source, target])?;
    let source_row = require_keyword(connection, KeywordId(source))?;
    let mut target_row = require_keyword(connection, KeywordId(target))?;
    let mut synonyms = decode_synonyms(&target_row.synonyms_json);
    synonyms.push(source_row.name.clone());
    synonyms.extend(decode_synonyms(&source_row.synonyms_json));
    target_row.synonyms_json = encode_synonyms(&clean_synonyms(&target_row.name, &synonyms));
    connection
        .prepare_cached("UPDATE keywords SET synonyms_json = ?2 WHERE id = ?1")?
        .execute(params![target, target_row.synonyms_json])?;
    connection
        .prepare_cached("DELETE FROM keywords WHERE id = ?1")?
        .execute([source])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyword(id: i64, parent: Option<i64>, name: &str) -> Keyword {
        Keyword {
            id: KeywordId(id),
            uuid: format!("u{id}"),
            parent: parent.map(KeywordId),
            name: name.to_owned(),
            synonyms: Vec::new(),
            export: true,
            export_parents: true,
            export_synonyms: true,
        }
    }

    fn sample() -> KeywordTree {
        KeywordTree::new(vec![
            keyword(1, None, "Places"),
            keyword(2, Some(1), "Denmark"),
            keyword(3, Some(2), "Copenhagen"),
            keyword(4, Some(2), "Ærø"),
            keyword(5, Some(1), "Georgia"),
            keyword(6, None, "People"),
            keyword(7, Some(6), "Georgia"),
            keyword(8, Some(2), "Aarhus"),
        ])
    }

    #[test]
    fn paths_parse_with_every_separator() {
        assert_eq!(
            parse_keyword_path(" Places > Denmark>Copenhagen ").unwrap(),
            ["Places", "Denmark", "Copenhagen"]
        );
        assert_eq!(
            parse_keyword_path("Places|Denmark").unwrap(),
            ["Places", "Denmark"]
        );
        assert_eq!(
            parse_keyword_path("Places › Denmark").unwrap(),
            ["Places", "Denmark"]
        );
        assert!(parse_keyword_path("Places >> Denmark").is_err());
        assert!(parse_keyword_path("  ").is_err());
        assert!(checked_keyword_name("a;b").is_err());
    }

    #[test]
    fn the_tree_orders_and_finds_keywords() {
        let tree = sample();
        let order: Vec<&str> = tree
            .in_order()
            .into_iter()
            .map(|id| tree.name(id))
            .collect();
        // Danish order: Aarhus first, Ærø after Z.
        assert_eq!(
            order,
            [
                "People",
                "Georgia",
                "Places",
                "Denmark",
                "Aarhus",
                "Copenhagen",
                "Ærø",
                "Georgia"
            ]
        );
        assert_eq!(
            tree.shown_path(KeywordId(3)),
            "Places › Denmark › Copenhagen"
        );
        assert_eq!(
            tree.find_path(&["places", "DENMARK", "ærø"]),
            Some(KeywordId(4))
        );
        assert_eq!(tree.subtree(KeywordId(2)).len(), 4);
        assert!(tree.is_within(KeywordId(3), KeywordId(1)));
        assert!(!tree.is_within(KeywordId(7), KeywordId(1)));
        assert_eq!(
            tree.resolve("copenhagen").unwrap(),
            KeywordTarget::Existing(KeywordId(3))
        );
        assert_eq!(
            tree.resolve("Places > Norway").unwrap(),
            KeywordTarget::Path(vec!["Places".into(), "Norway".into()])
        );
        assert_eq!(
            tree.resolve("Lisbon").unwrap(),
            KeywordTarget::Path(vec!["Lisbon".into()])
        );
        let ambiguous = tree.resolve("georgia").unwrap_err();
        assert_eq!(
            ambiguous,
            KeywordLookupError::Ambiguous {
                name: "georgia".into(),
                paths: vec!["People > Georgia".into(), "Places > Georgia".into()],
            }
        );
    }
}
