#[cfg(test)]
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use super::*;
use crate::{BaselineExposure, DevelopOptions, DynamicRangeCompensation, MosaicSource};
use image_domain::{ProcessVersion, ToneCurve};

fn camera() -> CameraRaw {
    RawDecoder
        .decode(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf"),
        )
        .expect("GFX fixture")
}

#[test]
fn equal_exposures_at_iso_1600_3200_6400_render_within_a_hundredth_stop() {
    require_raw_fixtures!(["fujifilm-gfx-50r-iso100-compressed.raf"]);
    let mut camera = camera();
    let mut means = Vec::new();
    for (iso, bias, signal) in [
        (1600, -0.92_f32, 512),
        (3200, -1.92, 256),
        (6400, -2.92, 128),
    ] {
        camera.metadata.iso = Some(iso);
        camera.metadata.raw_exposure_bias = Some(bias);
        // Simulate the camera retaining its analogue gain while shutter time
        // falls: a uniform mosaic with exact integer halvings above black.
        camera.raw.data =
            RawImageData::Integer(vec![65 + signal; camera.raw.width * camera.raw.height]);
        let source = MosaicSource::for_process(camera.clone(), ProcessVersion::V18).unwrap();
        let frame = source
            .develop_region(PixelRect::new(2048, 2048, 32, 32))
            .unwrap();
        let mean = frame
            .pixels()
            .iter()
            .map(|p| {
                let p = ToneCurve::BASE_V4.apply(*p);
                f64::from(p[1])
            })
            .sum::<f64>()
            / frame.pixels().len() as f64;
        means.push(mean);
    }
    for mean in &means[1..] {
        assert!((mean / means[0]).log2().abs() < 0.01, "{means:?}");
    }
}

#[test]
fn earlier_processes_ignore_raw_exposure_bias_bit_for_bit() {
    require_raw_fixtures!(["fujifilm-gfx-50r-iso100-compressed.raf"]);
    let mut camera = camera();
    for process in ProcessVersion::ALL
        .into_iter()
        .filter(|p| *p < ProcessVersion::V18)
    {
        camera.metadata.raw_exposure_bias = None;
        let before = MosaicSource::for_process(camera.clone(), process)
            .unwrap()
            .develop_region(PixelRect::new(2048, 2048, 24, 24))
            .unwrap();
        camera.metadata.raw_exposure_bias = Some(-3.92);
        let after = MosaicSource::for_process(camera.clone(), process)
            .unwrap()
            .develop_region(PixelRect::new(2048, 2048, 24, 24))
            .unwrap();
        assert_eq!(before.pixels(), after.pixels(), "{process}");
    }
}

#[test]
fn bias_replaces_dr_and_handles_low_iso_missing_and_unknown_bodies() {
    require_raw_fixtures!(["fujifilm-gfx-50r-iso100-compressed.raf"]);
    let mut metadata = camera().metadata;
    assert_eq!(
        metadata.raw_exposure_bias,
        Some(-0.49),
        "fixture RAF directory is decoded"
    );
    let dr = crate::AsShotDynamicRange {
        mode: crate::DynamicRangeMode::Manual,
        development: Some(200),
        auto: None,
    };
    metadata.dynamic_range = Some(dr);
    let ev = |m: &CameraMetadata| {
        DynamicRangeCompensation::RawExposureBias
            .baseline_for(m)
            .map(BaselineExposure::ev)
    };
    for model in ["GFX 50R", "GFX 50S", "X-Pro1", "X-Pro2", "XF10"] {
        metadata.model = model.to_owned();
        let base = if model == "XF10" { 0.0 } else { -0.72 };
        for correction in [-1.0, -0.23, 0.0, 1.0, 2.0, 3.2] {
            metadata.raw_exposure_bias = Some(base - correction);
            let expected: f32 = correction.max(0.0);
            assert!(
                (ev(&metadata).unwrap_or(0.0) - expected).abs() < 1e-5,
                "{model} {correction}"
            );
        }
    }
    metadata.model = "not calibrated".into();
    metadata.raw_exposure_bias = Some(-3.92);
    assert_eq!(ev(&metadata), Some(1.0));
    metadata.model = "GFX 50R".into();
    for bias in [None, Some(f32::NAN), Some(20.0)] {
        metadata.raw_exposure_bias = bias;
        assert_eq!(ev(&metadata), Some(1.0));
    }
    metadata.baseline_exposure = Some(-1.25);
    metadata.raw_exposure_bias = Some(-3.92);
    assert_eq!(ev(&metadata), Some(-1.25), "DNG baseline wins");
    let v18 = DevelopOptions::for_process(ProcessVersion::V18);
    assert_eq!(
        DevelopOptions {
            dynamic_range: DynamicRangeCompensation::AsShot,
            ..v18
        },
        DevelopOptions::for_process(ProcessVersion::V17)
    );
}
