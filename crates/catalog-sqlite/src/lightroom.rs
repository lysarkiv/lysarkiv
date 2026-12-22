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
//!
//! An import may also bring a photo's develop settings (#319): they are
//! written as one step of the photo's develop history in the same
//! transaction, with the report of what was carried, and undone with the
//! import.

mod copies;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use develop_settings::{Adjustments, DEFAULT_HISTORY_CAPACITY};
use photo_metadata::{Descriptive, DescriptiveEdits};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

pub(crate) use copies::CopyChanges;
pub use copies::{LightroomCopy, lightroom_copy_name_matches};
use copies::{import_copies, master_version, redo_copies, undo_copies};

use crate::edits::{GroupMember, load_document, member_document, save_document};
use crate::library::{upsert_cache_entry, utf8};
use crate::lightroom_roots::{ImportRoot, PlacedRoot, parent_of, pinned_location, place_roots};
use crate::lightroom_tree::{
    AssignedKeyword, KeywordRef, LightroomTree, TreeChange, TreeCounts, TreeUndone,
    add_master_memberships, add_memberships, assigned_keywords, delete_flat_copies, items_of,
    place_tree, redo_tree, rewrite_link, set_photo_keywords, undo_tree,
};
use crate::schema::{file_name_text, format_of, parent_text};
use crate::sidecars::mark_edited;
use crate::versions::{CURRENT, current_version};
use crate::volumes::{Located, VolumeId, folder_row, locate_or_create, photo_at};
use crate::{
    CacheEntry, CatalogError, ColorLabel, Culling, Flag, Library, PhotoId, PreviewKind,
    PreviewOrigin, VersionId, unix_time_ms,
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
    /// Lightroom's root folders to record as catalogued folders (#227
    /// step 5). Not logged: [`Library::lightroom_imports`] reads none back.
    pub roots: Vec<ImportRoot>,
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

/// A keyword or collection path as a link stores it: Lightroom's names
/// from the top, and the item's `id_local` when known.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct LinkedPath {
    pub path: Vec<String>,
    pub id: Option<i64>,
}

impl LinkedPath {
    pub fn new(path: Vec<String>, id: Option<i64>) -> Self {
        Self { path, id }
    }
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
    /// The photo's keywords with their hierarchy.
    pub keywords: Vec<LinkedPath>,
    /// The collections the photo is in, with their sets.
    pub collections: Vec<LinkedPath>,
    /// Stored before #228 step 4, as joined strings (`Parent|Child`,
    /// `Set/Collection`), read back split at every `|` and `/`; the
    /// backfill applies such links and rewrites them in the exact form.
    pub legacy: bool,
}

/// A photo's link to a Lightroom image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LightroomLink {
    pub catalog_path: PathBuf,
    pub import: ImportId,
    pub image: LightroomImage,
}

/// One matched original to import into.
#[derive(Clone, Debug, PartialEq)]
pub struct LightroomPhoto {
    /// The original on disk: absolute, canonical, UTF-8. A path the catalog
    /// does not know yet gets a new pending photo.
    pub path: PathBuf,
    pub image: LightroomImage,
    /// The collections of the import's [`LightroomTree`] it joins.
    pub collections: Vec<usize>,
    /// Matched through this master, never through the copy's own path.
    pub copies: Vec<LightroomCopy>,
}

/// The values an import may change: culling and the catalog's descriptive
/// edits, together with the file's own descriptive metadata they apply to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhotoState {
    pub culling: Culling,
    /// What the original says (sidecar over embedded); not changed.
    pub file: Descriptive,
    /// The descriptive edits, keywords aside (they are in the tree).
    pub edits: DescriptiveEdits,
    /// The keywords assigned in the tree, with their paths.
    pub keywords: Vec<AssignedKeyword>,
    /// Whether it has been edited in Develop here: its committed develop
    /// settings are not the neutral ones.
    pub developed: bool,
    /// The original's EXIF orientation (1..=8) as indexed here; `None`
    /// before it is indexed or for a new photo.
    pub orientation: Option<u8>,
}

/// A photo's culling and descriptive edits, as written and restored.
/// Keywords are not among the edits: they change in the tree, recorded in
/// the import's [`TreeChange`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportState {
    pub culling: Culling,
    pub edits: DescriptiveEdits,
}

/// What the import does to one photo: its culling and edits, and the
/// keywords it is to have (`None` leaves them as they are).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportDecision {
    pub state: ImportState,
    pub keywords: Option<Vec<KeywordRef>>,
    /// The develop settings to write, if any.
    pub develop: Option<DevelopImport>,
}

/// A photo's develop settings from Lightroom (#319): the adjustments that
/// replace its own, as one step of its develop history, and the report of
/// what was carried, stored with the import.
#[derive(Clone, Debug, PartialEq)]
pub struct DevelopImport {
    pub adjustments: Adjustments,
    pub report_json: String,
}

/// The label of the develop history step an import writes.
pub const DEVELOP_IMPORT_LABEL: &str = "Import from Lightroom";

/// A photo's develop report from its latest Lightroom import not undone.
#[derive(Clone, Debug, PartialEq)]
pub struct DevelopReport {
    pub import: ImportId,
    pub catalog_path: PathBuf,
    pub imported_unix_ms: i64,
    pub report_json: String,
    /// The mean ΔE of this app's render against Lightroom's reference
    /// preview, once measured.
    pub delta_e: Option<f64>,
}

/// An import's develop settings and their measured ΔE.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DevelopDeltaE {
    pub photos: u64,
    pub measured: u64,
    /// The mean over the measured photos.
    pub mean: Option<f64>,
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
    /// The photos whose culling or edits changed.
    pub changes: Vec<ImportChange>,
    /// Keywords and collections placed, assigned and joined.
    pub tree: TreeChange,
    /// How many of the import's roots became catalogued folders (the others
    /// already were).
    pub roots_added: u64,
    /// The develop history step written for each photo whose develop
    /// settings were imported: one undo step with the import.
    pub develop: Vec<GroupMember>,
}

impl ImportOutcome {
    /// Every photo it changed: values, keywords, collections or develop.
    pub fn changed_photos(&self) -> Vec<PhotoId> {
        let mut photos = self.tree.photos();
        photos.extend(self.changes.iter().map(|change| change.id.clone()));
        photos.extend(self.develop.iter().map(|member| member.photo.clone()));
        photos.sort();
        photos.dedup();
        photos
    }
}

/// One Lightroom catalog's part of a backfill: the tree its links name, and
/// the linked photos.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackfillCatalog {
    pub catalog_path: PathBuf,
    pub tree: LightroomTree,
    pub photos: Vec<BackfillPhoto>,
}

/// A linked photo to backfill: the collections of the tree it joins, and
/// its link's paths in the exact form to store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackfillPhoto {
    pub photo: PhotoId,
    pub collections: Vec<usize>,
    pub keywords_stored: Vec<LinkedPath>,
    pub collections_stored: Vec<LinkedPath>,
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

    /// Writes one Lightroom import in one transaction. First `tree` is
    /// placed: its keywords, sets and collections found or created (see
    /// [`crate::lightroom_tree`]). Then for each photo `decide(index,
    /// current)` returns its new culling, descriptive edits and keywords
    /// (photos the catalog does not know yet are created first, with a
    /// never-reviewed, unedited state); edits that restate the file's own
    /// value are dropped. A decision's develop settings replace the
    /// photo's as one step of its develop history, with their report. Each
    /// photo joins its collections, is linked to its Lightroom image, and
    /// the import is logged. The originals are never touched.
    pub fn import_lightroom(
        &mut self,
        import: &LightroomImport,
        tree: &LightroomTree,
        photos: &[LightroomPhoto],
        decide: impl FnMut(usize, &PhotoState) -> ImportDecision,
    ) -> Result<ImportOutcome, CatalogError> {
        self.import_lightroom_observed(import, tree, photos, decide, |_| Ok(()))
    }

    /// Like [`Self::import_lightroom`], with cancellable checkpoints before
    /// writes, between photos and immediately before commit. `progress`
    /// receives the number of photos written; any error rolls back the
    /// whole import, including versions and sidecar pending markers.
    pub fn import_lightroom_observed(
        &mut self,
        import: &LightroomImport,
        tree: &LightroomTree,
        photos: &[LightroomPhoto],
        mut decide: impl FnMut(usize, &PhotoState) -> ImportDecision,
        mut progress: impl FnMut(usize) -> Result<(), CatalogError>,
    ) -> Result<ImportOutcome, CatalogError> {
        progress(0)?;
        let catalog_path = utf8(&import.catalog_path)?.to_owned();
        // Holds the write lock until it commits or rolls back: the app's UI
        // is told at once rather than waiting (#364).
        let _long = crate::LongWrite::start(&self.connection);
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
            tree: TreeChange::default(),
            roots_added: 0,
            develop: Vec::new(),
        };
        let (roots, roots_added) = place_roots(&transaction, &import.roots)?;
        outcome.roots_added = roots_added;
        progress(0)?;
        let placed = place_tree(&transaction, &catalog_path, tree, &mut outcome.tree)?;
        for (index, photo) in photos.iter().enumerate() {
            progress(index)?;
            let (id, current) = match current_state(&transaction, &photo.path)? {
                Some(found) => found,
                None => {
                    let id = create_photo(&transaction, &mut folders, &roots, &photo.path, now)?;
                    outcome.created.push(id.clone());
                    (id, PhotoState::default())
                }
            };
            let decision = decide(index, &current);
            let mut after = decision.state;
            after.edits.keywords = None;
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
            if let Some(keywords) = &decision.keywords {
                set_photo_keywords(&transaction, &id, keywords, &placed, &mut outcome.tree)?;
            }
            if let Some(version) = master_version(&transaction, &id)? {
                if let Some(develop) = &decision.develop
                    && let Some(member) =
                        import_develop(&transaction, &id, &version, import_id, develop, now)?
                {
                    outcome.develop.push(member);
                }
                add_master_memberships(
                    &transaction,
                    &id,
                    &version,
                    &photo.collections,
                    &placed,
                    &mut outcome.tree,
                )?;
            }
            if !photo.copies.is_empty() {
                import_copies(
                    &transaction,
                    import,
                    &id,
                    &photo.copies,
                    &placed,
                    &mut outcome,
                    now,
                )?;
            }
            link(&transaction, &id, &catalog_path, import_id, &photo.image)?;
            outcome.linked.push(id);
            progress(index + 1)?;
        }
        progress(photos.len())?;
        delete_flat_copies(&transaction, &placed, &mut outcome.tree)?;
        // The photos the Library saves sidecars for after the import.
        let keyword_photos = outcome.tree.keyword_photos();
        mark_edited(
            &transaction,
            outcome
                .changes
                .iter()
                .map(|change| &change.id)
                .chain(&keyword_photos),
        )?;
        progress(photos.len())?;
        transaction.commit()?;
        Ok(outcome)
    }

    /// Writes back each photo's complete culling and descriptive edits in
    /// one transaction, takes back or does again the import's keywords and
    /// collections (`tree`), and records whether `import` is undone: the
    /// Library's undo (`undone`, with the before states) and redo (the after
    /// states) of an import. Undo keeps the sets, collections and keywords
    /// it created that have been used since, and says how many. The develop
    /// steps it wrote (`develop`) are undone or redone too, where they are
    /// still the photo's latest step (a photo edited since keeps its later
    /// edits); its develop reports show while it is not undone. Links are
    /// kept either way; they say which Lightroom image a photo is, not what
    /// it shows.
    pub fn restore_lightroom_import(
        &mut self,
        import: ImportId,
        undone: bool,
        states: &[(PhotoId, ImportState)],
        tree: &TreeChange,
        develop: &[GroupMember],
    ) -> Result<TreeUndone, CatalogError> {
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
        if !undone {
            redo_copies(&transaction, import, &tree.copies, now)?;
        }
        for member in develop {
            let Some(mut document) =
                member_document(&transaction, member, DEFAULT_HISTORY_CAPACITY)?
            else {
                continue;
            };
            let stepped = if undone {
                document.undo_step(member.seq)
            } else {
                document.redo_step(member.seq)
            };
            if stepped {
                save_document(&transaction, &member.version, &document, now)?;
            }
        }
        let kept = if undone {
            let kept = undo_tree(&transaction, tree)?;
            undo_copies(&transaction, &tree.copies)?;
            kept
        } else {
            redo_tree(&transaction, tree)?;
            TreeUndone::default()
        };
        let changed = transaction.execute(
            "UPDATE lightroom_imports SET undone_unix_ms = ?2 WHERE id = ?1",
            params![import.0, undone.then_some(now)],
        )?;
        if changed != 1 {
            return Err(CatalogError::InvalidValue("lightroom import"));
        }
        let keyword_photos = tree.keyword_photos();
        mark_edited(
            &transaction,
            states.iter().map(|(id, _)| id).chain(&keyword_photos),
        )?;
        transaction.commit()?;
        Ok(kept)
    }

    /// Every link still in the joined form of the first imports (see
    /// [`LightroomImage::legacy`]), of imports not undone, by photo.
    pub fn legacy_lightroom_links(&self) -> Result<Vec<(PhotoId, LightroomLink)>, CatalogError> {
        self.legacy_lightroom_links_checked(|| Ok(()))
    }

    /// Reads the links with a cancellation checkpoint for every row.
    pub fn legacy_lightroom_links_checked(
        &self,
        mut check: impl FnMut() -> Result<(), CatalogError>,
    ) -> Result<Vec<(PhotoId, LightroomLink)>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT l.photo_id, l.catalog_path, l.import_id, l.image_id, l.image_uuid,
                    l.lightroom_path, l.keyword_paths_json, l.collections_json
             FROM lightroom_links l JOIN lightroom_imports i ON i.id = l.import_id
             WHERE i.undone_unix_ms IS NULL
             ORDER BY l.catalog_path, l.photo_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                PhotoId::from_catalog(row.get::<_, String>(0)?),
                link_of(row, 1)?,
            ))
        })?;
        let mut links = Vec::new();
        for row in rows {
            check()?;
            let (photo, link) = row?;
            if link.image.legacy {
                links.push((photo, link));
            }
        }
        Ok(links)
    }

    /// The `lightroom_items` placed from `catalog_path`: `(kind, key)` to
    /// the keyword or collection id here.
    pub fn lightroom_items(
        &self,
        catalog_path: &Path,
    ) -> Result<HashMap<(String, String), i64>, CatalogError> {
        items_of(&self.connection, utf8(catalog_path)?)
    }

    /// What importing `tree` would do, without changing anything: placed as
    /// [`Self::import_lightroom`] places it, in a transaction that is rolled
    /// back. Each photo joins its collections (indices into
    /// `tree.collections`); a photo the catalog does not know yet (`None`)
    /// counts one new membership per collection.
    pub fn preview_lightroom_tree(
        &self,
        catalog_path: &Path,
        tree: &LightroomTree,
        photos: &[(Option<PhotoId>, Vec<usize>)],
    ) -> Result<TreeCounts, CatalogError> {
        self.preview_lightroom_tree_checked(catalog_path, tree, photos, || Ok(()))
    }

    /// The dry run with a cancellation checkpoint per photo. An error
    /// drops the transaction without committing any of its changes.
    pub fn preview_lightroom_tree_checked(
        &self,
        catalog_path: &Path,
        tree: &LightroomTree,
        photos: &[(Option<PhotoId>, Vec<usize>)],
        mut check: impl FnMut() -> Result<(), CatalogError>,
    ) -> Result<TreeCounts, CatalogError> {
        check()?;
        let catalog_path = utf8(catalog_path)?;
        // Dropped without commit: rolled back.
        let transaction = self.connection.unchecked_transaction()?;
        let mut change = TreeChange::default();
        let placed = place_tree(&transaction, catalog_path, tree, &mut change)?;
        let mut counts = change.counts();
        for (photo, collections) in photos {
            check()?;
            match photo {
                Some(photo) => {
                    add_memberships(&transaction, photo, collections, &placed, &mut change)?
                }
                None => {
                    let mut ids: Vec<i64> = collections
                        .iter()
                        .filter_map(|index| placed.collections.get(*index).copied())
                        .collect();
                    ids.sort_unstable();
                    ids.dedup();
                    counts.memberships_added += ids.len() as u64;
                }
            }
        }
        counts.memberships_added += change.counts().memberships_added;
        Ok(counts)
    }

    /// Counts copies by exact version and masters by photo, ignoring copy
    /// memberships when checking whether a master is already represented.
    pub fn preview_lightroom_versions(
        &self,
        catalog_path: &Path,
        tree: &LightroomTree,
        versions: &[(Option<VersionId>, Vec<usize>)],
        mut check: impl FnMut() -> Result<(), CatalogError>,
    ) -> Result<TreeCounts, CatalogError> {
        check()?;
        let transaction = self.connection.unchecked_transaction()?;
        let mut change = TreeChange::default();
        let placed = place_tree(&transaction, utf8(catalog_path)?, tree, &mut change)?;
        let mut counts = change.counts();
        let mut exists = transaction.prepare_cached(
            "SELECT 1 FROM collection_photos m
             JOIN versions v ON v.id = m.version_id
             JOIN versions target ON target.id = ?1
             WHERE m.collection_id = ?2
               AND (v.id = target.id OR (
                   target.id NOT GLOB 'lightroom-copy:*'
                   AND v.id NOT GLOB 'lightroom-copy:*'
                   AND v.photo_id = target.photo_id))",
        )?;
        for (version, collections) in versions {
            check()?;
            let mut ids = std::collections::HashSet::new();
            for index in collections {
                let id = *placed
                    .collections
                    .get(*index)
                    .ok_or(CatalogError::InvalidValue("collection"))?;
                if ids.insert(id)
                    && match version {
                        Some(version) => !exists.exists(params![version.as_str(), id])?,
                        None => true,
                    }
                {
                    counts.memberships_added += 1;
                }
            }
        }
        Ok(counts)
    }

    /// Applies the keywords and collections stored in links (#228 step 4)
    /// in one transaction, or with `apply` false only counts what it would
    /// do (the transaction is rolled back). Per catalog, the tree is placed
    /// as an import places it; per photo, `decide(catalog, photo, assigned)`
    /// returns its keywords given those it has (`None` leaves them), it
    /// joins its collections, and its link is rewritten in the exact form,
    /// so running it again finds nothing to do.
    pub fn backfill_lightroom(
        &mut self,
        catalogs: &[BackfillCatalog],
        apply: bool,
        mut decide: impl FnMut(usize, usize, &[AssignedKeyword]) -> Option<Vec<KeywordRef>>,
    ) -> Result<TreeChange, CatalogError> {
        self.backfill_lightroom_checked(catalogs, apply, |catalog, photo, assigned| {
            Ok(decide(catalog, photo, assigned))
        })
    }

    /// Fallible decisions let a read-only backfill stop between photos.
    /// Errors roll the whole transaction back, including rewritten links.
    pub fn backfill_lightroom_checked(
        &mut self,
        catalogs: &[BackfillCatalog],
        apply: bool,
        mut decide: impl FnMut(
            usize,
            usize,
            &[AssignedKeyword],
        ) -> Result<Option<Vec<KeywordRef>>, CatalogError>,
    ) -> Result<TreeChange, CatalogError> {
        let transaction = self.connection.transaction()?;
        let mut change = TreeChange::default();
        for (catalog_index, catalog) in catalogs.iter().enumerate() {
            let catalog_path = utf8(&catalog.catalog_path)?;
            let placed = place_tree(&transaction, catalog_path, &catalog.tree, &mut change)?;
            for (index, photo) in catalog.photos.iter().enumerate() {
                let assigned = assigned_keywords(&transaction, &photo.photo)?;
                if let Some(keywords) = decide(catalog_index, index, &assigned)? {
                    set_photo_keywords(
                        &transaction,
                        &photo.photo,
                        &keywords,
                        &placed,
                        &mut change,
                    )?;
                }
                add_memberships(
                    &transaction,
                    &photo.photo,
                    &photo.collections,
                    &placed,
                    &mut change,
                )?;
                rewrite_link(
                    &transaction,
                    &photo.photo,
                    catalog_path,
                    (
                        encode_paths(&photo.keywords_stored),
                        encode_paths(&photo.collections_stored),
                    ),
                    &mut change,
                )?;
            }
            delete_flat_copies(&transaction, &placed, &mut change)?;
        }
        if apply {
            mark_backfill(&transaction, &change)?;
            transaction.commit()?;
        }
        Ok(change)
    }

    /// Undoes a backfill (or redoes it, `undone` false).
    pub fn restore_lightroom_backfill(
        &mut self,
        change: &TreeChange,
        undone: bool,
    ) -> Result<TreeUndone, CatalogError> {
        let transaction = self.connection.transaction()?;
        let kept = if undone {
            undo_tree(&transaction, change)?
        } else {
            redo_tree(&transaction, change)?;
            TreeUndone::default()
        };
        mark_backfill(&transaction, change)?;
        transaction.commit()?;
        Ok(kept)
    }

    /// The Lightroom images `photo` was matched with, one per catalog.
    pub fn lightroom_links(&self, photo: &PhotoId) -> Result<Vec<LightroomLink>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT catalog_path, import_id, image_id, image_uuid, lightroom_path,
                    keyword_paths_json, collections_json
             FROM lightroom_links WHERE photo_id = ?1 ORDER BY catalog_path",
        )?;
        let rows = statement.query_map([photo.as_str()], |row| link_of(row, 0))?;
        rows.collect::<Result<_, _>>().map_err(Into::into)
    }

    /// The photo's Lightroom reference (#185, phase 2): the preview
    /// extracted from Lightroom's cache into this app's, when there is one.
    /// The entry says what the cached file holds; the file may be gone.
    pub fn reference(&self, photo: &PhotoId) -> Result<Option<CacheEntry>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT c.cache_key, c.pipeline_version, c.origin, c.width, c.height, c.byte_size,
                    c.source_fingerprint, c.edit_revision
             FROM preview_cache c JOIN photos p ON p.current_version = c.version_id
             WHERE p.id = ?1 AND c.kind = 'reference'",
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

    /// A photo's develop report from its latest Lightroom import that
    /// brought develop settings and is not undone.
    pub fn lightroom_develop_report(
        &self,
        photo: &PhotoId,
    ) -> Result<Option<DevelopReport>, CatalogError> {
        self.connection
            .prepare_cached(
                "SELECT d.import_id, i.catalog_path, i.imported_unix_ms, d.report_json, d.delta_e
                 FROM lightroom_develop d JOIN lightroom_imports i ON i.id = d.import_id
                 JOIN photos p ON p.current_version = d.version_id
                 WHERE p.id = ?1 AND i.undone_unix_ms IS NULL
                 ORDER BY d.import_id DESC LIMIT 1",
            )?
            .query_row([photo.as_str()], |row| {
                Ok(DevelopReport {
                    import: ImportId(row.get(0)?),
                    catalog_path: PathBuf::from(row.get::<_, String>(1)?),
                    imported_unix_ms: row.get(2)?,
                    report_json: row.get(3)?,
                    delta_e: row.get(4)?,
                })
            })
            .optional()
            .map_err(Into::into)
    }

    /// The photos an import brought develop settings to, by photo id.
    pub fn lightroom_develop_photos(&self, import: ImportId) -> Result<Vec<PhotoId>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT DISTINCT v.photo_id FROM lightroom_develop d
             JOIN versions v ON v.id = d.version_id WHERE d.import_id = ?1 ORDER BY v.photo_id",
        )?;
        let photos = statement
            .query_map([import.0], |row| row.get::<_, String>(0))?
            .map(|id| id.map(PhotoId::from_catalog))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(photos)
    }

    /// The photos whose develop settings from Lightroom (their latest
    /// import not undone) have no ΔE yet: still to measure, left over when
    /// a measurement was stopped, or not measurable last time. Only those
    /// whose develop is still what the import wrote
    /// ([`Self::lightroom_develop_is_current`]): one edited or undone since
    /// would measure the edit, not the import.
    pub fn lightroom_develop_unmeasured(&self) -> Result<Vec<PhotoId>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT p.id, d.history_seq
             FROM lightroom_develop d JOIN lightroom_imports i ON i.id = d.import_id
             JOIN photos p ON p.current_version = d.version_id
             WHERE i.undone_unix_ms IS NULL AND d.delta_e IS NULL
               AND d.version_id NOT GLOB 'lightroom-copy:*'
               AND d.import_id = (
                   SELECT MAX(l.import_id)
                   FROM lightroom_develop l JOIN lightroom_imports n ON n.id = l.import_id
                   WHERE l.version_id = d.version_id AND n.undone_unix_ms IS NULL
               )
             ORDER BY p.id",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    PhotoId::from_catalog(row.get::<_, String>(0)?),
                    row.get::<_, i64>(1)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut photos = Vec::with_capacity(rows.len());
        for (photo, seq) in rows {
            if develop_head(&self.connection, &photo)? == seq {
                photos.push(photo);
            }
        }
        Ok(photos)
    }

    /// Whether `photo`'s develop is still what `import` wrote: the step it
    /// wrote is the photo's current history step, not edited past or
    /// undone. `false` for a pair the import has no settings for.
    pub fn lightroom_develop_is_current(
        &self,
        photo: &PhotoId,
        import: ImportId,
    ) -> Result<bool, CatalogError> {
        develop_is_current(&self.connection, photo, import)
    }

    /// An import's develop settings: how many photos it brought them to, how
    /// many of those are measured, and their mean ΔE.
    pub fn lightroom_develop_delta_e(
        &self,
        import: ImportId,
    ) -> Result<DevelopDeltaE, CatalogError> {
        self.connection
            .prepare_cached(
                "SELECT COUNT(*), COUNT(delta_e), AVG(delta_e)
                 FROM lightroom_develop WHERE import_id = ?1 AND version_id NOT GLOB 'lightroom-copy:*'",
            )?
            .query_row([import.0], |row| {
                Ok(DevelopDeltaE {
                    photos: row.get::<_, i64>(0)?.max(0) as u64,
                    measured: row.get::<_, i64>(1)?.max(0) as u64,
                    mean: row.get(2)?,
                })
            })
            .map_err(Into::into)
    }

    /// Records the mean ΔE measured for a photo's imported develop
    /// settings, when they are still the photo's develop
    /// ([`Self::lightroom_develop_is_current`]): returns whether it was
    /// stored. A photo edited while it was measured keeps no figure.
    pub fn set_lightroom_develop_delta_e(
        &mut self,
        photo: &PhotoId,
        import: ImportId,
        delta_e: f64,
    ) -> Result<bool, CatalogError> {
        if !delta_e.is_finite() || delta_e < 0.0 {
            return Err(CatalogError::InvalidValue("delta E"));
        }
        let transaction = self.connection.transaction()?;
        if !develop_is_current(&transaction, photo, import)? {
            return Ok(false);
        }
        transaction.execute(
            &format!(
                "UPDATE lightroom_develop SET delta_e = ?3
                 WHERE version_id = {CURRENT} AND import_id = ?2"
            ),
            params![photo.as_str(), import.0, delta_e],
        )?;
        transaction.commit()?;
        Ok(true)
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
                    roots: Vec::new(),
                },
                imported_unix_ms: row.get(5)?,
                undone_unix_ms: row.get(6)?,
                linked: row.get::<_, i64>(7)?.max(0) as u64,
            })
        })?;
        rows.collect::<Result<_, _>>().map_err(Into::into)
    }
}

/// The importable state of a photo row, with its assigned keywords'
/// paths.
pub(crate) fn state_of(
    connection: &Connection,
    photo: &crate::LibraryPhoto,
) -> Result<PhotoState, CatalogError> {
    let (file, mut edits) = photo
        .descriptive
        .as_deref()
        .map(|record| (record.file().clone(), record.edits().clone()))
        .unwrap_or_default();
    edits.keywords = None;
    Ok(PhotoState {
        culling: photo.culling,
        file,
        edits,
        keywords: assigned_keywords(connection, &photo.id)?,
        developed: match master_version(connection, &photo.id)? {
            Some(version) => developed(connection, &version)?,
            None => false,
        },
        orientation: photo
            .metadata
            .as_ref()
            .and_then(|metadata| u8::try_from(metadata.orientation).ok())
            .filter(|code| (1..=8).contains(code)),
    })
}

/// `lightroom_develop.history_seq` of a photo with no develop history.
const NO_STEP: i64 = -1;

/// The sequence number of the current develop history step of a photo's
/// current version, the one undo would revert; [`NO_STEP`] before any.
fn develop_head(connection: &Connection, photo: &PhotoId) -> Result<i64, CatalogError> {
    let version = current_version(connection, photo)?;
    let cursor: Option<i64> = connection
        .prepare_cached("SELECT history_cursor FROM develop_state WHERE version_id = ?1")?
        .query_row([version.as_str()], |row| row.get(0))
        .optional()?;
    let Some(cursor) = cursor.filter(|cursor| *cursor > 0) else {
        return Ok(NO_STEP);
    };
    let seq: Option<i64> = connection
        .prepare_cached(
            "SELECT seq FROM develop_history WHERE version_id = ?1
             ORDER BY seq LIMIT 1 OFFSET ?2",
        )?
        .query_row(params![version.as_str(), cursor - 1], |row| row.get(0))
        .optional()?;
    seq.ok_or(CatalogError::Corrupt("history cursor"))
}

/// See [`Library::lightroom_develop_is_current`].
fn develop_is_current(
    connection: &Connection,
    photo: &PhotoId,
    import: ImportId,
) -> Result<bool, CatalogError> {
    let seq: Option<i64> = connection
        .prepare_cached(&format!(
            "SELECT history_seq FROM lightroom_develop
             WHERE version_id = {CURRENT} AND import_id = ?2 AND version_id NOT GLOB 'lightroom-copy:*'"
        ))?
        .query_row(params![photo.as_str(), import.0], |row| row.get(0))
        .optional()?;
    match seq {
        Some(seq) => Ok(develop_head(connection, photo)? == seq),
        None => Ok(false),
    }
}

/// Whether the committed develop settings are not the neutral ones.
fn developed(connection: &Connection, version: &VersionId) -> Result<bool, CatalogError> {
    let json: Option<String> = connection
        .prepare_cached("SELECT settings_json FROM develop_state WHERE version_id = ?1")?
        .query_row([version.as_str()], |row| row.get(0))
        .optional()?;
    let Some(json) = json else {
        return Ok(false);
    };
    let settings = develop_settings::DevelopSettings::decode(&json)?;
    Ok(settings.adjustments != Adjustments::default())
}

/// Writes a photo's imported develop settings as one history step, and
/// their report. `None` when they are the photo's settings already.
fn import_develop(
    transaction: &Transaction<'_>,
    photo: &PhotoId,
    version: &VersionId,
    import: ImportId,
    develop: &DevelopImport,
    now: i64,
) -> Result<Option<GroupMember>, CatalogError> {
    let mut document = load_document(transaction, version, DEFAULT_HISTORY_CAPACITY)?;
    let seq = if document.apply_adjustments(develop.adjustments.clone(), DEVELOP_IMPORT_LABEL) {
        let seq = document
            .history()
            .undo_seq()
            .ok_or(CatalogError::Corrupt("an applied step has no history"))?;
        save_document(transaction, version, &document, now)?;
        Some(seq)
    } else {
        None
    };
    // The step the photo's develop is at once imported: the one written, or
    // when the settings were the photo's already, the one it was at (-1
    // before any).
    let head = match seq.or_else(|| document.history().undo_seq()) {
        Some(seq) => i64::try_from(seq).map_err(|_| CatalogError::Corrupt("seq"))?,
        None => NO_STEP,
    };
    transaction.execute(
        "INSERT INTO lightroom_develop (version_id, import_id, history_seq, report_json)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(version_id, import_id) DO UPDATE SET
             history_seq = excluded.history_seq,
             report_json = excluded.report_json,
             delta_e = NULL",
        params![version.as_str(), import.0, head, develop.report_json],
    )?;
    Ok(seq.map(|seq| GroupMember {
        photo: photo.clone(),
        version: version.clone(),
        seq,
    }))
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
    let state = state_of(connection, &photo)?;
    Ok(Some((photo.id, state)))
}

/// A pending, present photo with no file identity yet: the next scan of
/// its folder records the identity (keeping this id) and indexes it. It
/// goes on the volume the dry run chose for its root, if any; otherwise a
/// `/Volumes/<name>` the catalog has no volume for gets one, offline until
/// the volume monitor sees it mounted. On an offline volume it is an
/// offline photo imported from Lightroom (#227 step 5).
fn create_photo(
    transaction: &Transaction<'_>,
    folders: &mut HashMap<(VolumeId, String), i64>,
    roots: &[PlacedRoot],
    path: &Path,
    now: i64,
) -> Result<PhotoId, CatalogError> {
    let text = utf8(path)?;
    let located: Located = match pinned_location(roots, parent_of(path)) {
        Some(located) => located,
        None => locate_or_create(transaction, parent_text(path), false)?,
    };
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
            encode_paths(&image.keywords),
            encode_paths(&image.collections),
        ],
    )?;
    Ok(())
}

/// A link row from column `start` on: catalog path, import, image id,
/// uuid, Lightroom path, keyword paths and collections.
fn link_of(row: &rusqlite::Row<'_>, start: usize) -> rusqlite::Result<LightroomLink> {
    let (keywords, legacy_keywords) = decode_paths(&row.get::<_, String>(start + 5)?, '|');
    let (collections, legacy_collections) = decode_paths(&row.get::<_, String>(start + 6)?, '/');
    Ok(LightroomLink {
        catalog_path: PathBuf::from(row.get::<_, String>(start)?),
        import: ImportId(row.get(start + 1)?),
        image: LightroomImage {
            image_id: row.get(start + 2)?,
            image_uuid: row.get(start + 3)?,
            lightroom_path: row.get(start + 4)?,
            keywords,
            collections,
            legacy: legacy_keywords || legacy_collections,
        },
    })
}

/// The exact form: `[{"path": ["Places", "Denmark"], "id": 42}]`.
pub(crate) fn encode_paths(paths: &[LinkedPath]) -> String {
    serde_json::Value::Array(
        paths
            .iter()
            .map(|path| {
                serde_json::json!({
                    "path": path.path,
                    "id": path.id,
                })
            })
            .collect(),
    )
    .to_string()
}

/// Reads either form; the second value says whether it was the joined one,
/// whose strings are split at `separator`.
fn decode_paths(json: &str, separator: char) -> (Vec<LinkedPath>, bool) {
    let Ok(serde_json::Value::Array(values)) = serde_json::from_str::<serde_json::Value>(json)
    else {
        return (Vec::new(), false);
    };
    let mut legacy = false;
    let paths = values
        .into_iter()
        .filter_map(|value| match value {
            serde_json::Value::String(joined) => {
                legacy = true;
                Some(LinkedPath {
                    path: joined.split(separator).map(str::to_owned).collect(),
                    id: None,
                })
            }
            serde_json::Value::Object(object) => Some(LinkedPath {
                path: object
                    .get("path")?
                    .as_array()?
                    .iter()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect(),
                id: object.get("id").and_then(serde_json::Value::as_i64),
            }),
            _ => None,
        })
        .collect();
    (paths, legacy)
}

/// The photos the Library saves sidecars for after a backfill or its undo
/// (it rereads keywords only when the tree's keywords changed).
fn mark_backfill(transaction: &Transaction<'_>, change: &TreeChange) -> Result<(), CatalogError> {
    if change.keywords_changed() {
        mark_edited(transaction, &change.keyword_photos())?;
    }
    Ok(())
}
