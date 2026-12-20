//! Photo imports (#305): File ▸ Import Photos… adds photos where they are
//! or copies them in, and the catalog logs each import (`imports`) with the
//! photos it catalogued (`import_photos`), so CATALOG's Previous Import
//! survives a relaunch. Only the last few imports keep their photos.
//!
//! Add catalogues a folder, so a later scan or sync of it would catalogue
//! everything in it. What an Add import left unchecked, and the subfolders
//! it did not list, are kept in `import_excluded` (by volume and relative
//! path), and scans and syncs skip them while they are not catalogued.
//! Remove from Catalog (#316) leaves the same kind of row on each removed
//! photo's file (`origin = 'removal'`); adding or opening the folder again
//! lifts only an import's rows, so those files stay out until the removal
//! is undone or Import checks them.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use crate::folders::relative_within;
use crate::library::{PhotoFilter, ScanId, SourceFile, scan_root, utf8};
use crate::relink::subtree_has_photos;
use crate::volumes::{VolumeId, candidates, photo_at, relative_subtree_bounds, relative_to};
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

/// A catalogued photo with a candidate's file name and size: what Copy's
/// duplicate rule compares further.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportTwin {
    /// As the catalog keeps it (`YYYY-MM-DDTHH:MM:SS`), when indexed.
    pub capture_time: Option<String>,
    pub fingerprint: Option<String>,
}

/// A catalogued photo whose file is gone, with the name and size of an
/// uncatalogued file (see [`Library::gone_twins`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoneTwin {
    pub photo: PhotoId,
    pub fingerprint: String,
    /// As the catalog keeps it (`YYYY-MM-DDTHH:MM:SS`), when known.
    pub capture_time: Option<String>,
    /// Online photos with its name and size still waiting to be indexed
    /// (no fingerprint yet). The caller fingerprints these: one with the
    /// photo's content means the move was already found.
    pub pending: Vec<PathBuf>,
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

/// What an Add import chose in the folder it imported from: the scans and
/// syncs that walk the folder later leave out what it left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportChoice {
    /// The folder imported from, canonical (as scans record paths).
    pub folder: PathBuf,
    /// Whether its subfolders were listed (Include Subfolders).
    pub subfolders: bool,
    /// The photos imported.
    pub checked: Vec<PathBuf>,
    /// The photos listed and left unchecked (none catalogued).
    pub unchecked: Vec<PathBuf>,
    /// The folder's own subfolders, when they were not listed (the
    /// listing finds them).
    pub unlisted: Vec<PathBuf>,
}

/// A volume's exclusions: relative path to (subtree, excluded). A file's
/// own row decides for it; otherwise the nearest folder row at or above
/// it does (a subtree row with `excluded` false lets a folder inside an
/// excluded one in again); with none, it is not excluded.
#[derive(Default)]
pub(crate) struct Exclusions(HashMap<String, (bool, bool)>);

impl Exclusions {
    fn load(connection: &Connection, volume: VolumeId) -> Result<Self, CatalogError> {
        let mut statement = connection.prepare_cached(
            "SELECT relative_path, subtree, excluded FROM import_excluded WHERE volume_id = ?1",
        )?;
        let rows = statement.query_map([volume.0], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (row.get::<_, bool>(1)?, row.get::<_, bool>(2)?),
            ))
        })?;
        Ok(Self(rows.collect::<Result<_, _>>()?))
    }

    /// Whether the file at `relative` is excluded.
    pub(crate) fn file(&self, relative: &str) -> bool {
        if let Some(&(false, excluded)) = self.0.get(relative) {
            return excluded;
        }
        self.folder(parent_of(relative))
    }

    /// Whether what is in the folder at `relative` is excluded.
    fn folder(&self, relative: &str) -> bool {
        let mut folder = relative;
        loop {
            if let Some(&(true, excluded)) = self.0.get(folder) {
                return excluded;
            }
            if folder.is_empty() {
                return false;
            }
            folder = parent_of(folder);
        }
    }
}

/// The relative path's folder (`""` at the volume's top).
fn parent_of(relative: &str) -> &str {
    relative.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// Whether `relative` is strictly inside the folder `folder`.
fn inside(folder: &str, relative: &str) -> bool {
    if folder.is_empty() {
        !relative.is_empty()
    } else {
        relative
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

/// The relative paths of the catalogued folders on `scan`'s volume other
/// than the one it scans.
fn other_roots(connection: &Connection, scan: ScanId) -> Result<Vec<String>, CatalogError> {
    let mut statement = connection.prepare_cached(
        "SELECT r.relative_path FROM library_roots r JOIN scans s ON s.id = ?1
         JOIN library_roots own ON own.id = s.root_id
         WHERE r.volume_id = own.volume_id AND r.id != own.id",
    )?;
    let rows = statement.query_map([scan.value()], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Deletes `volume`'s import exclusion rows at or below `relative` (not
/// those Remove from Catalog left); returns how many.
pub(crate) fn delete_exclusions_within(
    connection: &Connection,
    volume: VolumeId,
    relative: &str,
) -> Result<usize, CatalogError> {
    if relative.is_empty() {
        return Ok(connection.execute(
            "DELETE FROM import_excluded WHERE volume_id = ?1 AND origin = 'import'",
            [volume.0],
        )?);
    }
    let (lower, upper) = relative_subtree_bounds(relative);
    Ok(connection.execute(
        "DELETE FROM import_excluded WHERE volume_id = ?1 AND origin = 'import'
           AND (relative_path = ?2 OR (relative_path > ?3 AND relative_path < ?4))",
        params![volume.0, relative, lower, upper],
    )?)
}

/// Whether anything is excluded at all (most catalogs: nothing).
pub(crate) fn any_excluded(connection: &Connection) -> Result<bool, CatalogError> {
    Ok(connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM import_excluded WHERE excluded)",
        [],
        |row| row.get(0),
    )?)
}

/// Each volume's exclusions, read once.
#[derive(Default)]
pub(crate) struct ExclusionCache(HashMap<VolumeId, Exclusions>);

impl ExclusionCache {
    pub(crate) fn get(
        &mut self,
        connection: &Connection,
        volume: VolumeId,
    ) -> Result<&Exclusions, CatalogError> {
        Ok(match self.0.entry(volume) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(Exclusions::load(connection, volume)?),
        })
    }
}

impl Library {
    /// Records what an Add import (scanning as `scan`) chose in its
    /// folder: the unchecked photos and, without subfolders, the unlisted
    /// subfolders (but none with catalogued photos or catalogued folders
    /// in, at or above it) are excluded from later scans and syncs; the
    /// checked ones and the folder itself are not; with subfolders, what
    /// was excluded inside the folder before is replaced by this choice
    /// (but a removed photo's file stays out unless it was checked).
    pub fn record_import_choice(
        &mut self,
        scan: ScanId,
        choice: &ImportChoice,
    ) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        let root = scan_root(&transaction, scan)?;
        let volume = root.volume;
        let relative = |path: &Path| -> Option<String> { relative_to(&root.mount, path.to_str()?) };
        let Some(folder) = relative(&choice.folder) else {
            return Ok(());
        };
        let now = unix_time_ms();
        let delete = |path: &str| {
            transaction.execute(
                "DELETE FROM import_excluded WHERE volume_id = ?1 AND relative_path = ?2",
                params![volume.0, path],
            )
        };
        let delete_import = |path: &str| {
            transaction.execute(
                "DELETE FROM import_excluded
                 WHERE volume_id = ?1 AND relative_path = ?2 AND origin = 'import'",
                params![volume.0, path],
            )
        };
        // A row Remove from Catalog left keeps its origin.
        let put = |path: &str, subtree: bool, excluded: bool| {
            transaction.execute(
                "INSERT INTO import_excluded
                     (volume_id, relative_path, subtree, excluded, recorded_unix_ms, origin)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'import')
                 ON CONFLICT (volume_id, relative_path) DO UPDATE SET
                     subtree = excluded.subtree,
                     excluded = excluded.excluded,
                     recorded_unix_ms = excluded.recorded_unix_ms",
                params![volume.0, path, subtree, excluded, now],
            )
        };
        let before = Exclusions::load(&transaction, volume)?;
        if choice.subfolders {
            // Everything inside was listed: this choice replaces any before,
            // and the folder is in whatever a folder above says.
            for path in before.0.keys().filter(|path| inside(&folder, path)) {
                delete_import(path)?;
            }
            put(&folder, true, false)?;
        } else {
            if before.folder(&folder) {
                put(&folder, true, false)?;
            }
            // A subfolder the catalog already has photos or a catalogued
            // folder in was not left out by this import.
            let others = other_roots(&transaction, scan)?;
            for path in choice.unlisted.iter().filter_map(|path| relative(path)) {
                let catalogued = others
                    .iter()
                    .any(|other| relative_within(other, &path) || relative_within(&path, other))
                    || subtree_has_photos(&transaction, volume, &path)?;
                if !catalogued && !before.0.contains_key(&path) {
                    put(&path, true, true)?;
                }
            }
        }
        for path in choice.checked.iter().filter_map(|path| relative(path)) {
            delete(&path)?;
        }
        for path in choice.unchecked.iter().filter_map(|path| relative(path)) {
            put(&path, false, true)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Lets what an earlier Add import left out at or below `relative` on
    /// `volume` in again, as adding or opening that folder explicitly
    /// does: its exclusions there go, and a folder above that left it out
    /// no longer does. Photos removed from the catalog stay out. Returns
    /// whether anything changed.
    pub fn include_left_out(
        &mut self,
        volume: VolumeId,
        relative: &str,
    ) -> Result<bool, CatalogError> {
        let transaction = self.connection.transaction()?;
        let removed = delete_exclusions_within(&transaction, volume, relative)?;
        let lifted = Exclusions::load(&transaction, volume)?.folder(relative);
        if lifted {
            transaction.execute(
                "INSERT OR REPLACE INTO import_excluded
                     (volume_id, relative_path, subtree, excluded, recorded_unix_ms)
                 VALUES (?1, ?2, 1, 0, ?3)",
                params![volume.0, relative, unix_time_ms()],
            )?;
        }
        transaction.commit()?;
        Ok(removed > 0 || lifted)
    }

    /// Of `paths` (canonical files), those an earlier Add import left
    /// out: Import's "Left out before".
    pub fn import_excluded(&self, paths: &[PathBuf]) -> Result<HashSet<PathBuf>, CatalogError> {
        let mut found = HashSet::new();
        if paths.is_empty() || !any_excluded(&self.connection)? {
            return Ok(found);
        }
        let mut cache = ExclusionCache::default();
        for path in paths {
            let Some(text) = path.to_str() else {
                continue;
            };
            let Some((located, _)) = candidates(&self.connection, text)?.into_iter().next() else {
                continue;
            };
            if cache
                .get(&self.connection, located.volume)?
                .file(&located.relative)
            {
                found.insert(path.clone());
            }
        }
        Ok(found)
    }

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

    /// For a check (#399), which adds no new photos but must still notice
    /// moves: the uncatalogued files among `files` that share their name
    /// and size with a fingerprinted photo whose file is gone (missing, or
    /// no longer on its online volume), with those photos. The caller
    /// compares fingerprints and capture times before registering any. A
    /// gone photo with an online twin of the same fingerprint catalogued
    /// already is left out, so its other copies are not claimed later; an
    /// unrelated photo that only shares its name and size does not count.
    /// Twins still waiting to be indexed come back in
    /// [`GoneTwin::pending`] for the caller to compare. Lists only; writes
    /// nothing.
    pub fn gone_twins(
        &self,
        files: &[SourceFile],
    ) -> Result<HashMap<PathBuf, Vec<GoneTwin>>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT p.id, p.fingerprint, m.capture_time, p.source_path, p.availability
             FROM photos p
             JOIN folders f ON f.id = p.folder_id
             JOIN volumes v ON v.id = f.volume_id
             LEFT JOIN photo_metadata m ON m.photo_id = p.id
             WHERE p.file_name = ?1 AND p.byte_size = ?2 AND p.fingerprint IS NOT NULL
               AND (p.availability = 'missing'
                    OR (p.availability = 'online' AND v.state = 'online'))
               AND NOT EXISTS (
                   SELECT 1 FROM photos n
                   WHERE n.file_name = p.file_name AND n.byte_size = p.byte_size
                     AND n.id != p.id AND n.availability = 'online'
                     AND n.fingerprint = p.fingerprint)",
        )?;
        let mut pending = self.connection.prepare_cached(
            "SELECT source_path FROM photos
             WHERE file_name = ?1 AND byte_size = ?2 AND id != ?3
               AND availability = 'online' AND fingerprint IS NULL
               AND index_state = 'pending'",
        )?;
        let mut twins = HashMap::new();
        for file in files {
            let Ok(size) = i64::try_from(file.identity.byte_size) else {
                continue;
            };
            let name = crate::schema::file_name_text(&file.path);
            if name.is_empty() || photo_at(&self.connection, &file.path)?.is_some() {
                continue;
            }
            let rows: Vec<(String, String, Option<String>, String, String)> = statement
                .query_map(params![name, size], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                })?
                .collect::<Result<_, _>>()?;
            let mut gone = Vec::new();
            for (id, fingerprint, capture_time, source, availability) in rows {
                let is_gone = availability == "missing"
                    || std::fs::symlink_metadata(&source)
                        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
                if !is_gone {
                    continue;
                }
                let waiting = pending
                    .query_map(params![name, size, id], |row| row.get::<_, String>(0))?
                    .map(|path| path.map(PathBuf::from))
                    .collect::<Result<_, _>>()?;
                gone.push(GoneTwin {
                    photo: PhotoId(id),
                    fingerprint,
                    capture_time,
                    pending: waiting,
                });
            }
            if !gone.is_empty() {
                twins.insert(file.path.clone(), gone);
            }
        }
        Ok(twins)
    }

    /// The catalogued photos with each file name and size, for Copy's
    /// duplicate rule (#305): a candidate is already imported when one of
    /// them also has its capture time and fingerprint, where both are
    /// known.
    pub fn import_twins(
        &self,
        files: &[(String, u64)],
    ) -> Result<HashMap<(String, u64), Vec<ImportTwin>>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT m.capture_time, p.fingerprint FROM photos p
             LEFT JOIN photo_metadata m ON m.photo_id = p.id
             WHERE p.file_name = ?1 AND p.byte_size = ?2",
        )?;
        let mut twins = HashMap::new();
        for (name, size) in files {
            let Ok(bytes) = i64::try_from(*size) else {
                continue;
            };
            let found = statement
                .query_map(params![name, bytes], |row| {
                    Ok(ImportTwin {
                        capture_time: row.get(0)?,
                        fingerprint: row.get(1)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            if !found.is_empty() {
                twins.insert((name.clone(), *size), found);
            }
        }
        Ok(twins)
    }
}
