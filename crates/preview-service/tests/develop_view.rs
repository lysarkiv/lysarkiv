//! Headless checks of the Develop view (#51) on the public RAW fixtures:
//! binned draft first, regional tiles only, stage keys, exact-current
//! presentation and the GPU budget. They skip (pass) without a GPU adapter.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use develop_pyramid::{
    LevelKey, LinearParams, PresentationRejection, Quality, SourceId, StageParams, ZoomPreset,
};
use image_domain::{
    AdmissionError, BlackWhite, BlackWhiteFilter, ClarityLevel, ClaritySampling, CropRect,
    Dimensions, EditParameters, ExposureEv, FalloffPreview, FrameIdentity, FrameSession, Geometry,
    ImageId, LensVignetting, PostCropVignette, PresenceControls, ProcessVersion,
    SharpeningControls, SpatialLook, SpatialPreview, TemperatureTint, ToneAdjustments, Vignettes,
    WhiteBalance,
};
use preview_service::develop::{
    ComposeOutcome, ComposeReport, ComposedFrame, DevelopConfig, DevelopView, FilmMargin,
    FrameMode, GPU_CACHE_BYTES,
};
use viewport_renderer::{
    ClippingOverlay, ComposeView, DrawPlacement, ReferencePlane, TiledCompositor,
    compose_reference, pack_rgba16f,
};

const VIEWPORT: (u32, u32) = (1200, 800);
const DEADLINE: Duration = Duration::from_secs(180);

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw")
        .join(name)
}

fn compositor() -> Option<Arc<TiledCompositor>> {
    compositor_within(None)
}

/// A compositor whose device allows 2D textures up to `max_texture` pixels
/// (the adapter's limit if `None`).
fn compositor_within(max_texture: Option<u32>) -> Option<Arc<TiledCompositor>> {
    let (device, queue) = pollster::block_on(async {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::PRIMARY | wgpu::Backends::GL;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            })
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("develop view test"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits {
                    max_texture_dimension_2d: max_texture
                        .unwrap_or(u32::MAX)
                        .min(adapter.limits().max_texture_dimension_2d),
                    ..adapter.limits()
                },
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            })
            .await
            .ok()
    })?;
    Some(Arc::new(
        TiledCompositor::new(device, queue).expect("compositor"),
    ))
}

/// A Develop view plus the #38 edit session that admits its frames.
struct Harness {
    view: DevelopView,
    session: FrameSession,
    identity: Option<FrameIdentity>,
}

impl Harness {
    fn open(name: &str, gpu_cache_bytes: u64) -> Option<Self> {
        Self::open_with(name, gpu_cache_bytes, ProcessVersion::LATEST)
    }

    fn open_with(name: &str, gpu_cache_bytes: u64, process: ProcessVersion) -> Option<Self> {
        Self::open_on(compositor()?, name, gpu_cache_bytes, process)
    }

    fn open_on(
        compositor: Arc<TiledCompositor>,
        name: &str,
        gpu_cache_bytes: u64,
        process: ProcessVersion,
    ) -> Option<Self> {
        Self::open_configured(
            compositor,
            name,
            gpu_cache_bytes,
            process,
            DevelopConfig::default(),
        )
    }

    fn open_configured(
        compositor: Arc<TiledCompositor>,
        name: &str,
        gpu_cache_bytes: u64,
        process: ProcessVersion,
        config: DevelopConfig,
    ) -> Option<Self> {
        let edits = EditParameters::with_process(process, ExposureEv::new(0.0).unwrap());
        let mut view = DevelopView::open(
            fixture(name),
            SourceId(1),
            compositor,
            config,
            gpu_cache_bytes,
            edits,
        )
        .expect("start develop view");
        view.set_viewport(VIEWPORT.0, VIEWPORT.1);
        Some(Self {
            view,
            session: FrameSession::with_edits(ImageId::new(1), edits),
            identity: None,
        })
    }

    fn output() -> Dimensions {
        Dimensions::new(VIEWPORT.0, VIEWPORT.1).unwrap()
    }

    /// Pumps until the image is opened and registers it with the session.
    fn wait_opened(&mut self) {
        let started = Instant::now();
        while self.view.opened().is_none() {
            assert!(started.elapsed() < DEADLINE, "open timed out");
            let pumped = self.view.pump_wait(Duration::from_millis(50));
            assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
        }
        let (width, height) = self.view.opened().unwrap().pyramid.developed_size();
        let request = self
            .session
            .source_ready(Dimensions::new(width, height).unwrap(), Self::output())
            .unwrap();
        self.identity = Some(request.identity());
    }

    fn set_exposure(&mut self, stops: f32) {
        let edits =
            EditParameters::with_process(self.view.process(), ExposureEv::new(stops).unwrap());
        self.set_edits(edits);
    }

    fn set_edits(&mut self, edits: EditParameters) {
        if let Some(request) = self.session.change_edits(edits, Self::output()).unwrap() {
            self.identity = Some(request.identity());
        }
        self.view.set_edits(edits);
    }

    fn set_geometry(&mut self, geometry: Geometry) {
        let edits =
            EditParameters::with_process(self.view.process(), ExposureEv::new(0.0).unwrap())
                .with_geometry(geometry);
        if let Some(request) = self.session.change_edits(edits, Self::output()).unwrap() {
            self.identity = Some(request.identity());
        }
        self.view.set_edits(edits);
    }

    fn compose(&mut self) -> Result<ComposedFrame, ComposeOutcome> {
        let identity = self.identity.expect("opened");
        let session = &self.session;
        self.view
            .compose_readable(identity, |candidate| session.admit(candidate))
            .expect("compose")
    }

    /// Pumps and composes until a frame passes.
    fn first_frame(&mut self) -> ComposedFrame {
        self.wait_opened();
        let started = Instant::now();
        loop {
            assert!(started.elapsed() < DEADLINE, "first frame timed out");
            match self.compose() {
                Ok(frame) => return frame,
                Err(ComposeOutcome::NotReady) => {
                    let pumped = self.view.pump_wait(Duration::from_millis(50));
                    assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
                }
                Err(other) => panic!("unexpected {other:?}"),
            }
        }
    }

    /// Whether the develop service is idle: the open thread has binned
    /// every plane (the fit plane can still be binning after a 100 % view
    /// settles) and no tile is queued or developing, wanted or not (a tile
    /// that stopped being wanted still finishes). Its source-run count
    /// cannot change until something new is requested (#261). Read before a
    /// pump, everything the service sent is drained by that pump.
    fn service_idle(&self) -> bool {
        let finished = self.view.open_finished();
        let service = self.view.stats().service;
        finished && service.queued == 0 && service.in_flight == 0
    }

    /// Pumps and composes until every visible tile of the target level is
    /// resident at settled quality, nothing is pending and the service is
    /// idle with its events drained, so the stage counters only move for
    /// what the caller does next.
    fn settle(&mut self) -> ComposedFrame {
        let started = Instant::now();
        let mut idle = false;
        loop {
            assert!(started.elapsed() < DEADLINE, "settle timed out");
            match self.compose() {
                Ok(frame)
                    if frame.report.quality == Quality::Settled
                        && frame.report.visible_resident == frame.report.visible_tiles
                        && self.view.stats().pending == 0
                        && idle =>
                {
                    return frame;
                }
                Ok(_)
                | Err(ComposeOutcome::NotReady)
                | Err(ComposeOutcome::Rejected(PresentationRejection::DraftAfterSettled)) => {}
                Err(other) => panic!("unexpected {other:?}"),
            }
            idle = self.service_idle();
            let pumped = self.view.pump_wait(Duration::from_millis(20));
            assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
        }
    }

    /// [`Self::settle`], or `Err` with the last frame's report once the view
    /// has been settled with nothing pending but tiles missing for `stall`.
    fn settle_or_stall(&mut self, stall: Duration) -> Result<ComposedFrame, ComposeReport> {
        self.settle_or_stall_seeing(stall, &mut |_| {})
    }

    /// [`Self::settle_or_stall`], showing `seen` each frame's report.
    fn settle_or_stall_seeing(
        &mut self,
        stall: Duration,
        seen: &mut dyn FnMut(&ComposeReport),
    ) -> Result<ComposedFrame, ComposeReport> {
        let started = Instant::now();
        let mut stuck_since: Option<Instant> = None;
        let mut idle = false;
        loop {
            assert!(started.elapsed() < DEADLINE, "settle timed out");
            let composed = self.compose();
            if let Ok(frame) = &composed {
                seen(&frame.report);
            }
            match composed {
                Ok(frame)
                    if frame.report.quality == Quality::Settled
                        && self.view.stats().pending == 0
                        && idle =>
                {
                    if frame.report.visible_resident == frame.report.visible_tiles {
                        return Ok(frame);
                    }
                    let since = *stuck_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= stall {
                        return Err(frame.report);
                    }
                }
                Ok(_)
                | Err(ComposeOutcome::NotReady)
                | Err(ComposeOutcome::Rejected(PresentationRejection::DraftAfterSettled)) => {
                    stuck_since = None;
                }
                Err(other) => panic!("unexpected {other:?}"),
            }
            idle = self.service_idle();
            let pumped = self.view.pump_wait(Duration::from_millis(20));
            assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
            if pumped.tiles > 0 {
                stuck_since = None;
            }
        }
    }

    fn pixels(&self, frame: &ComposedFrame) -> Vec<u8> {
        self.view.read_frame(frame).expect("readback")
    }
}

/// One develop_region of everything the screen samples under
/// `white_balance`, through the view's process (including its spatial
/// stage, from process 6), composed on the CPU with the view's affine.
fn regional_reference(harness: &Harness, name: &str, white_balance: WhiteBalance) -> Vec<u8> {
    let process = harness.view.process();
    let stages = StageParams::from_edits(EditParameters::with_process(
        process,
        ExposureEv::new(0.0).unwrap(),
    ));
    regional_reference_with(harness, name, white_balance, stages, &[])
}

/// [`regional_reference`] under `stages`' spatial stage (with its
/// sharpening and preview), final-pass tone curve and tone controls
/// (including black & white), at exposure 0.
fn regional_reference_with(
    harness: &Harness,
    name: &str,
    white_balance: WhiteBalance,
    stages: StageParams,
    spots: &[image_domain::Spot],
) -> Vec<u8> {
    let affine = harness
        .view
        .screen_to_stored()
        .unwrap()
        .affine()
        .expect("unwarped");
    let opened = harness.view.opened().unwrap();
    let process = harness.view.process();
    let (developed_w, developed_h) = opened.pyramid.developed_size();
    let stored: Vec<(f64, f64)> = [
        (0.0, 0.0),
        (f64::from(VIEWPORT.0), 0.0),
        (0.0, f64::from(VIEWPORT.1)),
        (f64::from(VIEWPORT.0), f64::from(VIEWPORT.1)),
    ]
    .iter()
    .map(|&(x, y)| {
        (
            affine[0] * x + affine[1] * y + affine[4],
            affine[2] * x + affine[3] * y + affine[5],
        )
    })
    .collect();
    let bound = |value: f64, limit: u32| value.clamp(0.0, f64::from(limit)) as u32;
    let x0 = bound(
        stored.iter().map(|p| p.0).fold(f64::MAX, f64::min).floor() - 4.0,
        developed_w,
    );
    let y0 = bound(
        stored.iter().map(|p| p.1).fold(f64::MAX, f64::min).floor() - 4.0,
        developed_h,
    );
    let x1 = bound(
        stored.iter().map(|p| p.0).fold(f64::MIN, f64::max).ceil() + 4.0,
        developed_w,
    );
    let y1 = bound(
        stored.iter().map(|p| p.1).fold(f64::MIN, f64::max).ceil() + 4.0,
        developed_h,
    );
    let source = raw_loader::MosaicSource::for_process(
        raw_loader::RawDecoder
            .decode(fixture(name))
            .expect("decode"),
        process,
    )
    .expect("mosaic");
    // With a spatial stage, develop its reach around the region too (clamped
    // to the frame, as tile halos are) and filter on the CPU.
    // Local Texture and Clarity (#198) of the masks that reach the region.
    let fields = stages.spatial.detail_fields(
        (f64::from(developed_w), f64::from(developed_h)),
        opened.orientation,
    );
    let plane = stages.spatial.plane(
        &fields,
        [
            f64::from(x0) + 0.5,
            f64::from(y0) + 0.5,
            f64::from(x1) - 0.5,
            f64::from(y1) - 0.5,
        ],
    );
    let kernel = plane.kernel(opened.metadata.iso, 1.0);
    let reach = kernel.as_ref().map_or(0, |kernel| kernel.full_reach());
    let (ex0, ey0) = (x0.saturating_sub(reach), y0.saturating_sub(reach));
    let (ex1, ey1) = ((x1 + reach).min(developed_w), (y1 + reach).min(developed_h));
    let rect = raw_loader::PixelRect::new(ex0, ey0, ex1 - ex0, ey1 - ey0);
    let develop = |rect: raw_loader::PixelRect| {
        match source.white_balance_multipliers(white_balance) {
            Some(multipliers) => source.develop_region_with(rect, multipliers),
            None => source.develop_region(rect),
        }
        .expect("develop region")
    };
    let f16_rounded = |pixels: &[[f32; 3]]| -> Vec<[f32; 3]> {
        pixels
            .iter()
            .map(|pixel| pixel.map(|value| half::f16::from_f32(value).to_f32()))
            .collect()
    };
    let region = develop(rect);
    // The GPU stages read the f16 source planes.
    let mut rounded = f16_rounded(region.pixels());
    // Spots (#131) heal from the f16 planes around them, as developed.
    let frame = image_domain::PixelBounds {
        x0: 0,
        y0: 0,
        x1: developed_w as i32,
        y1: developed_h as i32,
    };
    let to_rect = |bounds: image_domain::PixelBounds| {
        raw_loader::PixelRect::new(
            bounds.x0 as u32,
            bounds.y0 as u32,
            bounds.width(),
            bounds.height(),
        )
    };
    for spot in spots {
        let level = spot.on_level((developed_w, developed_h), 1.0, (0.0, 0.0));
        let (dest, from) = (
            level.dest_context().intersect(&frame),
            level.source_context().intersect(&frame),
        );
        let (dest_pixels, from_pixels) = (
            f16_rounded(develop(to_rect(dest)).pixels()),
            f16_rounded(develop(to_rect(from)).pixels()),
        );
        let patch = image_domain::spot_patch(
            &level,
            &image_domain::Region {
                bounds: dest,
                pixels: &dest_pixels,
            },
            &image_domain::Region {
                bounds: from,
                pixels: &from_pixels,
            },
        );
        patch.blend_into(
            &mut rounded,
            image_domain::PixelBounds {
                x0: ex0 as i32,
                y0: ey0 as i32,
                x1: ex1 as i32,
                y1: ey1 as i32,
            },
        );
    }
    let packed = match &kernel {
        None => pack_rgba16f(&rounded),
        Some(kernel) => {
            // Clarity reads the photo's base, built from the draft level
            // under the same white balance (#128).
            let base = kernel.has_clarity().then(|| {
                let draft = opened.pyramid.draft();
                let LevelKey::Binned(factor) = draft.key else {
                    panic!("the draft is binned");
                };
                let binned = match source.white_balance_multipliers(white_balance) {
                    Some(multipliers) => source.bin_with(factor, multipliers),
                    None => source.bin(factor),
                }
                .expect("bin");
                let image = binned.image();
                let look = stages.spatial.look.expect("a look");
                ClarityLevel::from_binned(
                    image.dimensions().width(),
                    image.dimensions().height(),
                    image.pixels(),
                    factor,
                    (draft.origin.0 as u32, draft.origin.1 as u32),
                    SpatialLook::BASE_V6.sharpening.floor,
                )
                .base(look.clarity_cells_across())
            });
            let clarity = base.as_ref().map(|base| ClaritySampling {
                base,
                placement: base.placement((f64::from(ex0) + 0.5, f64::from(ey0) + 0.5), (1.0, 1.0)),
            });
            let detail = plane.detail((f64::from(ex0) + 0.5, f64::from(ey0) + 0.5), (1.0, 1.0));
            pack_rgba16f(&kernel.apply_local(
                rect.width as usize,
                rect.height as usize,
                &rounded,
                clarity,
                detail,
            ))
        }
    };
    compose_reference(
        &ComposeView {
            width: VIEWPORT.0,
            height: VIEWPORT.1,
            screen_to_stored: affine.into(),
            exposure_scale: 1.0,
            tone_curve: stages.final_pass.tone_curve,
            tone: stages.final_pass.tone,
            clip: None,
            lut: None,
            curves: None,
            grading: None,
            vignettes: harness.view.vignettes(),
            profile: None,
        },
        &[ReferencePlane {
            width: rect.width,
            height: rect.height,
            rgba16f: &packed,
            placement: DrawPlacement {
                level_scale: 1.0,
                level_origin: (0.0, 0.0),
                texel_origin: (ex0, ey0),
                core: [f64::from(x0), f64::from(y0), f64::from(x1), f64::from(y1)],
            },
            correction: None,
        }],
    )
}

fn mean_luma(rgba: &[u8]) -> f64 {
    let sum: u64 = rgba
        .chunks_exact(4)
        .map(|pixel| u64::from(pixel[0]) + u64::from(pixel[1]) + u64::from(pixel[2]))
        .sum();
    sum as f64 / (rgba.len() / 4 * 3) as f64
}

#[test]
fn opening_shows_the_binned_draft_before_any_regional_develop() {
    require_raw_fixtures!(["fujifilm-gfx-50r-iso100-compressed.raf"]);
    let Some(mut harness) =
        Harness::open("fujifilm-gfx-50r-iso100-compressed.raf", GPU_CACHE_BYTES)
    else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let frame = harness.first_frame();
    let stats = harness.view.stats();
    assert!(
        matches!(frame.report.target, LevelKey::Binned(_)),
        "{:?}",
        frame.report.target
    );
    assert_eq!(stats.service.developed_tiles, 0);
    assert_eq!(stats.runs.source, stats.service.binned_planes);
    let pixels = harness.pixels(&frame);
    assert!(mean_luma(&pixels) > 20.0, "draft is not blank");
    eprintln!(
        "GFX 50R: decode {:?}, draft ready {:?}, first frame {:?}",
        stats.service.decode, stats.service.draft_ready, stats.first_frame_after
    );
    harness.view.shutdown();
}

#[test]
fn exposure_reruns_only_the_final_pass_and_stale_frames_are_rejected() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let Some(mut harness) = Harness::open("pentax-k10d-iso100.pef", GPU_CACHE_BYTES) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    harness.view.apply_preset(ZoomPreset::Full);
    let settled = harness.settle();
    assert_eq!(settled.report.target, LevelKey::FULL);
    let before = harness.view.stats();
    let dark = mean_luma(&harness.pixels(&settled));

    let stale = harness.identity.unwrap();
    harness.set_exposure(1.0);
    let started = Instant::now();
    let brighter = harness.compose().expect("exposure frame");
    let tick = started.elapsed();
    let after = harness.view.stats();
    assert_eq!(after.runs.source, before.runs.source);
    assert_eq!(after.runs.linear, 0);
    assert!(before.runs.spatial > 0, "process 6 runs the spatial stage");
    assert_eq!(after.runs.spatial, before.runs.spatial);
    assert_eq!(after.runs.final_pass, before.runs.final_pass + 1);
    assert!(mean_luma(&harness.pixels(&brighter)) > dark + 5.0);
    eprintln!("K10D exposure tick at 100 %: {tick:?}");

    // A frame composed for the previous edit revision never reaches the
    // screen (#28 / #38 exact-current admission).
    harness.view.pan(10.0, 0.0);
    let session = &harness.session;
    let outcome = harness
        .view
        .compose(stale, |candidate| session.admit(candidate))
        .expect("compose");
    assert!(matches!(
        outcome,
        Err(ComposeOutcome::Rejected(PresentationRejection::NotCurrent(
            AdmissionError::ObsoleteRevision
        )))
    ));
    harness.view.shutdown();
}

#[test]
fn a_linear_change_reruns_the_linear_stage_once_per_plane() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let Some(mut harness) = Harness::open("pentax-k10d-iso100.pef", GPU_CACHE_BYTES) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    let settled = harness.settle();
    let before = harness.view.stats();
    let mut params = StageParams::from_edits(EditParameters::new(ExposureEv::new(0.0).unwrap()));
    params.linear = LinearParams {
        matrix: [0.6, 0.4, 0.0, 0.0, 1.0, 0.0, 0.0, 0.4, 0.6],
        ..params.linear
    };
    harness.view.set_stage_params(params);
    let mixed = harness.compose().expect("linear frame");
    let after = harness.view.stats();
    assert_eq!(after.runs.source, before.runs.source);
    assert_eq!(after.runs.linear, mixed.report.draws as u64);
    // The spatial stage follows the linear one, so it reruns too.
    assert_eq!(
        after.runs.spatial - before.runs.spatial,
        mixed.report.draws as u64
    );
    assert_ne!(harness.pixels(&mixed), harness.pixels(&settled));

    // Cached: the same linear parameters reuse the stage outputs.
    harness.view.pan(1.0, 0.0);
    harness.compose().expect("cached linear frame");
    assert_eq!(harness.view.stats().runs.linear, after.runs.linear);
    assert_eq!(harness.view.stats().runs.spatial, after.runs.spatial);
    harness.view.shutdown();
}

#[test]
fn a_white_balance_change_corrects_resident_planes_then_redevelops_them() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let name = "pentax-k10d-iso100.pef";
    let Some(mut harness) = Harness::open(name, GPU_CACHE_BYTES) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    let as_shot = harness.settle();
    let as_shot_pixels = harness.pixels(&as_shot);
    let before = harness.view.stats();

    // While the change settles the resident planes are drawn corrected and
    // nothing is redeveloped.
    let tungsten = WhiteBalance::Custom(TemperatureTint::new(3200.0, 0.0));
    let edits = EditParameters::with_process(harness.view.process(), ExposureEv::new(0.0).unwrap())
        .with_white_balance(tungsten);
    harness.set_edits(edits);
    let corrected = harness.compose().expect("corrected frame");
    assert_eq!(corrected.report.quality, Quality::Draft);
    let corrected_pixels = harness.pixels(&corrected);
    assert_ne!(corrected_pixels, as_shot_pixels);
    let stats = harness.view.stats();
    assert_eq!(stats.pending, 0, "{stats:?}");
    assert_eq!(
        (stats.service.binned_planes, stats.service.developed_tiles),
        (before.service.binned_planes, before.service.developed_tiles),
        "{stats:?}"
    );

    // Once settled the planes are redeveloped under the new white balance;
    // the correction was close (it is exact except where highlight
    // reconstruction touched a pixel).
    let settled = harness.settle();
    let settled_pixels = harness.pixels(&settled);
    let mean_difference = corrected_pixels
        .iter()
        .zip(&settled_pixels)
        .map(|(a, b)| f64::from(a.abs_diff(*b)))
        .sum::<f64>()
        / settled_pixels.len() as f64;
    assert!(mean_difference < 1.0, "mean difference {mean_difference}");
    assert_ne!(settled_pixels, as_shot_pixels);

    // At 100 % the tiles match one regional develop under the same white
    // balance.
    harness.view.toggle_at((300.0, 500.0));
    let frame = harness.settle();
    assert_eq!(frame.report.target, LevelKey::FULL);
    let composed = harness.pixels(&frame);
    let reference = regional_reference(&harness, name, tungsten);
    let worst = composed
        .iter()
        .zip(&reference)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(
        worst <= 1,
        "tiles differ from one regional develop by {worst}"
    );
    harness.view.shutdown();
}

/// #115: after a white balance change on a settled view, every visible
/// tile is developed again. Stage outputs of earlier white balances used to
/// stay protected while their tiles were visible, filling the GPU budget
/// until a new tile was refused and never requested again; the view then
/// reported Settled with nothing pending and tiles missing.
#[test]
fn every_white_balance_change_redevelops_every_visible_tile() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let name = "pentax-k10d-iso100.pef";
    let Some(mut harness) = Harness::open(name, GPU_CACHE_BYTES) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    // At 2560x1600 the K10D's Fit is its full-size level: 48 tiles.
    harness.view.set_viewport(2560, 1600);
    harness.first_frame();
    let frame = harness.settle();
    assert_eq!(frame.report.target, LevelKey::FULL);
    assert!(frame.report.visible_tiles > 1, "{:?}", frame.report);
    for step in 0..8 {
        // A drag of a few ticks, then one settle, as in the app.
        for tick in 0..3 {
            let kelvin = 3000.0 + 400.0 * step as f32 + 50.0 * tick as f32;
            let edits =
                EditParameters::with_process(harness.view.process(), ExposureEv::new(0.0).unwrap())
                    .with_white_balance(WhiteBalance::Custom(TemperatureTint::new(kelvin, 0.0)));
            harness.set_edits(edits);
            let _ = harness.compose();
        }
        let frame = harness
            .settle_or_stall(Duration::from_secs(3))
            .unwrap_or_else(|report| {
                panic!(
                    "white balance change {step}: settled with {} of {} visible tiles; {:?}",
                    report.visible_resident,
                    report.visible_tiles,
                    harness.view.stats()
                )
            });
        assert_eq!(frame.report.target, LevelKey::FULL);
    }
    let stats = harness.view.stats();
    assert_eq!(stats.gpu.refused, 0, "{stats:?}");
    assert!(stats.gpu.bytes <= GPU_CACHE_BYTES);
    // Each developed plane is filtered about once: refused outputs used to
    // be filtered again on every frame (5049 runs for 200 planes).
    assert!(
        stats.runs.spatial <= stats.runs.source + 48,
        "{:?}",
        stats.runs
    );
    harness.view.shutdown();
}

#[test]
fn the_eyedropper_neutralises_the_picked_area() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let name = "pentax-k10d-iso100.pef";
    let Some(mut harness) = Harness::open(name, GPU_CACHE_BYTES) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    // Fit and 100 %: the patch follows the zoom.
    let source = raw_loader::MosaicSource::new(
        raw_loader::RawDecoder
            .decode(fixture(name))
            .expect("decode"),
    )
    .expect("mosaic");
    let mut checked = 0;
    for zoomed in [false, true] {
        if zoomed {
            harness.view.toggle_at((600.0, 400.0));
        }
        for point in [
            (600.0, 400.0),
            (300.0, 300.0),
            (900.0, 500.0),
            (500.0, 600.0),
        ] {
            let pick = match harness.view.pick_white_balance(point) {
                Ok(pick) if pick.patch.clipped == 0 => pick,
                Ok(_) | Err(preview_service::develop::PickError::Clipped) => continue,
                Err(error) => panic!("{error}"),
            };
            let side = pick.region.width;
            if zoomed {
                assert!(
                    side <= 2 * preview_service::develop::PICK_RADIUS_MIN + 1 + 2,
                    "{side}"
                );
            } else {
                assert!(
                    side > 2 * preview_service::develop::PICK_RADIUS_MIN + 1,
                    "{side}"
                );
            }
            // Developing the patch under the picked (rounded) values makes
            // it neutral.
            let custom = image_domain::TemperatureTint::new(
                pick.values.temperature_k.round(),
                pick.values.tint.round(),
            );
            let multipliers = harness
                .view
                .camera_white_balance()
                .unwrap()
                .multipliers_for(custom.chromaticity());
            let region = source
                .develop_region_with(pick.region, multipliers)
                .expect("develop");
            let mut sum = [0.0_f64; 3];
            for pixel in region.pixels() {
                for (total, value) in sum.iter_mut().zip(pixel) {
                    *total += f64::from(*value);
                }
            }
            let (red, blue) = (sum[0] / sum[1], sum[2] / sum[1]);
            assert!(
                (red - 1.0).abs() < 0.01 && (blue - 1.0).abs() < 0.01,
                "{point:?} {:?} → r/g {red} b/g {blue}",
                pick.values
            );
            checked += 1;
        }
    }
    assert!(checked >= 2, "only {checked} unclipped picks");
    harness.view.toggle_at((600.0, 400.0));
    assert!(matches!(
        harness.view.pick_white_balance((-50.0, -50.0)),
        Err(preview_service::develop::PickError::OutsideImage)
    ));
    harness.view.shutdown();
}

/// The Tone Curve's target adjustment tool (#248) reads the tone an area
/// enters the curve with: close to what the screen shows there without a
/// curve, and unchanged by one.
#[test]
fn the_tone_pick_reads_the_values_entering_the_curve() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let name = "pentax-k10d-iso100.pef";
    let Some(mut harness) = Harness::open(name, GPU_CACHE_BYTES) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    let shown = harness.settle();
    let pixels = harness.pixels(&shown);
    let points = [
        (600.0, 400.0),
        (300.0, 300.0),
        (900.0, 500.0),
        (500.0, 600.0),
    ];
    let mut picked = Vec::new();
    for point in points {
        let tone = harness.view.pick_tone(point).expect("on the photo");
        assert!(
            tone.iter().all(|value| (0.0..=1.0).contains(value)),
            "{tone:?}"
        );
        // The screen's mean over a few pixels around the point.
        let (cx, cy) = (point.0 as usize, point.1 as usize);
        let mut sum = [0.0_f64; 3];
        let mut count = 0.0;
        for y in cy - 2..=cy + 2 {
            for x in cx - 2..=cx + 2 {
                let at = (y * VIEWPORT.0 as usize + x) * 4;
                for (total, value) in sum.iter_mut().zip(&pixels[at..at + 3]) {
                    *total += f64::from(*value) / 255.0;
                }
                count += 1.0;
            }
        }
        let screen = sum.map(|total| total / count);
        for (tone, screen) in tone.iter().zip(screen) {
            assert!(
                (f64::from(*tone) - screen).abs() < 0.08,
                "{point:?}: picked {tone:?}, shown {screen:?}"
            );
        }
        picked.push(tone);
    }
    let curves = image_domain::ToneCurves {
        point: image_domain::PointCurve::new(&[[0, 0], [128, 200], [255, 255]]).unwrap(),
        ..image_domain::ToneCurves::IDENTITY
    };
    harness.set_edits(
        EditParameters::with_process(harness.view.process(), ExposureEv::new(0.0).unwrap())
            .with_curves(curves),
    );
    for (point, before) in points.into_iter().zip(&picked) {
        assert_eq!(harness.view.pick_tone(point).expect("picked"), *before);
    }
    assert!(matches!(
        harness.view.pick_tone((-50.0, -50.0)),
        Err(preview_service::develop::PickError::OutsideImage)
    ));
    harness.view.shutdown();
}

#[test]
fn full_zoom_tiles_match_one_regional_develop_and_stay_in_budget() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    // Small enough that panning evicts tiles; each tile keeps its source
    // and spatial planes resident.
    let budget = 96 * 1024 * 1024;
    let process = ProcessVersion::V6;
    let Some(mut harness) = Harness::open_with("pentax-k10d-iso100.pef", budget, process) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    // Click-to-zoom anchored off-centre.
    harness.view.toggle_at((300.0, 500.0));
    let frame = harness.settle();
    assert_eq!(frame.report.target, LevelKey::FULL);
    let composed = harness.pixels(&frame);

    let reference = regional_reference(&harness, "pentax-k10d-iso100.pef", WhiteBalance::AsShot);
    let worst = composed
        .iter()
        .zip(&reference)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(
        worst <= 1,
        "tiles differ from one regional develop by {worst}"
    );

    // Pan across the frame: the GPU cache never exceeds its budget.
    for _ in 0..6 {
        harness.view.pan(-900.0, -300.0);
        harness.settle();
        let gpu = harness.view.stats().gpu;
        assert!(gpu.bytes <= budget && gpu.high_water <= budget, "{gpu:?}");
    }
    let stats = harness.view.stats();
    assert!(stats.gpu.evictions > 0, "{:?}", stats.gpu);
    assert!(stats.service.binned_planes <= 2, "{:?}", stats.service);
    eprintln!("K10D 100 % pan: {stats:?}");
    harness.view.shutdown();
}

/// A sharpening slider (#127) reruns only the spatial stage, and the
/// sharpened, masked and mask-preview frames match one CPU develop of the
/// region within a code.
#[test]
fn sharpening_reruns_only_the_spatial_stage_and_matches_the_cpu_twin() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let process = ProcessVersion::V6;
    let name = "pentax-k10d-iso100.pef";
    let Some(mut harness) = Harness::open_with(name, GPU_CACHE_BYTES, process) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    harness.view.toggle_at((600.0, 400.0));
    let plain = harness.settle();
    assert_eq!(plain.report.target, LevelKey::FULL);
    let plain = harness.pixels(&plain);
    let neutral = EditParameters::with_process(process, ExposureEv::new(0.0).unwrap());
    let check = |harness: &mut Harness, edits: EditParameters, preview, what: &str| {
        let before = harness.view.stats().runs;
        harness.set_edits(edits);
        harness.view.set_detail_preview(preview);
        let frame = harness.compose().expect("frame");
        let after = harness.view.stats().runs;
        assert_eq!(after.source, before.source, "{what}: no source rerun");
        assert_eq!(after.linear, before.linear, "{what}: no linear rerun");
        assert_eq!(
            after.spatial - before.spatial,
            frame.report.draws as u64,
            "{what}: the spatial stage reruns once per plane"
        );
        let composed = harness.pixels(&frame);
        let stages = StageParams::from_edits(edits).with_preview(preview);
        let reference = regional_reference_with(harness, name, WhiteBalance::AsShot, stages, &[]);
        let worst = composed
            .iter()
            .zip(&reference)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 1, "{what}: differs from the CPU twin by {worst}");
        composed
    };
    let strong = neutral.with_sharpening(SharpeningControls {
        amount: 150.0,
        ..SharpeningControls::DEFAULT
    });
    let sharpened = check(&mut harness, strong, SpatialPreview::Off, "Amount 150");
    assert_ne!(sharpened, plain);
    let masked = neutral.with_sharpening(SharpeningControls {
        amount: 150.0,
        masking: 80.0,
        ..SharpeningControls::DEFAULT
    });
    let masked_frame = check(&mut harness, masked, SpatialPreview::Off, "Masking 80");
    assert_ne!(masked_frame, sharpened);
    let mask = check(&mut harness, masked, SpatialPreview::Mask, "mask preview");
    assert!(
        mask.chunks_exact(4)
            .all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2]),
        "the mask preview is grey"
    );
    let detail = check(
        &mut harness,
        masked,
        SpatialPreview::Detail,
        "detail preview",
    );
    assert_ne!(detail, mask);
    // Back to the image: the cached stage outputs are reused.
    harness.view.set_detail_preview(SpatialPreview::Off);
    let runs = harness.view.stats().runs;
    let again = harness.compose().expect("frame");
    assert_eq!(harness.view.stats().runs.spatial, runs.spatial, "cached");
    assert_eq!(harness.pixels(&again), masked_frame);
    // Lens ▸ Defringe (#173) is the stage's pre-pass: its wider reach
    // stays inside the tiles' halo, so the tiles still match one regional
    // develop.
    let defringed = strong.with_defringe(image_domain::DefringeControls {
        purple_amount: 20.0,
        green_amount: 20.0,
        ..image_domain::DefringeControls::OFF
    });
    let defringed = check(&mut harness, defringed, SpatialPreview::Off, "Defringe 20");
    assert_ne!(defringed, sharpened);
    harness.view.shutdown();
}

/// Texture and Clarity (#128) rerun only the spatial stage, Clarity reading
/// the photo's base that came with the draft, and every frame matches one
/// CPU develop of the region within a code.
#[test]
fn texture_and_clarity_rerun_only_the_spatial_stage_and_match_the_cpu_twin() {
    presence_reruns_only_the_spatial_stage(ProcessVersion::V6);
}

/// Process 9's Texture and Clarity (#172), with their coarse moments on
/// cells (#152) and Texture ▸ Threshold and Clarity ▸ Size, do the same:
/// a Size reads a base of its own, built from the draft's level.
#[test]
fn process_nine_presence_reruns_only_the_spatial_stage_and_matches_the_cpu_twin() {
    presence_reruns_only_the_spatial_stage(ProcessVersion::V9);
}

/// A Texture ▸ Threshold and Clarity ▸ Size stored under process 7 (#172,
/// pasted from a process 9 photo) change the edits but none of the stages:
/// the view still composes the new revision, at once and from the resident
/// planes, so it settles instead of waiting for a frame that never comes.
#[test]
fn an_edit_the_process_ignores_still_presents_its_revision() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let Some(mut harness) = Harness::open_with(
        "pentax-k10d-iso100.pef",
        GPU_CACHE_BYTES,
        ProcessVersion::V7,
    ) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let presence = |texture_threshold, clarity_size| {
        EditParameters::with_process(ProcessVersion::V7, ExposureEv::new(0.0).unwrap())
            .with_presence(PresenceControls {
                texture: 60.0,
                clarity: 50.0,
                texture_threshold,
                clarity_size,
            })
    };
    harness.set_edits(presence(50.0, 50.0));
    harness.first_frame();
    let plain = harness.settle();
    let plain_identity = harness.identity;
    let plain = harness.pixels(&plain);
    assert!(!harness.view.needs_compose(Instant::now()));
    let ignored = presence(100.0, 90.0);
    assert_eq!(
        StageParams::from_edits(ignored),
        StageParams::from_edits(presence(50.0, 50.0))
    );
    let before = harness.view.stats().runs;
    harness.set_edits(ignored);
    assert_ne!(harness.identity, plain_identity, "a new revision");
    assert!(
        harness.view.needs_compose(Instant::now()),
        "the new revision is composed"
    );
    let frame = harness.settle();
    let after = harness.view.stats().runs;
    assert_eq!(
        (after.source, after.linear, after.spatial),
        (before.source, before.linear, before.spatial),
        "only the final pass reruns"
    );
    assert_eq!(harness.pixels(&frame), plain);
    assert!(!harness.view.needs_compose(Instant::now()));
    harness.view.shutdown();
}

fn presence_reruns_only_the_spatial_stage(process: ProcessVersion) {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let name = "pentax-k10d-iso100.pef";
    let Some(mut harness) = Harness::open_with(name, GPU_CACHE_BYTES, process) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    harness.view.toggle_at((600.0, 400.0));
    let plain = harness.settle();
    assert_eq!(plain.report.target, LevelKey::FULL);
    let plain = harness.pixels(&plain);
    let neutral = EditParameters::with_process(process, ExposureEv::new(0.0).unwrap());
    let check = |harness: &mut Harness, edits: EditParameters, preview, what: &str| {
        let before = harness.view.stats().runs;
        harness.set_edits(edits);
        harness.view.set_detail_preview(preview);
        let frame = harness.compose().expect("frame");
        let after = harness.view.stats().runs;
        assert_eq!(after.source, before.source, "{what}: no source rerun");
        assert_eq!(after.linear, before.linear, "{what}: no linear rerun");
        assert_eq!(
            after.spatial - before.spatial,
            frame.report.draws as u64,
            "{what}: the spatial stage reruns once per plane"
        );
        let composed = harness.pixels(&frame);
        let stages = StageParams::from_edits(edits).with_preview(preview);
        let reference = regional_reference_with(harness, name, WhiteBalance::AsShot, stages, &[]);
        let worst = composed
            .iter()
            .zip(&reference)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 1, "{what}: differs from the CPU twin by {worst}");
        composed
    };
    let presence = |texture, clarity| {
        neutral.with_presence(PresenceControls {
            texture,
            clarity,
            ..PresenceControls::DEFAULT
        })
    };
    let texture = check(
        &mut harness,
        presence(80.0, 0.0),
        SpatialPreview::Off,
        "Texture 80",
    );
    assert_ne!(texture, plain);
    let smooth = check(
        &mut harness,
        presence(-80.0, 0.0),
        SpatialPreview::Off,
        "Texture -80",
    );
    assert_ne!(smooth, texture);
    let clarity = check(
        &mut harness,
        presence(0.0, 80.0),
        SpatialPreview::Off,
        "Clarity 80",
    );
    assert_ne!(clarity, plain);
    let soft = check(
        &mut harness,
        presence(0.0, -80.0),
        SpatialPreview::Off,
        "Clarity -80",
    );
    assert_ne!(soft, clarity);
    // Each moves a good part of the frame, not just a few edges.
    for (what, frame) in [
        ("Texture", &texture),
        ("negative Texture", &smooth),
        ("Clarity", &clarity),
        ("negative Clarity", &soft),
    ] {
        let moved = frame
            .iter()
            .zip(&plain)
            .filter(|(a, b)| a.abs_diff(**b) > 2)
            .count();
        assert!(moved * 10 > plain.len(), "{what} moved {moved} channels");
    }
    let both = presence(50.0, 60.0).with_sharpening(SharpeningControls {
        amount: 120.0,
        masking: 40.0,
        ..SharpeningControls::DEFAULT
    });
    let all_three = check(&mut harness, both, SpatialPreview::Off, "all three");
    check(&mut harness, both, SpatialPreview::Detail, "detail preview");
    if process.has_presence_controls() {
        let detail = |texture_threshold, clarity_size| {
            both.with_presence(PresenceControls {
                texture: 50.0,
                clarity: 60.0,
                texture_threshold,
                clarity_size,
            })
        };
        for (threshold, size) in [(0.0, 50.0), (100.0, 50.0), (50.0, 0.0), (50.0, 100.0)] {
            let what = format!("Threshold {threshold} Size {size}");
            let frame = check(
                &mut harness,
                detail(threshold, size),
                SpatialPreview::Off,
                &what,
            );
            assert_ne!(frame, all_three, "{what} changes the frame");
        }
    }
    // Back to the defaults: exactly the plain frame.
    harness.view.set_detail_preview(SpatialPreview::Off);
    harness.set_edits(neutral);
    let again = harness.compose().expect("frame");
    assert_eq!(harness.pixels(&again), plain);
    harness.view.shutdown();
}

/// Black & white (#130) is final-pass only: a mix drag reruns no source,
/// linear or spatial stage, and every frame matches the CPU twin.
#[test]
fn black_white_reruns_only_the_final_pass_and_matches_the_cpu_twin() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let process = ProcessVersion::LATEST;
    let name = "pentax-k10d-iso100.pef";
    let Some(mut harness) = Harness::open_with(name, GPU_CACHE_BYTES, process) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    harness.view.toggle_at((600.0, 400.0));
    let colour = harness.settle();
    assert_eq!(colour.report.target, LevelKey::FULL);
    let colour = harness.pixels(&colour);
    let neutral = EditParameters::with_process(process, ExposureEv::new(0.0).unwrap());
    let check = |harness: &mut Harness, black_white: BlackWhite, what: &str| {
        let before = harness.view.stats().runs;
        let edits = neutral.with_tone(ToneAdjustments {
            black_white,
            ..ToneAdjustments::IDENTITY
        });
        harness.set_edits(edits);
        let frame = harness.compose().expect("frame");
        let after = harness.view.stats().runs;
        assert_eq!(after.source, before.source, "{what}: no source rerun");
        assert_eq!(after.linear, before.linear, "{what}: no linear rerun");
        assert_eq!(after.spatial, before.spatial, "{what}: no spatial rerun");
        assert_eq!(
            after.final_pass,
            before.final_pass + 1,
            "{what}: one final pass"
        );
        let composed = harness.pixels(&frame);
        let reference = regional_reference_with(
            harness,
            name,
            WhiteBalance::AsShot,
            StageParams::from_edits(edits),
            &[],
        );
        let worst = composed
            .iter()
            .zip(&reference)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 1, "{what}: differs from the CPU twin by {worst}");
        composed
    };
    let grey = check(&mut harness, BlackWhite::NEUTRAL, "neutral");
    assert_ne!(grey, colour);
    assert!(
        grey.chunks_exact(4)
            .all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2]),
        "black and white is grey"
    );
    // A Red-slider drag: each tick is one final pass.
    let mut previous = grey;
    for red in [20.0, 45.0, 70.0, 100.0] {
        let mut black_white = BlackWhite::NEUTRAL;
        black_white.mix[0] = red;
        let frame = check(&mut harness, black_white, &format!("red {red}"));
        assert_ne!(frame, previous, "red {red} changes the frame");
        previous = frame;
    }
    for filter in BlackWhiteFilter::ALL {
        check(&mut harness, filter.black_white(), filter.label());
    }
    // Back to colour: the same final pass as before.
    let back = check(&mut harness, BlackWhite::OFF, "off");
    assert_eq!(back, colour);
    harness.view.shutdown();
}

/// Lens ▸ Vignetting and Effects ▸ Vignette (#189) are final-pass-only: a
/// drag tick of either, or of their falloff views, reruns no stage, and the
/// frame matches the CPU twin.
#[test]
fn vignetting_reruns_only_the_final_pass_and_matches_the_cpu_twin() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let process = ProcessVersion::LATEST;
    assert!(process.has_lens_vignetting());
    let name = "pentax-k10d-iso100.pef";
    let Some(mut harness) = Harness::open_with(name, GPU_CACHE_BYTES, process) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    harness.view.toggle_at((600.0, 400.0));
    let plain = harness.settle();
    let plain = harness.pixels(&plain);
    assert_eq!(harness.view.vignettes(), Vignettes::OFF);
    let neutral = EditParameters::with_process(process, ExposureEv::new(0.0).unwrap());
    let check = |harness: &mut Harness, edits: EditParameters, what: &str| {
        let before = harness.view.stats().runs;
        harness.set_edits(edits);
        let frame = harness.compose().expect("frame");
        let after = harness.view.stats().runs;
        assert_eq!(after.source, before.source, "{what}: no source rerun");
        assert_eq!(after.linear, before.linear, "{what}: no linear rerun");
        assert_eq!(after.spatial, before.spatial, "{what}: no spatial rerun");
        assert_eq!(
            after.final_pass,
            before.final_pass + 1,
            "{what}: one final pass"
        );
        let composed = harness.pixels(&frame);
        let reference = regional_reference_with(
            harness,
            name,
            WhiteBalance::AsShot,
            StageParams::from_edits(edits),
            &[],
        );
        let worst = composed
            .iter()
            .zip(&reference)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 1, "{what}: differs from the CPU twin by {worst}");
        composed
    };
    let mut previous = plain.clone();
    for amount in [25.0, 50.0, 100.0, -60.0] {
        let edits = neutral.with_lens_vignetting(LensVignetting {
            amount,
            hardness: 30.0,
            ..LensVignetting::OFF
        });
        let frame = check(&mut harness, edits, &format!("lens {amount}"));
        assert_ne!(frame, previous, "lens {amount} changes the frame");
        previous = frame;
    }
    let lens = LensVignetting {
        amount: 40.0,
        offset_x: 20.0,
        ..LensVignetting::OFF
    };
    for amount in [-30.0, -80.0, 50.0] {
        let edits = neutral
            .with_lens_vignetting(lens)
            .with_post_crop_vignette(PostCropVignette {
                amount,
                midpoint: 0.0,
                feather: 100.0,
                highlights: 40.0,
                ..PostCropVignette::OFF
            });
        let frame = check(&mut harness, edits, &format!("vignette {amount}"));
        assert_ne!(frame, previous, "vignette {amount} changes the frame");
        previous = frame;
    }
    // The falloff views show greys, at any amount, and rerun nothing but
    // the final pass.
    let neutral_frame = check(&mut harness, neutral, "off");
    assert_eq!(neutral_frame, plain);
    for preview in [FalloffPreview::Lens, FalloffPreview::Vignette] {
        let before = harness.view.stats().runs;
        harness.view.set_falloff_preview(preview);
        assert_eq!(harness.view.falloff_preview(), preview);
        let frame = harness.compose().expect("frame");
        let after = harness.view.stats().runs;
        assert_eq!(after.spatial, before.spatial);
        assert_eq!(after.final_pass, before.final_pass + 1);
        let grey = harness.pixels(&frame);
        assert!(
            grey.chunks_exact(4)
                .all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2]),
            "{preview:?} is grey"
        );
        assert_ne!(grey, plain);
    }
    harness.view.set_falloff_preview(FalloffPreview::Off);
    let frame = harness.compose().expect("frame");
    assert_eq!(harness.pixels(&frame), plain);
    harness.view.shutdown();
}

/// Process 10 (#189) without a vignetting amount composes process 9's
/// bytes on the GPU, 1:1 and fitted, through process 9's fused Presence
/// passes (#184): Texture, Clarity, Threshold, Size and masked sharpening
/// on, with Lens ▸ Vignetting's shape controls moved but no amount.
#[test]
fn process_ten_at_zero_composes_process_nine_bytes_with_presence_on() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let name = "pentax-k10d-iso100.pef";
    let frames = |process: ProcessVersion| -> Option<Vec<Vec<u8>>> {
        let mut harness = Harness::open_with(name, GPU_CACHE_BYTES, process)?;
        harness.first_frame();
        let edits = EditParameters::with_process(process, ExposureEv::new(0.3).unwrap())
            .with_presence(PresenceControls {
                texture: 50.0,
                clarity: 60.0,
                texture_threshold: 30.0,
                clarity_size: 70.0,
            })
            .with_sharpening(SharpeningControls {
                amount: 120.0,
                masking: 40.0,
                ..SharpeningControls::DEFAULT
            })
            .with_lens_vignetting(LensVignetting {
                midpoint: 20.0,
                hardness: 80.0,
                roundness: 0.0,
                offset_x: 30.0,
                ..LensVignetting::OFF
            });
        harness.set_edits(edits);
        let fitted = harness.settle();
        let fitted = harness.pixels(&fitted);
        harness.view.toggle_at((600.0, 400.0));
        let full = harness.settle();
        assert_eq!(full.report.target, LevelKey::FULL);
        let full = harness.pixels(&full);
        harness.view.shutdown();
        Some(vec![fitted, full])
    };
    let Some(nine) = frames(ProcessVersion::V9) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let ten = frames(ProcessVersion::V10).expect("a GPU adapter");
    assert!(ten[0] == nine[0], "fitted frames differ");
    assert!(ten[1] == nine[1], "1:1 frames differ");
}

/// Process 11 (#176) at base ISO composes process 10's bytes on the GPU,
/// 1:1 and fitted, with Presence and Masking on.
#[test]
fn process_eleven_at_base_iso_composes_process_ten_bytes() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let name = "pentax-k10d-iso100.pef";
    let frames = |process: ProcessVersion| -> Option<Vec<Vec<u8>>> {
        let mut harness = Harness::open_with(name, GPU_CACHE_BYTES, process)?;
        harness.first_frame();
        let edits = EditParameters::with_process(process, ExposureEv::new(0.3).unwrap())
            .with_presence(PresenceControls {
                texture: 50.0,
                clarity: 60.0,
                texture_threshold: 30.0,
                clarity_size: 70.0,
            })
            .with_sharpening(SharpeningControls {
                amount: 120.0,
                masking: 40.0,
                ..SharpeningControls::DEFAULT
            });
        harness.set_edits(edits);
        let fitted = harness.settle();
        let fitted = harness.pixels(&fitted);
        harness.view.toggle_at((600.0, 400.0));
        let full = harness.settle();
        assert_eq!(full.report.target, LevelKey::FULL);
        let full = harness.pixels(&full);
        harness.view.shutdown();
        Some(vec![fitted, full])
    };
    let Some(ten) = frames(ProcessVersion::V10) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let eleven = frames(ProcessVersion::V11).expect("a GPU adapter");
    assert!(eleven[0] == ten[0], "fitted frames differ");
    assert!(eleven[1] == ten[1], "1:1 frames differ");
}

/// Above base ISO, process 11's default sharpening (#176) masks itself
/// against the noise: at 1:1 on the ISO 500 X-Pro2, the frame differs from
/// process 10's (fitted, the level is too coarse to sharpen), rerunning only the spatial stage between the
/// image and the mask preview, which shows the automatic mask with Masking
/// at 0. (The kernels' CPU twin is checked in viewport-renderer's tests;
/// this photo's lens correction warps it past `regional_reference`.)
#[test]
fn process_eleven_masks_default_sharpening_above_base_iso() {
    require_raw_fixtures!(["fujifilm-x-pro2-iso500-compressed.raf"]);
    let name = "fujifilm-x-pro2-iso500-compressed.raf";
    let frames = |process: ProcessVersion| -> Option<Vec<Vec<u8>>> {
        let mut harness = Harness::open_with(name, GPU_CACHE_BYTES, process)?;
        harness.first_frame();
        harness.settle();
        harness.view.toggle_at((600.0, 400.0));
        let full = harness.settle();
        assert_eq!(full.report.target, LevelKey::FULL);
        let full = harness.pixels(&full);
        let before = harness.view.stats().runs;
        harness.view.set_detail_preview(SpatialPreview::Mask);
        let frame = harness.compose().expect("frame");
        let after = harness.view.stats().runs;
        assert_eq!(
            (after.source, after.linear),
            (before.source, before.linear),
            "only the spatial stage reruns"
        );
        let mask = harness.pixels(&frame);
        assert!(
            mask.chunks_exact(4)
                .all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2]),
            "the mask preview is grey"
        );
        harness.view.shutdown();
        Some(vec![full, mask])
    };
    let Some(ten) = frames(ProcessVersion::V10) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let eleven = frames(ProcessVersion::V11).expect("a GPU adapter");
    assert!(eleven[0] != ten[0], "process 11 sharpens 1:1 differently");
    let distinct = |mask: &[u8]| {
        let mut values: Vec<u8> = mask.chunks_exact(4).map(|pixel| pixel[0]).collect();
        values.sort_unstable();
        values.dedup();
        values.len()
    };
    assert_eq!(distinct(&ten[1]), 1, "process 10 at Masking 0 has no mask");
    assert!(
        distinct(&eleven[1]) > 16,
        "process 11 shows its automatic mask"
    );
}

/// A slider or pan drag shows GPU frames only: nothing is read back to the
/// CPU, frames come from the bounded pool, and after release the settled
/// frame replaces the drafts (#25, #28).
#[test]
fn a_drag_never_reads_back_and_settles_after_release() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let Some(mut harness) = Harness::open("pentax-k10d-iso100.pef", GPU_CACHE_BYTES) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    harness.view.apply_preset(ZoomPreset::Half);
    harness.settle();
    let before = harness.view.stats();
    let mut qualities = Vec::new();
    let mut tick = |harness: &mut Harness| {
        let identity = harness.identity.unwrap();
        let session = &harness.session;
        // `compose`, as the app does: a frame that cannot be read back.
        match harness
            .view
            .compose(identity, |candidate| session.admit(candidate))
            .expect("compose")
        {
            Ok(frame) => {
                assert!(frame.image.texture().is_some() && !frame.report.cpu_fallback);
                qualities.push(frame.report.quality);
            }
            Err(ComposeOutcome::NotReady) => {}
            Err(other) => panic!("unexpected {other:?}"),
        }
        let pumped = harness.view.pump();
        assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
    };
    for step in 0..10 {
        harness.set_exposure(step as f32 * 0.1);
        tick(&mut harness);
    }
    for step in 0..10 {
        let edits =
            EditParameters::with_process(harness.view.process(), ExposureEv::new(1.0).unwrap())
                .with_white_balance(WhiteBalance::Custom(TemperatureTint::new(
                    4000.0 + 150.0 * step as f32,
                    0.0,
                )));
        harness.set_edits(edits);
        tick(&mut harness);
    }
    for _ in 0..10 {
        harness.view.pan(-40.0, -15.0);
        tick(&mut harness);
    }
    assert!(qualities.contains(&Quality::Draft), "{qualities:?}");
    let during = harness.view.stats();
    assert_eq!(
        during.readbacks, before.readbacks,
        "a drag never reads back"
    );
    assert_eq!(during.cpu_fallback_frames, 0);
    let pool = during.frame_pool;
    assert!(pool.reuses >= 20, "{pool:?}");
    assert!(
        pool.bytes <= pool.budget && pool.high_water <= pool.budget,
        "{pool:?}"
    );

    // Released: the settled frame replaces the drafts, still without a
    // readback.
    let settled = harness.settle();
    assert_eq!(settled.report.quality, Quality::Settled);
    assert_eq!(harness.view.stats().readbacks, before.readbacks);
    eprintln!("K10D drag: {:?}", harness.view.stats().frame_pool);
    harness.view.shutdown();
}

/// An animated zoom (#71) lands exactly where the jump does, develops the
/// same tiles as the jump (those of where it lands, requested at its start)
/// and, frame by frame, stages nothing but those tiles as they arrive; Z
/// mid-zoom turns it round from where it has got to.
#[test]
fn an_animated_zoom_lands_on_the_jump_and_develops_only_its_landing_tiles() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    const EASE: Duration = Duration::from_millis(200);
    let process = ProcessVersion::V6;
    let name = "pentax-k10d-iso100.pef";
    let sharpened = EditParameters::with_process(process, ExposureEv::new(0.0).unwrap())
        .with_sharpening(SharpeningControls {
            amount: 150.0,
            ..SharpeningControls::DEFAULT
        });
    let open = || {
        let mut harness = Harness::open_with(name, GPU_CACHE_BYTES, process)?;
        harness.first_frame();
        harness.set_edits(sharpened);
        harness.settle();
        Some(harness)
    };
    let Some(mut jumped) = open() else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let anchor = (300.0, 500.0);
    let before = jumped.view.stats();
    jumped.view.toggle_at(anchor);
    let jump = jumped.settle();
    let jump_view = *jumped.view.view().unwrap();
    let jump_stats = jumped.view.stats();
    let jump_pixels = jumped.pixels(&jump);
    jumped.view.shutdown();

    let mut eased = open().expect("GPU");
    let fit = *eased.view.view().unwrap();
    let before_ease = eased.view.stats();
    eased.view.toggle_at_over(anchor, EASE);
    assert_eq!(
        eased.view.view(),
        Some(&fit),
        "nothing moves before a frame"
    );
    assert_eq!(eased.view.view_target(), Some(&jump_view));
    let pixel = fit.screen_to_image(anchor);
    let mut frames = 0;
    let mut last_zoom = fit.zoom();
    let mut arrived = 0;
    while eased.view.zoom_ease().is_some() {
        match eased.compose() {
            Ok(frame) => {
                frames += 1;
                // Draft on the way; the frame that lands is settled.
                let landed = eased.view.zoom_ease().is_none();
                assert_eq!(frame.report.quality == Quality::Settled, landed);
                let view = *eased.view.view().unwrap();
                assert!(view.zoom() >= last_zoom, "zooms in monotonically");
                last_zoom = view.zoom();
                let under = view.image_to_screen(pixel);
                assert!(
                    (under.0 - anchor.0).abs() < 1e-6 && (under.1 - anchor.1).abs() < 1e-6,
                    "the clicked pixel stays put: {under:?}"
                );
                let runs = eased.view.stats().runs;
                assert_eq!(runs.linear, before_ease.runs.linear);
                assert!(
                    runs.spatial - before_ease.runs.spatial <= arrived,
                    "frames stage only arrived landing tiles: {} > {arrived}",
                    runs.spatial - before_ease.runs.spatial
                );
            }
            Err(ComposeOutcome::NotReady) => {}
            Err(other) => panic!("unexpected {other:?}"),
        }
        let pumped = eased.view.pump_wait(Duration::from_millis(10));
        assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
        arrived += pumped.tiles as u64;
    }
    assert!(frames > 0);
    let landed = eased.settle();
    assert_eq!(eased.view.view(), Some(&jump_view), "lands on the jump");
    assert_eq!(landed.report.target, jump.report.target);
    assert_eq!(eased.pixels(&landed), jump_pixels, "and looks the same");
    let eased_stats = eased.view.stats();
    let developed = |after: &preview_service::develop::DevelopStats,
                     before: &preview_service::develop::DevelopStats| {
        after.service.developed_tiles - before.service.developed_tiles
    };
    assert_eq!(
        developed(&eased_stats, &before_ease),
        developed(&jump_stats, &before),
        "the same tiles as the jump"
    );
    assert!(
        eased_stats.runs.spatial - before_ease.runs.spatial
            <= jump_stats.runs.spatial - before.runs.spatial,
        "no more staging than the jump: {:?} vs {:?}",
        eased_stats.runs,
        jump_stats.runs
    );

    // Z on the way out to Fit turns back in, keeping the pixel now under
    // the pointer; Z again heads out to Fit.
    eased.view.toggle_at_over(anchor, EASE);
    std::thread::sleep(EASE / 4);
    eased.compose().expect("a frame on the way out");
    let midway = *eased.view.view().unwrap();
    assert!(midway.zoom() < jump_view.zoom() && midway.zoom() > fit.zoom());
    let pointer = (900.0, 100.0);
    eased.view.toggle_at_over(pointer, EASE);
    let mut back_in = midway;
    back_in.zoom_in_at(pointer);
    assert_eq!(eased.view.view_target(), Some(&back_in));
    std::thread::sleep(EASE / 4);
    eased.view.toggle_at_over(pointer, EASE);
    assert_eq!(eased.view.view_target(), Some(&fit), "heads back to Fit");
    eased.settle();
    assert_eq!(eased.view.view(), Some(&fit));
    eased.view.shutdown();
}

/// The histogram (#144) is counted on the GPU from every presented frame:
/// a drag with it on reruns no earlier stage, reads no frame back and
/// updates it every tick; exposure +3 clips highlights; the clipping
/// overlay marks clipped pixels in the viewport without touching the
/// histogram or any stage.
#[test]
fn the_histogram_follows_a_drag_without_reruns_and_the_overlay_marks_clipping() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let Some(mut harness) = Harness::open("pentax-k10d-iso100.pef", GPU_CACHE_BYTES) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    if !harness.view.compositor().has_histogram() {
        eprintln!("skipping: no compute shaders");
        harness.view.shutdown();
        return;
    }
    harness.first_frame();
    harness.view.set_histogram_enabled(true);
    harness.settle();
    let neutral = harness
        .view
        .wait_histogram()
        .expect("histogram")
        .expect("a histogram of the settled frame")
        .clone();
    let pixels = u64::from(VIEWPORT.0 * VIEWPORT.1);
    assert!(
        neutral.histogram.pixels() > pixels / 2 && neutral.histogram.pixels() <= pixels,
        "Fit shows the photo: {}",
        neutral.histogram.pixels()
    );

    // An exposure drag to +3: a histogram per frame, nothing else reruns.
    let before = harness.view.stats();
    let mut presented = 0;
    let mut serials = Vec::new();
    for step in 1..=10 {
        harness.set_exposure(step as f32 * 0.3);
        let identity = harness.identity.unwrap();
        let session = &harness.session;
        if harness
            .view
            .compose(identity, |candidate| session.admit(candidate))
            .expect("compose")
            .is_ok()
        {
            presented += 1;
        }
        harness.view.poll_histogram();
        if let Some(histogram) = harness.view.histogram() {
            serials.push(histogram.serial);
        }
        assert!(harness.view.pump().failed.is_none());
    }
    let clipped = harness
        .view
        .wait_histogram()
        .expect("histogram")
        .expect("histogram")
        .clone();
    let after = harness.view.stats();
    assert_eq!(after.runs.source, before.runs.source, "no source rerun");
    assert_eq!(after.runs.linear, before.runs.linear, "no linear rerun");
    assert_eq!(after.runs.spatial, before.runs.spatial, "no spatial rerun");
    assert_eq!(after.runs.final_pass, before.runs.final_pass + 10);
    assert_eq!(after.runs.histogram, before.runs.histogram + presented);
    assert_eq!(after.readbacks, before.readbacks, "no frame read back");
    assert_eq!(
        after.histogram_readbacks,
        before.histogram_readbacks + presented
    );
    assert!(serials.windows(2).all(|pair| pair[0] <= pair[1]));
    assert!(clipped.serial > neutral.serial);
    let highlights = clipped.histogram.highlights();
    assert!(
        highlights
            .iter()
            .all(|&count| u64::from(count) > pixels / 100),
        "+3 EV clips every channel's highlights: {highlights:?} (neutral {:?})",
        neutral.histogram.highlights()
    );
    assert!(clipped.histogram.means()[3] > neutral.histogram.means()[3] + 30.0);

    // The overlay: only the presentation changes.
    let plain = harness.settle();
    let plain_pixels = harness.pixels(&plain);
    let plain_histogram = harness.view.wait_histogram().unwrap().unwrap().clone();
    let runs = harness.view.stats().runs;
    harness.view.set_clipping_overlay(ClippingOverlay::BOTH);
    let marked = harness.compose().expect("overlay frame");
    let marked_pixels = harness.pixels(&marked);
    let marked_histogram = harness.view.wait_histogram().unwrap().unwrap().clone();
    let after = harness.view.stats().runs;
    assert_eq!(
        (after.source, after.linear, after.spatial),
        (runs.source, runs.linear, runs.spatial)
    );
    assert_eq!(
        marked_histogram.histogram, plain_histogram.histogram,
        "the histogram reads the photo, not the overlay"
    );
    let red = |rgba: &[u8]| {
        rgba.chunks_exact(4)
            .filter(|pixel| pixel[..3] == [255, 0, 0])
            .count()
    };
    assert!(
        red(&marked_pixels) > red(&plain_pixels) + pixels as usize / 100,
        "blown highlights show red"
    );
    harness.view.set_clipping_overlay(ClippingOverlay::OFF);
    let unmarked = harness.compose().expect("plain frame");
    assert_eq!(harness.pixels(&unmarked), plain_pixels);

    // Hidden, it costs nothing.
    harness.view.set_histogram_enabled(false);
    let runs = harness.view.stats().runs;
    harness.set_exposure(1.0);
    harness.compose().expect("frame");
    assert_eq!(harness.view.stats().runs.histogram, runs.histogram);
    assert!(harness.view.histogram().is_none());
    harness.view.shutdown();
}

/// A viewport beyond the device's texture limit is composed on the CPU from
/// the same planes and tiles, within a display code of one regional develop
/// (#25).
#[test]
fn a_frame_beyond_the_device_texture_limit_is_composed_on_the_cpu() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let name = "pentax-k10d-iso100.pef";
    // Narrower than the 1200-pixel viewport, wide enough for every plane.
    let Some(compositor) = compositor_within(Some(1024)) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let mut harness = Harness::open_on(compositor, name, GPU_CACHE_BYTES, ProcessVersion::LATEST)
        .expect("harness");
    let draft = harness.first_frame();
    assert!(draft.report.cpu_fallback && draft.image.texture().is_none());
    harness.view.toggle_at((300.0, 500.0));
    let frame = harness.settle();
    assert_eq!(frame.report.target, LevelKey::FULL);
    assert!(frame.report.cpu_fallback);
    let composed = harness.pixels(&frame);
    let reference = regional_reference(&harness, name, WhiteBalance::AsShot);
    let worst = composed
        .iter()
        .zip(&reference)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(worst <= 1, "the CPU frame differs by {worst}");
    // Each drawn plane is read back once, then reused while it is drawn.
    let stats = harness.view.stats();
    harness.set_exposure(0.5);
    harness.compose().expect("exposure frame");
    let after = harness.view.stats();
    assert_eq!(after.readbacks, stats.readbacks);
    assert!(after.cpu_fallback_frames > stats.cpu_fallback_frames);
    harness.view.shutdown();
}

#[test]
fn the_cpu_fallback_applies_the_tone_controls_like_the_gpu() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let name = "pentax-k10d-iso100.pef";
    let (Some(gpu), Some(cpu)) = (compositor(), compositor_within(Some(1024))) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let tone = ToneAdjustments {
        contrast: 40.0,
        highlights: -60.0,
        shadows: 50.0,
        whites: 20.0,
        blacks: -30.0,
        vibrance: 35.0,
        saturation: -15.0,
        ..ToneAdjustments::IDENTITY
    };
    let edits = EditParameters::with_process(ProcessVersion::LATEST, ExposureEv::new(0.3).unwrap())
        .with_tone(tone);
    let mut frames = Vec::new();
    for compositor in [gpu, cpu] {
        let mut harness =
            Harness::open_on(compositor, name, GPU_CACHE_BYTES, ProcessVersion::LATEST)
                .expect("harness");
        harness.first_frame();
        // At 100 % both devices draw the same developed tiles (the plane
        // levels below depend on the texture limit).
        harness.view.toggle_at((300.0, 500.0));
        let neutral = harness.settle();
        assert_eq!(neutral.report.target, LevelKey::FULL);
        let neutral = harness.pixels(&neutral);
        harness.set_edits(edits);
        let toned = harness.settle();
        let pixels = harness.pixels(&toned);
        assert_ne!(pixels, neutral, "the tone controls changed nothing");
        frames.push((toned.report.cpu_fallback, pixels));
        harness.view.shutdown();
    }
    let [(false, gpu), (true, cpu)] = &frames[..] else {
        panic!("expected one GPU and one CPU frame");
    };
    let worst = gpu
        .iter()
        .zip(cpu)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(
        worst <= 1,
        "the CPU frame differs from the GPU frame by {worst}"
    );
}

#[test]
fn a_crop_frames_the_view_and_develops_only_its_tiles() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let Some(mut harness) = Harness::open("pentax-k10d-iso100.pef", GPU_CACHE_BYTES) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    harness.view.apply_preset(ZoomPreset::Full);
    let whole = harness.settle();
    let whole_tiles = harness.view.stats().service.developed_tiles;

    // A tall crop, straightened: the view shows the output at Fit, with the
    // letterbox at the sides.
    let geometry = Geometry {
        crop: Some(CropRect::new(0.4, 0.2, 0.2, 0.6)),
        straighten_degrees: 4.0,
        ..Geometry::default()
    };
    harness.set_geometry(geometry);
    let framing = harness.view.framing().expect("framing");
    let output = framing.output_size();
    let view = harness.view.view().copied().expect("view");
    assert!(view.is_fit());
    assert_eq!(
        view.image_size(),
        (f64::from(output.0), f64::from(output.1))
    );
    let clip = harness.view.output_clip().expect("clip");
    assert!(
        clip[0] > 100.0 && clip[2] < f64::from(VIEWPORT.0) - 100.0,
        "{clip:?}"
    );
    let frame = harness.settle();
    let pixels = harness.pixels(&frame);
    let at = |x: u32, y: u32| {
        let index = ((y * VIEWPORT.0 + x) * 4) as usize;
        [pixels[index], pixels[index + 1], pixels[index + 2]]
    };
    assert_eq!(at(10, VIEWPORT.1 / 2), [14, 15, 13]);
    assert_eq!(at(VIEWPORT.0 - 10, VIEWPORT.1 / 2), [14, 15, 13]);
    assert_ne!(at(VIEWPORT.0 / 2, VIEWPORT.1 / 2), [14, 15, 13]);

    // At 100 % only tiles under the crop are planned.
    harness.view.apply_preset(ZoomPreset::Full);
    let cropped = harness.settle();
    assert!(
        cropped.report.visible_tiles <= whole.report.visible_tiles,
        "{} > {}",
        cropped.report.visible_tiles,
        whole.report.visible_tiles
    );
    let bounds = framing.stored_bounds();
    let opened = harness.view.opened().unwrap();
    let full = opened.pyramid.level(LevelKey::FULL).unwrap();
    let (width, height) = opened.pyramid.developed_size();
    let all = full.tiles_covering(
        develop_pyramid::RectF::new(0.0, 0.0, f64::from(width), f64::from(height)),
        0.0,
    );
    assert!(full.tiles_covering(bounds, 0.0).len() < all.len());
    eprintln!(
        "K10D crop: {whole_tiles} tiles before, {} after",
        harness.view.stats().service.developed_tiles
    );

    // The crop tool shows the whole frame without a clip.
    harness.view.set_frame_mode(FrameMode::CropTool);
    assert_eq!(harness.view.output_clip(), None);
    let tool = harness.view.view().copied().unwrap();
    assert_eq!(
        tool.image_size(),
        (
            f64::from(framing.tool_size().0),
            f64::from(framing.tool_size().1)
        )
    );
    assert!(tool.is_fit());
    harness.view.shutdown();
}

#[test]
fn photos_open_with_their_stored_process_highlight_handling() {
    require_raw_fixtures!(["fujifilm-gfx-50r-iso100-compressed.raf"]);
    let name = "fujifilm-gfx-50r-iso100-compressed.raf";
    let mut frames = Vec::new();
    for (process, highlights) in [
        (ProcessVersion::V1, raw_loader::HighlightMode::Unclipped),
        (ProcessVersion::V2, raw_loader::HighlightMode::Reconstruct),
        (ProcessVersion::V3, raw_loader::HighlightMode::Reconstruct),
        (ProcessVersion::V4, raw_loader::HighlightMode::Reconstruct),
        (ProcessVersion::V5, raw_loader::HighlightMode::Reconstruct),
        (ProcessVersion::V6, raw_loader::HighlightMode::Reconstruct),
    ] {
        let Some(mut harness) = Harness::open_with(name, GPU_CACHE_BYTES, process) else {
            eprintln!("skipping: no GPU adapter");
            return;
        };
        assert_eq!(harness.view.process(), process);
        let draft = harness.first_frame();
        let opened = harness.view.opened().unwrap();
        assert_eq!(opened.process, process);
        assert_eq!(opened.highlights, highlights, "{process}");
        assert_eq!(
            opened.xtrans_demosaic,
            raw_loader::XTransDemosaic::for_process(process),
            "{process}"
        );
        // The fixture embeds a vignetting profile.
        assert_eq!(
            opened.vignetting_corrected,
            process >= ProcessVersion::V5,
            "{process}"
        );
        assert_eq!(
            harness.view.stats().runs.spatial > 0,
            process >= ProcessVersion::V6,
            "{process}"
        );
        frames.push(harness.pixels(&draft));
        // Edits keep their process; the view never switches it underneath.
        harness.set_exposure(0.5);
        assert_eq!(harness.view.process(), process);
        harness.view.shutdown();
    }
    let differing = frames[0]
        .chunks_exact(4)
        .zip(frames[1].chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    // The fixture has a few clipped sensor sites; process 2 neutralises them.
    assert!(
        differing > 0,
        "process 1 and 2 drafts are identical: the stored process was ignored"
    );
    // Process 3 changes only the X-Trans demosaic; this Bayer draft is the same.
    assert!(
        frames[1] == frames[2],
        "process 2 and 3 Bayer drafts differ"
    );
    // Process 4 develops like process 3 but tones the final pass.
    assert!(
        frames[2] != frames[3],
        "process 3 and 4 drafts are identical: the base tone curve was ignored"
    );
    // Process 5 corrects the embedded vignetting: the centre stays, the
    // corners brighten. The 4:3 frame fills the 800 rows of the 3:2 viewport.
    let mean_luma = |frame: &[u8], x0: usize, y0: usize| {
        let mut sum = 0_u64;
        for y in y0..y0 + 40 {
            for x in x0..x0 + 40 {
                let at = (y * VIEWPORT.0 as usize + x) * 4;
                sum += u64::from(frame[at]) + u64::from(frame[at + 1]) + u64::from(frame[at + 2]);
            }
        }
        sum as f64 / (40.0 * 40.0 * 3.0)
    };
    let (four, five) = (&frames[3], &frames[4]);
    let centre = (mean_luma(four, 580, 380), mean_luma(five, 580, 380));
    assert!((centre.0 - centre.1).abs() < 0.5, "centre {centre:?}");
    let corner = (mean_luma(four, 80, 10), mean_luma(five, 80, 10));
    assert!(corner.1 > corner.0 + 2.0, "corner {corner:?}");
    // Process 6 adds the spatial stage: detail changes, tone does not.
    let six = &frames[5];
    assert!(five != six, "process 5 and 6 drafts are identical");
    let whole = |frame: &[u8]| frame.iter().map(|&value| f64::from(value)).sum::<f64>();
    let drift = (whole(six) / whole(five) - 1.0).abs();
    assert!(drift < 0.01, "process 6 shifts the mean by {drift}");
}

/// Spot removal (#131) is a source-side stage: a spot heals only the
/// planes under it, from the planes as developed, matching the CPU twin; a
/// drag reheals only the moved spot and reruns only the planes under it;
/// removing the spots shows the cached frame again; and visualise spots is
/// a grey display mode.
#[test]
fn spots_heal_only_the_planes_under_them_and_match_the_cpu_twin() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use image_domain::{Spot, SpotMode};
    use viewport_renderer::SpotVisualise;
    let process = ProcessVersion::V6;
    let name = "pentax-k10d-iso100.pef";
    let Some(mut harness) = Harness::open_with(name, GPU_CACHE_BYTES, process) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    harness.view.toggle_at((600.0, 400.0));
    let plain = harness.settle();
    assert_eq!(plain.report.target, LevelKey::FULL);
    let plain = harness.pixels(&plain);
    let (width, height) = harness.view.opened().unwrap().pyramid.developed_size();
    let to_stored = harness.view.screen_to_stored().unwrap();
    let at = |screen: (f64, f64)| {
        let (x, y) = to_stored.apply(screen).expect("on the photo");
        (
            (x / f64::from(width)) as f32,
            (y / f64::from(height)) as f32,
        )
    };
    let (x, y) = at((500.0, 380.0));
    let (source_x, source_y) = at((640.0, 430.0));
    let heal = Spot {
        mode: SpotMode::Heal,
        x,
        y,
        source_x,
        source_y,
        radius: 30.0 / width.max(height) as f32,
        feather: 0.5,
        opacity: 1.0,
    };
    let (cx, cy) = at((820.0, 300.0));
    let clone = Spot {
        mode: SpotMode::Clone,
        x: cx,
        y: cy,
        ..heal
    };
    let neutral = EditParameters::with_process(process, ExposureEv::new(0.0).unwrap());
    let check = |harness: &mut Harness, spots: &[Spot], what: &str| {
        let before = harness.view.stats().runs;
        let edits = neutral.with_spots(image_domain::Spots::new(spots).unwrap());
        harness.set_edits(edits);
        let frame = harness.settle();
        let after = harness.view.stats().runs;
        assert_eq!(after.source, before.source, "{what}: no source rerun");
        assert_eq!(after.linear, before.linear, "{what}: no linear rerun");
        let composed = harness.pixels(&frame);
        let reference = regional_reference_with(
            harness,
            name,
            WhiteBalance::AsShot,
            StageParams::from_edits(edits),
            spots,
        );
        let worst = composed
            .iter()
            .zip(&reference)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 2, "{what}: differs from the CPU twin by {worst}");
        eprintln!("{what}: {:?} -> {after:?}", before);
        (composed, before, after, frame.report.draws as u64)
    };
    let (two, before, after, draws) = check(&mut harness, &[heal, clone], "two spots");
    assert_ne!(two, plain);
    assert!(after.heals - before.heals >= 2, "both spots heal");
    assert!(
        after.spots - before.spots < draws,
        "only the planes under the spots rerun ({} of {draws})",
        after.spots - before.spots
    );
    assert_eq!(
        after.spatial - before.spatial,
        after.spots - before.spots,
        "the spatial stage reruns only where the spots did"
    );
    // A drag step moves the heal: only it reheals, on the drawn level.
    let moved = Spot {
        x: heal.x + 4.0 / width as f32,
        ..heal
    };
    let (dragged, before, after, _) = check(&mut harness, &[moved, clone], "dragged");
    assert_ne!(dragged, two);
    assert!(
        after.heals - before.heals <= 2,
        "only the moved spot reheals"
    );
    assert!(
        after.spots - before.spots <= 4,
        "only the tiles under it rerun"
    );
    // Visualise spots: grey.
    harness.view.set_spot_visualise(SpotVisualise {
        enabled: true,
        threshold: 60,
    });
    let frame = harness.compose().expect("frame");
    let grey = harness.pixels(&frame);
    assert!(
        grey.chunks_exact(4)
            .all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2])
    );
    harness.view.set_spot_visualise(SpotVisualise::OFF);
    // No spots: the plain frame, from the cached stage outputs.
    let runs = harness.view.stats().runs;
    harness.set_edits(neutral);
    let frame = harness.settle();
    assert_eq!(harness.view.stats().runs.spatial, runs.spatial, "cached");
    assert_eq!(harness.pixels(&frame), plain);
    harness.view.shutdown();
}

/// Local Texture and Clarity (#198) rerun only the spatial stage of the
/// planes their mask reaches, and match the CPU twin; the mask's other
/// edits rerun no stage, and without masks the frame is the plain one from
/// the cached planes.
#[test]
fn local_texture_and_clarity_rerun_only_the_planes_under_their_mask() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use image_domain::{LocalEdits, LocalMask, LocalMasks, LocalShape};
    for process in [ProcessVersion::V6, ProcessVersion::V9] {
        let name = "pentax-k10d-iso100.pef";
        let Some(mut harness) = Harness::open_with(name, GPU_CACHE_BYTES, process) else {
            eprintln!("skipping: no GPU adapter");
            return;
        };
        harness.first_frame();
        harness.view.toggle_at((600.0, 400.0));
        let plain = harness.settle();
        assert_eq!(plain.report.target, LevelKey::FULL);
        let plain = harness.pixels(&plain);
        let opened = harness.view.opened().unwrap();
        assert!(!opened.orientation.swaps_axes());
        let (width, height) = opened.pyramid.developed_size();
        let to_stored = harness.view.screen_to_stored().unwrap();
        let (x, y) = to_stored.apply((420.0, 300.0)).expect("on the photo");
        let mask = |edits| {
            LocalMasks::new([LocalMask {
                parts: image_domain::LocalParts::NONE,
                shape: LocalShape::Radial {
                    centre: (
                        (x / f64::from(width)) as f32,
                        (y / f64::from(height)) as f32,
                    ),
                    radius: (90.0 / width as f32, 90.0 / height as f32),
                    angle: 0.0,
                    feather: 0.5,
                    roundness: 0.0,
                },
                invert: false,
                edits,
            }])
        };
        let detail = LocalEdits {
            texture: 80.0,
            clarity: 70.0,
            ..LocalEdits::NONE
        };
        let neutral = EditParameters::with_process(process, ExposureEv::new(0.0).unwrap());
        let check = |harness: &mut Harness, edits: EditParameters, what: &str| {
            let before = harness.view.stats().runs;
            harness.set_edits(edits);
            let frame = harness.settle();
            let after = harness.view.stats().runs;
            assert_eq!(after.source, before.source, "{what}: no source rerun");
            assert_eq!(after.linear, before.linear, "{what}: no linear rerun");
            let composed = harness.pixels(&frame);
            let reference = regional_reference_with(
                harness,
                name,
                WhiteBalance::AsShot,
                StageParams::from_edits(edits),
                &[],
            );
            let worst = composed
                .iter()
                .zip(&reference)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(
                worst <= 1,
                "{process:?} {what}: differs from the CPU twin by {worst}"
            );
            (
                composed,
                after.spatial - before.spatial,
                frame.report.draws as u64,
            )
        };
        let edits = neutral.with_masks(mask(detail));
        let (masked, runs, draws) = check(&mut harness, edits, "Texture and Clarity");
        assert!(
            runs > 0 && runs < draws,
            "{process:?}: only the planes under the mask rerun ({runs} of {draws})"
        );
        // The mask moves a good part of its disc, and nothing far from it.
        let (mut near, mut moved) = (0, 0);
        for (i, (a, b)) in masked
            .chunks_exact(4)
            .zip(plain.chunks_exact(4))
            .enumerate()
        {
            let (sx, sy) = (
                (i % VIEWPORT.0 as usize) as f64,
                (i / VIEWPORT.0 as usize) as f64,
            );
            let distance = (sx - 420.0).hypot(sy - 300.0);
            let changed = a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 1);
            if distance < 30.0 {
                near += 1;
                moved += usize::from(changed);
            } else if distance > 400.0 {
                assert!(
                    !changed,
                    "{process:?}: moved far from the mask at {sx},{sy}"
                );
            }
        }
        assert!(moved * 4 > near, "{process:?}: moved {moved} of {near}");
        // The mask's Exposure is the final pass's: no spatial rerun.
        let brighter = LocalEdits {
            exposure: 0.5,
            ..detail
        };
        let (bright, runs, _) = check(
            &mut harness,
            neutral.with_masks(mask(brighter)),
            "with Exposure",
        );
        assert_eq!(runs, 0, "{process:?}: Exposure reruns no spatial stage");
        assert_ne!(bright, masked);
        // No masks: the plain frame, from the cached stage outputs.
        harness.set_edits(neutral);
        let runs = harness.view.stats().runs;
        let frame = harness.settle();
        assert_eq!(harness.view.stats().runs.spatial, runs.spatial, "cached");
        assert_eq!(harness.pixels(&frame), plain);
        harness.view.shutdown();
    }
}

/// Range masks and components (#198, step 6) compose like the CPU twin
/// across the tiles of the full level: a radial mask narrowed to the
/// bright (intersect a luminance range) with its Exposure and Contrast,
/// which leaves everything beyond the radial alone, and a luminance range
/// without a shape, less a colour range, with Texture and Clarity, which
/// reruns the spatial stage. At the fit level (binned) the ranges read the
/// binned pixels and still change the frame, and without masks the frame
/// is the plain one from the cached planes.
#[test]
fn range_masks_and_components_match_the_cpu_twin_across_tiles() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use image_domain::{LocalEdits, LocalMask, LocalMasks, LocalParts, LocalShape, MaskMode};
    let name = "pentax-k10d-iso100.pef";
    let Some(mut harness) = Harness::open(name, GPU_CACHE_BYTES) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let process = harness.view.process();
    let neutral = EditParameters::with_process(process, ExposureEv::new(0.0).unwrap());
    let fit = harness.first_frame();
    let fit = harness.pixels(&fit);
    let opened = harness.view.opened().unwrap();
    let (width, height) = opened.pyramid.developed_size();
    let bright = LocalShape::Luminance {
        low: 35.0,
        high: 100.0,
        feather: 0.3,
    };
    let at = |harness: &Harness, (sx, sy): (f64, f64)| {
        let (x, y) = harness
            .view
            .screen_to_stored()
            .unwrap()
            .apply((sx, sy))
            .expect("on the photo");
        (
            (x / f64::from(width)) as f32,
            (y / f64::from(height)) as f32,
        )
    };
    let radial = |centre| LocalMask {
        parts: LocalParts::new([(MaskMode::Intersect, bright)]),
        shape: LocalShape::Radial {
            centre,
            radius: (110.0 / width as f32, 110.0 / height as f32),
            angle: 0.0,
            feather: 0.6,
            roundness: 0.0,
        },
        invert: false,
        edits: LocalEdits {
            exposure: -1.0,
            contrast: 30.0,
            ..LocalEdits::NONE
        },
    };
    let detail = LocalMask {
        parts: LocalParts::new([(
            MaskMode::Subtract,
            LocalShape::Colour {
                hue: 100.0,
                saturation: 0.3,
                range: 0.3,
                feather: 0.5,
            },
        )]),
        shape: bright,
        invert: false,
        edits: LocalEdits {
            texture: 60.0,
            clarity: 50.0,
            saturation: -30.0,
            ..LocalEdits::NONE
        },
    };

    // The fit level: binned pixels, the ranges still reach.
    let centre = at(&harness, (420.0, 300.0));
    harness.set_edits(neutral.with_masks(LocalMasks::new([radial(centre)])));
    let frame = harness.settle();
    assert_ne!(
        harness.pixels(&frame),
        fit,
        "the ranges reach the fit level"
    );

    harness.set_edits(neutral);
    harness.settle();
    harness.view.toggle_at((600.0, 400.0));
    let plain = harness.settle();
    assert_eq!(plain.report.target, LevelKey::FULL);
    let plain = harness.pixels(&plain);
    let centre = at(&harness, (420.0, 300.0));
    let check = |harness: &mut Harness, edits: EditParameters, what: &str| {
        let before = harness.view.stats().runs;
        harness.set_edits(edits);
        let frame = harness.settle();
        let after = harness.view.stats().runs;
        assert_eq!(after.source, before.source, "{what}: no source rerun");
        assert_eq!(after.linear, before.linear, "{what}: no linear rerun");
        let composed = harness.pixels(&frame);
        let reference = regional_reference_with(
            harness,
            name,
            WhiteBalance::AsShot,
            StageParams::from_edits(edits),
            &[],
        );
        let worst = composed
            .iter()
            .zip(&reference)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 1, "{what}: differs from the CPU twin by {worst}");
        assert!(frame.report.draws > 1, "{what}: several tiles");
        (composed, after.spatial - before.spatial)
    };
    let (narrowed, runs) = check(
        &mut harness,
        neutral.with_masks(LocalMasks::new([radial(centre)])),
        "radial ∩ luminance",
    );
    assert_eq!(runs, 0, "Exposure and Contrast rerun no spatial stage");
    for (i, (a, b)) in narrowed
        .chunks_exact(4)
        .zip(plain.chunks_exact(4))
        .enumerate()
    {
        let (sx, sy) = (
            (i % VIEWPORT.0 as usize) as f64,
            (i / VIEWPORT.0 as usize) as f64,
        );
        if (sx - 420.0).hypot(sy - 300.0) > 300.0 {
            assert_eq!(a, b, "beyond the radial at {sx},{sy}");
        }
    }
    let (ranged, runs) = check(
        &mut harness,
        neutral.with_masks(LocalMasks::new([detail])),
        "luminance − colour with Texture and Clarity",
    );
    assert!(runs > 0, "Texture and Clarity rerun the spatial stage");
    assert_ne!(ranged, plain);

    // No masks: the plain frame, from the cached stage outputs.
    harness.set_edits(neutral);
    let runs = harness.view.stats().runs;
    let frame = harness.settle();
    assert_eq!(harness.view.stats().runs.spatial, runs.spatial, "cached");
    assert_eq!(harness.pixels(&frame), plain);
    harness.view.shutdown();
}

/// A brush stroke (#198, step 5) painted tick by tick composes like the
/// CPU twin at every tick, reruns no source-side stage for Exposure, and
/// with local Texture reruns only the planes its strokes reach; erased
/// away, the frame is byte for byte the plain one.
#[test]
fn a_brush_stroke_paints_live_and_matches_the_cpu_twin() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use image_domain::{
        BrushPainter, BrushStroke, BrushStrokes, LocalEdits, LocalMask, LocalMasks, LocalShape,
    };
    let name = "pentax-k10d-iso100.pef";
    let process = ProcessVersion::LATEST;
    let Some(mut harness) = Harness::open_with(name, GPU_CACHE_BYTES, process) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    harness.first_frame();
    harness.view.toggle_at((600.0, 400.0));
    let plain = harness.settle();
    assert_eq!(plain.report.target, LevelKey::FULL);
    let plain = harness.pixels(&plain);
    let opened = harness.view.opened().unwrap();
    assert!(!opened.orientation.swaps_axes());
    let (width, height) = opened.pyramid.developed_size();
    let to_stored = harness.view.screen_to_stored().unwrap();
    let fraction = |screen: (f64, f64)| {
        let (x, y) = to_stored.apply(screen).expect("on the photo");
        (
            (x / f64::from(width)) as f32,
            (y / f64::from(height)) as f32,
        )
    };
    let as_shot = (f64::from(width), f64::from(height));
    let neutral = EditParameters::with_process(process, ExposureEv::new(0.0).unwrap());
    let with = |strokes: BrushStrokes, edits: LocalEdits| {
        neutral.with_masks(LocalMasks::new([LocalMask {
            parts: image_domain::LocalParts::NONE,
            shape: LocalShape::Brush(strokes),
            invert: false,
            edits,
        }]))
    };
    let check = |harness: &mut Harness, edits: EditParameters, what: &str| {
        let before = harness.view.stats().runs;
        harness.set_edits(edits);
        let frame = harness.settle();
        let after = harness.view.stats().runs;
        assert_eq!(after.source, before.source, "{what}: no source rerun");
        assert_eq!(after.linear, before.linear, "{what}: no linear rerun");
        let composed = harness.pixels(&frame);
        let reference = regional_reference_with(
            harness,
            name,
            WhiteBalance::AsShot,
            StageParams::from_edits(edits),
            &[],
        );
        let worst = composed
            .iter()
            .zip(&reference)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 1, "{what}: differs from the CPU twin by {worst}");
        (
            composed,
            after.spatial - before.spatial,
            frame.report.draws as u64,
        )
    };
    let bright = LocalEdits {
        exposure: 1.0,
        saturation: 40.0,
        ..LocalEdits::NONE
    };
    let dab = BrushStroke {
        points: Vec::new(),
        radius: 0.01,
        feather: 50.0,
        flow: 100.0,
        erase: false,
    };
    let mut painter = BrushPainter::new(BrushStrokes::EMPTY, as_shot, dab.clone());
    let mut live = BrushStrokes::EMPTY;
    for tick in 0..4 {
        let at = fraction((300.0 + 60.0 * f64::from(tick), 300.0));
        if let Some(painted) = painter.paint(at) {
            live = painted;
        }
        let (_, runs, _) = check(&mut harness, with(live, bright), "a live tick");
        assert_eq!(runs, 0, "Exposure reruns no spatial stage");
    }
    let committed = painter.finish();
    let (painted, ..) = check(&mut harness, with(committed, bright), "the stroke");
    let (mut near, mut moved) = (0, 0);
    for (i, (a, b)) in painted
        .chunks_exact(4)
        .zip(plain.chunks_exact(4))
        .enumerate()
    {
        let (sx, sy) = (
            (i % VIEWPORT.0 as usize) as f64,
            (i / VIEWPORT.0 as usize) as f64,
        );
        let changed = a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 1);
        if (300.0..=480.0).contains(&sx) && (sy - 300.0).abs() < 3.0 {
            near += 1;
            moved += usize::from(changed);
        } else if (sy - 300.0).abs() > 200.0 {
            assert!(!changed, "moved far from the stroke at {sx},{sy}");
        }
    }
    assert!(moved * 10 > near * 9, "moved {moved} of {near}");

    // Local Texture under the stroke reruns only the planes it reaches.
    let detail = LocalEdits {
        texture: 80.0,
        ..bright
    };
    let (_, runs, draws) = check(&mut harness, with(committed, detail), "with Texture");
    assert!(
        runs > 0 && runs < draws,
        "only the planes under the stroke rerun ({runs} of {draws})"
    );
    // Erased away, the weight is 0 everywhere: the plain frame.
    let erased = committed.with(BrushStroke {
        points: vec![BrushStroke::grid(0.0, 0.5), BrushStroke::grid(1.0, 0.5)],
        radius: 0.5,
        feather: 0.0,
        flow: 100.0,
        erase: true,
    });
    harness.set_edits(with(erased, detail));
    let frame = harness.settle();
    assert_eq!(harness.pixels(&frame), plain, "erased away");
    harness.view.shutdown();
}

/// A spot moved while an animated zoom (#71) glides is healed where it
/// lands as if the zoom had jumped, and nothing source-side reruns on the
/// way; after landing a drag again reheals only that spot and reruns only
/// the tiles under it (#131).
#[test]
fn a_spot_moved_mid_glide_lands_like_the_jump_and_reruns_only_its_tiles() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use image_domain::{Spot, SpotMode, Spots};
    const EASE: Duration = Duration::from_millis(200);
    let process = ProcessVersion::V6;
    let name = "pentax-k10d-iso100.pef";
    let anchor = (600.0, 400.0);
    let neutral = EditParameters::with_process(process, ExposureEv::new(0.0).unwrap());
    let with = |spot: Spot| neutral.with_spots(Spots::new(&[spot]).unwrap());
    let Some(mut jumped) = Harness::open_with(name, GPU_CACHE_BYTES, process) else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    jumped.first_frame();
    jumped.settle();
    let jump_before = jumped.view.stats().runs;
    jumped.view.toggle_at(anchor);
    jumped.settle();
    let (width, height) = jumped.view.opened().unwrap().pyramid.developed_size();
    let to_stored = jumped.view.screen_to_stored().unwrap();
    let at = |screen: (f64, f64)| {
        let (x, y) = to_stored.apply(screen).expect("on the photo");
        (
            (x / f64::from(width)) as f32,
            (y / f64::from(height)) as f32,
        )
    };
    let (x, y) = at((500.0, 380.0));
    let (source_x, source_y) = at((640.0, 430.0));
    let heal = Spot {
        mode: SpotMode::Heal,
        x,
        y,
        source_x,
        source_y,
        radius: 30.0 / width.max(height) as f32,
        feather: 0.5,
        opacity: 1.0,
    };
    let moved = Spot {
        x: heal.x + 12.0 / width as f32,
        ..heal
    };
    jumped.set_edits(with(moved));
    let jump = jumped.settle();
    let jump_view = *jumped.view.view().unwrap();
    let jump_pixels = jumped.pixels(&jump);
    let jump_sources = jumped.view.stats().runs.source - jump_before.source;
    jumped.view.shutdown();

    let mut eased = Harness::open_with(name, GPU_CACHE_BYTES, process).expect("GPU");
    eased.first_frame();
    eased.set_edits(with(heal));
    eased.settle();
    let before = eased.view.stats().runs;
    eased.view.toggle_at_over(anchor, EASE);
    let mut moved_mid_glide = false;
    while eased.view.zoom_ease().is_some() {
        match eased.compose() {
            Ok(_) if !moved_mid_glide && eased.view.zoom_ease().is_some() => {
                eased.set_edits(with(moved));
                moved_mid_glide = true;
            }
            Ok(_) | Err(ComposeOutcome::NotReady) => {}
            Err(other) => panic!("unexpected {other:?}"),
        }
        let pumped = eased.view.pump_wait(Duration::from_millis(10));
        assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
    }
    assert!(moved_mid_glide, "the spot moved while gliding");
    let landed = eased.settle();
    assert_eq!(eased.view.view(), Some(&jump_view), "lands on the jump");
    assert_eq!(eased.pixels(&landed), jump_pixels, "healed as if it jumped");
    let after = eased.view.stats().runs;
    assert_eq!(
        after.source - before.source,
        jump_sources,
        "decodes only the tiles the jump does"
    );

    // After landing, a drag step reheals only the moved spot, on the
    // drawn level, and reruns only the tiles under its old and new place.
    let before = eased.view.stats().runs;
    eased.set_edits(with(heal));
    let frame = eased.settle();
    let after = eased.view.stats().runs;
    eprintln!("drag after the glide: {before:?} -> {after:?}");
    assert_eq!(after.source, before.source, "no source rerun");
    assert_eq!(after.linear, before.linear, "no linear rerun");
    assert!(
        after.heals - before.heals <= 2,
        "only the moved spot reheals"
    );
    assert!(
        after.spots - before.spots <= 4,
        "only the tiles under it rerun"
    );
    assert!(
        after.spots - before.spots < frame.report.draws as u64,
        "not every drawn tile"
    );
    assert_eq!(after.spatial - before.spatial, after.spots - before.spots);
    eased.view.shutdown();
}

/// The film renderer is one per process: the film tests take turns.
fn film_turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A stand-in film (#479) that reads its whole margin: each pixel mixes
/// the input `reach` pixels away on each side (clamped to the window), and
/// "grain" hashed from frame positions.
struct ReachingFilm {
    reach: usize,
}

impl viewport_renderer::film::FilmRenderer for ReachingFilm {
    fn margin(&self, _: u64, _: f64) -> Result<usize, viewport_renderer::film::FilmError> {
        Ok(self.reach)
    }

    fn render_cpu(
        &self,
        request: &viewport_renderer::film::FilmRequest<'_>,
    ) -> Result<Vec<f32>, viewport_renderer::film::FilmError> {
        let (w, h, r) = (
            request.width as i64,
            request.height as i64,
            self.reach as i64,
        );
        let at = |x: i64, y: i64, c: usize| {
            request.input[((y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) * 3) as usize + c]
        };
        let mut out = Vec::with_capacity(request.input.len());
        for y in 0..h {
            for x in 0..w {
                let (gx, gy) = (request.origin.0 as i64 + x, request.origin.1 as i64 + y);
                let grain = ((gx * 7919 + gy * 104_729) % 17) as f32 / 17.0 * 0.04;
                for c in 0..3 {
                    let sum = at(x, y, c)
                        + at(x - r, y, c)
                        + at(x + r, y, c)
                        + at(x, y - r, c)
                        + at(x, y + r, c);
                    let mean = sum / 5.0;
                    out.push((mean / (mean + 0.4)).sqrt() + grain);
                }
            }
        }
        Ok(out)
    }

    fn render_gpu(
        &self,
        _: Option<(&wgpu::Device, &wgpu::Queue)>,
        request: &viewport_renderer::film::FilmRequest<'_>,
    ) -> Result<Vec<f32>, viewport_renderer::film::FilmError> {
        self.render_cpu(request)
    }
}

/// Zoomed in with a film look (#479), the film reads its whole margin from
/// developed tiles, even where it reaches past the visible tiles: no film
/// input pixel is left black, and a visible pixel comes out the same
/// wherever the pan puts it, as in a whole-frame render.
#[test]
fn a_zoomed_film_reads_its_margin_from_tiles_at_every_pan() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use viewport_renderer::film::install_film_renderer;
    let _turn = film_turn();
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let name = "pentax-k10d-iso100.pef";
    let mut harness = Harness::open_on(
        compositor.clone(),
        name,
        GPU_CACHE_BYTES,
        ProcessVersion::LATEST,
    )
    .expect("harness");
    // Wider than a tile, so the margin always needs tiles past the
    // visible ones.
    install_film_renderer(Some(Arc::new(ReachingFilm { reach: 520 })));
    harness.first_frame();
    let edits = EditParameters::with_process(harness.view.process(), ExposureEv::new(0.0).unwrap())
        .with_film(Some(image_domain::FilmEdit { key: 7 }));
    harness.set_edits(edits);
    harness.view.toggle_at((300.0, 500.0));
    let mut frames = Vec::new();
    for pan in [(0.0, 0.0), (37.0, 23.0), (-210.0, 140.0)] {
        harness.view.pan(pan.0, pan.1);
        let frame = harness.settle();
        assert_eq!(frame.report.target, LevelKey::FULL);
        let stats = compositor.film_stats().expect("a film frame");
        assert_eq!(stats.uncovered, 0, "film input not drawn at pan {pan:?}");
        let map = harness
            .view
            .screen_to_stored()
            .and_then(|map| map.affine())
            .expect("an affine view");
        assert_eq!((map[0], map[3]), (1.0, 1.0), "1:1");
        frames.push(((map[4], map[5]), harness.pixels(&frame)));
    }
    install_film_renderer(None);
    harness.view.shutdown();
    let (width, height) = (VIEWPORT.0 as i64, VIEWPORT.1 as i64);
    let ((ax, ay), first) = &frames[0];
    for ((bx, by), other) in &frames[1..] {
        // Screen (x, y) in the first frame shows what (x + dx, y + dy) does
        // in the other.
        let (dx, dy) = ((ax - bx) as i64, (ay - by) as i64);
        assert_eq!(((ax - bx).fract(), (ay - by).fract()), (0.0, 0.0));
        let mut worst = 0_u8;
        let mut compared = 0_usize;
        for y in 0..height {
            for x in 0..width {
                let (ox, oy) = (x + dx, y + dy);
                if !(0..width).contains(&ox) || !(0..height).contains(&oy) {
                    continue;
                }
                let a = ((y * width + x) * 4) as usize;
                let b = ((oy * width + ox) * 4) as usize;
                for c in 0..3 {
                    worst = worst.max(first[a + c].abs_diff(other[b + c]));
                }
                compared += 1;
            }
        }
        assert!(compared > 0);
        assert!(
            worst <= 1,
            "a visible pixel changed by {worst} with the pan ({dx}, {dy})"
        );
    }
}

/// A wide 1:1 view whose film reads far past it, in a GPU cache that holds
/// the visible tiles but not the film's whole margin beside them, as a 2x
/// window on a 1080p screen does with a 50 MP photo. The margin used to be
/// protected like the visible tiles: once it filled the cache a visible
/// tile was refused twice, never asked for again, and the view stayed a
/// draft with nothing queued. Now the margin is read from a coarser level
/// when it does not fit: every pan settles with all visible tiles drawn
/// and the film's input covered, and nothing is refused.
#[test]
fn a_film_margin_that_fills_the_gpu_cache_never_starves_the_visible_tiles() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use viewport_renderer::film::install_film_renderer;
    let _turn = film_turn();
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let budget = 224 * 1024 * 1024;
    let mut harness = Harness::open_on(
        compositor.clone(),
        "pentax-k10d-iso100.pef",
        budget,
        ProcessVersion::LATEST,
    )
    .expect("harness");
    harness.view.set_viewport(2400, 520);
    install_film_renderer(Some(Arc::new(ReachingFilm { reach: 1400 })));
    harness.first_frame();
    let edits = EditParameters::with_process(harness.view.process(), ExposureEv::new(0.0).unwrap())
        .with_film(Some(image_domain::FilmEdit { key: 7 }));
    harness.set_edits(edits);
    harness.view.toggle_at((1200.0, 260.0));
    let mut coarser_margins = 0;
    for (step, (dx, dy)) in [
        (380.0, 110.0),
        (-380.0, -110.0),
        (900.0, 300.0),
        (-450.0, 0.0),
        (-900.0, -300.0),
        (0.0, 600.0),
        (700.0, -200.0),
        (-1300.0, 0.0),
        (380.0, -400.0),
        (1100.0, 300.0),
    ]
    .into_iter()
    .enumerate()
    {
        // A pan and a small correction just after it, as a trackpad gives.
        harness.view.pan(dx, dy);
        let _ = harness.compose();
        harness.view.pan(dx.signum() * 14.0, dy.signum() * 8.0);
        // Settled with nothing queued is never a draft.
        let frame = harness
            .settle_or_stall(Duration::from_secs(3))
            .unwrap_or_else(|report| {
                panic!(
                    "pan {step}: settled with {} of {} visible tiles; {:?}",
                    report.visible_resident,
                    report.visible_tiles,
                    harness.view.stats().gpu
                )
            });
        assert_eq!(frame.report.target, LevelKey::FULL, "pan {step}");
        let film = compositor.film_stats().expect("a film frame");
        assert_eq!(film.uncovered, 0, "film input not drawn at pan {step}");
        match frame.report.film_margin {
            FilmMargin::Tiles(LevelKey::FULL) => {}
            FilmMargin::Tiles(_) | FilmMargin::Plane => coarser_margins += 1,
            FilmMargin::None => panic!("no film margin at pan {step}"),
        }
    }
    // The case under test: the margin did not fit beside the visible tiles
    // and was read from a coarser level or the plane.
    assert!(coarser_margins > 0, "the margin always fit at 1:1");
    // What is protected always fits: a refused tile is how a view starved,
    // and how far it got depended on the order tiles arrived in.
    let gpu = harness.view.stats().gpu;
    assert_eq!(gpu.refused, 0, "{gpu:?}");
    install_film_renderer(None);
    harness.view.shutdown();
}

/// A view planned for more than the GPU cache holds, as a miscounted budget
/// would: its visible tiles are refused. It used to ask for them again
/// until a second refusal, then never, and stay a draft. Now each compose
/// after a refusal plans one level coarser, so the view settles on the
/// finest level whose tiles fit (the one a right budget plans), never the
/// plane while a tiled level fits. A value edit (a slider drag) keeps that
/// level; one that changes the stages kept per tile plans afresh.
#[test]
fn visible_tiles_the_cache_refuses_settle_one_level_coarser() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let mut harness = Harness::open_on(
        compositor,
        "pentax-k10d-iso100.pef",
        88 * 1024 * 1024,
        ProcessVersion::LATEST,
    )
    .expect("harness");
    // The 1:1 tiles of this view alone need more than the cache holds.
    harness.view.set_viewport(2400, 1200);
    harness.first_frame();
    harness.view.toggle_at((1200.0, 600.0));
    let fits = harness.settle().report.target;
    let level_of = |key: LevelKey| match key {
        LevelKey::Developed(level) => level,
        other => panic!("not a tiled level: {other:?}"),
    };
    assert!(
        matches!(fits, LevelKey::Developed(level) if level > 0),
        "1:1 should not fit this cache: {fits:?}"
    );
    assert_eq!(harness.view.stats().gpu.refused, 0);

    harness.view.set_planning_budget(Some(u64::MAX));
    let settled_levels = |harness: &mut Harness, what: &str| {
        let mut levels: Vec<u32> = Vec::new();
        let frame = harness
            .settle_or_stall_seeing(Duration::from_secs(3), &mut |report| {
                if let (Quality::Settled, LevelKey::Developed(level)) =
                    (report.quality, report.target)
                    && levels.last() != Some(&level)
                {
                    levels.push(level);
                }
            })
            .unwrap_or_else(|report| panic!("{what}: stuck as a draft: {report:?}"));
        (frame, levels)
    };
    for (step, (dx, dy)) in [(300.0, 90.0), (-600.0, -40.0)].into_iter().enumerate() {
        harness.view.pan(dx, dy);
        let (frame, levels) = settled_levels(&mut harness, &format!("pan {step}"));
        assert_eq!(frame.report.target, fits, "pan {step}");
        // One level coarser per compose, never skipping one that fits.
        assert!(
            levels.windows(2).all(|pair| pair[1] == pair[0] + 1),
            "pan {step}: levels {levels:?}"
        );
        if step == 0 {
            assert_eq!(levels.first(), Some(&0), "pan 0 planned 1:1 first");
        }
    }
    let refused = harness.view.stats().gpu.refused;
    assert!(refused > 0, "nothing was refused, so nothing fell back");

    // A value edit keeps the level: nothing finer is planned or refused.
    harness.set_exposure(0.5);
    let (frame, levels) = settled_levels(&mut harness, "after exposure");
    assert_eq!(frame.report.target, fits);
    assert_eq!(levels, [level_of(fits)], "after exposure");
    assert_eq!(harness.view.stats().gpu.refused, refused);

    // A spot keeps one more plane per tile: planned afresh from 1:1,
    // refused again, and stepped down one level at a time.
    let spot = image_domain::Spot {
        mode: image_domain::SpotMode::Heal,
        x: 0.5,
        y: 0.5,
        source_x: 0.55,
        source_y: 0.5,
        radius: 0.01,
        feather: 0.5,
        opacity: 1.0,
    };
    let process = harness.view.process();
    harness.set_edits(
        EditParameters::with_process(process, ExposureEv::new(0.5).unwrap())
            .with_spots(image_domain::Spots::new(&[spot]).unwrap()),
    );
    let (frame, levels) = settled_levels(&mut harness, "after a spot");
    assert_eq!(levels.first(), Some(&0), "after a spot: {levels:?}");
    assert!(
        levels.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "after a spot: levels {levels:?}"
    );
    assert!(harness.view.stats().gpu.refused > refused);
    // With the spot, 1:2 only just fits beside the fit plane and its own
    // spot and spatial outputs: it fits until the tile under the spot has
    // its spot output made too. So the view settles on 1:2 or on the
    // plane, whichever fitted as its tiles arrived; a right budget, which
    // counts that output, plans the plane. It is never coarser than that.
    harness.view.set_planning_budget(None);
    let right = harness.settle().report.target;
    let scale = |key: LevelKey| {
        harness
            .view
            .opened()
            .and_then(|opened| opened.pyramid.level(key))
            .map_or(0.0, |level| level.scale)
    };
    assert!(
        scale(frame.report.target) >= scale(right),
        "after a spot: settled on {:?}, a right budget plans {right:?}",
        frame.report.target
    );
    harness.view.shutdown();
}

/// [`ReachingFilm`] that also accepts work on the compositor's GPU path
/// (the only one a background Fit base uses). It submits nothing, so the
/// output's pixels are not checked.
struct GpuStandIn(ReachingFilm);

impl viewport_renderer::film::FilmRenderer for GpuStandIn {
    fn margin(&self, key: u64, pitch_um: f64) -> Result<usize, viewport_renderer::film::FilmError> {
        self.0.margin(key, pitch_um)
    }

    fn render_cpu(
        &self,
        request: &viewport_renderer::film::FilmRequest<'_>,
    ) -> Result<Vec<f32>, viewport_renderer::film::FilmError> {
        self.0.render_cpu(request)
    }

    fn render_gpu(
        &self,
        gpu: Option<(&wgpu::Device, &wgpu::Queue)>,
        request: &viewport_renderer::film::FilmRequest<'_>,
    ) -> Result<Vec<f32>, viewport_renderer::film::FilmError> {
        self.0.render_gpu(gpu, request)
    }

    fn render_on_gpu(
        &self,
        _: &wgpu::Device,
        _: &wgpu::Queue,
        _: &viewport_renderer::film::FilmGpuRequest<'_>,
    ) -> Result<(), viewport_renderer::film::FilmError> {
        Ok(())
    }
}

/// After a film change in a close-up, the Fit base for later pans is made
/// in the background, but never while a control is still held: a drag that
/// rests past the settle delay will move again, and a full Fit render
/// then would be thrown away and delay its next draft.
#[test]
fn the_film_base_warms_only_once_no_control_is_held() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use preview_service::develop::SETTLE_DELAY;
    use viewport_renderer::film::install_film_renderer;
    let _turn = film_turn();
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let mut harness = Harness::open_on(
        compositor.clone(),
        "pentax-k10d-iso100.pef",
        GPU_CACHE_BYTES,
        ProcessVersion::LATEST,
    )
    .expect("harness");
    harness.view.set_viewport(1200, 800);
    install_film_renderer(Some(Arc::new(GpuStandIn(ReachingFilm { reach: 4 }))));
    harness.first_frame();
    let film = |stops: f32, process| {
        EditParameters::with_process(process, ExposureEv::new(stops).unwrap())
            .with_film(Some(image_domain::FilmEdit { key: 7 }))
    };
    let process = harness.view.process();
    harness.set_edits(film(0.0, process));
    harness.settle();
    harness.view.apply_preset(ZoomPreset::Full);
    harness.settle();
    let idle = |harness: &mut Harness| {
        compositor
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
        let now = Instant::now();
        harness.view.warm_film_base(now).expect("warm");
    };

    harness.view.set_edit_drag(true);
    harness.set_edits(film(0.4, process));
    assert_eq!(
        harness.compose().expect("a draft").report.quality,
        Quality::Draft
    );
    // The pointer rests on the slider: the view settles, but stays held.
    std::thread::sleep(SETTLE_DELAY);
    let rested = harness.settle();
    assert_eq!(rested.report.quality, Quality::Settled);
    idle(&mut harness);
    assert!(!harness.view.has_film_base(), "no warm-up while held");

    harness.view.set_edit_drag(false);
    idle(&mut harness);
    assert!(harness.view.has_film_base(), "warmed once released");
    install_film_renderer(None);
    harness.view.shutdown();
}

/// Dragging a slider with a film look (#336) composes draft frames whose
/// film renders coarser (a smaller window); the frame settles at full
/// quality as soon as the drag ends, or once the pointer rests, and is then
/// exactly the frame of the same edits that never drafted.
#[test]
fn a_dragged_slider_drafts_the_film_and_settles_at_full_quality() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use preview_service::develop::SETTLE_DELAY;
    use viewport_renderer::film::{DRAFT_PIXELS, install_film_renderer};
    let _turn = film_turn();
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let mut harness = Harness::open_on(
        compositor.clone(),
        "pentax-k10d-iso100.pef",
        GPU_CACHE_BYTES,
        ProcessVersion::LATEST,
    )
    .expect("harness");
    // A 5K-class Fit: the film window is well over the draft's budget.
    harness.view.set_viewport(2400, 1600);
    install_film_renderer(Some(Arc::new(ReachingFilm { reach: 4 })));
    harness.first_frame();
    let film = |stops: f32, process| {
        EditParameters::with_process(process, ExposureEv::new(stops).unwrap())
            .with_film(Some(image_domain::FilmEdit { key: 7 }))
    };
    let process = harness.view.process();
    harness.set_edits(film(0.0, process));
    let settled = harness.settle();
    let expected = harness.pixels(&settled);
    let full = compositor.film_stats().expect("a film frame");
    assert_eq!(full.draft, 1);
    assert!(compositor.film_cache_bytes() > 0);

    harness.view.set_edit_drag(true);
    for stops in [0.3, 0.6, 0.0] {
        harness.set_edits(film(stops, process));
        assert_eq!(compositor.film_cache_bytes(), 0);
        let frame = harness.compose().expect("a draft frame");
        assert_eq!(frame.report.quality, Quality::Draft);
        let draft = compositor.film_stats().expect("a film frame");
        // Each new content generation renders even if the slider comes
        // back to its starting value.
        assert!(!draft.reused, "{draft:?}");
        assert!(draft.draft > 1, "{draft:?}");
        assert!(draft.window.0 * draft.window.1 <= DRAFT_PIXELS);
        assert!(draft.window.0 * draft.window.1 * 3 < full.window.0 * full.window.1);
    }
    // Resting: the view settles on its own after the settle delay.
    let now = Instant::now();
    assert!(!harness.view.needs_compose(now));
    assert!(harness.view.needs_compose(now + SETTLE_DELAY));
    // Released: at once, at full quality, as if it never drafted.
    harness.view.set_edit_drag(false);
    assert!(harness.view.needs_compose(Instant::now()));
    let frame = harness.compose().expect("the settled frame");
    assert_eq!(frame.report.quality, Quality::Settled);
    assert_eq!(compositor.film_stats().expect("a film frame").draft, 1);
    assert_eq!(harness.pixels(&frame), expected);
    // A slider after the film (Tone Curve) keeps the film: each drag frame
    // reuses the kept output at full quality, and nothing waits to settle.
    // Also where the cap is smaller than the output (a small machine).
    compositor.set_film_cache_cap(8 << 20);
    let kept = compositor.film_cache_bytes();
    assert!(kept > 8 << 20, "the last output is over the cap");
    // Past the exposure drag's settle delay, as a hand moving to another
    // slider is.
    std::thread::sleep(SETTLE_DELAY);
    harness.view.set_edit_drag(true);
    for middle in [160, 200, 140] {
        let curves = image_domain::ToneCurves {
            point: image_domain::PointCurve::new(&[[0, 0], [128, middle], [255, 255]]).unwrap(),
            ..image_domain::ToneCurves::IDENTITY
        };
        harness.set_edits(film(0.0, process).with_curves(curves));
        assert_eq!(compositor.film_cache_bytes(), kept);
        let frame = harness.compose().expect("a curves frame");
        assert_eq!(frame.report.quality, Quality::Settled);
        let stats = compositor.film_stats().expect("a film frame");
        assert!(stats.reused && stats.draft == 1, "{stats:?}");
        assert_ne!(harness.pixels(&frame), expected, "the new curve");
    }
    assert!(!harness.view.needs_compose(Instant::now() + SETTLE_DELAY));
    harness.view.set_edit_drag(false);
    // Wheel/pinch zooms stay at Draft while moving, but landing at Fit
    // can publish the settled frame without waiting for another event.
    let anchor = (1200.0, 800.0);
    harness.view.zoom_at(2.0, anchor);
    assert_eq!(
        harness.compose().expect("zooming in").report.quality,
        Quality::Draft
    );
    harness.view.zoom_at(0.25, anchor);
    let fit = harness.compose().expect("back at Fit");
    assert!(harness.view.view().expect("view").is_fit());
    assert_eq!(fit.report.quality, Quality::Settled);
    assert_eq!(fit.report.visible_resident, fit.report.visible_tiles);
    assert_eq!(compositor.film_stats().expect("film at Fit").draft, 1);
    // Then a white balance drag with the view still: the resident planes draw
    // corrected, and the film renders a draft of them instead of showing
    // the last full-quality film.
    harness.view.set_edit_drag(true);
    let tungsten = WhiteBalance::Custom(TemperatureTint::new(3200.0, 0.0));
    harness.set_edits(film(0.0, process).with_white_balance(tungsten));
    let frame = harness.compose().expect("a draft frame");
    assert_eq!(frame.report.quality, Quality::Draft);
    let draft = compositor.film_stats().expect("a film frame");
    assert!(!draft.reused && draft.draft > 1, "{draft:?}");
    assert_ne!(harness.pixels(&frame), expected, "the new white balance");
    harness.view.set_film_cache_enabled(false);
    assert_eq!(compositor.film_cache_bytes(), 0);
    install_film_renderer(None);
    harness.view.shutdown();
}

/// A detail preview (#127) shows the sharpening as grey, without the film,
/// and the session moves the film's content number with it. After it is
/// turned off, a pan before the next settle renders the photo's film rather
/// than moving the last one: the frame is the settled frame of that view
/// (a small window drafts at full quality) (#336).
#[test]
fn a_pan_after_a_detail_preview_shows_the_photos_film() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use viewport_renderer::film::install_film_renderer;
    let _turn = film_turn();
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let mut harness = Harness::open_on(
        compositor.clone(),
        "pentax-k10d-iso100.pef",
        GPU_CACHE_BYTES,
        ProcessVersion::LATEST,
    )
    .expect("harness");
    install_film_renderer(Some(Arc::new(ReachingFilm { reach: 4 })));
    harness.first_frame();
    let edits = EditParameters::with_process(harness.view.process(), ExposureEv::new(0.0).unwrap())
        .with_film(Some(image_domain::FilmEdit { key: 7 }))
        .with_sharpening(SharpeningControls {
            amount: 150.0,
            masking: 80.0,
            ..SharpeningControls::DEFAULT
        });
    harness.set_edits(edits);
    harness.view.toggle_at((300.0, 500.0));
    harness.settle();
    assert_eq!(compositor.film_stats().expect("a film frame").draft, 1);
    harness.view.set_detail_preview(SpatialPreview::Mask);
    assert_eq!(compositor.film_cache_bytes(), 0);
    let mask = harness.settle();
    assert!(
        harness
            .pixels(&mask)
            .chunks_exact(4)
            .all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2]),
        "the mask preview is grey, without the film"
    );
    harness.view.set_detail_preview(SpatialPreview::Off);
    // Two pixels: the last film still covers the view.
    harness.view.pan(2.0, 1.0);
    let frame = harness.compose().expect("a draft frame");
    assert_eq!(frame.report.quality, Quality::Draft);
    let stats = compositor.film_stats().expect("a film frame");
    // Not the last film moved: the preview changed the content.
    assert!(!stats.reused, "{stats:?}");
    let draft = harness.pixels(&frame);
    let settled = harness.settle();
    assert!(
        draft == harness.pixels(&settled),
        "the photo's film, not the preview's"
    );
    // The pool parks the previous view when another photo opens: only its
    // last film output stays (#526).
    let before = compositor.film_cache_bytes();
    assert!(before > 0);
    harness.view.park();
    let parked = compositor.film_cache_bytes();
    assert!(parked > 0 && parked <= before, "{parked} of {before}");
    install_film_renderer(None);
    harness.view.shutdown();
}

/// [`ReachingFilm`] that counts the film renders it runs.
struct CountingFilm(ReachingFilm, Arc<std::sync::atomic::AtomicUsize>);

impl viewport_renderer::film::FilmRenderer for CountingFilm {
    fn margin(&self, key: u64, pitch_um: f64) -> Result<usize, viewport_renderer::film::FilmError> {
        self.0.margin(key, pitch_um)
    }

    fn render_cpu(
        &self,
        request: &viewport_renderer::film::FilmRequest<'_>,
    ) -> Result<Vec<f32>, viewport_renderer::film::FilmError> {
        self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.0.render_cpu(request)
    }

    fn render_gpu(
        &self,
        _: Option<(&wgpu::Device, &wgpu::Queue)>,
        request: &viewport_renderer::film::FilmRequest<'_>,
    ) -> Result<Vec<f32>, viewport_renderer::film::FilmError> {
        self.render_cpu(request)
    }
}

/// Stepping back to a photo with a film look (#526): its parked view keeps
/// its last film output, so showing it again under the same edits shows
/// that output instead of running the film again. Other film edits run it
/// again.
#[test]
fn a_parked_view_shows_its_film_again_without_running_it() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use viewport_renderer::film::install_film_renderer;
    let _turn = film_turn();
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let mut harness = Harness::open_on(
        compositor.clone(),
        "pentax-k10d-iso100.pef",
        GPU_CACHE_BYTES,
        ProcessVersion::LATEST,
    )
    .expect("harness");
    harness.view.set_viewport(1200, 800);
    let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    install_film_renderer(Some(Arc::new(CountingFilm(
        ReachingFilm { reach: 4 },
        Arc::clone(&runs),
    ))));
    let runs = || runs.load(std::sync::atomic::Ordering::Relaxed);
    harness.first_frame();
    let process = harness.view.process();
    let film = |stops: f32| {
        EditParameters::with_process(process, ExposureEv::new(stops).unwrap())
            .with_film(Some(image_domain::FilmEdit { key: 7 }))
    };
    harness.set_edits(film(0.0));
    let settled = harness.settle();
    let expected = harness.pixels(&settled);
    let before = runs();
    assert!(before > 0);

    harness.view.park();
    harness.view.activate(film(0.0));
    let again = harness.settle();
    assert_eq!(runs(), before, "the film did not run again");
    let stats = compositor.film_stats().expect("a film frame");
    assert!(stats.reused && stats.draft == 1, "{stats:?}");
    assert_eq!(harness.pixels(&again), expected);

    // Shown again, the kept output is the view's own last output: a small
    // cap keeps it, and a curve (after the film) reuses it.
    compositor.set_film_cache_cap(1 << 20);
    assert!(compositor.film_cache_bytes() > 1 << 20);
    let curves = image_domain::ToneCurves {
        point: image_domain::PointCurve::new(&[[0, 0], [128, 160], [255, 255]]).unwrap(),
        ..image_domain::ToneCurves::IDENTITY
    };
    harness.set_edits(film(0.0).with_curves(curves));
    harness.settle();
    assert_eq!(runs(), before, "the curve reuses the film");
    compositor.set_film_cache_cap(512 << 20);
    harness.set_edits(film(0.0));
    harness.settle();

    harness.view.park();
    harness.view.activate(film(0.5));
    let brighter = harness.settle();
    assert!(runs() > before, "other edits run the film");
    assert_ne!(harness.pixels(&brighter), expected);

    // A parked view's output counts under the cap: on a full cache it goes
    // (the visible view's last output stays whatever the cap).
    compositor.set_film_cache_cap(1 << 20);
    assert!(compositor.film_cache_bytes() > 1 << 20);
    harness.view.park();
    assert_eq!(compositor.film_cache_bytes(), 0);
    install_film_renderer(None);
    harness.view.shutdown();
}

fn write_png(path: &std::path::Path, rgba: &[u8]) {
    let file = std::fs::File::create(path).expect("snapshot file");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), VIEWPORT.0, VIEWPORT.1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(rgba).expect("png data");
}

/// Review evidence, not an assertion: with
/// `PHOTO_WORKFLOW_DEVELOP_SNAPSHOT=/some/dir` set, writes the draft, settled
/// Fit, 1:2, 100 %, click-anchored 100 % and +1 EV frames of every public
/// fixture as PNGs.
#[test]
fn snapshots_of_the_develop_view_when_requested() {
    let Some(directory) = std::env::var_os("LYSARKIV_DEVELOP_SNAPSHOT")
        .or_else(|| std::env::var_os("PHOTO_WORKFLOW_DEVELOP_SNAPSHOT"))
    else {
        return;
    };
    require_raw_fixtures!(@three);
    let directory = PathBuf::from(directory);
    std::fs::create_dir_all(&directory).expect("snapshot directory");
    for (name, stem) in [
        ("fujifilm-gfx-50r-iso100-compressed.raf", "gfx50r"),
        ("fujifilm-x-pro2-iso500-compressed.raf", "xpro2"),
        ("pentax-k10d-iso100.pef", "k10d"),
    ] {
        let Some(mut harness) = Harness::open(name, GPU_CACHE_BYTES) else {
            return;
        };
        let save = |harness: &mut Harness, frame: &ComposedFrame, stage: &str| {
            let rgba = harness.pixels(frame);
            write_png(&directory.join(format!("{stem}-{stage}.png")), &rgba);
        };
        let draft = harness.first_frame();
        save(&mut harness, &draft, "1-draft");
        let fit = harness.settle();
        save(&mut harness, &fit, "2-fit");
        harness.view.apply_preset(ZoomPreset::Half);
        let half = harness.settle();
        save(&mut harness, &half, "3-half");
        harness.view.apply_preset(ZoomPreset::Fit);
        harness.settle();
        // A click a third of the way across and down the viewport.
        harness
            .view
            .toggle_at((f64::from(VIEWPORT.0) / 3.0, f64::from(VIEWPORT.1) / 3.0));
        let clicked = harness.settle();
        save(&mut harness, &clicked, "4-click-100");
        harness.set_exposure(1.0);
        let brighter = harness.settle();
        save(&mut harness, &brighter, "5-click-100-plus1ev");
        harness.view.shutdown();
    }
}

/// A wide, short crop (an XPan's 65:24) with a film look, in a GPU cache
/// about as full at 1:1 as a laptop's: Fit shows 1:2 tiles, as it does for
/// a 50 MP photo, and 1:1 needs about all the cache. Two things used to
/// leave the view a draft for good (after #515):
/// - At 1:1, a frame also drew whatever other tiles were resident (the 1:2
///   tiles Fit left under the visible ones). Nothing protected them, so
///   their stage outputs were evicted and made again under new ids, the
///   film's input never repeated, and a film job started over at every
///   compose: no frame after a film change was shown.
/// - Gliding back to Fit, the landing tiles shared the cache with the 1:1
///   tiles still drawn, were refused twice and never asked for again.
#[test]
fn a_wide_crop_with_a_film_settles_after_each_zoom() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use viewport_renderer::film::install_film_renderer;
    let _turn = film_turn();
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let viewport = (1800, 660);
    let anchor = (900.0, 330.0);
    // A small fit plane, so the crop's Fit reads 1:2 tiles.
    let config = DevelopConfig {
        fit_plane_max_pixels: 1_000_000,
        ..DevelopConfig::default()
    };
    let geometry = Geometry {
        crop: Some(CropRect::new(0.0, 0.22, 1.0, 0.56)),
        ..Geometry::default()
    };
    let open = |budget_mib: u64| {
        let mut harness = Harness::open_configured(
            compositor.clone(),
            "pentax-k10d-iso100.pef",
            budget_mib * 1024 * 1024,
            ProcessVersion::LATEST,
            config,
        )?;
        harness.view.set_viewport(viewport.0, viewport.1);
        harness.wait_opened();
        let process = harness.view.process();
        Some((harness, process))
    };
    let film = |process, key| {
        EditParameters::with_process(process, ExposureEv::new(0.0).unwrap())
            .with_geometry(geometry)
            .with_film(Some(image_domain::FilmEdit { key }))
    };
    let settled = |harness: &mut Harness, what: &str| {
        let frame = harness
            .settle_or_stall(Duration::from_secs(3))
            .unwrap_or_else(|report| {
                panic!(
                    "{what}: settled with {} of {} visible tiles; {:?}",
                    report.visible_resident,
                    report.visible_tiles,
                    harness.view.stats().gpu
                )
            });
        // The first settled frame can still lack a margin tile's stage
        // output; the frame after it draws the whole plan.
        let mut draws = frame.report.draws;
        loop {
            let pumped = harness.view.pump_wait(Duration::from_millis(20));
            assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
            match harness.compose() {
                Ok(next) if next.report.draws == draws => return next,
                Ok(next) => draws = next.report.draws,
                Err(ComposeOutcome::NotReady) => {}
                Err(other) => panic!("{what}: unexpected {other:?}"),
            }
        }
    };
    install_film_renderer(Some(Arc::new(ReachingFilm { reach: 700 })));

    // A cache where the 1:1 margin is read from 1:2 tiles. The same 1:1
    // view, opened straight at 1:1, draws just its plan.
    let (mut straight, process) = open(116).expect("GPU");
    straight.set_edits(film(process, 7));
    straight.view.toggle_at(anchor);
    let planned = settled(&mut straight, "straight to 1:1").report;
    assert_eq!(planned.target, LevelKey::FULL);
    straight.view.shutdown();

    let zoomed_in = |budget_mib: u64| {
        let (mut harness, process) = open(budget_mib).expect("GPU");
        harness.set_edits(film(process, 7));
        let fit = settled(&mut harness, "fit").report;
        assert_eq!(fit.target, LevelKey::Developed(1), "Fit reads 1:2 tiles");
        harness
            .view
            .toggle_at_over(anchor, Duration::from_millis(150));
        let full = settled(&mut harness, "1:1").report;
        assert_eq!(full.target, LevelKey::FULL);
        harness.set_edits(film(process, 8));
        let changed = settled(&mut harness, "film changed at 1:1").report;
        (harness, full, changed)
    };
    let (harness, full, changed) = zoomed_in(116);
    assert_eq!(
        full.film_margin,
        FilmMargin::Tiles(LevelKey::Developed(1)),
        "the margin should not fit at 1:1 here"
    );
    // Fit's tiles are still resident under the visible ones, but are not
    // drawn: the film reads only what is planned and kept.
    assert_eq!(full.draws, planned.draws, "after Fit");
    assert_eq!(changed.draws, planned.draws, "after a film change");
    harness.view.shutdown();

    // A cache where 1:1 and its margin fit, but not beside the Fit tiles.
    let (mut harness, ..) = zoomed_in(140);
    let refused = harness.view.stats().gpu.refused;
    harness
        .view
        .toggle_at_over(anchor, Duration::from_millis(150));
    let back = settled(&mut harness, "back to Fit").report;
    assert_eq!(back.target, LevelKey::Developed(1));
    // The case under test: landing tiles were refused mid-glide.
    assert!(
        harness.view.stats().gpu.refused > refused,
        "nothing was refused on the way back to Fit"
    );
    install_film_renderer(None);
    harness.view.shutdown();
}
