//! Volumes (#227): the disks and shares the catalog's folders live on.
//!
//! A folder is stored as `(volume, path relative to the volume)` and a photo
//! as `(folder, file name)`. Their absolute paths are derived from the
//! volume's current mount path and rewritten in one transaction when the
//! volume mounts somewhere else ([`Library::set_volume_mount`]).
//!
//! A volume's state (online, offline, unresponsive, no access) is the only
//! thing written when it comes and goes. A photo's own stored availability
//! records only what a scan saw (present or missing); what the UI shows is
//! derived from both in the row query ([`crate::Availability`]).
//!
//! This module reads and writes only the catalog. Recognising a mounted
//! volume (its file-system UUID or share URL, the content probe) is the
//! volume monitor's job, in `library-index`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::library::{LibraryRoot, RootId, utf8};
use crate::{CatalogError, Library, unix_time_ms};

/// The startup disk: every path not on another volume.
pub const SYSTEM_MOUNT: &str = "/";
/// What the startup disk is called in the UI.
pub const SYSTEM_VOLUME_NAME: &str = "This Mac";
/// Where macOS mounts other disks and shares.
pub const VOLUMES_DIR: &str = "/Volumes";

/// A catalog volume's id.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct VolumeId(pub(crate) i64);

impl VolumeId {
    pub const fn value(self) -> i64 {
        self.0
    }

    /// Wraps an id previously read from this catalog (for example one given
    /// on the control channel). Unknown ids are reported by the operations
    /// that use them.
    pub const fn from_catalog(id: i64) -> Self {
        Self(id)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum VolumeKind {
    /// The startup disk ("This Mac").
    System,
    Internal,
    External,
    Network,
    /// Known only from a path (a migrated catalog, a Lightroom import, a
    /// folder opened before the monitor identified its disk).
    Unknown,
}

impl VolumeKind {
    /// Whether its photos can be away (#227, step 3): their thumbnails
    /// and offline previews are kept in the durable store, under the
    /// volume's preview policy. This Mac's volumes are always there.
    pub const fn offline_capable(self) -> bool {
        matches!(self, Self::External | Self::Network | Self::Unknown)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Internal => "internal",
            Self::External => "external",
            Self::Network => "network",
            Self::Unknown => "unknown",
        }
    }

    pub(crate) fn from_sql(value: &str) -> Result<Self, CatalogError> {
        Ok(match value {
            "system" => Self::System,
            "internal" => Self::Internal,
            "external" => Self::External,
            "network" => Self::Network,
            "unknown" => Self::Unknown,
            _ => return Err(CatalogError::Corrupt("volumes.kind")),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum VolumeState {
    Online,
    /// Not mounted, or another volume holds its mount path.
    Offline,
    /// Mounted, but I/O on it missed its deadline (a share whose server is
    /// gone). Treated as offline.
    Unresponsive,
    /// macOS refused access (Files and Folders privacy). Treated as offline.
    NoAccess,
}

impl VolumeState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Offline => "offline",
            Self::Unresponsive => "unresponsive",
            Self::NoAccess => "no-access",
        }
    }

    fn from_sql(value: &str) -> Result<Self, CatalogError> {
        Ok(match value {
            "online" => Self::Online,
            "offline" => Self::Offline,
            "unresponsive" => Self::Unresponsive,
            "no-access" => Self::NoAccess,
            _ => return Err(CatalogError::Corrupt("volumes.state")),
        })
    }
}

/// One catalog volume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub id: VolumeId,
    /// This catalog's own stable id for the volume.
    pub uuid: String,
    pub kind: VolumeKind,
    /// The name it had when last seen (or the `/Volumes/<name>` it came
    /// from).
    pub name: String,
    /// The user's own name for it.
    pub label: Option<String>,
    pub fs_type: Option<String>,
    /// The file system's UUID (disks).
    pub volume_uuid: Option<String>,
    /// The normalised `smb://host/share` (shares).
    pub share_url: Option<String>,
    /// Other identities confirmed as this volume (another host name for the
    /// share, a new file-system UUID).
    pub aliases: Vec<String>,
    /// Identities the user said are a different volume.
    pub refused: Vec<String>,
    /// Where its folders start now, or last did.
    pub mount_path: PathBuf,
    pub state: VolumeState,
    pub last_online_unix_ms: Option<i64>,
    pub added_unix_ms: i64,
}

impl Volume {
    /// The name the UI shows: the user's label, "This Mac" for the startup
    /// disk, "share on host" for a share, otherwise the volume's name.
    pub fn display_name(&self) -> String {
        if let Some(label) = self.label.as_deref().filter(|label| !label.is_empty()) {
            return label.to_owned();
        }
        if self.kind == VolumeKind::System {
            return SYSTEM_VOLUME_NAME.to_owned();
        }
        if let Some((host, share)) = self.share_url.as_deref().and_then(share_host_and_name) {
            return format!("{share} on {host}");
        }
        self.name.clone()
    }

    /// Whether `identity` (a share URL or file-system UUID) is this volume's
    /// own or a confirmed alias.
    pub fn answers_to(&self, identity: &str) -> bool {
        self.share_url.as_deref() == Some(identity)
            || self
                .volume_uuid
                .as_deref()
                .is_some_and(|uuid| uuid.eq_ignore_ascii_case(identity))
            || self
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(identity))
    }

    /// Whether the user already said `identity` is a different volume.
    pub fn refuses(&self, identity: &str) -> bool {
        self.refused
            .iter()
            .any(|refused| refused.eq_ignore_ascii_case(identity))
    }

    /// Whether this volume has a recorded identity of its own.
    pub fn is_bound(&self) -> bool {
        self.kind == VolumeKind::System || self.volume_uuid.is_some() || self.share_url.is_some()
    }
}

/// The host and share of a normalised `scheme://host/share` URL.
pub fn share_host_and_name(url: &str) -> Option<(&str, &str)> {
    let rest = url.split_once("://")?.1;
    let (host, share) = rest.split_once('/')?;
    (!host.is_empty() && !share.is_empty()).then_some((host, share.trim_end_matches('/')))
}

/// What the volume monitor learned about a mounted volume.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VolumeIdentity {
    pub kind: Option<VolumeKind>,
    pub name: Option<String>,
    pub fs_type: Option<String>,
    pub volume_uuid: Option<String>,
    pub share_url: Option<String>,
}

/// Photo counts per volume, for the UI and `ui.inspect`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct VolumeCounts {
    pub photos: u64,
    /// Photos the last scan found gone from the (online) volume.
    pub missing: u64,
}

/// A known photo to look for on a newly mounted volume (the content probe).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeSample {
    /// The path relative to the volume's mount path.
    pub relative_path: String,
    pub byte_size: Option<u64>,
    pub fingerprint: Option<String>,
}

pub(crate) const VOLUME_COLUMNS: &str = "id, uuid, kind, name, label, fs_type, volume_uuid,
    share_url, aliases_json, refused_json, mount_path, state, last_online_unix_ms, added_unix_ms";

/// `mount` joined with a relative path, as stored in the derived `path`
/// columns. SQL twin: [`derived_path_sql`].
pub(crate) fn derive_path(mount: &str, relative: &str) -> String {
    if relative.is_empty() {
        mount.to_owned()
    } else if mount == SYSTEM_MOUNT {
        format!("/{relative}")
    } else {
        format!("{}/{relative}", mount.trim_end_matches('/'))
    }
}

/// [`derive_path`] in SQL, for the column expressions given.
pub(crate) fn derived_path_sql(mount: &str, relative: &str) -> String {
    format!(
        "CASE WHEN {relative} = '' THEN {mount} WHEN {mount} = '/' THEN '/' || {relative} \
         ELSE {mount} || '/' || {relative} END"
    )
}

/// `relative` with `name` appended (a photo or subfolder in a folder).
pub(crate) fn join_relative(relative: &str, name: &str) -> String {
    if relative.is_empty() {
        name.to_owned()
    } else {
        format!("{relative}/{name}")
    }
}

/// `path` relative to `mount`, if it is at or below it (at a component
/// boundary).
pub(crate) fn relative_to(mount: &str, path: &str) -> Option<String> {
    if mount == SYSTEM_MOUNT {
        return path
            .strip_prefix('/')
            .map(|rest| rest.trim_end_matches('/').to_owned());
    }
    let mount = mount.trim_end_matches('/');
    let rest = path.strip_prefix(mount)?;
    if rest.is_empty() {
        Some(String::new())
    } else {
        rest.strip_prefix('/')
            .map(|rest| rest.trim_end_matches('/').to_owned())
    }
}

/// The `<name>` of a path under `/Volumes/<name>`.
pub(crate) fn volumes_dir_name(path: &str) -> Option<&str> {
    let rest = path.strip_prefix(VOLUMES_DIR)?.strip_prefix('/')?;
    let name = rest.split('/').next().unwrap_or_default();
    (!name.is_empty()).then_some(name)
}

/// Exclusive text bounds containing every relative path strictly below
/// `relative` (which must not be empty).
pub(crate) fn relative_subtree_bounds(relative: &str) -> (String, String) {
    // '0' is the successor of '/'.
    (format!("{relative}/"), format!("{relative}0"))
}

fn json_list(value: &str) -> Vec<String> {
    serde_json::from_str(value).unwrap_or_default()
}

fn volume_from_row(row: &Row<'_>) -> Result<Volume, CatalogError> {
    Ok(Volume {
        id: VolumeId(row.get(0)?),
        uuid: row.get(1)?,
        kind: VolumeKind::from_sql(&row.get::<_, String>(2)?)?,
        name: row.get(3)?,
        label: row.get(4)?,
        fs_type: row.get(5)?,
        volume_uuid: row.get(6)?,
        share_url: row.get(7)?,
        aliases: json_list(&row.get::<_, String>(8)?),
        refused: json_list(&row.get::<_, String>(9)?),
        mount_path: PathBuf::from(row.get::<_, String>(10)?),
        state: VolumeState::from_sql(&row.get::<_, String>(11)?)?,
        last_online_unix_ms: row.get(12)?,
        added_unix_ms: row.get(13)?,
    })
}

pub(crate) fn all_volumes(connection: &Connection) -> Result<Vec<Volume>, CatalogError> {
    let mut statement =
        connection.prepare_cached(&format!("SELECT {VOLUME_COLUMNS} FROM volumes ORDER BY id"))?;
    let mut rows = statement.query([])?;
    let mut volumes = Vec::new();
    while let Some(row) = rows.next()? {
        volumes.push(volume_from_row(row)?);
    }
    Ok(volumes)
}

pub(crate) fn query_volume(
    connection: &Connection,
    id: VolumeId,
) -> Result<Option<Volume>, CatalogError> {
    let mut statement = connection.prepare_cached(&format!(
        "SELECT {VOLUME_COLUMNS} FROM volumes WHERE id = ?1"
    ))?;
    let mut rows = statement.query([id.0])?;
    match rows.next()? {
        Some(row) => Ok(Some(volume_from_row(row)?)),
        None => Ok(None),
    }
}

/// Where a path is in the catalog's terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Located {
    pub volume: VolumeId,
    pub mount: String,
    pub relative: String,
}

/// The volumes `path` could be on, best first: the longest mount path that
/// contains it, online volumes before others, then the oldest. The system
/// volume is always last (it contains every absolute path).
pub(crate) fn candidates(
    connection: &Connection,
    path: &str,
) -> Result<Vec<(Located, VolumeState)>, CatalogError> {
    let mut statement = connection.prepare_cached("SELECT id, mount_path, state FROM volumes")?;
    let mut rows = statement.query([])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let mount: String = row.get(1)?;
        if let Some(relative) = relative_to(&mount, path) {
            found.push((
                Located {
                    volume: VolumeId(row.get(0)?),
                    mount,
                    relative,
                },
                VolumeState::from_sql(&row.get::<_, String>(2)?)?,
            ));
        }
    }
    found.sort_by(|(left, left_state), (right, right_state)| {
        right
            .mount
            .len()
            .cmp(&left.mount.len())
            .then_with(|| {
                (*left_state != VolumeState::Online).cmp(&(*right_state != VolumeState::Online))
            })
            .then_with(|| left.volume.cmp(&right.volume))
    });
    Ok(found)
}

/// The best volume for `path`, creating a volume of kind `unknown` for a
/// `/Volumes/<name>` the catalog has none for. `reachable` says whether the
/// caller just found the path on disk: a new volume starts online if so,
/// offline otherwise (the volume monitor corrects either).
pub(crate) fn locate_or_create(
    connection: &Connection,
    path: &str,
    reachable: bool,
) -> Result<Located, CatalogError> {
    let candidates = candidates(connection, path)?;
    if let Some((best, _)) = candidates.first()
        && best.mount != SYSTEM_MOUNT
    {
        return Ok(best.clone());
    }
    if let Some(name) = volumes_dir_name(path) {
        let mount = format!("{VOLUMES_DIR}/{name}");
        let state = if reachable {
            VolumeState::Online
        } else {
            VolumeState::Offline
        };
        let id = insert_volume(
            connection,
            VolumeKind::Unknown,
            name,
            &VolumeIdentity::default(),
            &mount,
            state,
        )?;
        let relative = relative_to(&mount, path).unwrap_or_default();
        return Ok(Located {
            volume: id,
            mount,
            relative,
        });
    }
    candidates
        .into_iter()
        .next()
        .map(|(located, _)| located)
        .ok_or(CatalogError::Corrupt("volumes: no system volume"))
}

pub(crate) fn insert_volume(
    connection: &Connection,
    kind: VolumeKind,
    name: &str,
    identity: &VolumeIdentity,
    mount: &str,
    state: VolumeState,
) -> Result<VolumeId, CatalogError> {
    let now = unix_time_ms();
    connection.execute(
        "INSERT INTO volumes (
             uuid, kind, name, fs_type, volume_uuid, share_url, mount_path, state,
             last_online_unix_ms, added_unix_ms, preview_policy
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            uuid::Uuid::new_v4().to_string(),
            identity.kind.unwrap_or(kind).as_str(),
            identity.name.as_deref().unwrap_or(name),
            identity.fs_type,
            identity.volume_uuid,
            identity.share_url,
            mount,
            state.as_str(),
            (state == VolumeState::Online).then_some(now),
            now,
            // The column's default is the old one, *Selected*: drives
            // added since #526 start on *As viewed*.
            crate::PreviewPolicy::default().as_str()
        ],
    )?;
    Ok(VolumeId(connection.last_insert_rowid()))
}

/// The folder row for `(volume, relative)`, created if needed. `cache`
/// avoids a lookup per photo within one transaction.
pub(crate) fn folder_row(
    connection: &Connection,
    cache: &mut HashMap<(VolumeId, String), i64>,
    located: &Located,
) -> Result<i64, rusqlite::Error> {
    let key = (located.volume, located.relative.clone());
    if let Some(id) = cache.get(&key) {
        return Ok(*id);
    }
    connection.execute(
        "INSERT INTO folders (volume_id, relative_path, path) VALUES (?1, ?2, ?3)
         ON CONFLICT(volume_id, relative_path) DO NOTHING",
        params![
            located.volume.0,
            located.relative,
            derive_path(&located.mount, &located.relative)
        ],
    )?;
    let id = connection.query_row(
        "SELECT id FROM folders WHERE volume_id = ?1 AND relative_path = ?2",
        params![located.volume.0, located.relative],
        |row| row.get(0),
    )?;
    cache.insert(key, id);
    Ok(id)
}

/// The id of the photo at `path`, trying each candidate volume in turn.
pub(crate) fn photo_at(
    connection: &Connection,
    path: &Path,
) -> Result<Option<String>, CatalogError> {
    utf8(path)?;
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Ok(None);
    };
    let parent = path.parent().and_then(Path::to_str).unwrap_or_default();
    let mut statement = connection.prepare_cached(
        "SELECT p.id FROM photos p JOIN folders f ON f.id = p.folder_id
         WHERE f.volume_id = ?1 AND f.relative_path = ?2 AND p.file_name = ?3",
    )?;
    for (located, _) in candidates(connection, parent)? {
        if let Some(id) = statement
            .query_row(params![located.volume.0, located.relative, name], |row| {
                row.get::<_, String>(0)
            })
            .optional()?
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

pub(crate) fn root_from_row(row: &Row<'_>) -> rusqlite::Result<LibraryRoot> {
    Ok(LibraryRoot {
        id: RootId(row.get(0)?),
        path: PathBuf::from(row.get::<_, String>(1)?),
        last_opened_unix_ms: row.get(2)?,
        volume: VolumeId(row.get(3)?),
    })
}

pub(crate) const ROOT_COLUMNS: &str = "id, path, last_opened_unix_ms, volume_id";

/// Records `(volume, relative)` as a catalogued folder (or touches it) and
/// moves it to the front of the recent list.
pub(crate) fn upsert_root(
    connection: &Connection,
    located: &Located,
) -> Result<LibraryRoot, CatalogError> {
    let now = unix_time_ms();
    let path = derive_path(&located.mount, &located.relative);
    connection.execute(
        "INSERT INTO library_roots (volume_id, relative_path, path, added_unix_ms, last_opened_unix_ms)
         VALUES (?1, ?2, ?3, ?4, ?4)
         ON CONFLICT(volume_id, relative_path)
         DO UPDATE SET last_opened_unix_ms = excluded.last_opened_unix_ms",
        params![located.volume.0, located.relative, path, now],
    )?;
    folder_row(connection, &mut HashMap::new(), located)?;
    Ok(connection.query_row(
        &format!(
            "SELECT {ROOT_COLUMNS} FROM library_roots WHERE volume_id = ?1 AND relative_path = ?2"
        ),
        params![located.volume.0, located.relative],
        root_from_row,
    )?)
}

impl Library {
    /// Every volume, oldest first.
    pub fn volumes(&self) -> Result<Vec<Volume>, CatalogError> {
        all_volumes(&self.connection)
    }

    pub fn volume(&self, id: VolumeId) -> Result<Option<Volume>, CatalogError> {
        query_volume(&self.connection, id)
    }

    /// Photos and missing photos per volume (volumes without photos are
    /// absent).
    pub fn volume_counts(&self) -> Result<HashMap<VolumeId, VolumeCounts>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT f.volume_id, COUNT(*), SUM(p.availability = 'missing')
             FROM photos p JOIN folders f ON f.id = p.folder_id GROUP BY f.volume_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                VolumeId(row.get(0)?),
                VolumeCounts {
                    photos: row.get::<_, i64>(1)?.max(0) as u64,
                    missing: row.get::<_, Option<i64>>(2)?.unwrap_or(0).max(0) as u64,
                },
            ))
        })?;
        rows.collect::<Result<_, _>>().map_err(Into::into)
    }

    /// Sets a volume's state; returns whether it changed. Writes nothing
    /// else: photos follow by derivation.
    pub fn set_volume_state(
        &mut self,
        id: VolumeId,
        state: VolumeState,
    ) -> Result<bool, CatalogError> {
        let changed = self.connection.execute(
            "UPDATE volumes SET
                 last_online_unix_ms = CASE
                     WHEN state = 'online' OR ?2 = 'online' THEN ?3 ELSE last_online_unix_ms END,
                 state = ?2
             WHERE id = ?1 AND state != ?2",
            params![id.0, state.as_str(), unix_time_ms()],
        )?;
        if changed == 0 && self.volume(id)?.is_none() {
            return Err(CatalogError::UnknownVolume(id));
        }
        Ok(changed > 0)
    }

    /// Moves a volume to a new mount path, rewriting the derived paths of
    /// its catalogued folders, folders and photos in one transaction.
    /// Nothing else changes: ids, settings and culling are keyed by id.
    pub fn set_volume_mount(&mut self, id: VolumeId, mount: &Path) -> Result<bool, CatalogError> {
        let mount = utf8(mount)?.trim_end_matches('/');
        let mount = if mount.is_empty() {
            SYSTEM_MOUNT
        } else {
            mount
        };
        let transaction = self.connection.transaction()?;
        let changed = transaction.execute(
            "UPDATE volumes SET mount_path = ?2 WHERE id = ?1 AND mount_path != ?2",
            params![id.0, mount],
        )?;
        if changed > 0 {
            transaction.execute(
                &format!(
                    "UPDATE folders SET path = {} WHERE volume_id = ?1",
                    derived_path_sql("?2", "relative_path")
                ),
                params![id.0, mount],
            )?;
            transaction.execute(
                &format!(
                    "UPDATE library_roots SET path = {} WHERE volume_id = ?1",
                    derived_path_sql("?2", "relative_path")
                ),
                params![id.0, mount],
            )?;
            transaction.execute(
                "UPDATE photos SET source_path = (
                     SELECT CASE WHEN f.path = '/' THEN '/' || photos.file_name
                                 ELSE f.path || '/' || photos.file_name END
                     FROM folders f WHERE f.id = photos.folder_id)
                 WHERE folder_id IN (SELECT id FROM folders WHERE volume_id = ?1)",
                [id.0],
            )?;
        } else if query_volume(&transaction, id)?.is_none() {
            return Err(CatalogError::UnknownVolume(id));
        }
        transaction.commit()?;
        Ok(changed > 0)
    }

    /// Records what the monitor learned about a volume: its kind, name,
    /// file system and identity. Fields given as `None` keep their value.
    pub fn bind_volume(
        &mut self,
        id: VolumeId,
        identity: &VolumeIdentity,
    ) -> Result<(), CatalogError> {
        let changed = self.connection.execute(
            "UPDATE volumes SET
                 kind = COALESCE(?2, kind),
                 name = COALESCE(?3, name),
                 fs_type = COALESCE(?4, fs_type),
                 volume_uuid = COALESCE(?5, volume_uuid),
                 share_url = COALESCE(?6, share_url)
             WHERE id = ?1",
            params![
                id.0,
                identity.kind.map(VolumeKind::as_str),
                identity.name,
                identity.fs_type,
                identity.volume_uuid,
                identity.share_url
            ],
        )?;
        if changed == 0 {
            return Err(CatalogError::UnknownVolume(id));
        }
        Ok(())
    }

    /// A new volume for a mounted disk or share the catalog has not seen.
    pub fn add_volume(
        &mut self,
        identity: &VolumeIdentity,
        mount: &Path,
        state: VolumeState,
    ) -> Result<VolumeId, CatalogError> {
        let mount = utf8(mount)?;
        let name = identity.name.clone().unwrap_or_else(|| {
            Path::new(mount)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(mount)
                .to_owned()
        });
        insert_volume(
            &self.connection,
            VolumeKind::Unknown,
            &name,
            identity,
            mount,
            state,
        )
    }

    /// Remembers that `identity` is this volume too (the content-probe
    /// question was answered yes).
    pub fn add_volume_alias(&mut self, id: VolumeId, identity: &str) -> Result<(), CatalogError> {
        self.push_volume_list(id, "aliases_json", identity)
    }

    /// Remembers that `identity` is a different volume (the content-probe
    /// question was answered "Keep Separate").
    pub fn add_volume_refusal(&mut self, id: VolumeId, identity: &str) -> Result<(), CatalogError> {
        self.push_volume_list(id, "refused_json", identity)
    }

    fn push_volume_list(
        &mut self,
        id: VolumeId,
        column: &'static str,
        identity: &str,
    ) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        let current: String = transaction
            .query_row(
                &format!("SELECT {column} FROM volumes WHERE id = ?1"),
                [id.0],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(CatalogError::UnknownVolume(id))?;
        let mut list = json_list(&current);
        if !list
            .iter()
            .any(|known| known.eq_ignore_ascii_case(identity))
        {
            list.push(identity.to_owned());
        }
        let encoded = serde_json::to_string(&list)
            .map_err(|_| CatalogError::InvalidValue("volume identity"))?;
        transaction.execute(
            &format!("UPDATE volumes SET {column} = ?2 WHERE id = ?1"),
            params![id.0, encoded],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// The app's own name for a volume; `None` or empty clears it.
    pub fn rename_volume(&mut self, id: VolumeId, label: Option<&str>) -> Result<(), CatalogError> {
        let label = label.map(str::trim).filter(|label| !label.is_empty());
        let changed = self.connection.execute(
            "UPDATE volumes SET label = ?2 WHERE id = ?1",
            params![id.0, label],
        )?;
        if changed == 0 {
            return Err(CatalogError::UnknownVolume(id));
        }
        Ok(())
    }

    /// Up to `limit` of a volume's photos to look for on a newly mounted
    /// volume, spread over its folders, preferring ones with a content
    /// fingerprint. Only photos last seen present.
    pub fn probe_sample(
        &self,
        id: VolumeId,
        limit: usize,
    ) -> Result<Vec<ProbeSample>, CatalogError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let folders: Vec<(i64, String)> = {
            let mut statement = self.connection.prepare_cached(
                "SELECT f.id, f.relative_path FROM folders f
                 WHERE f.volume_id = ?1 AND EXISTS (
                     SELECT 1 FROM photos p
                     WHERE p.folder_id = f.id AND p.availability = 'online'
                       AND p.byte_size IS NOT NULL)
                 ORDER BY f.relative_path",
            )?;
            statement
                .query_map([id.0], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        if folders.is_empty() {
            return Ok(Vec::new());
        }
        let picked: Vec<&(i64, String)> = if folders.len() <= limit {
            folders.iter().collect()
        } else {
            (0..limit)
                .map(|index| &folders[index * folders.len() / limit])
                .collect()
        };
        let per_folder = limit.div_ceil(picked.len());
        let mut statement = self.connection.prepare_cached(
            "SELECT file_name, byte_size, fingerprint FROM photos
             WHERE folder_id = ?1 AND availability = 'online' AND byte_size IS NOT NULL
             ORDER BY fingerprint IS NULL, file_name LIMIT ?2",
        )?;
        let mut samples = Vec::with_capacity(limit);
        for (folder, relative) in picked {
            let rows = statement.query_map(
                params![folder, i64::try_from(per_folder).unwrap_or(i64::MAX)],
                |row| {
                    Ok(ProbeSample {
                        relative_path: join_relative(relative, &row.get::<_, String>(0)?),
                        byte_size: row.get::<_, Option<i64>>(1)?.map(|size| size.max(0) as u64),
                        fingerprint: row.get(2)?,
                    })
                },
            )?;
            for sample in rows {
                if samples.len() < limit {
                    samples.push(sample?);
                }
            }
        }
        Ok(samples)
    }

    /// Records the folder at `relative` on `volume` as a catalogued folder
    /// (or touches it). Reads only the catalog.
    pub fn add_root(
        &mut self,
        volume: VolumeId,
        relative: &str,
    ) -> Result<LibraryRoot, CatalogError> {
        let transaction = self.connection.transaction()?;
        let volume =
            query_volume(&transaction, volume)?.ok_or(CatalogError::UnknownVolume(volume))?;
        let located = Located {
            volume: volume.id,
            mount: utf8(&volume.mount_path)?.to_owned(),
            relative: relative.trim_matches('/').to_owned(),
        };
        let root = upsert_root(&transaction, &located)?;
        transaction.commit()?;
        Ok(root)
    }

    /// The catalogued folder at `path`, if any, without touching the file
    /// system: on an online volume if one has it, otherwise the most
    /// recently opened.
    pub fn find_root(&self, path: &Path) -> Result<Option<LibraryRoot>, CatalogError> {
        let text = utf8(path)?.trim_end_matches('/');
        let text = if text.is_empty() { SYSTEM_MOUNT } else { text };
        let mut statement = self.connection.prepare_cached(
            "SELECT r.id, r.path, r.last_opened_unix_ms, r.volume_id
             FROM library_roots r JOIN volumes v ON v.id = r.volume_id
             WHERE r.path = ?1
             ORDER BY v.state = 'online' DESC, r.last_opened_unix_ms DESC, r.id DESC
             LIMIT 1",
        )?;
        Ok(statement.query_row([text], root_from_row).optional()?)
    }

    /// A catalogued folder by id.
    pub fn root(&self, id: RootId) -> Result<Option<LibraryRoot>, CatalogError> {
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT {ROOT_COLUMNS} FROM library_roots WHERE id = ?1"
        ))?;
        Ok(statement
            .query_row([id.value()], root_from_row)
            .optional()?)
    }

    /// The volume and relative path the catalog would file `path` under,
    /// without creating anything: `None` only for a relative path.
    pub fn locate(&self, path: &Path) -> Result<Option<(VolumeId, String)>, CatalogError> {
        Ok(candidates(&self.connection, utf8(path)?)?
            .into_iter()
            .next()
            .map(|(located, _)| (located.volume, located.relative)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_derive_from_mount_and_relative_path() {
        assert_eq!(derive_path("/", ""), "/");
        assert_eq!(derive_path("/", "Users/someone"), "/Users/someone");
        assert_eq!(derive_path("/Volumes/photo", ""), "/Volumes/photo");
        assert_eq!(
            derive_path("/Volumes/photo", "2024/a"),
            "/Volumes/photo/2024/a"
        );
        assert_eq!(
            relative_to("/", "/Users/someone").as_deref(),
            Some("Users/someone")
        );
        assert_eq!(relative_to("/", "/").as_deref(), Some(""));
        assert_eq!(
            relative_to("/Volumes/photo", "/Volumes/photo").as_deref(),
            Some("")
        );
        assert_eq!(
            relative_to("/Volumes/photo", "/Volumes/photo/2024").as_deref(),
            Some("2024")
        );
        assert_eq!(relative_to("/Volumes/photo", "/Volumes/photo-1/2024"), None);
        assert_eq!(relative_to("/Volumes/photo", "relative"), None);
        for (mount, path) in [
            ("/", "/Users/someone/a.raf"),
            ("/Volumes/photo", "/Volumes/photo/a/b.raf"),
            ("/Volumes/photo", "/Volumes/photo"),
        ] {
            let relative = relative_to(mount, path).unwrap();
            assert_eq!(derive_path(mount, &relative), path);
        }
        assert_eq!(volumes_dir_name("/Volumes/photo/2024"), Some("photo"));
        assert_eq!(volumes_dir_name("/Volumes/photo"), Some("photo"));
        assert_eq!(volumes_dir_name("/Volumes"), None);
        assert_eq!(volumes_dir_name("/Volumes/"), None);
        assert_eq!(volumes_dir_name("/Users/someone"), None);
        let (lower, upper) = relative_subtree_bounds("2024");
        let inside = |path: &str| path > lower.as_str() && path < upper.as_str();
        assert!(inside("2024/a"));
        assert!(!inside("2024"));
        assert!(!inside("2024-old/a"));
        assert!(!inside("20240"));
    }

    #[test]
    fn share_names_read_as_share_on_host() {
        assert_eq!(
            share_host_and_name("smb://nas/photo"),
            Some(("nas", "photo"))
        );
        assert_eq!(share_host_and_name("smb://nas"), None);
    }
}
