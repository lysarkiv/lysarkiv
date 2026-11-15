//! Pins render-core to the shared operators on a real RAW (#62).
//!
//! Each test skips with a visible message when its fixture is absent.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use develop_settings::{DevelopSettings, ProcessVersion};
use image_domain::Dimensions;
use raw_loader::{MosaicSource, PixelRect, RawDecoder};
use render_core::{
    EditParameters, RenderControl, RenderError, RenderRequest, Rendered, render, render_with,
};
use viewport_renderer::render_reference;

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
                cancel: None,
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
            workers: None,
            cancel: Some(&cancel),
        },
    );
    assert!(matches!(result, Err(RenderError::Cancelled)));
}
