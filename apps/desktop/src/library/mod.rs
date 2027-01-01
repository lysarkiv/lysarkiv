//! The Library: open a folder, keep it indexed in the background, and show
//! it as a virtualised thumbnail grid with keyboard selection.
//!
//! [`LibraryController`] owns the folder's rows (in catalog path order,
//! upserted by [`PhotoId`]), the filter (#47) and the grid of the rows that
//! pass it, the selection (the current photo plus any others picked with
//! Shift or Cmd, all by [`PhotoId`], so it survives inserts, rescans and
//! trips to Develop), the grid layout and the decoded thumbnail cache. Slint
//! only draws the recycled tile slots it is given, in the grid and in
//! Develop's filmstrip. Culling (#53) is applied to the selection, or to the
//! photo in Develop, through the catalog's atomic setters; see [`culling`].
//! Pasting or syncing develop settings onto the selection (#58) is one
//! step on the same session undo stack; see [`settings`].
//! The grid's photos, in order, are the [`sequence::PhotoSequence`] that
//! Develop steps through. Each tile shows its photo's look (see [`looks`]):
//! the embedded thumbnail framed by its geometry, or a thumbnail developed
//! with all its settings (#108, [`developed`]). Survey (#132, [`survey`])
//! shows the selection N-up in the grid's place. The Info panel (#191,
//! [`info`]) shows the current photo's metadata, and edits the descriptive
//! fields of it or of the whole selection in the catalog ([`describe`]),
//! one undo step per commit. A Lightroom catalog import (#185, see
//! `crate::lightroom`) is one more step on the same stack.

mod catalog_switch;
pub mod collections;
pub mod culling;
pub mod describe;
mod developed;
mod filmstrip;
pub mod filter;
mod folder_load;
mod folder_previews;
mod folders;
pub mod grid;
mod import;
pub mod info;
mod keywords;
mod looks;
mod lru;
mod messages;
pub(crate) mod metadata_browser;
mod navigation;
pub mod offline;
mod offline_view;
pub mod picker;
mod previews;
pub mod reference;
pub mod relink;
pub mod remove;
pub mod resume;
mod rows;
pub mod sequence;
pub mod settings;
pub(crate) mod sidecars;
mod smart;
mod stacks;
pub mod survey;
mod system_trash;
mod thumbnails;
pub mod versions;
pub mod volumes;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use catalog_sqlite::{
    Availability, Culling, EditCatalog, Flag, ImportId, ImportOutcome, ImportState, IndexState,
    Library, LibraryPhoto, PhotoFilter, PhotoId, RowFacts, ScanOutcome, TreeChange, TreeUndone,
    VolumeId, VolumeKind, VolumeState,
};
use develop_settings::{DevelopSettings, ProcessVersion};
use library_index::{
    IndexConfig, IndexEvent, IndexService, MountSource, OfflineConfig, OfflinePreviews,
    ScanProgress, ThumbnailRebuilder, ThumbnailRequest, VolumeEvent, VolumeMonitor, VolumeQuestion,
    VolumeStatus, offline_message,
};
use lightroom_import::DeltaETask;
use lightroom_import::thumbnails::LightroomThumbnails;
use photo_metadata::{Descriptive, DescriptiveEdits, DescriptiveRecord, EditField, ExportKeywords};
use slint::{ComponentHandle, Model, SharedString, VecModel};

use crate::{
    AppWindow, CompareState, CullInfo, CullState, FilmstripState, FilmstripTile, InfoField,
    InfoRow, InfoState, LayoutState, LibraryState, LibraryTile, TileState, VolumeQuestionState,
};
pub use collections::{SidebarPrefs, Source};
use culling::{CullCommand, CullStep, LibraryHistory, flag_value, label_value, step_label};
use describe::{FieldState, MetadataStep, Target};
use developed::DevelopedRenderer;
use filmstrip::StripLayout;
use filter::{FilterChange, filter_info};
pub use folders::Place;
use grid::{GridLayout, OVERSCAN_ROWS};
use looks::Looks;
pub use navigation::NavKey;
use navigation::navigate;
pub use relink::{RemovalPlan, RemoveScope};
pub use rows::Row;
use sequence::{PhotoSequence, SequenceEntry};
use thumbnails::ThumbnailLoader;

/// Decoded thumbnails kept at least; grows to three screens of tiles.
const MIN_DECODED_THUMBNAILS: usize = 192;
const DECODE_WORKERS: usize = 2;
/// How long a thumbnail waits after its photo changes in Develop before it
/// is developed, so a run of commits (a nudged slider) renders once.
const DEVELOP_DEBOUNCE: Duration = Duration::from_millis(300);

/// Where the catalog and the thumbnail cache live.
#[derive(Clone, Debug)]
pub struct LibraryPaths {
    pub catalog: PathBuf,
    pub cache_dir: PathBuf,
}

impl LibraryPaths {
    pub fn for_bundle(bundle: &Path) -> Self {
        Self {
            catalog: crate::catalogs::bundle::database(bundle),
            cache_dir: bundle.to_path_buf(),
        }
    }
}

/// What a culling command did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Culled {
    /// The undo step's label, e.g. "Pick (3 Photos)".
    pub label: String,
    /// Whether the caller should move to the next photo (auto-advance on
    /// and exactly one photo culled).
    pub advance: bool,
}

/// One step of the Library's undo stack.
#[derive(Clone, Debug, PartialEq)]
enum LibraryStep {
    Cull(CullStep),
    Settings(settings::SettingsStep),
    /// A descriptive field committed in the Info panel (#191).
    Metadata(MetadataStep),
    /// A Lightroom catalog import (#185).
    Import(ImportStep),
    /// Apply Lightroom Collections and Keywords (#228 step 4).
    Backfill(BackfillStep),
    /// Collections and their photos changed (#228).
    Collection(collections::CollectionStep),
    /// Keywords or their photos changed (#228 step 2).
    Keywords(keywords::KeywordStep),
    /// Photos pointed at their files' new place (#227 step 4).
    Relink(relink::RelinkStep),
    /// Photos removed from the catalog (#227 step 4).
    Remove(relink::RemoveStep),
    /// Photos moved to the Trash and removed from the catalog (#316).
    Trash(remove::TrashStep),
    /// Lightroom develop presets imported as Lysarkiv presets (#175).
    PresetImport(PresetImportStep),
    Versions(versions::VersionStep),
}

/// The preset files a Lightroom preset import wrote (#175). Undo removes
/// those still as written; redo writes them again where nothing has taken
/// their place.
#[derive(Clone, Debug, PartialEq)]
struct PresetImportStep {
    label: String,
    written: Vec<preset_import::Written>,
}

/// The photos a Lightroom import changed, before and after: their culling
/// and descriptive edits, and the keywords and collections it placed,
/// assigned and joined (#228 step 4). Undo writes the before states back,
/// takes the keywords and collections out (keeping those used since) and
/// marks the import undone in the log; the links to Lightroom's images
/// stay.
#[derive(Clone, Debug, PartialEq)]
struct ImportStep {
    label: String,
    import: ImportId,
    before: Vec<(PhotoId, ImportState)>,
    after: Vec<(PhotoId, ImportState)>,
    tree: TreeChange,
    /// The develop history step written for each photo whose Lightroom
    /// develop settings it imported (#319).
    develop: Vec<catalog_sqlite::GroupMember>,
}

/// What Apply Lightroom Collections and Keywords did.
#[derive(Clone, Debug, PartialEq)]
struct BackfillStep {
    label: String,
    change: TreeChange,
}

impl LibraryStep {
    fn label(&self) -> &str {
        match self {
            Self::Cull(step) => &step.label,
            Self::Settings(step) => &step.label,
            Self::Metadata(step) => &step.label,
            Self::Import(step) => &step.label,
            Self::Backfill(step) => &step.label,
            Self::Collection(step) => &step.label,
            Self::Keywords(step) => &step.label,
            Self::Relink(step) => &step.label,
            Self::Remove(step) => &step.label,
            Self::Trash(step) => &step.label,
            Self::PresetImport(step) => &step.label,
            Self::Versions(step) => &step.label,
        }
    }

    /// The label reported after undoing or redoing this step, when
    /// `changed` photos were actually changed: a settings step skips
    /// photos edited since.
    fn kept_label(&self, changed: usize, kept: TreeUndone) -> String {
        let label = self.outcome_label(changed);
        let kept = [
            (kept.kept_collections, "collection", "collections"),
            (kept.kept_keywords, "keyword", "keywords"),
        ]
        .into_iter()
        .filter(|(count, _, _)| *count > 0)
        .map(|(count, one, many)| match count {
            1 => format!("1 {one}"),
            count => format!("{count} {many}"),
        })
        .collect::<Vec<_>>();
        match kept.len() {
            0 => label,
            _ => format!("{label} ({} used since were kept)", kept.join(" and ")),
        }
    }

    fn outcome_label(&self, changed: usize) -> String {
        let skipped = match self {
            Self::Cull(_)
            | Self::Metadata(_)
            | Self::Import(_)
            | Self::Backfill(_)
            | Self::Collection(_)
            | Self::Keywords(_)
            | Self::Relink(_)
            | Self::Remove(_)
            | Self::Trash(_)
            | Self::Versions(_)
            | Self::PresetImport(_) => 0,
            Self::Settings(step) => step.members.len().saturating_sub(changed),
        };
        match skipped {
            0 => self.label().to_owned(),
            1 => format!("{} (1 photo edited since was left as is)", self.label()),
            n => format!("{} ({n} photos edited since were left as is)", self.label()),
        }
    }
}

/// What is given a photo's developed thumbnail when it is done.
type TileHook = Box<dyn Fn(&PhotoId, slint::Image)>;

/// The drives that are network shares (#526). An external disk counts as
/// local: it reads about as fast as an internal one. A drive of unknown
/// kind (known only from a path) does too, as it did before.
fn network_volumes(list: &[VolumeStatus]) -> HashSet<VolumeId> {
    list.iter()
        .filter(|status| status.volume.kind == VolumeKind::Network)
        .map(|status| status.volume.id)
        .collect()
}

/// A preset import's undo or redo label, with the presets changed since
/// that it left alone.
fn presets_kept_label(label: String, kept: Option<usize>, how: &str) -> String {
    match kept {
        None | Some(0) => label,
        Some(1) => format!("{label} (1 preset changed since was {how})"),
        Some(count) => format!("{label} ({count} presets changed since were {how})"),
    }
}

/// The photos whose develop settings an import brought.
fn developed_photos(members: &[catalog_sqlite::GroupMember]) -> Vec<PhotoId> {
    members.iter().map(|member| member.photo.clone()).collect()
}

/// The status line once the imported develop settings are measured.
fn delta_e_message(progress: &lightroom_import::DeltaEProgress) -> String {
    let photos = |count: u64| match count {
        1 => "1 photo".to_owned(),
        count => format!("{} photos", group_digits(count as usize)),
    };
    let mut message = match progress.mean() {
        Some(mean) => format!(
            "Imported develop settings: mean ΔE {mean:.1} against Lightroom's previews ({})",
            photos(progress.measured)
        ),
        None => "Imported develop settings: no photo could be compared with Lightroom's \
                 preview"
            .to_owned(),
    };
    if progress.unmeasured > 0 && progress.measured > 0 {
        message.push_str(&format!("; {} not compared", photos(progress.unmeasured)));
    }
    if let Some(why) = progress
        .last_error
        .as_deref()
        .filter(|_| progress.unmeasured > 0)
    {
        message.push_str(&format!(" ({why})"));
    }
    message.push('.');
    message
}

/// What a Library undo or redo did.
#[derive(Clone, Debug, PartialEq)]
pub struct Undone {
    pub label: String,
    /// Photos whose develop settings changed: the Develop view reloads its
    /// photo if it is one of them.
    pub settings_changed: Vec<PhotoId>,
    pub versions_changed: Option<PhotoId>,
    /// The presets folder changed (a preset import, #175): the presets
    /// are read again.
    pub presets_changed: bool,
}

/// A descriptive field being typed in the Info panel, for the photos it
/// was typed for: committed on Enter, when the field loses focus, or when
/// the panel moves on to other photos.
#[derive(Clone, Debug, PartialEq)]
struct PendingEdit {
    field: EditField,
    text: String,
    targets: Vec<PhotoId>,
}

/// Where a draft's photos are looked up when it is committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DraftTargets {
    /// Only the source's rows; photos it no longer shows are left out.
    Source,
    /// The source's rows, then the catalog: for the draft a Lightroom
    /// import held back while its refresh changed the source.
    Catalog,
}

/// How a folder source was opened, so a rescan opens it the same way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FolderMode {
    /// Scanned, cataloguing new photos: a folder opened by path, or an
    /// added folder shown with Settings ▸ Folders' automatic adding on.
    #[default]
    Add,
    /// As `Add`, letting in what an Add import left out there.
    AddExplicitly,
    /// An added folder (catalogued, or inside a catalogued folder) shown
    /// in the sidebar: its catalogued photos are checked, nothing is added
    /// (#399).
    Check,
    /// A folder above the added ones (or outside them) shown in the
    /// sidebar: what the catalog has below it, without a walk of it; the
    /// catalogued folders below are checked in the background (#399).
    Catalog,
}

#[derive(Clone, Debug, PartialEq)]
enum ScanStatus {
    Idle,
    Scanning,
    Finished {
        outcome: ScanOutcome,
        message: Option<String>,
    },
}

struct InfoDetails {
    id: PhotoId,
    read: Option<photo_metadata::PhotoDetails>,
    saved_sidecar: Option<String>,
}

#[derive(Clone, Default)]
struct SourceFilter {
    photos: PhotoFilter,
    metadata: metadata_browser::Selection,
}

pub struct LibraryController {
    app: slint::Weak<AppWindow>,
    catalog: Result<Library, String>,
    index: Option<IndexService>,
    loader: Option<ThumbnailLoader>,
    /// Renders developed thumbnails (#108).
    renderer: Option<DevelopedRenderer>,
    /// Given each photo's developed thumbnail of its current look when it
    /// is done (browse.rs): the Loupe may be waiting for it (#526).
    tile_hook: Option<TileHook>,
    wake_pending: Arc<AtomicBool>,
    /// Wakes the UI thread for background results.
    notify: thumbnails::Notify,
    /// Missing Photos, the detected moves and the relink sheet (#227
    /// step 4).
    relinking: relink::Relinking,
    /// Delete Rejected Photos… and Remove Photo… (#316).
    removing: remove::Removing,
    /// File ▸ Import Photos…'s sheet, the running import and Previous
    /// Import (#305).
    importing: import::Importing,
    /// What the grid shows (#228): a folder, All Photos or a collection.
    source: Option<Source>,
    source_history: resume::SourceHistory,
    /// The folder last opened (its canonical path once the scan resolved
    /// it).
    folder: Option<PathBuf>,
    /// FOLDERS' tree, the background synchronisations and Include
    /// Subfolders (#227).
    folders: folders::Folders,
    /// The collections, the target and the Archive sidebar's rows.
    sidebar: collections::Sidebar,
    /// Every row of the source, in path order; whole rows only near the
    /// screen (#520).
    rows: Vec<Row>,
    /// Whole rows read since those far from the screen were last dropped.
    details_read: usize,
    row_of: HashMap<PhotoId, usize>,
    /// What the grid shows: the indices in `rows` of the photos that pass
    /// `filter`, in path order. Grid indices index this.
    grid: Vec<usize>,
    /// A photo's grid index.
    positions: HashMap<PhotoId, usize>,
    filter: PhotoFilter,
    /// Each source's filter, kept for the session.
    filters: HashMap<Source, SourceFilter>,
    metadata: metadata_browser::Browser,
    /// The current photo: the one Enter opens and the arrows move from.
    selected: Option<PhotoId>,
    /// Every selected photo, including the current one. Culling in the
    /// grid applies to all of them.
    selection: HashSet<PhotoId>,
    /// Where a Shift range starts.
    anchor: Option<PhotoId>,
    /// Open stacks, each cell's exact version and the open stacks' part
    /// of the selection (#320 step 3).
    stacks: stacks::Stacks,
    /// Culling and multi-photo settings steps, undone in the grid.
    history: LibraryHistory<LibraryStep>,
    /// Where the develop settings live, for paste and sync; opened on
    /// first use.
    catalog_path: Option<PathBuf>,
    edit_catalog: Option<EditCatalog>,
    /// Culling written this session. Index events that were read before a
    /// write but applied after it must not bring the old values back.
    culled: HashMap<PhotoId, Culling>,
    /// The photo open in Develop, whose culling the Develop view shows.
    develop_photo: Option<PhotoId>,
    /// The compare candidate beside it (#57), whose culling the compare
    /// pane shows.
    compare_photo: Option<PhotoId>,
    /// Whether Caps Lock is on (auto-advance); replaced in tests.
    caps_lock: fn() -> bool,
    sequence: RefCell<Option<PhotoSequence>>,
    sequence_generation: Cell<u64>,
    layout: GridLayout,
    viewport: (f32, f32),
    scroll: f32,
    /// Whether the grid last scrolled up, so thumbnails are made ahead of
    /// it in that direction.
    scrolling_up: bool,
    tiles: Rc<VecModel<LibraryTile>>,
    strip: StripLayout,
    strip_tiles: Rc<VecModel<FilmstripTile>>,
    /// The decoded thumbnails and what each photo shows.
    looks: Looks,
    prioritized: Vec<PhotoId>,
    progress: ScanProgress,
    status: ScanStatus,
    opened_at: Option<Instant>,
    first_thumbnail: Option<Duration>,
    /// A message for the user, shown until the next folder opens.
    notice: Option<String>,
    /// Problems behind the header's messages button (#411).
    messages: messages::Messages,
    /// Developed thumbnails rendered so far.
    developed_count: usize,
    /// The current burst of renders: since, how many, and their total time.
    developing: Option<(Instant, u32, Duration)>,
    /// The selection N-up (#132), while it shows.
    survey: survey::Survey,
    /// The Info panel's photo and its stored details (#191), read once per
    /// photo and again after the photo is re-indexed.
    info_details: Option<InfoDetails>,
    /// The sections the Info panel shows now.
    info_sections: Vec<info::Section>,
    info_rows: Rc<VecModel<InfoRow>>,
    /// Descriptive edits written this session (#191): like `culled`, an
    /// index event read before a write must not bring the old ones back.
    described: HashMap<PhotoId, DescriptiveEdits>,
    /// Bumped whenever a row's descriptive metadata may have changed.
    descriptive_generation: u64,
    /// The Info panel's edit fields for these targets at this generation.
    field_states: Option<(Vec<PhotoId>, u64, Vec<FieldState>)>,
    info_fields: Rc<VecModel<InfoField>>,
    info_suggestions: Rc<VecModel<SharedString>>,
    filter_suggestions: Rc<VecModel<SharedString>>,
    pending_edit: Option<PendingEdit>,
    /// The keyword tree, its counts and the keyword dialogs (#228 step 2).
    keywords: keywords::Keywords,
    /// Smart collections' counts and the rules editor (#228 step 5).
    smart: smart::Smart,
    sidecars: sidecars::Sidecars,
    /// Lightroom's preview of the photo in Develop (#185).
    reference: reference::ReferenceView,
    /// The Info panel photo's Lightroom section, read once per photo and
    /// again when its reference changes.
    info_lightroom: Option<(PhotoId, Option<info::Section>)>,
    /// Tells volumes that went away from photos that were deleted (#227).
    /// Dropped after the index service, which holds a handle to it.
    volumes: Option<VolumeMonitor>,
    /// Makes the monitor look again on mounts, unmounts, wake and
    /// activation.
    _volume_observer: Option<volumes::Observer>,
    /// Every catalog volume, as the monitor last reported them.
    volume_list: Vec<VolumeStatus>,
    /// Where the mount table comes from (#309): the system's
    /// ([`volumes::DesktopMounts`]) in the app, a fake in tests.
    mounts: Arc<dyn MountSource>,
    /// The content-probe question waiting for an answer.
    question: Option<VolumeQuestion>,
    /// The volume of the open folder.
    root_volume: Option<VolumeId>,
    /// The open folder's path as it was given, before the scan resolved it
    /// to `folder`.
    opened_as: Option<PathBuf>,
    /// How the open folder was opened.
    folder_mode: FolderMode,
    /// The offline previews' background pass (#227, step 3).
    offline: Option<Arc<OfflinePreviews>>,
    /// Which photos have one, the availability filter, the offline chip
    /// and notice, and Offline Previews….
    offline_view: offline_view::OfflineView,
    /// Thumbnails from Lightroom's previews for photos imported while
    /// their volume was not connected (#227 step 5).
    lightroom_thumbnails: Option<LightroomThumbnails>,
    /// The worker reading the shown folder's photos (#518).
    folder_load: Option<folder_load::FolderLoad>,
    /// Whether the shown folder's scan is still to send its snapshot.
    awaiting_snapshot: bool,
    /// Photos whose rows changed since the shown folder's rows were read,
    /// while a full list of them is on its way (#518).
    newer_rows: HashSet<PhotoId>,
    /// Makes embedded and Lightroom thumbnails again whose cached file is
    /// gone (the system may empty the cache at any time).
    rebuilder: Option<ThumbnailRebuilder>,
    /// The photo the last session had at the top of the grid (#315), until
    /// the grid has its size to scroll to it.
    resume_top: Option<PhotoId>,
    /// Measures how close imported develop settings come to Lightroom's
    /// previews (#319), in the background after an import.
    lightroom_delta_e: Option<DeltaETask>,
    /// What the header shows of [`Self::background_work`].
    shown_background_work: String,
    /// The threads of measurements stopped for a newer one, still finishing
    /// a photo: handed over on quit rather than waited for here.
    lightroom_delta_e_stopped: Vec<std::thread::JoinHandle<()>>,
}

impl LibraryController {
    /// Connects to `app`'s `LibraryState`. With `paths` set to `None` (no
    /// catalog location) the Library explains why it cannot open folders.
    /// The volume monitor and Import read mounts from `mounts`.
    pub fn new(app: &AppWindow, paths: Option<LibraryPaths>, mounts: Arc<dyn MountSource>) -> Self {
        let wake_pending = Arc::new(AtomicBool::new(false));
        let notify = wake_notifier(app.as_weak(), Arc::clone(&wake_pending));
        let catalog_path = paths.as_ref().map(|paths| paths.catalog.clone());
        let (catalog, index, loader, renderer, monitor) = match paths {
            Some(paths) => match open_catalog(&paths.catalog) {
                Ok(catalog) => {
                    let monitor = VolumeMonitor::start(
                        paths.catalog.clone(),
                        Arc::clone(&mounts),
                        Some(Arc::clone(&notify)),
                    );
                    let mut config = IndexConfig::new(paths.catalog, paths.cache_dir)
                        .with_notify(Arc::clone(&notify))
                        .with_volumes(monitor.handle());
                    if let Some(bundle) = crate::catalogs::bundle::containing(&config.catalog_path)
                    {
                        config.store_dir = bundle.join(crate::catalogs::bundle::PREVIEWS);
                    }
                    let index = IndexService::new(config);
                    let loader = ThumbnailLoader::new(
                        index.thumbnails(),
                        DECODE_WORKERS,
                        Some(Arc::clone(&notify)),
                    );
                    let renderer =
                        DevelopedRenderer::new(index.thumbnails(), Some(Arc::clone(&notify)));
                    (
                        Ok(catalog),
                        Some(index),
                        Some(loader),
                        Some(renderer),
                        Some(monitor),
                    )
                }
                Err(error) => (Err(error), None, None, None, None),
            },
            None => (
                Err("no archive location".to_owned()),
                None,
                None,
                None,
                None,
            ),
        };
        let volume_observer = monitor
            .as_ref()
            .map(|monitor| volumes::observe(monitor.handle()));
        let offline = index
            .as_ref()
            .zip(catalog_path.as_ref())
            .and_then(|(index, path)| {
                let mut config = OfflineConfig::new(path.clone(), index.thumbnails());
                config.notify = Some(Arc::clone(&notify));
                config.scans = Some(index.scan_gate());
                config.long_edge = offline::preview_long_edge();
                OfflinePreviews::start(config)
                    .inspect_err(|error| eprintln!("library: no offline previews: {error}"))
                    .ok()
                    .map(Arc::new)
            });
        offline::standin_slot().set(offline.clone());
        let lightroom_thumbnails =
            index
                .as_ref()
                .zip(catalog_path.as_ref())
                .map(|(index, path)| {
                    LightroomThumbnails::start(
                        path.clone(),
                        index.thumbnails(),
                        Some(Arc::clone(&notify)),
                        true,
                    )
                });
        let rebuilder = index
            .as_ref()
            .zip(catalog_path.as_ref())
            .map(|(index, path)| {
                ThumbnailRebuilder::new(
                    path.clone(),
                    index.thumbnails(),
                    index.scan_gate(),
                    Some(Arc::clone(&notify)),
                )
            });
        let reference = reference::ReferenceView::new(
            catalog.as_ref().ok().and(catalog_path.clone()),
            index.as_ref().map(IndexService::thumbnails),
            Arc::clone(&notify),
        );
        let survey = survey::Survey::new(
            app,
            index.as_ref().map(IndexService::thumbnails),
            Some(offline::standin_slot() as Arc<dyn preview_service::standin::StandinStore>),
            Some(Arc::clone(&notify)),
        );
        let tiles = Rc::new(VecModel::default());
        let state = app.global::<LibraryState>();
        state.set_tiles(tiles.clone().into());
        let strip_tiles = Rc::new(VecModel::default());
        app.global::<FilmstripState>()
            .set_tiles(strip_tiles.clone().into());
        let info_rows = Rc::new(VecModel::default());
        let info = app.global::<InfoState>();
        info.set_rows(info_rows.clone().into());
        let info_fields = Rc::new(VecModel::default());
        info.set_fields(info_fields.clone().into());
        let info_suggestions = Rc::new(VecModel::default());
        info.set_suggestions(info_suggestions.clone().into());
        let filter_suggestions = Rc::new(VecModel::default());
        state.set_keyword_suggestions(filter_suggestions.clone().into());
        let mut controller = Self {
            app: app.as_weak(),
            catalog,
            index,
            loader,
            renderer,
            tile_hook: None,
            wake_pending,
            notify: Arc::clone(&notify),
            relinking: relink::Relinking::default(),
            removing: remove::Removing::default(),
            importing: import::Importing::new(app, mounts.as_ref()),
            source: None,
            source_history: resume::SourceHistory::default(),
            folder: None,
            folders: folders::Folders::default(),
            sidebar: collections::Sidebar::new(app),
            rows: Vec::new(),
            row_of: HashMap::new(),
            grid: Vec::new(),
            positions: HashMap::new(),
            filter: PhotoFilter::default(),
            filters: HashMap::new(),
            metadata: metadata_browser::Browser::default(),
            selected: None,
            selection: HashSet::new(),
            anchor: None,
            stacks: stacks::Stacks::default(),
            details_read: 0,
            history: LibraryHistory::default(),
            catalog_path,
            edit_catalog: None,
            culled: HashMap::new(),
            develop_photo: None,
            compare_photo: None,
            caps_lock: caps_lock_on,
            sequence: RefCell::new(None),
            sequence_generation: Cell::new(0),
            layout: GridLayout::for_width(0.0),
            viewport: (0.0, 0.0),
            scroll: 0.0,
            scrolling_up: false,
            tiles,
            strip: StripLayout::default(),
            strip_tiles,
            looks: Looks::new(MIN_DECODED_THUMBNAILS),
            prioritized: Vec::new(),
            progress: ScanProgress::default(),
            status: ScanStatus::Idle,
            opened_at: None,
            first_thumbnail: None,
            notice: None,
            messages: messages::Messages::default(),
            developed_count: 0,
            developing: None,
            survey,
            info_details: None,
            info_sections: Vec::new(),
            info_rows,
            described: HashMap::new(),
            descriptive_generation: 0,
            field_states: None,
            info_fields,
            info_suggestions,
            filter_suggestions,
            pending_edit: None,
            keywords: keywords::Keywords::new(app),
            smart: smart::Smart::default(),
            sidecars: sidecars::Sidecars::default(),
            reference,
            info_lightroom: None,
            volumes: monitor,
            mounts,
            _volume_observer: volume_observer,
            volume_list: Vec::new(),
            question: None,
            root_volume: None,
            opened_as: None,
            folder_mode: FolderMode::default(),
            offline,
            offline_view: offline_view::OfflineView::default(),
            lightroom_thumbnails,
            folder_load: None,
            awaiting_snapshot: false,
            newer_rows: HashSet::new(),
            rebuilder,
            resume_top: None,
            lightroom_delta_e: None,
            shown_background_work: String::new(),
            lightroom_delta_e_stopped: Vec::new(),
        };
        controller.offline_view_init(app);
        controller.load_collections();
        controller.load_keywords(true);
        controller.reload_folders();
        controller.refresh_missing();
        controller.load_last_import();
        controller.refresh_held_photos();
        if let Err(error) = controller.recover_holding(false) {
            eprintln!("library: {error}");
            controller.notice = Some(error);
        }
        controller.load_import_settings();
        controller.publish_sidecars();
        controller.retry_sidecars();
        app.global::<crate::CollectionState>()
            .set_reduce_motion(crate::motion::reduced());
        controller.update_ui();
        controller
    }

    /// Opens `folder` (replacing the current one) and starts indexing it.
    /// Touches no file system here: the scan resolves the path on its own
    /// thread (a share may not answer), and its snapshot says where the
    /// folder really is.
    /// What an Add import left out there stays out; see
    /// [`Self::open_folder_explicitly`].
    pub fn open_folder(&mut self, folder: &Path) -> Result<(), String> {
        self.open_folder_as(folder, FolderMode::Add)
    }

    /// As [`Self::open_folder`] for a folder the user named (by path, in
    /// the picker or on the command line): what an Add import left out
    /// there comes in after all.
    pub fn open_folder_explicitly(&mut self, folder: &Path) -> Result<(), String> {
        self.open_folder_as(folder, FolderMode::AddExplicitly)
    }

    /// Shows `folder` as a click in FOLDERS does (#399): what the catalog
    /// has there and below. An added folder's photos are checked (or, with
    /// Settings ▸ Folders' automatic adding on, its new photos come in); a
    /// folder above the added ones is never walked and adds nothing.
    pub fn browse_folder(&mut self, folder: &Path) -> Result<(), String> {
        let mode = if !self.is_added_folder(folder) {
            FolderMode::Catalog
        } else if self.adds_when_opening() {
            FolderMode::Add
        } else {
            FolderMode::Check
        };
        self.open_folder_as(folder, mode)
    }

    /// How the open folder source was opened.
    pub fn folder_mode(&self) -> Option<FolderMode> {
        matches!(self.source, Some(Source::Folder(_))).then_some(self.folder_mode)
    }

    /// Settings ▸ Folders: "Add new photos automatically when opening
    /// added folders" (app-wide, off by default).
    fn adds_when_opening(&self) -> bool {
        self.app.upgrade().is_some_and(|app| {
            app.global::<crate::PreferencesState>()
                .get_auto_add_folders()
        })
    }

    pub(crate) fn open_folder_as(&mut self, folder: &Path, mode: FolderMode) -> Result<(), String> {
        self.end_survey();
        let folder = folder.to_path_buf();
        let Some(index) = self.index.as_mut() else {
            let reason = self.catalog.as_ref().err().cloned().unwrap_or_default();
            return Err(format!("The archive can't be opened: {reason}"));
        };
        eprintln!("library: opening {} ({mode:?})", folder.display());
        self.opened_at = Some(Instant::now());
        self.first_thumbnail = None;
        match mode {
            FolderMode::Add => {
                index.scan(&folder);
            }
            FolderMode::AddExplicitly => {
                index.scan_explicitly(&folder);
            }
            FolderMode::Check => {
                index.check(&folder);
            }
            // No walk: a scan of the folder shown before stops.
            FolderMode::Catalog => index.cancel_and_forget(),
        }
        self.folder_mode = mode;
        // Reopening the folder shown (a rescan) keeps the selection by id
        // and its filter. The scan resolves the path off this thread, so a
        // path given differently is compared as given before and lexically.
        let same = self.folder.as_ref().is_some_and(|open| {
            *open == folder
                || self.opened_as.as_ref() == Some(&folder)
                || *open == lexically_normal(&folder)
        });
        let shown = matches!(self.source, Some(Source::Folder(_)));
        self.opened_as = Some(folder.clone());
        let folder = match (same, self.folder.take()) {
            (true, Some(open)) => open,
            _ => {
                self.root_volume = None;
                folder
            }
        };
        let source = Source::Folder(folder.clone());
        self.leaving_source(&source);
        if !(same && shown) {
            self.selected = None;
            self.selection.clear();
            self.anchor = None;
            self.scroll = 0.0;
            self.scrolling_up = false;
            self.strip.scroll = 0.0;
        }
        self.restore_source_filter(&source);
        self.restore_availability(&source);
        self.source = Some(source);
        self.folder = Some(folder.clone());
        if let Some(offline) = &self.offline {
            offline.set_focus(Some(folder.clone()));
        }
        self.rows.clear();
        self.metadata.index = metadata_browser::Index::default();
        self.row_of.clear();
        self.grid.clear();
        self.positions.clear();
        self.prioritized.clear();
        self.looks.clear();
        // What the catalog already has shows at once (#227), the first
        // photos now and the rest when read (#518); the scan's snapshot
        // replaces it.
        if let Some(rows) = self.first_folder_rows(&folder) {
            self.replace_rows(rows);
        }
        self.awaiting_snapshot = mode != FolderMode::Catalog;
        self.refilter();
        self.invalidate_sequence();
        self.progress = ScanProgress::default();
        self.status = ScanStatus::Scanning;
        self.notice = None;
        if mode == FolderMode::Catalog {
            self.show_catalogued_below(&folder);
        }
        if let Some(app) = self.app.upgrade() {
            app.global::<LibraryState>().set_viewport_y(-self.scroll);
        }
        self.update_ui();
        Ok(())
    }

    /// Applies everything the indexer and the decoders have produced.
    pub fn drain(&mut self) {
        self.wake_pending.store(false, Ordering::Release);
        let mut changed = false;
        while let Some(decoded) = self.loader.as_ref().and_then(ThumbnailLoader::try_result) {
            if decoded.pixels.is_ok()
                && self.first_thumbnail.is_none()
                && let Some(opened) = self.opened_at
            {
                let elapsed = opened.elapsed();
                self.first_thumbnail = Some(elapsed);
                eprintln!(
                    "library: first thumbnail in the grid after {} ms",
                    elapsed.as_millis()
                );
            }
            let photo = self
                .row_of
                .get(&decoded.photo)
                .and_then(|&row| self.rows[row].details());
            changed |= self.looks.decoded(photo, decoded, self.renderer.as_ref());
        }
        changed |= self.rebuild_missing_thumbnails();
        while let Some(rendered) = self
            .renderer
            .as_ref()
            .and_then(DevelopedRenderer::try_result)
        {
            if rendered.rendered {
                self.developed_count += 1;
                let batch = self
                    .developing
                    .get_or_insert((Instant::now(), 0, Duration::ZERO));
                batch.1 += 1;
                batch.2 += rendered.took;
            }
            let photo = self
                .row_of
                .get(&rendered.photo)
                .and_then(|&row| self.rows[row].details());
            // Kept only for a tile on screen, so handed over here: the
            // Loupe's photo has none.
            let tile = match (&self.tile_hook, photo, &rendered.pixels) {
                (Some(_), Some(photo), Ok(Some(pixels)))
                    if self.looks.current_key(photo).as_ref() == Some(&rendered.key) =>
                {
                    Some(slint::Image::from_rgba8(pixels.clone()))
                }
                _ => None,
            };
            changed |= self.looks.rendered(photo, rendered.key, rendered.pixels);
            if let (Some(hook), Some(tile)) = (&self.tile_hook, tile) {
                hook(&rendered.photo, tile);
            }
        }
        let volume_events: Vec<VolumeEvent> =
            std::iter::from_fn(|| self.volumes.as_ref().and_then(VolumeMonitor::try_event))
                .collect();
        changed |= self.apply_volume_events(volume_events);
        let mut indexed = false;
        while let Some(event) = self.index.as_ref().and_then(IndexService::try_event) {
            indexed |= self.apply(event);
        }
        changed |= self.drain_folder_load();
        changed |= self.drain_lightroom_thumbnails();
        changed |= self.drain_delta_e();
        self.publish_background_work();
        changed |= self.drain_sidecars();
        changed |= self.refresh_folders_if_due();
        changed |= self.poll_preview_flags();
        self.publish_folder_render();
        changed |= std::mem::take(&mut self.folders.dirty);
        changed |= self.drain_relink();
        changed |= self.drain_import();
        changed |= self.drain_smart();
        changed |= self.drain_trash();
        // Once per drain, not per event: a scan sends many small batches.
        if indexed {
            self.refilter();
            changed = true;
        }
        changed |= self.restore_history_place();
        if let Some((started, count, took)) = self.developing
            && self
                .renderer
                .as_ref()
                .is_none_or(DevelopedRenderer::is_idle)
        {
            // Started at the first result: one render earlier, roughly.
            eprintln!(
                "library: developed {count} thumbnails in {:.2} s ({} ms each on average)",
                (started.elapsed() + took / count).as_secs_f64(),
                (took / count).as_millis(),
            );
            self.developing = None;
        }
        if let Some(renderer) = &self.renderer {
            renderer.set_held(self.making_embedded_thumbnails());
        }
        let app = self.app.upgrade();
        self.metadata.drain(app.as_ref(), &self.notify);
        if self.reference.drain(app.as_ref()) {
            self.info_lightroom = None;
            changed = true;
        }
        if changed {
            self.update_ui();
        } else {
            self.drain_survey();
        }
    }

    /// Applies one of the indexer's events; returns whether the rows may
    /// have changed.
    fn apply(&mut self, event: IndexEvent) -> bool {
        // A folder's scan goes on when another source shows: All Photos
        // takes its new photos, a volume those on it, a collection only its
        // members' updates.
        let folder = matches!(self.source, Some(Source::Folder(_)));
        match event {
            IndexEvent::Snapshot {
                root,
                folder: scanned,
                photos,
                ..
            } => {
                self.adopt_root(scanned, root.volume);
                if folder {
                    // The photos near the screen are read again.
                    let mut photos = self.scoped(photos);
                    self.adopt_described_photos(&mut photos);
                    let checks = rows::thumbnail_checks(&photos);
                    let (mut rows, mut index) = rows::rows_of(photos);
                    self.awaiting_snapshot = false;
                    self.keep_newer_rows(&mut rows, &mut index);
                    self.forget_folder_load();
                    self.replace_rows_indexed(rows, index);
                    self.check_thumbnails(checks);
                }
                self.folders_stale(true);
            }
            IndexEvent::Updated {
                mut photos,
                progress,
                ..
            } => {
                self.progress = progress;
                match &self.source {
                    Some(Source::Collection(_) | Source::Keyword(_) | Source::Import(_)) => {
                        photos.retain(|photo| self.row_of.contains_key(&photo.id));
                    }
                    Some(Source::Missing) => {
                        photos.retain(|photo| {
                            photo.availability == Availability::Missing
                                || self.row_of.contains_key(&photo.id)
                        });
                    }
                    Some(Source::Volume(volume)) => {
                        let volume = *volume;
                        photos.retain(|photo| photo.volume == volume);
                    }
                    _ => photos = self.scoped(photos),
                }
                self.upsert(photos);
                self.folders_stale(false);
            }
            IndexEvent::Finished {
                outcome,
                progress,
                message,
                problems,
                ..
            } => {
                self.progress = progress;
                if let Some(opened) = self.opened_at {
                    eprintln!(
                        "library: scan {outcome:?} after {:.2} s ({} files, {} indexed, {} unreadable)",
                        opened.elapsed().as_secs_f64(),
                        progress.discovered,
                        progress.indexed,
                        progress.failed,
                    );
                }
                if let Some(message) = &message {
                    eprintln!("library: {message}");
                }
                if folder {
                    if let Some(root) = self.folder.clone() {
                        self.scan_problems(&root, outcome, message.as_deref(), problems);
                    }
                    self.status = ScanStatus::Finished { outcome, message };
                }
                self.recount_photos();
                // Photos indexed with keywords count now.
                self.load_keywords(false);
                self.folders_stale(true);
                self.previews_changed();
            }
            IndexEvent::Import { import, change, .. } => {
                return self.apply_import_event(import, change);
            }
            event => return self.apply_folder_event(event),
        }
        true
    }

    /// Takes the folder's canonical path from the scan's snapshot (the scan
    /// resolved it off the UI thread), keeping its filter.
    fn adopt_root(&mut self, path: PathBuf, volume: VolumeId) {
        self.root_volume = Some(volume);
        if self.folder.as_deref() == Some(path.as_path()) {
            return;
        }
        let shown = matches!(self.source, Some(Source::Folder(_)));
        if let Some(opened) = self.folder.take() {
            let source = Source::Folder(path.clone());
            if let Some(filter) = self.filters.remove(&Source::Folder(opened.clone())) {
                self.filters.entry(source.clone()).or_insert(filter);
            }
            if shown && self.filters.contains_key(&source) {
                self.restore_source_filter(&source);
            }
            self.move_availability(&Source::Folder(opened), Source::Folder(path.clone()));
        }
        self.move_folder(path);
    }

    /// The opened folder is now at `path`; a folder source follows it.
    fn move_folder(&mut self, path: PathBuf) {
        if let Some(Source::Folder(shown)) = &mut self.source {
            *shown = path.clone();
        }
        self.folder = Some(path);
    }

    /// Applies the volume monitor's events, scanning the open folder again
    /// if its volume came back. Returns whether the grid needs drawing
    /// again.
    fn apply_volume_events(&mut self, events: Vec<VolumeEvent>) -> bool {
        let (mut changed, mut rescan) = (false, false);
        for event in events {
            let (shown, again) = self.apply_volume_event(event);
            changed |= shown;
            rescan |= again;
        }
        if rescan
            && matches!(self.source, Some(Source::Folder(_)))
            && let Some(folder) = self.folder.clone()
        {
            eprintln!("library: {} is back; scanning it again", folder.display());
            if let Err(error) = self.open_folder_as(&folder, self.folder_mode) {
                eprintln!("library: {error}");
            }
        }
        changed
    }

    /// Applies volume events as if the monitor had sent them.
    pub fn inject_volume_events(&mut self, events: Vec<VolumeEvent>) {
        self.apply_volume_events(events);
        self.update_ui();
    }

    /// Every catalog volume, as the monitor last reported them.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn volume_statuses(&self) -> &[VolumeStatus] {
        &self.volume_list
    }

    /// The open folder and its volume.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn folder(&self) -> Option<(&Path, Option<VolumeId>)> {
        self.folder
            .as_deref()
            .map(|folder| (folder, self.root_volume))
    }

    /// Applies one of the volume monitor's events. Returns whether the
    /// grid needs drawing again and whether the open folder's volume just
    /// came back, so it should be scanned again.
    fn apply_volume_event(&mut self, event: VolumeEvent) -> (bool, bool) {
        match event {
            VolumeEvent::Volumes {
                volumes,
                came_online,
                went_offline,
            } => {
                let moved = self.root_volume.and_then(|root| {
                    let before = self.volume_status(root)?.volume.mount_path.clone();
                    let after = volumes
                        .iter()
                        .find(|status| status.volume.id == root)?
                        .volume
                        .mount_path
                        .clone();
                    (before != after).then_some((before, after))
                });
                for status in &volumes {
                    let volume = &status.volume;
                    if came_online.contains(&volume.id) {
                        eprintln!(
                            "library: {} is online at {}",
                            volume.display_name(),
                            volume.mount_path.display()
                        );
                    }
                    if went_offline.contains(&volume.id) {
                        eprintln!("library: {}", offline_message(volume));
                    }
                }
                // A drive's kind can change once the monitor identifies it:
                // the sequence says which photos are on network drives.
                if network_volumes(&self.volume_list) != network_volumes(&volumes) {
                    self.invalidate_sequence();
                }
                self.volume_list = volumes;
                self.looks.set_local_volumes(
                    self.volume_list
                        .iter()
                        .filter(|status| !status.volume.kind.offline_capable())
                        .map(|status| status.volume.id),
                );
                if !came_online.is_empty() || !went_offline.is_empty() {
                    self.previews_changed();
                }
                if !went_offline.is_empty()
                    && let Some(task) = &self.lightroom_thumbnails
                {
                    task.wake();
                }
                if let Some((before, after)) = moved {
                    self.remount(&before, &after);
                }
                // FOLDERS shows the new states; volumes that came back are
                // synchronised in the background (#227).
                let renamed = self.reload_folders();
                self.synchronise_came_online(&came_online);
                if !came_online.is_empty() {
                    self.retry_sidecars();
                }
                let changed = self.refresh_availability() || renamed;
                let back = self
                    .root_volume
                    .is_some_and(|root| came_online.contains(&root))
                    && !matches!(self.status, ScanStatus::Scanning);
                (
                    changed || !came_online.is_empty() || !went_offline.is_empty(),
                    back,
                )
            }
            VolumeEvent::Question(question) => {
                eprintln!(
                    "library: asking whether {} is {}",
                    question.found, question.known
                );
                self.question = Some(question);
                self.publish_question();
                (false, false)
            }
            VolumeEvent::QuestionClosed(volume) => {
                if self
                    .question
                    .as_ref()
                    .is_some_and(|question| question.volume == volume)
                {
                    self.question = None;
                    self.publish_question();
                }
                (false, false)
            }
            VolumeEvent::Failed(message) => {
                eprintln!("library: {message}");
                self.add_problem(
                    message,
                    "",
                    "Try again. If it keeps failing, quit and reopen Lysarkiv.",
                );
                (true, false)
            }
        }
    }

    fn volume_status(&self, id: VolumeId) -> Option<&VolumeStatus> {
        self.volume_list
            .iter()
            .find(|status| status.volume.id == id)
    }

    /// The open folder's volume moved (remounted as `/Volumes/photo-1`):
    /// rows and the folder follow it until the rescan replaces them.
    fn remount(&mut self, before: &Path, after: &Path) {
        let moved = |path: &Path| {
            path.strip_prefix(before)
                .ok()
                .map(|relative| after.join(relative))
        };
        if let Some(folder) = self.folder.clone()
            && let Some(path) = moved(&folder)
        {
            if let Some(filter) = self.filters.remove(&Source::Folder(folder.clone())) {
                self.filters.insert(Source::Folder(path.clone()), filter);
            }
            self.move_availability(&Source::Folder(folder), Source::Folder(path.clone()));
            self.move_folder(path);
        }
        for photo in &mut self.rows {
            if let Some(path) = moved(&photo.path) {
                photo.path = path;
                photo.sync();
            }
        }
        self.invalidate_sequence();
    }

    /// Re-derives each row's availability from its volume's state: going
    /// offline writes nothing to the catalog, so the rows follow here.
    fn refresh_availability(&mut self) -> bool {
        let states: HashMap<VolumeId, VolumeState> = self
            .volume_list
            .iter()
            .map(|status| (status.volume.id, status.volume.state))
            .collect();
        let mut changed = false;
        for photo in &mut self.rows {
            let Some(state) = states.get(&photo.volume) else {
                continue;
            };
            let availability = match state {
                VolumeState::Online if photo.missing_when_scanned => Availability::Missing,
                VolumeState::Online => Availability::Online,
                _ => Availability::Offline,
            };
            if photo.availability != availability {
                // Back online: a thumbnail it could not make is made now.
                if availability == Availability::Online {
                    self.looks.forget_failures(&photo.id);
                }
                photo.availability = availability;
                photo.sync();
                changed = true;
            }
        }
        if changed {
            self.invalidate_sequence();
        }
        changed
    }

    /// Shows or hides the content-probe question.
    fn publish_question(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<VolumeQuestionState>();
        let Some(question) = &self.question else {
            state.set_open(false);
            return;
        };
        state.set_volume(i32::try_from(question.volume.value()).unwrap_or(i32::MAX));
        state.set_title(
            format!(
                "Is \"{}\" the same as \"{}\"?",
                question.found, question.known
            )
            .into(),
        );
        state.set_detail(question_detail(question).into());
        state.set_accept_label(format!("Use It for \"{}\"", question.known).into());
        state.set_open(true);
    }

    /// `library.volume.identify`: answers the content-probe question.
    pub fn identify_volume(&mut self, volume: VolumeId, accept: bool) -> Result<(), String> {
        let monitor = self.monitor()?;
        if self
            .question
            .as_ref()
            .is_none_or(|question| question.volume != volume)
        {
            return Err(format!("no question about volume {}", volume.value()));
        }
        monitor.identify(volume, accept);
        self.question = None;
        self.publish_question();
        Ok(())
    }

    /// `library.volume.rename`: the app's own name for a volume (`None`
    /// goes back to the volume's own).
    pub fn rename_volume(&mut self, volume: VolumeId, label: Option<String>) -> Result<(), String> {
        self.known_volume(volume)?;
        self.monitor()?.rename(volume, label);
        Ok(())
    }

    /// `library.volume.connect`: asks macOS to mount a share.
    pub fn connect_volume(&mut self, volume: VolumeId) -> Result<(), String> {
        let known = self.known_volume(volume)?;
        if known.share_url.is_none() {
            return Err(format!(
                "{} is not a network share; connect it to this Mac",
                known.display_name()
            ));
        }
        self.monitor()?.connect(volume);
        Ok(())
    }

    /// `library.volume.refresh`: looks at the mounts again now.
    pub fn refresh_volumes(&self) -> Result<(), String> {
        self.monitor()?
            .refresh(library_index::RefreshReason::Active);
        Ok(())
    }

    /// Where the Library reads the mount table from.
    pub fn mount_source(&self) -> &Arc<dyn MountSource> {
        &self.mounts
    }

    fn monitor(&self) -> Result<&VolumeMonitor, String> {
        self.volumes.as_ref().ok_or_else(|| {
            let reason = self.catalog.as_ref().err().cloned().unwrap_or_default();
            format!("The archive can't be opened: {reason}")
        })
    }

    fn known_volume(&self, volume: VolumeId) -> Result<&catalog_sqlite::Volume, String> {
        self.volume_status(volume)
            .map(|status| &status.volume)
            .ok_or_else(|| format!("no volume {}", volume.value()))
    }

    /// `ui.inspect`'s `library.volumes`, the open question and how many of
    /// the folder's photos are online, offline and missing.
    pub fn volumes_report(&self) -> serde_json::Value {
        let mut availability = [0_usize; 3];
        for photo in &self.rows {
            availability[match photo.availability {
                Availability::Online => 0,
                Availability::Offline => 1,
                Availability::Missing => 2,
            }] += 1;
        }
        serde_json::json!({
            "volumes": volumes::report(&self.volume_list),
            "folder_volume": self.root_volume.map(VolumeId::value),
            "question": self.question.as_ref().map(|question| serde_json::json!({
                "volume": question.volume.value(),
                "known": question.known,
                "found": question.found,
                "identity": question.identity,
                "mount_path": question.mount_path.display().to_string(),
                "sampled": question.sampled,
                "matched": question.matched,
            })),
            "availability": {
                "online": availability[0],
                "offline": availability[1],
                "missing": availability[2],
            },
        })
    }

    /// Replaces every row, as a scan's snapshot does. The whole rows of
    /// the photos near the screen are read at the next tile update.
    fn replace_rows(&mut self, mut photos: Vec<LibraryPhoto>) {
        self.adopt_described_photos(&mut photos);
        let checks = rows::thumbnail_checks(&photos);
        let (rows, index) = rows::rows_of(photos);
        self.replace_rows_indexed(rows, index);
        self.check_thumbnails(checks);
    }

    /// Replaces every row with `rows`, whose metadata `index` has.
    fn replace_rows_indexed(&mut self, mut rows: Vec<Row>, index: metadata_browser::Index) {
        // Those far from the screen go at the next tile update.
        self.details_read = rows::DROP_AFTER;
        self.metadata.index = index;
        for row in &mut rows {
            if let Some(culling) = self.culled.get(&row.id) {
                row.culling = *culling;
            }
            row.sync();
        }
        self.adopt_row_keywords(&mut rows);
        rows.sort_by(|a, b| path_order(&a.path, &b.path));
        rows.shrink_to_fit();
        self.rows = rows;
        self.descriptive_changed();
        self.reindex();
        self.reload_stack_scope();
        self.load_framings();
    }

    /// Loads `photos` as the rows of `folder` without scanning it.
    pub fn load_rows(&mut self, folder: &Path, photos: Vec<LibraryPhoto>) {
        let source = Source::Folder(folder.to_path_buf());
        self.leaving_source(&source);
        self.restore_source_filter(&source);
        self.source = Some(source);
        self.folder = Some(folder.to_path_buf());
        self.status = ScanStatus::Idle;
        self.replace_rows(photos);
        self.refilter();
        self.update_ui();
    }

    /// Rebuilds the grid from the rows that pass the filter. When the
    /// current photo leaves the grid (a filter change, or culling that it
    /// no longer passes), the next photo that is still shown becomes
    /// current, or else the previous one, so culling a filtered set walks
    /// through it.
    fn refilter(&mut self) {
        let browser = &mut self.metadata;
        let mut count_rows = (browser.is_shown() && self.source.is_some())
            .then(|| metadata_browser::CountRows::with_capacity(self.rows.len()));
        let uses_metadata = count_rows.is_some() || !browser.selection.is_empty();
        let predicate = browser.index.predicate(&browser.selection);
        let rows = (0..self.rows.len())
            .filter(|&row| {
                let photo = &self.rows[row];
                let eligible = self.filter.matches(photo) && self.availability_matches(photo);
                if !uses_metadata {
                    return eligible;
                }
                let ids = photo.buckets;
                let misses = eligible.then(|| predicate.misses(ids));
                if let Some(count_rows) = &mut count_rows {
                    count_rows.push((ids, misses));
                }
                misses == Some(0)
            })
            .collect();
        if let Some(count_rows) = count_rows {
            self.metadata.recount(count_rows, &self.notify);
        }
        self.metadata.publish(self.app.upgrade().as_ref());
        self.build_cells(rows);
        self.invalidate_sequence();
        // Only the folder's first photos are in while the rest are read
        // (#518): a selection waits for them all.
        if self.folder_load.is_some() && self.selected.is_some() {
            return;
        }
        let positions = &self.positions;
        self.selection.retain(|id| positions.contains_key(id));
        if self
            .anchor
            .as_ref()
            .is_some_and(|id| !positions.contains_key(id))
        {
            self.anchor = None;
        }
        let shown = self
            .selected
            .as_ref()
            .is_some_and(|id| positions.contains_key(id));
        if !shown {
            let row = self
                .selected
                .as_ref()
                .and_then(|id| self.row_of.get(id).copied());
            let index = match row {
                Some(row) => {
                    let after = self.grid.partition_point(|&shown| shown < row);
                    (after < self.grid.len())
                        .then_some(after)
                        .or(after.checked_sub(1))
                }
                None => (!self.grid.is_empty()).then_some(0),
            };
            // With nothing shown the current photo is kept, so clearing
            // the filter brings it back.
            if let Some(index) = index {
                let id = self.rows[self.grid[index]].id.clone();
                self.select_only(id);
            }
        }
    }

    /// Replaces rows by id and inserts new ones in path order.
    fn upsert(&mut self, photos: Vec<LibraryPhoto>) {
        let mut added = false;
        let reindexed: HashSet<PhotoId> = photos.iter().map(|photo| photo.id.clone()).collect();
        self.note_newer_rows(&reindexed);
        let mut rows: Vec<Row> = photos
            .into_iter()
            .map(|mut photo| {
                let buckets = self.metadata.index.insert(&photo);
                if let Some(edits) = self.described.get(&photo.id) {
                    adopt_descriptive(&mut photo.descriptive, edits);
                }
                let details = self
                    .row_of
                    .get(&photo.id)
                    .is_some_and(|&row| self.rows[row].has_details());
                Row::new(photo, details, buckets)
            })
            .collect();
        self.adopt_row_keywords(&mut rows);
        for mut photo in rows {
            if let Some(culling) = self.culled.get(&photo.id) {
                photo.culling = *culling;
            }
            photo.sync();
            self.stacks.forget(&photo.id);
            // A scan may have made its missing thumbnail meanwhile.
            self.looks.forget_failures(&photo.id);
            match self.row_of.get(&photo.id) {
                Some(&row) => self.rows[row] = photo,
                None => {
                    self.row_of.insert(photo.id.clone(), self.rows.len());
                    self.rows.push(photo);
                    added = true;
                }
            }
        }
        if added {
            self.rows.sort_by(|a, b| path_order(&a.path, &b.path));
            self.reindex();
        }
        self.descriptive_changed();
        // A re-indexed Info photo has new details to read.
        if self.info_details.as_ref().is_some_and(|details| {
            self.row_of.contains_key(&details.id) && reindexed.contains(&details.id)
        }) {
            self.info_details = None;
        }
        self.load_framings();
    }

    /// Reads the settings of edited photos not read yet, so their
    /// thumbnails show them.
    fn load_framings(&mut self) {
        let unread: Vec<PhotoId> = self
            .rows
            .iter()
            .filter(|photo| photo.has_develop_state && !self.looks.has_settings(&photo.id))
            .map(|photo| photo.id.clone())
            .collect();
        if !unread.is_empty() {
            self.read_framings(&unread);
        }
    }

    /// Re-reads `photos`' committed settings from the catalog. Returns the
    /// photos whose settings changed.
    fn read_framings(&mut self, photos: &[PhotoId]) -> Vec<PhotoId> {
        let settings = self.edit_catalog().and_then(|catalog| {
            catalog
                .committed_settings(photos)
                .map_err(|error| error.to_string())
        });
        let mut settings = settings.unwrap_or_else(|error| {
            eprintln!("library: thumbnails show the unedited photos: {error}");
            HashMap::new()
        });
        photos
            .iter()
            .filter(|photo| {
                let committed = settings.remove(*photo).unwrap_or_default();
                self.looks.set_settings(photo, committed)
            })
            .cloned()
            .collect()
    }

    /// A paste, sync, or their undo changed `photos`' settings: their
    /// thumbnails are framed and developed anew, on screen first.
    pub(super) fn settings_changed(&mut self, photos: &[PhotoId]) {
        self.looks.forget_versions();
        let changed = self.read_framings(photos);
        self.refresh_looks(&changed, Duration::ZERO);
    }

    /// `photo`'s committed settings changed in Develop (a commit, undo,
    /// redo or reset): its thumbnail is framed (#87) or developed (#108)
    /// anew.
    /// `mosaic`, the photo's decoded RAW in Develop, saves decoding it again.
    /// Camera profile resolution moved (#254): a profile was read, found
    /// missing, installed or removed. Thumbnails and Survey's tiles key on
    /// it, so they are asked for again.
    pub fn profiles_settled(&mut self) {
        self.update_tiles();
        if !self.drain_survey() {
            self.update_survey();
        }
    }

    pub fn set_settings(
        &mut self,
        photo: &PhotoId,
        settings: DevelopSettings,
        mosaic: Option<Arc<raw_loader::MosaicSource>>,
    ) {
        if let (Some(mosaic), Some(renderer)) = (&mosaic, &self.renderer) {
            renderer.develop_decoded(photo, mosaic);
        }
        if !self.looks.set_settings(photo, settings) {
            return;
        }
        // Its saved preview is stale now and made again once the edits
        // stop (#526).
        if let (Some(offline), Some(&row)) = (&self.offline, self.row_of.get(photo)) {
            offline.edited(&self.rows[row].path);
        }
        if let Some(row) = self.photo(photo).map(Cow::into_owned) {
            self.looks
                .refresh(&row, self.renderer.as_ref(), DEVELOP_DEBOUNCE, mosaic);
        }
        if self.row_of.contains_key(photo) {
            self.update_tiles();
        }
        self.publish_process();
    }

    /// The process `photo` develops under (#140): its committed settings',
    /// or the latest for a photo never edited (or not read yet).
    pub fn process_of(&self, photo: &PhotoId) -> ProcessVersion {
        self.looks
            .settings(photo)
            .map_or(ProcessVersion::LATEST, |settings| settings.process_version)
    }

    /// How many selected photos develop under an older process: what
    /// Update to Current Process would change.
    pub fn outdated_in_selection(&self) -> usize {
        self.selection_ids()
            .iter()
            .filter(|photo| self.process_of(photo) != ProcessVersion::LATEST)
            .count()
    }

    /// Publishes [`Self::outdated_in_selection`], which enables Update to
    /// Current Process in the grid.
    fn publish_process(&self) {
        if let Some(app) = self.app.upgrade() {
            app.global::<LibraryState>().set_selection_outdated(
                i32::try_from(self.outdated_in_selection()).unwrap_or(i32::MAX),
            );
        }
    }

    /// Queues the developed thumbnails of `photos`, whose settings just
    /// changed, after `delay`.
    fn refresh_looks(&mut self, photos: &[PhotoId], delay: Duration) {
        let photos: Vec<LibraryPhoto> = self
            .photos_of(photos)
            .into_iter()
            .map(Cow::into_owned)
            .collect();
        for photo in &photos {
            self.looks
                .refresh(photo, self.renderer.as_ref(), delay, None);
        }
    }

    fn reindex(&mut self) {
        self.row_of = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, photo)| (photo.id.clone(), index))
            .collect();
    }

    /// The grid was resized or scrolled (logical pixels).
    pub fn viewport_changed(&mut self, width: f32, height: f32, scroll: f32) {
        if (width, height) != self.viewport {
            let anchor = self.first_visible();
            self.viewport = (width, height);
            let layout = GridLayout::for_width(width);
            if layout != self.layout {
                self.layout = layout;
                // Keep the photo that was at the top in view as columns reflow.
                if let Some(anchor) = anchor {
                    let top = self.layout.cell_origin(anchor).1 - grid::GAP;
                    self.set_scroll(top);
                }
            }
        }
        if (scroll - self.scroll).abs() > 0.25 {
            self.scrolling_up = scroll < self.scroll;
            self.scroll = scroll;
        }
        self.scroll_to_resumed_top();
        self.update_ui();
    }

    fn first_visible(&self) -> Option<usize> {
        let range = self
            .layout
            .visible_range(self.scroll, self.viewport.1, self.grid.len(), 0);
        (!range.is_empty()).then_some(range.start)
    }

    fn set_scroll(&mut self, scroll: f32) {
        let scroll = self
            .layout
            .clamp_scroll(scroll, self.viewport.1, self.grid.len());
        if scroll != self.scroll {
            self.scrolling_up = scroll < self.scroll;
        }
        self.scroll = scroll;
        if let Some(app) = self.app.upgrade() {
            app.global::<LibraryState>().set_viewport_y(-self.scroll);
        }
    }

    /// Moves the selection in the grid. With `extend` (Shift) it extends
    /// from its anchor instead.
    pub fn navigate(&mut self, key: NavKey, extend: bool) {
        let current = self.selected_index();
        let page = self.layout.rows_per_page(self.viewport.1);
        if let Some(index) = navigate(current, self.grid.len(), self.layout.columns, page, key) {
            if extend {
                self.extend_to(index);
            } else {
                self.select_index(index);
            }
        }
    }

    /// Selects only the photo at `index` and scrolls it into view.
    pub fn select_index(&mut self, index: usize) {
        let Some(photo) = self.shown(index) else {
            return;
        };
        let id = photo.id.clone();
        self.select_only(id);
        self.adopt_cell(index);
        self.reveal_selection();
    }

    /// A click on the tile at `index`: plain selects only it, `extend`
    /// (Shift) selects the range from the anchor, `toggle` (Cmd, Ctrl
    /// elsewhere) adds or removes it.
    pub fn click(&mut self, index: usize, extend: bool, toggle: bool) {
        if extend {
            self.extend_to(index);
        } else if toggle {
            self.toggle_index(index);
        } else {
            self.select_index(index);
        }
    }

    fn select_only(&mut self, id: PhotoId) {
        self.clear_cell_selection();
        self.selection.clear();
        self.selection.insert(id.clone());
        self.anchor = Some(id.clone());
        self.selected = Some(id);
    }

    /// Selects the range from the anchor to `index`, which becomes current.
    fn extend_to(&mut self, index: usize) {
        let Some(photo) = self.shown(index) else {
            return;
        };
        let target = photo.id.clone();
        let anchor = self
            .anchor_index()
            .or(self.selected_index())
            .unwrap_or(index);
        self.select_cells(anchor.min(index)..=anchor.max(index));
        if self.anchor.is_none() {
            self.anchor = Some(self.rows[self.grid[anchor]].id.clone());
            self.stacks.anchor = self.open_version(anchor).cloned();
        }
        self.selected = Some(target);
        self.stacks.selected = self.open_version(index).cloned();
        self.reveal_selection();
    }

    fn toggle_index(&mut self, index: usize) {
        self.toggle_cell(index);
        self.update_ui();
    }

    /// Selects every photo in the grid, keeping the current one.
    pub fn select_all(&mut self) {
        self.select_every_cell();
        self.update_ui();
    }

    /// Reduces the selection to the current photo. Returns whether there
    /// was more than one photo selected.
    pub fn collapse_selection(&mut self) -> bool {
        if self.selection_ids().len() <= 1 {
            return false;
        }
        if let Some(id) = self.selected.clone() {
            self.select_only(id);
        }
        self.update_ui();
        true
    }

    /// The selected photos in grid order, or just the current photo.
    pub fn selection_ids(&self) -> Vec<PhotoId> {
        let ids = self.selected_photo_ids();
        if ids.is_empty() {
            self.selected_photo()
                .map(|photo| vec![photo.id.clone()])
                .unwrap_or_default()
        } else {
            ids
        }
    }

    /// The photos [`Self::selection_ids`] names, in grid order: what File >
    /// Export… exports from the Library.
    pub fn selected_photos(&self) -> Vec<Cow<'_, LibraryPhoto>> {
        self.photos_of(&self.selection_ids())
    }

    /// Selects `ids` (those in the grid) with `current` the current photo,
    /// e.g. the two photos of a comparison when it ends.
    pub fn select_ids(&mut self, ids: &[PhotoId], current: &PhotoId) {
        if !self.positions.contains_key(current) {
            if let Some(first) = ids.iter().find(|id| self.positions.contains_key(*id)) {
                self.select_id(&first.clone());
            }
            return;
        }
        self.select_only(current.clone());
        self.selection.extend(
            ids.iter()
                .filter(|id| self.positions.contains_key(*id))
                .cloned(),
        );
        self.reveal_selection();
    }

    /// Selects `id` (if it is in the grid) and scrolls to it, e.g. when
    /// Develop moves on to another photo.
    pub fn select_id(&mut self, id: &PhotoId) {
        if let Some(index) = self.positions.get(id).copied() {
            self.select_index(index);
        }
    }

    /// Culls the selection. With auto-advance on (the menu toggle, Caps
    /// Lock, or `advance` for Shift) and one photo selected, the selection
    /// moves on to the next photo. A photo that no longer passes the filter
    /// leaves the grid and the next one becomes current anyway.
    pub fn cull_selection(
        &mut self,
        command: CullCommand,
        advance: bool,
    ) -> Result<Culled, String> {
        let targets = self.selection_ids();
        let current = self.selected.clone();
        let mut culled = self.cull(&targets, command, advance)?;
        if culled.advance {
            culled.advance = false;
            // Past the rest of an open stack: culling is per photo.
            if self.selected == current
                && let Some(next) = self
                    .selected_index()
                    .and_then(|index| self.next_photo_cell(index))
            {
                self.select_index(next);
            }
        }
        Ok(culled)
    }

    /// Applies `command` to `targets` as one undo step and reports whether
    /// the caller should advance.
    pub fn cull(
        &mut self,
        targets: &[PhotoId],
        command: CullCommand,
        advance: bool,
    ) -> Result<Culled, String> {
        if targets.is_empty() {
            return Err("no photo selected".to_owned());
        }
        let before = self.culling_states(targets)?;
        let after = command.apply_to_batch(&before);
        let catalog = self.catalog_mut()?;
        let written = match command {
            CullCommand::Flag(_) | CullCommand::SetFlag(_) => {
                catalog.set_flag(targets, after[0].1.flag)
            }
            CullCommand::Rating(rating) => catalog.set_rating(targets, rating),
            CullCommand::Label(_) => catalog.set_color_label(targets, after[0].1.color_label),
        };
        written.map_err(|error| format!("could not save culling: {error}"))?;
        let label = step_label(command, &after);
        self.adopt_culling(&after);
        self.record_step(LibraryStep::Cull(CullStep {
            label: label.clone(),
            before,
            after,
        }));
        self.reveal_selection();
        Ok(Culled {
            label,
            advance: targets.len() == 1 && (advance || self.auto_advance()),
        })
    }

    /// Whether the step Undo (or with `redo`, Redo) would take is an
    /// Import Presets, which writes or removes presets.
    pub fn next_step_imports_presets(&self, redo: bool) -> bool {
        let step = if redo {
            self.history.redo_step()
        } else {
            self.history.undo_step()
        };
        matches!(step, Some(LibraryStep::PresetImport(_)))
    }

    /// Undoes the last archive step: culling, or a multi-photo settings
    /// change. `Ok(None)` when there is nothing to undo.
    pub fn undo(&mut self) -> Result<Option<Undone>, String> {
        self.commit_pending()?;
        self.trash_idle()?;
        let Some(mut step) = self.history.undo_step().cloned() else {
            return Ok(None);
        };
        let mut kept = TreeUndone::default();
        let mut presets_kept = None;
        let mut note = None;
        let mut versions_changed = None;
        let photos = match &mut step {
            LibraryStep::Cull(step) => {
                self.restore(&step.before)?;
                Vec::new()
            }
            LibraryStep::Settings(step) => self.undo_settings(step)?,
            LibraryStep::Metadata(step) => {
                self.write_descriptive(&step.before)?;
                Vec::new()
            }
            LibraryStep::Import(step) => {
                kept = self.restore_import(step, true)?;
                developed_photos(&step.develop)
            }
            LibraryStep::Backfill(step) => {
                kept = self.restore_backfill(&step.change, true)?;
                Vec::new()
            }
            LibraryStep::Collection(step) => {
                self.replay_collections(step, false)?;
                Vec::new()
            }
            LibraryStep::Keywords(step) => {
                self.replay_keywords(step, false)?;
                Vec::new()
            }
            LibraryStep::Relink(step) => {
                self.undo_relink(step)?;
                Vec::new()
            }
            LibraryStep::Remove(step) => {
                note = self.undo_remove(step)?;
                Vec::new()
            }
            LibraryStep::Trash(step) => match self.undo_trash(step)? {
                remove::TrashUndo::Done(done) => {
                    note = done;
                    Vec::new()
                }
                // The files move back on the worker thread; the cursor
                // moves now, so a step recorded meanwhile drops it as any
                // new step drops the redo branch (`drain_trash` makes it
                // done again if the undo fails).
                remove::TrashUndo::Started => {
                    self.history.undone();
                    self.update_ui();
                    return Ok(None);
                }
            },
            LibraryStep::PresetImport(step) => {
                presets_kept = Some(preset_import::remove_written(&step.written));
                Vec::new()
            }
            LibraryStep::Versions(step) => {
                versions_changed = Some(self.replay_versions(step, false)?);
                Vec::new()
            }
        };
        if versions_changed.is_some() {
            self.history.replace_step(false, step.clone());
        }
        self.history.undone();
        self.previews_changed();
        self.reveal_selection();
        Ok(Some(Undone {
            label: remove::noted(
                presets_kept_label(step.kept_label(photos.len(), kept), presets_kept, "kept"),
                note,
            ),
            settings_changed: photos,
            versions_changed,
            presets_changed: presets_kept.is_some(),
        }))
    }

    pub fn redo(&mut self) -> Result<Option<Undone>, String> {
        self.commit_pending()?;
        self.trash_idle()?;
        let Some(mut step) = self.history.redo_step().cloned() else {
            return Ok(None);
        };
        let kept = TreeUndone::default();
        let mut presets_kept = None;
        let mut note = None;
        let mut versions_changed = None;
        let photos = match &mut step {
            LibraryStep::Cull(step) => {
                self.restore(&step.after)?;
                Vec::new()
            }
            LibraryStep::Settings(step) => self.redo_settings(step)?,
            LibraryStep::Metadata(step) => {
                self.write_descriptive(&step.after)?;
                Vec::new()
            }
            LibraryStep::Import(step) => {
                self.restore_import(step, false)?;
                developed_photos(&step.develop)
            }
            LibraryStep::Backfill(step) => {
                self.restore_backfill(&step.change, false)?;
                Vec::new()
            }
            LibraryStep::Collection(step) => {
                self.replay_collections(step, true)?;
                Vec::new()
            }
            LibraryStep::Keywords(step) => {
                self.replay_keywords(step, true)?;
                Vec::new()
            }
            LibraryStep::Relink(step) => {
                self.redo_relink(step)?;
                Vec::new()
            }
            LibraryStep::Remove(step) => {
                self.redo_remove(step)?;
                Vec::new()
            }
            LibraryStep::Trash(step) => match self.redo_trash(step)? {
                remove::TrashUndo::Done(done) => {
                    note = done;
                    Vec::new()
                }
                // Redone when the files have moved (`drain_trash`), after
                // any step recorded meanwhile.
                remove::TrashUndo::Started => return Ok(None),
            },
            LibraryStep::PresetImport(step) => {
                presets_kept = Some(preset_import::restore_written(&step.written)?);
                Vec::new()
            }
            LibraryStep::Versions(step) => {
                versions_changed = Some(self.replay_versions(step, true)?);
                Vec::new()
            }
        };
        if versions_changed.is_some() {
            self.history.replace_step(true, step.clone());
        }
        self.history.redone();
        self.previews_changed();
        self.reveal_selection();
        Ok(Some(Undone {
            label: remove::noted(
                presets_kept_label(
                    step.kept_label(photos.len(), kept),
                    presets_kept,
                    "left as is",
                ),
                note,
            ),
            settings_changed: photos,
            versions_changed,
            presets_changed: presets_kept.is_some(),
        }))
    }

    /// Records a Lightroom import the catalog has written (#185) as one
    /// undo step, and shows its values. Returns the step's label, or `None`
    /// when it changed no photo (it is logged, and its links kept, anyway).
    pub fn lightroom_imported(
        &mut self,
        outcome: &ImportOutcome,
    ) -> Result<Option<String>, String> {
        // A field still being typed is held back for the whole refresh, so
        // no refilter or selection change commits it before the import's
        // undo step; it is then applied to the imported values.
        let draft = self.pending_edit.take();
        // New links: the Info panel's Lightroom section is read again.
        self.info_lightroom = None;
        if outcome.roots_added > 0 || !outcome.created.is_empty() {
            self.lightroom_photos_added();
        }
        if outcome.changes.is_empty() && outcome.tree.is_empty() && outcome.develop.is_empty() {
            self.pending_edit = draft;
            self.commit_pending_from(DraftTargets::Catalog)?;
            self.update_ui();
            return Ok(None);
        }
        let label = match outcome.changed_photos().len() {
            0 | 1 => "Import from Lightroom".to_owned(),
            count => format!("Import from Lightroom ({count} Photos)"),
        };
        let (before, after): (Vec<_>, Vec<_>) = outcome
            .changes
            .iter()
            .map(|change| {
                (
                    (change.id.clone(), change.before.clone()),
                    (change.id.clone(), change.after.clone()),
                )
            })
            .unzip();
        self.adopt_import(&after, &outcome.tree);
        let developed = developed_photos(&outcome.develop);
        if !developed.is_empty() {
            self.settings_changed(&developed);
            self.measure_delta_e(developed);
        }
        self.record_step(LibraryStep::Import(ImportStep {
            label: label.clone(),
            import: outcome.import,
            before,
            after,
            tree: outcome.tree.clone(),
            develop: outcome.develop.clone(),
        }));
        // The draft holds only the field the user typed. Apply it to the
        // imported rows, after recording the earlier write's undo step.
        self.pending_edit = draft;
        self.commit_pending_from(DraftTargets::Catalog)?;
        self.update_ui();
        Ok(Some(label))
    }

    /// Records a Lightroom preset import (#175), the preset files it wrote,
    /// as one undo step.
    pub fn presets_imported(&mut self, label: &str, written: Vec<preset_import::Written>) {
        if written.is_empty() {
            return;
        }
        self.record_step(LibraryStep::PresetImport(PresetImportStep {
            label: label.to_owned(),
            written,
        }));
        self.update_ui();
    }

    /// An import added photos or catalogued folders (#227 step 5): FOLDERS,
    /// the volumes (one may be new) and the shown source are read again,
    /// and the photos imported offline get Lightroom's thumbnails.
    fn lightroom_photos_added(&mut self) {
        if let Some(monitor) = &self.volumes {
            monitor.refresh(library_index::RefreshReason::Scanned);
        }
        self.reload_folders();
        self.recount_photos();
        self.reload_source();
        if let Some(task) = &self.lightroom_thumbnails {
            task.wake();
        }
    }

    /// Records Apply Lightroom Collections and Keywords as one undo step,
    /// and shows its keywords and collections. `None` when it changed
    /// nothing but the links' form.
    pub fn lightroom_backfilled(&mut self, change: &TreeChange) -> Result<Option<String>, String> {
        self.commit_pending()?;
        self.info_lightroom = None;
        if change.is_empty() {
            self.update_ui();
            return Ok(None);
        }
        let label = match change.photos().len() {
            0 | 1 => "Apply Lightroom Collections and Keywords".to_owned(),
            count => format!("Apply Lightroom Collections and Keywords ({count} Photos)"),
        };
        self.adopt_tree(change);
        self.record_step(LibraryStep::Backfill(BackfillStep {
            label: label.clone(),
            change: change.clone(),
        }));
        self.update_ui();
        Ok(Some(label))
    }

    /// Commits the Info panel's pending edit, so an import reads it.
    pub fn commit_pending_edit(&mut self) -> Result<(), String> {
        self.commit_pending().map(drop)
    }

    /// The catalog's path, for work on another connection to it.
    pub fn catalog_path(&self) -> Option<&Path> {
        self.catalog.as_ref().ok().and(self.catalog_path.as_deref())
    }

    /// Undoes (`undone`) or redoes an import: its values, keywords,
    /// collections and develop settings.
    fn restore_import(&mut self, step: &ImportStep, undone: bool) -> Result<TreeUndone, String> {
        let states = if undone { &step.before } else { &step.after };
        let kept = self
            .catalog_mut()?
            .restore_lightroom_import(step.import, undone, states, &step.tree, &step.develop)
            .map_err(|error| format!("could not restore the Lightroom import: {error}"))?;
        self.info_lightroom = None;
        self.adopt_import(states, &step.tree);
        let developed = developed_photos(&step.develop);
        if !developed.is_empty() {
            self.settings_changed(&developed);
        }
        Ok(kept)
    }

    /// Measures, in the background, how close the develop settings just
    /// imported to `photos` come to Lightroom's previews (#319); each
    /// figure is stored with the photo's report, and the mean is reported
    /// when all are done. Every other photo whose imported settings have no
    /// figure yet is measured too: those an earlier measurement had not
    /// reached when it was stopped for this one or by quitting, and those
    /// that could not be measured then (an original offline, say).
    fn measure_delta_e(&mut self, photos: Vec<PhotoId>) {
        let (Some(catalog), Some(index)) = (self.catalog_path(), self.index.as_ref()) else {
            return;
        };
        let (catalog, store) = (catalog.to_path_buf(), index.thumbnails());
        let mut photos = photos;
        // The earlier measurement stops without being waited for: its
        // render is cancelled, and a photo it was still reading the
        // reference of is not stored, so it is among the unmeasured.
        self.lightroom_delta_e_stopped
            .retain(|thread| !thread.is_finished());
        if let Some(mut task) = self.lightroom_delta_e.take() {
            self.lightroom_delta_e_stopped.extend(task.stop_threads());
            self.info_lightroom = None;
        }
        if let Ok(catalog) = &self.catalog {
            match catalog.lightroom_develop_unmeasured() {
                Ok(unmeasured) => photos.extend(unmeasured),
                Err(error) => {
                    eprintln!("library: could not read the photos still to measure: {error}");
                }
            }
        }
        photos.sort();
        photos.dedup();
        self.lightroom_delta_e = Some(DeltaETask::start(
            catalog,
            store,
            photos,
            Some(Arc::clone(&self.notify)),
        ));
    }

    /// Shows the ΔE measured since the last drain in the Info panel, and the
    /// mean once every photo is measured. Returns whether to update.
    fn drain_delta_e(&mut self) -> bool {
        let Some(task) = &self.lightroom_delta_e else {
            return false;
        };
        let measured = task.try_measured();
        let progress = task.progress();
        if progress.busy {
            if measured.is_empty() {
                return false;
            }
            self.info_lightroom = None;
            return true;
        }
        self.lightroom_delta_e = None;
        self.info_lightroom = None;
        let message = delta_e_message(&progress);
        eprintln!("lightroom: {message}");
        self.notice = Some(message);
        true
    }

    /// The background ΔE measurement's progress, for `ui.inspect`.
    pub fn lightroom_delta_e_progress(&self) -> Option<lightroom_import::DeltaEProgress> {
        self.lightroom_delta_e.as_ref().map(DeltaETask::progress)
    }

    fn restore_backfill(
        &mut self,
        change: &TreeChange,
        undone: bool,
    ) -> Result<TreeUndone, String> {
        let kept = self
            .catalog_mut()?
            .restore_lightroom_backfill(change, undone)
            .map_err(|error| format!("could not restore the Lightroom collections: {error}"))?;
        self.info_lightroom = None;
        self.adopt_tree(change);
        Ok(kept)
    }

    /// Shows keywords and collections a Lightroom import or the backfill
    /// placed, or their undo.
    fn adopt_tree(&mut self, tree: &TreeChange) {
        if tree.keywords_changed() {
            self.reread_keywords(tree.keyword_photos());
        }
        if tree.collections_changed() {
            self.collections_changed();
        }
    }

    /// Shows imported (or restored) culling and descriptive edits, keywords
    /// and collections.
    fn adopt_import(&mut self, states: &[(PhotoId, ImportState)], tree: &TreeChange) {
        let culling: Vec<(PhotoId, Culling)> = states
            .iter()
            .map(|(id, state)| (id.clone(), state.culling))
            .collect();
        for (id, state) in states {
            self.described.insert(id.clone(), state.edits.clone());
        }
        self.adopt_described(states.iter().map(|(id, state)| (id, &state.edits)));
        // The import placed keywords, maybe new ones (#228 steps 2 and 4).
        let mut keyword_photos: Vec<PhotoId> = states.iter().map(|(id, _)| id.clone()).collect();
        keyword_photos.extend(tree.keyword_photos());
        keyword_photos.sort();
        keyword_photos.dedup();
        self.reread_keywords(keyword_photos);
        if tree.collections_changed() {
            self.collections_changed();
        }
        self.descriptive_changed();
        // Refilters, for culling and descriptive filters alike.
        self.adopt_culling(&culling);
    }

    fn restore(&mut self, states: &[(PhotoId, Culling)]) -> Result<(), String> {
        self.catalog_mut()?
            .restore_culling(states)
            .map_err(|error| format!("could not save culling: {error}"))?;
        self.adopt_culling(states);
        Ok(())
    }

    fn adopt_culling(&mut self, states: &[(PhotoId, Culling)]) {
        for (id, culling) in states {
            self.culled.insert(id.clone(), *culling);
            if let Some(&row) = self.row_of.get(id) {
                self.rows[row].culling = *culling;
                self.rows[row].sync();
            }
        }
        if !self.filter.is_empty() {
            self.refilter();
        }
    }

    fn catalog_mut(&mut self) -> Result<&mut Library, String> {
        self.catalog
            .as_mut()
            .map_err(|error| format!("culling is unavailable: {error}"))
    }

    fn culling_states(&self, ids: &[PhotoId]) -> Result<Vec<(PhotoId, Culling)>, String> {
        ids.iter()
            .map(|id| {
                self.culling_of(id)
                    .map(|culling| (id.clone(), culling))
                    .ok_or_else(|| format!("photo {id} is not in the archive"))
            })
            .collect()
    }

    /// A photo's culling: from the grid, or from the catalog for a photo
    /// opened outside the folder.
    pub fn culling_of(&self, id: &PhotoId) -> Option<Culling> {
        if let Some(&row) = self.row_of.get(id) {
            return Some(self.rows[row].culling);
        }
        if let Some(culling) = self.culled.get(id) {
            return Some(*culling);
        }
        let catalog = self.catalog.as_ref().ok()?;
        match catalog.photo(id) {
            Ok(photo) => photo.map(|photo| photo.culling),
            Err(error) => {
                eprintln!("library: could not read culling for {id}: {error}");
                None
            }
        }
    }

    /// Whether culling moves on to the next photo: the Photo ▸ Auto
    /// Advance toggle or Caps Lock.
    pub fn auto_advance(&self) -> bool {
        let toggled = self
            .app
            .upgrade()
            .is_some_and(|app| app.global::<CullState>().get_auto_advance());
        toggled || (self.caps_lock)()
    }

    /// Replaces the Caps Lock probe (headless tests must not depend on the
    /// keyboard of the machine running them).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_caps_lock_probe(&mut self, probe: fn() -> bool) {
        self.caps_lock = probe;
    }

    /// The photo open in Develop, whose culling the Develop view shows
    /// and which the filmstrip highlights and scrolls to.
    pub fn set_develop_photo(&mut self, id: Option<PhotoId>) {
        if let Some(app) = self.app.upgrade() {
            let fallback = self.wants_lightroom_fallback(id.as_ref());
            self.reference.set_photo(&app, id.clone(), fallback);
        }
        if self.develop_photo != id {
            // Its settings may have changed: its developed preview follows.
            if self.develop_photo.is_some() {
                self.previews_changed();
            }
            self.shown_large(id.as_ref());
        }
        // Develop reads its RAW: its preview is made from that read
        // (#526), not from a second one. Told every time, as leaving for
        // the grid clears it.
        if let Some(offline) = &self.offline {
            let path = id
                .as_ref()
                .and_then(|id| self.photo(id))
                .map(|photo| photo.path.clone());
            offline.set_develop_photo(path.as_deref());
        }
        if let Some(renderer) = &self.renderer {
            renderer.set_develop_photo(id.clone());
        }
        self.develop_photo = id;
        self.reveal_in_strip();
        self.update_ui();
    }

    /// Develop and the Loupe gave way to the grid: no photo is open in
    /// them for the saved previews to wait on (#526).
    pub fn develop_closed(&self) {
        if let Some(offline) = &self.offline {
            offline.set_develop_photo(None);
        }
    }

    /// Develop started reading the RAW at `path`, or (`None`) stopped
    /// (#526).
    pub fn develop_reading(&self, path: Option<&Path>) {
        if let Some(offline) = &self.offline {
            offline.set_develop_reading(path);
        }
    }

    /// Develop decoded the photo at `path`, the one open in it: its
    /// developed thumbnail renders from `mosaic` rather than decoding the
    /// file a second time (#291 review).
    pub fn develop_decoded(&mut self, path: &Path, mosaic: &Arc<raw_loader::MosaicSource>) {
        if let Some(offline) = &self.offline {
            offline.develop_decoded(path, mosaic);
        }
        let (Some(renderer), Some(photo)) = (
            &self.renderer,
            self.develop_photo.as_ref().and_then(|id| self.photo(id)),
        ) else {
            return;
        };
        if photo.path == path {
            renderer.develop_decoded(&photo.id, mosaic);
        }
    }

    fn reveal_in_strip(&mut self) {
        let index = self.develop_index();
        if let Some(index) = index {
            self.set_strip_scroll(self.strip.reveal(index, self.grid.len()));
        }
    }

    fn set_strip_scroll(&mut self, scroll: f32) {
        self.strip.scroll = self.strip.clamp(scroll, self.grid.len());
        if let Some(app) = self.app.upgrade() {
            app.global::<FilmstripState>()
                .set_viewport_x(-self.strip.scroll);
        }
    }

    /// The filmstrip was resized or scrolled, or its thumbnails grew or
    /// shrank with its height (#160); logical pixels.
    pub fn strip_viewport_changed(&mut self, width: f32, scroll: f32, thumb: f32) {
        let resized = (width - self.strip.width).abs() > 0.25;
        self.strip.width = width;
        if (scroll - self.strip.scroll).abs() > 0.25 {
            self.strip.scroll = scroll;
        }
        if (thumb - self.strip.thumb).abs() > 0.25 {
            // The thumbnail at the left edge stays there.
            let scroll = self.strip.rescaled_scroll(thumb);
            self.strip.thumb = thumb;
            if let Some(app) = self.app.upgrade() {
                app.global::<FilmstripState>()
                    .set_content_width(self.strip.content_width(self.grid.len()));
            }
            self.set_strip_scroll(scroll);
        }
        if resized {
            self.reveal_in_strip();
        }
        self.update_tiles();
    }

    /// Whether neither the filter nor the availability menu hides photos.
    fn unfiltered(&self) -> bool {
        self.filter.is_empty()
            && self.offline_view.availability.is_none()
            && self.metadata.selection.is_empty()
    }

    /// The filter bar's current filter.
    pub fn filter(&self) -> &PhotoFilter {
        &self.filter
    }

    /// How many photos the grid shows (those passing the filter); grid
    /// and sequence indices are below this.
    pub fn shown_count(&self) -> usize {
        self.grid.len()
    }

    /// Applies `library.filter`'s changes in order. The filter is kept per
    /// folder for the session; the grid keeps the current photo when it
    /// still passes.
    pub fn change_filter(&mut self, changes: &[FilterChange]) {
        let filter = changes
            .iter()
            .fold(self.filter.clone(), |filter, change| change.apply(&filter));
        let availability = filter::availability_after(self.offline_view.availability, changes);
        let metadata = if changes.contains(&FilterChange::Clear) {
            metadata_browser::Selection::default()
        } else {
            self.metadata.selection.clone()
        };
        self.set_filters(filter, availability, metadata);
    }

    fn restore_source_filter(&mut self, source: &Source) {
        let filter = self.filters.get(source).cloned().unwrap_or_default();
        self.filter = filter.photos;
        self.metadata.set_selection(filter.metadata);
        if self.source.as_ref() != Some(source) {
            self.metadata.reset_view();
        }
    }

    fn set_filters(
        &mut self,
        filter: PhotoFilter,
        availability: Option<filter::AvailabilityChoice>,
        mut metadata: metadata_browser::Selection,
    ) {
        self.metadata.prune(&mut metadata);
        if filter == self.filter
            && availability == self.offline_view.availability
            && metadata == self.metadata.selection
        {
            return;
        }
        let started = Instant::now();
        self.filter = filter;
        self.metadata.set_selection(metadata);
        self.offline_view.availability = availability;
        self.remember_availability();
        if let Some(source) = &self.source {
            self.filters.insert(
                source.clone(),
                SourceFilter {
                    photos: self.filter.clone(),
                    metadata: self.metadata.selection.clone(),
                },
            );
        }
        self.update_filter_suggestions();
        self.refilter();
        self.set_scroll(self.scroll);
        self.reveal_selection();
        self.reveal_in_strip();
        self.update_tiles();
        eprintln!(
            "library: filter shows {} of {} photos ({} µs)",
            self.grid.len(),
            self.rows.len(),
            started.elapsed().as_micros()
        );
    }

    /// Why the photo at grid index `index` cannot be developed, if it
    /// cannot (or is not there).
    pub fn develop_blocker_at(&self, index: usize) -> Option<String> {
        match self.shown(index) {
            Some(photo) => Self::develop_blocker(photo).or_else(|| self.trash_blocker(&photo.id)),
            None => Some("that photo is no longer in the archive".to_owned()),
        }
    }

    /// The compare candidate (#57), whose culling the compare pane shows.
    pub fn set_compare_photo(&mut self, id: Option<PhotoId>) {
        if self.compare_photo != id {
            self.shown_large(id.as_ref());
        }
        self.compare_photo = id;
        self.publish_culling();
    }

    /// The photos the grid shows, in order, for stepping and prefetching.
    pub fn sequence(&self) -> PhotoSequence {
        if let Some(sequence) = self.sequence.borrow().as_ref() {
            return sequence.clone();
        }
        let generation = self.sequence_generation.get() + 1;
        self.sequence_generation.set(generation);
        let network = network_volumes(&self.volume_list);
        let entries = self
            .grid
            .iter()
            .zip(&self.stacks.cells)
            .map(|(&row, version)| (&self.rows[row], version))
            .map(|(photo, version)| SequenceEntry {
                id: photo.id.clone(),
                version: version.clone(),
                path: photo.path.clone(),
                developable: Self::develop_blocker(photo).is_none()
                    && !self.moving_to_trash(&photo.id),
                offline: Self::read_only(photo),
                network: network.contains(&photo.volume),
            })
            .collect();
        let sequence = PhotoSequence::new(entries, generation);
        *self.sequence.borrow_mut() = Some(sequence.clone());
        sequence
    }

    fn invalidate_sequence(&mut self) {
        self.sequence.get_mut().take();
    }

    /// The grid thumbnail of `id`, if it is decoded, and whether it shows
    /// develop edits: Develop's stand-in until the embedded preview is
    /// ready, or instead of it when it shows the edits (#108).
    pub fn thumbnail(&mut self, id: &PhotoId) -> Option<(slint::Image, bool)> {
        let photo = self.rows[*self.row_of.get(id)?].details()?;
        self.looks.thumbnail(photo)
    }

    /// What `photo`'s tile shows, for `ui.inspect`: its look ("embedded",
    /// "developed" or "pending", `None` without one) and whether that image
    /// is on screen (#291).
    pub fn tile_look(&self, photo: &LibraryPhoto) -> (Option<&'static str>, bool) {
        (self.looks.kind(photo), self.looks.has_current_image(photo))
    }

    /// Developed thumbnails rendered (not read from the cache) so far.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn developed_count(&self) -> usize {
        self.developed_count
    }

    /// Where `id` would sit in the sequence when the filter hides it (for
    /// example after culling it out in Develop): the index of the first
    /// shown photo after it. `None` when it is shown or not in the grid.
    pub fn sequence_gap(&self, id: &PhotoId) -> Option<usize> {
        if self.positions.contains_key(id) {
            return None;
        }
        let row = *self.row_of.get(id)?;
        Some(self.grid.partition_point(|&shown| shown < row))
    }

    /// Cancels indexing and joins the indexer and decode threads. Each
    /// worker finishes only the file it is on; finished work is recorded
    /// in whole transactions and the rest stays pending for the next scan.
    /// The window's callbacks keep the controller alive, so dropping a
    /// handle is not enough.
    pub fn shutdown(&mut self) {
        crate::quit::join(self.stop_threads());
    }

    /// Tells every background task to stop and hands over its threads
    /// without waiting (#234); quitting waits a short grace for them and
    /// leaves the rest (see [`crate::quit`]).
    pub fn stop_threads(&mut self) -> crate::quit::Threads {
        self.metadata.stop();
        let mut threads = self.sidecars.stop_threads();
        if let Some(offline) = self.offline.take() {
            offline::clear_standin_slot(Some(&offline));
            threads.extend(offline.stop_threads());
        }
        if let Some(mut task) = self.lightroom_thumbnails.take() {
            threads.extend(task.stop_threads());
        }
        if let Some(mut task) = self.lightroom_delta_e.take() {
            threads.extend(task.stop_threads());
        }
        threads.append(&mut self.lightroom_delta_e_stopped);
        threads.extend(self.survey.stop_threads());
        if let Some(mut renderer) = self.renderer.take() {
            threads.extend(renderer.stop_threads());
        }
        if let Some(mut loader) = self.loader.take() {
            threads.extend(loader.stop_threads());
        }
        if let Some(mut rebuilder) = self.rebuilder.take() {
            threads.extend(rebuilder.stop_threads());
        }
        if let Some(mut index) = self.index.take() {
            threads.extend(index.stop_threads());
        }
        self._volume_observer.take();
        if let Some(mut volumes) = self.volumes.take() {
            threads.extend(volumes.stop_threads());
        }
        threads
    }

    /// The offline previews' pass plans again: culling, collections,
    /// settings, a scan or a volume changed what it should keep.
    pub fn previews_changed(&self) {
        if let Some(offline) = &self.offline {
            offline.poke();
        }
    }

    /// `photo` is shown large (Develop, Compare, Survey): As viewed keeps
    /// its preview.
    pub fn shown_large(&self, photo: Option<&PhotoId>) {
        if let (Some(offline), Some(photo)) = (&self.offline, photo.and_then(|id| self.row(id))) {
            offline.shown(&photo.path);
        }
    }

    fn record_step(&mut self, step: LibraryStep) {
        self.history.record(step);
        self.previews_changed();
    }

    /// Re-publishes the grid, e.g. after Develop was showing.
    pub fn refresh(&mut self) {
        self.update_ui();
    }

    /// Scrolls so the selected photo is visible and refreshes the tiles.
    fn reveal_selection(&mut self) {
        if let Some(index) = self.selected_index() {
            let scroll =
                self.layout
                    .scroll_to_reveal(index, self.scroll, self.viewport.1, self.grid.len());
            if scroll != self.scroll {
                self.set_scroll(scroll);
            }
        }
        self.update_ui();
    }

    pub fn selected_index(&self) -> Option<usize> {
        let id = self.selected.as_ref()?;
        self.stacks
            .selected
            .as_ref()
            .and_then(|version| self.stacks.positions.get(version))
            .or_else(|| self.positions.get(id))
            .copied()
    }

    pub fn selected_photo(&self) -> Option<&Row> {
        self.selected_index().and_then(|index| self.shown(index))
    }

    pub fn selected_id(&self) -> Option<&PhotoId> {
        self.selected.as_ref()
    }

    /// The whole rows of [`Self::photos`], those far from the screen read
    /// from the catalog.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn whole_photos(&self) -> Vec<Cow<'_, LibraryPhoto>> {
        let ids: Vec<PhotoId> = self.photos().iter().map(|row| row.id.clone()).collect();
        self.photos_of(&ids)
    }

    /// The photos the grid shows, in order.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn photos(&self) -> Vec<&Row> {
        let mut seen = HashSet::new();
        self.grid
            .iter()
            .filter(|&&row| seen.insert(row))
            .map(|&row| &self.rows[row])
            .collect()
    }

    /// The photo at grid index `index`.
    fn shown(&self, index: usize) -> Option<&Row> {
        self.grid.get(index).map(|&row| &self.rows[row])
    }

    /// Whether the scan has finished and no thumbnail is being decoded or
    /// developed.
    pub fn is_idle(&self) -> bool {
        !matches!(self.status, ScanStatus::Scanning)
            && !self.metadata.is_busy()
            && self.loader.as_ref().is_none_or(ThumbnailLoader::is_idle)
            && self
                .renderer
                .as_ref()
                .is_none_or(DevelopedRenderer::is_idle)
            && self.survey.is_idle()
            && !self.reference.loading()
            && self
                .rebuilder
                .as_ref()
                .is_none_or(ThumbnailRebuilder::is_idle)
            && self.smart.is_idle()
            && self.folder_load.is_none()
            && !self.trash_busy()
            && !self.sidecars_busy()
    }

    /// Whether developed thumbnails wait for embedded ones now.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn holds_developed(&self) -> bool {
        self.renderer
            .as_ref()
            .is_some_and(DevelopedRenderer::is_held)
    }

    pub fn first_thumbnail_latency(&self) -> Option<Duration> {
        self.first_thumbnail
    }

    /// Why the selected photo cannot be opened in the Loupe or Develop, if
    /// it cannot. An offline photo opens read-only from its offline preview
    /// (#227, step 3), and an unsupported one from its embedded preview
    /// (#282): see [`Self::read_only`].
    pub fn develop_blocker(photo: &(impl RowFacts + ?Sized)) -> Option<String> {
        match photo.availability() {
            Availability::Missing => Some(format!(
                "{} is missing: it was not found when its folder was last scanned",
                photo.file_name()
            )),
            Availability::Offline | Availability::Online => None,
        }
    }

    /// Whether `photo` opens read-only, never decoded: its original is
    /// offline, or the decoder does not support it.
    pub fn read_only(photo: &(impl RowFacts + ?Sized)) -> bool {
        photo.availability() == Availability::Offline
            || photo.index_state() == IndexState::Unsupported
    }

    /// Why an unsupported photo cannot be developed or exported.
    pub fn unsupported_reason(photo: &(impl RowFacts + ?Sized)) -> Option<String> {
        (photo.index_state() == IndexState::Unsupported).then(|| {
            format!(
                "{} is not supported: {}",
                photo.file_name(),
                photo.index_message().unwrap_or("unknown camera or format")
            )
        })
    }

    /// Why the photo cannot be exported (or developed from its original),
    /// if it cannot: offline or unsupported, besides
    /// [`Self::develop_blocker`].
    /// What background indexing waits on, to pause it while an export
    /// reads originals; `None` without an index.
    pub fn scan_gate(&self) -> Option<library_index::ScanGate> {
        self.index.as_ref().map(IndexService::scan_gate)
    }

    pub fn export_blocker(photo: &(impl RowFacts + ?Sized)) -> Option<String> {
        if let Some(blocker) = Self::develop_blocker(photo) {
            return Some(blocker);
        }
        if photo.availability() == Availability::Offline {
            return Some(format!("{} is offline", photo.file_name()));
        }
        Self::unsupported_reason(photo)
    }

    /// Shows `message` in the status line.
    pub fn report(&mut self, message: String) {
        self.notice = Some(message);
        self.update_ui();
    }

    /// Pushes labels, layout and the visible tiles to the UI and requests
    /// the thumbnails they need.
    fn update_ui(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        // Text typed for other photos goes to them before the panel moves on.
        if self
            .pending_edit
            .as_ref()
            .is_some_and(|pending| pending.targets != self.edit_targets())
            && let Err(error) = self.commit_pending()
        {
            eprintln!("lysarkiv warning: {error}");
            self.add_problem(
                error,
                "",
                "What you typed wasn't saved. Select the photos and type it again.",
            );
        }
        let state = app.global::<LibraryState>();
        state.set_has_source(self.source.is_some());
        state.set_can_go_back(self.can_navigate_history(false));
        state.set_can_go_forward(self.can_navigate_history(true));
        state.set_source_label(self.source_label().into());
        state.set_status_label(self.status_label().into());
        self.publish_messages(&state);
        let stack = self.stack_state();
        state.set_has_stack(stack.is_some());
        state.set_stack_open(stack == Some(true));
        state.set_empty_label(self.empty_label().into());
        state.set_cell_width(self.layout.cell_width);
        state.set_cell_height(self.layout.cell_height);
        state.set_content_height(self.layout.content_height(self.grid.len()));
        let mut filter = filter_info(&self.filter, self.offline_view.availability, |id| {
            self.keyword_label(id)
        });
        filter.active |= !self.metadata.selection.is_empty();
        state.set_filter(filter);
        let strip = app.global::<FilmstripState>();
        strip.set_content_width(self.strip.content_width(self.grid.len()));
        strip.set_label(self.strip_label().into());
        self.update_tiles();
        self.publish_culling();
        self.publish_process();
        self.publish_info();
        self.publish_fields();
        self.smart_poll();
        self.publish_sidebar();
        self.publish_offline_view();
        self.publish_offline_sheet();
        self.publish_relink(&app);
        self.publish_removal(&app);
        self.publish_import(&app);
        let versions = app.global::<crate::VersionsState>();
        versions.set_revision(versions.get_revision().wrapping_add(1));
        if !self.drain_survey() {
            self.update_survey();
        }
    }

    /// The Info panel's photo: in the grid the current one, even if the
    /// filter hides it; on the stage the photo it shows (the Loupe's,
    /// #190, or Develop's), as it steps.
    fn info_photo(&self) -> Option<Cow<'_, LibraryPhoto>> {
        let on_stage = self
            .app
            .upgrade()
            .is_some_and(|app| !app.global::<LibraryState>().get_active());
        let id = if on_stage {
            self.develop_photo.as_ref()
        } else {
            self.selected.as_ref()
        };
        self.photo(id?)
    }

    /// Shows the current photo's metadata in the Info panel (#191),
    /// reading its stored details once per photo.
    fn publish_info(&mut self) {
        let Some(photo) = self.info_photo().map(Cow::into_owned) else {
            self.info_details = None;
            self.show_info(String::new(), Vec::new());
            self.publish_info_collections(None);
            self.publish_info_overlay(None);
            return;
        };
        let id = photo.id.clone();
        if self
            .info_details
            .as_ref()
            .is_none_or(|cached| cached.id != id)
        {
            let details = match &self.catalog {
                Ok(catalog) => catalog.photo_details(&id).unwrap_or_else(|error| {
                    eprintln!("library: could not read the details of {id}: {error}");
                    None
                }),
                Err(_) => None,
            };
            let saved_sidecar = self.saved_sidecar_name(&photo);
            self.info_details = Some(InfoDetails {
                id,
                read: details,
                saved_sidecar,
            });
        }
        let details = self
            .info_details
            .as_ref()
            .and_then(|details| details.read.as_ref());
        let mut sections = info::sections(&photo, details);
        if let Some(name) = self
            .info_details
            .as_ref()
            .and_then(|details| details.saved_sidecar.as_deref())
        {
            info::show_saved_sidecar(&mut sections, name);
        }
        let overlay = crate::info_overlay::Facts::of(&photo, &sections);
        let name = photo.file_name.clone();
        let id = photo.id.clone();
        self.publish_info_overlay(Some((id.clone(), overlay)));
        if let Some(section) = self.lightroom_section(&id) {
            sections.push(section);
        }
        self.show_info(name, sections);
        self.publish_info_collections(Some(id));
    }

    /// The info overlay's values (#317): the Info panel's photo, over the
    /// Loupe's or Develop's photo when the stage shows it.
    fn publish_info_overlay(&self, photo: Option<(PhotoId, crate::info_overlay::Facts)>) {
        if let Some(app) = self.app.upgrade() {
            let on_stage = !app.global::<LibraryState>().get_active();
            crate::info_overlay::set_photo(&app, photo, on_stage);
        }
    }

    /// The Info panel's Lightroom section (#185) for a photo imported from
    /// a Lightroom catalog: the catalog, the path Lightroom recorded and
    /// whether Lightroom's preview can show beside our develop.
    fn lightroom_section(&mut self, id: &PhotoId) -> Option<info::Section> {
        if let Some((cached, section)) = &self.info_lightroom
            && cached == id
        {
            return section.clone();
        }
        let section = match &self.catalog {
            Ok(catalog) => {
                let links = catalog.lightroom_links(id).unwrap_or_else(|error| {
                    eprintln!("library: could not read the Lightroom links of {id}: {error}");
                    Vec::new()
                });
                let develop = catalog
                    .lightroom_develop_report(id)
                    .unwrap_or_else(|error| {
                        eprintln!("library: could not read the Lightroom develop of {id}: {error}");
                        None
                    });
                let measuring = self
                    .lightroom_delta_e
                    .as_ref()
                    .is_some_and(|task| task.progress().busy);
                lightroom_import::reference_link(&links).map(|link| {
                    let status = self.reference.status(catalog, id, &links);
                    info::lightroom(link, status.as_ref(), develop.as_ref(), measuring)
                })
            }
            Err(_) => None,
        };
        self.info_lightroom = Some((id.clone(), section.clone()));
        section
    }

    /// Shows or hides Lightroom's preview beside the photo in Develop
    /// (#185).
    pub fn set_reference_shown(&mut self, shown: bool) {
        if let Some(app) = self.app.upgrade() {
            self.reference.set_shown(&app, shown);
        }
    }

    pub fn reference_shown(&self) -> bool {
        self.reference.shown()
    }

    pub fn reference_available(&self) -> bool {
        self.reference.available()
    }

    /// `ui.inspect`'s `reference`.
    pub fn reference_report(&self) -> serde_json::Value {
        match self.app.upgrade() {
            Some(app) => self.reference.inspect(&app),
            None => serde_json::Value::Null,
        }
    }

    fn show_info(&mut self, name: String, sections: Vec<info::Section>) {
        if sections == self.info_sections {
            return;
        }
        self.info_rows.set_vec(info::rows(&sections));
        self.info_sections = sections;
        if let Some(app) = self.app.upgrade() {
            app.global::<InfoState>().set_photo(name.into());
        }
    }

    /// `ui.inspect`'s `info` (#191): what the Info panel shows for the
    /// current photo (also while it is hidden), with the stored details.
    pub fn info_report(&self) -> Option<serde_json::Value> {
        let photo = self.info_photo()?;
        let details = self
            .info_details
            .as_ref()
            .filter(|details| details.id == photo.id)
            .and_then(|details| details.read.as_ref());
        let shown = self
            .app
            .upgrade()
            .is_some_and(|app| app.global::<LayoutState>().get_info());
        let mut report = info::report(&photo, details, &self.info_sections, shown);
        report["edit"] = self.edit_report();
        report["collections"] = self.info_collections_report();
        report["keywords"] = serde_json::json!(self.info_keyword_paths(&photo.id));
        Some(report)
    }

    /// `ui.inspect`'s `info.edit`: the edit fields for the edit targets.
    fn edit_report(&self) -> serde_json::Value {
        let editing = self
            .app
            .upgrade()
            .is_some_and(|app| app.global::<InfoState>().get_editing());
        let fields = self
            .field_states
            .as_ref()
            .map(|(_, _, states)| describe::report(states))
            .unwrap_or_default();
        serde_json::json!({
            "open": editing,
            "photos": self.edit_targets().len(),
            "fields": fields,
        })
    }

    /// The catalog's row for the photo open in Develop, if it is one.
    pub fn develop_photo_row(&self) -> Option<Cow<'_, LibraryPhoto>> {
        self.photo(self.develop_photo.as_ref()?)
    }

    /// The catalog's descriptive metadata for the photo open in Develop, if
    /// it is edited there, and its keywords as an export writes them;
    /// exports embed them in place of the file's own.
    pub fn develop_export_metadata(&self) -> (Option<Descriptive>, Option<ExportKeywords>) {
        let Some(photo) = self.develop_photo_row() else {
            return (None, None);
        };
        (
            photo.effective_descriptive().cloned(),
            self.export_keywords(&*photo),
        )
    }

    /// `photo`'s keywords as an export writes them, from the keyword tree
    /// and its flags (#228); `None` for a photo without catalog metadata,
    /// whose file's own keywords are written.
    pub fn export_keywords(&self, photo: &(impl RowFacts + ?Sized)) -> Option<ExportKeywords> {
        photo.effective_descriptive()?;
        Some(
            self.keywords
                .tree
                .export_keywords(&photo.keywords().assigned),
        )
    }

    /// The photos an Info panel edit applies to: on the stage the photo it
    /// shows (the Loupe's), in the grid the selection.
    pub fn edit_targets(&self) -> Vec<PhotoId> {
        let on_stage = self
            .app
            .upgrade()
            .is_some_and(|app| !app.global::<LibraryState>().get_active());
        if on_stage {
            self.develop_photo
                .iter()
                .filter(|id| self.row_of.contains_key(*id))
                .cloned()
                .collect()
        } else {
            self.selection_ids()
        }
    }

    /// The edit fields' states for the edit targets, read again only when
    /// the targets or their metadata changed.
    fn publish_fields(&mut self) {
        let targets = self.edit_targets();
        let generation = self.descriptive_generation;
        let fresh = self
            .field_states
            .as_ref()
            .is_some_and(|(ids, at, _)| *at == generation && *ids == targets);
        if !fresh {
            let empty = Descriptive::default();
            let effective: Vec<&Descriptive> = targets
                .iter()
                .filter_map(|id| self.row(id))
                .map(|row| row.descriptive.as_deref().unwrap_or(&empty))
                .collect();
            let mut states = describe::field_states(&effective);
            // Keywords come from the tree (#228 step 2).
            let keywords = self.keyword_field(&targets);
            for state in &mut states {
                if state.field == EditField::Keywords {
                    *state = keywords.clone();
                }
            }
            self.field_states = Some((targets.clone(), generation, states));
        }
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let info = app.global::<InfoState>();
        let editable = !targets.is_empty() && self.catalog.is_ok();
        info.set_editable(editable);
        info.set_edit_note(
            match targets.len() {
                0 | 1 => String::new(),
                count => format!("Applies to {count} selected photos"),
            }
            .into(),
        );
        let states = self
            .field_states
            .as_ref()
            .map(|(_, _, states)| states.as_slice())
            .unwrap_or_default();
        let fields: Vec<InfoField> = states.iter().map(describe::info_field).collect();
        if self.info_fields.row_count() != fields.len() {
            self.info_fields.set_vec(fields);
        } else {
            // Row by row, so a field being typed in keeps its focus.
            for (row, field) in fields.into_iter().enumerate() {
                if self.info_fields.row_data(row).as_ref() != Some(&field) {
                    self.info_fields.set_row_data(row, field);
                }
            }
        }
    }

    /// The Info panel's field `field` now reads `text` (typed, not yet
    /// committed); for keywords, suggests completions.
    pub fn stage_descriptive(&mut self, field: EditField, text: &str) -> Result<(), String> {
        let targets = self.edit_targets();
        if self
            .pending_edit
            .as_ref()
            .is_some_and(|pending| pending.field != field || pending.targets != targets)
        {
            self.commit_pending()?;
        }
        self.pending_edit = Some(PendingEdit {
            field,
            text: text.to_owned(),
            targets,
        });
        let suggestions = if field == EditField::Keywords {
            self.keyword_suggestions(text, describe::SUGGESTIONS)
        } else {
            Vec::new()
        };
        set_strings(&self.info_suggestions, suggestions);
        Ok(())
    }

    /// Commits the field being typed as one undo step. Returns the step's
    /// label, or `None` when nothing changed.
    pub fn commit_descriptive(&mut self) -> Result<Option<String>, String> {
        let committed = self.commit_pending();
        self.update_ui();
        committed
    }

    /// Drops the field being typed (Esc).
    pub fn cancel_descriptive(&mut self) {
        self.pending_edit = None;
        set_strings(&self.info_suggestions, Vec::new());
    }

    /// Sets `field` to `text` on the edit targets as one undo step, as
    /// typing it and pressing Return does (`info.set`).
    pub fn edit_descriptive(
        &mut self,
        field: EditField,
        text: &str,
    ) -> Result<Option<String>, String> {
        self.stage_descriptive(field, text)?;
        self.commit_descriptive()
    }

    fn commit_pending(&mut self) -> Result<Option<String>, String> {
        self.commit_pending_from(DraftTargets::Source)
    }

    fn commit_pending_from(&mut self, from: DraftTargets) -> Result<Option<String>, String> {
        let Some(pending) = self.pending_edit.take() else {
            return Ok(None);
        };
        set_strings(&self.info_suggestions, Vec::new());
        let targets = match from {
            DraftTargets::Source => self.targets_of(&pending.targets),
            DraftTargets::Catalog => self.draft_targets(&pending)?,
        };
        if pending.field == EditField::Keywords {
            let targets: Vec<PhotoId> = targets.into_iter().map(|target| target.id).collect();
            return self.commit_keyword_field(&targets, &pending.text);
        }
        let changes = describe::edit(&targets, pending.field, &pending.text);
        if changes.is_empty() {
            return Ok(None);
        }
        let label = describe::step_label(pending.field, changes.len());
        let (before, after): (Vec<_>, Vec<_>) = changes
            .into_iter()
            .map(|(id, before, after)| ((id.clone(), before), (id, after)))
            .unzip();
        self.write_descriptive(&after)?;
        self.history.record(LibraryStep::Metadata(MetadataStep {
            label: label.clone(),
            before,
            after,
        }));
        Ok(Some(label))
    }

    /// The photos a draft held through a Lightroom import's refresh was
    /// typed for, as they are now. The refresh may have taken one out of
    /// the source (an import that changed what a smart collection
    /// matches): it is read from the catalog, so the field still reaches
    /// it. Photos no longer in the catalog are reported, not dropped
    /// silently.
    fn draft_targets(&mut self, pending: &PendingEdit) -> Result<Vec<Target>, String> {
        let mut targets = self.targets_of(&pending.targets);
        let mut gone = 0;
        for id in &pending.targets {
            if self.row_of.contains_key(id) {
                continue;
            }
            let photo = self
                .catalog
                .as_ref()
                .map_err(|error| format!("metadata editing is unavailable: {error}"))?
                .photo(id)
                .map_err(|error| format!("could not read photo {id}: {error}"))?;
            match photo {
                Some(photo) => targets.push(Target::new(&photo.id, photo.descriptive.as_deref())),
                None => gone += 1,
            }
        }
        if gone > 0 {
            let error = format!(
                "The {} typed was not saved for {gone} {} no longer in the archive.",
                pending.field.label().to_lowercase(),
                if gone == 1 { "photo" } else { "photos" },
            );
            eprintln!("lysarkiv warning: {error}");
            self.add_problem(
                error,
                "",
                "Nothing to fix: those photos were removed from the archive while you typed.",
            );
        }
        Ok(targets)
    }

    /// Stores each photo's complete descriptive edits in the catalog and
    /// shows them; the originals are never written.
    fn write_descriptive(&mut self, states: &[(PhotoId, DescriptiveEdits)]) -> Result<(), String> {
        self.catalog
            .as_mut()
            .map_err(|error| format!("metadata editing is unavailable: {error}"))?
            .set_descriptive_edits(states)
            .map_err(|error| format!("could not save the metadata: {error}"))?;
        for (id, edits) in states {
            self.described.insert(id.clone(), edits.clone());
        }
        self.adopt_described(states.iter().map(|(id, edits)| (id, edits)));
        self.descriptive_changed();
        if !self.filter.text.is_empty() || !self.filter.keywords.is_empty() {
            self.refilter();
        }
        self.write_sidecars(states.iter().map(|(id, _)| id));
        Ok(())
    }

    /// Rows' descriptive metadata may have changed: the edit fields are
    /// read again.
    fn descriptive_changed(&mut self) {
        self.descriptive_generation = self.descriptive_generation.wrapping_add(1);
    }

    /// The filter bar's search field now reads `text`: it filters on it,
    /// and suggests catalog keywords to filter on.
    pub fn search(&mut self, text: &str) {
        self.change_filter(&[FilterChange::Text(text.to_owned())]);
    }

    /// Filters on the keyword a chip or suggestion labelled `label` is
    /// (clearing the search text that found it), or stops filtering on it.
    pub fn filter_keyword(&mut self, label: &str, on: bool) {
        let Some(id) = self.keyword_for_label(label) else {
            eprintln!("library: no keyword {label:?} to filter on");
            return;
        };
        let mut changes = vec![FilterChange::Keyword(id, Some(on))];
        if on {
            changes.push(FilterChange::Text(String::new()));
        }
        self.change_filter(&changes);
    }

    fn update_filter_suggestions(&mut self) {
        let suggestions = if self.filter.text.is_empty() {
            Vec::new()
        } else {
            self.keyword_filter_suggestions(&self.filter.text.clone())
        };
        let labels = suggestions.iter().map(|(_, label)| label.clone()).collect();
        self.keywords.filter_suggestions = suggestions;
        set_strings(&self.filter_suggestions, labels);
    }

    /// Publishes the undo state and the Develop photo's culling.
    fn publish_culling(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<CullState>();
        let undo = self.history.undo_step().map(|step| step.label().to_owned());
        let redo = self.history.redo_step().map(|step| step.label().to_owned());
        state.set_can_undo(undo.is_some());
        state.set_can_redo(redo.is_some());
        state.set_undo_label(menu_label("Undo", undo.as_deref()).into());
        state.set_redo_label(menu_label("Redo", redo.as_deref()).into());
        let develop = self
            .develop_photo
            .as_ref()
            .and_then(|id| self.culling_of(id));
        let mut info = cull_info(develop);
        info.in_target = self
            .develop_photo
            .as_ref()
            .is_some_and(|id| self.in_target(id));
        state.set_develop(info);
        let candidate = self
            .compare_photo
            .as_ref()
            .and_then(|id| self.culling_of(id));
        let mut info = cull_info(candidate);
        info.in_target = self
            .compare_photo
            .as_ref()
            .is_some_and(|id| self.in_target(id));
        app.global::<CompareState>().set_candidate_cull(info);
    }

    /// Refreshes the grid's and the filmstrip's tile slots and requests the
    /// thumbnails they need, dropping queued decodes neither needs.
    fn update_tiles(&mut self) {
        self.read_details();
        let mut wanted = HashSet::new();
        let mut pending = Vec::new();
        self.looks.visible.clear();
        let grid_slots = self.update_grid_tiles(&mut wanted, &mut pending);
        let strip_slots = self.update_strip_tiles(&mut wanted, &mut pending);
        self.note_offline_ahead(&mut pending);
        self.cache_removal_thumbnails(&mut wanted);
        self.looks.images.grow_to((grid_slots + strip_slots) * 3);
        if let Some(loader) = &self.loader {
            loader.retain(&wanted);
        }
        if let Some(renderer) = &self.renderer {
            renderer.set_visible(self.looks.visible.clone());
        }
        if pending != self.prioritized {
            // Offline photos wait for Lightroom's previews, the others for
            // the indexer.
            let (online, offline): (Vec<PhotoId>, Vec<PhotoId>) =
                pending.iter().cloned().partition(|id| {
                    self.row(id)
                        .is_some_and(|photo| photo.availability == Availability::Online)
                });
            if let Some(index) = &self.index {
                index.prioritize(&online);
            }
            if let Some(task) = &self.lightroom_thumbnails {
                task.prioritize(offline);
            }
            self.prioritized = pending;
        }
    }

    /// Whether embedded thumbnails are being made: a scan or an import
    /// indexing new or changed files, or ones a tile on screen found gone
    /// made again. Developed thumbnails wait (for at most
    /// [`developed::HOLD_LIMIT`] at a time).
    fn making_embedded_thumbnails(&self) -> bool {
        (matches!(self.status, ScanStatus::Scanning)
            && self.progress.indexed < self.progress.queued)
            || self.importing.indexing()
            || self
                .rebuilder
                .as_ref()
                .is_some_and(ThumbnailRebuilder::making_visible)
    }

    /// Asks for the thumbnails the decoders found gone, and takes those
    /// made again: their tiles ask for them anew.
    fn rebuild_missing_thumbnails(&mut self) -> bool {
        let Some(rebuilder) = &self.rebuilder else {
            return false;
        };
        let mut changed = false;
        for id in std::mem::take(&mut self.looks.rebuild) {
            // Offline (or never read from its file): it waits, as missing,
            // for its drive to come back or a scan to read it.
            if let Some(request) = self
                .photo(&id)
                .and_then(|photo| ThumbnailRequest::of(&photo))
            {
                rebuilder.rebuild(request);
            }
        }
        let mut updated = Vec::new();
        while let Some(rebuilt) = rebuilder.try_result() {
            self.looks.rebuilt(&rebuilt.photo, rebuilt.outcome);
            updated.extend(
                rebuilt
                    .updated
                    .filter(|photo| self.row_of.contains_key(&photo.id)),
            );
            changed = true;
        }
        if !updated.is_empty() {
            self.upsert(updated);
        }
        changed
    }

    /// Shows the thumbnails taken from Lightroom's previews since the last
    /// drain in the tiles. Returns whether the rest of the window needs
    /// updating.
    fn drain_lightroom_thumbnails(&mut self) -> bool {
        let Some(task) = &self.lightroom_thumbnails else {
            return false;
        };
        let mut photos = task.try_updates();
        photos.retain(|photo| self.row_of.contains_key(&photo.id));
        if photos.is_empty() {
            return false;
        }
        // Only the thumbnails changed: the tiles ask for them, and nothing
        // else in the window needs updating (#518), which at 100,000 rows
        // would cost the window 15 ms for each batch.
        self.upsert(photos);
        self.update_tiles();
        false
    }

    /// The photos whose thumbnails were last asked for first, in order: the
    /// ones on screen, then the offline ones just ahead of the grid.
    pub fn prioritized_photos(&self) -> &[PhotoId] {
        &self.prioritized
    }

    /// Long background work and how far it is, for the window's header, so
    /// the user can see what keeps the computer busy (#518). Empty when
    /// there is none.
    pub fn background_work(&self) -> String {
        let of = |done: u64, queued: usize| {
            let done = done as usize;
            format!("{} of {}", group_digits(done), group_digits(done + queued))
        };
        let mut parts = Vec::new();
        if let Some(progress) = self.lightroom_thumbnail_progress() {
            let done = progress.made + progress.without_preview + progress.failed;
            if progress.queued > 0 {
                parts.push(format!(
                    "Making thumbnails from Lightroom previews: {}",
                    of(done, progress.queued)
                ));
            } else if progress.references_queued > 0 {
                parts.push(format!(
                    "Keeping Lightroom previews to compare with: {}",
                    of(progress.references, progress.references_queued)
                ));
            }
        }
        if let Some(progress) = self.lightroom_delta_e_progress()
            && progress.busy
            && progress.queued > 0
        {
            parts.push(format!(
                "Comparing with Lightroom: {}",
                of(progress.measured + progress.unmeasured, progress.queued)
            ));
        }
        parts.join(", ")
    }

    /// Shows [`Self::background_work`] when it changed, without the rest
    /// of the window's update.
    fn publish_background_work(&mut self) {
        let work = self.background_work();
        if work == self.shown_background_work {
            return;
        }
        if let Some(app) = self.app.upgrade() {
            app.global::<LibraryState>()
                .set_background_work(work.as_str().into());
        }
        self.shown_background_work = work;
    }

    /// The background task's progress, for `ui.inspect`.
    pub fn lightroom_thumbnail_progress(&self) -> Option<lightroom_import::thumbnails::Progress> {
        self.lightroom_thumbnails
            .as_ref()
            .map(LightroomThumbnails::progress)
    }

    /// Stops the Lightroom thumbnail task and frees what it holds, so the
    /// large offline bench can measure it (#520).
    pub fn stop_lightroom_thumbnails(&mut self) {
        if let Some(mut task) = self.lightroom_thumbnails.take() {
            task.shutdown();
        }
    }

    /// Adds the offline photos one screen ahead of the grid, in the
    /// direction it scrolls, after the ones on screen: their thumbnails
    /// from Lightroom's previews are made before they come into view (#518).
    /// Online photos wait for the indexer as before.
    fn note_offline_ahead(&self, pending: &mut Vec<PhotoId>) {
        if self.viewport.1 <= 0.0 {
            return;
        }
        let ahead = self.layout.ahead_range(
            self.scroll,
            self.viewport.1,
            self.grid.len(),
            OVERSCAN_ROWS,
            self.scrolling_up,
        );
        let ahead: Vec<usize> = if self.scrolling_up {
            ahead.rev().collect()
        } else {
            ahead.collect()
        };
        for index in ahead {
            let photo = &self.rows[self.grid[index]];
            if photo.availability == Availability::Offline {
                note_pending(photo, pending);
            }
        }
    }

    fn update_grid_tiles(
        &mut self,
        wanted: &mut HashSet<String>,
        pending: &mut Vec<PhotoId>,
    ) -> usize {
        let count = self.grid.len();
        let slots = if self.viewport.1 > 0.0 {
            self.layout.slot_count(self.viewport.1, OVERSCAN_ROWS)
        } else {
            0
        };
        let range = self
            .layout
            .visible_range(self.scroll, self.viewport.1, count, OVERSCAN_ROWS);
        let range = range.start..range.end.min(range.start + slots);
        self.read_version_settings(range.clone());
        let current = self.selected_index();
        let mut desired: Vec<LibraryTile> = vec![LibraryTile::default(); slots];
        for index in range {
            let stack = self.cell_stack(index);
            let (image, unreadable) =
                self.fetch_cell(self.grid[index], stack.version.as_ref(), wanted);
            let photo = &self.rows[self.grid[index]];
            let (x, y) = self.layout.cell_origin(index);
            note_pending(photo, pending);
            let (state, placeholder) = tile_state(photo, image.is_some(), unreadable);
            desired[index % slots] = LibraryTile {
                shown: true,
                index: index as i32,
                x,
                y,
                has_image: image.is_some(),
                image: image.unwrap_or_default(),
                name: Self::cell_name(photo, &stack).into(),
                state,
                placeholder: placeholder.into(),
                current: Some(index) == current,
                selected: self.cell_selected(index) || Some(index) == current,
                flag: flag_value(photo.culling.flag),
                rating: i32::from(photo.culling.rating),
                label: label_value(photo.culling.color_label),
                in_target: self.cell_in_target(index, &photo.id),
                offline_badge: self.offline_badge(photo).into(),
                stack_badge: stack.badge.as_str().into(),
                in_stack: stack.open,
            };
        }
        publish_slots(&self.tiles, desired);
        slots
    }

    fn update_strip_tiles(
        &mut self,
        wanted: &mut HashSet<String>,
        pending: &mut Vec<PhotoId>,
    ) -> usize {
        let slots = self.strip.slot_count();
        let current = self.develop_index();
        let mut desired: Vec<FilmstripTile> = vec![FilmstripTile::default(); slots];
        let range = self.strip.visible_range(self.grid.len());
        self.read_version_settings(range.clone());
        for index in range {
            let stack = self.cell_stack(index);
            let (image, unreadable) =
                self.fetch_cell(self.grid[index], stack.version.as_ref(), wanted);
            let photo = &self.rows[self.grid[index]];
            note_pending(photo, pending);
            let (state, placeholder) = tile_state(photo, image.is_some(), unreadable);
            desired[index % slots] = FilmstripTile {
                shown: true,
                index: index as i32,
                x: self.strip.x(index),
                has_image: image.is_some(),
                image: image.unwrap_or_default(),
                name: Self::cell_name(photo, &stack).into(),
                placeholder: placeholder.into(),
                current: Some(index) == current,
                dimmed: state == TileState::Offline
                    || state == TileState::Missing
                    || state == TileState::Unsupported
                    || photo.culling.flag == Flag::Rejected,
                flag: flag_value(photo.culling.flag),
                rating: i32::from(photo.culling.rating),
                label: label_value(photo.culling.color_label),
                in_target: self.cell_in_target(index, &photo.id),
                stack_badge: stack.badge.into(),
            };
        }
        publish_slots(&self.strip_tiles, desired);
        slots
    }

    /// "3 of 120", or "120 photos" when the Develop photo is not in the
    /// sequence, marked when a filter is on.
    fn strip_label(&self) -> String {
        let position = self.develop_index();
        let mut label = match position {
            Some(index) => format!(
                "{} of {}",
                group_digits(index + 1),
                group_digits(self.grid.len())
            ),
            None => count_label(self.grid.len(), "photo"),
        };
        if !matches!(self.source, Some(Source::Folder(_)) | None) {
            label = format!("{}, {label}", self.source_name());
        }
        if !self.unfiltered() {
            label.push_str(", filtered");
        }
        label
    }

    fn status_label(&self) -> String {
        if let Err(error) = &self.catalog {
            return format!("Archive unavailable: {error}");
        }
        if let Some(notice) = &self.notice {
            return notice.clone();
        }
        if self.source.is_none() {
            return String::new();
        }
        let mut offline = 0;
        let mut missing = 0;
        let mut unreadable = 0;
        for photo in &self.rows {
            match photo.availability {
                Availability::Offline => offline += 1,
                Availability::Missing => missing += 1,
                Availability::Online => {}
            }
            if matches!(
                photo.index_state,
                IndexState::Unsupported | IndexState::Failed
            ) {
                unreadable += 1;
            }
        }
        let mut parts = vec![if self.unfiltered() {
            count_label(self.rows.len(), "photo")
        } else {
            format!(
                "{} of {}",
                group_digits(self.stacks.photos),
                count_label(self.rows.len(), "photo")
            )
        }];
        if self.folder_load.is_some() {
            // Only the first photos are shown yet (#518).
            parts[0] = "Reading photos…".to_owned();
        }
        let selected = self.selection_ids().len();
        if selected > 1 {
            parts.push(format!("{} selected", count_label(selected, "photo")));
        }
        // A volume that is away says so, whatever the last scan found.
        let away = self
            .root_volume
            .and_then(|root| self.volume_status(root))
            .map(|status| &status.volume)
            .filter(|volume| volume.state != VolumeState::Online);
        match &self.status {
            _ if away.is_some() && !matches!(self.status, ScanStatus::Scanning) => {
                if let Some(volume) = away {
                    parts.push(format!(
                        "{}: showing cached photos",
                        offline_message(volume)
                    ));
                }
            }
            ScanStatus::Scanning if !self.progress.walk_complete => {
                parts.push(format!(
                    "looking for photos… {} found",
                    self.progress.discovered
                ));
            }
            ScanStatus::Scanning if self.progress.queued > 0 => parts.push(format!(
                "indexing {} of {}",
                self.progress.indexed, self.progress.queued
            )),
            ScanStatus::Scanning => parts.push("checking…".to_owned()),
            // Why is in the messages (#411).
            ScanStatus::Finished {
                outcome: ScanOutcome::NoAccess,
                ..
            } => parts.push("no access: showing cached photos".to_owned()),
            ScanStatus::Finished {
                outcome: ScanOutcome::VolumeOffline,
                message,
            } => parts.push(format!(
                "{}: showing cached photos",
                message.as_deref().unwrap_or("folder offline")
            )),
            ScanStatus::Finished {
                outcome: ScanOutcome::FolderMissing,
                ..
            } => parts.push("folder missing: showing cached photos".to_owned()),
            ScanStatus::Finished {
                outcome: ScanOutcome::Failed,
                ..
            } => parts.push("indexing failed".to_owned()),
            // The folders it could not read are in the messages (#411).
            ScanStatus::Finished {
                outcome: ScanOutcome::Partial,
                ..
            } => {}
            ScanStatus::Finished {
                message: Some(message),
                ..
            } => parts.push(message.clone()),
            ScanStatus::Finished { .. } | ScanStatus::Idle => {}
        }
        if matches!(self.status, ScanStatus::Finished { .. })
            && away.is_none()
            && self.progress.left_out > 0
        {
            parts.push(left_out_label(self.progress.left_out));
        }
        // A check adds nothing (#399): say what Sync Folder… would offer.
        if matches!(self.status, ScanStatus::Finished { .. })
            && away.is_none()
            && self.progress.uncatalogued > 0
        {
            parts.push(format!(
                "{} not in the archive",
                count_label(
                    usize::try_from(self.progress.uncatalogued).unwrap_or(usize::MAX),
                    "new photo"
                )
            ));
        }
        if offline > 0 {
            parts.push(format!("{} offline", group_digits(offline)));
        }
        if missing > 0 {
            parts.push(format!("{} missing", group_digits(missing)));
        }
        if unreadable > 0 {
            parts.push(format!("{unreadable} unreadable"));
        }
        // Detected moves wait for an answer (decision 3).
        match self.relinking.moves.len() {
            0 => {}
            1 => parts.push("1 move to review".to_owned()),
            moves => parts.push(format!("{moves} moves to review")),
        }
        parts.join(", ")
    }

    fn empty_label(&self) -> String {
        if let Err(error) = &self.catalog {
            return format!("The archive is unavailable: {error}");
        }
        match (&self.source, &self.status) {
            (None, _) => "Choose a source in the sidebar, or import photos".to_owned(),
            (Some(Source::Folder(_)), ScanStatus::Finished { .. }) if self.rows.is_empty() => {
                "No photos from this folder in the archive".to_owned()
            }
            (Some(Source::All), _) if self.rows.is_empty() => {
                "The archive has no photos yet: import some to start".to_owned()
            }
            (Some(Source::Collection(id)), _) if self.rows.is_empty() => {
                match self.collection(*id).map(|collection| collection.kind) {
                    Some(catalog_sqlite::CollectionKind::Set) => {
                        "No photos in this set's collections yet".to_owned()
                    }
                    _ => "No photos in this collection yet: select some and press B, or use \
                          Archive ▸ Add to Collection…"
                        .to_owned(),
                }
            }
            (Some(Source::Keyword(_)), _) if self.rows.is_empty() => {
                "No photos have this keyword: select some and tick its box, or press Cmd-K"
                    .to_owned()
            }
            (Some(Source::Missing), _) if self.rows.is_empty() => {
                "No photos are missing".to_owned()
            }
            (Some(Source::Import(_)), _) if self.rows.is_empty() => {
                if self.importing.running() {
                    "Importing…".to_owned()
                } else {
                    "The previous import added no photos".to_owned()
                }
            }
            (Some(_), _) if self.grid.is_empty() && !self.rows.is_empty() => {
                "No photos match the filter".to_owned()
            }
            _ => String::new(),
        }
    }
}

/// Shows `edits` over `photo`'s own descriptive metadata.
/// Shows `edits` on `photo`, keeping its keywords: they are the tree's
/// (#228 step 2), never the edits'.
fn adopt_descriptive(descriptive: &mut Option<Box<DescriptiveRecord>>, edits: &DescriptiveEdits) {
    let mut edits = edits.clone();
    edits.keywords = None;
    let record = match descriptive.as_deref() {
        Some(record) => record.with_edits(edits),
        None => DescriptiveRecord::new(Descriptive::default(), edits),
    };
    *descriptive = Some(Box::new(record));
}

fn set_strings(model: &VecModel<SharedString>, strings: Vec<String>) {
    let strings: Vec<SharedString> = strings.into_iter().map(SharedString::from).collect();
    if !model.iter().eq(strings.iter().cloned()) {
        model.set_vec(strings);
    }
}

fn menu_label(verb: &str, step: Option<&str>) -> String {
    match step {
        Some(step) => format!("{verb} {step}"),
        None => verb.to_owned(),
    }
}

/// The badge values for a photo's culling, or "unavailable".
pub fn cull_info(culling: Option<Culling>) -> CullInfo {
    match culling {
        Some(culling) => CullInfo {
            available: true,
            flag: flag_value(culling.flag),
            rating: i32::from(culling.rating),
            label: label_value(culling.color_label),
            in_target: false,
        },
        None => CullInfo::default(),
    }
}

/// Whether Caps Lock is on, read from the OS when the key is pressed.
#[cfg(target_os = "macos")]
fn caps_lock_on() -> bool {
    use objc2_app_kit::{NSEvent, NSEventModifierFlags};
    NSEvent::modifierFlags_class().contains(NSEventModifierFlags::CapsLock)
}

/// Elsewhere, only the Photo ▸ Auto Advance toggle turns auto-advance on.
#[cfg(not(target_os = "macos"))]
fn caps_lock_on() -> bool {
    false
}

/// `path` without `.` and `..` components and a trailing slash, resolved
/// without the file system (so symbolic links are not followed).
fn lexically_normal(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            other => normal.push(other),
        }
    }
    normal
}

fn open_catalog(path: &Path) -> Result<Library, String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    Library::open(path).map_err(|error| error.to_string())
}

/// Wakes the UI thread (once per batch) when background work has results.
fn wake_notifier(app: slint::Weak<AppWindow>, pending: Arc<AtomicBool>) -> thumbnails::Notify {
    Arc::new(move || {
        if pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let woken = app.upgrade_in_event_loop(|app| app.global::<LibraryState>().invoke_wake());
        if woken.is_err() {
            // No event loop (headless tests): the owner drains explicitly.
            pending.store(false, Ordering::Release);
        }
    })
}

/// Visible photos still waiting to be indexed, so the indexer takes them
/// first.
/// Notes a visible photo that waits for its thumbnail: from the indexer
/// when online, from Lightroom's previews when imported offline.
fn note_pending(photo: &Row, pending: &mut Vec<PhotoId>) {
    let waits = match photo.availability {
        Availability::Online => true,
        Availability::Offline => photo
            .details()
            .is_none_or(|details| details.thumbnail.is_none()),
        Availability::Missing => false,
    };
    if photo.index_state == IndexState::Pending && waits && !pending.contains(&photo.id) {
        pending.push(photo.id.clone());
    }
}

/// Writes recycled tile slots, touching only the ones that changed.
fn publish_slots<T: Clone + PartialEq + 'static>(model: &VecModel<T>, desired: Vec<T>) {
    if model.row_count() != desired.len() {
        model.set_vec(desired);
        return;
    }
    for (slot, tile) in desired.into_iter().enumerate() {
        if model.row_data(slot).as_ref() != Some(&tile) {
            model.set_row_data(slot, tile);
        }
    }
}

fn tile_state(photo: &Row, has_image: bool, unreadable: bool) -> (TileState, &str) {
    let (thumbnail, fingerprint) = photo.details().map_or((false, false), |details| {
        (details.thumbnail.is_some(), details.fingerprint.is_some())
    });
    match photo.availability {
        // Its thumbnail shows when kept; otherwise there is nothing to see
        // until its volume is back (#227 step 3).
        Availability::Offline => return (TileState::Offline, "No preview"),
        Availability::Missing => return (TileState::Missing, "Original missing"),
        Availability::Online => {}
    }
    match photo.index_state {
        IndexState::Unsupported => (TileState::Unsupported, "Unsupported camera or format"),
        IndexState::Failed => (TileState::Failed, "Could not read this file"),
        IndexState::Pending => (TileState::Pending, "Indexing…"),
        IndexState::Indexed if has_image => (TileState::Ready, ""),
        IndexState::Indexed if unreadable => (TileState::Ready, "No preview"),
        // No embedded preview: its developed look is on its way (#291).
        IndexState::Indexed if !thumbnail && fingerprint => (TileState::Ready, "Developing…"),
        IndexState::Indexed if !thumbnail => (TileState::Ready, "No preview"),
        IndexState::Indexed => (TileState::Ready, ""),
    }
}

/// The content-probe question's explanation.
fn question_detail(question: &VolumeQuestion) -> String {
    format!(
        "{} of {} sampled photos are there with the same size and content. {} in this archive {} on \"{}\".",
        question.matched,
        question.sampled,
        count_label(
            usize::try_from(question.photos).unwrap_or(usize::MAX),
            "photo"
        ),
        if question.photos == 1 { "is" } else { "are" },
        question.known,
    )
}

/// Catalog order: byte order of the path, as SQLite sorts `source_path`.
fn path_order(a: &Path, b: &Path) -> std::cmp::Ordering {
    a.as_os_str()
        .as_encoded_bytes()
        .cmp(b.as_os_str().as_encoded_bytes())
}

pub(crate) fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

pub(crate) fn group_digits(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// "12 photos left out by an earlier import": a scan or synchronisation
/// found photos an Add import left unchecked or unlisted.
fn left_out_label(count: u64) -> String {
    format!(
        "{} left out by an earlier import",
        count_label(usize::try_from(count).unwrap_or(usize::MAX), "photo")
    )
}

fn count_label(count: usize, noun: &str) -> String {
    let grouped = group_digits(count);
    format!("{grouped} {noun}{}", if count == 1 { "" } else { "s" })
}

/// A Library dropped without [`LibraryController::shutdown`] (a check, say)
/// still stops its background work and waits for it, so nothing writes to
/// its catalog or cache afterwards. The app stops it first, which leaves
/// nothing to wait for here.
impl Drop for LibraryController {
    fn drop(&mut self) {
        crate::quit::join(self.stop_threads());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_grouped_and_pluralised() {
        assert_eq!(count_label(0, "photo"), "0 photos");
        assert_eq!(count_label(1, "photo"), "1 photo");
        assert_eq!(count_label(1_002, "photo"), "1,002 photos");
        assert_eq!(count_label(1_234_567, "photo"), "1,234,567 photos");
    }

    #[test]
    fn a_folder_path_is_normalised_without_the_file_system() {
        assert_eq!(
            lexically_normal(Path::new("/a/apps/desktop/../../fixtures/./raw/")),
            PathBuf::from("/a/fixtures/raw")
        );
        assert_eq!(lexically_normal(Path::new("/..")), PathBuf::from("/"));
    }

    #[test]
    fn paths_sort_in_catalog_byte_order() {
        let mut paths = ["/a/b.pef", "/a.b/c.pef", "/a/B.pef", "/a/b/c.raf"]
            .map(PathBuf::from)
            .to_vec();
        paths.sort_by(|a, b| path_order(a, b));
        let sorted: Vec<_> = paths.iter().map(|path| path.to_str().unwrap()).collect();
        assert_eq!(sorted, ["/a.b/c.pef", "/a/B.pef", "/a/b.pef", "/a/b/c.raf"]);
    }
}
