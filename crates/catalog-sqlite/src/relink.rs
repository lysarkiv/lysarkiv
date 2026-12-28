//! Missing photos and relinking (#227, step 4).
//!
//! - **Subjects** ([`Library::relink_folder`], [`Library::relink_photos`]):
//!   the photos Find Missing Folder… or Locate… looks for, with what the
//!   plan checks (size, fingerprint, capture time).
//! - **Relink** ([`Library::relink`]): one transaction that points photo
//!   rows at their new files, keeping their ids, so everything keyed by the
//!   id (develop settings, culling, metadata edits, collections, keywords,
//!   Lightroom links, cached previews) follows. A row the destination's own
//!   scan registered for the same file is merged away. [`RelinkRecord`]
//!   holds what undo needs ([`Library::undo_relink`]).
//! - **Move detection**: a scan that indexes new files, or finds photos
//!   missing, records `move_candidates` when a missing photo and an online,
//!   work-free photo share name, size, fingerprint and capture time.
//!   [`Library::move_proposals`] groups them by folder pair; nothing is ever
//!   relinked without asking.
//! - **Remove from Catalog** ([`Library::remove_photos`]): deletes photo
//!   rows (never files) and keeps every row keyed by them, found through the
//!   schema's foreign keys, so undo restores them
//!   ([`Library::restore_removed`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};

use crate::folders::relative_within;
use crate::imports::delete_exclusions_within;
use crate::library::{Library, LibraryPhoto, PhotoFilter, RootId, utf8};
use crate::volumes::{
    VolumeId, candidates, derive_path, folder_row, join_relative, locate_or_create,
    relative_subtree_bounds, upsert_root,
};
use crate::{CatalogError, FileIdentity, PhotoId, unix_time_ms};

/// SQL saying whether photo `alias` carries work of its own: culling ever
/// recorded, develop settings, descriptive edits, collections, catalog
/// keywords, a Lightroom link, or versions other than its untouched
/// Original (#320). A row without work can be merged away.
fn has_work_sql(alias: &str) -> String {
    format!(
        "({alias}.culled_unix_ms IS NOT NULL OR {alias}.keywords_origin = 'catalog'
          OR EXISTS (SELECT 1 FROM versions wv
                     WHERE wv.photo_id = {alias}.id
                       AND (wv.id != {alias}.id OR wv.name != 'Original'
                            OR EXISTS (SELECT 1 FROM develop_state wd WHERE wd.version_id = wv.id)
                            OR EXISTS (SELECT 1 FROM collection_photos wc
                                       WHERE wc.version_id = wv.id)))
          OR EXISTS (SELECT 1 FROM photo_descriptive_edits we WHERE we.photo_id = {alias}.id)
          OR EXISTS (SELECT 1 FROM lightroom_links wl WHERE wl.photo_id = {alias}.id))"
    )
}

/// A photo a relink plan looks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelinkSubject {
    pub id: PhotoId,
    pub file_name: String,
    /// Its folder relative to the folder being relinked; `""` when it is
    /// directly in it.
    pub subfolder: String,
    pub byte_size: Option<u64>,
    pub fingerprint: Option<String>,
    /// Normalised `YYYY-MM-DDTHH:MM:SS`, when the indexer read one.
    pub capture_time: Option<String>,
}

impl RelinkSubject {
    /// Its path relative to the folder being relinked.
    pub fn relative_path(&self) -> String {
        join_relative(&self.subfolder, &self.file_name)
    }
}

/// What Find Missing Folder… or Locate… relinks: a folder and the photos
/// under it that are not present.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelinkSource {
    pub volume: VolumeId,
    /// The folder, relative to its volume.
    pub relative: String,
    /// The folder as the catalog derives it.
    pub path: PathBuf,
    /// In path order.
    pub subjects: Vec<RelinkSubject>,
}

/// A photo the catalog already has under a relink's destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationRow {
    pub id: PhotoId,
    pub identity: Option<FileIdentity>,
    pub fingerprint: Option<String>,
    pub capture_time: Option<String>,
    /// Culled, developed, edited, collected, keyworded or linked: merging
    /// it away would lose something.
    pub has_work: bool,
}

/// One photo to relink, as a plan found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelinkTarget {
    pub id: PhotoId,
    /// The file it is now.
    pub path: PathBuf,
    pub identity: FileIdentity,
    /// The verified fingerprint; `None` keeps the recorded one.
    pub fingerprint: Option<String>,
    /// The row a scan already registered for `path`, merged away.
    pub merge: Option<PhotoId>,
}

/// Rows read before a change, to be written back on undo: whole rows of
/// each table, in an order that satisfies the foreign keys.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Snapshot {
    tables: Vec<TableRows>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct TableRows {
    table: String,
    columns: Vec<String>,
    /// The columns holding photo or version ids.
    keys: Vec<(usize, Key)>,
    #[serde(with = "snapshot_values")]
    rows: Vec<Vec<Value>>,
}

/// What a key column holds: a photo id, or the id of one of a photo's
/// versions (#320), whose rows go with the photo.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
enum Key {
    Photo,
    Version,
}

mod snapshot_values {
    use rusqlite::types::Value;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    enum Stored {
        Null,
        Integer(i64),
        Real(u64),
        Text(String),
        Blob(Vec<u8>),
    }

    pub(super) fn serialize<S: Serializer>(
        rows: &[Vec<Value>],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        rows.iter()
            .map(|row| {
                row.iter()
                    .map(|cell| match cell {
                        Value::Null => Stored::Null,
                        Value::Integer(value) => Stored::Integer(*value),
                        Value::Real(value) => Stored::Real(value.to_bits()),
                        Value::Text(value) => Stored::Text(value.clone()),
                        Value::Blob(value) => Stored::Blob(value.clone()),
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
            .serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<Vec<Value>>, D::Error> {
        Vec::<Vec<Stored>>::deserialize(deserializer).map(|rows| {
            rows.into_iter()
                .map(|row| {
                    row.into_iter()
                        .map(|cell| match cell {
                            Stored::Null => Value::Null,
                            Stored::Integer(value) => Value::Integer(value),
                            Stored::Real(bits) => Value::Real(f64::from_bits(bits)),
                            Stored::Text(value) => Value::Text(value),
                            Stored::Blob(value) => Value::Blob(value),
                        })
                        .collect()
                })
                .collect()
        })
    }
}

pub(crate) fn migrate_deleted(connection: &rusqlite::Transaction<'_>) -> Result<(), CatalogError> {
    connection.execute_batch(
        "CREATE TABLE deleted_holding (
             photo_id TEXT PRIMARY KEY NOT NULL,
             files TEXT NOT NULL,
             snapshot TEXT NOT NULL
         );
         CREATE TABLE pending_holding (
             photo_id TEXT PRIMARY KEY NOT NULL,
             files TEXT NOT NULL,
             snapshot TEXT NOT NULL
         );
         CREATE TABLE permanently_deleted (photo_id TEXT PRIMARY KEY NOT NULL);",
    )?;
    Ok(())
}

impl Snapshot {
    fn extend(&mut self, other: Snapshot) {
        self.tables.extend(other.tables);
    }

    /// Keeps only the rows keyed by one of `ids` or by one of their
    /// versions.
    fn retain(&mut self, ids: &HashSet<PhotoId>) {
        let mut versions: HashSet<String> = HashSet::new();
        for rows in self.tables.iter().filter(|rows| rows.table == "versions") {
            let column = |name: &str| rows.columns.iter().position(|column| column == name);
            if let (Some(id), Some(photo)) = (column("id"), column("photo_id")) {
                for row in &rows.rows {
                    if let (Value::Text(id), Value::Text(photo)) = (&row[id], &row[photo])
                        && ids.contains(&PhotoId(photo.clone()))
                    {
                        versions.insert(id.clone());
                    }
                }
            }
        }
        for rows in &mut self.tables {
            let keys = rows.keys.clone();
            rows.rows.retain(|row| {
                keys.iter().any(|&(key, kind)| match (&row[key], kind) {
                    (Value::Text(id), Key::Photo) => ids.contains(&PhotoId(id.clone())),
                    (Value::Text(id), Key::Version) => versions.contains(id),
                    _ => false,
                })
            });
        }
        self.tables.retain(|rows| !rows.rows.is_empty());
    }

    fn row_count(&self, table: &str) -> usize {
        self.tables
            .iter()
            .filter(|rows| rows.table == table)
            .map(|rows| rows.rows.len())
            .sum()
    }
}

/// A photo's place before a relink.
#[derive(Clone, Debug, PartialEq)]
struct MovedPhoto {
    id: PhotoId,
    folder_id: i64,
    file_name: String,
    source_path: String,
    byte_size: Option<i64>,
    modified_ns: Option<i64>,
    change_token: Option<String>,
    fingerprint: Option<String>,
    availability: String,
    missing_unix_ms: Option<i64>,
    seen_scan: Option<i64>,
}

/// What [`Library::relink`] did, with what [`Library::undo_relink`] needs.
#[derive(Clone, Debug, PartialEq)]
pub struct RelinkRecord {
    /// The photos now at their new files.
    pub relinked: Vec<PhotoId>,
    /// The duplicate rows merged into them.
    pub merged: Vec<PhotoId>,
    /// Targets left alone: gone, already there, or another row at the path.
    pub skipped: usize,
    /// The destination became a catalogued folder.
    pub catalogued: Option<PathBuf>,
    moved: Vec<MovedPhoto>,
    removed: Snapshot,
    /// Folders whose missing mark was cleared, with the mark.
    folders: Vec<(i64, i64)>,
    added_root: Option<i64>,
}

/// A detected move, grouped by folder pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveProposal {
    pub from_volume: VolumeId,
    pub from_relative: String,
    /// Where the photos were, as the catalog derives it.
    pub from: PathBuf,
    pub to_volume: VolumeId,
    pub to_relative: String,
    /// Where they are now.
    pub to: PathBuf,
    /// The missing photos, in path order.
    pub photos: Vec<PhotoId>,
    /// Other folders holding twins of some of these photos, the most
    /// first: where else they could have gone.
    pub alternatives: Vec<MoveAlternative>,
}

/// Another folder a detected move's photos could have gone to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveAlternative {
    pub to_volume: VolumeId,
    pub to_relative: String,
    pub to: PathBuf,
    /// The proposal's photos with a twin there.
    pub photos: Vec<PhotoId>,
}

/// What Remove from Catalog… would lose, for its confirmation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RemovalSummary {
    pub photos: u64,
    pub culled: u64,
    pub developed: u64,
    pub edited: u64,
    pub keyworded: u64,
    /// Distinct collections holding any of them.
    pub collections: u64,
}

/// Photos removed from the catalog, with every row keyed by them.
#[derive(Clone, Debug, PartialEq)]
pub struct RemovedPhotos {
    pub photos: Vec<PhotoId>,
    /// How many of them were in the catalog.
    pub count: usize,
    /// Catalogued folders removed with them.
    pub roots: usize,
    snapshot: Snapshot,
    /// The files kept out of later scans, for undo to let in again.
    left_out: Vec<LeftOut>,
}

/// A removed photo's file, excluded so a scan does not catalogue it again
/// (#316), with the exclusion row it replaced.
#[derive(Clone, Debug, PartialEq)]
struct LeftOut {
    photo: PhotoId,
    volume: i64,
    relative: String,
    /// `(subtree, excluded, recorded_unix_ms, origin)`.
    before: Option<(bool, bool, i64, String)>,
}

/// What [`Library::restore_removed`] put back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    /// Photos back in the catalog.
    pub photos: usize,
    /// The file names of photos that could not come back, including those
    /// permanently deleted since the snapshot.
    pub conflicts: Vec<String>,
}

impl RemovedPhotos {
    /// Only `ids` of these photos, with their rows: what to put back when
    /// some of them cannot come back (a file Move to Trash moved is no
    /// longer in the Trash, #316).
    pub fn only(&self, ids: &[PhotoId]) -> RemovedPhotos {
        let keep: HashSet<PhotoId> = ids.iter().cloned().collect();
        let mut snapshot = self.snapshot.clone();
        snapshot.retain(&keep);
        RemovedPhotos {
            photos: self
                .photos
                .iter()
                .filter(|id| keep.contains(id))
                .cloned()
                .collect(),
            count: snapshot.row_count("photos"),
            roots: 0,
            snapshot,
            left_out: self
                .left_out
                .iter()
                .filter(|left| keep.contains(&left.photo))
                .cloned()
                .collect(),
        }
    }
}

/// A table and its columns holding photo or version ids.
type KeyedTable = (String, Vec<(String, Key)>);

/// The tables holding photo or version ids, found through the schema's
/// foreign keys (directly on `photos(id)` or `versions(id)`, or on a column
/// that is itself such an id), parents first: `photos` first of all, then
/// `versions`.
fn photo_tables(connection: &Connection) -> Result<Vec<KeyedTable>, CatalogError> {
    let tables: Vec<String> = connection
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             ORDER BY name",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut keys: Vec<(String, String, String, Option<String>)> = Vec::new();
    for table in &tables {
        let mut statement = connection
            .prepare("SELECT \"table\", \"from\", \"to\" FROM pragma_foreign_key_list(?1)")?;
        let rows = statement.query_map([table], |row| {
            Ok((
                table.clone(),
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (child, parent, from, to) = row?;
            keys.push((child, from, parent, to));
        }
    }
    let primary_key = |table: &str| -> Result<Option<String>, CatalogError> {
        Ok(connection
            .query_row(
                "SELECT name FROM pragma_table_info(?1) WHERE pk = 1",
                [table],
                |row| row.get(0),
            )
            .optional()?)
    };
    let mut keyed: Vec<(String, String, Key)> =
        vec![("photos".to_owned(), "id".to_owned(), Key::Photo)];
    if tables.iter().any(|table| table == "versions") {
        keyed.push(("versions".to_owned(), "id".to_owned(), Key::Version));
    }
    loop {
        let mut added = false;
        for (child, from, parent, to) in &keys {
            let to = match to {
                Some(to) => to.clone(),
                None => match primary_key(parent)? {
                    Some(key) => key,
                    None => continue,
                },
            };
            let kind = keyed
                .iter()
                .find(|(table, column, _)| table == parent && *column == to)
                .map(|(_, _, kind)| *kind);
            if let Some(kind) = kind
                && !keyed
                    .iter()
                    .any(|(table, column, _)| table == child && column == from)
            {
                keyed.push((child.clone(), from.clone(), kind));
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    let mut grouped: Vec<KeyedTable> = Vec::new();
    for (table, column, kind) in keyed {
        match grouped.iter_mut().find(|(name, _)| *name == table) {
            Some((_, columns)) => columns.push((column, kind)),
            None => grouped.push((table, vec![(column, kind)])),
        }
    }
    Ok(grouped)
}

/// Fills `temp.relink_ids` with `ids`.
fn stage_ids(connection: &Connection, ids: &[PhotoId]) -> Result<(), CatalogError> {
    connection.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS relink_ids (id TEXT PRIMARY KEY) WITHOUT ROWID;
         DELETE FROM temp.relink_ids;",
    )?;
    let mut statement =
        connection.prepare_cached("INSERT OR IGNORE INTO temp.relink_ids (id) VALUES (?1)")?;
    for id in ids {
        statement.execute([id.as_str()])?;
    }
    Ok(())
}

fn read_rows(
    connection: &Connection,
    table: &str,
    condition: &str,
    keys: &[(String, Key)],
) -> Result<TableRows, CatalogError> {
    let mut statement =
        connection.prepare(&format!("SELECT * FROM \"{table}\" WHERE {condition}"))?;
    let columns: Vec<String> = statement
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let width = columns.len();
    let keys = keys
        .iter()
        .filter_map(|(key, kind)| {
            columns
                .iter()
                .position(|column| column == key)
                .map(|position| (position, *kind))
        })
        .collect();
    let rows = statement
        .query_map([], |row| {
            (0..width)
                .map(|index| row.get::<_, Value>(index))
                .collect::<Result<Vec<_>, _>>()
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(TableRows {
        table: table.to_owned(),
        columns,
        keys,
        rows,
    })
}

/// Every row keyed by `ids`, `photos` first.
fn snapshot_photos(connection: &Connection, ids: &[PhotoId]) -> Result<Snapshot, CatalogError> {
    if ids.is_empty() {
        return Ok(Snapshot::default());
    }
    stage_ids(connection, ids)?;
    let mut snapshot = Snapshot::default();
    for (table, columns) in photo_tables(connection)? {
        let condition = columns
            .iter()
            .map(|(column, kind)| match kind {
                Key::Photo => format!("\"{column}\" IN (SELECT id FROM temp.relink_ids)"),
                Key::Version => format!(
                    "\"{column}\" IN (SELECT id FROM versions
                                     WHERE photo_id IN (SELECT id FROM temp.relink_ids))"
                ),
            })
            .collect::<Vec<_>>()
            .join(" OR ");
        let rows = read_rows(connection, &table, &condition, &columns)?;
        if !rows.rows.is_empty() {
            snapshot.tables.push(rows);
        }
    }
    Ok(snapshot)
}

/// Writes `snapshot` back, table by table. A row that no longer fits (its
/// collection was deleted since, say) is left out; a photo whose scan is
/// gone keeps no scan. A photo that cannot come back (another is
/// catalogued at its place) is reported by file name, and the rows keyed
/// by it stay out with it.
fn restore(
    connection: &Connection,
    snapshot: &Snapshot,
    originals_put_back: bool,
) -> Result<Restored, CatalogError> {
    let mut restored = Restored::default();
    let mut deleted = connection
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM permanently_deleted WHERE photo_id = ?1)")?;
    for rows in &snapshot.tables {
        let columns = rows
            .columns
            .iter()
            .map(|column| format!("\"{column}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let placeholders = (1..=rows.columns.len())
            .map(|index| format!("?{index}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut statement = connection.prepare(&format!(
            "INSERT INTO \"{}\" ({columns}) VALUES ({placeholders})",
            rows.table
        ))?;
        let seen_scan = rows.columns.iter().position(|column| column == "seen_scan");
        let file_name = rows.columns.iter().position(|column| column == "file_name");
        for row in &rows.rows {
            if rows.table == "photos"
                && let Some(&(index, _)) = rows.keys.first()
                && deleted.query_row([&row[index]], |row| row.get::<_, bool>(0))?
            {
                let name = match file_name.map(|position| &row[position]) {
                    Some(Value::Text(name)) => name.as_str(),
                    _ => "a photo",
                };
                restored
                    .conflicts
                    .push(format!("{name} (permanently deleted)"));
                continue;
            }
            let mut row = row.clone();
            if rows.table == "photos" {
                // A scan already walking may have listed the folder while
                // the photo was away (in the Trash or holding folder). Count
                // the photo as seen by the latest scan so that scan does not
                // mark it missing; the next scan checks it again.
                if let Some(position) = seen_scan {
                    row[position] = connection
                        .query_row("SELECT MAX(id) FROM scans", [], |row| {
                            row.get::<_, Option<i64>>(0)
                        })?
                        .map_or(Value::Null, Value::Integer);
                }
                if originals_put_back {
                    // A scan can also finish between the file move and the
                    // catalog removal, leaving a missing row in the snapshot.
                    for (column, value) in rows.columns.iter().zip(&mut row) {
                        match column.as_str() {
                            "availability" => *value = Value::Text("online".to_owned()),
                            "missing_unix_ms" => *value = Value::Null,
                            _ => {}
                        }
                    }
                }
            }
            let inserted = statement.execute(params_from_iter(row.iter())).is_ok();
            if rows.table != "photos" {
                continue;
            }
            if inserted {
                restored.photos += 1;
            } else {
                restored
                    .conflicts
                    .push(match file_name.map(|position| &row[position]) {
                        Some(Value::Text(name)) => name.clone(),
                        _ => "a photo".to_owned(),
                    });
            }
        }
    }
    Ok(restored)
}

/// The lowest folder holding every one of `relatives`.
fn common_folder<'a>(relatives: impl IntoIterator<Item = &'a str>) -> String {
    let mut common: Option<Vec<&str>> = None;
    for relative in relatives {
        let parts: Vec<&str> = relative
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        common = Some(match common {
            None => parts,
            Some(common) => common
                .iter()
                .zip(&parts)
                .take_while(|(left, right)| left == right)
                .map(|(left, _)| *left)
                .collect(),
        });
    }
    common.unwrap_or_default().join("/")
}

/// `relative` below `ancestor`, without it (`""` for the ancestor itself).
fn below(relative: &str, ancestor: &str) -> String {
    if ancestor.is_empty() {
        return relative.to_owned();
    }
    relative
        .strip_prefix(ancestor)
        .map(|rest| rest.trim_start_matches('/').to_owned())
        .unwrap_or_default()
}

/// How many trailing folder names `old` and `new` share.
fn shared_tail(old: &str, new: &str) -> usize {
    old.rsplit('/')
        .filter(|part| !part.is_empty())
        .zip(new.rsplit('/').filter(|part| !part.is_empty()))
        .take_while(|(left, right)| left == right)
        .count()
}

/// The parts of a move's old and new folders before the trailing
/// components they share: `Pictures/2024/Rome` and `2024/Rome` give
/// `Pictures` and `""`.
fn move_prefixes(old: &str, new: &str) -> (String, String) {
    let old_parts: Vec<&str> = old.split('/').filter(|part| !part.is_empty()).collect();
    let new_parts: Vec<&str> = new.split('/').filter(|part| !part.is_empty()).collect();
    let shared = old_parts
        .iter()
        .rev()
        .zip(new_parts.iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    (
        old_parts[..old_parts.len() - shared].join("/"),
        new_parts[..new_parts.len() - shared].join("/"),
    )
}

const SUBJECT_COLUMNS: &str = "p.id, p.file_name, f.relative_path, p.byte_size, p.fingerprint,
    m.capture_time
    FROM photos p
    JOIN folders f ON f.id = p.folder_id
    JOIN volumes v ON v.id = f.volume_id
    LEFT JOIN photo_metadata m ON m.photo_id = p.id";

/// Not present: missing when last scanned, or on a volume that is away.
const NOT_PRESENT: &str = "(p.availability = 'missing' OR v.state != 'online')";

fn volume_mount(connection: &Connection, volume: VolumeId) -> Result<String, CatalogError> {
    connection
        .query_row(
            "SELECT mount_path FROM volumes WHERE id = ?1",
            [volume.value()],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(CatalogError::UnknownVolume(volume))
}

impl Library {
    /// Find Missing Folder…'s photos: those under the folder at `relative`
    /// on `volume` (and its subfolders) that are not present.
    pub fn relink_folder(
        &self,
        volume: VolumeId,
        relative: &str,
    ) -> Result<RelinkSource, CatalogError> {
        let mount = volume_mount(&self.connection, volume)?;
        let relative = relative.trim_matches('/');
        let (lower, upper) = relative_subtree_bounds(relative);
        let mut statement = self.connection.prepare(&format!(
            "SELECT {SUBJECT_COLUMNS}
             WHERE f.volume_id = ?1
               AND (?2 = '' OR f.relative_path = ?2
                    OR (f.relative_path > ?3 AND f.relative_path < ?4))
               AND {NOT_PRESENT}
             ORDER BY f.relative_path, p.file_name"
        ))?;
        let subjects = statement
            .query_map(params![volume.value(), relative, lower, upper], |row| {
                Ok(subject_from_row(row, relative))
            })?
            .collect::<Result<Result<Vec<_>, _>, _>>()??;
        Ok(RelinkSource {
            volume,
            relative: relative.to_owned(),
            path: PathBuf::from(derive_path(&mount, relative)),
            subjects,
        })
    }

    /// Locate…'s photos: those of `ids` that are not present, relative to
    /// the lowest folder holding them all. They must share a volume.
    pub fn relink_photos(&self, ids: &[PhotoId]) -> Result<RelinkSource, CatalogError> {
        let mut places: Vec<(VolumeId, String)> = Vec::new();
        let mut rows = Vec::new();
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT f.volume_id, {NOT_PRESENT}, {SUBJECT_COLUMNS} WHERE p.id = ?1"
        ))?;
        for id in ids {
            let found = statement
                .query_row([id.as_str()], |row| {
                    let volume = VolumeId(row.get(0)?);
                    let absent: bool = row.get(1)?;
                    let relative: String = row.get(4)?;
                    Ok((volume, absent, relative))
                })
                .optional()?;
            let Some((volume, absent, relative)) = found else {
                return Err(CatalogError::UnknownPhoto(id.clone()));
            };
            places.push((volume, relative));
            if absent {
                rows.push(id.clone());
            }
        }
        let Some(volume) = places.first().map(|(volume, _)| *volume) else {
            return Err(CatalogError::InvalidValue("no photos"));
        };
        if places.iter().any(|(other, _)| *other != volume) {
            return Err(CatalogError::InvalidValue("photos on more than one volume"));
        }
        let relative = common_folder(places.iter().map(|(_, relative)| relative.as_str()));
        let mut subjects = Vec::with_capacity(rows.len());
        let mut statement = self
            .connection
            .prepare_cached(&format!("SELECT {SUBJECT_COLUMNS} WHERE p.id = ?1"))?;
        for id in rows {
            subjects.push(
                statement
                    .query_row([id.as_str()], |row| Ok(subject_from_row(row, &relative)))??,
            );
        }
        subjects.sort_by_key(RelinkSubject::relative_path);
        let mount = volume_mount(&self.connection, volume)?;
        Ok(RelinkSource {
            volume,
            path: PathBuf::from(derive_path(&mount, &relative)),
            relative,
            subjects,
        })
    }

    /// The photos the catalog has at or below `folder`, by path: what a
    /// relink to it would merge with, and the fingerprints and capture
    /// times it need not read again.
    pub fn rows_under(
        &self,
        folder: &Path,
    ) -> Result<HashMap<PathBuf, DestinationRow>, CatalogError> {
        let text = utf8(folder)?.trim_end_matches('/');
        let Some((located, _)) =
            candidates(&self.connection, if text.is_empty() { "/" } else { text })?
                .into_iter()
                .next()
        else {
            return Ok(HashMap::new());
        };
        let (lower, upper) = relative_subtree_bounds(&located.relative);
        let mut statement = self.connection.prepare(&format!(
            "SELECT p.id, p.source_path, p.byte_size, p.modified_ns, p.change_token,
                    p.fingerprint, m.capture_time, {}
             FROM photos p JOIN folders f ON f.id = p.folder_id
             LEFT JOIN photo_metadata m ON m.photo_id = p.id
             WHERE f.volume_id = ?1
               AND (?2 = '' OR f.relative_path = ?2
                    OR (f.relative_path > ?3 AND f.relative_path < ?4))",
            has_work_sql("p")
        ))?;
        let rows = statement.query_map(
            params![located.volume.value(), located.relative, lower, upper],
            |row| {
                let identity = match (
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ) {
                    (Some(size), Some(modified_ns), Some(change_token)) => Some(FileIdentity {
                        byte_size: size.max(0) as u64,
                        modified_ns,
                        change_token,
                    }),
                    _ => None,
                };
                Ok((
                    PathBuf::from(row.get::<_, String>(1)?),
                    DestinationRow {
                        id: PhotoId(row.get(0)?),
                        identity,
                        fingerprint: row.get(5)?,
                        capture_time: row.get(6)?,
                        has_work: row.get(7)?,
                    },
                ))
            },
        )?;
        rows.collect::<Result<_, _>>().map_err(Into::into)
    }

    /// Points each target's photo at its new file, in one transaction:
    /// its folder and name, file identity and fingerprint; it becomes
    /// online. Its id stays, so everything keyed by it follows. A target's
    /// `merge` row (registered at the new file by a scan) is deleted first.
    /// Old catalogued folders that were missing and are now empty are
    /// removed; `destination` becomes a catalogued folder unless it is in
    /// one already.
    pub fn relink(
        &mut self,
        targets: &[RelinkTarget],
        destination: &Path,
    ) -> Result<RelinkRecord, CatalogError> {
        let transaction = self.connection.transaction()?;
        let mut record = RelinkRecord {
            relinked: Vec::new(),
            merged: Vec::new(),
            skipped: 0,
            catalogued: None,
            moved: Vec::new(),
            removed: Snapshot::default(),
            folders: Vec::new(),
            added_root: None,
        };
        let mut folder_ids = HashMap::new();
        let mut places = HashMap::new();
        // Rows merged away are read before any is deleted (deleting one
        // takes its keyed rows with it), and kept only if merged.
        let merges: Vec<PhotoId> = targets
            .iter()
            .filter_map(|target| target.merge.clone())
            .collect();
        let mut merged_rows = snapshot_photos(&transaction, &merges)?;
        let mut old_folders: HashSet<i64> = HashSet::new();
        let mut new_folders: HashSet<i64> = HashSet::new();
        for target in targets {
            let old = transaction
                .prepare_cached(
                    "SELECT folder_id, file_name, source_path, byte_size, modified_ns,
                            change_token, fingerprint, availability, missing_unix_ms, seen_scan
                     FROM photos WHERE id = ?1",
                )?
                .query_row([target.id.as_str()], |row| {
                    Ok(MovedPhoto {
                        id: target.id.clone(),
                        folder_id: row.get(0)?,
                        file_name: row.get(1)?,
                        source_path: row.get(2)?,
                        byte_size: row.get(3)?,
                        modified_ns: row.get(4)?,
                        change_token: row.get(5)?,
                        fingerprint: row.get(6)?,
                        availability: row.get(7)?,
                        missing_unix_ms: row.get(8)?,
                        seen_scan: row.get(9)?,
                    })
                })
                .optional()?;
            let Some(old) = old else {
                record.skipped += 1;
                continue;
            };
            let text = utf8(&target.path)?;
            let (Some(parent), Some(name)) = (
                target.path.parent().and_then(Path::to_str),
                target.path.file_name().and_then(|name| name.to_str()),
            ) else {
                record.skipped += 1;
                continue;
            };
            let located = match places.get(parent) {
                Some(located) => Clone::clone(located),
                None => {
                    let located = locate_or_create(&transaction, parent, true)?;
                    places.insert(parent.to_owned(), located.clone());
                    located
                }
            };
            let folder = folder_row(&transaction, &mut folder_ids, &located)?;
            let there: Option<(String, Option<i64>)> = transaction
                .prepare_cached(
                    "SELECT id, seen_scan FROM photos WHERE folder_id = ?1 AND file_name = ?2",
                )?
                .query_row(params![folder, name], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?;
            let mut seen_scan = None;
            match there {
                None => {}
                Some((id, scan))
                    if Some(id.as_str()) == target.merge.as_ref().map(PhotoId::as_str) =>
                {
                    let id = PhotoId(id);
                    transaction
                        .prepare_cached("DELETE FROM photos WHERE id = ?1")?
                        .execute([id.as_str()])?;
                    record.merged.push(id);
                    seen_scan = scan;
                }
                Some(_) => {
                    record.skipped += 1;
                    continue;
                }
            }
            let byte_size = i64::try_from(target.identity.byte_size)
                .map_err(|_| CatalogError::InvalidValue("byte_size"))?;
            transaction
                .prepare_cached(
                    "UPDATE photos SET
                     folder_id = ?2, file_name = ?3, source_path = ?4, byte_size = ?5,
                     modified_ns = ?6, change_token = ?7, fingerprint = COALESCE(?8, fingerprint),
                     availability = 'online', missing_unix_ms = NULL, seen_scan = ?9
                 WHERE id = ?1",
                )?
                .execute(params![
                    target.id.as_str(),
                    folder,
                    name,
                    text,
                    byte_size,
                    target.identity.modified_ns,
                    target.identity.change_token,
                    target.fingerprint,
                    seen_scan
                ])?;
            old_folders.insert(old.folder_id);
            new_folders.insert(folder);
            record.relinked.push(target.id.clone());
            record.moved.push(old);
        }
        merged_rows.retain(&record.merged.iter().cloned().collect());
        // Their proposals are answered.
        stage_ids(&transaction, &record.relinked)?;
        let answered = read_rows(
            &transaction,
            "move_candidates",
            "missing_photo_id IN (SELECT id FROM temp.relink_ids)
             OR found_photo_id IN (SELECT id FROM temp.relink_ids)",
            &[],
        )?;
        transaction.execute(
            "DELETE FROM move_candidates
             WHERE missing_photo_id IN (SELECT id FROM temp.relink_ids)
                OR found_photo_id IN (SELECT id FROM temp.relink_ids)",
            [],
        )?;
        // Catalogued folders that were missing and are now empty go; their
        // scans with them.
        let gone_roots = empty_missing_roots(&transaction, &old_folders)?;
        if !gone_roots.is_empty() {
            let list = gone_roots
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            record.removed.tables.push(read_rows(
                &transaction,
                "library_roots",
                &format!("id IN ({list})"),
                &[],
            )?);
            record.removed.tables.push(read_rows(
                &transaction,
                "scans",
                &format!("root_id IN ({list})"),
                &[],
            )?);
            transaction.execute(
                &format!("DELETE FROM library_roots WHERE id IN ({list})"),
                [],
            )?;
        }
        // Restored parents first: the roots and scans, the merged rows,
        // then the answered candidates (which may name merged rows).
        record.removed.extend(merged_rows);
        if !answered.rows.is_empty() {
            record.removed.tables.push(answered);
        }
        // Missing marks: the new folders are there; old folders left empty
        // are no longer worth a badge.
        let marked: Vec<(i64, i64, i64, String)> = {
            let mut statement = transaction.prepare(
                "SELECT id, missing_unix_ms, volume_id, relative_path FROM folders
                 WHERE missing_unix_ms IS NOT NULL",
            )?;
            statement
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<Result<_, _>>()?
        };
        let touched_volumes: HashSet<i64> = {
            let mut volumes = HashSet::new();
            for folder in old_folders.iter().chain(&new_folders) {
                volumes.insert(transaction.query_row(
                    "SELECT volume_id FROM folders WHERE id = ?1",
                    [folder],
                    |row| row.get::<_, i64>(0),
                )?);
            }
            volumes
        };
        for (id, mark, volume, relative) in marked {
            let clear = new_folders.contains(&id)
                || (touched_volumes.contains(&volume)
                    && !subtree_has_photos(&transaction, VolumeId(volume), &relative)?);
            if clear {
                transaction.execute(
                    "UPDATE folders SET missing_unix_ms = NULL WHERE id = ?1",
                    [id],
                )?;
                record.folders.push((id, mark));
            }
        }
        // The destination is catalogued.
        let destination_text = utf8(destination)?;
        if !record.relinked.is_empty() {
            let located = locate_or_create(&transaction, destination_text, true)?;
            let held: bool = {
                let mut statement = transaction
                    .prepare("SELECT relative_path FROM library_roots WHERE volume_id = ?1")?;
                let roots: Vec<String> = statement
                    .query_map([located.volume.value()], |row| row.get(0))?
                    .collect::<Result<_, _>>()?;
                roots
                    .iter()
                    .any(|root| relative_within(&located.relative, root))
            };
            if !held {
                let root = upsert_root(&transaction, &located)?;
                record.added_root = Some(root.id.value());
                record.catalogued = Some(root.path);
            }
        }
        transaction.commit()?;
        Ok(record)
    }

    /// Undoes [`Self::relink`]: the photos point at their old files again
    /// (missing, as they were), merged rows and removed catalogued folders
    /// come back, and a catalogued folder the relink added goes. Returns how
    /// many photos went back.
    pub fn undo_relink(&mut self, record: &RelinkRecord) -> Result<usize, CatalogError> {
        let transaction = self.connection.transaction()?;
        if let Some(root) = record.added_root {
            transaction.execute("DELETE FROM library_roots WHERE id = ?1", [root])?;
        }
        let mut back = 0;
        for old in record.moved.iter().rev() {
            let moved = transaction
                .prepare_cached(
                    "UPDATE OR IGNORE photos SET
                     folder_id = ?2, file_name = ?3, source_path = ?4, byte_size = ?5,
                     modified_ns = ?6, change_token = ?7, fingerprint = ?8, availability = ?9,
                     missing_unix_ms = ?10,
                     seen_scan = (SELECT id FROM scans WHERE id = ?11)
                 WHERE id = ?1",
                )?
                .execute(params![
                    old.id.as_str(),
                    old.folder_id,
                    old.file_name,
                    old.source_path,
                    old.byte_size,
                    old.modified_ns,
                    old.change_token,
                    old.fingerprint,
                    old.availability,
                    old.missing_unix_ms,
                    old.seen_scan
                ])?;
            back += moved;
        }
        restore(&transaction, &record.removed, false)?;
        for (folder, mark) in &record.folders {
            transaction.execute(
                "UPDATE folders SET missing_unix_ms = ?2 WHERE id = ?1",
                params![folder, mark],
            )?;
        }
        transaction.commit()?;
        Ok(back)
    }

    /// The detected moves not yet answered, grouped by folder pair: a
    /// missing photo with an online, work-free twin (same name, size,
    /// fingerprint and capture time) somewhere else. A dismissed one is
    /// not proposed again.
    ///
    /// A missing photo with twins in several folders goes to the folder
    /// that holds the most of its old folder's missing photos (a folder
    /// moves as a whole), then to the one that keeps more of its folder
    /// names, then to a twin catalogued after it (a copy the move made,
    /// not one that sat beside it all along). The other folders are kept
    /// as the proposal's [`MoveProposal::alternatives`], so the user can
    /// choose; nothing is decided silently.
    pub fn move_proposals(&self) -> Result<Vec<MoveProposal>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT c.missing_photo_id, m.folder_id, mf.volume_id, mf.relative_path, mv.mount_path,
                    n.folder_id, nf.volume_id, nf.relative_path, nv.mount_path,
                    n.created_unix_ms > m.created_unix_ms
             FROM move_candidates c
             JOIN photos m ON m.id = c.missing_photo_id
             JOIN folders mf ON mf.id = m.folder_id
             JOIN volumes mv ON mv.id = mf.volume_id
             JOIN photos n ON n.id = c.found_photo_id
             JOIN folders nf ON nf.id = n.folder_id
             JOIN volumes nv ON nv.id = nf.volume_id
             WHERE c.dismissed_unix_ms IS NULL AND m.availability = 'missing'
               AND n.availability = 'online'
             ORDER BY mf.volume_id, mf.relative_path, m.file_name, nf.volume_id, nf.relative_path",
        )?;
        struct Twin {
            missing: String,
            old_folder: i64,
            old_volume: i64,
            old_relative: String,
            old_mount: String,
            new_folder: i64,
            new_volume: i64,
            new_relative: String,
            new_mount: String,
            newer: bool,
        }
        let twins: Vec<Twin> = statement
            .query_map([], |row| {
                Ok(Twin {
                    missing: row.get(0)?,
                    old_folder: row.get(1)?,
                    old_volume: row.get(2)?,
                    old_relative: row.get(3)?,
                    old_mount: row.get(4)?,
                    new_folder: row.get(5)?,
                    new_volume: row.get(6)?,
                    new_relative: row.get(7)?,
                    new_mount: row.get(8)?,
                    newer: row.get(9)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        // How many of an old folder's missing photos each new folder holds.
        let mut held: HashMap<(i64, i64), HashSet<&str>> = HashMap::new();
        for twin in &twins {
            held.entry((twin.old_folder, twin.new_folder))
                .or_default()
                .insert(&twin.missing);
        }
        let rank = |twin: &Twin| {
            (
                held[&(twin.old_folder, twin.new_folder)].len(),
                shared_tail(&twin.old_relative, &twin.new_relative),
                twin.newer,
            )
        };
        // Each missing photo's best twin; the rows are in path order, so a
        // tie keeps the first.
        let mut best: Vec<usize> = Vec::new();
        let mut index_of: HashMap<&str, usize> = HashMap::new();
        for (index, twin) in twins.iter().enumerate() {
            match index_of.get(twin.missing.as_str()) {
                Some(&slot) if rank(twin) <= rank(&twins[best[slot]]) => {}
                Some(&slot) => best[slot] = index,
                None => {
                    index_of.insert(&twin.missing, best.len());
                    best.push(index);
                }
            }
        }

        struct Group {
            key: (i64, String, i64, String),
            from_mount: String,
            to_mount: String,
            folders: Vec<String>,
            photos: Vec<PhotoId>,
        }
        let mut groups: Vec<Group> = Vec::new();
        for &index in &best {
            let twin = &twins[index];
            let (old_prefix, new_prefix) = move_prefixes(&twin.old_relative, &twin.new_relative);
            let key = (twin.old_volume, old_prefix, twin.new_volume, new_prefix);
            let group = match groups.iter_mut().position(|group| group.key == key) {
                Some(index) => &mut groups[index],
                None => {
                    groups.push(Group {
                        key,
                        from_mount: twin.old_mount.clone(),
                        to_mount: twin.new_mount.clone(),
                        folders: Vec::new(),
                        photos: Vec::new(),
                    });
                    groups.last_mut().expect("just pushed")
                }
            };
            if !group.folders.contains(&twin.old_relative) {
                group.folders.push(twin.old_relative.clone());
            }
            group.photos.push(PhotoId(twin.missing.clone()));
        }
        let mut proposals: Vec<MoveProposal> = groups
            .into_iter()
            .map(|group| {
                let (old_volume, old_prefix, new_volume, new_prefix) = group.key;
                let from = common_folder(group.folders.iter().map(String::as_str));
                let to = join_relative(&new_prefix, &below(&from, &old_prefix))
                    .trim_matches('/')
                    .to_owned();
                MoveProposal {
                    from_volume: VolumeId(old_volume),
                    from: PathBuf::from(derive_path(&group.from_mount, &from)),
                    from_relative: from,
                    to_volume: VolumeId(new_volume),
                    to: PathBuf::from(derive_path(&group.to_mount, &to)),
                    to_relative: to,
                    photos: group.photos,
                    alternatives: Vec::new(),
                }
            })
            .collect();
        // The other folders holding twins of each proposal's photos.
        let proposal_of: HashMap<&str, usize> = proposals
            .iter()
            .enumerate()
            .flat_map(|(index, proposal)| {
                proposal
                    .photos
                    .iter()
                    .map(move |photo| (photo.as_str(), index))
            })
            .collect();
        let mut alternatives: Vec<Vec<MoveAlternative>> = vec![Vec::new(); proposals.len()];
        for (index, twin) in twins.iter().enumerate() {
            if best[index_of[twin.missing.as_str()]] == index {
                continue;
            }
            let Some(&owner) = proposal_of.get(twin.missing.as_str()) else {
                continue;
            };
            let proposal = &proposals[owner];
            let (twin_old, twin_new) = move_prefixes(&twin.old_relative, &twin.new_relative);
            let to_relative = join_relative(&twin_new, &below(&proposal.from_relative, &twin_old))
                .trim_matches('/')
                .to_owned();
            if twin.new_volume == proposal.to_volume.value() && to_relative == proposal.to_relative
            {
                continue;
            }
            let photo = PhotoId(twin.missing.clone());
            let list = &mut alternatives[owner];
            match list.iter_mut().find(|alternative| {
                alternative.to_volume.value() == twin.new_volume
                    && alternative.to_relative == to_relative
            }) {
                // A photo's twins are adjacent rows.
                Some(alternative) => {
                    if alternative.photos.last() != Some(&photo) {
                        alternative.photos.push(photo);
                    }
                }
                None => list.push(MoveAlternative {
                    to_volume: VolumeId(twin.new_volume),
                    to: PathBuf::from(derive_path(&twin.new_mount, &to_relative)),
                    to_relative,
                    photos: vec![photo],
                }),
            }
        }
        for (proposal, mut list) in proposals.iter_mut().zip(alternatives) {
            list.sort_by(|a, b| {
                b.photos
                    .len()
                    .cmp(&a.photos.len())
                    .then_with(|| a.to.cmp(&b.to))
            });
            proposal.alternatives = list;
        }
        Ok(proposals)
    }

    /// Dismisses the detected moves of `photos`: they are not proposed
    /// again. Returns how many candidates were dismissed.
    pub fn dismiss_moves(&mut self, photos: &[PhotoId]) -> Result<usize, CatalogError> {
        let transaction = self.connection.transaction()?;
        let now = unix_time_ms();
        let mut dismissed = 0;
        {
            let mut statement = transaction.prepare_cached(
                "UPDATE move_candidates SET dismissed_unix_ms = ?2
                 WHERE missing_photo_id = ?1 AND dismissed_unix_ms IS NULL",
            )?;
            for id in photos {
                dismissed += statement.execute(params![id.as_str(), now])?;
            }
        }
        transaction.commit()?;
        Ok(dismissed)
    }

    /// Missing Photos: every photo a scan of its online volume did not
    /// find, matching `filter`, in path order (also while its volume is
    /// away again).
    pub fn missing_photos(&self, filter: &PhotoFilter) -> Result<Vec<LibraryPhoto>, CatalogError> {
        self.photos_where("p.availability = 'missing'", Vec::new(), filter)
    }

    /// How many photos Missing Photos holds.
    pub fn missing_count(&self) -> Result<u64, CatalogError> {
        let count: i64 = self
            .connection
            .prepare_cached("SELECT COUNT(*) FROM photos WHERE availability = 'missing'")?
            .query_row([], |row| row.get(0))?;
        Ok(count.max(0) as u64)
    }

    /// What removing `ids` from the catalog would lose.
    pub fn removal_summary(&self, ids: &[PhotoId]) -> Result<RemovalSummary, CatalogError> {
        stage_ids(&self.connection, ids)?;
        let count = |sql: &str| -> Result<u64, CatalogError> {
            let value: i64 = self.connection.query_row(sql, [], |row| row.get(0))?;
            Ok(value.max(0) as u64)
        };
        Ok(RemovalSummary {
            photos: count(
                "SELECT COUNT(*) FROM photos WHERE id IN (SELECT id FROM temp.relink_ids)",
            )?,
            culled: count(
                "SELECT COUNT(*) FROM photos WHERE id IN (SELECT id FROM temp.relink_ids)
                 AND (flag != 0 OR rating != 0 OR color_label != 0)",
            )?,
            developed: count(
                "SELECT COUNT(DISTINCT v.photo_id) FROM develop_state d
                 JOIN versions v ON v.id = d.version_id
                 WHERE v.photo_id IN (SELECT id FROM temp.relink_ids)",
            )?,
            edited: count(
                "SELECT COUNT(*) FROM photo_descriptive_edits
                 WHERE photo_id IN (SELECT id FROM temp.relink_ids)",
            )?,
            // Keywords adopted from the file come back with it; only the
            // catalog's own are lost.
            keyworded: count(
                "SELECT COUNT(*) FROM photos p
                 WHERE p.id IN (SELECT id FROM temp.relink_ids)
                   AND p.keywords_origin = 'catalog'
                   AND EXISTS (SELECT 1 FROM photo_keywords k WHERE k.photo_id = p.id)",
            )?,
            collections: count(
                "SELECT COUNT(DISTINCT cp.collection_id) FROM collection_photos cp
                 JOIN versions v ON v.id = cp.version_id
                 WHERE v.photo_id IN (SELECT id FROM temp.relink_ids)",
            )?,
        })
    }

    /// The catalogued folders at or below the folder at `relative` on
    /// `volume` (all of the volume's for `None`): Remove from Catalog… on a
    /// folder or volume removes them too, so a synchronisation does not
    /// bring the photos back.
    pub fn roots_within(
        &self,
        volume: VolumeId,
        relative: Option<&str>,
    ) -> Result<Vec<RootId>, CatalogError> {
        let mut statement = self
            .connection
            .prepare("SELECT id, relative_path FROM library_roots WHERE volume_id = ?1")?;
        let roots: Vec<(i64, String)> = statement
            .query_map([volume.value()], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(roots
            .into_iter()
            .filter(|(_, root)| relative.is_none_or(|relative| relative_within(root, relative)))
            .map(|(id, _)| RootId(id))
            .collect())
    }

    /// Removes `ids` (and the catalogued folders `roots`) from the catalog,
    /// never touching a file, in one transaction. Everything keyed by them
    /// goes with them and is kept in the result, for
    /// [`Self::restore_removed`]. A later scan catalogues a file still
    /// there again: for photos whose files went to the Trash (#316).
    pub fn remove_photos(
        &mut self,
        ids: &[PhotoId],
        roots: &[RootId],
    ) -> Result<RemovedPhotos, CatalogError> {
        self.remove(ids, roots, false, &[], &[])
    }

    /// Saves the file-move records and matching photo rows in the same
    /// transaction that removes the photos from the Library.
    pub fn remove_photos_into_holding(
        &mut self,
        ids: &[PhotoId],
        held: &[(PhotoId, String)],
        attempted: &[PhotoId],
    ) -> Result<RemovedPhotos, CatalogError> {
        self.remove(ids, &[], false, held, attempted)
    }

    pub fn pending_holding(&self) -> Result<Vec<(PhotoId, String)>, CatalogError> {
        Ok(self
            .connection
            .prepare("SELECT photo_id, files FROM pending_holding ORDER BY photo_id")?
            .query_map([], |row| Ok((PhotoId(row.get(0)?), row.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    pub fn record_holding_intent(
        &mut self,
        id: &PhotoId,
        files: &str,
        first: bool,
    ) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        if first {
            let snapshot = snapshot_photos(&transaction, std::slice::from_ref(id))?;
            if snapshot.row_count("photos") != 1 {
                return Err(CatalogError::InvalidValue("pending holding photo"));
            }
            let snapshot = serde_json::to_string(&snapshot)
                .map_err(|_| CatalogError::InvalidValue("deleted photo snapshot"))?;
            transaction.execute(
                "INSERT INTO pending_holding (photo_id, files, snapshot) VALUES (?1, ?2, ?3)",
                params![id.as_str(), files, snapshot],
            )?;
        } else if transaction.execute(
            "UPDATE pending_holding SET files = ?2 WHERE photo_id = ?1",
            params![id.as_str(), files],
        )? != 1
        {
            return Err(CatalogError::InvalidValue("missing holding intent"));
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn clear_holding_intent(&mut self, id: &PhotoId) -> Result<(), CatalogError> {
        self.resolve_holding_intent(id, None, false)
    }

    /// Ends an interrupted move in one transaction. Files that stayed in
    /// the holding folder become a normal holding record (`held`) using the
    /// intent's snapshot; the photo's rows go only when its original is held.
    pub fn resolve_holding_intent(
        &mut self,
        id: &PhotoId,
        held: Option<&str>,
        remove_photo: bool,
    ) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        if let Some(files) = held {
            let snapshot: String = transaction.query_row(
                "SELECT snapshot FROM pending_holding WHERE photo_id = ?1",
                [id.as_str()],
                |row| row.get(0),
            )?;
            transaction.execute(
                "INSERT INTO deleted_holding (photo_id, files, snapshot) VALUES (?1, ?2, ?3)
                 ON CONFLICT (photo_id) DO UPDATE SET files = excluded.files",
                params![id.as_str(), files, snapshot],
            )?;
        }
        if remove_photo {
            transaction.execute("DELETE FROM photos WHERE id = ?1", [id.as_str()])?;
        }
        transaction.execute(
            "DELETE FROM pending_holding WHERE photo_id = ?1",
            [id.as_str()],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn held_photos(&self) -> Result<Vec<(PhotoId, String)>, CatalogError> {
        Ok(self
            .connection
            .prepare("SELECT photo_id, files FROM deleted_holding ORDER BY photo_id")?
            .query_map([], |row| Ok((PhotoId(row.get(0)?), row.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    /// Finishes a put back or an empty operation. Keeps any files still
    /// held, and optionally restores the original's catalog rows.
    pub fn finish_held_photo(
        &mut self,
        id: &PhotoId,
        remaining: Option<&str>,
        put_back_original: bool,
        delete_original: bool,
    ) -> Result<Restored, CatalogError> {
        let transaction = self.connection.transaction()?;
        let mut restored = Restored::default();
        if put_back_original
            && !transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM photos WHERE id = ?1)",
                [id.as_str()],
                |row| row.get::<_, bool>(0),
            )?
        {
            let snapshot: String = transaction.query_row(
                "SELECT snapshot FROM deleted_holding WHERE photo_id = ?1",
                [id.as_str()],
                |row| row.get(0),
            )?;
            let snapshot = serde_json::from_str(&snapshot)
                .map_err(|_| CatalogError::Corrupt("deleted photo snapshot"))?;
            restored = restore(&transaction, &snapshot, true)?;
            if !restored.conflicts.is_empty() {
                return Ok(restored);
            }
        }
        if delete_original {
            transaction.execute(
                "INSERT OR IGNORE INTO permanently_deleted VALUES (?1)",
                [id.as_str()],
            )?;
            transaction.execute("DELETE FROM photos WHERE id = ?1", [id.as_str()])?;
        }
        match remaining {
            Some(files) => transaction.execute(
                "UPDATE deleted_holding SET files = ?2 WHERE photo_id = ?1",
                params![id.as_str(), files],
            )?,
            None => transaction.execute(
                "DELETE FROM deleted_holding WHERE photo_id = ?1",
                [id.as_str()],
            )?,
        };
        transaction.commit()?;
        Ok(restored)
    }

    pub fn remove_photos_permanently(&mut self, ids: &[PhotoId]) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        stage_ids(&transaction, ids)?;
        transaction.execute(
            "INSERT OR IGNORE INTO permanently_deleted SELECT id FROM temp.relink_ids",
            [],
        )?;
        transaction.execute(
            "DELETE FROM photos WHERE id IN (SELECT id FROM temp.relink_ids)",
            [],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// As [`Self::remove_photos`], for Remove from Catalog: the files of
    /// the photos outside `roots` stay where they are, so each is excluded
    /// from later scans (an exclusion row of its own, as an Add import
    /// leaves an unchecked photo, but marked as a removal's), until the
    /// removal is undone or Import checks it (#316). Adding or opening its
    /// folder again does not let it in.
    pub fn remove_photos_keeping_files_out(
        &mut self,
        ids: &[PhotoId],
        roots: &[RootId],
    ) -> Result<RemovedPhotos, CatalogError> {
        self.remove(ids, roots, true, &[], &[])
    }

    fn remove(
        &mut self,
        ids: &[PhotoId],
        roots: &[RootId],
        keep_out: bool,
        held: &[(PhotoId, String)],
        attempted: &[PhotoId],
    ) -> Result<RemovedPhotos, CatalogError> {
        let transaction = self.connection.transaction()?;
        let mut snapshot = Snapshot::default();
        if !roots.is_empty() {
            let list = roots
                .iter()
                .map(|root| root.value().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            snapshot.tables.push(read_rows(
                &transaction,
                "library_roots",
                &format!("id IN ({list})"),
                &[],
            )?);
            snapshot.tables.push(read_rows(
                &transaction,
                "scans",
                &format!("root_id IN ({list})"),
                &[],
            )?);
        }
        snapshot.extend(snapshot_photos(&transaction, ids)?);
        for (id, files) in held {
            let mut photo = snapshot.clone();
            photo.retain(&HashSet::from([id.clone()]));
            let photo = serde_json::to_string(&photo)
                .map_err(|_| CatalogError::InvalidValue("deleted photo snapshot"))?;
            transaction.execute(
                "INSERT INTO deleted_holding (photo_id, files, snapshot) VALUES (?1, ?2, ?3)
                 ON CONFLICT (photo_id) DO UPDATE SET files = excluded.files, snapshot = excluded.snapshot",
                params![id.as_str(), files, photo],
            )?;
        }
        for id in attempted {
            transaction.execute(
                "DELETE FROM pending_holding WHERE photo_id = ?1",
                [id.as_str()],
            )?;
        }
        stage_ids(&transaction, ids)?;
        let mut places: Vec<(PhotoId, i64, String)> = Vec::new();
        if keep_out {
            let mut statement = transaction.prepare(
                "SELECT p.id, f.volume_id, f.relative_path, p.file_name
                 FROM photos p JOIN folders f ON f.id = p.folder_id
                 WHERE p.id IN (SELECT id FROM temp.relink_ids)",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    PhotoId(row.get(0)?),
                    row.get::<_, i64>(1)?,
                    join_relative(&row.get::<_, String>(2)?, &row.get::<_, String>(3)?),
                ))
            })?;
            places = rows.collect::<Result<_, _>>()?;
        }
        transaction.execute(
            "DELETE FROM photos WHERE id IN (SELECT id FROM temp.relink_ids)",
            [],
        )?;
        let mut removed_roots: Vec<(i64, String)> = Vec::new();
        for root in roots {
            // What an Add import left out there goes too: added again, the
            // folder brings in everything.
            let place: Option<(i64, String)> = transaction
                .query_row(
                    "SELECT volume_id, relative_path FROM library_roots WHERE id = ?1",
                    [root.value()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((volume, relative)) = place {
                let quoted = |text: &str| format!("'{}'", text.replace('\'', "''"));
                let within = if relative.is_empty() {
                    format!("volume_id = {volume}")
                } else {
                    let (lower, upper) = relative_subtree_bounds(&relative);
                    format!(
                        "volume_id = {volume} AND (relative_path = {} \
                         OR (relative_path > {} AND relative_path < {}))",
                        quoted(&relative),
                        quoted(&lower),
                        quoted(&upper)
                    )
                };
                // Removed photos' files stay out (their rows stay).
                let within = format!("{within} AND origin = 'import'");
                snapshot
                    .tables
                    .push(read_rows(&transaction, "import_excluded", &within, &[])?);
                delete_exclusions_within(&transaction, VolumeId(volume), &relative)?;
                removed_roots.push((volume, relative));
            }
            transaction.execute("DELETE FROM library_roots WHERE id = ?1", [root.value()])?;
        }
        // A photo inside a removed catalogued folder needs no exclusion:
        // nothing scans there any more.
        let now = unix_time_ms();
        let mut left_out = Vec::new();
        for (photo, volume, relative) in places {
            if removed_roots.iter().any(|(root_volume, root)| {
                *root_volume == volume && relative_within(&relative, root)
            }) {
                continue;
            }
            let before = transaction
                .query_row(
                    "SELECT subtree, excluded, recorded_unix_ms, origin FROM import_excluded
                     WHERE volume_id = ?1 AND relative_path = ?2",
                    params![volume, relative],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            transaction.execute(
                "INSERT OR REPLACE INTO import_excluded
                     (volume_id, relative_path, subtree, excluded, recorded_unix_ms, origin)
                 VALUES (?1, ?2, 0, 1, ?3, 'removal')",
                params![volume, relative, now],
            )?;
            left_out.push(LeftOut {
                photo,
                volume,
                relative,
                before,
            });
        }
        let count = snapshot.row_count("photos");
        transaction.commit()?;
        Ok(RemovedPhotos {
            photos: ids.to_vec(),
            count,
            roots: roots.len(),
            snapshot,
            left_out,
        })
    }

    /// Puts photos removed by [`Self::remove_photos`] back, with
    /// everything keyed by them, and lets their files in again. Says how
    /// many came back, and which could not.
    pub fn restore_removed(&mut self, removed: &RemovedPhotos) -> Result<Restored, CatalogError> {
        self.restore_removal(removed, false)
    }

    /// Restores the catalog rows of photos whose original files were put
    /// back from Trash or a share's holding folder.
    pub fn restore_trashed(&mut self, removed: &RemovedPhotos) -> Result<Restored, CatalogError> {
        self.restore_removal(removed, true)
    }

    fn restore_removal(
        &mut self,
        removed: &RemovedPhotos,
        originals_put_back: bool,
    ) -> Result<Restored, CatalogError> {
        let transaction = self.connection.transaction()?;
        for left in &removed.left_out {
            transaction.execute(
                "DELETE FROM import_excluded WHERE volume_id = ?1 AND relative_path = ?2",
                params![left.volume, left.relative],
            )?;
            if let Some((subtree, excluded, recorded, origin)) = &left.before {
                transaction.execute(
                    "INSERT INTO import_excluded
                         (volume_id, relative_path, subtree, excluded, recorded_unix_ms, origin)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        left.volume,
                        left.relative,
                        subtree,
                        excluded,
                        recorded,
                        origin
                    ],
                )?;
            }
        }
        let restored = restore(&transaction, &removed.snapshot, originals_put_back)?;
        transaction.commit()?;
        Ok(restored)
    }
}

fn subject_from_row(row: &rusqlite::Row<'_>, folder: &str) -> Result<RelinkSubject, CatalogError> {
    let relative: String = row.get(2)?;
    Ok(RelinkSubject {
        id: PhotoId(row.get(0)?),
        file_name: row.get(1)?,
        subfolder: below(&relative, folder),
        byte_size: row.get::<_, Option<i64>>(3)?.map(|size| size.max(0) as u64),
        fingerprint: row.get(4)?,
        capture_time: row.get(5)?,
    })
}

/// Whether any photo is at or below `relative` on `volume`.
pub(crate) fn subtree_has_photos(
    connection: &Connection,
    volume: VolumeId,
    relative: &str,
) -> Result<bool, CatalogError> {
    let (lower, upper) = relative_subtree_bounds(relative);
    Ok(connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM photos p JOIN folders f ON f.id = p.folder_id
         WHERE f.volume_id = ?1
           AND (?2 = '' OR f.relative_path = ?2
                OR (f.relative_path > ?3 AND f.relative_path < ?4)))",
        params![volume.value(), relative, lower, upper],
        |row| row.get(0),
    )?)
}

/// The catalogued folders holding any of `folders` whose own folder was
/// missing when last scanned and that hold no photo now.
fn empty_missing_roots(
    connection: &Connection,
    folders: &HashSet<i64>,
) -> Result<Vec<i64>, CatalogError> {
    let mut places = Vec::new();
    for folder in folders {
        places.push(connection.query_row(
            "SELECT volume_id, relative_path FROM folders WHERE id = ?1",
            [folder],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )?);
    }
    let mut statement = connection.prepare(
        "SELECT r.id, r.volume_id, r.relative_path FROM library_roots r
         JOIN folders f ON f.volume_id = r.volume_id AND f.relative_path = r.relative_path
         WHERE f.missing_unix_ms IS NOT NULL",
    )?;
    let roots: Vec<(i64, i64, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut gone = Vec::new();
    for (id, volume, relative) in roots {
        if places.iter().any(|(place_volume, place)| {
            *place_volume == volume && relative_within(place, &relative)
        }) && !subtree_has_photos(connection, VolumeId(volume), &relative)?
        {
            gone.push(id);
        }
    }
    Ok(gone)
}

/// Records move candidates for photos just indexed (`found`): missing
/// photos elsewhere with the same name, size and fingerprint, and the same
/// capture time when both are known, if the indexed photo is online and
/// carries no work of its own.
pub(crate) fn detect_found(connection: &Connection, found: &[PhotoId]) -> Result<(), CatalogError> {
    if found.is_empty() {
        return Ok(());
    }
    let mut statement = connection.prepare_cached(&format!(
        "INSERT INTO move_candidates (missing_photo_id, found_photo_id, detected_unix_ms)
         SELECT m.id, n.id, ?2 FROM photos n
         JOIN folders nf ON nf.id = n.folder_id
         JOIN volumes nv ON nv.id = nf.volume_id
         JOIN photos m ON m.file_name = n.file_name AND m.byte_size = n.byte_size
         LEFT JOIN photo_metadata nm ON nm.photo_id = n.id
         LEFT JOIN photo_metadata mm ON mm.photo_id = m.id
         WHERE n.id = ?1 AND n.availability = 'online' AND nv.state = 'online'
           AND n.fingerprint IS NOT NULL AND m.id != n.id AND m.availability = 'missing'
           AND m.fingerprint = n.fingerprint
           AND (nm.capture_time IS NULL OR mm.capture_time IS NULL
                OR nm.capture_time = mm.capture_time)
           AND NOT {}
         ON CONFLICT DO NOTHING",
        has_work_sql("n")
    ))?;
    let now = unix_time_ms();
    for id in found {
        statement.execute(params![id.as_str(), now])?;
    }
    Ok(())
}

/// Records move candidates for photos that just went missing: online,
/// work-free photos elsewhere with the same name, size and fingerprint
/// (and capture time, when both are known).
pub(crate) fn detect_missing(
    connection: &Connection,
    missing: &[String],
) -> Result<(), CatalogError> {
    if missing.is_empty() {
        return Ok(());
    }
    let mut statement = connection.prepare_cached(&format!(
        "INSERT INTO move_candidates (missing_photo_id, found_photo_id, detected_unix_ms)
         SELECT m.id, n.id, ?2 FROM photos m
         JOIN photos n ON n.file_name = m.file_name AND n.byte_size = m.byte_size
         JOIN folders nf ON nf.id = n.folder_id
         JOIN volumes nv ON nv.id = nf.volume_id
         LEFT JOIN photo_metadata nm ON nm.photo_id = n.id
         LEFT JOIN photo_metadata mm ON mm.photo_id = m.id
         WHERE m.id = ?1 AND m.availability = 'missing' AND m.fingerprint IS NOT NULL
           AND n.id != m.id AND n.availability = 'online' AND nv.state = 'online'
           AND n.fingerprint = m.fingerprint
           AND (nm.capture_time IS NULL OR mm.capture_time IS NULL
                OR nm.capture_time = mm.capture_time)
           AND NOT {}
         ON CONFLICT DO NOTHING",
        has_work_sql("n")
    ))?;
    let now = unix_time_ms();
    for id in missing {
        statement.execute(params![id, now])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_strips_the_trailing_folders_both_sides_share() {
        assert_eq!(
            move_prefixes("Pictures/2024/Rome", "2024/Rome"),
            ("Pictures".to_owned(), String::new())
        );
        assert_eq!(
            move_prefixes("Users/someone/Trip/Day 2", "photos/Trip/Day 2"),
            ("Users/someone".to_owned(), "photos".to_owned())
        );
        assert_eq!(
            move_prefixes("Trip/Day 2", "Flat"),
            ("Trip/Day 2".to_owned(), "Flat".to_owned())
        );
    }

    #[test]
    fn the_common_folder_is_at_component_boundaries() {
        assert_eq!(common_folder(["a/b/c", "a/b/d"]), "a/b");
        assert_eq!(common_folder(["a/bc", "a/b"]), "a");
        assert_eq!(common_folder(["a"]), "a");
        assert_eq!(common_folder(["a", "b"]), "");
        assert_eq!(below("a/b/c", "a"), "b/c");
        assert_eq!(below("a", "a"), "");
        assert_eq!(below("a/b", ""), "a/b");
    }
}
