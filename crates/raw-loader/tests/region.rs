//! Fixture-backed tests for the regional develop and binned-level contract of
//! [`raw_loader::MosaicSource`].
//!
//! For each reviewed fixture, the whole-frame [`RawDeveloper::develop_as_shot`]
//! output is the reference (the X-Pro2 is also checked under process 2, the
//! nearest-shell X-Trans demosaic). Under the latest process the reviewed
//! RAFs include their embedded vignetting and lateral chromatic aberration
//! (#167) corrections, and a copy of the X-Pro2 RAF recording DR 200 % its
//! baseline exposure (#174); an Apple ProRAW LinearRaw DNG (#279) is
//! checked the same way:
//!
//! - every pixel of the frame, developed region by region, must be
//!   bit-identical to the reference (0 differing values);
//! - overlapping neighbouring regions must agree bit for bit (seams);
//! - binned levels must be deterministic, region-composable and inside the
//!   #33 draft gates against the reference box-reduced on the same grid.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::path::{Path, PathBuf};

use image_domain::{ProcessVersion, WorkingLinearRgb};
use raw_loader::{
    BinGrid, BinnedLevel, CfaLayout, DevelopError, MosaicSource, PixelRect, RawDecoder,
    RawDeveloper, XTRANS_DEMOSAIC_MARGIN, XTRANS_RESIDUAL_DEMOSAIC_MARGIN, XTransDemosaic,
};

fn fixture(file_name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw")
        .join(file_name)
}

#[test]
fn pentax_k10d_region_and_binning_contract() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    check_fixture(
        "pentax-k10d-iso100.pef",
        ProcessVersion::LATEST,
        CfaLayout::Bayer,
        (3872, 2592),
    );
}

#[test]
fn fujifilm_x_pro2_region_and_binning_contract() {
    require_raw_fixtures!(["fujifilm-x-pro2-iso500-compressed.raf"]);
    check_fixture(
        "fujifilm-x-pro2-iso500-compressed.raf",
        ProcessVersion::LATEST,
        CfaLayout::XTrans,
        (6000, 4000),
    );
}

#[test]
fn fujifilm_x_pro2_process_2_region_and_binning_contract() {
    require_raw_fixtures!(["fujifilm-x-pro2-iso500-compressed.raf"]);
    check_fixture(
        "fujifilm-x-pro2-iso500-compressed.raf",
        ProcessVersion::V2,
        CfaLayout::XTrans,
        (6000, 4000),
    );
}

#[test]
fn fujifilm_x_pro2_dr200_region_and_binning_contract() {
    require_raw_fixtures!(["fujifilm-x-pro2-iso500-compressed.raf"]);
    let file_name = "fujifilm-x-pro2-iso500-compressed.raf";
    let mut bytes = std::fs::read(fixture(file_name)).expect("read fixture");
    raw_loader::set_development_dynamic_range(&mut bytes, 200).expect("maker notes");
    let path =
        std::env::temp_dir().join(format!("region-dr200-{}-{file_name}", std::process::id()));
    std::fs::write(&path, &bytes).expect("write DR 200 % copy");
    let camera = RawDecoder.decode(&path).expect("DR 200 % copy decodes");
    std::fs::remove_file(&path).expect("remove DR 200 % copy");
    let source = check_camera(
        file_name,
        camera,
        ProcessVersion::LATEST,
        CfaLayout::XTrans,
        (6000, 4000),
    );
    assert_eq!(
        source.baseline_exposure().map(|baseline| baseline.stops()),
        Some(1)
    );
}

#[test]
fn fujifilm_gfx_50r_region_and_binning_contract() {
    require_raw_fixtures!(["fujifilm-gfx-50r-iso100-compressed.raf"]);
    check_fixture(
        "fujifilm-gfx-50r-iso100-compressed.raf",
        ProcessVersion::LATEST,
        CfaLayout::Bayer,
        (8256, 6192),
    );
}

#[test]
fn nikon_z_50_12_bit_region_and_binning_contract() {
    require_raw_fixtures!(["nikon-z-50-iso250-12bit-lossless.nef"]);
    check_fixture(
        "nikon-z-50-iso250-12bit-lossless.nef",
        ProcessVersion::LATEST,
        CfaLayout::Bayer,
        (5568, 3712),
    );
}

#[test]
fn nikon_z_50_14_bit_region_and_binning_contract() {
    require_raw_fixtures!(["nikon-z-50-iso250-14bit-lossless.nef"]);
    check_fixture(
        "nikon-z-50-iso250-14bit-lossless.nef",
        ProcessVersion::LATEST,
        CfaLayout::Bayer,
        (5568, 3712),
    );
}

/// An Apple ProRAW DNG (#279): demosaiced LinearRaw, read with no margin,
/// with its own `BaselineExposure` applied.
#[test]
fn apple_proraw_region_and_binning_contract() {
    require_raw_fixtures!(["apple-iphone-16-pro-max-proraw.dng"]);
    let file_name = "apple-iphone-16-pro-max-proraw.dng";
    let camera = RawDecoder
        .decode(fixture(file_name))
        .expect("ProRAW decodes");
    let source = check_camera(
        file_name,
        camera,
        ProcessVersion::LATEST,
        CfaLayout::Linear,
        (4032, 3024),
    );
    assert_eq!(
        source.baseline_exposure().map(|baseline| baseline.ev()),
        Some(-1.258_367_7)
    );
}

fn check_fixture(
    file_name: &str,
    process: ProcessVersion,
    layout: CfaLayout,
    dimensions: (u32, u32),
) {
    let camera = RawDecoder
        .decode(fixture(file_name))
        .expect("reviewed RAW decodes");
    let source = check_camera(file_name, camera, process, layout, dimensions);
    assert_eq!(source.baseline_exposure(), None, "{file_name} is DR 100 %");
}

fn check_camera(
    file_name: &str,
    camera: raw_loader::CameraRaw,
    process: ProcessVersion,
    layout: CfaLayout,
    dimensions: (u32, u32),
) -> MosaicSource {
    let reference = RawDeveloper
        .develop_for_process(&camera, process)
        .expect("reviewed RAW develops");
    let source =
        MosaicSource::for_process(camera, process).expect("reviewed RAW is a supported mosaic");
    assert_eq!(source.layout(), layout, "{file_name} layout");
    let margin = match (layout, source.xtrans_demosaic()) {
        (CfaLayout::Bayer, _) => layout.demosaic_margin(),
        (CfaLayout::XTrans, XTransDemosaic::NearestShell) => XTRANS_DEMOSAIC_MARGIN,
        (CfaLayout::XTrans, XTransDemosaic::ResidualInterpolation) => {
            XTRANS_RESIDUAL_DEMOSAIC_MARGIN
        }
        (CfaLayout::Linear, _) => 0,
    };
    assert_eq!(
        source.xtrans_demosaic(),
        XTransDemosaic::for_process(process),
        "{file_name} {process}"
    );
    assert_eq!(source.demosaic_margin(), margin, "{file_name} margin");
    // The reviewed RAFs embed a vignetting profile; the PEF and NEFs have
    // none.
    assert_eq!(
        source.corrects_vignetting(),
        process >= ProcessVersion::V5 && file_name.ends_with(".raf"),
        "{file_name} {process} vignetting"
    );
    // The RAFs and NEFs record their distortion, applied in framing from
    // process 7.
    assert_eq!(
        source.lens_distortion().is_some(),
        process >= ProcessVersion::V7
            && (file_name.ends_with(".raf") || file_name.ends_with(".nef")), // format-list: ok
        "{file_name} {process} distortion"
    );
    // The RAFs embed a lateral chromatic aberration profile, corrected on
    // the mosaic from process 12 (#167), which every region and bin then
    // reads.
    assert_eq!(
        source.corrects_chromatic_aberration(),
        process >= ProcessVersion::V12 && file_name.ends_with(".raf"),
        "{file_name} {process} chromatic aberration"
    );
    assert_eq!(
        source.developed_dimensions(),
        reference.dimensions(),
        "{file_name} developed dimensions"
    );
    assert_eq!(
        (
            source.developed_dimensions().width(),
            source.developed_dimensions().height()
        ),
        dimensions
    );

    check_regions_cover_frame(file_name, &source, &reference);
    check_seams(file_name, &source);
    check_edge_regions(file_name, &source, &reference);
    for &factor in layout.bin_factors() {
        check_binning(file_name, &source, &reference, factor);
    }
    source
}

/// Develops the whole frame in regions whose size is not a multiple of any
/// CFA period, so regions start at every CFA phase and touch every frame
/// edge, and compares every value with the reference.
fn check_regions_cover_frame(file_name: &str, source: &MosaicSource, reference: &WorkingLinearRgb) {
    let (width, height) = frame_size(reference);
    let (step_x, step_y) = (1031, 769);
    let mut compared = 0_usize;
    let mut differing = 0_usize;
    for y in (0..height).step_by(step_y as usize) {
        for x in (0..width).step_by(step_x as usize) {
            let rect = PixelRect::new(x, y, step_x.min(width - x), step_y.min(height - y));
            let region = source.develop_region(rect).expect("region develops");
            let (count, differ) = compare_with_crop(&region, reference, rect);
            compared += count;
            differing += differ;
        }
    }
    assert_eq!(
        compared,
        reference.pixel_count() * 3,
        "{file_name} coverage"
    );
    assert_eq!(
        differing, 0,
        "{file_name}: {differing} of {compared} regional values differ from the whole-frame develop"
    );
}

/// Neighbouring regions that overlap by a 16-pixel halo, as zoom tiles do,
/// agree exactly on the overlap, in the interior and at the bottom-right
/// frame corner.
fn check_seams(file_name: &str, source: &MosaicSource) {
    let dimensions = source.developed_dimensions();
    let (width, height) = (dimensions.width(), dimensions.height());
    let (core, halo) = (257_u32, 16_u32);
    let span = 3 * core;
    for (origin_x, origin_y) in [(1001, 677), (width - span, height - span)] {
        let tile = |column: u32, row: u32| {
            let x0 = (origin_x + column * core).saturating_sub(halo);
            let y0 = (origin_y + row * core).saturating_sub(halo);
            let x1 = (origin_x + (column + 1) * core + halo).min(width);
            let y1 = (origin_y + (row + 1) * core + halo).min(height);
            let rect = PixelRect::new(x0, y0, x1 - x0, y1 - y0);
            (rect, source.develop_region(rect).expect("tile develops"))
        };
        let tiles: Vec<Vec<_>> = (0..3)
            .map(|row| (0..3).map(|column| tile(column, row)).collect())
            .collect();
        let mut compared = 0;
        for row in 0..3 {
            for column in 0..3 {
                let (rect, image) = &tiles[row][column];
                let neighbours = [
                    (column + 1 < 3).then(|| &tiles[row][column + 1]),
                    (row + 1 < 3).then(|| &tiles[row + 1][column]),
                ];
                for (other_rect, other) in neighbours.into_iter().flatten() {
                    let overlap = intersect(*rect, *other_rect).expect("tiles overlap");
                    for y in overlap.y..overlap.y + overlap.height {
                        for x in overlap.x..overlap.x + overlap.width {
                            let a = pixel(image, *rect, x, y);
                            let b = pixel(other, *other_rect, x, y);
                            assert_eq!(
                                a.map(f32::to_bits),
                                b.map(f32::to_bits),
                                "{file_name} seam at ({x}, {y})"
                            );
                            compared += 1;
                        }
                    }
                }
            }
        }
        assert!(compared > 12 * 2 * halo as usize * core as usize);
    }
}

/// Tiny regions at the corners and odd offsets, and invalid requests.
fn check_edge_regions(file_name: &str, source: &MosaicSource, reference: &WorkingLinearRgb) {
    let (width, height) = frame_size(reference);
    for rect in [
        PixelRect::new(0, 0, 1, 1),
        PixelRect::new(width - 1, 0, 1, 1),
        PixelRect::new(0, height - 1, 1, 1),
        PixelRect::new(width - 1, height - 1, 1, 1),
        PixelRect::new(3, 5, 7, 13),
        PixelRect::new(width - 9, 1, 9, 64),
        PixelRect::new(1, height - 2, 333, 2),
    ] {
        let region = source.develop_region(rect).expect("edge region develops");
        let (_, differing) = compare_with_crop(&region, reference, rect);
        assert_eq!(differing, 0, "{file_name} edge region {rect:?}");
    }
    for rect in [
        PixelRect::new(0, 0, 0, 1),
        PixelRect::new(width, 0, 1, 1),
        PixelRect::new(0, height - 1, 1, 2),
        PixelRect::new(u32::MAX, 0, 2, 2),
    ] {
        assert!(
            matches!(
                source.develop_region(rect),
                Err(DevelopError::InvalidRegion { .. })
            ),
            "{file_name} rejects {rect:?}"
        );
    }
}

/// Determinism, region composition and the #33 draft gates for one factor.
fn check_binning(
    file_name: &str,
    source: &MosaicSource,
    reference: &WorkingLinearRgb,
    factor: u32,
) {
    let level = source.bin(factor).expect("level bins");
    let grid = level.grid();
    let dims = grid.dimensions();
    let (origin_x, origin_y) = grid.origin();
    assert!(origin_x < factor && origin_y < factor);
    let (width, height) = frame_size(reference);
    assert_eq!(dims.width(), (width - origin_x) / factor);
    assert_eq!(dims.height(), (height - origin_y) / factor);
    assert_eq!(level.clip_mask().len(), level.image().pixel_count());

    let repeat = source.bin(factor).expect("level bins again");
    assert_eq!(
        repeat.checksum(),
        level.checksum(),
        "{file_name} k={factor}"
    );

    // Four uneven regions reproduce the whole level.
    let (split_x, split_y) = (dims.width() / 3 + 1, dims.height() * 2 / 3 + 1);
    for blocks in [
        PixelRect::new(0, 0, split_x, split_y),
        PixelRect::new(split_x, 0, dims.width() - split_x, split_y),
        PixelRect::new(0, split_y, split_x, dims.height() - split_y),
        PixelRect::new(
            split_x,
            split_y,
            dims.width() - split_x,
            dims.height() - split_y,
        ),
    ] {
        let part = source.bin_region(grid, blocks).expect("region bins");
        assert_eq!(part.blocks(), blocks);
        for y in 0..blocks.height {
            for x in 0..blocks.width {
                let whole_index = ((blocks.y + y) * dims.width() + blocks.x + x) as usize;
                let part_index = (y * blocks.width + x) as usize;
                assert_eq!(
                    part.image().pixels()[part_index].map(f32::to_bits),
                    level.image().pixels()[whole_index].map(f32::to_bits),
                    "{file_name} k={factor} block ({}, {})",
                    blocks.x + x,
                    blocks.y + y
                );
                assert_eq!(part.clip_mask()[part_index], level.clip_mask()[whole_index]);
            }
        }
    }
    assert!(matches!(
        source.bin_region(grid, PixelRect::new(0, 0, dims.width() + 1, 1)),
        Err(DevelopError::InvalidRegion { .. })
    ));

    // The gates are calibrated at the recorded exposure. A baseline
    // exposure scales the binned and developed values alike, as the
    // Exposure slider would, so they are measured with its gain undone.
    let scale = source
        .baseline_exposure()
        .map_or(1.0, |baseline| (-baseline.ev()).exp2());
    let errors = draft_errors(&level, reference, scale);
    let gate = DraftGate::for_fixture(file_name, source.layout());
    eprintln!(
        "{file_name} k={factor}: grid {}x{} at {:?}; pooled p99 {:.4}, display p99 {:.1}, \
         chroma p99 {:.4}; clipped pixels {}",
        dims.width(),
        dims.height(),
        grid.origin(),
        errors.pooled_p99,
        errors.display_p99,
        errors.chroma_p99,
        level.clip_mask().iter().filter(|mask| mask.any()).count()
    );
    assert!(
        errors.pooled_p99 <= gate.pooled_p99
            && errors.display_p99 <= gate.display_p99
            && errors.chroma_p99 <= gate.chroma_p99,
        "{file_name} k={factor} misses the draft gate {gate:?}: {errors:?}"
    );
}

#[test]
fn unsupported_bin_factors_are_rejected() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let camera = RawDecoder
        .decode(fixture("pentax-k10d-iso100.pef"))
        .expect("reviewed RAW decodes");
    let source = MosaicSource::new(camera).expect("supported mosaic");
    for factor in [0, 1, 3, 5, 6, 8] {
        assert!(
            matches!(
                source.bin_grid(factor),
                Err(DevelopError::UnsupportedBinFactor { .. })
            ),
            "k={factor}"
        );
    }
    assert_eq!(source.mosaic_bytes(), 3936 * 2624 * 2);
}

/// The #33 draft gates: p99 of pooled per-channel scene-linear error, of
/// 8-bit sRGB display-code error and of chroma error (`max_c |Δc − ΔY|`).
#[derive(Debug)]
struct DraftGate {
    pooled_p99: f32,
    display_p99: f32,
    chroma_p99: f32,
}

impl DraftGate {
    /// The layout's gate, except for the Z 50 NEFs (#274). Their scene is
    /// brighter and busier than the other fixtures' and shot at ISO 250:
    /// the error sits in fine detail and, for the 12-bit file, noise in
    /// flat areas, with no channel bias (mean error under 2.2e-4). At k = 2
    /// they measure pooled 0.041 and 0.027, display 12.2 and 9.6, chroma
    /// 0.063 and 0.042 (12- and 14-bit), so their gate is about 10 % above
    /// the 12-bit file's; at k = 4 both meet the Bayer gate.
    fn for_fixture(file_name: &str, layout: CfaLayout) -> Self {
        if file_name.starts_with("nikon-z-50-") {
            return Self {
                pooled_p99: 0.045,
                display_p99: 13.5,
                chroma_p99: 0.07,
            };
        }
        Self::for_layout(layout)
    }

    fn for_layout(layout: CfaLayout) -> Self {
        match layout {
            CfaLayout::Bayer => Self {
                pooled_p99: 0.025,
                display_p99: 10.0,
                chroma_p99: 0.04,
            },
            CfaLayout::XTrans => Self {
                pooled_p99: 0.015,
                display_p99: 6.0,
                chroma_p99: 0.02,
            },
            // A LinearRaw block is the mean of its own pixels' samples: it
            // differs from the reduced reference only where calibration is
            // not linear (highlight handling).
            CfaLayout::Linear => Self {
                pooled_p99: 0.001,
                display_p99: 0.5,
                chroma_p99: 0.001,
            },
        }
    }
}

/// Errors of a binned level against the reference reduced by a uniform box
/// over the same blocks (accumulated in f64), both multiplied by `scale`.
fn draft_errors(level: &BinnedLevel, reference: &WorkingLinearRgb, scale: f32) -> DraftGate {
    let grid: BinGrid = level.grid();
    let k = grid.factor();
    let (width, _) = frame_size(reference);
    let dims = grid.dimensions();
    let mut pooled = Vec::new();
    let mut display = Vec::new();
    let mut chroma = Vec::new();
    for by in 0..dims.height() {
        for bx in 0..dims.width() {
            let block = grid.block_rect(bx, by);
            let mut sum = [0.0_f64; 3];
            for y in block.y..block.y + k {
                for x in block.x..block.x + k {
                    let value = reference.pixels()[(y * width + x) as usize];
                    for channel in 0..3 {
                        sum[channel] += f64::from(value[channel]);
                    }
                }
            }
            let expected = sum.map(|value| (value / f64::from(k * k)) as f32 * scale);
            let binned =
                level.image().pixels()[(by * dims.width() + bx) as usize].map(|c| c * scale);
            let delta: [f32; 3] = std::array::from_fn(|c| binned[c] - expected[c]);
            let luma_delta = luminance(delta);
            for c in 0..3 {
                pooled.push(delta[c].abs());
                display.push((display_code(binned[c]) - display_code(expected[c])).abs());
            }
            chroma.push(
                delta
                    .iter()
                    .map(|value| (value - luma_delta).abs())
                    .fold(0.0, f32::max),
            );
        }
    }
    DraftGate {
        pooled_p99: p99(&mut pooled),
        display_p99: p99(&mut display),
        chroma_p99: p99(&mut chroma),
    }
}

fn luminance(pixel: [f32; 3]) -> f32 {
    0.2126 * pixel[0] + 0.7152 * pixel[1] + 0.0722 * pixel[2]
}

/// An sRGB 8-bit code value (unrounded) of a scene-linear value clamped to
/// `[0, 1]`.
fn display_code(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    let encoded = if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    255.0 * encoded
}

fn p99(values: &mut [f32]) -> f32 {
    let index = (values.len() * 99 / 100).min(values.len() - 1);
    *values.select_nth_unstable_by(index, f32::total_cmp).1
}

fn frame_size(image: &WorkingLinearRgb) -> (u32, u32) {
    (image.dimensions().width(), image.dimensions().height())
}

/// `(values compared, values whose bits differ)` between `region` and
/// `rect` of `reference`.
fn compare_with_crop(
    region: &WorkingLinearRgb,
    reference: &WorkingLinearRgb,
    rect: PixelRect,
) -> (usize, usize) {
    assert_eq!(
        (region.dimensions().width(), region.dimensions().height()),
        (rect.width, rect.height)
    );
    let mut differing = 0;
    for y in rect.y..rect.y + rect.height {
        for x in rect.x..rect.x + rect.width {
            let expected = pixel(reference, PixelRect::new(0, 0, 0, 0), x, y);
            let actual = pixel(region, rect, x, y);
            differing += (0..3)
                .filter(|&c| expected[c].to_bits() != actual[c].to_bits())
                .count();
        }
    }
    (region.pixel_count() * 3, differing)
}

/// The pixel at frame coordinate `(x, y)` of an image whose top-left is at
/// `rect`'s origin.
fn pixel(image: &WorkingLinearRgb, rect: PixelRect, x: u32, y: u32) -> [f32; 3] {
    let width = image.dimensions().width();
    image.pixels()[((y - rect.y) * width + (x - rect.x)) as usize]
}

fn intersect(a: PixelRect, b: PixelRect) -> Option<PixelRect> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.width).min(b.x + b.width);
    let y1 = (a.y + a.height).min(b.y + b.height);
    (x0 < x1 && y0 < y1).then(|| PixelRect::new(x0, y0, x1 - x0, y1 - y0))
}
