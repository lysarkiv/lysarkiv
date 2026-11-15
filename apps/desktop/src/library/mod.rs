//! The Library: open a folder, keep it indexed in the background, and show
//! it as a virtualised thumbnail grid with keyboard selection.
//!
//! [`LibraryController`] owns the photo list (in catalog path order, upserted
//! by [`PhotoId`]), the selection (the current photo plus any others picked
//! with Shift or Cmd, all by [`PhotoId`], so it survives inserts, rescans
//! and trips to Develop), the grid layout and the decoded thumbnail cache.
//! Slint only draws the recycled tile slots it is given. Culling (#53) is
//! applied to the selection, or to the photo in Develop, through the
//! catalog's atomic setters; see [`culling`].

pub mod culling;
pub mod grid;
mod lru;
mod navigation;
pub mod picker;
pub mod sequence;
mod thumbnails;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use catalog_sqlite::{
    Availability, Culling, IndexState, Library, LibraryPhoto, PhotoId, ScanOutcome,
};
use library_index::{IndexConfig, IndexEvent, IndexService, ScanProgress};
use slint::{ComponentHandle, Model, VecModel};

use crate::{AppWindow, CullInfo, CullState, LibraryState, LibraryTile, RecentFolder, TileState};
use culling::{CullCommand, CullHistory, CullStep, flag_value, label_value, step_label};
use grid::{GridLayout, OVERSCAN_ROWS};
use lru::Lru;
pub use navigation::NavKey;
use navigation::navigate;
use sequence::{PhotoSequence, SequenceEntry};
use thumbnails::ThumbnailLoader;

const RECENT_FOLDERS: usize = 8;
/// Decoded thumbnails kept at least; grows to three screens of tiles.
const MIN_DECODED_THUMBNAILS: usize = 192;
const DECODE_WORKERS: usize = 2;

/// Where the catalog and the thumbnail cache live.
#[derive(Clone, Debug)]
pub struct LibraryPaths {
    pub catalog: PathBuf,
    pub cache_dir: PathBuf,
}

/// What a key press in the grid asks the app to do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyAction {
    Ignored,
    Handled,
    OpenDevelop,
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

#[derive(Clone, Debug, PartialEq)]
enum ScanStatus {
    Idle,
    Scanning,
    Finished {
        outcome: ScanOutcome,
        message: Option<String>,
    },
}

pub struct LibraryController {
    app: slint::Weak<AppWindow>,
    catalog: Result<Library, String>,
    index: Option<IndexService>,
    loader: Option<ThumbnailLoader>,
    wake_pending: Arc<AtomicBool>,
    folder: Option<PathBuf>,
    photos: Vec<LibraryPhoto>,
    positions: HashMap<PhotoId, usize>,
    /// The current photo: the one Enter opens and the arrows move from.
    selected: Option<PhotoId>,
    /// Every selected photo, including the current one. Culling in the
    /// grid applies to all of them.
    selection: HashSet<PhotoId>,
    /// Where a Shift range starts.
    anchor: Option<PhotoId>,
    history: CullHistory,
    /// Culling written this session. Index events that were read before a
    /// write but applied after it must not bring the old values back.
    culled: HashMap<PhotoId, Culling>,
    /// The photo open in Develop, whose culling the Develop view shows.
    develop_photo: Option<PhotoId>,
    /// Whether Caps Lock is on (auto-advance); replaced in tests.
    caps_lock: fn() -> bool,
    sequence: RefCell<Option<PhotoSequence>>,
    sequence_generation: Cell<u64>,
    layout: GridLayout,
    viewport: (f32, f32),
    scroll: f32,
    tiles: Rc<VecModel<LibraryTile>>,
    images: Lru<String, slint::Image>,
    unreadable_thumbnails: HashSet<String>,
    prioritized: Vec<PhotoId>,
    progress: ScanProgress,
    status: ScanStatus,
    opened_at: Option<Instant>,
    first_thumbnail: Option<Duration>,
    /// A message for the user, shown until the next folder opens.
    notice: Option<String>,
}

impl LibraryController {
    /// Connects to `app`'s `LibraryState`. With `paths` set to `None` (no
    /// catalog location) the Library explains why it cannot open folders.
    pub fn new(app: &AppWindow, paths: Option<LibraryPaths>) -> Self {
        let wake_pending = Arc::new(AtomicBool::new(false));
        let notify = wake_notifier(app.as_weak(), Arc::clone(&wake_pending));
        let (catalog, index, loader) = match paths {
            Some(paths) => match open_catalog(&paths.catalog) {
                Ok(catalog) => {
                    let config = IndexConfig::new(paths.catalog, paths.cache_dir)
                        .with_notify(Arc::clone(&notify));
                    let index = IndexService::new(config);
                    let loader =
                        ThumbnailLoader::new(index.thumbnails(), DECODE_WORKERS, Some(notify));
                    (Ok(catalog), Some(index), Some(loader))
                }
                Err(error) => (Err(error), None, None),
            },
            None => (Err("no catalog location".to_owned()), None, None),
        };
        let tiles = Rc::new(VecModel::default());
        let state = app.global::<LibraryState>();
        state.set_tiles(tiles.clone().into());
        let mut controller = Self {
            app: app.as_weak(),
            catalog,
            index,
            loader,
            wake_pending,
            folder: None,
            photos: Vec::new(),
            positions: HashMap::new(),
            selected: None,
            selection: HashSet::new(),
            anchor: None,
            history: CullHistory::default(),
            culled: HashMap::new(),
            develop_photo: None,
            caps_lock: caps_lock_on,
            sequence: RefCell::new(None),
            sequence_generation: Cell::new(0),
            layout: GridLayout::for_width(0.0),
            viewport: (0.0, 0.0),
            scroll: 0.0,
            tiles,
            images: Lru::new(MIN_DECODED_THUMBNAILS),
            unreadable_thumbnails: HashSet::new(),
            prioritized: Vec::new(),
            progress: ScanProgress::default(),
            status: ScanStatus::Idle,
            opened_at: None,
            first_thumbnail: None,
            notice: None,
        };
        controller.refresh_recent_folders();
        controller.update_ui();
        controller
    }

    /// Opens `folder` (replacing the current one) and starts indexing it.
    pub fn open_folder(&mut self, folder: &Path) -> Result<(), String> {
        let folder = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
        let Some(index) = self.index.as_mut() else {
            let reason = self.catalog.as_ref().err().cloned().unwrap_or_default();
            return Err(format!("the Library is unavailable: {reason}"));
        };
        eprintln!("library: opening {}", folder.display());
        self.opened_at = Some(Instant::now());
        self.first_thumbnail = None;
        index.scan(&folder);
        // Reopening the same folder (a rescan) keeps the selection by id.
        if self.folder.as_deref() != Some(folder.as_path()) {
            self.selected = None;
            self.selection.clear();
            self.anchor = None;
            self.scroll = 0.0;
        }
        self.folder = Some(folder);
        self.photos.clear();
        self.positions.clear();
        self.prioritized.clear();
        self.unreadable_thumbnails.clear();
        self.invalidate_sequence();
        self.progress = ScanProgress::default();
        self.status = ScanStatus::Scanning;
        self.notice = None;
        if let Some(app) = self.app.upgrade() {
            app.global::<LibraryState>().set_viewport_y(-self.scroll);
        }
        self.refresh_recent_folders();
        self.update_ui();
        Ok(())
    }

    /// Applies everything the indexer and the decoders have produced.
    pub fn drain(&mut self) {
        self.wake_pending.store(false, Ordering::Release);
        let mut changed = false;
        while let Some(decoded) = self.loader.as_ref().and_then(ThumbnailLoader::try_result) {
            match decoded.pixels {
                Ok(pixels) => {
                    self.images
                        .insert(decoded.cache_key, slint::Image::from_rgba8(pixels));
                    if self.first_thumbnail.is_none()
                        && let Some(opened) = self.opened_at
                    {
                        let elapsed = opened.elapsed();
                        self.first_thumbnail = Some(elapsed);
                        eprintln!(
                            "library: first thumbnail in the grid after {} ms",
                            elapsed.as_millis()
                        );
                    }
                }
                Err(error) => {
                    eprintln!(
                        "library: thumbnail for {} unreadable: {error}",
                        decoded.photo.as_str()
                    );
                    self.unreadable_thumbnails.insert(decoded.cache_key);
                }
            }
            changed = true;
        }
        while let Some(event) = self.index.as_ref().and_then(IndexService::try_event) {
            self.apply(event);
            changed = true;
        }
        if changed {
            self.update_ui();
        }
    }

    fn apply(&mut self, event: IndexEvent) {
        match event {
            IndexEvent::Snapshot { photos, .. } => {
                self.photos = photos;
                for photo in &mut self.photos {
                    if let Some(culling) = self.culled.get(&photo.id) {
                        photo.culling = *culling;
                    }
                }
                self.photos.sort_by(|a, b| path_order(&a.path, &b.path));
                self.reindex();
            }
            IndexEvent::Updated {
                photos, progress, ..
            } => {
                self.progress = progress;
                self.upsert(photos);
            }
            IndexEvent::Finished {
                outcome,
                progress,
                message,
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
                self.status = ScanStatus::Finished { outcome, message };
                self.refresh_recent_folders();
            }
        }
        let selection_gone = self
            .selected
            .as_ref()
            .is_none_or(|id| !self.positions.contains_key(id));
        if selection_gone && let Some(first) = self.photos.first() {
            let first = first.id.clone();
            self.select_only(first);
        }
        self.invalidate_sequence();
    }

    /// Replaces rows by id and inserts new ones in path order.
    fn upsert(&mut self, photos: Vec<LibraryPhoto>) {
        let mut added = false;
        for mut photo in photos {
            if let Some(culling) = self.culled.get(&photo.id) {
                photo.culling = *culling;
            }
            match self.positions.get(&photo.id) {
                Some(&index) => self.photos[index] = photo,
                None => {
                    self.positions.insert(photo.id.clone(), self.photos.len());
                    self.photos.push(photo);
                    added = true;
                }
            }
        }
        if added {
            self.photos.sort_by(|a, b| path_order(&a.path, &b.path));
            self.reindex();
        }
    }

    fn reindex(&mut self) {
        self.positions = self
            .photos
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
            self.scroll = scroll;
        }
        self.update_ui();
    }

    fn first_visible(&self) -> Option<usize> {
        let range = self
            .layout
            .visible_range(self.scroll, self.viewport.1, self.photos.len(), 0);
        (!range.is_empty()).then_some(range.start)
    }

    fn set_scroll(&mut self, scroll: f32) {
        self.scroll = self
            .layout
            .clamp_scroll(scroll, self.viewport.1, self.photos.len());
        if let Some(app) = self.app.upgrade() {
            app.global::<LibraryState>().set_viewport_y(-self.scroll);
        }
    }

    /// Handles a key in the grid. With `extend` (Shift) the arrows and
    /// paging keys extend the selection from its anchor.
    pub fn key(&mut self, text: &str, extend: bool) -> KeyAction {
        if slint::SharedString::from(slint::platform::Key::Return) == text || text == "\r" {
            return if self.selected_photo().is_some() {
                KeyAction::OpenDevelop
            } else {
                KeyAction::Ignored
            };
        }
        let Some(key) = NavKey::from_key_text(text) else {
            return KeyAction::Ignored;
        };
        let current = self.selected_index();
        let page = self.layout.rows_per_page(self.viewport.1);
        if let Some(index) = navigate(current, self.photos.len(), self.layout.columns, page, key) {
            if extend {
                self.extend_to(index);
            } else {
                self.select_index(index);
            }
        }
        KeyAction::Handled
    }

    /// Selects only the photo at `index` and scrolls it into view.
    pub fn select_index(&mut self, index: usize) {
        let Some(photo) = self.photos.get(index) else {
            return;
        };
        let id = photo.id.clone();
        self.select_only(id);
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
        self.selection.clear();
        self.selection.insert(id.clone());
        self.anchor = Some(id.clone());
        self.selected = Some(id);
    }

    /// Selects the range from the anchor to `index`, which becomes current.
    fn extend_to(&mut self, index: usize) {
        let Some(photo) = self.photos.get(index) else {
            return;
        };
        let target = photo.id.clone();
        let anchor = self
            .anchor
            .as_ref()
            .and_then(|id| self.positions.get(id).copied())
            .or(self.selected_index())
            .unwrap_or(index);
        let range = anchor.min(index)..=anchor.max(index);
        self.selection = self.photos[range]
            .iter()
            .map(|photo| photo.id.clone())
            .collect();
        if self.anchor.is_none() {
            self.anchor = Some(self.photos[anchor].id.clone());
        }
        self.selected = Some(target);
        self.reveal_selection();
    }

    fn toggle_index(&mut self, index: usize) {
        let Some(photo) = self.photos.get(index) else {
            return;
        };
        let id = photo.id.clone();
        if self.selection.contains(&id) && self.selection.len() > 1 {
            self.selection.remove(&id);
            if self.selected.as_ref() == Some(&id) {
                self.selected = self.selection_ids().into_iter().next();
            }
        } else {
            self.selection.insert(id.clone());
            self.selected = Some(id.clone());
        }
        self.anchor = Some(id);
        self.update_ui();
    }

    /// Selects every photo in the grid, keeping the current one.
    pub fn select_all(&mut self) {
        self.selection = self.photos.iter().map(|photo| photo.id.clone()).collect();
        if self.selected_index().is_none() {
            self.selected = self.photos.first().map(|photo| photo.id.clone());
        }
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
        let ids: Vec<PhotoId> = self
            .photos
            .iter()
            .filter(|photo| self.selection.contains(&photo.id))
            .map(|photo| photo.id.clone())
            .collect();
        if ids.is_empty() {
            self.selected_photo()
                .map(|photo| vec![photo.id.clone()])
                .unwrap_or_default()
        } else {
            ids
        }
    }

    /// Selects `id` (if it is in the grid) and scrolls to it, e.g. when
    /// Develop moves on to another photo.
    pub fn select_id(&mut self, id: &PhotoId) {
        if let Some(index) = self.positions.get(id).copied() {
            self.select_index(index);
        }
    }

    /// Applies a culling key to the selection. `Ok(None)` means `text` is
    /// not a culling key. With auto-advance on (the menu toggle, Caps Lock,
    /// or `advance` for Shift with a letter) and one photo selected, the
    /// selection moves on to the next photo.
    pub fn cull_key(&mut self, text: &str, advance: bool) -> Result<Option<Culled>, String> {
        let Some(command) = CullCommand::from_key_text(text) else {
            return Ok(None);
        };
        let targets = self.selection_ids();
        let mut culled = self.cull(&targets, command, advance)?;
        if culled.advance {
            culled.advance = false;
            if let Some(index) = self.selected_index()
                && index + 1 < self.photos.len()
            {
                self.select_index(index + 1);
            }
        }
        Ok(Some(culled))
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
            CullCommand::Flag(flag) => catalog.set_flag(targets, flag),
            CullCommand::Rating(rating) => catalog.set_rating(targets, rating),
            CullCommand::Label(_) => catalog.set_color_label(targets, after[0].1.color_label),
        };
        written.map_err(|error| format!("could not save culling: {error}"))?;
        let label = step_label(command, &after);
        self.adopt_culling(&after);
        self.history.record(CullStep {
            label: label.clone(),
            before,
            after,
        });
        self.update_ui();
        Ok(Culled {
            label,
            advance: targets.len() == 1 && (advance || self.auto_advance()),
        })
    }

    /// Undoes the last culling step. Returns its label, or `None` when
    /// there is nothing to undo.
    pub fn undo_culling(&mut self) -> Result<Option<String>, String> {
        let Some(step) = self.history.undo_step().cloned() else {
            return Ok(None);
        };
        self.restore(&step.before)?;
        self.history.undone();
        self.update_ui();
        Ok(Some(step.label))
    }

    pub fn redo_culling(&mut self) -> Result<Option<String>, String> {
        let Some(step) = self.history.redo_step().cloned() else {
            return Ok(None);
        };
        self.restore(&step.after)?;
        self.history.redone();
        self.update_ui();
        Ok(Some(step.label))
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
            if let Some(&index) = self.positions.get(id) {
                self.photos[index].culling = *culling;
            }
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
                    .ok_or_else(|| format!("photo {id} is not in the catalog"))
            })
            .collect()
    }

    /// A photo's culling: from the grid, or from the catalog for a photo
    /// opened outside the folder.
    pub fn culling_of(&self, id: &PhotoId) -> Option<Culling> {
        if let Some(&index) = self.positions.get(id) {
            return Some(self.photos[index].culling);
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

    /// The photo open in Develop, whose culling the Develop view shows.
    pub fn set_develop_photo(&mut self, id: Option<PhotoId>) {
        self.develop_photo = id;
        self.publish_culling();
    }

    /// The photos the grid shows, in order, for stepping and prefetching.
    pub fn sequence(&self) -> PhotoSequence {
        if let Some(sequence) = self.sequence.borrow().as_ref() {
            return sequence.clone();
        }
        let generation = self.sequence_generation.get() + 1;
        self.sequence_generation.set(generation);
        let entries = self
            .photos
            .iter()
            .map(|photo| SequenceEntry {
                id: photo.id.clone(),
                path: photo.path.clone(),
                developable: Self::develop_blocker(photo).is_none(),
            })
            .collect();
        let sequence = PhotoSequence::new(entries, generation);
        *self.sequence.borrow_mut() = Some(sequence.clone());
        sequence
    }

    fn invalidate_sequence(&mut self) {
        self.sequence.get_mut().take();
    }

    /// The grid thumbnail of `id`, if it is decoded: Develop's stand-in
    /// until the embedded preview is ready.
    pub fn thumbnail(&mut self, id: &PhotoId) -> Option<slint::Image> {
        let index = *self.positions.get(id)?;
        let key = self.photos[index].thumbnail.as_ref()?.cache_key.clone();
        self.images.get(&key).cloned()
    }

    /// Cancels indexing and joins the indexer and decode threads. Each
    /// worker finishes only the file it is on; finished work is recorded
    /// in whole transactions and the rest stays pending for the next scan.
    /// The window's callbacks keep the controller alive, so dropping a
    /// handle is not enough.
    pub fn shutdown(&mut self) {
        self.loader.take();
        self.index.take();
    }

    /// Re-publishes the grid, e.g. after Develop was showing.
    pub fn refresh(&mut self) {
        self.update_ui();
    }

    /// Scrolls so the selected photo is visible and refreshes the tiles.
    fn reveal_selection(&mut self) {
        if let Some(index) = self.selected_index() {
            let scroll = self.layout.scroll_to_reveal(
                index,
                self.scroll,
                self.viewport.1,
                self.photos.len(),
            );
            if scroll != self.scroll {
                self.set_scroll(scroll);
            }
        }
        self.update_ui();
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected
            .as_ref()
            .and_then(|id| self.positions.get(id).copied())
    }

    pub fn selected_photo(&self) -> Option<&LibraryPhoto> {
        self.selected_index().map(|index| &self.photos[index])
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn selected_id(&self) -> Option<&PhotoId> {
        self.selected.as_ref()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn photos(&self) -> &[LibraryPhoto] {
        &self.photos
    }

    /// Whether the scan has finished and no thumbnail is being decoded.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_idle(&self) -> bool {
        !matches!(self.status, ScanStatus::Scanning)
            && self.loader.as_ref().is_none_or(ThumbnailLoader::is_idle)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn first_thumbnail_latency(&self) -> Option<Duration> {
        self.first_thumbnail
    }

    /// Why the selected photo cannot be developed, if it cannot.
    pub fn develop_blocker(photo: &LibraryPhoto) -> Option<String> {
        if photo.availability == Availability::Offline {
            return Some(format!("{} is offline", photo.file_name));
        }
        match photo.index_state {
            IndexState::Unsupported => Some(format!(
                "{} is not supported: {}",
                photo.file_name,
                photo
                    .index_message
                    .as_deref()
                    .unwrap_or("unknown camera or format")
            )),
            _ => None,
        }
    }

    /// Shows `message` in the status line.
    pub fn report(&mut self, message: String) {
        self.notice = Some(message);
        self.update_ui();
    }

    /// Re-reads the recent folders from the catalog.
    pub fn refresh_recent_folders(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let recent = match &self.catalog {
            Ok(catalog) => catalog
                .recent_roots(RECENT_FOLDERS)
                .unwrap_or_else(|error| {
                    eprintln!("library: could not read recent folders: {error}");
                    Vec::new()
                }),
            Err(_) => Vec::new(),
        };
        let folders: Vec<RecentFolder> = recent
            .into_iter()
            .map(|root| RecentFolder {
                name: folder_name(&root.path).into(),
                path: root.path.display().to_string().into(),
            })
            .collect();
        app.global::<LibraryState>()
            .set_recent_folders(Rc::new(VecModel::from(folders)).into());
    }

    /// Pushes labels, layout and the visible tiles to the UI and requests
    /// the thumbnails they need.
    fn update_ui(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<LibraryState>();
        state.set_has_folder(self.folder.is_some());
        state.set_folder_label(
            self.folder
                .as_ref()
                .map(|folder| folder.display().to_string())
                .unwrap_or_default()
                .into(),
        );
        state.set_status_label(self.status_label().into());
        state.set_empty_label(self.empty_label().into());
        state.set_cell_width(self.layout.cell_width);
        state.set_cell_height(self.layout.cell_height);
        state.set_content_height(self.layout.content_height(self.photos.len()));
        self.update_tiles();
        self.publish_culling();
    }

    /// Publishes the undo state and the Develop photo's culling.
    fn publish_culling(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<CullState>();
        let undo = self.history.undo_step().map(|step| step.label.clone());
        let redo = self.history.redo_step().map(|step| step.label.clone());
        state.set_can_undo(undo.is_some());
        state.set_can_redo(redo.is_some());
        state.set_undo_label(menu_label("Undo", undo.as_deref()).into());
        state.set_redo_label(menu_label("Redo", redo.as_deref()).into());
        let develop = self
            .develop_photo
            .as_ref()
            .and_then(|id| self.culling_of(id));
        state.set_develop(cull_info(develop));
    }

    fn update_tiles(&mut self) {
        let count = self.photos.len();
        let slots = if self.viewport.1 > 0.0 {
            self.layout.slot_count(self.viewport.1, OVERSCAN_ROWS)
        } else {
            0
        };
        self.images.grow_to(slots * 3);
        let range = self
            .layout
            .visible_range(self.scroll, self.viewport.1, count, OVERSCAN_ROWS);
        let range = range.start..range.end.min(range.start + slots);
        let current = self.selected_index();
        let mut wanted = HashSet::new();
        let mut pending = Vec::new();
        let mut desired: Vec<LibraryTile> = vec![LibraryTile::default(); slots];
        for index in range {
            let photo = &self.photos[index];
            let (x, y) = self.layout.cell_origin(index);
            let mut image = None;
            if let Some(entry) = &photo.thumbnail {
                wanted.insert(entry.cache_key.clone());
                image = self.images.get(&entry.cache_key).cloned();
                if image.is_none()
                    && !self.unreadable_thumbnails.contains(&entry.cache_key)
                    && let Some(loader) = &self.loader
                {
                    loader.request(photo.id.clone(), entry.clone());
                }
            }
            if photo.index_state == IndexState::Pending
                && photo.availability == Availability::Online
            {
                pending.push(photo.id.clone());
            }
            let unreadable = photo
                .thumbnail
                .as_ref()
                .is_some_and(|entry| self.unreadable_thumbnails.contains(&entry.cache_key));
            let (state, placeholder) = tile_state(photo, image.is_some(), unreadable);
            desired[index % slots] = LibraryTile {
                shown: true,
                index: index as i32,
                x,
                y,
                has_image: image.is_some(),
                image: image.unwrap_or_default(),
                name: photo.file_name.as_str().into(),
                state,
                placeholder: placeholder.into(),
                current: Some(index) == current,
                selected: self.selection.contains(&photo.id) || Some(index) == current,
                flag: flag_value(photo.culling.flag),
                rating: i32::from(photo.culling.rating),
                label: label_value(photo.culling.color_label),
            };
        }
        if let Some(loader) = &self.loader {
            loader.retain(&wanted);
        }
        if pending != self.prioritized {
            if let Some(index) = &self.index {
                index.prioritize(&pending);
            }
            self.prioritized = pending;
        }
        if self.tiles.row_count() != slots {
            self.tiles.set_vec(desired);
            return;
        }
        for (slot, tile) in desired.into_iter().enumerate() {
            if self.tiles.row_data(slot).as_ref() != Some(&tile) {
                self.tiles.set_row_data(slot, tile);
            }
        }
    }

    fn status_label(&self) -> String {
        if let Err(error) = &self.catalog {
            return format!("Library unavailable: {error}");
        }
        if let Some(notice) = &self.notice {
            return notice.clone();
        }
        if self.folder.is_none() {
            return String::new();
        }
        let mut offline = 0;
        let mut unreadable = 0;
        for photo in &self.photos {
            if photo.availability == Availability::Offline {
                offline += 1;
            }
            if matches!(
                photo.index_state,
                IndexState::Unsupported | IndexState::Failed
            ) {
                unreadable += 1;
            }
        }
        let mut parts = vec![count_label(self.photos.len(), "photo")];
        let selected = self.selection_ids().len();
        if selected > 1 {
            parts.push(format!("{} selected", count_label(selected, "photo")));
        }
        match &self.status {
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
            ScanStatus::Finished {
                outcome: ScanOutcome::RootOffline,
                ..
            } => parts.push("folder offline: showing cached photos".to_owned()),
            ScanStatus::Finished {
                outcome: ScanOutcome::Failed,
                message,
            } => parts.push(format!(
                "indexing failed: {}",
                message.as_deref().unwrap_or("unknown error")
            )),
            ScanStatus::Finished {
                message: Some(message),
                ..
            } => parts.push(message.clone()),
            ScanStatus::Finished { .. } | ScanStatus::Idle => {}
        }
        if offline > 0 {
            parts.push(format!("{offline} offline"));
        }
        if unreadable > 0 {
            parts.push(format!("{unreadable} unreadable"));
        }
        parts.join(" · ")
    }

    fn empty_label(&self) -> String {
        if let Err(error) = &self.catalog {
            return format!("The Library is unavailable: {error}");
        }
        match (&self.folder, &self.status) {
            (None, _) => "Open a folder of PEF or RAF photos".to_owned(),
            (Some(_), ScanStatus::Finished { .. }) if self.photos.is_empty() => {
                "No PEF or RAF photos in this folder".to_owned()
            }
            _ => String::new(),
        }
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

fn tile_state(photo: &LibraryPhoto, has_image: bool, unreadable: bool) -> (TileState, &str) {
    if photo.availability == Availability::Offline {
        return (TileState::Offline, "Original offline");
    }
    match photo.index_state {
        IndexState::Unsupported => (TileState::Unsupported, "Unsupported camera or format"),
        IndexState::Failed => (TileState::Failed, "Could not read this file"),
        IndexState::Pending => (TileState::Pending, "Indexing…"),
        IndexState::Indexed if has_image => (TileState::Ready, ""),
        IndexState::Indexed if unreadable || photo.thumbnail.is_none() => {
            (TileState::Ready, "No preview")
        }
        IndexState::Indexed => (TileState::Ready, ""),
    }
}

/// Catalog order: byte order of the path, as SQLite sorts `source_path`.
fn path_order(a: &Path, b: &Path) -> std::cmp::Ordering {
    a.as_os_str()
        .as_encoded_bytes()
        .cmp(b.as_os_str().as_encoded_bytes())
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn count_label(count: usize, noun: &str) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("{grouped} {noun}{}", if count == 1 { "" } else { "s" })
}

/// The thumbnail cache directory for the default catalog: the platform's
/// cache location, never next to originals.
pub fn default_cache_dir() -> Option<PathBuf> {
    let env = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if cfg!(target_os = "macos") {
        env("HOME").map(|home| PathBuf::from(home).join("Library/Caches/Photo Workflow Lab"))
    } else if cfg!(windows) {
        env("LOCALAPPDATA").map(|data| PathBuf::from(data).join("Photo Workflow Lab").join("cache"))
    } else {
        env("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| env("HOME").map(|home| PathBuf::from(home).join(".cache")))
            .map(|cache| cache.join("photo-workflow-lab"))
    }
}

/// The catalog and cache for a launch: an explicit `--catalog` keeps its
/// thumbnails in a `<catalog>.cache` directory beside it, so test and
/// measurement catalogs never share the user's cache.
pub fn library_paths(
    explicit_catalog: Option<&Path>,
    default_catalog: Option<PathBuf>,
) -> Option<LibraryPaths> {
    match explicit_catalog {
        Some(catalog) => {
            let mut cache = catalog.as_os_str().to_owned();
            cache.push(".cache");
            Some(LibraryPaths {
                catalog: catalog.to_path_buf(),
                cache_dir: PathBuf::from(cache),
            })
        }
        None => Some(LibraryPaths {
            catalog: default_catalog?,
            cache_dir: default_cache_dir()?,
        }),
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
    fn paths_sort_in_catalog_byte_order() {
        let mut paths = ["/a/b.pef", "/a.b/c.pef", "/a/B.pef", "/a/b/c.raf"]
            .map(PathBuf::from)
            .to_vec();
        paths.sort_by(|a, b| path_order(a, b));
        let sorted: Vec<_> = paths.iter().map(|path| path.to_str().unwrap()).collect();
        assert_eq!(sorted, ["/a.b/c.pef", "/a/B.pef", "/a/b.pef", "/a/b/c.raf"]);
    }

    #[test]
    fn caches_are_never_beside_originals() {
        let explicit =
            library_paths(Some(Path::new("/tmp/test/catalog.sqlite3")), None).expect("explicit");
        assert_eq!(
            explicit.cache_dir,
            Path::new("/tmp/test/catalog.sqlite3.cache")
        );
        if cfg!(target_os = "macos") && std::env::var_os("HOME").is_some() {
            let default = library_paths(None, Some(PathBuf::from("/c.sqlite3"))).expect("default");
            assert!(
                default
                    .cache_dir
                    .ends_with("Library/Caches/Photo Workflow Lab")
            );
        }
        assert!(library_paths(None, None).is_none());
    }
}
