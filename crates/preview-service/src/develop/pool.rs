//! Fast stepping between photos (#52): the visible photo's [`DevelopView`]
//! plus prefetched neighbours, under one decode policy and a memory budget.
//!
//! A RAW decode cannot be cancelled, so the pool decides when decodes
//! *start* instead:
//!
//! - The visible photo always goes first. It starts as soon as fewer than
//!   [`MAX_DECODES`] decodes are running, and nothing else starts while it
//!   waits or decodes.
//! - Prefetch starts only when no decode at all is running and the visible
//!   photo has its planes, so it never runs more than one decode and never
//!   delays the visible one.
//! - While the user steps rapidly (another step within
//!   [`PoolConfig::rapid_step`]), the visible decode waits until the photo
//!   has stayed selected for [`PoolConfig::dwell`]: holding an arrow key
//!   shows stand-ins and does not queue a decode per photo passed.
//! - The caller can hold the visible decode longer (#526): until a time
//!   ([`DevelopPool::delay_visible`], a short pause on a photo on a
//!   network drive) or until it is released ([`DevelopPool::defer_visible`],
//!   the Loupe showing a saved preview). Prefetch waits while it is held,
//!   and [`DevelopPool::set_prefetching`] can stop it altogether.
//! - Neighbours the user has moved away from are dropped. One still
//!   decoding is told to stop and kept (counted as running) until its
//!   thread ends, so abandoned decodes can never pile up.
//!
//! A parked view (prefetched, or the photo just left) keeps its retained
//! mosaic and binned planes only (see [`DevelopView::park`]); at most
//! [`PoolConfig::neighbours`] are kept, and prefetch stops once their
//! mosaics reach [`PoolConfig::mosaic_budget_bytes`]. The
//! [`PoolConfig::recent`] photos shown last are kept too, even when they
//! are not neighbours, so switching back and forth between two photos
//! never reads either RAW again (#526). Each view is opened under its own
//! photo's process version, so edits, undo and processes stay per photo.
//!
//! Views of one file share its decoded RAW (#526): a view opened while
//! another view of the same file holds a decoded source its edits can use
//! (two versions of one photo, say) bins its planes from that source
//! instead of reading the file again.
//!
//! Comparing two photos side by side (#57) adds a second visible photo,
//! the *companion* ([`DevelopPool::show_companion`]). It is decoded with
//! the same priority as the visible photo (the two may decode at once, as
//! [`MAX_DECODES`] allows), prefetch waits for both, and the neighbours are
//! then the companion's next candidates. Showing the companion as the
//! visible photo swaps the two views, so swapping sides costs nothing.
//!
//! The pool only uses the UI thread for bookkeeping: opening a view spawns
//! its threads, and parking, promoting and dropping never wait for one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use develop_pyramid::SourceId;
use image_domain::EditParameters;
use viewport_renderer::TiledCompositor;

use super::service::{DevelopConfig, DevelopServiceError, OpenedImage, SourceVariant};
use super::session::{DevelopView, GPU_CACHE_BYTES};

/// Decodes that may run at once: the visible photo's, plus one prefetch,
/// one abandoned decode still finishing, or the compare companion's.
pub const MAX_DECODES: usize = 2;

/// Budgets and timing of a [`DevelopPool`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PoolConfig {
    /// Parked views kept besides the visible one (the N nearest
    /// neighbours in prefetch order).
    pub neighbours: usize,
    /// Photos shown last that stay parked even when they are not
    /// neighbours (#526). The one just left always stays; older ones only
    /// while the parked mosaics fit [`Self::mosaic_budget_bytes`], and
    /// they make room for prefetching a neighbour.
    pub recent: usize,
    /// Retained mosaics of parked views. Prefetch does not start a decode
    /// that would take them past this.
    pub mosaic_budget_bytes: u64,
    /// Steps closer together than this count as rapid stepping.
    pub rapid_step: Duration,
    /// While stepping rapidly, how long a photo must stay selected before
    /// its RAW decode starts.
    pub dwell: Duration,
    pub develop: DevelopConfig,
    /// GPU cache budget of each view while it is visible.
    pub gpu_cache_bytes: u64,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            neighbours: 2,
            recent: 2,
            mosaic_budget_bytes: 640 * 1024 * 1024,
            rapid_step: Duration::from_millis(250),
            dwell: Duration::from_millis(150),
            develop: DevelopConfig::default(),
            gpu_cache_bytes: GPU_CACHE_BYTES,
        }
    }
}

/// A photo to show or prefetch: its file and its stored edits (whose
/// process version chooses the source).
#[derive(Clone, Debug, PartialEq)]
pub struct PhotoRequest {
    pub path: PathBuf,
    pub edits: EditParameters,
    pub version: Option<String>,
}

impl PhotoRequest {
    pub fn new(path: impl Into<PathBuf>, edits: EditParameters) -> Self {
        Self {
            path: path.into(),
            edits,
            version: None,
        }
    }

    pub fn with_version(mut self, version: Option<&str>) -> Self {
        self.version = version.map(str::to_owned);
        self
    }
}

/// Offsets from the visible photo to prefetch, in order: the direction of
/// travel first, then the other side, then further out. `forward` is the
/// direction of the last step.
pub fn prefetch_offsets(count: usize, forward: bool) -> Vec<isize> {
    let ahead: isize = if forward { 1 } else { -1 };
    (0..count)
        .map(|index| {
            let distance = (index / 2 + 1) as isize;
            if index % 2 == 0 {
                ahead * distance
            } else {
                -ahead * distance
            }
        })
        .collect()
}

/// Bytes of the decoded mosaics `views` hold, a mosaic shared by views of
/// one file once.
fn mosaic_bytes<'a>(views: impl Iterator<Item = &'a DevelopView>) -> u64 {
    let mut seen: Vec<Arc<raw_loader::MosaicSource>> = Vec::new();
    let mut bytes = 0;
    for view in views {
        if let Some(source) = view.mosaic()
            && !seen.iter().any(|other| Arc::ptr_eq(other, &source))
        {
            bytes += source.mosaic_bytes() as u64;
            seen.push(source);
        }
    }
    bytes
}

/// What a visible photo's view is doing, for [`next_decode`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VisibleState {
    /// No photo is visible, or it failed.
    Idle,
    /// Waiting for a decode slot (or the dwell).
    Waiting,
    /// Decoding or binning its planes.
    Opening,
    /// Its planes are ready.
    Ready,
}

/// Which decode to start next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NextDecode {
    Visible,
    Companion,
    Prefetch,
    Nothing,
}

/// The decode policy: the visible photo, then the compare companion (if
/// any), pre-empt prefetch, and prefetch starts one decode at a time and
/// only when nothing else is decoding. `running` counts every live decode,
/// visible or not; `held` is the rapid-stepping dwell.
pub fn next_decode(
    visible: VisibleState,
    companion: VisibleState,
    running: usize,
    held: bool,
) -> NextDecode {
    use VisibleState::{Idle, Opening, Ready, Waiting};
    let free = running < MAX_DECODES && !held;
    match (visible, companion) {
        (Waiting, _) if free => NextDecode::Visible,
        (Waiting, _) => NextDecode::Nothing,
        (_, Waiting) if free => NextDecode::Companion,
        (_, Waiting | Opening) | (Opening, _) => NextDecode::Nothing,
        (Idle | Ready, Idle | Ready) if running == 0 => NextDecode::Prefetch,
        (Idle | Ready, Idle | Ready) => NextDecode::Nothing,
    }
}

/// How [`DevelopPool::show`] found the photo.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shown {
    /// It was already visible.
    Unchanged,
    /// A prefetched or parked view was promoted; `draft` says whether its
    /// draft plane is already on the GPU (a frame can be composed now).
    Prefetched { draft: bool },
    /// Nothing was prefetched: a decode starts when the policy allows.
    Cold,
}

/// Counters for benchmarks and the diagnostics overlay.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PoolStats {
    /// Parked views (prefetched or recently shown).
    pub parked: usize,
    /// Decodes running now, including abandoned ones still finishing.
    pub decoding: usize,
    /// Abandoned views waiting for their decode to end.
    pub retiring: usize,
    /// Retained mosaics of every live view, visible included. A mosaic
    /// shared by views of one file counts once.
    pub mosaic_bytes: u64,
    /// GPU planes, tiles and stage outputs of every live view.
    pub gpu_bytes: u64,
    pub visible_opens: u64,
    pub prefetch_opens: u64,
    /// Views that read and decoded their RAW file. A view that shares the
    /// decoded RAW of another view of the same file does not count.
    pub raw_reads: u64,
    /// Steps that found their photo prefetched or parked.
    pub prefetch_hits: u64,
    /// Prefetched views dropped without ever being shown.
    pub prefetch_wasted: u64,
    /// A compare companion is shown beside the visible photo.
    pub companion: bool,
    /// Live views whose file read goes first (see
    /// [`DevelopView::set_on_screen`]): the shown photos only.
    pub on_screen: usize,
}

/// What [`DevelopPool::pump`] collected for the visible photo.
#[derive(Debug, Default)]
pub struct PoolPump {
    pub opened: Option<Box<OpenedImage>>,
    pub tiles: usize,
    pub failed: Option<DevelopServiceError>,
    /// The visible photo's view was opened (its decode started) during
    /// this pump.
    pub started: bool,
    /// The same for the compare companion.
    pub companion_opened: Option<Box<OpenedImage>>,
    pub companion_tiles: usize,
    pub companion_failed: Option<DevelopServiceError>,
}

struct Entry {
    path: PathBuf,
    version: Option<String>,
    edits: EditParameters,
    view: Option<DevelopView>,
    failed: bool,
    /// Prefetched and never shown yet.
    unused: bool,
    /// Its Fit tiles are resident (see [`DevelopView::warm_fit`]).
    warm: bool,
    /// When it stopped being visible, as a count of steps: larger is more
    /// recent. `None` if it was never shown.
    left: Option<u64>,
}

impl Entry {
    fn new(request: PhotoRequest) -> Self {
        Self {
            path: request.path,
            version: request.version,
            edits: request.edits,
            view: None,
            failed: false,
            unused: false,
            warm: false,
            left: None,
        }
    }

    /// Whether this entry is `path` with a source that develops `edits`:
    /// under their process and chromatic aberration correction (#167).
    fn is(&self, path: &Path, edits: &EditParameters) -> bool {
        self.path == path
            && match &self.view {
                Some(view) => view.develops(edits),
                None => SourceVariant::of(&self.edits) == SourceVariant::of(edits),
            }
    }

    fn matches(&self, request: &PhotoRequest) -> bool {
        self.version == request.version && self.is(&request.path, &request.edits)
    }

    fn opening(&self) -> bool {
        self.view.as_ref().is_some_and(|view| !view.open_finished())
    }

    fn state(entry: Option<&Self>) -> VisibleState {
        match entry {
            None => VisibleState::Idle,
            Some(entry) if entry.failed => VisibleState::Idle,
            Some(entry) => match &entry.view {
                None => VisibleState::Waiting,
                Some(view) if !view.open_finished() => VisibleState::Opening,
                Some(_) => VisibleState::Ready,
            },
        }
    }
}

pub struct DevelopPool {
    compositor: Arc<TiledCompositor>,
    config: PoolConfig,
    current: Option<Entry>,
    /// The other side of a comparison (#57).
    companion: Option<Entry>,
    parked: Vec<Entry>,
    retiring: Vec<DevelopView>,
    neighbours: Vec<PhotoRequest>,
    viewport: (u32, u32),
    next_source: u64,
    /// Counts views stepped away from, for [`Entry::left`].
    steps_left: u64,
    last_step: Option<Instant>,
    hold_until: Option<Instant>,
    /// The visible decode waits until [`Self::release_visible`].
    deferred: bool,
    prefetching: bool,
    failure: Option<DevelopServiceError>,
    companion_failure: Option<DevelopServiceError>,
    stats: PoolStats,
}

impl DevelopPool {
    pub fn new(compositor: Arc<TiledCompositor>, config: PoolConfig) -> Self {
        Self {
            compositor,
            config,
            current: None,
            companion: None,
            parked: Vec::new(),
            retiring: Vec::new(),
            neighbours: Vec::new(),
            viewport: (0, 0),
            next_source: 1,
            steps_left: 0,
            last_step: None,
            hold_until: None,
            deferred: false,
            prefetching: true,
            failure: None,
            companion_failure: None,
            stats: PoolStats::default(),
        }
    }

    pub fn config(&self) -> &PoolConfig {
        &self.config
    }

    pub fn compositor(&self) -> &Arc<TiledCompositor> {
        &self.compositor
    }

    /// Makes `request` the visible photo and `neighbours` (in prefetch
    /// order, nearest first) the photos to keep or prefetch. The photo that
    /// was visible is parked if it is still a neighbour and dropped
    /// otherwise. When `request` is the compare companion, the two swap
    /// places instead, keeping their views as they are.
    pub fn show(
        &mut self,
        request: PhotoRequest,
        neighbours: Vec<PhotoRequest>,
        now: Instant,
    ) -> Shown {
        if self
            .current
            .as_ref()
            .is_some_and(|entry| entry.matches(&request) && !entry.failed)
        {
            if let Some(entry) = &mut self.current {
                entry.edits = request.edits;
                if let Some(view) = &mut entry.view {
                    view.set_edits(request.edits);
                }
            }
            self.set_neighbours(neighbours);
            return Shown::Unchanged;
        }
        if self
            .companion
            .as_ref()
            .is_some_and(|entry| entry.matches(&request) && !entry.failed)
        {
            std::mem::swap(&mut self.current, &mut self.companion);
            let mut draft = false;
            for entry in [&mut self.current, &mut self.companion]
                .into_iter()
                .flatten()
            {
                if let Some(view) = &mut entry.view {
                    view.invalidate();
                }
            }
            if let Some(entry) = &mut self.current {
                entry.edits = request.edits;
                if let Some(view) = &mut entry.view {
                    view.set_edits(request.edits);
                    draft = view.has_draft();
                }
            }
            self.set_neighbours(neighbours);
            return Shown::Prefetched { draft };
        }
        self.note_step(now);
        self.deferred = false;
        if let Some(previous) = self.current.take() {
            self.retire_visible(previous);
        }
        let shown = self.take_visible(request);
        self.current = Some(shown.0);
        self.set_neighbours(neighbours);
        shown.1
    }

    /// Shows `request` beside the visible photo to compare the two (#57),
    /// or ends the comparison with `None`; `neighbours` replaces the photos
    /// to keep or prefetch (the next candidates). The companion decodes
    /// with the visible photo's priority; one prefetched or parked shows at
    /// once. The previous companion is parked if it is still a neighbour.
    /// The companion cannot be the visible photo itself.
    pub fn show_companion(
        &mut self,
        request: Option<PhotoRequest>,
        neighbours: Vec<PhotoRequest>,
        now: Instant,
    ) -> Shown {
        let unchanged = match (&request, &self.companion) {
            (None, None) => true,
            (Some(request), Some(entry)) => entry.matches(request) && !entry.failed,
            _ => false,
        };
        let is_current = request.as_ref().is_some_and(|request| {
            self.current
                .as_ref()
                .is_some_and(|entry| entry.matches(request))
        });
        if unchanged || is_current {
            self.set_neighbours(neighbours);
            return Shown::Unchanged;
        }
        if let Some(previous) = self.companion.take() {
            self.retire_visible(previous);
        }
        let Some(request) = request else {
            self.set_neighbours(neighbours);
            return Shown::Unchanged;
        };
        self.note_step(now);
        let (entry, shown) = self.take_visible(request);
        self.companion = Some(entry);
        self.set_neighbours(neighbours);
        shown
    }

    /// Records a step for the rapid-stepping dwell.
    fn note_step(&mut self, now: Instant) {
        let rapid = self
            .last_step
            .is_some_and(|last| now.saturating_duration_since(last) < self.config.rapid_step);
        self.last_step = Some(now);
        self.hold_until = rapid.then(|| now + self.config.dwell);
    }

    /// Parks a photo that is no longer visible (dropped by the next
    /// [`Self::set_neighbours`] unless it is a neighbour or recent).
    fn retire_visible(&mut self, mut previous: Entry) {
        self.steps_left += 1;
        previous.left = Some(self.steps_left);
        match &mut previous.view {
            Some(view) if !previous.failed => {
                view.park();
                self.parked.insert(0, previous);
            }
            _ => self.evict(previous),
        }
    }

    /// The entry for a newly visible photo: a prefetched or parked view,
    /// activated at Fit, or a new entry waiting for its decode.
    fn take_visible(&mut self, request: PhotoRequest) -> (Entry, Shown) {
        // A view of the same file under another process (or chromatic
        // aberration correction) is never reused.
        let (stale, kept): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut self.parked)
            .into_iter()
            .partition(|entry| {
                entry.path == request.path
                    && entry.version == request.version
                    && (!entry.matches(&request) || entry.failed)
            });
        self.parked = kept;
        for entry in stale {
            self.evict(entry);
        }
        match self.parked.iter().position(|entry| entry.matches(&request)) {
            Some(index) => {
                let mut entry = self.parked.remove(index);
                entry.edits = request.edits;
                entry.unused = false;
                let view = entry.view.as_mut().expect("parked entries have a view");
                view.set_viewport(self.viewport.0, self.viewport.1);
                view.activate(request.edits);
                let draft = view.has_draft();
                self.stats.prefetch_hits += 1;
                (entry, Shown::Prefetched { draft })
            }
            None => (Entry::new(request), Shown::Cold),
        }
    }

    /// Shows no photo (the open one cannot be developed: its original is
    /// offline, #227): the visible photo is parked like a step away from it,
    /// and `neighbours` become the photos to keep or prefetch.
    pub fn hide_current(&mut self, neighbours: Vec<PhotoRequest>) {
        if let Some(previous) = self.current.take() {
            self.retire_visible(previous);
        }
        self.hold_until = None;
        self.deferred = false;
        self.set_neighbours(neighbours);
    }

    /// Holds the visible photo's decode until `until`, if it has not
    /// started (#526). A held decode still starts once
    /// [`Self::release_visible`] is called.
    pub fn delay_visible(&mut self, until: Instant) {
        self.hold_until = Some(self.hold_until.map_or(until, |held| held.max(until)));
    }

    /// Holds the visible photo's decode until [`Self::release_visible`].
    pub fn defer_visible(&mut self) {
        self.deferred = true;
    }

    /// Lets the visible photo's decode start now, ending any hold
    /// (the rapid-stepping dwell included).
    pub fn release_visible(&mut self) {
        self.hold_until = None;
        self.deferred = false;
    }

    /// Whether the visible photo waits for its decode on a hold: until a
    /// time or until it is released.
    pub fn visible_held(&self, now: Instant) -> bool {
        self.current_waiting()
            && (self.deferred || self.hold_until.is_some_and(|until| now < until))
    }

    /// Whether neighbours are prefetched (on by default). Off, none is
    /// decoded or warmed; those already parked stay.
    pub fn set_prefetching(&mut self, prefetching: bool) {
        self.prefetching = prefetching;
    }

    /// Re-opens the visible photo under `edits` (a process change, for
    /// example undoing a process update, or Profile corrections toggled on
    /// a photo with a chromatic aberration profile, #167), right away.
    pub fn reopen_current(&mut self, edits: EditParameters) {
        let Some(previous) = self.current.take() else {
            return;
        };
        let path = previous.path.clone();
        let version = previous.version.clone();
        self.evict(previous);
        self.current = Some(Entry::new(
            PhotoRequest::new(path, edits).with_version(version.as_deref()),
        ));
        self.hold_until = None;
    }

    /// Replaces the neighbours to keep or prefetch (nearest first) and
    /// drops parked views that are no longer among them, except the
    /// [`PoolConfig::recent`] photos shown last.
    pub fn set_neighbours(&mut self, mut neighbours: Vec<PhotoRequest>) {
        for visible in self.current.iter().chain(&self.companion) {
            neighbours.retain(|request| !visible.matches(request));
        }
        neighbours.truncate(self.config.neighbours);
        let is_neighbour = |entry: &Entry| neighbours.iter().any(|request| entry.matches(request));
        // Recent photos that are not neighbours, the most recent first.
        let mut recent: Vec<u64> = self
            .parked
            .iter()
            .filter(|entry| !is_neighbour(entry))
            .filter_map(|entry| entry.left)
            .collect();
        recent.sort_unstable_by(|a, b| b.cmp(a));
        recent.truncate(self.config.recent);
        let (kept, dropped): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut self.parked)
            .into_iter()
            .partition(|entry| {
                is_neighbour(entry) || entry.left.is_some_and(|left| recent.contains(&left))
            });
        self.parked = kept;
        for entry in dropped {
            self.evict(entry);
        }
        // Keep edits current (exposure and the like) for when they show.
        for entry in &mut self.parked {
            if let Some(request) = neighbours.iter().find(|request| entry.matches(request)) {
                entry.edits = request.edits;
            }
        }
        self.neighbours = neighbours;
        self.fit_recent(0);
    }

    /// Drops recent photos that are not neighbours, oldest first, until the
    /// parked mosaics and `extra` bytes more fit
    /// [`PoolConfig::mosaic_budget_bytes`]. The photo just left always
    /// stays. Returns whether they fit.
    /// If they cannot fit even without all of those, none is dropped; nor
    /// is one whose mosaic another parked view still holds, as dropping it
    /// frees nothing.
    fn fit_recent(&mut self, extra: u64) -> bool {
        let budget = self.config.mosaic_budget_bytes;
        let without = |drop: &[usize]| {
            mosaic_bytes(
                self.parked
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| !drop.contains(index))
                    .filter_map(|(_, entry)| entry.view.as_ref()),
            ) + extra
        };
        if without(&[]) <= budget {
            return true;
        }
        let just_left = self.steps_left;
        let mut candidates: Vec<usize> = (0..self.parked.len())
            .filter(|&index| {
                let entry = &self.parked[index];
                entry.left.is_some_and(|left| left != just_left)
                    && !self.neighbours.iter().any(|request| entry.matches(request))
            })
            .collect();
        candidates.sort_unstable_by_key(|&index| self.parked[index].left);
        // The oldest first, until they fit.
        let mut drop = Vec::new();
        for index in candidates {
            drop.push(index);
            if without(&drop) <= budget {
                break;
            }
        }
        if without(&drop) > budget {
            return false;
        }
        // Keep those whose going would not have helped, newest first.
        for position in (0..drop.len()).rev() {
            let mut fewer = drop.clone();
            fewer.remove(position);
            if without(&fewer) <= budget {
                drop = fewer;
            }
        }
        drop.sort_unstable_by(|a, b| b.cmp(a));
        for index in drop {
            let entry = self.parked.remove(index);
            self.evict(entry);
        }
        true
    }

    fn evict(&mut self, entry: Entry) {
        if entry.unused {
            self.stats.prefetch_wasted += 1;
        }
        if let Some(view) = entry.view {
            view.request_shutdown();
            if !view.open_finished() {
                self.retiring.push(view);
            }
        }
    }

    /// Sets the colour around the photo (the app's theme surround) and, when
    /// it changed, marks every view to compose again.
    pub fn set_letterbox(&mut self, rgb: [u8; 3]) {
        if !self.compositor.set_letterbox(rgb) {
            return;
        }
        let parked = self
            .parked
            .iter_mut()
            .filter_map(|entry| entry.view.as_mut());
        let visible = [self.current.as_mut(), self.companion.as_mut()]
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.view.as_mut());
        for view in parked.chain(visible) {
            view.invalidate();
        }
    }

    /// Sizes every view (both sides of a comparison are the same size).
    /// Returns whether a visible one changed.
    pub fn set_viewport(&mut self, width: u32, height: u32) -> bool {
        self.viewport = (width, height);
        for entry in &mut self.parked {
            if let Some(view) = &mut entry.view {
                view.set_viewport(width, height);
            }
        }
        let companion = self
            .companion_mut()
            .is_some_and(|view| view.set_viewport(width, height));
        let current = self
            .current_mut()
            .is_some_and(|view| view.set_viewport(width, height));
        current || companion
    }

    pub fn current(&self) -> Option<&DevelopView> {
        self.current.as_ref().and_then(|entry| entry.view.as_ref())
    }

    pub fn current_mut(&mut self) -> Option<&mut DevelopView> {
        self.current.as_mut().and_then(|entry| entry.view.as_mut())
    }

    pub fn current_path(&self) -> Option<&Path> {
        self.current.as_ref().map(|entry| entry.path.as_path())
    }

    /// The compare companion's view, once its decode has started.
    pub fn companion(&self) -> Option<&DevelopView> {
        self.companion
            .as_ref()
            .and_then(|entry| entry.view.as_ref())
    }

    pub fn companion_mut(&mut self) -> Option<&mut DevelopView> {
        self.companion
            .as_mut()
            .and_then(|entry| entry.view.as_mut())
    }

    pub fn companion_path(&self) -> Option<&Path> {
        self.companion.as_ref().map(|entry| entry.path.as_path())
    }

    /// Both visible views, the visible photo first, for one borrow (e.g.
    /// to make one side follow the other).
    pub fn visible_mut(&mut self) -> (Option<&mut DevelopView>, Option<&mut DevelopView>) {
        (
            self.current.as_mut().and_then(|entry| entry.view.as_mut()),
            self.companion
                .as_mut()
                .and_then(|entry| entry.view.as_mut()),
        )
    }

    /// Whether the visible photo is still waiting for its decode to start.
    pub fn current_waiting(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|entry| entry.view.is_none() && !entry.failed)
    }

    /// Whether the visible photo's read has started and not failed (#526):
    /// it is being read, or is read.
    pub fn current_read_started(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|entry| entry.view.is_some() && !entry.failed)
    }

    /// Updates the visible photo's edits (same process).
    pub fn set_current_edits(&mut self, edits: EditParameters) {
        if let Some(entry) = &mut self.current {
            entry.edits = edits;
            if let Some(view) = &mut entry.view {
                view.set_edits(edits);
            }
        }
    }

    /// Binds the visible views' camera profiles again (#254), the current
    /// photo's and the compare companion's (#57), once the background has
    /// resolved more; parked views bind theirs when they are shown.
    pub fn rebind_visible_profiles(&mut self) {
        for entry in [&mut self.current, &mut self.companion]
            .into_iter()
            .flatten()
        {
            if let Some(view) = &mut entry.view {
                view.rebind_profile();
            }
        }
    }

    /// Whether `path` under `edits` has a parked view with its draft on
    /// the GPU.
    pub fn is_prefetched(&self, path: &Path, edits: &EditParameters) -> bool {
        self.parked.iter().any(|entry| {
            entry.is(path, edits) && entry.view.as_ref().is_some_and(DevelopView::has_draft)
        })
    }

    /// When the rapid-stepping dwell ends, if the visible decode is held.
    pub fn held_until(&self) -> Option<Instant> {
        self.hold_until.filter(|_| self.current_waiting())
    }

    fn running(&self) -> usize {
        self.current
            .iter()
            .chain(&self.companion)
            .chain(&self.parked)
            .filter(|entry| entry.opening())
            .count()
            + self.retiring.len()
    }

    /// A decoded RAW of `path` that `edits` can develop, held by a live
    /// view, and the variant it was decoded for.
    fn decoded(
        &self,
        path: &Path,
        edits: &EditParameters,
    ) -> Option<(Arc<raw_loader::MosaicSource>, SourceVariant)> {
        self.current
            .iter()
            .chain(&self.companion)
            .chain(&self.parked)
            .filter(|entry| entry.path == path && !entry.failed)
            .filter_map(|entry| entry.view.as_ref())
            .filter(|view| view.develops(edits))
            .find_map(|view| Some((view.mosaic()?, view.variant())))
    }

    /// Opens a view of `request`, sharing the decoded RAW of another view
    /// of the same file when there is one.
    fn open(&mut self, request: &PhotoRequest) -> Result<DevelopView, DevelopServiceError> {
        let source = SourceId(self.next_source);
        self.next_source += 1;
        let decoded = self.decoded(&request.path, &request.edits);
        let reads = decoded.is_none();
        let mut view = DevelopView::open_decoded(
            request.path.clone(),
            source,
            Arc::clone(&self.compositor),
            self.config.develop,
            self.config.gpu_cache_bytes,
            request.edits,
            decoded,
        )?;
        if reads {
            self.stats.raw_reads += 1;
        }
        view.set_viewport(self.viewport.0, self.viewport.1);
        Ok(view)
    }

    /// Drains every view's finished work, drops abandoned views whose
    /// decode has ended, and starts the next decode the policy allows.
    /// Returns what happened to the visible photo.
    pub fn pump(&mut self, now: Instant) -> PoolPump {
        let mut result = PoolPump {
            failed: self.failure.take(),
            companion_failed: self.companion_failure.take(),
            ..PoolPump::default()
        };
        if let Some(pumped) = Self::pump_visible(&mut self.current, &mut self.retiring) {
            result.opened = pumped.opened;
            result.tiles = pumped.tiles;
            result.failed = result.failed.or(pumped.failed);
        }
        if let Some(pumped) = Self::pump_visible(&mut self.companion, &mut self.retiring) {
            result.companion_opened = pumped.opened;
            result.companion_tiles = pumped.tiles;
            result.companion_failed = result.companion_failed.or(pumped.failed);
        }
        let mut failed_parked = Vec::new();
        for (index, entry) in self.parked.iter_mut().enumerate() {
            if let Some(view) = &mut entry.view
                && view.pump().failed.is_some()
            {
                failed_parked.push(index);
            }
        }
        for index in failed_parked.into_iter().rev() {
            // A failed prefetch is retried only if the photo is shown.
            let entry = self.parked.remove(index);
            self.evict(entry);
        }
        self.retiring.retain(|view| !view.open_finished());
        result.started = self.schedule(now);
        self.mark_on_screen();
        result
    }

    /// Drains a visible view; a failed one is shut down and marked.
    fn pump_visible(
        slot: &mut Option<Entry>,
        retiring: &mut Vec<DevelopView>,
    ) -> Option<super::session::PumpResult> {
        let entry = slot.as_mut()?;
        let mut pumped = entry.view.as_mut()?.pump();
        if pumped.failed.is_some() {
            entry.failed = true;
            if let Some(view) = entry.view.take() {
                view.request_shutdown();
                if !view.open_finished() {
                    retiring.push(view);
                }
            }
            pumped.opened = None;
        }
        Some(pumped)
    }

    /// Puts the shown photos' file reads ahead of every other read of
    /// originals, and the neighbours' behind them.
    fn mark_on_screen(&mut self) {
        for slot in [&mut self.current, &mut self.companion] {
            if let Some(view) = slot.as_mut().and_then(|entry| entry.view.as_mut()) {
                view.set_on_screen(true);
            }
        }
        for entry in &mut self.parked {
            if let Some(view) = &mut entry.view {
                view.set_on_screen(false);
            }
        }
        for view in &mut self.retiring {
            view.set_on_screen(false);
        }
    }

    /// Starts at most one decode. Returns whether it was the visible one.
    fn schedule(&mut self, now: Instant) -> bool {
        let held = self.deferred || self.hold_until.is_some_and(|until| now < until);
        let visible = Entry::state(self.current.as_ref());
        let companion = Entry::state(self.companion.as_ref());
        match next_decode(visible, companion, self.running(), held) {
            NextDecode::Nothing => false,
            NextDecode::Visible => self.open_visible(false),
            NextDecode::Companion => {
                self.open_visible(true);
                false
            }
            NextDecode::Prefetch => {
                if self.prefetching {
                    self.prefetch();
                }
                false
            }
        }
    }

    /// Starts the decode of the visible photo or the companion. Returns
    /// whether it started.
    fn open_visible(&mut self, companion: bool) -> bool {
        let slot = if companion {
            &self.companion
        } else {
            &self.current
        };
        let Some(entry) = slot else {
            return false;
        };
        let request = PhotoRequest::new(entry.path.clone(), entry.edits);
        let opened = self.open(&request);
        let slot = if companion {
            &mut self.companion
        } else {
            &mut self.current
        };
        let Some(entry) = slot else {
            return false;
        };
        match opened {
            Ok(view) => {
                entry.view = Some(view);
                self.stats.visible_opens += 1;
                true
            }
            Err(error) => {
                entry.failed = true;
                if companion {
                    self.companion_failure = Some(error);
                } else {
                    self.failure = Some(error);
                }
                false
            }
        }
    }

    /// Background work for the neighbours, nearest first and one job at a
    /// time: decode a missing neighbour, or warm a decoded one's Fit tiles.
    /// Nothing runs while the visible photo still has tiles to develop.
    fn prefetch(&mut self) {
        if self
            .current()
            .into_iter()
            .chain(self.companion())
            .any(|view| view.pending() > 0)
        {
            for entry in &mut self.parked {
                if let Some(view) = &mut entry.view
                    && !entry.warm
                {
                    view.stop_warming();
                }
            }
            return;
        }
        for index in 0..self.neighbours.len() {
            let request = &self.neighbours[index];
            let Some(entry) = self.parked.iter_mut().find(|entry| entry.matches(request)) else {
                let request = request.clone();
                self.start_prefetch(request);
                return;
            };
            if entry.warm {
                continue;
            }
            let Some(view) = &mut entry.view else {
                continue;
            };
            match view.warm_fit() {
                Some(0) => entry.warm = true,
                Some(_) => return,
                None => {}
            }
        }
    }

    fn start_prefetch(&mut self, request: PhotoRequest) {
        // The next mosaic is assumed to be as large as the largest known,
        // unless it shares one already decoded.
        let estimate = if self.decoded(&request.path, &request.edits).is_some() {
            0
        } else {
            self.current()
                .into_iter()
                .chain(self.companion())
                .chain(self.parked.iter().filter_map(|entry| entry.view.as_ref()))
                .map(|view| view.resident_bytes().0)
                .max()
                .unwrap_or(0)
        };
        // Recent photos make room for a neighbour, except the one just left.
        if !self.fit_recent(estimate) {
            return;
        }
        // A view that cannot even start is not the visible photo's
        // problem: it is tried again if the photo is shown.
        if let Ok(view) = self.open(&request) {
            let mut entry = Entry::new(request);
            entry.view = Some(view);
            entry.unused = true;
            self.stats.prefetch_opens += 1;
            self.parked.push(entry);
        }
    }

    pub fn stats(&self) -> PoolStats {
        let views = self
            .current()
            .into_iter()
            .chain(self.companion())
            .chain(self.parked.iter().filter_map(|entry| entry.view.as_ref()))
            .chain(&self.retiring);
        let views: Vec<&DevelopView> = views.collect();
        let gpu_bytes = views.iter().map(|view| view.resident_bytes().1).sum();
        let on_screen = views.iter().filter(|view| view.on_screen()).count();
        PoolStats {
            parked: self.parked.len(),
            mosaic_bytes: mosaic_bytes(views.into_iter()),
            decoding: self.running(),
            retiring: self.retiring.len(),
            gpu_bytes,
            companion: self.companion.is_some(),
            on_screen,
            ..self.stats
        }
    }

    /// Stops every view's threads without waiting.
    pub fn request_shutdown(&self) {
        let views = self
            .current()
            .into_iter()
            .chain(self.companion())
            .chain(self.parked.iter().filter_map(|entry| entry.view.as_ref()))
            .chain(&self.retiring);
        for view in views {
            view.request_shutdown();
        }
    }

    /// Stops and joins every view's threads (each finishes the decode it is
    /// on).
    pub fn shutdown(self) {
        for thread in self.stop_threads() {
            let _ = thread.join();
        }
    }

    /// Stops every view's threads and hands them over without waiting
    /// (#234): they only decode and develop, and write nothing.
    pub fn stop_threads(mut self) -> Vec<std::thread::JoinHandle<()>> {
        // Plain loops, not chained adapters: entries and views are tens of
        // KB, and unoptimised builds copy them into every adapter's stack
        // frame (#468).
        let mut views = Vec::new();
        views.extend(self.current.take().and_then(|entry| entry.view));
        views.extend(self.companion.take().and_then(|entry| entry.view));
        for entry in self.parked.drain(..) {
            if let Some(view) = entry.view {
                views.push(view);
            }
        }
        views.append(&mut self.retiring);
        for view in &views {
            view.request_shutdown();
        }
        let mut threads = Vec::new();
        for view in views {
            threads.extend(view.stop_threads());
        }
        threads
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefetch_goes_ahead_first_then_behind_then_further() {
        assert_eq!(prefetch_offsets(0, true), Vec::<isize>::new());
        assert_eq!(prefetch_offsets(2, true), vec![1, -1]);
        assert_eq!(prefetch_offsets(2, false), vec![-1, 1]);
        assert_eq!(prefetch_offsets(5, true), vec![1, -1, 2, -2, 3]);
    }

    #[test]
    fn the_visible_photo_pre_empts_prefetch() {
        use NextDecode::*;
        use VisibleState::*;
        // A waiting visible photo starts beside one other decode, never two.
        assert_eq!(next_decode(Waiting, Idle, 0, false), Visible);
        assert_eq!(next_decode(Waiting, Idle, 1, false), Visible);
        assert_eq!(next_decode(Waiting, Idle, 2, false), Nothing);
        // While stepping rapidly it waits for the dwell.
        assert_eq!(next_decode(Waiting, Idle, 0, true), Nothing);
        // Nothing else starts while it waits or opens.
        assert_eq!(next_decode(Opening, Idle, 0, false), Nothing);
        // Prefetch only when nothing at all is decoding.
        assert_eq!(next_decode(Ready, Idle, 0, false), Prefetch);
        assert_eq!(next_decode(Ready, Idle, 1, false), Nothing);
        assert_eq!(next_decode(Idle, Idle, 0, false), Prefetch);
        assert_eq!(next_decode(Idle, Idle, 1, true), Nothing);
    }

    #[test]
    fn a_compare_companion_decodes_like_the_visible_photo_and_before_prefetch() {
        use NextDecode::*;
        use VisibleState::*;
        // Both sides waiting: the visible photo first, then the companion
        // beside it.
        assert_eq!(next_decode(Waiting, Waiting, 0, false), Visible);
        assert_eq!(next_decode(Opening, Waiting, 1, false), Companion);
        assert_eq!(next_decode(Opening, Waiting, 2, false), Nothing);
        assert_eq!(next_decode(Ready, Waiting, 0, true), Nothing, "dwell");
        // Prefetch waits for both sides.
        assert_eq!(next_decode(Ready, Opening, 1, false), Nothing);
        assert_eq!(next_decode(Opening, Ready, 1, false), Nothing);
        assert_eq!(next_decode(Ready, Ready, 0, false), Prefetch);
        assert_eq!(next_decode(Ready, Idle, 0, false), Prefetch, "failed");
    }
}
