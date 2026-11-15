//! Pins render-core to the shared operators on a real RAW (#62).
//!
//! Each test skips with a visible message when its fixture is absent.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use develop_pyramid::{Framing, Orientation, RectF};
use develop_settings::{
    CropRect, DevelopSettings, Geometry, ProcessVersion, WhiteBalanceAdjustments, WhiteBalanceMode,
};
use image_domain::Dimensions;
use raw_loader::{MosaicSource, PixelRect, RawDecoder};
use render_core::{
    EditParameters, RenderControl, RenderError, RenderRequest, Rendered, render, render_with,
};
use viewport_renderer::{final_pass_rgb8, render_reference};

const PEF: &str = "pentax-k10d-iso100.pef";

fn fixture(name: &str) -> Option<PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw")
        .join(name);
    if path.is_file() {
        Some(path)
    } else {
        eprintln!("SKIPPED: fixture {} is absent", path.display());
        None
    }
}

fn edits(process: ProcessVersion, exposure_ev: f32) -> EditParameters {
    let mut settings = DevelopSettings {
        process_version: process,
        ..DevelopSettings::default()
    };
    settings.adjustments.light.exposure_ev = exposure_ev;
    settings.to_edit_parameters().expect("valid settings")
}

fn render_ok(path: &Path, request: &RenderRequest) -> Rendered {
    render(path, request).unwrap_or_else(|error| panic!("{} renders: {error}", path.display()))
}

/// A 1:1 crop through render-core equals `render_reference` on the same
/// developed pixels, for every process version and a spread of exposures:
/// the export's final pass is the viewport's CPU reference.
#[test]
fn one_to_one_render_equals_the_viewport_cpu_reference() {
    let Some(path) = fixture(PEF) else { return };
    let crop = PixelRect::new(1200, 700, 320, 300);
    for process in ProcessVersion::ALL {
        let source = MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), process)
            .expect("opens");
        let developed = source.develop_region(crop).expect("develops");
        let dimensions = Dimensions::new(crop.width, crop.height).expect("dimensions");
        for exposure_ev in [-1.5, 0.0, 0.75, 2.0] {
            let edits = edits(process, exposure_ev);
            let expected: Vec<u8> = render_reference(&developed, dimensions, edits)
                .chunks_exact(4)
                .flat_map(|rgba| [rgba[0], rgba[1], rgba[2]])
                .collect();
            let rendered = render_ok(
                &path,
                &RenderRequest {
                    edits,
                    long_edge: None,
                    crop: Some(crop),
                    apply_orientation: false,
                },
            );
            assert_eq!(rendered.dimensions, dimensions);
            assert!(
                rendered.rgb == expected,
                "process {process:?} exposure {exposure_ev}: render-core differs from render_reference"
            );
        }
    }
}

#[test]
fn worker_count_does_not_change_pixels() {
    let Some(path) = fixture(PEF) else { return };
    let request = RenderRequest {
        long_edge: Some(700),
        ..RenderRequest::default()
    };
    let render_on = |workers: usize| {
        render_with(
            &path,
            &request,
            &RenderControl {
                workers: NonZeroUsize::new(workers),
                ..RenderControl::default()
            },
        )
        .expect("renders")
    };
    let one = render_on(1);
    for workers in [2, 3, 8] {
        assert!(
            render_on(workers).rgb == one.rgb,
            "{workers} workers differ"
        );
    }
}

#[test]
fn stored_settings_are_honoured() {
    let Some(path) = fixture(PEF) else { return };
    let request = |edits| RenderRequest {
        edits,
        long_edge: Some(300),
        ..RenderRequest::default()
    };
    let neutral = render_ok(&path, &request(edits(ProcessVersion::LATEST, 0.0)));
    let brighter = render_ok(&path, &request(edits(ProcessVersion::LATEST, 1.0)));
    let older = render_ok(&path, &request(edits(ProcessVersion::V1, 0.0)));
    let sum = |rendered: &Rendered| rendered.rgb.iter().map(|&v| u64::from(v)).sum::<u64>();
    assert!(sum(&brighter) > sum(&neutral));
    assert!(older.rgb != neutral.rgb, "the process version is applied");

    let mut settings = DevelopSettings::default();
    settings.adjustments.light.exposure_ev = 1.0;
    let from_settings = RenderRequest {
        long_edge: Some(300),
        ..RenderRequest::for_settings(&settings).expect("valid settings")
    };
    assert!(render_ok(&path, &from_settings).rgb == brighter.rgb);
}

#[test]
fn a_set_cancel_flag_stops_the_render() {
    let Some(path) = fixture(PEF) else { return };
    let cancel = AtomicBool::new(true);
    let result = render_with(
        &path,
        &RenderRequest::default(),
        &RenderControl {
            cancel: Some(&cancel),
            ..RenderControl::default()
        },
    );
    assert!(matches!(result, Err(RenderError::Cancelled)));
}

fn framed(geometry: Geometry, long_edge: Option<u32>, crop: Option<PixelRect>) -> RenderRequest {
    let mut settings = DevelopSettings::default();
    settings.adjustments.geometry = geometry;
    RenderRequest {
        long_edge,
        crop,
        ..RenderRequest::for_settings(&settings).expect("valid settings")
    }
}

/// A level settings crop is exactly the same pixels as the request crop it
/// names, and a quarter turn turns those pixels (#61).
#[test]
fn a_level_settings_crop_and_quarter_turn_frame_the_same_pixels() {
    let Some(path) = fixture(PEF) else { return };
    let whole = render_ok(&path, &framed(Geometry::default(), None, None));
    let (width, height) = (whole.frame.width(), whole.frame.height());
    let pixels = PixelRect::new(1200, 700, 320, 300);
    let crop = CropRect::new(
        pixels.x as f32 / width as f32,
        pixels.y as f32 / height as f32,
        pixels.width as f32 / width as f32,
        pixels.height as f32 / height as f32,
    );
    let level = Geometry {
        crop: Some(crop),
        ..Geometry::default()
    };
    let cropped = render_ok(&path, &framed(level, None, None));
    let plain = render_ok(&path, &framed(Geometry::default(), None, Some(pixels)));
    assert_eq!(cropped.frame, Dimensions::new(320, 300).expect("size"));
    assert_eq!(cropped.dimensions, plain.dimensions);
    assert!(
        cropped.rgb == plain.rgb,
        "the settings crop is the request crop"
    );

    // Turned right, the crop turns with the frame.
    let mut turned = level;
    turned.rotate_clockwise();
    let turned = render_ok(&path, &framed(turned, None, None));
    assert_eq!(turned.dimensions, Dimensions::new(300, 320).expect("size"));
    let (w, h) = (
        plain.dimensions.width() as usize,
        plain.dimensions.height() as usize,
    );
    for y in 0..w {
        for x in 0..h {
            // Turned pixel (x, y) shows plain pixel (y, h - 1 - x).
            let at = (y * h + x) * 3;
            let from = ((h - 1 - x) * w + y) * 3;
            assert_eq!(turned.rgb[at..at + 3], plain.rgb[from..from + 3]);
        }
    }
}

/// A straightened render at 1:1 is a bilinear resampling of the developed
/// frame through `Framing::output_to_stored`, the map the Develop view
/// composes with: a window spanning several strips matches a reference
/// sampled from one developed region.
#[test]
fn a_straightened_render_samples_the_framing_map() {
    let Some(path) = fixture(PEF) else { return };
    let geometry = Geometry {
        crop: Some(CropRect::new(0.2, 0.15, 0.6, 0.7)),
        straighten_degrees: 7.5,
        ..Geometry::default()
    };
    let window = PixelRect::new(300, 100, 180, 700);
    let rendered = render_ok(&path, &framed(geometry, None, Some(window)));
    assert_eq!(
        rendered.dimensions,
        Dimensions::new(180, 700).expect("size")
    );

    let edits = RenderRequest::default().edits;
    let source =
        MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), edits.process)
            .expect("opens");
    let stored = source.developed_dimensions();
    let framing = Framing::new(
        (stored.width(), stored.height()),
        Orientation::from_exif(source.metadata().orientation.exif_value()),
        geometry,
        None,
    );
    assert_eq!(
        (rendered.frame.width(), rendered.frame.height()),
        framing.output_size()
    );
    let to_stored = framing.output_to_stored();
    let bounds = to_stored.map_rect_bounds(RectF::new(
        f64::from(window.x),
        f64::from(window.y),
        f64::from(window.x + window.width),
        f64::from(window.y + window.height),
    ));
    let region = PixelRect::new(
        bounds.x0.floor() as u32 - 2,
        bounds.y0.floor() as u32 - 2,
        (bounds.x1 - bounds.x0).ceil() as u32 + 4,
        (bounds.y1 - bounds.y0).ceil() as u32 + 4,
    );
    let developed = source.develop_region(region).expect("develops");
    let pixel = |x: usize, y: usize| developed.pixels()[y * region.width as usize + x];
    let stages = develop_pyramid::StageParams::from_edits(edits);
    let mut worst = 0_u8;
    for y in 0..window.height {
        for x in 0..window.width {
            let (u, v) =
                to_stored.apply((f64::from(window.x + x) + 0.5, f64::from(window.y + y) + 0.5));
            let (u, v) = (u - f64::from(region.x) - 0.5, v - f64::from(region.y) - 0.5);
            let (x0, y0) = (u.floor() as usize, v.floor() as usize);
            let (fx, fy) = ((u - u.floor()) as f32, (v - v.floor()) as f32);
            let sample: [f32; 3] = std::array::from_fn(|channel| {
                let upper = pixel(x0, y0)[channel]
                    + (pixel(x0 + 1, y0)[channel] - pixel(x0, y0)[channel]) * fx;
                let lower = pixel(x0, y0 + 1)[channel]
                    + (pixel(x0 + 1, y0 + 1)[channel] - pixel(x0, y0 + 1)[channel]) * fx;
                upper + (lower - upper) * fy
            });
            let expected = final_pass_rgb8(
                sample,
                stages.final_pass.exposure_scale,
                stages.final_pass.tone_curve,
            );
            let at = ((y * window.width + x) * 3) as usize;
            for (got, want) in rendered.rgb[at..at + 3].iter().zip(expected) {
                worst = worst.max(got.abs_diff(want));
            }
        }
    }
    assert!(worst <= 1, "straightened render differs by {worst}");
}

/// Downsized straightened renders average several samples per pixel; the
/// strips partition them exactly, so the worker count never matters.
#[test]
fn a_straightened_fit_is_the_same_on_any_worker_count() {
    let Some(path) = fixture(PEF) else { return };
    let request = framed(
        Geometry {
            straighten_degrees: -12.0,
            quarter_turns: 3,
            ..Geometry::default()
        },
        Some(500),
        None,
    );
    let render_on = |workers: usize| {
        render_with(
            &path,
            &request,
            &RenderControl {
                workers: NonZeroUsize::new(workers),
                ..RenderControl::default()
            },
        )
        .expect("renders")
    };
    let one = render_on(1);
    assert_eq!(one.dimensions.width().max(one.dimensions.height()), 500);
    assert!(
        one.dimensions.height() > one.dimensions.width(),
        "turned upright"
    );
    let mean = one.rgb.iter().map(|&v| u64::from(v)).sum::<u64>() / one.rgb.len() as u64;
    assert!(mean > 10, "every pixel is sampled from the photo");
    for workers in [3, 8] {
        assert!(
            render_on(workers).rgb == one.rgb,
            "{workers} workers differ"
        );
    }
}

/// Custom white balance reaches both render paths (the area-average one
/// and the straightened resampler), and an explicit As Shot is the same
/// bytes as the default (#59).
#[test]
fn white_balance_reaches_level_and_straightened_renders() {
    let Some(path) = fixture(PEF) else { return };
    let request = |geometry: Geometry, mode: Option<WhiteBalanceMode>| {
        let mut settings = DevelopSettings::default();
        settings.adjustments.geometry = geometry;
        if let Some(mode) = mode {
            settings.adjustments.white_balance = WhiteBalanceAdjustments::default().with_mode(mode);
        }
        RenderRequest {
            long_edge: Some(400),
            ..RenderRequest::for_settings(&settings).expect("valid settings")
        }
    };
    let straightened = Geometry {
        straighten_degrees: 3.0,
        ..Geometry::default()
    };
    for geometry in [Geometry::default(), straightened] {
        let default = render_ok(&path, &request(geometry, None));
        let as_shot = render_ok(&path, &request(geometry, Some(WhiteBalanceMode::AsShot)));
        let tungsten = render_ok(&path, &request(geometry, Some(WhiteBalanceMode::Tungsten)));
        assert!(as_shot.rgb == default.rgb, "As Shot is the default bytes");
        assert_eq!(tungsten.dimensions, default.dimensions);
        let channel_sum = |rendered: &Rendered, channel: usize| {
            rendered
                .rgb
                .chunks_exact(3)
                .map(|pixel| u64::from(pixel[channel]))
                .sum::<u64>()
        };
        // Tungsten cools a daylight photo: less red, more blue.
        assert!(channel_sum(&tungsten, 0) < channel_sum(&default, 0));
        assert!(channel_sum(&tungsten, 2) > channel_sum(&default, 2));
    }
}
