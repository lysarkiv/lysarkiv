use std::path::Path;

use photo_metadata::{Descriptive, PhotoDetails, SidecarStamp};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::keywords::adopt_file_keywords;
use crate::{CatalogError, Library, PhotoId};

const AUTO_WRITE: &str = "metadata.sidecars.auto_write";
const MERGE_CHANGED: &str = "metadata.sidecars.merge_changed";
const MERGE_EXISTING: &str = "metadata.sidecars.merge_existing";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SidecarSettings {
    pub auto_write: bool,
    pub merge_changed: bool,
    pub merge_existing: bool,
}

impl Default for SidecarSettings {
    fn default() -> Self {
        Self {
            auto_write: false,
            merge_changed: false,
            merge_existing: true,
        }
    }
}

/// The write [`Library::begin_sidecar_write`] replaced.
#[derive(Debug)]
#[must_use = "restore it with Library::cancel_sidecar_write if the rename fails"]
pub struct PreviousSidecarWrite(Option<SavedWrite>);

#[derive(Debug)]
struct SavedWrite {
    original_path: String,
    file_name: String,
    byte_size: i64,
    modified_ns: i64,
    created_here: bool,
}

fn upsert_write(
    connection: &Connection,
    id: &PhotoId,
    write: &SavedWrite,
) -> Result<(), CatalogError> {
    connection.execute(
        "INSERT INTO photo_sidecar_writes
             (photo_id, original_path, file_name, byte_size, modified_ns, created_here)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(photo_id) DO UPDATE SET original_path = excluded.original_path,
             file_name = excluded.file_name, byte_size = excluded.byte_size,
             modified_ns = excluded.modified_ns, created_here = excluded.created_here",
        params![
            id.as_str(),
            write.original_path,
            write.file_name,
            write.byte_size,
            write.modified_ns,
            write.created_here,
        ],
    )?;
    Ok(())
}

pub(crate) fn migrate_writes(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    // Recheck DNGs that already had both names under the old read rule.
    // The library will pick the private sidecar only if it can read it.
    // `photo_sidecar_pending` survives quitting, so a queued or failed save
    // is retried; `generation` goes up with every new request, so a save
    // that read older values does not clear a newer one.
    transaction.execute_batch(
        "CREATE TABLE photo_sidecar_writes (
             photo_id TEXT PRIMARY KEY NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             original_path TEXT NOT NULL,
             file_name TEXT NOT NULL,
             byte_size INTEGER NOT NULL CHECK(byte_size >= 0),
             modified_ns INTEGER NOT NULL,
             created_here INTEGER NOT NULL CHECK(created_here IN (0, 1))
         ) WITHOUT ROWID;
         CREATE TABLE photo_sidecar_pending (
             photo_id TEXT PRIMARY KEY NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             generation INTEGER NOT NULL CHECK(generation >= 1)
         ) WITHOUT ROWID;
         DELETE FROM photo_sidecars WHERE EXISTS (
             SELECT 1 FROM photos p
             WHERE p.id = photo_sidecars.photo_id AND p.format = 'dng'
                 AND photo_sidecars.file_name = p.file_name || '.xmp'
         );",
    )?;
    Ok(())
}

pub(crate) fn migrate(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "CREATE TABLE photo_sidecars (
             photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             file_name TEXT NOT NULL,
             byte_size INTEGER NOT NULL CHECK(byte_size >= 0),
             modified_ns INTEGER NOT NULL,
             PRIMARY KEY(photo_id, file_name)
         ) WITHOUT ROWID;
         ALTER TABLE photos ADD COLUMN import_file_culling INTEGER NOT NULL DEFAULT 0
             CHECK(import_file_culling IN (0, 1));",
    )?;
    Ok(())
}

pub(crate) fn record_stamps(
    connection: &Connection,
    id: &PhotoId,
    stamps: &[SidecarStamp],
) -> Result<(), CatalogError> {
    connection.execute(
        "DELETE FROM photo_sidecars WHERE photo_id = ?1",
        [id.as_str()],
    )?;
    for stamp in stamps {
        connection.execute(
            "INSERT INTO photo_sidecars(photo_id, file_name, byte_size, modified_ns)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                id.as_str(),
                stamp.file_name,
                i64::try_from(stamp.byte_size)
                    .map_err(|_| CatalogError::InvalidValue("sidecar size"))?,
                stamp.modified_ns
            ],
        )?;
    }
    Ok(())
}

fn mark_pending<'a>(
    connection: &Connection,
    ids: impl IntoIterator<Item = &'a PhotoId>,
) -> Result<(), CatalogError> {
    let mut mark = connection.prepare_cached(
        "INSERT INTO photo_sidecar_pending(photo_id, generation)
         SELECT id, 1 FROM photos WHERE id = ?1
         ON CONFLICT(photo_id) DO UPDATE SET generation = generation + 1",
    )?;
    for id in ids {
        mark.execute([id.as_str()])?;
    }
    Ok(())
}

/// When automatic saving is on, marks `ids` as waiting for a sidecar save
/// in the same transaction as the edit that changed them, so a crash
/// before the save is queued cannot lose it.
pub(crate) fn mark_edited<'a>(
    connection: &Connection,
    ids: impl IntoIterator<Item = &'a PhotoId>,
) -> Result<(), CatalogError> {
    let auto_write = connection
        .query_row(
            "SELECT value FROM library_settings WHERE key = ?1",
            [AUTO_WRITE],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    if auto_write.as_deref() == Some("true") {
        mark_pending(connection, ids)?;
    }
    Ok(())
}

pub(crate) fn is_catalog_output(
    connection: &Connection,
    id: &PhotoId,
    details: &PhotoDetails,
) -> Result<bool, CatalogError> {
    let Some(sidecar) = &details.sidecar else {
        return Ok(false);
    };
    let Some(read) = details
        .sidecar_stamps
        .iter()
        .find(|stamp| stamp.file_name == sidecar.file_name)
    else {
        return Ok(false);
    };
    let bytes =
        i64::try_from(read.byte_size).map_err(|_| CatalogError::InvalidValue("sidecar size"))?;
    let Some(own) = connection
        .query_row(
            "SELECT source_path FROM photos WHERE id = ?1",
            [id.as_str()],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(false);
    };
    // Our write for this photo, or for the other photo of a RAW+DNG or
    // RAW+JPEG pair whose shared `NAME.xmp` this one reads too: either way
    // the values are the catalog's, not a change made outside the app.
    let mut query = connection.prepare_cached(
        "SELECT w.photo_id, w.original_path FROM photo_sidecar_writes w
         JOIN photos p ON p.id = w.photo_id AND w.original_path = p.source_path
         WHERE w.file_name = ?1 COLLATE NOCASE AND w.byte_size = ?2 AND w.modified_ns = ?3",
    )?;
    let writers = query.query_map(params![sidecar.file_name, bytes, read.modified_ns], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let folder = Path::new(&own).parent();
    for writer in writers {
        let (writer, original) = writer?;
        if writer == id.as_str() || Path::new(&original).parent() == folder {
            return Ok(true);
        }
    }
    Ok(false)
}

// Only an import with the option ticked sets `import_file_culling`. Adopted
// marks leave `culled_unix_ms` unset: they are a starting point, not culling
// done here, so the photo stays unreviewed and move detection and relink
// still see it as having no work of its own.
pub(crate) fn adopt_culling(
    connection: &Connection,
    id: &PhotoId,
    file: &Descriptive,
) -> Result<(), CatalogError> {
    let rating = file
        .rating
        .filter(|rating| (1..=5).contains(rating))
        .unwrap_or(0);
    let label = match file
        .label
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("red") => 1,
        Some("yellow") => 2,
        Some("green") => 3,
        Some("blue") => 4,
        Some("purple") => 5,
        _ => 0,
    };
    connection.execute(
        "UPDATE photos SET rating = CASE WHEN rating = 0 THEN ?2 ELSE rating END,
             color_label = CASE WHEN color_label = 0 THEN ?3 ELSE color_label END
         WHERE id = ?1 AND import_file_culling = 1 AND culled_unix_ms IS NULL",
        params![id.as_str(), rating, label],
    )?;
    Ok(())
}

impl Library {
    pub fn sidecar_settings(&self) -> Result<SidecarSettings, CatalogError> {
        let boolean = |key, default| match self.library_setting(key)?.as_deref() {
            None => Ok(default),
            Some("true") => Ok(true),
            Some("false") => Ok(false),
            Some(_) => Err(CatalogError::Corrupt(key)),
        };
        let defaults = SidecarSettings::default();
        Ok(SidecarSettings {
            auto_write: boolean(AUTO_WRITE, defaults.auto_write)?,
            merge_changed: boolean(MERGE_CHANGED, defaults.merge_changed)?,
            merge_existing: boolean(MERGE_EXISTING, defaults.merge_existing)?,
        })
    }

    pub fn set_sidecar_settings(&mut self, settings: SidecarSettings) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        for (key, value) in [
            (AUTO_WRITE, settings.auto_write),
            (MERGE_CHANGED, settings.merge_changed),
            (MERGE_EXISTING, settings.merge_existing),
        ] {
            transaction.execute(
                "INSERT INTO library_settings(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, if value { "true" } else { "false" }],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn last_sidecar_write(
        &self,
        id: &PhotoId,
        path: &Path,
    ) -> Result<Option<(SidecarStamp, bool)>, CatalogError> {
        Ok(self
            .connection
            .query_row(
                "SELECT file_name, byte_size, modified_ns, created_here
                 FROM photo_sidecar_writes WHERE photo_id = ?1 AND original_path = ?2",
                params![id.as_str(), crate::library::utf8(path)?],
                |row| Ok((Self::read_stamp(row)?, row.get(3)?)),
            )
            .optional()?)
    }

    /// Records a write without adopting the app's output as file metadata:
    /// undo still needs the file values that preceded the catalog edit.
    pub fn record_sidecar_write(
        &mut self,
        id: &PhotoId,
        path: &Path,
        installed: &SidecarStamp,
        observed: &[SidecarStamp],
        created_here: bool,
    ) -> Result<(), CatalogError> {
        let bytes = i64::try_from(installed.byte_size)
            .map_err(|_| CatalogError::InvalidValue("sidecar size"))?;
        let transaction = self.connection.transaction()?;
        upsert_write(
            &transaction,
            id,
            &SavedWrite {
                original_path: crate::library::utf8(path)?.to_owned(),
                file_name: installed.file_name.clone(),
                byte_size: bytes,
                modified_ns: installed.modified_ns,
                created_here,
            },
        )?;
        // On a case-insensitive volume the reader may stamp both names.
        // Never acknowledge a different sidecar or an edit after the rename.
        for stamp in observed.iter().filter(|stamp| {
            stamp.file_name.eq_ignore_ascii_case(&installed.file_name)
                && stamp.byte_size == installed.byte_size
                && stamp.modified_ns == installed.modified_ns
        }) {
            transaction.execute(
                "INSERT INTO photo_sidecars(photo_id, file_name, byte_size, modified_ns)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(photo_id, file_name) DO UPDATE SET byte_size = excluded.byte_size,
                     modified_ns = excluded.modified_ns",
                params![id.as_str(), stamp.file_name, bytes, installed.modified_ns],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Records `installed` as the photo's last write just before the rename
    /// puts it in place, so a rescan that sees the new file first treats it
    /// as the catalog's output. Returns what to restore with
    /// [`Self::cancel_sidecar_write`] if the rename then fails.
    pub fn begin_sidecar_write(
        &mut self,
        id: &PhotoId,
        path: &Path,
        installed: &SidecarStamp,
        created_here: bool,
    ) -> Result<PreviousSidecarWrite, CatalogError> {
        let transaction = self.connection.transaction()?;
        let previous = transaction
            .query_row(
                "SELECT original_path, file_name, byte_size, modified_ns, created_here
                 FROM photo_sidecar_writes WHERE photo_id = ?1",
                [id.as_str()],
                |row| {
                    Ok(SavedWrite {
                        original_path: row.get(0)?,
                        file_name: row.get(1)?,
                        byte_size: row.get(2)?,
                        modified_ns: row.get(3)?,
                        created_here: row.get(4)?,
                    })
                },
            )
            .optional()?;
        upsert_write(
            &transaction,
            id,
            &SavedWrite {
                original_path: crate::library::utf8(path)?.to_owned(),
                file_name: installed.file_name.clone(),
                byte_size: i64::try_from(installed.byte_size)
                    .map_err(|_| CatalogError::InvalidValue("sidecar size"))?,
                modified_ns: installed.modified_ns,
                created_here,
            },
        )?;
        transaction.commit()?;
        Ok(PreviousSidecarWrite(previous))
    }

    /// Puts back the write [`Self::begin_sidecar_write`] replaced, when the
    /// sidecar was not installed after all.
    pub fn cancel_sidecar_write(
        &mut self,
        id: &PhotoId,
        previous: PreviousSidecarWrite,
    ) -> Result<(), CatalogError> {
        match previous.0 {
            Some(write) => upsert_write(&self.connection, id, &write),
            None => {
                self.connection.execute(
                    "DELETE FROM photo_sidecar_writes WHERE photo_id = ?1",
                    [id.as_str()],
                )?;
                Ok(())
            }
        }
    }

    /// Marks photos whose sidecar must be saved, until
    /// [`Self::settle_sidecar_pending`] clears the same generation.
    pub fn mark_sidecars_pending(&mut self, ids: &[PhotoId]) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        mark_pending(&transaction, ids)?;
        transaction.commit()?;
        Ok(())
    }

    /// Marks every photo in the catalog, for Save to Sidecars.
    pub fn mark_all_sidecars_pending(&mut self) -> Result<(), CatalogError> {
        self.connection.execute(
            "INSERT INTO photo_sidecar_pending(photo_id, generation)
             SELECT id, 1 FROM photos WHERE true
             ON CONFLICT(photo_id) DO UPDATE SET generation = generation + 1",
            [],
        )?;
        Ok(())
    }

    /// Each waiting photo and its generation, oldest request first.
    pub fn pending_sidecars(&self) -> Result<Vec<(PhotoId, i64)>, CatalogError> {
        let mut query = self.connection.prepare_cached(
            "SELECT photo_id, generation FROM photo_sidecar_pending ORDER BY photo_id",
        )?;
        let rows = query.query_map([], |row| {
            Ok((PhotoId::from_catalog(row.get::<_, String>(0)?), row.get(1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn pending_sidecar_count(&self) -> Result<usize, CatalogError> {
        let count: i64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM photo_sidecar_pending", [], |row| {
                    row.get(0)
                })?;
        Ok(usize::try_from(count).unwrap_or_default())
    }

    /// Clears the mark if no request came in after `generation` was read.
    pub fn settle_sidecar_pending(
        &mut self,
        id: &PhotoId,
        generation: i64,
    ) -> Result<(), CatalogError> {
        self.connection.execute(
            "DELETE FROM photo_sidecar_pending WHERE photo_id = ?1 AND generation = ?2",
            params![id.as_str(), generation],
        )?;
        Ok(())
    }

    /// Kept for pending photos too, so stopping and resuming an import does
    /// not silently turn adoption back on.
    pub fn set_import_file_culling(&self, id: &PhotoId, adopt: bool) -> Result<(), CatalogError> {
        self.connection.execute(
            "UPDATE photos SET import_file_culling = ?2 WHERE id = ?1 AND indexed_unix_ms IS NULL",
            params![id.as_str(), adopt],
        )?;
        Ok(())
    }

    pub fn sidecar_stamps(&self, id: &PhotoId) -> Result<Vec<SidecarStamp>, CatalogError> {
        let mut query = self.connection.prepare_cached(
            "SELECT file_name, byte_size, modified_ns FROM photo_sidecars
             WHERE photo_id = ?1 ORDER BY file_name",
        )?;
        let rows = query.query_map([id.as_str()], Self::read_stamp)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn read_stamp(row: &rusqlite::Row<'_>) -> rusqlite::Result<SidecarStamp> {
        let size: i64 = row.get(1)?;
        Ok(SidecarStamp {
            file_name: row.get(0)?,
            byte_size: u64::try_from(size)
                .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, size))?,
            modified_ns: row.get(2)?,
        })
    }

    /// Replaces only file-derived metadata; catalog overrides, culling and
    /// every cached derivative stay intact.
    pub fn refresh_sidecar(
        &mut self,
        id: &PhotoId,
        details: &PhotoDetails,
    ) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        if is_catalog_output(&transaction, id, details)? {
            // A different candidate changed, but the selected packet is
            // still our own output. Do not feed it back into catalog edits.
            record_stamps(&transaction, id, &details.sidecar_stamps)?;
            transaction.commit()?;
            return Ok(());
        }
        let previous = crate::library::query_photo_details(&transaction, id)?
            .map(|details| details.descriptive());
        let file = details.descriptive();
        adopt_file_keywords(&transaction, id, previous.as_ref(), Some(&file), false)?;
        transaction.execute(
            "UPDATE photo_metadata SET details_json = ?2, descriptive_json = ?3 WHERE photo_id = ?1",
            params![id.as_str(), details.encode(), file.encode()],
        )?;
        record_stamps(&transaction, id, &details.sidecar_stamps)?;
        transaction.commit()?;
        Ok(())
    }
}
