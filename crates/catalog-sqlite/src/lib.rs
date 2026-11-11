//! Durable SQLite persistence for per-photo develop state.
//!
//! This is the first durable catalog boundary. It currently owns only what
//! nondestructive editing needs: a stable photo identity for a source path,
//! each photo's committed [`DevelopSettings`] document, and its bounded undo
//! history with cursor. Asset indexing, previews, and culling remain in the
//! catalog/preview spike until they are promoted separately.
//!
//! Schema ownership is tracked per component in `catalog_components`, not in
//! SQLite's `user_version`, so these tables can be added to an existing
//! catalog/preview spike database without disturbing that schema. Migrations
//! are forward-only; a database written by a newer build is rejected.

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use develop_settings::{
    DEFAULT_HISTORY_CAPACITY, DevelopSettings, EditDocument, EditHistory, HistoryEntry,
    SETTINGS_SCHEMA_VERSION, SettingsError,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

/// The version of the `develop` component schema written by this build.
pub const DEVELOP_COMPONENT_VERSION: i64 = 1;
const DEVELOP_COMPONENT: &str = "develop";
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// A stable catalog photo identity. New photos receive a random UUID; photos
/// imported from the catalog/preview spike keep that catalog's asset id.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PhotoId(String);

impl PhotoId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PhotoId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A SQLite catalog of develop settings and history.
pub struct EditCatalog {
    connection: Connection,
    history_capacity: usize,
}

impl EditCatalog {
    /// Opens or creates a catalog and migrates the `develop` component.
    pub fn open(path: &Path) -> Result<Self, CatalogError> {
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        migrate(&mut connection)?;
        Ok(Self {
            connection,
            history_capacity: DEFAULT_HISTORY_CAPACITY,
        })
    }

    /// Sets how many steps per photo are retained by later loads and saves.
    pub fn with_history_capacity(mut self, capacity: usize) -> Self {
        self.history_capacity = capacity.max(1);
        self
    }

    pub const fn history_capacity(&self) -> usize {
        self.history_capacity
    }

    /// Returns the photo for a source file, creating a new identity the first
    /// time a canonical path is seen. Moved files are not yet detected: a
    /// move currently yields a new photo.
    pub fn photo_for_source(&mut self, source: &Path) -> Result<PhotoId, CatalogError> {
        let canonical = std::fs::canonicalize(source)?;
        let canonical = canonical
            .to_str()
            .ok_or_else(|| CatalogError::NonUtf8Path(canonical.clone()))?;
        let transaction = self.connection.transaction()?;
        let existing: Option<String> = transaction
            .query_row(
                "SELECT id FROM photos WHERE source_path = ?1",
                [canonical],
                |row| row.get(0),
            )
            .optional()?;
        let id = match existing {
            Some(id) => id,
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                transaction.execute(
                    "INSERT INTO photos (id, source_path, created_unix_ms) VALUES (?1, ?2, ?3)",
                    params![id, canonical, unix_time_ms()],
                )?;
                id
            }
        };
        transaction.commit()?;
        Ok(PhotoId(id))
    }

    /// The canonical source path recorded for a photo.
    pub fn photo_source(&self, photo: &PhotoId) -> Result<Option<PathBuf>, CatalogError> {
        Ok(self
            .connection
            .query_row(
                "SELECT source_path FROM photos WHERE id = ?1",
                [photo.as_str()],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(PathBuf::from))
    }

    /// Loads a photo's committed settings and history. A photo that has never
    /// been edited loads neutral settings under the latest process.
    pub fn load(&self, photo: &PhotoId) -> Result<EditDocument, CatalogError> {
        if self.photo_source(photo)?.is_none() {
            return Err(CatalogError::UnknownPhoto(photo.clone()));
        }
        let state = self
            .connection
            .query_row(
                "SELECT settings_json, history_cursor, history_next_seq
                 FROM develop_state WHERE photo_id = ?1",
                [photo.as_str()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((settings, cursor, next_seq)) = state else {
            return Ok(EditDocument::new(
                DevelopSettings::default(),
                EditHistory::new(self.history_capacity),
            ));
        };
        let mut statement = self.connection.prepare(
            "SELECT seq, label, before_json, after_json
             FROM develop_history WHERE photo_id = ?1 ORDER BY seq",
        )?;
        let rows = statement.query_map([photo.as_str()], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut entries = Vec::new();
        for row in rows {
            let (seq, label, before, after) = row?;
            entries.push(HistoryEntry {
                seq: non_negative(seq)?,
                label,
                before: DevelopSettings::decode(&before)?,
                after: DevelopSettings::decode(&after)?,
            });
        }
        let history = EditHistory::from_parts(
            entries,
            usize::try_from(non_negative(cursor)?).map_err(|_| CatalogError::Corrupt("cursor"))?,
            non_negative(next_seq)?,
            self.history_capacity,
        )?;
        Ok(EditDocument::new(
            DevelopSettings::decode(&settings)?,
            history,
        ))
    }

    /// Persists a photo's committed settings and history in one transaction.
    /// Uncommitted live previews are never written.
    pub fn save(&mut self, photo: &PhotoId, document: &EditDocument) -> Result<(), CatalogError> {
        self.save_batch(&[(photo, document)])
    }

    /// Persists several photos atomically, for multi-photo actions such as
    /// paste or sync: either every photo's step is stored or none is.
    pub fn save_batch(
        &mut self,
        documents: &[(&PhotoId, &EditDocument)],
    ) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        for (photo, document) in documents {
            save_document(&transaction, photo, document, now)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// The migrated version of the `develop` component.
    pub fn develop_component_version(&self) -> Result<i64, CatalogError> {
        component_version(&self.connection).map_err(Into::into)
    }
}

fn save_document(
    transaction: &Transaction<'_>,
    photo: &PhotoId,
    document: &EditDocument,
    now: i64,
) -> Result<(), CatalogError> {
    let settings = document.committed();
    let history = document.history();
    let changed = transaction.execute(
        "INSERT INTO develop_state (
             photo_id, settings_json, schema_version, process_version,
             history_cursor, history_next_seq, updated_unix_ms
         )
         SELECT id, ?2, ?3, ?4, ?5, ?6, ?7 FROM photos WHERE id = ?1
         ON CONFLICT(photo_id) DO UPDATE SET
             settings_json = excluded.settings_json,
             schema_version = excluded.schema_version,
             process_version = excluded.process_version,
             history_cursor = excluded.history_cursor,
             history_next_seq = excluded.history_next_seq,
             updated_unix_ms = excluded.updated_unix_ms",
        params![
            photo.as_str(),
            settings.encode(),
            SETTINGS_SCHEMA_VERSION,
            settings.process_version.number(),
            i64::try_from(history.cursor()).map_err(|_| CatalogError::Corrupt("cursor"))?,
            i64::try_from(history.next_seq()).map_err(|_| CatalogError::Corrupt("next_seq"))?,
            now,
        ],
    )?;
    if changed != 1 {
        return Err(CatalogError::UnknownPhoto(photo.clone()));
    }

    let stored: HashSet<i64> = {
        let mut statement =
            transaction.prepare("SELECT seq FROM develop_history WHERE photo_id = ?1")?;
        statement
            .query_map([photo.as_str()], |row| row.get(0))?
            .collect::<Result<_, _>>()?
    };
    let mut retained = HashSet::with_capacity(history.len());
    for entry in history.entries() {
        let seq = i64::try_from(entry.seq).map_err(|_| CatalogError::Corrupt("seq"))?;
        retained.insert(seq);
        // Entries are immutable once written and their sequence numbers are
        // never reused, so only new entries need inserting.
        if !stored.contains(&seq) {
            transaction.execute(
                "INSERT INTO develop_history (
                     photo_id, seq, label, before_json, after_json, created_unix_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    photo.as_str(),
                    seq,
                    entry.label,
                    entry.before.encode(),
                    entry.after.encode(),
                    now,
                ],
            )?;
        }
    }
    for seq in stored.difference(&retained) {
        transaction.execute(
            "DELETE FROM develop_history WHERE photo_id = ?1 AND seq = ?2",
            params![photo.as_str(), seq],
        )?;
    }
    Ok(())
}

fn migrate(connection: &mut Connection) -> Result<(), CatalogError> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS catalog_components (
             component TEXT PRIMARY KEY,
             version INTEGER NOT NULL CHECK (version >= 1)
         ) WITHOUT ROWID;",
    )?;
    let version = component_version(connection)?;
    if version > DEVELOP_COMPONENT_VERSION {
        return Err(CatalogError::NewerSchema {
            found: version,
            supported: DEVELOP_COMPONENT_VERSION,
        });
    }
    if version < 1 {
        let transaction = connection.transaction()?;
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
        import_legacy_exposure(&transaction)?;
        set_component_version(&transaction, 1)?;
        transaction.commit()?;
    }
    Ok(())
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

fn component_version(connection: &Connection) -> Result<i64, rusqlite::Error> {
    Ok(connection
        .query_row(
            "SELECT version FROM catalog_components WHERE component = ?1",
            [DEVELOP_COMPONENT],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

fn set_component_version(
    transaction: &Transaction<'_>,
    version: i64,
) -> Result<(), rusqlite::Error> {
    transaction.execute(
        "INSERT INTO catalog_components (component, version) VALUES (?1, ?2)
         ON CONFLICT(component) DO UPDATE SET version = excluded.version",
        params![DEVELOP_COMPONENT, version],
    )?;
    Ok(())
}

fn non_negative(value: i64) -> Result<u64, CatalogError> {
    u64::try_from(value).map_err(|_| CatalogError::Corrupt("negative counter"))
}

fn unix_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[derive(Debug)]
pub enum CatalogError {
    Sqlite(rusqlite::Error),
    Settings(SettingsError),
    Io(std::io::Error),
    NonUtf8Path(PathBuf),
    UnknownPhoto(PhotoId),
    NewerSchema { found: i64, supported: i64 },
    Corrupt(&'static str),
}

impl fmt::Display for CatalogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(error) => write!(formatter, "catalog database error: {error}"),
            Self::Settings(error) => write!(formatter, "{error}"),
            Self::Io(error) => write!(formatter, "catalog source path error: {error}"),
            Self::NonUtf8Path(path) => {
                write!(
                    formatter,
                    "source path is not valid UTF-8: {}",
                    path.display()
                )
            }
            Self::UnknownPhoto(photo) => write!(formatter, "photo {photo} is not in the catalog"),
            Self::NewerSchema { found, supported } => write!(
                formatter,
                "catalog develop schema {found} is newer than supported version {supported}"
            ),
            Self::Corrupt(field) => write!(formatter, "catalog develop state is corrupt: {field}"),
        }
    }
}

impl std::error::Error for CatalogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(error) => Some(error),
            Self::Settings(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for CatalogError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl From<SettingsError> for CatalogError {
    fn from(error: SettingsError) -> Self {
        Self::Settings(error)
    }
}

impl From<std::io::Error> for CatalogError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
