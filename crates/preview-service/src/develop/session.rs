//! The UI-thread side of the Develop view: view state, level choice, the GPU
//! stage cache and composition.
//!
//! [`DevelopView`] owns no Slint types. The desktop app feeds it viewport
//! sizes, pointer-derived view changes and edits, calls [`DevelopView::pump`]
//! on a timer, and calls [`DevelopView::compose`] before rendering whenever
//! [`DevelopView::needs_compose`] says so.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use develop_pyramid::{
    Affine, ByteLru, Framing, LevelKey, LevelSpec, LevelStorage, LinearKey, LruStats, Orientation,
    PresentationGate, PresentationKey, PresentationRejection, Pyramid, Quality, SAMPLE_REACH,
    SourceId, SourceKey, SpatialKey, StageParams, TEXEL_BYTES, TileId, ViewPlan, ViewState,
    ZoomPreset, plan_view_within,
};
use image_domain::{AdmissionError, EditParameters, FrameIdentity, Geometry, ProcessVersion};
use viewport_renderer::{
    ComposeView, DrawPlacement, RenderError, TileDraw, TilePlane, TiledCompositor,
};

use super::service::{
    DevelopConfig, DevelopEvent, DevelopService, DevelopServiceError, OpenedImage, ServiceStats,
};

/// How long after the last view interaction the view stays at draft quality.
pub const SETTLE_DELAY: Duration = Duration::from_millis(150);
/// Default byte budget of GPU-resident planes, tiles and stage outputs.
pub const GPU_CACHE_BYTES: u64 = 256 * 1024 * 1024;

/// A GPU cache entry: the output of one keyed stage.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum StageKey {
    Source(SourceKey),
    Linear(LinearKey),
    Spatial(SpatialKey),
}

impl StageKey {
    const fn source(&self) -> SourceKey {
        match self {
            Self::Source(key) => *key,
            Self::Linear(key) => key.source,
            Self::Spatial(key) => key.linear.source,
        }
    }
}

/// Stage reruns since the image was opened.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StageRuns {
    pub source: u64,
    pub linear: u64,
    pub spatial: u64,
    pub final_pass: u64,
}

/// What the last composition showed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComposeReport {
    pub target: LevelKey,
    pub quality: Quality,
    pub zoom: f64,
    pub draws: usize,
    pub visible_tiles: usize,
    pub visible_resident: usize,
    /// CPU time to plan, encode and submit.
    pub elapsed: Duration,
}

/// A composed frame that passed the presentation gate.
pub struct ComposedFrame {
    pub texture: wgpu::Texture,
    pub key: PresentationKey,
    pub report: ComposeReport,
}

#[derive(Debug)]
pub enum ComposeOutcome {
    /// Nothing to show yet (no image, no plane, or an empty viewport).
    NotReady,
    Rejected(PresentationRejection),
}

/// Everything the diagnostics overlay shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DevelopStats {
    pub report: Option<ComposeReport>,
    pub runs: StageRuns,
    pub pending: usize,
    pub gpu: LruStats,
    pub service: ServiceStats,
    pub rejected_presentations: u64,
    /// From open to the first composed frame.
    pub first_frame_after: Option<Duration>,
    pub view_generation: u64,
}

/// What the Develop view frames (#61).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FrameMode {
    /// The cropped, straightened output.
    #[default]
    Output,
    /// The crop tool's view: the whole frame, straightened, in the tool
    /// square ([`Framing::tool_size`]); the crop is an overlay.
    CropTool,
}

/// What [`DevelopView::pump`] changed.
#[derive(Debug, Default)]
pub struct PumpResult {
    pub opened: Option<Box<OpenedImage>>,
    pub tiles: usize,
    pub failed: Option<DevelopServiceError>,
}

pub struct DevelopView {
    compositor: Arc<TiledCompositor>,
    service: DevelopService,
    opened: Option<Box<OpenedImage>>,
    view: Option<ViewState>,
    viewport: (u32, u32),
    gpu: ByteLru<StageKey, Arc<TilePlane>>,
    protected: HashSet<SourceKey>,
    params: StageParams,
    last_interaction: Option<Instant>,
    view_generation: u64,
    last_request: Vec<SourceKey>,
    dirty: bool,
    shown_quality: Option<Quality>,
    runs: StageRuns,
    report: Option<ComposeReport>,
    presentation: PresentationGate,
    rejected_presentations: u64,
    opened_at: Instant,
    first_frame_after: Option<Duration>,
    process: ProcessVersion,
    geometry: Geometry,
    frame_mode: FrameMode,
}

impl DevelopView {
    pub fn open(
        path: PathBuf,
        source: SourceId,
        compositor: Arc<TiledCompositor>,
        config: DevelopConfig,
        gpu_cache_bytes: u64,
        edits: EditParameters,
    ) -> Result<Self, DevelopServiceError> {
        let service =
            DevelopService::start(path, source, edits.process, Arc::clone(&compositor), config)?;
        Ok(Self {
            compositor,
            service,
            opened: None,
            view: None,
            viewport: (0, 0),
            gpu: ByteLru::new(gpu_cache_bytes),
            protected: HashSet::new(),
            params: StageParams::from_edits(edits),
            last_interaction: None,
            view_generation: 0,
            last_request: Vec::new(),
            dirty: true,
            shown_quality: None,
            runs: StageRuns::default(),
            report: None,
            presentation: PresentationGate::new(),
            rejected_presentations: 0,
            opened_at: Instant::now(),
            first_frame_after: None,
            process: edits.process,
            geometry: edits.geometry,
            frame_mode: FrameMode::Output,
        })
    }

    pub fn opened(&self) -> Option<&OpenedImage> {
        self.opened.as_deref()
    }

    /// The source this view develops.
    pub fn source_id(&self) -> SourceId {
        self.service.source_id()
    }

    /// Whether the open thread has returned (see
    /// [`DevelopService::open_finished`]).
    pub fn open_finished(&self) -> bool {
        self.service.open_finished()
    }

    /// Whether the binned draft plane is resident on the GPU, so a frame
    /// can be composed right away.
    pub fn has_draft(&self) -> bool {
        self.opened.as_ref().is_some_and(|opened| {
            let key = self.source_key(TileId {
                level: opened.pyramid.draft().key,
                col: 0,
                row: 0,
            });
            self.gpu.contains(&StageKey::Source(key))
        })
    }

    /// Bytes this view keeps resident while parked: the retained mosaic
    /// (CPU) and the GPU planes and tiles.
    pub fn resident_bytes(&self) -> (u64, u64) {
        let mosaic = self
            .opened
            .as_ref()
            .map_or(0, |opened| opened.mosaic_bytes as u64);
        (mosaic, self.gpu.bytes())
    }

    /// The developed-level tiles the Fit view shows once settled.
    fn fit_tiles(&self) -> Option<Vec<SourceKey>> {
        let opened = self.opened.as_ref()?;
        let mut fit = *self.view.as_ref()?;
        if self.viewport.0 == 0 || self.viewport.1 == 0 {
            return None;
        }
        fit.fit();
        let pyramid = &opened.pyramid;
        let budget = self.visible_tile_budget(pyramid);
        let image_to_stored = self.image_to_stored()?;
        let plan = plan_view_within(pyramid, image_to_stored, &fit, Quality::Settled, budget);
        Some(
            plan.visible
                .iter()
                .filter(|tile| matches!(tile.level, LevelKey::Developed(_)))
                .map(|tile| self.source_key(*tile))
                .collect(),
        )
    }

    /// Steps away from this view without closing it: keeps the decoded
    /// source, the binned planes and the tiles the Fit view needs, drops
    /// every other tile, stage output and the CPU tile cache, and stops
    /// requesting tiles. A parked neighbour costs its mosaic, its draft
    /// and at most its Fit tiles.
    pub fn park(&mut self) {
        self.service.park();
        let keep: HashSet<SourceKey> = self.fit_tiles().unwrap_or_default().into_iter().collect();
        self.gpu.retain(|key| match key {
            StageKey::Source(source) => {
                matches!(source.tile.level, LevelKey::Binned(_)) || keep.contains(source)
            }
            _ => false,
        });
        self.protected = keep;
        self.last_request.clear();
        self.last_interaction = None;
    }

    /// For a parked view: requests the tiles its Fit view needs to settle,
    /// so showing it later settles at once. Returns how many are not yet
    /// resident, or `None` before the image is open. Once none are
    /// missing, the CPU copies are released.
    pub fn warm_fit(&mut self) -> Option<usize> {
        let tiles = self.fit_tiles()?;
        let missing: Vec<SourceKey> = tiles
            .iter()
            .filter(|key| !self.gpu.contains(&StageKey::Source(**key)))
            .copied()
            .collect();
        self.protected = tiles.into_iter().collect();
        if missing.is_empty() {
            if !self.last_request.is_empty() {
                self.service.park();
                self.last_request.clear();
            }
        } else if missing != self.last_request && self.service.request(&missing).is_ok() {
            self.last_request.clone_from(&missing);
        }
        Some(missing.len())
    }

    /// Stops a [`Self::warm_fit`] in progress (tiles already resident stay).
    pub fn stop_warming(&mut self) {
        if !self.last_request.is_empty() {
            let _ = self.service.request(&[]);
            self.last_request.clear();
        }
    }

    /// Tiles requested and not yet delivered.
    pub fn pending(&self) -> usize {
        self.service.pending()
    }

    /// Shows this (possibly prefetched or parked) view as the visible
    /// photo under `edits`, at Fit. The edits must be under the process the
    /// view was opened for. Timings restart here.
    pub fn activate(&mut self, edits: EditParameters) {
        debug_assert_eq!(edits.process, self.process);
        self.params = StageParams::from_edits(edits);
        self.geometry = edits.geometry;
        self.frame_mode = FrameMode::Output;
        self.view = self.framed_view();
        if let Some(view) = &mut self.view {
            view.set_viewport(self.viewport);
            view.fit();
        }
        self.view_generation += 1;
        self.presentation.reset();
        self.shown_quality = None;
        self.report = None;
        self.last_interaction = None;
        self.last_request.clear();
        self.dirty = true;
        self.opened_at = Instant::now();
        self.first_frame_after = None;
    }

    pub fn view(&self) -> Option<&ViewState> {
        self.view.as_ref()
    }

    /// The EXIF display orientation of the opened image.
    pub fn orientation(&self) -> Orientation {
        self.opened
            .as_ref()
            .map_or(Orientation::NORMAL, |opened| opened.orientation)
    }

    /// The framing of the current geometry, once the image is open.
    pub fn framing(&self) -> Option<Framing> {
        let opened = self.opened.as_ref()?;
        Some(Framing::new(
            opened.pyramid.developed_size(),
            opened.orientation,
            self.geometry,
            opened.default_crop,
        ))
    }

    pub const fn frame_mode(&self) -> FrameMode {
        self.frame_mode
    }

    /// Switches between the output and the crop tool's whole-frame view,
    /// at Fit.
    pub fn set_frame_mode(&mut self, mode: FrameMode) {
        if mode == self.frame_mode {
            return;
        }
        self.frame_mode = mode;
        self.reframe(true);
    }

    /// The view image size for the current frame mode.
    fn view_image_size(&self) -> Option<(u32, u32)> {
        let framing = self.framing()?;
        Some(match self.frame_mode {
            FrameMode::Output => framing.output_size(),
            FrameMode::CropTool => framing.tool_size(),
        })
    }

    /// View image pixels → stored pixels for the current frame mode.
    pub fn image_to_stored(&self) -> Option<Affine> {
        let framing = self.framing()?;
        Some(match self.frame_mode {
            FrameMode::Output => framing.output_to_stored(),
            FrameMode::CropTool => framing.tool_to_stored(),
        })
    }

    fn framed_view(&self) -> Option<ViewState> {
        self.view_image_size()
            .map(|size| ViewState::new(size, self.viewport))
    }

    /// Re-frames after a geometry or mode change: a new view image size
    /// starts again at Fit (or when `refit`); otherwise zoom and pan stay.
    fn reframe(&mut self, refit: bool) {
        let Some(size) = self.view_image_size() else {
            return;
        };
        let same_size = self
            .view
            .as_ref()
            .is_some_and(|view| view.image_size() == (f64::from(size.0), f64::from(size.1)));
        if refit || !same_size {
            self.view = self.framed_view();
        }
        self.view_generation += 1;
        self.dirty = true;
        self.last_interaction = None;
    }

    /// Drains service events into the GPU cache.
    pub fn pump(&mut self) -> PumpResult {
        let mut result = PumpResult::default();
        loop {
            match self.service.try_next_event() {
                Ok(Some(event)) => self.accept(event, &mut result),
                Ok(None) => break,
                Err(error) => {
                    result.failed = Some(error);
                    break;
                }
            }
        }
        result
    }

    /// Waits up to `timeout` for one event and accepts it (tests,
    /// benchmarks).
    pub fn pump_wait(&mut self, timeout: Duration) -> PumpResult {
        let mut result = PumpResult::default();
        match self.service.wait_event(timeout) {
            Ok(Some(event)) => self.accept(event, &mut result),
            Ok(None) => {}
            Err(error) => result.failed = Some(error),
        }
        let more = self.pump();
        result.tiles += more.tiles;
        result.opened = result.opened.or(more.opened);
        result.failed = result.failed.or(more.failed);
        result
    }

    fn accept(&mut self, event: DevelopEvent, result: &mut PumpResult) {
        match event {
            DevelopEvent::Opened(opened) => {
                result.opened = Some(opened.clone());
                self.opened = Some(opened);
                self.view = self.framed_view();
                self.dirty = true;
            }
            DevelopEvent::TileReady(tile) => {
                if tile.key.source != self.service.source_id() {
                    return;
                }
                let bytes = tile.plane.bytes();
                let protected = &self.protected;
                let binned = matches!(tile.key.tile.level, LevelKey::Binned(_));
                // Planes are always kept; visible tiles are protected.
                let inserted = self.gpu.insert(
                    StageKey::Source(tile.key),
                    Arc::new(tile.plane),
                    bytes,
                    |key| {
                        matches!(key.source().tile.level, LevelKey::Binned(_))
                            || protected.contains(&key.source())
                    },
                );
                if inserted.is_ok() || binned {
                    result.tiles += 1;
                    self.dirty = true;
                }
            }
            DevelopEvent::Failed(error) => result.failed = Some(error),
        }
    }

    pub fn set_viewport(&mut self, width: u32, height: u32) -> bool {
        if self.viewport == (width, height) {
            return false;
        }
        self.viewport = (width, height);
        if let Some(view) = &mut self.view {
            view.set_viewport((width, height));
        }
        self.view_generation += 1;
        self.dirty = true;
        true
    }

    /// The process the source was opened for. Edits under another process
    /// need a new view: the source stage (highlight handling) differs.
    pub fn process(&self) -> ProcessVersion {
        self.process
    }

    /// Applies new edits. Exposure only re-runs the final pass; a linear
    /// change re-keys the linear and spatial stages; a geometry change only
    /// re-frames the view (a new output size starts again at Fit). A process
    /// change is not applied here; see [`Self::process`].
    pub fn set_edits(&mut self, edits: EditParameters) {
        let params = StageParams::from_edits(edits);
        if params != self.params {
            self.params = params;
            self.dirty = true;
        }
        if edits.geometry != self.geometry {
            self.geometry = edits.geometry;
            self.reframe(false);
        }
    }

    /// Overrides the stage parameters directly (tests of stage keying).
    pub fn set_stage_params(&mut self, params: StageParams) {
        if params != self.params {
            self.params = params;
            self.dirty = true;
        }
    }

    fn changed_view(&mut self, interactive: bool, change: impl FnOnce(&mut ViewState)) {
        let Some(view) = &mut self.view else {
            return;
        };
        let before = (view.zoom(), view.center(), view.mode());
        change(view);
        if before == (view.zoom(), view.center(), view.mode()) {
            return;
        }
        self.view_generation += 1;
        self.dirty = true;
        self.last_interaction = interactive.then(Instant::now);
    }

    /// Fit / 1:2 / 100 %. Settles immediately.
    pub fn apply_preset(&mut self, preset: ZoomPreset) {
        self.changed_view(false, |view| view.apply_preset(preset));
    }

    /// Click-to-zoom (and Z): Fit ↔ 100 % anchored on `anchor` (physical
    /// viewport pixels). Settles immediately.
    pub fn toggle_at(&mut self, anchor: (f64, f64)) {
        self.changed_view(false, |view| view.toggle_at(anchor));
    }

    /// Wheel or pinch zoom around `anchor`, at draft quality until settled.
    pub fn zoom_at(&mut self, factor: f64, anchor: (f64, f64)) {
        self.changed_view(true, |view| view.zoom_at(factor, anchor));
    }

    /// Drag pan in physical pixels, at draft quality until settled.
    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.changed_view(true, |view| view.pan(dx, dy));
    }

    /// Follows the other side of a comparison (#57, see
    /// [`ViewState::follow`]). `interactive` keeps this side at draft
    /// quality like the leader while it moves.
    pub fn follow(&mut self, leader: &ViewState, interactive: bool) {
        self.changed_view(interactive, |view| {
            view.follow(leader);
        });
    }

    /// Composes again even though nothing changed, e.g. when the view moves
    /// to the other pane of a comparison.
    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    fn quality(&self, now: Instant) -> Quality {
        match self.last_interaction {
            Some(at) if now.duration_since(at) < SETTLE_DELAY => Quality::Draft,
            _ => Quality::Settled,
        }
    }

    /// When the view will settle, if it is still at draft quality.
    pub fn settle_at(&self) -> Option<Instant> {
        self.last_interaction.map(|at| at + SETTLE_DELAY)
    }

    pub fn needs_compose(&self, now: Instant) -> bool {
        self.dirty
            || (self.shown_quality == Some(Quality::Draft) && self.quality(now) == Quality::Settled)
    }

    fn source_key(&self, tile: TileId) -> SourceKey {
        let halo = self
            .opened
            .as_ref()
            .and_then(|opened| opened.pyramid.level(tile.level))
            .map_or(0, |level| level.grid.halo());
        SourceKey::new(self.service.source_id(), tile, halo)
    }

    /// The plane to draw for `source` after the keyed stages, running any
    /// stage whose output is missing. Identity stages are fused.
    fn staged(&mut self, source: SourceKey) -> Option<Arc<TilePlane>> {
        let plane = self.gpu.get(&StageKey::Source(source))?.clone();
        if self.params.linear.is_identity() && self.params.spatial.is_identity() {
            return Some(plane);
        }
        let linear_key = self.params.linear_key(source);
        let linear = if self.params.linear.is_identity() {
            plane
        } else if let Some(linear) = self.gpu.get(&StageKey::Linear(linear_key)) {
            linear.clone()
        } else {
            let linear = Arc::new(
                self.compositor
                    .apply_linear(&plane, self.params.linear.matrix),
            );
            self.runs.linear += 1;
            let bytes = linear.bytes();
            let protected = &self.protected;
            let _ = self.gpu.insert(
                StageKey::Linear(linear_key),
                Arc::clone(&linear),
                bytes,
                |key| {
                    matches!(key.source().tile.level, LevelKey::Binned(_))
                        || protected.contains(&key.source())
                },
            );
            linear
        };
        // No spatial operator exists yet (decision record #4); the identity
        // spatial stage is fused into the linear output.
        Some(linear)
    }

    fn placement(level: &LevelSpec, tile: TileId, developed: (u32, u32)) -> Option<DrawPlacement> {
        let geometry = level.grid.geometry(tile.col, tile.row)?;
        let core = match level.storage {
            // Planes own the whole developed frame; edge texels extend to
            // the developed pixels a bin grid leaves out.
            LevelStorage::Plane => {
                let frame = level.level_rect(develop_pyramid::RectF::new(
                    0.0,
                    0.0,
                    f64::from(developed.0),
                    f64::from(developed.1),
                ));
                [frame.x0, frame.y0, frame.x1, frame.y1]
            }
            LevelStorage::Tiled => [
                f64::from(geometry.core.x0),
                f64::from(geometry.core.y0),
                f64::from(geometry.core.x1),
                f64::from(geometry.core.y1),
            ],
        };
        Some(DrawPlacement {
            level_scale: level.scale,
            level_origin: level.origin,
            texel_origin: (geometry.expanded.x0, geometry.expanded.y0),
            core,
        })
    }

    /// The screen → developed-frame affine of the current view, including
    /// the display orientation and the framing.
    pub fn screen_to_stored(&self) -> Option<[f64; 6]> {
        let view = self.view.as_ref()?;
        Some(
            view.screen_to_stored(self.image_to_stored()?)
                .coefficients(),
        )
    }

    /// The screen rectangle (`x0, y0, x1, y1`, physical pixels) the output
    /// covers; the compositor letterboxes outside it. `None` in the crop
    /// tool, which shows the whole frame.
    pub fn output_clip(&self) -> Option<[f64; 4]> {
        if self.frame_mode != FrameMode::Output {
            return None;
        }
        let view = self.view.as_ref()?;
        let (width, height) = view.image_size();
        let (x0, y0) = view.image_to_screen((0.0, 0.0));
        let (x1, y1) = view.image_to_screen((width, height));
        Some([x0, y0, x1, y1])
    }

    /// GPU bytes the visible tiles of one level may use: the cache budget
    /// less the pinned planes, with room left for stage outputs.
    fn visible_tile_budget(&self, pyramid: &Pyramid) -> u64 {
        let plane_bytes =
            |level: &LevelSpec| u64::from(level.width) * u64::from(level.height) * TEXEL_BYTES;
        let mut planes = plane_bytes(pyramid.draft());
        if pyramid.has_separate_fit() {
            planes += plane_bytes(pyramid.fit());
        }
        self.gpu.budget().saturating_sub(planes) / 10 * 9
    }

    fn request_tiles(&mut self, plan: &ViewPlan) {
        let wanted: Vec<SourceKey> = plan
            .visible
            .iter()
            .chain(&plan.overscan)
            .filter(|tile| matches!(tile.level, LevelKey::Developed(_)))
            .map(|tile| self.source_key(*tile))
            .filter(|key| !self.gpu.contains(&StageKey::Source(*key)))
            .collect();
        if wanted != self.last_request && self.service.request(&wanted).is_ok() {
            self.last_request = wanted;
        }
    }

    /// Plans, requests missing tiles, and composes the current view into a
    /// fresh texture for `identity` (the edit state's current frame).
    /// `admit` is the session's exact-current admission check.
    pub fn compose(
        &mut self,
        identity: FrameIdentity,
        admit: impl FnOnce(FrameIdentity) -> Result<(), AdmissionError>,
    ) -> Result<Result<ComposedFrame, ComposeOutcome>, RenderError> {
        self.compose_with(identity, admit, false)
    }

    /// [`Self::compose`] into a texture that can be read back.
    pub fn compose_readable(
        &mut self,
        identity: FrameIdentity,
        admit: impl FnOnce(FrameIdentity) -> Result<(), AdmissionError>,
    ) -> Result<Result<ComposedFrame, ComposeOutcome>, RenderError> {
        self.compose_with(identity, admit, true)
    }

    fn compose_with(
        &mut self,
        identity: FrameIdentity,
        admit: impl FnOnce(FrameIdentity) -> Result<(), AdmissionError>,
        readable: bool,
    ) -> Result<Result<ComposedFrame, ComposeOutcome>, RenderError> {
        let started = Instant::now();
        let (Some(opened), Some(view)) = (self.opened.as_ref(), self.view.as_ref()) else {
            return Ok(Err(ComposeOutcome::NotReady));
        };
        if self.viewport.0 == 0 || self.viewport.1 == 0 {
            return Ok(Err(ComposeOutcome::NotReady));
        }
        let pyramid = opened.pyramid.clone();
        let view = *view;
        let Some(image_to_stored) = self.image_to_stored() else {
            return Ok(Err(ComposeOutcome::NotReady));
        };
        let quality = self.quality(started);
        let visible_budget = self.visible_tile_budget(&pyramid);
        let plan = plan_view_within(&pyramid, image_to_stored, &view, quality, visible_budget);
        let settled_target = match quality {
            Quality::Settled => plan.target,
            Quality::Draft => {
                plan_view_within(
                    &pyramid,
                    image_to_stored,
                    &view,
                    Quality::Settled,
                    visible_budget,
                )
                .target
            }
        };
        let finest_scale = pyramid
            .level(settled_target)
            .map_or(0.0, |level| level.scale);

        self.protected = plan
            .visible
            .iter()
            .map(|tile| self.source_key(*tile))
            .collect();
        self.request_tiles(&plan);

        // Layers, coarse to fine: the draft plane under the fit plane, then
        // resident tiles of each developed level up to the settled target.
        let developed = pyramid.developed_size();
        let mut layers: Vec<(SourceKey, DrawPlacement)> = Vec::new();
        let draft_key = self.source_key(TileId {
            level: pyramid.draft().key,
            col: 0,
            row: 0,
        });
        let fit_key = self.source_key(TileId {
            level: pyramid.fit().key,
            col: 0,
            row: 0,
        });
        let target_level = pyramid.level(plan.target);
        let target_tiled = target_level.is_some_and(|level| level.storage == LevelStorage::Tiled);
        let target_complete = target_tiled
            && !plan.visible.is_empty()
            && plan
                .visible
                .iter()
                .all(|tile| self.gpu.contains(&StageKey::Source(self.source_key(*tile))));
        // A fully resident tiled target covers everything visible, so the
        // coarser layers would only be overdraw.
        if !target_complete {
            let plane_key =
                if pyramid.has_separate_fit() && self.gpu.contains(&StageKey::Source(fit_key)) {
                    fit_key
                } else {
                    draft_key
                };
            let plane_level = if plane_key == fit_key {
                pyramid.fit()
            } else {
                pyramid.draft()
            };
            if let Some(placement) = Self::placement(plane_level, plane_key.tile, developed) {
                layers.push((plane_key, placement));
            }
        }
        let visible_resident = plan
            .visible
            .iter()
            .filter(|tile| {
                self.gpu
                    .contains(&StageKey::Source(self.source_key(**tile)))
            })
            .count();
        for level in pyramid.levels() {
            if level.storage != LevelStorage::Tiled
                || level.scale > finest_scale
                || (target_complete && level.key != plan.target)
            {
                continue;
            }
            for tile in level.tiles_covering(plan.visible_stored, SAMPLE_REACH) {
                let key = self.source_key(tile);
                if !self.gpu.contains(&StageKey::Source(key)) {
                    continue;
                }
                if let Some(placement) = Self::placement(level, tile, developed) {
                    layers.push((key, placement));
                }
            }
        }
        let mut planes = Vec::with_capacity(layers.len());
        for (key, placement) in layers {
            if let Some(plane) = self.staged(key) {
                planes.push((plane, placement));
            }
        }
        if planes.is_empty() {
            return Ok(Err(ComposeOutcome::NotReady));
        }
        let draws: Vec<TileDraw<'_>> = planes
            .iter()
            .map(|(plane, placement)| TileDraw {
                plane,
                placement: *placement,
            })
            .collect();
        let compose_view = ComposeView {
            width: self.viewport.0,
            height: self.viewport.1,
            screen_to_stored: self
                .screen_to_stored()
                .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
            exposure_scale: self.params.final_pass.exposure_scale,
            tone_curve: self.params.final_pass.tone_curve,
            clip: self.output_clip(),
        };
        let texture = if readable {
            self.compositor.compose_readable(&compose_view, &draws)?
        } else {
            self.compositor.compose(&compose_view, &draws)?
        };
        let draw_count = draws.len();
        drop(draws);
        self.runs.final_pass += 1;
        let (visible_tiles, visible_resident) = if !target_tiled {
            let key = self.source_key(TileId {
                level: plan.target,
                col: 0,
                row: 0,
            });
            (1, usize::from(self.gpu.contains(&StageKey::Source(key))))
        } else {
            (plan.visible.len(), visible_resident)
        };
        let report = ComposeReport {
            target: plan.target,
            quality,
            zoom: view.zoom(),
            draws: draw_count,
            visible_tiles,
            visible_resident,
            elapsed: started.elapsed(),
        };
        self.dirty = false;
        let key = PresentationKey {
            identity,
            view_generation: self.view_generation,
            quality,
        };
        if let Err(rejection) = self.presentation.present(key, admit) {
            self.rejected_presentations += 1;
            return Ok(Err(ComposeOutcome::Rejected(rejection)));
        }
        self.shown_quality = Some(quality);
        self.report = Some(report);
        if self.first_frame_after.is_none() {
            self.first_frame_after = Some(self.opened_at.elapsed());
        }
        Ok(Ok(ComposedFrame {
            texture,
            key,
            report,
        }))
    }

    pub fn compositor(&self) -> &TiledCompositor {
        &self.compositor
    }

    pub fn stats(&self) -> DevelopStats {
        let service = self.service.stats();
        DevelopStats {
            report: self.report,
            runs: StageRuns {
                source: service.source_runs,
                ..self.runs
            },
            pending: self.service.pending(),
            gpu: self.gpu.stats(),
            service,
            rejected_presentations: self.rejected_presentations,
            first_frame_after: self.first_frame_after,
            view_generation: self.view_generation,
        }
    }

    /// Stops the background threads without waiting for them.
    pub fn request_shutdown(&self) {
        self.service.request_shutdown();
    }

    /// Stops and joins the background threads.
    pub fn shutdown(self) {
        self.service.shutdown();
    }
}
