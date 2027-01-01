//! The grid's sources and collections (#228), with the Archive sidebar
//! that shows them.
//!
//! A [`Source`] is what the grid shows: a folder (scanned as before), a
//! volume (#227), All Photos, or a collection (the Quick Collection is
//! one). The filter narrows the source and is kept per
//! source for the session; the sequence, the filmstrip, Compare and Survey
//! follow the filtered source as they followed the folder. Folder rows come
//! from the indexer; the other sources are read from the catalog when they
//! are shown and again when their members change.
//!
//! Collections live in the catalog (`catalog_sqlite::Collection`). The
//! [`Sidebar`] keeps their list with counts, the **target collection** that
//! B adds to (the Quick Collection unless another is chosen; it and the
//! sidebar's closed levels are kept with the layout) and its members, for
//! the ● badges. Every change is one [`CollectionStep`] on the Library's
//! undo stack. The sidebar's tree is flattened here to the rows that show,
//! so Slint has one list item per visible row (`ui/collections.slint`);
//! #227's FOLDERS (`folders.rs`) and #228 step 2's KEYWORDS (`keywords.rs`) are more
//! sections of it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use catalog_sqlite::{
    Collection, CollectionId, CollectionKind, CollectionRules, DeletedCollections, KeywordId,
    LibraryPhoto, Membership, PhotoFilter, PhotoId, PhotoImportId, VersionId, VolumeId,
};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, SharedString, VecModel};

use super::{
    LibraryController, LibraryStep, ScanStatus, count_label, folder_name, folders, group_digits,
};
use crate::{AppWindow, CollectionChip, CollectionState, DropdownItem, PickerRow, SidebarRow};

/// The Info panel lists this many of its photo's collections, then
/// "+ N more".
const INFO_COLLECTIONS: usize = 3;

/// What the grid shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// A folder (from FOLDERS), with its subfolders unless Archive ▸
    /// Include Subfolders is off; scanned while it shows.
    Folder(PathBuf),
    /// Every photo on a volume (#227), read from the catalog.
    Volume(VolumeId),
    /// Every photo in the catalog.
    All,
    /// Every missing photo (#227 step 4); in the sidebar while there are
    /// any.
    Missing,
    /// CATALOG's Previous Import (#305): the photos of the last File ▸
    /// Import Photos…, shown as it imports them.
    Import(PhotoImportId),
    /// A collection's photos, or for a set every photo of the collections
    /// below it; the Quick Collection is one too.
    Collection(CollectionId),
    /// A keyword's photos, with those of the keywords below it (#228
    /// step 2).
    Keyword(KeywordId),
}

/// Saves the sidebar's preferences whenever they change.
pub type PrefsSink = Box<dyn Fn(&SidebarPrefs)>;

/// What the layout file keeps of the sidebar: its closed levels (row keys
/// such as `section.collections` or `collection.7`), the levels open that
/// start closed (the folders below a catalogued folder, `folder.3:2024`,
/// and keywords, `keyword.12`) and the target collection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SidebarPrefs {
    pub closed: BTreeSet<String>,
    pub opened: BTreeSet<String>,
    pub target: Option<i64>,
}

/// One change of a collection step; a step's changes are undone in
/// reverse order.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum CollectionOp {
    /// Photos that were not members before.
    Added {
        collection: CollectionId,
        photos: Vec<PhotoId>,
    },
    /// Memberships that were removed, with the times they were made.
    Removed {
        collection: CollectionId,
        memberships: Vec<Membership>,
    },
    /// Exact versions that were added, from an open stack (#320 step 3).
    AddedVersions {
        collection: CollectionId,
        memberships: Vec<Membership>,
    },
    /// Exact versions that were removed, leaving the photos' others.
    RemovedVersions {
        collection: CollectionId,
        memberships: Vec<Membership>,
    },
    /// A new set or collection, as it was made (redo puts it back under
    /// its id).
    Created {
        made: DeletedCollections,
    },
    Renamed {
        collection: CollectionId,
        before: String,
        after: String,
    },
    Moved {
        collection: CollectionId,
        before: Option<CollectionId>,
        after: Option<CollectionId>,
    },
    Deleted {
        deleted: DeletedCollections,
    },
    /// A smart collection's rules changed (#228 step 5).
    Rules {
        collection: CollectionId,
        before: CollectionRules,
        after: CollectionRules,
    },
}

/// One step of collection changes on the Library's undo stack: B, Add,
/// Remove, New Collection…, New Smart Collection…, Edit Rules…, Rename…,
/// Move to Set…, Delete… or Clear Quick Collection.
#[derive(Clone, Debug, PartialEq)]
pub struct CollectionStep {
    pub label: String,
    ops: Vec<CollectionOp>,
}

/// A sidebar row's identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RowKey {
    Section(&'static str),
    All,
    /// CATALOG's Missing Photos (#227 step 4).
    Missing,
    /// CATALOG's Previous Import (#305).
    Import,
    /// FOLDERS' volume row (#227).
    Volume(VolumeId),
    /// A folder of FOLDERS: its volume and path on it.
    Folder(VolumeId, String),
    Collection(CollectionId),
    Keyword(KeywordId),
    /// The KEYWORDS filter field.
    KeywordFilter,
}

impl RowKey {
    pub(super) fn text(&self) -> String {
        match self {
            Self::Section(name) => format!("section.{name}"),
            Self::All => "all".to_owned(),
            Self::Missing => "missing".to_owned(),
            Self::Import => "import".to_owned(),
            Self::Volume(id) => format!("volume.{}", id.value()),
            Self::Folder(volume, relative) => {
                format!(
                    "folder.{}:{}",
                    volume.value(),
                    folders::escape_key(relative)
                )
            }
            Self::Collection(id) => format!("collection.{}", id.value()),
            Self::Keyword(id) => format!("keyword.{}", id.value()),
            Self::KeywordFilter => "keywords.filter".to_owned(),
        }
    }
}

/// The dialog or picker showing, and what it applies to.
#[derive(Clone, Debug, PartialEq)]
enum Dialog {
    New {
        kind: CollectionKind,
        photos: Vec<PhotoId>,
    },
    Rename(CollectionId),
    /// A volume's own name in the app (#227).
    RenameVolume(VolumeId),
    Move(CollectionId),
    Delete(CollectionId),
    Pick {
        photos: Vec<PhotoId>,
        /// The exact versions of an open stack's selected cells (#320).
        versions: Option<Vec<VersionId>>,
    },
    /// Remove from Catalog… (#227 step 4).
    Remove(Box<super::RemovalPlan>),
}

/// The collections, the target and the sidebar's rows.
pub(super) struct Sidebar {
    /// Every set and collection, the Quick Collection first, with counts.
    list: Vec<Collection>,
    /// The counts the catalog's list leaves out: each smart collection's
    /// and each set's with one below it, from the counter (#228 step 5).
    smart_counts: HashMap<CollectionId, u64>,
    quick: Option<CollectionId>,
    target: Option<CollectionId>,
    /// The target's own members: the photos that show ●.
    target_members: HashSet<PhotoId>,
    /// The target's own versions, for the ● of an open stack's cells.
    target_versions: HashSet<VersionId>,
    closed: BTreeSet<String>,
    opened: BTreeSet<String>,
    rows: Rc<VecModel<SidebarRow>>,
    keys: Vec<RowKey>,
    /// The source the rows last showed as current, to highlight it.
    shown_current: Option<String>,
    photo_count: u64,
    prefs_sink: Option<PrefsSink>,
    dialog: Option<Dialog>,
    /// The picker's collections, as listed.
    picker: Vec<CollectionId>,
    picker_filter: String,
    /// Bumped whenever memberships change, so the Info panel reads its
    /// photo's collections again.
    generation: u64,
    info: Option<(PhotoId, u64, Vec<CollectionId>)>,
    /// The shown collection's members changed while surveying; the grid
    /// reads them when the survey ends.
    pub(super) source_stale: bool,
}

impl Sidebar {
    pub(super) fn new(app: &AppWindow) -> Self {
        let rows = Rc::new(VecModel::default());
        app.global::<CollectionState>()
            .set_rows(rows.clone().into());
        Self {
            list: Vec::new(),
            smart_counts: HashMap::new(),
            quick: None,
            target: None,
            target_members: HashSet::new(),
            target_versions: HashSet::new(),
            closed: BTreeSet::new(),
            opened: BTreeSet::new(),
            rows,
            keys: Vec::new(),
            shown_current: None,
            photo_count: 0,
            prefs_sink: None,
            dialog: None,
            picker: Vec::new(),
            picker_filter: String::new(),
            generation: 0,
            info: None,
            source_stale: false,
        }
    }

    /// Whether `photo` shows ●.
    fn in_target(&self, photo: &PhotoId) -> bool {
        self.target_members.contains(photo)
    }

    fn get(&self, id: CollectionId) -> Option<&Collection> {
        self.list.iter().find(|collection| collection.id == id)
    }

    /// Whether `id`'s photos follow rules: a smart collection, or a set
    /// with one below it.
    fn is_smart(&self, id: CollectionId) -> bool {
        match self.get(id).map(|collection| collection.kind) {
            Some(CollectionKind::Smart) => true,
            Some(CollectionKind::Set) => self.list.iter().any(|other| {
                other.kind == CollectionKind::Smart
                    && other.id != id
                    && self.is_within(other.id, id)
            }),
            _ => false,
        }
    }

    /// `collection`'s count; none for a smart one not counted yet.
    fn count(&self, collection: &Collection) -> Option<u64> {
        if self.is_smart(collection.id) {
            self.smart_counts.get(&collection.id).copied()
        } else {
            Some(collection.photos)
        }
    }

    fn prefs(&self) -> SidebarPrefs {
        SidebarPrefs {
            closed: self.closed.clone(),
            opened: self.opened.clone(),
            target: self
                .target
                .filter(|target| Some(*target) != self.quick)
                .map(CollectionId::value),
        }
    }

    pub(super) fn save(&self) {
        if let Some(sink) = &self.prefs_sink {
            sink(&self.prefs());
        }
    }

    /// The sets above `id`, outermost first ("Books ▸ 2024").
    fn path(&self, id: CollectionId) -> String {
        let mut names = Vec::new();
        let mut parent = self.get(id).and_then(|collection| collection.parent);
        while let Some(id) = parent {
            let Some(set) = self.get(id) else {
                break;
            };
            names.push(set.name.clone());
            parent = set.parent;
        }
        names.reverse();
        names.join(" ▸ ")
    }

    /// Whether `id` is `ancestor` or below it.
    fn is_within(&self, id: CollectionId, ancestor: CollectionId) -> bool {
        let mut current = Some(id);
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            current = self.get(id).and_then(|collection| collection.parent);
        }
        false
    }

    /// The sets `id` can move into (or a new one go into): every set but
    /// `id` itself and those below it, by path.
    fn parent_choices(&self, moving: Option<CollectionId>) -> Vec<(CollectionId, String)> {
        let mut sets: Vec<(CollectionId, String)> = self
            .list
            .iter()
            .filter(|collection| collection.kind == CollectionKind::Set)
            .filter(|set| moving.is_none_or(|moving| !self.is_within(set.id, moving)))
            .map(|set| {
                let path = self.path(set.id);
                let label = if path.is_empty() {
                    set.name.clone()
                } else {
                    format!("{path} ▸ {}", set.name)
                };
                (set.id, label)
            })
            .collect();
        sets.sort_by(|a, b| catalog_sqlite::compare_names(&a.1, &b.1));
        sets
    }
}

fn kind_noun(kind: CollectionKind) -> &'static str {
    match kind {
        CollectionKind::Set => "set",
        CollectionKind::Smart => "smart collection",
        _ => "collection",
    }
}

fn photos_label(count: usize) -> String {
    count_label(count, "photo")
}

impl LibraryController {
    /// Whether `photo` is in the target collection (shows ●).
    pub fn in_target(&self, photo: &PhotoId) -> bool {
        self.sidebar.in_target(photo)
    }

    /// Whether the cell at `index` shows ●: its open stack's version is in
    /// the target collection, or its photo is.
    pub(super) fn cell_in_target(&self, index: usize, photo: &PhotoId) -> bool {
        match self.open_version(index) {
            Some(version) => self.sidebar.target_versions.contains(version),
            None => self.in_target(photo),
        }
    }

    pub fn collection(&self, id: CollectionId) -> Option<&Collection> {
        self.sidebar.get(id)
    }

    pub fn quick_collection(&self) -> Option<CollectionId> {
        self.sidebar.quick
    }

    /// `id` as a collection that holds photos, or the target without one.
    pub fn collection_or_target(&self, id: Option<i64>) -> Result<CollectionId, String> {
        let id = match id {
            Some(id) => CollectionId::from_catalog(id),
            None => self.sidebar.target.ok_or("collections are unavailable")?,
        };
        match self.sidebar.get(id) {
            Some(collection) if collection.kind.holds_photos() => Ok(id),
            Some(collection) if collection.kind == CollectionKind::Smart => Err(format!(
                "\"{}\" is a smart collection: its rules choose its photos",
                collection.name
            )),
            Some(collection) => Err(format!(
                "\"{}\" is a set: photos go in its collections",
                collection.name
            )),
            None => Err(format!("there is no collection {}", id.value())),
        }
    }

    /// Any set or collection by id.
    pub fn known_collection(&self, id: i64) -> Result<CollectionId, String> {
        let id = CollectionId::from_catalog(id);
        self.sidebar
            .get(id)
            .map(|collection| collection.id)
            .ok_or_else(|| format!("there is no collection {}", id.value()))
    }

    /// Whether the grid shows a collection whose photos Delete removes.
    pub fn source_removable(&self) -> bool {
        matches!(self.source, Some(Source::Collection(id))
            if self.sidebar.get(id).is_some_and(|collection| collection.kind.holds_photos()))
    }

    /// The sidebar's closed levels and the target, from the layout file;
    /// `sink` is told whenever they change.
    pub fn restore_sidebar(&mut self, prefs: SidebarPrefs, sink: PrefsSink) {
        self.sidebar.closed = prefs.closed;
        self.sidebar.opened = prefs.opened;
        if let Some(target) = prefs.target.map(CollectionId::from_catalog)
            && self
                .sidebar
                .get(target)
                .is_some_and(|collection| collection.kind.holds_photos())
        {
            self.sidebar.target = Some(target);
        }
        self.sidebar.prefs_sink = Some(sink);
        self.reload_target_members();
        self.update_ui();
    }

    /// Reads the collections, the target's members and All Photos' count
    /// from the catalog.
    pub(super) fn load_collections(&mut self) {
        let Ok(catalog) = &self.catalog else {
            return;
        };
        let started = Instant::now();
        match catalog.collections() {
            Ok(list) => {
                self.sidebar.quick = list
                    .iter()
                    .find(|collection| collection.kind == CollectionKind::Quick)
                    .map(|collection| collection.id);
                self.sidebar.list = list;
            }
            Err(error) => eprintln!("library: could not read the collections: {error}"),
        }
        self.sidebar.photo_count = catalog.photo_count().unwrap_or_else(|error| {
            eprintln!("library: could not count the photos: {error}");
            0
        });
        let target_ok = self.sidebar.target.is_some_and(|target| {
            self.sidebar
                .get(target)
                .is_some_and(|collection| collection.kind.holds_photos())
        });
        if !target_ok {
            let had = self.sidebar.target.is_some();
            self.sidebar.target = self.sidebar.quick;
            if had {
                self.sidebar.save();
            }
        }
        eprintln!(
            "library: read {} collections in {} µs",
            self.sidebar.list.len(),
            started.elapsed().as_micros()
        );
        self.smart_collections_loaded();
    }

    /// Every set and collection, as the sidebar lists them.
    pub(super) fn sidebar_collections(&self) -> &[Collection] {
        &self.sidebar.list
    }

    /// Whether collection `id` is smart or a set with a smart one below.
    pub(super) fn sidebar_smart(&self, id: CollectionId) -> bool {
        self.sidebar.is_smart(id)
    }

    /// The counter's counts; returns whether any changed.
    pub(super) fn set_smart_counts(&mut self, counts: HashMap<CollectionId, u64>) -> bool {
        if counts == self.sidebar.smart_counts {
            return false;
        }
        self.sidebar.smart_counts = counts;
        true
    }

    /// One smart collection's count, known before the counter's.
    pub(super) fn set_smart_count(&mut self, id: CollectionId, count: u64) {
        self.sidebar.smart_counts.insert(id, count);
    }

    /// A collection's sets and name ("Trips ▸ Rome").
    pub(super) fn collection_path_name(&self, id: CollectionId) -> String {
        let path = self.sidebar.path(id);
        let name = self.name_of(id);
        if path.is_empty() {
            name
        } else {
            format!("{path} ▸ {name}")
        }
    }

    /// Every set, by path: where a new collection can go.
    pub(super) fn set_choices(&self) -> Vec<(CollectionId, String)> {
        self.sidebar.parent_choices(None)
    }

    /// All Photos' count again, after a scan.
    pub(super) fn recount_photos(&mut self) {
        if let Ok(catalog) = &self.catalog
            && let Ok(count) = catalog.photo_count()
        {
            self.sidebar.photo_count = count;
        }
        self.refresh_missing();
    }

    fn reload_target_members(&mut self) {
        let members = match (&self.catalog, self.sidebar.target) {
            (Ok(catalog), Some(target)) => catalog.collection_members(target),
            _ => Ok(HashSet::new()),
        };
        self.sidebar.target_members = members.unwrap_or_else(|error| {
            eprintln!("library: could not read the target collection: {error}");
            HashSet::new()
        });
        let versions = match (&self.catalog, self.sidebar.target) {
            (Ok(catalog), Some(target)) => catalog.collection_member_versions(target),
            _ => Ok(HashSet::new()),
        };
        self.sidebar.target_versions = versions.unwrap_or_else(|error| {
            eprintln!("library: could not read the target collection's versions: {error}");
            HashSet::new()
        });
    }

    /// Shows `source` in the grid. A folder shows as a click in FOLDERS
    /// shows it ([`Self::browse_folder`]); the other sources are read from
    /// the catalog.
    pub fn show_source(&mut self, source: Source) -> Result<(), String> {
        if let Source::Folder(folder) = &source {
            return self.browse_folder(&folder.clone());
        }
        if let Source::Collection(id) = source
            && self.sidebar.get(id).is_none()
        {
            return Err(format!("there is no collection {}", id.value()));
        }
        if let Source::Keyword(id) = source
            && !self.keywords.tree.contains(id)
        {
            return Err(format!("there is no keyword {}", id.value()));
        }
        if let Source::Volume(volume) = source
            && self.folders.tree.volume(volume).is_none()
        {
            return Err(format!(
                "no folder in the archive on volume {}",
                volume.value()
            ));
        }
        let started = Instant::now();
        let rows = self.read_source_rows(Some(&source))?;
        self.end_survey();
        self.leaving_source(&source);
        if self.source.as_ref() != Some(&source) {
            self.selected = None;
            self.selection.clear();
            self.anchor = None;
            self.scroll = 0.0;
            self.strip.scroll = 0.0;
        }
        self.restore_source_filter(&source);
        self.restore_availability(&source);
        self.source = Some(source);
        self.forget_folder_lists();
        self.status = ScanStatus::Idle;
        self.notice = None;
        self.prioritized.clear();
        let count = rows.len();
        self.replace_rows(rows);
        self.refilter();
        if let Some(app) = self.app.upgrade() {
            app.global::<crate::LibraryState>()
                .set_viewport_y(-self.scroll);
        }
        self.update_filter_suggestions();
        self.update_ui();
        eprintln!(
            "library: showing {} ({count} photos) after {} ms",
            self.source_name(),
            started.elapsed().as_millis()
        );
        Ok(())
    }

    /// The rows of a source the catalog lists (not a folder's, which the
    /// indexer sends).
    pub(super) fn source_rows(&self) -> Result<Vec<LibraryPhoto>, String> {
        self.read_source_rows(self.source.as_ref())
    }

    fn read_source_rows(&self, source: Option<&Source>) -> Result<Vec<LibraryPhoto>, String> {
        let catalog = self
            .catalog
            .as_ref()
            .map_err(|error| format!("The archive can't be opened: {error}"))?;
        let rows = match source {
            Some(Source::All) => catalog.all_photos(&PhotoFilter::default()),
            Some(Source::Collection(id)) => catalog.collection_photos(*id, &PhotoFilter::default()),
            Some(Source::Keyword(id)) => catalog.keyword_photos(*id, &PhotoFilter::default()),
            Some(Source::Volume(volume)) => {
                catalog.photos_on_volume(*volume, &PhotoFilter::default())
            }
            Some(Source::Missing) => catalog.missing_photos(&PhotoFilter::default()),
            Some(Source::Import(import)) => catalog.import_photos(*import, &PhotoFilter::default()),
            _ => return Ok(Vec::new()),
        };
        rows.map_err(|error| format!("could not read the photos: {error}"))
    }

    /// Reads a catalog source's rows again after its members changed. A
    /// current photo that left steps to the one now in its place.
    pub(super) fn reload_source(&mut self) {
        if !matches!(
            self.source,
            Some(
                Source::All
                    | Source::Missing
                    | Source::Import(_)
                    | Source::Collection(_)
                    | Source::Volume(_)
                    | Source::Keyword(_),
            )
        ) {
            return;
        }
        if self.survey_active().is_some() {
            self.sidebar.source_stale = true;
            return;
        }
        let rows = match self.source_rows() {
            Ok(rows) => rows,
            Err(error) => {
                eprintln!("library: {error}");
                return;
            }
        };
        let before = self.selected_index();
        let kept: HashSet<&PhotoId> = rows.iter().map(|photo| &photo.id).collect();
        let lost = self.selected.as_ref().is_some_and(|id| !kept.contains(id));
        if lost {
            self.selected = None;
        }
        self.replace_rows(rows);
        self.refilter();
        if lost
            && let Some(index) = before
            && !self.grid.is_empty()
        {
            self.select_index(index.min(self.grid.len() - 1));
        }
        self.set_scroll(self.scroll);
    }

    /// The source's name: a folder's or volume's, "All Photos", the
    /// collection's or the keyword's.
    pub fn source_name(&self) -> String {
        match &self.source {
            None => String::new(),
            Some(Source::Folder(folder)) => self
                .folders
                .tree
                .node_at(folder)
                .map_or_else(|| folder_name(folder), |node| node.name.clone()),
            Some(Source::Volume(volume)) => self.volume_name(*volume),
            Some(Source::All) => "All Photos".to_owned(),
            Some(Source::Missing) => "Missing Photos".to_owned(),
            Some(Source::Import(_)) => "Previous Import".to_owned(),
            Some(Source::Collection(id)) => self
                .sidebar
                .get(*id)
                .map(|collection| collection.name.clone())
                .unwrap_or_default(),
            Some(Source::Keyword(id)) => self.keywords.tree.name(*id).to_owned(),
        }
    }

    /// The header's label: a folder's volume and path on it ("photo on
    /// nas ▸ 2024 ▸ Rome"), or the source's name with the sets it is in.
    pub(super) fn source_label(&self) -> String {
        match &self.source {
            None => String::new(),
            Some(Source::Folder(folder)) => self
                .place_label(folder)
                .unwrap_or_else(|| folder.display().to_string()),
            Some(Source::Volume(volume)) => self.volume_name(*volume),
            Some(Source::All) => "All Photos".to_owned(),
            Some(Source::Missing) => "Missing Photos".to_owned(),
            Some(Source::Import(_)) => "Previous Import".to_owned(),
            Some(Source::Collection(id)) => {
                let path = self.sidebar.path(*id);
                if path.is_empty() {
                    self.source_name()
                } else {
                    format!("{path} ▸ {}", self.source_name())
                }
            }
            Some(Source::Keyword(id)) => self.keywords.tree.shown_path(*id),
        }
    }

    /// After memberships or collections changed: the list and counts, the
    /// target's members, the shown source and the Info panel.
    pub(super) fn collections_changed(&mut self) {
        self.load_collections();
        self.reload_target_members();
        self.sidebar.generation += 1;
        if let Some(Source::Collection(id)) = self.source
            && self.sidebar.get(id).is_none()
        {
            // Its collection was deleted: All Photos shows instead.
            if let Err(error) = self.show_source(Source::All) {
                eprintln!("library: {error}");
            }
        } else {
            self.reload_source();
        }
        self.update_ui();
    }

    fn catalog_for_collections(&mut self) -> Result<&mut catalog_sqlite::Library, String> {
        self.catalog
            .as_mut()
            .map_err(|error| format!("collections are unavailable: {error}"))
    }

    pub(super) fn record_collections(&mut self, label: String, ops: Vec<CollectionOp>) {
        if ops.is_empty() {
            return;
        }
        self.record_step(LibraryStep::Collection(CollectionStep { label, ops }));
    }

    pub(super) fn name_of(&self, id: CollectionId) -> String {
        self.sidebar
            .get(id)
            .map(|collection| collection.name.clone())
            .unwrap_or_default()
    }

    /// B: adds `photos` to `collection`, or removes them when every one is
    /// a member already. Returns what it did, for the status line.
    pub fn toggle_in_collection(
        &mut self,
        collection: CollectionId,
        photos: &[PhotoId],
    ) -> Result<String, String> {
        if photos.is_empty() {
            return Err("no photo selected".to_owned());
        }
        let members = if Some(collection) == self.sidebar.target {
            self.sidebar.target_members.clone()
        } else {
            self.catalog_for_collections()?
                .collection_members(collection)
                .map_err(|error| error.to_string())?
        };
        if photos.iter().all(|photo| members.contains(photo)) {
            self.remove_from_collection(collection, photos)
        } else {
            self.add_to_collection(collection, photos)
        }
    }

    /// B in the grid: toggles the selection in `collection` (the target
    /// without one); with `advance` (Shift-B) a single photo moves on to
    /// the next.
    pub fn toggle_selection(
        &mut self,
        collection: Option<i64>,
        advance: bool,
    ) -> Result<String, String> {
        let id = self.collection_or_target(collection)?;
        let photos = self.selection_ids();
        let current = self.selected.clone();
        let message = if self.selected_open_versions().is_empty() {
            self.toggle_in_collection(id, &photos)?
        } else {
            self.toggle_versions_in_collection(id)?
        };
        // A photo that left the shown collection has its successor in
        // its place already.
        if advance
            && photos.len() == 1
            && self.selected == current
            && let Some(next) = self
                .selected_index()
                .and_then(|index| self.next_photo_cell(index))
        {
            self.select_index(next);
        }
        self.reveal_selection();
        Ok(message)
    }

    /// B while surveying: toggles the active photo; Shift-B moves on.
    pub fn toggle_survey_photo(
        &mut self,
        collection: Option<i64>,
        advance: bool,
    ) -> Result<String, String> {
        let id = self.collection_or_target(collection)?;
        let active = self.survey_active().ok_or("nothing is surveyed")?;
        let message = self.toggle_in_collection(id, std::slice::from_ref(&active))?;
        if advance {
            self.survey_next();
        } else {
            self.update_survey();
        }
        Ok(message)
    }

    /// Adds `photos` to `collection` as one undo step.
    pub fn add_to_collection(
        &mut self,
        collection: CollectionId,
        photos: &[PhotoId],
    ) -> Result<String, String> {
        if photos.is_empty() {
            return Err("no photo selected".to_owned());
        }
        let started = Instant::now();
        let name = self.name_of(collection);
        let added = self
            .catalog_for_collections()?
            .add_to_collection(collection, photos)
            .map_err(|error| format!("could not add to {name}: {error}"))?;
        eprintln!(
            "library: added {} of {} photos to a collection in {} µs",
            added.len(),
            photos.len(),
            started.elapsed().as_micros()
        );
        if added.is_empty() {
            return Ok(match photos.len() {
                1 => format!("The photo is already in {name}"),
                count => format!("The {} are already in {name}", photos_label(count)),
            });
        }
        let count = added.len();
        self.record_collections(
            format!("Add {} to {name}", photos_label(count)),
            vec![CollectionOp::Added {
                collection,
                photos: added,
            }],
        );
        self.collections_changed();
        Ok(format!("Added {} to {name}", photos_label(count)))
    }

    /// Removes `photos` from `collection` (never from the catalog or the
    /// disk) as one undo step.
    pub fn remove_from_collection(
        &mut self,
        collection: CollectionId,
        photos: &[PhotoId],
    ) -> Result<String, String> {
        if photos.is_empty() {
            return Err("no photo selected".to_owned());
        }
        let name = self.name_of(collection);
        let removed = self
            .catalog_for_collections()?
            .remove_from_collection(collection, photos)
            .map_err(|error| format!("could not remove from {name}: {error}"))?;
        if removed.is_empty() {
            return Ok(match photos.len() {
                1 => format!("The photo is not in {name}"),
                count => format!("None of the {} is in {name}", photos_label(count)),
            });
        }
        let count = removed.len();
        self.record_collections(
            format!("Remove {} from {name}", photos_label(count)),
            vec![CollectionOp::Removed {
                collection,
                memberships: removed,
            }],
        );
        self.collections_changed();
        Ok(format!("Removed {} from {name}", photos_label(count)))
    }

    /// Delete or Backspace with a collection as the source: removes the
    /// selection from it.
    pub fn remove_selection_from_source(&mut self) -> Result<String, String> {
        let Some(Source::Collection(id)) = self.source else {
            return Err("the grid does not show a collection".to_owned());
        };
        if !self.source_removable() {
            return Err("photos are removed from a set's collections, not from the set".to_owned());
        }
        if !self.selected_open_versions().is_empty() {
            return self.remove_looks_from_collection(id);
        }
        let photos = self.selection_ids();
        self.remove_from_collection(id, &photos)
    }

    /// The exact versions B, Add and Remove apply to in the grid when an
    /// open stack's cells are selected (#320 step 3): each selected cell's
    /// version, a closed stack's current one. `None` without open cells
    /// selected, when they apply to photos.
    pub fn grid_look_versions(&self) -> Result<Option<Vec<VersionId>>, String> {
        if self.selected_open_versions().is_empty() {
            return Ok(None);
        }
        let mut versions = Vec::new();
        for (photo, version) in self.selected_cell_ids() {
            match version {
                Some(version) => versions.push(version),
                None => versions.push(self.current_version(&photo)?.id),
            }
        }
        Ok(Some(versions))
    }

    /// Add to Collection from the grid: the selected cells' exact versions
    /// when an open stack's cells are selected, else `photos`.
    pub fn add_selection_to_collection(
        &mut self,
        collection: CollectionId,
        photos: &[PhotoId],
    ) -> Result<String, String> {
        match self.grid_look_versions()? {
            Some(versions) => self.add_versions_to(collection, &versions),
            None => self.add_to_collection(collection, photos),
        }
    }

    /// Remove from a named collection from the grid: as
    /// [`Self::add_selection_to_collection`].
    pub fn remove_selection_from_collection(
        &mut self,
        collection: CollectionId,
        photos: &[PhotoId],
    ) -> Result<String, String> {
        match self.grid_look_versions()? {
            Some(versions) => self.remove_versions_from(collection, &versions),
            None => self.remove_from_collection(collection, photos),
        }
    }

    /// B with an open stack's cells selected: toggles exactly those
    /// versions in `collection`, as one undo step.
    fn toggle_versions_in_collection(
        &mut self,
        collection: CollectionId,
    ) -> Result<String, String> {
        let versions = self.grid_look_versions()?.unwrap_or_default();
        let members = self
            .catalog_for_collections()?
            .collection_member_versions(collection)
            .map_err(|error| error.to_string())?;
        if versions.iter().all(|version| members.contains(version)) {
            self.remove_versions_from(collection, &versions)
        } else {
            self.add_versions_to(collection, &versions)
        }
    }

    /// Adds exactly `versions` to `collection` as one undo step.
    fn add_versions_to(
        &mut self,
        collection: CollectionId,
        versions: &[VersionId],
    ) -> Result<String, String> {
        if versions.is_empty() {
            return Err("no version selected".to_owned());
        }
        let name = self.name_of(collection);
        let memberships = self
            .catalog_for_collections()?
            .add_versions_to_collection(collection, versions)
            .map_err(|error| format!("could not add to {name}: {error}"))?;
        if memberships.is_empty() {
            return Ok(format!("The versions are already in {name}"));
        }
        let label = versions_label(memberships.len());
        self.record_collections(
            format!("Add {label} to {name}"),
            vec![CollectionOp::AddedVersions {
                collection,
                memberships,
            }],
        );
        self.collections_changed();
        Ok(format!("Added {label} to {name}"))
    }

    /// Removes exactly `versions` from `collection`, leaving the photos'
    /// other versions in it, as one undo step.
    fn remove_versions_from(
        &mut self,
        collection: CollectionId,
        versions: &[VersionId],
    ) -> Result<String, String> {
        if versions.is_empty() {
            return Err("no version selected".to_owned());
        }
        let name = self.name_of(collection);
        let memberships = self
            .catalog_for_collections()?
            .remove_versions_from_collection(collection, versions)
            .map_err(|error| format!("could not remove from {name}: {error}"))?;
        if memberships.is_empty() {
            return Ok(format!("None of these versions is in {name}"));
        }
        let label = versions_label(memberships.len());
        self.record_collections(
            format!("Remove {label} from {name}"),
            vec![CollectionOp::RemovedVersions {
                collection,
                memberships,
            }],
        );
        self.collections_changed();
        Ok(format!("Removed {label} from {name}"))
    }

    /// Delete in a collection with an open stack's cells selected: takes
    /// out exactly those versions, and the other selected photos whole, as
    /// one undo step.
    fn remove_looks_from_collection(&mut self, collection: CollectionId) -> Result<String, String> {
        let versions = self.selected_open_versions();
        let photos: Vec<PhotoId> = self
            .selected_cell_ids()
            .into_iter()
            .filter(|(_, version)| {
                version
                    .as_ref()
                    .is_none_or(|version| !versions.contains(version))
            })
            .map(|(photo, _)| photo)
            .collect();
        let name = self.name_of(collection);
        let catalog = self.catalog_for_collections()?;
        let failed =
            |error: catalog_sqlite::CatalogError| format!("could not remove from {name}: {error}");
        let removed_versions = catalog
            .remove_versions_from_collection(collection, &versions)
            .map_err(failed)?;
        let removed_photos = if photos.is_empty() {
            Vec::new()
        } else {
            catalog
                .remove_from_collection(collection, &photos)
                .map_err(failed)?
        };
        let count = removed_versions.len() + removed_photos.len();
        if count == 0 {
            return Ok(format!("None of these versions is in {name}"));
        }
        let mut ops = vec![CollectionOp::RemovedVersions {
            collection,
            memberships: removed_versions,
        }];
        if !removed_photos.is_empty() {
            ops.push(CollectionOp::Removed {
                collection,
                memberships: removed_photos,
            });
        }
        let label = versions_label(count);
        self.record_collections(format!("Remove {label} from {name}"), ops);
        self.collections_changed();
        Ok(format!("Removed {label} from {name}"))
    }

    /// Empties the Quick Collection as one undo step.
    pub fn clear_quick_collection(&mut self) -> Result<String, String> {
        let quick = self.sidebar.quick.ok_or("collections are unavailable")?;
        let members: Vec<PhotoId> = self
            .catalog_for_collections()?
            .collection_members(quick)
            .map_err(|error| error.to_string())?
            .into_iter()
            .collect();
        if members.is_empty() {
            return Ok("The Quick Collection is empty".to_owned());
        }
        let removed = self
            .catalog_for_collections()?
            .remove_from_collection(quick, &members)
            .map_err(|error| format!("could not clear the Quick Collection: {error}"))?;
        let count = removed.len();
        self.record_collections(
            "Clear Quick Collection".to_owned(),
            vec![CollectionOp::Removed {
                collection: quick,
                memberships: removed,
            }],
        );
        self.collections_changed();
        Ok(format!(
            "Removed {} from Quick Collection",
            photos_label(count)
        ))
    }

    /// New Collection… (or a set): creates it inside `parent`, adds
    /// `photos`, with `take_quick` moves the Quick Collection's photos into
    /// it, and with `target` makes it the target. One undo step.
    pub fn create_collection(
        &mut self,
        kind: CollectionKind,
        name: &str,
        parent: Option<CollectionId>,
        photos: &[PhotoId],
        take_quick: bool,
        target: bool,
    ) -> Result<(CollectionId, String), String> {
        let quick = self.sidebar.quick;
        let catalog = self.catalog_for_collections()?;
        let made = catalog
            .create_collection(kind, name, parent)
            .map_err(|error| error.to_string())?;
        let id = made.id;
        let snapshot = catalog
            .collection_snapshot(id)
            .map_err(|error| error.to_string())?;
        let mut ops = vec![CollectionOp::Created { made: snapshot }];
        let mut photos = photos.to_vec();
        let mut taken = Vec::new();
        if kind == CollectionKind::Collection
            && take_quick
            && let Some(quick) = quick
        {
            let members = catalog
                .collection_members(quick)
                .map_err(|error| error.to_string())?;
            let mut members: Vec<PhotoId> = members.into_iter().collect();
            members.sort();
            photos.extend(members.iter().cloned());
            taken = members;
        }
        if kind == CollectionKind::Collection && !photos.is_empty() {
            let added = catalog
                .add_to_collection(id, &photos)
                .map_err(|error| error.to_string())?;
            if !added.is_empty() {
                ops.push(CollectionOp::Added {
                    collection: id,
                    photos: added,
                });
            }
        }
        if let Some(quick) = quick
            && !taken.is_empty()
        {
            let removed = catalog
                .remove_from_collection(quick, &taken)
                .map_err(|error| error.to_string())?;
            ops.push(CollectionOp::Removed {
                collection: quick,
                memberships: removed,
            });
        }
        let noun = kind_noun(kind);
        self.record_collections(format!("New {noun} {}", made.name), ops);
        self.collections_changed();
        if target && kind == CollectionKind::Collection {
            self.set_target(id)?;
        }
        Ok((id, format!("Made the {noun} {}", made.name)))
    }

    pub fn rename_collection(&mut self, id: CollectionId, name: &str) -> Result<String, String> {
        let before = self
            .catalog_for_collections()?
            .rename_collection(id, name)
            .map_err(|error| error.to_string())?;
        let after = self
            .catalog_for_collections()?
            .collection(id)
            .ok()
            .flatten()
            .map_or_else(|| name.trim().to_owned(), |collection| collection.name);
        if before == after {
            return Ok(String::new());
        }
        self.record_collections(
            format!("Rename {before} to {after}"),
            vec![CollectionOp::Renamed {
                collection: id,
                before: before.clone(),
                after: after.clone(),
            }],
        );
        self.collections_changed();
        Ok(format!("Renamed {before} to {after}"))
    }

    pub fn move_collection(
        &mut self,
        id: CollectionId,
        parent: Option<CollectionId>,
    ) -> Result<String, String> {
        let name = self.name_of(id);
        let before = self
            .catalog_for_collections()?
            .move_collection(id, parent)
            .map_err(|error| error.to_string())?;
        if before == parent {
            return Ok(String::new());
        }
        let place = parent.map_or_else(|| "Top Level".to_owned(), |set| self.name_of(set));
        self.record_collections(
            format!("Move {name} to {place}"),
            vec![CollectionOp::Moved {
                collection: id,
                before,
                after: parent,
            }],
        );
        // A moved set opens where it lands.
        if let Some(set) = parent {
            self.sidebar.closed.remove(&RowKey::Collection(set).text());
        }
        self.collections_changed();
        Ok(format!("Moved {name} to {place}"))
    }

    /// Deletes a set or collection with everything in it; photos are never
    /// touched. The Quick Collection becomes the target when the target
    /// goes.
    pub fn delete_collection(&mut self, id: CollectionId) -> Result<String, String> {
        let collection = self
            .sidebar
            .get(id)
            .cloned()
            .ok_or_else(|| format!("there is no collection {}", id.value()))?;
        let deleted = self
            .catalog_for_collections()?
            .delete_collection(id)
            .map_err(|error| error.to_string())?;
        let noun = kind_noun(collection.kind);
        self.record_collections(
            format!("Delete {noun} {}", collection.name),
            vec![CollectionOp::Deleted { deleted }],
        );
        self.collections_changed();
        Ok(format!("Deleted the {noun} {}", collection.name))
    }

    /// Set as Target Collection: B adds to it from now on.
    pub fn set_target(&mut self, id: CollectionId) -> Result<String, String> {
        let collection = self.collection_or_target(Some(id.value()))?;
        self.sidebar.target = Some(collection);
        self.sidebar.save();
        self.reload_target_members();
        self.update_ui();
        Ok(format!("B adds to {} now", self.name_of(collection)))
    }

    /// Undoes (or with `redo`, redoes) a collection step.
    pub(super) fn replay_collections(
        &mut self,
        step: &CollectionStep,
        redo: bool,
    ) -> Result<(), String> {
        let catalog = self.catalog_for_collections()?;
        let failed = |error: catalog_sqlite::CatalogError| error.to_string();
        let ops: Vec<&CollectionOp> = if redo {
            step.ops.iter().collect()
        } else {
            step.ops.iter().rev().collect()
        };
        for op in ops {
            match (op, redo) {
                (CollectionOp::Added { collection, photos }, false) => {
                    catalog
                        .remove_from_collection(*collection, photos)
                        .map_err(failed)?;
                }
                (CollectionOp::Added { collection, photos }, true) => {
                    catalog
                        .add_to_collection(*collection, photos)
                        .map_err(failed)?;
                }
                (
                    CollectionOp::Removed {
                        collection,
                        memberships,
                    },
                    false,
                ) => {
                    catalog
                        .restore_memberships(*collection, memberships)
                        .map_err(failed)?;
                }
                (
                    CollectionOp::Removed {
                        collection,
                        memberships,
                    },
                    true,
                ) => {
                    let photos: Vec<PhotoId> = memberships
                        .iter()
                        .map(|membership| membership.photo.clone())
                        .collect();
                    catalog
                        .remove_from_collection(*collection, &photos)
                        .map_err(failed)?;
                }
                (
                    CollectionOp::AddedVersions {
                        collection,
                        memberships,
                    },
                    false,
                )
                | (
                    CollectionOp::RemovedVersions {
                        collection,
                        memberships,
                    },
                    true,
                ) => {
                    let versions: Vec<VersionId> = memberships
                        .iter()
                        .map(|membership| membership.version.clone())
                        .collect();
                    catalog
                        .remove_versions_from_collection(*collection, &versions)
                        .map_err(failed)?;
                }
                (
                    CollectionOp::AddedVersions {
                        collection,
                        memberships,
                    },
                    true,
                )
                | (
                    CollectionOp::RemovedVersions {
                        collection,
                        memberships,
                    },
                    false,
                ) => {
                    catalog
                        .restore_memberships(*collection, memberships)
                        .map_err(failed)?;
                }
                (CollectionOp::Created { made }, false) => {
                    if let Some(id) = made.id() {
                        catalog.delete_collection(id).map_err(failed)?;
                    }
                }
                (CollectionOp::Created { made }, true) => {
                    catalog.restore_collections(made).map_err(failed)?;
                }
                (
                    CollectionOp::Renamed {
                        collection,
                        before,
                        after,
                    },
                    redo,
                ) => {
                    let name = if redo { after } else { before };
                    catalog
                        .rename_collection(*collection, name)
                        .map_err(failed)?;
                }
                (
                    CollectionOp::Moved {
                        collection,
                        before,
                        after,
                    },
                    redo,
                ) => {
                    let parent = if redo { *after } else { *before };
                    catalog
                        .move_collection(*collection, parent)
                        .map_err(failed)?;
                }
                (CollectionOp::Deleted { deleted }, false) => {
                    catalog.restore_collections(deleted).map_err(failed)?;
                }
                (CollectionOp::Deleted { deleted }, true) => {
                    if let Some(id) = deleted.id() {
                        catalog.delete_collection(id).map_err(failed)?;
                    }
                }
                (
                    CollectionOp::Rules {
                        collection,
                        before,
                        after,
                    },
                    redo,
                ) => {
                    let rules = if redo { after } else { before };
                    catalog
                        .set_smart_rules(*collection, rules)
                        .map_err(failed)?;
                }
            }
        }
        self.collections_changed();
        Ok(())
    }

    /// Whether a level is open: one open by default unless closed, one
    /// closed by default only if opened.
    pub(super) fn is_row_open(&self, key: &RowKey, by_default: bool) -> bool {
        let text = key.text();
        if by_default {
            !self.sidebar.closed.contains(&text)
        } else {
            self.sidebar.opened.contains(&text)
        }
    }

    /// Opens or closes a level; returns whether that changed anything.
    pub(super) fn set_row_open(&mut self, key: &RowKey, by_default: bool, open: bool) -> bool {
        let text = key.text();
        let changed = match (by_default, open) {
            (true, true) => self.sidebar.closed.remove(&text),
            (true, false) => self.sidebar.closed.insert(text),
            (false, true) => self.sidebar.opened.insert(text),
            (false, false) => self.sidebar.opened.remove(&text),
        };
        if changed {
            self.sidebar.save();
        }
        changed
    }

    /// The key of sidebar row `index`.
    pub(super) fn sidebar_key(&self, index: usize) -> Option<RowKey> {
        self.sidebar.keys.get(index).cloned()
    }

    /// The index of the sidebar row `key`, if it shows.
    pub(super) fn sidebar_index(&self, key: &RowKey) -> Option<usize> {
        self.sidebar.keys.iter().position(|shown| shown == key)
    }

    /// The sidebar's rows: CATALOG (All Photos and the Quick Collection),
    /// FOLDERS' volumes and folders (#227, `folders.rs`), then
    /// COLLECTIONS' tree, then KEYWORDS (`keywords.rs`), open levels only.
    fn sidebar_rows(&self) -> Vec<(RowKey, SidebarRow)> {
        let current = match &self.source {
            Some(Source::All) => Some(RowKey::All),
            Some(Source::Missing) => Some(RowKey::Missing),
            Some(Source::Import(_)) => Some(RowKey::Import),
            Some(Source::Folder(_) | Source::Volume(_)) => self.current_place_key(),
            Some(Source::Collection(id)) => Some(RowKey::Collection(*id)),
            Some(Source::Keyword(id)) => Some(RowKey::Keyword(*id)),
            None => None,
        };
        let open = |key: &RowKey| self.is_row_open(key, true);
        let row =
            |key: &RowKey, kind: &str, name: &str, count: Option<u64>, depth: usize| SidebarRow {
                kind: kind.into(),
                key: key.text().into(),
                id: match key {
                    RowKey::Collection(id) => i32::try_from(id.value()).unwrap_or(0),
                    _ => 0,
                },
                name: name.into(),
                count: count
                    .map(|count| group_digits(usize::try_from(count).unwrap_or(usize::MAX)))
                    .unwrap_or_default()
                    .into(),
                depth: depth as i32,
                expandable: false,
                expanded: false,
                target: matches!(key, RowKey::Collection(id) if Some(*id) == self.sidebar.target),
                current: current.as_ref() == Some(key),
                ..SidebarRow::default()
            };
        let mut rows = Vec::new();
        let catalog = RowKey::Section("catalog");
        let mut heading = row(&catalog, "section", "Archive", None, 0);
        heading.expandable = true;
        heading.expanded = open(&catalog);
        rows.push((catalog.clone(), heading));
        if open(&catalog) {
            let all = RowKey::All;
            let entry = row(&all, "all", "All Photos", Some(self.sidebar.photo_count), 1);
            rows.push((all, entry));
            if let Some(quick) = self.sidebar.quick.and_then(|id| self.sidebar.get(id)) {
                let key = RowKey::Collection(quick.id);
                let mut entry = row(&key, "quick", &quick.name, Some(quick.photos), 1);
                // Its widget id is `sidebar.quick` in every catalog.
                entry.key = "quick".into();
                rows.push((key, entry));
            }
            // Previous Import (#305), once there has been one.
            if let Some(last) = &self.importing.last {
                let key = RowKey::Import;
                let entry = row(&key, "import", "Previous Import", Some(last.photos), 1);
                rows.push((key, entry));
            }
            // Missing Photos (#227 step 4), while there are any.
            if self.relinking.missing > 0 {
                let key = RowKey::Missing;
                let entry = row(
                    &key,
                    "missing",
                    "Missing Photos",
                    Some(self.relinking.missing),
                    1,
                );
                rows.push((key, entry));
            }
        }
        let is_open = |key: &RowKey, by_default: bool| self.is_row_open(key, by_default);
        rows.extend(self.folder_rows(current.as_ref(), &is_open));
        let section = RowKey::Section("collections");
        let mut heading = row(&section, "section", "Collections", None, 0);
        heading.expandable = true;
        heading.expanded = open(&section);
        heading.addable = true;
        rows.push((section.clone(), heading));
        if open(&section) {
            let mut children: HashMap<Option<CollectionId>, Vec<&Collection>> = HashMap::new();
            for collection in &self.sidebar.list {
                if collection.kind != CollectionKind::Quick {
                    children
                        .entry(collection.parent)
                        .or_default()
                        .push(collection);
                }
            }
            let mut stack: Vec<(&Collection, usize)> = children
                .get(&None)
                .map(|top| {
                    top.iter()
                        .rev()
                        .map(|collection| (*collection, 1))
                        .collect()
                })
                .unwrap_or_default();
            while let Some((collection, depth)) = stack.pop() {
                let key = RowKey::Collection(collection.id);
                let kind = match collection.kind {
                    CollectionKind::Set => "set",
                    CollectionKind::Smart => "smart",
                    _ => "collection",
                };
                let count = self.sidebar.count(collection);
                let mut entry = row(&key, kind, &collection.name, count, depth);
                if collection.kind != CollectionKind::Smart {
                    entry.offline_capable = true;
                    if self.collection_marked(collection.id) {
                        entry.offline = "pin".into();
                    }
                }
                let below = children.get(&Some(collection.id));
                if collection.kind == CollectionKind::Set {
                    entry.expandable = below.is_some_and(|below| !below.is_empty());
                    entry.expanded = entry.expandable && open(&key);
                    if entry.expanded
                        && let Some(below) = below
                    {
                        stack.extend(below.iter().rev().map(|child| (*child, depth + 1)));
                    }
                }
                rows.push((key, entry));
            }
        }
        rows.extend(self.keyword_rows(current.as_ref()));
        rows
    }

    /// Publishes the sidebar's rows and the target's name; the current
    /// source's row is highlighted when the source changes.
    pub(super) fn publish_sidebar(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let rows = self.sidebar_rows();
        let current = rows
            .iter()
            .position(|(_, row)| row.current)
            .map(|index| (index, rows[index].0.text()));
        let (keys, rows): (Vec<RowKey>, Vec<SidebarRow>) = rows.into_iter().unzip();
        // Row by row, so the keyword filter field keeps its focus.
        let model = &self.sidebar.rows;
        for (index, row) in rows.iter().enumerate() {
            match model.row_data(index) {
                Some(shown) if shown == *row => {}
                Some(_) => model.set_row_data(index, row.clone()),
                None => model.push(row.clone()),
            }
        }
        while model.row_count() > rows.len() {
            model.remove(model.row_count() - 1);
        }
        self.sidebar.keys = keys;
        let state = app.global::<CollectionState>();
        let current_key = current.as_ref().map(|(_, key)| key.clone());
        if current_key != self.sidebar.shown_current {
            self.sidebar.shown_current = current_key;
            if let Some((index, _)) = current {
                state.set_highlighted(index as i32);
            }
        }
        // The headings' rows, for the sidebar's taller section headings
        // (#314).
        let headings: Vec<i32> = self
            .sidebar
            .keys
            .iter()
            .enumerate()
            .filter(|(_, key)| matches!(key, RowKey::Section(_)))
            .map(|(index, _)| index as i32)
            .collect();
        if !state.get_heading_rows().iter().eq(headings.iter().copied()) {
            state.set_heading_rows(slint::ModelRc::new(VecModel::from(headings)));
        }
        let highlighted = state.get_highlighted();
        if highlighted >= self.sidebar.keys.len() as i32 {
            state.set_highlighted(self.sidebar.keys.len() as i32 - 1);
        }
        let target = self
            .sidebar
            .target
            .map(|id| self.name_of(id))
            .unwrap_or_default();
        if state.get_target_name() != target.as_str() {
            state.set_target_name(target.into());
        }
        self.publish_folders();
    }

    /// A click on (or Return on) sidebar row `index`: the source it names,
    /// or for a section heading, its level opened or closed.
    pub fn activate_row(&mut self, index: usize) -> Option<Source> {
        let key = self.sidebar.keys.get(index)?.clone();
        match key {
            RowKey::Section(_) => {
                let open = self.sidebar.closed.contains(&key.text());
                self.expand_row(index, open);
                None
            }
            RowKey::All => Some(Source::All),
            RowKey::Missing => Some(Source::Missing),
            RowKey::Import => self
                .importing
                .last
                .as_ref()
                .map(|last| Source::Import(last.id)),
            RowKey::Volume(_) | RowKey::Folder(..) => self.place_source(&key),
            RowKey::Collection(id) => Some(Source::Collection(id)),
            RowKey::Keyword(id) => Some(Source::Keyword(id)),
            RowKey::KeywordFilter => None,
        }
    }

    /// Opens or closes sidebar row `index`'s level, remembered with the
    /// layout.
    pub fn expand_row(&mut self, index: usize, open: bool) {
        let Some(key) = self.sidebar.keys.get(index).cloned() else {
            return;
        };
        let by_default = self.place_open_by_default(&key);
        if self.set_row_open(&key, by_default, open) {
            self.publish_sidebar();
        }
    }

    /// Opens or closes (toggles without `open`) a section
    /// (`section.catalog`, `section.folders`, `section.collections`,
    /// `section.keywords`), a volume (`volume.<id>`), a folder
    /// (`folder.<volume>:<path>`), a set (`collection.<id>`) or a keyword
    /// (`keyword.<id>`).
    pub fn expand_key(&mut self, key: &str, open: Option<bool>) -> Result<(), String> {
        let row = match key {
            "section.catalog" => Some(RowKey::Section("catalog")),
            "section.folders" => Some(RowKey::Section("folders")),
            "section.collections" => Some(RowKey::Section("collections")),
            "section.keywords" => Some(RowKey::Section("keywords")),
            _ => key
                .strip_prefix("collection.")
                .and_then(|id| id.parse::<i64>().ok())
                .map(CollectionId::from_catalog)
                .filter(|id| self.sidebar.get(*id).is_some())
                .map(RowKey::Collection)
                .or_else(|| {
                    key.strip_prefix("keyword.")
                        .and_then(|id| id.parse::<i64>().ok())
                        .and_then(|id| self.known_keyword(id).ok())
                        .map(RowKey::Keyword)
                })
                .or_else(|| folders::parse_key(key).filter(|row| self.knows_place(row))),
        };
        let Some(row) = row else {
            return Err(format!("no sidebar row {key}"));
        };
        let by_default = self.place_open_by_default(&row);
        let open = open.unwrap_or_else(|| !self.is_row_open(&row, by_default));
        if self.set_row_open(&row, by_default, open) {
            self.publish_sidebar();
        }
        Ok(())
    }

    /// The collection sidebar row `index` names, if it names one.
    pub fn row_collection(&self, index: usize) -> Option<CollectionId> {
        match self.sidebar.keys.get(index)? {
            RowKey::Collection(id) => Some(*id),
            _ => None,
        }
    }

    /// The set the sidebar's highlighted row is (or is in): New
    /// Collection…'s default Inside.
    pub fn highlighted_set(&self) -> Option<CollectionId> {
        let app = self.app.upgrade()?;
        let index = usize::try_from(app.global::<CollectionState>().get_highlighted()).ok()?;
        let id = self.row_collection(index)?;
        let collection = self.sidebar.get(id)?;
        match collection.kind {
            CollectionKind::Set => Some(id),
            _ => collection.parent,
        }
    }

    fn open_dialog(&mut self, dialog: Dialog) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<CollectionState>();
        state.set_dialog_error(SharedString::new());
        state.set_dialog_note(SharedString::new());
        let parent_items = |moving: Option<CollectionId>| {
            let mut items = vec![DropdownItem {
                label: "Top Level".into(),
                id: "0".into(),
                removable: false,
            }];
            items.extend(
                self.sidebar
                    .parent_choices(moving)
                    .into_iter()
                    .map(|(id, label)| DropdownItem {
                        label: label.into(),
                        id: id.value().to_string().into(),
                        removable: false,
                    }),
            );
            Rc::new(VecModel::from(items))
        };
        let choose_parent = |parent: Option<CollectionId>, items: &Rc<VecModel<DropdownItem>>| {
            let id = parent.map_or(0, CollectionId::value).to_string();
            let label = items
                .iter()
                .find(|item| item.id.as_str() == id)
                .map(|item| item.label.clone())
                .unwrap_or_else(|| "Top Level".into());
            state.set_parent_id(id.into());
            state.set_parent_label(label);
        };
        match &dialog {
            Dialog::New { kind, photos } => {
                let items = parent_items(None);
                choose_parent(self.highlighted_set(), &items);
                state.set_parent_items(items.into());
                let set = *kind == CollectionKind::Set;
                state.set_dialog(if set { "set" } else { "collection" }.into());
                state.set_dialog_title(
                    if set {
                        "New Collection Set"
                    } else {
                        "New Collection"
                    }
                    .into(),
                );
                if set {
                    state.set_dialog_note(
                        "A set holds collections and other sets; its count is every photo in them."
                            .into(),
                    );
                }
                state.set_confirm_label("Create".into());
                state.set_dialog_name(SharedString::new());
                state.set_selection_count(photos.len() as i32);
                let quick = self
                    .sidebar
                    .quick
                    .and_then(|id| self.sidebar.get(id))
                    .map_or(0, |quick| quick.photos);
                state.set_quick_count(i32::try_from(quick).unwrap_or(i32::MAX));
                state.set_add_selection(!photos.is_empty());
                state.set_add_quick(false);
                state.set_set_target(false);
            }
            Dialog::Rename(id) => {
                let collection = self.name_of(*id);
                state.set_dialog("rename".into());
                state.set_dialog_title(format!("Rename {collection}").into());
                state.set_confirm_label("Rename".into());
                state.set_dialog_name(collection.into());
            }
            Dialog::RenameVolume(volume) => {
                let name = self.volume_name(*volume);
                state.set_dialog("rename".into());
                state.set_dialog_title(format!("Rename {name}").into());
                state.set_dialog_note(
                    "The name shows in this app only; the volume keeps its own. Clear it to \
                     go back to the volume's own name."
                        .into(),
                );
                state.set_confirm_label("Rename".into());
                state.set_dialog_name(name.into());
            }
            Dialog::Move(id) => {
                let items = parent_items(Some(*id));
                let parent = self
                    .sidebar
                    .get(*id)
                    .and_then(|collection| collection.parent);
                choose_parent(parent, &items);
                state.set_parent_items(items.into());
                state.set_dialog("move".into());
                state.set_dialog_title(format!("Move {}", self.name_of(*id)).into());
                state.set_confirm_label("Move".into());
            }
            Dialog::Delete(id) => {
                let Some(collection) = self.sidebar.get(*id) else {
                    return;
                };
                let inside = self
                    .sidebar
                    .list
                    .iter()
                    .filter(|other| other.id != *id && self.sidebar.is_within(other.id, *id))
                    .count();
                let note = match (collection.kind, inside) {
                    (CollectionKind::Set, 0) => {
                        "The set is empty. Photos are never deleted.".to_owned()
                    }
                    (CollectionKind::Set, 1) => {
                        "It holds 1 collection or set, which goes with it. Photos are never deleted."
                            .to_owned()
                    }
                    (CollectionKind::Set, count) => format!(
                        "It holds {count} collections and sets, which go with it. Photos are \
                         never deleted."
                    ),
                    (CollectionKind::Smart, _) => "Its rules go with it; the photos they match stay \
                         in the archive and on disk. Edit ▸ Undo brings it back."
                        .to_owned(),
                    _ => format!(
                        "It has {}; they stay in the archive and on disk. Edit ▸ Undo brings it \
                         back.",
                        photos_label(usize::try_from(collection.photos).unwrap_or(usize::MAX))
                    ),
                };
                state.set_dialog("delete".into());
                state.set_dialog_title(
                    format!(
                        "Delete the {} {}?",
                        kind_noun(collection.kind),
                        collection.name
                    )
                    .into(),
                );
                state.set_dialog_note(note.into());
                state.set_confirm_label("Delete".into());
            }
            Dialog::Remove(plan) => {
                state.set_dialog("remove".into());
                state.set_dialog_title(plan.title().into());
                state.set_dialog_note(plan.note().into());
                state.set_confirm_label("Remove".into());
            }
            Dialog::Pick { photos, .. } => {
                state.set_dialog("pick".into());
                state.set_dialog_title("Add to Collection".into());
                state.set_dialog_note(
                    match photos.len() {
                        1 => "Adds the photo to the collection you choose.".to_owned(),
                        count => format!(
                            "Adds the {} to the collection you choose.",
                            photos_label(count)
                        ),
                    }
                    .into(),
                );
                state.set_picker_highlighted(0);
                self.sidebar.picker_filter.clear();
            }
        }
        self.sidebar.dialog = Some(dialog);
        self.publish_picker();
    }

    /// New Collection… or New Collection Set…, for `photos` (the
    /// selection, or the photo shown).
    pub fn open_new_dialog(&mut self, kind: CollectionKind, photos: Vec<PhotoId>) {
        let photos = if kind == CollectionKind::Set {
            Vec::new()
        } else {
            photos
        };
        self.open_dialog(Dialog::New { kind, photos });
    }

    /// New Collection… or New Set Inside… a set: Inside starts at it.
    pub fn open_new_dialog_inside(
        &mut self,
        kind: CollectionKind,
        parent: CollectionId,
        photos: Vec<PhotoId>,
    ) {
        self.open_new_dialog(kind, photos);
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<CollectionState>();
            let id = parent.value().to_string();
            if let Some(item) = state
                .get_parent_items()
                .iter()
                .find(|item| item.id.as_str() == id)
            {
                state.set_parent_id(item.id);
                state.set_parent_label(item.label);
            }
        }
    }

    pub fn open_rename_dialog(&mut self, id: CollectionId) -> Result<(), String> {
        self.require_editable(id)?;
        self.open_dialog(Dialog::Rename(id));
        Ok(())
    }

    /// Rename… on a volume's row (#227).
    pub fn open_rename_volume_dialog(&mut self, volume: VolumeId) -> Result<(), String> {
        if self.folders.tree.volume(volume).is_none() {
            return Err(format!("no volume {}", volume.value()));
        }
        self.open_dialog(Dialog::RenameVolume(volume));
        Ok(())
    }

    pub fn open_move_dialog(&mut self, id: CollectionId) -> Result<(), String> {
        self.require_editable(id)?;
        self.open_dialog(Dialog::Move(id));
        Ok(())
    }

    pub fn open_delete_dialog(&mut self, id: CollectionId) -> Result<(), String> {
        self.require_editable(id)?;
        self.open_dialog(Dialog::Delete(id));
        Ok(())
    }

    /// Remove from Catalog…'s confirmation for `plan`.
    pub fn open_remove_dialog(&mut self, plan: super::RemovalPlan) -> Result<(), String> {
        if plan.photos.is_empty() && plan.roots.is_empty() {
            return Err(format!("{} has no photos to remove", plan.name));
        }
        self.open_dialog(Dialog::Remove(Box::new(plan)));
        Ok(())
    }

    /// Whether sidebar row `index` is Missing Photos.
    pub fn row_is_missing(&self, index: usize) -> bool {
        self.sidebar.keys.get(index) == Some(&RowKey::Missing)
    }

    /// Add to Collection…: the picker, for `photos`.
    pub fn open_picker(&mut self, photos: Vec<PhotoId>) -> Result<(), String> {
        if photos.is_empty() {
            return Err("no photo selected".to_owned());
        }
        self.open_dialog(Dialog::Pick {
            photos,
            versions: None,
        });
        Ok(())
    }

    /// Add to Collection… from the grid: an open stack's selected cells
    /// go in as their exact versions.
    pub fn open_grid_picker(&mut self, photos: Vec<PhotoId>) -> Result<(), String> {
        if photos.is_empty() {
            return Err("no photo selected".to_owned());
        }
        let versions = self.grid_look_versions()?;
        self.open_dialog(Dialog::Pick { photos, versions });
        Ok(())
    }

    fn require_editable(&self, id: CollectionId) -> Result<(), String> {
        match self.sidebar.get(id) {
            Some(collection) if collection.kind == CollectionKind::Quick => {
                Err("the Quick Collection cannot be renamed, moved or deleted".to_owned())
            }
            Some(_) => Ok(()),
            None => Err(format!("there is no collection {}", id.value())),
        }
    }

    /// Whether a collection dialog or the picker shows.
    pub fn close_dialog(&mut self) {
        self.sidebar.dialog = None;
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<CollectionState>();
            state.set_dialog(SharedString::new());
            state.set_dialog_error(SharedString::new());
        }
    }

    /// The dialog's Create, Rename, Move or Delete: what it did for the
    /// status line, or why not (shown in the dialog, which stays open).
    pub fn confirm_dialog(&mut self) -> Result<String, String> {
        let Some(dialog) = self.sidebar.dialog.clone() else {
            return Ok(String::new());
        };
        let Some(app) = self.app.upgrade() else {
            return Ok(String::new());
        };
        let state = app.global::<CollectionState>();
        let parent = || {
            state
                .get_parent_id()
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .map(CollectionId::from_catalog)
        };
        let done = match dialog {
            Dialog::New { kind, photos } => {
                let photos = if state.get_add_selection() {
                    photos
                } else {
                    Vec::new()
                };
                self.create_collection(
                    kind,
                    state.get_dialog_name().as_str(),
                    parent(),
                    &photos,
                    state.get_add_quick(),
                    state.get_set_target(),
                )
                .map(|(_, message)| message)
            }
            Dialog::Rename(id) => self.rename_collection(id, state.get_dialog_name().as_str()),
            Dialog::RenameVolume(volume) => {
                let label = state.get_dialog_name().trim().to_owned();
                let label = (!label.is_empty()).then_some(label);
                self.rename_volume(volume, label).map(|()| String::new())
            }
            Dialog::Move(id) => self.move_collection(id, parent()),
            Dialog::Delete(id) => self.delete_collection(id),
            Dialog::Remove(plan) => self.remove_from_catalog(*plan),
            Dialog::Pick { photos, versions } => {
                let index = usize::try_from(state.get_picker_highlighted()).unwrap_or(0);
                self.choose_picked(index, &photos, versions.as_deref())
            }
        };
        match done {
            Ok(message) => {
                self.close_dialog();
                self.update_ui();
                Ok(message)
            }
            Err(error) => {
                state.set_dialog_error(capitalized(&error).into());
                Err(error)
            }
        }
    }

    /// The picker's filter changed.
    pub fn filter_picker(&mut self, text: &str) {
        self.sidebar.picker_filter = text.to_owned();
        if let Some(app) = self.app.upgrade() {
            app.global::<CollectionState>().set_picker_highlighted(0);
        }
        self.publish_picker();
    }

    /// The picker's row `index` was chosen: its photos go in.
    pub fn choose_in_picker(&mut self, index: usize) -> Result<String, String> {
        if let Some(app) = self.app.upgrade() {
            app.global::<CollectionState>()
                .set_picker_highlighted(index as i32);
        }
        self.confirm_dialog()
    }

    fn choose_picked(
        &mut self,
        index: usize,
        photos: &[PhotoId],
        versions: Option<&[VersionId]>,
    ) -> Result<String, String> {
        let id = *self
            .sidebar
            .picker
            .get(index)
            .ok_or("no collection matches")?;
        match versions {
            Some(versions) => self.add_versions_to(id, versions),
            None => self.add_to_collection(id, photos),
        }
    }

    /// The collections the picker lists: those that hold photos whose name
    /// or sets match the filter, the target first.
    fn publish_picker(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if !matches!(self.sidebar.dialog, Some(Dialog::Pick { .. })) {
            return;
        }
        let needle = catalog_sqlite::name_key(&self.sidebar.picker_filter);
        let mut picked: Vec<(CollectionId, String, String)> = self
            .sidebar
            .list
            .iter()
            .filter(|collection| collection.kind.holds_photos())
            .map(|collection| {
                (
                    collection.id,
                    collection.name.clone(),
                    self.sidebar.path(collection.id),
                )
            })
            .filter(|(_, name, path)| {
                needle.is_empty()
                    || catalog_sqlite::name_key(name).contains(&needle)
                    || catalog_sqlite::name_key(path).contains(&needle)
            })
            .collect();
        let target = self.sidebar.target;
        picked.sort_by(|a, b| {
            (Some(b.0) == target)
                .cmp(&(Some(a.0) == target))
                .then_with(|| catalog_sqlite::compare_names(&a.1, &b.1))
        });
        self.sidebar.picker = picked.iter().map(|(id, ..)| *id).collect();
        let rows: Vec<PickerRow> = picked
            .into_iter()
            .map(|(id, name, path)| PickerRow {
                id: i32::try_from(id.value()).unwrap_or(0),
                name: name.into(),
                path: path.into(),
            })
            .collect();
        app.global::<CollectionState>()
            .set_picker_rows(Rc::new(VecModel::from(rows)).into());
    }

    /// The Info panel's Collections row for `photo` (none: hidden).
    pub(super) fn publish_info_collections(&mut self, photo: Option<PhotoId>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<CollectionState>();
        let Some(photo) = photo.filter(|_| self.sidebar.quick.is_some()) else {
            self.sidebar.info = None;
            state.set_info_available(false);
            return;
        };
        let generation = self.sidebar.generation;
        let fresh = self
            .sidebar
            .info
            .as_ref()
            .is_some_and(|(id, seen, _)| *id == photo && *seen == generation);
        if !fresh {
            let ids = match &self.catalog {
                Ok(catalog) => catalog.photo_collections(&photo).unwrap_or_else(|error| {
                    eprintln!("library: could not read the photo's collections: {error}");
                    Vec::new()
                }),
                Err(_) => Vec::new(),
            };
            let mut named: Vec<&Collection> =
                ids.iter().filter_map(|id| self.sidebar.get(*id)).collect();
            named.sort_by(|a, b| catalog_sqlite::compare_names(&a.name, &b.name));
            let ids: Vec<CollectionId> = named.iter().map(|collection| collection.id).collect();
            let chips: Vec<CollectionChip> = named
                .iter()
                .take(INFO_COLLECTIONS)
                .map(|collection| CollectionChip {
                    id: i32::try_from(collection.id.value()).unwrap_or(0),
                    name: collection.name.as_str().into(),
                })
                .collect();
            let names: Vec<&str> = named
                .iter()
                .map(|collection| collection.name.as_str())
                .collect();
            state.set_info_collections(Rc::new(VecModel::from(chips)).into());
            state.set_info_more(named.len().saturating_sub(INFO_COLLECTIONS) as i32);
            state.set_info_names(names.join(", ").into());
            self.sidebar.info = Some((photo, generation, ids));
        }
        state.set_info_available(true);
    }

    /// The Info panel's photo, whose collections it lists.
    pub fn info_photo_id(&self) -> Option<PhotoId> {
        self.sidebar.info.as_ref().map(|(photo, ..)| photo.clone())
    }

    /// `ui.inspect`'s `info.collections`: the Info panel photo's
    /// collections, by name.
    pub(super) fn info_collections_report(&self) -> Value {
        let named: Vec<Value> = self
            .info_collections()
            .into_iter()
            .filter_map(|id| self.sidebar.get(id))
            .map(|collection| json!({ "id": collection.id.value(), "name": collection.name }))
            .collect();
        Value::Array(named)
    }

    /// The Info panel photo's collections, by id.
    pub fn info_collections(&self) -> Vec<CollectionId> {
        self.sidebar
            .info
            .as_ref()
            .map(|(_, _, ids)| ids.clone())
            .unwrap_or_default()
    }

    /// `ui.inspect`'s collection keys: the source, the target, the tree and
    /// the sidebar's rows.
    pub fn inspect_collections(&self) -> Value {
        let mut children: HashMap<Option<CollectionId>, Vec<&Collection>> = HashMap::new();
        for collection in &self.sidebar.list {
            children
                .entry(collection.parent)
                .or_default()
                .push(collection);
        }
        fn tree(
            parent: Option<CollectionId>,
            children: &HashMap<Option<CollectionId>, Vec<&Collection>>,
            sidebar: &Sidebar,
        ) -> Vec<Value> {
            children
                .get(&parent)
                .map(|list| {
                    list.iter()
                        .map(|collection| {
                            let mut entry = json!({
                                "id": collection.id.value(),
                                "kind": collection.kind.as_str(),
                                "name": collection.name,
                                "photos": sidebar.count(collection),
                            });
                            if collection.kind == CollectionKind::Set {
                                entry["children"] =
                                    Value::Array(tree(Some(collection.id), children, sidebar));
                            }
                            entry
                        })
                        .collect()
                })
                .unwrap_or_default()
        }
        let source = match &self.source {
            None => Value::Null,
            Some(Source::Folder(folder)) => json!({
                "kind": "folder",
                "id": self.folders.tree.node_at(folder).and_then(|node| node.folder_id),
                "path": folder.display().to_string(),
                "name": self.source_name(),
                "subfolders": self.include_subfolders(),
            }),
            Some(Source::Volume(volume)) => json!({
                "kind": "volume",
                "id": volume.value(),
                "name": self.source_name(),
            }),
            Some(Source::All) => json!({ "kind": "all", "name": "All Photos" }),
            Some(Source::Missing) => json!({ "kind": "missing", "name": "Missing Photos" }),
            Some(Source::Import(id)) => json!({
                "kind": "import",
                "id": id.value(),
                "name": "Previous Import",
            }),
            Some(Source::Collection(id)) => json!({
                "kind": match self.sidebar.get(*id).map(|collection| collection.kind) {
                    _ if Some(*id) == self.sidebar.quick => "quick",
                    Some(CollectionKind::Set) => "set",
                    Some(CollectionKind::Smart) => "smart",
                    _ => "collection",
                },
                "id": id.value(),
                "name": self.source_name(),
            }),
            Some(Source::Keyword(id)) => json!({
                "kind": "keyword",
                "id": id.value(),
                "name": self.source_name(),
            }),
        };
        let mut source = source;
        if let Value::Object(entry) = &mut source {
            entry.insert("label".to_owned(), json!(self.source_label()));
            entry.insert("photos".to_owned(), json!(self.rows.len()));
        }
        let target = self.sidebar.target.map_or(
            Value::Null,
            |id| json!({ "id": id.value(), "name": self.name_of(id) }),
        );
        let rows: Vec<Value> = self
            .sidebar
            .rows
            .iter()
            .map(|row| {
                json!({
                    "key": row.key.as_str(),
                    "kind": row.kind.as_str(),
                    "name": row.name.as_str(),
                    "count": row.count.as_str(),
                    "depth": row.depth,
                    "expanded": row.expandable.then_some(row.expanded),
                    "target": row.target,
                    "current": row.current,
                    "check": (!row.check.is_empty()).then(|| row.check.to_string()),
                    "badge": row.badge.as_str(),
                    "dimmed": row.dimmed,
                    "locked": row.locked,
                    "busy": row.busy,
                })
            })
            .collect();
        let dialog = match &self.sidebar.dialog {
            None => Value::Null,
            Some(Dialog::New { kind, .. }) => json!(kind_noun(*kind)),
            Some(Dialog::Rename(_)) => json!("rename"),
            Some(Dialog::RenameVolume(_)) => json!("rename-volume"),
            Some(Dialog::Move(_)) => json!("move"),
            Some(Dialog::Delete(_)) => json!("delete"),
            Some(Dialog::Pick { .. }) => json!("pick"),
            Some(Dialog::Remove(_)) => json!("remove"),
        };
        // Remove from Catalog…'s confirmation (#227 step 4).
        let removal = match &self.sidebar.dialog {
            Some(Dialog::Remove(plan)) => json!({
                "photos": plan.photos.len(),
                "folders": plan.roots.len(),
                "title": plan.title(),
                "note": plan.note(),
            }),
            _ => Value::Null,
        };
        let open = |key: &str| !self.sidebar.closed.contains(key);
        json!({
            "source": source,
            "target_collection": target,
            "collections": tree(None, &children, &self.sidebar),
            "sidebar": {
                "sections": {
                    "catalog": open("section.catalog"),
                    "folders": open("section.folders"),
                    "collections": open("section.collections"),
                    "keywords": open("section.keywords"),
                },
                "rows": rows,
            },
            "collection_dialog": dialog,
            "smart_editor": self.inspect_smart_editor(),
            "keywords": self.inspect_keywords(),
            "removal": removal,
        })
    }
}

pub(super) fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// "1 version" or "3 versions".
fn versions_label(count: usize) -> String {
    match count {
        1 => "1 version".to_owned(),
        count => format!("{count} versions"),
    }
}
