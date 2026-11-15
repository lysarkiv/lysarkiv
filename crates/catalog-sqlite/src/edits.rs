//! Per-photo develop settings and their bounded undo history.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use develop_settings::{
    DEFAULT_HISTORY_CAPACITY, DevelopSettings, EditDocument, EditHistory, HistoryEntry,
    SETTINGS_SCHEMA_VERSION,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::schema::{
    DEVELOP_COMPONENT, component_version, file_name_text, folder_id, format_of, parent_text,
};
use crate::{CatalogError, PhotoId, open_connection, unix_time_ms};

/// A SQLite catalog of develop settings and history.
pub struct EditCatalog {
    connection: Connection,
    history_capacity: usize,
}

impl EditCatalog {
    /// Opens or creates a catalog and migrates the `develop` component.
    pub fn open(path: &Path) -> Result<Self, CatalogError> {
        let connection = open_connection(path)?;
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
    /// time a canonical path is seen. A file a library scan already indexed
    /// keeps that photo id. Moved files are not yet detected: a move
    /// currently yields a new photo.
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
                let path = Path::new(canonical);
                let folder = folder_id(&transaction, &mut HashMap::new(), parent_text(path))?;
                transaction.execute(
                    "INSERT INTO photos (
                         id, source_path, folder_id, file_name, format, created_unix_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        id,
                        canonical,
                        folder,
                        file_name_text(path),
                        format_of(path),
                        unix_time_ms()
                    ],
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
        component_version(&self.connection, DEVELOP_COMPONENT).map_err(Into::into)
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

fn non_negative(value: i64) -> Result<u64, CatalogError> {
    u64::try_from(value).map_err(|_| CatalogError::Corrupt("negative counter"))
}
