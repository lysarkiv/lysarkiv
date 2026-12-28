//! The stage benchmark (#29): one JSON line per stage and input on stdout,
//! headless. `cargo xtask bench` runs it (with the desktop's UI tick stage),
//! adds the run's revision and machine, appends the lines to the history and
//! compares them with a baseline; run it alone only to debug a stage:
//!
//! ```text
//! cargo run --release --locked -p preview-service --example stage_bench -- \
//!     [--repeats N] [--viewport WxH] <raw>...
//! ```
//!
//! Stages, each measured as process CPU time (user + system, every thread)
//! and wall time per sample, reported as the median of the samples:
//!
//! - `decode_cold`: RAW decode into a `MosaicSource` (what the Develop view's
//!   open thread does before binning), the first decode in a new process.
//!   The file is usually in the OS cache: cold means a cold process, not a
//!   cold disk.
//! - `decode_warm`: the same decode again in a process that has decoded it.
//! - `draft_render`: a freshly opened view at Fit, from the decoded source
//!   being ready to the first composed frame (the binned draft).
//! - `settled_render`: on the same view, from that first frame to Fit being
//!   settled. Near zero where the first frame is already the settled plane
//!   (the GFX 50R at 2560x1600).
//! - `zoom_render`: on the same view, Fit to 100 % (`ZoomPreset::Full`,
//!   centred) to the settled frame; no visible 1:1 tile was developed
//!   before. Near zero where Fit is already 1:1 (the K10D).
//! - `drag_frame`: one white balance drag tick at Fit (a new temperature
//!   each time): edit, compose and GPU idle. The resident planes are drawn
//!   with a colour correction; nothing is developed (#59).
//! - `warp_drag_frame`: one perspective and distortion slider tick at Fit
//!   (#121; Vertical and Distortion change each time): edit, re-frame,
//!   compose through the warped map and GPU idle. Geometry is not in any
//!   stage key, so `stage_runs` (source, linear and spatial runs during the
//!   ticks) stays zero.
//! - `pan_frame` and `distortion_pan_frame`: one drag pan tick at 100 %
//!   (`ZoomPreset::Full`; 48 physical pixels right then back along a short
//!   track): pan, compose at draft quality and GPU idle, with the lens
//!   profile's correction (#92) off and on. The Develop view frames
//!   through the profile from process 7 where the file has one (the
//!   Fujifilm RAFs), so `distortion_pan_frame` composes through the
//!   warped map; `detail.lens` says whether it did (false for the K10D,
//!   whose two stages are the same work). `tiles` counts the tiles
//!   developed during the ticks.
//! - `sharpen_drag_frame`: one sharpening slider tick at Fit (#127; a new
//!   Amount each time, Masking 30 so the edge mask is computed too): edit,
//!   compose and GPU idle. Sharpening is only in the spatial stage's key,
//!   so `stage_runs` counts spatial runs and no source or linear ones.
//! - `histogram_frame`: one exposure slider tick at Fit with the Develop
//!   panel's histogram on (#144; a new Exposure each time): edit, compose,
//!   count the frame's histogram on the GPU and wait for its 4 KiB of
//!   counts. `detail` has the median of the same ticks without the
//!   histogram (`plain_ms`) and with the clipping overlay too
//!   (`overlay_ms`), and `stage_runs` (source, linear and spatial runs:
//!   zero, as exposure is in the final pass only) and the frame readbacks
//!   (zero) during the ticks.
//! - `presence_drag_frame`: one Clarity slider tick at Fit with Texture 30
//!   on (#128; a new Clarity each time): edit, compose and GPU idle. Both
//!   bands run in the spatial stage, Clarity against the draft's low-res
//!   base, so `stage_runs` counts spatial runs and no source or linear
//!   ones.
//! - `defringe_drag_frame`: one Lens ▸ Defringe Purple Amount tick at Fit
//!   (#173; a new amount each time, Green 8 on): edit, compose and GPU
//!   idle. Defringe is the spatial stage's pre-pass, so `stage_runs` counts
//!   spatial runs and no source or linear ones; set it against
//!   `sharpen_drag_frame`, the stage without it.
//! - `spot_drag_frame`: one spot drag tick at Fit (#131; a healed spot
//!   moves a little each time, its source fixed): edit, re-blend the tiles
//!   under the spot's old and new place and settle. The pre-spot source
//!   planes stay resident, so `stage_runs` counts spot blends (`spots`),
//!   healed patches (`heals`) and the linear and spatial runs of those
//!   tiles only, and no source (RAW decode) runs.
//! - `lut_strength_drag_frame`: one LUT Strength slider tick at Fit (#81;
//!   a generated 33-point LUT on the F-Log2 input, the costliest, at a new
//!   strength each time): edit, compose with the LUT's tetrahedral lookup
//!   in the final pass and GPU idle. `detail` has the median of exposure
//!   ticks without a LUT (`plain_ms`) and with it (`lut_ms`); the LUT is in
//!   the final pass only, so `stage_runs` stays zero.
//! - `vignetting_drag_frame`: one Lens ▸ Vignetting Correction tick at Fit
//!   (#189; Hardness 30, Roundness 60, with a −40 post-crop vignette on):
//!   edit, compose and GPU idle. `detail` has the median of exposure
//!   ticks without vignettes (`plain_ms`) and with both (`vignetted_ms`);
//!   both are in the final pass, so `stage_runs` stays zero.
//! - `mask_drag_frame`: one mask handle drag tick at Fit (#198; the first
//!   of 16 masks, a linear one, moves a little each time; the others are
//!   seven more linear and eight radial masks over the frame, each with
//!   Exposure, a tone edit and Temp): edit, compose and GPU idle. `detail` has
//!   the median of exposure ticks without masks (`plain_ms`), of the drag
//!   with one mask (`one_ms`) and with 16 (`sixteen_ms`, the samples), and
//!   of exposure ticks under the 16 masks (`masked_exposure_ms`); masks are
//!   in the final pass only, so `stage_runs` stays zero.
//! - `mask_presence_drag_frame`: one drag tick of a radial mask with
//!   Texture 60 and Clarity 40 at Fit (#198 step 4): edit, compose and GPU
//!   idle. Local Texture and Clarity are in the spatial stage, so the
//!   tick re-runs it on the planes under the mask's old and new support
//!   (`stage_runs.spatial`) and never the decode or linear stage. `detail`
//!   has the median of exposure ticks without masks (`plain_ms`).
//! - `brush_stroke_frame`: one tick of a brush stroke painted at Fit
//!   (#198 step 5; radius 3 % of the long side, the pointer moving along
//!   the photo): the painter's raster update, edit, compose (the layer's
//!   upload included) and GPU idle, over 15 committed brush masks of two
//!   strokes each (16 in all). `detail` has the median tick of a stroke on
//!   the only mask (`one_ms`), the painter's share of a tick
//!   (`paint_ms`), and the memory: the painter's planes
//!   (`painter_bytes`), the raster cache (`cached_raster_bytes`, its
//!   entries), the GPU layers (`gpu_layer_bytes`) and the interned
//!   strokes (`interned_bytes`).
//! - `brush_presence_stroke_frame`: the same stroke on its own mask with
//!   Texture 40 as well: each tick reruns the spatial stage of the planes
//!   under the stroke (`stage_runs.spatial`).
//! - `range_mask_drag_frame`: one range slider drag tick at Fit (#198
//!   step 6): `mask_drag_frame`'s 16 masks, each narrowed to the bright
//!   (intersect a luminance range, whose Low moves each tick) and without
//!   the blue (subtract a colour range). `detail` has the drag with one
//!   such mask (`one_ms`) and 16 (`sixteen_ms`, the samples), and exposure
//!   ticks under the 16 (`ranged_exposure_ms`); in the final pass only.
//! - `range_presence_drag_frame`: the luminance range's Low dragged on a
//!   range-only mask with Texture 60 and Clarity 40: a range reaches every
//!   plane, so each tick reruns every plane's spatial stage.
//! - `gpu_readback`: reading one composed viewport frame back as RGBA8
//!   (`DevelopView::read_frame`); the app itself never does this (#25).
//! - `export_full`: a full-resolution JPEG export (quality 90, metadata),
//!   decode included, through `render_core::export_jpeg`.
//! - `export_defringe`: the same export with Lens ▸ Defringe Purple 10 and
//!   Green 10 (#173); `detail` has the develop time per output pixel.
//! - `export_masks_1` and `export_masks_16`: the same export under the
//!   first one and all 16 of `mask_drag_frame`'s masks (#198); `detail`
//!   has the develop time per output pixel (`develop_ns_per_px`) to set
//!   against `export_full`'s.
//! - `export_detail_masks_1` and `export_detail_masks_16`: the same, with
//!   Texture and Clarity on every mask as well (#198 step 4), so the
//!   spatial stage takes its local kernel.
//! - `export_range_masks_1`, `export_range_masks_16` and
//!   `export_range_detail_masks_16`: the same exports with every mask
//!   narrowed by `range_mask_drag_frame`'s two ranges (#198 step 6), the
//!   last with Texture and Clarity too.
//! - `export_brush_masks_1` and `export_brush_masks_16`: the same export
//!   under one and 16 brush masks of two strokes each (#198 step 5), each
//!   export rasterising them afresh (a cold raster cache, the worst case);
//!   `detail` has `rasterise_ms`, the rasterising alone.
//! - `developed_thumbnail`: one Library thumbnail of an edited photo
//!   (#108) as its background renderer makes it: decode, then a 512 px
//!   render from the binned source (`SourceScale::Binned`) on one strip
//!   worker, with a white balance, exposure and saturation -100 edit. JPEG
//!   encoding (about 1 ms) is left out.
//!
//! Prints numbers and file names only, never pixels.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use develop_pyramid::{PresentationRejection, Quality, SourceId, ZoomPreset};
use develop_settings::{WhiteBalanceAdjustments, WhiteBalanceMode};
use image_domain::{
    Dimensions, EditParameters, ExposureEv, FrameIdentity, FrameSession, ImageId, ProcessVersion,
    TemperatureTint, WhiteBalance,
};
use preview_service::develop::{
    ComposeOutcome, ComposedFrame, DevelopConfig, DevelopView, GPU_CACHE_BYTES,
};
use raw_loader::{MosaicSource, RawDecoder};
use render_core::export::{ExportOptions, OverwritePolicy, export_jpeg};
use render_core::{DevelopSettings, RenderControl, RenderRequest, SourceScale};
use serde_json::{Value, json};
use viewport_renderer::TiledCompositor;

const USAGE: &str = "usage: stage_bench [--repeats N] [--viewport WxH] <raw>...";
/// Drag ticks and readbacks per input; they are a few milliseconds each.
const TICKS: usize = 30;
/// Exports per input at most: a full GFX 50R export takes seconds.
const EXPORTS: usize = 3;

/// How long a settle may see no progress, with nothing pending and some
/// visible tiles still missing, before it is recorded as stalled. A guard:
/// before #115 was fixed, tiles refused by the GPU cache were never asked
/// for again and the settle never finished.
const STALL: Duration = Duration::from_secs(1);

/// The end of a settle.
struct Settled {
    frame: ComposedFrame,
    /// When the frame last changed: the settled frame, or the last
    /// progress before a stall.
    end: (Instant, Option<Duration>),
    /// Visible tiles still not current when the settle stalled.
    missing: usize,
}

/// Settles of one stage that stalled.
#[derive(Default)]
struct Stalls {
    count: usize,
    missing: usize,
}

impl Stalls {
    fn add(&mut self, settled: &Settled) {
        if settled.missing > 0 {
            self.count += 1;
            self.missing = self.missing.max(settled.missing);
        }
    }

    /// `detail` plus the stalls, if any.
    fn detail(&self, mut detail: Value) -> Value {
        if self.count > 0 {
            detail["stalled"] = json!(self.count);
            detail["missing_tiles"] = json!(self.missing);
            eprintln!(
                "  warning: {} settle(s) stalled with up to {} visible tile(s) never re-developed",
                self.count, self.missing
            );
        }
        detail
    }
}

/// One measurement: process CPU time (all threads) and wall time.
#[derive(Clone, Copy, Debug)]
struct Sample {
    cpu: Option<Duration>,
    wall: Duration,
}

/// Measures from [`Meter::start`] to [`Meter::stop`].
struct Meter {
    cpu: Option<Duration>,
    wall: Instant,
}

impl Meter {
    fn start() -> Self {
        Self {
            cpu: cpu_time(),
            wall: Instant::now(),
        }
    }

    fn stop(self) -> Sample {
        self.stop_at((Instant::now(), cpu_time()))
    }

    /// The sample up to an earlier `(wall, cpu)` reading.
    fn stop_at(self, (wall, cpu): (Instant, Option<Duration>)) -> Sample {
        Sample {
            cpu: self.cpu.zip(cpu).map(|(from, to)| to.saturating_sub(from)),
            wall: wall.saturating_duration_since(self.wall),
        }
    }
}

/// User plus system CPU time of this process, every thread included.
#[cfg(unix)]
fn cpu_time() -> Option<Duration> {
    // SAFETY: getrusage only writes the zeroed struct it is given.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        (libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0).then_some(usage)
    }?;
    let time = |value: libc::timeval| {
        Duration::from_secs(value.tv_sec as u64) + Duration::from_micros(value.tv_usec as u64)
    };
    Some(time(usage.ru_utime) + time(usage.ru_stime))
}

#[cfg(not(unix))]
fn cpu_time() -> Option<Duration> {
    None
}

/// The 1, 5 and 15 minute load averages.
#[cfg(unix)]
fn load_average() -> Option<[f64; 3]> {
    let mut loads = [0.0_f64; 3];
    // SAFETY: getloadavg writes at most `3` values into `loads`.
    let count = unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) };
    (count == 3).then_some(loads)
}

#[cfg(not(unix))]
fn load_average() -> Option<[f64; 3]> {
    None
}

fn ms(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 1e6).round() / 1e3
}

/// Median, minimum and maximum in milliseconds.
fn spread(mut values: Vec<Duration>) -> Option<(f64, f64, f64)> {
    if values.is_empty() {
        return None;
    }
    values.sort();
    let middle = values.len() / 2;
    let median = if values.len().is_multiple_of(2) {
        (values[middle - 1] + values[middle]) / 2
    } else {
        values[middle]
    };
    Some((ms(median), ms(values[0]), ms(values[values.len() - 1])))
}

/// What every stage record shares.
struct Context<'a> {
    input: &'a str,
    gpu: &'a str,
}

/// Prints one stage's JSON line.
fn emit(
    context: &Context<'_>,
    stage: &str,
    unit: &str,
    load: Option<[f64; 3]>,
    samples: &[Sample],
    detail: Value,
) {
    let wall = spread(samples.iter().map(|sample| sample.wall).collect());
    let cpu: Option<Vec<Duration>> = samples.iter().map(|sample| sample.cpu).collect();
    let cpu = cpu.and_then(spread);
    let (wall_ms, wall_min, wall_max) = wall.expect("at least one sample");
    let mut record = json!({
        "stage": stage,
        "input": context.input,
        "unit": unit,
        "iterations": samples.len(),
        "cpu_ms": Value::Null,
        "wall_ms": wall_ms,
        "wall_ms_min": wall_min,
        "wall_ms_max": wall_max,
        "load_avg": load,
        "gpu": context.gpu,
    });
    if let Some((median, min, max)) = cpu {
        record["cpu_ms"] = json!(median);
        record["cpu_ms_min"] = json!(min);
        record["cpu_ms_max"] = json!(max);
    }
    if !detail.is_null() {
        record["detail"] = detail;
    }
    println!("{record}");
    eprintln!(
        "  {stage:<15} {:>10} cpu ms {:>10.2} wall ms ({} × {unit})",
        cpu.map_or("-".to_owned(), |(median, ..)| format!("{median:.2}")),
        wall_ms,
        samples.len()
    );
}

/// The decode the Develop view's open thread runs.
fn decode(path: &Path) -> MosaicSource {
    let camera = RawDecoder.decode(path).expect("decode");
    MosaicSource::for_process(camera, ProcessVersion::LATEST).expect("mosaic source")
}

/// `--decode-once PATH`: one decode in this fresh process, as JSON.
fn decode_once(path: &Path) {
    let meter = Meter::start();
    let source = decode(path);
    let sample = meter.stop();
    std::hint::black_box(&source);
    println!(
        "{}",
        json!({
            "cpu_ms": sample.cpu.map(ms),
            "wall_ms": ms(sample.wall),
        })
    );
}

fn decode_cold(path: &Path, repeats: usize) -> Vec<Sample> {
    let exe = std::env::current_exe().expect("current exe");
    (0..repeats)
        .map(|_| {
            let output = Command::new(&exe)
                .arg("--decode-once")
                .arg(path)
                .output()
                .expect("decode child");
            assert!(
                output.status.success(),
                "decode child failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let value: Value = serde_json::from_slice(&output.stdout).expect("child JSON");
            let duration = |key: &str| {
                value[key]
                    .as_f64()
                    .map(|ms| Duration::from_secs_f64(ms / 1e3))
            };
            Sample {
                cpu: duration("cpu_ms"),
                wall: duration("wall_ms").expect("wall_ms"),
            }
        })
        .collect()
}

fn decode_warm(path: &Path, repeats: usize) -> Vec<Sample> {
    std::hint::black_box(decode(path));
    (0..repeats)
        .map(|_| {
            let meter = Meter::start();
            let source = decode(path);
            let sample = meter.stop();
            drop(std::hint::black_box(source));
            sample
        })
        .collect()
}

/// The open Develop view and its edit session, as the desktop drives them.
struct Develop {
    view: DevelopView,
    session: FrameSession,
    identity: FrameIdentity,
    output: Dimensions,
    edits: EditParameters,
    /// The next custom temperature: every change uses a white balance no
    /// tile was developed under, so no CPU-cached tile is reused.
    temperature: f32,
}

impl Develop {
    /// Opens `path` at Fit and composes until settled. Returns the view,
    /// the draft render (decoded mosaic to the first frame) and the settled
    /// render (first frame to settled).
    fn open(
        path: &Path,
        compositor: Arc<TiledCompositor>,
        viewport: (u32, u32),
    ) -> (Self, Sample, Settled, Sample) {
        let edits =
            EditParameters::with_process(ProcessVersion::LATEST, ExposureEv::new(0.0).unwrap());
        let mut view = DevelopView::open(
            path.to_path_buf(),
            SourceId(1),
            compositor,
            DevelopConfig::default(),
            GPU_CACHE_BYTES,
            edits,
        )
        .expect("open");
        view.set_viewport(viewport.0, viewport.1);
        while view.opened().is_none() {
            let pumped = view.pump_wait(Duration::from_millis(5));
            assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
        }
        // Decoded; the open thread is now binning the draft plane.
        let meter = Meter::start();
        let developed = view.opened().unwrap().pyramid.developed_size();
        let output = Dimensions::new(viewport.0, viewport.1).unwrap();
        let mut session = FrameSession::with_edits(ImageId::new(1), edits);
        let identity = session
            .source_ready(Dimensions::new(developed.0, developed.1).unwrap(), output)
            .unwrap()
            .identity();
        let mut develop = Self {
            view,
            session,
            identity,
            output,
            edits,
            temperature: 4000.0,
        };
        loop {
            match develop.compose(false) {
                Ok(_) => break,
                Err(ComposeOutcome::NotReady) => {
                    let pumped = develop.view.pump_wait(Duration::from_millis(5));
                    assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
                }
                Err(other) => panic!("{other:?}"),
            }
        }
        let draft = meter.stop();
        let meter = Meter::start();
        let settled = develop.settle();
        let settle = meter.stop_at(settled.end);
        (develop, draft, settled, settle)
    }

    fn compose(&mut self, readable: bool) -> Result<ComposedFrame, ComposeOutcome> {
        let session = &self.session;
        let admit = |candidate| session.admit(candidate);
        let frame = if readable {
            self.view.compose_readable(self.identity, admit)
        } else {
            self.view.compose(self.identity, admit)
        }
        .expect("compose");
        self.view.compositor().wait_idle().expect("idle");
        frame
    }

    /// Composes until the frame is settled with every visible tile current,
    /// or until nothing has changed for [`STALL`] with nothing pending.
    fn settle(&mut self) -> Settled {
        let mut progress = (Instant::now(), cpu_time());
        let mut last = None;
        loop {
            match self.compose(false) {
                Ok(frame) => {
                    let report = frame.report;
                    let stats = self.view.stats();
                    if report.quality == Quality::Settled && stats.pending == 0 {
                        if report.visible_resident == report.visible_tiles {
                            return Settled {
                                frame,
                                end: (Instant::now(), cpu_time()),
                                missing: 0,
                            };
                        }
                        if progress.0.elapsed() >= STALL {
                            return Settled {
                                frame,
                                end: progress,
                                missing: report.visible_tiles - report.visible_resident,
                            };
                        }
                    }
                    let state = (
                        report.visible_resident,
                        stats.pending,
                        stats.service.uploads,
                    );
                    if last != Some(state) {
                        last = Some(state);
                        progress = (Instant::now(), cpu_time());
                    }
                }
                Err(ComposeOutcome::NotReady)
                | Err(ComposeOutcome::Rejected(PresentationRejection::DraftAfterSettled)) => {}
                Err(other) => panic!("{other:?}"),
            }
            self.view.pump_wait(Duration::from_millis(5));
        }
    }

    /// A white balance change to a temperature not used before.
    fn change_white_balance(&mut self) {
        self.temperature += 37.0;
        if self.temperature > 9000.0 {
            self.temperature -= 5000.0 - 11.0;
        }
        self.edits = self
            .edits
            .with_white_balance(WhiteBalance::Custom(TemperatureTint::new(
                self.temperature,
                5.0,
            )));
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    /// A perspective and distortion slider tick (#121): a new Vertical
    /// and Distortion each time, Horizontal fixed.
    fn change_warp(&mut self, tick: usize) {
        let step = (tick % 20) as f32;
        let mut geometry = self.edits.geometry;
        geometry.perspective_vertical = -40.0 + 2.5 * step;
        geometry.perspective_horizontal = 10.0;
        geometry.distortion = 15.0 - step;
        self.edits.geometry = geometry;
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    fn change_warp_back(&mut self) {
        self.edits.geometry = image_domain::Geometry::default();
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    /// Turns the lens profile's correction (#92) on or off.
    fn set_profile_corrections(&mut self, on: bool) {
        self.edits.geometry.profile_corrections = on;
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    /// A drag pan tick: 48 physical pixels right for ten ticks, then back.
    fn pan(&mut self, tick: usize) {
        let dx = if tick % 20 < 10 { 48.0 } else { -48.0 };
        self.view.pan(dx, 0.0);
    }

    fn change_sharpening(&mut self, tick: usize) {
        self.edits.sharpening = image_domain::SharpeningControls {
            amount: 50.0 + 5.0 * (tick % 20) as f32,
            masking: 30.0,
            ..image_domain::SharpeningControls::DEFAULT
        };
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    fn change_sharpening_back(&mut self) {
        self.edits.sharpening = image_domain::SharpeningControls::DEFAULT;
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    fn change_exposure(&mut self, tick: usize) {
        let stops = -1.0 + 0.1 * (tick % 40) as f32;
        self.edits.exposure = ExposureEv::new(stops).unwrap();
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    fn change_presence(&mut self, tick: usize) {
        self.edits.presence = image_domain::PresenceControls {
            texture: 30.0,
            clarity: 20.0 + 3.0 * (tick % 20) as f32,
            ..image_domain::PresenceControls::DEFAULT
        };
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    fn change_defringe(&mut self, tick: usize) {
        self.edits.defringe = image_domain::DefringeControls {
            purple_amount: 2.0 + (tick % 19) as f32,
            green_amount: 8.0,
            ..image_domain::DefringeControls::OFF
        };
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    fn change_defringe_back(&mut self) {
        self.edits.defringe = image_domain::DefringeControls::OFF;
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    fn change_exposure_back(&mut self) {
        self.edits.exposure = ExposureEv::new(0.0).unwrap();
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    /// A spot drag tick (#131): a healed spot steps right and back along a
    /// short track, its source fixed.
    fn change_spot(&mut self, tick: usize) {
        let step = (tick % 20) as f32;
        let x = 0.40 + 0.002 * if step < 10.0 { step } else { 20.0 - step };
        let spot = image_domain::Spot {
            x,
            y: 0.45,
            source_x: 0.55,
            source_y: 0.45,
            radius: 0.01,
            ..image_domain::Spot::NONE
        };
        self.edits.spots = image_domain::Spots::new(&[spot]).unwrap();
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    fn change_spot_back(&mut self) {
        self.edits.spots = image_domain::Spots::default();
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    /// A LUT Strength tick (#81) with `table` on the F-Log2 input.
    fn change_lut(&mut self, table: &'static image_domain::Lut3d, tick: usize) {
        self.edits.lut = Some(image_domain::LookLut {
            table,
            input: image_domain::LutInput::FLog2,
            strength: 0.3 + 0.03 * (tick % 20) as f32,
        });
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    fn change_lut_back(&mut self) {
        self.edits.lut = None;
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    /// A vignetting drag tick (#189): a new Lens ▸ Vignetting amount each
    /// time, with or without the post-crop vignette on.
    fn change_vignetting(&mut self, tick: usize, post_crop: bool) {
        self.edits.lens_vignetting = image_domain::LensVignetting {
            amount: 30.0 + 2.0 * (tick % 20) as f32,
            hardness: 30.0,
            roundness: 60.0,
            ..image_domain::LensVignetting::OFF
        };
        self.edits.post_crop_vignette = if post_crop {
            image_domain::PostCropVignette {
                amount: -40.0,
                highlights: 50.0,
                ..image_domain::PostCropVignette::OFF
            }
        } else {
            image_domain::PostCropVignette::OFF
        };
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    fn change_vignetting_back(&mut self) {
        self.edits.lens_vignetting = image_domain::LensVignetting::OFF;
        self.edits.post_crop_vignette = image_domain::PostCropVignette::OFF;
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    /// A mask drag tick (#198): the first of `count` masks moves.
    fn change_masks(&mut self, count: usize, tick: usize) {
        self.set_masks(bench_masks(count, tick));
    }

    fn set_masks(&mut self, masks: image_domain::LocalMasks) {
        self.edits.masks = masks;
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    /// A range drag tick (#198 step 6): `count` of the benchmark masks,
    /// each narrowed by ranges ([`ranged`]) whose Low moves with `tick`.
    fn change_range_masks(&mut self, count: usize, tick: usize) {
        self.set_masks(ranged(bench_masks(count, 0), tick));
    }

    /// One luminance range on its own with Texture and Clarity (#198 step
    /// 6), its Low moving with `tick`: no plane can be left out.
    fn change_range_detail_mask(&mut self, tick: usize) {
        use image_domain::{LocalEdits, LocalMask, LocalMasks, LocalParts};
        self.set_masks(LocalMasks::new([LocalMask {
            parts: LocalParts::NONE,
            shape: range_shapes(tick).0,
            invert: false,
            edits: LocalEdits {
                texture: 60.0,
                clarity: 40.0,
                ..LocalEdits::NONE
            },
        }]));
    }

    /// One radial mask with local Texture and Clarity (#198), its centre
    /// moved by `tick`.
    fn change_detail_mask(&mut self, tick: usize) {
        use image_domain::{LocalEdits, LocalMask, LocalMasks, LocalShape};
        self.edits.masks = LocalMasks::new([LocalMask {
            parts: image_domain::LocalParts::NONE,
            shape: LocalShape::Radial {
                centre: (0.4 + 0.004 * (tick % 20) as f32, 0.45),
                radius: (0.15, 0.12),
                angle: 20.0,
                feather: 0.5,
                roundness: 0.5,
            },
            invert: false,
            edits: LocalEdits {
                texture: 60.0,
                clarity: 40.0,
                ..LocalEdits::NONE
            },
        }]);
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    fn change_presence_back(&mut self) {
        self.edits.presence = image_domain::PresenceControls::DEFAULT;
        if let Some(request) = self.session.change_edits(self.edits, self.output).unwrap() {
            self.identity = request.identity();
        }
        self.view.set_edits(self.edits);
    }

    /// Exposure ticks, each composed and, with the histogram on, its
    /// counts waited for.
    fn exposure_ticks(&mut self, what: &str) -> Vec<Sample> {
        (0..TICKS)
            .map(|tick| {
                let meter = Meter::start();
                self.change_exposure(tick);
                self.compose(false)
                    .unwrap_or_else(|outcome| panic!("{what}: {outcome:?}"));
                if self.view.histogram_enabled() {
                    self.view.wait_histogram().expect("histogram");
                }
                meter.stop()
            })
            .collect()
    }

    fn developed_tiles(&self) -> u64 {
        self.view.stats().service.developed_tiles + self.view.stats().service.binned_planes
    }
}

fn develop_stages(
    context: &Context<'_>,
    path: &Path,
    compositor: &Arc<TiledCompositor>,
    viewport: (u32, u32),
    repeats: usize,
) {
    let detail = |extra: Value| {
        let mut detail = json!({
            "viewport": format!("{}x{}", viewport.0, viewport.1),
            "process": ProcessVersion::LATEST.number(),
        });
        if let (Some(detail), Some(extra)) = (detail.as_object_mut(), extra.as_object()) {
            detail.extend(extra.clone());
        }
        detail
    };

    // Every repeat opens the photo afresh, so no tile is cached: the
    // draft, the Fit tiles and the 100 % tiles are all developed.
    let load = load_average();
    let mut drafts = Vec::with_capacity(repeats);
    let mut settles = Vec::with_capacity(repeats);
    let mut zooms = Vec::with_capacity(repeats);
    let (mut settle_stalls, mut zoom_stalls) = (Stalls::default(), Stalls::default());
    let (mut fit_level, mut zoom_level) = (String::new(), String::new());
    let mut zoom_tiles = 0;
    let mut open: Option<Develop> = None;
    for _ in 0..repeats {
        if let Some(previous) = open.take() {
            previous.view.shutdown();
        }
        let (mut develop, draft, settled, settle) =
            Develop::open(path, Arc::clone(compositor), viewport);
        drafts.push(draft);
        settles.push(settle);
        settle_stalls.add(&settled);
        fit_level = settled.frame.report.target.label().to_string();

        let before = develop.developed_tiles();
        let meter = Meter::start();
        develop.view.apply_preset(ZoomPreset::Full);
        let settled = develop.settle();
        zooms.push(meter.stop_at(settled.end));
        zoom_stalls.add(&settled);
        zoom_tiles = develop.developed_tiles() - before;
        zoom_level = settled.frame.report.target.label().to_string();
        develop.view.apply_preset(ZoomPreset::Fit);
        develop.settle();
        open = Some(develop);
    }
    let mut develop = open.expect("at least one repeat");
    emit(
        context,
        "draft_render",
        "render",
        load,
        &drafts,
        detail(Value::Null),
    );
    emit(
        context,
        "settled_render",
        "render",
        load,
        &settles,
        detail(settle_stalls.detail(json!({"level": fit_level}))),
    );
    emit(
        context,
        "zoom_render",
        "render",
        load,
        &zooms,
        detail(zoom_stalls.detail(json!({"level": zoom_level, "tiles": zoom_tiles}))),
    );

    let load = load_average();
    let readbacks = develop.view.stats().readbacks.0;
    let samples: Vec<Sample> = (0..TICKS)
        .map(|_| {
            let meter = Meter::start();
            develop.change_white_balance();
            develop
                .compose(false)
                .unwrap_or_else(|outcome| panic!("drag frame: {outcome:?}"));
            meter.stop()
        })
        .collect();
    let readbacks = develop.view.stats().readbacks.0 - readbacks;
    emit(
        context,
        "drag_frame",
        "tick",
        load,
        &samples,
        detail(json!({"level": fit_level, "readbacks": readbacks})),
    );
    develop.settle();

    let load = load_average();
    let runs = develop.view.stats().runs;
    let samples: Vec<Sample> = (0..TICKS)
        .map(|tick| {
            let meter = Meter::start();
            develop.change_warp(tick);
            develop
                .compose(false)
                .unwrap_or_else(|outcome| panic!("warp drag frame: {outcome:?}"));
            meter.stop()
        })
        .collect();
    let after = develop.view.stats().runs;
    emit(
        context,
        "warp_drag_frame",
        "tick",
        load,
        &samples,
        detail(json!({
            "level": fit_level,
            "stage_runs": {
                "source": after.source - runs.source,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        })),
    );
    develop.change_warp_back();
    develop.settle();

    let lens = develop
        .view
        .opened()
        .is_some_and(|opened| opened.lens.is_some());
    for (stage, on) in [("pan_frame", false), ("distortion_pan_frame", true)] {
        develop.set_profile_corrections(on);
        develop.view.apply_preset(ZoomPreset::Full);
        let level = develop.settle().frame.report.target.label().to_string();
        let load = load_average();
        let before = develop.developed_tiles();
        let samples: Vec<Sample> = (0..TICKS)
            .map(|tick| {
                let meter = Meter::start();
                develop.pan(tick);
                develop
                    .compose(false)
                    .unwrap_or_else(|outcome| panic!("{stage}: {outcome:?}"));
                meter.stop()
            })
            .collect();
        let tiles = develop.developed_tiles() - before;
        emit(
            context,
            stage,
            "tick",
            load,
            &samples,
            detail(json!({"level": level, "lens": lens && on, "tiles": tiles})),
        );
        develop.view.apply_preset(ZoomPreset::Fit);
        develop.settle();
    }
    develop.set_profile_corrections(true);
    develop.settle();

    let load = load_average();
    let runs = develop.view.stats().runs;
    let samples: Vec<Sample> = (0..TICKS)
        .map(|tick| {
            let meter = Meter::start();
            develop.change_sharpening(tick);
            develop
                .compose(false)
                .unwrap_or_else(|outcome| panic!("sharpen drag frame: {outcome:?}"));
            meter.stop()
        })
        .collect();
    let after = develop.view.stats().runs;
    emit(
        context,
        "sharpen_drag_frame",
        "tick",
        load,
        &samples,
        detail(json!({
            "level": fit_level,
            "stage_runs": {
                "source": after.source - runs.source,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        })),
    );
    develop.change_sharpening_back();
    develop.settle();

    if compositor.has_histogram() {
        let plain = develop.exposure_ticks("plain exposure frame");
        let load = load_average();
        let runs = develop.view.stats().runs;
        let readbacks = develop.view.stats().readbacks.0;
        let histograms = develop.view.stats().histogram_readbacks;
        develop.view.set_histogram_enabled(true);
        let samples = develop.exposure_ticks("histogram frame");
        let after = develop.view.stats();
        develop
            .view
            .set_clipping_overlay(viewport_renderer::ClippingOverlay::BOTH);
        let overlay = develop.exposure_ticks("overlay frame");
        develop
            .view
            .set_clipping_overlay(viewport_renderer::ClippingOverlay::OFF);
        develop.view.set_histogram_enabled(false);
        let median = |samples: &[Sample]| {
            spread(samples.iter().map(|sample| sample.wall).collect()).map(|(median, ..)| median)
        };
        emit(
            context,
            "histogram_frame",
            "tick",
            load,
            &samples,
            detail(json!({
                "level": fit_level,
                "plain_ms": median(&plain),
                "overlay_ms": median(&overlay),
                "histograms": after.histogram_readbacks - histograms,
                "readbacks": after.readbacks.0 - readbacks,
                "stage_runs": {
                    "source": after.runs.source - runs.source,
                    "linear": after.runs.linear - runs.linear,
                    "spatial": after.runs.spatial - runs.spatial,
                },
            })),
        );
        develop.change_exposure_back();
        develop.settle();
    }

    let load = load_average();
    let runs = develop.view.stats().runs;
    let samples: Vec<Sample> = (0..TICKS)
        .map(|tick| {
            let meter = Meter::start();
            develop.change_presence(tick);
            develop
                .compose(false)
                .unwrap_or_else(|outcome| panic!("presence drag frame: {outcome:?}"));
            meter.stop()
        })
        .collect();
    let after = develop.view.stats().runs;
    emit(
        context,
        "presence_drag_frame",
        "tick",
        load,
        &samples,
        detail(json!({
            "level": fit_level,
            "stage_runs": {
                "source": after.source - runs.source,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        })),
    );
    develop.change_presence_back();
    develop.settle();

    let load = load_average();
    let runs = develop.view.stats().runs;
    let samples: Vec<Sample> = (0..TICKS)
        .map(|tick| {
            let meter = Meter::start();
            develop.change_defringe(tick);
            develop
                .compose(false)
                .unwrap_or_else(|outcome| panic!("defringe drag frame: {outcome:?}"));
            meter.stop()
        })
        .collect();
    let after = develop.view.stats().runs;
    emit(
        context,
        "defringe_drag_frame",
        "tick",
        load,
        &samples,
        detail(json!({
            "level": fit_level,
            "stage_runs": {
                "source": after.source - runs.source,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        })),
    );
    develop.change_defringe_back();
    develop.settle();

    // The spot placed once (its first heal), then dragged.
    develop.change_spot(0);
    develop.settle();
    let load = load_average();
    let runs = develop.view.stats().runs;
    let mut spot_stalls = Stalls::default();
    let samples: Vec<Sample> = (1..=TICKS)
        .map(|tick| {
            let meter = Meter::start();
            develop.change_spot(tick);
            let settled = develop.settle();
            spot_stalls.add(&settled);
            meter.stop_at(settled.end)
        })
        .collect();
    let after = develop.view.stats().runs;
    emit(
        context,
        "spot_drag_frame",
        "tick",
        load,
        &samples,
        detail(spot_stalls.detail(json!({
            "level": fit_level,
            "stage_runs": {
                "source": after.source - runs.source,
                "spots": after.spots - runs.spots,
                "heals": after.heals - runs.heals,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        }))),
    );
    develop.change_spot_back();
    develop.settle();

    // A generated grade: no third-party LUT is used.
    let table: &'static image_domain::Lut3d = Box::leak(Box::new(
        image_domain::Lut3d::from_fn(33, |[r, g, b]| {
            [r * 0.9 + 0.05 * g, g, (b * 0.95 + 0.04).min(1.0)]
        })
        .expect("a 33-point LUT"),
    ));
    let plain = develop.exposure_ticks("plain exposure frame");
    develop.change_exposure_back();
    develop.change_lut(table, 0);
    develop.settle();
    let with_lut = develop.exposure_ticks("LUT exposure frame");
    develop.change_exposure_back();
    develop.settle();
    let load = load_average();
    let runs = develop.view.stats().runs;
    let samples: Vec<Sample> = (1..=TICKS)
        .map(|tick| {
            let meter = Meter::start();
            develop.change_lut(table, tick);
            develop
                .compose(false)
                .unwrap_or_else(|outcome| panic!("LUT drag frame: {outcome:?}"));
            meter.stop()
        })
        .collect();
    let after = develop.view.stats().runs;
    let median = |samples: &[Sample]| {
        spread(samples.iter().map(|sample| sample.wall).collect()).map(|(median, ..)| median)
    };
    emit(
        context,
        "lut_strength_drag_frame",
        "tick",
        load,
        &samples,
        detail(json!({
            "level": fit_level,
            "lut_size": table.size(),
            "plain_ms": median(&plain),
            "lut_ms": median(&with_lut),
            "stage_runs": {
                "source": after.source - runs.source,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        })),
    );
    develop.change_lut_back();
    develop.settle();

    // Vignetting (#189): both in the final pass, by position.
    let plain = develop.exposure_ticks("plain exposure frame");
    develop.change_exposure_back();
    develop.change_vignetting(0, true);
    develop.settle();
    let vignetted = develop.exposure_ticks("vignetted exposure frame");
    develop.change_exposure_back();
    develop.settle();
    let load = load_average();
    let runs = develop.view.stats().runs;
    let samples: Vec<Sample> = (1..=TICKS)
        .map(|tick| {
            let meter = Meter::start();
            develop.change_vignetting(tick, true);
            develop
                .compose(false)
                .unwrap_or_else(|outcome| panic!("vignetting drag frame: {outcome:?}"));
            meter.stop()
        })
        .collect();
    let after = develop.view.stats().runs;
    emit(
        context,
        "vignetting_drag_frame",
        "tick",
        load,
        &samples,
        detail(json!({
            "level": fit_level,
            "plain_ms": median(&plain),
            "vignetted_ms": median(&vignetted),
            "stage_runs": {
                "source": after.source - runs.source,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        })),
    );
    develop.change_vignetting_back();
    develop.settle();

    // Masks (#198): in the final pass, by position.
    let plain = develop.exposure_ticks("plain exposure frame");
    develop.change_exposure_back();
    develop.settle();
    let drag = |develop: &mut Develop, count: usize| -> Vec<Sample> {
        develop.change_masks(count, 0);
        develop.settle();
        (1..=TICKS)
            .map(|tick| {
                let meter = Meter::start();
                develop.change_masks(count, tick);
                develop
                    .compose(false)
                    .unwrap_or_else(|outcome| panic!("mask drag frame: {outcome:?}"));
                meter.stop()
            })
            .collect()
    };
    let one = drag(&mut develop, 1);
    let load = load_average();
    let runs = develop.view.stats().runs;
    let sixteen = drag(&mut develop, 16);
    let after = develop.view.stats().runs;
    let masked_exposure = develop.exposure_ticks("masked exposure frame");
    develop.change_exposure_back();
    emit(
        context,
        "mask_drag_frame",
        "tick",
        load,
        &sixteen,
        detail(json!({
            "level": fit_level,
            "masks": 16,
            "plain_ms": median(&plain),
            "one_ms": median(&one),
            "sixteen_ms": median(&sixteen),
            "masked_exposure_ms": median(&masked_exposure),
            "stage_runs": {
                "source": after.source - runs.source,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        })),
    );
    develop.change_masks(0, 0);
    develop.settle();

    // Local Texture and Clarity (#198, step 4): a drag reruns the spatial
    // stage of the planes under the mask's old and new reach only.
    develop.change_detail_mask(0);
    develop.settle();
    let load = load_average();
    let runs = develop.view.stats().runs;
    let samples: Vec<Sample> = (1..=TICKS)
        .map(|tick| {
            let meter = Meter::start();
            develop.change_detail_mask(tick);
            develop
                .compose(false)
                .unwrap_or_else(|outcome| panic!("mask presence drag frame: {outcome:?}"));
            meter.stop()
        })
        .collect();
    let after = develop.view.stats().runs;
    let draws = develop.compose(false).map_or(0, |frame| frame.report.draws);
    emit(
        context,
        "mask_presence_drag_frame",
        "tick",
        load,
        &samples,
        detail(json!({
            "level": fit_level,
            "plain_ms": median(&plain),
            "draws": draws,
            "stage_runs": {
                "source": after.source - runs.source,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        })),
    );
    develop.change_masks(0, 0);
    develop.settle();

    // Range masks (#198, step 6): a range slider dragged. The final pass
    // reads the ranges on the exposed pixel; ranges are never culled.
    let drag = |develop: &mut Develop, count: usize| -> Vec<Sample> {
        develop.change_range_masks(count, 0);
        develop.settle();
        (1..=TICKS)
            .map(|tick| {
                let meter = Meter::start();
                develop.change_range_masks(count, tick);
                develop
                    .compose(false)
                    .unwrap_or_else(|outcome| panic!("range drag frame: {outcome:?}"));
                meter.stop()
            })
            .collect()
    };
    let one = drag(&mut develop, 1);
    let load = load_average();
    let runs = develop.view.stats().runs;
    let sixteen = drag(&mut develop, 16);
    let after = develop.view.stats().runs;
    let ranged_exposure = develop.exposure_ticks("ranged exposure frame");
    develop.change_exposure_back();
    emit(
        context,
        "range_mask_drag_frame",
        "tick",
        load,
        &sixteen,
        detail(json!({
            "level": fit_level,
            "masks": 16,
            "parts": 3,
            "plain_ms": median(&plain),
            "one_ms": median(&one),
            "sixteen_ms": median(&sixteen),
            "ranged_exposure_ms": median(&ranged_exposure),
            "stage_runs": {
                "source": after.source - runs.source,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        })),
    );
    develop.change_masks(0, 0);
    develop.settle();

    // A luminance range with Texture and Clarity: every plane's spatial
    // stage reruns on each tick.
    develop.change_range_detail_mask(0);
    develop.settle();
    let load = load_average();
    let runs = develop.view.stats().runs;
    let samples: Vec<Sample> = (1..=TICKS)
        .map(|tick| {
            let meter = Meter::start();
            develop.change_range_detail_mask(tick);
            develop
                .compose(false)
                .unwrap_or_else(|outcome| panic!("range presence drag frame: {outcome:?}"));
            meter.stop()
        })
        .collect();
    let after = develop.view.stats().runs;
    let draws = develop.compose(false).map_or(0, |frame| frame.report.draws);
    emit(
        context,
        "range_presence_drag_frame",
        "tick",
        load,
        &samples,
        detail(json!({
            "level": fit_level,
            "plain_ms": median(&plain),
            "draws": draws,
            "stage_runs": {
                "source": after.source - runs.source,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        })),
    );
    develop.change_masks(0, 0);
    develop.settle();

    // Brush masks (#198, step 5): a stroke painted tick by tick.
    let opened = develop.view.opened().expect("an opened photo");
    let (width, height) = opened.pyramid.developed_size();
    let as_shot = (f64::from(width), f64::from(height));
    let stroke = |develop: &mut Develop,
                  others: &[image_domain::LocalMask],
                  edits: image_domain::LocalEdits|
     -> (Vec<Sample>, Vec<Sample>, usize) {
        use image_domain::{BrushPainter, BrushStroke, BrushStrokes, LocalMask, LocalMasks};
        develop.set_masks(LocalMasks::new(others.iter().copied()));
        develop.settle();
        let mut painter = BrushPainter::new(
            BrushStrokes::EMPTY,
            as_shot,
            BrushStroke {
                points: Vec::new(),
                radius: 0.03,
                feather: 50.0,
                flow: 100.0,
                erase: false,
            },
        );
        let (mut ticks, mut paints) = (Vec::new(), Vec::new());
        for tick in 0..=TICKS {
            let t = tick as f32 / TICKS as f32;
            let at = (0.15 + 0.7 * t, 0.5 + 0.15 * (t * 6.0).sin());
            let meter = Meter::start();
            let paint = Meter::start();
            let Some(live) = painter.paint(at) else {
                continue;
            };
            let painted = paint.stop();
            develop.set_masks(LocalMasks::new(others.iter().copied().chain([LocalMask {
                parts: image_domain::LocalParts::NONE,
                shape: image_domain::LocalShape::Brush(live),
                invert: false,
                edits,
            }])));
            develop
                .compose(false)
                .unwrap_or_else(|outcome| panic!("brush stroke frame: {outcome:?}"));
            // The first dab sets the stroke up; the ticks are the rest.
            if tick > 0 {
                ticks.push(meter.stop());
                paints.push(painted);
            }
        }
        let bytes = painter.bytes();
        let _ = painter.finish();
        (ticks, paints, bytes)
    };
    let bright = image_domain::LocalEdits {
        exposure: 0.8,
        saturation: 30.0,
        temperature: 20.0,
        ..image_domain::LocalEdits::NONE
    };
    let (one, _, _) = stroke(&mut develop, &[], bright);
    let others: Vec<_> = bench_brushes(15, 0).iter().copied().collect();
    let load = load_average();
    let runs = develop.view.stats().runs;
    let (sixteen, paints, painter_bytes) = stroke(&mut develop, &others, bright);
    let after = develop.view.stats().runs;
    let (cached, entries) = image_domain::cached_raster_bytes();
    let (gpu_bytes, uploads) = compositor.brush_layer_stats();
    emit(
        context,
        "brush_stroke_frame",
        "tick",
        load,
        &sixteen,
        detail(json!({
            "level": fit_level,
            "masks": 16,
            "plain_ms": median(&plain),
            "one_ms": median(&one),
            "sixteen_ms": median(&sixteen),
            "paint_ms": median(&paints),
            "painter_bytes": painter_bytes,
            "cached_raster_bytes": cached,
            "cached_rasters": entries,
            "gpu_layer_bytes": gpu_bytes,
            "gpu_layer_uploads": uploads,
            "interned_bytes": image_domain::interned_bytes(),
            "stage_runs": {
                "source": after.source - runs.source,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        })),
    );
    let textured = image_domain::LocalEdits {
        texture: 40.0,
        ..bright
    };
    let load = load_average();
    let runs = develop.view.stats().runs;
    let (samples, _, _) = stroke(&mut develop, &[], textured);
    let after = develop.view.stats().runs;
    let draws = develop.compose(false).map_or(0, |frame| frame.report.draws);
    emit(
        context,
        "brush_presence_stroke_frame",
        "tick",
        load,
        &samples,
        detail(json!({
            "level": fit_level,
            "plain_ms": median(&plain),
            "draws": draws,
            "stage_runs": {
                "source": after.source - runs.source,
                "linear": after.linear - runs.linear,
                "spatial": after.spatial - runs.spatial,
            },
        })),
    );
    develop.change_masks(0, 0);
    develop.settle();

    let load = load_average();
    let mut bytes = 0;
    let samples: Vec<Sample> = (0..TICKS)
        .map(|_| {
            develop.view.invalidate();
            let frame = develop
                .compose(true)
                .unwrap_or_else(|outcome| panic!("readable frame: {outcome:?}"));
            let meter = Meter::start();
            let pixels = develop.view.read_frame(&frame).expect("readback");
            let sample = meter.stop();
            bytes = pixels.len();
            sample
        })
        .collect();
    emit(
        context,
        "gpu_readback",
        "frame",
        load,
        &samples,
        detail(json!({"bytes": bytes})),
    );
    develop.view.shutdown();
}

/// `count` of 16 benchmark masks (#198): first a linear one from the top
/// (its end moved by `tick`), then alternately radial and linear masks
/// spread over the frame, each with Exposure, a tone edit and Temp
/// (Tint on every fourth).
fn bench_masks(count: usize, tick: usize) -> image_domain::LocalMasks {
    use image_domain::{LocalEdits, LocalMask, LocalShape};
    let edits = |index: usize| LocalEdits {
        exposure: if index.is_multiple_of(2) { -0.6 } else { 0.4 },
        contrast: 10.0,
        highlights: -20.0,
        shadows: 15.0,
        saturation: if index.is_multiple_of(3) { 20.0 } else { 0.0 },
        temperature: if index.is_multiple_of(2) { 30.0 } else { -20.0 },
        tint: if index % 4 == 1 { -10.0 } else { 0.0 },
        texture: 0.0,
        clarity: 0.0,
    };
    image_domain::LocalMasks::new((0..count.min(16)).map(|index| {
        let across = (index % 4) as f32 / 4.0 + 0.125;
        let down = (index / 4) as f32 / 4.0 + 0.125;
        let shape = if index == 0 {
            LocalShape::Linear {
                start: (0.5, 0.0),
                end: (0.5, 0.3 + 0.005 * (tick % 20) as f32),
            }
        } else if index.is_multiple_of(2) {
            LocalShape::Linear {
                start: (across, down),
                end: (across + 0.2, down + 0.1),
            }
        } else {
            LocalShape::Radial {
                centre: (across, down),
                radius: (0.12, 0.08),
                angle: 15.0 * index as f32,
                feather: 0.5,
                roundness: 0.8,
            }
        };
        LocalMask {
            parts: image_domain::LocalParts::NONE,
            shape,
            invert: index % 5 == 4,
            edits: edits(index),
        }
    }))
}

/// The benchmark ranges (#198 step 6) at `tick`: a luminance range of
/// the bright, its Low moving with `tick`, and a colour range of blue.
fn range_shapes(tick: usize) -> (image_domain::LocalShape, image_domain::LocalShape) {
    use image_domain::LocalShape;
    (
        LocalShape::Luminance {
            low: 30.0 + (tick % 20) as f32,
            high: 100.0,
            feather: 0.3,
        },
        LocalShape::Colour {
            hue: 220.0,
            saturation: 0.3,
            range: 0.3,
            feather: 0.5,
        },
    )
}

/// `masks`, each narrowed to the bright (intersect a luminance range) and
/// without the blue (subtract a colour range), [`range_shapes`] at `tick`.
fn ranged(masks: image_domain::LocalMasks, tick: usize) -> image_domain::LocalMasks {
    use image_domain::{LocalParts, MaskMode};
    let (luminance, colour) = range_shapes(tick);
    image_domain::LocalMasks::new(masks.iter().map(|mask| image_domain::LocalMask {
        parts: LocalParts::new([
            (MaskMode::Intersect, luminance),
            (MaskMode::Subtract, colour),
        ]),
        ..*mask
    }))
}

/// `count` brush masks (#198 step 5) of two strokes each, spread over the
/// frame like [`bench_masks`]' and with their edits; `seed` shifts every
/// point a little, so new strokes miss the raster cache.
fn bench_brushes(count: usize, seed: usize) -> image_domain::LocalMasks {
    use image_domain::{BrushStroke, BrushStrokes, LocalMask, LocalShape};
    let shift = 0.0005 * seed as f32;
    let masks = bench_masks(count, 0);
    image_domain::LocalMasks::new(masks.iter().enumerate().map(|(index, mask)| {
        let across = (index % 4) as f32 / 4.0 + 0.05 + shift;
        let down = (index / 4) as f32 / 4.0 + 0.08;
        let stroke = |points: &[(f32, f32)], radius| BrushStroke {
            points: points
                .iter()
                .map(|&(x, y)| BrushStroke::grid(x, y))
                .collect(),
            radius,
            feather: 50.0,
            flow: 80.0,
            erase: false,
        };
        LocalMask {
            parts: image_domain::LocalParts::NONE,
            shape: LocalShape::Brush(BrushStrokes::new([
                stroke(
                    &[
                        (across, down),
                        (across + 0.05, down + 0.03),
                        (across + 0.1, down),
                        (across + 0.15, down + 0.05),
                    ],
                    0.02,
                ),
                stroke(
                    &[(across + 0.02, down + 0.1), (across + 0.12, down + 0.12)],
                    0.04,
                ),
            ])),
            invert: false,
            edits: mask.edits,
        }
    }))
}

/// Exports under `count` brush masks, each repeat with new strokes.
fn export_brushed(path: &Path, repeats: usize, count: usize) -> (Vec<Sample>, Value) {
    let folder = std::env::temp_dir().join(format!("lysarkiv-stage-bench-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("export folder");
    let destination = folder.join("export.jpg");
    let mut detail = Value::Null;
    let mut rasterising = Vec::new();
    let samples = (0..repeats)
        .map(|repeat| {
            let edits =
                EditParameters::with_process(ProcessVersion::LATEST, ExposureEv::new(0.0).unwrap())
                    .with_masks(bench_brushes(count, 1 + repeat));
            let meter = Meter::start();
            let exported = export_jpeg(
                path,
                edits,
                &ExportOptions::default(),
                &destination,
                OverwritePolicy::Overwrite,
                &Default::default(),
            )
            .expect("export");
            let sample = meter.stop();
            // The rasterising alone, of the same strokes once more.
            let size =
                image_domain::raster_size((f64::from(exported.width), f64::from(exported.height)));
            let fresh = bench_brushes(count, 10_000 + repeat);
            let raster = Meter::start();
            for mask in fresh.iter() {
                if let image_domain::LocalShape::Brush(strokes) = mask.shape {
                    drop(image_domain::rasterise(strokes, size));
                }
            }
            rasterising.push(raster.stop());
            let (cached, entries) = image_domain::cached_raster_bytes();
            detail = json!({
                "size": format!("{}x{}", exported.width, exported.height),
                "bytes": exported.bytes,
                "decode_ms": ms(exported.render.decode),
                "develop_ms": ms(exported.render.develop),
                "develop_ns_per_px": exported.render.develop.as_nanos() as f64
                    / (f64::from(exported.width) * f64::from(exported.height)),
                "encode_ms": ms(exported.encode),
                "masks": count,
                "rasterise_ms": spread(rasterising.iter().map(|sample| sample.wall).collect())
                    .map(|(median, ..)| median),
                "cached_raster_bytes": cached,
                "cached_rasters": entries,
            });
            sample
        })
        .collect();
    let _ = std::fs::remove_dir_all(&folder);
    (samples, detail)
}

fn export_full(path: &Path, repeats: usize) -> (Vec<Sample>, Value) {
    export_masked(path, repeats, 0, false, false)
}

fn export_masked(
    path: &Path,
    repeats: usize,
    masks: usize,
    detail_edits: bool,
    ranges: bool,
) -> (Vec<Sample>, Value) {
    export_with(
        path,
        repeats,
        (masks, detail_edits, ranges),
        image_domain::DefringeControls::OFF,
    )
}

/// An export under `masks` of the benchmark masks, with Texture and
/// Clarity (`detail_edits`) and narrowed by ranges (`ranges`) as asked.
fn export_with(
    path: &Path,
    repeats: usize,
    (masks, detail_edits, ranges): (usize, bool, bool),
    defringe: image_domain::DefringeControls,
) -> (Vec<Sample>, Value) {
    let folder = std::env::temp_dir().join(format!("lysarkiv-stage-bench-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("export folder");
    let destination = folder.join("export.jpg");
    let mut local = bench_masks(masks, 0);
    if detail_edits {
        local = image_domain::LocalMasks::new(local.iter().enumerate().map(|(index, mask)| {
            let mut mask = *mask;
            mask.edits.texture = if index.is_multiple_of(2) { 30.0 } else { -20.0 };
            mask.edits.clarity = 25.0;
            mask
        }));
    }
    if ranges {
        local = ranged(local, 0);
    }
    let edits = EditParameters::with_process(ProcessVersion::LATEST, ExposureEv::new(0.0).unwrap())
        .with_masks(local)
        .with_defringe(defringe);
    let mut detail = Value::Null;
    let samples = (0..repeats)
        .map(|_| {
            let meter = Meter::start();
            let exported = export_jpeg(
                path,
                edits,
                &ExportOptions::default(),
                &destination,
                OverwritePolicy::Overwrite,
                &Default::default(),
            )
            .expect("export");
            let sample = meter.stop();
            detail = json!({
                "size": format!("{}x{}", exported.width, exported.height),
                "bytes": exported.bytes,
                "decode_ms": ms(exported.render.decode),
                "develop_ms": ms(exported.render.develop),
                "develop_ns_per_px": exported.render.develop.as_nanos() as f64
                    / (f64::from(exported.width) * f64::from(exported.height)),
                "encode_ms": ms(exported.encode),
                "masks": masks,
                "texture_clarity": detail_edits,
                "ranges": ranges,
                "defringe": defringe.is_active(),
            });
            sample
        })
        .collect();
    let _ = std::fs::remove_dir_all(&folder);
    (samples, detail)
}

fn developed_thumbnail(path: &Path, repeats: usize) -> (Vec<Sample>, Value) {
    let mut settings = DevelopSettings::default();
    settings.adjustments.white_balance = WhiteBalanceAdjustments {
        mode: WhiteBalanceMode::Custom,
        temperature_k: 8000.0,
        tint: 0.0,
    };
    settings.adjustments.light.exposure_ev = 1.0;
    settings.adjustments.color.saturation = -100.0;
    let request = RenderRequest {
        // `library_index::THUMBNAIL_LONG_EDGE`.
        long_edge: Some(512),
        ..RenderRequest::for_settings(&settings).expect("settings")
    };
    let control = RenderControl {
        workers: std::num::NonZeroUsize::new(1),
        ..RenderControl::default()
    };
    let mut detail = Value::Null;
    let samples = (0..repeats)
        .map(|_| {
            let meter = Meter::start();
            let rendered =
                render_core::render_scaled_with(path, &request, SourceScale::Binned, &control)
                    .expect("developed thumbnail");
            let sample = meter.stop();
            detail = json!({
                "size": format!("{}x{}", rendered.dimensions.width(), rendered.dimensions.height()),
                "source_factor": rendered.source_factor,
                "decode_ms": ms(rendered.timings.decode),
                "develop_ms": ms(rendered.timings.develop),
            });
            sample
        })
        .collect();
    (samples, detail)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut repeats = 5_usize;
    let mut viewport = (2560_u32, 1600_u32);
    let mut inputs: Vec<PathBuf> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--decode-once" => {
                decode_once(Path::new(&args.next().expect(USAGE)));
                return;
            }
            "--repeats" => {
                repeats = args
                    .next()
                    .and_then(|value| value.parse().ok())
                    .filter(|value| *value > 0)
                    .expect(USAGE);
            }
            "--viewport" => {
                viewport = args
                    .next()
                    .and_then(|size| {
                        let (w, h) = size.split_once('x')?;
                        Some((w.parse().ok()?, h.parse().ok()?))
                    })
                    .expect(USAGE);
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            _ => inputs.push(PathBuf::from(arg)),
        }
    }
    assert!(!inputs.is_empty(), "{USAGE}");

    let (adapter, device, queue) = pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .expect("adapter");
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("stage bench"),
                required_limits: adapter.limits(),
                ..Default::default()
            })
            .await
            .expect("device");
        (adapter, device, queue)
    });
    let info = adapter.get_info();
    let gpu = format!("{} ({:?})", info.name, info.backend);
    let compositor = Arc::new(TiledCompositor::new(device, queue).expect("compositor"));

    for path in &inputs {
        let input = path.to_string_lossy();
        let context = Context {
            input: &input,
            gpu: &gpu,
        };
        eprintln!("stage_bench: {input}");

        let load = load_average();
        let samples = decode_cold(path, repeats);
        emit(
            &context,
            "decode_cold",
            "decode",
            load,
            &samples,
            Value::Null,
        );

        let load = load_average();
        let samples = decode_warm(path, repeats);
        emit(
            &context,
            "decode_warm",
            "decode",
            load,
            &samples,
            Value::Null,
        );

        develop_stages(&context, path, &compositor, viewport, repeats);

        let load = load_average();
        let (samples, detail) = export_full(path, repeats.min(EXPORTS));
        emit(&context, "export_full", "export", load, &samples, detail);
        let load = load_average();
        let defringe = image_domain::DefringeControls {
            purple_amount: 10.0,
            green_amount: 10.0,
            ..image_domain::DefringeControls::OFF
        };
        let (samples, detail) =
            export_with(path, repeats.min(EXPORTS), (0, false, false), defringe);
        emit(
            &context,
            "export_defringe",
            "export",
            load,
            &samples,
            detail,
        );
        for (masks, detail_edits, ranges, name) in [
            (1, false, false, "export_masks_1"),
            (16, false, false, "export_masks_16"),
            (1, true, false, "export_detail_masks_1"),
            (16, true, false, "export_detail_masks_16"),
            (1, false, true, "export_range_masks_1"),
            (16, false, true, "export_range_masks_16"),
            (16, true, true, "export_range_detail_masks_16"),
        ] {
            let load = load_average();
            let (samples, detail) =
                export_masked(path, repeats.min(EXPORTS), masks, detail_edits, ranges);
            emit(&context, name, "export", load, &samples, detail);
        }
        for (count, name) in [(1, "export_brush_masks_1"), (16, "export_brush_masks_16")] {
            let load = load_average();
            let (samples, detail) = export_brushed(path, repeats.min(EXPORTS), count);
            emit(&context, name, "export", load, &samples, detail);
        }

        let load = load_average();
        let (samples, detail) = developed_thumbnail(path, repeats);
        emit(
            &context,
            "developed_thumbnail",
            "thumbnail",
            load,
            &samples,
            detail,
        );
    }
}
