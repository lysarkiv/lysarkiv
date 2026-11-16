//! Measures comparing two photos side by side (#57), headless:
//!
//! ```text
//! cargo run --release -p preview-service --example compare_bench -- [--pane WxH] [--pan-frames N] <a> <b> [<c>...]
//! /usr/bin/time -l target/release/examples/compare_bench <a> <b> <c>   # peak RSS on macOS
//! ```
//!
//! One [`DevelopPool`] shows `a` and `b` as the visible photo and its
//! compare companion, each in a pane of `--pane` (default 1280x1600, half a
//! 2560x1600 window), and prefetches the next candidate. It times:
//!
//! 1. opening both: each side's first (draft) and settled frame;
//! 2. both sides to 100 % (the companion follows): until both settle;
//! 3. a synced drag pan at 100 %, one pan step every 8 ms for
//!    `--pan-frames` frames (default 120): UI-thread time per frame (pump
//!    and compose both sides) and the same including the GPU, then the
//!    time until both settle after the drag;
//! 4. swapping sides;
//! 5. with a third photo, advancing the candidate once it is prefetched.
//!
//! Prints numbers and file names only, never pixels.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use develop_pyramid::{Quality, ZoomPreset};
use image_domain::{Dimensions, EditParameters, ExposureEv, FrameIdentity, FrameSession, ImageId};
use preview_service::develop::{
    ComposeOutcome, DevelopPool, DevelopView, PhotoRequest, PoolConfig, Shown,
};
use viewport_renderer::TiledCompositor;

const DEADLINE: Duration = Duration::from_secs(120);
const PAN_INTERVAL: Duration = Duration::from_millis(8);

/// One side's frame session and timings since the last phase started.
struct Side {
    session: FrameSession,
    identity: Option<FrameIdentity>,
    draft: Option<Duration>,
    settled: Option<Duration>,
}

impl Side {
    fn new(image: u64, edits: EditParameters) -> Self {
        Self {
            session: FrameSession::with_edits(ImageId::new(image), edits),
            identity: None,
            draft: None,
            settled: None,
        }
    }

    fn restart(&mut self) {
        self.draft = None;
        self.settled = None;
    }

    /// Composes `view` if it needs it. Returns whether a frame was shown.
    fn compose(&mut self, view: &mut DevelopView, output: Dimensions, since: Instant) -> bool {
        if self.identity.is_none()
            && let Some(opened) = view.opened()
        {
            let developed = opened.pyramid.developed_size();
            let source = Dimensions::new(developed.0, developed.1).expect("size");
            let request = self.session.source_ready(source, output).expect("source");
            self.identity = Some(request.identity());
        }
        let Some(identity) = self.identity else {
            return false;
        };
        if !view.needs_compose(Instant::now()) {
            return false;
        }
        let session = &self.session;
        match view
            .compose(identity, |candidate| session.admit(candidate))
            .expect("compose")
        {
            Ok(frame) => {
                let draft = frame.report.quality == Quality::Draft
                    || frame.report.visible_resident < frame.report.visible_tiles;
                self.draft.get_or_insert(since.elapsed());
                if !draft {
                    self.settled.get_or_insert(since.elapsed());
                }
                true
            }
            Err(ComposeOutcome::NotReady | ComposeOutcome::Rejected(_)) => false,
        }
    }
}

struct Bench {
    pool: DevelopPool,
    photos: Vec<PathBuf>,
    edits: EditParameters,
    output: Dimensions,
    sides: [Side; 2],
    next_image: u64,
}

impl Bench {
    fn request(&self, index: usize) -> PhotoRequest {
        PhotoRequest::new(self.photos[index].clone(), self.edits)
    }

    fn next_candidates(&self, after: usize) -> Vec<PhotoRequest> {
        (after + 1 < self.photos.len())
            .then(|| self.request(after + 1))
            .into_iter()
            .collect()
    }

    fn new_side(&mut self) -> Side {
        self.next_image += 1;
        Side::new(self.next_image, self.edits)
    }

    /// One app-timer tick: pump, keep the companion on the select's view,
    /// compose both sides.
    fn frame(&mut self, since: Instant, interactive: bool) {
        let pumped = self.pool.pump(Instant::now());
        assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
        assert!(
            pumped.companion_failed.is_none(),
            "{:?}",
            pumped.companion_failed
        );
        let output = self.output;
        let (select, candidate) = self.pool.visible_mut();
        if let (Some(select), Some(candidate)) = (select, candidate)
            && let Some(leader) = select.view().copied()
            && candidate.view().is_some_and(|view| {
                (view.zoom(), view.is_fit()) != (leader.zoom(), leader.is_fit())
            })
        {
            candidate.follow(&leader, interactive);
        }
        let (select, candidate) = self.pool.visible_mut();
        if let Some(view) = select {
            self.sides[0].compose(view, output, since);
        }
        if let Some(view) = candidate {
            self.sides[1].compose(view, output, since);
        }
    }

    fn until_settled(&mut self, since: Instant) {
        let deadline = Instant::now() + DEADLINE;
        while self.sides.iter().any(|side| side.settled.is_none()) {
            assert!(
                Instant::now() < deadline,
                "timed out: {:?}",
                self.pool.stats()
            );
            self.frame(since, false);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn report(&self, phase: &str) {
        let stats = self.pool.stats();
        println!(
            "{phase:<26} select draft {:>5} ms settled {:>5} ms | candidate draft {:>5} ms settled {:>5} ms | decoding {} parked {} mosaics {:.0} MiB GPU {:.0} MiB",
            ms(self.sides[0].draft),
            ms(self.sides[0].settled),
            ms(self.sides[1].draft),
            ms(self.sides[1].settled),
            stats.decoding,
            stats.parked,
            stats.mosaic_bytes as f64 / 1048576.0,
            stats.gpu_bytes as f64 / 1048576.0,
        );
    }
}

fn ms(duration: Option<Duration>) -> String {
    duration.map_or_else(
        || "-".to_owned(),
        |d| format!("{:.0}", d.as_secs_f64() * 1e3),
    )
}

fn percentile(sorted: &[Duration], fraction: f64) -> f64 {
    let index = ((sorted.len() - 1) as f64 * fraction).round() as usize;
    sorted[index].as_secs_f64() * 1e3
}

fn name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn main() {
    let mut pane = (1280_u32, 1600_u32);
    let mut pan_frames = 120_usize;
    let mut photos = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--pane" => {
                let size = args.next().expect("--pane WxH");
                let (w, h) = size.split_once('x').expect("WxH");
                pane = (w.parse().unwrap(), h.parse().unwrap());
            }
            "--pan-frames" => pan_frames = args.next().unwrap().parse().unwrap(),
            _ => photos.push(PathBuf::from(arg)),
        }
    }
    assert!(
        photos.len() >= 2,
        "usage: compare_bench [--pane WxH] [--pan-frames N] <a> <b> [<c>...]"
    );

    let (device, queue) = pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .expect("adapter");
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("compare bench"),
                required_limits: adapter.limits(),
                ..Default::default()
            })
            .await
            .expect("device")
    });
    let compositor = Arc::new(TiledCompositor::new(device, queue).expect("compositor"));
    let mut pool = DevelopPool::new(Arc::clone(&compositor), PoolConfig::default());
    pool.set_viewport(pane.0, pane.1);
    let edits = EditParameters::new(ExposureEv::new(0.0).unwrap());
    let mut bench = Bench {
        pool,
        photos,
        edits,
        output: Dimensions::new(pane.0, pane.1).unwrap(),
        sides: [Side::new(1, edits), Side::new(2, edits)],
        next_image: 2,
    };
    println!(
        "panes {}x{} each; select {}, candidate {}",
        pane.0,
        pane.1,
        name(&bench.photos[0]),
        name(&bench.photos[1])
    );

    // 1. Open both sides.
    let started = Instant::now();
    bench.pool.show(bench.request(0), Vec::new(), started);
    let next = bench.next_candidates(1);
    bench
        .pool
        .show_companion(Some(bench.request(1)), next, started);
    bench.until_settled(started);
    bench.report("open (cold, both)");

    // 2. Both to 100 %.
    for side in &mut bench.sides {
        side.restart();
    }
    let started = Instant::now();
    if let Some(view) = bench.pool.current_mut() {
        view.apply_preset(ZoomPreset::Full);
    }
    bench.until_settled(started);
    bench.report("100 % (synced)");

    // 3. A synced drag pan at 100 %.
    let mut cpu = Vec::with_capacity(pan_frames);
    let readbacks = compositor.readbacks().0;
    let mut total = Vec::with_capacity(pan_frames);
    let started = Instant::now();
    for frame in 0..pan_frames {
        let at = Instant::now();
        // Back and forth so the drag stays inside the image.
        let direction = if (frame / 40) % 2 == 0 { 1.0 } else { -1.0 };
        if let Some(view) = bench.pool.current_mut() {
            view.pan(-14.0 * direction, -6.0 * direction);
        }
        let (select, candidate) = bench.pool.visible_mut();
        if let (Some(select), Some(candidate)) = (select, candidate)
            && let Some(leader) = select.view().copied()
        {
            candidate.follow(&leader, true);
        }
        bench.frame(started, true);
        cpu.push(at.elapsed());
        compositor.wait_idle().expect("idle");
        total.push(at.elapsed());
        if let Some(rest) = (at + PAN_INTERVAL).checked_duration_since(Instant::now()) {
            std::thread::sleep(rest);
        }
    }
    cpu.sort();
    total.sort();
    let over = total
        .iter()
        .filter(|frame| **frame > Duration::from_millis(16))
        .count();
    println!(
        "synced pan {pan_frames} frames: UI thread p50 {:.1} p95 {:.1} max {:.1} ms; with GPU p50 {:.1} p95 {:.1} max {:.1} ms; {over} frames over 16 ms; {} readbacks",
        percentile(&cpu, 0.5),
        percentile(&cpu, 0.95),
        percentile(&cpu, 1.0),
        percentile(&total, 0.5),
        percentile(&total, 0.95),
        percentile(&total, 1.0),
        compositor.readbacks().0 - readbacks,
    );
    for side in &mut bench.sides {
        side.restart();
    }
    let stopped = Instant::now();
    bench.until_settled(stopped);
    bench.report("settled after the drag");

    // 4. Swap sides: the views trade places.
    let started = Instant::now();
    let next = bench.next_candidates(1);
    let shown = bench.pool.show(bench.request(1), next, started);
    bench.sides.swap(0, 1);
    for side in &mut bench.sides {
        side.restart();
    }
    bench.until_settled(started);
    bench.report(&format!("swap ({shown:?})"));

    // 5. Advance the candidate to a prefetched third photo.
    if bench.photos.len() > 2 {
        let process = bench.edits.process;
        let deadline = Instant::now() + DEADLINE;
        while !bench.pool.is_prefetched(&bench.photos[2], process)
            || bench.pool.stats().decoding > 0
        {
            assert!(Instant::now() < deadline, "prefetch timed out");
            bench.frame(Instant::now(), false);
            std::thread::sleep(Duration::from_millis(5));
        }
        let started = Instant::now();
        let next = bench.next_candidates(2);
        let shown = bench
            .pool
            .show_companion(Some(bench.request(2)), next, started);
        bench.sides[1] = bench.new_side();
        bench.until_settled(started);
        bench.report(&format!("advance ({})", kind(shown)));
    }
    let stats = bench.pool.stats();
    println!(
        "visible opens {} prefetch opens {} hits {}",
        stats.visible_opens, stats.prefetch_opens, stats.prefetch_hits
    );
    let frames = compositor.frame_pool();
    println!(
        "frame pool {:.1} MiB (high {:.1}) | {} textures | {} reused, {} allocated, {} unpooled | readbacks {}",
        frames.bytes as f64 / (1 << 20) as f64,
        frames.high_water as f64 / (1 << 20) as f64,
        frames.textures,
        frames.reuses,
        frames.allocations,
        frames.unpooled,
        compositor.readbacks().0,
    );
    bench.pool.shutdown();
}

fn kind(shown: Shown) -> &'static str {
    match shown {
        Shown::Prefetched { draft: true } => "prefetched",
        Shown::Prefetched { draft: false } => "prefetching",
        Shown::Cold => "cold",
        Shown::Unchanged => "same",
    }
}
