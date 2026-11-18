//! Measures the Develop view on one RAW file, headless:
//!
//! ```text
//! cargo run --release -p preview-service --example develop_bench -- <raw> [WIDTHxHEIGHT] [PROCESS] [MAX_TEXTURE]
//! /usr/bin/time -l target/release/examples/develop_bench <raw>   # peak RSS on macOS
//! ```
//!
//! Prints the time to the first (draft) frame, the time to settle at Fit,
//! 1:2 and 100 %, the exposure tick (edit → composed and GPU-idle) at every
//! level, the white balance drag tick (a source-calibration change: resident
//! planes are drawn with a per-draw correction) and the time from the last
//! white balance tick to settled, re-developed tiles (#59), the tone-control
//! drag tick (#56, final pass only), and the cache sizes. Prints numbers only, never pixels. `PROCESS`
//! (default: the latest) selects the process version, for example `3` to
//! measure without process 4's base tone curve. `MAX_TEXTURE` caps the
//! device's 2D texture size, so a viewport beyond it measures the CPU
//! fallback (#25). Every drag prints the GPU → CPU readbacks it made (none,
//! on the GPU path) and the run ends with the frame pool. With a spatial stage
//! (process 6) it also times that GPU pass alone on a Fit-sized plane and on
//! one 1:1 tile.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use develop_pyramid::{PresentationRejection, Quality, SourceId, ZoomPreset};
use image_domain::{
    Dimensions, EditParameters, ExposureEv, FrameIdentity, FrameSession, ImageId, ProcessVersion,
    TemperatureTint, ToneAdjustments, WhiteBalance,
};
use preview_service::develop::{
    ComposeOutcome, ComposedFrame, DevelopConfig, DevelopView, GPU_CACHE_BYTES,
};
use viewport_renderer::TiledCompositor;

const TICKS: usize = 30;

fn compose(
    view: &mut DevelopView,
    session: &FrameSession,
    identity: FrameIdentity,
) -> Result<ComposedFrame, ComposeOutcome> {
    let frame = view
        .compose(identity, |candidate| session.admit(candidate))
        .expect("compose");
    view.compositor().wait_idle().expect("idle");
    frame
}

fn settle(
    view: &mut DevelopView,
    session: &FrameSession,
    identity: FrameIdentity,
) -> ComposedFrame {
    loop {
        match compose(view, session, identity) {
            Ok(frame)
                if frame.report.quality == Quality::Settled
                    && frame.report.visible_resident == frame.report.visible_tiles
                    && view.stats().pending == 0 =>
            {
                return frame;
            }
            Ok(_)
            | Err(ComposeOutcome::NotReady)
            | Err(ComposeOutcome::Rejected(PresentationRejection::DraftAfterSettled)) => {}
            Err(other) => panic!("{other:?}"),
        }
        view.pump_wait(Duration::from_millis(5));
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let path = PathBuf::from(
        args.next()
            .expect("usage: develop_bench <raw> [WxH] [process]"),
    );
    let viewport = args
        .next()
        .and_then(|size| {
            let (w, h) = size.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((2560_u32, 1600_u32));
    let process = args.next().map_or(ProcessVersion::LATEST, |number| {
        number
            .parse()
            .ok()
            .and_then(ProcessVersion::from_number)
            .expect("unknown process version")
    });
    let max_texture: Option<u32> = args
        .next()
        .map(|value| value.parse().expect("MAX_TEXTURE in pixels"));

    let (device, queue) = pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .expect("adapter");
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("develop bench"),
                required_limits: wgpu::Limits {
                    max_texture_dimension_2d: max_texture
                        .unwrap_or(u32::MAX)
                        .min(adapter.limits().max_texture_dimension_2d),
                    ..adapter.limits()
                },
                ..Default::default()
            })
            .await
            .expect("device")
    });
    let compositor = Arc::new(TiledCompositor::new(device, queue).expect("compositor"));

    let started = Instant::now();
    let mut edits = EditParameters::with_process(process, ExposureEv::new(0.0).unwrap());
    let mut view = DevelopView::open(
        path,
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
    let opened = view.opened().unwrap();
    let developed = opened.pyramid.developed_size();
    println!(
        "{} {}: developed {}x{}, orientation {}, viewport {}x{}",
        opened.metadata.make,
        opened.metadata.model,
        developed.0,
        developed.1,
        opened.orientation.exif_value(),
        viewport.0,
        viewport.1
    );
    for level in opened.pyramid.levels() {
        println!(
            "  level {:<6} {}x{} scale {:.4} {:?} tiles {}",
            level.key.label(),
            level.width,
            level.height,
            level.scale,
            level.storage,
            level.grid.len()
        );
    }
    let output = Dimensions::new(viewport.0, viewport.1).unwrap();
    let mut session = FrameSession::with_edits(ImageId::new(1), edits);
    let mut identity = session
        .source_ready(Dimensions::new(developed.0, developed.1).unwrap(), output)
        .unwrap()
        .identity();

    loop {
        match compose(&mut view, &session, identity) {
            Ok(frame) => {
                println!(
                    "draft visible after {:?} ({}, decode {:?})",
                    started.elapsed(),
                    frame.report.target.label(),
                    view.stats().service.decode.unwrap_or_default()
                );
                break;
            }
            Err(ComposeOutcome::NotReady) => {
                view.pump_wait(Duration::from_millis(5));
            }
            Err(other) => panic!("{other:?}"),
        }
    }

    let mut stops = 0.0_f32;
    for (name, preset) in [
        ("Fit", ZoomPreset::Fit),
        ("1:2", ZoomPreset::Half),
        ("100%", ZoomPreset::Full),
    ] {
        let from = Instant::now();
        view.apply_preset(preset);
        let frame = settle(&mut view, &session, identity);
        let settled_after = from.elapsed();
        let mut ticks = Vec::with_capacity(TICKS);
        let mut encode = Vec::with_capacity(TICKS);
        let readbacks = view.stats().readbacks.0;
        for _ in 0..TICKS {
            stops = if stops >= 1.0 { -1.0 } else { stops + 0.1 };
            edits = EditParameters::with_process(process, ExposureEv::new(stops).unwrap());
            let tick = Instant::now();
            if let Some(request) = session.change_edits(edits, output).unwrap() {
                identity = request.identity();
            }
            view.set_edits(edits);
            view.compose(identity, |candidate| session.admit(candidate))
                .expect("compose")
                .expect("tick frame");
            encode.push(tick.elapsed());
            view.compositor().wait_idle().expect("idle");
            ticks.push(tick.elapsed());
        }
        ticks.sort();
        encode.sort();
        let stats = view.stats();
        println!(
            "{name:>5}: target {:<6} settled in {:>9.1?} ({} tiles) | exposure tick median {:.2?} (encode {:.2?}) max {:.2?} | readbacks {}{} | draws {} | GPU {:.1} MiB (high {:.1}) CPU {:.1} MiB | runs src {} lin {} spa {} fin {}",
            frame.report.target.label(),
            settled_after,
            frame.report.visible_tiles,
            ticks[TICKS / 2],
            encode[TICKS / 2],
            ticks[TICKS - 1],
            stats.readbacks.0 - readbacks,
            if frame.report.cpu_fallback {
                " (CPU fallback)"
            } else {
                ""
            },
            frame.report.draws,
            mib(stats.gpu.bytes),
            mib(stats.gpu.high_water),
            mib(stats.service.cpu_cache.bytes),
            stats.runs.source,
            stats.runs.linear,
            stats.runs.spatial,
            stats.runs.final_pass,
        );

        // A white balance drag: one tick per temperature step, then release.
        let base = edits;
        let mut ticks = Vec::with_capacity(TICKS);
        let readbacks = view.stats().readbacks.0;
        for step in 0..TICKS {
            let temperature = 4000.0 + 100.0 * step as f32;
            edits = base
                .with_white_balance(WhiteBalance::Custom(TemperatureTint::new(temperature, 5.0)));
            let tick = Instant::now();
            if let Some(request) = session.change_edits(edits, output).unwrap() {
                identity = request.identity();
            }
            view.set_edits(edits);
            let _ = view
                .compose(identity, |candidate| session.admit(candidate))
                .expect("compose");
            view.compositor().wait_idle().expect("idle");
            ticks.push(tick.elapsed());
        }
        let drag_readbacks = view.stats().readbacks.0 - readbacks;
        let released = Instant::now();
        let frame = settle(&mut view, &session, identity);
        let settled_after = released.elapsed();
        ticks.sort();
        let stats = view.stats();
        println!(
            "{name:>5}: white balance tick median {:.2?} max {:.2?} | readbacks {} | settled {:>9.1?} after release ({} tiles, {} ms of it the settle delay) | runs src {} lin {}",
            ticks[TICKS / 2],
            ticks[TICKS - 1],
            drag_readbacks,
            settled_after,
            frame.report.visible_tiles,
            preview_service::develop::SETTLE_DELAY.as_millis(),
            stats.runs.source,
            stats.runs.linear,
        );
        edits = base;
        if let Some(request) = session.change_edits(edits, output).unwrap() {
            identity = request.identity();
        }
        view.set_edits(edits);
        settle(&mut view, &session, identity);

        // A tone-control drag (#56): every control moves each tick, so the
        // final pass evaluates all of them; it must not re-develop tiles.
        let runs_before = view.stats().runs;
        let readbacks = view.stats().readbacks.0;
        let mut ticks = Vec::with_capacity(TICKS);
        for step in 0..TICKS {
            let value = -75.0 + 5.0 * step as f32;
            edits = base.with_tone(ToneAdjustments {
                contrast: value,
                highlights: -value,
                shadows: value,
                whites: value / 2.0,
                blacks: -value / 2.0,
                vibrance: value,
                saturation: -value / 2.0,
                ..ToneAdjustments::IDENTITY
            });
            let tick = Instant::now();
            if let Some(request) = session.change_edits(edits, output).unwrap() {
                identity = request.identity();
            }
            view.set_edits(edits);
            view.compose(identity, |candidate| session.admit(candidate))
                .expect("compose")
                .expect("tone tick frame");
            view.compositor().wait_idle().expect("idle");
            ticks.push(tick.elapsed());
        }
        ticks.sort();
        let stats = view.stats();
        let runs = stats.runs;
        println!(
            "{name:>5}: tone controls tick median {:.2?} max {:.2?} | readbacks {} | runs src +{} lin +{}",
            ticks[TICKS / 2],
            ticks[TICKS - 1],
            stats.readbacks.0 - readbacks,
            runs.source - runs_before.source,
            runs.linear - runs_before.linear,
        );
        edits = base;
        if let Some(request) = session.change_edits(edits, output).unwrap() {
            identity = request.identity();
        }
        view.set_edits(edits);
        settle(&mut view, &session, identity);
    }
    let stats = view.stats();
    let pool = stats.frame_pool;
    println!(
        "frame pool {:.1} MiB (high {:.1}, cap {:.0}) | {} textures | {} reused, {} allocated, {} unpooled | GPU planes high {:.1} MiB | readbacks {} | CPU fallback frames {}",
        mib(pool.bytes),
        mib(pool.high_water),
        mib(pool.budget),
        pool.textures,
        pool.reuses,
        pool.allocations,
        pool.unpooled,
        mib(stats.gpu.high_water),
        stats.readbacks.0,
        stats.cpu_fallback_frames,
    );
    if let Some(look) = image_domain::SpatialLook::for_process(process) {
        let tile = develop_pyramid::TILE_CORE + 2 * develop_pyramid::TILE_HALO;
        for (name, width, height, scale) in [
            ("Fit plane", developed.0 / 4, developed.1 / 4, 0.25),
            ("1:1 tile", tile, tile, 1.0),
        ] {
            let compositor = view.compositor();
            let pixels: Vec<[f32; 3]> = (0..width * height)
                .map(|i| {
                    let v = 0.05 + 0.4 * ((i * 2_654_435_761_u32) >> 24) as f32 / 255.0;
                    [v, v * 0.9, v * 1.1]
                })
                .collect();
            let input = compositor
                .upload_plane(width, height, &viewport_renderer::pack_rgba16f(&pixels))
                .expect("upload");
            let kernel = look.kernel(Some(3200), scale);
            let mut times = Vec::with_capacity(TICKS);
            for _ in 0..TICKS {
                let start = Instant::now();
                let output = compositor.apply_spatial(&input, &kernel);
                compositor.wait_idle().expect("idle");
                times.push(start.elapsed());
                drop(output);
            }
            times.sort();
            println!(
                "spatial pass ({name} {width}x{height}, ISO 3200 reach {}): median {:.2?} max {:.2?}",
                kernel.reach(),
                times[TICKS / 2],
                times[TICKS - 1]
            );
        }
    }
    view.shutdown();
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}
