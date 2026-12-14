//! Versions of a photo (#320, model B): several named looks of one
//! original, one of them current.
//!
//! The file, its availability and sidecars, the camera metadata, the
//! culling (flag, stars, colour label) and the description (keywords,
//! title, caption) stay on the photo and are shared by its versions. A
//! version owns its develop settings and history (`develop_state`,
//! `develop_history`), its thumbnail and previews (`preview_cache`), its
//! places in collections (`collection_photos`) and its Lightroom develop
//! reports (`lightroom_develop`).
//!
//! Every photo has at least one version. The first one has the photo's own
//! id and starts out named [`ORIGINAL_VERSION_NAME`], so library v17 kept
//! every id and every saved edit where it was. A trigger gives each new
//! photo row its first version, so the code that adds photos (scans, Open
//! Files, Lightroom imports) does not need to know about versions.
//!
//! `photos.current_version` names the current version. It has no foreign
//! key (a photo and its versions would reference each other, and SQLite
//! cannot drop such a column); the calls here keep it pointing at one of
//! the photo's versions, and deleting a photo deletes its versions.
//!
//! Calls elsewhere in the catalog that take a [`PhotoId`] for a look act on
//! the photo's current version; the calls here and those taking a
//! [`VersionId`] act on one exact version.

use std::fmt;

use develop_settings::{DevelopSettings, EditDocument, EditHistory, HistoryEntry};
use icu_normalizer::ComposingNormalizerBorrowed;
use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};

use crate::collections::name_key;
use crate::edits::{load_document, save_document};
use crate::library::{CacheEntry, Library, PreviewKind, PreviewOrigin, Storage};
use crate::{CatalogError, PhotoId, unix_time_ms};

/// The name a photo's first version starts with. `{version}` in an export
/// file name prints nothing for it (#320, decision 4).
pub const ORIGINAL_VERSION_NAME: &str = "Original";

/// SQL for the current version of the photo bound as `?1`.
pub(crate) const CURRENT: &str = "(SELECT current_version FROM photos WHERE id = ?1)";

/// SQL for every version of the photo bound as `?1`.
pub(crate) const VERSIONS: &str = "(SELECT id FROM versions WHERE photo_id = ?1)";

/// The longest version name, in bytes.
pub(crate) const MAX_NAME_BYTES: usize = 255;

/// A stable version identity. A photo's first version shares the photo's
/// id ([`VersionId::original_of`]); versions created here get a random
/// UUID, while imported Lightroom copies have a stable source-derived id.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct VersionId(String);

impl VersionId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Wraps an id previously read from this catalog. Unknown ids are
    /// reported by the operations that use them.
    pub fn from_catalog(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The id a photo's first version was given: the photo's own. It names
    /// a version only while that version has not been deleted.
    pub fn original_of(photo: &PhotoId) -> Self {
        Self(photo.as_str().to_owned())
    }
}

impl fmt::Display for VersionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// One version of a photo.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Version {
    pub id: VersionId,
    pub photo: PhotoId,
    pub name: String,
    /// Its place in the photo's stack, from 0.
    pub position: u32,
    pub created_unix_ms: i64,
    /// Whether it is the photo's current version.
    pub current: bool,
}

/// A version made by [`Library::create_version`], with the version that
/// was current before, for [`Library::undo_create_version`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewVersion {
    pub version: Version,
    pub previous_current: VersionId,
}

/// What [`Library::delete_version`] removed, so that
/// [`Library::restore_version`] can put it back exactly: the version row,
/// its develop settings and history, its collection places and its
/// Lightroom develop reports, its place in the stack, and whether it was
/// current. Its previews are not kept: the ones no other version shares
/// are listed in [`Self::previews`] so their files can be deleted, and
/// render again.
#[derive(Clone, Debug, PartialEq)]
pub struct DeletedVersion {
    pub version: Version,
    /// The thumbnail and previews the version had whose files no other
    /// version uses; safe to delete.
    pub previews: Vec<CacheEntry>,
    /// The photo's versions in stack order before the delete.
    order: Vec<VersionId>,
    rows: Vec<VersionRows>,
}

/// Every row of one table that belongs to a version.
#[derive(Clone, Debug, PartialEq)]
struct VersionRows {
    table: &'static str,
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
}

/// The tables holding a version's look, parents first, and whether a row
/// that no longer fits on restore (its collection or import is gone) is
/// left out rather than failing the restore.
const LOOK_TABLES: [(&str, bool); 4] = [
    ("develop_state", false),
    ("develop_history", false),
    ("collection_photos", true),
    ("lightroom_develop", true),
];

/// The tables library v17 moves from photos to versions, with their
/// columns (the key first, as `photo_id` before and `version_id` after).
const REBUILT: [(&str, &str); 5] = [
    (
        "develop_state",
        "settings_json, schema_version, process_version, history_cursor, history_next_seq,
         updated_unix_ms",
    ),
    (
        "develop_history",
        "seq, label, before_json, after_json, created_unix_ms",
    ),
    (
        "preview_cache",
        "kind, cache_key, pipeline_version, origin, encoding, width, height, byte_size,
         source_fingerprint, edit_revision, created_unix_ms, store, last_shown_unix_ms, stale",
    ),
    (
        "collection_photos",
        "collection_id, added_unix_ms, position",
    ),
    (
        "lightroom_develop",
        "import_id, history_seq, report_json, delta_e",
    ),
];

/// The `library` v17 migration: versions (#320).
///
/// Creates `versions` with one version per photo, `Original`, whose id is
/// the photo's, and `photos.current_version` pointing at it. Rebuilds the
/// five tables that hold a look so they point at a version instead of a
/// photo, copying every row unchanged (the ids are the same). Fails,
/// changing nothing, when a table's row count differs after the copy; the
/// runner checks the foreign keys before committing.
pub(crate) fn migrate(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "CREATE TABLE versions (
             id TEXT PRIMARY KEY,
             photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             name TEXT NOT NULL,
             position INTEGER NOT NULL CHECK (position >= 0),
             created_unix_ms INTEGER NOT NULL
         ) WITHOUT ROWID;
         CREATE INDEX versions_photo ON versions(photo_id, position);
         INSERT INTO versions (id, photo_id, name, position, created_unix_ms)
             SELECT id, id, 'Original', 0, created_unix_ms FROM photos;
         ALTER TABLE photos ADD COLUMN current_version TEXT;
         UPDATE photos SET current_version = id;
         CREATE TABLE develop_state_v17 (
             version_id TEXT PRIMARY KEY REFERENCES versions(id) ON DELETE CASCADE,
             settings_json TEXT NOT NULL,
             schema_version INTEGER NOT NULL CHECK (schema_version >= 1),
             process_version INTEGER NOT NULL CHECK (process_version >= 1),
             history_cursor INTEGER NOT NULL CHECK (history_cursor >= 0),
             history_next_seq INTEGER NOT NULL CHECK (history_next_seq >= 1),
             updated_unix_ms INTEGER NOT NULL
         ) WITHOUT ROWID;
         CREATE TABLE develop_history_v17 (
             version_id TEXT NOT NULL
                 REFERENCES develop_state(version_id) ON DELETE CASCADE,
             seq INTEGER NOT NULL CHECK (seq >= 1),
             label TEXT NOT NULL,
             before_json TEXT NOT NULL,
             after_json TEXT NOT NULL,
             created_unix_ms INTEGER NOT NULL,
             PRIMARY KEY (version_id, seq)
         ) WITHOUT ROWID;
         CREATE TABLE preview_cache_v17 (
             version_id TEXT NOT NULL REFERENCES versions(id) ON DELETE CASCADE,
             kind TEXT NOT NULL CHECK (kind IN ('thumbnail', 'preview', 'reference')),
             cache_key TEXT NOT NULL,
             pipeline_version INTEGER NOT NULL CHECK (pipeline_version >= 1),
             origin TEXT NOT NULL CHECK (origin IN ('embedded', 'developed', 'lightroom')),
             encoding TEXT NOT NULL CHECK (encoding IN ('jpeg')),
             width INTEGER NOT NULL CHECK (width > 0),
             height INTEGER NOT NULL CHECK (height > 0),
             byte_size INTEGER NOT NULL CHECK (byte_size >= 0),
             source_fingerprint TEXT NOT NULL,
             edit_revision TEXT,
             created_unix_ms INTEGER NOT NULL,
             store TEXT NOT NULL DEFAULT 'cache' CHECK (store IN ('cache', 'durable')),
             last_shown_unix_ms INTEGER,
             stale INTEGER NOT NULL DEFAULT 0 CHECK (stale IN (0, 1)),
             PRIMARY KEY (version_id, kind)
         ) WITHOUT ROWID;
         CREATE TABLE collection_photos_v17 (
             collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
             version_id TEXT NOT NULL REFERENCES versions(id) ON DELETE CASCADE,
             added_unix_ms INTEGER NOT NULL,
             position INTEGER,
             PRIMARY KEY (collection_id, version_id)
         ) WITHOUT ROWID;
         CREATE TABLE lightroom_develop_v17 (
             version_id TEXT NOT NULL REFERENCES versions(id) ON DELETE CASCADE,
             import_id INTEGER NOT NULL REFERENCES lightroom_imports(id),
             history_seq INTEGER NOT NULL,
             report_json TEXT NOT NULL,
             delta_e REAL,
             PRIMARY KEY (version_id, import_id)
         ) WITHOUT ROWID;",
    )?;
    for (table, columns) in REBUILT {
        transaction.execute_batch(&format!(
            "INSERT INTO {table}_v17 (version_id, {columns})
                 SELECT photo_id, {columns} FROM {table};"
        ))?;
        let (before, after): (i64, i64) = transaction.query_row(
            &format!("SELECT (SELECT COUNT(*) FROM {table}), (SELECT COUNT(*) FROM {table}_v17)"),
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if before != after {
            return Err(CatalogError::Corrupt("library v17: rows lost in migration"));
        }
    }
    let (photos, versions, current): (i64, i64, i64) = transaction.query_row(
        "SELECT (SELECT COUNT(*) FROM photos), (SELECT COUNT(*) FROM versions),
                (SELECT COUNT(*) FROM photos WHERE current_version = id)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if photos != versions || photos != current {
        return Err(CatalogError::Corrupt(
            "library v17: a photo has no first version",
        ));
    }
    transaction.execute_batch(
        "DROP TABLE develop_history;
         DROP TABLE develop_state;
         DROP TABLE preview_cache;
         DROP TABLE collection_photos;
         DROP TABLE lightroom_develop;
         ALTER TABLE develop_state_v17 RENAME TO develop_state;
         ALTER TABLE develop_history_v17 RENAME TO develop_history;
         ALTER TABLE preview_cache_v17 RENAME TO preview_cache;
         ALTER TABLE collection_photos_v17 RENAME TO collection_photos;
         ALTER TABLE lightroom_develop_v17 RENAME TO lightroom_develop;
         CREATE INDEX develop_state_process ON develop_state(process_version);
         CREATE INDEX preview_cache_eviction ON preview_cache(store, kind, last_shown_unix_ms);
         CREATE INDEX collection_photos_version ON collection_photos(version_id);
         CREATE INDEX lightroom_develop_import ON lightroom_develop(import_id);
         CREATE TRIGGER photos_first_version AFTER INSERT ON photos
         WHEN NEW.current_version IS NULL
         BEGIN
             INSERT INTO versions (id, photo_id, name, position, created_unix_ms)
                 VALUES (NEW.id, NEW.id, 'Original', 0, NEW.created_unix_ms);
             UPDATE photos SET current_version = NEW.id WHERE id = NEW.id;
         END;",
    )?;
    Ok(())
}

/// The photo's current version.
pub(crate) fn current_version(
    connection: &Connection,
    photo: &PhotoId,
) -> Result<VersionId, CatalogError> {
    connection
        .prepare_cached("SELECT COALESCE(current_version, id) FROM photos WHERE id = ?1")?
        .query_row([photo.as_str()], |row| row.get::<_, String>(0))
        .optional()?
        .map(VersionId)
        .ok_or_else(|| CatalogError::UnknownPhoto(photo.clone()))
}

/// A version, or [`CatalogError::UnknownVersion`].
pub(crate) fn read_version(
    connection: &Connection,
    id: &VersionId,
) -> Result<Version, CatalogError> {
    connection
        .prepare_cached(
            "SELECT v.id, v.photo_id, v.name, v.position, v.created_unix_ms,
                    COALESCE(p.current_version, p.id) = v.id
             FROM versions v JOIN photos p ON p.id = v.photo_id WHERE v.id = ?1",
        )?
        .query_row([id.as_str()], version_of)
        .optional()?
        .ok_or_else(|| CatalogError::UnknownVersion(id.clone()))
}

pub(crate) fn version_of(row: &rusqlite::Row<'_>) -> rusqlite::Result<Version> {
    Ok(Version {
        id: VersionId(row.get(0)?),
        photo: PhotoId::from_catalog(row.get::<_, String>(1)?),
        name: row.get(2)?,
        position: u32::try_from(row.get::<_, i64>(3)?).unwrap_or(u32::MAX),
        created_unix_ms: row.get(4)?,
        current: row.get(5)?,
    })
}

pub(crate) fn photo_versions(
    connection: &Connection,
    photo: &PhotoId,
) -> Result<Vec<Version>, CatalogError> {
    let mut statement = connection.prepare_cached(
        "SELECT v.id, v.photo_id, v.name, v.position, v.created_unix_ms,
                COALESCE(p.current_version, p.id) = v.id
         FROM versions v JOIN photos p ON p.id = v.photo_id
         WHERE v.photo_id = ?1 ORDER BY v.position, v.created_unix_ms, v.id",
    )?;
    let versions = statement
        .query_map([photo.as_str()], version_of)?
        .collect::<Result<Vec<_>, _>>()?;
    if versions.is_empty() {
        let known: bool = connection
            .prepare_cached("SELECT 1 FROM photos WHERE id = ?1")?
            .exists([photo.as_str()])?;
        if !known {
            return Err(CatalogError::UnknownPhoto(photo.clone()));
        }
    }
    Ok(versions)
}

/// A trimmed, NFC-composed version name, unique among the photo's other
/// versions (ignoring case).
fn checked_name(
    connection: &Connection,
    photo: &PhotoId,
    name: &str,
    except: Option<&VersionId>,
) -> Result<String, CatalogError> {
    let name = ComposingNormalizerBorrowed::new_nfc()
        .normalize(name.trim())
        .into_owned();
    if name.is_empty() {
        return Err(CatalogError::InvalidVersion("a version needs a name"));
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(CatalogError::InvalidVersion("the version name is too long"));
    }
    let key = name_key(&name);
    let taken = photo_versions(connection, photo)?
        .iter()
        .any(|version| Some(&version.id) != except && name_key(&version.name) == key);
    if taken {
        return Err(CatalogError::VersionNameTaken(name));
    }
    Ok(name)
}

/// Writes positions 0, 1, … in `order`, then any of the photo's other
/// versions after them in their stored order.
fn write_order(
    transaction: &Transaction<'_>,
    photo: &PhotoId,
    order: &[VersionId],
) -> Result<(), CatalogError> {
    let mut ids: Vec<VersionId> = order.to_vec();
    for version in photo_versions(transaction, photo)? {
        if !ids.contains(&version.id) {
            ids.push(version.id);
        }
    }
    let mut update = transaction
        .prepare_cached("UPDATE versions SET position = ?3 WHERE id = ?1 AND photo_id = ?2")?;
    for (position, id) in ids.iter().enumerate() {
        update.execute(params![id.as_str(), photo.as_str(), position as i64])?;
    }
    Ok(())
}

fn set_current(
    transaction: &Transaction<'_>,
    photo: &PhotoId,
    version: &VersionId,
) -> Result<(), CatalogError> {
    transaction.execute(
        "UPDATE photos SET current_version = ?2 WHERE id = ?1",
        params![photo.as_str(), version.as_str()],
    )?;
    Ok(())
}

fn read_look_rows(
    connection: &Connection,
    table: &'static str,
    version: &VersionId,
) -> Result<VersionRows, CatalogError> {
    let mut statement = connection.prepare(&format!(
        "SELECT * FROM \"{table}\" WHERE version_id = ?1 ORDER BY 1, 2"
    ))?;
    let columns: Vec<String> = statement
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let width = columns.len();
    let rows = statement
        .query_map([version.as_str()], |row| {
            (0..width)
                .map(|index| row.get::<_, Value>(index))
                .collect::<Result<Vec<_>, _>>()
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(VersionRows {
        table,
        columns,
        rows,
    })
}

/// The version's cache entries whose files no other row uses. Cache keys do
/// not include the version (a new version renders what its source did
/// until edited), so a key can be shared and its file must then stay.
fn version_previews(
    connection: &Connection,
    version: &VersionId,
) -> Result<Vec<CacheEntry>, CatalogError> {
    let mut statement = connection.prepare_cached(
        "SELECT kind, cache_key, pipeline_version, origin, width, height, byte_size,
                source_fingerprint, edit_revision, store
         FROM preview_cache r
         WHERE r.version_id = ?1
           AND NOT EXISTS (
               SELECT 1 FROM preview_cache o
               WHERE o.cache_key = r.cache_key AND o.version_id != ?1
           )
         ORDER BY kind",
    )?;
    let mut rows = statement.query([version.as_str()])?;
    let mut previews = Vec::new();
    while let Some(row) = rows.next()? {
        let kind = match row.get::<_, String>(0)?.as_str() {
            "thumbnail" => PreviewKind::Thumbnail,
            "preview" => PreviewKind::Preview,
            "reference" => PreviewKind::Reference,
            _ => return Err(CatalogError::Corrupt("preview_cache.kind")),
        };
        previews.push(CacheEntry {
            kind,
            storage: Storage::from_sql(&row.get::<_, String>(9)?)?,
            cache_key: row.get(1)?,
            pipeline_version: row.get(2)?,
            origin: PreviewOrigin::from_sql(&row.get::<_, String>(3)?)?,
            width: row.get(4)?,
            height: row.get(5)?,
            byte_size: row.get::<_, i64>(6)?.max(0) as u64,
            source_fingerprint: row.get(7)?,
            edit_revision: row.get(8)?,
        });
    }
    Ok(previews)
}

fn delete_in(
    transaction: &Transaction<'_>,
    id: &VersionId,
) -> Result<DeletedVersion, CatalogError> {
    let version = read_version(transaction, id)?;
    let versions = photo_versions(transaction, &version.photo)?;
    if versions.len() < 2 {
        return Err(CatalogError::InvalidVersion(
            "a photo keeps at least one version; remove the photo instead",
        ));
    }
    let order: Vec<VersionId> = versions.iter().map(|version| version.id.clone()).collect();
    let rows = LOOK_TABLES
        .iter()
        .map(|(table, _)| read_look_rows(transaction, table, id))
        .collect::<Result<Vec<_>, _>>()?;
    let previews = version_previews(transaction, id)?;
    if version.current {
        // The next version in the stack, or the one before the last.
        let index = order.iter().position(|other| other == id).unwrap_or(0);
        let next = order
            .get(index + 1)
            .or_else(|| index.checked_sub(1).and_then(|before| order.get(before)))
            .ok_or(CatalogError::Corrupt("versions"))?;
        set_current(transaction, &version.photo, next)?;
    }
    transaction.execute("DELETE FROM versions WHERE id = ?1", [id.as_str()])?;
    let remaining: Vec<VersionId> = order.iter().filter(|other| *other != id).cloned().collect();
    write_order(transaction, &version.photo, &remaining)?;
    Ok(DeletedVersion {
        version,
        previews,
        order,
        rows,
    })
}

impl Library {
    /// A photo's versions in stack order.
    pub fn versions(&self, photo: &PhotoId) -> Result<Vec<Version>, CatalogError> {
        photo_versions(&self.connection, photo)
    }

    /// One version, or `None` for an unknown id.
    pub fn version(&self, id: &VersionId) -> Result<Option<Version>, CatalogError> {
        match read_version(&self.connection, id) {
            Ok(version) => Ok(Some(version)),
            Err(CatalogError::UnknownVersion(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The photo's current version: the look the grid shows for it, and
    /// what calls taking a [`PhotoId`] for a look act on.
    pub fn current_version(&self, photo: &PhotoId) -> Result<VersionId, CatalogError> {
        current_version(&self.connection, photo)
    }

    /// A new version of `source`'s photo with `source`'s develop settings,
    /// last in the stack, made current. Its history has one step, "Created
    /// from <source>", from neutral settings to those. `name` defaults to
    /// the first free "Version N", N counting from the photo's number of
    /// versions plus one. The new version is in no collection and has no
    /// previews yet. Undo with [`Self::undo_create_version`].
    pub fn create_version(
        &mut self,
        source: &VersionId,
        name: Option<&str>,
    ) -> Result<NewVersion, CatalogError> {
        let transaction = self.connection.transaction()?;
        let source = read_version(&transaction, source)?;
        let photo = source.photo.clone();
        let versions = photo_versions(&transaction, &photo)?;
        let name = match name {
            Some(name) => checked_name(&transaction, &photo, name, None)?,
            None => {
                let keys: Vec<String> = versions
                    .iter()
                    .map(|version| name_key(&version.name))
                    .collect();
                (versions.len() + 1..)
                    .map(|n| format!("Version {n}"))
                    .find(|name| !keys.contains(&name_key(name)))
                    .ok_or(CatalogError::InvalidVersion("no free version name"))?
            }
        };
        let previous_current = current_version(&transaction, &photo)?;
        let id = VersionId(uuid::Uuid::new_v4().to_string());
        let now = unix_time_ms();
        let position = versions
            .iter()
            .map(|version| version.position)
            .max()
            .map_or(0, |last| last.saturating_add(1));
        transaction.execute(
            "INSERT INTO versions (id, photo_id, name, position, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id.as_str(), photo.as_str(), name, i64::from(position), now],
        )?;
        let settings = load_document(
            &transaction,
            &source.id,
            develop_settings::DEFAULT_HISTORY_CAPACITY,
        )?
        .committed()
        .clone();
        let history = EditHistory::from_parts(
            vec![HistoryEntry {
                seq: 1,
                label: format!("Created from {}", source.name),
                before: DevelopSettings::default(),
                after: settings.clone(),
            }],
            1,
            2,
            develop_settings::DEFAULT_HISTORY_CAPACITY,
        )?;
        save_document(
            &transaction,
            &id,
            &EditDocument::new(settings, history),
            now,
        )?;
        set_current(&transaction, &photo, &id)?;
        let version = read_version(&transaction, &id)?;
        transaction.commit()?;
        Ok(NewVersion {
            version,
            previous_current,
        })
    }

    /// Takes back [`Self::create_version`]: deletes the new version and
    /// makes the one current before it current again. Redo with
    /// [`Self::restore_version`].
    pub fn undo_create_version(
        &mut self,
        created: &NewVersion,
    ) -> Result<DeletedVersion, CatalogError> {
        let transaction = self.connection.transaction()?;
        let deleted = delete_in(&transaction, &created.version.id)?;
        if read_version(&transaction, &created.previous_current).is_ok() {
            set_current(
                &transaction,
                &created.version.photo,
                &created.previous_current,
            )?;
        }
        transaction.commit()?;
        Ok(deleted)
    }

    /// Renames a version; returns its previous name, for undo.
    pub fn rename_version(&mut self, id: &VersionId, name: &str) -> Result<String, CatalogError> {
        let transaction = self.connection.transaction()?;
        let version = read_version(&transaction, id)?;
        let name = checked_name(&transaction, &version.photo, name, Some(id))?;
        transaction.execute(
            "UPDATE versions SET name = ?2 WHERE id = ?1",
            params![id.as_str(), name],
        )?;
        transaction.commit()?;
        Ok(version.name)
    }

    /// Makes a version its photo's current one; returns the version that
    /// was current, for undo.
    pub fn make_current(&mut self, id: &VersionId) -> Result<VersionId, CatalogError> {
        let transaction = self.connection.transaction()?;
        let version = read_version(&transaction, id)?;
        let previous = current_version(&transaction, &version.photo)?;
        set_current(&transaction, &version.photo, id)?;
        transaction.commit()?;
        Ok(previous)
    }

    /// Puts a photo's versions in `order`, which must hold each of them
    /// once; returns the order before, for undo.
    pub fn reorder_versions(
        &mut self,
        photo: &PhotoId,
        order: &[VersionId],
    ) -> Result<Vec<VersionId>, CatalogError> {
        let transaction = self.connection.transaction()?;
        let before: Vec<VersionId> = photo_versions(&transaction, photo)?
            .into_iter()
            .map(|version| version.id)
            .collect();
        let mut sorted_before = before.clone();
        sorted_before.sort();
        let mut sorted_order = order.to_vec();
        sorted_order.sort();
        if sorted_before != sorted_order {
            return Err(CatalogError::InvalidVersion(
                "the new order must hold each of the photo's versions once",
            ));
        }
        write_order(&transaction, photo, order)?;
        transaction.commit()?;
        Ok(before)
    }

    /// Deletes a version from the catalog. The file and the photo's shared
    /// metadata are untouched, and the last version cannot be deleted
    /// (remove the photo instead). When it was current, the next version
    /// in the stack (or else the one before) becomes current. Returns what
    /// [`Self::restore_version`] needs, and the previews whose files are no
    /// longer needed.
    pub fn delete_version(&mut self, id: &VersionId) -> Result<DeletedVersion, CatalogError> {
        let transaction = self.connection.transaction()?;
        let deleted = delete_in(&transaction, id)?;
        transaction.commit()?;
        Ok(deleted)
    }

    /// Puts back a deleted version under its id, with its name, place in
    /// the stack, develop settings and history, collection places and
    /// Lightroom develop reports, current again if it was. A collection or
    /// import deleted since is left out. Its previews render again.
    pub fn restore_version(&mut self, deleted: &DeletedVersion) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        let version = &deleted.version;
        let known: bool = transaction
            .prepare_cached("SELECT 1 FROM photos WHERE id = ?1")?
            .exists([version.photo.as_str()])?;
        if !known {
            return Err(CatalogError::UnknownPhoto(version.photo.clone()));
        }
        if read_version(&transaction, &version.id).is_ok() {
            return Err(CatalogError::InvalidVersion("the version is already there"));
        }
        transaction.execute(
            "INSERT INTO versions (id, photo_id, name, position, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                version.id.as_str(),
                version.photo.as_str(),
                version.name,
                i64::from(version.position),
                version.created_unix_ms
            ],
        )?;
        for rows in &deleted.rows {
            let skippable = LOOK_TABLES
                .iter()
                .any(|(table, skip)| *table == rows.table && *skip);
            let columns = rows
                .columns
                .iter()
                .map(|column| format!("\"{column}\""))
                .collect::<Vec<_>>()
                .join(", ");
            let placeholders = (1..=rows.columns.len())
                .map(|index| format!("?{index}"))
                .collect::<Vec<_>>()
                .join(", ");
            let mut insert = transaction.prepare(&format!(
                "INSERT INTO \"{}\" ({columns}) VALUES ({placeholders})",
                rows.table
            ))?;
            for row in &rows.rows {
                match insert.execute(params_from_iter(row.iter())) {
                    Ok(_) => {}
                    Err(_) if skippable => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        write_order(&transaction, &version.photo, &deleted.order)?;
        if version.current {
            set_current(&transaction, &version.photo, &version.id)?;
        }
        transaction.commit()?;
        Ok(())
    }
}
