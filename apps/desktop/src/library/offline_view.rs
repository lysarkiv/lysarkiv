//! Offline previews as the Library shows them (#227, step 3): which photos
//! have one (the grid's ◌ and ↻ badges, the availability filter's
//! Available offline and Thumbnail only), what the photo open in the Loupe,
//! Compare or Develop shows while its original is offline (a chip, Develop's
//! read-only notice with Connect, Lightroom's preview or "No preview"), and
//! Archive ▸ Offline Previews…, the sheet of each volume's policy and what
//! each choice would cost.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use catalog_sqlite::{
    Availability, CollectionId, IndexState, LibraryPhoto, OfflineMark, PhotoId, PreviewPolicy,
    ThumbnailKeeping, Volume, VolumeId, VolumeKind, VolumeState,
};
use library_index::{
    OfflineStatus, PassActivity, PolicyCost, VolumePreviewStatus, photo_develops_without_preview,
};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::collections::Source;
use super::filter::AvailabilityChoice;
use super::folders::Place;
use super::previews::format_bytes;
use super::{LibraryController, Row, group_digits};
use crate::{AppWindow, OfflineChoice, OfflinePreviewsState, OfflineViewState, OfflineVolumeRow};

/// How often the stored previews are read again while the pass makes them.
const REREAD_EVERY: Duration = Duration::from_secs(2);

/// What the pass reads per second from a share, and spends per preview
/// (measured in step 3: 0.15 to 0.6 s per embedded preview, 2.75 s per
/// developed one, at its low priority).
const READ_BYTES_PER_SECOND: f64 = 100e6;
const EMBEDDED_SECONDS: f64 = 0.3;
const DEVELOPED_SECONDS: f64 = 2.75;

/// The Library's side of offline previews.
#[derive(Default)]
pub(super) struct OfflineView {
    /// Every photo with an offline preview, and whether it is stale (its
    /// settings changed while the original was away).
    stored: HashMap<PhotoId, bool>,
    /// The pass's counters when `stored` was read, and when.
    signature: Option<Signature>,
    read_at: Option<Instant>,
    /// The availability menu's choice, and each source's.
    pub availability: Option<AvailabilityChoice>,
    pub availabilities: HashMap<Source, AvailabilityChoice>,
    /// The photo open in the Loupe or Develop, and whether it was read-only
    /// (offline or Unsupported) when last published: when that changes,
    /// `reopen` opens it again.
    published: Option<(PhotoId, bool)>,
    reopen: Option<Box<dyn Fn()>>,
    sheet_rows: Rc<VecModel<OfflineVolumeRow>>,
    /// Folders and volumes (`""`) marked Available Offline or Not Offline,
    /// and the collections and sets marked Available Offline: their
    /// sidebar rows show a badge.
    marks: HashMap<(VolumeId, String), OfflineMark>,
    collections: HashSet<CollectionId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Signature {
    made: u64,
    evicted: u64,
    passes: u64,
    stale: u64,
    previews: u64,
}

impl Signature {
    fn of(status: &OfflineStatus) -> Self {
        Self {
            made: status.made,
            evicted: status.evicted,
            passes: status.passes,
            stale: status
                .volumes
                .iter()
                .map(|volume| volume.stale)
                .sum::<u64>()
                + status.local.stale,
            previews: status
                .volumes
                .iter()
                .map(|volume| volume.offline_previews)
                .sum::<u64>()
                + status.local.previews,
        }
    }
}

/// What an offline photo can show instead of its original.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OfflineShows {
    /// Its offline preview; stale when its settings changed since.
    Preview {
        stale: bool,
    },
    /// Lightroom's preview (an imported photo never seen online).
    Lightroom,
    Thumbnail,
    Nothing,
}

impl OfflineShows {
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Preview { .. } => "preview",
            Self::Lightroom => "lightroom",
            Self::Thumbnail => "thumbnail",
            Self::Nothing => "none",
        }
    }

    /// Survey's note beside the file name.
    pub const fn short(self) -> &'static str {
        match self {
            Self::Preview { stale: false } | Self::Lightroom => "Offline",
            Self::Preview { stale: true } => "Offline, earlier settings",
            Self::Thumbnail => "Thumbnail only",
            Self::Nothing => "No preview",
        }
    }

    /// The Loupe's and Compare's chip.
    pub const fn chip(self) -> &'static str {
        match self {
            Self::Preview { stale: false } => "Original offline",
            Self::Preview { stale: true } => "Original offline, earlier settings",
            Self::Lightroom => "Lightroom preview, original offline",
            Self::Thumbnail => "Thumbnail only, original offline",
            Self::Nothing => "No preview, original offline",
        }
    }
}

/// What an unsupported photo shows in the Loupe, Compare and Develop
/// (#282): its embedded preview, kept as its thumbnail when the index read
/// one, and the chip over it.
fn unsupported_view(photo: &Row) -> (&'static str, &'static str) {
    if photo
        .details()
        .is_some_and(|details| details.thumbnail.is_some())
    {
        ("preview", "Not supported, embedded preview")
    } else {
        ("none", "Not supported, no preview")
    }
}

impl LibraryController {
    pub(super) fn offline_view_init(&mut self, app: &AppWindow) {
        app.global::<OfflinePreviewsState>()
            .set_volumes(ModelRc::from(self.offline_view.sheet_rows.clone()));
        self.reload_preview_flags();
        self.read_offline_marks();
    }

    /// Reads the folder and collection marks again, and shows them.
    pub(super) fn offline_marks_changed(&mut self) {
        self.read_offline_marks();
        self.publish_sidebar();
    }

    fn read_offline_marks(&mut self) {
        let Ok(catalog) = &self.catalog else {
            return;
        };
        match catalog.folder_marks() {
            Ok(marks) => {
                self.offline_view.marks = marks
                    .into_iter()
                    .map(|(volume, relative, mark)| ((volume, relative), mark))
                    .collect();
            }
            Err(error) => eprintln!("library: could not read the offline marks: {error}"),
        }
        match catalog.offline_collections() {
            Ok(collections) => self.offline_view.collections = collections,
            Err(error) => eprintln!("library: could not read the offline collections: {error}"),
        }
    }

    /// A FOLDERS row's mark: Available Offline or Not Offline.
    pub(super) fn place_mark(&self, volume: VolumeId, relative: &str) -> Option<OfflineMark> {
        self.offline_view
            .marks
            .get(&(volume, relative.to_owned()))
            .copied()
    }

    /// A volume's or folder's own mark.
    pub fn place_offline_mark(&self, place: &Place) -> Option<OfflineMark> {
        match place {
            Place::Volume(volume) => self.place_mark(*volume, ""),
            Place::Folder(volume, relative) => self.place_mark(*volume, relative),
        }
    }

    /// Whether a collection or set is marked Available Offline.
    pub fn collection_marked(&self, id: CollectionId) -> bool {
        self.offline_view.collections.contains(&id)
    }

    /// Installs what opens the Loupe's or Develop's photo again when its
    /// original goes offline or comes back (browse.rs).
    pub fn set_reopen_hook(&mut self, hook: impl Fn() + 'static) {
        self.offline_view.reopen = Some(Box::new(hook));
    }

    /// Installs what is given each photo's developed thumbnail of its
    /// current look when it is done (browse.rs).
    pub fn set_tile_hook(&mut self, hook: impl Fn(&PhotoId, slint::Image) + 'static) {
        self.tile_hook = Some(Box::new(hook));
    }

    /// Reads which photos have an offline preview.
    pub(super) fn reload_preview_flags(&mut self) {
        let Ok(catalog) = &self.catalog else {
            return;
        };
        match catalog.preview_flags() {
            Ok(stored) => self.offline_view.stored = stored,
            Err(error) => eprintln!("library: could not read the offline previews: {error}"),
        }
        self.offline_view.read_at = Some(Instant::now());
        self.offline_view.signature = self
            .offline
            .as_ref()
            .map(|offline| Signature::of(&offline.status()));
    }

    /// Follows the pass: reads the stored previews again when it made,
    /// evicted or marked some (at most every two seconds while it works).
    /// Returns whether tiles may change.
    pub(super) fn poll_preview_flags(&mut self) -> bool {
        let Some(offline) = &self.offline else {
            return false;
        };
        let status = offline.status();
        let signature = Signature::of(&status);
        if self.offline_view.signature == Some(signature) {
            return false;
        }
        let due = status.activity != PassActivity::Working
            || self
                .offline_view
                .read_at
                .is_none_or(|read| read.elapsed() >= REREAD_EVERY);
        if !due {
            return false;
        }
        self.reload_preview_flags();
        if self.offline_view.availability.is_some() {
            self.refilter();
        }
        self.publish_offline_sheet();
        true
    }

    /// Whether `photo` has an offline preview, and whether it is stale.
    pub fn stored_preview(&self, photo: &PhotoId) -> Option<bool> {
        self.offline_view.stored.get(photo).copied()
    }

    /// The volume of the photo open in Develop or the Loupe, when its
    /// original is offline.
    pub fn develop_offline_volume(&self) -> Option<String> {
        let photo = self.develop_photo.as_ref().and_then(|id| self.row(id))?;
        (photo.availability == Availability::Offline).then(|| self.volume_name(photo.volume))
    }

    /// Why the photo open in Develop or the Loupe cannot be exported, when
    /// the decoder does not support it (#282).
    pub fn develop_unsupported(&self) -> Option<String> {
        let photo = self.develop_photo.as_ref().and_then(|id| self.row(id))?;
        Self::unsupported_reason(photo)
    }

    /// Whether `photo`'s volume is a network or external one.
    fn on_offline_capable(&self, photo: &Row) -> bool {
        self.volume_status(photo.volume)
            .is_none_or(|status| status.volume.kind.offline_capable())
    }

    /// What `photo` shows while its original is offline; `None` while it
    /// is online (or missing).
    pub fn offline_shows(&self, photo: &Row) -> Option<OfflineShows> {
        if photo.availability != Availability::Offline {
            return None;
        }
        let details = photo.details();
        Some(match self.stored_preview(&photo.id) {
            Some(stale) => OfflineShows::Preview { stale },
            None if self.develop_photo.as_ref() == Some(&photo.id)
                && self.reference.fallback_image().is_some() =>
            {
                OfflineShows::Lightroom
            }
            None if details.is_some_and(|details| details.thumbnail.is_some()) => {
                OfflineShows::Thumbnail
            }
            // Its developed thumbnail, when one was made (#291).
            None if details.is_some_and(|details| {
                photo_develops_without_preview(details) && self.stores_developed(details)
            }) =>
            {
                OfflineShows::Thumbnail
            }
            None => OfflineShows::Nothing,
        })
    }

    /// Whether the store has a developed thumbnail `photo` can show: the
    /// one for its settings now, else the last one made for it, as the
    /// grid and the Loupe's stand-in find it (#291 review).
    fn stores_developed(&self, photo: &LibraryPhoto) -> bool {
        let Some(index) = self.index.as_ref() else {
            return false;
        };
        index
            .thumbnails()
            .stored_developed(&photo.id, self.looks.developed_entry(photo).as_ref())
            .is_some()
    }

    /// The grid tile's badge: ◌ while away with only a thumbnail, ↻ while
    /// settings applied away are not in its preview or thumbnail yet. An
    /// unedited photo developed for want of an embedded preview (#291) has
    /// no edits pending: ◌.
    pub(super) fn offline_badge(&self, photo: &Row) -> &'static str {
        if photo.availability != Availability::Offline {
            return "";
        }
        let edits_pending = photo
            .details()
            .is_some_and(|details| self.looks.waiting(details))
            && self.looks.has_develop_edits(&photo.id);
        match self.stored_preview(&photo.id) {
            Some(true) => "↻",
            Some(false) if edits_pending => "↻",
            Some(false) => "",
            None if edits_pending => "↻",
            None => "◌",
        }
    }

    /// Whether `photo` passes the availability menu's choice.
    pub(super) fn availability_matches(&self, photo: &Row) -> bool {
        let Some(choice) = self.offline_view.availability else {
            return true;
        };
        match choice {
            AvailabilityChoice::Online => photo.availability == Availability::Online,
            AvailabilityChoice::Offline => photo.availability == Availability::Offline,
            AvailabilityChoice::Missing => photo.availability == Availability::Missing,
            AvailabilityChoice::AvailableOffline => {
                self.stored_preview(&photo.id).is_some()
                    || (!self.on_offline_capable(photo)
                        && photo.availability != Availability::Missing)
            }
            AvailabilityChoice::ThumbnailOnly => {
                self.on_offline_capable(photo) && self.stored_preview(&photo.id).is_none()
            }
        }
    }

    /// The availability menu's choice.
    pub fn availability_filter(&self) -> Option<AvailabilityChoice> {
        self.offline_view.availability
    }

    /// The choice kept for `source` (when it shows again).
    pub(super) fn restore_availability(&mut self, source: &Source) {
        self.offline_view.availability = self.offline_view.availabilities.get(source).copied();
    }

    pub(super) fn remember_availability(&mut self) {
        if let Some(source) = &self.source {
            match self.offline_view.availability {
                Some(choice) => {
                    self.offline_view
                        .availabilities
                        .insert(source.clone(), choice);
                }
                None => {
                    self.offline_view.availabilities.remove(source);
                }
            }
        }
    }

    /// A folder's source moved (its canonical path, a remount).
    pub(super) fn move_availability(&mut self, from: &Source, to: Source) {
        if let Some(choice) = self.offline_view.availabilities.remove(from) {
            self.offline_view.availabilities.insert(to, choice);
        }
    }

    /// Whether the Lightroom reference should stand in for `photo` in
    /// Develop: offline without an offline preview.
    pub(super) fn wants_lightroom_fallback(&self, photo: Option<&PhotoId>) -> bool {
        photo.and_then(|id| self.row(id)).is_some_and(|photo| {
            photo.availability == Availability::Offline && self.stored_preview(&photo.id).is_none()
        })
    }

    /// Publishes what the open photo (and the compare candidate) show while
    /// offline, and reopens the open photo when its original went away or
    /// came back.
    pub(super) fn publish_offline_view(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let fallback = self.wants_lightroom_fallback(self.develop_photo.as_ref());
        self.reference.set_fallback(&app, fallback);
        let state = app.global::<OfflineViewState>();
        let photo = self.develop_photo.as_ref().and_then(|id| self.row(id));
        let shows = photo.and_then(|photo| self.offline_shows(photo));
        let unsupported = photo.filter(|photo| photo.index_state == IndexState::Unsupported);
        let (kind, chip) = match (unsupported, shows) {
            (Some(photo), _) => unsupported_view(photo),
            (None, Some(shows)) => (shows.kind(), shows.chip()),
            (None, None) => ("", ""),
        };
        state.set_active(unsupported.is_some() || shows.is_some());
        state.set_kind(kind.into());
        state.set_chip(chip.into());
        let volume = photo.and_then(|photo| self.volume_status(photo.volume));
        let (notice, connectable) = match (unsupported, shows, volume) {
            (Some(photo), _, _) => (
                format!(
                    "{}. It can be viewed, but not developed or exported.",
                    Self::unsupported_reason(photo).unwrap_or_default()
                ),
                false,
            ),
            (None, Some(_), Some(status)) => notice(&status.volume),
            (None, Some(_), None) => (
                "The original is offline. Connect its volume to edit.".to_owned(),
                false,
            ),
            (None, None, _) => (String::new(), false),
        };
        state.set_notice(notice.into());
        state.set_connectable(connectable);
        state.set_volume(volume.map_or(0, |status| status.volume.id.value() as i32));
        let image = self
            .reference
            .fallback_image()
            .filter(|_| shows == Some(OfflineShows::Lightroom));
        state.set_has_fallback(image.is_some());
        state.set_fallback(image.unwrap_or_default());
        let candidate = self
            .compare_photo
            .as_ref()
            .and_then(|id| self.row(id))
            .and_then(|photo| {
                if photo.index_state == IndexState::Unsupported {
                    return Some(unsupported_view(photo).1);
                }
                self.offline_shows(photo).map(OfflineShows::chip)
            });
        state.set_candidate_chip(candidate.unwrap_or("").into());

        let now = photo.map(|photo| (photo.id.clone(), LibraryController::read_only(photo)));
        let changed = read_only_changed(self.offline_view.published.as_ref(), now.as_ref());
        self.offline_view.published = now;
        if changed && let Some(reopen) = &self.offline_view.reopen {
            reopen();
        }
    }

    /// Archive ▸ Offline Previews….
    pub fn show_offline_previews(&mut self) -> Result<(), String> {
        let app = self.app.upgrade().ok_or("no window")?;
        self.offline_pass_status()?;
        app.global::<OfflinePreviewsState>().set_open(true);
        self.reload_preview_flags();
        self.publish_offline_sheet();
        Ok(())
    }

    fn offline_pass_status(&self) -> Result<OfflineStatus, String> {
        match &self.offline {
            Some(offline) => Ok(offline.status()),
            None => {
                let reason = self.catalog.as_ref().err().cloned().unwrap_or_default();
                Err(format!("offline previews are unavailable: {reason}"))
            }
        }
    }

    /// Fills the sheet while it is open: each network or external volume's
    /// policy as the catalog has it now (a click shows at once), and its
    /// usage and costs as the pass last counted them.
    pub(super) fn publish_offline_sheet(&self) {
        self.publish_preview_settings();
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<OfflinePreviewsState>();
        if !state.get_open() {
            return;
        }
        let Ok(status) = self.offline_pass_status() else {
            return;
        };
        let Ok(catalog) = &self.catalog else {
            return;
        };
        let settings: HashMap<_, _> = catalog
            .volume_previews()
            .unwrap_or_default()
            .into_iter()
            .map(|previews| (previews.volume, previews))
            .collect();
        let budget = catalog.preview_budget().unwrap_or(status.budget);
        let keeping = catalog.thumbnail_keeping().unwrap_or(status.keeping);
        let mut rows = Vec::new();
        for volume in status.volumes.iter() {
            let Some(known) = self
                .volume_status(volume.volume)
                .map(|status| &status.volume)
            else {
                continue;
            };
            if !known.kind.offline_capable() {
                continue;
            }
            let (policy, rules) = settings
                .get(&volume.volume)
                .map_or((volume.policy, volume.rules), |previews| {
                    (previews.policy, previews.rules)
                });
            rows.push(OfflineVolumeRow {
                volume: volume.volume.value() as i32,
                name: known.display_name().into(),
                kind: volume_kind(known).into(),
                online: known.state == VolumeState::Online,
                policy: policy.as_str().into(),
                usage: usage_line(volume).into(),
                detail: detail_line(volume).into(),
                choices: ModelRc::new(VecModel::from(
                    volume
                        .choices
                        .iter()
                        .map(|cost| OfflineChoice {
                            policy: cost.policy.as_str().into(),
                            label: cost.policy.label().into(),
                            cost: cost_line(cost, budget).into(),
                            current: cost.policy == policy,
                        })
                        .collect::<Vec<_>>(),
                )),
                picked: rules.picked,
                rating: rules.min_rating.map_or(0, i32::from),
                months: rules.recent_months.map_or(0, |months| months as i32),
                collection: rules.in_collection,
            });
        }
        update_rows(&self.offline_view.sheet_rows, rows);
        let unlimited = budget == catalog_sqlite::UNLIMITED_PREVIEW_BUDGET;
        state.set_budget_unlimited(unlimited);
        state.set_budget_gb(if unlimited {
            20.0
        } else {
            (budget as f64 / 1e9) as f32
        });
        state.set_budget_usage(
            format!(
                "use {} now; the least recently shown go first",
                format_bytes(status.unpinned_bytes)
            )
            .into(),
        );
        state.set_keep_thumbnails(keeping == ThumbnailKeeping::Durable);
        state.set_activity(SharedString::from(activity_line(&status)));
        state.set_total(total_line(&status).into());
        let long_edge = self
            .offline
            .as_ref()
            .map_or(library_index::PREVIEW_LONG_EDGE, |offline| {
                offline.long_edge()
            });
        state.set_about(
            format!(
                "A photo you view keeps a preview with its edits, {long_edge} px for this \
                 screen, so it shows at once, and while its drive is not connected. Below, \
                 what each network or external volume keeps. Thumbnails are always kept."
            )
            .into(),
        );
    }

    /// `ui.inspect`'s `library.offline_view`: the open photo's chip and
    /// notice, the candidate's chip, the sheet and the filter.
    pub fn offline_view_report(&self, app: &AppWindow) -> Value {
        let view = app.global::<OfflineViewState>();
        let sheet = app.global::<OfflinePreviewsState>();
        let rows: Vec<Value> = (0..self.offline_view.sheet_rows.row_count())
            .filter_map(|index| self.offline_view.sheet_rows.row_data(index))
            .map(|row| {
                json!({
                    "volume": row.volume,
                    "name": row.name.as_str(),
                    "kind": row.kind.as_str(),
                    "policy": row.policy.as_str(),
                    "usage": row.usage.as_str(),
                    "detail": row.detail.as_str(),
                    "choices": (0..row.choices.row_count())
                        .filter_map(|index| row.choices.row_data(index))
                        .map(|choice| json!({
                            "policy": choice.policy.as_str(),
                            "cost": choice.cost.as_str(),
                            "current": choice.current,
                        }))
                        .collect::<Vec<_>>(),
                    "rules": {
                        "picked": row.picked,
                        "rating": row.rating,
                        "months": row.months,
                        "collection": row.collection,
                    },
                })
            })
            .collect();
        let mut marks: Vec<Value> = self
            .offline_view
            .marks
            .iter()
            .map(|((volume, folder), mark)| {
                json!({
                    "volume": volume.value(),
                    "folder": folder,
                    "mark": super::folders::mark_name(Some(*mark)),
                })
            })
            .collect();
        marks.sort_by_key(|mark| (mark["volume"].as_i64(), mark["folder"].to_string()));
        let mut collections: Vec<i64> = self
            .offline_view
            .collections
            .iter()
            .map(|id| id.value())
            .collect();
        collections.sort_unstable();
        json!({
            "active": view.get_active(),
            "kind": view.get_kind().as_str(),
            "chip": view.get_chip().as_str(),
            "notice": view.get_notice().as_str(),
            "connectable": view.get_connectable(),
            "lightroom": view.get_has_fallback(),
            "candidate_chip": view.get_candidate_chip().as_str(),
            "stored": self.offline_view.stored.len(),
            "stale": self.offline_view.stored.values().filter(|stale| **stale).count(),
            // The grid's badges, in grid order: "", "◌" or "↻".
            "badges": self
                .grid
                .iter()
                .map(|&row| self.offline_badge(&self.rows[row]))
                .collect::<Vec<_>>(),
            // FOLDERS' and COLLECTIONS' marks, as their badges show them.
            "marks": marks,
            "collections": collections,
            "sheet": {
                "open": sheet.get_open(),
                "volumes": rows,
                "budget_gb": sheet.get_budget_gb(),
                "budget_unlimited": sheet.get_budget_unlimited(),
                "budget_usage": sheet.get_budget_usage().as_str(),
                "keep_thumbnails": sheet.get_keep_thumbnails(),
                "activity": sheet.get_activity().as_str(),
                "total": sheet.get_total().as_str(),
                "about": sheet.get_about().as_str(),
            },
        })
    }
}

/// Previews…' total (#526): every saved preview, this Mac's own disks'
/// and offline volumes', pinned or not.
fn total_line(status: &OfflineStatus) -> String {
    let count = status.local.previews
        + status
            .volumes
            .iter()
            .map(|volume| volume.offline_previews)
            .sum::<u64>();
    let noun = if count == 1 {
        "preview uses"
    } else {
        "previews use"
    };
    format!(
        "{} {noun} {} on this Mac",
        group_digits(usize::try_from(count).unwrap_or(usize::MAX)),
        format_bytes(status.preview_bytes)
    )
}

/// Whether the photo open in the Loupe or Develop became, or stopped
/// being, read-only (offline or Unsupported) since it was last published,
/// so it must open again: as a stand-in, or with a full decode.
fn read_only_changed(before: Option<&(PhotoId, bool)>, now: Option<&(PhotoId, bool)>) -> bool {
    matches!(
        (before, now),
        (Some((was, before)), Some((id, read_only))) if was == id && before != read_only
    )
}

/// Develop's notice, and whether Connect can mount the volume.
fn notice(volume: &Volume) -> (String, bool) {
    let name = volume.display_name();
    if volume.share_url.is_some() {
        (
            format!(
                "The original is on \u{201c}{name}\u{201d}, which is not connected. Connect it to edit."
            ),
            true,
        )
    } else {
        (
            format!(
                "The original is on \u{201c}{name}\u{201d}, which is not connected. Connect it to this Mac to edit."
            ),
            false,
        )
    }
}

/// Shows `rows` in the sheet, changing the rows it already has where it
/// can. Replacing them all builds the buttons again, and a click that is
/// under way (the button pressed, not yet let go) is then lost. The sheet
/// is shown again on most changes in the archive, such as a volume
/// connecting.
fn update_rows(model: &VecModel<OfflineVolumeRow>, rows: Vec<OfflineVolumeRow>) {
    let same_volumes = model.row_count() == rows.len()
        && model
            .iter()
            .zip(&rows)
            .all(|(old, new)| old.volume == new.volume);
    if !same_volumes {
        model.set_vec(rows);
        return;
    }
    for (index, mut row) in rows.into_iter().enumerate() {
        let Some(old) = model.row_data(index) else {
            continue;
        };
        if let Some(choices) = old
            .choices
            .as_any()
            .downcast_ref::<VecModel<OfflineChoice>>()
            && choices.row_count() == row.choices.row_count()
        {
            for (at, choice) in row.choices.iter().enumerate() {
                if choices.row_data(at).as_ref() != Some(&choice) {
                    choices.set_row_data(at, choice);
                }
            }
            row.choices = old.choices.clone();
        }
        if old != row {
            model.set_row_data(index, row);
        }
    }
}

fn volume_kind(volume: &Volume) -> String {
    let kind = match volume.kind {
        VolumeKind::Network => "Network share",
        VolumeKind::External => "External disk",
        _ => "Volume",
    };
    let state = if volume.state == VolumeState::Online {
        "connected"
    } else {
        "not connected"
    };
    format!("{kind}, {state}")
}

/// "61,200 of 100,412 photos with an offline preview (49 GB)".
fn usage_line(volume: &VolumePreviewStatus) -> String {
    format!(
        "{} of {} {} with an offline preview ({})",
        count(volume.offline_previews),
        count(volume.photos),
        if volume.photos == 1 {
            "photo"
        } else {
            "photos"
        },
        format_bytes(volume.bytes),
    )
}

/// What is still to do, and what shows only a thumbnail.
fn detail_line(volume: &VolumePreviewStatus) -> String {
    let mut parts = Vec::new();
    if volume.queued > 0 {
        parts.push(format!("{} to make", count(volume.queued)));
    }
    if volume.stale > 0 {
        parts.push(format!("{} to update", count(volume.stale)));
    }
    if volume.thumbnail_only > 0 {
        parts.push(format!(
            "{} with only a thumbnail",
            count(volume.thumbnail_only)
        ));
    }
    if volume.no_preview > 0 {
        parts.push(format!("{} without any", count(volume.no_preview)));
    }
    if parts.is_empty() {
        parts.push("Up to date".to_owned());
    }
    parts.join(", ")
}

/// A policy segment's cost: the disk its previews take, and how long the
/// pass would take to make the missing ones.
fn cost_line(cost: &PolicyCost, budget: u64) -> String {
    match cost.policy {
        PreviewPolicy::None => "Thumbnails only".to_owned(),
        PreviewPolicy::Viewed if budget == catalog_sqlite::UNLIMITED_PREVIEW_BUDGET => {
            "No limit".to_owned()
        }
        PreviewPolicy::Viewed => format!("Up to {}", format_bytes(budget)),
        PreviewPolicy::Selected | PreviewPolicy::All => {
            let disk = format_bytes(cost.disk_bytes);
            match making_time(cost) {
                Some(time) => format!("{disk}, {time}"),
                None => disk,
            }
        }
    }
}

/// "about 25 min" to make what is missing, or `None` when nothing is.
fn making_time(cost: &PolicyCost) -> Option<String> {
    if cost.missing == 0 {
        return None;
    }
    let embedded = cost.missing.saturating_sub(cost.missing_developed);
    let working =
        embedded as f64 * EMBEDDED_SECONDS + cost.missing_developed as f64 * DEVELOPED_SECONDS;
    let reading = cost.read_bytes as f64 / READ_BYTES_PER_SECOND;
    Some(duration_label(working.max(reading)))
}

fn duration_label(seconds: f64) -> String {
    let minutes = (seconds / 60.0).ceil().max(1.0);
    if minutes < 90.0 {
        format!("about {minutes:.0} min")
    } else {
        let hours = minutes / 60.0;
        if hours < 48.0 {
            format!("about {hours:.0} h")
        } else {
            format!("about {:.0} days", hours / 24.0)
        }
    }
}

fn activity_line(status: &OfflineStatus) -> String {
    let queued: u64 = status.volumes.iter().map(|volume| volume.queued).sum();
    match status.activity {
        PassActivity::Working if queued > 0 => {
            format!("Making offline previews: {} to go", count(queued))
        }
        PassActivity::Working => "Making offline previews".to_owned(),
        PassActivity::WaitingForScan => "Waiting for a scan to finish".to_owned(),
        PassActivity::LowDisk => status
            .message
            .clone()
            .unwrap_or_else(|| "Paused: the disk is nearly full".to_owned()),
        PassActivity::Failed => status
            .message
            .clone()
            .unwrap_or_else(|| "Offline previews could not be read".to_owned()),
        PassActivity::Idle if queued > 0 => format!(
            "{} to make when {} connected",
            count(queued),
            if status.volumes.len() == 1 {
                "its volume is"
            } else {
                "their volumes are"
            }
        ),
        PassActivity::Idle => "Up to date".to_owned(),
    }
}

fn count(value: u64) -> String {
    group_digits(usize::try_from(value).unwrap_or(usize::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn costs_read_as_the_sheet_shows_them() {
        let all = PolicyCost {
            policy: PreviewPolicy::All,
            pinned: 100_000,
            missing: 1_000,
            missing_developed: 100,
            disk_bytes: 55_000_000_000,
            more_disk_bytes: 50_000_000_000,
            read_bytes: 25_000_000_000,
        };
        // 900 × 0.3 s + 100 × 2.75 s = 545 s; reading 25 GB takes 250 s.
        assert_eq!(cost_line(&all, 20_000_000_000), "55 GB, about 10 min");
        let viewed = PolicyCost {
            policy: PreviewPolicy::Viewed,
            ..all
        };
        assert_eq!(cost_line(&viewed, 20_000_000_000), "Up to 20 GB");
        let done = PolicyCost {
            missing: 0,
            missing_developed: 0,
            ..all
        };
        assert_eq!(cost_line(&done, 0), "55 GB");
        assert_eq!(duration_label(30.0), "about 1 min");
        assert_eq!(duration_label(3.0 * 3600.0), "about 3 h");
        assert_eq!(duration_label(72.0 * 3600.0), "about 3 days");
    }

    #[test]
    fn chips_say_what_shows_and_that_the_original_is_away() {
        assert_eq!(
            OfflineShows::Preview { stale: false }.chip(),
            "Original offline"
        );
        assert_eq!(
            OfflineShows::Thumbnail.chip(),
            "Thumbnail only, original offline"
        );
        assert_eq!(OfflineShows::Nothing.chip(), "No preview, original offline");
        assert_eq!(OfflineShows::Lightroom.kind(), "lightroom");
    }

    #[test]
    fn an_open_photo_reopens_when_it_becomes_or_stops_being_read_only() {
        use super::super::info::tests::photo;

        let published =
            |photo: &LibraryPhoto| (photo.id.clone(), LibraryController::read_only(photo));
        let indexed = published(&photo(IndexState::Indexed));
        let pending = published(&photo(IndexState::Pending));
        let unsupported = published(&photo(IndexState::Unsupported));
        let mut offline = photo(IndexState::Indexed);
        offline.availability = Availability::Offline;
        let offline = published(&offline);

        // A re-read that makes an Unsupported photo developable, and one
        // that refuses a photo still being indexed.
        assert!(read_only_changed(Some(&unsupported), Some(&indexed)));
        assert!(read_only_changed(Some(&pending), Some(&unsupported)));
        assert!(read_only_changed(Some(&indexed), Some(&offline)));
        assert!(read_only_changed(Some(&offline), Some(&indexed)));
        // Offline to Unsupported is read-only either way.
        assert!(!read_only_changed(Some(&offline), Some(&unsupported)));
        assert!(!read_only_changed(Some(&pending), Some(&indexed)));
        assert!(!read_only_changed(None, Some(&unsupported)));
        let mut other = photo(IndexState::Indexed);
        other.id = PhotoId::from_catalog("b");
        assert!(!read_only_changed(
            Some(&unsupported),
            Some(&published(&other))
        ));
    }
}
