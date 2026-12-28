//! Fixture-backed tests for custom white balance (#59):
//!
//! - the as-shot multipliers reproduce as-shot development bit for bit
//!   (whole frame, regions and binned levels);
//! - under a custom white balance, regions and binned regions stay
//!   bit-identical to the whole-frame development with the same multipliers;
//! - the eyedropper's multipliers neutralise the sampled patch;
//! - Auto and the as-shot temperature land in a plausible range;
//! - a baseline exposure (#174) changes neither the eyedropper's sample nor
//!   Auto, and the neutralised patch stays neutral through its roll-off.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::path::{Path, PathBuf};

use image_domain::{ProcessVersion, TemperatureTint, WhiteBalance, WorkingLinearRgb};
use raw_loader::{
    AUTO_TEMPERATURE_K, AUTO_TINT_LIMIT, DevelopOptions, MosaicSource, PixelRect, RawDecoder,
    RawDeveloper,
};

const FIXTURES: [&str; 4] = [
    "pentax-k10d-iso100.pef",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "fujifilm-gfx-50r-iso100-compressed.raf",
    "nikon-z-50-iso250-14bit-lossless.nef",
];

fn source(file_name: &str) -> MosaicSource {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw")
        .join(file_name);
    let camera = RawDecoder.decode(path).expect("reviewed RAW decodes");
    MosaicSource::for_process(camera, ProcessVersion::LATEST).expect("supported mosaic")
}

fn regions(source: &MosaicSource) -> Vec<PixelRect> {
    let dims = source.developed_dimensions();
    let (width, height) = (dims.width(), dims.height());
    vec![
        PixelRect::new(0, 0, 97, 61),
        PixelRect::new(width / 2 - 33, height / 2 - 17, 131, 77),
        PixelRect::new(width - 89, height - 53, 89, 53),
        PixelRect::new(width / 3 + 1, 0, 64, 64),
    ]
}

fn crop(image: &WorkingLinearRgb, rect: PixelRect) -> Vec<[u32; 3]> {
    let width = image.dimensions().width();
    let mut out = Vec::with_capacity(rect.width as usize * rect.height as usize);
    for y in rect.y..rect.y + rect.height {
        for x in rect.x..rect.x + rect.width {
            out.push(image.pixels()[(y * width + x) as usize].map(f32::to_bits));
        }
    }
    out
}

fn bits(image: &WorkingLinearRgb) -> Vec<[u32; 3]> {
    image.pixels().iter().map(|p| p.map(f32::to_bits)).collect()
}

#[test]
fn as_shot_multipliers_reproduce_as_shot_development() {
    require_raw_fixtures!(FIXTURES);
    for file_name in FIXTURES {
        let source = source(file_name);
        let model = source.camera_white_balance();
        let as_shot = model.as_shot_multipliers();
        assert_eq!(model.multipliers(WhiteBalance::AsShot), None);
        for rect in regions(&source) {
            assert_eq!(
                bits(&source.develop_region_with(rect, as_shot).expect("region")),
                bits(&source.develop_region(rect).expect("region")),
                "{file_name} {rect:?}"
            );
        }
        let factor = source.layout().bin_factors()[0];
        assert_eq!(
            source.bin_with(factor, as_shot).expect("bins").checksum(),
            source.bin(factor).expect("bins").checksum(),
            "{file_name} k={factor}"
        );
    }
    // Whole frame, on the smallest fixture.
    let source = source(FIXTURES[0]);
    let options = DevelopOptions::for_process(ProcessVersion::LATEST);
    let as_shot = source.camera_white_balance().as_shot_multipliers();
    assert_eq!(
        bits(
            &RawDeveloper
                .develop_with_white_balance(source.camera(), options, as_shot)
                .expect("develops")
        ),
        bits(
            &RawDeveloper
                .develop_as_shot_with_options(source.camera(), options)
                .expect("develops")
        )
    );
}

#[test]
fn custom_white_balance_regions_match_the_whole_frame() {
    require_raw_fixtures!(&FIXTURES[..2]);
    // The Bayer and X-Trans fixtures; the GFX takes the same Bayer path.
    for file_name in &FIXTURES[..2] {
        let source = source(file_name);
        let model = source.camera_white_balance();
        let multipliers = model
            .multipliers(WhiteBalance::Custom(TemperatureTint::new(3200.0, 12.0)))
            .expect("custom multipliers");
        assert_ne!(multipliers, model.as_shot_multipliers());
        let reference = RawDeveloper
            .develop_with_white_balance(source.camera(), source.options(), multipliers)
            .expect("develops");
        for rect in regions(&source) {
            assert_eq!(
                bits(
                    &source
                        .develop_region_with(rect, multipliers)
                        .expect("region")
                ),
                crop(&reference, rect),
                "{file_name} {rect:?}"
            );
        }
        for &factor in source.layout().bin_factors() {
            let level = source.bin_with(factor, multipliers).expect("bins");
            assert_ne!(
                level.checksum(),
                source.bin(factor).expect("bins").checksum(),
                "{file_name} k={factor} uses the custom white balance"
            );
            let grid = level.grid();
            let dims = grid.dimensions();
            let blocks = PixelRect::new(dims.width() / 3, dims.height() / 4, 37, 29);
            let part = source
                .bin_region_with(grid, blocks, multipliers)
                .expect("region bins");
            for y in 0..blocks.height {
                for x in 0..blocks.width {
                    let whole = ((blocks.y + y) * dims.width() + blocks.x + x) as usize;
                    let index = (y * blocks.width + x) as usize;
                    assert_eq!(
                        part.image().pixels()[index].map(f32::to_bits),
                        level.image().pixels()[whole].map(f32::to_bits),
                        "{file_name} k={factor}"
                    );
                    assert_eq!(part.clip_mask()[index], level.clip_mask()[whole]);
                }
            }
        }
    }
}

#[test]
fn eyedropper_multipliers_neutralise_the_patch() {
    require_raw_fixtures!(FIXTURES);
    for file_name in FIXTURES {
        let source = source(file_name);
        let model = source.camera_white_balance();
        let dims = source.developed_dimensions();
        // A few patches over the frame; any colour must become neutral. The
        // mean skips pixels near clipping while the developed mean below
        // includes them, so the check uses unclipped patches.
        let mut checked = 0;
        for (fx, fy) in [(0.5, 0.5), (0.25, 0.7), (0.8, 0.3), (0.6, 0.6)] {
            let x = (f64::from(dims.width()) * fx) as u32;
            let y = (f64::from(dims.height()) * fy) as u32;
            let patch = PixelRect::new(x, y, 32, 32);
            let Some(sample) = source.sample_patch(patch).expect("samples") else {
                continue;
            };
            assert_eq!(sample.samples, patch.width * patch.height);
            let camera_rgb = sample.mean;
            let multipliers = model.neutralising(camera_rgb).expect("neutralises");
            let developed = source
                .develop_region_with(patch, multipliers)
                .expect("region develops");
            let count = developed.pixel_count() as f64;
            let mean: [f64; 3] = std::array::from_fn(|c| {
                developed
                    .pixels()
                    .iter()
                    .map(|p| f64::from(p[c]))
                    .sum::<f64>()
                    / count
            });
            let grey = mean.iter().sum::<f64>() / 3.0;
            eprintln!("{file_name} patch {patch:?}: camera {camera_rgb:?} -> working {mean:?}");
            if grey < 1e-3 || sample.clipped > 0 {
                continue;
            }
            for c in 0..3 {
                assert!(
                    ((mean[c] - grey) / grey).abs() < 1e-4,
                    "{file_name} {patch:?}: {mean:?} is not neutral"
                );
            }
            checked += 1;
        }
        assert!(checked >= 2, "{file_name}: too few unclipped patches");
    }
}

/// The eyedropper tests the recorded levels against the sensor's clip, so
/// a copy of the X-Pro2 RAF recording DR 200 % samples the same patches
/// under process 7 and process 8, and its multipliers neutralise them in
/// the lifted, rolled-off development too.
#[test]
fn the_eyedropper_and_auto_ignore_the_baseline_exposure() {
    let file_name = FIXTURES[1];
    require_raw_fixtures!([file_name]);
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw")
        .join(file_name);
    let mut bytes = std::fs::read(path).expect("read fixture");
    raw_loader::set_development_dynamic_range(&mut bytes, 200).expect("maker notes");
    let copy = std::env::temp_dir().join(format!("wb-dr200-{}-{file_name}", std::process::id()));
    std::fs::write(&copy, &bytes).expect("write DR 200 % copy");
    let camera = RawDecoder.decode(&copy).expect("DR 200 % copy decodes");
    std::fs::remove_file(&copy).expect("remove DR 200 % copy");
    let seven = MosaicSource::for_process(camera.clone(), ProcessVersion::V7).expect("mosaic");
    let eight = MosaicSource::for_process(camera, ProcessVersion::V8).expect("mosaic");
    assert!(seven.baseline_exposure().is_none() && eight.baseline_exposure().is_some());
    assert_eq!(
        seven.auto_white_balance_rgb().expect("auto"),
        eight.auto_white_balance_rgb().expect("auto")
    );
    let model = eight.camera_white_balance();
    let mut checked = 0;
    for patch in regions(&eight) {
        let sample = eight.sample_patch(patch).expect("samples");
        assert_eq!(
            sample,
            seven.sample_patch(patch).expect("samples"),
            "{patch:?}"
        );
        let Some(sample) = sample.filter(|sample| sample.clipped == 0) else {
            continue;
        };
        let multipliers = model.neutralising(sample.mean).expect("neutralises");
        let developed = eight
            .develop_region_with(patch, multipliers)
            .expect("region develops");
        let count = developed.pixel_count() as f64;
        let mean: [f64; 3] = std::array::from_fn(|c| {
            developed
                .pixels()
                .iter()
                .map(|p| f64::from(p[c]))
                .sum::<f64>()
                / count
        });
        let grey = mean.iter().sum::<f64>() / 3.0;
        for c in 0..3 {
            assert!(
                ((mean[c] - grey) / grey).abs() < 1e-4,
                "{patch:?}: {mean:?} is not neutral"
            );
        }
        checked += 1;
    }
    assert!(checked >= 2, "too few unclipped patches");
}

#[test]
fn as_shot_and_auto_temperatures_are_plausible() {
    require_raw_fixtures!(FIXTURES);
    for file_name in FIXTURES {
        let source = source(file_name);
        let model = source.camera_white_balance();
        let as_shot = model.as_shot().expect("as-shot temperature");
        let auto_multipliers = source
            .auto_white_balance_rgb()
            .expect("samples")
            .and_then(|rgb| model.auto_for(rgb))
            .expect("auto white balance");
        assert_eq!(
            model.multipliers(WhiteBalance::Auto),
            Some(auto_multipliers)
        );
        assert_eq!(
            source.white_balance_multipliers(WhiteBalance::Auto),
            Some(auto_multipliers)
        );
        assert_eq!(source.white_balance_multipliers(WhiteBalance::AsShot), None);
        let auto = model
            .temperature_tint(auto_multipliers)
            .expect("auto temperature");
        assert_eq!(model.temperature_tint_of(WhiteBalance::Auto), Some(auto));
        eprintln!("{file_name}: as shot {as_shot:?}, auto {auto:?}");
        assert!(
            (2500.0..=12000.0).contains(&as_shot.temperature_k) && as_shot.tint.abs() < 100.0,
            "{file_name}: {as_shot:?}"
        );
        assert!(
            AUTO_TEMPERATURE_K.contains(&(auto.temperature_k.round()))
                && auto.tint.abs() <= AUTO_TINT_LIMIT + 0.05,
            "{file_name}: {auto:?}"
        );
        // Round trip: the as-shot temperature and tint develop with the
        // as-shot multipliers to within rounding of the inverse search.
        let multipliers = model
            .multipliers(WhiteBalance::Custom(as_shot))
            .expect("multipliers");
        for (custom, shot) in multipliers.iter().zip(model.as_shot_multipliers()) {
            assert!((custom - shot).abs() < shot * 1e-3, "{file_name}");
        }
    }
}

#[test]
fn auto_keeps_plausible_estimates_and_constrains_implausible_ones() {
    require_raw_fixtures!(FIXTURES);
    for file_name in FIXTURES {
        let model = source(file_name).camera_white_balance();
        // A plausible illuminant is neutralised exactly.
        let daylight = TemperatureTint::new(5200.0, 6.0);
        let response = model
            .multipliers(WhiteBalance::Custom(daylight))
            .expect("multipliers")
            .map(|multiplier| 1.0 / multiplier);
        assert_eq!(model.auto_for(response), model.neutralising(response));
        // A foliage-dominated estimate (strongly green) is pulled back to
        // the tint limit, and a very blue one to the temperature limit.
        for (implausible, expected) in [
            (
                TemperatureTint::new(4700.0, 80.0),
                TemperatureTint::new(4700.0, AUTO_TINT_LIMIT),
            ),
            (
                TemperatureTint::new(14000.0, -3.0),
                TemperatureTint::new(*AUTO_TEMPERATURE_K.end(), -3.0),
            ),
        ] {
            let response = model
                .multipliers(WhiteBalance::Custom(implausible))
                .expect("multipliers")
                .map(|multiplier| 1.0 / multiplier);
            let auto = model
                .temperature_tint(model.auto_for(response).expect("auto"))
                .expect("temperature");
            assert!(
                (auto.temperature_k - expected.temperature_k).abs() < 5.0
                    && (auto.tint - expected.tint).abs() < 0.1,
                "{file_name}: {implausible:?} -> {auto:?}"
            );
        }
    }
}
