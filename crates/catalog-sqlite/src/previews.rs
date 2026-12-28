//! Offline previews (#227, step 3): which photos on a network or external
//! volume get a large preview, which of those are kept whatever the budget,
//! and the catalog's record of each preview. Photos on this Mac's own
//! disks get one too (#441), under [`LocalPreviews`] rather than a
//! volume's policy: the same store, budget and records.
//!
//! - **The policy.** Each volume has a [`PreviewPolicy`] and, for
//!   *Selected*, [`PreviewRules`]. Folders carry Available Offline
//!   ([`OfflineMark::Pin`]) and Not Offline ([`OfflineMark::Exclude`]);
//!   the nearest marked folder decides for everything below it. A
//!   collection (or a set, for every collection below it) marked offline
//!   pins its photos whatever the volume or folder says.
//! - **Pinned or not** is never stored: [`need_for`] derives it from the
//!   policy, the marks and the photo's culling, each time the background
//!   pass plans ([`Library::preview_candidates`]). So unpicking a photo or
//!   switching a volume back from *All* unpins at once and deletes nothing.
//! - **The record.** A preview is a `preview_cache` row of kind `preview`
//!   with its [`Storage`], when it was last shown (for the budget's
//!   least-recently-shown eviction) and whether a developed one is stale.
//!
//! Previews belong to a version (#320); the calls here that take a photo
//! act on its current version, except that forgetting or moving a file by
//! its cache key finds it on any of the photo's versions.
//!
//! This module reads and writes only the catalog; making, moving and
//! evicting the files is `library-index`'s background pass.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use crate::library::{CacheEntry, Flag, PreviewKind, PreviewOrigin, Storage, query_photo};
use crate::versions::{CURRENT, VERSIONS};
use crate::volumes::{VolumeId, derive_path, photo_at};
use crate::{CatalogError, CollectionId, Library, LibraryPhoto, PhotoId, VersionId, unix_time_ms};

/// The budget for previews that are not pinned (decision 13): about 25,000
/// previews at 0.8 MB.
pub const DEFAULT_PREVIEW_BUDGET: u64 = 20_000_000_000;
/// A budget with no limit (#441): unpinned previews are never evicted.
pub const UNLIMITED_PREVIEW_BUDGET: u64 = u64::MAX;
const BUDGET_KEY: &str = "previews.budget_bytes";
const THUMBNAILS_KEY: &str = "previews.thumbnails";
const LOCAL_KEY: &str = "previews.local";

/// Which photos on this Mac's own disks get a stored preview (#441,
/// Settings ▸ Previews). None is ever pinned: they all count against the
/// budget.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum LocalPreviews {
    Off,
    /// Photos shown large, as [`PreviewPolicy::Viewed`].
    #[default]
    Viewed,
    /// Every photo, made in the background while the budget has room.
    All,
}

impl LocalPreviews {
    pub const ALL: [Self; 3] = [Self::Off, Self::Viewed, Self::All];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Viewed => "viewed",
            Self::All => "all",
        }
    }

    /// What Settings calls it.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Viewed => "Photos I've viewed",
            Self::All => "All photos",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|local| local.as_str() == value)
    }

    /// What a local photo's preview is for.
    pub const fn need(self) -> PreviewNeed {
        match self {
            Self::Off => PreviewNeed::Never,
            Self::Viewed => PreviewNeed::Viewed,
            Self::All => PreviewNeed::Wanted,
        }
    }
}

/// Which photos on a volume get an offline preview.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum PreviewPolicy {
    /// Thumbnails only.
    None,
    /// Photos shown large (the Loupe, Compare, Survey, Develop), within
    /// the budget. The default for every drive since #526: library v21
    /// moves a drive still on the old trial default (*Selected*, its rules
    /// never changed) here.
    #[default]
    Viewed,
    /// As viewed, plus every photo the volume's rules pin.
    Selected,
    /// Every photo, pinned.
    All,
}

impl PreviewPolicy {
    pub const ALL: [Self; 4] = [Self::None, Self::Viewed, Self::Selected, Self::All];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Viewed => "viewed",
            Self::Selected => "selected",
            Self::All => "all",
        }
    }

    /// What the UI calls it.
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Viewed => "As viewed",
            Self::Selected => "Selected",
            Self::All => "All",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|policy| policy.as_str() == value)
    }
}

/// The rules for [`PreviewPolicy::Selected`]: a photo qualifies if any
/// rule that is on matches it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PreviewRules {
    /// Picked photos (on by default).
    pub picked: bool,
    /// Rated at least this many stars (off by default; 3 when turned on).
    pub min_rating: Option<u8>,
    /// Captured in the last this many months (off by default).
    pub recent_months: Option<u32>,
    /// In any collection, the Quick Collection aside (off by default).
    pub in_collection: bool,
}

impl Default for PreviewRules {
    fn default() -> Self {
        Self {
            picked: true,
            min_rating: None,
            recent_months: None,
            in_collection: false,
        }
    }
}

impl PreviewRules {
    /// The stored form, `{"picked":true,"rating":3,"months":12,"collection":false}`.
    pub fn encode(&self) -> String {
        serde_json::json!({
            "picked": self.picked,
            "rating": self.min_rating,
            "months": self.recent_months,
            "collection": self.in_collection,
        })
        .to_string()
    }

    /// Reads the stored form; anything missing is off, and a document that
    /// cannot be read is the default.
    pub fn decode(json: &str) -> Self {
        let Ok(serde_json::Value::Object(value)) = serde_json::from_str(json) else {
            return Self::default();
        };
        let flag = |name: &str| value.get(name).and_then(serde_json::Value::as_bool);
        let number = |name: &str| value.get(name).and_then(serde_json::Value::as_u64);
        Self {
            picked: flag("picked").unwrap_or(false),
            min_rating: number("rating")
                .and_then(|rating| u8::try_from(rating).ok())
                .filter(|rating| (1..=5).contains(rating)),
            recent_months: number("months")
                .and_then(|months| u32::try_from(months).ok())
                .filter(|months| *months > 0),
            in_collection: flag("collection").unwrap_or(false),
        }
    }

    /// Whether any rule that is on matches `facts`. `cutoff` is the
    /// capture-time text the recent rule compares with ([`months_before`]).
    pub fn qualifies(&self, facts: &PhotoFacts<'_>, cutoff: Option<&str>) -> bool {
        (self.picked && facts.flag == Flag::Picked)
            || self.min_rating.is_some_and(|rating| facts.rating >= rating)
            || (self.recent_months.is_some()
                && cutoff
                    .zip(facts.capture_time)
                    .is_some_and(|(cutoff, captured)| captured >= cutoff))
            || (self.in_collection && facts.in_collection)
    }
}

/// Available Offline or Not Offline on a folder (with its subfolders).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OfflineMark {
    Pin,
    Exclude,
}

impl OfflineMark {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pin => "pin",
            Self::Exclude => "exclude",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pin" => Some(Self::Pin),
            "exclude" => Some(Self::Exclude),
            _ => None,
        }
    }
}

/// Where thumbnails of photos on network and external volumes are kept
/// (decision 14, a trial).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ThumbnailKeeping {
    /// In the durable store, whatever the policy.
    #[default]
    Durable,
    /// Moved back to the purgeable cache.
    Cache,
}

impl ThumbnailKeeping {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Durable => "durable",
            Self::Cache => "cache",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "durable" => Some(Self::Durable),
            "cache" => Some(Self::Cache),
            _ => None,
        }
    }
}

/// What a photo's offline preview is for.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PreviewNeed {
    /// Required by *All*, a rule or an Available Offline mark: made in the
    /// background and never evicted.
    Pinned,
    /// Made when the photo is shown large, and kept within the budget.
    Viewed,
    /// Made in the background while the budget has room, and kept within
    /// it (a photo on this Mac under [`LocalPreviews::All`]).
    Wanted,
    /// None is made (policy *None*, or Not Offline). One made before stays
    /// under the budget like a viewed one.
    Never,
}

impl PreviewNeed {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pinned => "pinned",
            Self::Viewed => "viewed",
            Self::Wanted => "wanted",
            Self::Never => "never",
        }
    }
}

/// A volume's policy and rules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VolumePreviews {
    pub volume: VolumeId,
    pub policy: PreviewPolicy,
    pub rules: PreviewRules,
}

/// What [`need_for`] looks at for one photo.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PhotoFacts<'a> {
    pub flag: Flag,
    pub rating: u8,
    /// Camera-local `YYYY-MM-DDTHH:MM:SS`.
    pub capture_time: Option<&'a str>,
    /// In a collection (not the Quick Collection).
    pub in_collection: bool,
    /// In a collection, or under a set, marked Available Offline.
    pub in_offline_collection: bool,
    /// The nearest marked folder's mark at or above its folder.
    pub folder_mark: Option<OfflineMark>,
}

/// Decides what a photo's preview is for: an offline collection pins it;
/// otherwise the nearest folder mark decides; otherwise the volume's
/// policy (and for *Selected*, its rules).
pub fn need_for(
    policy: PreviewPolicy,
    rules: &PreviewRules,
    facts: &PhotoFacts<'_>,
    cutoff: Option<&str>,
) -> PreviewNeed {
    if facts.in_offline_collection {
        return PreviewNeed::Pinned;
    }
    match facts.folder_mark {
        Some(OfflineMark::Pin) => return PreviewNeed::Pinned,
        Some(OfflineMark::Exclude) => return PreviewNeed::Never,
        None => {}
    }
    match policy {
        PreviewPolicy::None => PreviewNeed::Never,
        PreviewPolicy::Viewed => PreviewNeed::Viewed,
        PreviewPolicy::All => PreviewNeed::Pinned,
        PreviewPolicy::Selected if rules.qualifies(facts, cutoff) => PreviewNeed::Pinned,
        PreviewPolicy::Selected => PreviewNeed::Viewed,
    }
}

/// The capture-time text `months` calendar months before `now_ms` (UTC),
/// at midnight: photos captured at or after it are recent.
pub fn months_before(now_ms: i64, months: u32) -> String {
    let days = now_ms.div_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let total = year * 12 + i64::from(month) - 1 - i64::from(months);
    let (year, month) = (total.div_euclid(12), total.rem_euclid(12) as u32 + 1);
    let day = day.min(days_in_month(year, month));
    format!("{year:04}-{month:02}-{day:02}T00:00:00")
}

/// The proleptic Gregorian date of a day count since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted + 2) / 5 + 1) as u32;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// A photo's preview record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredPreview {
    pub entry: CacheEntry,
    pub created_unix_ms: i64,
    pub last_shown_unix_ms: Option<i64>,
    /// A developed preview whose settings changed since it was rendered.
    pub stale: bool,
}

impl StoredPreview {
    /// When it was last shown, or made if never shown: the eviction order.
    pub fn last_used_unix_ms(&self) -> i64 {
        self.last_shown_unix_ms.unwrap_or(self.created_unix_ms)
    }
}

/// One photo on a volume, as the background pass plans it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewCandidate {
    pub id: PhotoId,
    pub version: VersionId,
    /// Derived from its volume's current mount path.
    pub path: PathBuf,
    pub fingerprint: Option<String>,
    /// The original's size, for the cost of reading it.
    pub byte_size: Option<u64>,
    pub indexed: bool,
    /// Whether it has develop settings (its preview may be developed).
    pub has_develop_state: bool,
    pub need: PreviewNeed,
    /// Whether it would be pinned under each of [`PreviewPolicy::ALL`]
    /// (with the volume's rules and the marks): the cost of each choice.
    pub pinned_under: [bool; 4],
    pub preview: Option<StoredPreview>,
    pub thumbnail: Option<CacheEntry>,
    /// Its camera, once indexed: what its camera profile (#254) resolves
    /// for, so its developed preview's key names the profile file.
    pub make: Option<String>,
    pub model: Option<String>,
}

/// A volume's previews and durable thumbnails.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PreviewUsage {
    pub previews: u64,
    pub preview_bytes: u64,
    pub stale: u64,
    /// Thumbnails in the durable store.
    pub durable_thumbnails: u64,
    pub durable_thumbnail_bytes: u64,
    /// Thumbnails still in the purgeable cache.
    pub cached_thumbnails: u64,
}

/// A set of photos to discard previews of.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PreviewScope {
    Volume(VolumeId),
    /// A folder (relative to its volume) and its subfolders.
    Folder(VolumeId, String),
    /// A collection, or a set and every collection below it.
    Collection(CollectionId),
}

impl Library {
    /// Every volume's policy and rules.
    pub fn volume_previews(&self) -> Result<Vec<VolumePreviews>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, preview_policy, preview_rules_json FROM volumes ORDER BY id",
        )?;
        let mut rows = statement.query([])?;
        let mut volumes = Vec::new();
        while let Some(row) = rows.next()? {
            volumes.push(VolumePreviews {
                volume: VolumeId(row.get(0)?),
                policy: PreviewPolicy::parse(&row.get::<_, String>(1)?)
                    .ok_or(CatalogError::Corrupt("volumes.preview_policy"))?,
                rules: PreviewRules::decode(&row.get::<_, String>(2)?),
            });
        }
        Ok(volumes)
    }

    /// Sets a volume's policy, and its rules when given.
    pub fn set_preview_policy(
        &mut self,
        volume: VolumeId,
        policy: PreviewPolicy,
        rules: Option<&PreviewRules>,
    ) -> Result<(), CatalogError> {
        let changed = match rules {
            Some(rules) => self.connection.execute(
                "UPDATE volumes SET preview_policy = ?2, preview_rules_json = ?3 WHERE id = ?1",
                params![volume.0, policy.as_str(), rules.encode()],
            )?,
            None => self.connection.execute(
                "UPDATE volumes SET preview_policy = ?2 WHERE id = ?1",
                params![volume.0, policy.as_str()],
            )?,
        };
        if changed == 0 {
            return Err(CatalogError::UnknownVolume(volume));
        }
        Ok(())
    }

    pub(crate) fn library_setting(&self, key: &str) -> Result<Option<String>, CatalogError> {
        Ok(self
            .connection
            .prepare_cached("SELECT value FROM library_settings WHERE key = ?1")?
            .query_row([key], |row| row.get(0))
            .optional()?)
    }

    pub(crate) fn set_library_setting(
        &mut self,
        key: &str,
        value: &str,
    ) -> Result<(), CatalogError> {
        self.connection.execute(
            "INSERT INTO library_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// The budget for unpinned previews, in bytes;
    /// [`UNLIMITED_PREVIEW_BUDGET`] for no limit.
    pub fn preview_budget(&self) -> Result<u64, CatalogError> {
        Ok(self
            .library_setting(BUDGET_KEY)?
            .and_then(|value| value.parse().ok())
            .unwrap_or(DEFAULT_PREVIEW_BUDGET))
    }

    pub fn set_preview_budget(&mut self, bytes: u64) -> Result<(), CatalogError> {
        self.set_library_setting(BUDGET_KEY, &bytes.to_string())
    }

    /// Which photos on this Mac's own disks get a stored preview (#441).
    pub fn local_previews(&self) -> Result<LocalPreviews, CatalogError> {
        Ok(self
            .library_setting(LOCAL_KEY)?
            .and_then(|value| LocalPreviews::parse(&value))
            .unwrap_or_default())
    }

    pub fn set_local_previews(&mut self, local: LocalPreviews) -> Result<(), CatalogError> {
        self.set_library_setting(LOCAL_KEY, local.as_str())
    }

    /// Where thumbnails of network and external photos are kept.
    pub fn thumbnail_keeping(&self) -> Result<ThumbnailKeeping, CatalogError> {
        Ok(self
            .library_setting(THUMBNAILS_KEY)?
            .and_then(|value| ThumbnailKeeping::parse(&value))
            .unwrap_or_default())
    }

    pub fn set_thumbnail_keeping(&mut self, keeping: ThumbnailKeeping) -> Result<(), CatalogError> {
        self.set_library_setting(THUMBNAILS_KEY, keeping.as_str())
    }

    /// Every folder mark: volume, path relative to it, mark.
    pub fn folder_marks(&self) -> Result<Vec<(VolumeId, String, OfflineMark)>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT volume_id, relative_path, offline FROM folders
             WHERE offline IS NOT NULL ORDER BY volume_id, relative_path",
        )?;
        let mut rows = statement.query([])?;
        let mut marks = Vec::new();
        while let Some(row) = rows.next()? {
            let mark = OfflineMark::parse(&row.get::<_, String>(2)?)
                .ok_or(CatalogError::Corrupt("folders.offline"))?;
            marks.push((VolumeId(row.get(0)?), row.get(1)?, mark));
        }
        Ok(marks)
    }

    /// Marks a folder (relative to its volume; `""` is the volume's top)
    /// Available Offline or Not Offline, or clears its mark (`None`: as its
    /// parent). The folder row is created if no photo made one yet.
    pub fn set_folder_offline(
        &mut self,
        volume: VolumeId,
        relative: &str,
        mark: Option<OfflineMark>,
    ) -> Result<(), CatalogError> {
        let relative = relative.trim_matches('/');
        let transaction = self.connection.transaction()?;
        let mount: String = transaction
            .query_row(
                "SELECT mount_path FROM volumes WHERE id = ?1",
                [volume.0],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(CatalogError::UnknownVolume(volume))?;
        if mark.is_some() {
            transaction.execute(
                "INSERT INTO folders (volume_id, relative_path, path) VALUES (?1, ?2, ?3)
                 ON CONFLICT(volume_id, relative_path) DO NOTHING",
                params![volume.0, relative, derive_path(&mount, relative)],
            )?;
        }
        transaction.execute(
            "UPDATE folders SET offline = ?3 WHERE volume_id = ?1 AND relative_path = ?2",
            params![volume.0, relative, mark.map(OfflineMark::as_str)],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// The collections and sets marked Available Offline.
    pub fn offline_collections(&self) -> Result<HashSet<CollectionId>, CatalogError> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT id FROM collections WHERE offline = 1")?;
        let ids = statement
            .query_map([], |row| row.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ids.into_iter().map(CollectionId::from_catalog).collect())
    }

    /// Marks a collection (or a set, for every collection below it)
    /// Available Offline, or clears the mark.
    pub fn set_collection_offline(
        &mut self,
        id: CollectionId,
        offline: bool,
    ) -> Result<(), CatalogError> {
        let changed = self.connection.execute(
            "UPDATE collections SET offline = ?2 WHERE id = ?1 AND kind != 'quick'",
            params![id.value(), i64::from(offline)],
        )?;
        if changed == 0 {
            return Err(CatalogError::UnknownCollection(id));
        }
        Ok(())
    }

    /// The photos in a collection marked offline, or below a set marked
    /// offline.
    fn photos_in_offline_collections(&self) -> Result<HashSet<String>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "WITH RECURSIVE marked(id) AS (
                 SELECT id FROM collections WHERE offline = 1
                 UNION SELECT c.id FROM collections c JOIN marked m ON c.parent_id = m.id
             )
             SELECT DISTINCT v.photo_id FROM collection_photos cp
             JOIN versions v ON v.id = cp.version_id
             JOIN marked m ON m.id = cp.collection_id",
        )?;
        let ids = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<HashSet<_>, _>>()?;
        Ok(ids)
    }

    /// Every photo on `volume` with what its preview is for and the
    /// preview and thumbnail it has, in no particular order. `now_ms`
    /// dates the recent rule. Reads only the catalog.
    pub fn preview_candidates(
        &self,
        volume: VolumeId,
        now_ms: i64,
    ) -> Result<Vec<PreviewCandidate>, CatalogError> {
        self.candidates_where(volume, None, now_ms)
    }

    /// [`Self::preview_candidates`] for one photo, with its volume; `None`
    /// for an unknown photo.
    pub fn preview_candidate(
        &self,
        photo: &PhotoId,
        now_ms: i64,
    ) -> Result<Option<(VolumeId, PreviewCandidate)>, CatalogError> {
        let volume: Option<i64> = self
            .connection
            .prepare_cached(
                "SELECT f.volume_id FROM photos p JOIN folders f ON f.id = p.folder_id
                 WHERE p.id = ?1",
            )?
            .query_row([photo.as_str()], |row| row.get(0))
            .optional()?;
        let Some(volume) = volume.map(VolumeId) else {
            return Ok(None);
        };
        Ok(self
            .candidates_where(volume, Some(photo), now_ms)?
            .pop()
            .map(|candidate| (volume, candidate)))
    }

    fn candidates_where(
        &self,
        volume: VolumeId,
        photo: Option<&PhotoId>,
        now_ms: i64,
    ) -> Result<Vec<PreviewCandidate>, CatalogError> {
        let settings = self
            .volume_previews()?
            .into_iter()
            .find(|settings| settings.volume == volume)
            .ok_or(CatalogError::UnknownVolume(volume))?;
        // This Mac's photos never go offline: Settings' choice decides, and
        // offline marks and collections do not pin them (#441).
        let local = match self.volume(volume)? {
            Some(known) if !known.kind.offline_capable() => Some(self.local_previews()?),
            _ => None,
        };
        let marks: HashMap<String, OfflineMark> = if local.is_some() {
            HashMap::new()
        } else {
            self.folder_marks()?
                .into_iter()
                .filter(|(marked, _, _)| *marked == volume)
                .map(|(_, relative, mark)| (relative, mark))
                .collect()
        };
        let offline_collections = if local.is_some() {
            HashSet::new()
        } else {
            self.photos_in_offline_collections()?
        };
        let cutoff = settings
            .rules
            .recent_months
            .map(|months| months_before(now_ms, months));
        let mut folder_marks: HashMap<String, Option<OfflineMark>> = HashMap::new();
        let mut statement = self.connection.prepare_cached(
            "SELECT p.id, p.source_path, p.fingerprint, p.byte_size, p.index_state, p.flag,
                    p.rating, m.capture_time, f.relative_path,
                    EXISTS (SELECT 1 FROM develop_state d WHERE d.version_id = p.current_version),
                    EXISTS (SELECT 1 FROM collection_photos cp
                            JOIN collections c ON c.id = cp.collection_id
                            JOIN versions cv ON cv.id = cp.version_id
                            WHERE cv.photo_id = p.id AND c.kind = 'collection'),
                    r.cache_key, r.pipeline_version, r.origin, r.width, r.height, r.byte_size,
                    r.source_fingerprint, r.edit_revision, r.store, r.created_unix_ms,
                    r.last_shown_unix_ms, r.stale,
                    t.cache_key, t.pipeline_version, t.origin, t.width, t.height, t.byte_size,
                    t.source_fingerprint, t.edit_revision, t.store, m.make, m.model, p.current_version
             FROM photos p
             JOIN folders f ON f.id = p.folder_id
             LEFT JOIN photo_metadata m ON m.photo_id = p.id
             LEFT JOIN preview_cache r ON r.version_id = p.current_version AND r.kind = 'preview'
             LEFT JOIN preview_cache t ON t.version_id = p.current_version AND t.kind = 'thumbnail'
             WHERE f.volume_id = ?1 AND (?2 IS NULL OR p.id = ?2)",
        )?;
        let mut rows = statement.query(params![volume.0, photo.map(PhotoId::as_str)])?;
        let mut candidates = Vec::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let relative: String = row.get(8)?;
            let folder_mark = *folder_marks
                .entry(relative)
                .or_insert_with_key(|relative| nearest_mark(&marks, relative));
            let capture_time: Option<String> = row.get(7)?;
            let rating: i64 = row.get(6)?;
            let facts = PhotoFacts {
                flag: match row.get::<_, i64>(5)? {
                    1 => Flag::Picked,
                    -1 => Flag::Rejected,
                    _ => Flag::Unflagged,
                },
                rating: u8::try_from(rating).unwrap_or_default(),
                capture_time: capture_time.as_deref(),
                in_collection: row.get(10)?,
                in_offline_collection: offline_collections.contains(&id),
                folder_mark,
            };
            let cutoff = cutoff.as_deref();
            let (need, pinned_under) = match local {
                Some(local) => (local.need(), [false; 4]),
                None => (
                    need_for(settings.policy, &settings.rules, &facts, cutoff),
                    PreviewPolicy::ALL.map(|policy| {
                        need_for(policy, &settings.rules, &facts, cutoff) == PreviewNeed::Pinned
                    }),
                ),
            };
            let preview = match entry_columns(row, PreviewKind::Preview, 11, 19)? {
                Some(entry) => Some(StoredPreview {
                    entry,
                    created_unix_ms: row.get(20)?,
                    last_shown_unix_ms: row.get(21)?,
                    stale: row.get::<_, i64>(22)? != 0,
                }),
                None => None,
            };
            candidates.push(PreviewCandidate {
                id: PhotoId(id),
                version: VersionId::from_catalog(row.get::<_, String>(34)?),
                path: PathBuf::from(row.get::<_, String>(1)?),
                fingerprint: row.get(2)?,
                byte_size: row.get::<_, Option<i64>>(3)?.map(|size| size.max(0) as u64),
                indexed: row.get::<_, String>(4)? == "indexed",
                has_develop_state: row.get(9)?,
                need,
                pinned_under,
                preview,
                thumbnail: entry_columns(row, PreviewKind::Thumbnail, 23, 31)?,
                make: row.get(32)?,
                model: row.get(33)?,
            });
        }
        Ok(candidates)
    }

    /// Records a photo's offline preview (replacing any other), shown now
    /// when `shown`.
    pub fn record_preview(
        &mut self,
        photo: &PhotoId,
        entry: &CacheEntry,
        shown: bool,
    ) -> Result<(), CatalogError> {
        self.record_preview_for(photo, None, entry, shown)?;
        Ok(())
    }

    /// Records a background render only if the look it planned is still current.
    pub fn record_current_preview(
        &mut self,
        photo: &PhotoId,
        version: &VersionId,
        entry: &CacheEntry,
        shown: bool,
    ) -> Result<bool, CatalogError> {
        self.record_preview_for(photo, Some(version), entry, shown)
    }

    fn record_preview_for(
        &mut self,
        photo: &PhotoId,
        expected: Option<&VersionId>,
        entry: &CacheEntry,
        shown: bool,
    ) -> Result<bool, CatalogError> {
        if entry.kind != PreviewKind::Preview {
            return Err(CatalogError::InvalidValue("preview kind"));
        }
        let transaction = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version = crate::versions::current_version(&transaction, photo)?;
        if expected.is_some_and(|expected| expected != &version) {
            return Ok(false);
        }
        let now = unix_time_ms();
        crate::library::upsert_version_cache_entry(&transaction, &version, entry, now)?;
        if shown {
            transaction.execute(
                "UPDATE preview_cache SET last_shown_unix_ms = ?2
                 WHERE version_id = ?1 AND kind = 'preview'",
                params![version.as_str(), now],
            )?;
        }
        transaction.commit()?;
        Ok(true)
    }

    pub fn preview_key_in_use(&self, cache_key: &str) -> Result<bool, CatalogError> {
        Ok(self
            .connection
            .prepare_cached(
                "SELECT 1 FROM preview_cache WHERE cache_key = ?1 AND kind = 'preview'",
            )?
            .exists([cache_key])?)
    }

    /// A photo's preview record.
    pub fn stored_preview(&self, photo: &PhotoId) -> Result<Option<StoredPreview>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT r.cache_key, r.pipeline_version, r.origin, r.width, r.height, r.byte_size,
                    r.source_fingerprint, r.edit_revision, r.store, r.created_unix_ms,
                    r.last_shown_unix_ms, r.stale
             FROM preview_cache r JOIN photos p ON p.current_version = r.version_id
             WHERE p.id = ?1 AND r.kind = 'preview'",
        )?;
        let mut rows = statement.query([photo.as_str()])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let Some(entry) = entry_columns(row, PreviewKind::Preview, 0, 8)? else {
            return Ok(None);
        };
        Ok(Some(StoredPreview {
            entry,
            created_unix_ms: row.get(9)?,
            last_shown_unix_ms: row.get(10)?,
            stale: row.get::<_, i64>(11)? != 0,
        }))
    }

    /// Records that these photos' previews were shown at `when`.
    pub fn mark_previews_shown(
        &mut self,
        photos: &[PhotoId],
        when: i64,
    ) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        {
            let mut statement = transaction.prepare_cached(&format!(
                "UPDATE preview_cache SET last_shown_unix_ms = ?2
                 WHERE version_id = {CURRENT} AND kind = 'preview'"
            ))?;
            for photo in photos {
                statement.execute(params![photo.as_str(), when])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Marks developed previews stale (or current again).
    pub fn set_previews_stale(&mut self, photos: &[(PhotoId, bool)]) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        {
            let mut statement = transaction.prepare_cached(&format!(
                "UPDATE preview_cache SET stale = ?2
                 WHERE version_id = {CURRENT} AND kind = 'preview'"
            ))?;
            for (photo, stale) in photos {
                statement.execute(params![photo.as_str(), i64::from(*stale)])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Forgets previews, each only if it is still the one with that key (a
    /// newer one made meanwhile stays). Returns how many were forgotten.
    pub fn remove_previews(
        &mut self,
        previews: &[(PhotoId, String)],
    ) -> Result<usize, CatalogError> {
        let transaction = self.connection.transaction()?;
        let mut removed = 0;
        {
            let mut statement = transaction.prepare_cached(&format!(
                "DELETE FROM preview_cache
                 WHERE version_id IN {VERSIONS} AND kind = 'preview' AND cache_key = ?2"
            ))?;
            for (photo, key) in previews {
                removed += statement.execute(params![photo.as_str(), key])?;
            }
        }
        transaction.commit()?;
        Ok(removed)
    }

    /// The previews of the photos in `scope`, for Discard Offline Previews.
    pub fn previews_in(
        &self,
        scope: &PreviewScope,
    ) -> Result<Vec<(PhotoId, CacheEntry)>, CatalogError> {
        let columns = "v.photo_id, r.cache_key, r.pipeline_version, r.origin, r.width, r.height,
                       r.byte_size, r.source_fingerprint, r.edit_revision, r.store";
        let (sql, values): (String, Vec<Box<dyn rusqlite::ToSql>>) = match scope {
            PreviewScope::Volume(volume) => (
                format!(
                    "SELECT {columns} FROM preview_cache r JOIN versions v ON v.id = r.version_id
                     JOIN photos p ON p.id = v.photo_id JOIN folders f ON f.id = p.folder_id
                     WHERE r.kind = 'preview' AND f.volume_id = ?1"
                ),
                vec![Box::new(volume.0)],
            ),
            PreviewScope::Folder(volume, relative) => {
                let relative = relative.trim_matches('/').to_owned();
                (
                    format!(
                        "SELECT {columns} FROM preview_cache r JOIN versions v ON v.id = r.version_id
                         JOIN photos p ON p.id = v.photo_id JOIN folders f ON f.id = p.folder_id
                         WHERE r.kind = 'preview' AND f.volume_id = ?1
                           AND (?2 = '' OR f.relative_path = ?2
                                OR substr(f.relative_path, 1, length(?2) + 1) = ?2 || '/')"
                    ),
                    vec![Box::new(volume.0), Box::new(relative)],
                )
            }
            PreviewScope::Collection(id) => (
                format!(
                    "WITH RECURSIVE below(id) AS (
                         SELECT ?1 UNION SELECT c.id FROM collections c JOIN below b ON c.parent_id = b.id
                     )
                     SELECT DISTINCT {columns} FROM preview_cache r
                     JOIN versions v ON v.id = r.version_id
                     JOIN collection_photos cp ON cp.version_id = r.version_id
                     JOIN below b ON b.id = cp.collection_id
                     WHERE r.kind = 'preview'"
                ),
                vec![Box::new(id.value())],
            ),
        };
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query(rusqlite::params_from_iter(values.iter()))?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            if let Some(entry) = entry_columns(row, PreviewKind::Preview, 1, 9)? {
                found.push((PhotoId(row.get(0)?), entry));
            }
        }
        Ok(found)
    }

    /// Each volume's previews and thumbnails, from the catalog's records.
    pub fn preview_usage(&self) -> Result<HashMap<VolumeId, PreviewUsage>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT f.volume_id, c.kind, c.store, COUNT(*), SUM(c.byte_size), SUM(c.stale)
             FROM preview_cache c JOIN versions v ON v.id = c.version_id
             JOIN photos p ON p.id = v.photo_id JOIN folders f ON f.id = p.folder_id
             WHERE c.kind IN ('preview', 'thumbnail')
             GROUP BY f.volume_id, c.kind, c.store",
        )?;
        let mut rows = statement.query([])?;
        let mut usage: HashMap<VolumeId, PreviewUsage> = HashMap::new();
        while let Some(row) = rows.next()? {
            let entry = usage.entry(VolumeId(row.get(0)?)).or_default();
            let count = row.get::<_, i64>(3)?.max(0) as u64;
            let bytes = row.get::<_, Option<i64>>(4)?.unwrap_or(0).max(0) as u64;
            let stale = row.get::<_, Option<i64>>(5)?.unwrap_or(0).max(0) as u64;
            match (
                row.get::<_, String>(1)?.as_str(),
                row.get::<_, String>(2)?.as_str(),
            ) {
                ("preview", _) => {
                    entry.previews += count;
                    entry.preview_bytes += bytes;
                    entry.stale += stale;
                }
                ("thumbnail", "durable") => {
                    entry.durable_thumbnails += count;
                    entry.durable_thumbnail_bytes += bytes;
                }
                _ => entry.cached_thumbnails += count,
            }
        }
        Ok(usage)
    }

    /// Every photo with an offline preview, and whether it is stale: what
    /// the Library's tiles, chips and availability filter show.
    pub fn preview_flags(&self) -> Result<HashMap<PhotoId, bool>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT p.id, r.stale FROM preview_cache r
                 JOIN photos p ON p.current_version = r.version_id WHERE r.kind = 'preview'",
        )?;
        let mut rows = statement.query([])?;
        let mut flags = HashMap::new();
        while let Some(row) = rows.next()? {
            flags.insert(PhotoId(row.get(0)?), row.get::<_, i64>(1)? != 0);
        }
        Ok(flags)
    }

    /// Up to `limit` embedded thumbnails of photos on `volume` that are
    /// not in `storage`: what the background pass moves.
    pub fn thumbnails_to_move(
        &self,
        volume: VolumeId,
        storage: Storage,
        limit: usize,
    ) -> Result<Vec<(PhotoId, CacheEntry)>, CatalogError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT v.photo_id, c.cache_key, c.pipeline_version, c.origin, c.width, c.height,
                    c.byte_size, c.source_fingerprint, c.edit_revision, c.store
             FROM preview_cache c JOIN versions v ON v.id = c.version_id
             JOIN photos p ON p.id = v.photo_id JOIN folders f ON f.id = p.folder_id
             WHERE c.kind = 'thumbnail' AND f.volume_id = ?1 AND c.store != ?2
             LIMIT ?3",
        )?;
        let mut rows = statement.query(params![
            volume.0,
            storage.as_str(),
            i64::try_from(limit).unwrap_or(i64::MAX)
        ])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            if let Some(entry) = entry_columns(row, PreviewKind::Thumbnail, 1, 9)? {
                found.push((PhotoId(row.get(0)?), entry));
            }
        }
        Ok(found)
    }

    /// Records that the files of these thumbnails now live in `storage`.
    pub fn set_thumbnail_storage(
        &mut self,
        moved: &[(PhotoId, String)],
        storage: Storage,
    ) -> Result<(), CatalogError> {
        let transaction = self.connection.transaction()?;
        {
            let mut statement = transaction.prepare_cached(&format!(
                "UPDATE preview_cache SET store = ?3
                 WHERE version_id IN {VERSIONS} AND kind = 'thumbnail' AND cache_key = ?2"
            ))?;
            for (photo, key) in moved {
                statement.execute(params![photo.as_str(), key, storage.as_str()])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// The photo at `path`, on whichever volume holds it.
    pub fn photo_at_path(&self, path: &Path) -> Result<Option<LibraryPhoto>, CatalogError> {
        match photo_at(&self.connection, path)? {
            Some(id) => query_photo(&self.connection, &PhotoId(id)),
            None => Ok(None),
        }
    }
}

/// The mark of the nearest marked folder at or above `relative`.
fn nearest_mark(marks: &HashMap<String, OfflineMark>, relative: &str) -> Option<OfflineMark> {
    if marks.is_empty() {
        return None;
    }
    let mut current = relative;
    loop {
        if let Some(mark) = marks.get(current) {
            return Some(*mark);
        }
        if current.is_empty() {
            return None;
        }
        current = current.rsplit_once('/').map_or("", |(parent, _)| parent);
    }
}

/// A cache entry from nine consecutive columns starting at `start` (key,
/// pipeline version, origin, width, height, size, fingerprint, edit
/// revision, store); `None` when the key is NULL. `end` is the store's.
fn entry_columns(
    row: &rusqlite::Row<'_>,
    kind: PreviewKind,
    start: usize,
    end: usize,
) -> Result<Option<CacheEntry>, CatalogError> {
    let Some(cache_key) = row.get::<_, Option<String>>(start)? else {
        return Ok(None);
    };
    Ok(Some(CacheEntry {
        kind,
        storage: Storage::from_sql(&row.get::<_, String>(end)?)?,
        cache_key,
        pipeline_version: row.get(start + 1)?,
        origin: PreviewOrigin::from_sql(&row.get::<_, String>(start + 2)?)?,
        width: row.get(start + 3)?,
        height: row.get(start + 4)?,
        byte_size: row.get::<_, i64>(start + 5)?.max(0) as u64,
        source_fingerprint: row.get(start + 6)?,
        edit_revision: row.get(start + 7)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_round_trip_and_read_the_migration_default() {
        assert_eq!(
            PreviewRules::decode(r#"{"picked":true}"#),
            PreviewRules::default()
        );
        let rules = PreviewRules {
            picked: false,
            min_rating: Some(3),
            recent_months: Some(12),
            in_collection: true,
        };
        assert_eq!(PreviewRules::decode(&rules.encode()), rules);
        assert_eq!(PreviewRules::decode("not json"), PreviewRules::default());
        assert_eq!(
            PreviewRules::decode(r#"{"rating":9}"#),
            PreviewRules {
                picked: false,
                ..PreviewRules::default()
            }
        );
    }

    #[test]
    fn months_before_steps_back_calendar_months() {
        // 2026-11-24T08:00:00Z.
        let now = 1_795_507_200_000 + 8 * 3_600_000;
        assert_eq!(months_before(now, 0), "2026-11-24T00:00:00");
        assert_eq!(months_before(now, 1), "2026-10-24T00:00:00");
        assert_eq!(months_before(now, 11), "2025-12-24T00:00:00");
        assert_eq!(months_before(now, 24), "2024-11-24T00:00:00");
        // 2024-03-31 minus one month is the end of February.
        let march_31 = 1_711_843_200_000;
        assert_eq!(months_before(march_31, 1), "2024-02-29T00:00:00");
    }

    #[test]
    fn need_follows_collections_then_folders_then_the_policy() {
        let rules = PreviewRules::default();
        let plain = PhotoFacts::default();
        let picked = PhotoFacts {
            flag: Flag::Picked,
            ..plain
        };
        use PreviewNeed::{Never, Pinned, Viewed};
        use PreviewPolicy as P;
        for (policy, facts, need) in [
            (P::None, plain, Never),
            (P::None, picked, Never),
            (P::Viewed, picked, Viewed),
            (P::Selected, plain, Viewed),
            (P::Selected, picked, Pinned),
            (P::All, plain, Pinned),
        ] {
            assert_eq!(need_for(policy, &rules, &facts, None), need, "{policy:?}");
        }
        let pinned_folder = PhotoFacts {
            folder_mark: Some(OfflineMark::Pin),
            ..plain
        };
        assert_eq!(need_for(P::None, &rules, &pinned_folder, None), Pinned);
        let excluded = PhotoFacts {
            folder_mark: Some(OfflineMark::Exclude),
            ..picked
        };
        assert_eq!(need_for(P::All, &rules, &excluded, None), Never);
        let collected = PhotoFacts {
            in_offline_collection: true,
            ..excluded
        };
        assert_eq!(need_for(P::None, &rules, &collected, None), Pinned);
    }

    #[test]
    fn every_rule_qualifies_on_its_own() {
        let rated = PhotoFacts {
            rating: 4,
            ..PhotoFacts::default()
        };
        let recent = PhotoFacts {
            capture_time: Some("2026-06-01T10:00:00"),
            ..PhotoFacts::default()
        };
        let old = PhotoFacts {
            capture_time: Some("2019-06-01T10:00:00"),
            ..PhotoFacts::default()
        };
        let collected = PhotoFacts {
            in_collection: true,
            ..PhotoFacts::default()
        };
        let off = PreviewRules {
            picked: false,
            ..PreviewRules::default()
        };
        let cutoff = Some("2025-11-24T00:00:00");
        for facts in [&rated, &recent, &collected] {
            assert!(!off.qualifies(facts, cutoff));
        }
        let stars = PreviewRules {
            min_rating: Some(3),
            ..off
        };
        assert!(stars.qualifies(&rated, cutoff));
        assert!(
            !PreviewRules {
                min_rating: Some(5),
                ..off
            }
            .qualifies(&rated, cutoff)
        );
        let months = PreviewRules {
            recent_months: Some(12),
            ..off
        };
        assert!(months.qualifies(&recent, cutoff));
        assert!(!months.qualifies(&old, cutoff));
        let in_collection = PreviewRules {
            in_collection: true,
            ..off
        };
        assert!(in_collection.qualifies(&collected, cutoff));
    }

    #[test]
    fn the_nearest_marked_folder_decides() {
        let marks = HashMap::from([
            ("Archive".to_owned(), OfflineMark::Exclude),
            ("Archive/Best".to_owned(), OfflineMark::Pin),
        ]);
        assert_eq!(nearest_mark(&marks, "2024/Rome"), None);
        assert_eq!(
            nearest_mark(&marks, "Archive/Scans/1998"),
            Some(OfflineMark::Exclude)
        );
        assert_eq!(nearest_mark(&marks, "Archive/Best"), Some(OfflineMark::Pin));
        assert_eq!(
            nearest_mark(&marks, "Archive/Best/x"),
            Some(OfflineMark::Pin)
        );
        assert_eq!(nearest_mark(&marks, "Archives"), None);
        let top = HashMap::from([(String::new(), OfflineMark::Pin)]);
        assert_eq!(nearest_mark(&top, "a/b"), Some(OfflineMark::Pin));
    }
}
