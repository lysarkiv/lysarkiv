//! Helpers shared by the catalog's integration tests.

/// Drops what `library` v12 (photo imports, #305), v13 (import
/// exclusions) and v14 (Lightroom develop reports, #319) added.
macro_rules! downgrade_v12 {
    () => {
        "
    PRAGMA foreign_keys = OFF;
    DROP TABLE photo_sidecars;
    ALTER TABLE photos DROP COLUMN import_file_culling;
    DROP TABLE lightroom_develop;
    DROP TABLE import_excluded;
    DROP TABLE import_photos;
    DROP TABLE imports;
"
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
