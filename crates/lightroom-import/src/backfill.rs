//! Library ▸ Apply Lightroom Collections and Keywords (#228 step 4): the
//! keyword tree and the collections for photos imported before them, from
//! what their links stored.
//!
//! The first imports flattened each Lightroom keyword to its own name and
//! stored, per photo, its keyword paths joined with `|` and its collection
//! paths joined with `/`. [`Backfill::plan`] groups those links by
//! Lightroom catalog. When the `.lrcat` is still at its recorded path it is
//! read, read-only and `immutable` as by the import, only to tell a name
//! containing `/` or `|` from nesting and to know each item's id; otherwise
//! the stored strings are split, and the collection paths that were split
//! are listed. [`Backfill::run`] places the paths as an import does
//! (merged by path, Lightroom's Quick Collection as "Quick Collection
//! (Lightroom)") and, per photo, swaps each flat keyword named like a
//! stored path's last name for the keyword at that path, without adding
//! back a keyword the photo no longer has; it joins the photo's
//! collections and rewrites its link in the exact form, so a second run
//! finds nothing to do. With `apply` false it only counts (the dry run).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use catalog_sqlite::{
    AssignedKeyword, BackfillCatalog, BackfillPhoto, CatalogError, KeywordFlags, KeywordRef,
    Library, LightroomTree, LinkedPath, PhotoId, TreeChange, TreeCollection, TreeCounts,
    TreeKeyword, name_key,
};

use crate::catalog::{Catalog, CollectionKind};
use crate::plan::{QUICK_COLLECTION, keyword_name};

/// The name the first imports stored for Lightroom's Quick Collection.
const STORED_QUICK: &str = "Quick Collection";

/// One Lightroom catalog's links to backfill.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackfillSource {
    pub catalog_path: PathBuf,
    pub photos: u64,
    /// Whether the `.lrcat` was read to tell names from nesting.
    pub read: bool,
    /// Why it could not be read, when it is there.
    pub problem: Option<String>,
    /// Stored paths placed by their names alone, joined with ` › `: the
    /// first [`Self::LISTED`] in order. Without the catalog, collection paths split
    /// at `/` (a name may contain it); with it, paths it has more than once
    /// or no longer has.
    pub split: Vec<String>,
    /// How many different paths, each counted once.
    pub split_total: u64,
}

impl BackfillSource {
    pub const LISTED: usize = 20;
}

/// The backfill's dry run, or what it did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackfillReport {
    pub sources: Vec<BackfillSource>,
    /// Linked photos with links in the first form.
    pub photos: u64,
    pub counts: TreeCounts,
    /// Photos whose keywords or collections change.
    pub photos_changed: u64,
    /// Stored keyword paths not applied because the photo no longer has
    /// the keyword (it was removed on purpose).
    pub not_readded: u64,
}

/// [`Backfill::run`]'s result.
#[derive(Clone, Debug)]
pub struct BackfillRun {
    pub report: BackfillReport,
    /// What it did, for undo; rolled back in a dry run.
    pub change: TreeChange,
}

/// A photo's stored keyword paths as placed: tree index, path key.
type StoredPaths = Vec<(usize, Vec<String>)>;

/// The links to backfill, resolved into trees.
#[derive(Clone, Debug, Default)]
pub struct Backfill {
    pub sources: Vec<BackfillSource>,
    catalogs: Vec<BackfillCatalog>,
    /// Per catalog, per photo: its stored keyword paths as placed (tree
    /// index, path key).
    stored: Vec<Vec<StoredPaths>>,
}

impl Backfill {
    /// Reads the links still in the first form. Reads `library` and, when
    /// present, each `.lrcat` (read-only, `immutable`); writes nothing.
    pub fn plan(library: &Library) -> Result<Self, CatalogError> {
        Self::plan_observed(
            library,
            &crate::ReadObserver::new(&std::sync::atomic::AtomicBool::new(false), &|_| {}),
        )
    }

    pub fn plan_observed(
        library: &Library,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<Self, CatalogError> {
        progress
            .start("Reading the links to Lightroom", None)
            .map_err(crate::progress::read_cancelled)?;
        let links = library.legacy_lightroom_links_checked(|| {
            progress
                .advance(None)
                .map_err(crate::progress::read_cancelled)
        })?;
        let mut groups: Vec<(PathBuf, Vec<(PhotoId, catalog_sqlite::LightroomLink)>)> = Vec::new();
        for (photo, link) in links {
            progress.check_catalog()?;
            match groups.last_mut() {
                Some((path, group)) if *path == link.catalog_path => group.push((photo, link)),
                _ => groups.push((link.catalog_path.clone(), vec![(photo, link)])),
            }
        }
        let mut backfill = Self::default();
        for (catalog_path, links) in groups {
            progress.check_catalog()?;
            let mut source = BackfillSource {
                catalog_path: catalog_path.clone(),
                photos: links.len() as u64,
                ..BackfillSource::default()
            };
            let lightroom = if catalog_path.is_file() {
                match Catalog::read_trees_observed(&catalog_path, progress) {
                    Ok(catalog) => {
                        source.read = true;
                        Some(catalog)
                    }
                    Err(crate::ReadError::Cancelled) => {
                        return Err(crate::progress::read_cancelled(crate::ReadError::Cancelled));
                    }
                    Err(error) => {
                        source.problem = Some(error.to_string());
                        None
                    }
                }
            } else {
                None
            };
            let mut builder = Builder::new(lightroom.as_ref());
            let mut photos = Vec::with_capacity(links.len());
            let mut stored = Vec::with_capacity(links.len());
            progress
                .start("Reading linked photos", Some(links.len() as u64))
                .map_err(crate::progress::read_cancelled)?;
            for (photo, link) in links {
                progress
                    .advance(Some(&catalog_path.to_string_lossy()))
                    .map_err(crate::progress::read_cancelled)?;
                let mut keywords = Vec::new();
                let mut keywords_stored = Vec::new();
                for linked in &link.image.keywords {
                    let (index, exact) = builder.keyword(linked, &mut source);
                    let key = builder.keyword_key(index);
                    if !keywords.iter().any(|(_, known)| *known == key) {
                        keywords.push((index, key));
                    }
                    keywords_stored.push(exact);
                }
                let mut collections = Vec::new();
                let mut collections_stored = Vec::new();
                for linked in &link.image.collections {
                    let (index, exact) = builder.collection(linked, &mut source);
                    if let Some(index) = index
                        && !collections.contains(&index)
                    {
                        collections.push(index);
                    }
                    collections_stored.push(exact);
                }
                photos.push(BackfillPhoto {
                    photo,
                    collections,
                    keywords_stored,
                    collections_stored,
                });
                stored.push(keywords);
            }
            backfill.catalogs.push(BackfillCatalog {
                catalog_path,
                tree: builder.tree,
                photos,
            });
            source.split.sort();
            source.split.truncate(BackfillSource::LISTED);
            backfill.stored.push(stored);
            backfill.sources.push(source);
        }
        Ok(backfill)
    }

    /// Whether there is anything to backfill.
    pub fn is_empty(&self) -> bool {
        self.catalogs.is_empty()
    }

    /// Applies it in one catalog transaction, or with `apply` false only
    /// counts what it would do.
    pub fn run(&self, library: &mut Library, apply: bool) -> Result<BackfillRun, CatalogError> {
        self.run_observed(
            library,
            apply,
            &crate::ReadObserver::new(&std::sync::atomic::AtomicBool::new(false), &|_| {}),
        )
    }

    pub fn run_observed(
        &self,
        library: &mut Library,
        apply: bool,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<BackfillRun, CatalogError> {
        progress
            .start(
                "Checking the linked photos in this Library",
                Some(
                    self.catalogs
                        .iter()
                        .map(|catalog| catalog.photos.len() as u64)
                        .sum(),
                ),
            )
            .map_err(crate::progress::read_cancelled)?;
        let mut not_readded = 0;
        let change = library.backfill_lightroom_checked(
            &self.catalogs,
            apply,
            |catalog, photo, assigned| {
                progress
                    .advance(None)
                    .map_err(crate::progress::read_cancelled)?;
                let (keywords, missing) = backfill_keywords(assigned, &self.stored[catalog][photo]);
                not_readded += missing;
                Ok(keywords)
            },
        )?;
        Ok(BackfillRun {
            report: BackfillReport {
                sources: self.sources.clone(),
                photos: self.sources.iter().map(|source| source.photos).sum(),
                counts: change.counts(),
                photos_changed: change.photos().len() as u64,
                not_readded,
            },
            change,
        })
    }
}

/// A photo's keywords after the backfill, given those it has and its
/// stored paths (tree index, path key), and how many stored paths were
/// not applied because the photo no longer has the keyword. `None` when
/// they stay as they are.
///
/// A stored path the photo has at the top level by its last name is
/// swapped for the keyword at the path; then the photo's top-level
/// keywords named like a level above one of its paths, and its keywords
/// at a path above one, are taken off, unless a stored path is that
/// keyword itself.
pub fn backfill_keywords(
    assigned: &[AssignedKeyword],
    stored: &[(usize, Vec<String>)],
) -> (Option<Vec<KeywordRef>>, u64) {
    let keys: Vec<Vec<String>> = assigned
        .iter()
        .map(|keyword| keyword.path.iter().map(|name| name_key(name)).collect())
        .collect();
    let mut removed = vec![false; assigned.len()];
    let mut added = Vec::new();
    let mut has: Vec<&Vec<String>> = Vec::new();
    let mut missing = 0;
    for (index, path) in stored {
        if keys.iter().any(|key| key == path) {
            has.push(path);
            continue;
        }
        let flat = keys
            .iter()
            .position(|key| key.len() == 1 && path.last() == key.first());
        match flat {
            Some(position) => {
                removed[position] = true;
                added.push(KeywordRef::Tree(*index));
                has.push(path);
            }
            None => missing += 1,
        }
    }
    let listed: HashSet<&Vec<String>> = stored.iter().map(|(_, path)| path).collect();
    for (position, key) in keys.iter().enumerate() {
        if removed[position] || listed.contains(key) {
            continue;
        }
        let above = has.iter().any(|path| {
            (key.len() < path.len() && path.starts_with(key))
                || (key.len() == 1 && path[..path.len() - 1].contains(&key[0]))
        });
        removed[position] |= above;
    }
    if added.is_empty() && !removed.contains(&true) {
        return (None, missing);
    }
    let mut keywords: Vec<KeywordRef> = assigned
        .iter()
        .zip(&removed)
        .filter(|(_, removed)| !**removed)
        .map(|(keyword, _)| KeywordRef::Existing(keyword.id))
        .collect();
    keywords.extend(added);
    (Some(keywords), missing)
}

/// Builds one catalog's tree from stored paths, each node once.
struct Builder<'a> {
    lightroom: Option<&'a Catalog>,
    /// Joined as the first imports stored them → indices into the
    /// catalog's keywords, and into its sets and collections.
    keyword_paths: HashMap<String, Vec<usize>>,
    collection_paths: HashMap<String, Vec<usize>>,
    tree: LightroomTree,
    keywords: HashMap<(Option<usize>, String), usize>,
    collections: HashMap<(Option<usize>, String, bool), usize>,
    /// The paths noted, a keyword's marked `true`: each counts once.
    noted: HashSet<(bool, Vec<String>)>,
}

impl<'a> Builder<'a> {
    fn new(lightroom: Option<&'a Catalog>) -> Self {
        let mut keyword_paths: HashMap<String, Vec<usize>> = HashMap::new();
        let mut collection_paths: HashMap<String, Vec<usize>> = HashMap::new();
        if let Some(catalog) = lightroom {
            for index in 0..catalog.keywords.len() {
                keyword_paths
                    .entry(catalog.keyword_path(index).join("|"))
                    .or_default()
                    .push(index);
            }
            for (index, collection) in catalog.sets_and_collections.iter().enumerate() {
                if collection.kind.holds_photos() {
                    collection_paths
                        .entry(catalog.collection_path(index).join("/"))
                        .or_default()
                        .push(index);
                }
            }
        }
        Self {
            lightroom,
            keyword_paths,
            collection_paths,
            tree: LightroomTree::default(),
            keywords: HashMap::new(),
            collections: HashMap::new(),
            noted: HashSet::new(),
        }
    }

    /// The tree index of a stored keyword path, and the path in the exact
    /// form.
    fn keyword(&mut self, linked: &LinkedPath, source: &mut BackfillSource) -> (usize, LinkedPath) {
        let joined = linked.path.join("|");
        let found = self.keyword_paths.get(&joined).cloned().unwrap_or_default();
        if let (Some(catalog), Some(&first)) = (self.lightroom, found.first()) {
            if found.len() > 1 {
                self.note(source, true, &linked.path);
            }
            let mut chain = vec![first];
            while let Some(parent) = chain
                .last()
                .and_then(|index| catalog.keywords[*index].parent)
            {
                chain.push(parent);
            }
            let mut parent = None;
            for index in chain.into_iter().rev() {
                let keyword = &catalog.keywords[index];
                parent = Some(self.keyword_node(TreeKeyword {
                    parent,
                    name: keyword_name(&keyword.name),
                    item: keyword.id.to_string(),
                    synonyms: keyword.synonyms.clone(),
                    flags: keyword.flags.map(|flags| KeywordFlags {
                        export: flags.export,
                        export_parents: flags.parents,
                        export_synonyms: flags.synonyms,
                    }),
                }));
            }
            let exact = LinkedPath::new(
                catalog.keyword_path(first),
                Some(catalog.keywords[first].id),
            );
            return (parent.expect("a keyword path has a level"), exact);
        }
        if self.lightroom.is_some() {
            // Not in the catalog: renamed or deleted there since.
            self.note(source, true, &linked.path);
        }
        let levels = if linked.path.is_empty() {
            vec![String::new()]
        } else {
            linked.path.clone()
        };
        let mut parent = None;
        for level in 0..levels.len() {
            parent = Some(self.keyword_node(TreeKeyword {
                parent,
                name: keyword_name(&levels[level]),
                item: levels[..=level].join("|"),
                synonyms: Vec::new(),
                flags: None,
            }));
        }
        (
            parent.expect("a keyword path has a level"),
            LinkedPath::new(linked.path.clone(), None),
        )
    }

    fn keyword_node(&mut self, keyword: TreeKeyword) -> usize {
        let key = (keyword.parent, name_key(&keyword.name));
        if let Some(index) = self.keywords.get(&key) {
            return *index;
        }
        let index = self.tree.keywords.len();
        self.tree.keywords.push(keyword);
        self.keywords.insert(key, index);
        index
    }

    /// A placed keyword's path key.
    fn keyword_key(&self, index: usize) -> Vec<String> {
        let mut key = Vec::new();
        let mut next = Some(index);
        while let Some(index) = next {
            let keyword = &self.tree.keywords[index];
            key.push(name_key(&keyword.name));
            next = keyword.parent;
        }
        key.reverse();
        key
    }

    /// The tree index of a stored collection path (`None` for one that
    /// holds no photos), and the path in the exact form.
    fn collection(
        &mut self,
        linked: &LinkedPath,
        source: &mut BackfillSource,
    ) -> (Option<usize>, LinkedPath) {
        let joined = linked.path.join("/");
        let found = self
            .collection_paths
            .get(&joined)
            .cloned()
            .unwrap_or_default();
        if let (Some(catalog), Some(&first)) = (self.lightroom, found.first()) {
            if found.len() > 1 {
                self.note(source, false, &linked.path);
            }
            let mut chain = vec![first];
            while let Some(parent) = chain
                .last()
                .and_then(|index| catalog.sets_and_collections[*index].parent)
            {
                chain.push(parent);
            }
            let mut parent = None;
            for index in chain.into_iter().rev() {
                let collection = &catalog.sets_and_collections[index];
                let (name, set) = match collection.kind {
                    CollectionKind::Quick => (QUICK_COLLECTION.to_owned(), false),
                    CollectionKind::Smart => {
                        return (None, LinkedPath::new(linked.path.clone(), None));
                    }
                    kind => (collection.name.clone(), kind == CollectionKind::Set),
                };
                parent = Some(self.collection_node(TreeCollection {
                    parent: if collection.kind == CollectionKind::Quick {
                        None
                    } else {
                        parent
                    },
                    name,
                    item: collection.id.to_string(),
                    set,
                    rules: None,
                }));
            }
            let exact = LinkedPath::new(
                catalog.collection_path(first),
                Some(catalog.sets_and_collections[first].id),
            );
            return (parent, exact);
        }
        if linked.path.len() > 1 || self.lightroom.is_some() {
            self.note(source, false, &linked.path);
        }
        if linked.path.len() == 1 && linked.path[0] == STORED_QUICK {
            let index = self.collection_node(TreeCollection {
                parent: None,
                name: QUICK_COLLECTION.to_owned(),
                item: STORED_QUICK.to_owned(),
                set: false,
                rules: None,
            });
            return (Some(index), LinkedPath::new(linked.path.clone(), None));
        }
        let mut parent = None;
        let levels = linked.path.len();
        for (level, name) in linked.path.iter().enumerate() {
            let name = match name.trim() {
                "" => "Untitled".to_owned(),
                name => name.to_owned(),
            };
            parent = Some(self.collection_node(TreeCollection {
                parent,
                name,
                item: linked.path[..=level].join("/"),
                set: level + 1 < levels,
                rules: None,
            }));
        }
        (parent, LinkedPath::new(linked.path.clone(), None))
    }

    /// Lists a path that was split, or found more than once, or not found.
    fn note(&mut self, source: &mut BackfillSource, keyword: bool, path: &[String]) {
        if !self.noted.insert((keyword, path.to_vec())) {
            return;
        }
        source.split_total += 1;
        source.split.push(path.join(" \u{203a} "));
    }

    fn collection_node(&mut self, collection: TreeCollection) -> usize {
        let key = (
            collection.parent,
            name_key(&collection.name),
            collection.set,
        );
        if let Some(index) = self.collections.get(&key) {
            return *index;
        }
        let index = self.tree.collections.len();
        self.tree.collections.push(collection);
        self.collections.insert(key, index);
        index
    }
}

#[cfg(test)]
mod tests {
    use catalog_sqlite::KeywordId;

    use super::*;

    fn assigned(id: i64, path: &[&str]) -> AssignedKeyword {
        AssignedKeyword {
            id: KeywordId::from_catalog(id),
            path: path.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    fn key(path: &[&str]) -> Vec<String> {
        path.iter().map(|name| name_key(name)).collect()
    }

    #[test]
    fn flat_places_become_one_path() {
        let ours = [
            assigned(1, &["Places"]),
            assigned(2, &["USA"]),
            assigned(3, &["New York"]),
            assigned(4, &["Holiday"]),
        ];
        let (keywords, missing) =
            backfill_keywords(&ours, &[(2, key(&["Places", "USA", "New York"]))]);
        assert_eq!(missing, 0);
        assert_eq!(
            keywords,
            Some(vec![
                KeywordRef::Existing(KeywordId::from_catalog(4)),
                KeywordRef::Tree(2)
            ])
        );
    }

    #[test]
    fn a_removed_keyword_is_not_added_back_and_listed_ancestors_stay() {
        let ours = [assigned(1, &["Places"]), assigned(2, &["Holiday"])];
        let stored = [
            (0, key(&["Places"])),
            (2, key(&["Places", "USA", "New York"])),
        ];
        assert_eq!(backfill_keywords(&ours, &stored), (None, 1));
    }

    #[test]
    fn keywords_already_at_their_paths_change_nothing() {
        let ours = [assigned(7, &["Places", "USA", "New York"])];
        let stored = [(2, key(&["places", "usa", "new york"]))];
        assert_eq!(backfill_keywords(&ours, &stored), (None, 0));
    }
}
