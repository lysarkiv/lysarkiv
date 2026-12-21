//! Per-version develop settings and their bounded undo history (#320). The
//! calls that take a [`PhotoId`] act on the photo's current version.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use develop_settings::{
    DEFAULT_HISTORY_CAPACITY, DevelopSettings, EditDocument, EditHistory, HistoryEntry,
    SETTINGS_SCHEMA_VERSION,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};

use crate::schema::{DEVELOP_COMPONENT, component_version, file_name_text, format_of, parent_text};
use crate::versions::current_version;
use crate::volumes::{folder_row, locate_or_create, photo_at};
use crate::{CatalogError, PhotoId, Version, VersionId, open_connection, unix_time_ms};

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

    /// Reads an existing catalog without writing to it or migrating it.
    pub fn open_read_only(path: &Path) -> Result<Self, CatalogError> {
        Ok(Self {
            connection: Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?,
            history_capacity: DEFAULT_HISTORY_CAPACITY,
        })
    }

    /// Finds a catalogued source without registering a new photo.
    pub fn find_source(&self, source: &Path) -> Result<Option<PhotoId>, CatalogError> {
        let canonical = std::fs::canonicalize(source)?;
        Ok(photo_at(&self.connection, &canonical)?.map(PhotoId))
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
        if let Some(id) = photo_at(&self.connection, Path::new(canonical))? {
            return Ok(PhotoId(id));
        }
        let transaction = self.connection.transaction()?;
        let id = match photo_at(&transaction, Path::new(canonical))? {
            Some(id) => id,
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                let path = Path::new(canonical);
                let located = locate_or_create(&transaction, parent_text(path), true)?;
                let folder = folder_row(&transaction, &mut HashMap::new(), &located)?;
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

    /// Loads the committed settings and history of a photo's current
    /// version. One that has never been edited loads neutral settings under
    /// the latest process.
    pub fn load(&self, photo: &PhotoId) -> Result<EditDocument, CatalogError> {
        let version = current_version(&self.connection, photo)?;
        load_document(&self.connection, &version, self.history_capacity)
    }

    /// Resolves the current look before opening a document for editing.
    pub fn current_version(&self, photo: &PhotoId) -> Result<Version, CatalogError> {
        self.version(&current_version(&self.connection, photo)?)
    }

    pub fn version(&self, version: &VersionId) -> Result<Version, CatalogError> {
        crate::versions::read_version(&self.connection, version)
    }

    /// [`Self::load`] for one version.
    pub fn load_version(&self, version: &VersionId) -> Result<EditDocument, CatalogError> {
        load_document(&self.connection, version, self.history_capacity)
    }

    /// [`Self::save`] for one version.
    pub fn save_version(
        &mut self,
        version: &VersionId,
        document: &EditDocument,
    ) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        save_document(&transaction, version, document, unix_time_ms())?;
        transaction.commit()?;
        Ok(())
    }

    /// The committed settings of those of `photos` whose current version
    /// has been edited, without their history: what the Library needs to
    /// frame thumbnails (#87). Unknown and never-edited photos are absent.
    pub fn committed_settings(
        &self,
        photos: &[PhotoId],
    ) -> Result<HashMap<PhotoId, DevelopSettings>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT d.settings_json FROM photos p
             JOIN develop_state d ON d.version_id = p.current_version WHERE p.id = ?1",
        )?;
        let mut settings = HashMap::new();
        for photo in photos {
            let json: Option<String> = statement
                .query_row([photo.as_str()], |row| row.get(0))
                .optional()?;
            if let Some(json) = json {
                settings.insert(photo.clone(), DevelopSettings::decode(&json)?);
            }
        }
        Ok(settings)
    }

    /// Reads one version's committed settings without loading its history.
    pub fn committed_version_settings(
        &self,
        version: &VersionId,
    ) -> Result<Option<DevelopSettings>, CatalogError> {
        let json: Option<String> = self
            .connection
            .prepare_cached("SELECT settings_json FROM develop_state WHERE version_id = ?1")?
            .query_row([version.as_str()], |row| row.get(0))
            .optional()?;
        Ok(json.as_deref().map(DevelopSettings::decode).transpose()?)
    }

    /// Persists the committed settings and history of a photo's current
    /// version in one transaction. Uncommitted live previews are never
    /// written.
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
            let version = current_version(&transaction, photo)?;
            save_document(&transaction, &version, document, now)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Applies `edit` to each photo as one history step, for a multi-photo
    /// paste or sync (#58). Every changed photo is saved in one
    /// transaction: either all of them change or none does. Photos that
    /// `edit` leaves unchanged record nothing and are not returned.
    ///
    /// The returned members identify the step in each photo's history, so
    /// [`Self::undo_group`] and [`Self::redo_group`] can treat it as one
    /// undo step across photos (#26).
    pub fn apply_group(
        &mut self,
        photos: &[PhotoId],
        mut edit: impl FnMut(&mut EditDocument) -> bool,
    ) -> Result<Vec<GroupMember>, CatalogError> {
        let capacity = self.history_capacity;
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        let mut members = Vec::new();
        let mut seen = HashSet::new();
        for photo in photos {
            if !seen.insert(photo) {
                continue;
            }
            let version = current_version(&transaction, photo)?;
            let mut document = load_document(&transaction, &version, capacity)?;
            if !edit(&mut document) {
                continue;
            }
            let seq = document
                .history()
                .undo_seq()
                .ok_or(CatalogError::Corrupt("an applied step has no history"))?;
            save_document(&transaction, &version, &document, now)?;
            members.push(GroupMember {
                photo: photo.clone(),
                version,
                seq,
            });
        }
        transaction.commit()?;
        Ok(members)
    }

    /// Undoes a group step atomically. Each photo whose latest step is
    /// still the group's is undone; a photo edited since keeps its later
    /// edits (undo it in Develop first). Returns the photos undone.
    pub fn undo_group(&mut self, members: &[GroupMember]) -> Result<Vec<PhotoId>, CatalogError> {
        self.step_group(members, EditDocument::undo_step)
    }

    /// Redoes a group step atomically: each photo whose next redo is the
    /// group's step. Returns the photos redone.
    pub fn redo_group(&mut self, members: &[GroupMember]) -> Result<Vec<PhotoId>, CatalogError> {
        self.step_group(members, EditDocument::redo_step)
    }

    fn step_group(
        &mut self,
        members: &[GroupMember],
        step: fn(&mut EditDocument, u64) -> bool,
    ) -> Result<Vec<PhotoId>, CatalogError> {
        let capacity = self.history_capacity;
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        let mut changed = Vec::new();
        for member in members {
            let Some(mut document) = member_document(&transaction, member, capacity)? else {
                continue;
            };
            if step(&mut document, member.seq) {
                save_document(&transaction, &member.version, &document, now)?;
                changed.push(member.photo.clone());
            }
        }
        transaction.commit()?;
        Ok(changed)
    }

    /// The migrated version of the `develop` component.
    pub fn develop_component_version(&self) -> Result<i64, CatalogError> {
        component_version(&self.connection, DEVELOP_COMPONENT).map_err(Into::into)
    }
}

/// One photo's part of a multi-photo step: the photo, the version the step
/// was written to (the one current then) and the step's sequence number in
/// that version's history. Undo and redo act on exactly that version, even
/// when another one has become current since; a deleted version is left
/// alone. Step numbers are per version, so the version is needed to tell
/// one version's step 1 from another's.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupMember {
    pub photo: PhotoId,
    pub version: VersionId,
    pub seq: u64,
}

/// The settings of a group member's version, or `None` once that version
/// is gone or belongs to another photo.
pub(crate) fn member_document(
    connection: &Connection,
    member: &GroupMember,
    capacity: usize,
) -> Result<Option<EditDocument>, CatalogError> {
    let owner: Option<String> = connection
        .query_row(
            "SELECT photo_id FROM versions WHERE id = ?1",
            [member.version.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if owner.as_deref() != Some(member.photo.as_str()) {
        return Ok(None);
    }
    load_document(connection, &member.version, capacity).map(Some)
}

pub(crate) fn load_document(
    connection: &Connection,
    version: &VersionId,
    capacity: usize,
) -> Result<EditDocument, CatalogError> {
    let known: Option<i64> = connection
        .query_row(
            "SELECT 1 FROM versions WHERE id = ?1",
            [version.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if known.is_none() {
        return Err(CatalogError::UnknownVersion(version.clone()));
    }
    let state = connection
        .query_row(
            "SELECT settings_json, history_cursor, history_next_seq
             FROM develop_state WHERE version_id = ?1",
            [version.as_str()],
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
            EditHistory::new(capacity),
        ));
    };
    let mut statement = connection.prepare(
        "SELECT seq, label, before_json, after_json
         FROM develop_history WHERE version_id = ?1 ORDER BY seq",
    )?;
    let rows = statement.query_map([version.as_str()], |row| {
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
        capacity,
    )?;
    Ok(EditDocument::new(
        DevelopSettings::decode(&settings)?,
        history,
    ))
}

pub(crate) fn save_document(
    transaction: &Transaction<'_>,
    version: &VersionId,
    document: &EditDocument,
    now: i64,
) -> Result<(), CatalogError> {
    let settings = document.committed();
    let history = document.history();
    let changed = transaction.execute(
        "INSERT INTO develop_state (
             version_id, settings_json, schema_version, process_version,
             history_cursor, history_next_seq, updated_unix_ms
         )
         SELECT id, ?2, ?3, ?4, ?5, ?6, ?7 FROM versions WHERE id = ?1
         ON CONFLICT(version_id) DO UPDATE SET
             settings_json = excluded.settings_json,
             schema_version = excluded.schema_version,
             process_version = excluded.process_version,
             history_cursor = excluded.history_cursor,
             history_next_seq = excluded.history_next_seq,
             updated_unix_ms = excluded.updated_unix_ms",
        params![
            version.as_str(),
            settings.encode(),
            SETTINGS_SCHEMA_VERSION,
            settings.process_version.number(),
            i64::try_from(history.cursor()).map_err(|_| CatalogError::Corrupt("cursor"))?,
            i64::try_from(history.next_seq()).map_err(|_| CatalogError::Corrupt("next_seq"))?,
            now,
        ],
    )?;
    if changed != 1 {
        return Err(CatalogError::UnknownVersion(version.clone()));
    }

    let stored: HashSet<i64> = {
        let mut statement =
            transaction.prepare("SELECT seq FROM develop_history WHERE version_id = ?1")?;
        statement
            .query_map([version.as_str()], |row| row.get(0))?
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
                     version_id, seq, label, before_json, after_json, created_unix_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    version.as_str(),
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
            "DELETE FROM develop_history WHERE version_id = ?1 AND seq = ?2",
            params![version.as_str(), seq],
        )?;
    }
    Ok(())
}

fn non_negative(value: i64) -> Result<u64, CatalogError> {
    u64::try_from(value).map_err(|_| CatalogError::Corrupt("negative counter"))
}

/// Which photos use a LUT or a camera profile, and LUT names kept in step
/// with the app-wide LUT store (#368).
impl EditCatalog {
    /// The photos with a version whose settings use the LUT with
    /// fingerprint `id`, by source path.
    pub fn photos_using_lut(&self, id: &str) -> Result<Vec<PathBuf>, CatalogError> {
        self.photos_where(&format!("%{id}%"), |settings| {
            lut_of(settings)
                .and_then(|lut| lut.get("id"))
                .and_then(|v| v.as_str())
                == Some(id)
        })
    }

    /// The photos with a version whose settings choose the camera profile
    /// `name`, by source path.
    pub fn photos_using_profile(&self, name: &str) -> Result<Vec<PathBuf>, CatalogError> {
        self.photos_where("%\"profile\"%", |settings| {
            settings
                .get("adjustments")
                .and_then(|adjustments| adjustments.get("profile"))
                .and_then(|profile| profile.get("name"))
                .and_then(|value| value.as_str())
                == Some(name)
        })
    }

    fn photos_where(
        &self,
        like: &str,
        test: impl Fn(&serde_json::Value) -> bool,
    ) -> Result<Vec<PathBuf>, CatalogError> {
        let mut statement = self.connection.prepare(
            "SELECT p.source_path, d.settings_json FROM develop_state d
             JOIN versions v ON v.id = d.version_id
             JOIN photos p ON p.id = v.photo_id
             WHERE d.settings_json LIKE ?1",
        )?;
        let rows = statement.query_map([like], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut paths = Vec::new();
        for row in rows {
            let (path, json) = row?;
            let Ok(settings) = serde_json::from_str::<serde_json::Value>(&json) else {
                continue;
            };
            let path = PathBuf::from(path);
            if test(&settings) && !paths.contains(&path) {
                paths.push(path);
            }
        }
        paths.sort();
        Ok(paths)
    }

    /// Gives every stored LUT reference the name `names` picks for it (the
    /// LUT's fingerprint and its stored name in, the new name out, or
    /// `None` to keep it): in each version's settings and in its history,
    /// so an undo does not bring an old name back. Nothing else in the
    /// settings changes, so neither does any photo's look. Returns how
    /// many versions changed.
    pub fn rename_luts(
        &mut self,
        names: impl Fn(&str, &str) -> Option<String>,
    ) -> Result<usize, CatalogError> {
        let transaction = self.connection.transaction()?;
        let mut changed = HashSet::new();
        let states: Vec<(String, String)> = transaction
            .prepare("SELECT version_id, settings_json FROM develop_state WHERE settings_json LIKE '%\"lut\"%'")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (version, json) in states {
            if let Some(json) = renamed_lut(&json, &names) {
                transaction.execute(
                    "UPDATE develop_state SET settings_json = ?2 WHERE version_id = ?1",
                    params![version, json],
                )?;
                changed.insert(version);
            }
        }
        let steps: Vec<(String, i64, String, String)> = transaction
            .prepare(
                "SELECT version_id, seq, before_json, after_json FROM develop_history
                 WHERE before_json LIKE '%\"lut\"%' OR after_json LIKE '%\"lut\"%'",
            )?
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        for (version, seq, before, after) in steps {
            let new_before = renamed_lut(&before, &names);
            let new_after = renamed_lut(&after, &names);
            if new_before.is_some() || new_after.is_some() {
                transaction.execute(
                    "UPDATE develop_history SET before_json = ?3, after_json = ?4
                     WHERE version_id = ?1 AND seq = ?2",
                    params![
                        version,
                        seq,
                        new_before.unwrap_or(before),
                        new_after.unwrap_or(after)
                    ],
                )?;
            }
        }
        transaction.commit()?;
        Ok(changed.len())
    }
}

fn lut_of(settings: &serde_json::Value) -> Option<&serde_json::Value> {
    settings.get("adjustments")?.get("lut")
}

/// `json` with its LUT's name replaced by what `names` picks; `None` when
/// it has no LUT or keeps its name.
fn renamed_lut(json: &str, names: &impl Fn(&str, &str) -> Option<String>) -> Option<String> {
    let mut settings: serde_json::Value = serde_json::from_str(json).ok()?;
    let lut = settings
        .get_mut("adjustments")?
        .get_mut("lut")?
        .as_object_mut()?;
    let id = lut.get("id")?.as_str()?;
    let current = lut.get("name").and_then(|v| v.as_str()).unwrap_or_default();
    let name = names(id, current).filter(|name| name != current)?;
    lut.insert("name".to_owned(), serde_json::Value::String(name));
    serde_json::to_string(&settings).ok()
}
