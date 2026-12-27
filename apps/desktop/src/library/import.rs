//! File ▸ Import Photos… (#305): the import sheet and the import it
//! starts.
//!
//! The sheet lists its source on a background thread (the photos arrive a
//! folder at a time, each checked against the catalog with its own
//! connection) while a few preview workers read each candidate's capture
//! time and embedded preview, the ones in view first. The candidates are
//! laid out here by capture day, and only the cells near the view are
//! sent to the UI; thumbnails far from it are let go once there are many.
//!
//! Add catalogues the checked photos where they are: the source folder
//! becomes a catalogued folder (or is already in one), and the index
//! service registers and indexes the files the sheet feeds it
//! ([`library_index::IndexService::import`]), logging each with the import
//! for CATALOG's Previous Import, which the grid shows as they arrive.
//! Copy ([`copy`]) copies them into a destination first, verified, and
//! feeds the copies instead: the destination becomes the catalogued
//! folder. Originals are only ever read.
//!
//! While no sheet shows, the window still looks at the mount table every
//! few seconds: a card mounted since is offered in the import bar
//! ("EOS_DIGITAL connected — Import…").

mod copy;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use catalog_sqlite::{
    ImportChoice, ImportTwin, Library, PhotoImport, PhotoImportId, PhotoImportMode, ScanOutcome,
};
use library_index::{
    Candidate, ImportHandle, Mount, MountSource, PROBE_DEADLINE, ScanProgress, Skipped, SyncChange,
    ask_system_until, candidate_preview, fingerprint, free_space_for, list_candidates,
    subfolders_of, suspected_duplicate, touch_path,
};
use raw_loader::RawDecoder;
use render_core::export::{CaptureTime, NamingFacts};
use serde_json::{Value, json};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};

use super::collections::Source;
use super::previews::format_bytes;
use super::{LibraryController, count_label, folder_name, group_digits};
use crate::{ImportHeading, ImportSource, ImportState, ImportTile};
use copy::{CopyJob, CopyMessage, CopyPlan, CopyRun, Eject, ImportSettings};

/// Threads reading the candidates' previews.
const PREVIEW_WORKERS: usize = 3;
/// Candidate thumbnails kept; beyond this, the ones furthest from the view
/// are let go (and read again if scrolled back to).
const THUMBNAILS_KEPT: usize = 1200;
/// Recent import sources the sheet offers.
const RECENT_SOURCES: usize = 5;
/// Files fed to the index service at a time.
const FEED_BATCH: usize = 100;
/// How long a volume may take to say whether it is a card.
const CARD_CHECK: Duration = Duration::from_secs(2);
/// The candidates' cells and day headings, in logical pixels: as
/// `DialogMetrics.import-cell-width`, `-cell-height` and `-header-height`.
const CELL_WIDTH: f32 = 152.0;
const CELL_HEIGHT: f32 = 150.0;
const HEADING_HEIGHT: f32 = 26.0;
/// Cells published above and below the view.
const OVERSCAN: f32 = CELL_HEIGHT * 2.0;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// How long the destination's disk may take to make the destination
/// folder and say how much is free.
const SPACE_CHECK: Duration = Duration::from_secs(5);

/// Add catalogues photos where they are; Copy copies them into the
/// destination first and catalogues the copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportMode {
    Add,
    Copy,
}

impl ImportMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Copy => "copy",
        }
    }
}

/// What a place in FROM is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaceKind {
    /// Removable media, or a volume with `DCIM` at its root.
    Card,
    Disk,
    Share,
    /// The folder chosen with Choose Folder… (or a command), when it is
    /// none of the others.
    Folder,
    /// A folder imported from before.
    Recent,
}

impl PlaceKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Card => "card",
            Self::Disk => "disk",
            Self::Share => "share",
            Self::Folder => "folder",
            Self::Recent => "recent",
        }
    }
}

/// A place FROM offers.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    kind: PlaceKind,
    name: String,
    path: PathBuf,
}

/// One candidate.
struct Entry {
    path: PathBuf,
    size: u64,
    /// The file's modification time, local: its day until the capture
    /// time is read.
    modified: Option<CaptureTime>,
    captured: Option<CaptureTime>,
    /// The capture time as read, and the camera: what Copy's names use.
    capture_text: Option<String>,
    camera: Option<String>,
    /// Checked or unchecked by the user; `None` follows the mode.
    choice: Option<bool>,
    /// Already in the catalog: Add leaves it be.
    catalogued: bool,
    /// An earlier Add left it unchecked: Add starts it unchecked again.
    left_out_before: bool,
    /// Catalogued photos with its name and size (Copy's duplicate rule).
    twins: Vec<ImportTwin>,
    /// Its head-and-tail fingerprint, read when it has twins.
    fingerprint: Option<String>,
    /// Copy's rule once read: already imported. `None` until then.
    duplicate: Option<bool>,
    /// Its preview has been read.
    read: bool,
    thumbnail: Option<Image>,
    /// Its thumbnail was let go; it is read again when it shows.
    dropped: bool,
}

impl Entry {
    fn time(&self) -> Option<CaptureTime> {
        self.captured.or(self.modified)
    }

    fn name(&self) -> String {
        folder_name(&self.path)
    }

    /// Possibly already imported (Copy): it has twins, and the rule has
    /// not cleared it yet.
    fn suspect(&self) -> bool {
        !self.twins.is_empty() && self.duplicate != Some(false)
    }

    /// Whether it can be checked: Add leaves catalogued photos be.
    fn enabled(&self, mode: ImportMode) -> bool {
        mode == ImportMode::Copy || !self.catalogued
    }

    fn is_checked(&self, mode: ImportMode) -> bool {
        match mode {
            ImportMode::Add => !self.catalogued && self.choice.unwrap_or(!self.left_out_before),
            ImportMode::Copy => self.choice.unwrap_or(!self.suspect()),
        }
    }

    /// "Already in the archive", "Already imported", "Checking…" or "".
    fn note(&self, mode: ImportMode) -> &'static str {
        match mode {
            ImportMode::Add if self.catalogued => "Already in the archive",
            ImportMode::Add if self.left_out_before => "Left out before",
            ImportMode::Copy if self.duplicate == Some(true) => "Already imported",
            ImportMode::Copy if self.suspect() => "Checking…",
            _ => "",
        }
    }

    /// Its capture time and camera, once read.
    fn facts(&self) -> Option<NamingFacts> {
        self.read.then(|| NamingFacts {
            capture_time: self.capture_text.clone(),
            camera: self.camera.clone(),
            version: None,
        })
    }
}

/// The candidates' positions in the grid's viewport.
#[derive(Default)]
struct Layout {
    width: f32,
    /// Each entry's cell, by entry index.
    cells: Vec<(f32, f32)>,
    /// The entries in the order shown.
    order: Vec<usize>,
    headings: Vec<(f32, String)>,
    height: f32,
}

/// The sheet while it shows.
struct Sheet {
    /// The sheet's own number, for the volume thread's answers.
    opened: u64,
    /// The listing's number, for its threads' answers.
    generation: u64,
    /// The source as chosen, and as the listing resolved it.
    source: Option<PathBuf>,
    resolved: Option<PathBuf>,
    /// Without subfolders, the source's own subfolders, once listed.
    unlisted: Vec<PathBuf>,
    subfolders: bool,
    mode: ImportMode,
    /// The user chose the mode for this source.
    mode_chosen: bool,
    /// Eject after import (a card).
    eject: bool,
    /// Why Copy cannot start (no space, a bad destination).
    problem: Option<String>,
    entries: Vec<Entry>,
    skipped: Skipped,
    listing: bool,
    error: Option<String>,
    /// Stops the listing and the preview workers.
    cancel: Arc<AtomicBool>,
    jobs: Arc<Jobs>,
    layout: Layout,
    layout_dirty: bool,
    /// The grid's visible width and height and its scroll offset.
    viewport: (f32, f32, f32),
    /// Listing started, and how long it took.
    started: Instant,
    listed: Option<Duration>,
    /// Volumes and recent sources, in FROM's order.
    places: Vec<Place>,
    /// The user volumes' mount points when last looked at.
    mounts: Vec<PathBuf>,
}

impl Sheet {
    fn closed(&self) {
        self.cancel.store(true, Ordering::Release);
        self.jobs.ready.notify_all();
    }

    fn checked(&self) -> impl Iterator<Item = &Entry> {
        let mode = self.mode;
        self.entries
            .iter()
            .filter(move |entry| entry.is_checked(mode))
    }

    /// The kind of place the source is on: the card, share or disk FROM
    /// lists that holds it, or a folder.
    fn source_kind(&self) -> PlaceKind {
        let Some(source) = self.source.as_deref() else {
            return PlaceKind::Folder;
        };
        self.places
            .iter()
            .filter(|place| {
                matches!(
                    place.kind,
                    PlaceKind::Card | PlaceKind::Share | PlaceKind::Disk
                )
            })
            .filter(|place| source.starts_with(&place.path))
            .max_by_key(|place| place.path.components().count())
            .map_or(PlaceKind::Folder, |place| place.kind)
    }

    /// The card the source is on, if it is on one.
    fn card(&self) -> Option<&Place> {
        let source = self.source.as_deref()?;
        self.places
            .iter()
            .find(|place| place.kind == PlaceKind::Card && source.starts_with(&place.path))
    }
}

/// The import running.
struct Run {
    import: PhotoImportId,
    handle: ImportHandle,
    source: PathBuf,
    total: usize,
    progress: ScanProgress,
    started: Instant,
    stopped: bool,
    /// Copy's part.
    copy: Option<CopyRun>,
}

/// What the last import did.
#[derive(Clone, Debug)]
struct Outcome {
    import: PhotoImportId,
    source: PathBuf,
    total: usize,
    added: u64,
    failed: u64,
    stopped: bool,
    elapsed: Duration,
    message: Option<String>,
    copy: Option<CopyRun>,
}

enum Message {
    Listed {
        generation: u64,
        found: Vec<Listed>,
        skipped: Skipped,
    },
    ListDone {
        generation: u64,
        resolved: Option<PathBuf>,
        /// Without subfolders, the source's own subfolders.
        unlisted: Vec<PathBuf>,
        result: Result<Skipped, String>,
    },
    Preview {
        generation: u64,
        index: usize,
        capture: Option<String>,
        camera: Option<String>,
        fingerprint: Option<String>,
        thumbnail: Option<SharedPixelBuffer<Rgb8Pixel>>,
    },
    Places {
        opened: u64,
        volumes: Vec<Place>,
    },
    /// Cards mounted since the mount table was last looked at.
    Mounted {
        cards: Vec<Place>,
    },
    Copy {
        import: PhotoImportId,
        message: CopyMessage,
    },
    Ejected {
        name: String,
        result: Result<(), String>,
    },
}

/// A listed candidate and what the catalog knows of it.
struct Listed {
    candidate: Candidate,
    catalogued: bool,
    left_out_before: bool,
    twins: Vec<ImportTwin>,
}

/// The previews to read: the listed paths, those in view first.
#[derive(Default)]
struct Jobs {
    state: Mutex<JobState>,
    ready: Condvar,
}

#[derive(Default)]
struct JobState {
    paths: Vec<PathBuf>,
    claimed: Vec<bool>,
    /// Read its fingerprint too (it may be a duplicate).
    fingerprint: Vec<bool>,
    next: usize,
    /// Possible duplicates, read before the rest; the last first.
    urgent: Vec<usize>,
    /// In view and not read; the last is taken first.
    priority: Vec<usize>,
}

impl Jobs {
    /// Queues previews; the ones flagged are read first, fingerprint too.
    fn push(&self, paths: impl IntoIterator<Item = (PathBuf, bool)>) {
        let mut state = self.state.lock().expect("import jobs");
        for (path, fingerprint) in paths {
            if fingerprint {
                let index = state.paths.len();
                state.urgent.insert(0, index);
            }
            state.paths.push(path);
            state.claimed.push(false);
            state.fingerprint.push(fingerprint);
        }
        drop(state);
        self.ready.notify_all();
    }

    fn prioritize(&self, mut indices: Vec<usize>) {
        indices.reverse();
        self.state.lock().expect("import jobs").priority = indices;
        self.ready.notify_all();
    }

    /// Lets entries be read again (their thumbnails were let go).
    fn release(&self, indices: &[usize]) {
        let mut state = self.state.lock().expect("import jobs");
        for &index in indices {
            if let Some(claimed) = state.claimed.get_mut(index) {
                *claimed = false;
            }
        }
    }

    /// The next preview to read and whether to read its fingerprint,
    /// waiting for one; `None` once cancelled.
    fn take(&self, cancel: &AtomicBool) -> Option<(usize, PathBuf, bool)> {
        let mut state = self.state.lock().expect("import jobs");
        loop {
            if cancel.load(Ordering::Acquire) {
                return None;
            }
            let claim = |state: &mut JobState, index: usize| {
                state.claimed[index] = true;
                (index, state.paths[index].clone(), state.fingerprint[index])
            };
            while let Some(index) = state.urgent.pop() {
                if !state.claimed[index] {
                    return Some(claim(&mut state, index));
                }
            }
            while let Some(index) = state.priority.pop() {
                if !state.claimed[index] {
                    return Some(claim(&mut state, index));
                }
            }
            while state.next < state.paths.len() {
                let index = state.next;
                state.next += 1;
                if !state.claimed[index] {
                    return Some(claim(&mut state, index));
                }
            }
            state = self
                .ready
                .wait_timeout(state, Duration::from_millis(250))
                .expect("import jobs")
                .0;
        }
    }
}

/// The import sheet, the running import and Previous Import.
pub(super) struct Importing {
    sheet: Option<Sheet>,
    generation: u64,
    sender: mpsc::Sender<Message>,
    receiver: mpsc::Receiver<Message>,
    run: Option<Run>,
    last_outcome: Option<Outcome>,
    /// The import bar shows (until dismissed).
    status: bool,
    /// CATALOG's Previous Import.
    pub last: Option<PhotoImport>,
    tiles: Rc<VecModel<ImportTile>>,
    /// Copy's choices and the mode per kind of source, and their file.
    settings: ImportSettings,
    settings_path: Option<PathBuf>,
    /// The user volumes' mount points when last looked at, for the card
    /// offer.
    mounts: Vec<PathBuf>,
    /// A card mounted since: the import bar offers it.
    offer: Option<Place>,
}

impl Importing {
    /// Whether the running import has photos still to index.
    pub(super) fn indexing(&self) -> bool {
        self.run
            .as_ref()
            .is_some_and(|run| !run.stopped && run.progress.indexed < run.progress.queued)
    }

    pub(super) fn new(app: &crate::AppWindow, mounts: &dyn MountSource) -> Self {
        let (sender, receiver) = mpsc::channel();
        let tiles = Rc::new(VecModel::default());
        app.global::<ImportState>().set_tiles(tiles.clone().into());
        Self {
            sheet: None,
            generation: 0,
            sender,
            receiver,
            run: None,
            last_outcome: None,
            status: false,
            last: None,
            tiles,
            settings: ImportSettings::default(),
            settings_path: None,
            mounts: user_mounts(mounts),
            offer: None,
        }
    }

    pub(super) fn running(&self) -> bool {
        self.run.is_some()
    }
}

impl Drop for Importing {
    fn drop(&mut self) {
        if let Some(sheet) = &self.sheet {
            sheet.closed();
        }
    }
}

impl LibraryController {
    /// Reads Previous Import from the catalog.
    pub(super) fn load_last_import(&mut self) {
        self.importing.last = match &self.catalog {
            Ok(catalog) => catalog.last_import().unwrap_or_else(|error| {
                eprintln!("library: could not read the last import: {error}");
                None
            }),
            Err(_) => None,
        };
    }

    /// Reads Copy's remembered choices from beside the catalog.
    pub(super) fn load_import_settings(&mut self) {
        self.importing.settings_path = self.catalog_path.as_deref().map(ImportSettings::path_for);
        self.importing.settings = ImportSettings::load(self.importing.settings_path.as_deref());
    }

    /// Previous Import as a source, if there has been an import.
    pub fn previous_import(&self) -> Option<Source> {
        self.importing
            .last
            .as_ref()
            .map(|last| Source::Import(last.id))
    }

    /// Opens the import sheet, listing `source` when given. Returns an
    /// error if The archive can't be opened.
    pub fn open_import(&mut self, source: Option<&Path>) -> Result<(), String> {
        if let Err(error) = &self.catalog {
            return Err(format!("The archive can't be opened: {error}"));
        }
        self.end_survey();
        if self.importing.sheet.is_none() {
            self.importing.generation += 1;
            let generation = self.importing.generation;
            self.importing.sheet = Some(Sheet {
                opened: generation,
                generation,
                source: None,
                resolved: None,
                unlisted: Vec::new(),
                subfolders: true,
                mode: self.importing.settings.mode_for(PlaceKind::Folder),
                mode_chosen: false,
                eject: false,
                problem: None,
                entries: Vec::new(),
                skipped: Skipped::default(),
                listing: false,
                error: None,
                cancel: Arc::new(AtomicBool::new(false)),
                jobs: Arc::new(Jobs::default()),
                layout: Layout::default(),
                layout_dirty: true,
                viewport: (0.0, 0.0, 0.0),
                started: Instant::now(),
                listed: None,
                places: self.recent_places(),
                mounts: user_mounts(self.mounts.as_ref()),
            });
            if let Some(app) = self.app.upgrade() {
                app.global::<ImportState>().set_viewport_y(0.0);
            }
            self.importing.offer = None;
            self.find_volumes(generation);
        }
        if let Some(source) = source {
            self.choose_import_source(source)?;
        }
        self.update_ui();
        Ok(())
    }

    /// Sync Folder… (#399): the sheet on `folder` and its subfolders, in
    /// Add, for this time only. The photos the catalog has show as already
    /// in it; the new ones come in only when Import is clicked.
    pub fn open_sync_review(&mut self, folder: &Path) -> Result<(), String> {
        self.open_import(None)?;
        if let Some(sheet) = self.importing.sheet.as_mut() {
            sheet.subfolders = true;
        }
        self.choose_import_source(folder)?;
        if let Some(sheet) = self.importing.sheet.as_mut() {
            sheet.mode = ImportMode::Add;
            sheet.mode_chosen = true;
        }
        self.update_ui();
        Ok(())
    }

    /// The import sources used before, newest first.
    fn recent_places(&self) -> Vec<Place> {
        let Ok(catalog) = &self.catalog else {
            return Vec::new();
        };
        catalog
            .recent_import_sources(RECENT_SOURCES)
            .unwrap_or_default()
            .into_iter()
            .map(|path| Place {
                kind: PlaceKind::Recent,
                name: folder_name(&path),
                path,
            })
            .collect()
    }

    /// Lists the user's volumes and finds the cards on a background
    /// thread, from the mount table and the system's description of each
    /// disk: no volume is read (#308).
    fn find_volumes(&self, opened: u64) {
        let sender = self.importing.sender.clone();
        let notify = Arc::clone(&self.notify);
        let source = Arc::clone(&self.mounts);
        let spawned = thread::Builder::new()
            .name("import-volumes".to_owned())
            .spawn(move || {
                let mounts = source.mounts().unwrap_or_default();
                let mut found = Vec::new();
                for mount in mounts.into_iter().filter(|mount| mount.is_user_volume()) {
                    let kind = if mount.is_network() {
                        PlaceKind::Share
                    } else {
                        if is_card(&source, &mount) {
                            PlaceKind::Card
                        } else {
                            PlaceKind::Disk
                        }
                    };
                    found.push(Place {
                        kind,
                        name: folder_name(&mount.path),
                        path: mount.path,
                    });
                }
                found.sort_by_key(|place| place.kind != PlaceKind::Card);
                let _ = sender.send(Message::Places {
                    opened,
                    volumes: found,
                });
                notify();
            });
        if let Err(error) = spawned {
            eprintln!("library: could not look for volumes to import from: {error}");
        }
    }

    /// Looks at the mount table (no volume is asked), every few seconds:
    /// with the sheet open, for cards again if a volume was mounted or
    /// unmounted; otherwise, whether a card was mounted, to offer it.
    pub fn poll_import_volumes(&mut self) {
        let mounts = user_mounts(self.mounts.as_ref());
        if let Some(sheet) = self.importing.sheet.as_mut() {
            if mounts != sheet.mounts {
                sheet.mounts = mounts.clone();
                let opened = sheet.opened;
                self.find_volumes(opened);
            }
            self.importing.mounts = mounts;
            return;
        }
        if mounts == self.importing.mounts {
            return;
        }
        let added: Vec<PathBuf> = mounts
            .iter()
            .filter(|mount| !self.importing.mounts.contains(mount))
            .cloned()
            .collect();
        let offer_gone = self
            .importing
            .offer
            .as_ref()
            .is_some_and(|offer| !mounts.contains(&offer.path));
        self.importing.mounts = mounts;
        if offer_gone {
            self.importing.offer = None;
            self.update_ui();
        }
        if !added.is_empty() {
            self.find_cards(added);
        }
    }

    /// Asks the volumes mounted at `added` whether they are cards, on a
    /// thread (each with a deadline).
    fn find_cards(&self, added: Vec<PathBuf>) {
        let sender = self.importing.sender.clone();
        let notify = Arc::clone(&self.notify);
        let source = Arc::clone(&self.mounts);
        let spawned = thread::Builder::new()
            .name("import-cards".to_owned())
            .spawn(move || {
                let mounts = source.mounts().unwrap_or_default();
                let cards: Vec<Place> = mounts
                    .into_iter()
                    .filter(|mount| added.contains(&mount.path) && is_card(&source, mount))
                    .map(|mount| Place {
                        kind: PlaceKind::Card,
                        name: folder_name(&mount.path),
                        path: mount.path,
                    })
                    .collect();
                if !cards.is_empty() {
                    let _ = sender.send(Message::Mounted { cards });
                    notify();
                }
            });
        if let Err(error) = spawned {
            eprintln!("library: could not look for cards: {error}");
        }
    }

    /// Opens the sheet on the card the import bar offers.
    pub fn import_offered_card(&mut self) -> Result<(), String> {
        let offer = self.importing.offer.take().ok_or("no card is offered")?;
        self.open_import(Some(&offer.path))
    }

    /// Lets the import bar's card offer go.
    pub fn dismiss_card_offer(&mut self) {
        self.importing.offer = None;
        self.update_ui();
    }

    /// Closes the sheet. An import already started goes on.
    pub fn close_import(&mut self) {
        if let Some(sheet) = self.importing.sheet.take() {
            sheet.closed();
        }
        self.importing.tiles.set_vec(Vec::new());
        self.update_ui();
    }

    /// FROM's place `index` (volumes, then recent sources).
    pub fn choose_import_place(&mut self, index: usize) -> Result<(), String> {
        let path = self
            .importing
            .sheet
            .as_ref()
            .ok_or("the import sheet is not open")?
            .places
            .get(index)
            .ok_or("no such source")?
            .path
            .clone();
        self.choose_import_source(&path)
    }

    /// Lists `source`'s photos in the sheet.
    pub fn choose_import_source(&mut self, source: &Path) -> Result<(), String> {
        let sheet = self
            .importing
            .sheet
            .as_mut()
            .ok_or("the import sheet is not open")?;
        sheet.source = Some(source.to_path_buf());
        sheet.mode_chosen = false;
        sheet.problem = None;
        // FROM shows the source: a folder that is none of its places gets
        // a row of its own above RECENT.
        if !sheet.places.iter().any(|place| place.path == source) {
            sheet.places.retain(|place| place.kind != PlaceKind::Folder);
            let at = sheet
                .places
                .iter()
                .position(|place| place.kind == PlaceKind::Recent)
                .unwrap_or(sheet.places.len());
            sheet.places.insert(
                at,
                Place {
                    kind: PlaceKind::Folder,
                    name: folder_name(source),
                    path: source.to_path_buf(),
                },
            );
        }
        self.apply_default_mode();
        self.list_import_source();
        self.update_ui();
        Ok(())
    }

    /// The mode last used for this kind of source (Copy for a card, Add
    /// otherwise), unless the user chose one for it.
    fn apply_default_mode(&mut self) {
        let settings = &self.importing.settings;
        if let Some(sheet) = self.importing.sheet.as_mut()
            && !sheet.mode_chosen
            && sheet.source.is_some()
        {
            sheet.mode = settings.mode_for(sheet.source_kind());
        }
    }

    /// The sheet's source, for the folder picker to start in.
    pub fn import_source(&self) -> Option<PathBuf> {
        self.importing
            .sheet
            .as_ref()
            .and_then(|sheet| sheet.resolved.clone().or_else(|| sheet.source.clone()))
    }

    /// Include Subfolders.
    pub fn set_import_subfolders(&mut self, on: bool) -> Result<(), String> {
        let sheet = self
            .importing
            .sheet
            .as_mut()
            .ok_or("the import sheet is not open")?;
        if sheet.subfolders != on {
            sheet.subfolders = on;
            if sheet.source.is_some() {
                self.list_import_source();
            }
        }
        self.update_ui();
        Ok(())
    }

    /// Add or Copy; remembered for this kind of source.
    pub fn set_import_mode(&mut self, mode: &str) -> Result<(), String> {
        let sheet = self
            .importing
            .sheet
            .as_mut()
            .ok_or("the import sheet is not open")?;
        sheet.mode = match mode {
            "add" => ImportMode::Add,
            "copy" => ImportMode::Copy,
            other => return Err(format!("no import mode `{other}`")),
        };
        sheet.mode_chosen = true;
        if sheet.source.is_some() {
            let kind = sheet.source_kind();
            self.importing.settings.remember_mode(kind, sheet.mode);
            self.save_import_settings();
        }
        self.update_ui();
        Ok(())
    }

    /// Checks or unchecks candidate `index` (in listing order), or with
    /// `None` every one. Add leaves photos already in the catalog
    /// unchecked; Check All leaves Copy's suspected duplicates unchecked,
    /// though each can be checked.
    pub fn check_import(&mut self, index: Option<usize>, checked: bool) -> Result<(), String> {
        let sheet = self
            .importing
            .sheet
            .as_mut()
            .ok_or("the import sheet is not open")?;
        let mode = sheet.mode;
        match index {
            Some(index) => {
                let entry = sheet
                    .entries
                    .get_mut(index)
                    .ok_or_else(|| format!("no candidate {index}"))?;
                if !entry.enabled(mode) {
                    return Err(format!("{} is already in the archive", entry.name()));
                }
                entry.choice = Some(checked);
            }
            None => {
                for entry in &mut sheet.entries {
                    let held_back = match mode {
                        ImportMode::Add => entry.catalogued,
                        ImportMode::Copy => entry.suspect(),
                    };
                    entry.choice = match (checked, held_back) {
                        (true, true) => None,
                        _ => Some(checked),
                    };
                }
            }
        }
        self.update_ui();
        Ok(())
    }

    /// Restarts the listing of the sheet's source.
    fn list_import_source(&mut self) {
        let catalog_path = self.catalog_path.clone();
        self.importing.generation += 1;
        let generation = self.importing.generation;
        let Some(sheet) = self.importing.sheet.as_mut() else {
            return;
        };
        let Some(source) = sheet.source.clone() else {
            return;
        };
        sheet.closed();
        sheet.generation = generation;
        sheet.cancel = Arc::new(AtomicBool::new(false));
        sheet.jobs = Arc::new(Jobs::default());
        sheet.entries.clear();
        sheet.skipped = Skipped::default();
        sheet.resolved = None;
        sheet.unlisted.clear();
        sheet.listing = true;
        sheet.error = None;
        sheet.layout = Layout {
            width: sheet.layout.width,
            ..Layout::default()
        };
        sheet.layout_dirty = true;
        sheet.viewport.2 = 0.0;
        sheet.started = Instant::now();
        sheet.listed = None;
        if let Some(app) = self.app.upgrade() {
            app.global::<ImportState>().set_viewport_y(0.0);
        }
        let subfolders = sheet.subfolders;
        let (cancel, jobs) = (Arc::clone(&sheet.cancel), Arc::clone(&sheet.jobs));
        for worker in 0..PREVIEW_WORKERS {
            let (cancel, jobs) = (Arc::clone(&cancel), Arc::clone(&jobs));
            let sender = self.importing.sender.clone();
            let notify = Arc::clone(&self.notify);
            let spawned = thread::Builder::new()
                .name(format!("import-preview-{worker}"))
                .spawn(move || {
                    let decoder = RawDecoder;
                    while let Some((index, path, wants_fingerprint)) = jobs.take(&cancel) {
                        let preview = candidate_preview(&decoder, &path);
                        let (capture, camera, thumbnail) = match preview {
                            Some(preview) => (
                                preview.capture_time,
                                preview.camera,
                                preview.thumbnail.map(|image| {
                                    SharedPixelBuffer::clone_from_slice(
                                        image.as_raw(),
                                        image.width(),
                                        image.height(),
                                    )
                                }),
                            ),
                            None => (None, None, None),
                        };
                        let fingerprint =
                            wants_fingerprint.then(|| fingerprint(&path).ok()).flatten();
                        if sender
                            .send(Message::Preview {
                                generation,
                                index,
                                capture,
                                camera,
                                fingerprint,
                                thumbnail,
                            })
                            .is_err()
                        {
                            return;
                        }
                        notify();
                    }
                });
            if let Err(error) = spawned {
                eprintln!("library: could not start reading previews: {error}");
            }
        }
        let sender = self.importing.sender.clone();
        let notify = Arc::clone(&self.notify);
        let table = self.mounts.mounts().unwrap_or_default();
        let spawned = thread::Builder::new()
            .name("import-list".to_owned())
            .spawn(move || {
                list_on_thread(
                    generation,
                    resolve_source(&table, &source),
                    subfolders,
                    catalog_path.as_deref(),
                    &cancel,
                    &jobs,
                    &|message| {
                        let _ = sender.send(message);
                        notify();
                    },
                );
            });
        if let Err(error) = spawned
            && let Some(sheet) = self.importing.sheet.as_mut()
        {
            sheet.listing = false;
            sheet.error = Some(format!("could not start listing: {error}"));
        }
    }

    /// Applies what the listing, the preview workers and the volume
    /// thread sent. Returns whether anything changed.
    pub(super) fn drain_import(&mut self) -> bool {
        let mut changed = false;
        let mut relist = false;
        let mut default_mode = false;
        while let Ok(message) = self.importing.receiver.try_recv() {
            let message = match message {
                Message::Copy { import, message } => {
                    if let Some(copy) = self
                        .importing
                        .run
                        .as_mut()
                        .filter(|run| run.import == import)
                        .and_then(|run| run.copy.as_mut())
                    {
                        copy.apply(message);
                        changed = true;
                    }
                    continue;
                }
                Message::Ejected { name, result } => {
                    if let Some(copy) = self
                        .importing
                        .last_outcome
                        .as_mut()
                        .and_then(|outcome| outcome.copy.as_mut())
                    {
                        copy.eject = Some(match result {
                            Ok(()) => {
                                eprintln!("library: ejected {name} after the import");
                                Eject::Ejected { name }
                            }
                            Err(reason) => {
                                eprintln!("library: could not eject {name}: {reason}");
                                Eject::Kept { name, reason }
                            }
                        });
                    }
                    self.importing.status = true;
                    changed = true;
                    continue;
                }
                Message::Mounted { cards } => {
                    if self.importing.sheet.is_none()
                        && let Some(card) = cards.into_iter().next()
                    {
                        eprintln!("library: {} connected; offered for import", card.name);
                        self.importing.offer = Some(card);
                        changed = true;
                    }
                    continue;
                }
                message => message,
            };
            let Some(sheet) = self.importing.sheet.as_mut() else {
                continue;
            };
            match message {
                Message::Listed {
                    generation,
                    found,
                    skipped,
                } if generation == sheet.generation => {
                    sheet.skipped = skipped;
                    for Listed {
                        candidate,
                        catalogued,
                        left_out_before,
                        twins,
                    } in found
                    {
                        sheet.entries.push(Entry {
                            modified: modified_time(candidate.identity.modified_ns),
                            size: candidate.identity.byte_size,
                            path: candidate.path,
                            captured: None,
                            capture_text: None,
                            camera: None,
                            choice: None,
                            catalogued,
                            left_out_before,
                            twins,
                            fingerprint: None,
                            duplicate: None,
                            read: false,
                            thumbnail: None,
                            dropped: false,
                        });
                    }
                    sheet.layout_dirty = true;
                    changed = true;
                }
                Message::ListDone {
                    generation,
                    resolved,
                    unlisted,
                    result,
                } if generation == sheet.generation => {
                    sheet.listing = false;
                    sheet.resolved = resolved;
                    sheet.unlisted = unlisted;
                    sheet.listed = Some(sheet.started.elapsed());
                    match result {
                        Ok(skipped) => sheet.skipped = skipped,
                        Err(error) => sheet.error = Some(error),
                    }
                    eprintln!(
                        "library: import listed {} photos in {} ms",
                        sheet.entries.len(),
                        sheet.started.elapsed().as_millis()
                    );
                    changed = true;
                }
                Message::Preview {
                    generation,
                    index,
                    capture,
                    camera,
                    fingerprint,
                    thumbnail,
                } if generation == sheet.generation => {
                    let Some(entry) = sheet.entries.get_mut(index) else {
                        continue;
                    };
                    let captured = capture.as_deref().and_then(CaptureTime::parse);
                    if entry.time() != captured.or(entry.modified) {
                        sheet.layout_dirty = true;
                    }
                    entry.captured = captured;
                    if fingerprint.is_some() {
                        entry.fingerprint = fingerprint;
                    }
                    if !entry.twins.is_empty() && entry.duplicate.is_none() {
                        entry.duplicate = Some(suspected_duplicate(
                            &entry.twins,
                            capture.as_deref(),
                            entry.fingerprint.as_deref(),
                        ));
                    }
                    entry.capture_text = capture;
                    entry.camera = camera;
                    entry.read = true;
                    entry.dropped = false;
                    entry.thumbnail = thumbnail.map(Image::from_rgb8);
                    changed = true;
                }
                Message::Places { opened, volumes } if opened == sheet.opened => {
                    let recent: Vec<Place> = sheet
                        .places
                        .iter()
                        .filter(|place| matches!(place.kind, PlaceKind::Folder | PlaceKind::Recent))
                        .filter(|place| volumes.iter().all(|volume| volume.path != place.path))
                        .cloned()
                        .collect();
                    // A card is the source until the user chooses one.
                    let card = volumes
                        .iter()
                        .find(|place| place.kind == PlaceKind::Card)
                        .map(|place| place.path.clone());
                    sheet.places = volumes.into_iter().chain(recent).collect();
                    changed = true;
                    if sheet.source.is_none()
                        && let Some(card) = card
                    {
                        sheet.source = Some(card);
                        relist = true;
                    }
                    // The source's kind may only be known now.
                    default_mode = true;
                }
                _ => {}
            }
        }
        if default_mode {
            self.apply_default_mode();
        }
        if relist {
            self.list_import_source();
        }
        if changed {
            self.drop_far_thumbnails();
        }
        changed
            || self
                .importing
                .sheet
                .as_ref()
                .is_some_and(|sheet| sheet.listing)
    }

    /// Lets the thumbnails furthest from the view go once there are many.
    fn drop_far_thumbnails(&mut self) {
        let Some(sheet) = self.importing.sheet.as_mut() else {
            return;
        };
        let kept = sheet
            .entries
            .iter()
            .filter(|entry| entry.thumbnail.is_some())
            .count();
        if kept <= THUMBNAILS_KEPT {
            return;
        }
        let middle = sheet.viewport.2 + sheet.viewport.1 / 2.0;
        let mut far: Vec<(f32, usize)> = sheet
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.thumbnail.is_some())
            .map(|(index, _)| {
                let y = sheet
                    .layout
                    .cells
                    .get(index)
                    .map_or(f32::MAX, |cell| cell.1);
                ((y - middle).abs(), index)
            })
            .collect();
        far.sort_by(|a, b| b.0.total_cmp(&a.0));
        let released: Vec<usize> = far
            .into_iter()
            .take(kept - THUMBNAILS_KEPT * 3 / 4)
            .map(|(_, index)| index)
            .collect();
        for &index in &released {
            let entry = &mut sheet.entries[index];
            entry.thumbnail = None;
            entry.dropped = true;
        }
        sheet.jobs.release(&released);
    }

    /// The import grid's visible size or scroll position changed.
    pub fn import_viewport_changed(&mut self, width: f32, height: f32, scroll: f32) {
        let Some(sheet) = self.importing.sheet.as_mut() else {
            return;
        };
        if (sheet.viewport.0 - width).abs() > 0.5 {
            sheet.layout_dirty = true;
        }
        sheet.viewport = (width, height, scroll.max(0.0));
        if let Some(app) = self.app.upgrade() {
            self.publish_import_tiles(&app);
        }
    }

    /// Starts importing the checked photos and shows Previous Import.
    pub fn start_import(&mut self) -> Result<(), String> {
        if self.importing.run.is_some() {
            return Err("an import is already running".to_owned());
        }
        let sheet = self
            .importing
            .sheet
            .as_ref()
            .ok_or("the import sheet is not open")?;
        if sheet.listing {
            return Err("the source is still being listed".to_owned());
        }
        let source = sheet.resolved.clone().ok_or("choose a source first")?;
        let paths: Vec<PathBuf> = sheet.checked().map(|entry| entry.path.clone()).collect();
        if paths.is_empty() {
            return Err("no photos are checked".to_owned());
        }
        if sheet.mode == ImportMode::Copy {
            return self.start_copy(source);
        }
        let choice = ImportChoice {
            folder: source.clone(),
            subfolders: sheet.subfolders,
            checked: paths.clone(),
            unchecked: sheet
                .entries
                .iter()
                .filter(|entry| !entry.catalogued && !entry.is_checked(ImportMode::Add))
                .map(|entry| entry.path.clone())
                .collect(),
            unlisted: sheet.unlisted.clone(),
        };
        let index = self.index.as_ref().ok_or("The archive can't be opened")?;
        let catalog = self
            .catalog
            .as_mut()
            .map_err(|error| format!("The archive can't be opened: {error}"))?;
        let import = catalog
            .begin_import(PhotoImportMode::Add, &source, None)
            .map_err(|error| format!("could not start the import: {error}"))?;
        let (feed, receiver) = mpsc::channel();
        for batch in paths.chunks(FEED_BATCH) {
            let _ = feed.send(batch.to_vec());
        }
        drop(feed);
        let handle = index.import_with_metadata(
            import,
            &source,
            receiver,
            Some(choice),
            self.importing.settings.adopt_file_culling,
        );
        eprintln!(
            "library: importing {} photos from {} (add)",
            paths.len(),
            source.display()
        );
        self.importing.run = Some(Run {
            import,
            handle,
            source,
            total: paths.len(),
            progress: ScanProgress::default(),
            started: Instant::now(),
            stopped: false,
            copy: None,
        });
        self.importing_started(import)
    }

    /// Copy: checks the destination and its free space, then copies the
    /// checked photos on a thread, feeding each verified copy to the
    /// index service's import of the destination.
    fn start_copy(&mut self, source: PathBuf) -> Result<(), String> {
        let problem = |this: &mut Self, problem: String| {
            if let Some(sheet) = this.importing.sheet.as_mut() {
                sheet.problem = Some(problem.clone());
            }
            this.update_ui();
            Err(problem)
        };
        let naming = match self.importing.settings.naming() {
            Ok(naming) => naming,
            Err(error) => return problem(self, error),
        };
        let destination = self.importing.settings.destination.clone();
        if destination.starts_with(&source) {
            return problem(
                self,
                format!(
                    "{} is inside the source; choose another destination.",
                    tilde(&destination)
                ),
            );
        }
        let sheet = self
            .importing
            .sheet
            .as_ref()
            .ok_or("the import sheet is not open")?;
        let jobs: Vec<CopyJob> = sheet
            .checked()
            .map(|entry| CopyJob {
                source: entry.path.clone(),
                facts: entry.facts(),
            })
            .collect();
        let total_bytes: u64 = sheet.checked().map(|entry| entry.size).sum();
        let eject = sheet
            .eject
            .then(|| sheet.card())
            .flatten()
            .map(|card| Eject::Wanted {
                mount: card.path.clone(),
                name: card.name.clone(),
            });
        // Made and measured on a thread: a share that stopped answering
        // must not hang the app.
        let probe = destination.clone();
        let table = self.mounts.mounts().unwrap_or_default();
        let space = touch_path(&table, &destination, SPACE_CHECK, move || {
            std::fs::create_dir_all(&probe)
                .map(|()| free_space_for(&probe))
                .map_err(|error| error.to_string())
        });
        let space = match space {
            Some(Ok(space)) => space,
            Some(Err(error)) => {
                return problem(
                    self,
                    format!("Could not make {}: {error}", tilde(&destination)),
                );
            }
            None => {
                return problem(
                    self,
                    format!("{} did not answer in time; try again.", tilde(&destination)),
                );
            }
        };
        match space {
            Some(free) if free < total_bytes => {
                return problem(
                    self,
                    format!(
                        "{} has {} free; the photos need {}.",
                        tilde(&destination),
                        format_bytes(free),
                        format_bytes(total_bytes)
                    ),
                );
            }
            Some(_) => {}
            None => eprintln!(
                "library: could not tell how much space {} has; copying anyway",
                destination.display()
            ),
        }
        let index = self.index.as_ref().ok_or("The archive can't be opened")?;
        let catalog = self
            .catalog
            .as_mut()
            .map_err(|error| format!("The archive can't be opened: {error}"))?;
        let import = catalog
            .begin_import(PhotoImportMode::Copy, &source, Some(&destination))
            .map_err(|error| format!("could not start the import: {error}"))?;
        let (feed, receiver) = mpsc::channel();
        let handle = index.import_with_metadata(
            import,
            &destination,
            receiver,
            None,
            self.importing.settings.adopt_file_culling,
        );
        let cancel = Arc::new(AtomicBool::new(false));
        let bytes = Arc::new(AtomicU64::new(0));
        let total = jobs.len();
        let sender = self.importing.sender.clone();
        let notify = Arc::clone(&self.notify);
        let spawned = copy::spawn_copy(
            CopyPlan {
                jobs,
                root: source.clone(),
                destination: destination.clone(),
                naming,
                cancel: Arc::clone(&cancel),
                bytes: Arc::clone(&bytes),
            },
            feed,
            move |message| {
                let _ = sender.send(Message::Copy { import, message });
                notify();
            },
        );
        if let Err(error) = spawned {
            // The feed went with the closure: the import ends empty.
            return Err(format!("could not start copying: {error}"));
        }
        eprintln!(
            "library: importing {total} photos from {} by copying to {} (copy)",
            source.display(),
            destination.display()
        );
        self.importing.run = Some(Run {
            import,
            handle,
            source,
            total,
            progress: ScanProgress::default(),
            started: Instant::now(),
            stopped: false,
            copy: Some(CopyRun {
                destination,
                cancel,
                bytes,
                total_bytes,
                processed: 0,
                copied: 0,
                existing: 0,
                failed: Vec::new(),
                sidecars: 0,
                sidecar_errors: Vec::new(),
                unsynced: Vec::new(),
                finished: false,
                cancelled: false,
                eject,
            }),
        });
        self.importing_started(import)
    }

    /// Shows Previous Import once an import started, and closes the sheet.
    fn importing_started(&mut self, import: PhotoImportId) -> Result<(), String> {
        self.importing.status = true;
        self.load_last_import();
        if let Some(sheet) = self.importing.sheet.take() {
            sheet.closed();
        }
        self.importing.tiles.set_vec(Vec::new());
        self.show_source(Source::Import(import))
    }

    /// Stops the running import after the files fed so far. Copy stops
    /// copying at the next chunk; what is verified is still catalogued.
    pub fn stop_import(&mut self) -> Result<(), String> {
        let run = self.importing.run.as_mut().ok_or("no import is running")?;
        match &run.copy {
            Some(copy) => copy.cancel.store(true, Ordering::Release),
            None => run.handle.stop(),
        }
        run.stopped = true;
        self.update_ui();
        Ok(())
    }

    /// Hides the import bar.
    pub fn dismiss_import(&mut self) {
        if self.importing.run.is_none() {
            self.importing.status = false;
            self.update_ui();
        }
    }

    /// Applies an import's event; returns whether the rows may have
    /// changed.
    pub(super) fn apply_import_event(&mut self, import: PhotoImportId, change: SyncChange) -> bool {
        let shown = self.source == Some(Source::Import(import));
        match change {
            SyncChange::Started => false,
            SyncChange::Updated { photos, progress } => {
                if let Some(run) = self
                    .importing
                    .run
                    .as_mut()
                    .filter(|run| run.import == import)
                {
                    run.progress = progress;
                }
                self.load_last_import();
                if shown {
                    self.upsert(photos);
                }
                self.folders_stale(false);
                shown
            }
            SyncChange::Finished {
                outcome,
                progress,
                message,
                ..
            } => {
                if let Ok(catalog) = self.catalog.as_mut()
                    && let Err(error) = catalog.finish_import(import)
                {
                    eprintln!("library: could not record the import's end: {error}");
                }
                self.load_last_import();
                // Every verified copy's message, before the outcome.
                if self
                    .importing
                    .run
                    .as_ref()
                    .is_some_and(|run| run.import == import && run.copy.is_some())
                {
                    self.drain_import();
                }
                if let Some(run) = self.importing.run.take_if(|run| run.import == import) {
                    let added = self
                        .importing
                        .last
                        .as_ref()
                        .filter(|last| last.id == import)
                        .map_or(progress.discovered, |last| last.photos);
                    eprintln!(
                        "library: import {outcome:?} after {:.2} s: {added} of {} photos added, {} unreadable",
                        run.started.elapsed().as_secs_f64(),
                        run.total,
                        progress.failed
                    );
                    let mut copy = run.copy;
                    let mut eject = false;
                    if let Some(copy) = copy.as_mut() {
                        copy.finished = true;
                        if let Some(Eject::Wanted { name, .. }) = &copy.eject {
                            match copy.unverified(run.total) {
                                None => eject = true,
                                Some(reason) => {
                                    copy.eject = Some(Eject::Kept {
                                        name: name.clone(),
                                        reason: reason.to_owned(),
                                    });
                                }
                            }
                        }
                        eprintln!(
                            "library: copy {}: {} copied, {} already there, {} failed, {} sidecars",
                            if copy.cancelled { "cancelled" } else { "done" },
                            copy.copied,
                            copy.existing,
                            copy.failed.len(),
                            copy.sidecars
                        );
                    }
                    self.importing.last_outcome = Some(Outcome {
                        import,
                        source: run.source,
                        total: run.total,
                        added,
                        failed: progress.failed,
                        stopped: run.stopped || outcome != ScanOutcome::Completed,
                        elapsed: run.started.elapsed(),
                        message,
                        copy,
                    });
                    if eject {
                        self.eject_after_import();
                    }
                }
                self.recount_photos();
                self.load_keywords(false);
                self.folders_stale(true);
                self.previews_changed();
                if shown {
                    self.reload_source();
                }
                true
            }
        }
    }

    /// The import bar's text and progress.
    fn import_status(&self) -> (String, f32) {
        if let Some(run) = &self.importing.run
            && let Some(copy) = &run.copy
        {
            let label = if run.stopped {
                "Cancelling the import…".to_owned()
            } else {
                format!(
                    "Importing {} of {} from {}…",
                    group_digits((copy.processed + 1).min(run.total)),
                    count_label(run.total, "photo"),
                    folder_name(&run.source)
                )
            };
            let written = copy.bytes.load(Ordering::Relaxed);
            return (label, written as f32 / copy.total_bytes.max(1) as f32);
        }
        if let Some(run) = &self.importing.run {
            let done = usize::try_from(run.progress.indexed).unwrap_or(usize::MAX);
            let label = if run.stopped {
                "Stopping the import…".to_owned()
            } else {
                format!(
                    "Importing {} of {} from {}…",
                    group_digits(done.min(run.total)),
                    count_label(run.total, "photo"),
                    folder_name(&run.source)
                )
            };
            return (label, done as f32 / run.total.max(1) as f32);
        }
        let Some(outcome) = &self.importing.last_outcome else {
            return (String::new(), 0.0);
        };
        if let Some(copy) = &outcome.copy {
            let mut label = copy.label(&outcome.source, outcome.total);
            if let Some(message) = &outcome.message {
                label.push_str(&format!(" ({message})"));
            }
            return (label, 1.0);
        }
        let added = usize::try_from(outcome.added).unwrap_or(usize::MAX);
        let mut label = if outcome.stopped {
            format!(
                "Import stopped: added {} of {}",
                group_digits(added),
                count_label(outcome.total, "photo")
            )
        } else {
            format!(
                "Added {} from {}",
                count_label(added, "photo"),
                folder_name(&outcome.source)
            )
        };
        if outcome.failed > 0 {
            label.push_str(&format!(
                ", {} could not be read",
                group_digits(usize::try_from(outcome.failed).unwrap_or(usize::MAX))
            ));
        }
        if let Some(message) = &outcome.message {
            label.push_str(&format!(" ({message})"));
        }
        (label, 1.0)
    }

    /// Lays the candidates out by capture day if they changed.
    fn layout_import(sheet: &mut Sheet) {
        if !sheet.layout_dirty {
            return;
        }
        sheet.layout_dirty = false;
        let width = sheet.viewport.0;
        let columns = ((width / CELL_WIDTH).floor() as usize).max(1);
        let mut order: Vec<usize> = (0..sheet.entries.len()).collect();
        order.sort_by(|&a, &b| {
            let (a, b) = (&sheet.entries[a], &sheet.entries[b]);
            // Unknown dates last.
            (a.time().is_none(), a.time(), &a.path).cmp(&(b.time().is_none(), b.time(), &b.path))
        });
        let mut cells = vec![(0.0, 0.0); sheet.entries.len()];
        let mut headings = Vec::new();
        let mut y = 0.0;
        let mut column = 0;
        let mut day: Option<Option<(u16, u8, u8)>> = None;
        for (position, &index) in order.iter().enumerate() {
            let entry = &sheet.entries[index];
            let this = entry.time().map(|time| (time.year, time.month, time.day));
            if day != Some(this) {
                if column > 0 {
                    y += CELL_HEIGHT;
                    column = 0;
                }
                let count = order[position..]
                    .iter()
                    .take_while(|&&other| {
                        sheet.entries[other]
                            .time()
                            .map(|time| (time.year, time.month, time.day))
                            == this
                    })
                    .count();
                headings.push((
                    y,
                    format!("{}  ·  {}", day_label(this), count_label(count, "photo")),
                ));
                y += HEADING_HEIGHT;
                day = Some(this);
            }
            cells[index] = (column as f32 * CELL_WIDTH, y);
            column += 1;
            if column == columns {
                column = 0;
                y += CELL_HEIGHT;
            }
        }
        if column > 0 {
            y += CELL_HEIGHT;
        }
        sheet.layout = Layout {
            width,
            cells,
            order,
            headings,
            height: y,
        };
    }

    /// Sends the cells near the view (and asks for their previews first).
    fn publish_import_tiles(&mut self, app: &crate::AppWindow) {
        let Some(sheet) = self.importing.sheet.as_mut() else {
            return;
        };
        Self::layout_import(sheet);
        let state = app.global::<ImportState>();
        let (_, height, scroll) = sheet.viewport;
        let (top, bottom) = (
            scroll - OVERSCAN,
            scroll + height.max(CELL_HEIGHT) + OVERSCAN,
        );
        let mut tiles = Vec::new();
        let mut wanted = Vec::new();
        let mode = sheet.mode;
        for &index in &sheet.layout.order {
            let (x, y) = sheet.layout.cells[index];
            if y + CELL_HEIGHT < top {
                continue;
            }
            if y > bottom {
                break;
            }
            let entry = &sheet.entries[index];
            if !entry.read || entry.dropped {
                wanted.push(index);
            }
            tiles.push(ImportTile {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                x,
                y,
                name: entry.name().into(),
                date: entry.captured.map(time_label).unwrap_or_default().into(),
                checked: entry.is_checked(mode),
                enabled: entry.enabled(mode),
                note: entry.note(mode).into(),
                has_image: entry.thumbnail.is_some(),
                image: entry.thumbnail.clone().unwrap_or_default(),
            });
        }
        if !wanted.is_empty() {
            sheet.jobs.prioritize(wanted);
        }
        let headings: Vec<ImportHeading> = sheet
            .layout
            .headings
            .iter()
            .filter(|(y, _)| *y + HEADING_HEIGHT >= top && *y <= bottom)
            .map(|(y, label)| ImportHeading {
                y: *y,
                label: label.clone().into(),
            })
            .collect();
        state.set_headings(ModelRc::new(VecModel::from(headings)));
        state.set_content_height(sheet.layout.height);
        let model = &self.importing.tiles;
        if model.row_count() == tiles.len() {
            for (row, tile) in tiles.into_iter().enumerate() {
                if model.row_data(row).as_ref() != Some(&tile) {
                    model.set_row_data(row, tile);
                }
            }
        } else {
            model.set_vec(tiles);
        }
    }

    /// Pushes the sheet and the import bar to the UI.
    pub(super) fn publish_import(&mut self, app: &crate::AppWindow) {
        let state = app.global::<ImportState>();
        let (label, progress) = self.import_status();
        state.set_status_visible(self.importing.status && !label.is_empty());
        state.set_running(self.importing.run.is_some());
        state.set_status_label(label.into());
        state.set_status_progress(progress);
        let offer = self
            .importing
            .offer
            .as_ref()
            .filter(|_| self.importing.run.is_none());
        state.set_offer_visible(offer.is_some());
        state.set_offer(
            offer
                .map(|card| format!("{} connected", card.name))
                .unwrap_or_default()
                .into(),
        );
        let Some(sheet) = &self.importing.sheet else {
            state.set_open(false);
            return;
        };
        state.set_open(true);
        let current = sheet.source.as_deref();
        let mut first_recent = true;
        let sources: Vec<ImportSource> = sheet
            .places
            .iter()
            .map(|place| {
                let recent = place.kind == PlaceKind::Recent;
                let source = ImportSource {
                    kind: place.kind.as_str().into(),
                    name: place.name.clone().into(),
                    detail: match place.kind {
                        PlaceKind::Card => "Memory card".to_owned(),
                        _ => place.path.display().to_string(),
                    }
                    .into(),
                    current: current == Some(place.path.as_path()),
                    first_recent: recent && first_recent,
                };
                first_recent &= !recent;
                source
            })
            .collect();
        state.set_sources(ModelRc::new(VecModel::from(sources)));
        state.set_subfolders(sheet.subfolders);
        state.set_mode(sheet.mode.as_str().into());
        state.set_copy_available(true);
        state.set_mode_note(
            match sheet.mode {
                ImportMode::Add => {
                    "Add brings the photos into the archive where they are. Nothing is copied, moved or changed."
                }
                ImportMode::Copy => {
                    "Copy verifies each copy before adding it to the archive. The originals are not changed."
                }
            }
            .into(),
        );
        let settings = &self.importing.settings;
        state.set_destination(tilde(&settings.destination).into());
        state.set_organise(settings.organise.index());
        state.set_organise_text(settings.organise_text().into());
        state.set_rename(i32::from(settings.rename));
        state.set_rename_text(settings.rename_template.clone().into());
        state.set_example(self.import_example().unwrap_or_default().into());
        state.set_copy_problem(
            sheet
                .problem
                .clone()
                .or_else(|| settings.naming().err())
                .unwrap_or_default()
                .into(),
        );
        state.set_card(
            sheet
                .card()
                .map(|card| card.name.clone())
                .unwrap_or_default()
                .into(),
        );
        state.set_eject(sheet.eject);
        state.set_adopt_file_culling(self.importing.settings.adopt_file_culling);
        state.set_progress(
            if sheet.listing {
                format!(
                    "Looking for photos… {} found",
                    group_digits(sheet.entries.len())
                )
            } else {
                String::new()
            }
            .into(),
        );
        state.set_summary(import_summary(sheet).into());
        state.set_error(sheet.error.clone().unwrap_or_default().into());
        let checked = sheet.checked().count();
        let verb = match sheet.mode {
            ImportMode::Add => "Add",
            ImportMode::Copy => "Copy",
        };
        state.set_start_label(
            match checked {
                0 => format!("{verb} Photos"),
                1 => format!("{verb} 1 Photo"),
                count => format!("{verb} {} Photos", group_digits(count)),
            }
            .into(),
        );
        state.set_can_start(
            !sheet.listing
                && sheet.resolved.is_some()
                && checked > 0
                && self.importing.run.is_none()
                && (sheet.mode == ImportMode::Add || settings.naming().is_ok()),
        );
        self.publish_import_tiles(app);
    }

    /// Where the first checked photo would be copied to, `~`-abbreviated
    /// (Copy's Preview). From what the sheet knows: no file is read.
    fn import_example(&self) -> Option<String> {
        let sheet = self.importing.sheet.as_ref()?;
        if sheet.mode != ImportMode::Copy {
            return None;
        }
        let settings = &self.importing.settings;
        let naming = settings.naming().ok()?;
        let root = sheet.resolved.as_deref().or(sheet.source.as_deref())?;
        let entry = sheet
            .layout
            .order
            .iter()
            .map(|&index| &sheet.entries[index])
            .find(|entry| entry.is_checked(sheet.mode))
            .or_else(|| sheet.entries.first())?;
        let mut facts = entry.facts().unwrap_or_default();
        // The capture time, or the listing's modification time: never
        // the template's own look at the file.
        if let Some(time) = entry.time() {
            facts.capture_time = Some(format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
                time.year, time.month, time.day, time.hour, time.minute, time.second
            ));
        }
        Some(tilde(&settings.destination.join(naming.relative(
            root,
            &entry.path,
            &facts,
        ))))
    }

    /// `ui.inspect`'s `library.import`.
    pub fn inspect_import(&self) -> Value {
        let (status, progress) = self.import_status();
        let sheet = self.importing.sheet.as_ref().map(|sheet| {
            let checked: Vec<&Entry> = sheet.checked().collect();
            let candidates: Vec<Value> = sheet
                .layout
                .order
                .iter()
                .map(|&index| {
                    let entry = &sheet.entries[index];
                    json!({
                        "index": index,
                        "name": entry.name(),
                        "path": entry.path.display().to_string(),
                        "bytes": entry.size,
                        "checked": entry.is_checked(sheet.mode),
                        "catalogued": entry.catalogued,
                        "left_out_before": entry.left_out_before,
                        "twins": entry.twins.len(),
                        "duplicate": entry.duplicate,
                        "note": entry.note(sheet.mode),
                        "read": entry.read,
                        "thumbnail": entry.thumbnail.is_some(),
                        "time": entry.time().map(time_label),
                        "captured": entry.captured.is_some(),
                    })
                })
                .collect();
            json!({
                "open": true,
                "source": sheet.source.as_ref().map(|path| path.display().to_string()),
                "resolved": sheet.resolved.as_ref().map(|path| path.display().to_string()),
                "subfolders": sheet.subfolders,
                "mode": sheet.mode.as_str(),
                "copy_available": true,
                "mode_chosen": sheet.mode_chosen,
                "card": sheet.card().map(|card| card.name.clone()),
                "eject": sheet.eject,
                "adopt_file_culling": self.importing.settings.adopt_file_culling,
                "copy": {
                    "destination": self.importing.settings.destination.display().to_string(),
                    "organise": self.importing.settings.organise.as_str(),
                    "organise_text": self.importing.settings.organise_text(),
                    "rename": if self.importing.settings.rename { "template" } else { "original" },
                    "rename_text": self.importing.settings.rename_template,
                    "example": self.import_example(),
                    "problem": sheet.problem.clone().or_else(|| self.importing.settings.naming().err()),
                },
                "duplicates": sheet.entries.iter().filter(|entry| entry.duplicate == Some(true)).count(),
                "listing": sheet.listing,
                "listed_ms": sheet.listed.map(|took| took.as_millis() as u64),
                "error": sheet.error,
                "sources": sheet.places.iter().map(|place| json!({
                    "kind": place.kind.as_str(),
                    "name": place.name,
                    "path": place.path.display().to_string(),
                })).collect::<Vec<_>>(),
                "count": sheet.entries.len(),
                "checked": checked.len(),
                "checked_bytes": checked.iter().map(|entry| entry.size).sum::<u64>(),
                "catalogued": sheet.entries.iter().filter(|entry| entry.catalogued).count(),
                "left_out_before": sheet.entries.iter().filter(|entry| entry.left_out_before && !entry.catalogued).count(),
                "read": sheet.entries.iter().filter(|entry| entry.read).count(),
                "thumbnails": sheet.entries.iter().filter(|entry| entry.thumbnail.is_some()).count(),
                "skipped": {
                    "videos": sheet.skipped.videos,
                    "others": sheet.skipped.others,
                    "unreadable": sheet.skipped.unreadable,
                },
                "summary": import_summary(sheet),
                "days": sheet.layout.headings.iter().map(|(_, label)| label.clone()).collect::<Vec<_>>(),
                "tiles_shown": self.importing.tiles.row_count(),
                "candidates": candidates,
            })
        });
        let running = self.importing.run.as_ref().map(|run| {
            json!({
                "import": run.import.value(),
                "source": run.source.display().to_string(),
                "total": run.total,
                "indexed": run.progress.indexed,
                "failed": run.progress.failed,
                "stopped": run.stopped,
                "elapsed_ms": run.started.elapsed().as_millis() as u64,
                "copy": run.copy.as_ref().map(CopyRun::inspect),
            })
        });
        let outcome = self.importing.last_outcome.as_ref().map(|outcome| {
            json!({
                "import": outcome.import.value(),
                "source": outcome.source.display().to_string(),
                "total": outcome.total,
                "added": outcome.added,
                "failed": outcome.failed,
                "stopped": outcome.stopped,
                "ms": outcome.elapsed.as_millis() as u64,
                "message": outcome.message,
                "copy": outcome.copy.as_ref().map(CopyRun::inspect),
            })
        });
        let previous = self.importing.last.as_ref().map(|last| {
            json!({
                "id": last.id.value(),
                "mode": match last.mode {
                    PhotoImportMode::Add => "add",
                    PhotoImportMode::Copy => "copy",
                },
                "source": last.source.display().to_string(),
                "destination": last.destination.as_ref().map(|path| path.display().to_string()),
                "photos": last.photos,
                "finished": last.finished_unix_ms.is_some(),
            })
        });
        json!({
            "sheet": sheet.unwrap_or_else(|| json!({ "open": false })),
            "running": running,
            "status": {
                "visible": self.importing.status && !status.is_empty(),
                "label": status,
                "progress": progress,
            },
            "last": outcome,
            "previous_import": previous,
            "card_offer": self.importing.offer.as_ref().map(|card| json!({
                "name": card.name,
                "path": card.path.display().to_string(),
            })),
        })
    }
}

/// Whether `mount` is a memory card, as the system describes it
/// ([`MountSource::memory_card`]). Nothing on the volume is read, so no
/// disk, stuck or not, is touched by listing the volumes (#308); a disk
/// whose description does not come in time is offered as a disk.
fn is_card(source: &Arc<dyn MountSource>, mount: &Mount) -> bool {
    let (source, asked) = (Arc::clone(source), mount.clone());
    ask_system_until(&mount.key(), CARD_CHECK, None, move || {
        source.memory_card(&asked)
    })
    .unwrap_or(false)
}

/// The user volumes' mount points, from the mount table alone.
fn user_mounts(source: &dyn MountSource) -> Vec<PathBuf> {
    source
        .mounts()
        .unwrap_or_default()
        .into_iter()
        .filter(|mount| mount.is_user_volume())
        .map(|mount| mount.path)
        .collect()
}

/// Resolves the folder to list, touching its volume through the guard: a
/// volume that does not answer is reported, and not asked again while it
/// is stuck (#308).
fn resolve_source(mounts: &[Mount], source: &Path) -> Result<PathBuf, String> {
    let asked = source.to_path_buf();
    let found = touch_path(mounts, source, PROBE_DEADLINE, move || {
        std::fs::canonicalize(&asked).map(|resolved| {
            let folder = resolved.is_dir();
            (resolved, folder)
        })
    });
    match found {
        None => Err(format!("{} is not responding", source.display())),
        Some(Ok((resolved, true))) => Ok(resolved),
        Some(Ok(_)) => Err(format!("{} is not a folder", source.display())),
        Some(Err(error)) => Err(format!("Could not open {}: {error}", source.display())),
    }
}

/// The listing thread: given the resolved source, opens its own catalog
/// connection, then sends the candidates a folder at a time, each noted
/// if the catalog has it, and queues their previews.
fn list_on_thread(
    generation: u64,
    resolved: Result<PathBuf, String>,
    subfolders: bool,
    catalog_path: Option<&Path>,
    cancel: &AtomicBool,
    jobs: &Jobs,
    send: &dyn Fn(Message),
) {
    let resolved = match resolved {
        Ok(resolved) => resolved,
        Err(error) => {
            send(Message::ListDone {
                generation,
                resolved: None,
                unlisted: Vec::new(),
                result: Err(error),
            });
            return;
        }
    };
    let catalog = catalog_path.and_then(|path| {
        Library::open(path)
            .inspect_err(|error| eprintln!("library: import cannot check the archive: {error}"))
            .ok()
    });
    let result = list_candidates(&resolved, subfolders, cancel, |found, skipped| {
        let paths: Vec<PathBuf> = found
            .iter()
            .map(|candidate| candidate.path.clone())
            .collect();
        let catalogued: HashSet<PathBuf> = catalog
            .as_ref()
            .and_then(|catalog| catalog.catalogued_paths(&paths).ok())
            .unwrap_or_default();
        let excluded: HashSet<PathBuf> = catalog
            .as_ref()
            .and_then(|catalog| catalog.import_excluded(&paths).ok())
            .unwrap_or_default();
        let keys: Vec<(String, u64)> = found
            .iter()
            .map(|candidate| (folder_name(&candidate.path), candidate.identity.byte_size))
            .collect();
        let twins: HashMap<(String, u64), Vec<ImportTwin>> = catalog
            .as_ref()
            .and_then(|catalog| {
                catalog
                    .import_twins(&keys)
                    .inspect_err(|error| {
                        eprintln!("library: import cannot look for duplicates: {error}")
                    })
                    .ok()
            })
            .unwrap_or_default();
        let found: Vec<Listed> = found
            .into_iter()
            .zip(keys)
            .map(|(candidate, key)| {
                let known = catalogued.contains(&candidate.path);
                Listed {
                    catalogued: known,
                    left_out_before: excluded.contains(&candidate.path),
                    // A photo's own catalogue entry is not a twin.
                    twins: if known {
                        Vec::new()
                    } else {
                        twins.get(&key).cloned().unwrap_or_default()
                    },
                    candidate,
                }
            })
            .collect();
        let jobs_wanted: Vec<(PathBuf, bool)> = found
            .iter()
            .map(|listed| (listed.candidate.path.clone(), !listed.twins.is_empty()))
            .collect();
        // The entries first, so no preview arrives before its entry.
        send(Message::Listed {
            generation,
            found,
            skipped,
        });
        jobs.push(jobs_wanted);
    });
    let unlisted = if subfolders || cancel.load(Ordering::Acquire) {
        Vec::new()
    } else {
        subfolders_of(&resolved).unwrap_or_default()
    };
    send(Message::ListDone {
        generation,
        resolved: Some(resolved.clone()),
        unlisted,
        result: result.map_err(|error| format!("Could not read {}: {error}", resolved.display())),
    });
}

/// "214 photos, 5.2 GB, 12 already in the catalog, 3 videos and 2 other
/// files skipped".
fn import_summary(sheet: &Sheet) -> String {
    if sheet.source.is_none() {
        return "Choose a card or folder to import from.".to_owned();
    }
    let mut parts = Vec::new();
    if sheet.entries.is_empty() {
        if !sheet.listing && sheet.error.is_none() {
            parts.push("No photos found".to_owned());
        }
    } else {
        parts.push(count_label(sheet.entries.len(), "photo"));
        parts.push(format_bytes(
            sheet.entries.iter().map(|entry| entry.size).sum(),
        ));
    }
    let catalogued = sheet
        .entries
        .iter()
        .filter(|entry| entry.catalogued)
        .count();
    let imported = sheet
        .entries
        .iter()
        .filter(|entry| entry.duplicate == Some(true))
        .count();
    if sheet.mode == ImportMode::Copy && imported > 0 {
        parts.push(format!("{} already imported", group_digits(imported)));
    }
    if catalogued > 0 {
        parts.push(format!(
            "{} already in the archive",
            group_digits(catalogued)
        ));
    }
    let before = sheet
        .entries
        .iter()
        .filter(|entry| entry.left_out_before && !entry.catalogued)
        .count();
    if sheet.mode == ImportMode::Add && before > 0 {
        parts.push(format!("{} left out before", group_digits(before)));
    }
    let skipped = skipped_label(&sheet.skipped);
    if !skipped.is_empty() {
        parts.push(skipped);
    }
    parts.join(", ")
}

/// "3 videos and 2 other files skipped", "1 folder could not be read".
fn skipped_label(skipped: &Skipped) -> String {
    let count = |count: u64| usize::try_from(count).unwrap_or(usize::MAX);
    let mut kinds = Vec::new();
    if skipped.videos > 0 {
        kinds.push(count_label(count(skipped.videos), "video"));
    }
    if skipped.others > 0 {
        let others = count(skipped.others);
        kinds.push(format!(
            "{} other file{}",
            group_digits(others),
            if others == 1 { "" } else { "s" }
        ));
    }
    let mut label = match kinds.as_slice() {
        [] => String::new(),
        [one] => format!("{one} skipped"),
        [first, second] => format!("{first} and {second} skipped"),
        _ => unreachable!(),
    };
    if skipped.unreadable > 0 {
        if !label.is_empty() {
            label.push_str(", ");
        }
        let folders = count(skipped.unreadable);
        label.push_str(&format!(
            "{} could not be read",
            count_label(folders, "folder")
        ));
    }
    label
}

/// A file modification time (ns since the epoch) as local time.
fn modified_time(nanos: i64) -> Option<CaptureTime> {
    let nanos = u64::try_from(nanos).ok().filter(|&nanos| nanos > 0)?;
    CaptureTime::local(UNIX_EPOCH + Duration::from_nanos(nanos))
}

/// "12 March 2024", or "Unknown date".
fn day_label(day: Option<(u16, u8, u8)>) -> String {
    match day {
        Some((year, month, day)) => {
            let month = MONTHS
                .get(usize::from(month).saturating_sub(1))
                .copied()
                .unwrap_or("?");
            format!("{day} {month} {year}")
        }
        None => "Unknown date".to_owned(),
    }
}

/// "12 Mar 2024 14:03".
fn time_label(time: CaptureTime) -> String {
    let month = MONTHS
        .get(usize::from(time.month).saturating_sub(1))
        .map_or("?", |month| &month[..3]);
    format!(
        "{} {month} {} {:02}:{:02}",
        time.day, time.year, time.hour, time.minute
    )
}

/// `path` with the home folder as `~`.
fn tilde(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
    {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_files_are_summed_up() {
        assert_eq!(skipped_label(&Skipped::default()), "");
        assert_eq!(
            skipped_label(&Skipped {
                videos: 3,
                others: 2,
                unreadable: 0,
                sidecars: 4,
            }),
            "3 videos and 2 other files skipped"
        );
        assert_eq!(
            skipped_label(&Skipped {
                videos: 0,
                others: 1,
                unreadable: 1,
                sidecars: 0,
            }),
            "1 other file skipped, 1 folder could not be read"
        );
    }

    #[test]
    fn days_and_times_read_as_dates() {
        assert_eq!(day_label(Some((2024, 3, 12))), "12 March 2024");
        assert_eq!(day_label(None), "Unknown date");
        let time = CaptureTime::parse("2024-03-12T14:03:22").expect("time");
        assert_eq!(time_label(time), "12 Mar 2024 14:03");
    }

    #[test]
    fn jobs_give_the_prioritised_ones_first_and_each_once() {
        let jobs = Jobs::default();
        let cancel = AtomicBool::new(false);
        let index = |job: Option<(usize, PathBuf, bool)>| job.map(|(index, _, _)| index);
        jobs.push((0..4).map(|index| (PathBuf::from(format!("{index}.dng")), false)));
        // A possible duplicate is read first, fingerprint and all.
        jobs.push([(PathBuf::from("4.dng"), true)]);
        assert_eq!(jobs.take(&cancel), Some((4, PathBuf::from("4.dng"), true)));
        jobs.prioritize(vec![2, 3]);
        assert_eq!(index(jobs.take(&cancel)), Some(2));
        assert_eq!(index(jobs.take(&cancel)), Some(3));
        assert_eq!(index(jobs.take(&cancel)), Some(0));
        jobs.release(&[3]);
        jobs.prioritize(vec![3]);
        assert_eq!(index(jobs.take(&cancel)), Some(3));
        assert_eq!(index(jobs.take(&cancel)), Some(1));
        cancel.store(true, Ordering::Release);
        assert_eq!(index(jobs.take(&cancel)), None);
    }
}
