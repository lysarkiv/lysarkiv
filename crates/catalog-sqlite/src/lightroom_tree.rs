//! A Lightroom catalog's keywords and collections in this catalog (#228,
//! step 4): placing them in the keyword tree and the collection tree,
//! assigning keywords and adding members, the backfill from stored links,
//! and undoing and redoing either as one step.
//!
//! What Lightroom's catalog says is the `lightroom-import` crate's
//! business; it hands over a [`LightroomTree`] (parents before children)
//! and per photo the keywords to assign and the collections to join. Here
//! each tree item is found or created:
//!
//! - first through `lightroom_items` (the item of this Lightroom catalog
//!   placed before, wherever it was moved or however renamed since);
//! - then by path, case-insensitively: a keyword or set or collection with
//!   the same name under the same parent is reused (merged by path);
//! - a set or collection whose name is taken by a sibling of the other
//!   kind is created as "Name (Lightroom)".
//!
//! Every write is recorded in a [`TreeChange`], so undo can take back what
//! it added and delete what it created, unless it has been used since.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};

use crate::collections::name_key;
use crate::keywords::{
    StoredKeyword, clean_synonyms, decode_synonyms, encode_synonyms, insert_pairs, nfc,
    stored_keyword, write_keyword_row,
};
use crate::lightroom::CopyChanges;
use crate::versions::current_version;
use crate::{
    CatalogError, KeywordId, KeywordsOrigin, PhotoId, VersionId, checked_keyword_name, unix_time_ms,
};

/// Lightroom's export flags of a keyword.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeywordFlags {
    pub export: bool,
    pub export_parents: bool,
    pub export_synonyms: bool,
}

/// One keyword to place, with its parent (an earlier index) or at the top.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeKeyword {
    pub parent: Option<usize>,
    /// A valid keyword name (see [`checked_keyword_name`]).
    pub name: String,
    /// What identifies it in its Lightroom catalog (`lightroom_items`):
    /// its `id_local`, or its path when that is not known.
    pub item: String,
    pub synonyms: Vec<String>,
    /// Set on keywords this catalog creates, or found again through
    /// `lightroom_items`; a keyword of this catalog's own found by path
    /// keeps its flags.
    pub flags: Option<KeywordFlags>,
}

/// One set, collection or smart collection to place.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TreeCollection {
    pub parent: Option<usize>,
    pub name: String,
    pub item: String,
    pub set: bool,
    /// A smart collection's rules ([`crate::CollectionRules`] as JSON); it
    /// is created with them, and one found by path or link is kept as it is.
    pub rules: Option<String>,
}

/// What a Lightroom catalog brings: keywords and collections, parents
/// before children.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LightroomTree {
    pub keywords: Vec<TreeKeyword>,
    pub collections: Vec<TreeCollection>,
}

/// A keyword a photo is to have: one of the tree's, or one it has.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum KeywordRef {
    Tree(usize),
    Existing(KeywordId),
}

/// A keyword assigned to a photo, with its path from the top.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssignedKeyword {
    pub id: KeywordId,
    pub path: Vec<String>,
}

/// How the tree was placed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TreeCounts {
    pub keywords_created: u64,
    pub keywords_reused: u64,
    pub collections_created: u64,
    pub sets_created: u64,
    pub smart_created: u64,
    pub collections_reused: u64,
    /// Sets or collections named "… (Lightroom)", their name being taken
    /// by a sibling of the other kind.
    pub collections_renamed: u64,
    pub memberships_added: u64,
    /// Photos whose assigned keywords changed.
    pub photos_keywords_changed: u64,
    /// Top-level keywords left without photos by the change, deleted.
    pub keywords_deleted: u64,
}

/// A created set or collection's row, for redo.
#[derive(Clone, Debug, Eq, PartialEq)]
struct CreatedCollection {
    id: i64,
    uuid: String,
    parent_id: Option<i64>,
    kind: &'static str,
    name: String,
    name_key: String,
    rules_json: Option<String>,
    created_unix_ms: i64,
}

/// A `lightroom_items` row before and after: `(catalog, kind, key)` and
/// the local id.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ItemChange {
    catalog_path: String,
    kind: &'static str,
    key: String,
    before: Option<i64>,
    after: i64,
}

/// A link's stored paths before and after (the backfill rewrites them).
#[derive(Clone, Debug, Eq, PartialEq)]
struct LinkChange {
    photo: PhotoId,
    catalog_path: String,
    before: (String, String),
    after: (String, String),
}

/// Everything one import or backfill did to keywords and collections.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeChange {
    created_keywords: Vec<StoredKeyword>,
    /// Reused keywords whose synonyms or flags changed.
    modified_keywords: Vec<(StoredKeyword, StoredKeyword)>,
    /// Top-level keywords deleted when the change left them unused.
    deleted_keywords: Vec<StoredKeyword>,
    created_collections: Vec<CreatedCollection>,
    items: Vec<ItemChange>,
    pairs_added: Vec<(PhotoId, i64)>,
    pairs_removed: Vec<(PhotoId, i64)>,
    origins: Vec<(PhotoId, KeywordsOrigin, KeywordsOrigin)>,
    memberships_added: Vec<(i64, PhotoId, VersionId, i64)>,
    pub(crate) copies: CopyChanges,
    links: Vec<LinkChange>,
    counts: TreeCounts,
}

/// What undoing a [`TreeChange`] kept: created sets, collections and
/// keywords used since (photos added or assigned by hand, or children).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TreeUndone {
    pub kept_collections: u64,
    pub kept_keywords: u64,
}

impl TreeChange {
    pub fn is_empty(&self) -> bool {
        self.created_keywords.is_empty()
            && self.modified_keywords.is_empty()
            && self.deleted_keywords.is_empty()
            && self.created_collections.is_empty()
            && self.items.is_empty()
            && self.pairs_added.is_empty()
            && self.pairs_removed.is_empty()
            && self.origins.is_empty()
            && self.memberships_added.is_empty()
            && self.copies.is_empty()
            && self.links.is_empty()
    }

    pub fn counts(&self) -> TreeCounts {
        self.counts
    }

    /// Whether keywords were created, changed or deleted.
    pub fn keywords_changed(&self) -> bool {
        !self.created_keywords.is_empty()
            || !self.modified_keywords.is_empty()
            || !self.deleted_keywords.is_empty()
    }

    /// Whether sets or collections were created or photos added.
    pub fn collections_changed(&self) -> bool {
        !self.created_collections.is_empty() || !self.memberships_added.is_empty()
    }

    /// The photos whose keywords changed.
    pub fn keyword_photos(&self) -> Vec<PhotoId> {
        let mut photos: Vec<PhotoId> = self
            .pairs_added
            .iter()
            .chain(&self.pairs_removed)
            .map(|(photo, _)| photo.clone())
            .chain(self.origins.iter().map(|(photo, _, _)| photo.clone()))
            .collect();
        photos.sort();
        photos.dedup();
        photos
    }

    /// Every photo it changed: keywords or memberships.
    pub fn photos(&self) -> Vec<PhotoId> {
        let mut photos = self.keyword_photos();
        photos.extend(
            self.memberships_added
                .iter()
                .map(|(_, photo, _, _)| photo.clone()),
        );
        photos.extend(self.copies.photos().cloned());
        photos.sort();
        photos.dedup();
        photos
    }
}

/// The catalog ids of a placed tree, by index.
#[derive(Clone, Debug, Default)]
pub(crate) struct PlacedTree {
    pub(crate) keywords: Vec<i64>,
    pub(crate) collections: Vec<i64>,
    /// Lower-cased names of the tree's keywords: a top-level keyword of one
    /// of these names that a change leaves unused was a flat copy.
    names: HashSet<String>,
}

/// Places `tree` in the catalog for Lightroom catalog `catalog_path`.
pub(crate) fn place_tree(
    connection: &Connection,
    catalog_path: &str,
    tree: &LightroomTree,
    change: &mut TreeChange,
) -> Result<PlacedTree, CatalogError> {
    let now = unix_time_ms();
    let mut placed = PlacedTree::default();
    for keyword in &tree.keywords {
        let parent = parent_id(keyword.parent, &placed.keywords, "keyword parent")?;
        let id = place_keyword(connection, catalog_path, parent, keyword, change, now)?;
        placed.keywords.push(id);
        placed.names.insert(name_key(&keyword.name));
    }
    for collection in &tree.collections {
        let parent = parent_id(collection.parent, &placed.collections, "collection parent")?;
        let id = place_collection(connection, catalog_path, parent, collection, change, now)?;
        placed.collections.push(id);
    }
    Ok(placed)
}

fn parent_id(
    parent: Option<usize>,
    placed: &[i64],
    what: &'static str,
) -> Result<Option<i64>, CatalogError> {
    parent
        .map(|index| {
            placed
                .get(index)
                .copied()
                .ok_or(CatalogError::InvalidValue(what))
        })
        .transpose()
}

fn item(
    connection: &Connection,
    catalog_path: &str,
    kind: &str,
    key: &str,
) -> Result<Option<i64>, CatalogError> {
    Ok(connection
        .prepare_cached(
            "SELECT local_id FROM lightroom_items
             WHERE catalog_path = ?1 AND kind = ?2 AND lightroom_key = ?3",
        )?
        .query_row(params![catalog_path, kind, key], |row| row.get(0))
        .optional()?)
}

fn record_item(
    connection: &Connection,
    catalog_path: &str,
    kind: &'static str,
    key: &str,
    id: i64,
    change: &mut TreeChange,
) -> Result<(), CatalogError> {
    let before = item(connection, catalog_path, kind, key)?;
    if before == Some(id) {
        return Ok(());
    }
    write_item(connection, catalog_path, kind, key, Some(id))?;
    change.items.push(ItemChange {
        catalog_path: catalog_path.to_owned(),
        kind,
        key: key.to_owned(),
        before,
        after: id,
    });
    Ok(())
}

fn write_item(
    connection: &Connection,
    catalog_path: &str,
    kind: &str,
    key: &str,
    id: Option<i64>,
) -> Result<(), CatalogError> {
    match id {
        Some(id) => connection
            .prepare_cached(
                "INSERT INTO lightroom_items (catalog_path, kind, lightroom_key, local_id)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(catalog_path, kind, lightroom_key)
                     DO UPDATE SET local_id = excluded.local_id",
            )?
            .execute(params![catalog_path, kind, key, id])?,
        None => connection
            .prepare_cached(
                "DELETE FROM lightroom_items
                 WHERE catalog_path = ?1 AND kind = ?2 AND lightroom_key = ?3",
            )?
            .execute(params![catalog_path, kind, key])?,
    };
    Ok(())
}

fn place_keyword(
    connection: &Connection,
    catalog_path: &str,
    parent: Option<i64>,
    keyword: &TreeKeyword,
    change: &mut TreeChange,
    now: i64,
) -> Result<i64, CatalogError> {
    let name = checked_keyword_name(&keyword.name)?;
    let by_item = item(connection, catalog_path, "keyword", &keyword.item)?
        .map(|id| stored_keyword(connection, id))
        .transpose()?
        .flatten();
    let (row, from_lightroom) = match by_item {
        Some(row) => (row, true),
        None => {
            let key = name_key(&name);
            let sibling: Option<i64> = connection
                .prepare_cached(
                    "SELECT id FROM keywords WHERE COALESCE(parent_id, 0) = COALESCE(?1, 0)
                     AND name_key = ?2",
                )?
                .query_row(params![parent, key], |row| row.get(0))
                .optional()?;
            match sibling {
                Some(id) => (
                    stored_keyword(connection, id)?.ok_or(CatalogError::Corrupt("keywords"))?,
                    false,
                ),
                None => {
                    let flags = keyword.flags.unwrap_or(KeywordFlags {
                        export: true,
                        export_parents: true,
                        export_synonyms: true,
                    });
                    connection
                        .prepare_cached(
                            "INSERT INTO keywords (uuid, parent_id, name, name_key, synonyms_json,
                                 export, export_parents, export_synonyms, created_unix_ms)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                        )?
                        .execute(params![
                            uuid::Uuid::new_v4().to_string(),
                            parent,
                            name,
                            key,
                            encode_synonyms(&clean_synonyms(&name, &keyword.synonyms)),
                            flags.export,
                            flags.export_parents,
                            flags.export_synonyms,
                            now
                        ])
                        .map_err(|error| crate::keywords::name_conflict(error, &name))?;
                    let id = connection.last_insert_rowid();
                    let row =
                        stored_keyword(connection, id)?.ok_or(CatalogError::Corrupt("keywords"))?;
                    change.created_keywords.push(row);
                    change.counts.keywords_created += 1;
                    record_item(
                        connection,
                        catalog_path,
                        "keyword",
                        &keyword.item,
                        id,
                        change,
                    )?;
                    return Ok(id);
                }
            }
        }
    };
    change.counts.keywords_reused += 1;
    let mut after = row.clone();
    let mut synonyms = decode_synonyms(&row.synonyms_json);
    synonyms.extend(keyword.synonyms.iter().cloned());
    after.synonyms_json = encode_synonyms(&clean_synonyms(&row.name, &synonyms));
    if let (true, Some(flags)) = (from_lightroom, keyword.flags) {
        after.export = flags.export;
        after.export_parents = flags.export_parents;
        after.export_synonyms = flags.export_synonyms;
    }
    if after != row {
        write_keyword_row(connection, &after)?;
        change.modified_keywords.push((row.clone(), after));
    }
    record_item(
        connection,
        catalog_path,
        "keyword",
        &keyword.item,
        row.id,
        change,
    )?;
    Ok(row.id)
}

fn place_collection(
    connection: &Connection,
    catalog_path: &str,
    parent: Option<i64>,
    collection: &TreeCollection,
    change: &mut TreeChange,
    now: i64,
) -> Result<i64, CatalogError> {
    let kind = if collection.set {
        "set"
    } else if collection.rules.is_some() {
        "smart"
    } else {
        "collection"
    };
    let by_item = item(connection, catalog_path, "collection", &collection.item)?
        .map(|id| {
            connection
                .prepare_cached("SELECT kind FROM collections WHERE id = ?1")?
                .query_row([id], |row| row.get::<_, String>(0))
                .optional()
                .map(|found| found.filter(|found| found == kind).map(|_| id))
        })
        .transpose()?
        .flatten();
    if let Some(id) = by_item {
        change.counts.collections_reused += 1;
        return Ok(id);
    }
    let base = nfc(&collection.name);
    if base.is_empty() {
        return Err(CatalogError::InvalidCollection("a collection needs a name"));
    }
    let mut attempt = 0;
    loop {
        let name = match attempt {
            0 => base.clone(),
            1 => format!("{base} (Lightroom)"),
            n => format!("{base} (Lightroom {n})"),
        };
        let key = name_key(&name);
        let sibling: Option<(i64, String)> = connection
            .prepare_cached(
                "SELECT id, kind FROM collections WHERE COALESCE(parent_id, 0) = COALESCE(?1, 0)
                 AND name_key = ?2",
            )?
            .query_row(params![parent, key], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        match sibling {
            Some((id, found)) if found == kind => {
                change.counts.collections_reused += 1;
                if attempt > 0 {
                    change.counts.collections_renamed += 1;
                }
                record_item(
                    connection,
                    catalog_path,
                    "collection",
                    &collection.item,
                    id,
                    change,
                )?;
                return Ok(id);
            }
            Some(_) => attempt += 1,
            None => {
                let uuid = uuid::Uuid::new_v4().to_string();
                connection
                    .prepare_cached(
                        "INSERT INTO collections
                             (uuid, parent_id, kind, name, name_key, rules_json,
                              created_unix_ms, updated_unix_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                    )?
                    .execute(params![
                        uuid,
                        parent,
                        kind,
                        name,
                        key,
                        collection.rules,
                        now
                    ])?;
                let id = connection.last_insert_rowid();
                change.created_collections.push(CreatedCollection {
                    id,
                    uuid,
                    parent_id: parent,
                    kind,
                    name,
                    name_key: key,
                    rules_json: collection.rules.clone(),
                    created_unix_ms: now,
                });
                if collection.set {
                    change.counts.sets_created += 1;
                } else if collection.rules.is_some() {
                    change.counts.smart_created += 1;
                } else {
                    change.counts.collections_created += 1;
                }
                if attempt > 0 {
                    change.counts.collections_renamed += 1;
                }
                record_item(
                    connection,
                    catalog_path,
                    "collection",
                    &collection.item,
                    id,
                    change,
                )?;
                return Ok(id);
            }
        }
    }
}

/// The keywords assigned to `photo`, with their paths.
pub(crate) fn assigned_keywords(
    connection: &Connection,
    photo: &PhotoId,
) -> Result<Vec<AssignedKeyword>, CatalogError> {
    let ids: Vec<i64> = connection
        .prepare_cached("SELECT keyword_id FROM photo_keywords WHERE photo_id = ?1")?
        .query_map([photo.as_str()], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut path_of = connection.prepare_cached(
        "WITH RECURSIVE up(id, parent_id, name, depth) AS (
             SELECT id, parent_id, name, 0 FROM keywords WHERE id = ?1
             UNION ALL SELECT k.id, k.parent_id, k.name, up.depth + 1
                 FROM keywords k JOIN up ON k.id = up.parent_id WHERE up.depth < 64
         ) SELECT name FROM up ORDER BY depth DESC",
    )?;
    let mut assigned = Vec::with_capacity(ids.len());
    for id in ids {
        let path: Vec<String> = path_of
            .query_map([id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        assigned.push(AssignedKeyword {
            id: KeywordId::from_catalog(id),
            path,
        });
    }
    assigned.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(assigned)
}

/// Makes `photo`'s assigned keywords exactly `keywords`; when they change,
/// they become the catalog's. Returns whether they changed.
pub(crate) fn set_photo_keywords(
    connection: &Connection,
    photo: &PhotoId,
    keywords: &[KeywordRef],
    placed: &PlacedTree,
    change: &mut TreeChange,
) -> Result<bool, CatalogError> {
    let mut wanted: Vec<i64> = Vec::with_capacity(keywords.len());
    for keyword in keywords {
        let id = match keyword {
            KeywordRef::Tree(index) => *placed
                .keywords
                .get(*index)
                .ok_or(CatalogError::InvalidValue("keyword"))?,
            KeywordRef::Existing(id) => id.value(),
        };
        if !wanted.contains(&id) {
            wanted.push(id);
        }
    }
    let current: HashSet<i64> = connection
        .prepare_cached("SELECT keyword_id FROM photo_keywords WHERE photo_id = ?1")?
        .query_map([photo.as_str()], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let wanted_set: HashSet<i64> = wanted.iter().copied().collect();
    if current == wanted_set {
        return Ok(false);
    }
    {
        let mut delete = connection
            .prepare_cached("DELETE FROM photo_keywords WHERE photo_id = ?1 AND keyword_id = ?2")?;
        let mut removed: Vec<i64> = current.difference(&wanted_set).copied().collect();
        removed.sort_unstable();
        for id in removed {
            delete.execute(params![photo.as_str(), id])?;
            change.pairs_removed.push((photo.clone(), id));
        }
    }
    {
        let mut insert = connection
            .prepare_cached("INSERT INTO photo_keywords (photo_id, keyword_id) VALUES (?1, ?2)")?;
        for id in wanted.iter().filter(|id| !current.contains(id)) {
            insert.execute(params![photo.as_str(), id])?;
            change.pairs_added.push((photo.clone(), *id));
        }
    }
    let changed = connection
        .prepare_cached(
            "UPDATE photos SET keywords_origin = 'catalog'
             WHERE id = ?1 AND keywords_origin != 'catalog'",
        )?
        .execute([photo.as_str()])?;
    if changed > 0 {
        change
            .origins
            .push((photo.clone(), KeywordsOrigin::File, KeywordsOrigin::Catalog));
    }
    change.counts.photos_keywords_changed += 1;
    Ok(true)
}

/// Adds `photo` to the placed collections `collections` (sets are
/// skipped).
pub(crate) fn add_memberships(
    connection: &Connection,
    photo: &PhotoId,
    collections: &[usize],
    placed: &PlacedTree,
    change: &mut TreeChange,
) -> Result<(), CatalogError> {
    let version = current_version(connection, photo)?;
    add_master_memberships(connection, photo, &version, collections, placed, change)
}

pub(crate) fn add_master_memberships(
    connection: &Connection,
    photo: &PhotoId,
    version: &VersionId,
    collections: &[usize],
    placed: &PlacedTree,
    change: &mut TreeChange,
) -> Result<(), CatalogError> {
    insert_memberships(
        connection,
        photo,
        version,
        collections,
        placed,
        change,
        true,
    )
}

pub(crate) fn add_version_memberships(
    connection: &Connection,
    photo: &PhotoId,
    version: &VersionId,
    collections: &[usize],
    placed: &PlacedTree,
    change: &mut TreeChange,
) -> Result<(), CatalogError> {
    insert_memberships(
        connection,
        photo,
        version,
        collections,
        placed,
        change,
        false,
    )
}

fn insert_memberships(
    connection: &Connection,
    photo: &PhotoId,
    version: &VersionId,
    collections: &[usize],
    placed: &PlacedTree,
    change: &mut TreeChange,
    dedup_by_photo: bool,
) -> Result<(), CatalogError> {
    let now = unix_time_ms();
    let mut insert = connection.prepare_cached(
        "INSERT OR IGNORE INTO collection_photos (collection_id, version_id, added_unix_ms)
         SELECT c.id, ?2, ?3 FROM collections c
         WHERE c.id = ?1 AND c.kind IN ('collection', 'quick')
           AND (NOT ?4 OR NOT EXISTS (
               SELECT 1 FROM collection_photos m JOIN versions v ON v.id = m.version_id
               WHERE m.collection_id = c.id AND v.photo_id = ?5
                 AND v.id NOT GLOB 'lightroom-copy:*'))",
    )?;
    for index in collections {
        let id = *placed
            .collections
            .get(*index)
            .ok_or(CatalogError::InvalidValue("collection"))?;
        if insert.execute(params![
            id,
            version.as_str(),
            now,
            dedup_by_photo,
            photo.as_str()
        ])? > 0
        {
            change
                .memberships_added
                .push((id, photo.clone(), version.clone(), now));
            change.counts.memberships_added += 1;
        }
    }
    Ok(())
}

/// Deletes the top-level keywords that this change took off photos and
/// that are now unused and childless, when the tree has a keyword of the
/// same name: the flat copies that the tree's paths replaced.
pub(crate) fn delete_flat_copies(
    connection: &Connection,
    placed: &PlacedTree,
    change: &mut TreeChange,
) -> Result<(), CatalogError> {
    let mut candidates: Vec<i64> = change.pairs_removed.iter().map(|(_, id)| *id).collect();
    candidates.sort_unstable();
    candidates.dedup();
    let created: HashSet<i64> = change.created_keywords.iter().map(|row| row.id).collect();
    let mut used = connection.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM photo_keywords WHERE keyword_id = ?1)
             OR EXISTS (SELECT 1 FROM keywords WHERE parent_id = ?1)",
    )?;
    for id in candidates {
        if created.contains(&id) {
            continue;
        }
        let Some(row) = stored_keyword(connection, id)? else {
            continue;
        };
        if row.parent_id.is_some() || !placed.names.contains(&row.name_key) {
            continue;
        }
        if used.query_row([id], |row| row.get::<_, bool>(0))? {
            continue;
        }
        connection
            .prepare_cached("DELETE FROM keywords WHERE id = ?1")?
            .execute([id])?;
        change.deleted_keywords.push(row);
        change.counts.keywords_deleted += 1;
    }
    Ok(())
}

/// Rewrites a link's stored paths, recording the old ones.
pub(crate) fn rewrite_link(
    connection: &Connection,
    photo: &PhotoId,
    catalog_path: &str,
    after: (String, String),
    change: &mut TreeChange,
) -> Result<(), CatalogError> {
    let before: Option<(String, String)> = connection
        .prepare_cached(
            "SELECT keyword_paths_json, collections_json FROM lightroom_links
             WHERE photo_id = ?1 AND catalog_path = ?2",
        )?
        .query_row(params![photo.as_str(), catalog_path], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    let Some(before) = before else {
        return Ok(());
    };
    if before == after {
        return Ok(());
    }
    write_link(connection, photo, catalog_path, &after)?;
    change.links.push(LinkChange {
        photo: photo.clone(),
        catalog_path: catalog_path.to_owned(),
        before,
        after,
    });
    Ok(())
}

fn write_link(
    connection: &Connection,
    photo: &PhotoId,
    catalog_path: &str,
    (keywords, collections): &(String, String),
) -> Result<(), CatalogError> {
    connection
        .prepare_cached(
            "UPDATE lightroom_links SET keyword_paths_json = ?3, collections_json = ?4
             WHERE photo_id = ?1 AND catalog_path = ?2",
        )?
        .execute(params![photo.as_str(), catalog_path, keywords, collections])?;
    Ok(())
}

fn photo_exists(connection: &Connection, photo: &PhotoId) -> Result<bool, CatalogError> {
    Ok(connection
        .prepare_cached("SELECT 1 FROM photos WHERE id = ?1")?
        .exists([photo.as_str()])?)
}

/// Takes back `change`: removes what it added, puts back what it removed,
/// and deletes what it created unless it has been used since.
pub(crate) fn undo_tree(
    connection: &Connection,
    change: &TreeChange,
) -> Result<TreeUndone, CatalogError> {
    {
        let mut delete = connection.prepare_cached(
            "DELETE FROM collection_photos WHERE collection_id = ?1 AND version_id = ?2",
        )?;
        for (collection, _, version, _) in &change.memberships_added {
            delete.execute(params![collection, version.as_str()])?;
        }
        let mut delete = connection
            .prepare_cached("DELETE FROM photo_keywords WHERE photo_id = ?1 AND keyword_id = ?2")?;
        for (photo, id) in &change.pairs_added {
            delete.execute(params![photo.as_str(), id])?;
        }
    }
    for row in &change.deleted_keywords {
        if stored_keyword(connection, row.id)?.is_none() {
            write_keyword_row(connection, row)?;
        }
    }
    insert_pairs(
        connection,
        change
            .pairs_removed
            .iter()
            .map(|(photo, id)| (photo.as_str(), *id)),
    )?;
    {
        let mut update =
            connection.prepare_cached("UPDATE photos SET keywords_origin = ?2 WHERE id = ?1")?;
        for (photo, before, _) in &change.origins {
            update.execute(params![photo.as_str(), before.as_str()])?;
        }
    }
    for (before, _) in change.modified_keywords.iter().rev() {
        if stored_keyword(connection, before.id)?.is_some() {
            write_keyword_row(connection, before)?;
        }
    }
    for item in change.items.iter().rev() {
        write_item(
            connection,
            &item.catalog_path,
            item.kind,
            &item.key,
            item.before,
        )?;
    }
    for link in change.links.iter().rev() {
        write_link(connection, &link.photo, &link.catalog_path, &link.before)?;
    }
    let mut undone = TreeUndone::default();
    {
        let mut used = connection.prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM collection_photos WHERE collection_id = ?1)
                 OR EXISTS (SELECT 1 FROM collections WHERE parent_id = ?1)
                 OR EXISTS (SELECT 1 FROM collections WHERE id = ?1
                            AND rules_json IS NOT ?2)",
        )?;
        let mut delete = connection.prepare_cached("DELETE FROM collections WHERE id = ?1")?;
        for row in change.created_collections.iter().rev() {
            // A smart collection whose rules were edited since is kept.
            if used.query_row(params![row.id, row.rules_json], |row| row.get::<_, bool>(0))? {
                undone.kept_collections += 1;
            } else {
                delete.execute([row.id])?;
            }
        }
    }
    {
        let mut used = connection.prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM photo_keywords WHERE keyword_id = ?1)
                 OR EXISTS (SELECT 1 FROM keywords WHERE parent_id = ?1)",
        )?;
        let mut delete = connection.prepare_cached("DELETE FROM keywords WHERE id = ?1")?;
        for row in change.created_keywords.iter().rev() {
            if used.query_row([row.id], |row| row.get::<_, bool>(0))? {
                undone.kept_keywords += 1;
            } else {
                delete.execute([row.id])?;
            }
        }
    }
    Ok(undone)
}

/// Does `change` again after [`undo_tree`]: created rows come back under
/// their ids.
pub(crate) fn redo_tree(connection: &Connection, change: &TreeChange) -> Result<(), CatalogError> {
    for row in &change.created_keywords {
        if stored_keyword(connection, row.id)?.is_none() {
            write_keyword_row(connection, row)?;
        }
    }
    {
        let mut insert = connection.prepare_cached(
            "INSERT OR IGNORE INTO collections
                 (id, uuid, parent_id, kind, name, name_key, rules_json, created_unix_ms,
                  updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        )?;
        for row in &change.created_collections {
            insert
                .execute(params![
                    row.id,
                    row.uuid,
                    row.parent_id,
                    row.kind,
                    row.name,
                    row.name_key,
                    row.rules_json,
                    row.created_unix_ms
                ])
                .map_err(|error| match &error {
                    rusqlite::Error::SqliteFailure(failure, _)
                        if failure.code == rusqlite::ErrorCode::ConstraintViolation =>
                    {
                        CatalogError::CollectionNameTaken(row.name.clone())
                    }
                    _ => error.into(),
                })?;
        }
    }
    for (_, after) in &change.modified_keywords {
        if stored_keyword(connection, after.id)?.is_some() {
            write_keyword_row(connection, after)?;
        }
    }
    {
        let mut delete = connection
            .prepare_cached("DELETE FROM photo_keywords WHERE photo_id = ?1 AND keyword_id = ?2")?;
        for (photo, id) in &change.pairs_removed {
            delete.execute(params![photo.as_str(), id])?;
        }
    }
    {
        let mut used = connection.prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM photo_keywords WHERE keyword_id = ?1)
                 OR EXISTS (SELECT 1 FROM keywords WHERE parent_id = ?1)",
        )?;
        let mut delete = connection.prepare_cached("DELETE FROM keywords WHERE id = ?1")?;
        for row in &change.deleted_keywords {
            if !used.query_row([row.id], |row| row.get::<_, bool>(0))? {
                delete.execute([row.id])?;
            }
        }
    }
    insert_pairs(
        connection,
        change
            .pairs_added
            .iter()
            .map(|(photo, id)| (photo.as_str(), *id)),
    )?;
    {
        let mut insert = connection.prepare_cached(
            "INSERT OR IGNORE INTO collection_photos (collection_id, version_id, added_unix_ms)
             SELECT ?1, ?2, ?3 FROM versions v
             WHERE v.id = ?2 AND EXISTS (SELECT 1 FROM collections WHERE id = ?1)",
        )?;
        for (collection, _, version, added) in &change.memberships_added {
            insert.execute(params![collection, version.as_str(), added])?;
        }
    }
    {
        let mut update =
            connection.prepare_cached("UPDATE photos SET keywords_origin = ?2 WHERE id = ?1")?;
        for (photo, _, after) in &change.origins {
            if photo_exists(connection, photo)? {
                update.execute(params![photo.as_str(), after.as_str()])?;
            }
        }
    }
    for item in &change.items {
        write_item(
            connection,
            &item.catalog_path,
            item.kind,
            &item.key,
            Some(item.after),
        )?;
    }
    for link in &change.links {
        write_link(connection, &link.photo, &link.catalog_path, &link.after)?;
    }
    Ok(())
}

/// Lightroom item ids already placed from `catalog_path`, by kind and key.
pub(crate) fn items_of(
    connection: &Connection,
    catalog_path: &str,
) -> Result<HashMap<(String, String), i64>, CatalogError> {
    let mut statement = connection.prepare_cached(
        "SELECT kind, lightroom_key, local_id FROM lightroom_items WHERE catalog_path = ?1",
    )?;
    let rows = statement.query_map([catalog_path], |row| {
        Ok(((row.get(0)?, row.get(1)?), row.get(2)?))
    })?;
    rows.collect::<Result<_, _>>().map_err(Into::into)
}
