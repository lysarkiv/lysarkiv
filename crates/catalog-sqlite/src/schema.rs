//! Forward-only schema migrations for the unified catalog, plus the
//! pre-migration backup.
//!
//! Each component records its own version in `catalog_components`; SQLite's
//! `user_version` is left alone so a catalog/preview spike database keeps its
//! own number. Components migrate in order:
//!
//! - `develop` v1: `photos` (stable id per source path), `develop_state`, and
//!   `develop_history`, plus the one-time import of the spike's exposure.
//! - `library` v1: library roots, folders, scans, the full `photos` asset row
//!   (file identity, availability, index state, culling), normalized capture
//!   metadata, and the preview-cache index. It rebuilds `photos` in place so
//!   every existing photo id, and therefore every saved edit, is kept.
//! - `library` v2: the in-camera aspect ratio on `photo_metadata` (#87), so
//!   thumbnails and stand-ins can show the default crop. The migration only
//!   adds columns; the indexer re-reads photos whose metadata an older
//!   extractor wrote in the background, as their folders are scanned, and
//!   they stay indexed with their metadata and thumbnail until then.
//! - `library` v3: `photo_metadata.details_json` (#191), the full read-only
//!   metadata (EXIF, the Fujifilm recipe, IPTC, XMP and an existing sidecar)
//!   as a `photo-metadata` JSON document, outside the grid's row query. Like
//!   v2 it only adds a column; the indexer's extractor version 3 re-reads
//!   existing photos in the background, and until then they show their
//!   normalized metadata without the details.
//! - `library` v4: catalog-side descriptive metadata editing (#191, phase 2).
//!   `photo_metadata.descriptive_json` holds the file's own descriptive
//!   fields (sidecar over embedded) apart from the details, so grid rows,
//!   search and the Info panel's editor read them without decoding the
//!   whole document; the migration backfills it from `details_json`. The
//!   new `photo_descriptive_edits` table holds the user's overrides of
//!   title, caption, keywords, creator, copyright and location as a
//!   `photo-metadata` JSON document. Edits are never written into the
//!   originals and survive re-indexing.
//! - `library` v5: Lightroom catalog import (#185, phase 1).
//!   `lightroom_imports` logs each import (the catalog it read, the conflict
//!   policy, a JSON summary of the dry-run report, and whether it was
//!   undone); `lightroom_links` ties a photo to the Lightroom image it was
//!   matched with (the catalog's local and global image ids, the path the
//!   catalog recorded, the keyword paths and collections), which phase 2's
//!   reference previews look up. Schema only; existing photos are unchanged.
//! - `library` v6: Lightroom reference previews (#185, phase 2).
//!   `preview_cache` is rebuilt to also accept the kind `reference` and the
//!   origin `lightroom`: a photo's rendering from Lightroom's preview cache,
//!   extracted once into this app's cache and recorded here like the
//!   thumbnails. Every existing row is copied unchanged.
//! - `library` v8: collections (#228, step 1). `collections` holds the
//!   tree of collection sets, collections, smart collections (later) and
//!   the one Quick Collection, which the migration creates;
//!   `collection_photos` holds the hand-picked members. The keyword tree's
//!   tables (`keywords`, `photo_keywords`, `photos.keywords_origin`) and
//!   `lightroom_items` are created empty with it, so #228's later steps do
//!   not split the version; nothing is moved into them yet. v7 belongs to
//!   #227 (volumes); the migrations are independent, so a v6 catalog runs
//!   whichever of them it lacks.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use develop_settings::{DevelopSettings, SETTINGS_SCHEMA_VERSION};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::{CatalogError, unix_time_ms};

/// The version of the `develop` component schema written by this build.
pub const DEVELOP_COMPONENT_VERSION: i64 = 1;
/// The version of the `library` component schema written by this build.
pub const LIBRARY_COMPONENT_VERSION: i64 = 8;
/// How many pre-migration backups are kept next to a catalog.
pub const RETAINED_BACKUPS: usize = 5;

pub(crate) const DEVELOP_COMPONENT: &str = "develop";
pub(crate) const LIBRARY_COMPONENT: &str = "library";

struct Migration {
    component: &'static str,
    version: i64,
    apply: fn(&Transaction<'_>) -> Result<(), CatalogError>,
    /// Rebuilds a table that others reference, so foreign keys are checked
    /// after the transaction's schema changes rather than during them.
    rebuilds_tables: bool,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        component: DEVELOP_COMPONENT,
        version: 1,
        apply: develop_v1,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 1,
        apply: library_v1,
        rebuilds_tables: true,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 2,
        apply: library_v2,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 3,
        apply: library_v3,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 4,
        apply: library_v4,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 5,
        apply: library_v5,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 6,
        apply: library_v6,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 8,
        apply: library_v8,
        rebuilds_tables: false,
    },
];

/// Brings every component up to this build's version. Refuses a database
/// written by a newer build. Before changing a catalog that already holds
/// data, copies it to a timestamped backup next to `path`.
pub(crate) fn migrate(connection: &mut Connection, path: &Path) -> Result<(), CatalogError> {
    // Connections in this process (the indexer and the editor, say) migrate
    // one at a time, so a later one finds nothing pending and neither backs
    // up a catalog that the other has only just created. Other processes are
    // handled by the immediate transactions below.
    static MIGRATING: Mutex<()> = Mutex::new(());
    let _migrating = MIGRATING.lock().unwrap_or_else(PoisonError::into_inner);
    // `IF NOT EXISTS` is decided against the schema seen when the statement
    // runs; holding the write lock makes that the latest schema.
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS catalog_components (
             component TEXT PRIMARY KEY,
             version INTEGER NOT NULL CHECK (version >= 1)
         ) WITHOUT ROWID;",
    )?;
    for (component, supported) in [
        (DEVELOP_COMPONENT, DEVELOP_COMPONENT_VERSION),
        (LIBRARY_COMPONENT, LIBRARY_COMPONENT_VERSION),
    ] {
        let found = component_version(&transaction, component)?;
        if found > supported {
            return Err(CatalogError::NewerSchema {
                component,
                found,
                supported,
            });
        }
    }
    let pending = pending_migrations(&transaction)?;
    let holds_data = holds_data(&transaction)?;
    transaction.commit()?;
    let Some(first) = pending.first() else {
        return Ok(());
    };
    if holds_data {
        backup(connection, path, first)?;
    }
    for migration in pending {
        run(connection, migration)?;
    }
    Ok(())
}

fn pending_migrations(connection: &Connection) -> Result<Vec<&'static Migration>, CatalogError> {
    let mut pending = Vec::new();
    for migration in MIGRATIONS {
        if component_version(connection, migration.component)? < migration.version {
            pending.push(migration);
        }
    }
    Ok(pending)
}

fn run(connection: &mut Connection, migration: &Migration) -> Result<(), CatalogError> {
    if migration.rebuilds_tables {
        // Must be set outside a transaction; restored below either way.
        connection.pragma_update(None, "foreign_keys", false)?;
    }
    let result = (|| {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Another connection may have migrated while this one waited.
        if component_version(&transaction, migration.component)? >= migration.version {
            return Ok(());
        }
        (migration.apply)(&transaction)?;
        if migration.rebuilds_tables {
            let violations: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM pragma_foreign_key_check",
                [],
                |row| row.get(0),
            )?;
            if violations != 0 {
                return Err(CatalogError::Corrupt("foreign keys after migration"));
            }
        }
        set_component_version(&transaction, migration.component, migration.version)?;
        transaction.commit()?;
        Ok(())
    })();
    if migration.rebuilds_tables {
        connection.pragma_update(None, "foreign_keys", true)?;
    }
    result
}

/// Whether the database has anything worth backing up: any table other than
/// the (possibly just created) component registry.
fn holds_data(connection: &Connection) -> Result<bool, CatalogError> {
    let tables: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_schema
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name != 'catalog_components'",
        [],
        |row| row.get(0),
    )?;
    Ok(tables > 0)
}

/// Writes a consistent copy of the catalog (including WAL contents) with
/// `VACUUM INTO`, then prunes all but the newest [`RETAINED_BACKUPS`].
fn backup(connection: &Connection, path: &Path, next: &Migration) -> Result<PathBuf, CatalogError> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| CatalogError::NonUtf8Path(path.to_path_buf()))?;
    let prefix = format!("{file_name}.backup-");
    let stem = format!(
        "{prefix}{:013}-before-{}-v{}",
        unix_time_ms(),
        next.component,
        next.version
    );
    // Another process may be backing up the same catalog in the same
    // millisecond; `VACUUM INTO` refuses an existing file.
    let mut attempt = 1;
    let target = loop {
        let target = match attempt {
            1 => path.with_file_name(&stem),
            _ => path.with_file_name(format!("{stem}-{attempt}")),
        };
        let target_text = target
            .to_str()
            .ok_or_else(|| CatalogError::NonUtf8Path(target.clone()))?;
        match connection.execute("VACUUM INTO ?1", [target_text]) {
            Ok(_) => break target,
            Err(_) if attempt < 10 && target.exists() => attempt += 1,
            Err(error) => return Err(error.into()),
        }
    };
    let backups = catalog_backups(path)?;
    let excess = backups.len().saturating_sub(RETAINED_BACKUPS);
    for old in &backups[..excess] {
        let _ = std::fs::remove_file(old);
    }
    Ok(target)
}

/// Lists the pre-migration backups kept next to `catalog`, oldest first.
pub fn catalog_backups(catalog: &Path) -> std::io::Result<Vec<PathBuf>> {
    let Some(file_name) = catalog.file_name().and_then(|name| name.to_str()) else {
        return Ok(Vec::new());
    };
    let prefix = format!("{file_name}.backup-");
    let directory = catalog
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut backups: Vec<PathBuf> = std::fs::read_dir(directory)?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix))
        })
        .map(|entry| entry.path())
        .collect();
    backups.sort();
    Ok(backups)
}

fn develop_v1(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "CREATE TABLE photos (
             id TEXT PRIMARY KEY,
             source_path TEXT NOT NULL UNIQUE,
             created_unix_ms INTEGER NOT NULL
         ) WITHOUT ROWID;
         CREATE TABLE develop_state (
             photo_id TEXT PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
             settings_json TEXT NOT NULL,
             schema_version INTEGER NOT NULL CHECK (schema_version >= 1),
             process_version INTEGER NOT NULL CHECK (process_version >= 1),
             history_cursor INTEGER NOT NULL CHECK (history_cursor >= 0),
             history_next_seq INTEGER NOT NULL CHECK (history_next_seq >= 1),
             updated_unix_ms INTEGER NOT NULL
         ) WITHOUT ROWID;
         CREATE INDEX develop_state_process ON develop_state(process_version);
         CREATE TABLE develop_history (
             photo_id TEXT NOT NULL
                 REFERENCES develop_state(photo_id) ON DELETE CASCADE,
             seq INTEGER NOT NULL CHECK (seq >= 1),
             label TEXT NOT NULL,
             before_json TEXT NOT NULL,
             after_json TEXT NOT NULL,
             created_unix_ms INTEGER NOT NULL,
             PRIMARY KEY (photo_id, seq)
         ) WITHOUT ROWID;",
    )?;
    import_legacy_exposure(transaction)
}

/// Forward-only import of the catalog/preview spike's schema-4 exposure
/// column (`edit_state.exposure_ev`, keyed by `assets.id`). Each real asset
/// with a stored exposure becomes a photo with the same id and path, and its
/// value becomes a current-schema settings document under the process that
/// rendered it. The legacy tables are read, never modified, and the import
/// runs once, as part of creating the `develop` component.
fn import_legacy_exposure(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    if !has_columns(transaction, "edit_state", &["asset_id", "exposure_ev"])?
        || !has_columns(transaction, "assets", &["id", "source_path", "synthetic"])?
    {
        return Ok(());
    }
    let legacy: Vec<(String, String, f64)> = {
        let mut statement = transaction.prepare(
            "SELECT a.id, a.source_path, e.exposure_ev
             FROM edit_state e JOIN assets a ON a.id = e.asset_id
             WHERE a.synthetic = 0 AND e.exposure_ev IS NOT NULL
             ORDER BY a.id",
        )?;
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?
    };
    let now = unix_time_ms();
    for (id, source_path, exposure_ev) in legacy {
        let settings = DevelopSettings::from_legacy_exposure_ev(exposure_ev)?;
        transaction.execute(
            "INSERT OR IGNORE INTO photos (id, source_path, created_unix_ms)
             VALUES (?1, ?2, ?3)",
            params![id, source_path, now],
        )?;
        transaction.execute(
            "INSERT INTO develop_state (
                 photo_id, settings_json, schema_version, process_version,
                 history_cursor, history_next_seq, updated_unix_ms
             )
             SELECT id, ?2, ?3, ?4, 0, 1, ?5 FROM photos WHERE id = ?1",
            params![
                id,
                settings.encode(),
                SETTINGS_SCHEMA_VERSION,
                settings.process_version.number(),
                now,
            ],
        )?;
    }
    Ok(())
}

/// The library schema. `photos` is rebuilt (the standard create-copy-drop-
/// rename procedure) so its new columns get real constraints; ids are copied
/// verbatim, so `develop_state` keeps pointing at the same photos.
fn library_v1(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "CREATE TABLE library_roots (
             id INTEGER PRIMARY KEY,
             path TEXT NOT NULL UNIQUE,
             added_unix_ms INTEGER NOT NULL,
             last_opened_unix_ms INTEGER NOT NULL
         );
         CREATE INDEX library_roots_recent ON library_roots(last_opened_unix_ms);
         CREATE TABLE folders (
             id INTEGER PRIMARY KEY,
             path TEXT NOT NULL UNIQUE
         );
         CREATE TABLE scans (
             id INTEGER PRIMARY KEY,
             root_id INTEGER NOT NULL REFERENCES library_roots(id) ON DELETE CASCADE,
             started_unix_ms INTEGER NOT NULL,
             finished_unix_ms INTEGER,
             outcome TEXT CHECK (
                 outcome IN ('completed', 'cancelled', 'failed', 'root-offline')
             ),
             discovered INTEGER NOT NULL DEFAULT 0 CHECK (discovered >= 0),
             indexed INTEGER NOT NULL DEFAULT 0 CHECK (indexed >= 0),
             failed INTEGER NOT NULL DEFAULT 0 CHECK (failed >= 0)
         );
         CREATE INDEX scans_root ON scans(root_id, id);
         CREATE TABLE photos_library_v1 (
             id TEXT PRIMARY KEY,
             source_path TEXT NOT NULL UNIQUE,
             folder_id INTEGER NOT NULL REFERENCES folders(id),
             file_name TEXT NOT NULL,
             format TEXT NOT NULL,
             byte_size INTEGER CHECK (byte_size >= 0),
             modified_ns INTEGER,
             change_token TEXT,
             fingerprint TEXT,
             availability TEXT NOT NULL DEFAULT 'online'
                 CHECK (availability IN ('online', 'offline')),
             index_state TEXT NOT NULL DEFAULT 'pending'
                 CHECK (index_state IN ('pending', 'indexed', 'unsupported', 'failed')),
             index_message TEXT,
             indexed_unix_ms INTEGER,
             seen_scan INTEGER REFERENCES scans(id) ON DELETE SET NULL,
             flag INTEGER NOT NULL DEFAULT 0 CHECK (flag IN (-1, 0, 1)),
             rating INTEGER NOT NULL DEFAULT 0 CHECK (rating BETWEEN 0 AND 5),
             color_label INTEGER NOT NULL DEFAULT 0 CHECK (color_label BETWEEN 0 AND 5),
             culled_unix_ms INTEGER,
             created_unix_ms INTEGER NOT NULL
         ) WITHOUT ROWID;
         CREATE TABLE photo_metadata (
             photo_id TEXT PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
             extractor_version INTEGER NOT NULL CHECK (extractor_version >= 1),
             capture_time TEXT,
             capture_utc_offset TEXT,
             make TEXT,
             model TEXT,
             lens TEXT,
             iso INTEGER CHECK (iso > 0),
             f_number REAL CHECK (f_number > 0),
             exposure_time_num INTEGER CHECK (exposure_time_num > 0),
             exposure_time_den INTEGER CHECK (exposure_time_den > 0),
             focal_length_mm REAL CHECK (focal_length_mm > 0),
             orientation INTEGER NOT NULL DEFAULT 1 CHECK (orientation BETWEEN 1 AND 8),
             width INTEGER CHECK (width > 0),
             height INTEGER CHECK (height > 0)
         ) WITHOUT ROWID;
         CREATE INDEX photo_metadata_capture ON photo_metadata(capture_time);
         CREATE INDEX photo_metadata_camera ON photo_metadata(make, model);
         CREATE TABLE preview_cache (
             photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             kind TEXT NOT NULL CHECK (kind IN ('thumbnail', 'preview')),
             cache_key TEXT NOT NULL,
             pipeline_version INTEGER NOT NULL CHECK (pipeline_version >= 1),
             origin TEXT NOT NULL CHECK (origin IN ('embedded', 'developed')),
             encoding TEXT NOT NULL CHECK (encoding IN ('jpeg')),
             width INTEGER NOT NULL CHECK (width > 0),
             height INTEGER NOT NULL CHECK (height > 0),
             byte_size INTEGER NOT NULL CHECK (byte_size >= 0),
             source_fingerprint TEXT NOT NULL,
             edit_revision TEXT,
             created_unix_ms INTEGER NOT NULL,
             PRIMARY KEY (photo_id, kind)
         ) WITHOUT ROWID;",
    )?;

    let existing: Vec<(String, String, i64)> = {
        let mut statement = transaction
            .prepare("SELECT id, source_path, created_unix_ms FROM photos ORDER BY id")?;
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?
    };
    let mut folders = HashMap::new();
    for (id, source_path, created) in existing {
        let path = Path::new(&source_path);
        let folder = folder_id(transaction, &mut folders, parent_text(path))?;
        transaction.execute(
            "INSERT INTO photos_library_v1 (
                 id, source_path, folder_id, file_name, format, created_unix_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                source_path,
                folder,
                file_name_text(path),
                format_of(path),
                created
            ],
        )?;
    }
    transaction.execute_batch(
        "DROP TABLE photos;
         ALTER TABLE photos_library_v1 RENAME TO photos;
         CREATE INDEX photos_folder ON photos(folder_id, file_name);
         CREATE INDEX photos_seen ON photos(seen_scan);
         CREATE INDEX photos_rating_flag ON photos(rating, flag);
         CREATE INDEX photos_color_label ON photos(color_label);
         CREATE INDEX photos_unreviewed ON photos(culled_unix_ms) WHERE culled_unix_ms IS NULL;",
    )?;
    Ok(())
}

/// The folder row for `path`, created if needed. `cache` avoids a lookup per
/// photo within one transaction.
pub(crate) fn folder_id(
    transaction: &Transaction<'_>,
    cache: &mut HashMap<String, i64>,
    path: &str,
) -> Result<i64, rusqlite::Error> {
    if let Some(id) = cache.get(path) {
        return Ok(*id);
    }
    transaction.execute(
        "INSERT INTO folders (path) VALUES (?1) ON CONFLICT(path) DO NOTHING",
        [path],
    )?;
    let id = transaction.query_row("SELECT id FROM folders WHERE path = ?1", [path], |row| {
        row.get(0)
    })?;
    cache.insert(path.to_owned(), id);
    Ok(id)
}

pub(crate) fn parent_text(path: &Path) -> &str {
    path.parent()
        .and_then(|parent| parent.to_str())
        .unwrap_or_default()
}

pub(crate) fn file_name_text(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

/// Adds the in-camera aspect (`width:height` of the stored frame; both or
/// neither). Schema only, so opening the catalog never touches originals:
/// the indexer re-reads the aspect in the background, because the stored
/// metadata's extractor version is older than its own.
fn library_v2(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "ALTER TABLE photo_metadata ADD COLUMN aspect_width INTEGER CHECK (aspect_width > 0);
         ALTER TABLE photo_metadata ADD COLUMN aspect_height INTEGER CHECK (aspect_height > 0);",
    )?;
    Ok(())
}

fn library_v3(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch("ALTER TABLE photo_metadata ADD COLUMN details_json TEXT;")?;
    Ok(())
}

fn library_v4(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "ALTER TABLE photo_metadata ADD COLUMN descriptive_json TEXT;
         CREATE TABLE photo_descriptive_edits (
             photo_id TEXT PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
             edits_json TEXT NOT NULL,
             updated_unix_ms INTEGER NOT NULL
         ) WITHOUT ROWID;",
    )?;
    let documents: Vec<(String, String)> = {
        let mut statement = transaction.prepare(
            "SELECT photo_id, details_json FROM photo_metadata WHERE details_json IS NOT NULL",
        )?;
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    let mut update = transaction
        .prepare("UPDATE photo_metadata SET descriptive_json = ?2 WHERE photo_id = ?1")?;
    for (id, json) in documents {
        let descriptive = photo_metadata::PhotoDetails::decode(&json)
            .map(|details| details.descriptive())
            .filter(|descriptive| !descriptive.is_empty());
        if let Some(descriptive) = descriptive {
            update.execute(params![id, descriptive.encode()])?;
        }
    }
    Ok(())
}

/// Lightroom catalog imports and the photo ↔ Lightroom image links (#185).
fn library_v5(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "CREATE TABLE lightroom_imports (
             id INTEGER PRIMARY KEY,
             catalog_path TEXT NOT NULL,
             catalog_id TEXT,
             policy TEXT NOT NULL,
             summary_json TEXT NOT NULL,
             imported_unix_ms INTEGER NOT NULL,
             undone_unix_ms INTEGER
         );
         CREATE TABLE lightroom_links (
             photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             catalog_path TEXT NOT NULL,
             import_id INTEGER NOT NULL REFERENCES lightroom_imports(id),
             image_id INTEGER NOT NULL,
             image_uuid TEXT NOT NULL,
             lightroom_path TEXT NOT NULL,
             keyword_paths_json TEXT NOT NULL DEFAULT '[]',
             collections_json TEXT NOT NULL DEFAULT '[]',
             PRIMARY KEY (photo_id, catalog_path)
         ) WITHOUT ROWID;
         CREATE INDEX lightroom_links_image ON lightroom_links(catalog_path, image_id);
         CREATE INDEX lightroom_links_import ON lightroom_links(import_id);",
    )?;
    Ok(())
}

/// Rebuilds `preview_cache` with the `reference` kind and the `lightroom`
/// origin allowed. No other table references it.
fn library_v6(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "CREATE TABLE preview_cache_v6 (
             photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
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
             PRIMARY KEY (photo_id, kind)
         ) WITHOUT ROWID;
         INSERT INTO preview_cache_v6 (
             photo_id, kind, cache_key, pipeline_version, origin, encoding, width, height,
             byte_size, source_fingerprint, edit_revision, created_unix_ms
         )
         SELECT photo_id, kind, cache_key, pipeline_version, origin, encoding, width, height,
                byte_size, source_fingerprint, edit_revision, created_unix_ms
         FROM preview_cache;
         DROP TABLE preview_cache;
         ALTER TABLE preview_cache_v6 RENAME TO preview_cache;",
    )?;
    Ok(())
}

fn library_v8(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "CREATE TABLE collections (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             uuid TEXT NOT NULL UNIQUE,
             parent_id INTEGER REFERENCES collections(id) ON DELETE CASCADE,
             kind TEXT NOT NULL CHECK (kind IN ('set', 'collection', 'smart', 'quick')),
             name TEXT NOT NULL,
             name_key TEXT NOT NULL,
             position INTEGER,
             offline INTEGER NOT NULL DEFAULT 0 CHECK (offline IN (0, 1)),
             rules_json TEXT,
             created_unix_ms INTEGER NOT NULL,
             updated_unix_ms INTEGER NOT NULL
         );
         CREATE UNIQUE INDEX collections_sibling
             ON collections(COALESCE(parent_id, 0), name_key);
         CREATE UNIQUE INDEX collections_quick ON collections(kind) WHERE kind = 'quick';
         CREATE INDEX collections_parent ON collections(parent_id);
         CREATE TABLE collection_photos (
             collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
             photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             added_unix_ms INTEGER NOT NULL,
             position INTEGER,
             PRIMARY KEY (collection_id, photo_id)
         ) WITHOUT ROWID;
         CREATE INDEX collection_photos_photo ON collection_photos(photo_id);
         CREATE TABLE keywords (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             uuid TEXT NOT NULL UNIQUE,
             parent_id INTEGER REFERENCES keywords(id) ON DELETE CASCADE,
             name TEXT NOT NULL,
             name_key TEXT NOT NULL,
             synonyms_json TEXT NOT NULL DEFAULT '[]',
             export INTEGER NOT NULL DEFAULT 1,
             export_parents INTEGER NOT NULL DEFAULT 1,
             export_synonyms INTEGER NOT NULL DEFAULT 1,
             created_unix_ms INTEGER NOT NULL
         );
         CREATE UNIQUE INDEX keywords_sibling ON keywords(COALESCE(parent_id, 0), name_key);
         CREATE TABLE photo_keywords (
             photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             keyword_id INTEGER NOT NULL REFERENCES keywords(id) ON DELETE CASCADE,
             PRIMARY KEY (photo_id, keyword_id)
         ) WITHOUT ROWID;
         CREATE INDEX photo_keywords_keyword ON photo_keywords(keyword_id, photo_id);
         ALTER TABLE photos ADD COLUMN keywords_origin TEXT NOT NULL DEFAULT 'file'
             CHECK (keywords_origin IN ('file', 'catalog'));
         CREATE TABLE lightroom_items (
             catalog_path TEXT NOT NULL,
             kind TEXT NOT NULL CHECK (kind IN ('collection', 'keyword')),
             lightroom_key TEXT NOT NULL,
             local_id INTEGER NOT NULL,
             PRIMARY KEY (catalog_path, kind, lightroom_key)
         ) WITHOUT ROWID;",
    )?;
    let now = unix_time_ms();
    transaction.execute(
        "INSERT INTO collections (uuid, parent_id, kind, name, name_key, created_unix_ms, updated_unix_ms)
         VALUES (?1, NULL, 'quick', ?2, ?3, ?4, ?4)",
        params![
            uuid::Uuid::new_v4().to_string(),
            crate::collections::QUICK_COLLECTION_NAME,
            crate::collections::name_key(crate::collections::QUICK_COLLECTION_NAME),
            now
        ],
    )?;
    Ok(())
}

/// The lower-cased extension, which is the catalog's format label.
pub(crate) fn format_of(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn has_columns(
    transaction: &Transaction<'_>,
    table: &str,
    columns: &[&str],
) -> Result<bool, rusqlite::Error> {
    let mut statement = transaction.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let present: HashSet<String> = statement
        .query_map([table], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(columns.iter().all(|column| present.contains(*column)))
}

pub(crate) fn component_version(
    connection: &Connection,
    component: &str,
) -> Result<i64, rusqlite::Error> {
    Ok(connection
        .query_row(
            "SELECT version FROM catalog_components WHERE component = ?1",
            [component],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

fn set_component_version(
    transaction: &Transaction<'_>,
    component: &str,
    version: i64,
) -> Result<(), rusqlite::Error> {
    transaction.execute(
        "INSERT INTO catalog_components (component, version) VALUES (?1, ?2)
         ON CONFLICT(component) DO UPDATE SET version = excluded.version",
        params![component, version],
    )?;
    Ok(())
}
