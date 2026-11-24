//! The catalog side of a Lightroom catalog import (#185): the photos it
//! writes, the per-photo link to the Lightroom image, and the import log.
//!
//! What a Lightroom catalog says and how it maps onto this catalog is the
//! `lightroom-import` crate's business; this module only stores the result.
//! [`Library::import_lightroom`] writes one import in one transaction: it
//! creates rows for matched originals the catalog has not seen yet (pending,
//! so the next scan of their folder indexes them and keeps their ids), asks
//! the caller for each photo's new culling and descriptive edits given its
//! current state, records the link and logs the import. It returns every
//! photo's before and after state, so the desktop app can undo the import
//! as one Library step with [`Library::restore_lightroom_import`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use photo_metadata::{Descriptive, DescriptiveEdits};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::library::{upsert_cache_entry, utf8};
use crate::schema::{file_name_text, format_of, parent_text};
use crate::volumes::{Located, VolumeId, folder_row, locate_or_create, photo_at};
use crate::{
    CacheEntry, CatalogError, ColorLabel, Culling, Flag, Library, PhotoId, PreviewKind,
    PreviewOrigin, unix_time_ms,
};

/// One recorded import.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ImportId(i64);

impl ImportId {
    pub const fn value(self) -> i64 {
        self.0
    }
}

/// What the import log records about one import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LightroomImport {
    /// The `.lrcat` that was read.
    pub catalog_path: PathBuf,
    /// The Lightroom catalog's own identity, when it records one.
    pub catalog_id: Option<String>,
    /// The conflict policy's id (`fill-empty`, `keep-ours`, `take-lightroom`).
    pub policy: String,
    /// The dry-run report the user confirmed, as JSON.
    pub summary_json: String,
}

/// A logged import, as [`Library::lightroom_imports`] lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LightroomImportRecord {
    pub id: ImportId,
    pub import: LightroomImport,
    pub imported_unix_ms: i64,
    /// Set while the import is undone.
    pub undone_unix_ms: Option<i64>,
    /// How many photos it linked.
    pub linked: u64,
}

/// What a photo's link says about its Lightroom image. Phase 2's reference
/// previews are found with the catalog path and the image ids.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LightroomImage {
    /// `Adobe_images.id_local`.
    pub image_id: i64,
    /// `Adobe_images.id_global`.
    pub image_uuid: String,
    /// The original's path as the Lightroom catalog recorded it (before any
    /// root folder was remapped).
    pub lightroom_path: String,
    /// The photo's keywords with their hierarchy, `Parent|Child`.
    pub keyword_paths: Vec<String>,
    /// The collections the photo is in, `Set/Collection`.
    pub collections: Vec<String>,
}

/// A photo's link to a Lightroom image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LightroomLink {
    pub catalog_path: PathBuf,
    pub import: ImportId,
    pub image: LightroomImage,
}

/// One matched original to import into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LightroomPhoto {
    /// The original on disk: absolute, canonical, UTF-8. A path the catalog
    /// does not know yet gets a new pending photo.
    pub path: PathBuf,
    pub image: LightroomImage,
}

/// The values an import may change: culling and the catalog's descriptive
/// edits, together with the file's own descriptive metadata they apply to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhotoState {
    pub culling: Culling,
    /// What the original says (sidecar over embedded); not changed.
    pub file: Descriptive,
    pub edits: DescriptiveEdits,
}

/// A photo's culling and descriptive edits, as written and restored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportState {
    pub culling: Culling,
    pub edits: DescriptiveEdits,
}

/// One photo an import changed.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportChange {
    pub id: PhotoId,
    pub before: ImportState,
    pub after: ImportState,
}

/// What [`Library::import_lightroom`] did.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportOutcome {
    pub import: ImportId,
    /// Photos created for originals the catalog had not seen.
    pub created: Vec<PhotoId>,
    /// Every photo linked, in the order given.
    pub linked: Vec<PhotoId>,
    /// The photos whose values changed.
    pub changes: Vec<ImportChange>,
}

impl Library {
    /// The current state of the photo at each path (canonical, as scans
    /// record them), or `None` for a path the catalog does not know. Reads
    /// only the catalog.
    pub fn photo_states(
        &self,
        paths: &[PathBuf],
    ) -> Result<Vec<Option<(PhotoId, PhotoState)>>, CatalogError> {
        paths
            .iter()
            .map(|path| current_state(&self.connection, path))
            .collect::<Result<Vec<_>, _>>()
    }

    /// Writes one Lightroom import in one transaction. For each photo,
    /// `decide(index, current)` returns its new culling and descriptive
    /// edits (photos the catalog does not know yet are created first, with a
    /// never-reviewed, unedited state). Edits that restate the file's own
    /// value are dropped. Every photo is linked to its Lightroom image, and
    /// the import is logged. The originals are never touched.
    pub fn import_lightroom(
        &mut self,
        import: &LightroomImport,
        photos: &[LightroomPhoto],
        mut decide: impl FnMut(usize, &PhotoState) -> ImportState,
    ) -> Result<ImportOutcome, CatalogError> {
        let catalog_path = utf8(&import.catalog_path)?.to_owned();
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        transaction.execute(
            "INSERT INTO lightroom_imports (
                 catalog_path, catalog_id, policy, summary_json, imported_unix_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                catalog_path,
                import.catalog_id,
                import.policy,
                import.summary_json,
                now
            ],
        )?;
        let import_id = ImportId(transaction.last_insert_rowid());
        let mut folders = HashMap::new();
        let mut outcome = ImportOutcome {
            import: import_id,
            created: Vec::new(),
            linked: Vec::with_capacity(photos.len()),
            changes: Vec::new(),
        };
        for (index, photo) in photos.iter().enumerate() {
            let (id, current) = match current_state(&transaction, &photo.path)? {
                Some(found) => found,
                None => {
                    let id = create_photo(&transaction, &mut folders, &photo.path, now)?;
                    outcome.created.push(id.clone());
                    (id, PhotoState::default())
                }
            };
            let mut after = decide(index, &current);
            after.edits = after.edits.normalized(&current.file);
            if after.culling.rating > 5 {
                return Err(CatalogError::InvalidValue("rating"));
            }
            let before = ImportState {
                culling: current.culling,
                edits: current.edits,
            };
            if after != before {
                write_state(&transaction, &id, &after, now)?;
                outcome.changes.push(ImportChange {
                    id: id.clone(),
                    before,
                    after,
                });
            }
            link(&transaction, &id, &catalog_path, import_id, &photo.image)?;
            outcome.linked.push(id);
        }
        transaction.commit()?;
        Ok(outcome)
    }

    /// Writes back each photo's complete culling and descriptive edits in
    /// one transaction, and records whether `import` is undone: the Library's
    /// undo (`undone`, with the before states) and redo (the after states)
    /// of an import. Links are kept either way; they say which Lightroom
    /// image a photo is, not what it shows.
    pub fn restore_lightroom_import(
        &mut self,
        import: ImportId,
        undone: bool,
        states: &[(PhotoId, ImportState)],
    ) -> Result<(), CatalogError> {
        if states.iter().any(|(_, state)| state.culling.rating > 5) {
            return Err(CatalogError::InvalidValue("rating"));
        }
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        for (id, state) in states {
            let known: Option<i64> = transaction
                .query_row("SELECT 1 FROM photos WHERE id = ?1", [id.as_str()], |row| {
                    row.get(0)
                })
                .optional()?;
            if known.is_none() {
                return Err(CatalogError::UnknownPhoto(id.clone()));
            }
            write_state(&transaction, id, state, now)?;
        }
        let changed = transaction.execute(
            "UPDATE lightroom_imports SET undone_unix_ms = ?2 WHERE id = ?1",
            params![import.0, undone.then_some(now)],
        )?;
        if changed != 1 {
            return Err(CatalogError::InvalidValue("lightroom import"));
        }
        transaction.commit()?;
        Ok(())
    }

    /// The Lightroom images `photo` was matched with, one per catalog.
    pub fn lightroom_links(&self, photo: &PhotoId) -> Result<Vec<LightroomLink>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT catalog_path, import_id, image_id, image_uuid, lightroom_path,
                    keyword_paths_json, collections_json
             FROM lightroom_links WHERE photo_id = ?1 ORDER BY catalog_path",
        )?;
        let rows = statement.query_map([photo.as_str()], |row| {
            Ok(LightroomLink {
                catalog_path: PathBuf::from(row.get::<_, String>(0)?),
                import: ImportId(row.get(1)?),
                image: LightroomImage {
                    image_id: row.get(2)?,
                    image_uuid: row.get(3)?,
                    lightroom_path: row.get(4)?,
                    keyword_paths: decode_list(&row.get::<_, String>(5)?),
                    collections: decode_list(&row.get::<_, String>(6)?),
                },
            })
        })?;
        rows.collect::<Result<_, _>>().map_err(Into::into)
    }

    /// The photo's Lightroom reference (#185, phase 2): the preview
    /// extracted from Lightroom's cache into this app's, when there is one.
    /// The entry says what the cached file holds; the file may be gone.
    pub fn reference(&self, photo: &PhotoId) -> Result<Option<CacheEntry>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT cache_key, pipeline_version, origin, width, height, byte_size,
                    source_fingerprint, edit_revision
             FROM preview_cache WHERE photo_id = ?1 AND kind = 'reference'",
        )?;
        let row = statement
            .query_row([photo.as_str()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u32>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, u32>(3)?,
                    row.get::<_, u32>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, Option<String>>(7)?,
                ))
            })
            .optional()?;
        row.map(
            |(cache_key, pipeline_version, origin, width, height, size, source, revision)| {
                Ok(CacheEntry {
                    kind: PreviewKind::Reference,
                    storage: crate::Storage::Cache,
                    cache_key,
                    pipeline_version,
                    origin: PreviewOrigin::from_sql(&origin)?,
                    width,
                    height,
                    byte_size: size.max(0) as u64,
                    source_fingerprint: source,
                    edit_revision: revision,
                })
            },
        )
        .transpose()
    }

    /// Records `entry` as the photo's Lightroom reference, replacing any
    /// earlier one.
    pub fn set_reference(
        &mut self,
        photo: &PhotoId,
        entry: &CacheEntry,
    ) -> Result<(), CatalogError> {
        if entry.kind != PreviewKind::Reference || entry.origin != PreviewOrigin::Lightroom {
            return Err(CatalogError::InvalidValue("reference entry"));
        }
        let transaction = self.connection.transaction()?;
        upsert_cache_entry(&transaction, photo, entry, unix_time_ms())?;
        transaction.commit()?;
        Ok(())
    }

    /// Every logged import, newest first.
    pub fn lightroom_imports(&self) -> Result<Vec<LightroomImportRecord>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT i.id, i.catalog_path, i.catalog_id, i.policy, i.summary_json,
                    i.imported_unix_ms, i.undone_unix_ms,
                    (SELECT COUNT(*) FROM lightroom_links l WHERE l.import_id = i.id)
             FROM lightroom_imports i ORDER BY i.id DESC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(LightroomImportRecord {
                id: ImportId(row.get(0)?),
                import: LightroomImport {
                    catalog_path: PathBuf::from(row.get::<_, String>(1)?),
                    catalog_id: row.get(2)?,
                    policy: row.get(3)?,
                    summary_json: row.get(4)?,
                },
                imported_unix_ms: row.get(5)?,
                undone_unix_ms: row.get(6)?,
                linked: row.get::<_, i64>(7)?.max(0) as u64,
            })
        })?;
        rows.collect::<Result<_, _>>().map_err(Into::into)
    }
}

/// The importable state of a photo row.
pub(crate) fn state_of(photo: &crate::LibraryPhoto) -> PhotoState {
    let (file, mut edits) = photo
        .descriptive
        .as_deref()
        .map(|record| (record.file().clone(), record.edits().clone()))
        .unwrap_or_default();
    // The tree's keywords (#228) read as an edit while they are the
    // catalog's, so the import compares and restores them as before.
    edits.keywords = (photo.keywords.origin == crate::KeywordsOrigin::Catalog).then(|| {
        photo
            .effective_descriptive()
            .map(|descriptive| descriptive.keywords.clone())
            .unwrap_or_default()
    });
    PhotoState {
        culling: photo.culling,
        file,
        edits,
    }
}

fn current_state(
    connection: &Connection,
    path: &Path,
) -> Result<Option<(PhotoId, PhotoState)>, CatalogError> {
    let Some(id) = photo_at(connection, path)? else {
        return Ok(None);
    };
    let id = PhotoId::from_catalog(id);
    let photo =
        crate::library::query_photo(connection, &id)?.ok_or(CatalogError::UnknownPhoto(id))?;
    let state = state_of(&photo);
    Ok(Some((photo.id, state)))
}

/// A pending, present photo with no file identity yet: the next scan of
/// its folder records the identity (keeping this id) and indexes it. A
/// `/Volumes/<name>` the catalog has no volume for gets one, offline until
/// the volume monitor sees it mounted.
fn create_photo(
    transaction: &Transaction<'_>,
    folders: &mut HashMap<(VolumeId, String), i64>,
    path: &Path,
    now: i64,
) -> Result<PhotoId, CatalogError> {
    let text = utf8(path)?;
    let located: Located = locate_or_create(transaction, parent_text(path), false)?;
    let folder = folder_row(transaction, folders, &located)?;
    let id = uuid::Uuid::new_v4().to_string();
    transaction.execute(
        "INSERT INTO photos (
             id, source_path, folder_id, file_name, format, availability, index_state,
             created_unix_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, 'online', 'pending', ?6)",
        params![id, text, folder, file_name_text(path), format_of(path), now],
    )?;
    Ok(PhotoId::from_catalog(id))
}

fn write_state(
    transaction: &Transaction<'_>,
    id: &PhotoId,
    state: &ImportState,
    now: i64,
) -> Result<(), CatalogError> {
    let culling = &state.culling;
    transaction.execute(
        "UPDATE photos SET flag = ?2, rating = ?3, color_label = ?4,
             culled_unix_ms = CASE WHEN ?5 THEN COALESCE(culled_unix_ms, ?6) END
         WHERE id = ?1",
        params![
            id.as_str(),
            Flag::as_sql(culling.flag),
            i64::from(culling.rating),
            ColorLabel::as_sql(culling.color_label),
            culling.reviewed,
            now,
        ],
    )?;
    crate::keywords::write_keyword_names(transaction, id, state.edits.keywords.as_deref())?;
    let mut edits = state.edits.clone();
    edits.keywords = None;
    if edits.is_empty() {
        transaction.execute(
            "DELETE FROM photo_descriptive_edits WHERE photo_id = ?1",
            [id.as_str()],
        )?;
    } else {
        transaction.execute(
            "INSERT INTO photo_descriptive_edits (photo_id, edits_json, updated_unix_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(photo_id) DO UPDATE SET
                 edits_json = excluded.edits_json,
                 updated_unix_ms = excluded.updated_unix_ms",
            params![id.as_str(), edits.encode(), now],
        )?;
    }
    Ok(())
}

fn link(
    transaction: &Transaction<'_>,
    id: &PhotoId,
    catalog_path: &str,
    import: ImportId,
    image: &LightroomImage,
) -> Result<(), CatalogError> {
    transaction.execute(
        "INSERT INTO lightroom_links (
             photo_id, catalog_path, import_id, image_id, image_uuid, lightroom_path,
             keyword_paths_json, collections_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(photo_id, catalog_path) DO UPDATE SET
             import_id = excluded.import_id,
             image_id = excluded.image_id,
             image_uuid = excluded.image_uuid,
             lightroom_path = excluded.lightroom_path,
             keyword_paths_json = excluded.keyword_paths_json,
             collections_json = excluded.collections_json",
        params![
            id.as_str(),
            catalog_path,
            import.0,
            image.image_id,
            image.image_uuid,
            image.lightroom_path,
            encode_list(&image.keyword_paths),
            encode_list(&image.collections),
        ],
    )?;
    Ok(())
}

fn encode_list(values: &[String]) -> String {
    serde_json::to_string(values).unwrap_or_else(|_| "[]".to_owned())
}

fn decode_list(json: &str) -> Vec<String> {
    serde_json::from_str(json).unwrap_or_default()
}
