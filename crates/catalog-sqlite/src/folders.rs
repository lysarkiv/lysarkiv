//! The catalogued folders and the folder tree of the Library sidebar's
//! FOLDERS section (#227 step 2), and scans of a folder subtree.
//!
//! A *catalogued folder* is a library root: a folder added with File ▸
//! Add Folder to Catalog… or opened with Open Folder…. Below it, every
//! folder that holds photos has a `folders` row. The sidebar shows, per
//! volume, the catalogued folders that are not inside another one, and
//! below them every folder with photos and the folders between them; a
//! catalogued folder inside another is an ordinary folder there. Counts
//! are read in one grouped query and include subfolders in the caller's
//! tree ([`Library::folder_counts`]).

use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use crate::library::{Library, LibraryPhoto, PhotoFilter, RootId, ScanId, root_location, utf8};
use crate::volumes::{
    Located, ROOT_COLUMNS, VolumeId, derived_path_sql, folder_row, relative_subtree_bounds,
    root_from_row,
};
use crate::{CatalogError, LibraryRoot, unix_time_ms};

/// One `folders` row with how many photos it holds itself (not counting
/// subfolders).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderCount {
    pub id: i64,
    pub volume: VolumeId,
    /// From the volume's mount path; `""` for its top.
    pub relative: String,
    /// Derived from the volume's current mount path.
    pub path: PathBuf,
    /// Photos directly in it.
    pub photos: u64,
    /// Of them, those the last scan did not find.
    pub missing: u64,
    /// The folder itself was gone when its volume was last scanned.
    pub folder_missing: bool,
}

/// A catalogued folder (a library root) with where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CataloguedFolder {
    pub root: LibraryRoot,
    pub relative: String,
}

/// Whether `relative` is `ancestor` or below it.
pub fn relative_within(relative: &str, ancestor: &str) -> bool {
    ancestor.is_empty()
        || relative == ancestor
        || relative
            .strip_prefix(ancestor)
            .is_some_and(|rest| rest.starts_with('/'))
}

impl Library {
    /// Every `folders` row with its own photo count, by volume and path.
    /// One grouped query over the photos' `(folder_id, file_name)` index.
    pub fn folder_counts(&self) -> Result<Vec<FolderCount>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT f.id, f.volume_id, f.relative_path, f.path, f.missing_unix_ms IS NOT NULL,
                    COALESCE(c.photos, 0), COALESCE(m.missing, 0)
             FROM folders f
             LEFT JOIN (
                 SELECT folder_id, COUNT(*) AS photos FROM photos GROUP BY folder_id
             ) c ON c.folder_id = f.id
             LEFT JOIN (
                 SELECT folder_id, COUNT(*) AS missing FROM photos
                 WHERE availability = 'missing' GROUP BY folder_id
             ) m ON m.folder_id = f.id
             ORDER BY f.volume_id, f.relative_path",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(FolderCount {
                id: row.get(0)?,
                volume: VolumeId(row.get(1)?),
                relative: row.get(2)?,
                path: PathBuf::from(row.get::<_, String>(3)?),
                folder_missing: row.get(4)?,
                photos: row.get::<_, i64>(5)?.max(0) as u64,
                missing: row.get::<_, i64>(6)?.max(0) as u64,
            })
        })?;
        rows.collect::<Result<_, _>>().map_err(Into::into)
    }

    /// Every catalogued folder, by volume and path.
    pub fn catalogued_folders(&self) -> Result<Vec<CataloguedFolder>, CatalogError> {
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT {ROOT_COLUMNS}, relative_path FROM library_roots
             ORDER BY volume_id, relative_path"
        ))?;
        let rows = statement.query_map([], |row| {
            Ok(CataloguedFolder {
                root: root_from_row(row)?,
                relative: row.get(4)?,
            })
        })?;
        rows.collect::<Result<_, _>>().map_err(Into::into)
    }

    /// The catalogued folder that holds `relative` on `volume` (the
    /// outermost, if catalogued folders nest), without touching the file
    /// system.
    pub fn root_holding(
        &self,
        volume: VolumeId,
        relative: &str,
    ) -> Result<Option<CataloguedFolder>, CatalogError> {
        Ok(self
            .catalogued_folders()?
            .into_iter()
            .filter(|folder| {
                folder.root.volume == volume && relative_within(relative, &folder.relative)
            })
            .min_by_key(|folder| folder.relative.len()))
    }

    /// The catalogued folders of `volume` that are not inside another one:
    /// what synchronising the volume walks.
    pub fn outermost_roots(&self, volume: VolumeId) -> Result<Vec<CataloguedFolder>, CatalogError> {
        let folders: Vec<CataloguedFolder> = self
            .catalogued_folders()?
            .into_iter()
            .filter(|folder| folder.root.volume == volume)
            .collect();
        Ok(folders
            .iter()
            .filter(|folder| {
                !folders.iter().any(|other| {
                    other.root.id != folder.root.id
                        && other.relative != folder.relative
                        && relative_within(&folder.relative, &other.relative)
                })
            })
            .cloned()
            .collect())
    }

    /// Every photo on `volume` matching `filter`, in path order: a volume
    /// row as the source.
    pub fn photos_on_volume(
        &self,
        volume: VolumeId,
        filter: &PhotoFilter,
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        self.photos_where("f.volume_id = ?1", vec![Box::new(volume.value())], filter)
    }

    /// The photos in the folder at `relative` on `volume`, and with
    /// `subfolders` those below it, matching `filter`, in path order.
    pub fn photos_in_folder(
        &self,
        volume: VolumeId,
        relative: &str,
        subfolders: bool,
        filter: &PhotoFilter,
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        if !subfolders {
            return self.photos_where(
                "f.volume_id = ?1 AND f.relative_path = ?2",
                vec![Box::new(volume.value()), Box::new(relative.to_owned())],
                filter,
            );
        }
        let (lower, upper) = relative_subtree_bounds(relative);
        self.photos_where(
            "f.volume_id = ?1
             AND (?2 = '' OR f.relative_path = ?2
                  OR (f.relative_path > ?3 AND f.relative_path < ?4))",
            vec![
                Box::new(volume.value()),
                Box::new(relative.to_owned()),
                Box::new(lower),
                Box::new(upper),
            ],
            filter,
        )
    }

    /// The first `limit` photos of [`Library::photos_in_folder`] in the
    /// byte order of their paths (the grid's), read in a few milliseconds whatever the folder's size (#518):
    /// the grid shows them while the rest load. They walk the photos'
    /// path index from the folder's path, so only the photos returned are
    /// read.
    pub fn first_photos_in_folder(
        &self,
        volume: VolumeId,
        relative: &str,
        subfolders: bool,
        limit: usize,
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        let Some(path) = self
            .connection
            .query_row(
                &format!(
                    "SELECT {} FROM volumes v WHERE v.id = ?1",
                    derived_path_sql("v.mount_path", "?2")
                ),
                params![volume.value(), relative],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(Vec::new());
        };
        // Every photo below the folder has a path that starts with it and
        // a slash ('0' follows '/').
        let base = path.trim_end_matches('/');
        let (lower, upper) = (format!("{base}/"), format!("{base}0"));
        let folders = if subfolders {
            "SELECT id FROM folders WHERE volume_id = ?1
                 AND (?2 = '' OR relative_path = ?2
                      OR (relative_path > ?3 AND relative_path < ?4))"
        } else {
            "SELECT id FROM folders WHERE volume_id = ?1 AND relative_path = ?2 AND ?3 = ?3 AND ?4 = ?4"
        };
        let (folder_lower, folder_upper) = relative_subtree_bounds(relative);
        self.photos_where(
            &format!(
                "p.id IN (SELECT id FROM photos INDEXED BY photos_source
                     WHERE source_path >= ?5 AND source_path < ?6 AND +folder_id IN ({folders})
                     ORDER BY source_path LIMIT ?7)"
            ),
            vec![
                Box::new(volume.value()),
                Box::new(relative.to_owned()),
                Box::new(folder_lower),
                Box::new(folder_upper),
                Box::new(lower),
                Box::new(upper),
                Box::new(i64::try_from(limit).unwrap_or(i64::MAX)),
            ],
            &PhotoFilter::default(),
        )
    }

    /// Starts recording a scan of the folder at `relative` (at or below
    /// `root`): only that subtree's photos can become missing when it
    /// completes.
    pub fn begin_scan_at(&mut self, root: RootId, relative: &str) -> Result<ScanId, CatalogError> {
        let transaction = self.connection.transaction()?;
        let located = root_location(&transaction, root)?;
        let relative = relative.trim_matches('/');
        if !relative_within(relative, &located.relative) {
            return Err(CatalogError::InvalidValue("a folder outside its root"));
        }
        let folder = folder_row(
            &transaction,
            &mut Default::default(),
            &Located {
                relative: relative.to_owned(),
                ..located
            },
        )?;
        transaction.execute(
            "INSERT INTO scans (root_id, folder_id, started_unix_ms) VALUES (?1, ?2, ?3)",
            params![root.value(), folder, unix_time_ms()],
        )?;
        let scan = ScanId(transaction.last_insert_rowid());
        transaction.commit()?;
        Ok(scan)
    }

    /// When the last completed (or partial) scan covering the folder at
    /// `relative` on `volume` started: a scan of it or of a folder above
    /// it. A background synchronisation queued before then has nothing
    /// left to do.
    pub fn last_scan_covering(
        &self,
        volume: VolumeId,
        relative: &str,
    ) -> Result<Option<i64>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT s.started_unix_ms, f.relative_path FROM scans s
             JOIN folders f ON f.id = s.folder_id
             WHERE f.volume_id = ?1 AND s.outcome IN ('completed', 'partial')
             ORDER BY s.started_unix_ms DESC LIMIT 64",
        )?;
        let mut rows = statement.query([volume.value()])?;
        while let Some(row) = rows.next()? {
            let scope: String = row.get(1)?;
            if relative_within(relative, &scope) {
                return Ok(Some(row.get(0)?));
            }
        }
        Ok(None)
    }

    /// The folder row at `path`, on the volume that holds it, if the
    /// catalog has one: its volume and relative path.
    pub fn folder_at(&self, path: &Path) -> Result<Option<(VolumeId, String)>, CatalogError> {
        let text = utf8(path)?.trim_end_matches('/');
        let text = if text.is_empty() { "/" } else { text };
        Ok(self
            .connection
            .prepare_cached(
                "SELECT f.volume_id, f.relative_path FROM folders f
                 JOIN volumes v ON v.id = f.volume_id
                 WHERE f.path = ?1 ORDER BY v.state = 'online' DESC, f.id LIMIT 1",
            )?
            .query_row([text], |row| {
                Ok((VolumeId(row.get(0)?), row.get::<_, String>(1)?))
            })
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_nest_at_component_boundaries() {
        assert!(relative_within("2024/Rome", ""));
        assert!(relative_within("2024/Rome", "2024"));
        assert!(relative_within("2024", "2024"));
        assert!(!relative_within("2024-old", "2024"));
        assert!(!relative_within("2024", "2024/Rome"));
        assert!(!relative_within("", "2024"));
    }
}
