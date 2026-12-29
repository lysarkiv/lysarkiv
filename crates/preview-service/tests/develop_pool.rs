//! Headless checks of fast stepping (#52) and comparing (#57) on the
//! public RAW fixtures: prefetched neighbours are promoted with their draft
//! and without a new decode, a different process version is never reused,
//! rapid stepping never runs more than [`MAX_DECODES`] decodes, and a
//! compare companion decodes beside the visible photo, follows its view,
//! swaps sides without a decode and advances to a prefetched candidate,
//! and both sides bind a camera profile (#254) installed while they show.
//! They skip (pass) without a GPU adapter.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use develop_pyramid::ZoomPreset;
use image_domain::{EditParameters, ExposureEv, ProcessVersion};
use preview_service::develop::{
    DevelopPool, MAX_DECODES, PhotoRequest, PoolConfig, PoolStats, Shown,
};
use viewport_renderer::TiledCompositor;

const VIEWPORT: (u32, u32) = (1200, 800);
const DEADLINE: Duration = Duration::from_secs(180);
const PHOTOS: [&str; 3] = [
    "pentax-k10d-iso100.pef",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "fujifilm-gfx-50r-iso100-compressed.raf",
];

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw")
        .join(name)
}

fn compositor() -> Option<Arc<TiledCompositor>> {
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
                label: Some("develop pool test"),
                required_features: wgpu::Features::empty(),
                required_limits: adapter.limits(),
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

fn edits(process: ProcessVersion) -> EditParameters {
    EditParameters::with_process(process, ExposureEv::new(0.0).unwrap())
}

fn request(index: usize) -> PhotoRequest {
    PhotoRequest::new(fixture(PHOTOS[index]), edits(ProcessVersion::LATEST))
}

fn pool(config: PoolConfig) -> Option<DevelopPool> {
    let mut pool = DevelopPool::new(compositor()?, config);
    pool.set_viewport(VIEWPORT.0, VIEWPORT.1);
    Some(pool)
}

/// Pumps like the app's timer until `done`, checking the decode limit.
fn pump_until(pool: &mut DevelopPool, mut done: impl FnMut(&DevelopPool) -> bool) {
    let deadline = Instant::now() + DEADLINE;
    while !done(pool) {
        assert!(Instant::now() < deadline, "timed out: {:?}", pool.stats());
        let pumped = pool.pump(Instant::now());
        assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
        assert_decodes_bounded(pool.stats());
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn assert_decodes_bounded(stats: PoolStats) {
    assert!(
        stats.decoding <= MAX_DECODES,
        "{} decodes running: {stats:?}",
        stats.decoding
    );
}

fn has_draft(pool: &DevelopPool) -> bool {
    pool.current().is_some_and(|view| view.has_draft())
}

#[test]
fn prefetched_neighbour_is_promoted_with_its_draft_and_no_new_decode() {
    require_raw_fixtures!(&PHOTOS[..2]);
    let Some(mut pool) = pool(PoolConfig::default()) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let now = Instant::now();
    assert_eq!(pool.show(request(0), vec![request(1)], now), Shown::Cold);
    pump_until(&mut pool, has_draft);
    let process = ProcessVersion::LATEST;
    pump_until(&mut pool, |pool| {
        pool.is_prefetched(&fixture(PHOTOS[1]), &edits(process)) && pool.stats().decoding == 0
    });
    assert_eq!(pool.stats().prefetch_opens, 1);

    let later = now + Duration::from_secs(5);
    let shown = pool.show(request(1), vec![request(0)], later);
    assert_eq!(shown, Shown::Prefetched { draft: true });
    assert!(has_draft(&pool));
    let stats = pool.stats();
    assert_eq!(stats.visible_opens, 1, "{stats:?}");
    assert_eq!(stats.prefetch_hits, 1, "{stats:?}");
    // The photo stepped away from stays parked as a neighbour.
    assert!(pool.is_prefetched(&fixture(PHOTOS[0]), &edits(process)));

    // Stepping back is a hit too, and it keeps its own edits.
    let mut brighter = request(0);
    brighter.edits = EditParameters::with_process(process, ExposureEv::new(1.0).unwrap());
    let shown = pool.show(brighter, vec![request(1)], later + Duration::from_secs(5));
    assert_eq!(shown, Shown::Prefetched { draft: true });
    assert_eq!(pool.stats().visible_opens, 1);
    pool.shutdown();
}

/// Only the shown photo's file read goes first: a prefetched neighbour
/// reads below it, and stepping to the neighbour moves the priority with
/// the photo.
#[test]
fn only_the_shown_photo_reads_first() {
    require_raw_fixtures!(&PHOTOS[..2]);
    let Some(mut pool) = pool(PoolConfig::default()) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let now = Instant::now();
    pool.show(request(0), vec![request(1)], now);
    pool.pump(now);
    assert!(pool.current().is_some_and(|view| view.on_screen()));
    let process = ProcessVersion::LATEST;
    pump_until(&mut pool, |pool| {
        pool.is_prefetched(&fixture(PHOTOS[1]), &edits(process)) && pool.stats().decoding == 0
    });
    assert_eq!(pool.stats().on_screen, 1, "the neighbour reads below");

    let later = now + Duration::from_secs(5);
    pool.show(request(1), vec![request(0)], later);
    pool.pump(later);
    assert!(pool.current().is_some_and(|view| view.on_screen()));
    assert_eq!(pool.stats().on_screen, 1, "the photo left reads below");
    pool.shutdown();
}

/// One version of a photo: its own id and edits (#526).
fn version(index: usize, id: &str, stops: f32) -> PhotoRequest {
    let edits =
        EditParameters::with_process(ProcessVersion::LATEST, ExposureEv::new(stops).unwrap());
    PhotoRequest::new(fixture(PHOTOS[index]), edits).with_version(Some(id))
}

/// Switching back to the photo just left reuses its decoded RAW, even
/// when the two are not next to each other in the filmstrip (#526).
#[test]
fn switching_back_to_the_photo_just_left_reads_no_raw_again() {
    require_raw_fixtures!([PHOTOS[0], PHOTOS[2]]);
    let Some(mut pool) = pool(PoolConfig::default()) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut now = Instant::now();
    for round in 0..3 {
        for index in [2, 0] {
            now += Duration::from_secs(5);
            let shown = pool.show(request(index), Vec::new(), now);
            pump_until(&mut pool, has_draft);
            eprintln!(
                "round {round}, photo {index}: {shown:?}, {:?}",
                pool.stats()
            );
            if round > 0 {
                assert_eq!(shown, Shown::Prefetched { draft: true }, "{index}");
            }
        }
    }
    let stats = pool.stats();
    assert_eq!(stats.raw_reads, 2, "{stats:?}");
    assert_eq!(stats.prefetch_wasted, 0, "{stats:?}");
    pool.shutdown();
}

/// Two versions of one file read the RAW once: switching between them
/// only renders the other edits (#526). The other version is first the
/// visible one's neighbour (two cells of an open stack), then not (picked
/// from the versions list).
#[test]
fn versions_of_one_file_share_one_raw_read() {
    require_raw_fixtures!([PHOTOS[2]]);
    for neighbours in [true, false] {
        let Some(mut pool) = pool(PoolConfig::default()) else {
            eprintln!("no GPU adapter; skipping");
            return;
        };
        let [first, second] = [version(2, "v1", 0.0), version(2, "v2", 1.0)];
        let around = |other: &PhotoRequest| {
            if neighbours {
                vec![other.clone()]
            } else {
                Vec::new()
            }
        };
        let mut now = Instant::now();
        pool.show(first.clone(), around(&second), now);
        pump_until(&mut pool, has_draft);
        for round in 0..3 {
            for (shown, other) in [(&second, &first), (&first, &second)] {
                now += Duration::from_secs(5);
                let result = pool.show(shown.clone(), around(other), now);
                pump_until(&mut pool, has_draft);
                let stats = pool.stats();
                eprintln!("neighbours {neighbours}, round {round}: {result:?}, {stats:?}");
                assert_eq!(stats.raw_reads, 1, "{stats:?}");
            }
        }
        pool.shutdown();
    }
}

/// Pumps until no decode has run for a while: prefetch has done all the
/// budget allows.
fn pump_quiet(pool: &mut DevelopPool) {
    let deadline = Instant::now() + DEADLINE;
    let mut since = Instant::now();
    while since.elapsed() < Duration::from_millis(300) {
        assert!(Instant::now() < deadline, "timed out: {:?}", pool.stats());
        let pumped = pool.pump(Instant::now());
        assert!(pumped.failed.is_none(), "{:?}", pumped.failed);
        if pool.stats().decoding > 0 {
            since = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Recent photos make room for the next photo's prefetch (#526): with
/// mosaics so large that only about two and a half fit the budget,
/// stepping forward still prefetches the next photo at every step, and
/// shows it at once.
#[test]
fn recent_photos_make_room_for_the_next_prefetch() {
    require_raw_fixtures!([PHOTOS[0]]);
    let Some(compositor) = compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // Five files with the same mosaic: copies of one RAW.
    let dir = std::env::temp_dir().join(format!("lysarkiv526-pool-steps-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).expect("folder");
    let photos: Vec<PathBuf> = (0..5)
        .map(|index| {
            let path = dir.join(format!("photo-{index}.pef"));
            std::fs::copy(fixture(PHOTOS[0]), &path).expect("copy");
            path
        })
        .collect();
    let at = |index: usize| PhotoRequest::new(photos[index].clone(), edits(ProcessVersion::LATEST));

    let mut measure = DevelopPool::new(Arc::clone(&compositor), PoolConfig::default());
    measure.set_viewport(VIEWPORT.0, VIEWPORT.1);
    measure.show(at(0), Vec::new(), Instant::now());
    pump_until(&mut measure, has_draft);
    let mosaic = measure.stats().mosaic_bytes;
    measure.shutdown();

    let mut pool = DevelopPool::new(
        compositor,
        PoolConfig {
            mosaic_budget_bytes: mosaic * 5 / 2,
            ..PoolConfig::default()
        },
    );
    pool.set_viewport(VIEWPORT.0, VIEWPORT.1);
    let mut now = Instant::now();
    for index in 0..4_usize {
        now += Duration::from_secs(5);
        let neighbours = [Some(index + 1), index.checked_sub(1)]
            .into_iter()
            .flatten()
            .map(at)
            .collect();
        let shown = pool.show(at(index), neighbours, now);
        if index > 0 {
            assert_eq!(shown, Shown::Prefetched { draft: true }, "{index}");
        }
        pump_until(&mut pool, has_draft);
        pump_quiet(&mut pool);
        let process = ProcessVersion::LATEST;
        assert!(
            pool.is_prefetched(&photos[index + 1], &edits(process)),
            "photo {} after {index}: {:?}",
            index + 1,
            pool.stats()
        );
        assert!(
            pool.stats().mosaic_bytes <= mosaic * 7 / 2,
            "{:?}",
            pool.stats()
        );
    }
    pool.shutdown();
    std::fs::remove_dir_all(&dir).ok();
}

/// A recent photo is not dropped for a prefetch that would not fit even
/// without it (#526): with a large photo open, the photo before the one
/// just left stays, and going back to it reads no RAW.
#[test]
fn a_recent_photo_stays_when_dropping_it_would_not_make_room() {
    const NEXT: &str = "canon-eos-5d-iso400.cr2";
    require_raw_fixtures!(PHOTOS.into_iter().chain([NEXT]));
    let Some(compositor) = compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut sizes = Vec::new();
    let mut measure = DevelopPool::new(Arc::clone(&compositor), PoolConfig::default());
    measure.set_viewport(VIEWPORT.0, VIEWPORT.1);
    let mut now = Instant::now();
    for index in [0, 1, 2] {
        now += Duration::from_secs(5);
        measure.show(request(index), Vec::new(), now);
        pump_until(&mut measure, has_draft);
        sizes.push(measure.current().expect("open").resident_bytes().0);
    }
    measure.shutdown();
    let (older, just_left, large) = (sizes[0], sizes[1], sizes[2]);
    // The two recent photos fit; the large photo's estimate does not fit
    // beside even the photo just left alone.
    let budget = older + just_left + large / 2;
    assert!(just_left + large > budget && older < large / 2);

    let mut pool = DevelopPool::new(
        compositor,
        PoolConfig {
            mosaic_budget_bytes: budget,
            ..PoolConfig::default()
        },
    );
    pool.set_viewport(VIEWPORT.0, VIEWPORT.1);
    let next = PhotoRequest::new(fixture(NEXT), edits(ProcessVersion::LATEST));
    for index in [0, 1] {
        now += Duration::from_secs(5);
        pool.show(request(index), Vec::new(), now);
        pump_until(&mut pool, has_draft);
    }
    now += Duration::from_secs(5);
    pool.show(request(2), vec![next], now);
    pump_until(&mut pool, has_draft);
    pump_quiet(&mut pool);
    let stats = pool.stats();
    assert_eq!((stats.parked, stats.prefetch_opens), (2, 0), "{stats:?}");

    now += Duration::from_secs(5);
    let shown = pool.show(request(0), Vec::new(), now);
    assert_eq!(shown, Shown::Prefetched { draft: true });
    assert_eq!(pool.stats().raw_reads, 3, "{:?}", pool.stats());
    pool.shutdown();
}

#[test]
fn a_view_under_another_process_version_is_never_reused() {
    require_raw_fixtures!(&PHOTOS[..2]);
    let Some(mut pool) = pool(PoolConfig::default()) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let now = Instant::now();
    pool.show(request(0), vec![request(1)], now);
    pump_until(&mut pool, |pool| {
        pool.is_prefetched(&fixture(PHOTOS[1]), &edits(ProcessVersion::LATEST))
            && pool.stats().decoding == 0
    });
    let older = PhotoRequest::new(fixture(PHOTOS[1]), edits(ProcessVersion::V2));
    let shown = pool.show(older, vec![request(0)], now + Duration::from_secs(5));
    assert_eq!(shown, Shown::Cold);
    assert!(!pool.is_prefetched(&fixture(PHOTOS[1]), &edits(ProcessVersion::LATEST)));
    pump_until(&mut pool, has_draft);
    assert_eq!(pool.stats().visible_opens, 2);
    pool.shutdown();
}

/// Profile corrections choose the source from process 12 (#167): turning
/// them off re-opens a RAF with a chromatic aberration profile, and changes
/// nothing for the PEF, which has none.
#[test]
fn profile_corrections_reopen_only_a_photo_with_a_chromatic_profile() {
    require_raw_fixtures!(&PHOTOS[..2]);
    let Some(mut pool) = pool(PoolConfig::default()) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let now = Instant::now();
    let mut later = now;
    for (index, reopens) in [(0, false), (1, true)] {
        later += Duration::from_secs(5);
        pool.show(request(index), Vec::new(), later);
        pump_until(&mut pool, has_draft);
        let opened = pool.current().and_then(|view| view.opened().cloned());
        let opened = opened.expect("opened");
        assert_eq!(opened.has_chromatic_profile, reopens, "{index}");
        assert_eq!(opened.chromatic_corrected, reopens, "{index}");
        let mut off = request(index);
        off.edits.geometry.profile_corrections = false;
        assert_eq!(
            pool.current().is_some_and(|view| view.develops(&off.edits)),
            !reopens,
            "{index}"
        );
        later += Duration::from_secs(5);
        let shown = pool.show(off, Vec::new(), later);
        assert_eq!(
            shown,
            if reopens {
                Shown::Cold
            } else {
                Shown::Unchanged
            },
            "{index}"
        );
        pump_until(&mut pool, has_draft);
        let opened = pool.current().and_then(|view| view.opened().cloned());
        assert!(!opened.expect("opened").chromatic_corrected, "{index}");
    }
    pool.shutdown();
}

#[test]
fn rapid_stepping_bounds_decodes_and_drains_abandoned_ones() {
    require_raw_fixtures!(PHOTOS);
    let Some(mut pool) = pool(PoolConfig::default()) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let start = Instant::now();
    // A held arrow key: a step every 30 ms, back and forth, pumping between.
    for step in 0..24 {
        let index = [0, 1, 2, 1][step % 4];
        let neighbours = (0..PHOTOS.len())
            .filter(|&other| other != index)
            .map(request)
            .collect();
        pool.show(request(index), neighbours, Instant::now());
        let until = Instant::now() + Duration::from_millis(30);
        while Instant::now() < until {
            pool.pump(Instant::now());
            assert_decodes_bounded(pool.stats());
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    pump_until(&mut pool, has_draft);
    pump_until(&mut pool, |pool| {
        let stats = pool.stats();
        stats.retiring == 0 && stats.decoding == 0
    });
    let stats = pool.stats();
    // The dwell kept most of the 24 steps from starting a decode.
    assert!(
        stats.visible_opens + stats.prefetch_opens < 12,
        "{stats:?} after {:?}",
        start.elapsed()
    );
    pool.shutdown();
}

#[test]
fn a_compare_companion_decodes_follows_swaps_and_advances() {
    require_raw_fixtures!(PHOTOS);
    let Some(mut pool) = pool(PoolConfig::default()) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let now = Instant::now();
    assert_eq!(pool.show(request(1), Vec::new(), now), Shown::Cold);
    let shown = pool.show_companion(Some(request(0)), vec![request(2)], now);
    assert_eq!(shown, Shown::Cold);
    // Both sides decode before any prefetch.
    pump_until(&mut pool, |pool| {
        has_draft(pool) && pool.companion().is_some_and(|view| view.has_draft())
    });
    assert_eq!(pool.stats().visible_opens, 2);
    assert!(pool.stats().companion);

    // The companion follows the visible photo's zoom and pan.
    let (Some(select), Some(candidate)) = pool.visible_mut() else {
        panic!("both sides are open");
    };
    select.apply_preset(ZoomPreset::Full);
    select.pan(-200.0, 100.0);
    let leader = *select.view().expect("view");
    candidate.follow(&leader, true);
    let follower = *candidate.view().expect("view");
    assert_eq!(follower.zoom(), 1.0);
    let relative = |view: develop_pyramid::ViewState| {
        let (center, image) = (view.center(), view.image_size());
        (center.0 / image.0, center.1 / image.1)
    };
    let (a, b) = (relative(leader), relative(follower));
    assert!(
        (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05,
        "{a:?} vs {b:?}"
    );

    // Showing the companion swaps the sides: no decode, views kept.
    let later = now + Duration::from_secs(5);
    let shown = pool.show(request(0), vec![request(2)], later);
    assert_eq!(shown, Shown::Prefetched { draft: true });
    assert_eq!(pool.current_path(), Some(fixture(PHOTOS[0]).as_path()));
    assert_eq!(pool.companion_path(), Some(fixture(PHOTOS[1]).as_path()));
    assert_eq!(
        pool.current()
            .and_then(|view| view.view())
            .map(|view| view.zoom()),
        Some(1.0)
    );
    assert!(pool.current().is_some_and(|view| view.needs_compose(later)));
    assert_eq!(pool.stats().visible_opens, 2);

    // The next candidate is prefetched, then shown at once.
    let process = ProcessVersion::LATEST;
    pump_until(&mut pool, |pool| {
        pool.is_prefetched(&fixture(PHOTOS[2]), &edits(process)) && pool.stats().decoding == 0
    });
    let shown = pool.show_companion(
        Some(request(2)),
        vec![request(1)],
        later + Duration::from_secs(5),
    );
    assert_eq!(shown, Shown::Prefetched { draft: true });
    assert_eq!(pool.stats().visible_opens, 2);
    assert!(pool.stats().mosaic_bytes > 0);
    // The candidate stepped away from stays parked as a neighbour.
    assert!(pool.is_prefetched(&fixture(PHOTOS[1]), &edits(process)));

    // Ending the comparison keeps the visible photo and parks the
    // companion when it is a neighbour.
    let shown = pool.show_companion(None, vec![request(2)], later + Duration::from_secs(10));
    assert_eq!(shown, Shown::Unchanged);
    assert!(pool.companion().is_none());
    assert!(!pool.stats().companion);
    assert!(pool.is_prefetched(&fixture(PHOTOS[2]), &edits(process)));
    pool.shutdown();
}

/// A camera profile (#254) installed while the comparison shows binds on
/// both sides once the background has read it, the companion's too.
#[test]
fn the_compare_companion_binds_a_profile_installed_while_it_shows() {
    require_raw_fixtures!(&PHOTOS[1..]);
    let Some(mut pool) = pool(PoolConfig::default()) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let dir =
        std::env::temp_dir().join(format!("lysarkiv254-pool-profiles-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).expect("profiles folder");
    camera_profiles::set_dirs(vec![dir.clone()]);
    let choice = image_domain::ProfileChoice::new("Lysarkiv Pool Synthetic", "");
    let with_profile = |index: usize| {
        let mut edits = edits(ProcessVersion::LATEST);
        edits.profile = Some(choice);
        PhotoRequest::new(fixture(PHOTOS[index]), edits)
    };
    let now = Instant::now();
    assert_eq!(pool.show(with_profile(1), Vec::new(), now), Shown::Cold);
    pool.show_companion(Some(with_profile(2)), Vec::new(), now);
    pump_until(&mut pool, |pool| {
        has_draft(pool) && pool.companion().is_some_and(|view| view.has_draft())
    });
    let camera_of = |view: &preview_service::develop::DevelopView| {
        let metadata = &view.opened().expect("opened").metadata;
        camera_profiles::camera_model(&metadata.make, &metadata.model)
    };
    let cameras = [
        camera_of(pool.current().expect("current")),
        camera_of(pool.companion().expect("companion")),
    ];
    let settle = |want: fn(&camera_profiles::Lookup) -> bool| {
        let deadline = Instant::now() + DEADLINE;
        while !cameras
            .iter()
            .all(|camera| want(&camera_profiles::try_resolve(choice, camera)))
        {
            assert!(Instant::now() < deadline, "profile resolution timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    settle(|lookup| *lookup == camera_profiles::Lookup::Missing);
    pool.rebind_visible_profiles();
    assert!(pool.current().is_some_and(|view| view.profile_missing()));
    assert!(pool.companion().is_some_and(|view| view.profile_missing()));

    for (index, camera) in cameras.iter().enumerate() {
        let parts = camera_profiles::synthetic_parts("Lysarkiv Pool Synthetic", camera, 1.0);
        std::fs::write(
            dir.join(format!("synthetic-{index}.dcp")),
            camera_profiles::write(&parts),
        )
        .expect("profile");
    }
    camera_profiles::refresh();
    settle(|lookup| matches!(lookup, camera_profiles::Lookup::Resolved(_)));
    pool.rebind_visible_profiles();
    assert!(pool.current().is_some_and(|view| !view.profile_missing()));
    assert!(
        pool.companion().is_some_and(|view| !view.profile_missing()),
        "the companion binds the installed profile too"
    );
    pool.shutdown();
    std::fs::remove_dir_all(&dir).ok();
}

/// A photo on a network drive (#526): its RAW read waits for a short
/// pause on it. Stepping on before the pause ends reads nothing, not even
/// a neighbour, and the photo stopped on is read once the pause is over.
/// A zoom or an edit releases the hold at once.
#[test]
fn a_delayed_visible_read_waits_for_the_pause_and_stepping_on_reads_nothing() {
    require_raw_fixtures!(PHOTOS);
    let Some(mut pool) = pool(PoolConfig::default()) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let pause = Duration::from_millis(400);
    let start = Instant::now() + Duration::from_secs(5);
    let pump_at = |pool: &mut DevelopPool, at: Instant| {
        for _ in 0..20 {
            assert!(pool.pump(at).failed.is_none());
            std::thread::sleep(Duration::from_millis(2));
        }
    };

    // The first photo, then the next one 300 ms later: neither is read
    // while its pause runs, and neither is the other's neighbour prefetch.
    pool.show(request(0), vec![request(1)], start);
    pool.delay_visible(start + pause);
    assert!(pool.visible_held(start));
    pump_at(&mut pool, start + Duration::from_millis(300));
    let next = start + Duration::from_millis(300);
    pool.show(request(1), vec![request(0)], next);
    pool.delay_visible(next + pause);
    pump_at(&mut pool, next + Duration::from_millis(350));
    let stats = pool.stats();
    assert_eq!(stats.raw_reads, 0, "nothing read while stepping: {stats:?}");
    assert_eq!(stats.prefetch_opens, 0, "{stats:?}");

    // Stopped on it: read once the pause is over.
    let after = next + pause + Duration::from_millis(1);
    assert!(!pool.visible_held(after));
    assert!(pool.pump(after).started, "the visible read starts");
    assert_eq!(pool.stats().raw_reads, 1);
    pump_until(&mut pool, has_draft);

    // Released early (a zoom or an edit): read at once.
    let later = after + Duration::from_secs(5);
    pool.show(request(2), Vec::new(), later);
    pool.delay_visible(later + pause);
    let reads = pool.stats().raw_reads;
    pool.release_visible();
    assert!(!pool.visible_held(later));
    assert!(pool.pump(later).started, "released, it starts at once");
    assert_eq!(pool.stats().raw_reads, reads + 1);
    pump_until(&mut pool, has_draft);
    pool.shutdown();
}

/// The Loupe on a photo with a saved preview (#526): its RAW is not read
/// until it is released, however long it shows, and with prefetching off
/// no neighbour is read either, also once the photo is.
#[test]
fn a_deferred_visible_read_waits_for_its_release_and_prefetch_can_stop() {
    require_raw_fixtures!(&PHOTOS[..2]);
    let Some(mut pool) = pool(PoolConfig::default()) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    pool.set_prefetching(false);
    let start = Instant::now();
    pool.show(request(0), vec![request(1)], start);
    pool.defer_visible();
    for minutes in 0..5 {
        let at = start + Duration::from_secs(60 * minutes);
        assert!(!pool.pump(at).started);
        assert!(pool.visible_held(at));
    }
    assert_eq!(pool.stats().raw_reads, 0);

    pool.release_visible();
    pump_until(&mut pool, has_draft);
    pump_quiet(&mut pool);
    let stats = pool.stats();
    assert_eq!(stats.raw_reads, 1, "{stats:?}");
    assert_eq!(stats.prefetch_opens, 0, "no neighbour read: {stats:?}");

    // A new photo starts without the old hold.
    pool.show(request(1), Vec::new(), start + Duration::from_secs(600));
    assert!(!pool.visible_held(start + Duration::from_secs(600)));
    pool.shutdown();
}
