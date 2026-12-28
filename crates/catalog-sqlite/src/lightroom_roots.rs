//! Lightroom's root folders and offline imports (#227 step 5): the roots an
//! import records as catalogued folders, where photos under a root pointed
//! at a volume go, and the thumbnails taken from Lightroom's previews for
//! photos imported while their volume is not connected.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{Connection, params};

use crate::library::{upsert_cache_entry, utf8};
use crate::volumes::{
    Located, VolumeId, VolumeKind, derive_path, folder_row, locate_or_create, query_volume,
    relative_to,
};
use crate::{CacheEntry, CatalogError, Library, PhotoId, PreviewKind, PreviewOrigin, unix_time_ms};

/// A Lightroom root folder an import records as a catalogued folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportRoot {
    /// The folder: canonical when it was found on disk, otherwise as
    /// Lightroom recorded it (or as remapped).
    pub path: PathBuf,
    /// The volume chosen for it in the dry run (a root pointed at a volume
    /// that is not connected); `None` finds it from the path, creating a
    /// volume of unknown kind for a `/Volumes/<name>` the catalog has none
    /// for.
    pub volume: Option<VolumeId>,
    /// Whether the folder was found on disk.
    pub reachable: bool,
}

/// A root placed by [`place_roots`]: its path and where it is.
#[derive(Clone, Debug)]
pub(crate) struct PlacedRoot {
    path: String,
    located: Located,
    /// Whether the dry run chose its volume, so photos under it go there.
    pinned: bool,
}

/// Records each root as a catalogued folder unless it already is one. A
/// new one is never "opened": it joins FOLDERS but not Open Recent. Returns
/// the roots placed, and how many were new.
pub(crate) fn place_roots(
    connection: &Connection,
    roots: &[ImportRoot],
) -> Result<(Vec<PlacedRoot>, u64), CatalogError> {
    let mut placed = Vec::with_capacity(roots.len());
    let mut added = 0;
    let now = unix_time_ms();
    for root in roots {
        let text = utf8(&root.path)?.trim_end_matches('/');
        let text = if text.is_empty() { "/" } else { text };
        let located = match root.volume {
            Some(volume) => located_on(connection, volume, text)?,
            None => locate_or_create(connection, text, root.reachable)?,
        };
        added += connection.execute(
            "INSERT INTO library_roots (volume_id, relative_path, path, added_unix_ms, last_opened_unix_ms)
             VALUES (?1, ?2, ?3, ?4, 0)
             ON CONFLICT(volume_id, relative_path) DO NOTHING",
            params![
                located.volume.value(),
                located.relative,
                derive_path(&located.mount, &located.relative),
                now
            ],
        )? as u64;
        folder_row(connection, &mut Default::default(), &located)?;
        placed.push(PlacedRoot {
            path: text.to_owned(),
            located,
            pinned: root.volume.is_some(),
        });
    }
    Ok((placed, added))
}

/// `path` on `volume`, which must contain it by its mount path.
fn located_on(
    connection: &Connection,
    volume: VolumeId,
    path: &str,
) -> Result<Located, CatalogError> {
    let found = query_volume(connection, volume)?.ok_or(CatalogError::UnknownVolume(volume))?;
    let mount = utf8(&found.mount_path)?.to_owned();
    let relative =
        relative_to(&mount, path).ok_or(CatalogError::InvalidValue("root outside its volume"))?;
    Ok(Located {
        volume,
        mount,
        relative,
    })
}

/// Where a new photo at `parent` goes when it is under a root whose volume
/// the dry run chose; `None` lets the path decide.
pub(crate) fn pinned_location(roots: &[PlacedRoot], parent: &str) -> Option<Located> {
    roots
        .iter()
        .filter(|root| root.pinned)
        .filter_map(|root| {
            let below = relative_to(&root.path, parent)?;
            let relative = match (root.located.relative.as_str(), below.as_str()) {
                ("", below) => below.to_owned(),
                (relative, "") => relative.to_owned(),
                (relative, below) => format!("{relative}/{below}"),
            };
            Some((
                root.path.len(),
                Located {
                    volume: root.located.volume,
                    mount: root.located.mount.clone(),
                    relative,
                },
            ))
        })
        .max_by_key(|(length, _)| *length)
        .map(|(_, located)| located)
}

/// A photo imported from Lightroom with no thumbnail of its own, on a
/// volume that is not connected: one to take from Lightroom's previews.
///
/// An archive can list 100,000 of these, so they are kept small: the
/// photos of one Lightroom catalog share its path (#520).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LightroomThumbnailWork {
    pub photo: PhotoId,
    /// The `.lrcat` of its latest link.
    pub catalog_path: Arc<Path>,
    /// `Adobe_images.id_local` in that catalog.
    pub image_id: i64,
    /// Whether its volume is a network or external one (whose thumbnails
    /// the durable store keeps).
    pub offline_capable: bool,
}

impl Library {
    /// Every photo that wants a thumbnail from Lightroom's previews: linked
    /// to a Lightroom image, never indexed, without a thumbnail, and on a
    /// volume that is not online (the indexer serves the others). By
    /// folder and file name.
    pub fn lightroom_thumbnail_work(&self) -> Result<Vec<LightroomThumbnailWork>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT p.id, l.catalog_path, l.image_id, v.kind
             FROM photos p
             JOIN folders f ON f.id = p.folder_id
             JOIN volumes v ON v.id = f.volume_id
             JOIN lightroom_links l ON l.photo_id = p.id
             WHERE p.index_state = 'pending' AND v.state != 'online'
               AND NOT EXISTS (
                   SELECT 1 FROM preview_cache c
                   WHERE c.version_id = p.current_version AND c.kind = 'thumbnail'
               )
               AND l.import_id = (
                   SELECT MAX(m.import_id) FROM lightroom_links m WHERE m.photo_id = p.id
               )
             ORDER BY f.path, p.file_name",
        )?;
        let mut rows = statement.query([])?;
        let mut work = Vec::new();
        // Few catalogs, so a list is enough to find each one's shared path.
        let mut catalogs: Vec<Arc<Path>> = Vec::new();
        while let Some(row) = rows.next()? {
            let path = row.get::<_, String>(1)?;
            let catalog_path = match catalogs.iter().find(|known| known.as_os_str() == &*path) {
                Some(known) => Arc::clone(known),
                None => {
                    let shared: Arc<Path> = Arc::from(Path::new(&path));
                    catalogs.push(Arc::clone(&shared));
                    shared
                }
            };
            work.push(LightroomThumbnailWork {
                photo: PhotoId::from_catalog(row.get::<_, String>(0)?),
                catalog_path,
                image_id: row.get(2)?,
                offline_capable: VolumeKind::from_sql(&row.get::<_, String>(3)?)?.offline_capable(),
            });
        }
        work.shrink_to_fit();
        Ok(work)
    }

    /// Records thumbnails taken from Lightroom's previews, in one
    /// transaction. A photo that has a thumbnail by now (the indexer got
    /// there first) keeps it. Returns the photos recorded.
    pub fn set_lightroom_thumbnails(
        &mut self,
        entries: &[(PhotoId, CacheEntry)],
    ) -> Result<Vec<PhotoId>, CatalogError> {
        if entries.iter().any(|(_, entry)| {
            entry.kind != PreviewKind::Thumbnail || entry.origin != PreviewOrigin::Lightroom
        }) {
            return Err(CatalogError::InvalidValue("lightroom thumbnail entry"));
        }
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        let mut recorded = Vec::with_capacity(entries.len());
        for (photo, entry) in entries {
            let has_one = transaction
                .prepare_cached(
                    "SELECT EXISTS (
                         SELECT 1 FROM preview_cache c JOIN photos p ON p.current_version = c.version_id
                         WHERE p.id = ?1 AND c.kind = 'thumbnail'
                     ) OR NOT EXISTS (SELECT 1 FROM photos WHERE id = ?1)",
                )?
                .query_row([photo.as_str()], |row| row.get::<_, bool>(0))?;
            if !has_one {
                upsert_cache_entry(&transaction, photo, entry, now)?;
                recorded.push(photo.clone());
            }
        }
        transaction.commit()?;
        Ok(recorded)
    }
}

/// `path`'s parent folder as text, for [`pinned_location`].
pub(crate) fn parent_of(path: &Path) -> &str {
    path.parent().and_then(Path::to_str).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(path: &str, relative: &str, pinned: bool) -> PlacedRoot {
        PlacedRoot {
            path: path.to_owned(),
            located: Located {
                volume: VolumeId::from_catalog(7),
                mount: "/Volumes/photo".to_owned(),
                relative: relative.to_owned(),
            },
            pinned,
        }
    }

    #[test]
    fn photos_under_a_pinned_root_go_to_its_volume() {
        let roots = [
            placed("/Volumes/photo/2019", "2019", true),
            placed("/Volumes/other", "", false),
        ];
        let located = pinned_location(&roots, "/Volumes/photo/2019/05").expect("pinned");
        assert_eq!(located.volume, VolumeId::from_catalog(7));
        assert_eq!(located.relative, "2019/05");
        assert_eq!(
            pinned_location(&roots, "/Volumes/photo/2019")
                .expect("pinned")
                .relative,
            "2019"
        );
        assert!(pinned_location(&roots, "/Volumes/photo/2019-old").is_none());
        assert!(pinned_location(&roots, "/Volumes/other/a").is_none());
    }
}
