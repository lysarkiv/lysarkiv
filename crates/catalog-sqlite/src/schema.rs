//! Forward-only schema migrations for the unified catalog, plus the
//! pre-migration backup.
//!
//! Each component records its own version in `catalog_components`; SQLite's
//! `user_version` is left alone so the database of an earlier
//! catalog/preview experiment keeps its own number. Components migrate in
//! order:
//!
//! - `develop` v1: `photos` (stable id per source path), `develop_state`, and
//!   `develop_history`, plus the one-time import of that experiment's exposure.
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
//! - `library` v7: volumes (#227, step 1). The new `volumes` table records
//!   each disk or share the catalog's folders live on and how to recognise
//!   it wherever it mounts. `library_roots`, `folders`, `scans` and `photos`
//!   are rebuilt (keeping every id) so a folder is `(volume, path relative
//!   to the volume)` and a photo `(folder, file name)`; their absolute paths
//!   stay as derived, non-unique columns. A photo's stored availability is
//!   only what a scan saw (`online` or `missing`); "offline" is derived from
//!   its volume's state, so a volume coming and going writes no photo row.
//!   See [`library_v7_volumes`].
//! - `library` v8: collections (#228, step 1). `collections` holds the
//!   tree of collection sets, collections, smart collections (later) and
//!   the one Quick Collection, which the migration creates;
//!   `collection_photos` holds the hand-picked members. The keyword tree's
//!   tables (`keywords`, `photo_keywords`, `photos.keywords_origin`) and
//!   `lightroom_items` are created empty with it, so #228's later steps do
//!   not split the version; nothing is moved into them yet. It applies on
//!   top of v7's rebuilt `photos`.
//! - `library` v9: the keyword tree (#228, step 2). Every photo's effective
//!   keywords (the catalog edit's list if it has one, otherwise the file's)
//!   move into `keywords` and `photo_keywords`, placed where the file's
//!   hierarchical keywords say (see [`library_v9`]); a photo whose keywords
//!   were edited here gets `keywords_origin = 'catalog'`. The keywords are
//!   removed from `photo_descriptive_edits` (rows left empty are deleted),
//!   so the tree is the one place that holds them. `keywords_name` indexes
//!   names anywhere in the tree. `lightroom_links` is not touched.
//! - `library` v10: offline previews (#227, step 3). Each volume gets a
//!   preview policy (`none`, `viewed`, `selected` or `all`) and the rules
//!   for `selected` (`preview_rules_json`, picked only by default);
//!   `folders.offline` holds the Available Offline (`pin`) and Not Offline
//!   (`exclude`) marks; `preview_cache` records where each image lives
//!   (`store`: the purgeable `cache` or the `durable` store beside the
//!   catalog), when a preview was last shown (for the budget's
//!   least-recently-shown eviction) and whether a developed one is `stale`;
//!   `library_settings` holds catalog-wide settings such as the budget.
//!   Schema only: moving thumbnails into the durable store is a file
//!   operation done in the background after launch.
//! - `library` v11: missing photos and relinking (#227, step 4). An index
//!   on `photos(file_name, byte_size)` lets a scan look for the other half
//!   of a move in one indexed query, and `move_candidates` stores the moves
//!   detected (a missing photo and an online, work-free photo with the
//!   same name, size, fingerprint and capture time), so proposals survive
//!   a restart and a dismissed one is not proposed again. Schema only.
//! - `library` v12: photo imports (#305). `imports` logs each File ▸
//!   Import Photos… run (add in place or copy, its source and
//!   destination) and `import_photos` the photos it catalogued, so
//!   CATALOG's Previous Import survives a relaunch. Schema only.
//! - `library` v13: import exclusions (#305). `import_excluded` keeps what
//!   an Add import left unchecked (a file) or did not list (a subfolder,
//!   without Include Subfolders) under its volume, so a later scan or sync
//!   of the folder does not catalogue it after all. Schema only.
//! - `library` v14: Lightroom develop settings (#319). `lightroom_develop`
//!   keeps, per photo and import, the report of the develop settings an
//!   import carried (and those it did not), the develop history step the
//!   photo was at once imported (-1 before any), and the mean ΔE of this app's render against Lightroom's
//!   reference preview once measured. Schema only.
//! - `library` v15: removal exclusions (#316). `import_excluded.origin`
//!   tells an import's exclusion (`import`) from the one Remove from
//!   Catalog leaves on a photo's file (`removal`). Adding or opening a
//!   folder again lets only the import's in; a removed photo's file comes
//!   back through Undo, or by checking it in Import. Existing rows are
//!   `import`. Schema only.
//! - `library` v16: sidecar read stamps and a persisted first-index
//!   file-culling import choice (#191). Existing photos do not adopt culling.
//! - `library` v17: versions of a photo (#320). `versions` holds each
//!   photo's named looks and `photos.current_version` the one shown; each
//!   photo gets one version, `Original`, with the photo's own id. The five
//!   tables that hold a look (`develop_state`, `develop_history`,
//!   `preview_cache`, `collection_photos`, `lightroom_develop`) are rebuilt
//!   to key on `version_id`, every row copied unchanged, with row counts
//!   checked. A trigger gives each new photo row its first version. See
//!   [`crate::versions::migrate`].
//! - `library` v18: the last sidecar this app wrote to each photo, and the
//!   photos whose sidecar still waits to be saved (#191).
//! - `library` v19: records for restoring deleted photos on shares, and
//!   IDs that undo must not restore after permanent deletion (#372).
//! - `library` v20: `catalog_changes.rule_inputs`, raised by triggers on
//!   every change to a table smart collection rules read, so the smart
//!   counts follow those changes and not every commit (#518). See
//!   [`crate::rule_inputs`]. Schema only.
//! - `library` v21: drives on the old trial default, *Selected*, move to
//!   *As viewed*, the default for new drives since #526. *None* and *All*
//!   stay. Data only.
//! - `library` v22: the `photos` and `library_roots` update triggers of
//!   v20 leave `rule_inputs` alone when an update changes only scan
//!   bookkeeping (`seen_scan`, `last_opened_unix_ms`), so rescanning unchanged files no longer recounts every
//!   smart collection. See [`crate::rule_inputs::SCAN_BOOKKEEPING`].
//!   Schema only.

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
pub const LIBRARY_COMPONENT_VERSION: i64 = 22;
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
        version: 7,
        apply: library_v7_volumes,
        rebuilds_tables: true,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 8,
        apply: library_v8,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 9,
        apply: library_v9,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 10,
        apply: library_v10_previews,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 11,
        apply: library_v11,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 12,
        apply: library_v12_imports,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 13,
        apply: library_v13_import_exclusions,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 14,
        apply: library_v14_lightroom_develop,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 15,
        apply: library_v15_removal_exclusions,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 16,
        apply: crate::sidecars::migrate,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 17,
        apply: crate::versions::migrate,
        rebuilds_tables: true,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 18,
        apply: crate::sidecars::migrate_writes,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 19,
        apply: crate::relink::migrate_deleted,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 20,
        apply: crate::rule_inputs::migrate,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 21,
        apply: library_v21_viewed_previews,
        rebuilds_tables: false,
    },
    Migration {
        component: LIBRARY_COMPONENT,
        version: 22,
        apply: crate::rule_inputs::migrate_scan_bookkeeping,
        rebuilds_tables: false,
    },
];

// Assert at compile time so a duplicate, gap or stale version fails even
// without running the catalog tests.
const _: () = {
    let mut previous = 0;
    let mut index = 0;
    while index < MIGRATIONS.len() {
        let migration = &MIGRATIONS[index];
        if matches!(migration.component.as_bytes(), b"library") {
            assert!(
                migration.version == previous + 1,
                "library migrations must be contiguous"
            );
            previous = migration.version;
        }
        index += 1;
    }
    assert!(
        previous == LIBRARY_COMPONENT_VERSION,
        "library version must match its last migration"
    );
};

/// Brings every component up to this build's version. Refuses a database
/// written by a newer build. Before changing a catalog that already holds
/// data, copies it to a timestamped backup next to `path`.
pub(crate) fn migrate(connection: &mut Connection, path: &Path) -> Result<(), CatalogError> {
    // Opening an up-to-date catalog for browsing must not take a writer
    // lock, particularly while a background import is saving.
    if connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema
                       WHERE type = 'table' AND name = 'catalog_components')",
        [],
        |row| row.get::<_, bool>(0),
    )? && component_version(connection, DEVELOP_COMPONENT)? == DEVELOP_COMPONENT_VERSION
        && component_version(connection, LIBRARY_COMPONENT)? == LIBRARY_COMPONENT_VERSION
    {
        return Ok(());
    }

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

/// Forward-only import of the earlier catalog/preview experiment's
/// schema-4 exposure column (`edit_state.exposure_ev`, keyed by
/// `assets.id`). Each real asset with a stored exposure becomes a photo with the same id and path, and its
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
        let folder = folder_id_v1(transaction, &mut folders, parent_text(path))?;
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

/// The v1 folder row for `path`, created if needed: only for the v1
/// migration, which runs against the v1 `folders` table. `cache` avoids a
/// lookup per photo within one transaction.
fn folder_id_v1(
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

/// The `library` v7 migration (#227, step 1): volumes.
///
/// Creates `volumes`, with "This Mac" (the startup disk, mount path `/`,
/// always online) and one volume of kind `unknown` per distinct
/// `/Volumes/<name>` among the catalogued folders, folders and photos
/// (offline until the volume monitor sees it mounted and binds its
/// identity). Rebuilds `library_roots`, `folders`, `scans` and `photos`,
/// keeping every id, so folders are `(volume, relative path)` and photos
/// `(folder, file name)`, with their absolute paths kept as derived,
/// non-unique columns. Touches no volume: a stat of a dead share could block
/// the migration.
///
/// A photo stored as offline becomes `missing` if it is on This Mac, or if
/// a completed scan of an enclosing catalogued folder that found photos ran
/// after the scan that last saw it (it was really not found). Otherwise it
/// was offline only because its volume was away, and becomes `online`: the
/// volume's state now carries that. The `found photos` condition keeps an
/// empty, stale `/Volumes/<name>` directory (left behind by an unmount) from
/// counting as a scan that saw the files gone. The next scan of an online
/// volume corrects either way.
///
/// Fails, changing nothing, if any derived path differs from the stored
/// absolute path, so the migration cannot lose where a photo is.
fn library_v7_volumes(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    let now = unix_time_ms();
    transaction.execute_batch(
        "CREATE TABLE volumes (
             id INTEGER PRIMARY KEY,
             uuid TEXT NOT NULL UNIQUE,
             kind TEXT NOT NULL
                 CHECK (kind IN ('system', 'internal', 'external', 'network', 'unknown')),
             name TEXT NOT NULL,
             label TEXT,
             fs_type TEXT,
             volume_uuid TEXT,
             share_url TEXT,
             aliases_json TEXT NOT NULL DEFAULT '[]',
             refused_json TEXT NOT NULL DEFAULT '[]',
             mount_path TEXT NOT NULL,
             state TEXT NOT NULL DEFAULT 'offline'
                 CHECK (state IN ('online', 'offline', 'unresponsive', 'no-access')),
             last_online_unix_ms INTEGER,
             added_unix_ms INTEGER NOT NULL
         );
         CREATE UNIQUE INDEX volumes_fs_uuid ON volumes(volume_uuid) WHERE volume_uuid IS NOT NULL;
         CREATE UNIQUE INDEX volumes_share ON volumes(share_url) WHERE share_url IS NOT NULL;
         CREATE TABLE library_roots_v7 (
             id INTEGER PRIMARY KEY,
             volume_id INTEGER NOT NULL REFERENCES volumes(id),
             relative_path TEXT NOT NULL,
             path TEXT NOT NULL,
             added_unix_ms INTEGER NOT NULL,
             last_opened_unix_ms INTEGER NOT NULL,
             bookmark BLOB,
             UNIQUE (volume_id, relative_path)
         );
         CREATE TABLE folders_v7 (
             id INTEGER PRIMARY KEY,
             volume_id INTEGER NOT NULL REFERENCES volumes(id),
             relative_path TEXT NOT NULL,
             path TEXT NOT NULL,
             missing_unix_ms INTEGER,
             UNIQUE (volume_id, relative_path)
         );
         CREATE TABLE scans_v7 (
             id INTEGER PRIMARY KEY,
             root_id INTEGER NOT NULL REFERENCES library_roots(id) ON DELETE CASCADE,
             folder_id INTEGER REFERENCES folders(id),
             started_unix_ms INTEGER NOT NULL,
             finished_unix_ms INTEGER,
             outcome TEXT CHECK (
                 outcome IN ('completed', 'partial', 'cancelled', 'failed', 'volume-offline',
                             'folder-missing', 'no-access')
             ),
             discovered INTEGER NOT NULL DEFAULT 0 CHECK (discovered >= 0),
             indexed INTEGER NOT NULL DEFAULT 0 CHECK (indexed >= 0),
             failed INTEGER NOT NULL DEFAULT 0 CHECK (failed >= 0)
         );
         CREATE TABLE photos_v7 (
             id TEXT PRIMARY KEY,
             source_path TEXT NOT NULL,
             folder_id INTEGER NOT NULL REFERENCES folders(id),
             file_name TEXT NOT NULL,
             format TEXT NOT NULL,
             byte_size INTEGER CHECK (byte_size >= 0),
             modified_ns INTEGER,
             change_token TEXT,
             fingerprint TEXT,
             availability TEXT NOT NULL DEFAULT 'online'
                 CHECK (availability IN ('online', 'missing')),
             missing_unix_ms INTEGER,
             index_state TEXT NOT NULL DEFAULT 'pending'
                 CHECK (index_state IN ('pending', 'indexed', 'unsupported', 'failed')),
             index_message TEXT,
             indexed_unix_ms INTEGER,
             seen_scan INTEGER REFERENCES scans(id) ON DELETE SET NULL,
             flag INTEGER NOT NULL DEFAULT 0 CHECK (flag IN (-1, 0, 1)),
             rating INTEGER NOT NULL DEFAULT 0 CHECK (rating BETWEEN 0 AND 5),
             color_label INTEGER NOT NULL DEFAULT 0 CHECK (color_label BETWEEN 0 AND 5),
             culled_unix_ms INTEGER,
             created_unix_ms INTEGER NOT NULL,
             UNIQUE (folder_id, file_name)
         ) WITHOUT ROWID;
         CREATE TEMP TABLE v7_photo_place (
             photo_id TEXT PRIMARY KEY,
             folder_id INTEGER NOT NULL,
             file_name TEXT NOT NULL,
             availability TEXT NOT NULL,
             missing_unix_ms INTEGER
         ) WITHOUT ROWID;",
    )?;
    let mut migration = V7Volumes::new(transaction, now)?;

    let folders: Vec<(i64, String)> = {
        let mut statement = transaction.prepare("SELECT id, path FROM folders ORDER BY id")?;
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    for (id, path) in folders {
        migration.folder(&path, Some(id))?;
    }

    let roots: Vec<(i64, String, i64, i64)> = {
        let mut statement = transaction.prepare(
            "SELECT id, path, added_unix_ms, last_opened_unix_ms FROM library_roots ORDER BY id",
        )?;
        statement
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?
    };
    let mut root_ids = HashMap::new();
    let mut root_folders = HashMap::new();
    for (id, path, added, last_opened) in &roots {
        let place = migration.place(path)?;
        let derived = place.derived();
        if path.starts_with('/') && derived != *path {
            return Err(CatalogError::Corrupt(
                "library v7: a root's derived path differs",
            ));
        }
        let existing: Option<i64> = transaction
            .query_row(
                "SELECT id FROM library_roots_v7 WHERE volume_id = ?1 AND relative_path = ?2",
                params![place.volume, place.relative],
                |row| row.get(0),
            )
            .optional()?;
        let new_id = match existing {
            Some(existing) => existing,
            None => {
                transaction.execute(
                    "INSERT INTO library_roots_v7 (
                         id, volume_id, relative_path, path, added_unix_ms, last_opened_unix_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        id,
                        place.volume,
                        place.relative,
                        derived,
                        added,
                        last_opened
                    ],
                )?;
                *id
            }
        };
        root_ids.insert(*id, new_id);
        root_folders.insert(*id, migration.folder(path, None)?);
    }

    struct OldScan {
        id: i64,
        root: i64,
        started: i64,
        finished: Option<i64>,
        outcome: Option<String>,
        discovered: i64,
        indexed: i64,
        failed: i64,
    }
    let scans: Vec<OldScan> = {
        let mut statement = transaction.prepare(
            "SELECT id, root_id, started_unix_ms, finished_unix_ms, outcome, discovered, indexed,
                    failed
             FROM scans ORDER BY id",
        )?;
        statement
            .query_map([], |row| {
                Ok(OldScan {
                    id: row.get(0)?,
                    root: row.get(1)?,
                    started: row.get(2)?,
                    finished: row.get(3)?,
                    outcome: row.get(4)?,
                    discovered: row.get(5)?,
                    indexed: row.get(6)?,
                    failed: row.get(7)?,
                })
            })?
            .collect::<Result<_, _>>()?
    };
    for scan in &scans {
        let outcome = scan.outcome.as_deref().map(|outcome| match outcome {
            "root-offline" => "volume-offline",
            other => other,
        });
        transaction.execute(
            "INSERT INTO scans_v7 (
                 id, root_id, folder_id, started_unix_ms, finished_unix_ms, outcome, discovered,
                 indexed, failed
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                scan.id,
                root_ids.get(&scan.root).copied().unwrap_or(scan.root),
                root_folders.get(&scan.root),
                scan.started,
                scan.finished,
                outcome,
                scan.discovered,
                scan.indexed,
                scan.failed
            ],
        )?;
    }
    // Completed scans that found photos, by root path, for deciding whether
    // an offline photo was really not found.
    let root_paths: HashMap<i64, &str> = roots
        .iter()
        .map(|(id, path, _, _)| (*id, path.as_str()))
        .collect();
    let completed: Vec<(&str, &OldScan)> = scans
        .iter()
        .filter(|scan| scan.outcome.as_deref() == Some("completed") && scan.discovered > 0)
        .filter_map(|scan| Some((*root_paths.get(&scan.root)?, scan)))
        .collect();

    let photos: Vec<(String, String, String, Option<i64>, i64)> = {
        let mut statement = transaction.prepare(
            "SELECT id, source_path, availability, seen_scan, created_unix_ms FROM photos",
        )?;
        statement
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<Result<_, _>>()?
    };
    for (id, source_path, availability, seen_scan, created) in &photos {
        let path = Path::new(source_path);
        let parent = parent_text(path);
        let name = file_name_text(path);
        let folder = migration.folder(parent, None)?;
        let place = migration.place(parent)?;
        let derived = crate::volumes::derive_path(
            &crate::volumes::derive_path(&place.mount, &place.relative),
            name,
        );
        if source_path.starts_with('/') && derived != *source_path {
            return Err(CatalogError::Corrupt(
                "library v7: a photo's derived path differs",
            ));
        }
        let (availability, missing) = if availability == "offline" {
            let missing_since = if place.volume == migration.system {
                Some(now)
            } else {
                completed
                    .iter()
                    .filter(|(root, scan)| {
                        crate::volumes::relative_to(root, source_path).is_some()
                            && scan.id > seen_scan.unwrap_or(0)
                            && (seen_scan.is_some() || scan.started >= *created)
                    })
                    .map(|(_, scan)| scan.finished.unwrap_or(scan.started))
                    .max()
            };
            match missing_since {
                Some(since) => ("missing", Some(since)),
                None => ("online", None),
            }
        } else {
            ("online", None)
        };
        transaction.execute(
            "INSERT INTO v7_photo_place (photo_id, folder_id, file_name, availability, missing_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, folder, name, availability, missing],
        )?;
    }
    transaction.execute_batch(
        "INSERT INTO photos_v7 (
             id, source_path, folder_id, file_name, format, byte_size, modified_ns, change_token,
             fingerprint, availability, missing_unix_ms, index_state, index_message,
             indexed_unix_ms, seen_scan, flag, rating, color_label, culled_unix_ms,
             created_unix_ms
         )
         SELECT p.id, p.source_path, m.folder_id, m.file_name, p.format, p.byte_size,
                p.modified_ns, p.change_token, p.fingerprint, m.availability,
                m.missing_unix_ms, p.index_state, p.index_message, p.indexed_unix_ms,
                p.seen_scan, p.flag, p.rating, p.color_label, p.culled_unix_ms,
                p.created_unix_ms
         FROM photos p JOIN temp.v7_photo_place m ON m.photo_id = p.id;
         DROP TABLE temp.v7_photo_place;",
    )?;
    let (before, after): (i64, i64) = transaction.query_row(
        "SELECT (SELECT COUNT(*) FROM photos), (SELECT COUNT(*) FROM photos_v7)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if before != after {
        return Err(CatalogError::Corrupt(
            "library v7: photos lost in migration",
        ));
    }
    transaction.execute_batch(
        "DROP TABLE photos;
         DROP TABLE scans;
         DROP TABLE folders;
         DROP TABLE library_roots;
         ALTER TABLE library_roots_v7 RENAME TO library_roots;
         ALTER TABLE folders_v7 RENAME TO folders;
         ALTER TABLE scans_v7 RENAME TO scans;
         ALTER TABLE photos_v7 RENAME TO photos;
         CREATE INDEX library_roots_recent ON library_roots(last_opened_unix_ms);
         CREATE INDEX library_roots_path ON library_roots(path);
         CREATE INDEX folders_path ON folders(path);
         CREATE INDEX scans_root ON scans(root_id, id);
         CREATE INDEX photos_source ON photos(source_path);
         CREATE INDEX photos_seen ON photos(seen_scan);
         CREATE INDEX photos_rating_flag ON photos(rating, flag);
         CREATE INDEX photos_color_label ON photos(color_label);
         CREATE INDEX photos_unreviewed ON photos(culled_unix_ms) WHERE culled_unix_ms IS NULL;
         CREATE INDEX photos_missing ON photos(folder_id) WHERE availability = 'missing';",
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

/// Moves every photo's effective keywords into the keyword tree, placed by
/// [`crate::keywords::place_file_keywords`] with the file's hierarchical
/// keywords, and takes them out of the descriptive edits. Each photo keeps
/// exactly the keyword names it had.
fn library_v9(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    use photo_metadata::{Descriptive, DescriptiveEdits};

    transaction.execute_batch("CREATE INDEX keywords_name ON keywords(name_key);")?;
    let photos: Vec<(String, Option<String>, Option<String>)> = {
        let mut statement = transaction.prepare(
            "SELECT p.id, m.descriptive_json, e.edits_json
             FROM photos p
             LEFT JOIN photo_metadata m ON m.photo_id = p.id
             LEFT JOIN photo_descriptive_edits e ON e.photo_id = p.id
             WHERE m.descriptive_json IS NOT NULL OR e.edits_json IS NOT NULL
             ORDER BY p.id",
        )?;
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?
    };
    let now = unix_time_ms();
    let photos: Vec<(String, Descriptive, Option<DescriptiveEdits>)> = photos
        .into_iter()
        .map(|(id, file_json, edits_json)| {
            let file = file_json
                .as_deref()
                .and_then(Descriptive::decode)
                .unwrap_or_default();
            (
                id,
                file,
                edits_json.as_deref().and_then(DescriptiveEdits::decode),
            )
        })
        .collect();
    // Every path first, so a bare name finds its one place whichever photo
    // comes first.
    for (_, file, edits) in &photos {
        let edited = edits.as_ref().and_then(|edits| edits.keywords.as_ref());
        let keywords = edited.unwrap_or(&file.keywords);
        let placed: Vec<String> = file
            .hierarchical_keywords
            .iter()
            .filter(|path| {
                let leaf = path.rsplit('|').next().unwrap_or_default();
                keywords.iter().any(|keyword| {
                    crate::collections::name_key(keyword) == crate::collections::name_key(leaf)
                })
            })
            .cloned()
            .collect();
        crate::keywords::place_file_keywords(
            transaction,
            &placed
                .iter()
                .filter_map(|path| path.rsplit('|').next().map(str::to_owned))
                .collect::<Vec<_>>(),
            &placed,
            &mut Vec::new(),
        )?;
    }
    for (id, file, edits) in photos {
        let edited = edits.as_ref().and_then(|edits| edits.keywords.clone());
        let keywords = edited.as_ref().unwrap_or(&file.keywords);
        let ids = crate::keywords::place_file_keywords(
            transaction,
            keywords,
            &file.hierarchical_keywords,
            &mut Vec::new(),
        )?;
        crate::keywords::replace_assignments(transaction, &id, &ids)?;
        if edited.is_some() {
            transaction.execute(
                "UPDATE photos SET keywords_origin = 'catalog' WHERE id = ?1",
                [&id],
            )?;
        }
        if let Some(mut edits) = edits.filter(|edits| edits.keywords.is_some()) {
            edits.keywords = None;
            if edits.is_empty() {
                transaction.execute(
                    "DELETE FROM photo_descriptive_edits WHERE photo_id = ?1",
                    [&id],
                )?;
            } else {
                transaction.execute(
                    "UPDATE photo_descriptive_edits SET edits_json = ?2, updated_unix_ms = ?3
                     WHERE photo_id = ?1",
                    params![id, edits.encode(), now],
                )?;
            }
        }
    }
    Ok(())
}

fn library_v11(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "CREATE INDEX photos_move ON photos(file_name, byte_size);
         CREATE TABLE move_candidates (
             missing_photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             found_photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             detected_unix_ms INTEGER NOT NULL,
             dismissed_unix_ms INTEGER,
             PRIMARY KEY (missing_photo_id, found_photo_id)
         ) WITHOUT ROWID;
         CREATE INDEX move_candidates_found ON move_candidates(found_photo_id);",
    )?;
    Ok(())
}

fn library_v12_imports(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "CREATE TABLE imports (
             id INTEGER PRIMARY KEY,
             mode TEXT NOT NULL CHECK (mode IN ('add', 'copy')),
             source_path TEXT NOT NULL,
             destination_path TEXT,
             started_unix_ms INTEGER NOT NULL,
             finished_unix_ms INTEGER
         );
         CREATE TABLE import_photos (
             import_id INTEGER NOT NULL REFERENCES imports(id) ON DELETE CASCADE,
             photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             PRIMARY KEY (import_id, photo_id)
         ) WITHOUT ROWID;
         CREATE INDEX import_photos_photo ON import_photos(photo_id);",
    )?;
    Ok(())
}

fn library_v13_import_exclusions(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "CREATE TABLE import_excluded (
             volume_id INTEGER NOT NULL REFERENCES volumes(id) ON DELETE CASCADE,
             relative_path TEXT NOT NULL,
             subtree INTEGER NOT NULL CHECK (subtree IN (0, 1)),
             excluded INTEGER NOT NULL CHECK (excluded IN (0, 1)),
             recorded_unix_ms INTEGER NOT NULL,
             PRIMARY KEY (volume_id, relative_path)
         ) WITHOUT ROWID;",
    )?;
    Ok(())
}

fn library_v14_lightroom_develop(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "CREATE TABLE lightroom_develop (
             photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             import_id INTEGER NOT NULL REFERENCES lightroom_imports(id),
             history_seq INTEGER NOT NULL,
             report_json TEXT NOT NULL,
             delta_e REAL,
             PRIMARY KEY (photo_id, import_id)
         ) WITHOUT ROWID;
         CREATE INDEX lightroom_develop_import ON lightroom_develop(import_id);",
    )?;
    Ok(())
}

fn library_v15_removal_exclusions(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "ALTER TABLE import_excluded ADD COLUMN origin TEXT NOT NULL DEFAULT 'import'
             CHECK (origin IN ('import', 'removal'));",
    )?;
    Ok(())
}

/// Where a migrated path goes: its volume, the volume's mount path, and the
/// path relative to it.
struct V7Place {
    volume: i64,
    mount: String,
    relative: String,
}

impl V7Place {
    fn derived(&self) -> String {
        crate::volumes::derive_path(&self.mount, &self.relative)
    }
}

/// The v7 migration's volumes and rebuilt folders so far.
struct V7Volumes<'a> {
    transaction: &'a Transaction<'a>,
    now: i64,
    system: i64,
    by_name: HashMap<String, i64>,
    folders: HashMap<(i64, String), i64>,
}

impl<'a> V7Volumes<'a> {
    fn new(transaction: &'a Transaction<'a>, now: i64) -> Result<Self, CatalogError> {
        transaction.execute(
            "INSERT INTO volumes (
                 uuid, kind, name, mount_path, state, last_online_unix_ms, added_unix_ms
             ) VALUES (?1, 'system', ?2, '/', 'online', ?3, ?3)",
            params![
                uuid::Uuid::new_v4().to_string(),
                crate::volumes::SYSTEM_VOLUME_NAME,
                now
            ],
        )?;
        Ok(Self {
            transaction,
            now,
            system: transaction.last_insert_rowid(),
            by_name: HashMap::new(),
            folders: HashMap::new(),
        })
    }

    fn place(&mut self, path: &str) -> Result<V7Place, CatalogError> {
        if let Some(name) = crate::volumes::volumes_dir_name(path) {
            let volume = match self.by_name.get(name) {
                Some(volume) => *volume,
                None => {
                    self.transaction.execute(
                        "INSERT INTO volumes (uuid, kind, name, mount_path, state, added_unix_ms)
                         VALUES (?1, 'unknown', ?2, ?3, 'offline', ?4)",
                        params![
                            uuid::Uuid::new_v4().to_string(),
                            name,
                            format!("{}/{name}", crate::volumes::VOLUMES_DIR),
                            self.now
                        ],
                    )?;
                    let volume = self.transaction.last_insert_rowid();
                    self.by_name.insert(name.to_owned(), volume);
                    volume
                }
            };
            let mount = format!("{}/{name}", crate::volumes::VOLUMES_DIR);
            let relative = crate::volumes::relative_to(&mount, path).unwrap_or_default();
            return Ok(V7Place {
                volume,
                mount,
                relative,
            });
        }
        // Paths the app writes are absolute; anything else is filed under
        // the startup disk as it stands.
        let relative = crate::volumes::relative_to(crate::volumes::SYSTEM_MOUNT, path)
            .unwrap_or_else(|| path.trim_matches('/').to_owned());
        Ok(V7Place {
            volume: self.system,
            mount: crate::volumes::SYSTEM_MOUNT.to_owned(),
            relative,
        })
    }

    /// The rebuilt folder for `path`, created (keeping `id` when given) if
    /// needed.
    fn folder(&mut self, path: &str, id: Option<i64>) -> Result<i64, CatalogError> {
        let place = self.place(path)?;
        let key = (place.volume, place.relative.clone());
        if let Some(existing) = self.folders.get(&key) {
            return Ok(*existing);
        }
        let derived = place.derived();
        if path.starts_with('/') && derived != path {
            return Err(CatalogError::Corrupt(
                "library v7: a folder's derived path differs",
            ));
        }
        self.transaction.execute(
            "INSERT INTO folders_v7 (id, volume_id, relative_path, path) VALUES (?1, ?2, ?3, ?4)",
            params![id, place.volume, place.relative, derived],
        )?;
        let new_id = self.transaction.last_insert_rowid();
        self.folders.insert(key, new_id);
        Ok(new_id)
    }
}

/// The `library` v10 migration (#227, step 3): offline previews. Every
/// volume starts with the trial default, *Selected* with only *Picked* on
/// (decision 13); the policy is ignored for the startup disk and internal
/// disks, whose originals are always there.
fn library_v10_previews(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "ALTER TABLE volumes ADD COLUMN preview_policy TEXT NOT NULL DEFAULT 'selected'
             CHECK (preview_policy IN ('none', 'viewed', 'selected', 'all'));
         ALTER TABLE volumes ADD COLUMN preview_rules_json TEXT NOT NULL
             DEFAULT '{\"picked\":true}';
         ALTER TABLE folders ADD COLUMN offline TEXT CHECK (offline IN ('pin', 'exclude'));
         ALTER TABLE preview_cache ADD COLUMN store TEXT NOT NULL DEFAULT 'cache'
             CHECK (store IN ('cache', 'durable'));
         ALTER TABLE preview_cache ADD COLUMN last_shown_unix_ms INTEGER;
         ALTER TABLE preview_cache ADD COLUMN stale INTEGER NOT NULL DEFAULT 0
             CHECK (stale IN (0, 1));
         CREATE INDEX preview_cache_eviction
             ON preview_cache(store, kind, last_shown_unix_ms);
         CREATE TABLE library_settings (
             key TEXT PRIMARY KEY,
             value TEXT NOT NULL
         ) WITHOUT ROWID;",
    )?;
    Ok(())
}

/// The `library` v21 migration (#526): drives still on *Selected*, the
/// trial default every drive got in v10, move to *As viewed*, which new
/// drives start on. Their rules stay, so picking *Selected* again brings
/// them back. *None* and *All* were chosen by hand and stay.
fn library_v21_viewed_previews(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute(
        "UPDATE volumes SET preview_policy = 'viewed' WHERE preview_policy = 'selected'",
        [],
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
