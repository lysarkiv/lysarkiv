//! The film stage (#479) in renders, with real film data: the starter film
//! pack (`lysarkiv/film-profiles`, `starter-1.0.0`) unpacked in the folder
//! `FILM_PACKS` names (or that folder itself). Without it the tests print a
//! note and pass, unless `FILM_MODEL_REQUIRE_DATA=1`; without a GPU adapter
//! they do too, unless `FILM_GPU_REQUIRE_ADAPTER=1`. The mixed print test
//! also uses the `FILM_MULTIGRADE_PACK` folder to check Ilford grades.

#![cfg(feature = "film")]

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use develop_settings::film::PrintGrade;
use develop_settings::{DevelopSettings, FilmData, FilmLook, film_key};
use film_model::colour::{delta_e2000_srgb, srgb_decode};
use image_domain::{
    ColourGrading, FilmField, GradeRange, LookLut, Lut3d, LutInput, OutputSpace, PointCurve,
    ToneAdjustments, ToneCurves, Vignettes,
};
use render_core::film_match::MatchFrame;
use render_core::film_stage::{FilmAdapter, folder_resolver, install, presets_pin};
use render_core::{RenderControl, RenderError, RenderRequest, develop_source, render_with};
use sha2::{Digest, Sha256};
use viewport_renderer::film::{
    FilmCachePolicy, FilmError, FilmPath, FilmRenderer, FilmRequest, install_film_renderer,
    render_film,
};
use viewport_renderer::{ComposeView, DrawPlacement, TileDraw, TiledCompositor, pack_rgba16f};

/// The issue's limit: ΔE00 under 0.5 against film-model's whole frame.
const LIMIT: f64 = 0.5;
/// The #336 stocks, printed on Portra Endura.
const STOCKS: [&str; 3] = ["kodak_portra_400", "kodak_gold_200", "kodak_ektar_100"];
const RAWS: [&str; 3] = [
    "pentax-k10d-iso100.pef",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "fujifilm-gfx-50r-iso100-compressed.raf",
];

/// The film stage is one per process: the tests take turns.
fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

fn required(variable: &str) -> bool {
    std::env::var(variable).is_ok_and(|value| value == "1")
}

/// The starter pack's folder.
fn starter() -> Option<PathBuf> {
    let Some(packs) = std::env::var_os("FILM_PACKS").map(PathBuf::from) else {
        assert!(
            !required("FILM_MODEL_REQUIRE_DATA"),
            "FILM_MODEL_REQUIRE_DATA=1 but FILM_PACKS is not set"
        );
        eprintln!("note: FILM_PACKS is not set; skipping the film stage's renders");
        return None;
    };
    let pack = [packs.clone(), packs.join("starter-1.0.0")]
        .into_iter()
        .find(|dir| dir.join("pack.toml").is_file());
    assert!(pack.is_some(), "no starter pack in {}", packs.display());
    pack
}

fn gpu() -> bool {
    let found = film_gpu::headless_device().is_some();
    assert!(
        found || !required("FILM_GPU_REQUIRE_ADAPTER"),
        "FILM_GPU_REQUIRE_ADAPTER=1 but there is no GPU adapter"
    );
    if !found {
        eprintln!("note: no GPU adapter; skipping the GPU's renders");
    }
    found
}

fn sha(path: &Path) -> String {
    format!(
        "{:x}",
        Sha256::digest(std::fs::read(path).expect("film file"))
    )
}

/// `stock` printed on Portra Endura through Arctic 2026, with the pack's
/// presets.
fn look(pack: &Path, stock: &str) -> FilmLook {
    let profile =
        |name: &str| FilmData::new(sha(&pack.join(format!("profiles/{name}.json"))), name);
    FilmLook {
        presets: Some(FilmData::new(
            presets_pin(pack).expect("pack pin"),
            "Starter presets",
        )),
        ..FilmLook::new(
            profile(stock),
            Some(profile("kodak_portra_endura")),
            FilmData::new(
                sha(&pack.join("luts/spectral_upsampling/arctic2026beta04_reflectance_xy_tc.npy")),
                "Arctic 2026",
            ),
        )
    }
}

fn raw(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw")
        .join(name)
}

/// One film render as the pipeline asked for it.
#[derive(Clone)]
struct Recorded {
    input: Vec<f32>,
    width: usize,
    height: usize,
    origin: (usize, usize),
    pitch_um: f64,
    full_pitch_um: f64,
    key: u64,
    seed: u32,
    output: Vec<f32>,
    path: FilmPath,
}

impl Recorded {
    fn request(&self) -> FilmRequest<'_> {
        FilmRequest {
            key: self.key,
            seed: self.seed,
            input: &self.input,
            width: self.width,
            height: self.height,
            origin: self.origin,
            pitch_um: self.pitch_um,
            full_pitch_um: self.full_pitch_um,
            output: OutputSpace::Srgb,
        }
    }
}

/// The adapter, keeping what it rendered.
struct Recorder {
    inner: Arc<FilmAdapter>,
    last: Mutex<Option<Recorded>>,
}

impl Recorder {
    fn keep(&self, request: &FilmRequest<'_>, output: &[f32], path: FilmPath) {
        *self.last.lock().unwrap() = Some(Recorded {
            input: request.input.to_vec(),
            width: request.width,
            height: request.height,
            origin: request.origin,
            pitch_um: request.pitch_um,
            full_pitch_um: request.full_pitch_um,
            key: request.key,
            seed: request.seed,
            output: output.to_vec(),
            path,
        });
    }

    fn last(&self) -> Recorded {
        self.last.lock().unwrap().clone().expect("a film render")
    }
}

impl FilmRenderer for Recorder {
    fn margin(&self, key: u64, pitch_um: f64) -> Result<usize, FilmError> {
        self.inner.margin(key, pitch_um)
    }

    fn render_cpu(&self, request: &FilmRequest<'_>) -> Result<Vec<f32>, FilmError> {
        let output = self.inner.render_cpu(request)?;
        self.keep(request, &output, FilmPath::Cpu);
        Ok(output)
    }

    fn render_gpu(
        &self,
        gpu: Option<(&wgpu::Device, &wgpu::Queue)>,
        request: &FilmRequest<'_>,
    ) -> Result<Vec<f32>, FilmError> {
        let output = self.inner.render_gpu(gpu, request)?;
        self.keep(request, &output, FilmPath::Gpu);
        Ok(output)
    }
}

/// Installs `adapter` as the film stage, recorded.
fn installed(adapter: FilmAdapter) -> Arc<Recorder> {
    let adapter = Arc::new(adapter);
    install(adapter.clone());
    let recorder = Arc::new(Recorder {
        inner: adapter,
        last: Mutex::new(None),
    });
    install_film_renderer(Some(recorder.clone()));
    recorder
}

fn export(raw: &Path, look: &FilmLook, long_edge: Option<u32>) -> Vec<u8> {
    let mut settings = DevelopSettings::default();
    settings.adjustments.film = Some(look.clone());
    assert!(
        settings
            .film_status()
            .is_some_and(|status| status.renders())
    );
    let request = RenderRequest {
        long_edge,
        ..RenderRequest::for_settings(&settings).expect("settings")
    };
    render_with(raw, &request, &RenderControl::default())
        .expect("render")
        .rgb
}

/// ΔE00 between two sRGB-encoded images: max, mean and 99.9th percentile.
fn delta_e(a: &[f32], b: &[f32]) -> (f64, f64, f64) {
    assert_eq!(a.len(), b.len());
    let mut d: Vec<f64> = a
        .chunks_exact(3)
        .zip(b.chunks_exact(3))
        .map(|(x, y)| {
            delta_e2000_srgb(
                [x[0], x[1], x[2]].map(f64::from),
                [y[0], y[1], y[2]].map(f64::from),
            )
        })
        .collect();
    assert!(d.iter().all(|v| v.is_finite()), "non-finite ΔE00");
    let mean = d.iter().sum::<f64>() / d.len() as f64;
    d.sort_by(f64::total_cmp);
    let p999 = d[((d.len() - 1) as f64 * 0.999) as usize];
    (*d.last().unwrap(), mean, p999)
}

/// ISO R of the paper alone at `filters` (C, M, Y): visual density against
/// log10 exposure through the enlarger, from 0.04 over base to 0.9 of the
/// density range, times 100 (ISO 6846, as Ilford's sheets give it).
fn paper_iso_range(bw_pack: &Path, table: &Path, filters: [f32; 3]) -> f64 {
    use film_model::data::{filter::FilterCurve, filter::Scale, profile::Profile};
    use film_model::{EnlargerFilters, Look, Output, StockData, couplers::iso_visual};
    let read = |path: PathBuf| std::fs::read(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let profile = |name: &str| {
        Profile::load(&read(bw_pack.join(format!("profiles/{name}.json")))).expect(name)
    };
    let paper = profile("ilford_multigrade_fb_classic");
    let enlarger_filters = EnlargerFilters {
        kg3: Some(
            FilterCurve::from_csv(
                &read(bw_pack.join("filters/heat_absorbing/schott/KG3.csv")),
                Scale::Fraction,
            )
            .unwrap(),
        ),
        lens: None,
        dichroics: None,
    };
    let table = film_model::data::table::SpectralTable::load(
        &read(table.to_path_buf()),
        &read(table.with_extension("toml")),
    )
    .unwrap();
    let mut look = Look::new(
        profile("kodak_technical_pan_technidol"),
        Output::Print(Box::new(paper)),
        &StockData::default(),
    )
    .unwrap();
    look.enlarger.neutral_filters = filters.map(f64::from);
    let plan = look.plan(&table, &enlarger_filters).unwrap();
    let print = plan.print.as_ref().expect("a print plan");
    const WL: usize = 81;
    // A clear step wedge: each emulsion's exposure under this light.
    let offsets: Vec<f64> = (0..print.channels)
        .map(|c| {
            let raw: f64 = (0..WL)
                .map(|i| print.light[i] * print.sensitivity[c * WL + i])
                .sum();
            raw.max(1e-30).log10()
        })
        .collect();
    let scan = &plan.scan;
    let density = |log_e: f64| {
        let spectrum: Vec<f64> = (0..WL)
            .map(|i| {
                scan.base_density[i]
                    + (0..print.channels)
                        .map(|c| {
                            print.curves[c].eval(log_e + offsets[c])
                                * scan.channel_density[c * WL + i]
                        })
                        .sum::<f64>()
            })
            .collect();
        iso_visual(&spectrum)
    };
    let (lo, hi) = (-30.0, 30.0);
    let (base, max) = (density(lo), density(hi));
    let exposure_at = |target: f64| {
        let (mut a, mut b) = (lo, hi);
        for _ in 0..60 {
            let mid = (a + b) * 0.5;
            if density(mid) < target {
                a = mid;
            } else {
                b = mid;
            }
        }
        (a + b) * 0.5
    };
    (exposure_at(base + (max - base) * 0.9) - exposure_at(base + 0.04)) * 100.0
}

#[test]
fn mixed_prints_and_multigrade_render_with_independent_channels() {
    let Some(pack) = starter() else { return };
    let starter_resolver = folder_resolver(&pack);
    let bw_pack = std::env::var_os("FILM_MULTIGRADE_PACK").map(PathBuf::from);
    if bw_pack.is_none() {
        assert!(
            !required("FILM_MODEL_REQUIRE_DATA"),
            "FILM_MODEL_REQUIRE_DATA=1 but FILM_MULTIGRADE_PACK is not set"
        );
        eprintln!("note: FILM_MULTIGRADE_PACK is not set; skipping the Ilford grade renders");
    }
    let bw_resolver = bw_pack.as_deref().map(folder_resolver);
    let adapter = FilmAdapter::new(move |hash| {
        starter_resolver(hash).or_else(|| bw_resolver.as_ref().and_then(|resolve| resolve(hash)))
    });
    let device = film_gpu::headless_device();
    assert!(device.is_some() || !required("FILM_GPU_REQUIRE_ADAPTER"));
    let input = [
        0.09, 0.09, 0.09, 0.184, 0.184, 0.184, 0.35, 0.35, 0.35, 0.5, 0.2, 0.1, 0.1, 0.5, 0.2, 0.2,
        0.1, 0.5,
    ];
    let render = |look: &FilmLook, compare_gpu: bool| {
        let request = FilmRequest {
            key: film_key(look),
            seed: 0,
            input: &input,
            width: input.len() / 3,
            height: 1,
            origin: (0, 0),
            pitch_um: 20.0,
            full_pitch_um: 20.0,
            output: OutputSpace::Srgb,
        };
        let cpu = adapter.render_cpu(&request).unwrap();
        assert!(cpu.iter().all(|sample| sample.is_finite()));
        if compare_gpu && let Some((dev, queue)) = &device {
            let gpu = adapter.render_gpu(Some((dev, queue)), &request).unwrap();
            assert!(gpu.iter().all(|sample| sample.is_finite()));
            let (max, _, _) = delta_e(&cpu, &gpu);
            assert!(max < 0.05, "CPU/GPU ΔE00 {max}");
        }
        cpu
    };
    let assert_monochrome = |rgb: &[f32]| {
        for p in rgb.chunks_exact(3) {
            assert!(
                (p[0] - p[1]).abs() < 0.002 && (p[2] - p[1]).abs() < 0.002,
                "{p:?}"
            );
        }
    };
    let profile = |pack: &Path, stock: &str| {
        FilmData::new(sha(&pack.join(format!("profiles/{stock}.json"))), stock)
    };
    let mut bw_on_colour = look(&pack, "kodak_doublex");
    bw_on_colour.grain_amount = 0.0;
    let colour = render(&bw_on_colour, true);
    assert_ne!(&colour[..3], &colour[6..9]);
    for stock in STOCKS {
        let mut negative = look(&pack, stock);
        negative.paper = Some(profile(&pack, "kodak_2302"));
        negative.grain_amount = 0.0;
        assert_monochrome(&render(&negative, true));
    }

    if let Some(bw_pack) = bw_pack {
        let mut look = look(&pack, "kodak_portra_400");
        look.stock = profile(&bw_pack, "kodak_technical_pan_technidol");
        look.paper = Some(profile(&bw_pack, "ilford_multigrade_fb_classic"));
        look.presets = Some(FilmData::new(presets_pin(&bw_pack).unwrap(), "B&W presets"));
        look.neutral_filters = Some([0.0, 50.0, 50.0]);
        look.grain_amount = 0.0;
        let table = pack.join("luts/spectral_upsampling/arctic2026beta04_reflectance_xy_tc.npy");
        // Each grade's exposure offset keeps mid grey where grade 2 prints
        // it, without moving the Print exposure setting.
        for stock in ["kodak_technical_pan_technidol", "kodak_tmax_100_d76"] {
            let mut probe = look.clone();
            probe.stock = profile(&bw_pack, stock);
            probe.print_exposure_ev = 0.0;
            let mid = |grade| {
                let mut p = probe.clone();
                p.print_grade = Some(grade);
                let rgb = render(&p, true);
                -srgb_decode(f64::from(rgb[4])).log10()
            };
            let normal = mid(PrintGrade::Two);
            let mids: Vec<(PrintGrade, f64)> =
                PrintGrade::ALL.iter().map(|&g| (g, mid(g))).collect();
            let report = mids
                .iter()
                .map(|(g, d)| format!("{}: {d:.3}", g.id()))
                .collect::<Vec<_>>()
                .join(", ");
            println!("{stock} mid grey density by grade: {report}");
            assert!(
                mids.iter().all(|(_, d)| (d - normal).abs() <= 0.02),
                "{stock}: mid grey must stay within 0.02 D of grade 2 ({normal:.3}): {report}"
            );
        }
        let mut paper = Vec::new();
        let mut viewed = Vec::new();
        for grade in PrintGrade::ALL {
            look.print_grade = Some(grade);
            assert_monochrome(&render(&look, true));
            paper.push(paper_iso_range(&bw_pack, &table, grade.filters()));
            // The same range read from the print as displayed, through the
            // viewing light and output conversion, stepping print exposure
            // in stops.
            let density = |ev| {
                let mut probe = look.clone();
                probe.print_exposure_ev = ev;
                let green = render(&probe, false)[4];
                -srgb_decode(f64::from(green)).log10()
            };
            let (base, max) = (density(-10.0), density(10.0));
            let exposure_at = |target| {
                let (mut lo, mut hi) = (-10.0, 10.0);
                for _ in 0..14 {
                    let mid = (lo + hi) * 0.5;
                    if density(mid) < target {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                (lo + hi) * 0.5
            };
            let stops = exposure_at(base + (max - base) * 0.9) - exposure_at(base + 0.04);
            viewed.push(f64::from(stops) * std::f64::consts::LOG10_2 * 100.0);
        }
        let report = |ranges: &[f64]| {
            PrintGrade::ALL
                .iter()
                .zip(ranges)
                .map(|(grade, r)| format!("{}: R{r:.0}", grade.id()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (paper_report, viewed_report) = (report(&paper), report(&viewed));
        println!("Multigrade paper ISO ranges: {paper_report}");
        println!("Multigrade ranges as viewed: {viewed_report}");
        let falling = |ranges: &[f64]| ranges.windows(2).all(|pair| pair[0] > pair[1]);
        assert!(
            falling(&paper),
            "paper ranges must fall from grade 00 to 5: {paper_report}"
        );
        assert!(
            falling(&viewed),
            "viewed ranges must fall from grade 00 to 5: {viewed_report}"
        );
        // Ilford's sheet gives grade 2 about R91.
        let normal = paper[PrintGrade::ALL
            .iter()
            .position(|g| *g == PrintGrade::Two)
            .unwrap()];
        assert!(
            (80.0..=105.0).contains(&normal),
            "grade 2 paper must be about R80 to R105: {paper_report}"
        );
    }
}

/// The three #336 stocks on three fixture RAWs: the film the export
/// pipeline renders on the GPU against film-model's whole frame on the
/// CPU from the same input.
#[test]
fn the_stocks_render_on_the_gpu_as_film_model_renders_the_whole_frame() {
    require_raw_fixtures!(RAWS);
    let _serial = serial();
    let Some(pack) = starter() else { return };
    if !gpu() {
        return;
    }
    let recorder = installed(FilmAdapter::new(folder_resolver(&pack)));
    let mut worst = 0.0_f64;
    for raw_name in RAWS {
        for stock in STOCKS {
            let look = look(&pack, stock);
            let started = Instant::now();
            let rgb = export(&raw(raw_name), &look, Some(2000));
            let took = started.elapsed();
            let filmed = recorder.last();
            assert_eq!(filmed.path, FilmPath::Gpu);
            assert_eq!(filmed.origin, (0, 0));
            assert_eq!(rgb.len(), filmed.width * filmed.height * 3);
            let whole = recorder
                .inner
                .render_cpu(&filmed.request())
                .expect("film-model");
            let (max, mean, p999) = delta_e(&filmed.output, &whole);
            println!(
                "{raw_name}, {stock}: {}x{}, GPU vs film-model whole frame ΔE00 max {max:.3}, \
                 mean {mean:.4}, 99.9% {p999:.3}; export {took:.2?}",
                filmed.width, filmed.height
            );
            worst = worst.max(max);
        }
    }
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
    assert!(worst < LIMIT, "worst ΔE00 {worst}");
}

/// A full-size export whose film runs in many GPU tiles gives the film of
/// one that runs whole.
#[test]
fn tiles_render_the_whole_frame_in_the_pipeline() {
    require_raw_fixtures!([RAWS[0]]);
    let _serial = serial();
    let Some(pack) = starter() else { return };
    if !gpu() {
        return;
    }
    let look = look(&pack, "kodak_portra_400");
    let whole = installed(FilmAdapter::new(folder_resolver(&pack)));
    export(&raw(RAWS[0]), &look, None);
    let whole = whole.last();
    let tiled = installed(FilmAdapter::new(folder_resolver(&pack)).with_scratch_budget(256 << 20));
    export(&raw(RAWS[0]), &look, None);
    let tiled = tiled.last();
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
    assert_eq!(tiled.path, FilmPath::Gpu);
    assert_eq!(tiled.input, whole.input);
    let (max, mean, _) = delta_e(&tiled.output, &whole.output);
    println!(
        "{}: {}x{}, tiles (256 MB budget) vs whole ΔE00 max {max:.1e}, mean {mean:.1e}",
        RAWS[0], whole.width, whole.height
    );
    assert!(max < LIMIT, "ΔE00 {max}");
}

/// When film-gpu refuses (here: no tile fits a 1-byte budget) the film
/// renders on the CPU, in an export too.
#[test]
fn a_refused_gpu_falls_back_to_the_cpu() {
    require_raw_fixtures!([RAWS[0]]);
    let _serial = serial();
    let Some(pack) = starter() else { return };
    let look = look(&pack, "kodak_gold_200");
    let recorder = installed(FilmAdapter::new(folder_resolver(&pack)).with_scratch_budget(1));
    let request = FilmRequest {
        key: film_key(&look),
        seed: 1,
        input: &[0.18; 64 * 48 * 3],
        width: 64,
        height: 48,
        origin: (0, 0),
        pitch_um: 20.0,
        full_pitch_um: 20.0,
        output: OutputSpace::Srgb,
    };
    if gpu() {
        assert!(matches!(
            recorder.inner.render_gpu(None, &request),
            Err(FilmError::Refused(_))
        ));
    }
    let (_, path) = render_film(recorder.inner.as_ref(), None, &request).expect("film");
    assert_eq!(path, FilmPath::Cpu);
    let rgb = export(&raw(RAWS[0]), &look, Some(600));
    let filmed = recorder.last();
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
    assert_eq!(filmed.path, FilmPath::Cpu);
    assert_eq!(rgb.len(), filmed.width * filmed.height * 3);
}

/// An export keeps only the look's key; it still renders its film after
/// many newer looks (a slider dragged while the export waits).
#[test]
fn an_export_renders_its_look_after_many_newer_looks() {
    require_raw_fixtures!([RAWS[0]]);
    let _serial = serial();
    let Some(pack) = starter() else { return };
    let look = look(&pack, "kodak_portra_400");
    let key = film_key(&look);
    let mut newer = look.clone();
    for step in 0..300_u16 {
        newer.exposure_ev = f32::from(step) * 0.01 + 0.005;
        film_key(&newer);
    }
    let recorder = installed(FilmAdapter::new(folder_resolver(&pack)));
    let rgb = export(&raw(RAWS[0]), &look, Some(400));
    let filmed = recorder.last();
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
    assert_eq!(filmed.key, key);
    assert_eq!(rgb.len(), filmed.width * filmed.height * 3);
}

/// A look the film stage cannot plan (here its files cannot be read) fails
/// the export instead of rendering it without the film. Needs no film data.
#[test]
fn a_look_that_cannot_plan_fails_the_export() {
    require_raw_fixtures!([RAWS[0]]);
    let _serial = serial();
    install(Arc::new(FilmAdapter::new(|_: &str| {
        Some(PathBuf::from("/nonexistent/film-data"))
    })));
    let mut settings = DevelopSettings::default();
    settings.adjustments.film = Some(FilmLook::new(
        FilmData::new("a".repeat(64), "Stock"),
        None,
        FilmData::new("b".repeat(64), "Table"),
    ));
    assert!(
        settings
            .film_status()
            .is_some_and(|status| status.renders())
    );
    let request = RenderRequest {
        long_edge: Some(300),
        ..RenderRequest::for_settings(&settings).expect("settings")
    };
    let error = render_with(&raw(RAWS[0]), &request, &RenderControl::default()).err();
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
    assert!(
        matches!(error, Some(RenderError::Film(_))),
        "expected a film error, got {error:?}"
    );
}

/// A smooth scene-linear image with highlights.
fn scene(width: u32, height: u32) -> Vec<[f32; 3]> {
    (0..height)
        .flat_map(|y| {
            (0..width).map(move |x| {
                let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
                [
                    0.02 + 0.5 * u * u + if (x / 40 + y / 40) % 7 == 0 { 2.0 } else { 0.0 },
                    0.03 + 0.4 * v,
                    0.05 + 0.3 * (1.0 - u) * v,
                ]
            })
        })
        .collect()
}

/// The Develop view's frame with a film look, fitted from a 6000-pixel
/// photo: how long a change of a slider takes before the film (the plan is
/// kept), of a Film setting (a new plan) and after the film (the film's
/// output is kept). The sizes are the frame on screen in device pixels:
/// 1920 × 1080 and 2560 × 1600, and Fit on a 5K-class display at 2×
/// (3720 × 2480 and 4476 × 2984, a 3:2 photo in the viewport of a 2560 ×
/// 1440 or 3008 × 1692 window). It runs without the recorder, whose copies
/// would cost as much as the film's readback.
#[test]
fn preview_timing() {
    let _serial = serial();
    let Some(pack) = starter() else { return };
    let Some((device, queue)) = film_gpu::headless_device() else {
        gpu();
        return;
    };
    let adapter = Arc::new(FilmAdapter::new(folder_resolver(&pack)));
    install(adapter.clone());
    let compositor = TiledCompositor::new(device.clone(), queue).expect("compositor");
    for (width, height) in [(1920, 1080), (2560, 1600), (3720, 2480), (4476, 2984)] {
        time_preview(&pack, &adapter, &device, &compositor, width, height);
    }
    // A Film slider makes a new look, so a new plan.
    let fresh_adapter = FilmAdapter::new(folder_resolver(&pack));
    let mut fresh = look(&pack, "kodak_portra_400");
    let plans: Vec<Duration> = (0..5)
        .map(|step| {
            fresh.exposure_ev = 1.0 + 0.1 * f32::from(step as u8);
            let started = Instant::now();
            assert!(fresh_adapter.margin(film_key(&fresh), 10.0).is_ok());
            started.elapsed()
        })
        .collect();
    println!("planning a look: {plans:.1?}");
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
}

/// One composed frame: how long it took, how the film went and film-gpu's
/// own split.
struct Timed {
    total: Duration,
    film: viewport_renderer::film::FilmStats,
    gpu: Option<film_gpu::Stats>,
}

fn median(mut times: Vec<Timed>) -> Timed {
    times.sort_by_key(|timed| timed.total);
    times.swap_remove(times.len() / 2)
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// Times a `width` × `height` preview of a 6000-pixel-wide photo.
fn time_preview(
    pack: &Path,
    adapter: &FilmAdapter,
    device: &wgpu::Device,
    compositor: &TiledCompositor,
    width: u32,
    height: u32,
) {
    let level = scene(width, height);
    let plane = compositor
        .upload_plane(width, height, &pack_rgba16f(&level))
        .expect("plane");
    let stored_per_screen = 6000.0 / f64::from(width);
    let placement = DrawPlacement {
        level_scale: 1.0 / stored_per_screen,
        level_origin: (0.0, 0.0),
        texel_origin: (0, 0),
        core: [0.0, 0.0, f64::from(width), f64::from(height)],
    };
    let draws = [TileDraw {
        plane: &plane,
        placement,
        correction: None,
    }];
    let frame = [0.0, 0.0, f64::from(width), f64::from(height)];
    let view_with = |look: &FilmLook, exposure_scale: f32, draft: bool| ComposeView {
        width,
        height,
        screen_to_stored: [stored_per_screen, 0.0, 0.0, stored_per_screen, 0.0, 0.0].into(),
        exposure_scale,
        tone_curve: None,
        tone: ToneAdjustments::IDENTITY,
        clip: Some(frame),
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes {
            film: Some(FilmField {
                key: film_key(look),
                seed: 9,
                frame,
                stored_long_edge: 6000.0,
                draft,
                content: 0,
            }),
            ..Vignettes::OFF
        },
        profile: None,
        output: OutputSpace::Srgb,
    };
    let view_for = |look: &FilmLook, exposure_scale: f32| view_with(look, exposure_scale, false);
    // As the app composes: on screen, not read back, until the GPU is done.
    let compose = |view: &ComposeView| -> Timed {
        let started = Instant::now();
        let frame = compositor.compose(view, &draws).expect("compose");
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
        drop(frame);
        Timed {
            total: started.elapsed(),
            film: compositor.film_stats().expect("a film frame"),
            gpu: adapter.gpu_stats(device),
        }
    };
    let mut look = look(pack, "kodak_portra_400");
    let cold = compose(&view_for(&look, 1.0));
    assert_eq!(cold.film.path, FilmPath::Gpu);
    let exposure = median(
        (0..7)
            .map(|step| compose(&view_for(&look, 1.0 + 0.05 * step as f32)))
            .collect(),
    );
    let film_setting = median(
        (0..7)
            .map(|step| {
                look.exposure_ev = 0.1 * f32::from(step as u8 + 1);
                compose(&view_for(&look, 1.0))
            })
            .collect(),
    );
    assert!(!film_setting.film.reused);
    let after_film = median(
        (0..7)
            .map(|step| {
                compose(&ComposeView {
                    grading: Some(ColourGrading {
                        shadows: GradeRange {
                            hue: 210.0,
                            saturation: 5.0 * step as f32 + 5.0,
                            luminance: 0.0,
                        },
                        ..ColourGrading::NEUTRAL
                    }),
                    ..view_for(&look, 1.0)
                })
            })
            .collect(),
    );
    assert!(after_film.film.reused);
    // Dragging (#336): the film renders as a draft; on release the frame
    // settles at full quality.
    let dragged_exposure = median(
        (0..7)
            .map(|step| compose(&view_with(&look, 1.1 + 0.05 * step as f32, true)))
            .collect(),
    );
    let dragged_film = median(
        (0..7)
            .map(|step| {
                look.exposure_ev = 1.0 + 0.1 * f32::from(step as u8);
                compose(&view_with(&look, 1.0, true))
            })
            .collect(),
    );
    assert!(dragged_film.film.draft > 1 || width * height <= 1_200_000);
    let released = compose(&view_for(&look, 1.0));
    assert_eq!(released.film.draft, 1);
    let (w, h) = exposure.film.window;
    println!(
        "{width}x{height} Portra 400, film window {w}x{h}: first frame {:.1} ms",
        ms(cold.total)
    );
    for (name, timed) in [
        ("Exposure (before the film)", &exposure),
        ("Film slider", &film_setting),
        ("Colour Grading (after the film)", &after_film),
        ("Exposure dragged (draft)", &dragged_exposure),
        ("Film slider dragged (draft)", &dragged_film),
        ("Settled frame on release", &released),
    ] {
        let gpu = timed.gpu.unwrap_or_default();
        println!(
            "  {name}: {:.1} ms, film window {}x{} = before {:.1} + film {:.1} (film-gpu upload \
             {:.1}, gpu {:.1}, readback {:.1}, {} tiles) + after {:.1}",
            ms(timed.total),
            timed.film.window.0,
            timed.film.window.1,
            ms(timed.film.before),
            ms(timed.film.film),
            ms(gpu.upload),
            ms(gpu.gpu),
            ms(gpu.readback),
            gpu.tiles,
            ms(timed.film.after),
        );
    }
    assert!(
        exposure.total < Duration::from_millis(1000),
        "{:?}",
        exposure.total
    );
    assert!(after_film.total < exposure.total, "{:?}", after_film.total);
}

/// The film stage without its GPU-resident path: the viewport reads the
/// film's input back and uploads its output, as before.
struct Copied(Arc<FilmAdapter>);

impl FilmRenderer for Copied {
    fn margin(&self, key: u64, pitch_um: f64) -> Result<usize, FilmError> {
        self.0.margin(key, pitch_um)
    }

    fn render_cpu(&self, request: &FilmRequest<'_>) -> Result<Vec<f32>, FilmError> {
        self.0.render_cpu(request)
    }

    fn render_gpu(
        &self,
        gpu: Option<(&wgpu::Device, &wgpu::Queue)>,
        request: &FilmRequest<'_>,
    ) -> Result<Vec<f32>, FilmError> {
        self.0.render_gpu(gpu, request)
    }
}

/// The viewport's film on the GPU (no readback of the input, no upload of
/// the output) gives the frame the copied path gives, in one tile and in
/// several, with the photo's frame inside the viewport. Only the copied
/// path counts its input and output against the scratch budget, so with a
/// small budget the two may tile differently and differ by an 8-bit step.
#[test]
fn the_film_on_the_gpu_matches_the_copied_film() {
    let _serial = serial();
    let Some(pack) = starter() else { return };
    let Some((device, queue)) = film_gpu::headless_device() else {
        gpu();
        return;
    };
    let (width, height) = (1400, 900);
    let pixels = pack_rgba16f(&scene(width, height));
    let stored_per_screen = 4000.0 / f64::from(width);
    let look = look(&pack, "kodak_portra_400");
    let frame = [60.0, 30.5, 1310.0, 870.0];
    let view = ComposeView {
        width,
        height,
        screen_to_stored: [stored_per_screen, 0.0, 0.0, stored_per_screen, 0.0, 0.0].into(),
        exposure_scale: 1.0,
        tone_curve: None,
        tone: ToneAdjustments::IDENTITY,
        clip: Some(frame),
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes {
            film: Some(FilmField {
                key: film_key(&look),
                seed: 9,
                frame,
                stored_long_edge: 4000.0,
                draft: false,
                content: 0,
            }),
            ..Vignettes::OFF
        },
        profile: None,
        output: OutputSpace::Srgb,
    };
    let srgb = |rgba: Vec<u8>| -> Vec<f32> {
        rgba.chunks_exact(4)
            .flat_map(|p| p[..3].iter().map(|&v| f32::from(v) / 255.0))
            .collect()
    };
    for budget in [None, Some(24 << 20)] {
        let adapter = FilmAdapter::new(folder_resolver(&pack));
        let adapter = Arc::new(match budget {
            Some(bytes) => adapter.with_scratch_budget(bytes),
            None => adapter,
        });
        install(adapter.clone());
        let mut frames = Vec::new();
        for renderer in [
            adapter.clone() as Arc<dyn FilmRenderer>,
            Arc::new(Copied(adapter.clone())),
        ] {
            install_film_renderer(Some(renderer));
            // A compositor each, so neither reuses the other's film.
            let compositor =
                TiledCompositor::new(device.clone(), queue.clone()).expect("compositor");
            let plane = compositor
                .upload_plane(width, height, &pixels)
                .expect("plane");
            let draws = [TileDraw {
                plane: &plane,
                placement: DrawPlacement {
                    level_scale: 1.0 / stored_per_screen,
                    level_origin: (0.0, 0.0),
                    texel_origin: (0, 0),
                    core: [0.0, 0.0, f64::from(width), f64::from(height)],
                },
                correction: None,
            }];
            let texture = compositor.compose_readable(&view, &draws).expect("compose");
            let stats = compositor.film_stats().expect("a film frame");
            assert_eq!(stats.path, FilmPath::Gpu);
            assert!(!stats.reused);
            frames.push(srgb(compositor.read_rgba8(&texture).expect("read")));
        }
        let tiles = adapter.gpu_stats(&device).map_or(0, |stats| stats.tiles);
        assert!(budget.is_none() || tiles > 1, "{tiles} tiles");
        let (max, mean, _) = delta_e(&frames[0], &frames[1]);
        let step = frames[0]
            .iter()
            .zip(&frames[1])
            .map(|(a, b)| ((a - b).abs() * 255.0).round() as u32)
            .max()
            .unwrap_or(0);
        println!(
            "film on the GPU vs copied ({tiles} tiles): ΔE00 max {max:.1e}, mean {mean:.1e}, \
             largest 8-bit step {step}"
        );
        assert!(
            step <= 1 && mean < 1e-3,
            "ΔE00 {max}, mean {mean}, step {step}"
        );
    }
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
}

/// Panning and zooming a film look in the Develop view: a 6000 × 4000
/// photo in a 4476 × 2984 viewport (a 3008 × 1692 window at 2×). Gesture
/// frames are drafts, as the app shows them while the view moves; each
/// gesture ends with the settled frame. 1:1 is one photo pixel per device
/// pixel, 100 % one per point (two device pixels).
#[test]
fn pan_zoom_timing() {
    let _serial = serial();
    let Some(pack) = starter() else { return };
    let Some((device, queue)) = film_gpu::headless_device() else {
        gpu();
        return;
    };
    let adapter = Arc::new(FilmAdapter::new(folder_resolver(&pack)));
    install(adapter.clone());
    install_film_renderer(Some(adapter.clone()));
    let compositor = Arc::new(TiledCompositor::new(device.clone(), queue).expect("compositor"));
    let scope = 1;
    let (width, height) = (4476u32, 2984u32);
    let (photo_w, photo_h) = (6000.0f64, 4000.0f64);
    // Two levels, as the app's pyramid: the photo, and one about Fit's size.
    let full = compositor
        .upload_plane(6000, 4000, &pack_rgba16f(&scene(6000, 4000)))
        .expect("plane");
    let half = compositor
        .upload_plane(3000, 2000, &pack_rgba16f(&scene(3000, 2000)))
        .expect("plane");
    // The app's pinned Fit plane: coarser than the level a settled Fit
    // draws on a display this big.
    let quarter = compositor
        .upload_plane(1500, 1000, &pack_rgba16f(&scene(1500, 1000)))
        .expect("plane");
    let look = look(&pack, "kodak_portra_400");
    let changed = self::look(&pack, "kodak_gold_200");
    let fit = (photo_w / f64::from(width)).max(photo_h / f64::from(height));
    // The view with `stored_per_screen` stored pixels per device pixel and
    // the photo's point `centre` in the middle of the viewport.
    let view_at = |stored_per_screen: f64,
                   centre: (f64, f64),
                   draft: bool,
                   curves: Option<ToneCurves>,
                   stock: &FilmLook| {
        let s = stored_per_screen;
        let (tx, ty) = (
            centre.0 - s * f64::from(width) / 2.0,
            centre.1 - s * f64::from(height) / 2.0,
        );
        let frame = [-tx / s, -ty / s, (photo_w - tx) / s, (photo_h - ty) / s];
        let (plane, level_scale) = if s >= 2.0 { (&half, 0.5) } else { (&full, 1.0) };
        let level = (6000.0 * level_scale, 4000.0 * level_scale);
        let draws = [TileDraw {
            plane,
            placement: DrawPlacement {
                level_scale,
                level_origin: (0.0, 0.0),
                texel_origin: (0, 0),
                core: [0.0, 0.0, level.0, level.1],
            },
            correction: None,
        }];
        let view = ComposeView {
            width,
            height,
            screen_to_stored: [s, 0.0, 0.0, s, tx, ty].into(),
            exposure_scale: 1.0,
            tone_curve: None,
            tone: ToneAdjustments::IDENTITY,
            clip: Some(frame),
            lut: None,
            curves,
            grading: None,
            vignettes: Vignettes {
                film: Some(FilmField {
                    key: film_key(stock),
                    seed: 9,
                    frame,
                    stored_long_edge: 6000.0,
                    draft,
                    content: 0,
                }),
                ..Vignettes::OFF
            },
            profile: None,
            output: OutputSpace::Srgb,
        };
        (view, draws)
    };
    let compose_with = |s, centre, draft, curves, stock: &FilmLook, wait| {
        let (view, draws) = view_at(s, centre, draft, curves, stock);
        let started = Instant::now();
        // As Develop composes: its own scope, and the scale of the level
        // the frame draws, which tells a sharp Fit from a warmed one.
        let policy = FilmCachePolicy {
            scope,
            source_scale: draws[0].placement.level_scale,
            ..FilmCachePolicy::default()
        };
        let texture = compositor
            .compose_with_film(&view, &draws, false, policy)
            .expect("compose");
        if wait {
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("poll");
        }
        drop(texture);
        let stats = compositor.film_stats().expect("a film frame");
        assert_eq!(stats.uncovered, 0);
        (
            started.elapsed(),
            stats.reused,
            compositor.film_cache_bytes(),
        )
    };
    let compose =
        |s: f64, centre: (f64, f64), draft: bool| compose_with(s, centre, draft, None, &look, true);
    let middle = (photo_w / 2.0, photo_h / 2.0);
    let report =
        |name: &str, frames: Vec<(Duration, bool, u64)>, settled: (Duration, bool, u64)| {
            let mut times: Vec<f64> = frames.iter().map(|(t, _, _)| ms(*t)).collect();
            let reused = frames.iter().filter(|(_, r, _)| *r).count();
            times.sort_by(f64::total_cmp);
            println!(
                "  {name}: {} frames, median {:.1} ms, worst {:.1} ms ({} film renders); \
             settled frame {:.1} ms{}; retained {:.1} MiB",
                times.len(),
                times[times.len() / 2],
                times[times.len() - 1],
                times.len() - reused + usize::from(!settled.1),
                ms(settled.0),
                if settled.1 { " (reused)" } else { "" },
                settled.2 as f64 / (1024.0 * 1024.0),
            );
        };
    println!("{width}x{height} viewport, 6000x4000 photo, Portra 400:");
    // Fit → 1:1 → Fit → 1:1, eased over 12 frames, as a click or Z.
    let ease = |from: f64, to: f64| -> Vec<f64> {
        (1..=12)
            .map(|i| {
                let t = f64::from(i) / 12.0;
                from * (to / from).powf(t)
            })
            .collect()
    };
    compose(fit, middle, false);
    for (name, from, to) in [
        ("zoom Fit → 1:1", fit, 1.0),
        ("zoom 1:1 → Fit", 1.0, fit),
        ("zoom Fit → 1:1 again", fit, 1.0),
    ] {
        let frames = ease(from, to)
            .into_iter()
            .map(|s| compose(s, middle, true))
            .collect();
        report(name, frames, compose(to, middle, false));
    }
    for (name, s) in [("1:1", 1.0), ("100%", 0.5)] {
        compose(s, middle, false);
        // A drag: 40 device pixels a frame, then a short nudge of 8.
        for (gesture, step, steps) in [("drag", 40.0, 20), ("nudge", 8.0, 8)] {
            let start = middle;
            let frames = (1..=steps)
                .map(|i| compose(s, (start.0 + s * step * f64::from(i), start.1), true))
                .collect();
            let end = (start.0 + s * step * f64::from(steps), start.1);
            report(
                &format!("pan at {name}, {gesture}"),
                frames,
                compose(s, end, false),
            );
            let back = (0..steps)
                .rev()
                .map(|i| compose(s, (start.0 + s * step * f64::from(i), start.1), true))
                .collect();
            report(
                &format!("pan back at {name}, {gesture}"),
                back,
                compose(s, middle, false),
            );
        }
    }
    compose(fit, middle, false);
    // Scroll or pinch: 10 steps of 10 % from Fit.
    let frames = (1..=10)
        .map(|i| compose(fit / 1.1f64.powi(i), middle, true))
        .collect();
    report(
        "scroll zoom in from Fit",
        frames,
        compose(fit / 1.1f64.powi(10), middle, false),
    );
    let frames = (0..10)
        .rev()
        .map(|i| compose(fit / 1.1f64.powi(i), middle, true))
        .collect();
    report(
        "scroll zoom out to Fit",
        frames,
        compose(fit, middle, false),
    );
    // A Tone Curve drag at 1:1: only the pass after the film changes, so
    // the session keeps the film's content number and nothing drafts.
    compose(1.0, middle, false);
    let curve = |middle_out: u8| ToneCurves {
        point: PointCurve::new(&[[0, 0], [128, middle_out], [255, 255]]).expect("curve"),
        ..ToneCurves::IDENTITY
    };
    let frames = (0..10)
        .map(|i| compose_with(1.0, middle, false, Some(curve(140 + 6 * i)), &look, true))
        .collect();
    report(
        "curves drag at 1:1",
        frames,
        compose_with(1.0, middle, false, Some(curve(200)), &look, true),
    );
    // The Loupe's Space: Fit ↔ 100 %, at once, twice each way.
    let toggles: Vec<_> = [0.5, fit, 0.5, fit]
        .into_iter()
        .map(|s| compose(s, middle, false))
        .collect();
    println!(
        "  Space Fit ↔ 100% ×4: settled frames {} ms ({} film renders); retained {:.1} MiB",
        toggles
            .iter()
            .map(|(t, _, _)| format!("{:.1}", ms(*t)))
            .collect::<Vec<_>>()
            .join(" / "),
        toggles.iter().filter(|(_, r, _)| !r).count(),
        toggles.last().map_or(0, |t| t.2) as f64 / (1024.0 * 1024.0),
    );
    compositor.clear_film_cache(scope);
    compose(fit, middle, false);
    compose(1.0, middle, false);
    let offset = |x| (middle.0 + x, middle.1);
    let first: Vec<_> = (1..=8)
        .map(|i| compose(1.0, offset(48.0 * f64::from(i)), true))
        .collect();
    // Submit the settle without draining the queue. The next gesture
    // arrives 30 ms into the settle and may still be behind GPU work.
    let queued = compose_with(1.0, offset(384.0), false, None, &look, false);
    report("pan before interruption", first, queued);
    std::thread::sleep(Duration::from_millis(30).saturating_sub(queued.0));
    let frames: Vec<_> = (9..=16)
        .map(|i| compose(1.0, offset(48.0 * f64::from(i)), true))
        .collect();
    let dispatch_delay = queued.0.saturating_sub(Duration::from_millis(30));
    println!(
        "  resumed pan first five GPU-ready frames: {} ms each; dispatch delay {:.1} ms",
        frames
            .iter()
            .take(5)
            .map(|(t, _, _)| format!("{:.1}", ms(*t)))
            .collect::<Vec<_>>()
            .join(" / "),
        ms(dispatch_delay)
    );
    report(
        "pan resumes during settle",
        frames,
        compose(1.0, offset(768.0), false),
    );

    let changed_frame = |s, centre, draft| compose_with(s, centre, draft, None, &changed, true);
    compositor.clear_film_cache(scope);
    let changed_at = changed_frame(1.0, middle, false);
    println!("  stock change at 1:1: {:.1} ms", ms(changed_at.0));
    let (fit_view, _) = view_at(fit, middle, false, None, &changed);
    let fit_draw = TileDraw {
        plane: &quarter,
        placement: DrawPlacement {
            level_scale: 0.25,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 1500.0, 1000.0],
        },
        correction: None,
    };
    let warm_started = Instant::now();
    compositor
        .warm_film_base(&fit_view, fit_draw, scope)
        .expect("warm the new stock at Fit");
    assert_eq!(compositor.film_base_scale(scope), Some(0.25));
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    println!(
        "  warm Fit: {:.1} ms (1 film render), retained {:.1} MiB",
        ms(warm_started.elapsed()),
        compositor.film_cache_bytes() as f64 / (1024.0 * 1024.0)
    );
    let far_pan = || -> Vec<_> {
        (1..=8)
            .map(|i| changed_frame(1.0, offset(94.0 * f64::from(i)), true))
            .collect()
    };
    let frames = far_pan();
    assert!(frames.iter().all(|(_, reused, _)| *reused));
    report(
        "pan after stock change, warmed",
        frames,
        changed_frame(1.0, offset(752.0), false),
    );
    let frames: Vec<_> = ease(1.0, fit)
        .into_iter()
        .map(|s| changed_frame(s, middle, true))
        .collect();
    let fit_settled = changed_frame(fit, middle, false);
    assert!(frames.iter().all(|(_, reused, _)| *reused));
    // The settled Fit draws the full plane, so it renders rather than
    // showing the soft warmed base, and becomes the base from then on.
    assert!(!fit_settled.1);
    assert_eq!(compositor.film_stats().expect("film at Fit").draft, 1);
    assert_eq!(compositor.film_base_scale(scope), Some(1.0));
    report("zoom out after stock change", frames, fit_settled);
    let again = changed_frame(fit, middle, false);
    assert!(again.1, "the sharp Fit is kept");
    // On the same GPU path, isolate what the new Fit base changes.
    compositor.clear_film_cache(scope);
    changed_frame(1.0, middle, false);
    let frames = far_pan();
    assert!(frames.iter().any(|(_, reused, _)| !reused));
    report(
        "pan after stock change, no warm-up",
        frames,
        changed_frame(1.0, offset(752.0), false),
    );

    // The interactive path initially returns no new frame, so the UI can
    // continue to display the Draft while the sharp window is in progress.
    compositor.clear_film_cache(scope);
    compose(fit, middle, false);
    compose(1.0, middle, false);
    for i in 1..=8 {
        compose(1.0, offset(48.0 * f64::from(i)), true);
    }
    compositor.enable_interactive_film();
    let interactive = |s, centre, retain| {
        let (view, draws) = view_at(s, centre, false, None, &look);
        compositor.compose_with_film(
            &view,
            &draws,
            false,
            FilmCachePolicy {
                scope,
                retain,
                source_scale: draws[0].placement.level_scale,
                ..FilmCachePolicy::default()
            },
        )
    };
    let started = Instant::now();
    assert!(matches!(
        interactive(1.0, offset(384.0), false),
        Err(viewport_renderer::RenderError::FilmPending)
    ));
    std::thread::sleep(Duration::from_millis(30).saturating_sub(started.elapsed()));
    let resumed = compose(1.0, offset(432.0), true);
    assert!(resumed.1, "the new pan uses the kept Film output");
    println!(
        "  interactive re-pan first GPU-ready frame: {:.1} ms",
        ms(resumed.0)
    );
    for (name, scale, centre) in [("1:1", 1.0, offset(768.0)), ("Fit", fit, middle)] {
        if name == "Fit" {
            compositor.clear_film_cache(scope);
        }
        let started = Instant::now();
        loop {
            match interactive(scale, centre, true) {
                Ok(_) => break,
                Err(viewport_renderer::RenderError::FilmPending)
                    if started.elapsed() < Duration::from_secs(5) =>
                {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("interactive {name} did not settle: {error}"),
            }
        }
        compositor.wait_idle().expect("finish settled frame");
        assert!(!compositor.film_job_pending());
        assert!(!compositor.film_stats().expect("film").reused);
        println!(
            "  interactive {name} settled GPU-ready: {:.1} ms",
            ms(started.elapsed())
        );
        interactive(scale, centre, true).expect("reuse the settled frame");
        assert!(compositor.film_stats().expect("film").reused);

        let (view, draws) = view_at(scale, centre, false, None, &look);
        let readable = || {
            compositor
                .compose_with_film(
                    &view,
                    &draws,
                    true,
                    FilmCachePolicy {
                        scope,
                        source_scale: draws[0].placement.level_scale,
                        ..FilmCachePolicy::default()
                    },
                )
                .expect("compose readable film")
        };
        let read = |frame: &wgpu::Texture| compositor.read_rgba8(frame).expect("read film frame");
        let settled = read(&readable());
        compositor.clear_film_cache(scope);
        let started = Instant::now();
        let synchronous = readable();
        compositor
            .wait_idle()
            .expect("finish synchronous reference");
        println!(
            "  synchronous {name} settled GPU-ready: {:.1} ms",
            ms(started.elapsed())
        );
        assert!(
            settled == read(&synchronous),
            "settled {name} pixels differ from the synchronous render"
        );
    }
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
}

/// Camera diffusion (Film ▸ Diffusion) in the Develop view: Gold 200 at
/// Diffusion 0, 25 and 100 on a 5184 × 3456 photo (a 5D Mark III-class
/// CR2) and an 8256 × 6192 one (a GFX 50R), in a 4476 × 2984 viewport (a
/// 3008 × 1692 window at 2×). It times what a Diffusion change costs: a
/// drag of the slider (draft frames, each a new look), the sharp frame on
/// release, and a pan at 1:1. With `FILM_DIFFUSION_TIMING=1` only; it takes
/// a minute.
#[test]
fn diffusion_timing() {
    if !required("FILM_DIFFUSION_TIMING") {
        return;
    }
    let _serial = serial();
    let Some(pack) = starter() else { return };
    let Some((device, queue)) = film_gpu::headless_device() else {
        gpu();
        return;
    };
    let adapter = Arc::new(FilmAdapter::new(folder_resolver(&pack)));
    install(adapter.clone());
    install_film_renderer(Some(adapter.clone()));
    let compositor = TiledCompositor::new(device.clone(), queue).expect("compositor");
    let (width, height) = (4476u32, 2984u32);
    let scope = 1;
    for (photo, photo_w, photo_h) in [("CR2", 5184u32, 3456u32), ("GFX", 8256, 6192)] {
        let levels: Vec<_> = [1u32, 2, 4]
            .into_iter()
            .map(|f| {
                let (w, h) = (photo_w / f, photo_h / f);
                let plane = compositor
                    .upload_plane(w, h, &pack_rgba16f(&scene(w, h)))
                    .expect("plane");
                (plane, 1.0 / f64::from(f))
            })
            .collect();
        let (pw, ph) = (f64::from(photo_w), f64::from(photo_h));
        let fit = (pw / f64::from(width)).max(ph / f64::from(height));
        let middle = (pw / 2.0, ph / 2.0);
        let compose = |s: f64, centre: (f64, f64), draft: bool, stock: &FilmLook| {
            let (tx, ty) = (
                centre.0 - s * f64::from(width) / 2.0,
                centre.1 - s * f64::from(height) / 2.0,
            );
            let frame = [-tx / s, -ty / s, (pw - tx) / s, (ph - ty) / s];
            // The finest level no finer than the screen, as the app draws.
            let (plane, level_scale) = levels
                .iter()
                .rev()
                .find(|(_, scale)| s * scale >= 1.0 - 1e-9)
                .unwrap_or(&levels[0]);
            let level = (pw * level_scale, ph * level_scale);
            let draws = [TileDraw {
                plane,
                placement: DrawPlacement {
                    level_scale: *level_scale,
                    level_origin: (0.0, 0.0),
                    texel_origin: (0, 0),
                    core: [0.0, 0.0, level.0, level.1],
                },
                correction: None,
            }];
            let view = ComposeView {
                width,
                height,
                screen_to_stored: [s, 0.0, 0.0, s, tx, ty].into(),
                exposure_scale: 1.0,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: Some(frame),
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes {
                    film: Some(FilmField {
                        key: film_key(stock),
                        seed: 9,
                        frame,
                        stored_long_edge: pw,
                        draft,
                        content: 0,
                    }),
                    ..Vignettes::OFF
                },
                profile: None,
                output: OutputSpace::Srgb,
            };
            let policy = FilmCachePolicy {
                scope,
                source_scale: *level_scale,
                ..FilmCachePolicy::default()
            };
            let started = Instant::now();
            let texture = compositor
                .compose_with_film(&view, &draws, false, policy)
                .expect("compose");
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("poll");
            drop(texture);
            let stats = compositor.film_stats().expect("a film frame");
            assert_eq!(stats.uncovered, 0);
            let tiles = adapter.gpu_stats(&device).map_or(0, |gpu| gpu.tiles);
            (started.elapsed(), stats, tiles)
        };
        let summary = |frames: &[(Duration, viewport_renderer::film::FilmStats, usize)]| {
            let mut times: Vec<f64> = frames.iter().map(|(t, _, _)| ms(*t)).collect();
            times.sort_by(f64::total_cmp);
            let last = frames[frames.len() - 1].1;
            format!(
                "median {:.1} ms, worst {:.1} ms ({} renders, window {}x{}, draft {})",
                times[times.len() / 2],
                times[times.len() - 1],
                frames.iter().filter(|(_, stats, _)| !stats.reused).count(),
                last.window.0,
                last.window.1,
                last.draft,
            )
        };
        println!("{photo} {photo_w}x{photo_h} in a {width}x{height} viewport, Gold 200:");
        for diffusion in [0.0f32, 25.0, 100.0] {
            let mut stock = look(&pack, "kodak_gold_200");
            stock.diffusion = diffusion;
            // A drag of the slider: eight drafts, each a new look, then the
            // sharp frame on release. At 0 a Film slider that is not
            // Diffusion moves, for comparison.
            let drag = |s: f64| {
                compositor.clear_film_cache(scope);
                compose(s, middle, false, &stock);
                let mut moved = stock.clone();
                let frames: Vec<_> = (1..=8)
                    .map(|i| {
                        if diffusion == 0.0 {
                            moved.exposure_ev = 0.05 * i as f32;
                        } else {
                            moved.diffusion = diffusion - i as f32;
                        }
                        compose(s, middle, true, &moved)
                    })
                    .collect();
                let settled = compose(s, middle, false, &moved);
                (frames, settled)
            };
            for (name, s) in [("Fit", fit), ("1:1", 1.0)] {
                let (frames, settled) = drag(s);
                println!(
                    "  Diffusion {diffusion}, {name}: drag {}; sharp frame {:.1} ms (window {}x{}, \
                     {} tiles)",
                    summary(&frames),
                    ms(settled.0),
                    settled.1.window.0,
                    settled.1.window.1,
                    settled.2,
                );
            }
            // A pan at 1:1: 40 device pixels a frame, then the sharp frame.
            compositor.clear_film_cache(scope);
            compose(1.0, middle, false, &stock);
            let frames: Vec<_> = (1..=20)
                .map(|i| {
                    compose(
                        1.0,
                        (middle.0 + 40.0 * f64::from(i), middle.1),
                        true,
                        &stock,
                    )
                })
                .collect();
            let settled = compose(1.0, (middle.0 + 800.0, middle.1), false, &stock);
            println!(
                "  Diffusion {diffusion}, pan at 1:1: {}; sharp frame {:.1} ms (window {}x{}, {} \
                 tiles)",
                summary(&frames),
                ms(settled.0),
                settled.1.window.0,
                settled.1.window.1,
                settled.2,
            );
        }
        compositor.clear_film_cache(scope);
    }
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
}

/// Compare the same GPU film frame, after the normal display pass, with a
/// reference captured on a build that kept film output in f32.
#[test]
fn film_output_precision() {
    let (Ok(action), Some(path)) = (
        std::env::var("FILM_PRECISION_ACTION"),
        std::env::var_os("FILM_PRECISION_FRAME"),
    ) else {
        return;
    };
    let _serial = serial();
    let pack = starter().expect("film pack for the precision comparison");
    let (device, queue) = film_gpu::headless_device().expect("GPU for the precision comparison");
    let adapter = Arc::new(FilmAdapter::new(folder_resolver(&pack)));
    install(adapter.clone());
    install_film_renderer(Some(adapter));
    let compositor = TiledCompositor::new(device, queue).expect("compositor");
    let (width, height) = (1024, 680);
    let scene = scene(width, height);
    let plane = compositor
        .upload_plane(width, height, &pack_rgba16f(&scene))
        .expect("plane");
    let frame = [0.0, 0.0, f64::from(width), f64::from(height)];
    let draws = [TileDraw {
        plane: &plane,
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: frame,
        },
        correction: None,
    }];
    let look = look(&pack, "kodak_portra_400");
    let plain = ComposeView {
        width,
        height,
        screen_to_stored: image_domain::SourceMap::IDENTITY,
        exposure_scale: 0.25,
        tone_curve: None,
        tone: ToneAdjustments::IDENTITY,
        clip: Some(frame),
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes {
            film: Some(FilmField {
                key: film_key(&look),
                seed: 9,
                frame,
                stored_long_edge: f64::from(width),
                draft: false,
                content: 0,
            }),
            ..Vignettes::OFF
        },
        profile: None,
        output: OutputSpace::Srgb,
    };
    let table = Box::leak(Box::new(
        Lut3d::from_fn(17, |[r, g, b]| [r.powf(0.9), 0.03 + 0.96 * g, 0.9 * b])
            .expect("display LUT"),
    ));
    let graded = ComposeView {
        lut: Some(LookLut {
            table,
            input: LutInput::Display,
            strength: 0.75,
        }),
        curves: Some(ToneCurves {
            point: PointCurve::new(&[[0, 0], [20, 110], [64, 155], [255, 255]])
                .expect("steep shadow curve"),
            ..ToneCurves::IDENTITY
        }),
        grading: Some(ColourGrading {
            shadows: GradeRange {
                hue: 210.0,
                saturation: 35.0,
                luminance: 15.0,
            },
            ..ColourGrading::NEUTRAL
        }),
        ..plain
    };
    let mut pixels = Vec::new();
    for view in [plain, graded] {
        let frame = compositor.compose_readable(&view, &draws).expect("compose");
        pixels.extend(compositor.read_rgba8(&frame).expect("readback"));
    }
    if action == "capture" {
        std::fs::write(path, pixels).expect("write f32 reference");
    } else {
        assert_eq!(action, "compare");
        let reference = std::fs::read(path).expect("read f32 reference");
        assert_eq!(reference.len(), pixels.len());
        let one_frame = (width * height * 4) as usize;
        for (index, name) in ["plain", "LUT, steep shadow curve and grading"]
            .iter()
            .enumerate()
        {
            let range = index * one_frame..(index + 1) * one_frame;
            let max_code_change = pixels[range.clone()]
                .iter()
                .zip(&reference[range.clone()])
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .expect("display pixels");
            let mut delta: Vec<_> = pixels[range.clone()]
                .chunks_exact(4)
                .zip(reference[range].chunks_exact(4))
                .map(|(a, b)| {
                    let rgb =
                        |rgba: &[u8]| [rgba[0], rgba[1], rgba[2]].map(|v| f64::from(v) / 255.0);
                    delta_e2000_srgb(rgb(a), rgb(b))
                })
                .collect();
            delta.sort_by(f64::total_cmp);
            let mean = delta.iter().sum::<f64>() / delta.len() as f64;
            let max = delta[delta.len() - 1];
            println!(
                "{name}: mean dE00 {mean:.4}, p99 {:.4}, max {max:.4}, {:.2}% of pixels differ; \
                 max {max_code_change} display code values per channel",
                delta[delta.len() * 99 / 100],
                100.0 * (delta.len() - delta.partition_point(|&v| v == 0.0)) as f64
                    / delta.len() as f64,
            );
            assert!(
                mean < 0.1 && delta[delta.len() * 99 / 100] < 1.0 && max_code_change <= 2,
                "{name}: mean {mean}, max {max}, max code change {max_code_change}"
            );
        }
    }
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
}

/// The look `stock` scanned through Arctic 2026, with the pack's presets.
fn scanned(pack: &Path, stock: &str) -> FilmLook {
    FilmLook {
        paper: None,
        ..look(pack, stock)
    }
}

/// The brightness match on the GFX 50R fixture at `exposure_ev`: the
/// frame, and `look` matched on it.
fn matched(pack: &Path, look: &FilmLook, exposure_ev: f32) -> (MatchFrame, FilmLook) {
    let mut settings = DevelopSettings::default();
    settings.adjustments.light.exposure_ev = exposure_ev;
    matched_at(pack, look, &settings)
}

/// The brightness match on the GFX 50R fixture at `settings`.
fn matched_at(pack: &Path, look: &FilmLook, settings: &DevelopSettings) -> (MatchFrame, FilmLook) {
    installed(FilmAdapter::new(folder_resolver(pack)));
    let settings = settings.clone();
    let edits = settings.to_edit_parameters().expect("settings");
    let control = RenderControl::default();
    let source = develop_source(&raw(RAWS[2]), edits, &control).expect("source");
    let frame = MatchFrame::develop(&source, &settings, look, &control).expect("match frame");
    let matched = frame
        .matched(look)
        .expect("matched")
        .unwrap_or_else(|| look.clone());
    (frame, matched)
}

fn stops(a: f64, b: f64) -> f64 {
    (a / b).log2().abs()
}

/// A day shot: a slide scan needs about one and a half stops more than the
/// film's own 0 EV (the photo sits under mid grey, and the film replaces the
/// base curve's lift), and then reads as bright as the photo. Without the
/// slide scanner's brightening (`slide_view_gain`, on for new looks) it
/// needed about two stops; the gain of 1.5 on the scanned light takes about
/// 0.4 stop off the match (Provia 100F about 1.3 to 1.4 EV). A print matches
/// with its Print exposure and keeps the Camera exposure.
#[test]
fn the_film_matches_the_brightness_of_a_day_shot() {
    require_raw_fixtures!([RAWS[2]]);
    let _serial = serial();
    let Some(pack) = starter() else { return };
    let provia = scanned(&pack, "fujifilm_provia_100f");
    let (frame, scan) = matched(&pack, &provia, 0.0);
    assert!((1.1..2.0).contains(&scan.exposure_ev), "{scan:?}");
    let shown = frame.brightness(&scan, scan.exposure_ev).unwrap();
    assert!(
        stops(shown, frame.target()) < 0.05,
        "{shown} vs {}",
        frame.target()
    );
    assert!(frame.brightness(&provia, 0.0).unwrap() < frame.target() / 4.0);

    let portra = FilmLook {
        exposure_ev: 0.7,
        ..look(&pack, "kodak_portra_400")
    };
    let (frame, printed) = matched(&pack, &portra, 0.0);
    assert_eq!(printed.exposure_ev, 0.7);
    assert!(
        (-1.0..-0.2).contains(&printed.print_exposure_ev),
        "{printed:?}"
    );
    let shown = frame
        .brightness(&printed, printed.print_exposure_ev)
        .unwrap();
    assert!(stops(shown, frame.target()) < 0.05);
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
}

/// A night shot (the day shot four stops down) stays as dark as it was
/// shot: the match brings the film to the photo's brightness, not to mid
/// grey.
#[test]
fn a_night_shot_stays_dark() {
    require_raw_fixtures!([RAWS[2]]);
    let _serial = serial();
    let Some(pack) = starter() else { return };
    let (frame, look) = matched(&pack, &scanned(&pack, "fujifilm_provia_100f"), -4.0);
    assert!(frame.target() < 0.02, "{}", frame.target());
    let shown = frame.brightness(&look, look.exposure_ev).unwrap();
    assert!(
        shown < 0.02 && stops(shown, frame.target()) < 0.1,
        "{shown}"
    );
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
}

/// A low-key frame whose centre is crushed to black has no midtones to
/// match: before, the match took the end of the exposure range for it.
/// Now it measures higher up the frame if any of it is lit, and otherwise
/// keeps the exposure.
#[test]
fn a_black_centre_keeps_the_exposure_in_range() {
    require_raw_fixtures!([RAWS[2]]);
    let _serial = serial();
    let Some(pack) = starter() else { return };
    let provia = FilmLook {
        exposure_ev: 0.5,
        ..scanned(&pack, "fujifilm_provia_100f")
    };
    let portra = FilmLook {
        print_exposure_ev: 0.25,
        ..look(&pack, "kodak_portra_400")
    };
    let crushed = |exposure_ev: f32, shadows: f32, contrast: f32| {
        let mut settings = DevelopSettings::default();
        let light = &mut settings.adjustments.light;
        light.exposure_ev = exposure_ev;
        light.blacks = -100.0;
        light.shadows = shadows;
        light.contrast = contrast;
        settings
    };
    for (settings, share) in [
        (crushed(-4.0, 0.0, 0.0), 0.75),
        (crushed(-2.0, -100.0, 100.0), 0.9),
    ] {
        for look in [&provia, &portra] {
            let (frame, matched) = matched_at(&pack, look, &settings);
            assert_eq!(frame.share(), Some(share));
            let ev = if look.paper.is_some() {
                matched.print_exposure_ev
            } else {
                matched.exposure_ev
            };
            let (_, min, max) = FilmLook::RANGES[usize::from(look.paper.is_some())];
            assert!(min < ev && ev < max, "{ev} within {min}..{max}");
            // Matched, or kept where the film cannot be as dark (a print
            // on paper with a lighter black than the photo).
            let shown = frame.brightness(&matched, ev).unwrap();
            assert!(
                stops(shown, frame.target()) < 0.15 || (&matched == look && shown > frame.target()),
                "{shown} vs {}",
                frame.target()
            );
        }
    }
    let black = crushed(-5.0, 0.0, 0.0);
    for look in [&provia, &portra] {
        let (frame, matched) = matched_at(&pack, look, &black);
        assert_eq!(frame.share(), None);
        assert_eq!(frame.matched(look).unwrap(), None, "nothing to match");
        assert_eq!(&matched, look, "the exposure is kept");
    }
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
}

/// Matching only measures: a look renders exactly as before after a match
/// on it, with the exposure it holds.
#[test]
fn a_match_leaves_renders_of_a_look_unchanged() {
    require_raw_fixtures!([RAWS[2]]);
    let _serial = serial();
    let Some(pack) = starter() else { return };
    let look = FilmLook {
        exposure_ev: 0.5,
        ..scanned(&pack, "fujifilm_provia_100f")
    };
    installed(FilmAdapter::new(folder_resolver(&pack)));
    let before = export(&raw(RAWS[2]), &look, Some(300));
    let (_, matched_look) = matched(&pack, &look, 0.0);
    assert_ne!(matched_look.exposure_ev, look.exposure_ev);
    let after = export(&raw(RAWS[2]), &look, Some(300));
    install_film_renderer(None);
    develop_settings::film::install_stage(None);
    assert!(before == after);
}
