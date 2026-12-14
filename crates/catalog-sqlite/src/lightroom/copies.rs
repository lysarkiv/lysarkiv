//! Lightroom virtual copies, stored as non-current versions of the master.

use icu_normalizer::ComposingNormalizerBorrowed;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};

use super::{DevelopImport, ImportId, ImportOutcome, LightroomImport, developed, import_develop};
use crate::lightroom_tree::{PlacedTree, add_version_memberships};
use crate::versions::{MAX_NAME_BYTES, photo_versions};
use crate::{CatalogError, Library, PhotoId, Version, VersionId, name_key};

/// One virtual copy of a matched master, with its own look and collections.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightroomCopy {
    pub image_id: i64,
    pub image_uuid: String,
    pub name: Option<String>,
    pub collections: Vec<usize>,
    pub develop: Option<DevelopImport>,
    pub overwrite_developed: bool,
}

impl LightroomCopy {
    /// The copy is linked through its version id, even without develop
    /// settings. Names, file paths and import runs are not its identity.
    pub fn version_id(
        &self,
        photo: &PhotoId,
        import: &LightroomImport,
    ) -> Result<VersionId, CatalogError> {
        let scope = match &import.catalog_id {
            Some(id) if !id.is_empty() => ("catalog", id.as_str()),
            _ => ("path", crate::library::utf8(&import.catalog_path)?),
        };
        let image = if self.image_uuid.is_empty() {
            ("local", self.image_id.to_string())
        } else {
            ("global", self.image_uuid.clone())
        };
        let key = serde_json::to_string(&(photo.as_str(), scope, image))
            .map_err(|_| CatalogError::InvalidValue("Lightroom copy identity"))?;
        Ok(VersionId::from_catalog(format!(
            "lightroom-copy:{:x}",
            Sha256::digest(key)
        )))
    }
}

/// The master must never write its settings or collections to a copy,
/// even if a copy is now current or the original version was deleted.
pub(super) fn master_version(
    connection: &Connection,
    photo: &PhotoId,
) -> Result<Option<VersionId>, CatalogError> {
    Ok(connection
        .prepare_cached(
            "SELECT v.id FROM versions v JOIN photos p ON p.id = v.photo_id
             WHERE p.id = ?1 AND v.id NOT GLOB 'lightroom-copy:*'
             ORDER BY (v.id = p.id) DESC, (v.id = p.current_version) DESC, v.position, v.id LIMIT 1",
        )?
        .query_row([photo.as_str()], |row| row.get::<_, String>(0))
        .optional()?
        .map(VersionId::from_catalog))
}

impl Library {
    pub fn lightroom_master_version(
        &self,
        photo: &PhotoId,
    ) -> Result<Option<VersionId>, CatalogError> {
        master_version(&self.connection, photo)
    }

    pub fn lightroom_version_developed(&self, version: &VersionId) -> Result<bool, CatalogError> {
        developed(&self.connection, version)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CopyChanges {
    created: Vec<(Version, Option<DevelopImport>)>,
    renamed: Vec<(Version, String)>,
}

impl CopyChanges {
    pub(crate) fn is_empty(&self) -> bool {
        self.created.is_empty() && self.renamed.is_empty()
    }

    pub(crate) fn photos(&self) -> impl Iterator<Item = &PhotoId> {
        self.created
            .iter()
            .map(|(version, _)| &version.photo)
            .chain(self.renamed.iter().map(|(version, _)| &version.photo))
    }
}

fn copy_name(copy: &LightroomCopy, id: &VersionId, versions: &[Version]) -> String {
    let name = copy
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("Copy 1");
    let name = ComposingNormalizerBorrowed::new_nfc().normalize(name);
    for n in 1.. {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let end = name.floor_char_boundary(MAX_NAME_BYTES.saturating_sub(suffix.len()));
        let candidate = format!("{}{suffix}", name[..end].trim_end());
        let key = name_key(&candidate);
        if !versions
            .iter()
            .any(|version| version.id != *id && name_key(&version.name) == key)
        {
            return candidate;
        }
    }
    unreachable!("a finite list of versions cannot use every name")
}

fn insert_version(connection: &Connection, version: &Version) -> Result<(), CatalogError> {
    connection
        .prepare_cached(
            "INSERT INTO versions (id, photo_id, name, position, created_unix_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute(params![
            version.id.as_str(),
            version.photo.as_str(),
            version.name,
            version.position,
            version.created_unix_ms,
        ])?;
    Ok(())
}

fn rename(
    connection: &Connection,
    id: &VersionId,
    before: &str,
    after: &str,
) -> Result<(), CatalogError> {
    connection
        .prepare_cached("UPDATE versions SET name = ?3 WHERE id = ?1 AND name = ?2")?
        .execute(params![id.as_str(), before, after])?;
    Ok(())
}

pub(super) fn import_copies(
    transaction: &Transaction<'_>,
    source: &LightroomImport,
    photo: &PhotoId,
    copies: &[LightroomCopy],
    placed: &PlacedTree,
    outcome: &mut ImportOutcome,
    now: i64,
) -> Result<(), CatalogError> {
    let mut versions = photo_versions(transaction, photo)?;
    for copy in copies {
        let id = copy.version_id(photo, source)?;
        let name = copy_name(copy, &id, &versions);
        let develop = match &copy.develop {
            Some(develop) if copy.overwrite_developed || !developed(transaction, &id)? => {
                Some(develop)
            }
            _ => None,
        };
        if let Some(version) = versions.iter_mut().find(|version| version.id == id) {
            if version.name != name {
                rename(transaction, &id, &version.name, &name)?;
                outcome
                    .tree
                    .copies
                    .renamed
                    .push((version.clone(), name.clone()));
                version.name = name;
            }
        } else {
            let version = Version {
                id: id.clone(),
                photo: photo.clone(),
                name,
                position: versions
                    .last()
                    .map_or(0, |last| last.position.saturating_add(1)),
                created_unix_ms: now,
                current: false,
            };
            insert_version(transaction, &version)?;
            outcome
                .tree
                .copies
                .created
                .push((version.clone(), develop.cloned()));
            versions.push(version);
        }
        if let Some(develop) = develop
            && let Some(member) =
                import_develop(transaction, photo, &id, outcome.import, develop, now)?
        {
            outcome.develop.push(member);
        }
        add_version_memberships(
            transaction,
            photo,
            &id,
            &copy.collections,
            placed,
            &mut outcome.tree,
        )?;
    }
    Ok(())
}

pub(super) fn undo_copies(
    connection: &Connection,
    changes: &CopyChanges,
) -> Result<(), CatalogError> {
    for (version, after) in changes.renamed.iter().rev() {
        rename(connection, &version.id, after, &version.name)?;
    }
    let mut delete = connection.prepare_cached(
        "DELETE FROM versions WHERE id = ?1 AND name = ?2
         AND NOT EXISTS (SELECT 1 FROM photos WHERE current_version = ?1)
         AND NOT EXISTS (SELECT 1 FROM collection_photos WHERE version_id = ?1)
         AND NOT EXISTS (SELECT 1 FROM develop_state WHERE version_id = ?1 AND history_next_seq > ?3)",
    )?;
    for (version, develop) in &changes.created {
        // A copy used since the import is kept, like a collection used since.
        let next_seq = if develop.is_some() { 2 } else { 1 };
        delete.execute(params![version.id.as_str(), version.name, next_seq])?;
    }
    Ok(())
}

pub(super) fn redo_copies(
    transaction: &Transaction<'_>,
    import: ImportId,
    changes: &CopyChanges,
    now: i64,
) -> Result<(), CatalogError> {
    for (version, develop) in &changes.created {
        if transaction
            .prepare_cached("SELECT 1 FROM versions WHERE id = ?1")?
            .exists([version.id.as_str()])?
            || !transaction
                .prepare_cached("SELECT 1 FROM photos WHERE id = ?1")?
                .exists([version.photo.as_str()])?
        {
            continue;
        }
        insert_version(transaction, version)?;
        if let Some(develop) = develop {
            import_develop(
                transaction,
                &version.photo,
                &version.id,
                import,
                develop,
                now,
            )?;
        }
    }
    for (version, after) in &changes.renamed {
        rename(transaction, &version.id, &version.name, after)?;
    }
    Ok(())
}
