//! Pins render-core to the shared operators on a real RAW (#62).
//!
//! Each test skips with a visible message when its fixture is absent.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard, PoisonError};

use develop_pyramid::{Framing, Orientation, RectF};
use develop_settings::{
    BlackWhiteAdjustments, BlackWhiteFilter, CropRect, DevelopSettings, Geometry, ProcessVersion,
    WhiteBalanceAdjustments, WhiteBalanceMode,
};
use image_domain::{
    ClarityLevel, ClaritySampling, DefringeControls, Dimensions, NoiseReductionControls,
    PresenceControls, SharpeningControls, SpatialLook, ToneAdjustments, WorkingLinearRgb,
};
use raw_loader::{MosaicSource, PixelRect, RawDecoder};
use render_core::{
    EditParameters, RenderControl, RenderError, RenderRequest, Rendered, SourceScale, render,
    render_source, render_with, source_options,
};
use viewport_renderer::render_reference;

const PEF: &str = "pentax-k10d-iso100.pef";
const XTRANS: &str = "fujifilm-x-pro2-iso500-compressed.raf";
const GFX: &str = "fujifilm-gfx-50r-iso100-compressed.raf";

/// The heaviest tests here each use 2.5–5 GB in a release build; together
/// with eight test threads they reached 7 GB, enough to swap a 16 GB
/// laptop (#338). They take this lock to run one at a time; the rest still
/// run beside them.
static HEAVY: Mutex<()> = Mutex::new(());

fn one_heavy_test_at_a_time() -> MutexGuard<'static, ()> {
    HEAVY.lock().unwrap_or_else(PoisonError::into_inner)
}

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

fn fixture(name: &str) -> Option<PathBuf> {
    require_raw_fixtures!(@available [name]).then(|| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/raw")
            .join(name)
    })
}

fn edits(process: ProcessVersion, exposure_ev: f32) -> EditParameters {
    let mut settings = DevelopSettings {
        process_version: process,
        ..DevelopSettings::default()
    };
    settings.adjustments.light.exposure_ev = exposure_ev;
    settings.to_edit_parameters().expect("valid settings")
}

/// Develops `region` (as shot, or with white balance `multipliers`)
/// through the process's spatial stage at 1:1, with the kernel's reach
/// around it (clamped to the frame), as render-core and the Develop view's
/// tiles do.
fn develop_with_spatial(
    source: &MosaicSource,
    region: PixelRect,
    process: ProcessVersion,
    multipliers: Option<[f32; 3]>,
) -> Vec<[f32; 3]> {
    develop_with_look(
        source,
        region,
        SpatialLook::for_process(process),
        multipliers,
    )
}

/// [`develop_with_spatial`] through `look` (none: no spatial stage).
fn develop_with_look(
    source: &MosaicSource,
    region: PixelRect,
    look: Option<SpatialLook>,
    multipliers: Option<[f32; 3]>,
) -> Vec<[f32; 3]> {
    let develop = |rect: PixelRect| {
        match multipliers {
            Some(multipliers) => source.develop_region_with(rect, multipliers),
            None => source.develop_region(rect),
        }
        .expect("develops")
    };
    let Some(look) = look else {
        return develop(region).pixels().to_vec();
    };
    let kernel = look.kernel(source.metadata().iso, 1.0);
    let reach = kernel.full_reach();
    let frame = source.developed_dimensions();
    let (x0, y0) = (
        region.x.saturating_sub(reach),
        region.y.saturating_sub(reach),
    );
    let x1 = (region.x + region.width + reach).min(frame.width());
    let y1 = (region.y + region.height + reach).min(frame.height());
    let expanded = PixelRect::new(x0, y0, x1 - x0, y1 - y0);
    let plane = develop(expanded);
    // Clarity's base: the coarsest binned level under the same white
    // balance (#128).
    let base = kernel.has_clarity().then(|| {
        let factor = *source.layout().bin_factors().iter().max().expect("bins");
        let binned = match multipliers {
            Some(multipliers) => source.bin_with(factor, multipliers),
            None => source.bin(factor),
        }
        .expect("bins");
        let image = binned.image();
        ClarityLevel::from_binned(
            image.dimensions().width(),
            image.dimensions().height(),
            image.pixels(),
            factor,
            binned.grid().origin(),
            look.sharpening.floor,
        )
        .base(look.clarity_cells_across())
    });
    let clarity = base.as_ref().map(|base| ClaritySampling {
        base,
        placement: base.placement((f64::from(x0) + 0.5, f64::from(y0) + 0.5), (1.0, 1.0)),
    });
    kernel
        .apply_with(
            expanded.width as usize,
            expanded.height as usize,
            plane.pixels(),
            clarity,
        )
        .chunks_exact(expanded.width as usize)
        .skip((region.y - y0) as usize)
        .take(region.height as usize)
        .flat_map(|row| &row[(region.x - x0) as usize..][..region.width as usize])
        .copied()
        .collect()
}

fn render_ok(path: &Path, request: &RenderRequest) -> Rendered {
    render(path, request).unwrap_or_else(|error| panic!("{} renders: {error}", path.display()))
}

/// A 1:1 crop through render-core equals `render_reference` on the same
/// developed pixels, for every process version and a spread of exposures:
/// the export's final pass is the viewport's CPU reference. From process 6
/// the pixels first go through the spatial stage's CPU twin, developed with
/// the kernel's reach around the crop.
#[test]
fn one_to_one_render_equals_the_viewport_cpu_reference() {
    let Some(path) = fixture(PEF) else { return };
    let crop = PixelRect::new(1200, 700, 320, 300);
    for process in ProcessVersion::ALL {
        let source = MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), process)
            .expect("opens");
        let dimensions = Dimensions::new(crop.width, crop.height).expect("dimensions");
        let developed = WorkingLinearRgb::new(
            dimensions,
            develop_with_spatial(&source, crop, process, None),
        )
        .expect("crop");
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
                    output: render_core::OutputSpace::Srgb,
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

/// Scene-linear `factor × factor` box mean, as the binned levels reduce.
fn box_reduce(width: usize, pixels: &[[f32; 3]], factor: usize) -> Vec<[f32; 3]> {
    let height = pixels.len() / width;
    let (out_width, out_height) = (width / factor, height / factor);
    let mut out = vec![[0.0_f32; 3]; out_width * out_height];
    for (index, value) in out.iter_mut().enumerate() {
        let (x, y) = (index % out_width, index / out_width);
        for dy in 0..factor {
            for dx in 0..factor {
                let pixel = pixels[(y * factor + dy) * width + x * factor + dx];
                for c in 0..3 {
                    value[c] += pixel[c];
                }
            }
        }
        for channel in value.iter_mut() {
            *channel /= (factor * factor) as f32;
        }
    }
    out
}

fn trim(width: usize, pixels: &[[f32; 3]], border: usize) -> (Dimensions, Vec<[f32; 3]>) {
    let height = pixels.len() / width;
    let inner = (width - 2 * border, height - 2 * border);
    let kept = pixels
        .chunks_exact(width)
        .skip(border)
        .take(inner.1)
        .flat_map(|row| &row[border..][..inner.0])
        .copied()
        .collect();
    (
        Dimensions::new(inner.0 as u32, inner.1 as u32).expect("dimensions"),
        kept,
    )
}

/// Decision record #4: a coarse level's spatial stage keeps the 1:1
/// response. Process 6's kernel resampled to a 1:4 level, run on the
/// scene-linear 4×4 box reduction of a developed region (as the binned Fit
/// plane is), is compared in display codes with the same reduction of the
/// 1:1-filtered region. It must be at least as close as leaving the level
/// unfiltered, and within 8 codes at p99. Not 2: sharpening a thin dark line
/// on a bright ground cannot darken it below black while its bright flanks
/// still rise, so at 1:1 such features gain mean brightness that no level
/// kernel sees (the GFX region's window frames and clock hands, about
/// 8 codes; 3–4 elsewhere).
#[test]
fn a_coarse_level_keeps_the_one_to_one_detail_response() {
    const FACTOR: usize = 4;
    const SIDE: u32 = 640;
    const BORDER: usize = 16;
    let look = SpatialLook::for_process(ProcessVersion::V6).expect("process 6 has a look");
    for (name, x, y) in [
        (PEF, 1200, 700),
        ("fujifilm-x-pro2-iso500-compressed.raf", 2400, 1600),
        ("fujifilm-gfx-50r-iso100-compressed.raf", 3800, 2800),
    ] {
        let Some(path) = fixture(name) else { continue };
        let source = MosaicSource::for_process(
            RawDecoder.decode(&path).expect("decodes"),
            ProcessVersion::V6,
        )
        .expect("opens");
        let region = source
            .develop_region(PixelRect::new(x, y, SIDE, SIDE))
            .expect("develops");
        let width = SIDE as usize;
        let coarse = box_reduce(width, region.pixels(), FACTOR);
        let display = |pixels: &[[f32; 3]]| {
            let (dimensions, kept) = trim(width / FACTOR, pixels, BORDER);
            let image = WorkingLinearRgb::new(dimensions, kept).expect("image");
            render_reference(&image, dimensions, edits(ProcessVersion::V6, 0.0))
        };
        let p99 = |a: &[u8], b: &[u8]| {
            let mut errors: Vec<u8> = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).collect();
            errors.sort_unstable();
            errors[errors.len() * 99 / 100]
        };
        for iso in [source.metadata().iso, Some(3200)] {
            let fine = look.kernel(iso, 1.0).apply(width, width, region.pixels());
            let expected = display(&box_reduce(width, &fine, FACTOR));
            let level = look.kernel(iso, 1.0 / FACTOR as f64).apply(
                width / FACTOR,
                width / FACTOR,
                &coarse,
            );
            let (filtered, unfiltered) = (
                p99(&expected, &display(&level)),
                p99(&expected, &display(&coarse)),
            );
            eprintln!(
                "{name} ISO {iso:?}: reduced 1:1 vs level p99 {filtered} (unfiltered level {unfiltered})"
            );
            assert!(
                filtered <= unfiltered && filtered <= 8,
                "{name} ISO {iso:?}: p99 {filtered} codes (unfiltered {unfiltered})"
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

/// Reset All (#118) renders byte for byte like a photo never edited, from
/// edits in every section under an older process.
#[test]
fn a_reset_photo_renders_exactly_like_a_never_edited_one() {
    let Some(path) = fixture(PEF) else { return };
    let mut edited = DevelopSettings {
        process_version: ProcessVersion::V1,
        ..DevelopSettings::default()
    };
    for control in develop_settings::CONTROLS {
        control
            .set(&mut edited.adjustments, control.maximum / 2.0)
            .expect("set");
    }
    edited.adjustments.geometry = Geometry {
        crop: Some(CropRect::new(0.1, 0.1, 0.6, 0.6)),
        straighten_degrees: 2.0,
        quarter_turns: 1,
        flip_horizontal: true,
        perspective_vertical: -30.0,
        perspective_horizontal: 10.0,
        distortion: 20.0,
        profile_corrections: false,
    };
    edited.adjustments.masks = masks();
    let mut document = develop_settings::EditDocument::new(edited.clone(), Default::default());
    assert!(document.reset_all());

    let request = |settings: &DevelopSettings| RenderRequest {
        long_edge: Some(400),
        ..RenderRequest::for_settings(settings).expect("valid settings")
    };
    let never_edited = render_ok(&path, &request(&DevelopSettings::default()));
    let reset = render_ok(&path, &request(document.committed()));
    assert!(
        render_ok(&path, &request(&edited)).rgb != never_edited.rgb,
        "the edits show"
    );
    assert_eq!(reset.dimensions, never_edited.dimensions);
    assert!(reset.rgb == never_edited.rgb, "byte-identical");
}

/// Colour Grading (#267) without a saturation or luminance and film grain
/// (#265) without an amount render byte for byte like neither, whatever
/// their other sliders say; with both on, the picture changes.
#[test]
fn neutral_grading_and_grain_render_exactly_like_none() {
    let Some(path) = fixture(PEF) else { return };
    let request = |settings: &DevelopSettings| RenderRequest {
        long_edge: Some(400),
        ..RenderRequest::for_settings(settings).expect("valid settings")
    };
    let plain = render_ok(&path, &request(&DevelopSettings::default()));
    let mut neutral = DevelopSettings::default();
    let grading = &mut neutral.adjustments.color_grading;
    grading.shadow_hue = 210.0;
    grading.highlight_hue = 45.0;
    grading.blending = 80.0;
    grading.balance = 30.0;
    neutral.adjustments.effects.grain_size = 80.0;
    neutral.adjustments.effects.grain_roughness = 10.0;
    assert!(
        render_ok(&path, &request(&neutral)).rgb == plain.rgb,
        "byte-identical"
    );
    let mut on = neutral.clone();
    on.adjustments.color_grading.shadow_saturation = 40.0;
    on.adjustments.effects.grain_amount = 30.0;
    assert!(
        render_ok(&path, &request(&on)).rgb != plain.rgb,
        "both show"
    );
}

/// A darkening linear mask over the top 40 % of the as-shot frame and a
/// brightening, more saturated radial one right of centre (#198).
fn masks() -> Vec<develop_settings::Mask> {
    use develop_settings::{Mask, MaskEdits, MaskPoint, MaskShape};
    vec![
        Mask {
            edits: MaskEdits {
                exposure: -1.0,
                highlights: -50.0,
                ..MaskEdits::default()
            },
            ..Mask::new(
                "Sky",
                MaskShape::Linear {
                    start: MaskPoint::new(0.5, 0.0),
                    end: MaskPoint::new(0.5, 0.4),
                },
            )
        },
        Mask {
            edits: MaskEdits {
                exposure: 0.8,
                contrast: 20.0,
                shadows: 30.0,
                saturation: 40.0,
                ..MaskEdits::default()
            },
            ..Mask::new(
                "Subject",
                MaskShape::Radial {
                    centre: MaskPoint::new(0.7, 0.6),
                    radius: MaskPoint::new(0.15, 0.1),
                    angle: 25.0,
                    feather: 60.0,
                    roundness: 80.0,
                },
            )
        },
    ]
}

fn masked() -> DevelopSettings {
    let mut settings = DevelopSettings::default();
    settings.adjustments.masks = masks();
    settings
}

/// Masked local adjustments reach the export (#198): the masks change the
/// picture where they are and leave every byte alone beyond their reach; a
/// region renders exactly as the same pixels of the whole frame; masks that
/// render nothing (hidden, without an amount) give the unmasked bytes; and
/// a quarter turn turns the masked pixels with the frame, since masks live
/// in the as-shot frame.
#[test]
fn masks_reach_the_export_exactly_and_stay_on_the_content() {
    let Some(path) = fixture(PEF) else { return };
    let request = |settings: &DevelopSettings, long_edge, crop| RenderRequest {
        long_edge,
        crop,
        ..RenderRequest::for_settings(settings).expect("valid settings")
    };
    let plain = render_ok(&path, &request(&DevelopSettings::default(), None, None));
    let whole = render_ok(&path, &request(&masked(), None, None));
    assert_eq!(whole.dimensions, plain.dimensions);
    let (width, height) = (
        whole.dimensions.width() as usize,
        whole.dimensions.height() as usize,
    );
    let rows = |rendered: &Rendered, rows: std::ops::Range<usize>| {
        rendered.rgb[rows.start * width * 3..rows.end * width * 3].to_vec()
    };
    let mean = |bytes: &[u8]| bytes.iter().map(|&v| f64::from(v)).sum::<f64>() / bytes.len() as f64;
    let top = 0..height / 20;
    assert!(
        mean(&rows(&whole, top.clone())) + 10.0 < mean(&rows(&plain, top)),
        "the linear mask darkens the top"
    );
    // Beyond both masks' reach (the radial one ends 0.1 of the long side
    // below its centre at 0.6, turned 25°), every byte is the unmasked one.
    let below = height * 17 / 20..height;
    assert!(
        rows(&whole, below.clone()) == rows(&plain, below),
        "nothing changes beyond the masks"
    );
    let centre = (width * 7 / 10, height * 6 / 10);
    let at = |rendered: &Rendered| {
        let index = (centre.1 * width + centre.0) * 3;
        mean(&rendered.rgb[index..index + 3])
    };
    assert!(
        at(&whole) > at(&plain),
        "the radial mask brightens its centre"
    );

    // A region crosses the linear mask's end and the radial mask's
    // feather: the same bytes as the whole frame there.
    let region = PixelRect::new(
        (width * 52 / 100) as u32,
        (height * 30 / 100) as u32,
        400,
        360,
    );
    let cropped = render_ok(&path, &request(&masked(), None, Some(region)));
    let expected: Vec<u8> = whole
        .rgb
        .chunks_exact(width * 3)
        .skip(region.y as usize)
        .take(region.height as usize)
        .flat_map(|row| &row[region.x as usize * 3..][..region.width as usize * 3])
        .copied()
        .collect();
    assert!(
        cropped.rgb == expected,
        "a region is the whole frame's pixels"
    );
    let unmasked: Vec<u8> = plain
        .rgb
        .chunks_exact(width * 3)
        .skip(region.y as usize)
        .take(region.height as usize)
        .flat_map(|row| &row[region.x as usize * 3..][..region.width as usize * 3])
        .copied()
        .collect();
    assert!(cropped.rgb != unmasked, "the masks are in the region");

    // Masks that render nothing are no masks at all, at a binned level too.
    let mut silent = masked();
    silent.adjustments.masks[0].visible = false;
    silent.adjustments.masks[1].amount = 0.0;
    let fit = |settings: &DevelopSettings| render_ok(&path, &request(settings, Some(500), None));
    let fit_plain = fit(&DevelopSettings::default());
    assert!(
        fit(&silent).rgb == fit_plain.rgb,
        "silent masks change no byte"
    );
    let fit_masked = fit(&masked());
    assert!(
        fit_masked.rgb != fit_plain.rgb,
        "masks reach a binned level"
    );

    // Turned right, the masked crop turns with the frame.
    let crop = CropRect::new(
        region.x as f32 / width as f32,
        region.y as f32 / height as f32,
        region.width as f32 / width as f32,
        region.height as f32 / height as f32,
    );
    let mut level = masked();
    level.adjustments.geometry.crop = Some(crop);
    let level = render_ok(&path, &request(&level, None, None));
    assert!(level.rgb == cropped.rgb, "the settings crop is the region");
    let mut turned = masked();
    turned.adjustments.geometry.crop = Some(crop);
    turned.adjustments.geometry.rotate_clockwise();
    let turned = render_ok(&path, &request(&turned, None, None));
    let (w, h) = (region.width as usize, region.height as usize);
    assert_eq!(
        turned.dimensions,
        Dimensions::new(h as u32, w as u32).expect("size")
    );
    for y in 0..w {
        for x in 0..h {
            let at = (y * h + x) * 3;
            let from = ((h - 1 - x) * w + y) * 3;
            assert_eq!(turned.rgb[at..at + 3], cropped.rgb[from..from + 3]);
        }
    }
}

/// A brush mask (#198, step 5) brightening and saturating a stroke across
/// the middle of the as-shot frame, with a dab erased from it.
fn brushed() -> DevelopSettings {
    use develop_settings::{Mask, MaskEdits, MaskShape};
    use image_domain::{BrushStroke, BrushStrokes};
    let stroke = |points: &[(f32, f32)], radius, feather, flow, erase| BrushStroke {
        points: points
            .iter()
            .map(|&(x, y)| BrushStroke::grid(x, y))
            .collect(),
        radius,
        feather,
        flow,
        erase,
    };
    let mut settings = DevelopSettings::default();
    settings.adjustments.masks = vec![Mask {
        edits: MaskEdits {
            exposure: 1.0,
            saturation: 50.0,
            ..MaskEdits::default()
        },
        ..Mask::new(
            "Brush 1",
            MaskShape::Brush {
                strokes: BrushStrokes::new([
                    stroke(
                        &[(0.2, 0.45), (0.45, 0.5), (0.75, 0.45)],
                        0.05,
                        50.0,
                        100.0,
                        false,
                    ),
                    stroke(&[(0.45, 0.5)], 0.03, 0.0, 100.0, true),
                ]),
            },
        )
    }];
    settings
}

/// Brush masks reach the export (#198, step 5): the strokes change the
/// picture where they are painted, an erased dab and every byte beyond
/// their reach stay unmasked, a region renders exactly as the same pixels
/// of the whole frame, a binned level has them too, and a brush erased
/// away is no mask at all.
#[test]
fn brush_masks_reach_the_export_exactly() {
    let Some(path) = fixture(PEF) else { return };
    let request = |settings: &DevelopSettings, long_edge, crop| RenderRequest {
        long_edge,
        crop,
        ..RenderRequest::for_settings(settings).expect("valid settings")
    };
    let plain = render_ok(&path, &request(&DevelopSettings::default(), None, None));
    let whole = render_ok(&path, &request(&brushed(), None, None));
    let (width, height) = (
        whole.dimensions.width() as usize,
        whole.dimensions.height() as usize,
    );
    let rows = |rendered: &Rendered, rows: std::ops::Range<usize>| {
        rendered.rgb[rows.start * width * 3..rows.end * width * 3].to_vec()
    };
    let mean = |bytes: &[u8]| bytes.iter().map(|&v| f64::from(v)).sum::<f64>() / bytes.len() as f64;
    // The strokes reach 0.05 of the long side around 0.45..0.5 of the
    // height.
    for outside in [0..height * 25 / 100, height * 70 / 100..height] {
        assert!(
            rows(&whole, outside.clone()) == rows(&plain, outside),
            "nothing changes beyond the strokes"
        );
    }
    let at = |rendered: &Rendered, (x, y): (f64, f64)| {
        let (x, y) = ((x * width as f64) as usize, (y * height as f64) as usize);
        let index = (y * width + x) * 3;
        rendered.rgb[index..index + 3].to_vec()
    };
    let painted = (0.3, 0.47);
    assert!(
        mean(&at(&whole, painted)) > mean(&at(&plain, painted)) + 10.0,
        "the stroke brightens"
    );
    let erased = (0.45, 0.5);
    assert_eq!(at(&whole, erased), at(&plain, erased), "the erased dab");

    let region = PixelRect::new(
        (width * 25 / 100) as u32,
        (height * 38 / 100) as u32,
        420,
        260,
    );
    let cropped = render_ok(&path, &request(&brushed(), None, Some(region)));
    let expected: Vec<u8> = whole
        .rgb
        .chunks_exact(width * 3)
        .skip(region.y as usize)
        .take(region.height as usize)
        .flat_map(|row| &row[region.x as usize * 3..][..region.width as usize * 3])
        .copied()
        .collect();
    assert!(
        cropped.rgb == expected,
        "a region is the whole frame's pixels"
    );

    let fit = |settings: &DevelopSettings| render_ok(&path, &request(settings, Some(500), None));
    let fit_plain = fit(&DevelopSettings::default());
    assert!(
        fit(&brushed()).rgb != fit_plain.rgb,
        "the brush reaches a binned level"
    );
    let mut erased_away = brushed();
    if let develop_settings::MaskShape::Brush { strokes } =
        &mut erased_away.adjustments.masks[0].shape
    {
        *strokes = strokes.with(image_domain::BrushStroke {
            points: vec![
                image_domain::BrushStroke::grid(0.1, 0.5),
                image_domain::BrushStroke::grid(0.9, 0.5),
            ],
            radius: 0.2,
            feather: 0.0,
            flow: 100.0,
            erase: true,
        });
    }
    assert!(
        fit(&erased_away).rgb == fit_plain.rgb,
        "a brush erased away changes no byte"
    );
}

/// Range masks and components (#198, step 6): a gradient over the top
/// half narrowed to the bright (intersect a luminance range), and a
/// luminance range on its own less a colour range, with local Clarity.
fn ranged() -> DevelopSettings {
    use develop_settings::{Mask, MaskEdits, MaskMode, MaskPoint, MaskShape};
    let mut sky = Mask {
        edits: MaskEdits {
            exposure: -1.0,
            saturation: 30.0,
            ..MaskEdits::default()
        },
        ..Mask::new(
            "Sky",
            MaskShape::Linear {
                start: MaskPoint::new(0.5, 0.0),
                end: MaskPoint::new(0.5, 0.5),
            },
        )
    };
    assert!(sky.add_component(
        MaskMode::Intersect,
        MaskShape::Luminance {
            low: 40.0,
            high: 100.0,
            feather: 20.0,
        },
    ));
    let mut shadows = Mask {
        edits: MaskEdits {
            exposure: 0.7,
            clarity: 60.0,
            ..MaskEdits::default()
        },
        ..Mask::new(
            "Shadows",
            MaskShape::Luminance {
                low: 0.0,
                high: 30.0,
                feather: 30.0,
            },
        )
    };
    assert!(shadows.add_component(
        MaskMode::Subtract,
        MaskShape::Colour {
            hue: 30.0,
            saturation: 40.0,
            range: 30.0,
            feather: 50.0,
        },
    ));
    let mut settings = DevelopSettings::default();
    settings.adjustments.masks = vec![sky, shadows];
    settings
}

/// Range masks and components reach the export (#198, step 6): a range
/// narrows its gradient, and every byte beyond the gradient that the
/// range-only mask leaves alone too is unmasked; a region renders as the
/// same pixels of the whole frame (exactly, but for Clarity's known
/// rounding); a binned level has them; and ranges that select no pixel
/// are no mask at all.
#[test]
fn range_masks_reach_the_export_exactly() {
    let Some(path) = fixture(PEF) else { return };
    let request = |settings: &DevelopSettings, long_edge, crop| RenderRequest {
        long_edge,
        crop,
        ..RenderRequest::for_settings(settings).expect("valid settings")
    };
    let plain = render_ok(&path, &request(&DevelopSettings::default(), None, None));
    let mut gradient = ranged();
    gradient.adjustments.masks.truncate(1);
    let narrowed = render_ok(&path, &request(&gradient, None, None));
    let (width, height) = (
        narrowed.dimensions.width() as usize,
        narrowed.dimensions.height() as usize,
    );
    let rows = |rendered: &Rendered, rows: std::ops::Range<usize>| {
        rendered.rgb[rows.start * width * 3..rows.end * width * 3].to_vec()
    };
    let below = height / 2..height;
    assert!(
        rows(&narrowed, below.clone()) == rows(&plain, below),
        "nothing changes beyond the gradient"
    );
    // In the gradient's reach, only the bright change.
    let top = rows(&narrowed, 0..height / 10);
    let top_plain = rows(&plain, 0..height / 10);
    let (mut dark, mut dark_moved, mut moved) = (0, 0, 0);
    for (a, b) in top.chunks_exact(3).zip(top_plain.chunks_exact(3)) {
        let changed = a != b;
        moved += usize::from(changed);
        if b.iter().all(|&v| v < 40) {
            dark += 1;
            dark_moved += usize::from(changed);
        }
    }
    assert!(moved > 0, "the bright top darkens");
    assert!(
        dark == 0 || dark_moved * 10 < dark,
        "the dark stay: {dark_moved} of {dark} moved"
    );

    // A region renders the whole frame's pixels: exactly where only the
    // final pass reads the ranges; through the spatial stage, away from the
    // region's edges, exactly for Texture and within the rounding Clarity's
    // base sampling already has without masks (process 6, whose cells do
    // not follow the region; see the Texture and Clarity test above).
    let region = PixelRect::new(
        (width * 30 / 100) as u32,
        (height * 35 / 100) as u32,
        420,
        360,
    );
    let with_detail = |texture: f32, clarity: f32, process: Option<ProcessVersion>| {
        let mut settings = ranged();
        settings.adjustments.masks[1].edits.texture = texture;
        settings.adjustments.masks[1].edits.clarity = clarity;
        if let Some(process) = process {
            settings.process_version = process;
        }
        settings
    };
    let v6 = Some(ProcessVersion::V6);
    for (what, settings, margin, tolerance) in [
        ("the final pass", with_detail(0.0, 0.0, None), 0, 0),
        ("Texture", with_detail(60.0, 0.0, v6), 40, 0),
        ("Clarity", with_detail(0.0, 60.0, v6), 40, 1),
    ] {
        let whole = render_ok(&path, &request(&settings, None, None));
        assert!(
            whole.rgb != plain.rgb && whole.rgb != narrowed.rgb,
            "{what}: the ranges reach"
        );
        let cropped = render_ok(&path, &request(&settings, None, Some(region)));
        let (mut inner, mut rounded) = (0, 0);
        for y in margin..region.height as usize - margin {
            for x in margin..region.width as usize - margin {
                let at = (y * region.width as usize + x) * 3;
                let from = ((region.y as usize + y) * width + region.x as usize + x) * 3;
                let (a, b) = (&cropped.rgb[at..at + 3], &whole.rgb[from..from + 3]);
                let worst = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(worst <= Some(tolerance), "{what}: region pixel {x},{y}");
                rounded += usize::from(a != b);
                inner += 1;
            }
        }
        assert!(
            rounded * 100 < inner,
            "{what}: {rounded} of {inner} rounded"
        );
    }

    let fit = |settings: &DevelopSettings| render_ok(&path, &request(settings, Some(500), None));
    let fit_plain = fit(&DevelopSettings::default());
    assert!(
        fit(&ranged()).rgb != fit_plain.rgb,
        "the ranges reach a binned level"
    );
    // Disjoint ranges intersected hold no pixel: no mask at all.
    let mut empty = ranged();
    empty.adjustments.masks.remove(0);
    let none = &mut empty.adjustments.masks[0];
    none.shape = develop_settings::MaskShape::Luminance {
        low: 0.0,
        high: 20.0,
        feather: 0.0,
    };
    none.components = vec![develop_settings::MaskComponent {
        mode: develop_settings::MaskMode::Intersect,
        shape: develop_settings::MaskShape::Luminance {
            low: 80.0,
            high: 100.0,
            feather: 0.0,
        },
    }];
    assert!(
        fit(&empty).rgb == fit_plain.rgb,
        "disjoint ranges change no byte"
    );
}

/// A radial mask with local Texture and Clarity (#198) upper left of
/// centre.
fn detail_masked() -> DevelopSettings {
    use develop_settings::{Mask, MaskEdits, MaskPoint, MaskShape};
    let mut settings = DevelopSettings::default();
    settings.adjustments.masks = vec![Mask {
        edits: MaskEdits {
            texture: 90.0,
            clarity: 80.0,
            ..MaskEdits::default()
        },
        ..Mask::new(
            "Detail",
            MaskShape::Radial {
                centre: MaskPoint::new(0.35, 0.4),
                radius: MaskPoint::new(0.12, 0.12),
                angle: 0.0,
                feather: 50.0,
                roundness: 0.0,
            },
        )
    }];
    settings
}

/// Local Texture and Clarity (#198) reach the export through the spatial
/// stage: they change the picture under their mask and no byte beyond its
/// reach, at full size, at a binned level and straightened; and a region
/// renders exactly as the same pixels of the whole frame.
#[test]
fn local_texture_and_clarity_reach_the_export_exactly() {
    let Some(path) = fixture(PEF) else { return };
    let request = |settings: &DevelopSettings, long_edge, crop| RenderRequest {
        long_edge,
        crop,
        ..RenderRequest::for_settings(settings).expect("valid settings")
    };
    let masked = detail_masked();
    assert!(masked.process_version.has_presence_controls());
    let plain = render_ok(&path, &request(&DevelopSettings::default(), None, None));
    let whole = render_ok(&path, &request(&masked, None, None));
    let (width, height) = (
        whole.dimensions.width() as usize,
        whole.dimensions.height() as usize,
    );
    let rows = |rendered: &Rendered, rows: std::ops::Range<usize>| {
        let width = rendered.dimensions.width() as usize;
        rendered.rgb[rows.start * width * 3..rows.end * width * 3].to_vec()
    };
    // The mask ends at 0.52 of the height; a margin covers the kernel.
    let below = |height: usize| height * 6 / 10..height;
    assert!(
        rows(&whole, below(height)) == rows(&plain, below(height)),
        "nothing changes beyond the mask"
    );
    let centre = height * 38 / 100..height * 42 / 100;
    let (inside, unmasked) = (rows(&whole, centre.clone()), rows(&plain, centre));
    let moved = inside
        .iter()
        .zip(&unmasked)
        .filter(|(a, b)| a.abs_diff(**b) > 2)
        .count();
    assert!(moved * 20 > inside.len(), "the mask adds detail: {moved}");

    // A region across the mask's feather renders the whole frame's pixels
    // away from its edges, which the spatial stage reads clamped: exactly
    // for Texture, and within the rounding Clarity's base sampling already
    // has without masks. Under process 6, whose cells do not follow the
    // region.
    let region = PixelRect::new(
        (width * 30 / 100) as u32,
        (height * 30 / 100) as u32,
        300,
        260,
    );
    let v6 = |mut settings: DevelopSettings| {
        settings.process_version = ProcessVersion::V6;
        settings
    };
    let texture_only = {
        let mut settings = detail_masked();
        settings.adjustments.masks[0].edits.clarity = 0.0;
        settings
    };
    let plain = render_ok(&path, &request(&v6(DevelopSettings::default()), None, None));
    for (what, settings, tolerance) in [
        ("Texture", v6(texture_only), 0),
        ("Texture and Clarity", v6(detail_masked()), 1),
    ] {
        let whole = render_ok(&path, &request(&settings, None, None));
        let cropped = render_ok(&path, &request(&settings, None, Some(region)));
        let margin = 40;
        let (mut inner, mut masked_there, mut rounded) = (0, 0, 0);
        for y in margin..region.height as usize - margin {
            for x in margin..region.width as usize - margin {
                let at = (y * region.width as usize + x) * 3;
                let from = ((region.y as usize + y) * width + region.x as usize + x) * 3;
                let (a, b) = (&cropped.rgb[at..at + 3], &whole.rgb[from..from + 3]);
                let worst = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(worst <= Some(tolerance), "{what}: region pixel {x},{y}");
                rounded += usize::from(a != b);
                inner += 1;
                masked_there += usize::from(b != &plain.rgb[from..from + 3]);
            }
        }
        assert!(
            rounded * 100 < inner,
            "{what}: {rounded} of {inner} rounded"
        );
        assert!(
            masked_there * 4 > inner,
            "{what}: {masked_there} of {inner} masked"
        );
    }

    // A binned level, and a straightened frame.
    for (what, change) in [("binned", None), ("straightened", Some(3.0_f32))] {
        let (mut masked, mut plain) = (detail_masked(), DevelopSettings::default());
        if let Some(degrees) = change {
            masked.adjustments.geometry.straighten_degrees = degrees;
            plain.adjustments.geometry.straighten_degrees = degrees;
        }
        let long_edge = change.is_none().then_some(500);
        let masked = render_ok(&path, &request(&masked, long_edge, None));
        let plain = render_ok(&path, &request(&plain, long_edge, None));
        let height = masked.dimensions.height() as usize;
        assert!(masked.rgb != plain.rgb, "{what}: the mask shows");
        assert!(
            rows(&masked, below(height)) == rows(&plain, below(height)),
            "{what}: nothing changes beyond the mask"
        );
    }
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
/// sampled from one developed region. From process 6 the spatial stage runs
/// on the developed pixels before the resample, so the detail is the same
/// at any angle.
#[test]
fn a_straightened_render_samples_the_framing_map() {
    let geometry = Geometry {
        crop: Some(CropRect::new(0.2, 0.15, 0.6, 0.7)),
        straighten_degrees: 7.5,
        ..Geometry::default()
    };
    renders_sample_the_framing_map(geometry, PixelRect::new(300, 100, 180, 700));
}

/// Perspective and distortion (#121) resample through the same map: a
/// keystoned, distortion-corrected 1:1 window across several strips is the
/// bilinear sampling of `Framing::output_to_stored`, whose warp the Develop
/// view's compositor evaluates too.
#[test]
fn a_keystoned_render_samples_the_framing_map() {
    let geometry = Geometry {
        crop: Some(CropRect::new(0.1, 0.1, 0.8, 0.8)),
        straighten_degrees: -2.0,
        perspective_vertical: -60.0,
        perspective_horizontal: 25.0,
        distortion: 40.0,
        ..Geometry::default()
    };
    renders_sample_the_framing_map(geometry, PixelRect::new(100, 50, 260, 600));
}

fn renders_sample_the_framing_map(geometry: Geometry, window: PixelRect) {
    let mut settings = DevelopSettings::default();
    settings.adjustments.geometry = geometry;
    renders_sample_the_framing_map_of(&settings, window);
}

/// [`renders_sample_the_framing_map`] for any `settings`, with the
/// vignettes (#189) at each output pixel's developed-frame and framed
/// points, and the grain (#265) as the Develop view plans it at 1:1 on
/// `window`.
fn renders_sample_the_framing_map_of(settings: &DevelopSettings, window: PixelRect) {
    use viewport_renderer::{ComposeView, PixelAt, final_pass_at_rgb8};
    let Some(path) = fixture(PEF) else { return };
    let geometry = settings.adjustments.geometry;
    let request = RenderRequest {
        crop: Some(window),
        ..RenderRequest::for_settings(settings).expect("valid settings")
    };
    let rendered = render_ok(&path, &request);
    assert_eq!(
        rendered.dimensions,
        Dimensions::new(window.width, window.height).expect("size")
    );

    let edits = request.edits;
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
    let bounds = develop_pyramid::map_bounds(
        &to_stored,
        RectF::new(
            f64::from(window.x),
            f64::from(window.y),
            f64::from(window.x + window.width),
            f64::from(window.y + window.height),
        ),
    );
    let region = PixelRect::new(
        bounds.x0.floor() as u32 - 2,
        bounds.y0.floor() as u32 - 2,
        (bounds.x1 - bounds.x0).ceil() as u32 + 4,
        (bounds.y1 - bounds.y0).ceil() as u32 + 4,
    );
    let developed = develop_with_spatial(&source, region, edits.process, None);
    let pixel = |x: usize, y: usize| developed[y * region.width as usize + x];
    let stages = develop_pyramid::StageParams::from_edits(edits);
    assert!(
        stages.linear.is_identity(),
        "the reference has no linear stage"
    );
    // A warp that magnifies part of the frame takes about one sample per
    // source pixel there: `n²` per output pixel, at sub-pixel centres.
    let (fw, fh) = framing.output_size();
    let n = (0..=4)
        .flat_map(|j| {
            (0..=4).map(move |i| {
                (
                    f64::from(fw) * f64::from(i) / 4.0,
                    f64::from(fh) * f64::from(j) / 4.0,
                )
            })
        })
        .map(|point| to_stored.scale_at(point))
        .fold(1.0_f64, f64::max)
        .ceil() as u32;
    assert_eq!(n > 1, geometry.is_warped());
    let exif = Orientation::from_exif(source.metadata().orientation.exif_value());
    let vignettes = stages.final_pass.vignettes(
        (f64::from(stored.width()), f64::from(stored.height())),
        exif,
        Some([0.0, 0.0, f64::from(fw), f64::from(fh)]),
        source.metadata().grain_seed(),
    );
    // The Develop view at 1:1 showing `window` of the output.
    let develop_view = ComposeView {
        width: window.width,
        height: window.height,
        screen_to_stored: to_stored.after([
            1.0,
            0.0,
            0.0,
            1.0,
            f64::from(window.x),
            f64::from(window.y),
        ]),
        exposure_scale: stages.final_pass.exposure_scale,
        tone_curve: None,
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes,
        profile: None,
        output: render_core::OutputSpace::Srgb,
    };
    let mut worst = 0_u8;
    for y in 0..window.height {
        for x in 0..window.width {
            let mut sample = [0.0_f32; 3];
            for (sy, sx) in (0..n * n).map(|index| (index / n, index % n)) {
                let offset = |s: u32| (f64::from(s) + 0.5) / f64::from(n);
                let (u, v) = to_stored
                    .apply((
                        f64::from(window.x + x) + offset(sx),
                        f64::from(window.y + y) + offset(sy),
                    ))
                    .expect("the framing shows only the frame");
                let (u, v) = (u - f64::from(region.x) - 0.5, v - f64::from(region.y) - 0.5);
                let (x0, y0) = (u.floor() as usize, v.floor() as usize);
                let (fx, fy) = ((u - u.floor()) as f32, (v - v.floor()) as f32);
                for (channel, sum) in sample.iter_mut().enumerate() {
                    let upper = pixel(x0, y0)[channel]
                        + (pixel(x0 + 1, y0)[channel] - pixel(x0, y0)[channel]) * fx;
                    let lower = pixel(x0, y0 + 1)[channel]
                        + (pixel(x0 + 1, y0 + 1)[channel] - pixel(x0, y0 + 1)[channel]) * fx;
                    *sum += (upper + (lower - upper) * fy) / (n * n) as f32;
                }
            }
            let frame = (f64::from(window.x + x) + 0.5, f64::from(window.y + y) + 0.5);
            let expected = final_pass_at_rgb8(
                sample,
                stages.final_pass.exposure_scale,
                &stages.final_pass.tone.prepare(),
                stages.final_pass.tone_curve,
                stages
                    .final_pass
                    .lut
                    .and_then(|lut| lut.prepare(stages.final_pass.tone_curve))
                    .as_ref(),
                None,
                None,
                &vignettes,
                PixelAt {
                    stored: to_stored.apply(frame),
                    frame,
                },
                None,
                develop_view
                    .grain_plan_at((f64::from(x) + 0.5, f64::from(y) + 0.5))
                    .as_ref(),
            );
            let at = ((y * window.width + x) * 3) as usize;
            for (got, want) in rendered.rgb[at..at + 3].iter().zip(expected) {
                worst = worst.max(got.abs_diff(want));
            }
        }
    }
    assert!(worst <= 1, "straightened render differs by {worst}");
}

/// Film grain (#265) through a keystone and a lens correction: each
/// output pixel's grain is planned for its own footprint, the map's local
/// scale there, as the Develop view plans it, so a 1:1 window of the
/// export is the Develop view's 1:1 grain (at two places, one where the
/// warp magnifies and one where it does not), and two overlapping windows
/// show the same pixels where they overlap, as two pan positions do.
#[test]
fn warped_grain_at_one_to_one_is_the_develop_views() {
    let Some(path) = fixture(PEF) else { return };
    let mut settings = DevelopSettings::default();
    settings.adjustments.geometry = Geometry {
        perspective_vertical: -80.0,
        perspective_horizontal: 40.0,
        distortion: -50.0,
        ..Geometry::default()
    };
    settings.adjustments.light.exposure_ev = 0.5;
    settings.adjustments.effects.grain_amount = 100.0;
    settings.adjustments.effects.grain_size = 0.0;
    settings.adjustments.effects.grain_roughness = 50.0;
    renders_sample_the_framing_map_of(&settings, PixelRect::new(40, 30, 220, 160));
    renders_sample_the_framing_map_of(&settings, PixelRect::new(1500, 1000, 220, 160));

    let window = |x, y| {
        render_ok(
            &path,
            &RenderRequest {
                crop: Some(PixelRect::new(x, y, 240, 180)),
                ..RenderRequest::for_settings(&settings).expect("settings")
            },
        )
        .rgb
    };
    let (first, second) = (window(100, 100), window(220, 190));
    for y in 90..180 {
        let from = (y * 240 + 120) * 3;
        let at = ((y - 90) * 240) * 3;
        assert!(
            first[from..from + 120 * 3] == second[at..at + 120 * 3],
            "row {y}"
        );
    }
}

/// Downsized straightened renders average several samples per pixel; the
/// strips partition them exactly, so the worker count never matters.
#[test]
fn a_straightened_fit_is_the_same_on_any_worker_count() {
    fit_is_the_same_on_any_worker_count(Geometry {
        straighten_degrees: -12.0,
        quarter_turns: 3,
        ..Geometry::default()
    });
}

/// The same for a keystoned, distortion-corrected render, whose rows curve
/// across strips.
#[test]
fn a_keystoned_fit_is_the_same_on_any_worker_count() {
    fit_is_the_same_on_any_worker_count(Geometry {
        quarter_turns: 3,
        perspective_vertical: -80.0,
        perspective_horizontal: -30.0,
        distortion: -60.0,
        ..Geometry::default()
    });
}

fn fit_is_the_same_on_any_worker_count(geometry: Geometry) {
    let Some(path) = fixture(PEF) else { return };
    let request = framed(geometry, Some(500), None);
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

/// The spatial stage runs on the white-balanced develop: a 1:1 process-6
/// crop under Tungsten equals the reference on pixels developed with the
/// Tungsten multipliers, then filtered.
#[test]
fn the_spatial_stage_follows_the_white_balanced_develop() {
    let Some(path) = fixture(PEF) else { return };
    let crop = PixelRect::new(900, 500, 200, 160);
    let mut settings = DevelopSettings {
        process_version: ProcessVersion::V6,
        ..DevelopSettings::default()
    };
    settings.adjustments.white_balance =
        WhiteBalanceAdjustments::default().with_mode(WhiteBalanceMode::Tungsten);
    let edits = settings.to_edit_parameters().expect("valid settings");
    let source = MosaicSource::for_process(
        RawDecoder.decode(&path).expect("decodes"),
        ProcessVersion::V6,
    )
    .expect("opens");
    let multipliers = source.white_balance_multipliers(edits.white_balance);
    assert!(multipliers.is_some(), "Tungsten develops with multipliers");
    let dimensions = Dimensions::new(crop.width, crop.height).expect("dimensions");
    let developed = WorkingLinearRgb::new(
        dimensions,
        develop_with_spatial(&source, crop, ProcessVersion::V6, multipliers),
    )
    .expect("crop");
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
            output: render_core::OutputSpace::Srgb,
        },
    );
    assert!(
        rendered.rgb == expected,
        "the spatial stage must run after the white-balanced develop"
    );
}

/// The tone controls (#56) are part of the export's final pass: a 1:1 crop
/// equals the viewport's CPU reference with them, and at Fit contrast
/// spreads the tones while neutral values leave the bytes alone.
#[test]
fn tone_controls_reach_the_export_final_pass() {
    let Some(path) = fixture(PEF) else { return };
    let crop = PixelRect::new(1200, 700, 320, 300);
    let tone = ToneAdjustments {
        contrast: 30.0,
        highlights: -60.0,
        shadows: 40.0,
        whites: 10.0,
        blacks: -10.0,
        vibrance: 35.0,
        saturation: 15.0,
        ..ToneAdjustments::IDENTITY
    };
    for process in [ProcessVersion::V3, ProcessVersion::LATEST] {
        let source = MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), process)
            .expect("opens");
        let dimensions = Dimensions::new(crop.width, crop.height).expect("dimensions");
        let developed = WorkingLinearRgb::new(
            dimensions,
            develop_with_spatial(&source, crop, process, None),
        )
        .expect("crop");
        let edits = edits(process, 0.5).with_tone(tone);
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
                output: render_core::OutputSpace::Srgb,
            },
        );
        assert!(
            rendered.rgb == expected,
            "{process:?}: differs from render_reference"
        );
    }

    let fit = |tone: ToneAdjustments| {
        render_ok(
            &path,
            &RenderRequest {
                edits: edits(ProcessVersion::LATEST, 0.0).with_tone(tone),
                long_edge: Some(400),
                crop: None,
                apply_orientation: true,
                output: render_core::OutputSpace::Srgb,
            },
        )
    };
    let neutral = fit(ToneAdjustments::IDENTITY);
    let settings = RenderRequest::for_settings(&DevelopSettings::default()).expect("settings");
    let default = render_ok(
        &path,
        &RenderRequest {
            long_edge: Some(400),
            ..settings
        },
    );
    assert!(
        neutral.rgb == default.rgb,
        "neutral controls are the default bytes"
    );
    let spread = |rendered: &Rendered| {
        let values: Vec<f64> = rendered.rgb.iter().map(|&v| f64::from(v)).collect();
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64
    };
    let contrast = |value: f32| {
        fit(ToneAdjustments {
            contrast: value,
            ..ToneAdjustments::IDENTITY
        })
    };
    assert!(spread(&contrast(60.0)) > spread(&neutral));
    assert!(spread(&contrast(-60.0)) < spread(&neutral));
}

/// Black & white (#130) is part of the export's final pass: a 1:1 crop
/// equals the viewport's CPU reference with it, from edits and from stored
/// settings; the output is grey, filters change it, and a kept mix while
/// black & white is off leaves the default bytes alone.
#[test]
fn black_white_reaches_the_export_final_pass() {
    let Some(path) = fixture(PEF) else { return };
    let crop = PixelRect::new(1200, 700, 320, 300);
    let process = ProcessVersion::LATEST;
    let source = MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), process)
        .expect("opens");
    let dimensions = Dimensions::new(crop.width, crop.height).expect("dimensions");
    let developed = WorkingLinearRgb::new(
        dimensions,
        develop_with_spatial(&source, crop, process, None),
    )
    .expect("crop");
    let mut renders = Vec::new();
    for filter in BlackWhiteFilter::ALL {
        let mut settings = DevelopSettings::default();
        settings.adjustments.black_white = BlackWhiteAdjustments::with_filter(filter);
        settings.adjustments.light.contrast = 20.0;
        let request = RenderRequest {
            crop: Some(crop),
            apply_orientation: false,
            ..RenderRequest::for_settings(&settings).expect("settings")
        };
        let expected: Vec<u8> = render_reference(&developed, dimensions, request.edits)
            .chunks_exact(4)
            .flat_map(|rgba| [rgba[0], rgba[1], rgba[2]])
            .collect();
        let rendered = render_ok(&path, &request);
        assert!(
            rendered.rgb == expected,
            "{filter:?}: differs from render_reference"
        );
        assert!(
            rendered
                .rgb
                .chunks_exact(3)
                .all(|rgb| rgb[0] == rgb[1] && rgb[1] == rgb[2]),
            "{filter:?} is grey"
        );
        renders.push(rendered.rgb);
    }
    for (index, render) in renders.iter().enumerate().skip(1) {
        assert!(
            render != &renders[0],
            "{index}: the filter changes the export"
        );
    }

    let fit = |settings: &DevelopSettings| {
        render_ok(
            &path,
            &RenderRequest {
                long_edge: Some(400),
                ..RenderRequest::for_settings(settings).expect("settings")
            },
        )
    };
    let default = fit(&DevelopSettings::default());
    let mut kept = DevelopSettings::default();
    kept.adjustments.black_white = BlackWhiteAdjustments::with_filter(BlackWhiteFilter::Red);
    kept.adjustments.black_white.enabled = false;
    assert!(
        fit(&kept).rgb == default.rgb,
        "a mix kept while off is the default bytes"
    );
}

/// The sharpening controls (#127) reach the export through the spatial
/// stage's CPU twin (which the viewport matches within a code), from edits
/// and from stored settings; the default controls are process 6's own
/// bytes, and processes without a spatial stage ignore them.
#[test]
fn sharpening_controls_reach_the_export_spatial_stage() {
    let Some(path) = fixture(PEF) else { return };
    let crop = PixelRect::new(1200, 700, 320, 300);
    let dimensions = Dimensions::new(crop.width, crop.height).expect("dimensions");
    let request = |edits| RenderRequest {
        edits,
        long_edge: None,
        crop: Some(crop),
        apply_orientation: false,
        output: render_core::OutputSpace::Srgb,
    };
    let process = ProcessVersion::LATEST;
    let source = MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), process)
        .expect("opens");
    let plain = render_ok(&path, &request(edits(process, 0.0)));
    let mut outputs = Vec::new();
    for sharpening in [
        SharpeningControls::DEFAULT,
        SharpeningControls {
            amount: 150.0,
            radius: 2.5,
            detail: 70.0,
            masking: 0.0,
        },
        SharpeningControls {
            amount: 120.0,
            radius: 0.8,
            detail: 10.0,
            masking: 60.0,
        },
    ] {
        let look = SpatialLook::for_edits(process, sharpening, PresenceControls::DEFAULT);
        let developed =
            WorkingLinearRgb::new(dimensions, develop_with_look(&source, crop, look, None))
                .expect("crop");
        let edits = edits(process, 0.0).with_sharpening(sharpening);
        let expected: Vec<u8> = render_reference(&developed, dimensions, edits)
            .chunks_exact(4)
            .flat_map(|rgba| [rgba[0], rgba[1], rgba[2]])
            .collect();
        let rendered = render_ok(&path, &request(edits));
        assert!(
            rendered.rgb == expected,
            "{sharpening:?}: differs from the spatial stage's CPU twin"
        );
        assert_eq!(
            rendered.rgb == plain.rgb,
            sharpening.is_default(),
            "{sharpening:?}: only the defaults are process 6's bytes"
        );
        outputs.push(rendered.rgb);
    }
    // Stored settings reach the same render.
    let mut settings = DevelopSettings::default();
    settings.adjustments.detail.sharpen_amount = 150.0;
    settings.adjustments.detail.sharpen_radius = 2.5;
    settings.adjustments.detail.sharpen_detail = 70.0;
    let stored = render_ok(
        &path,
        &RenderRequest {
            crop: Some(crop),
            apply_orientation: false,
            ..RenderRequest::for_settings(&settings).expect("settings")
        },
    );
    assert!(stored.rgb == outputs[1], "settings render like edits");
    // Process 5 has no spatial stage: the controls change nothing.
    let v5 = |sharpening| {
        render_ok(
            &path,
            &request(edits(ProcessVersion::V5, 0.0).with_sharpening(sharpening)),
        )
        .rgb
    };
    assert!(
        v5(SharpeningControls::DEFAULT)
            == v5(SharpeningControls {
                amount: 150.0,
                masking: 100.0,
                ..SharpeningControls::DEFAULT
            })
    );
}

/// Lens ▸ Defringe (#173) reaches the export through the spatial stage's
/// CPU twin, its pre-pass streamed row by row before the stage's own rows,
/// from edits and from stored settings; off, it is the process's own
/// bytes, and processes without a spatial stage ignore it.
#[test]
fn defringe_reaches_the_export_spatial_stage() {
    let Some(path) = fixture(PEF) else { return };
    let crop = PixelRect::new(1200, 700, 320, 300);
    let dimensions = Dimensions::new(crop.width, crop.height).expect("dimensions");
    let request = |edits| RenderRequest {
        edits,
        long_edge: None,
        crop: Some(crop),
        apply_orientation: false,
        output: render_core::OutputSpace::Srgb,
    };
    let process = ProcessVersion::LATEST;
    let source = MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), process)
        .expect("opens");
    let plain = render_ok(&path, &request(edits(process, 0.0)));
    let wide = DefringeControls {
        purple_amount: 20.0,
        purple_hue_min: 240.0,
        purple_hue_max: 330.0,
        green_amount: 12.0,
        green_hue_min: 80.0,
        green_hue_max: 160.0,
    };
    let mut outputs = Vec::new();
    for controls in [
        DefringeControls::OFF,
        wide,
        DefringeControls {
            green_amount: 0.0,
            purple_amount: 3.0,
            ..wide
        },
    ] {
        let look = SpatialLook::for_process(process).map(|look| look.with_defringe(controls));
        let developed =
            WorkingLinearRgb::new(dimensions, develop_with_look(&source, crop, look, None))
                .expect("crop");
        let edits = edits(process, 0.0).with_defringe(controls);
        let expected: Vec<u8> = render_reference(&developed, dimensions, edits)
            .chunks_exact(4)
            .flat_map(|rgba| [rgba[0], rgba[1], rgba[2]])
            .collect();
        let rendered = render_ok(&path, &request(edits));
        assert!(
            rendered.rgb == expected,
            "{controls:?}: differs from the spatial stage's CPU twin"
        );
        assert_eq!(
            rendered.rgb == plain.rgb,
            controls.is_default(),
            "{controls:?}: only Defringe off is the process's own bytes"
        );
        outputs.push(rendered.rgb);
    }
    // Stored settings reach the same render.
    let mut settings = DevelopSettings::default();
    let lens = &mut settings.adjustments.lens;
    lens.defringe_purple_amount = wide.purple_amount;
    lens.defringe_purple_hue_min = wide.purple_hue_min;
    lens.defringe_purple_hue_max = wide.purple_hue_max;
    lens.defringe_green_amount = wide.green_amount;
    lens.defringe_green_hue_min = wide.green_hue_min;
    lens.defringe_green_hue_max = wide.green_hue_max;
    let stored = render_ok(
        &path,
        &RenderRequest {
            crop: Some(crop),
            apply_orientation: false,
            ..RenderRequest::for_settings(&settings).expect("settings")
        },
    );
    assert!(stored.rgb == outputs[1], "settings render like edits");
    // Process 5 has no spatial stage: Defringe changes nothing.
    let v5 = |defringe| {
        render_ok(
            &path,
            &request(edits(ProcessVersion::V5, 0.0).with_defringe(defringe)),
        )
        .rgb
    };
    assert!(v5(DefringeControls::OFF) == v5(wide));
}

/// Detail ▸ Noise Reduction (#321) reaches the export through the spatial
/// stage's CPU twin, Luminance's pre-pass streamed row by row before
/// Defringe's and the stage's own rows, from edits and from stored
/// settings; at the defaults it is process 16's bytes, and process 16
/// ignores the controls.
#[test]
fn noise_reduction_reaches_the_export_spatial_stage() {
    let Some(path) = fixture(PEF) else { return };
    let crop = PixelRect::new(1200, 700, 320, 300);
    let dimensions = Dimensions::new(crop.width, crop.height).expect("dimensions");
    let request = |edits| RenderRequest {
        edits,
        long_edge: None,
        crop: Some(crop),
        apply_orientation: false,
        output: render_core::OutputSpace::Srgb,
    };
    let process = ProcessVersion::V17;
    let source = MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), process)
        .expect("opens");
    let plain = render_ok(&path, &request(edits(process, 0.0)));
    let v16 = render_ok(&path, &request(edits(ProcessVersion::V16, 0.0)));
    assert!(plain.rgb == v16.rgb, "the defaults are process 16's bytes");
    let strong = NoiseReductionControls {
        luminance: 80.0,
        luminance_detail: 30.0,
        luminance_contrast: 20.0,
        colour: 60.0,
        colour_detail: 70.0,
        colour_smoothness: 80.0,
    };
    let fringe = DefringeControls {
        purple_amount: 10.0,
        ..DefringeControls::OFF
    };
    for (controls, defringe) in [
        (strong, DefringeControls::OFF),
        (strong, fringe),
        (
            NoiseReductionControls {
                colour: 0.0,
                ..NoiseReductionControls::DEFAULT
            },
            DefringeControls::OFF,
        ),
    ] {
        let look = SpatialLook::for_process(process)
            .map(|look| look.with_noise_reduction(controls).with_defringe(defringe));
        let developed =
            WorkingLinearRgb::new(dimensions, develop_with_look(&source, crop, look, None))
                .expect("crop");
        let edits = edits(process, 0.0)
            .with_noise(controls)
            .with_defringe(defringe);
        let expected: Vec<u8> = render_reference(&developed, dimensions, edits)
            .chunks_exact(4)
            .flat_map(|rgba| [rgba[0], rgba[1], rgba[2]])
            .collect();
        let rendered = render_ok(&path, &request(edits));
        assert!(
            rendered.rgb == expected,
            "{controls:?} {defringe:?}: differs from the spatial stage's CPU twin"
        );
        assert!(rendered.rgb != plain.rgb, "{controls:?}: changes the photo");
    }
    let mut settings = DevelopSettings {
        process_version: process,
        ..DevelopSettings::default()
    };
    let detail = &mut settings.adjustments.detail;
    detail.noise_luminance = strong.luminance;
    detail.noise_luminance_detail = strong.luminance_detail;
    detail.noise_luminance_contrast = strong.luminance_contrast;
    detail.noise_color = strong.colour;
    detail.noise_color_detail = strong.colour_detail;
    detail.noise_color_smoothness = strong.colour_smoothness;
    let stored = render_ok(
        &path,
        &RenderRequest {
            crop: Some(crop),
            apply_orientation: false,
            ..RenderRequest::for_settings(&settings).expect("settings")
        },
    );
    assert!(
        stored.rgb == render_ok(&path, &request(edits(process, 0.0).with_noise(strong))).rgb,
        "settings render like edits"
    );
    let older = render_ok(
        &path,
        &request(edits(ProcessVersion::V16, 0.0).with_noise(strong)),
    );
    assert!(older.rgb == v16.rgb, "process 16 ignores the controls");
}

/// Texture and Clarity (#128) reach the export through the spatial stage's
/// CPU twin, Clarity reading the photo's base as the Develop view does,
/// from edits and from stored settings; at 0 they are process 6's own
/// bytes, and processes without a spatial stage ignore them.
#[test]
fn texture_and_clarity_reach_the_export_spatial_stage() {
    let Some(path) = fixture(PEF) else { return };
    let crop = PixelRect::new(1200, 700, 320, 300);
    let dimensions = Dimensions::new(crop.width, crop.height).expect("dimensions");
    let request = |edits| RenderRequest {
        edits,
        long_edge: None,
        crop: Some(crop),
        apply_orientation: false,
        output: render_core::OutputSpace::Srgb,
    };
    let process = ProcessVersion::LATEST;
    let source = MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), process)
        .expect("opens");
    let plain = render_ok(&path, &request(edits(process, 0.0)));
    let presence = |texture, clarity| PresenceControls {
        texture,
        clarity,
        ..PresenceControls::DEFAULT
    };
    let mut outputs = Vec::new();
    for controls in [
        PresenceControls::DEFAULT,
        presence(70.0, 0.0),
        presence(-60.0, 0.0),
        presence(0.0, 80.0),
        presence(0.0, -80.0),
        presence(45.0, 55.0),
        // Process 9's Texture ▸ Threshold and Clarity ▸ Size (#172).
        PresenceControls {
            texture_threshold: 0.0,
            ..presence(70.0, 0.0)
        },
        PresenceControls {
            texture_threshold: 100.0,
            clarity_size: 100.0,
            ..presence(45.0, 55.0)
        },
        PresenceControls {
            clarity_size: 0.0,
            ..presence(0.0, -80.0)
        },
    ] {
        let look = SpatialLook::for_edits(process, SharpeningControls::DEFAULT, controls);
        let developed =
            WorkingLinearRgb::new(dimensions, develop_with_look(&source, crop, look, None))
                .expect("crop");
        let edits = edits(process, 0.0).with_presence(controls);
        let expected: Vec<u8> = render_reference(&developed, dimensions, edits)
            .chunks_exact(4)
            .flat_map(|rgba| [rgba[0], rgba[1], rgba[2]])
            .collect();
        let rendered = render_ok(&path, &request(edits));
        assert!(
            rendered.rgb == expected,
            "{controls:?}: differs from the spatial stage's CPU twin"
        );
        assert_eq!(
            rendered.rgb == plain.rgb,
            controls.is_default(),
            "{controls:?}: only the defaults are process 6's bytes"
        );
        outputs.push(rendered.rgb);
    }
    for (detail, default) in [(6, 1), (7, 5), (8, 4)] {
        assert!(
            outputs[detail] != outputs[default],
            "{detail}: Threshold and Size move pixels"
        );
    }
    // Stored settings reach the same render.
    let mut settings = DevelopSettings::default();
    settings.adjustments.detail.texture = 45.0;
    settings.adjustments.detail.clarity = 55.0;
    settings.adjustments.detail.texture_threshold = 100.0;
    settings.adjustments.detail.clarity_size = 100.0;
    let stored = render_ok(
        &path,
        &RenderRequest {
            crop: Some(crop),
            apply_orientation: false,
            ..RenderRequest::for_settings(&settings).expect("settings")
        },
    );
    assert!(stored.rgb == outputs[7], "settings render like edits");
    // Before process 9, Threshold and Size change nothing.
    let before_nine = |controls| {
        render_ok(
            &path,
            &request(edits(ProcessVersion::V8, 0.0).with_presence(controls)),
        )
        .rgb
    };
    assert!(
        before_nine(presence(45.0, 55.0))
            == before_nine(PresenceControls {
                texture_threshold: 0.0,
                clarity_size: 100.0,
                ..presence(45.0, 55.0)
            })
    );
    // Process 5 has no spatial stage: the controls change nothing.
    let v5 = |controls| {
        render_ok(
            &path,
            &request(edits(ProcessVersion::V5, 0.0).with_presence(controls)),
        )
        .rgb
    };
    assert!(v5(PresenceControls::DEFAULT) == v5(presence(100.0, 100.0)));
}

/// Mean and largest absolute difference per channel between two renders,
/// over the area both cover after each is averaged to `cells` × `cells`
/// blocks (so a pixel of framing difference and resampling noise do not
/// count, while a missing edit does).
fn compare_coarse(a: &Rendered, b: &Rendered, cells: u32) -> (f64, f64) {
    let coarse = |rendered: &Rendered| -> Vec<[f64; 3]> {
        let (width, height) = (rendered.dimensions.width(), rendered.dimensions.height());
        let mut sums = vec![([0.0_f64; 3], 0.0_f64); (cells * cells) as usize];
        for y in 0..height {
            for x in 0..width {
                let cell = ((y * cells / height) * cells + x * cells / width) as usize;
                let start = ((y * width + x) * 3) as usize;
                for channel in 0..3 {
                    sums[cell].0[channel] += f64::from(rendered.rgb[start + channel]);
                }
                sums[cell].1 += 1.0;
            }
        }
        sums.into_iter()
            .map(|(sum, count)| sum.map(|value| value / count))
            .collect()
    };
    let (a, b) = (coarse(a), coarse(b));
    let differences: Vec<f64> = a
        .iter()
        .zip(&b)
        .flat_map(|(a, b)| (0..3).map(move |channel| (a[channel] - b[channel]).abs()))
        .collect();
    let mean = differences.iter().sum::<f64>() / differences.len() as f64;
    (mean, differences.iter().copied().fold(0.0, f64::max))
}

/// A binned render (#108, developed thumbnails) is a real render of the
/// same settings: on every fixture and for a strong edit, level and
/// keystoned, it matches the exact render at the same size within a small
/// tolerance, reads a binned plane, and is far from the unedited render.
#[test]
fn a_binned_render_matches_the_exact_render_at_thumbnail_size() {
    let _heavy = one_heavy_test_at_a_time();
    let fixtures = [
        PEF,
        "fujifilm-x-pro2-iso500-compressed.raf",
        "fujifilm-gfx-50r-iso100-compressed.raf",
    ];
    let mut strong = DevelopSettings::default();
    strong.adjustments.light.exposure_ev = 1.0;
    strong.adjustments.light.contrast = 30.0;
    strong.adjustments.color.saturation = -100.0;
    strong.adjustments.detail.texture = 40.0;
    strong.adjustments.detail.clarity = 70.0;
    strong.adjustments.white_balance = WhiteBalanceAdjustments {
        mode: WhiteBalanceMode::Custom,
        temperature_k: 3500.0,
        tint: 20.0,
    };
    // Both vignettes (#189) are placed by position, so a binned plane
    // places them where the developed one does.
    strong.adjustments.lens.vignetting = 60.0;
    strong.adjustments.lens.vignetting_x = 30.0;
    strong.adjustments.effects.vignette = -50.0;
    let mut keystoned = strong.clone();
    keystoned.adjustments.geometry = Geometry {
        perspective_vertical: -40.0,
        straighten_degrees: 3.0,
        quarter_turns: 1,
        ..Geometry::default()
    };
    for name in fixtures {
        let Some(path) = fixture(name) else { continue };
        let source = MosaicSource::for_process(
            RawDecoder.decode(&path).expect("decodes"),
            ProcessVersion::LATEST,
        )
        .expect("opens");
        let control = RenderControl::default();
        let render = |settings: &DevelopSettings, scale: SourceScale| {
            let request = RenderRequest {
                long_edge: Some(512),
                ..RenderRequest::for_settings(settings).expect("valid settings")
            };
            render_source(&source, &request, scale, &control).expect("renders")
        };
        let unedited = render(&DevelopSettings::default(), SourceScale::Binned);
        for settings in [&strong, &keystoned] {
            let exact = render(settings, SourceScale::Developed);
            let binned = render(settings, SourceScale::Binned);
            assert_eq!(exact.source_factor, 1);
            assert!(binned.source_factor > 1, "{name}: reads a binned plane");
            let (width, height) = (binned.dimensions.width(), binned.dimensions.height());
            assert!(
                width.abs_diff(exact.dimensions.width()) <= 1
                    && height.abs_diff(exact.dimensions.height()) <= 1,
                "{name}: {width}x{height} vs {:?}",
                exact.dimensions
            );
            let (mean, max) = compare_coarse(&binned, &exact, 16);
            eprintln!("{name}: binned vs exact mean {mean:.2} max {max:.2}");
            assert!(
                mean < 1.0 && max < 8.0,
                "{name}: mean {mean:.2}, max {max:.2}"
            );
            if settings == &strong {
                let (edited, _) = compare_coarse(&binned, &unedited, 16);
                assert!(edited > 10.0, "{name}: the edit shows ({edited:.2})");
            }
        }
    }
}

/// Process 7 (#92) changes only the framing of a file with an embedded
/// lens distortion profile: with profile corrections off a RAF renders
/// exactly as under process 6, on it renders the corrected picture at the
/// same size, and a file without a profile (the K10D) renders exactly as
/// under process 6 either way.
#[test]
fn process_seven_changes_only_the_framing_of_a_profiled_file() {
    let fixtures = [
        (PEF, false),
        ("fujifilm-x-pro2-iso500-compressed.raf", true),
        ("fujifilm-gfx-50r-iso100-compressed.raf", true),
    ];
    for (name, profiled) in fixtures {
        let Some(path) = fixture(name) else { continue };
        let camera = RawDecoder.decode(&path).expect("decodes");
        let render = |process: ProcessVersion, corrections: bool| {
            let source = MosaicSource::for_process(camera.clone(), process).expect("opens");
            let mut settings = DevelopSettings {
                process_version: process,
                ..DevelopSettings::default()
            };
            settings.adjustments.geometry.profile_corrections = corrections;
            let request = RenderRequest {
                long_edge: Some(384),
                ..RenderRequest::for_settings(&settings).expect("valid settings")
            };
            render_source(
                &source,
                &request,
                SourceScale::Binned,
                &RenderControl::default(),
            )
            .expect("renders")
        };
        let six = render(ProcessVersion::V6, true);
        let off = render(ProcessVersion::V7, false);
        let on = render(ProcessVersion::V7, true);
        assert_eq!(off.dimensions, six.dimensions, "{name}");
        assert!(off.rgb == six.rgb, "{name}: off renders as process 6");
        assert_eq!(on.dimensions, six.dimensions, "{name}");
        assert_eq!(on.rgb != six.rgb, profiled, "{name}: on corrects the lens");
    }
}

/// Process 8 (#174) takes the baseline exposure from each file's own
/// dynamic range setting, never from the settings: Copy Settings from a
/// DR 200 % photo (Exposure +0.3 on top of its +1 EV baseline) pasted onto
/// a DR 100 % photo gives it Exposure +0.3 and no baseline, and back. The
/// DR 200 % photo is a copy of the X-Pro2 fixture whose maker notes say so.
#[test]
fn process_eight_takes_the_baseline_from_each_files_own_metadata() {
    let name = "fujifilm-x-pro2-iso500-compressed.raf";
    let Some(path) = fixture(name) else { return };
    let mut bytes = std::fs::read(&path).expect("reads");
    raw_loader::set_development_dynamic_range(&mut bytes, 200).expect("maker notes");
    let copy = std::env::temp_dir().join(format!("render-dr200-{}-{name}", std::process::id()));
    std::fs::write(&copy, &bytes).expect("writes DR 200 % copy");
    let dr200 = RawDecoder.decode(&copy).expect("decodes");
    std::fs::remove_file(&copy).expect("removes DR 200 % copy");
    let dr100 = RawDecoder.decode(&path).expect("decodes");

    let render = |camera: &raw_loader::CameraRaw, settings: &DevelopSettings| {
        let source =
            MosaicSource::for_process(camera.clone(), settings.process_version).expect("opens");
        let request = RenderRequest {
            long_edge: Some(384),
            ..RenderRequest::for_settings(settings).expect("valid settings")
        };
        let rendered = render_source(
            &source,
            &request,
            SourceScale::Binned,
            &RenderControl::default(),
        )
        .expect("renders");
        (source.baseline_exposure().map(|b| b.ev()), rendered.rgb)
    };
    let at = |process: ProcessVersion, exposure_ev: f32| {
        let mut settings = DevelopSettings {
            process_version: process,
            ..DevelopSettings::default()
        };
        settings.adjustments.light.exposure_ev = exposure_ev;
        settings
    };
    let mean = |rgb: &[u8]| rgb.iter().map(|&c| f64::from(c)).sum::<f64>() / rgb.len() as f64;

    // Copy from the DR 200 % photo, paste onto a DR 100 % photo (and the
    // reverse): each keeps its own process and gains the pasted Exposure.
    let source_settings = at(ProcessVersion::V8, 0.3);
    let transfer = develop_settings::SettingsTransfer::new(
        source_settings.adjustments.clone(),
        develop_settings::SettingsTransfer::default_sections(),
    );
    let pasted = |target: DevelopSettings| DevelopSettings {
        adjustments: transfer.apply_to(&target.adjustments),
        ..target
    };
    let onto_dr100 = pasted(at(ProcessVersion::V8, 0.0));
    assert_eq!(onto_dr100, at(ProcessVersion::V8, 0.3));
    let (baseline, dr100_pasted) = render(&dr100, &onto_dr100);
    assert_eq!(baseline, None, "DR 100 %: no baseline");
    assert!(
        dr100_pasted == render(&dr100, &at(ProcessVersion::V7, 0.3)).1,
        "DR 100 % renders as under process 7"
    );
    let (baseline, dr200_source) = render(&dr200, &source_settings);
    assert_eq!(baseline, Some(1.0), "DR 200 %: +1 EV");
    // The baseline is the file's: the same settings render the DR 200 %
    // copy about one stop brighter than the DR 100 % original, and under
    // process 7 exactly as it.
    assert!(mean(&dr200_source) > mean(&dr100_pasted) + 20.0);
    assert!(render(&dr200, &at(ProcessVersion::V7, 0.3)).1 == dr100_pasted);
    // Pasting onto a DR 200 % photo of process 7 keeps process 7 and no
    // baseline, until Update to Current Process.
    let onto_older = pasted(at(ProcessVersion::V7, -0.5));
    assert_eq!(onto_older.process_version, ProcessVersion::V7);
    let (baseline, _) = render(&dr200, &onto_older);
    assert_eq!(baseline, None, "process 7: no baseline");
}

/// A source decoded under another process cannot render the request.
#[test]
fn render_source_checks_the_process() {
    let Some(path) = fixture(PEF) else { return };
    let source = MosaicSource::for_process(
        RawDecoder.decode(&path).expect("decodes"),
        ProcessVersion::LATEST,
    )
    .expect("opens");
    let request = RenderRequest {
        edits: edits(ProcessVersion::ALL[0], 0.0),
        long_edge: Some(64),
        ..RenderRequest::default()
    };
    let result = render_source(
        &source,
        &request,
        SourceScale::Binned,
        &RenderControl::default(),
    );
    assert!(matches!(result, Err(RenderError::SourceProcess)));
}

/// A JPEG XL ProRAW's source is decoded for its process (#290): tone-mapped
/// up to process 14, scene-linear from 15. A source decoded one way cannot
/// render a request of the other, so a cached frame is never reused across
/// them, and the scene-linear render is darker in its mid-tones.
#[test]
fn a_jpeg_xl_source_renders_only_its_own_decoding() {
    let path = std::env::temp_dir().join(format!("render-core-jxl-{}.dng", std::process::id()));
    std::fs::write(
        &path,
        raw_loader::samples::JpegXlLinearRawDng::tiles().to_bytes(),
    )
    .expect("write");
    let camera = RawDecoder.decode(&path).expect("decodes");
    std::fs::remove_file(&path).expect("cleanup");
    let request = |process| RenderRequest {
        edits: edits(process, 0.0),
        long_edge: Some(100),
        ..RenderRequest::default()
    };
    let source = |process| {
        MosaicSource::with_options(camera.clone(), source_options(&request(process).edits))
            .expect("opens")
    };
    let render = |source: &MosaicSource, process| {
        render_source(
            source,
            &request(process),
            SourceScale::Developed,
            &RenderControl::default(),
        )
    };
    let (fourteen, fifteen) = (source(ProcessVersion::V14), source(ProcessVersion::V15));
    assert!(matches!(
        render(&fourteen, ProcessVersion::V15),
        Err(RenderError::SourceProcess)
    ));
    assert!(matches!(
        render(&fifteen, ProcessVersion::V14),
        Err(RenderError::SourceProcess)
    ));
    let mean = |rendered: &Rendered| {
        rendered
            .rgb
            .iter()
            .map(|&value| f64::from(value))
            .sum::<f64>()
            / rendered.rgb.len() as f64
    };
    let tone_mapped = render(&fourteen, ProcessVersion::V14).expect("renders");
    let linear = render(&fifteen, ProcessVersion::V15).expect("renders");
    assert_eq!(tone_mapped.dimensions, linear.dimensions);
    assert!(
        mean(&linear) + 10.0 < mean(&tone_mapped),
        "{} against {}",
        mean(&linear),
        mean(&tone_mapped)
    );
}

/// From process 16 a CRW, whose EXIF records no ISO, is denoised by the
/// ISO in its CIFF maker data (#288). Process 15 keeps its base-ISO render,
/// and a source opened for one process cannot render the other.
#[test]
fn a_crw_is_denoised_by_its_ciff_iso_from_process_sixteen() {
    let Some(path) = fixture("canon-eos-10d.crw") else {
        return;
    };
    let camera = RawDecoder.decode(&path).expect("decodes");
    assert_eq!(camera.metadata().iso, None);
    assert_eq!(camera.metadata().maker_note_iso, Some(200));
    let request = |process| RenderRequest {
        edits: edits(process, 0.0),
        long_edge: Some(400),
        ..RenderRequest::default()
    };
    let source = |process| {
        MosaicSource::with_options(camera.clone(), source_options(&request(process).edits))
            .expect("opens")
    };
    let render = |source: &MosaicSource, process| {
        render_source(
            source,
            &request(process),
            SourceScale::Developed,
            &RenderControl::default(),
        )
    };
    let (fourteen, fifteen, sixteen) = (
        source(ProcessVersion::V14),
        source(ProcessVersion::V15),
        source(ProcessVersion::V16),
    );
    assert_eq!(fifteen.metadata().iso, None);
    assert_eq!(sixteen.metadata().iso, Some(200));
    assert!(matches!(
        render(&fifteen, ProcessVersion::V16),
        Err(RenderError::SourceProcess)
    ));
    assert!(matches!(
        render(&sixteen, ProcessVersion::V15),
        Err(RenderError::SourceProcess)
    ));
    let base = render(&fourteen, ProcessVersion::V14).expect("renders");
    let fifteen = render(&fifteen, ProcessVersion::V15).expect("renders");
    let sixteen = render(&sixteen, ProcessVersion::V16).expect("renders");
    assert_eq!(
        base.rgb, fifteen.rgb,
        "process 15 keeps the base-ISO render"
    );
    assert_eq!(fifteen.dimensions, sixteen.dimensions);
    assert_ne!(fifteen.rgb, sixteen.rgb, "process 16 denoises by ISO 200");
}

/// From process 12 Profile corrections also choose the source: the lateral
/// chromatic aberration correction is applied to the mosaic (#167). A
/// source opened with it cannot render a request with Profile corrections
/// off, and with them off process 12 renders exactly as process 11.
#[test]
fn profile_corrections_choose_the_source_from_process_twelve() {
    let _heavy = one_heavy_test_at_a_time();
    let Some(path) = fixture("fujifilm-x-pro2-iso500-compressed.raf") else {
        return;
    };
    let camera = RawDecoder.decode(&path).expect("decodes");
    let request = |process, profile_corrections| {
        let mut edits = edits(process, 0.0);
        edits.geometry.profile_corrections = profile_corrections;
        RenderRequest {
            edits,
            long_edge: Some(600),
            ..RenderRequest::default()
        }
    };
    let render = |source: &MosaicSource, request: &RenderRequest| {
        render_source(
            source,
            request,
            SourceScale::Developed,
            &RenderControl::default(),
        )
    };
    let twelve = MosaicSource::with_options(
        camera.clone(),
        source_options(&request(ProcessVersion::V12, true).edits),
    )
    .expect("opens");
    assert!(twelve.corrects_chromatic_aberration());
    assert!(matches!(
        render(&twelve, &request(ProcessVersion::V12, false)),
        Err(RenderError::SourceProcess)
    ));
    let corrected = render(&twelve, &request(ProcessVersion::V12, true)).expect("renders");
    let off = MosaicSource::with_options(
        camera.clone(),
        source_options(&request(ProcessVersion::V12, false).edits),
    )
    .expect("opens");
    assert!(!off.corrects_chromatic_aberration());
    let uncorrected = render(&off, &request(ProcessVersion::V12, false)).expect("renders");
    let eleven = MosaicSource::for_process(camera, ProcessVersion::V11).expect("opens");
    let reference = render(&eleven, &request(ProcessVersion::V11, false)).expect("renders");
    assert_eq!(
        uncorrected.rgb, reference.rgb,
        "process 12 without the profile"
    );
    let with_distortion = render(&eleven, &request(ProcessVersion::V11, true)).expect("renders");
    assert_eq!(corrected.dimensions, with_distortion.dimensions);
    assert_ne!(corrected.rgb, with_distortion.rgb, "the correction shows");
}

/// Spots (#131) change the render inside themselves only, on the exact and
/// the binned plane alike, and the automatic source is deterministic.
#[test]
fn spots_heal_only_inside_themselves() {
    let Some(path) = fixture(PEF) else { return };
    let source = MosaicSource::for_process(
        RawDecoder.decode(&path).expect("decodes"),
        ProcessVersion::LATEST,
    )
    .expect("opens");
    let heal = develop_settings::Spot {
        mode: develop_settings::SpotMode::Heal,
        x: 0.4,
        y: 0.4,
        source_x: 0.55,
        source_y: 0.45,
        radius: 0.02,
        feather: 0.3,
        opacity: 1.0,
    };
    let clone = develop_settings::Spot {
        mode: develop_settings::SpotMode::Clone,
        x: 0.7,
        y: 0.6,
        source_x: 0.3,
        source_y: 0.7,
        ..heal
    };
    let mut settings = DevelopSettings::default();
    let plain_render = |settings: &DevelopSettings, scale| {
        let request = RenderRequest {
            long_edge: Some(800),
            apply_orientation: false,
            ..RenderRequest::for_settings(settings).expect("valid settings")
        };
        render_source(&source, &request, scale, &RenderControl::default()).expect("renders")
    };
    let plain = plain_render(&settings, SourceScale::Developed);
    settings.adjustments.spots = vec![heal, clone];
    for scale in [SourceScale::Developed, SourceScale::Binned] {
        let spotted = plain_render(&settings, scale);
        let reference = if matches!(scale, SourceScale::Developed) {
            plain.clone()
        } else {
            let mut unspotted = settings.clone();
            unspotted.adjustments.spots.clear();
            plain_render(&unspotted, scale)
        };
        assert_eq!(spotted.dimensions, reference.dimensions);
        let (width, height) = (spotted.dimensions.width(), spotted.dimensions.height());
        let long = f64::from(width.max(height));
        let (mut outside, mut inside) = (0_u64, [0.0_f64; 2]);
        for y in 0..height {
            for x in 0..width {
                let at = ((y * width + x) * 3) as usize;
                let a = &spotted.rgb[at..at + 3];
                let b = &reference.rgb[at..at + 3];
                let difference: f64 = a
                    .iter()
                    .zip(b)
                    .map(|(a, b)| f64::from(a.abs_diff(*b)))
                    .sum();
                for (index, spot) in [heal, clone].iter().enumerate() {
                    let dx = (f64::from(x) + 0.5) - f64::from(spot.x) * f64::from(width);
                    let dy = (f64::from(y) + 0.5) - f64::from(spot.y) * f64::from(height);
                    let distance = dx.hypot(dy);
                    let radius = f64::from(spot.radius) * long;
                    if distance < radius * 0.5 {
                        inside[index] += difference;
                    }
                }
                let far = [heal, clone].iter().all(|spot| {
                    let dx = (f64::from(x) + 0.5) - f64::from(spot.x) * f64::from(width);
                    let dy = (f64::from(y) + 0.5) - f64::from(spot.y) * f64::from(height);
                    dx.hypot(dy) > f64::from(spot.radius) * long + 6.0
                });
                if far && difference > 0.0 {
                    outside += 1;
                }
            }
        }
        assert_eq!(outside, 0, "{scale:?}: pixels changed outside the spots");
        assert!(
            inside.iter().all(|&changed| changed > 0.0),
            "{scale:?}: both spots change their insides ({inside:?})"
        );
    }

    let first = render_core::auto_source(&source, heal).expect("searches");
    let again = render_core::auto_source(&source, heal).expect("searches");
    assert_eq!(first, again, "the automatic source is deterministic");
    let (x, y) = first.expect("a source fits");
    assert!((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y));
    let away = f64::from(x - heal.x).hypot(f64::from(y - heal.y) * 2.0 / 3.0);
    assert!(
        away > f64::from(heal.radius) * 1.5,
        "the source is off the spot ({x}, {y})"
    );
}

/// A LUT (#81) reaches the export's final pass exactly as the viewport's
/// CPU reference applies it, for each input encoding and strength; a
/// channel swap in display values swaps the export's channels; strength 0
/// and a LUT whose file is missing are the bytes without a LUT.
#[test]
fn a_lut_reaches_the_export_final_pass() {
    use develop_settings::{LutAdjustments, LutInput, luts};
    use image_domain::Lut3d;
    let Some(path) = fixture(PEF) else { return };
    let crop = PixelRect::new(1200, 700, 320, 300);
    let process = ProcessVersion::LATEST;
    let source = MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), process)
        .expect("opens");
    let dimensions = Dimensions::new(crop.width, crop.height).expect("dimensions");
    let developed = WorkingLinearRgb::new(
        dimensions,
        develop_with_spatial(&source, crop, process, None),
    )
    .expect("crop");
    let dir = std::env::temp_dir().join(format!("render-core-lut-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let cube = dir.join("swap.cube");
    std::fs::write(
        &cube,
        Lut3d::from_fn(9, |[r, g, b]| [b, r, g])
            .expect("swap")
            .to_cube(),
    )
    .expect("cube");
    let (id, _) = luts::load_file(&cube).expect("loads");
    let request = |lut: LutAdjustments| {
        let mut settings = DevelopSettings::default();
        settings.adjustments.light.contrast = 20.0;
        settings.adjustments.lut = lut;
        RenderRequest {
            crop: Some(crop),
            apply_orientation: false,
            ..RenderRequest::for_settings(&settings).expect("settings")
        }
    };
    let plain = render_ok(&path, &request(LutAdjustments::default()));
    for input in LutInput::ALL {
        for strength in [100.0, 40.0] {
            let request = request(LutAdjustments {
                strength,
                ..LutAdjustments::with_lut(&id, "Swap", input)
            });
            assert!(request.edits.lut.is_some(), "{input:?} resolves");
            let expected: Vec<u8> = render_reference(&developed, dimensions, request.edits)
                .chunks_exact(4)
                .flat_map(|rgba| [rgba[0], rgba[1], rgba[2]])
                .collect();
            let rendered = render_ok(&path, &request);
            assert!(
                rendered.rgb == expected,
                "{input:?} at {strength} %: differs from render_reference"
            );
            assert!(
                rendered.rgb != plain.rgb,
                "{input:?} at {strength} % changes it"
            );
        }
    }
    let swapped = render_ok(
        &path,
        &request(LutAdjustments::with_lut(&id, "Swap", LutInput::Display)),
    );
    for (plain, swapped) in plain.rgb.chunks_exact(3).zip(swapped.rgb.chunks_exact(3)) {
        let want = [plain[2], plain[0], plain[1]];
        for (have, want) in swapped.iter().zip(want) {
            assert!(have.abs_diff(want) <= 1, "{swapped:?} vs {want:?}");
        }
    }
    let none = render_ok(
        &path,
        &request(LutAdjustments {
            strength: 0.0,
            ..LutAdjustments::with_lut(&id, "Swap", LutInput::FLog2)
        }),
    );
    assert!(none.rgb == plain.rgb, "strength 0 is no LUT");
    let missing = request(LutAdjustments::with_lut(
        "0".repeat(64),
        "Gone",
        LutInput::Display,
    ));
    assert!(missing.edits.lut.is_none());
    assert!(
        render_ok(&path, &missing).rgb == plain.rgb,
        "a missing LUT is none"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Settings with both vignettes (#189) on, off their default shapes.
fn vignetted(geometry: Geometry) -> DevelopSettings {
    let mut settings = DevelopSettings::default();
    settings.adjustments.geometry = geometry;
    settings.adjustments.light.exposure_ev = 0.5;
    settings.adjustments.lens.vignetting = 70.0;
    settings.adjustments.lens.vignetting_hardness = 30.0;
    settings.adjustments.lens.vignetting_roundness = 40.0;
    settings.adjustments.lens.vignetting_x = 25.0;
    settings.adjustments.lens.vignetting_y = -15.0;
    settings.adjustments.effects.vignette = -45.0;
    settings.adjustments.effects.vignette_midpoint = 20.0;
    settings.adjustments.effects.vignette_highlights = 40.0;
    settings
}

/// Process 10 (#189) at its defaults renders exactly as process 9, level
/// and straightened, on a file with a lens profile and one without.
#[test]
fn process_ten_at_zero_renders_exactly_as_process_nine() {
    let _heavy = one_heavy_test_at_a_time();
    for name in [PEF, "fujifilm-gfx-50r-iso100-compressed.raf"] {
        let Some(path) = fixture(name) else { continue };
        for geometry in [
            Geometry::default(),
            Geometry {
                straighten_degrees: 4.0,
                crop: Some(CropRect::new(0.1, 0.1, 0.8, 0.8)),
                ..Geometry::default()
            },
        ] {
            let render = |process: ProcessVersion| {
                let mut settings = DevelopSettings {
                    process_version: process,
                    ..DevelopSettings::default()
                };
                settings.adjustments.geometry = geometry;
                settings.adjustments.light.contrast = 20.0;
                // Shape controls without an amount are no correction.
                settings.adjustments.lens.vignetting_hardness = 80.0;
                settings.adjustments.effects.vignette_feather = 10.0;
                render_ok(
                    &path,
                    &RenderRequest {
                        long_edge: Some(900),
                        ..RenderRequest::for_settings(&settings).expect("settings")
                    },
                )
                .rgb
            };
            assert!(
                render(ProcessVersion::V10) == render(ProcessVersion::V9),
                "{name} {geometry:?}"
            );
        }
    }
}

/// Process 11 (#176) renders exactly as process 10 at base ISO, and
/// sharpens the ISO 500 X-Pro2 differently.
#[test]
fn process_eleven_renders_as_process_ten_at_base_iso_only() {
    let _heavy = one_heavy_test_at_a_time();
    for (name, base_iso) in [
        (PEF, true),
        ("fujifilm-gfx-50r-iso100-compressed.raf", true),
        ("fujifilm-x-pro2-iso500-compressed.raf", false),
    ] {
        let Some(path) = fixture(name) else { continue };
        let render = |process: ProcessVersion| {
            let mut settings = DevelopSettings {
                process_version: process,
                ..DevelopSettings::default()
            };
            settings.adjustments.light.contrast = 20.0;
            settings.adjustments.detail.texture = 30.0;
            render_ok(
                &path,
                &RenderRequest {
                    long_edge: Some(1200),
                    ..RenderRequest::for_settings(&settings).expect("settings")
                },
            )
            .rgb
        };
        let (ten, eleven) = (render(ProcessVersion::V10), render(ProcessVersion::V11));
        assert_eq!(ten == eleven, base_iso, "{name}");
    }
}

/// A 1:1 crop with both vignettes (#189) is the CPU twin's final pass at
/// each pixel's developed-frame point (the lens correction) and frame
/// point (the post-crop vignette), exactly, and a crop of the output shows
/// the same pixels as a larger render there.
#[test]
fn vignettes_at_one_to_one_equal_the_cpu_twin_and_follow_the_frame() {
    use viewport_renderer::{PixelAt, final_pass_at_rgb8};
    let Some(path) = fixture(PEF) else { return };
    let settings = vignetted(Geometry::default());
    let process = settings.process_version;
    let source = MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), process)
        .expect("opens");
    let stored = source.developed_dimensions();
    let crop = PixelRect::new(40, 30, 360, 240);
    let developed = develop_with_spatial(&source, crop, process, None);
    let request = |crop| RenderRequest {
        crop: Some(crop),
        apply_orientation: false,
        ..RenderRequest::for_settings(&settings).expect("settings")
    };
    let rendered = render_ok(&path, &request(crop));
    let final_pass = develop_pyramid::StageParams::from_edits(request(crop).edits).final_pass;
    let (width, height) = (f64::from(stored.width()), f64::from(stored.height()));
    let vignettes = final_pass.vignettes(
        (width, height),
        Orientation::NORMAL,
        Some([0.0, 0.0, width, height]),
        source.metadata().grain_seed(),
    );
    assert!(vignettes.lens.is_some() && vignettes.post_crop.is_some());
    let tone = final_pass.tone.prepare();
    let expected: Vec<u8> = developed
        .iter()
        .enumerate()
        .flat_map(|(index, linear)| {
            let point = (
                f64::from(crop.x) + (index % crop.width as usize) as f64 + 0.5,
                f64::from(crop.y) + (index / crop.width as usize) as f64 + 0.5,
            );
            final_pass_at_rgb8(
                *linear,
                final_pass.exposure_scale,
                &tone,
                final_pass.tone_curve,
                final_pass
                    .lut
                    .and_then(|lut| lut.prepare(final_pass.tone_curve))
                    .as_ref(),
                None,
                None,
                &vignettes,
                PixelAt {
                    stored: Some(point),
                    frame: point,
                },
                None,
                None,
            )
        })
        .collect();
    assert!(
        rendered.rgb == expected,
        "render-core differs from the twin"
    );
    let plain = {
        let mut settings = settings.clone();
        settings.adjustments.lens = Default::default();
        settings.adjustments.effects = Default::default();
        render_ok(
            &path,
            &RenderRequest {
                crop: Some(crop),
                apply_orientation: false,
                ..RenderRequest::for_settings(&settings).expect("settings")
            },
        )
    };
    assert!(plain.rgb != rendered.rgb, "the vignettes show");

    // A window of it, rendered on its own, is the same pixels.
    let window = PixelRect::new(crop.x + 50, crop.y + 20, 120, 90);
    let inner = render_ok(&path, &request(window));
    for y in 0..window.height as usize {
        let from = ((y + 20) * crop.width as usize + 50) * 3;
        let at = y * window.width as usize * 3;
        let row = window.width as usize * 3;
        assert!(
            inner.rgb[at..at + row] == rendered.rgb[from..from + row],
            "row {y}"
        );
    }
}

/// Film grain (#265): a 1:1 crop is the CPU twin's final pass with the
/// grain planned for one stored pixel per output pixel, which is the plan
/// the Develop view's 1:1 uses too, so 1:1 shows the export's grain. The
/// grain is anchored in the developed frame (a window shows the same
/// pixels), is the same in every process (it comes from the raw's
/// content), and an Amount of 0 is exactly no grain whatever Size and
/// Roughness say.
#[test]
fn grain_at_one_to_one_equals_the_cpu_twin_and_is_anchored() {
    use viewport_renderer::{PixelAt, final_pass_at_rgb8};
    let Some(path) = fixture(PEF) else { return };
    let mut settings = DevelopSettings::default();
    settings.adjustments.light.exposure_ev = 0.5;
    settings.adjustments.effects.grain_amount = 60.0;
    settings.adjustments.effects.grain_size = 40.0;
    settings.adjustments.effects.grain_roughness = 70.0;
    let process = settings.process_version;
    let source = MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), process)
        .expect("opens");
    let stored = source.developed_dimensions();
    let crop = PixelRect::new(40, 30, 360, 240);
    let developed = develop_with_spatial(&source, crop, process, None);
    let request = |settings: &DevelopSettings, crop| RenderRequest {
        crop: Some(crop),
        apply_orientation: false,
        ..RenderRequest::for_settings(settings).expect("settings")
    };
    let rendered = render_ok(&path, &request(&settings, crop));
    let final_pass =
        develop_pyramid::StageParams::from_edits(request(&settings, crop).edits).final_pass;
    let (width, height) = (f64::from(stored.width()), f64::from(stored.height()));
    let seed = source.metadata().grain_seed();
    let vignettes = final_pass.vignettes(
        (width, height),
        Orientation::NORMAL,
        Some([0.0, 0.0, width, height]),
        seed,
    );
    let grain = vignettes.grain_plan(1.0).expect("grain");
    let tone = final_pass.tone.prepare();
    let expected: Vec<u8> = developed
        .iter()
        .enumerate()
        .flat_map(|(index, linear)| {
            let point = (
                f64::from(crop.x) + (index % crop.width as usize) as f64 + 0.5,
                f64::from(crop.y) + (index / crop.width as usize) as f64 + 0.5,
            );
            final_pass_at_rgb8(
                *linear,
                final_pass.exposure_scale,
                &tone,
                final_pass.tone_curve,
                final_pass
                    .lut
                    .and_then(|lut| lut.prepare(final_pass.tone_curve))
                    .as_ref(),
                None,
                None,
                &vignettes,
                PixelAt {
                    stored: Some(point),
                    frame: point,
                },
                None,
                Some(&grain),
            )
        })
        .collect();
    assert!(
        rendered.rgb == expected,
        "render-core differs from the twin"
    );

    // Without grain, and with Size and Roughness but no Amount: the same
    // pixels, and different from the grained ones by about the grain.
    let mut plain = settings.clone();
    plain.adjustments.effects = Default::default();
    let plain = render_ok(&path, &request(&plain, crop));
    let mut no_amount = settings.clone();
    no_amount.adjustments.effects.grain_amount = 0.0;
    assert!(render_ok(&path, &request(&no_amount, crop)).rgb == plain.rgb);
    let differences: Vec<f64> = rendered
        .rgb
        .iter()
        .zip(&plain.rgb)
        .map(|(a, b)| f64::from(*a) - f64::from(*b))
        .collect();
    let rms = (differences.iter().map(|d| d * d).sum::<f64>() / differences.len() as f64).sqrt();
    assert!((2.0..20.0).contains(&rms), "grain RMS {rms} levels");

    // A window of it, rendered on its own, is the same pixels.
    let window = PixelRect::new(crop.x + 50, crop.y + 20, 120, 90);
    let inner = render_ok(&path, &request(&settings, window));
    for y in 0..window.height as usize {
        let from = ((y + 20) * crop.width as usize + 50) * 3;
        let at = y * window.width as usize * 3;
        let row = window.width as usize * 3;
        assert!(
            inner.rgb[at..at + row] == rendered.rgb[from..from + row],
            "row {y}"
        );
    }

    // The seed is the raw's content: the same on every decode.
    let again = MosaicSource::for_process(RawDecoder.decode(&path).expect("decodes"), process)
        .expect("opens");
    assert_eq!(again.metadata().grain_seed(), seed);
}

/// Grain at a reduced export size is the 1:1 grain filtered for the larger
/// pixels: weaker (about the RMS of the 1:1 grain averaged over each
/// output pixel), never stronger, and still there.
#[test]
fn grain_is_resolution_aware_in_reduced_exports() {
    let Some(path) = fixture(PEF) else { return };
    let mut settings = DevelopSettings::default();
    settings.adjustments.light.exposure_ev = 0.5;
    let rms_at = |settings: &DevelopSettings, long_edge| {
        let render = |amount| {
            let mut settings = settings.clone();
            settings.adjustments.effects.grain_amount = amount;
            render_ok(
                &path,
                &RenderRequest {
                    long_edge,
                    ..RenderRequest::for_settings(&settings).expect("settings")
                },
            )
            .rgb
        };
        let (grained, plain) = (render(80.0), render(0.0));
        let sum: f64 = grained
            .iter()
            .zip(&plain)
            .map(|(a, b)| (f64::from(*a) - f64::from(*b)).powi(2))
            .sum();
        (sum / grained.len() as f64).sqrt()
    };
    let full = rms_at(&settings, None);
    let half = rms_at(&settings, Some(1936));
    let small = rms_at(&settings, Some(600));
    assert!(full > half && half > small, "{full} {half} {small}");
    assert!(small > 0.3, "the grain still shows at 600 px: {small}");
}

/// Lens ▸ Vignetting (#189) brightens the corners of the K10D, which has
/// no lens profile, and of the GFX on top of its embedded profile, by
/// about the stops it says, and leaves the centre alone. The falloff is
/// measured on rendered pixels, decoded back to linear light, before and
/// after.
#[test]
fn lens_vignetting_lifts_the_measured_corner_falloff() {
    let _heavy = one_heavy_test_at_a_time();
    let srgb_to_linear = |code: u8| {
        let value = f64::from(code) / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    // Mean luminance of the centre and of the four corners (each square a
    // twentieth of the long edge), in linear light.
    let patches = |rendered: &Rendered| -> (f64, f64) {
        let (width, height) = (rendered.dimensions.width(), rendered.dimensions.height());
        let side = width.max(height) / 20;
        let mean = |x0: u32, y0: u32| {
            let mut sum = 0.0;
            for y in y0..y0 + side {
                for x in x0..x0 + side {
                    let at = ((y * width + x) * 3) as usize;
                    let rgb = [0, 1, 2].map(|channel| srgb_to_linear(rendered.rgb[at + channel]));
                    sum += 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
                }
            }
            sum / f64::from(side * side)
        };
        let corners = [
            (0, 0),
            (width - side, 0),
            (0, height - side),
            (width - side, height - side),
        ]
        .map(|(x, y)| mean(x, y));
        (
            mean((width - side) / 2, (height - side) / 2),
            corners.iter().sum::<f64>() / 4.0,
        )
    };
    for name in [PEF, "fujifilm-gfx-50r-iso100-compressed.raf"] {
        let Some(path) = fixture(name) else { continue };
        let render = |profile: bool, amount: f32| {
            // The pixel-based EV bounds depend on the output colour pipeline.
            let mut settings = DevelopSettings {
                process_version: ProcessVersion::V18,
                ..Default::default()
            };
            settings.adjustments.geometry.profile_corrections = profile;
            settings.adjustments.lens.vignetting = amount;
            render_ok(
                &path,
                &RenderRequest {
                    long_edge: Some(800),
                    ..RenderRequest::for_settings(&settings).expect("settings")
                },
            )
        };
        let falloff = |rendered: &Rendered| {
            let (centre, corners) = patches(rendered);
            ((corners / centre).log2(), centre)
        };
        let (raw, _) = falloff(&render(false, 0.0));
        let (profiled, centre) = falloff(&render(true, 0.0));
        let (lifted, lifted_centre) = falloff(&render(true, 50.0));
        let (darkened, _) = falloff(&render(true, -50.0));
        eprintln!(
            "{name}: corners vs centre {raw:+.2} EV without the profile, {profiled:+.2} EV \
             with it, {lifted:+.2} EV with Vignetting +50, {darkened:+.2} EV with -50"
        );
        assert!(
            (lifted_centre / centre).log2().abs() < 0.02,
            "{name}: the centre stays"
        );
        // +50 is +1 EV at the corners in scene-linear light; the tone
        // curve passes most of it.
        assert!(
            (0.4..1.2).contains(&(lifted - profiled)),
            "{name}: +{:.2} EV",
            lifted - profiled
        );
        assert!(
            (0.4..1.2).contains(&(profiled - darkened)),
            "{name}: -{:.2} EV",
            profiled - darkened
        );
        if name == PEF {
            assert_eq!(raw, profiled, "the K10D has no profile");
        } else {
            assert!(
                profiled > raw + 0.05,
                "{name}: the profile lifts the corners"
            );
        }
    }
}

/// A straightened render with both vignettes (#189) places them through
/// the framing map: the lens correction at each output pixel's
/// developed-frame point, the post-crop vignette at its framed point.
#[test]
fn a_straightened_render_places_the_vignettes_through_the_framing_map() {
    let Some(path) = fixture(PEF) else { return };
    let geometry = Geometry {
        crop: Some(CropRect::new(0.15, 0.1, 0.7, 0.8)),
        straighten_degrees: -6.0,
        ..Geometry::default()
    };
    let settings = vignetted(geometry);
    let window = PixelRect::new(0, 0, 260, 180);
    renders_sample_the_framing_map_of(&settings, window);
    renders_sample_the_framing_map_of(&settings, PixelRect::new(900, 700, 200, 160));
    let request = RenderRequest {
        crop: Some(window),
        ..RenderRequest::for_settings(&settings).expect("settings")
    };
    let rendered = render_ok(&path, &request);
    let plain = {
        let mut settings = settings.clone();
        settings.adjustments.lens = Default::default();
        settings.adjustments.effects = Default::default();
        render_ok(
            &path,
            &RenderRequest {
                crop: Some(window),
                ..RenderRequest::for_settings(&settings).expect("settings")
            },
        )
    };
    // The window is the frame's top-left corner, where both vignettes are
    // strong: the lens correction lifts it, the post-crop vignette darkens
    // it more, and the two do not cancel.
    let mean = |rendered: &Rendered, x0: u32, y0: u32| {
        let mut sum = 0.0;
        for y in y0..y0 + 20 {
            for x in x0..x0 + 20 {
                let at = ((y * window.width + x) * 3) as usize;
                sum += f64::from(rendered.rgb[at + 1]);
            }
        }
        sum / 400.0
    };
    let only = |lens: bool| {
        let mut settings = settings.clone();
        if lens {
            settings.adjustments.effects = Default::default();
        } else {
            settings.adjustments.lens = Default::default();
        }
        render_ok(
            &path,
            &RenderRequest {
                crop: Some(window),
                ..RenderRequest::for_settings(&settings).expect("settings")
            },
        )
    };
    let lens = only(true);
    let post_crop = only(false);
    let corner = [&plain, &lens, &post_crop, &rendered].map(|r| mean(r, 0, 0));
    eprintln!("straightened corner {corner:?} (plain, lens, post-crop, both)");
    assert!(
        corner[1] > corner[0] + 3.0,
        "the lens correction lifts the corner"
    );
    assert!(
        corner[2] < corner[0] - 3.0,
        "the post-crop vignette darkens it"
    );
    assert!(corner[3] < corner[1] - 3.0, "and darkens the lifted one");
    // A window further in, rendered on its own, is the same pixels.
    let sub = PixelRect::new(60, 40, 100, 80);
    let inner_render = render_ok(
        &path,
        &RenderRequest {
            crop: Some(sub),
            ..RenderRequest::for_settings(&settings).expect("settings")
        },
    );
    let mut worst = 0_u8;
    for y in 0..sub.height {
        for x in 0..sub.width {
            let at = ((y * sub.width + x) * 3) as usize;
            let from = (((y + sub.y) * window.width + x + sub.x) * 3) as usize;
            for channel in 0..3 {
                worst = worst
                    .max(inner_render.rgb[at + channel].abs_diff(rendered.rgb[from + channel]));
            }
        }
    }
    assert!(worst <= 1, "a straightened window differs by {worst}");
}

/// Without a chosen profile, process 14 renders a LinearRaw DNG through the
/// profile its IFD0 embeds (#284): Apple's matrices and ProfileToneCurve.
/// Process 13 renders it without one, as before, and a file that embeds
/// none (the PEF) has none to bind. *None* chosen (#293) binds no profile:
/// Lysarkiv's own colour, though the gain table map still applies, so not
/// process 13's render.
#[test]
fn process_fourteen_binds_the_profile_a_dng_embeds() {
    let Some(proraw) = fixture("apple-iphone-16-pro-max-proraw.dng") else {
        return;
    };
    let Some(pef) = fixture(PEF) else {
        return;
    };
    for process in [ProcessVersion::V13, ProcessVersion::V14] {
        let edits = edits(process, 0.0);
        assert_eq!(edits.profile, None);
        let camera = RawDecoder.decode(&proraw).expect("decodes");
        let embedded = camera.metadata().embedded_profile.expect("embeds one");
        assert_eq!(embedded.profile().name(), "Apple Embedded Color Profile");
        assert!(embedded.profile().parts().tone_curve.is_some());
        let source =
            MosaicSource::with_options(camera, source_options(&edits)).expect("ProRAW source");
        let stage = render_core::profile_stage(&source, &edits);
        match process {
            ProcessVersion::V14 => {
                let stage = stage.expect("binds the embedded profile");
                assert_eq!(stage.profile, embedded);
                assert_eq!(stage.gain, 1.0);
            }
            _ => assert_eq!(stage, None, "{process}"),
        }
        let none = edits.with_embedded_profile(false);
        assert_eq!(
            render_core::profile_stage(&source, &none),
            None,
            "{process}"
        );
        let camera = RawDecoder.decode(&pef).expect("decodes");
        assert!(camera.metadata().embedded_profile.is_none());
        let source = MosaicSource::with_options(camera, source_options(&edits)).expect("source");
        assert_eq!(render_core::profile_stage(&source, &edits), None);
    }
}

fn display_mean(rendered: &Rendered) -> f64 {
    rendered
        .rgb
        .iter()
        .map(|&value| f64::from(value))
        .sum::<f64>()
        / rendered.rgb.len() as f64
}

#[test]
fn exposure_plus_one_is_brighter_and_never_darker_per_pixel() {
    let _guard = one_heavy_test_at_a_time();
    for name in [PEF, XTRANS] {
        let Some(path) = fixture(name) else { continue };
        let base = RenderRequest {
            long_edge: Some(256),
            ..RenderRequest::default()
        };
        let neutral = render_ok(&path, &base);
        let brighter = render_ok(
            &path,
            &RenderRequest {
                edits: edits(ProcessVersion::LATEST, 1.0),
                ..base
            },
        );
        let darker = render_ok(
            &path,
            &RenderRequest {
                edits: edits(ProcessVersion::LATEST, -1.0),
                ..base
            },
        );
        assert_eq!(neutral.dimensions, brighter.dimensions);
        assert!(
            display_mean(&brighter) > display_mean(&neutral) + 10.0,
            "{name}: +1 EV mean {} vs {}",
            display_mean(&brighter),
            display_mean(&neutral)
        );
        assert!(
            display_mean(&darker) < display_mean(&neutral) - 5.0,
            "{name}: -1 EV"
        );
        for ((low, mid), high) in darker.rgb.iter().zip(&neutral.rgb).zip(&brighter.rgb) {
            assert!(low <= mid && mid <= high, "{name}: exposure is monotonic");
        }
    }
}

#[test]
fn fit_and_crop_dimensions_are_exact() {
    let _guard = one_heavy_test_at_a_time();
    for (name, frame, fit) in [
        (PEF, (3872, 2592), (512, 343)),
        (XTRANS, (6000, 4000), (512, 341)),
        (GFX, (8256, 6192), (512, 384)),
    ] {
        let Some(path) = fixture(name) else { continue };
        let fitted = render_ok(
            &path,
            &RenderRequest {
                long_edge: Some(512),
                ..RenderRequest::default()
            },
        );
        assert_eq!(fitted.frame, Dimensions::new(frame.0, frame.1).unwrap());
        assert_eq!(fitted.dimensions, Dimensions::new(fit.0, fit.1).unwrap());
        assert_eq!(fitted.rgb.len(), (fit.0 * fit.1 * 3) as usize);

        let cropped = render_ok(
            &path,
            &RenderRequest {
                crop: Some(PixelRect::new(frame.0 - 101, 7, 101, 63)),
                long_edge: Some(512),
                ..RenderRequest::default()
            },
        );
        assert_eq!(cropped.dimensions, Dimensions::new(101, 63).unwrap());

        let outside = render(
            &path,
            &RenderRequest {
                crop: Some(PixelRect::new(frame.0 - 100, 0, 101, 10)),
                ..RenderRequest::default()
            },
        );
        assert!(outside.is_err(), "{name}: crop past the right edge");
    }
}

#[test]
fn one_to_one_crop_matches_the_same_pixels_of_the_full_render() {
    let _guard = one_heavy_test_at_a_time();
    let Some(path) = fixture(PEF) else { return };
    let edits = edits(ProcessVersion::LATEST, 0.5);
    let full = render_ok(
        &path,
        &RenderRequest {
            edits,
            ..RenderRequest::default()
        },
    );
    let width = full.dimensions.width() as usize;
    for crop in [
        PixelRect::new(0, 0, 64, 48),
        PixelRect::new(1001, 777, 257, 129),
        PixelRect::new(3872 - 33, 2592 - 17, 33, 17),
    ] {
        let cropped = render_ok(
            &path,
            &RenderRequest {
                edits,
                crop: Some(crop),
                ..RenderRequest::default()
            },
        );
        for row in 0..crop.height as usize {
            let start = ((crop.y as usize + row) * width + crop.x as usize) * 3;
            let expected = &full.rgb[start..start + crop.width as usize * 3];
            let actual = &cropped.rgb[row * crop.width as usize * 3..][..crop.width as usize * 3];
            assert_eq!(actual, expected, "crop {crop:?} row {row}");
        }
    }
}

#[test]
fn fit_render_preserves_the_full_render_brightness() {
    let _guard = one_heavy_test_at_a_time();
    let Some(path) = fixture(PEF) else { return };
    let full = render_ok(&path, &RenderRequest::default());
    let fitted = render_ok(
        &path,
        &RenderRequest {
            long_edge: Some(400),
            ..RenderRequest::default()
        },
    );
    // Averaging happens in linear light, so the display-encoded mean can
    // only rise slightly (sRGB is concave); it must not drift far.
    let (full_mean, fit_mean) = (display_mean(&full), display_mean(&fitted));
    assert!(
        (fit_mean - full_mean).abs() < 3.0,
        "fit mean {fit_mean} vs full mean {full_mean}"
    );
}

#[test]
fn a_pef_and_raf_render_with_tungsten_and_exposure_edits() {
    let _guard = one_heavy_test_at_a_time();
    for (name, height) in [(PEF, 134), (GFX, 150)] {
        let Some(path) = fixture(name) else { continue };
        let render = |mode: WhiteBalanceMode, exposure| {
            let mut settings = DevelopSettings::default();
            settings.adjustments.white_balance = WhiteBalanceAdjustments::default().with_mode(mode);
            settings.adjustments.light.exposure_ev = exposure;
            render_ok(
                &path,
                &RenderRequest {
                    long_edge: Some(200),
                    ..RenderRequest::for_settings(&settings).unwrap()
                },
            )
        };
        let tungsten = render(WhiteBalanceMode::Tungsten, 0.5);
        let shade = render(WhiteBalanceMode::Shade, 0.5);
        let as_shot = render(WhiteBalanceMode::AsShot, 0.0);
        let neutral = render_ok(
            &path,
            &RenderRequest {
                long_edge: Some(200),
                ..RenderRequest::default()
            },
        );
        assert_eq!(tungsten.dimensions, Dimensions::new(200, height).unwrap());
        assert_eq!(as_shot.rgb, neutral.rgb, "{name}: explicit As Shot");
        let blue_to_red = |rgb: &[u8]| {
            let (red, blue) = rgb.chunks_exact(3).fold((0.0, 0.0), |(red, blue), p| {
                (red + f64::from(p[0]), blue + f64::from(p[2]))
            });
            blue / red
        };
        assert!(
            blue_to_red(&tungsten.rgb) > blue_to_red(&shade.rgb) * 1.5,
            "{name}: balancing for a warmer light renders cooler"
        );
    }
}

#[test]
fn a_linear_mask_darkens_or_warms_only_the_selected_area() {
    use develop_settings::{Mask, MaskEdits, MaskMode, MaskPoint, MaskShape};

    let _guard = one_heavy_test_at_a_time();
    let Some(path) = fixture(PEF) else { return };
    let render = |mask: Option<Mask>| {
        let mut settings = DevelopSettings::default();
        settings.adjustments.masks.extend(mask);
        render_ok(
            &path,
            &RenderRequest {
                long_edge: Some(240),
                ..RenderRequest::for_settings(&settings).unwrap()
            },
        )
    };
    let linear = |edits| Mask {
        edits,
        ..Mask::new(
            "Sky",
            MaskShape::Linear {
                start: MaskPoint::new(0.5, 0.0),
                end: MaskPoint::new(0.5, 0.5),
            },
        )
    };
    let mut darkening = linear(MaskEdits {
        exposure: -2.0,
        ..MaskEdits::default()
    });
    let plain = render(None);
    let dark = render(Some(darkening.clone()));
    assert!(darkening.add_component(
        MaskMode::Intersect,
        MaskShape::Luminance {
            low: 50.0,
            high: 100.0,
            feather: 20.0,
        }
    ));
    let narrowed = render(Some(darkening));
    let warm = render(Some(linear(MaskEdits {
        temperature: 100.0,
        ..MaskEdits::default()
    })));
    let width = plain.dimensions.width() as usize;
    let bottom = plain.dimensions.height() as usize * 3 / 4 * width * 3;
    let channels = |rendered: &Rendered| {
        rendered.rgb[width * 3..width * 6]
            .chunks_exact(3)
            .fold([0.0; 3], |[r, g, b], p| {
                [
                    r + f64::from(p[0]),
                    g + f64::from(p[1]),
                    b + f64::from(p[2]),
                ]
            })
            .map(|sum| sum / width as f64)
    };
    let mean = |rendered: &Rendered| channels(rendered).iter().sum::<f64>() / 3.0;
    assert!(mean(&dark) + 10.0 < mean(&plain));
    assert!(mean(&dark) < mean(&narrowed) && mean(&narrowed) <= mean(&plain));
    let [r, g, b] = channels(&plain);
    let [warm_r, warm_g, warm_b] = channels(&warm);
    assert!(warm_r - warm_b > r - b + 8.0);
    assert!((warm_g - g).abs() < 8.0);
    for masked in [dark, narrowed, warm] {
        assert_eq!(masked.rgb[bottom..], plain.rgb[bottom..]);
    }
}
