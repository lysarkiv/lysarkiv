//! Helpers shared by the catalog's integration tests.

/// Turns the current library back into v16: the five tables
/// that hold a look key on the photo again, keeping each photo's first
/// version's rows, and tables added since v16 go.
macro_rules! downgrade_v17 {
    () => {
        "
    PRAGMA foreign_keys = OFF;
    DROP TRIGGER rule_inputs_photos_insert;
    DROP TRIGGER rule_inputs_photos_update;
    DROP TRIGGER rule_inputs_photos_delete;
    DROP TRIGGER rule_inputs_folders_insert;
    DROP TRIGGER rule_inputs_folders_update;
    DROP TRIGGER rule_inputs_folders_delete;
    DROP TRIGGER rule_inputs_volumes_insert;
    DROP TRIGGER rule_inputs_volumes_update;
    DROP TRIGGER rule_inputs_volumes_delete;
    DROP TRIGGER rule_inputs_library_roots_insert;
    DROP TRIGGER rule_inputs_library_roots_update;
    DROP TRIGGER rule_inputs_library_roots_delete;
    DROP TRIGGER rule_inputs_photo_metadata_insert;
    DROP TRIGGER rule_inputs_photo_metadata_update;
    DROP TRIGGER rule_inputs_photo_metadata_delete;
    DROP TRIGGER rule_inputs_photo_descriptive_edits_insert;
    DROP TRIGGER rule_inputs_photo_descriptive_edits_update;
    DROP TRIGGER rule_inputs_photo_descriptive_edits_delete;
    DROP TRIGGER rule_inputs_keywords_insert;
    DROP TRIGGER rule_inputs_keywords_update;
    DROP TRIGGER rule_inputs_keywords_delete;
    DROP TRIGGER rule_inputs_photo_keywords_insert;
    DROP TRIGGER rule_inputs_photo_keywords_update;
    DROP TRIGGER rule_inputs_photo_keywords_delete;
    DROP TRIGGER rule_inputs_collections_insert;
    DROP TRIGGER rule_inputs_collections_update;
    DROP TRIGGER rule_inputs_collections_delete;
    DROP TRIGGER rule_inputs_collection_photos_insert;
    DROP TRIGGER rule_inputs_collection_photos_update;
    DROP TRIGGER rule_inputs_collection_photos_delete;
    DROP TRIGGER rule_inputs_develop_state_insert;
    DROP TRIGGER rule_inputs_develop_state_update;
    DROP TRIGGER rule_inputs_develop_state_delete;
    DROP TRIGGER rule_inputs_versions_insert;
    DROP TRIGGER rule_inputs_versions_update;
    DROP TRIGGER rule_inputs_versions_delete;
    DROP TRIGGER rule_inputs_lightroom_links_insert;
    DROP TRIGGER rule_inputs_lightroom_links_update;
    DROP TRIGGER rule_inputs_lightroom_links_delete;
    DROP TABLE catalog_changes;
    DROP TABLE deleted_holding;
    DROP TABLE pending_holding;
    DROP TABLE permanently_deleted;
    DROP TABLE photo_sidecar_pending;
    DROP TABLE photo_sidecar_writes;
    DROP TRIGGER photos_first_version;
    CREATE TABLE develop_state_v16 (
        photo_id TEXT PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
        settings_json TEXT NOT NULL,
        schema_version INTEGER NOT NULL CHECK (schema_version >= 1),
        process_version INTEGER NOT NULL CHECK (process_version >= 1),
        history_cursor INTEGER NOT NULL CHECK (history_cursor >= 0),
        history_next_seq INTEGER NOT NULL CHECK (history_next_seq >= 1),
        updated_unix_ms INTEGER NOT NULL
    ) WITHOUT ROWID;
    INSERT INTO develop_state_v16
        SELECT * FROM develop_state WHERE version_id IN (SELECT id FROM photos);
    CREATE TABLE develop_history_v16 (
        photo_id TEXT NOT NULL
            REFERENCES develop_state(photo_id) ON DELETE CASCADE,
        seq INTEGER NOT NULL CHECK (seq >= 1),
        label TEXT NOT NULL,
        before_json TEXT NOT NULL,
        after_json TEXT NOT NULL,
        created_unix_ms INTEGER NOT NULL,
        PRIMARY KEY (photo_id, seq)
    ) WITHOUT ROWID;
    INSERT INTO develop_history_v16
        SELECT * FROM develop_history WHERE version_id IN (SELECT id FROM photos);
    CREATE TABLE preview_cache_v16 (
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
        store TEXT NOT NULL DEFAULT 'cache' CHECK (store IN ('cache', 'durable')),
        last_shown_unix_ms INTEGER,
        stale INTEGER NOT NULL DEFAULT 0 CHECK (stale IN (0, 1)),
        PRIMARY KEY (photo_id, kind)
    ) WITHOUT ROWID;
    INSERT INTO preview_cache_v16
        SELECT * FROM preview_cache WHERE version_id IN (SELECT id FROM photos);
    CREATE TABLE collection_photos_v16 (
        collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
        photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
        added_unix_ms INTEGER NOT NULL,
        position INTEGER,
        PRIMARY KEY (collection_id, photo_id)
    ) WITHOUT ROWID;
    INSERT INTO collection_photos_v16 (collection_id, photo_id, added_unix_ms, position)
        SELECT collection_id, version_id, added_unix_ms, position FROM collection_photos
        WHERE version_id IN (SELECT id FROM photos);
    CREATE TABLE lightroom_develop_v16 (
        photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
        import_id INTEGER NOT NULL REFERENCES lightroom_imports(id),
        history_seq INTEGER NOT NULL,
        report_json TEXT NOT NULL,
        delta_e REAL,
        PRIMARY KEY (photo_id, import_id)
    ) WITHOUT ROWID;
    INSERT INTO lightroom_develop_v16
        SELECT * FROM lightroom_develop WHERE version_id IN (SELECT id FROM photos);
    DROP TABLE develop_history;
    DROP TABLE develop_state;
    DROP TABLE preview_cache;
    DROP TABLE collection_photos;
    DROP TABLE lightroom_develop;
    DROP TABLE versions;
    ALTER TABLE develop_state_v16 RENAME TO develop_state;
    ALTER TABLE develop_history_v16 RENAME TO develop_history;
    ALTER TABLE preview_cache_v16 RENAME TO preview_cache;
    ALTER TABLE collection_photos_v16 RENAME TO collection_photos;
    ALTER TABLE lightroom_develop_v16 RENAME TO lightroom_develop;
    CREATE INDEX develop_state_process ON develop_state(process_version);
    CREATE INDEX preview_cache_eviction ON preview_cache(store, kind, last_shown_unix_ms);
    CREATE INDEX collection_photos_photo ON collection_photos(photo_id);
    CREATE INDEX lightroom_develop_import ON lightroom_develop(import_id);
    ALTER TABLE photos DROP COLUMN current_version;
"
    };
}

/// Turns a current catalog's library tables back into their v16 shape
/// (before versions, #320).
#[allow(dead_code)]
pub const DOWNGRADE_TO_V16: &str = concat!(
    downgrade_v17!(),
    "UPDATE catalog_components SET version = 16 WHERE component = 'library';"
);

/// Drops what `library` v12 (photo imports, #305), v13 (import
/// exclusions) and v14 (Lightroom develop reports, #319) added, and the
/// later versions.
macro_rules! downgrade_v12 {
    () => {
        concat!(
            downgrade_v17!(),
            "
    PRAGMA foreign_keys = OFF;
    DROP TABLE photo_sidecars;
    ALTER TABLE photos DROP COLUMN import_file_culling;
    DROP TABLE lightroom_develop;
    DROP TABLE import_excluded;
    DROP TABLE import_photos;
    DROP TABLE imports;
"
        )
    };
}

/// Drops what `library` v11 (relinking, #227 step 4) and later versions
/// added.
macro_rules! downgrade_v11 {
    () => {
        concat!(
            downgrade_v12!(),
            "
    DROP TABLE move_candidates;
    DROP INDEX photos_move;
"
        )
    };
}

/// Drops what `library` v10 (offline previews, #227 step 3) and later
/// versions added.
macro_rules! downgrade_v10 {
    () => {
        concat!(
            downgrade_v11!(),
            "
    DROP INDEX preview_cache_eviction;
    DROP TABLE library_settings;
    ALTER TABLE preview_cache DROP COLUMN stale;
    ALTER TABLE preview_cache DROP COLUMN last_shown_unix_ms;
    ALTER TABLE preview_cache DROP COLUMN store;
    ALTER TABLE folders DROP COLUMN offline;
    ALTER TABLE volumes DROP COLUMN preview_rules_json;
    ALTER TABLE volumes DROP COLUMN preview_policy;
"
        )
    };
}

/// Drops what `library` v8 (collections, #228) and later versions added.
macro_rules! downgrade_v8 {
    () => {
        concat!(
            downgrade_v10!(),
            "
    PRAGMA foreign_keys = OFF;
    DROP TABLE lightroom_items;
    DROP TABLE photo_keywords;
    DROP TABLE keywords;
    DROP TABLE collection_photos;
    DROP TABLE collections;
    ALTER TABLE photos DROP COLUMN keywords_origin;
"
        )
    };
}

/// Turns a current catalog's library tables back into their v8 shape
/// (before the keyword tree, #228 step 2, offline previews, #227 step 3,
/// and relinking, step 4): the tree's tables are empty and a photo's
/// keywords are only the file's or its descriptive edit's.
#[allow(dead_code)]
pub const DOWNGRADE_TO_V8: &str = concat!(
    downgrade_v10!(),
    "
    DROP INDEX keywords_name;
    DELETE FROM photo_keywords;
    DELETE FROM keywords;
    UPDATE photos SET keywords_origin = 'file';
    UPDATE catalog_components SET version = 8 WHERE component = 'library';
"
);

/// Turns a current catalog's library tables back into their v11 shape
/// (before photo imports, #305).
#[allow(dead_code)]
pub const DOWNGRADE_TO_V11: &str = concat!(
    downgrade_v12!(),
    "UPDATE catalog_components SET version = 11 WHERE component = 'library';"
);

/// Turns a current catalog's library tables back into their v10 shape
/// (before relinking, #227 step 4).
#[allow(dead_code)]
pub const DOWNGRADE_TO_V10: &str = concat!(
    downgrade_v11!(),
    "UPDATE catalog_components SET version = 10 WHERE component = 'library';"
);

/// Turns a current catalog's library tables back into their v9 shape
/// (before offline previews, #227 step 3, and relinking, step 4).
#[allow(dead_code)]
pub const DOWNGRADE_TO_V9: &str = concat!(
    downgrade_v10!(),
    "UPDATE catalog_components SET version = 9 WHERE component = 'library';"
);

/// Turns a current catalog's library tables back into their v7 shape
/// (before collections, #228).
#[allow(dead_code)]
pub const DOWNGRADE_TO_V7: &str = concat!(
    downgrade_v8!(),
    "UPDATE catalog_components SET version = 7 WHERE component = 'library';"
);

/// Turns a current catalog's library tables back into their v6 shape
/// (before volumes, #227, and collections, #228): absolute, unique paths
/// and `offline` photos. Prepended to the older downgrades below.
#[allow(dead_code)]
pub const DOWNGRADE_TO_V6: &str = concat!(
    downgrade_v8!(),
    "
    CREATE TABLE library_roots_v6 (
        id INTEGER PRIMARY KEY,
        path TEXT NOT NULL UNIQUE,
        added_unix_ms INTEGER NOT NULL,
        last_opened_unix_ms INTEGER NOT NULL
    );
    INSERT INTO library_roots_v6 SELECT id, path, added_unix_ms, last_opened_unix_ms
        FROM library_roots;
    CREATE TABLE folders_v6 (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE);
    INSERT INTO folders_v6 SELECT id, path FROM folders;
    CREATE TABLE scans_v6 (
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
    INSERT INTO scans_v6 SELECT id, root_id, started_unix_ms, finished_unix_ms,
        CASE outcome WHEN 'volume-offline' THEN 'root-offline'
                     WHEN 'folder-missing' THEN 'root-offline'
                     WHEN 'partial' THEN 'failed' WHEN 'no-access' THEN 'failed'
                     ELSE outcome END,
        discovered, indexed, failed FROM scans;
    CREATE TABLE photos_v6 (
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
    INSERT INTO photos_v6 SELECT id, source_path, folder_id, file_name, format, byte_size,
        modified_ns, change_token, fingerprint,
        CASE availability WHEN 'missing' THEN 'offline' ELSE 'online' END,
        index_state, index_message, indexed_unix_ms, seen_scan, flag, rating, color_label,
        culled_unix_ms, created_unix_ms FROM photos;
    DROP TABLE photos;
    DROP TABLE scans;
    DROP TABLE folders;
    DROP TABLE library_roots;
    DROP TABLE volumes;
    ALTER TABLE library_roots_v6 RENAME TO library_roots;
    ALTER TABLE folders_v6 RENAME TO folders;
    ALTER TABLE scans_v6 RENAME TO scans;
    ALTER TABLE photos_v6 RENAME TO photos;
    CREATE INDEX library_roots_recent ON library_roots(last_opened_unix_ms);
    CREATE INDEX scans_root ON scans(root_id, id);
    CREATE INDEX photos_folder ON photos(folder_id, file_name);
    CREATE INDEX photos_seen ON photos(seen_scan);
    CREATE INDEX photos_rating_flag ON photos(rating, flag);
    CREATE INDEX photos_color_label ON photos(color_label);
    CREATE INDEX photos_unreviewed ON photos(culled_unix_ms) WHERE culled_unix_ms IS NULL;
    UPDATE catalog_components SET version = 6 WHERE component = 'library';
"
);
