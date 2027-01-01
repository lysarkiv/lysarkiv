//! Reopening where the last session left off (#315): what of the grid a
//! session keeps ([`GridPlace`]: the source, its filter, the selection and
//! the photo at the top of the grid) and putting it back at launch. The
//! app keeps it with the view in `CATALOG_PATH.session` (`crate::session`).

use std::path::{Path, PathBuf};

use catalog_sqlite::{CollectionId, ColorLabel, KeywordId, PhotoFilter, PhotoId, VolumeId};
use catalog_sqlite::{VolumeKind, VolumeState};
use serde_json::{Value, json};

use super::culling::label_name;
use super::filter::{AvailabilityChoice, FLAG_NAMES};
use super::folders::FolderNode;
use super::metadata_browser::Selection;
use super::{LibraryController, ScanStatus, Source, path_order};

/// The most selected photos a session keeps; a larger selection comes back
/// as its current photo alone.
const KEPT_SELECTION: usize = 2_000;

/// How long reopening may wait, on the UI thread, to learn whether the
/// last folder is still there before giving up on it.
const RESUME_CHECK: std::time::Duration = std::time::Duration::from_millis(250);

/// What the grid showed and where.
#[derive(Clone, Debug, PartialEq)]
pub struct GridPlace {
    pub source: SavedSource,
    pub filter: PhotoFilter,
    pub availability: Option<AvailabilityChoice>,
    pub(super) metadata: Selection,
    /// The current photo, with its path to find the nearest one if it is
    /// gone.
    pub current: Option<(PhotoId, PathBuf)>,
    /// Every selected photo, the current one included.
    pub selection: Vec<PhotoId>,
    /// The photo at the top of the grid: its scroll position, whatever the
    /// window's width.
    pub top: Option<PhotoId>,
}

/// [`Source`], as a session keeps it: a folder also by its place on its
/// volume, so a remounted disk or share still finds it; Previous Import
/// whichever import is the last.
#[derive(Clone, Debug, PartialEq)]
pub enum SavedSource {
    Folder {
        path: PathBuf,
        place: Option<(VolumeId, String)>,
    },
    Volume(VolumeId),
    All,
    Missing,
    Import,
    Collection(CollectionId),
    Keyword(KeywordId),
}

#[derive(Default)]
pub(super) struct SourceHistory {
    back: Vec<Visit>,
    forward: Vec<Visit>,
    navigating: bool,
    pending: Option<GridPlace>,
}

struct Visit {
    place: GridPlace,
    // A listed folder must still be listed. If it has an id, follow it
    // even when its name or mount path changes.
    folder_row: Option<FolderRow>,
}

struct FolderRow {
    id: Option<i64>,
}

impl SourceHistory {
    fn entries(&self, forward: bool) -> &[Visit] {
        if forward { &self.forward } else { &self.back }
    }

    fn stack(&mut self, forward: bool) -> &mut Vec<Visit> {
        if forward {
            &mut self.forward
        } else {
            &mut self.back
        }
    }
}

impl GridPlace {
    pub fn to_json(&self) -> Value {
        let source = match &self.source {
            SavedSource::Folder { path, place } => {
                let mut source = json!({ "kind": "folder", "path": path });
                if let Some((volume, relative)) = place {
                    source["volume"] = json!(volume.value());
                    source["relative"] = json!(relative);
                }
                source
            }
            SavedSource::Volume(id) => json!({ "kind": "volume", "id": id.value() }),
            SavedSource::All => json!({ "kind": "all" }),
            SavedSource::Missing => json!({ "kind": "missing" }),
            SavedSource::Import => json!({ "kind": "import" }),
            SavedSource::Collection(id) => json!({ "kind": "collection", "id": id.value() }),
            SavedSource::Keyword(id) => json!({ "kind": "keyword", "id": id.value() }),
        };
        let filter = &self.filter;
        json!({
            "source": source,
            "filter": {
                "flags": FLAG_NAMES
                    .iter()
                    .filter(|(_, flag)| filter.flags.contains(flag))
                    .map(|(name, _)| *name)
                    .collect::<Vec<_>>(),
                "rating": filter.min_rating,
                "labels": filter
                    .color_labels
                    .iter()
                    .map(|label| label_name(*label).to_lowercase())
                    .collect::<Vec<_>>(),
                "unreviewed": filter.unreviewed_only,
                "text": filter.text,
                "keywords": filter.keywords.iter().map(|id| id.value()).collect::<Vec<_>>(),
                "availability": self.availability.map(AvailabilityChoice::name),
                "metadata": self.metadata,
            },
            "current": self.current.as_ref().map(|(id, path)| json!({
                "id": id.as_str(),
                "path": path,
            })),
            "selection": self.selection.iter().map(PhotoId::as_str).collect::<Vec<_>>(),
            "top": self.top.as_ref().map(PhotoId::as_str),
        })
    }

    /// Reads [`Self::to_json`]'s object; `None` without a source it knows.
    /// Parts it does not understand keep their defaults.
    pub fn from_json(value: &Value) -> Option<Self> {
        let source = &value["source"];
        let id = || source["id"].as_i64();
        let source = match source["kind"].as_str()? {
            "folder" => SavedSource::Folder {
                path: PathBuf::from(source["path"].as_str()?),
                place: source["volume"]
                    .as_i64()
                    .zip(source["relative"].as_str())
                    .map(|(volume, relative)| {
                        (VolumeId::from_catalog(volume), relative.to_owned())
                    }),
            },
            "volume" => SavedSource::Volume(VolumeId::from_catalog(id()?)),
            "all" => SavedSource::All,
            "missing" => SavedSource::Missing,
            "import" => SavedSource::Import,
            "collection" => SavedSource::Collection(CollectionId::from_catalog(id()?)),
            "keyword" => SavedSource::Keyword(KeywordId::from_catalog(id()?)),
            _ => return None,
        };
        let saved = &value["filter"];
        let strings = |value: &Value| -> Vec<String> {
            value
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut filter = PhotoFilter {
            flags: FLAG_NAMES
                .iter()
                .filter(|(name, _)| strings(&saved["flags"]).iter().any(|flag| flag == name))
                .map(|(_, flag)| *flag)
                .collect(),
            min_rating: saved["rating"]
                .as_u64()
                .and_then(|rating| u8::try_from(rating.min(5)).ok())
                .unwrap_or(0),
            color_labels: strings(&saved["labels"])
                .iter()
                .filter_map(|name| {
                    ColorLabel::ALL
                        .into_iter()
                        .find(|label| label_name(*label).eq_ignore_ascii_case(name))
                })
                .collect(),
            unreviewed_only: saved["unreviewed"].as_bool().unwrap_or(false),
            text: saved["text"].as_str().unwrap_or_default().trim().to_owned(),
            keywords: saved["keywords"]
                .as_array()
                .map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_i64)
                        .map(KeywordId::from_catalog)
                        .collect()
                })
                .unwrap_or_default(),
            ..PhotoFilter::default()
        };
        filter
            .color_labels
            .sort_by_key(|label| super::culling::label_value(*label));
        let photo = |value: &Value| value.as_str().map(PhotoId::from_catalog);
        Some(Self {
            source,
            filter,
            availability: saved["availability"]
                .as_str()
                .and_then(AvailabilityChoice::parse),
            metadata: saved
                .get("metadata")
                .map_or_else(Selection::default, |value| {
                    serde_json::from_value(value.clone()).unwrap_or_else(|error| {
                        eprintln!("library: could not restore metadata filters: {error}");
                        Selection::default()
                    })
                }),
            current: photo(&value["current"]["id"])
                .zip(value["current"]["path"].as_str().map(PathBuf::from)),
            selection: value["selection"]
                .as_array()
                .map(|ids| ids.iter().filter_map(photo).collect())
                .unwrap_or_default(),
            top: photo(&value["top"]),
        })
    }
}

impl LibraryController {
    fn visit(&self) -> Option<Visit> {
        let place = match &self.source_history.pending {
            Some(place) => place.clone(),
            None => self.grid_place()?,
        };
        let folder_row = match &place.source {
            SavedSource::Folder { path, place } => self
                .folder_at_saved_place(path, place.as_ref())
                .map(|node| FolderRow { id: node.folder_id }),
            _ => None,
        };
        Some(Visit { place, folder_row })
    }

    pub(super) fn leaving_source(&mut self, next: &Source) {
        if self.source.as_ref() == Some(next) {
            return;
        }
        if !self.source_history.navigating
            && !matches!(
                (&self.source, next),
                (Some(Source::Import(_)), Source::Import(_))
            )
            && let Some(visit) = self.visit()
        {
            self.source_history.back.push(visit);
            self.source_history.forward.clear();
        }
        self.source_history.pending = None;
        self.resume_top = None;
    }

    pub(crate) fn can_navigate_history(&self, forward: bool) -> bool {
        self.source_history
            .entries(forward)
            .iter()
            .rev()
            .any(|visit| {
                self.history_source(visit)
                    .is_some_and(|source| Some(&source) != self.source.as_ref())
            })
    }

    pub(crate) fn navigate_history(&mut self, forward: bool) -> Result<(), String> {
        let current = self.visit();
        while let Some(visit) = self.source_history.stack(forward).pop() {
            let Some(source) = self.history_source(&visit) else {
                continue;
            };
            if self.source.as_ref() == Some(&source) {
                continue;
            }
            if let Source::Folder(path) = &source
                && self.history_folder_gone(path)
            {
                eprintln!("library: skipping a removed folder in Archive history");
                continue;
            }
            self.source_history.navigating = true;
            let shown = self.show_source(source);
            self.source_history.navigating = false;
            if let Err(error) = shown {
                self.source_history.stack(forward).push(visit);
                return Err(error);
            }
            if let Some(current) = current {
                self.source_history.stack(!forward).push(current);
            }
            self.source_history.pending = Some(visit.place);
            self.restore_history_place();
            self.update_ui();
            return Ok(());
        }
        self.update_ui();
        Err(if forward {
            "No later Archive source"
        } else {
            "No earlier Archive source"
        }
        .to_owned())
    }

    fn history_source(&self, visit: &Visit) -> Option<Source> {
        match &visit.place.source {
            SavedSource::Folder { path, place } => {
                let node = match &visit.folder_row {
                    Some(FolderRow { id: Some(id) }) => self.folders.tree.node_by_id(*id),
                    _ => self.folder_at_saved_place(path, place.as_ref()),
                };
                match node {
                    Some(node) => (!node.folder_missing).then(|| Source::Folder(node.path.clone())),
                    None if visit.folder_row.is_some() => None,
                    None => Some(Source::Folder(path.clone())),
                }
            }
            SavedSource::Volume(id) => self.folders.tree.volume(*id).map(|_| Source::Volume(*id)),
            saved => self.resumable(saved).ok(),
        }
    }

    fn folder_at_saved_place(
        &self,
        path: &Path,
        place: Option<&(VolumeId, String)>,
    ) -> Option<&FolderNode> {
        place
            .and_then(|(volume, relative)| self.folders.tree.node(*volume, relative))
            .or_else(|| self.folders.tree.node_at(path))
    }

    // The sidebar may not yet know a local folder was deleted. Never
    // probe a known offline volume or wait for a network share here.
    fn history_folder_gone(&self, path: &Path) -> bool {
        if let Some((volume, _)) = self.place_of(path)
            && !matches!(self.volume_away(volume), Ok(kind) if kind != Some(VolumeKind::Network))
        {
            return false;
        }
        super::volumes::is_folder(&self.mounts, path, RESUME_CHECK) == Some(false)
    }

    pub(super) fn restore_history_place(&mut self) -> bool {
        if self.folder_load.is_some()
            || (self.rows.is_empty()
                && self.awaiting_snapshot
                && matches!(self.status, ScanStatus::Scanning))
        {
            return false;
        }
        if let Some(place) = self.source_history.pending.take() {
            self.set_filters(place.filter, place.availability, place.metadata);
            self.restore_grid_position(place.current, &place.selection, place.top);
            return true;
        }
        false
    }

    /// Check for a removed local original before a new folder scan has
    /// updated the catalog. Don't probe offline originals or network shares.
    pub(crate) fn session_photo_present(
        &self,
        id: &PhotoId,
        mounts: &[library_index::Mount],
        deadline: std::time::Instant,
    ) -> bool {
        let Some(photo) = self.row(id).filter(|_| self.positions.contains_key(id)) else {
            return false;
        };
        if Self::develop_blocker(photo).is_some() || self.trash_blocker(id).is_some() {
            return false;
        }
        if photo.availability == catalog_sqlite::Availability::Offline
            || library_index::mount_of(mounts, &photo.path).is_some_and(|mount| mount.is_network())
        {
            return true;
        }
        let path = photo.path.clone();
        let Some(wait) = deadline.checked_duration_since(std::time::Instant::now()) else {
            return false;
        };
        library_index::touch_path(mounts, &photo.path, wait, move || path.is_file()) == Some(true)
    }

    pub(crate) fn session_mounts(&self) -> Vec<library_index::Mount> {
        self.mounts
            .mounts()
            .inspect_err(|error| eprintln!("session: could not read mount table: {error}"))
            .unwrap_or_default()
    }

    pub(crate) fn clear_restored_selection(&mut self) {
        self.selected = None;
        self.anchor = None;
        self.selection.clear();
        self.clear_cell_selection();
        self.update_ui();
    }

    /// Where the grid is, for the next launch; `None` before a source
    /// shows.
    pub fn grid_place(&self) -> Option<GridPlace> {
        let source = match self.source.as_ref()? {
            Source::Folder(path) => SavedSource::Folder {
                path: path.clone(),
                place: self.place_of(path),
            },
            Source::Volume(id) => SavedSource::Volume(*id),
            Source::All => SavedSource::All,
            Source::Missing => SavedSource::Missing,
            Source::Import(_) => SavedSource::Import,
            Source::Collection(id) => SavedSource::Collection(*id),
            Source::Keyword(id) => SavedSource::Keyword(*id),
        };
        let current = self
            .selected_photo()
            .map(|photo| (photo.id.clone(), photo.path.clone()));
        let mut selection = self.selection_ids();
        if selection.len() > KEPT_SELECTION {
            selection = current.iter().map(|(id, _)| id.clone()).collect();
        }
        Some(GridPlace {
            source,
            filter: self.filter.clone(),
            availability: self.availability_filter(),
            metadata: self.metadata.selection.clone(),
            current,
            selection,
            top: self
                .first_visible()
                .and_then(|index| self.shown(index))
                .map(|photo| photo.id.clone()),
        })
    }

    /// Shows `place` again: its source with its filter, the selection (the
    /// nearest photo if the current one is gone) and the grid scrolled as
    /// it was. A source that is gone or whose volume is offline gives way
    /// to All Photos, with a note on the status line, which is returned.
    pub fn resume(&mut self, place: &GridPlace) -> Option<String> {
        let shown = self
            .resumable(&place.source)
            .and_then(|source| self.show_source(source));
        let note = match shown {
            Ok(()) => {
                self.set_filters(
                    place.filter.clone(),
                    place.availability,
                    place.metadata.clone(),
                );
                None
            }
            Err(why) => {
                eprintln!("library: could not reopen the last source: {why}");
                let _ = self.show_source(Source::All);
                Some(format!("{why}: showing All Photos"))
            }
        };
        if note.is_none() {
            self.restore_grid_position(place.current.clone(), &place.selection, place.top.clone());
        } else if let Some((current, _)) = &place.current
            && self.positions.contains_key(current)
        {
            self.select_ids(&place.selection, current);
        }
        if let Some(note) = &note {
            self.report(note.clone());
        }
        note
    }

    fn restore_grid_position(
        &mut self,
        current: Option<(PhotoId, PathBuf)>,
        selection: &[PhotoId],
        top: Option<PhotoId>,
    ) {
        if let Some((current, path)) = current {
            if self.positions.contains_key(&current) {
                self.select_ids(selection, &current);
            } else if let Some(nearest) = self.nearest(&path) {
                self.select_id(&nearest);
            }
        }
        self.resume_top = top;
        self.scroll_to_resumed_top();
    }

    /// Scrolls the grid to the photo the last session had at its top, once
    /// the grid has its size.
    pub(super) fn scroll_to_resumed_top(&mut self) {
        if self.viewport.1 <= 0.0 {
            return;
        }
        let Some(top) = self.resume_top.take() else {
            return;
        };
        if let Some(&index) = self.positions.get(&top) {
            let scroll = self.layout.cell_origin(index).1;
            self.set_scroll(scroll);
            self.update_ui();
        }
    }

    /// The source to show for `saved`, or why it cannot be.
    fn resumable(&self, saved: &SavedSource) -> Result<Source, String> {
        match saved {
            SavedSource::Folder { path, place } => {
                let node = self.folder_at_saved_place(path, place.as_ref());
                let name = node.map_or_else(|| super::folder_name(path), |node| node.name.clone());
                let gone = || format!("The folder {name} is gone");
                let (path, volume) = match node {
                    Some(node) if node.folder_missing => return Err(gone()),
                    Some(node) => (node.path.clone(), node.volume),
                    None => {
                        let (volume, _) = self.place_of(path).ok_or_else(gone)?;
                        (path.clone(), volume)
                    }
                };
                let kind = self.volume_away(volume).map_err(|volume| {
                    format!("The folder {name} is on {volume}, which is offline")
                })?;
                // A share's folder is not looked at here: a share whose
                // server went away can hang; the scan finds out. A disk's
                // is, on the UI thread, so only through the volume guard
                // and briefly: a drive stuck in the kernel must not hang
                // the launch (#308).
                if kind != Some(VolumeKind::Network) {
                    match super::volumes::is_folder(&self.mounts, &path, RESUME_CHECK) {
                        Some(true) => {}
                        Some(false) => return Err(gone()),
                        None => {
                            return Err(format!(
                                "The folder {name} is on {}, which is not responding",
                                self.holding_volume_name(volume, &path)
                            ));
                        }
                    }
                }
                Ok(Source::Folder(path))
            }
            SavedSource::Volume(volume) => {
                self.volume_away(*volume)
                    .map_err(|name| format!("{name} is offline"))?;
                Ok(Source::Volume(*volume))
            }
            SavedSource::All => Ok(Source::All),
            SavedSource::Missing => Ok(Source::Missing),
            SavedSource::Import => self
                .previous_import()
                .ok_or_else(|| "The previous import is gone".to_owned()),
            SavedSource::Collection(id) => self
                .known_collection(id.value())
                .map(Source::Collection)
                .map_err(|_| "The collection is gone".to_owned()),
            SavedSource::Keyword(id) => self
                .known_keyword(id.value())
                .map(Source::Keyword)
                .map_err(|_| "The keyword is gone".to_owned()),
        }
    }

    /// What to call the volume holding `path` (catalogued as `id`): the
    /// mounted disk's name when the folder is on a disk mounted inside the
    /// catalogued volume, else the catalog's name for it.
    fn holding_volume_name(&self, id: VolumeId, path: &Path) -> String {
        let mounted = self
            .mounts
            .mounts()
            .ok()
            .and_then(|table| library_index::mount_of(&table, path).cloned())
            .filter(|mount| mount.is_user_volume());
        match mounted {
            Some(mount) => super::folder_name(&mount.path),
            None => self.volume_name(id),
        }
    }

    /// `Err` with the volume's name if it is offline, else its kind. The
    /// monitor's latest report decides; before its first one at launch,
    /// whether the volume is mounted where the catalog last saw it.
    fn volume_away(&self, id: VolumeId) -> Result<Option<VolumeKind>, String> {
        if let Some(status) = self.volume_status(id) {
            let volume = &status.volume;
            return match volume.state {
                VolumeState::Online => Ok(Some(volume.kind)),
                _ => Err(volume.display_name()),
            };
        }
        let Some(volume) = self
            .catalog
            .as_ref()
            .ok()
            .and_then(|catalog| catalog.volume(id).ok().flatten())
        else {
            return Ok(None);
        };
        if volume.kind == VolumeKind::System {
            return Ok(Some(volume.kind));
        }
        // The mount table only (no I/O), from the Library's mount source; a
        // volume already known not to respond counts as away (#308).
        let mounted = self.mounts.mounts().map_or(true, |mounts| {
            mounts.iter().any(|mount| {
                mount.path == volume.mount_path
                    && !library_index::volume_not_responding(&mount.key())
            })
        });
        if mounted {
            Ok(Some(volume.kind))
        } else {
            Err(volume.display_name())
        }
    }

    /// The photo the grid shows at `path`'s place in path order: the next
    /// one, or the last.
    fn nearest(&self, path: &Path) -> Option<PhotoId> {
        let after = self
            .grid
            .partition_point(|&row| path_order(&self.rows[row].path, path).is_lt());
        let index = after.min(self.grid.len().checked_sub(1)?);
        self.shown(index).map(|photo| photo.id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use catalog_sqlite::Flag;

    #[test]
    fn a_grid_place_round_trips_through_json() {
        let place = GridPlace {
            source: SavedSource::Folder {
                path: PathBuf::from("/Volumes/photo/2024/Rome"),
                place: Some((VolumeId::from_catalog(3), "2024/Rome".to_owned())),
            },
            filter: PhotoFilter {
                flags: vec![Flag::Picked, Flag::Unflagged],
                min_rating: 2,
                color_labels: vec![ColorLabel::Red, ColorLabel::Blue],
                unreviewed_only: true,
                text: "rome night".to_owned(),
                keywords: vec![KeywordId::from_catalog(7)],
                ..PhotoFilter::default()
            },
            availability: Some(AvailabilityChoice::Online),
            metadata: serde_json::from_value(json!({"camera": ["X-T5"], "lens": [""]})).unwrap(),
            current: Some((
                PhotoId::from_catalog("b"),
                PathBuf::from("/Volumes/photo/2024/Rome/b.nef"),
            )),
            selection: vec![PhotoId::from_catalog("a"), PhotoId::from_catalog("b")],
            top: Some(PhotoId::from_catalog("a")),
        };
        let text = place.to_json().to_string();
        let read = GridPlace::from_json(&serde_json::from_str(&text).expect("json"));
        assert_eq!(read.as_ref(), Some(&place), "{text}");
        for source in [
            SavedSource::Volume(VolumeId::from_catalog(2)),
            SavedSource::All,
            SavedSource::Missing,
            SavedSource::Import,
            SavedSource::Collection(CollectionId::from_catalog(9)),
            SavedSource::Keyword(KeywordId::from_catalog(4)),
        ] {
            let place = GridPlace {
                source,
                filter: PhotoFilter::default(),
                availability: None,
                metadata: Selection::default(),
                current: None,
                selection: Vec::new(),
                top: None,
            };
            assert_eq!(
                GridPlace::from_json(&place.to_json()),
                Some(place.clone()),
                "{:?}",
                place.source
            );
        }
        assert_eq!(GridPlace::from_json(&json!({})), None);
        assert_eq!(
            GridPlace::from_json(&json!({ "source": { "kind": "elsewhere" } })),
            None
        );
    }

    #[test]
    fn older_sessions_restore_without_metadata_filters() {
        let place = GridPlace::from_json(&json!({
            "source": {"kind": "all"},
            "filter": {"flags": ["reject"], "text": "dusk", "availability": "offline"},
        }))
        .expect("older session");
        assert_eq!(place.filter.flags, [Flag::Rejected]);
        assert_eq!(place.filter.text, "dusk");
        assert_eq!(place.availability, Some(AvailabilityChoice::Offline));
        assert!(place.metadata.is_empty());
    }
}
