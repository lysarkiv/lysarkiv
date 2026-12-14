//! Collections (#228, step 1): a tree of collection sets and collections,
//! with the one Quick Collection at the top, and the photos each
//! collection holds. Membership is catalog data, so it never touches a
//! file and survives relinks and offline volumes.
//!
//! A collection holds versions of photos (#320). The calls here work on
//! photos: a photo is a member when any of its versions is, adding a photo
//! adds its current version (which stays even if another version becomes
//! current later), and removing a photo removes each of its versions.
//!
//! Every change returns what undo needs to put it back: the photos whose
//! membership changed, or the rows and memberships of a deleted subtree.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use icu_normalizer::ComposingNormalizerBorrowed;
use rusqlite::{Connection, ErrorCode, OptionalExtension, Row, Transaction, params};

use crate::library::{Library, LibraryPhoto, PhotoFilter};
use crate::versions::current_version;
use crate::{CatalogError, PhotoId, VersionId, unix_time_ms};

/// The Quick Collection's name, which cannot be changed.
pub const QUICK_COLLECTION_NAME: &str = "Quick Collection";

/// A collection's catalog id, stable while the catalog lives (ids are not
/// reused after a delete, so an undo can restore one under its old id).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CollectionId(i64);

impl CollectionId {
    pub const fn value(self) -> i64 {
        self.0
    }

    /// Wraps an id previously read from this catalog. Unknown ids are
    /// reported by the operations that use them.
    pub const fn from_catalog(value: i64) -> Self {
        Self(value)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CollectionKind {
    /// Holds collections and other sets, no photos of its own.
    Set,
    /// A hand-picked list of photos.
    Collection,
    /// Rules (#228 step 5): its photos are whatever matches now.
    Smart,
    /// The one Quick Collection.
    Quick,
}

impl CollectionKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Set => "set",
            Self::Collection => "collection",
            Self::Smart => "smart",
            Self::Quick => "quick",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "set" => Some(Self::Set),
            "collection" => Some(Self::Collection),
            "smart" => Some(Self::Smart),
            "quick" => Some(Self::Quick),
            _ => None,
        }
    }

    /// Whether photos can be added to it by hand.
    pub const fn holds_photos(self) -> bool {
        matches!(self, Self::Collection | Self::Quick)
    }
}

/// One row of the tree with its photo count: a collection's members, or
/// for a set the distinct photos in every collection below it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Collection {
    pub id: CollectionId,
    pub uuid: String,
    pub parent: Option<CollectionId>,
    pub kind: CollectionKind,
    pub name: String,
    pub photos: u64,
}

/// A photo's membership through one of its versions, with when it was
/// added: what undoing a removal writes back.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Membership {
    pub photo: PhotoId,
    pub version: VersionId,
    pub added_unix_ms: i64,
}

/// A stored collection row, exactly, for undo.
#[derive(Clone, Debug, Eq, PartialEq)]
struct StoredCollection {
    id: i64,
    uuid: String,
    parent_id: Option<i64>,
    kind: String,
    name: String,
    name_key: String,
    position: Option<i64>,
    offline: i64,
    rules_json: Option<String>,
    created_unix_ms: i64,
    updated_unix_ms: i64,
}

/// What [`Library::delete_collection`] removed: the subtree's rows (parents
/// first) and every membership in it, so [`Library::restore_collections`]
/// can put it back under the same ids.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeletedCollections {
    rows: Vec<StoredCollection>,
    members: Vec<(i64, Membership)>,
}

impl DeletedCollections {
    /// The deleted collection itself.
    pub fn id(&self) -> Option<CollectionId> {
        self.rows.first().map(|row| CollectionId(row.id))
    }

    /// How many collections and sets were removed with it, itself included.
    pub fn collections(&self) -> usize {
        self.rows.len()
    }
}

/// The key two sibling names are compared by: NFC and Unicode lower case,
/// so `Ærø` and `ærø` (and a decomposed `ærø`) are the same name. SQLite's
/// `NOCASE` folds only ASCII, so this is computed here.
pub fn name_key(name: &str) -> String {
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(name.trim())
        .to_lowercase()
}

/// Danish-aware natural order for names: digit runs compare by value
/// ("Rome 2" before "Rome 10"), letters ignoring case, and Æ, Ø and Å
/// after Z in that order (Ä and Ö sort with Æ and Ø).
pub fn compare_names(left: &str, right: &str) -> Ordering {
    let left = name_key(left);
    let right = name_key(right);
    let mut left_chars = left.chars().peekable();
    let mut right_chars = right.chars().peekable();
    loop {
        match (left_chars.peek().copied(), right_chars.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) if a.is_ascii_digit() && b.is_ascii_digit() => {
                let left_number = take_digits(&mut left_chars);
                let right_number = take_digits(&mut right_chars);
                let ordering = left_number
                    .trim_start_matches('0')
                    .len()
                    .cmp(&right_number.trim_start_matches('0').len())
                    .then_with(|| {
                        left_number
                            .trim_start_matches('0')
                            .cmp(right_number.trim_start_matches('0'))
                    });
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
            (Some(a), Some(b)) => {
                let ordering = letter_rank(a).cmp(&letter_rank(b));
                if ordering != Ordering::Equal {
                    return ordering;
                }
                left_chars.next();
                right_chars.next();
            }
        }
    }
}

fn take_digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut digits = String::new();
    while let Some(digit) = chars.peek().copied().filter(char::is_ascii_digit) {
        digits.push(digit);
        chars.next();
    }
    digits
}

/// Where a lower-case character sorts: Danish letters after z, anything
/// else by code point.
fn letter_rank(letter: char) -> (u32, u32) {
    match letter {
        'æ' | 'ä' => ('z' as u32, 1),
        'ø' | 'ö' => ('z' as u32, 2),
        'å' => ('z' as u32, 3),
        other => (other as u32, 0),
    }
}

/// The ids of `id` and every collection below it, as a SQL subquery
/// binding `id` as `?{index}`.
pub(crate) fn subtree_sql(index: usize) -> String {
    format!(
        "WITH RECURSIVE subtree(id) AS (
             SELECT ?{index}
             UNION ALL SELECT c.id FROM collections c JOIN subtree s ON c.parent_id = s.id
         ) SELECT id FROM subtree"
    )
}

impl Library {
    /// Every collection, set and the Quick Collection, with counts. Siblings
    /// are in sidebar order: the Quick Collection, then sets, then
    /// collections, each by [`compare_names`]. A smart collection's count,
    /// and the smart collections' part of a set's, take a query each:
    /// [`Library::smart_counts`] has them.
    pub fn collections(&self) -> Result<Vec<Collection>, CatalogError> {
        let mut counts: HashMap<i64, u64> = HashMap::new();
        {
            let mut statement = self.connection.prepare_cached(
                "SELECT cp.collection_id, COUNT(DISTINCT v.photo_id) FROM collection_photos cp
                 JOIN versions v ON v.id = cp.version_id GROUP BY cp.collection_id",
            )?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                counts.insert(row.get(0)?, row.get::<_, i64>(1)?.max(0) as u64);
            }
            let mut statement = self.connection.prepare_cached(
                "WITH RECURSIVE tree(ancestor, id) AS (
                     SELECT id, id FROM collections WHERE kind = 'set'
                     UNION ALL SELECT t.ancestor, c.id
                         FROM tree t JOIN collections c ON c.parent_id = t.id
                 )
                 SELECT t.ancestor, COUNT(DISTINCT v.photo_id)
                 FROM tree t JOIN collection_photos cp ON cp.collection_id = t.id
                 JOIN versions v ON v.id = cp.version_id
                 GROUP BY t.ancestor",
            )?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                counts.insert(row.get(0)?, row.get::<_, i64>(1)?.max(0) as u64);
            }
        }
        let mut statement = self
            .connection
            .prepare_cached("SELECT id, uuid, parent_id, kind, name FROM collections")?;
        let mut rows = statement.query([])?;
        let mut collections = Vec::new();
        while let Some(row) = rows.next()? {
            let mut collection = collection_from_row(row)?;
            collection.photos = counts.get(&collection.id.0).copied().unwrap_or(0);
            collections.push(collection);
        }
        collections.sort_by(sidebar_order);
        Ok(collections)
    }

    /// One collection with its count, or `None` when there is no such id.
    pub fn collection(&self, id: CollectionId) -> Result<Option<Collection>, CatalogError> {
        Ok(self
            .collections()?
            .into_iter()
            .find(|collection| collection.id == id))
    }

    /// The Quick Collection, which every library v8 catalog has.
    pub fn quick_collection(&self) -> Result<CollectionId, CatalogError> {
        self.connection
            .query_row(
                "SELECT id FROM collections WHERE kind = 'quick'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .map(CollectionId)
            .ok_or(CatalogError::Corrupt("collections: no Quick Collection"))
    }

    /// Creates a set or a collection named `name` inside the set `parent`
    /// (or at the top level). Names are unique among siblings, compared by
    /// [`name_key`].
    pub fn create_collection(
        &mut self,
        kind: CollectionKind,
        name: &str,
        parent: Option<CollectionId>,
    ) -> Result<Collection, CatalogError> {
        if !matches!(kind, CollectionKind::Set | CollectionKind::Collection) {
            return Err(CatalogError::InvalidCollection(
                "only sets and collections can be created this way",
            ));
        }
        self.insert_collection(kind, name, parent, None)
    }

    /// Inserts a set, collection or smart collection (with its rules).
    pub(crate) fn insert_collection(
        &mut self,
        kind: CollectionKind,
        name: &str,
        parent: Option<CollectionId>,
        rules_json: Option<&str>,
    ) -> Result<Collection, CatalogError> {
        let name = checked_name(name)?;
        let transaction = self.connection.transaction()?;
        if let Some(parent) = parent {
            require_set(&transaction, parent)?;
        }
        let uuid = uuid::Uuid::new_v4().to_string();
        let now = unix_time_ms();
        transaction
            .execute(
                "INSERT INTO collections (uuid, parent_id, kind, name, name_key, rules_json,
                     created_unix_ms, updated_unix_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    uuid,
                    parent.map(CollectionId::value),
                    kind.as_str(),
                    name,
                    name_key(&name),
                    rules_json,
                    now
                ],
            )
            .map_err(|error| name_conflict(error, &name))?;
        let id = CollectionId(transaction.last_insert_rowid());
        transaction.commit()?;
        Ok(Collection {
            id,
            uuid,
            parent,
            kind,
            name,
            photos: 0,
        })
    }

    /// Renames a set or collection; returns its previous name. The Quick
    /// Collection keeps its name.
    pub fn rename_collection(
        &mut self,
        id: CollectionId,
        name: &str,
    ) -> Result<String, CatalogError> {
        let name = checked_name(name)?;
        let transaction = self.connection.transaction()?;
        let (kind, old) = kind_and_name(&transaction, id)?;
        if kind == CollectionKind::Quick {
            return Err(CatalogError::InvalidCollection(
                "the Quick Collection cannot be renamed",
            ));
        }
        transaction
            .execute(
                "UPDATE collections SET name = ?2, name_key = ?3, updated_unix_ms = ?4
                 WHERE id = ?1",
                params![id.0, name, name_key(&name), unix_time_ms()],
            )
            .map_err(|error| name_conflict(error, &name))?;
        transaction.commit()?;
        Ok(old)
    }

    /// Moves a set or collection into the set `parent` (or to the top
    /// level); returns its previous parent. A set cannot move into itself
    /// or below itself.
    pub fn move_collection(
        &mut self,
        id: CollectionId,
        parent: Option<CollectionId>,
    ) -> Result<Option<CollectionId>, CatalogError> {
        let transaction = self.connection.transaction()?;
        let (kind, name) = kind_and_name(&transaction, id)?;
        if kind == CollectionKind::Quick {
            return Err(CatalogError::InvalidCollection(
                "the Quick Collection cannot be moved",
            ));
        }
        let old: Option<i64> = transaction.query_row(
            "SELECT parent_id FROM collections WHERE id = ?1",
            [id.0],
            |row| row.get(0),
        )?;
        if let Some(parent) = parent {
            require_set(&transaction, parent)?;
            let below: bool = transaction.query_row(
                &format!("SELECT ?2 IN ({})", subtree_sql(1)),
                params![id.0, parent.0],
                |row| row.get(0),
            )?;
            if below {
                return Err(CatalogError::InvalidCollection(
                    "a set cannot move into itself",
                ));
            }
        }
        transaction
            .execute(
                "UPDATE collections SET parent_id = ?2, updated_unix_ms = ?3 WHERE id = ?1",
                params![id.0, parent.map(CollectionId::value), unix_time_ms()],
            )
            .map_err(|error| name_conflict(error, &name))?;
        transaction.commit()?;
        Ok(old.map(CollectionId))
    }

    /// Deletes a set or collection with everything below it. Photos are
    /// never touched; only their memberships go. The Quick Collection
    /// cannot be deleted.
    pub fn delete_collection(
        &mut self,
        id: CollectionId,
    ) -> Result<DeletedCollections, CatalogError> {
        let transaction = self.connection.transaction()?;
        let (kind, _) = kind_and_name(&transaction, id)?;
        if kind == CollectionKind::Quick {
            return Err(CatalogError::InvalidCollection(
                "the Quick Collection cannot be deleted",
            ));
        }
        let deleted = read_subtree(&transaction, id)?;
        transaction.execute("DELETE FROM collections WHERE id = ?1", [id.0])?;
        transaction.commit()?;
        Ok(deleted)
    }

    /// What [`Self::delete_collection`] would remove, without removing it:
    /// a new collection's undo deletes it, and its redo restores this.
    pub fn collection_snapshot(
        &self,
        id: CollectionId,
    ) -> Result<DeletedCollections, CatalogError> {
        kind_and_name(&self.connection, id)?;
        read_subtree(&self.connection, id)
    }

    /// Puts back what [`Self::delete_collection`] removed (for undo, or for
    /// redoing a create), under the same ids. Memberships of photos removed
    /// from the catalog since are skipped.
    pub fn restore_collections(
        &mut self,
        deleted: &DeletedCollections,
    ) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        {
            let mut insert = transaction.prepare(
                "INSERT INTO collections (id, uuid, parent_id, kind, name, name_key, position,
                     offline, rules_json, created_unix_ms, updated_unix_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )?;
            for row in &deleted.rows {
                insert
                    .execute(params![
                        row.id,
                        row.uuid,
                        row.parent_id,
                        row.kind,
                        row.name,
                        row.name_key,
                        row.position,
                        row.offline,
                        row.rules_json,
                        row.created_unix_ms,
                        row.updated_unix_ms
                    ])
                    .map_err(|error| name_conflict(error, &row.name))?;
            }
            let mut member = transaction.prepare(
                "INSERT OR IGNORE INTO collection_photos (collection_id, version_id, added_unix_ms)
                 SELECT ?1, id, ?3 FROM versions WHERE id = ?2",
            )?;
            for (collection, membership) in &deleted.members {
                member.execute(params![
                    collection,
                    membership.version.as_str(),
                    membership.added_unix_ms
                ])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Adds `photos` (their current versions) to a collection; returns
    /// those that were not members before, in the given order. A photo that
    /// has any version in the collection already is left as it is.
    pub fn add_to_collection(
        &mut self,
        id: CollectionId,
        photos: &[PhotoId],
    ) -> Result<Vec<PhotoId>, CatalogError> {
        let now = unix_time_ms();
        let mut memberships = Vec::new();
        {
            let mut member = self.connection.prepare_cached(
                "SELECT 1 FROM collection_photos cp JOIN versions v ON v.id = cp.version_id
                 WHERE cp.collection_id = ?1 AND v.photo_id = ?2",
            )?;
            for photo in photos {
                if member.exists(params![id.0, photo.as_str()])? {
                    continue;
                }
                memberships.push(Membership {
                    photo: photo.clone(),
                    version: current_version(&self.connection, photo)?,
                    added_unix_ms: now,
                });
            }
        }
        Ok(self
            .insert_members(id, &memberships)?
            .into_iter()
            .map(|membership| membership.photo)
            .collect())
    }

    /// Writes memberships back with their original times (undoing a
    /// removal); returns those that were not members.
    pub fn restore_memberships(
        &mut self,
        id: CollectionId,
        memberships: &[Membership],
    ) -> Result<Vec<Membership>, CatalogError> {
        self.insert_members(id, memberships)
    }

    fn insert_members(
        &mut self,
        id: CollectionId,
        memberships: &[Membership],
    ) -> Result<Vec<Membership>, CatalogError> {
        let transaction = self.connection.transaction()?;
        let (kind, _) = kind_and_name(&transaction, id)?;
        if !kind.holds_photos() {
            return Err(CatalogError::InvalidCollection(
                "photos can only be added to a collection",
            ));
        }
        let mut added = Vec::new();
        {
            let mut exists = transaction.prepare_cached("SELECT 1 FROM photos WHERE id = ?1")?;
            let mut version_of = transaction
                .prepare_cached("SELECT 1 FROM versions WHERE id = ?1 AND photo_id = ?2")?;
            let mut insert = transaction.prepare_cached(
                "INSERT OR IGNORE INTO collection_photos (collection_id, version_id, added_unix_ms)
                 VALUES (?1, ?2, ?3)",
            )?;
            let mut seen = HashSet::new();
            for membership in memberships {
                if !seen.insert(&membership.version) {
                    continue;
                }
                if !exists.exists([membership.photo.as_str()])? {
                    return Err(CatalogError::UnknownPhoto(membership.photo.clone()));
                }
                if !version_of.exists(params![
                    membership.version.as_str(),
                    membership.photo.as_str()
                ])? {
                    return Err(CatalogError::UnknownVersion(membership.version.clone()));
                }
                if insert.execute(params![
                    id.0,
                    membership.version.as_str(),
                    membership.added_unix_ms
                ])? > 0
                {
                    added.push(membership.clone());
                }
            }
        }
        if !added.is_empty() {
            touch(&transaction, id)?;
        }
        transaction.commit()?;
        Ok(added)
    }

    /// Removes `photos` (each of their versions) from a collection (the
    /// photos themselves are untouched); returns the memberships that
    /// existed, for undo.
    pub fn remove_from_collection(
        &mut self,
        id: CollectionId,
        photos: &[PhotoId],
    ) -> Result<Vec<Membership>, CatalogError> {
        let transaction = self.connection.transaction()?;
        kind_and_name(&transaction, id)?;
        let mut removed = Vec::new();
        {
            let mut delete = transaction.prepare_cached(
                "DELETE FROM collection_photos
                 WHERE collection_id = ?1
                   AND version_id IN (SELECT id FROM versions WHERE photo_id = ?2)
                 RETURNING version_id, added_unix_ms",
            )?;
            for photo in photos {
                let mut gone: Vec<(String, i64)> = delete
                    .query_map(params![id.0, photo.as_str()], |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })?
                    .collect::<Result<_, _>>()?;
                gone.sort();
                for (version, added_unix_ms) in gone {
                    removed.push(Membership {
                        photo: photo.clone(),
                        version: VersionId::from_catalog(version),
                        added_unix_ms,
                    });
                }
            }
        }
        if !removed.is_empty() {
            touch(&transaction, id)?;
        }
        transaction.commit()?;
        Ok(removed)
    }

    /// The photos of a collection (for a set, the distinct photos of every
    /// collection below it; for a smart collection, those its rules match
    /// now) matching `filter`, in path order.
    pub fn collection_photos(
        &self,
        id: CollectionId,
        filter: &PhotoFilter,
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        kind_and_name(&self.connection, id)?;
        let condition = crate::smart::collection_condition(&self.connection, id)?;
        self.photos_where(&condition.rows_sql(), condition.values, filter)
    }

    /// The ids of a collection's own members: for the ● badge of the target
    /// collection.
    pub fn collection_members(&self, id: CollectionId) -> Result<HashSet<PhotoId>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT DISTINCT v.photo_id FROM collection_photos cp
                 JOIN versions v ON v.id = cp.version_id WHERE cp.collection_id = ?1",
        )?;
        let members = statement
            .query_map([id.0], |row| row.get::<_, String>(0))?
            .map(|id| id.map(PhotoId::from_catalog))
            .collect::<Result<_, _>>()?;
        Ok(members)
    }

    /// Adds exactly `versions` to a collection (#320 step 3: an open
    /// stack's versions), even when another version of the same photo is a
    /// member already; returns the memberships that are new.
    pub fn add_versions_to_collection(
        &mut self,
        id: CollectionId,
        versions: &[VersionId],
    ) -> Result<Vec<Membership>, CatalogError> {
        let now = unix_time_ms();
        let mut memberships = Vec::with_capacity(versions.len());
        for version in versions {
            memberships.push(Membership {
                photo: crate::versions::read_version(&self.connection, version)?.photo,
                version: version.clone(),
                added_unix_ms: now,
            });
        }
        self.insert_members(id, &memberships)
    }

    /// Removes exactly these versions from a collection, leaving the
    /// photos' other versions in it; returns the memberships that existed,
    /// for undo.
    pub fn remove_versions_from_collection(
        &mut self,
        id: CollectionId,
        versions: &[VersionId],
    ) -> Result<Vec<Membership>, CatalogError> {
        let transaction = self.connection.transaction()?;
        kind_and_name(&transaction, id)?;
        let mut removed = Vec::new();
        {
            let mut delete = transaction.prepare_cached(
                "DELETE FROM collection_photos WHERE collection_id = ?1 AND version_id = ?2
                 RETURNING (SELECT photo_id FROM versions WHERE id = ?2), added_unix_ms",
            )?;
            for version in versions {
                let gone: Option<(String, i64)> = delete
                    .query_row(params![id.0, version.as_str()], |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })
                    .optional()?;
                if let Some((photo, added_unix_ms)) = gone {
                    removed.push(Membership {
                        photo: PhotoId::from_catalog(photo),
                        version: version.clone(),
                        added_unix_ms,
                    });
                }
            }
        }
        if !removed.is_empty() {
            touch(&transaction, id)?;
        }
        transaction.commit()?;
        Ok(removed)
    }

    /// The versions that are a collection's own members: for the ● badge
    /// of an open stack's versions.
    pub fn collection_member_versions(
        &self,
        id: CollectionId,
    ) -> Result<HashSet<VersionId>, CatalogError> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT version_id FROM collection_photos WHERE collection_id = ?1")?;
        let members = statement
            .query_map([id.0], |row| row.get::<_, String>(0))?
            .map(|id| id.map(VersionId::from_catalog))
            .collect::<Result<_, _>>()?;
        Ok(members)
    }

    /// The collections any version of `photo` is a member of, by id.
    pub fn photo_collections(&self, photo: &PhotoId) -> Result<Vec<CollectionId>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT DISTINCT cp.collection_id FROM collection_photos cp
             JOIN versions v ON v.id = cp.version_id WHERE v.photo_id = ?1
             ORDER BY cp.collection_id",
        )?;
        let ids = statement
            .query_map([photo.as_str()], |row| row.get(0))?
            .map(|id| id.map(CollectionId))
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }
}

fn collection_from_row(row: &Row<'_>) -> Result<Collection, CatalogError> {
    let kind: String = row.get(3)?;
    Ok(Collection {
        id: CollectionId(row.get(0)?),
        uuid: row.get(1)?,
        parent: row.get::<_, Option<i64>>(2)?.map(CollectionId),
        kind: CollectionKind::parse(&kind).ok_or(CatalogError::Corrupt("collections.kind"))?,
        name: row.get(4)?,
        photos: 0,
    })
}

fn sidebar_order(left: &Collection, right: &Collection) -> Ordering {
    let rank = |collection: &Collection| match collection.kind {
        CollectionKind::Quick => 0,
        CollectionKind::Set => 1,
        CollectionKind::Collection | CollectionKind::Smart => 2,
    };
    rank(left)
        .cmp(&rank(right))
        .then_with(|| compare_names(&left.name, &right.name))
        .then_with(|| left.id.cmp(&right.id))
}

fn checked_name(name: &str) -> Result<String, CatalogError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CatalogError::InvalidCollection("a collection needs a name"));
    }
    Ok(ComposingNormalizerBorrowed::new_nfc()
        .normalize(name)
        .into_owned())
}

fn kind_and_name(
    transaction: &Connection,
    id: CollectionId,
) -> Result<(CollectionKind, String), CatalogError> {
    let row: Option<(String, String)> = transaction
        .query_row(
            "SELECT kind, name FROM collections WHERE id = ?1",
            [id.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (kind, name) = row.ok_or(CatalogError::UnknownCollection(id))?;
    let kind = CollectionKind::parse(&kind).ok_or(CatalogError::Corrupt("collections.kind"))?;
    Ok((kind, name))
}

fn require_set(transaction: &Transaction<'_>, id: CollectionId) -> Result<(), CatalogError> {
    let (kind, _) = kind_and_name(transaction, id)?;
    if kind == CollectionKind::Set {
        Ok(())
    } else {
        Err(CatalogError::InvalidCollection(
            "collections can only be inside a collection set",
        ))
    }
}

fn touch(transaction: &Transaction<'_>, id: CollectionId) -> Result<(), CatalogError> {
    transaction.execute(
        "UPDATE collections SET updated_unix_ms = ?2 WHERE id = ?1",
        params![id.0, unix_time_ms()],
    )?;
    Ok(())
}

/// A sibling with the same name shows as [`CatalogError::CollectionNameTaken`].
fn name_conflict(error: rusqlite::Error, name: &str) -> CatalogError {
    match &error {
        rusqlite::Error::SqliteFailure(failure, _)
            if failure.code == ErrorCode::ConstraintViolation =>
        {
            CatalogError::CollectionNameTaken(name.to_owned())
        }
        _ => error.into(),
    }
}

/// A set or collection's subtree (parents first) and its memberships.
fn read_subtree(
    connection: &Connection,
    id: CollectionId,
) -> Result<DeletedCollections, CatalogError> {
    let rows = {
        let mut statement = connection.prepare(
            "WITH RECURSIVE subtree(id, depth) AS (
                     SELECT ?1, 0
                     UNION ALL SELECT c.id, s.depth + 1
                         FROM collections c JOIN subtree s ON c.parent_id = s.id
                 )
                 SELECT c.id, c.uuid, c.parent_id, c.kind, c.name, c.name_key, c.position,
                        c.offline, c.rules_json, c.created_unix_ms, c.updated_unix_ms
                 FROM subtree s JOIN collections c ON c.id = s.id
                 ORDER BY s.depth, c.id",
        )?;
        statement
            .query_map([id.0], |row| {
                Ok(StoredCollection {
                    id: row.get(0)?,
                    uuid: row.get(1)?,
                    parent_id: row.get(2)?,
                    kind: row.get(3)?,
                    name: row.get(4)?,
                    name_key: row.get(5)?,
                    position: row.get(6)?,
                    offline: row.get(7)?,
                    rules_json: row.get(8)?,
                    created_unix_ms: row.get(9)?,
                    updated_unix_ms: row.get(10)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    let members = {
        let mut statement = connection.prepare(&format!(
            "SELECT cp.collection_id, v.photo_id, cp.version_id, cp.added_unix_ms
                 FROM collection_photos cp JOIN versions v ON v.id = cp.version_id
                 WHERE cp.collection_id IN ({}) ORDER BY cp.collection_id, cp.version_id",
            subtree_sql(1)
        ))?;
        statement
            .query_map([id.0], |row| {
                Ok((
                    row.get(0)?,
                    Membership {
                        photo: PhotoId::from_catalog(row.get::<_, String>(1)?),
                        version: VersionId::from_catalog(row.get::<_, String>(2)?),
                        added_unix_ms: row.get(3)?,
                    },
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    Ok(DeletedCollections { rows, members })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_compare_naturally_with_danish_letters_last() {
        let mut names = vec!["Åben", "Rome 10", "zebra", "Ærø", "Rome 2", "Øst", "apple"];
        names.sort_by(|a, b| compare_names(a, b));
        assert_eq!(
            names,
            ["apple", "Rome 2", "Rome 10", "zebra", "Ærø", "Øst", "Åben"]
        );
    }

    #[test]
    fn name_keys_fold_case_and_composition() {
        assert_eq!(name_key("Ærø"), name_key("ærø"));
        assert_eq!(name_key("Café"), name_key("cafe\u{301}"));
        assert_eq!(name_key("  Rome "), "rome");
    }
}
