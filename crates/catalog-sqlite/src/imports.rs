//! Photo imports (#305): File ▸ Import Photos… adds photos where they are
//! or copies them in, and the catalog logs each import (`imports`) with the
//! photos it catalogued (`import_photos`), so CATALOG's Previous Import
//! survives a relaunch. Only the last few imports keep their photos.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use crate::library::{PhotoFilter, utf8};
use crate::volumes::photo_at;
use crate::{CatalogError, Library, LibraryPhoto, PhotoId, unix_time_ms};

/// How many imports keep their photos; older ones keep only their log row.
pub const IMPORTS_KEPT: i64 = 5;

/// One import's id in the catalog.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PhotoImportId(i64);

impl PhotoImportId {
    pub const fn value(self) -> i64 {
        self.0
    }

    /// Wraps an id read from this catalog.
    pub const fn from_catalog(id: i64) -> Self {
        Self(id)
    }
}

/// Whether an import catalogued the files where they are or copies of
/// them.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PhotoImportMode {
    /// Catalogued where they are.
    Add,
    /// Copied into a destination, and the copies catalogued.
    Copy,
}

impl PhotoImportMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Copy => "copy",
        }
    }

    fn from_sql(value: &str) -> Result<Self, CatalogError> {
        match value {
            "add" => Ok(Self::Add),
            "copy" => Ok(Self::Copy),
            _ => Err(CatalogError::Corrupt("imports: unknown mode")),
        }
    }
}

/// One import, as logged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhotoImport {
    pub id: PhotoImportId,
    pub mode: PhotoImportMode,
    /// The folder or volume the photos came from.
    pub source: PathBuf,
    /// Where copies went (Copy only).
    pub destination: Option<PathBuf>,
    pub started_unix_ms: i64,
    /// When the import ended; `None` while it runs (or if the app quit
    /// during it).
    pub finished_unix_ms: Option<i64>,
    /// Photos catalogued by it.
    pub photos: u64,
}

impl Library {
    /// Logs a new import and returns its id. Imports older than the last
    /// [`IMPORTS_KEPT`] lose their photo lists.
    pub fn begin_import(
        &mut self,
        mode: PhotoImportMode,
        source: &Path,
        destination: Option<&Path>,
    ) -> Result<PhotoImportId, CatalogError> {
        let source = utf8(source)?.to_owned();
        let destination = destination.map(utf8).transpose()?.map(str::to_owned);
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO imports (mode, source_path, destination_path, started_unix_ms)
             VALUES (?1, ?2, ?3, ?4)",
            params![mode.as_str(), source, destination, unix_time_ms()],
        )?;
        let id = PhotoImportId(transaction.last_insert_rowid());
        transaction.execute(
            "DELETE FROM import_photos WHERE import_id <= ?1",
            [id.0 - IMPORTS_KEPT],
        )?;
        transaction.commit()?;
        Ok(id)
    }

    /// Adds catalogued photos to `import`'s list (again is a no-op).
    pub fn add_import_photos(
        &mut self,
        import: PhotoImportId,
        photos: &[PhotoId],
    ) -> Result<(), CatalogError> {
        if photos.is_empty() {
            return Ok(());
        }
        let transaction = self.connection.transaction()?;
        {
            let mut statement = transaction.prepare_cached(
                "INSERT OR IGNORE INTO import_photos (import_id, photo_id) VALUES (?1, ?2)",
            )?;
            for photo in photos {
                statement.execute(params![import.0, photo.as_str()])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Records that `import` ended.
    pub fn finish_import(&mut self, import: PhotoImportId) -> Result<(), CatalogError> {
        self.connection.execute(
            "UPDATE imports SET finished_unix_ms = ?2 WHERE id = ?1",
            params![import.0, unix_time_ms()],
        )?;
        Ok(())
    }

    /// The folders imported from, the most recent first, at most `limit`.
    pub fn recent_import_sources(&self, limit: usize) -> Result<Vec<PathBuf>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT source_path FROM imports GROUP BY source_path ORDER BY MAX(id) DESC LIMIT ?1",
        )?;
        let rows = statement.query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
            row.get::<_, String>(0)
        })?;
        let mut sources = Vec::new();
        for row in rows {
            sources.push(PathBuf::from(row?));
        }
        Ok(sources)
    }

    /// The most recent import, with its photo count: CATALOG's Previous
    /// Import.
    pub fn last_import(&self) -> Result<Option<PhotoImport>, CatalogError> {
        let row = self
            .connection
            .prepare_cached(
                "SELECT i.id, i.mode, i.source_path, i.destination_path, i.started_unix_ms,
                        i.finished_unix_ms,
                        (SELECT COUNT(*) FROM import_photos p WHERE p.import_id = i.id)
                 FROM imports i ORDER BY i.id DESC LIMIT 1",
            )?
            .query_row([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })
            .optional()?;
        let Some((id, mode, source, destination, started, finished, photos)) = row else {
            return Ok(None);
        };
        Ok(Some(PhotoImport {
            id: PhotoImportId(id),
            mode: PhotoImportMode::from_sql(&mode)?,
            source: PathBuf::from(source),
            destination: destination.map(PathBuf::from),
            started_unix_ms: started,
            finished_unix_ms: finished,
            photos: photos.max(0) as u64,
        }))
    }

    /// The photos `import` catalogued that match `filter`, in path order.
    pub fn import_photos(
        &self,
        import: PhotoImportId,
        filter: &PhotoFilter,
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        self.photos_where(
            "p.id IN (SELECT photo_id FROM import_photos WHERE import_id = ?1)",
            vec![Box::new(import.0)],
            filter,
        )
    }

    /// Of `paths` (canonical, as scans record them), those the catalog
    /// already has a photo at: Import's "Already in catalog" in Add mode.
    pub fn catalogued_paths(&self, paths: &[PathBuf]) -> Result<HashSet<PathBuf>, CatalogError> {
        let mut found = HashSet::new();
        for path in paths {
            if path.to_str().is_some() && photo_at(&self.connection, path)?.is_some() {
                found.insert(path.clone());
            }
        }
        Ok(found)
    }
}
