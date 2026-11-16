//! Measures fast stepping (#52) through a folder of RAW files, headless:
//!
//! ```text
//! cargo run --release -p preview-service --example step_bench -- [--mode MODE] [--viewport WxH] <raw>...
//! /usr/bin/time -l target/release/examples/step_bench --mode rapid <raw>...   # peak RSS on macOS
//! ```
//!
//! Modes:
//!
//! - `steps` (default): step forward one photo at a time, waiting for the
//!   settled frame and then `--look-ms` (default 1500) "looking" at it, as a
//!   photographer culling would; neighbours prefetch meanwhile. Then step
//!   back once.
//! - `cold`: the same with prefetch off (every step is cold).
//! - `rapid`: step forward every `--interval-ms` (default 50, a held arrow
//!   key) through every photo, then wait for the last one to settle.
//!
//! For every step it prints the time from the step to the stand-in
//! (embedded preview) being available, to the first composed (draft) frame
//! and to the settled frame, and whether the photo was prefetched. Prints
//! numbers and file names only, never pixels.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use develop_pyramid::Quality;
use image_domain::{Dimensions, EditParameters, ExposureEv, FrameIdentity, FrameSession, ImageId};
use preview_service::develop::{
    ComposeOutcome, DevelopPool, PhotoRequest, PoolConfig, Shown, prefetch_offsets,
};
use preview_service::standin::{STANDIN_LONG_EDGE, StandinLoader, StandinRequest, StandinResult};
use viewport_renderer::TiledCompositor;

const STANDIN_WINDOW: usize = 5;

struct Bench {
    pool: DevelopPool,
    loader: StandinLoader,
    standins: HashMap<PathBuf, Duration>,
    photos: Vec<PathBuf>,
    edits: EditParameters,
    image: u64,
    viewport: (u32, u32),
}

#[derive(Default)]
struct StepTimes {
    standin: Option<Duration>,
    draft: Option<Duration>,
    settled: Option<Duration>,
}

impl Bench {
    fn request(&self, index: usize) -> PhotoRequest {
        PhotoRequest::new(self.photos[index].clone(), self.edits)
    }

    fn around(&self, index: usize, count: usize, forward: bool) -> Vec<usize> {
        prefetch_offsets(count, forward)
            .into_iter()
            .filter_map(|offset| index.checked_add_signed(offset))
            .filter(|&neighbour| neighbour < self.photos.len())
            .collect()
    }

    fn drain_standins(&mut self, step: Instant, current: &PathBuf, times: &mut StepTimes) {
        while let Some(result) = self.loader.try_result() {
            if let StandinResult::Ready(standin) = result {
                if &standin.path == current && times.standin.is_none() {
                    times.standin = Some(step.elapsed());
                }
                self.standins.insert(standin.path, standin.decoded_in);
            }
        }
    }

    /// Steps to `index`; with `wait`, until its frame settles.
    fn step(&mut self, index: usize, forward: bool, wait: bool) -> (Shown, StepTimes) {
        let started = Instant::now();
        let current = self.photos[index].clone();
        let neighbours = self
            .around(index, self.pool.config().neighbours, forward)
            .into_iter()
            .map(|neighbour| self.request(neighbour))
            .collect();
        let shown = self.pool.show(self.request(index), neighbours, started);
        let mut times = StepTimes::default();
        if self.standins.contains_key(&current) {
            times.standin = Some(started.elapsed());
        }
        let wanted: Vec<PathBuf> = std::iter::once(index)
            .chain(self.around(index, STANDIN_WINDOW, forward))
            .map(|index| self.photos[index].clone())
            .filter(|path| !self.standins.contains_key(path))
            .collect();
        self.loader.request(
            wanted
                .into_iter()
                .map(|path| StandinRequest::new(path, self.edits.geometry)),
        );
        // Keep the stand-in cache to the window, like the app.
        let window: Vec<PathBuf> = std::iter::once(index)
            .chain(self.around(index, STANDIN_WINDOW + 2, forward))
            .map(|index| self.photos[index].clone())
            .collect();
        self.standins.retain(|path, _| window.contains(path));
        if !wait {
            self.pool.pump(Instant::now());
            self.drain_standins(started, &current, &mut times);
            return (shown, times);
        }
        self.image += 1;
        let mut session = FrameSession::with_edits(ImageId::new(self.image), self.edits);
        let mut identity: Option<FrameIdentity> = None;
        let output = Dimensions::new(self.viewport.0, self.viewport.1).unwrap();
        let deadline = started + Duration::from_secs(60);
        while times.settled.is_none() {
            assert!(Instant::now() < deadline, "step timed out");
            let pumped = self.pool.pump(Instant::now());
            assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
            self.drain_standins(started, &current, &mut times);
            let Some(view) = self.pool.current_mut() else {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            };
            if identity.is_none()
                && let Some(opened) = view.opened()
            {
                let developed = opened.pyramid.developed_size();
                identity = Some(
                    session
                        .source_ready(Dimensions::new(developed.0, developed.1).unwrap(), output)
                        .unwrap()
                        .identity(),
                );
            }
            let Some(frame_identity) = identity else {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            };
            if view.needs_compose(Instant::now()) {
                match view
                    .compose(frame_identity, |candidate| session.admit(candidate))
                    .expect("compose")
                {
                    Ok(frame) => {
                        view.compositor().wait_idle().expect("idle");
                        let draft = frame.report.quality == Quality::Draft
                            || frame.report.visible_resident < frame.report.visible_tiles;
                        times.draft.get_or_insert(started.elapsed());
                        if !draft {
                            times.settled = Some(started.elapsed());
                        }
                    }
                    Err(ComposeOutcome::NotReady | ComposeOutcome::Rejected(_)) => {}
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let _ = &mut session;
        (shown, times)
    }

    /// Keeps pumping for `duration`, as the app's timer would.
    fn idle(&mut self, duration: Duration) {
        let until = Instant::now() + duration;
        while Instant::now() < until {
            self.pool.pump(Instant::now());
            while let Some(result) = self.loader.try_result() {
                if let StandinResult::Ready(standin) = result {
                    self.standins.insert(standin.path, standin.decoded_in);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn ms(duration: Option<Duration>) -> String {
    duration.map_or_else(
        || "-".to_owned(),
        |d| format!("{:.0}", d.as_secs_f64() * 1e3),
    )
}

fn print_step(bench: &Bench, index: usize, shown: Shown, times: &StepTimes) {
    let name = bench.photos[index]
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let kind = match shown {
        Shown::Prefetched { draft: true } => "prefetched",
        Shown::Prefetched { draft: false } => "prefetching",
        Shown::Cold => "cold",
        Shown::Unchanged => "same",
    };
    let stats = bench.pool.stats();
    println!(
        "{index:>3} {name:<44} {kind:<11} stand-in {:>5} ms  draft {:>5} ms  settled {:>5} ms | parked {} decoding {} mosaics {:.0} MiB GPU {:.0} MiB",
        ms(times.standin),
        ms(times.draft),
        ms(times.settled),
        stats.parked,
        stats.decoding,
        stats.mosaic_bytes as f64 / 1048576.0,
        stats.gpu_bytes as f64 / 1048576.0,
    );
}

fn main() {
    let mut mode = "steps".to_owned();
    let mut viewport = (2560_u32, 1600_u32);
    let mut look = Duration::from_millis(1500);
    let mut interval = Duration::from_millis(50);
    let mut photos = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mode" => mode = args.next().expect("--mode MODE"),
            "--viewport" => {
                let size = args.next().expect("--viewport WxH");
                let (w, h) = size.split_once('x').expect("WxH");
                viewport = (w.parse().unwrap(), h.parse().unwrap());
            }
            "--look-ms" => {
                look = Duration::from_millis(args.next().unwrap().parse().unwrap());
            }
            "--interval-ms" => {
                interval = Duration::from_millis(args.next().unwrap().parse().unwrap());
            }
            _ => photos.push(PathBuf::from(arg)),
        }
    }
    assert!(
        !photos.is_empty(),
        "usage: step_bench [--mode steps|cold|rapid] <raw>..."
    );

    let (device, queue) = pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .expect("adapter");
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("step bench"),
                required_limits: adapter.limits(),
                ..Default::default()
            })
            .await
            .expect("device")
    });
    let compositor = Arc::new(TiledCompositor::new(device, queue).expect("compositor"));
    let mut config = PoolConfig::default();
    if mode == "cold" {
        config.neighbours = 0;
    }
    let mut pool = DevelopPool::new(Arc::clone(&compositor), config);
    pool.set_viewport(viewport.0, viewport.1);
    let mut bench = Bench {
        pool,
        loader: StandinLoader::new(STANDIN_LONG_EDGE, None).expect("stand-in loader"),
        standins: HashMap::new(),
        photos,
        edits: EditParameters::new(ExposureEv::new(0.0).unwrap()),
        image: 0,
        viewport,
    };
    println!(
        "mode {mode}, viewport {}x{}, {} photos, neighbours {}",
        viewport.0,
        viewport.1,
        bench.photos.len(),
        bench.pool.config().neighbours
    );
    let count = bench.photos.len();
    match mode.as_str() {
        "steps" | "cold" => {
            for index in 0..count {
                let (shown, times) = bench.step(index, true, true);
                print_step(&bench, index, shown, &times);
                bench.idle(look);
            }
            if count > 1 {
                let (shown, times) = bench.step(count - 2, false, true);
                print_step(&bench, count - 2, shown, &times);
            }
        }
        "rapid" => {
            let started = Instant::now();
            for index in 0..count - 1 {
                let (shown, times) = bench.step(index, true, false);
                print_step(&bench, index, shown, &times);
                let next = started + interval * (index as u32 + 1);
                while Instant::now() < next {
                    bench.pool.pump(Instant::now());
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            let (shown, times) = bench.step(count - 1, true, true);
            print_step(&bench, count - 1, shown, &times);
            println!(
                "held key through {count} photos in {:.0} ms; last photo settled {} ms after its step",
                (interval * (count as u32 - 1)).as_secs_f64() * 1e3,
                ms(times.settled)
            );
            bench.idle(Duration::from_secs(3));
            let stats = bench.pool.stats();
            println!(
                "after 3 s: parked {} decoding {} visible opens {} prefetch opens {} hits {} wasted {}",
                stats.parked,
                stats.decoding,
                stats.visible_opens,
                stats.prefetch_opens,
                stats.prefetch_hits,
                stats.prefetch_wasted
            );
        }
        other => panic!("unknown mode {other}"),
    }
    let stats = bench.pool.stats();
    println!(
        "visible opens {} prefetch opens {} hits {} wasted {}",
        stats.visible_opens, stats.prefetch_opens, stats.prefetch_hits, stats.prefetch_wasted
    );
    let frames = compositor.frame_pool();
    println!(
        "frame pool {:.1} MiB (high {:.1}) | {} reused, {} allocated, {} unpooled | readbacks {}",
        frames.bytes as f64 / (1 << 20) as f64,
        frames.high_water as f64 / (1 << 20) as f64,
        frames.reuses,
        frames.allocations,
        frames.unpooled,
        compositor.readbacks().0,
    );
    bench.pool.shutdown();
}
