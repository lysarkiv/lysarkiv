use photo_metadata::{Descriptive, PhotoDetails, SidecarStamp};
use rusqlite::{Connection, Transaction, params};

use crate::keywords::adopt_file_keywords;
use crate::{CatalogError, Library, PhotoId};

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
        let rows = query.query_map([id.as_str()], |row| {
            Ok(SidecarStamp {
                file_name: row.get(0)?,
                byte_size: {
                    let size: i64 = row.get(1)?;
                    u64::try_from(size)
                        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, size))?
                },
                modified_ns: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Replaces only file-derived metadata; catalog overrides, culling and
    /// every cached derivative stay intact.
    pub fn refresh_sidecar(
        &mut self,
        id: &PhotoId,
        details: &PhotoDetails,
    ) -> Result<(), CatalogError> {
        let previous = self.photo_details(id)?.map(|details| details.descriptive());
        let file = details.descriptive();
        let transaction = self.connection.transaction()?;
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
