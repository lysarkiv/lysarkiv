//! Headless wgpu checks of the tiled RGBA16F compositor against its CPU
//! reference. They skip (pass) when no adapter is available.

use half::f16;
use image_domain::{
    BlackWhite, BlackWhiteFilter, BrushStroke, BrushStrokes, Calibration, CameraProfile,
    ClarityBase, ClarityLevel, ClaritySampling, ColourGrading, ColourMixer, DefringeControls,
    FalloffPreview, GradeRange, Grain, LensDistortion, LensVignetting, LocalDetail, LocalEdits,
    LocalMask, LocalMasks, LocalParts, LocalShape, LocalTerms, LookLut, Lut3d, LutInput, MAX_MASKS,
    MaskFields, MaskMode, MaskOverlay, NoiseReductionControls, OutputSpace, ParametricCurve,
    PointCurve, PostCropVignette, PresenceControls, ProcessVersion, ProfileRef, ProfileStage,
    RangeScene, SharpeningControls, SourceMap, SpatialKernel, SpatialLook, SpatialPreview, Tilt,
    ToneAdjustments, ToneCurve, ToneCurves, VignetteStyle, Vignettes, Warp, radial_k1,
};
use viewport_renderer::{
    ClippingOverlay, ComposeView, DrawPlacement, ReferencePlane, STAGE_RUNS_PER_SUBMIT, TileDraw,
    TilePlane, TiledCompositor, apply_clipping_overlay, compose_reference,
    compose_reference_parallel, histogram_reference, pack_rgba16f,
};

fn compositor() -> Option<TiledCompositor> {
    let (device, queue) = device()?;
    Some(TiledCompositor::new(device, queue).expect("compositor"))
}

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    device_with(wgpu::Limits::default())
}

fn device_with(required_limits: wgpu::Limits) -> Option<(wgpu::Device, wgpu::Queue)> {
    pollster::block_on(async {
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
                label: Some("tiled compositor test"),
                required_features: wgpu::Features::empty(),
                required_limits,
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            })
            .await
            .ok()
    })
}

/// A smooth, colourful scene-linear test image with highlights above 1.
fn scene(width: u32, height: u32, x0: u32, y0: u32) -> Vec<[f32; 3]> {
    let mut pixels = Vec::with_capacity(width as usize * height as usize);
    for y in y0..y0 + height {
        for x in x0..x0 + width {
            let (fx, fy) = (x as f32, y as f32);
            let check = if (x / 7 + y / 5) % 2 == 0 { 0.4 } else { 0.0 };
            pixels.push([
                0.02 + 0.6 * (fx * 0.11).sin().abs() + check,
                0.05 + fy / 90.0,
                0.3 + 0.25 * ((fx + fy) * 0.07).cos(),
            ]);
        }
    }
    pixels
}

#[derive(Clone)]
struct Layer {
    width: u32,
    height: u32,
    packed: Vec<u16>,
    placement: DrawPlacement,
}

impl Layer {
    fn reference(&self) -> ReferencePlane<'_> {
        ReferencePlane {
            width: self.width,
            height: self.height,
            rgba16f: &self.packed,
            placement: self.placement,
            correction: None,
        }
    }
}

/// A 2×-binned whole plane under a 64×48 level-1 image cut into 32×32-core
/// tiles with a 4-pixel halo.
fn layers() -> (Layer, Vec<Layer>) {
    let full = scene(64, 48, 0, 0);
    let mut coarse = Vec::new();
    for y in 0..24 {
        for x in 0..32 {
            let mut sum = [0.0_f32; 3];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let pixel = full[(2 * y + dy) * 64 + 2 * x + dx];
                for c in 0..3 {
                    sum[c] += pixel[c] * 0.25;
                }
            }
            coarse.push(sum);
        }
    }
    let plane = Layer {
        width: 32,
        height: 24,
        packed: pack_rgba16f(&coarse),
        placement: DrawPlacement {
            level_scale: 0.5,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 32.0, 24.0],
        },
    };
    let mut tiles = Vec::new();
    for row in 0..2_u32 {
        for col in 0..2_u32 {
            let core = [
                col * 32,
                row * 32,
                ((col + 1) * 32).min(64),
                ((row + 1) * 32).min(48),
            ];
            let expanded = [
                core[0].saturating_sub(4),
                core[1].saturating_sub(4),
                (core[2] + 4).min(64),
                (core[3] + 4).min(48),
            ];
            let (width, height) = (expanded[2] - expanded[0], expanded[3] - expanded[1]);
            tiles.push(Layer {
                width,
                height,
                packed: pack_rgba16f(&scene(width, height, expanded[0], expanded[1])),
                placement: DrawPlacement {
                    level_scale: 1.0,
                    level_origin: (0.0, 0.0),
                    texel_origin: (expanded[0], expanded[1]),
                    core: core.map(f64::from),
                },
            });
        }
    }
    (plane, tiles)
}

fn upload(compositor: &TiledCompositor, layer: &Layer) -> TilePlane {
    compositor
        .upload_plane(layer.width, layer.height, &layer.packed)
        .expect("upload")
}

fn assert_close(actual: &[u8], expected: &[u8], what: &str) {
    assert_eq!(actual.len(), expected.len());
    let worst = actual
        .iter()
        .zip(expected)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    assert!(
        worst <= 1,
        "{what}: GPU differs from the CPU reference by {worst}"
    );
}

fn views() -> Vec<(&'static str, ComposeView)> {
    vec![
        (
            "minified with supersampling",
            ComposeView {
                width: 40,
                height: 30,
                screen_to_stored: [1.7, 0.0, 0.0, 1.7, -2.0, -1.5].into(),
                exposure_scale: 1.0,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            },
        ),
        (
            "1:1",
            ComposeView {
                width: 48,
                height: 40,
                screen_to_stored: [1.0, 0.0, 0.0, 1.0, 8.0, 4.0].into(),
                exposure_scale: 0.5,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            },
        ),
        (
            "magnified 3x across the tile seams",
            ComposeView {
                width: 60,
                height: 45,
                screen_to_stored: [1.0 / 3.0, 0.0, 0.0, 1.0 / 3.0, 22.0, 24.5].into(),
                exposure_scale: 2.0,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            },
        ),
        (
            "rotated 90 degrees (EXIF 6)",
            ComposeView {
                width: 50,
                height: 66,
                screen_to_stored: [0.0, 1.0, -1.0, 0.0, 0.0, 49.0].into(),
                exposure_scale: 1.0,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            },
        ),
        (
            "straightened 7 degrees and clipped to a crop",
            ComposeView {
                width: 56,
                height: 44,
                screen_to_stored: {
                    let (sin, cos) = 7.0_f64.to_radians().sin_cos();
                    [cos, sin, -sin, cos, 6.0, 9.0].into()
                },
                exposure_scale: 1.0,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: Some([4.5, 3.0, 50.25, 39.75]),
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            },
        ),
        (
            "mirrored (EXIF 2)",
            ComposeView {
                width: 70,
                height: 50,
                screen_to_stored: [-1.0, 0.0, 0.0, 1.0, 66.0, 0.0].into(),
                exposure_scale: 1.0,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            },
        ),
        (
            "keystoned and barrel-corrected (#121), clipped to a crop",
            ComposeView {
                width: 56,
                height: 44,
                screen_to_stored: warped(
                    Tilt::from_sliders(-70.0, 30.0),
                    40.0,
                    [1.2, 0.0, 0.0, 1.2, -1.5, -2.0],
                ),
                exposure_scale: 1.0,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: Some([3.5, 2.0, 52.25, 41.5]),
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            },
        ),
        (
            "keystoned, magnified across the tile seams",
            ComposeView {
                width: 60,
                height: 45,
                screen_to_stored: warped(
                    Tilt::from_sliders(55.0, -45.0),
                    0.0,
                    [0.4, 0.0, 0.0, 0.4, 20.0, 15.0],
                ),
                exposure_scale: 2.0,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            },
        ),
        (
            "pincushion-corrected and zoomed out past the radial fold",
            ComposeView {
                width: 64,
                height: 48,
                screen_to_stored: warped(
                    Tilt::from_sliders(0.0, 0.0),
                    100.0,
                    [2.5, 0.0, 0.0, 2.5, -48.0, -36.0],
                ),
                exposure_scale: 1.0,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            },
        ),
        (
            "lens-profile barrel (#92), magnified across the tile seams",
            ComposeView {
                width: 60,
                height: 45,
                screen_to_stored: profiled(
                    [-0.0388, -0.0006, 0.0064],
                    Tilt::default(),
                    0.0,
                    [0.4, 0.0, 0.0, 0.4, 20.0, 15.0],
                ),
                exposure_scale: 1.0,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            },
        ),
        (
            "lens-profile pincushion, keystone and manual distortion on top",
            ComposeView {
                width: 56,
                height: 44,
                screen_to_stored: profiled(
                    [0.0106, 0.002, -0.0029],
                    Tilt::from_sliders(-30.0, 10.0),
                    -25.0,
                    [1.1, 0.0, 0.0, 1.1, 1.0, 0.5],
                ),
                exposure_scale: 1.0,
                tone_curve: None,
                tone: ToneAdjustments::IDENTITY,
                clip: Some([2.0, 1.5, 54.0, 42.5]),
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            },
        ),
    ]
}

/// [`warped`] with the lens's own profile `radial` (#92) under the manual
/// correction: three radial terms and the fill scale.
fn profiled(
    radial: [f64; 3],
    tilt: Tilt,
    distortion: f32,
    screen_to_canvas: [f64; 6],
) -> SourceMap {
    let lens = LensDistortion::new((64, 48), radial).expect("a profile");
    let warp = Warp::corrected(
        (64, 48),
        tilt,
        [radial_k1(distortion), 0.0, 0.0],
        Some(&lens),
    )
    .expect("a warp");
    SourceMap::Warp(warp.after(screen_to_canvas))
}

/// Screen → stored through a perspective and distortion correction of the
/// 64×48 test frame: `screen_to_canvas`, then the warp.
fn warped(tilt: Tilt, distortion: f32, screen_to_canvas: [f64; 6]) -> SourceMap {
    let warp = Warp::new((64, 48), tilt, [radial_k1(distortion), 0.0, 0.0]).expect("a warp");
    SourceMap::Warp(warp.after(screen_to_canvas))
}

fn tone_cases() -> Vec<ToneAdjustments> {
    let one = |edit: fn(&mut ToneAdjustments)| {
        let mut tone = ToneAdjustments::IDENTITY;
        edit(&mut tone);
        tone
    };
    vec![
        one(|tone| tone.contrast = 100.0),
        one(|tone| tone.contrast = -100.0),
        one(|tone| tone.highlights = -100.0),
        one(|tone| tone.shadows = 100.0),
        one(|tone| tone.whites = 100.0),
        one(|tone| tone.blacks = -100.0),
        one(|tone| tone.blacks = 100.0),
        one(|tone| tone.vibrance = 100.0),
        one(|tone| tone.saturation = -60.0),
        ToneAdjustments {
            contrast: 35.0,
            highlights: -70.0,
            shadows: 55.0,
            whites: 20.0,
            blacks: -15.0,
            vibrance: 40.0,
            saturation: 10.0,
            ..ToneAdjustments::IDENTITY
        },
        // Black & white (#130), alone and under the tone controls.
        one(|tone| tone.black_white = BlackWhite::NEUTRAL),
        one(|tone| tone.black_white = BlackWhiteFilter::Red.black_white()),
        one(|tone| {
            tone.black_white = BlackWhiteFilter::Blue.black_white();
            tone.contrast = 40.0;
            tone.shadows = 50.0;
            tone.saturation = 80.0;
        }),
        // The Colour Mixer and Calibration (#249), under the tone controls.
        one(|tone| {
            tone.colour_mixer = mixer_249();
            tone.calibration = calibration_249();
            tone.contrast = 30.0;
            tone.saturation = 20.0;
        }),
        // With black & white on, the mixer is skipped.
        one(|tone| {
            tone.colour_mixer = mixer_249();
            tone.calibration = calibration_249();
            tone.black_white = BlackWhite::NEUTRAL;
        }),
    ]
}

/// A made-up Colour Mixer (#249), every hue band moved.
fn mixer_249() -> ColourMixer {
    ColourMixer {
        hue: [8.0, -3.0, -6.0, 4.0, 0.0, 10.0, -12.0, 6.0],
        saturation: [-8.0, 4.0, 0.0, -12.0, 6.0, 0.0, 10.0, -20.0],
        luminance: [-15.0, -6.0, -10.0, 5.0, -8.0, -12.0, 4.0, -18.0],
    }
}

/// A made-up Calibration (#249), with a shadows tint.
fn calibration_249() -> Calibration {
    Calibration {
        red_hue: 8.0,
        red_saturation: 12.0,
        green_hue: -6.0,
        green_saturation: 6.0,
        shadows_tint: 15.0,
        ..Calibration::NEUTRAL
    }
}

/// Every hue at three saturations and four levels, as a 48×12 plane.
fn hue_wheel() -> Vec<[f32; 3]> {
    let mut pixels = Vec::with_capacity(48 * 12);
    for y in 0..12 {
        let saturation = [1.0, 0.6, 0.15][y % 3];
        let level = [0.05, 0.3, 0.9, 3.0][y / 3];
        for x in 0..48 {
            let h = 6.0 * x as f32 / 48.0;
            // The hexcone's pure hue, desaturated towards white and scaled.
            let pure = [
                ((h - 3.0).abs() - 1.0).clamp(0.0, 1.0),
                (2.0 - (h - 2.0).abs()).clamp(0.0, 1.0),
                (2.0 - (h - 4.0).abs()).clamp(0.0, 1.0),
            ];
            pixels.push(pure.map(|c| level * (1.0 - saturation + saturation * c)));
        }
    }
    pixels
}

/// A LUT (#81) of a smooth analytic grade, interned like the catalog's.
fn graded_lut(size: usize) -> &'static Lut3d {
    let lut = Lut3d::from_fn(size, |[r, g, b]| {
        [g.powf(0.7), 0.1 + 0.8 * b, 1.0 - 0.6 * r]
    })
    .expect("lut");
    Box::leak(Box::new(lut))
}

#[test]
fn lut_looks_match_the_cpu_reference_and_strength_zero_is_no_lut() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let wheel = hue_wheel();
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let plain = ComposeView {
        width: 48,
        height: 12,
        screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
        exposure_scale: 1.0,
        tone_curve: Some(ToneCurve::BASE_V4),
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes::OFF,
        profile: None,
        output: OutputSpace::Srgb,
    };
    let compose = |view: &ComposeView| {
        let frame = compositor.compose_readable(view, &draws).expect("compose");
        compositor.read_rgba8(&frame).expect("readback")
    };
    let without = compose(&plain);
    for size in [2, 17, 33] {
        let table = graded_lut(size);
        for input in LutInput::ALL {
            for (exposure_scale, tone_curve) in [
                (1.0, Some(ToneCurve::BASE_V4)),
                (0.2, Some(ToneCurve::BASE_V4)),
                (4.0, None),
            ] {
                for strength in [0.35, 1.0] {
                    let view = ComposeView {
                        exposure_scale,
                        tone_curve,
                        lut: Some(LookLut {
                            table,
                            input,
                            strength,
                        }),
                        ..plain
                    };
                    let expected = compose_reference(&view, &reference);
                    assert_close(
                        &compose(&view),
                        &expected,
                        &format!("{size}³ {input:?} x{exposure_scale} at {strength}"),
                    );
                    assert_ne!(
                        expected,
                        compose_reference(&ComposeView { lut: None, ..view }, &reference),
                        "the LUT changes the frame"
                    );
                }
            }
            // Strength 0 is exactly no LUT, on the GPU and the CPU.
            let off = ComposeView {
                lut: Some(LookLut {
                    table,
                    input,
                    strength: 0.0,
                }),
                ..plain
            };
            assert_eq!(compose(&off), without);
            assert_eq!(
                compose_reference(&off, &reference),
                compose_reference(&plain, &reference)
            );
        }
    }
}

/// A synthetic camera profile (#254) bound to an sRGB-like camera, its
/// tables at `strength`; `tone_curve` and `maps` (0, 1 or 2 HueSatMaps, or
/// 3 for one 3D sRGB-encoded HueSatMap whose value scales differ from 1)
/// vary which steps it has.
fn synthetic_stage(strength: f32, tone_curve: bool, maps: usize) -> ProfileStage {
    let mut parts =
        camera_profiles::synthetic_parts("Lysarkiv Synthetic", "Lysarkiv Test Camera", strength);
    if !tone_curve {
        parts.tone_curve = None;
    }
    if maps == 3 {
        let encoded = parts.look_table.clone().expect("a LookTable");
        assert!(encoded.srgb_value() && encoded.dims()[2] > 1);
        parts.hue_sat_maps = vec![encoded];
    }
    let maps = if maps == 3 { 1 } else { maps };
    parts.hue_sat_maps.truncate(maps);
    if maps < 2 {
        // One map is used at every white balance, with either calibration.
        parts.calibrations.truncate(if maps == 1 { 2 } else { 1 });
    }
    let profile: &'static CameraProfile =
        Box::leak(Box::new(CameraProfile::new(parts).expect("valid")));
    ProfileStage::bind(
        ProfileRef(profile),
        [
            [1.62, -0.48, -0.14],
            [-0.21, 1.45, -0.24],
            [0.03, -0.39, 1.36],
        ],
        [2.1, 1.0, 1.6],
    )
    .expect("binds")
}

#[test]
fn camera_profiles_match_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let wheel = hue_wheel();
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let plain = ComposeView {
        width: 48,
        height: 12,
        screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
        exposure_scale: 1.0,
        tone_curve: Some(ToneCurve::BASE_V4),
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes::OFF,
        profile: None,
        output: OutputSpace::Srgb,
    };
    let compose = |view: &ComposeView| {
        let frame = compositor.compose_readable(view, &draws).expect("compose");
        compositor.read_rgba8(&frame).expect("readback")
    };
    let without = compose(&plain);
    assert_eq!(without, compose_reference(&plain, &reference));
    for (tone_curve, maps) in [(true, 2), (false, 1), (true, 0), (false, 3)] {
        let profile = synthetic_stage(1.0, tone_curve, maps);
        for (exposure_scale, lut) in [(1.0, None), (0.4, None), (2.0, Some(graded_lut(17)))] {
            let view = ComposeView {
                exposure_scale,
                lut: lut.map(|table| LookLut {
                    table,
                    input: LutInput::FLog2,
                    strength: 0.7,
                }),
                profile: Some(profile),
                ..plain
            };
            let expected = compose_reference(&view, &reference);
            assert_close(
                &compose(&view),
                &expected,
                &format!("profile (curve {tone_curve}, {maps} maps) x{exposure_scale}"),
            );
            assert_ne!(
                expected,
                compose_reference(
                    &ComposeView {
                        profile: None,
                        ..view
                    },
                    &reference
                ),
                "the profile changes the frame"
            );
        }
    }
    // A range mask reads the pixel before the profile, on both.
    let ranged = Vignettes {
        masks: LocalMasks::new([LocalMask {
            parts: LocalParts::NONE,
            shape: LocalShape::Luminance {
                low: 30.0,
                high: 60.0,
                feather: 0.3,
            },
            invert: false,
            edits: LocalEdits {
                exposure: 0.8,
                ..LocalEdits::NONE
            },
        }])
        .fields((48.0, 12.0), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        ..Vignettes::OFF
    };
    let view = ComposeView {
        vignettes: ranged,
        profile: Some(synthetic_stage(2.0, true, 2)),
        ..plain
    };
    assert_close(
        &compose(&view),
        &compose_reference(&view, &reference),
        "profile under a range mask",
    );
    // Without a profile the frame is exactly as before.
    assert_eq!(
        compose(&ComposeView {
            profile: None,
            ..plain
        }),
        without
    );
}

/// A made-up preset (#248): every kind of curve at once.
fn preset_curves() -> ToneCurves {
    ToneCurves {
        parametric: ParametricCurve {
            highlights: 0.0,
            lights: 12.0,
            darks: -10.0,
            shadows: -16.0,
            splits: [20.0, 42.0, 72.0],
        },
        point: PointCurve::new(&[[0, 0], [34, 40], [125, 125], [255, 255]]).expect("point"),
        red: PointCurve::new(&[[0, 0], [44, 24], [110, 116], [180, 198], [255, 255]]).expect("red"),
        green: PointCurve::new(&[[0, 0], [44, 22], [117, 121], [174, 197], [255, 255]])
            .expect("green"),
        blue: PointCurve::new(&[[0, 0], [44, 26], [109, 119], [180, 202], [255, 255]])
            .expect("blue"),
    }
}

#[test]
fn tone_curves_match_the_cpu_reference_after_the_lut() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let wheel = hue_wheel();
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let plain = ComposeView {
        width: 48,
        height: 12,
        screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
        exposure_scale: 1.0,
        tone_curve: Some(ToneCurve::BASE_V4),
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes::OFF,
        profile: None,
        output: OutputSpace::Srgb,
    };
    let compose = |view: &ComposeView| {
        let frame = compositor.compose_readable(view, &draws).expect("compose");
        compositor.read_rgba8(&frame).expect("readback")
    };
    let steep = ToneCurves {
        point: PointCurve::new(&[[0, 40], [64, 20], [200, 250], [230, 255]]).expect("steep"),
        ..ToneCurves::IDENTITY
    };
    let lut = Some(LookLut {
        table: graded_lut(17),
        input: LutInput::Display,
        strength: 0.6,
    });
    for curves in [preset_curves(), steep] {
        for (exposure_scale, tone_curve, lut) in [
            (1.0, Some(ToneCurve::BASE_V4), None),
            (0.3, Some(ToneCurve::BASE_V4), lut),
            (3.0, None, None),
        ] {
            let without = ComposeView {
                exposure_scale,
                tone_curve,
                lut,
                ..plain
            };
            let view = ComposeView {
                curves: Some(curves),
                grading: None,
                ..without
            };
            let expected = compose_reference(&view, &reference);
            assert_close(
                &compose(&view),
                &expected,
                &format!("{curves:?} x{exposure_scale}"),
            );
            assert_ne!(
                expected,
                compose_reference(&without, &reference),
                "the curves change the frame"
            );
        }
    }
}

#[test]
fn colour_grading_matches_the_cpu_reference_after_the_tone_curve() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let wheel = hue_wheel();
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let plain = ComposeView {
        width: 48,
        height: 12,
        screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
        exposure_scale: 1.0,
        tone_curve: Some(ToneCurve::BASE_V4),
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes::OFF,
        profile: None,
        output: OutputSpace::Srgb,
    };
    let compose = |view: &ComposeView| {
        let frame = compositor.compose_readable(view, &draws).expect("compose");
        compositor.read_rgba8(&frame).expect("readback")
    };
    let split = ColourGrading {
        shadows: GradeRange {
            hue: 210.0,
            saturation: 40.0,
            luminance: 0.0,
        },
        highlights: GradeRange {
            hue: 45.0,
            saturation: 30.0,
            luminance: 0.0,
        },
        balance: -20.0,
        ..ColourGrading::NEUTRAL
    };
    let three_way = ColourGrading {
        midtones: GradeRange {
            hue: 330.0,
            saturation: 60.0,
            luminance: -35.0,
        },
        global: GradeRange {
            hue: 120.0,
            saturation: 15.0,
            luminance: 20.0,
        },
        shadows: GradeRange {
            hue: 0.0,
            saturation: 0.0,
            luminance: 70.0,
        },
        highlights: GradeRange {
            hue: 359.0,
            saturation: 100.0,
            luminance: -100.0,
        },
        blending: 100.0,
        balance: 80.0,
    };
    let hard = ColourGrading {
        blending: 0.0,
        ..split
    };
    for grading in [split, three_way, hard] {
        for (exposure_scale, tone_curve, curves) in [
            (1.0, Some(ToneCurve::BASE_V4), None),
            (0.3, Some(ToneCurve::BASE_V4), Some(preset_curves())),
            (3.0, None, None),
        ] {
            let without = ComposeView {
                exposure_scale,
                tone_curve,
                curves,
                ..plain
            };
            let view = ComposeView {
                grading: Some(grading),
                ..without
            };
            let expected = compose_reference(&view, &reference);
            assert_close(
                &compose(&view),
                &expected,
                &format!("{grading:?} x{exposure_scale}"),
            );
            assert_ne!(
                expected,
                compose_reference(&without, &reference),
                "the grade changes the frame"
            );
        }
    }
}

#[test]
fn vignettes_and_their_falloff_views_match_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    // A hue wheel over a 48x12 photo drawn 1.25x larger and offset, so the
    // stored frame (the lens field) and the screen (the post-crop field)
    // differ.
    let wheel = hue_wheel();
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let plain = ComposeView {
        width: 60,
        height: 15,
        screen_to_stored: [0.8, 0.0, 0.0, 0.8, 0.0, 0.0].into(),
        exposure_scale: 1.0,
        tone_curve: Some(ToneCurve::BASE_V4),
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes::OFF,
        profile: None,
        output: OutputSpace::Srgb,
    };
    let compose = |view: &ComposeView| {
        let frame = compositor.compose_readable(view, &draws).expect("compose");
        compositor.read_rgba8(&frame).expect("readback")
    };
    let without = compose(&plain);
    let stored = (48.0, 12.0);
    let frame = [4.0, 1.0, 56.0, 14.0];
    let lenses = [
        LensVignetting {
            amount: 70.0,
            ..LensVignetting::OFF
        },
        LensVignetting {
            amount: -45.0,
            midpoint: 20.0,
            hardness: 80.0,
            roundness: 0.0,
            offset_x: 30.0,
            offset_y: -40.0,
        },
    ];
    let post_crops = [
        PostCropVignette {
            amount: -60.0,
            highlights: 70.0,
            ..PostCropVignette::OFF
        },
        PostCropVignette {
            amount: 45.0,
            midpoint: 10.0,
            roundness: 100.0,
            feather: 5.0,
            ..PostCropVignette::OFF
        },
        PostCropVignette {
            amount: -100.0,
            midpoint: 80.0,
            roundness: -100.0,
            feather: 100.0,
            ..PostCropVignette::OFF
        },
    ]
    .into_iter()
    .flat_map(|vignette| VignetteStyle::ALL.map(|style| PostCropVignette { style, ..vignette }));
    for lens in lenses {
        for post_crop in post_crops.clone() {
            let field = Vignettes {
                lens: lens.field(stored, lens.offset()),
                post_crop: post_crop.field(frame),
                masks: MaskFields::NONE,
                preview: FalloffPreview::Off,
                overlay: None,
                grain: None,
                film: None,
            };
            for vignettes in [
                field,
                Vignettes {
                    post_crop: None,
                    ..field
                },
                Vignettes {
                    lens: None,
                    ..field
                },
                Vignettes {
                    preview: FalloffPreview::Lens,
                    ..field
                },
                Vignettes {
                    preview: FalloffPreview::Vignette,
                    ..field
                },
            ] {
                let view = ComposeView { vignettes, ..plain };
                let expected = compose_reference(&view, &reference);
                assert_close(&compose(&view), &expected, &format!("{vignettes:?}"));
                assert_ne!(expected, compose_reference(&plain, &reference));
            }
        }
    }
    // Amounts of 0 are no field at all, so the frame is exactly the plain one.
    let off = Vignettes {
        lens: LensVignetting::OFF.field(stored, (0.0, 0.0)),
        post_crop: PostCropVignette::OFF.field(frame),
        masks: LocalMasks::NONE.fields(stored, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        preview: FalloffPreview::Off,
        overlay: None,
        grain: Grain::OFF.field(7),
        film: None,
    };
    assert_eq!(off, Vignettes::OFF);
    assert_eq!(
        compose(&ComposeView {
            vignettes: off,
            ..plain
        }),
        without
    );
}

/// Brush strokes (#198, step 5) through `points` (fractions of the frame)
/// of `radius` (a fraction of the long side), feather and flow, painting
/// or erasing.
fn stroke(points: &[(f32, f32)], radius: f32, feather: f32, flow: f32, erase: bool) -> BrushStroke {
    BrushStroke {
        points: points
            .iter()
            .map(|&(x, y)| BrushStroke::grid(x, y))
            .collect(),
        radius,
        feather,
        flow,
        erase,
    }
}

/// A brush mask: a soft stroke across, a harder one down, and an erasing
/// one through both.
fn brushed() -> LocalShape {
    LocalShape::Brush(BrushStrokes::new([
        stroke(
            &[(0.1, 0.4), (0.4, 0.6), (0.7, 0.5)],
            0.08,
            70.0,
            80.0,
            false,
        ),
        stroke(&[(0.55, 0.1), (0.6, 0.9)], 0.05, 20.0, 100.0, false),
        stroke(&[(0.3, 0.2), (0.62, 0.7)], 0.03, 50.0, 60.0, true),
    ]))
}

/// Local masks (#198) of every kind over a stored frame of `stored`
/// pixels: a turned radial, an inverted one, linear gradients, stacked
/// edits that clamp, brush masks, and the full sixteen.
fn mask_cases(stored: (f64, f64)) -> Vec<(&'static str, MaskFields)> {
    let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let radial = |centre, radius, angle, feather, roundness, invert, edits| LocalMask {
        parts: LocalParts::NONE,
        shape: LocalShape::Radial {
            centre,
            radius,
            angle,
            feather,
            roundness,
        },
        invert,
        edits,
    };
    let linear = |start, end, edits| LocalMask {
        parts: LocalParts::NONE,
        shape: LocalShape::Linear { start, end },
        invert: false,
        edits,
    };
    let brighten = LocalEdits {
        exposure: 1.2,
        contrast: 40.0,
        ..LocalEdits::NONE
    };
    let darken = LocalEdits {
        exposure: -1.5,
        highlights: -60.0,
        shadows: 50.0,
        ..LocalEdits::NONE
    };
    let mute = LocalEdits {
        exposure: -0.8,
        saturation: -70.0,
        ..LocalEdits::NONE
    };
    let strong = LocalEdits {
        exposure: 3.0,
        contrast: 90.0,
        highlights: 80.0,
        shadows: -90.0,
        saturation: 90.0,
        temperature: 90.0,
        tint: -80.0,
        ..LocalEdits::NONE
    };
    // Temp and Tint (#198 step 3), alone and with Exposure.
    let warm = LocalEdits {
        temperature: 100.0,
        tint: 30.0,
        ..LocalEdits::NONE
    };
    let cool = LocalEdits {
        exposure: 0.7,
        temperature: -70.0,
        tint: -100.0,
        saturation: 25.0,
        ..LocalEdits::NONE
    };
    // Ranges and components (#198 step 6) over the wheel's colours and
    // levels.
    let bright = LocalShape::Luminance {
        low: 40.0,
        high: 80.0,
        feather: 0.3,
    };
    let green = LocalShape::Colour {
        hue: 140.0,
        saturation: 0.5,
        range: 0.3,
        feather: 0.4,
    };
    let fields = |masks: Vec<LocalMask>| LocalMasks::new(masks).fields(stored, identity);
    vec![
        (
            "a turned radial",
            fields(vec![radial(
                (0.45, 0.5),
                (0.3, 0.12),
                30.0,
                0.6,
                1.0,
                false,
                brighten,
            )]),
        ),
        (
            "an inverted, squarer radial",
            fields(vec![radial(
                (0.5, 0.45),
                (0.25, 0.2),
                -15.0,
                0.3,
                0.2,
                true,
                darken,
            )]),
        ),
        (
            "a linear gradient",
            fields(vec![linear((0.2, 0.1), (0.7, 0.8), mute)]),
        ),
        (
            "a warming radial",
            fields(vec![radial(
                (0.4, 0.5),
                (0.35, 0.3),
                10.0,
                0.8,
                1.0,
                false,
                warm,
            )]),
        ),
        (
            "a cooling, exposing gradient over a warming one",
            fields(vec![
                linear((0.0, 0.0), (1.0, 0.0), warm),
                linear((0.2, 1.0), (0.6, 0.0), cool),
            ]),
        ),
        (
            "stacked masks that clamp",
            fields(vec![
                linear((0.0, 0.0), (1.0, 0.0), strong),
                linear((0.0, 1.0), (0.0, 0.0), strong),
                radial((0.5, 0.5), (0.4, 0.4), 0.0, 1.0, 1.0, false, strong),
            ]),
        ),
        (
            "a brush mask",
            fields(vec![LocalMask {
                parts: LocalParts::NONE,
                shape: brushed(),
                invert: false,
                edits: brighten,
            }]),
        ),
        (
            "an inverted brush mask over a radial",
            fields(vec![
                radial((0.5, 0.5), (0.3, 0.2), 0.0, 0.5, 1.0, false, warm),
                LocalMask {
                    parts: LocalParts::NONE,
                    shape: brushed(),
                    invert: true,
                    edits: darken,
                },
            ]),
        ),
        (
            "sixteen brush masks",
            fields(
                (0..MAX_MASKS)
                    .map(|index| {
                        let t = index as f32 / MAX_MASKS as f32;
                        LocalMask {
                            parts: LocalParts::NONE,
                            shape: LocalShape::Brush(BrushStrokes::new([stroke(
                                &[(t, 0.2), (1.0 - t, 0.8)],
                                0.02 + 0.01 * (index % 4) as f32,
                                50.0,
                                50.0 + 3.0 * index as f32,
                                false,
                            )])),
                            invert: index % 5 == 4,
                            edits: match index % 3 {
                                0 => brighten,
                                1 => mute,
                                _ => cool,
                            },
                        }
                    })
                    .collect(),
            ),
        ),
        (
            "a luminance range",
            fields(vec![LocalMask {
                parts: LocalParts::NONE,
                shape: bright,
                invert: false,
                edits: strong,
            }]),
        ),
        (
            "an inverted colour range",
            fields(vec![LocalMask {
                parts: LocalParts::NONE,
                shape: green,
                invert: true,
                edits: cool,
            }]),
        ),
        (
            "a gradient intersected with a luminance range, less a colour",
            fields(vec![LocalMask {
                parts: LocalParts::new([
                    (MaskMode::Intersect, bright),
                    (MaskMode::Subtract, green),
                ]),
                ..linear((0.0, 0.0), (1.0, 0.2), darken)
            }]),
        ),
        (
            "an inverted radial plus a gradient, intersected with a brush",
            fields(vec![
                linear((0.0, 1.0), (0.0, 0.0), warm),
                LocalMask {
                    parts: LocalParts::new([
                        (
                            MaskMode::Add,
                            LocalShape::Linear {
                                start: (1.0, 0.5),
                                end: (0.7, 0.5),
                            },
                        ),
                        (MaskMode::Intersect, brushed()),
                    ]),
                    ..radial((0.3, 0.5), (0.2, 0.3), 20.0, 0.6, 0.8, true, brighten)
                },
            ]),
        ),
        (
            "sixteen masks of five components",
            fields(
                (0..MAX_MASKS)
                    .map(|index| {
                        let t = index as f32 / MAX_MASKS as f32;
                        let modes = [MaskMode::Add, MaskMode::Subtract, MaskMode::Intersect];
                        let mode = |k: usize| modes[(index + k) % 3];
                        LocalMask {
                            parts: LocalParts::new([
                                (
                                    mode(0),
                                    LocalShape::Luminance {
                                        low: 20.0 + 3.0 * index as f32,
                                        high: 70.0 + index as f32,
                                        feather: t,
                                    },
                                ),
                                (
                                    mode(1),
                                    LocalShape::Colour {
                                        hue: 22.5 * index as f32,
                                        saturation: 0.6,
                                        range: 0.3,
                                        feather: 0.5,
                                    },
                                ),
                                (
                                    mode(2),
                                    LocalShape::Radial {
                                        centre: (1.0 - t, t),
                                        radius: (0.3, 0.2),
                                        angle: 10.0 * index as f32,
                                        feather: 0.5,
                                        roundness: 1.0,
                                    },
                                ),
                                (
                                    MaskMode::Add,
                                    LocalShape::Linear {
                                        start: (t, 0.0),
                                        end: (t, 0.3),
                                    },
                                ),
                            ]),
                            ..radial(
                                (t, 1.0 - t),
                                (0.2, 0.15),
                                20.0 * index as f32,
                                0.5,
                                t,
                                index % 4 == 0,
                                match index % 3 {
                                    0 => brighten,
                                    1 => darken,
                                    _ => cool,
                                },
                            )
                        }
                    })
                    .collect(),
            ),
        ),
        (
            "sixteen masks",
            fields(
                (0..MAX_MASKS)
                    .map(|index| {
                        let t = index as f32 / MAX_MASKS as f32;
                        let edits = match index % 3 {
                            0 => brighten,
                            1 => darken,
                            _ => cool,
                        };
                        radial(
                            (t, 1.0 - t),
                            (0.12, 0.08),
                            20.0 * index as f32,
                            0.5,
                            t,
                            index % 3 == 0,
                            edits,
                        )
                    })
                    .collect(),
            ),
        ),
    ]
}

/// `view` with a turned radial and a linear gradient (#198) over a stored
/// frame of `stored` pixels.
fn with_masks(view: ComposeView, stored: (f64, f64)) -> ComposeView {
    let masks = LocalMasks::new([
        LocalMask {
            parts: LocalParts::NONE,
            shape: LocalShape::Radial {
                centre: (0.4, 0.55),
                radius: (0.3, 0.15),
                angle: 35.0,
                feather: 0.7,
                roundness: 0.8,
            },
            invert: false,
            edits: LocalEdits {
                exposure: 0.9,
                contrast: 30.0,
                shadows: 20.0,
                ..LocalEdits::NONE
            },
        },
        LocalMask {
            parts: LocalParts::NONE,
            shape: LocalShape::Linear {
                start: (0.9, 0.1),
                end: (0.5, 0.6),
            },
            invert: false,
            edits: LocalEdits {
                exposure: -0.6,
                highlights: -40.0,
                saturation: -30.0,
                ..LocalEdits::NONE
            },
        },
    ])
    .fields(stored, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let mut vignettes = view.vignettes;
    vignettes.masks = masks;
    ComposeView { vignettes, ..view }
}

/// Local masks (#198) on the GPU against the CPU twin, over the hue wheel,
/// alone and with the global tone controls, black & white, the vignettes
/// and the LUT; masks with no effect anywhere are exactly no masks.
#[test]
fn local_masks_match_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let wheel = hue_wheel();
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let stored = (48.0, 12.0);
    let plain = ComposeView {
        width: 60,
        height: 15,
        screen_to_stored: [0.8, 0.0, 0.0, 0.8, 0.0, 0.0].into(),
        exposure_scale: 1.0,
        tone_curve: Some(ToneCurve::BASE_V4),
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes::OFF,
        profile: None,
        output: OutputSpace::Srgb,
    };
    let compose = |view: &ComposeView| {
        let frame = compositor.compose_readable(view, &draws).expect("compose");
        compositor.read_rgba8(&frame).expect("readback")
    };
    let globals = [
        ToneAdjustments::IDENTITY,
        ToneAdjustments {
            contrast: -30.0,
            highlights: 40.0,
            shadows: -100.0,
            whites: 25.0,
            blacks: 10.0,
            vibrance: 30.0,
            saturation: -20.0,
            ..ToneAdjustments::IDENTITY
        },
        ToneAdjustments {
            black_white: BlackWhiteFilter::Red.black_white(),
            contrast: 20.0,
            ..ToneAdjustments::IDENTITY
        },
    ];
    let vignettes = [
        Vignettes::OFF,
        Vignettes {
            lens: LensVignetting {
                amount: 70.0,
                ..LensVignetting::OFF
            }
            .field(stored, (0.0, 0.0)),
            post_crop: PostCropVignette {
                amount: -60.0,
                highlights: 70.0,
                ..PostCropVignette::OFF
            }
            .field([4.0, 1.0, 56.0, 14.0]),
            ..Vignettes::OFF
        },
    ];
    for (what, masks) in mask_cases(stored) {
        for tone in globals {
            for base in vignettes {
                for (curve, lut) in [
                    (Some(ToneCurve::BASE_V4), None),
                    (None, None),
                    (
                        Some(ToneCurve::BASE_V4),
                        Some(LookLut {
                            table: graded_lut(9),
                            input: LutInput::Display,
                            strength: 0.8,
                        }),
                    ),
                ] {
                    let without = ComposeView {
                        tone,
                        tone_curve: curve,
                        lut,
                        vignettes: base,
                        ..plain
                    };
                    let view = ComposeView {
                        vignettes: Vignettes { masks, ..base },
                        ..without
                    };
                    let expected = compose_reference(&view, &reference);
                    assert_close(&compose(&view), &expected, what);
                    assert_ne!(expected, compose_reference(&without, &reference), "{what}");
                }
            }
        }
    }
    // A mask whose weight is 0 over the whole frame, and one turned
    // inside out with nothing outside it, leave every byte as it was.
    let away = LocalMasks::new([
        LocalMask {
            parts: LocalParts::NONE,
            shape: LocalShape::Radial {
                centre: (3.0, 3.0),
                radius: (0.1, 0.1),
                angle: 0.0,
                feather: 0.5,
                roundness: 1.0,
            },
            invert: false,
            edits: LocalEdits {
                exposure: 2.0,
                contrast: 50.0,
                ..LocalEdits::NONE
            },
        },
        LocalMask {
            parts: LocalParts::NONE,
            shape: LocalShape::Linear {
                start: (0.0, -2.0),
                end: (0.0, -1.0),
            },
            invert: false,
            edits: LocalEdits {
                saturation: -100.0,
                ..LocalEdits::NONE
            },
        },
    ])
    .fields(stored, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    assert_eq!(away.len(), 2);
    for tone in globals {
        let without = ComposeView { tone, ..plain };
        let view = ComposeView {
            vignettes: Vignettes {
                masks: away,
                ..Vignettes::OFF
            },
            ..without
        };
        assert_eq!(compose(&view), compose(&without));
        assert_eq!(
            compose_reference(&view, &reference),
            compose_reference(&without, &reference)
        );
    }
}

/// Brush masks' rasters (#198, step 5) stay right as their GPU layers
/// are reused: one set of sixteen, another that evicts it, a stroke's
/// ticks each replacing the last, and the first set again.
#[test]
fn brush_layers_are_reused_and_replaced_correctly() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let wheel = hue_wheel();
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let stored = (48.0, 12.0);
    let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let plain = ComposeView {
        width: 60,
        height: 15,
        screen_to_stored: [0.8, 0.0, 0.0, 0.8, 0.0, 0.0].into(),
        exposure_scale: 1.0,
        tone_curve: Some(ToneCurve::BASE_V4),
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes::OFF,
        profile: None,
        output: OutputSpace::Srgb,
    };
    let edits = LocalEdits {
        exposure: 1.5,
        saturation: -60.0,
        ..LocalEdits::NONE
    };
    let set = |shift: f32| {
        LocalMasks::new((0..MAX_MASKS).map(|index| {
            let t = index as f32 / MAX_MASKS as f32;
            LocalMask {
                parts: LocalParts::NONE,
                shape: LocalShape::Brush(BrushStrokes::new([stroke(
                    &[(t, shift), (1.0 - t, 1.0 - shift)],
                    0.03,
                    40.0,
                    70.0,
                    false,
                )])),
                invert: false,
                edits,
            }
        }))
        .fields(stored, identity)
    };
    let check = |masks: MaskFields, what: &str| {
        let view = ComposeView {
            vignettes: Vignettes {
                masks,
                ..Vignettes::OFF
            },
            ..plain
        };
        let frame = compositor.compose_readable(&view, &draws).expect("compose");
        let shown = compositor.read_rgba8(&frame).expect("readback");
        assert_close(&shown, &compose_reference(&view, &reference), what);
    };
    let (first, second) = (set(0.1), set(0.3));
    check(first, "the first sixteen");
    check(second, "sixteen more");
    // A stroke painted tick by tick: each raster a new key.
    let mut painter = image_domain::BrushPainter::new(
        BrushStrokes::EMPTY,
        stored,
        stroke(&[], 0.1, 50.0, 100.0, false),
    );
    for tick in 0..6 {
        let at = (0.1 + 0.15 * tick as f32, 0.5);
        let Some(live) = painter.paint(at) else {
            continue;
        };
        let masks = LocalMasks::new([LocalMask {
            parts: LocalParts::NONE,
            shape: LocalShape::Brush(live),
            invert: false,
            edits,
        }])
        .fields(stored, identity);
        check(masks, "a live stroke");
    }
    check(first, "the first sixteen again");
    let (bytes, uploads) = compositor.brush_layer_stats();
    assert!(bytes > 0 && uploads >= 32, "{bytes} {uploads}");
}

/// The Masks tool's overlay (#198) on the GPU against the CPU twin: the
/// tint over the photo at each kind of mask, inverted too, with the masks
/// and the post-crop vignette; a transparent tint is no overlay at all.
#[test]
fn the_mask_overlay_matches_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let wheel = hue_wheel();
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let stored = (48.0, 12.0);
    let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let plain = ComposeView {
        width: 60,
        height: 15,
        screen_to_stored: [0.8, 0.0, 0.0, 0.8, 0.0, 0.0].into(),
        exposure_scale: 1.0,
        tone_curve: Some(ToneCurve::BASE_V4),
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes::OFF,
        profile: None,
        output: OutputSpace::Srgb,
    };
    let compose = |view: &ComposeView| {
        let frame = compositor.compose_readable(view, &draws).expect("compose");
        compositor.read_rgba8(&frame).expect("readback")
    };
    let tint = [0.9, 0.1, 0.15, 0.5];
    let shapes = [
        LocalShape::Linear {
            start: (0.2, 0.1),
            end: (0.7, 0.8),
        },
        LocalShape::Radial {
            centre: (0.45, 0.5),
            radius: (0.25, 0.12),
            angle: 20.0,
            feather: 0.6,
            roundness: 0.7,
        },
        brushed(),
        LocalShape::Luminance {
            low: 30.0,
            high: 70.0,
            feather: 0.4,
        },
        LocalShape::Colour {
            hue: 30.0,
            saturation: 0.6,
            range: 0.25,
            feather: 0.3,
        },
    ];
    // Combined (#198 step 6): the radial intersected with a luminance
    // range and a brush subtracted.
    let combined = LocalParts::new([
        (MaskMode::Intersect, shapes[3]),
        (MaskMode::Subtract, brushed()),
    ]);
    let bases = [
        plain,
        with_masks(
            ComposeView {
                vignettes: Vignettes {
                    post_crop: PostCropVignette {
                        amount: -50.0,
                        ..PostCropVignette::OFF
                    }
                    .field([4.0, 1.0, 56.0, 14.0]),
                    ..Vignettes::OFF
                },
                ..plain
            },
            stored,
        ),
    ];
    for base in bases {
        let cases = shapes
            .iter()
            .map(|&shape| (shape, LocalParts::NONE))
            .chain([(shapes[1], combined)]);
        for (shape, parts) in cases {
            for invert in [false, true] {
                let overlay = MaskOverlay {
                    parts,
                    shape,
                    invert,
                    colour: tint,
                }
                .field(stored, identity);
                assert!(overlay.is_some());
                let view = ComposeView {
                    vignettes: Vignettes {
                        overlay,
                        ..base.vignettes
                    },
                    ..base
                };
                let expected = compose_reference(&view, &reference);
                assert_close(&compose(&view), &expected, "mask overlay");
                assert_ne!(expected, compose_reference(&base, &reference));
            }
        }
        let clear = MaskOverlay {
            parts: LocalParts::NONE,
            shape: shapes[1],
            invert: false,
            colour: [0.9, 0.1, 0.15, 0.0],
        };
        assert_eq!(clear.field(stored, identity), None);
    }
}

/// A flat field: a uniform grey photographed through a synthetic vignette
/// (the inverse of the correction) comes back uniform, and a uniform grey
/// with no vignettes stays exactly uniform.
#[test]
fn lens_vignetting_flattens_a_flat_field_it_darkened() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (width, height) = (96_u32, 64_u32);
    let stored = (f64::from(width), f64::from(height));
    let grey = [0.18_f32, 0.18, 0.18];
    let spread = |rgba: &[u8]| {
        let (mut low, mut high) = (u8::MAX, u8::MIN);
        for pixel in rgba.chunks_exact(4) {
            for &code in &pixel[..3] {
                low = low.min(code);
                high = high.max(code);
            }
        }
        (low, high)
    };
    for correction in [
        LensVignetting {
            amount: 60.0,
            ..LensVignetting::OFF
        },
        LensVignetting {
            amount: 100.0,
            midpoint: 20.0,
            hardness: 70.0,
            roundness: 0.0,
            offset_x: -25.0,
            offset_y: 15.0,
        },
    ] {
        let field = correction
            .field(stored, correction.offset())
            .expect("an active field");
        let mut lens = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                let point = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                lens.push(grey.map(|c| c / field.gain_at(point)));
            }
        }
        let layer = Layer {
            width,
            height,
            packed: pack_rgba16f(&lens),
            placement: DrawPlacement {
                level_scale: 1.0,
                level_origin: (0.0, 0.0),
                texel_origin: (0, 0),
                core: [0.0, 0.0, stored.0, stored.1],
            },
        };
        let gpu = upload(&compositor, &layer);
        let draws = [TileDraw {
            plane: &gpu,
            placement: layer.placement,
            correction: None,
        }];
        let reference = [layer.reference()];
        let plain = ComposeView {
            width,
            height,
            screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
            exposure_scale: 1.0,
            tone_curve: Some(ToneCurve::BASE_V4),
            tone: ToneAdjustments::IDENTITY,
            clip: None,
            lut: None,
            curves: None,
            grading: None,
            vignettes: Vignettes::OFF,
            profile: None,
            output: OutputSpace::Srgb,
        };
        let corrected = ComposeView {
            vignettes: Vignettes {
                lens: Some(field),
                ..Vignettes::OFF
            },
            ..plain
        };
        let compose = |view: &ComposeView| {
            let frame = compositor.compose_readable(view, &draws).expect("compose");
            compositor.read_rgba8(&frame).expect("readback")
        };
        let (low, high) = spread(&compose_reference(&plain, &reference));
        assert!(
            high - low > 20,
            "the synthetic vignette darkens: {low}..{high}"
        );
        for (what, rgba) in [
            ("CPU", compose_reference(&corrected, &reference)),
            ("GPU", compose(&corrected)),
        ] {
            let (low, high) = spread(&rgba);
            assert!(high - low <= 1, "{what} {correction:?}: {low}..{high}");
        }
    }
    // No vignettes: a uniform plane is exactly uniform.
    let flat = vec![grey; (width * height) as usize];
    let layer = Layer {
        width,
        height,
        packed: pack_rgba16f(&flat),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, stored.0, stored.1],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let view = ComposeView {
        width,
        height,
        screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
        exposure_scale: 1.0,
        tone_curve: Some(ToneCurve::BASE_V4),
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes::OFF,
        profile: None,
        output: OutputSpace::Srgb,
    };
    let frame = compositor.compose_readable(&view, &draws).expect("compose");
    let (low, high) = spread(&compositor.read_rgba8(&frame).expect("readback"));
    assert_eq!(low, high);
}

#[test]
fn black_white_matches_the_cpu_reference_at_every_hue() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let wheel = hue_wheel();
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let mut extreme = BlackWhite::NEUTRAL;
    extreme.mix = [100.0, -100.0, 100.0, -100.0, 100.0, -100.0, 100.0, -100.0];
    let cases = BlackWhiteFilter::ALL
        .map(BlackWhiteFilter::black_white)
        .into_iter()
        .chain([extreme]);
    for black_white in cases {
        for tone_curve in [None, Some(ToneCurve::BASE_V4), Some(ToneCurve::BASE_V19)] {
            let view = ComposeView {
                width: 48,
                height: 12,
                screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
                exposure_scale: 1.0,
                tone_curve,
                tone: ToneAdjustments {
                    black_white,
                    ..ToneAdjustments::IDENTITY
                },
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            };
            let frame = compositor.compose_readable(&view, &draws).expect("compose");
            let actual = compositor.read_rgba8(&frame).expect("readback");
            let expected = compose_reference(&view, &reference);
            assert_close(&actual, &expected, &format!("{:?}", black_white.mix));
            for pixel in actual.chunks_exact(4) {
                assert!(
                    pixel[0] == pixel[1] && pixel[1] == pixel[2],
                    "grey: {pixel:?}"
                );
            }
        }
    }
}

#[test]
fn colour_mixer_and_calibration_match_the_cpu_reference_at_every_hue() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let wheel = hue_wheel();
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let alternating = [100.0, -100.0, 100.0, -100.0, 100.0, -100.0, 100.0, -100.0];
    let extreme = ColourMixer {
        hue: alternating,
        saturation: alternating,
        luminance: alternating.map(|value: f32| -value),
    };
    let strong = Calibration {
        red_hue: -100.0,
        red_saturation: 100.0,
        green_hue: 100.0,
        green_saturation: -100.0,
        blue_hue: 60.0,
        blue_saturation: 40.0,
        shadows_tint: -100.0,
    };
    let cases = [
        (mixer_249(), Calibration::NEUTRAL),
        (ColourMixer::NEUTRAL, calibration_249()),
        (mixer_249(), calibration_249()),
        (extreme, strong),
        (
            ColourMixer {
                hue: [-100.0; 8],
                ..ColourMixer::NEUTRAL
            },
            Calibration::NEUTRAL,
        ),
    ];
    for (colour_mixer, calibration) in cases {
        // With the Tone Curve (#248) too, whose table follows the colour
        // uniform in the frame.
        for (tone_curve, curves) in [
            (None, None),
            (Some(ToneCurve::BASE_V4), None),
            (Some(ToneCurve::BASE_V4), Some(preset_curves())),
            (Some(ToneCurve::BASE_V19), None),
        ] {
            let view = ComposeView {
                width: 48,
                height: 12,
                screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
                exposure_scale: 1.0,
                tone_curve,
                tone: ToneAdjustments {
                    colour_mixer,
                    calibration,
                    ..ToneAdjustments::IDENTITY
                },
                clip: None,
                lut: None,
                curves,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            };
            let frame = compositor.compose_readable(&view, &draws).expect("compose");
            let actual = compositor.read_rgba8(&frame).expect("readback");
            let expected = compose_reference(&view, &reference);
            assert_close(
                &actual,
                &expected,
                &format!("{colour_mixer:?} {calibration:?}"),
            );
        }
    }
}

/// Process 19's hue-keeping boosts: Saturation, Vibrance and Calibration
/// pushing a saturated hue wheel at three brightnesses past the gamut's
/// edge, where the result continues in OkLab chroma or hue.
#[test]
fn signed_boosts_past_the_gamut_match_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let wheel = hue_wheel();
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let tones = [
        ToneAdjustments {
            saturation: 50.0,
            ..ToneAdjustments::IDENTITY
        },
        ToneAdjustments {
            saturation: 100.0,
            vibrance: 100.0,
            ..ToneAdjustments::IDENTITY
        },
        ToneAdjustments {
            calibration: Calibration {
                red_saturation: 100.0,
                green_saturation: 100.0,
                blue_saturation: 100.0,
                ..Calibration::NEUTRAL
            },
            ..ToneAdjustments::IDENTITY
        },
        ToneAdjustments {
            calibration: Calibration {
                red_hue: 100.0,
                blue_hue: -100.0,
                blue_saturation: 100.0,
                ..Calibration::NEUTRAL
            },
            saturation: 40.0,
            ..ToneAdjustments::IDENTITY
        },
    ];
    for (index, tone) in tones.into_iter().enumerate() {
        let prepared = tone.prepare_for(Some(ToneCurve::BASE_V19));
        assert!(
            wheel
                .iter()
                .any(|rgb| prepared.apply(*rgb).iter().any(|value| *value < 0.0)),
            "case {index} should reach past the gamut"
        );
        let view = ComposeView {
            width: 48,
            height: 12,
            screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
            exposure_scale: 1.0,
            tone_curve: Some(ToneCurve::BASE_V19),
            tone,
            clip: None,
            lut: None,
            curves: None,
            grading: None,
            vignettes: Vignettes::OFF,
            profile: None,
            output: OutputSpace::Srgb,
        };
        let frame = compositor.compose_readable(&view, &draws).expect("compose");
        let actual = compositor.read_rgba8(&frame).expect("readback");
        let expected = compose_reference(&view, &reference);
        assert_close(&actual, &expected, &format!("boost case {index}"));
    }
}

/// Process 19's signed colour: a hue wheel pushed beyond the gamut (its
/// smallest channels negative) through the colour stages, the tone
/// controls, the signed base curve and the soft gamut compression.
#[test]
fn signed_colour_matches_the_cpu_reference_beyond_the_gamut() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let wheel: Vec<[f32; 3]> = hue_wheel()
        .into_iter()
        .map(|rgb| {
            let luminance = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
            rgb.map(|value| luminance + (value - luminance) * 1.7)
        })
        .collect();
    assert!(wheel.iter().any(|rgb| rgb.iter().any(|value| *value < 0.0)));
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let mut tones: Vec<ToneAdjustments> = vec![ToneAdjustments::IDENTITY];
    tones.extend(tone_cases());
    tones.push(ToneAdjustments {
        colour_mixer: mixer_249(),
        calibration: calibration_249(),
        ..ToneAdjustments::IDENTITY
    });
    tones.push(ToneAdjustments {
        black_white: BlackWhiteFilter::Red.black_white(),
        ..ToneAdjustments::IDENTITY
    });
    for (index, tone) in tones.into_iter().enumerate() {
        for exposure_scale in [0.3, 1.0, 4.0] {
            let view = ComposeView {
                width: 48,
                height: 12,
                screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
                exposure_scale,
                tone_curve: Some(ToneCurve::BASE_V19),
                tone,
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: None,
                output: OutputSpace::Srgb,
            };
            let frame = compositor.compose_readable(&view, &draws).expect("compose");
            let actual = compositor.read_rgba8(&frame).expect("readback");
            let expected = compose_reference(&view, &reference);
            assert_close(
                &actual,
                &expected,
                &format!("case {index} x{exposure_scale}"),
            );
            if index == 0 {
                assert_ne!(
                    expected,
                    compose_reference(
                        &ComposeView {
                            tone_curve: Some(ToneCurve::BASE_V4),
                            ..view
                        },
                        &reference
                    ),
                    "signed colour changes the frame beyond the gamut"
                );
            }
        }
    }
    // A camera profile's own tone curve, signed too: beyond its domain
    // above 1 and beyond ProPhoto (a strong Saturation boost).
    let profile = synthetic_stage(1.0, true, 2);
    for saturation in [0.0, 100.0] {
        for exposure_scale in [0.3, 1.0, 4.0] {
            let view = ComposeView {
                width: 48,
                height: 12,
                screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
                exposure_scale,
                tone_curve: Some(ToneCurve::BASE_V19),
                tone: ToneAdjustments {
                    saturation,
                    ..ToneAdjustments::IDENTITY
                },
                clip: None,
                lut: None,
                curves: None,
                grading: None,
                vignettes: Vignettes::OFF,
                profile: Some(profile),
                output: OutputSpace::Srgb,
            };
            let frame = compositor.compose_readable(&view, &draws).expect("compose");
            let expected = compose_reference(&view, &reference);
            assert_close(
                &compositor.read_rgba8(&frame).expect("readback"),
                &expected,
                &format!("profile curve, saturation {saturation} x{exposure_scale}"),
            );
            assert_ne!(
                expected,
                compose_reference(
                    &ComposeView {
                        tone_curve: Some(ToneCurve::BASE_V4),
                        ..view
                    },
                    &reference
                ),
                "the signed profile curve changes the frame"
            );
        }
    }
}

/// Display P3 output: the GPU encodes P3 and process 19 compresses the
/// gamut into P3 as the export does, with and without a camera profile;
/// earlier processes convert and clip. sRGB is unchanged by the field.
#[test]
fn display_p3_output_matches_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let wheel: Vec<[f32; 3]> = hue_wheel()
        .into_iter()
        .map(|rgb| {
            let luminance = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
            rgb.map(|value| luminance + (value - luminance) * 1.7)
        })
        .collect();
    let layer = Layer {
        width: 48,
        height: 12,
        packed: pack_rgba16f(&wheel),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 48.0, 12.0],
        },
    };
    let gpu = upload(&compositor, &layer);
    let draws = [TileDraw {
        plane: &gpu,
        placement: layer.placement,
        correction: None,
    }];
    let reference = [layer.reference()];
    let profiles = [
        None,
        Some(synthetic_stage(1.0, true, 2)),
        Some(synthetic_stage(1.0, false, 1)),
    ];
    for tone_curve in [Some(ToneCurve::BASE_V19), Some(ToneCurve::BASE_V4), None] {
        for profile in profiles {
            for exposure_scale in [0.3, 1.0, 4.0] {
                let view = ComposeView {
                    width: 48,
                    height: 12,
                    screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
                    exposure_scale,
                    tone_curve,
                    tone: ToneAdjustments::IDENTITY,
                    clip: None,
                    lut: None,
                    curves: None,
                    grading: None,
                    vignettes: Vignettes::OFF,
                    profile,
                    output: OutputSpace::DisplayP3,
                };
                let what = format!(
                    "P3, {:?}, profile {}, x{exposure_scale}",
                    tone_curve.map(|curve| curve.signed),
                    profile.is_some()
                );
                let frame = compositor.compose_readable(&view, &draws).expect("compose");
                let expected = compose_reference(&view, &reference);
                assert_close(
                    &compositor.read_rgba8(&frame).expect("readback"),
                    &expected,
                    &what,
                );
                let srgb = ComposeView {
                    output: OutputSpace::Srgb,
                    ..view
                };
                assert_ne!(expected, compose_reference(&srgb, &reference), "{what}");
            }
        }
    }
}

#[test]
fn gpu_composition_matches_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (plane, tiles) = layers();
    let gpu_plane = upload(&compositor, &plane);
    let gpu_tiles: Vec<TilePlane> = tiles.iter().map(|tile| upload(&compositor, tile)).collect();
    // The binned level and the tiles with local masks (#198) too.
    let masked = views()
        .into_iter()
        .map(|(what, view)| (what, with_masks(view, (64.0, 48.0))));
    for (what, view) in views().into_iter().chain(masked) {
        let mut draws = vec![TileDraw {
            plane: &gpu_plane,
            placement: plane.placement,
            correction: None,
        }];
        let mut reference = vec![plane.reference()];
        for (tile, gpu) in tiles.iter().zip(&gpu_tiles) {
            draws.push(TileDraw {
                plane: gpu,
                placement: tile.placement,
                correction: None,
            });
            reference.push(tile.reference());
        }
        let frame = compositor.compose_readable(&view, &draws).expect("compose");
        let actual = compositor.read_rgba8(&frame).expect("readback");
        assert_close(&actual, &compose_reference(&view, &reference), what);
        // Process 4's tone curve, from deep shadows to far above white.
        for exposure_scale in [0.03, view.exposure_scale, 16.0] {
            let toned = ComposeView {
                exposure_scale,
                tone_curve: Some(ToneCurve::BASE_V4),
                ..view
            };
            let frame = compositor
                .compose_readable(&toned, &draws)
                .expect("compose");
            let actual = compositor.read_rgba8(&frame).expect("readback");
            let expected = compose_reference(&toned, &reference);
            assert_close(
                &actual,
                &expected,
                &format!("{what}, toned x{exposure_scale}"),
            );
            assert_ne!(
                expected,
                compose_reference(
                    &ComposeView {
                        tone_curve: None,
                        tone: ToneAdjustments::IDENTITY,
                        ..toned
                    },
                    &reference
                ),
                "{what}: the curve changes the frame"
            );
        }
        // The tone controls (#56), alone and together, with and without
        // the curve, from shadows to above white.
        for (index, tone) in tone_cases().into_iter().enumerate() {
            let mut changed = false;
            for (exposure_scale, tone_curve) in [
                (0.04, Some(ToneCurve::BASE_V4)),
                (0.25, Some(ToneCurve::BASE_V4)),
                (view.exposure_scale, Some(ToneCurve::BASE_V4)),
                (6.0, Some(ToneCurve::BASE_V4)),
                (view.exposure_scale, None),
            ] {
                let adjusted = ComposeView {
                    exposure_scale,
                    tone_curve,
                    tone,
                    ..view
                };
                let frame = compositor
                    .compose_readable(&adjusted, &draws)
                    .expect("compose");
                let actual = compositor.read_rgba8(&frame).expect("readback");
                let expected = compose_reference(&adjusted, &reference);
                assert_close(
                    &actual,
                    &expected,
                    &format!("{what}, tone case {index} x{exposure_scale}"),
                );
                changed |= expected
                    != compose_reference(
                        &ComposeView {
                            tone: ToneAdjustments::IDENTITY,
                            ..adjusted
                        },
                        &reference,
                    );
            }
            assert!(changed, "{what}: tone case {index} changes the frame");
        }
    }
}

/// Film grain (#265) of every size and roughness, in every view (minified,
/// 1:1, magnified, rotated, straightened, warped), on the GPU as on the CPU,
/// and with the Paint vignette and a tone curve under it.
#[test]
fn film_grain_matches_the_cpu_reference_in_every_view() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (plane, tiles) = layers();
    let gpu_plane = upload(&compositor, &plane);
    let gpu_tiles: Vec<TilePlane> = tiles.iter().map(|tile| upload(&compositor, tile)).collect();
    let mut draws = vec![TileDraw {
        plane: &gpu_plane,
        placement: plane.placement,
        correction: None,
    }];
    let mut reference = vec![plane.reference()];
    for (tile, gpu) in tiles.iter().zip(&gpu_tiles) {
        draws.push(TileDraw {
            plane: gpu,
            placement: tile.placement,
            correction: None,
        });
        reference.push(tile.reference());
    }
    let grains = [
        Grain {
            amount: 25.0,
            ..Grain::OFF
        },
        Grain {
            amount: 100.0,
            size: 0.0,
            roughness: 0.0,
        },
        Grain {
            amount: 60.0,
            size: 100.0,
            roughness: 100.0,
        },
        Grain {
            amount: 80.0,
            size: 55.0,
            roughness: 20.0,
        },
    ];
    let paint = PostCropVignette {
        amount: -40.0,
        style: VignetteStyle::Paint,
        ..PostCropVignette::OFF
    };
    for (what, view) in views() {
        let plain = ComposeView {
            tone_curve: Some(ToneCurve::BASE_V4),
            ..view
        };
        let without = compose_reference(&plain, &reference);
        for (index, grain) in grains.into_iter().enumerate() {
            for seed in [0, 0x9e37_79b9] {
                let vignettes = Vignettes {
                    grain: grain.field(seed),
                    ..Vignettes::OFF
                };
                for vignettes in [
                    vignettes,
                    Vignettes {
                        post_crop: paint.field([0.0, 0.0, 64.0, 48.0]),
                        ..vignettes
                    },
                ] {
                    let grained = ComposeView { vignettes, ..plain };
                    let frame = compositor
                        .compose_readable(&grained, &draws)
                        .expect("compose");
                    let actual = compositor.read_rgba8(&frame).expect("readback");
                    let expected = compose_reference(&grained, &reference);
                    assert_close(
                        &actual,
                        &expected,
                        &format!("{what}, grain {index}, seed {seed:#x}"),
                    );
                    if vignettes.post_crop.is_none() {
                        assert_ne!(expected, without, "{what}: grain {index} shows");
                    }
                }
            }
        }
        // Colour Grading (#267) runs before the grain, which is texture on
        // the graded picture, with the Paint vignette between them.
        let graded = ComposeView {
            grading: Some(ColourGrading {
                shadows: GradeRange {
                    hue: 210.0,
                    saturation: 50.0,
                    luminance: 10.0,
                },
                highlights: GradeRange {
                    hue: 45.0,
                    saturation: 40.0,
                    luminance: -10.0,
                },
                ..ColourGrading::NEUTRAL
            }),
            vignettes: Vignettes {
                grain: grains[3].field(7),
                post_crop: paint.field([0.0, 0.0, 64.0, 48.0]),
                ..Vignettes::OFF
            },
            ..plain
        };
        let frame = compositor
            .compose_readable(&graded, &draws)
            .expect("compose");
        let actual = compositor.read_rgba8(&frame).expect("readback");
        let expected = compose_reference(&graded, &reference);
        assert_close(&actual, &expected, &format!("{what}, graded and grained"));
        let ungraded = compose_reference(
            &ComposeView {
                grading: None,
                ..graded
            },
            &reference,
        );
        assert_ne!(
            expected, ungraded,
            "{what}: the grade shows under the grain"
        );
    }
}

/// Film grain (#265) through a keystone and a lens correction at 1:1:
/// each pixel's grain is planned for that pixel's own footprint, so two
/// pan positions show the same grain over the stored pixels both show, on
/// the CPU and on the GPU, although the densest part of each view, which
/// the views supersample for, differs.
#[test]
fn warped_grain_stays_put_while_panning() {
    let (width, height) = (320_u32, 240_u32);
    let flat = Layer {
        width,
        height,
        packed: pack_rgba16f(&vec![[0.18, 0.2, 0.22]; (width * height) as usize]),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, f64::from(width), f64::from(height)],
        },
    };
    let warp = Warp::new(
        (width, height),
        Tilt::from_sliders(-90.0, 60.0),
        [radial_k1(-60.0), 0.0, 0.0],
    )
    .expect("a warp");
    let grain = Grain {
        amount: 100.0,
        size: 0.0,
        roughness: 50.0,
    };
    let view = |origin: (f64, f64)| ComposeView {
        width: 160,
        height: 120,
        screen_to_stored: SourceMap::Warp(warp.after([1.0, 0.0, 0.0, 1.0, origin.0, origin.1])),
        exposure_scale: 1.0,
        tone_curve: Some(ToneCurve::BASE_V4),
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes {
            grain: grain.field(0x2650_0265),
            ..Vignettes::OFF
        },
        profile: None,
        output: OutputSpace::Srgb,
    };
    let shift = (120_usize, 100_usize);
    let (first, second) = (view((0.0, 0.0)), view((shift.0 as f64, shift.1 as f64)));
    // The densest parts differ: one footprint per view would change the
    // grain everywhere.
    let (dense, other) = (first.stored_per_screen(), second.stored_per_screen());
    assert!(
        dense.max(other) > 1.2 && (dense / other - 1.0).abs() > 0.05,
        "{dense} {other}"
    );
    let overlap = |a: &[u8], b: &[u8], what: &str| {
        let mut worst = 0;
        let mut shown = 0;
        for y in shift.1..120 {
            for x in shift.0..160 {
                let at = (y * 160 + x) * 4;
                let from = ((y - shift.1) * 160 + x - shift.0) * 4;
                for channel in 0..3 {
                    worst = worst.max(a[at + channel].abs_diff(b[from + channel]));
                }
                shown += usize::from(a[at] != 0);
            }
        }
        assert!(shown > 400, "{what}: the overlap shows the photo");
        assert!(worst <= 1, "{what}: the grain moved by {worst}");
    };
    let planes = [flat.reference()];
    let (cpu_first, cpu_second) = (
        compose_reference(&first, &planes),
        compose_reference(&second, &planes),
    );
    overlap(&cpu_first, &cpu_second, "CPU");
    let plain = ComposeView {
        vignettes: Vignettes::OFF,
        ..first
    };
    assert_ne!(
        cpu_first,
        compose_reference(&plain, &planes),
        "the grain shows"
    );

    let Some(compositor) = compositor() else {
        eprintln!("skipping the GPU: no compatible adapter");
        return;
    };
    let gpu_flat = upload(&compositor, &flat);
    let draws = [TileDraw {
        plane: &gpu_flat,
        placement: flat.placement,
        correction: None,
    }];
    let compose = |view: &ComposeView| {
        let frame = compositor.compose_readable(view, &draws).expect("compose");
        compositor.read_rgba8(&frame).expect("readback")
    };
    let (gpu_first, gpu_second) = (compose(&first), compose(&second));
    assert_close(&gpu_first, &cpu_first, "first view");
    assert_close(&gpu_second, &cpu_second, "second view");
    overlap(&gpu_first, &gpu_second, "GPU");
}

#[test]
fn tiles_with_halos_compose_exactly_like_one_whole_plane() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (_, tiles) = layers();
    let whole = Layer {
        width: 64,
        height: 48,
        packed: pack_rgba16f(&scene(64, 48, 0, 0)),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 64.0, 48.0],
        },
    };
    let gpu_whole = upload(&compositor, &whole);
    let gpu_tiles: Vec<TilePlane> = tiles.iter().map(|tile| upload(&compositor, tile)).collect();
    // With local masks (#198) too: they are evaluated at each pixel's
    // stored point, so tiles stay seamless.
    let masked = views()
        .into_iter()
        .map(|(what, view)| (what, with_masks(view, (64.0, 48.0))));
    for (what, view) in views().into_iter().chain(masked) {
        let tiled: Vec<TileDraw<'_>> = tiles
            .iter()
            .zip(&gpu_tiles)
            .map(|(tile, plane)| TileDraw {
                plane,
                placement: tile.placement,
                correction: None,
            })
            .collect();
        let tiled = compositor.compose_readable(&view, &tiled).expect("tiled");
        let whole = compositor
            .compose_readable(
                &view,
                &[TileDraw {
                    plane: &gpu_whole,
                    placement: whole.placement,
                    correction: None,
                }],
            )
            .expect("whole");
        assert_eq!(
            compositor.read_rgba8(&tiled).expect("tiled readback"),
            compositor.read_rgba8(&whole).expect("whole readback"),
            "{what}: tile seams are visible"
        );
    }
}

#[test]
fn missing_tiles_show_the_coarser_layer_and_outside_is_letterbox() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (plane, tiles) = layers();
    let gpu_plane = upload(&compositor, &plane);
    let gpu_tile = upload(&compositor, &tiles[0]);
    let view = ComposeView {
        width: 80,
        height: 60,
        screen_to_stored: [1.0, 0.0, 0.0, 1.0, -8.0, -6.0].into(),
        exposure_scale: 1.0,
        tone_curve: None,
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes::OFF,
        profile: None,
        output: OutputSpace::Srgb,
    };
    let plane_draw = TileDraw {
        plane: &gpu_plane,
        placement: plane.placement,
        correction: None,
    };
    let tile_draw = TileDraw {
        plane: &gpu_tile,
        placement: tiles[0].placement,
        correction: None,
    };
    let only_plane = compositor
        .compose_readable(&view, &[plane_draw])
        .expect("plane");
    let plane_draw = TileDraw {
        plane: &gpu_plane,
        placement: plane.placement,
        correction: None,
    };
    let with_tile = compositor
        .compose_readable(&view, &[plane_draw, tile_draw])
        .expect("plane and tile");
    let only_plane = compositor.read_rgba8(&only_plane).expect("readback");
    let with_tile = compositor.read_rgba8(&with_tile).expect("readback");
    let pixel = |bytes: &[u8], x: usize, y: usize| bytes[(y * 80 + x) * 4..][..4].to_vec();
    // Screen (2, 2) is outside the image.
    assert_eq!(pixel(&with_tile, 2, 2), vec![14, 15, 13, 255]);
    // Stored (50, 40) lies in a tile that is not resident: the plane shows.
    assert_eq!(pixel(&with_tile, 58, 46), pixel(&only_plane, 58, 46));
    // The resident tile's detail replaces the binned plane.
    let differs = (0..32)
        .flat_map(|y| (0..32).map(move |x| (x + 8, y + 6)))
        .any(|(x, y)| pixel(&with_tile, x, y) != pixel(&only_plane, x, y));
    assert!(differs, "the resident tile must replace the coarse plane");

    // The app's theme sets the letterbox; it is kept off code 0 and 255
    // (which the clipping overlay marks) and leaves the photo alone.
    assert_eq!(compositor.letterbox(), [14, 15, 13, 255]);
    assert!(compositor.set_letterbox([0, 128, 255]));
    assert!(!compositor.set_letterbox([1, 128, 254]), "the same colour");
    let plane_draw = TileDraw {
        plane: &gpu_plane,
        placement: plane.placement,
        correction: None,
    };
    let tile_draw = TileDraw {
        plane: &gpu_tile,
        placement: tiles[0].placement,
        correction: None,
    };
    let themed = compositor
        .compose_readable(&view, &[plane_draw, tile_draw])
        .expect("themed");
    let themed = compositor.read_rgba8(&themed).expect("readback");
    for (before, after) in with_tile.chunks(4).zip(themed.chunks(4)) {
        if before == [14, 15, 13, 255] {
            assert_eq!(after, [1, 128, 254, 255], "the letterbox follows");
        } else {
            assert_eq!(after, before, "photo pixels are unchanged");
        }
    }
}

#[test]
fn the_linear_stage_applies_its_matrix_into_a_new_plane() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let source = Layer {
        width: 4,
        height: 2,
        packed: pack_rgba16f(&[[0.2, 0.4, 0.1]; 8]),
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, 4.0, 2.0],
        },
    };
    let input = upload(&compositor, &source);
    let warm = compositor.apply_linear(&input, [2.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.5]);
    assert_eq!((warm.width(), warm.height()), (4, 2));
    let view = ComposeView {
        width: 4,
        height: 2,
        screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
        exposure_scale: 1.0,
        tone_curve: None,
        tone: ToneAdjustments::IDENTITY,
        clip: None,
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes::OFF,
        profile: None,
        output: OutputSpace::Srgb,
    };
    let frame = compositor
        .compose_readable(
            &view,
            &[TileDraw {
                plane: &warm,
                placement: source.placement,
                correction: None,
            }],
        )
        .expect("compose");
    let expected = Layer {
        packed: pack_rgba16f(&[[0.4, 0.4, 0.05]; 8]),
        ..source
    };
    assert_close(
        &compositor.read_rgba8(&frame).expect("readback"),
        &compose_reference(&view, &[expected.reference()]),
        "linear stage",
    );
}

#[test]
fn per_draw_colour_correction_matches_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (plane, tiles) = layers();
    let gpu_plane = upload(&compositor, &plane);
    let gpu_tiles: Vec<TilePlane> = tiles.iter().map(|tile| upload(&compositor, tile)).collect();
    // A warming white balance change, as the Develop view draws a tile
    // developed under the previous one; only some draws are corrected.
    let warm = [1.18, -0.12, -0.02, 0.03, 0.98, -0.01, 0.01, -0.06, 0.78];
    let identity = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    for (what, view) in views() {
        let mut draws = vec![TileDraw {
            plane: &gpu_plane,
            placement: plane.placement,
            correction: Some(warm),
        }];
        let mut reference = vec![ReferencePlane {
            correction: Some(warm),
            ..plane.reference()
        }];
        for (index, (tile, gpu)) in tiles.iter().zip(&gpu_tiles).enumerate() {
            let correction = (index % 2 == 0).then_some(warm);
            draws.push(TileDraw {
                plane: gpu,
                placement: tile.placement,
                correction,
            });
            reference.push(ReferencePlane {
                correction,
                ..tile.reference()
            });
        }
        let frame = compositor.compose_readable(&view, &draws).expect("compose");
        let actual = compositor.read_rgba8(&frame).expect("readback");
        let expected = compose_reference(&view, &reference);
        assert_close(&actual, &expected, what);
        let uncorrected: Vec<ReferencePlane<'_>> = reference
            .iter()
            .map(|plane| ReferencePlane {
                correction: None,
                ..*plane
            })
            .collect();
        assert_ne!(expected, compose_reference(&view, &uncorrected), "{what}");
        // An identity correction draws like none.
        let plain: Vec<TileDraw<'_>> = draws
            .iter()
            .map(|draw| TileDraw {
                plane: draw.plane,
                placement: draw.placement,
                correction: draw.correction.map(|_| identity),
            })
            .collect();
        let frame = compositor.compose_readable(&view, &plain).expect("compose");
        let actual = compositor.read_rgba8(&frame).expect("readback");
        assert_close(&actual, &compose_reference(&view, &uncorrected), what);
    }
}

/// A noisy, edgy scene: the checker edges exercise the sharpening threshold
/// and limit, the per-pixel noise the chroma bilateral's range weights.
fn noisy_scene(width: u32, height: u32) -> Vec<[f32; 3]> {
    let mut state = 0x9e37_79b9_u32;
    let mut noise = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state as f32 / u32::MAX as f32 - 0.5) * 0.04
    };
    scene(width, height, 0, 0)
        .into_iter()
        .map(|pixel| pixel.map(|value| (value + noise()).max(0.0)))
        .map(|pixel| pixel.map(|value| f16::from_f32(value).to_f32()))
        .collect()
}

#[test]
fn the_spatial_stage_matches_its_cpu_reference_at_every_level_scale() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let look = SpatialLook::for_process(ProcessVersion::V6).expect("process 6 has a look");
    let (width, height) = (61, 37);
    let pixels = noisy_scene(width, height);
    let input = compositor
        .upload_plane(width, height, &pack_rgba16f(&pixels))
        .expect("upload");
    for (iso, scale) in [
        (Some(100), 1.0),
        (Some(3200), 1.0),
        (None, 0.5),
        (Some(800), 0.25),
    ] {
        let kernel = look.kernel(iso, scale);
        let output = compositor.apply_spatial(&input, &kernel);
        assert_eq!((output.width(), output.height()), (width, height));
        let gpu = compositor.read_plane(&output).expect("readback");
        let cpu = kernel.apply(width as usize, height as usize, &pixels);
        let mut worst = 0.0_f32;
        for (actual, expected) in gpu.iter().zip(&cpu) {
            for c in 0..3 {
                let error = (actual[c] - expected[c]).abs() / expected[c].abs().max(0.05);
                worst = worst.max(error);
            }
        }
        // f16 storage of the output alone accounts for about 5e-4.
        assert!(
            worst < 2e-3,
            "iso {iso:?} scale {scale}: relative error {worst}"
        );
        assert!(
            gpu.iter().zip(&pixels).any(|(out, in_)| out != in_),
            "the stage must change the plane"
        );
    }
}

/// The sharpening controls (#127), Masking's edge mask and the mask and
/// detail previews match the CPU twin, at full and coarse level scales.
#[test]
fn sharpening_controls_masking_and_previews_match_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (width, height) = (61, 37);
    let pixels = noisy_scene(width, height);
    let input = compositor
        .upload_plane(width, height, &pack_rgba16f(&pixels))
        .expect("upload");
    let controls = |amount, radius, detail, masking| SharpeningControls {
        amount,
        radius,
        detail,
        masking,
    };
    let mut masked = 0;
    for (sharpening, iso, scale) in [
        (controls(150.0, 3.0, 100.0, 0.0), Some(100), 1.0),
        (controls(90.0, 0.5, 0.0, 0.0), Some(1600), 1.0),
        (controls(120.0, 1.5, 60.0, 50.0), Some(100), 1.0),
        (controls(60.0, 3.0, 25.0, 100.0), Some(3200), 1.0),
        (controls(150.0, 2.0, 80.0, 80.0), Some(400), 0.5),
        (controls(150.0, 1.0, 25.0, 30.0), None, 0.25),
    ] {
        let look = SpatialLook::BASE_V6.with_sharpening(sharpening);
        for preview in [
            SpatialPreview::Off,
            SpatialPreview::Mask,
            SpatialPreview::Detail,
        ] {
            let kernel = look.kernel(iso, scale).with_preview(preview);
            masked += usize::from(kernel.is_masked());
            let gpu = compositor
                .read_plane(&compositor.apply_spatial(&input, &kernel))
                .expect("readback");
            let cpu = kernel.apply(width as usize, height as usize, &pixels);
            let mut worst = 0.0_f32;
            for (actual, expected) in gpu.iter().zip(&cpu) {
                for c in 0..3 {
                    let error = (actual[c] - expected[c]).abs() / expected[c].abs().max(0.05);
                    worst = worst.max(error);
                }
            }
            assert!(
                worst < 2e-3,
                "{sharpening:?} iso {iso:?} scale {scale} {preview:?}: relative error {worst}"
            );
        }
    }
    assert_eq!(masked, 4 * 3, "the masked pipelines ran");
}

/// Bright specular patches on a dark, noisy ground, each with a purple
/// fringe on one side and a green one on the other (#173), quantised to
/// the planes' f16.
fn fringed_scene(width: u32, height: u32) -> Vec<[f32; 3]> {
    let mut pixels = noisy_scene(width, height)
        .into_iter()
        .map(|pixel| pixel.map(|value| value * 0.2))
        .collect::<Vec<_>>();
    for (cx, cy, size) in [(12, 10, 6), (40, 20, 9), (25, 28, 4)] {
        for y in 0..height as i32 {
            for x in 0..width as i32 {
                let (dx, dy) = (x - cx, y - cy);
                let ring = dx.abs().max(dy.abs());
                let pixel = &mut pixels[(y as u32 * width + x as u32) as usize];
                if ring < size {
                    *pixel = [5.0, 4.8, 4.6];
                } else if ring < size + 3 {
                    *pixel = if dx > 0 {
                        [0.16, 0.04, 0.3]
                    } else {
                        [0.05, 0.14, 0.04]
                    };
                }
            }
        }
    }
    pixels
        .into_iter()
        .map(|pixel| pixel.map(|value| f16::from_f32(value).to_f32()))
        .collect()
}

/// Lens ▸ Defringe (#173) matches its CPU twin alone and as the spatial
/// stage's pre-pass, at full and coarse level scales; off, the stage runs
/// exactly its old passes.
#[test]
fn defringe_matches_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (width, height) = (61, 41);
    let pixels = fringed_scene(width, height);
    let input = compositor
        .upload_plane(width, height, &pack_rgba16f(&pixels))
        .expect("upload");
    let base = SpatialLook::for_process(ProcessVersion::LATEST).expect("a look");
    let off = compositor
        .read_plane(&compositor.apply_spatial(&input, &base.kernel(Some(200), 1.0)))
        .expect("readback");
    let zero = compositor
        .read_plane(
            &compositor.apply_spatial(
                &input,
                &base
                    .with_defringe(DefringeControls::OFF)
                    .kernel(Some(200), 1.0),
            ),
        )
        .expect("readback");
    assert_eq!(off, zero, "Defringe off is the old stage bit for bit");
    for (controls, scale) in [
        (
            DefringeControls {
                purple_amount: 8.0,
                ..DefringeControls::OFF
            },
            1.0,
        ),
        (
            DefringeControls {
                purple_amount: 20.0,
                green_amount: 20.0,
                ..DefringeControls::OFF
            },
            1.0,
        ),
        (
            DefringeControls {
                purple_amount: 6.0,
                purple_hue_min: 260.0,
                purple_hue_max: 20.0,
                green_amount: 14.0,
                green_hue_min: 70.0,
                green_hue_max: 170.0,
            },
            0.5,
        ),
        (
            DefringeControls {
                purple_amount: 20.0,
                green_amount: 20.0,
                ..DefringeControls::OFF
            },
            0.25,
        ),
    ] {
        let alone = controls.kernel(scale);
        let gpu = compositor
            .read_plane(&compositor.apply_defringe(&input, &alone))
            .expect("readback");
        let cpu = alone.apply(width as usize, height as usize, &pixels);
        let worst = worst_relative_error(&gpu, &cpu);
        assert!(worst < 2e-3, "{controls:?} {scale}: relative error {worst}");
        assert!(cpu != pixels, "{controls:?} {scale}: the fringes change");

        let kernel = base.with_defringe(controls).kernel(Some(200), scale);
        let gpu = compositor
            .read_plane(&compositor.apply_spatial(&input, &kernel))
            .expect("readback");
        let cpu = kernel.apply(width as usize, height as usize, &pixels);
        let worst = worst_relative_error(&gpu, &cpu);
        assert!(
            worst < 3e-3,
            "{controls:?} {scale} in the stage: relative error {worst}"
        );

        // Under a mask with local Texture and Clarity (#198) the pre-pass
        // still runs first, and the rich passes filter its output.
        let masks = LocalMasks::new([LocalMask {
            parts: LocalParts::NONE,
            shape: LocalShape::Radial {
                centre: (0.4, 0.45),
                radius: (0.3, 0.35),
                angle: 0.0,
                feather: 0.5,
                roundness: 1.0,
            },
            invert: false,
            edits: LocalEdits {
                texture: 40.0,
                clarity: 30.0,
                ..LocalEdits::NONE
            },
        }]);
        let (texture, clarity) = masks.detail_terms();
        let step = 1.0 / scale;
        let frame = (f64::from(width) * step, f64::from(height) * step);
        let fields = masks.detail_fields(frame, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let detail = LocalDetail {
            fields: &fields,
            scene: RangeScene::IDENTITY,
            texture: 0.0,
            clarity: 0.0,
            first: (0.5 * step, 0.5 * step),
            step: (step, step),
        };
        let (bw, bh, level) = binned(width, height, &pixels, 4);
        let clarity_base =
            ClarityBase::from_binned(bw, bh, &level, 4, (0, 0), base.sharpening.floor);
        let uploaded = compositor.upload_clarity_base(&clarity_base);
        let placement = clarity_base.placement(detail.first, (step, step));
        let local = base
            .with_defringe(controls)
            .with_local(LocalTerms { texture, clarity })
            .kernel(Some(200), scale);
        assert!(local.defringe.is_active() && local.is_local());
        let gpu = compositor
            .read_plane(&compositor.apply_spatial_local(
                &input,
                &local,
                Some((&uploaded, placement)),
                Some(&detail),
            ))
            .expect("readback");
        let cpu = local.apply_local(
            width as usize,
            height as usize,
            &pixels,
            Some(ClaritySampling {
                base: &clarity_base,
                placement,
            }),
            Some(detail),
        );
        let worst = worst_relative_error(&gpu, &cpu);
        assert!(
            worst < 3e-3,
            "{controls:?} {scale} under a mask: relative error {worst}"
        );
        let undefringed = base
            .with_local(LocalTerms { texture, clarity })
            .kernel(Some(200), scale)
            .apply_local(
                width as usize,
                height as usize,
                &pixels,
                Some(ClaritySampling {
                    base: &clarity_base,
                    placement,
                }),
                Some(detail),
            );
        assert!(
            cpu != undefringed,
            "{controls:?} {scale}: Defringe runs under a mask"
        );
    }
}

/// Detail ▸ Noise Reduction (#321) matches its CPU twin alone, as the
/// stage's first pre-pass and as the mask preview, at full and coarse level
/// scales; the defaults are process 16's passes bit for bit; tiles cut with
/// the stage's full reach agree with the whole plane exactly, and repeated
/// runs are identical.
#[test]
fn noise_reduction_matches_the_cpu_reference_and_is_tile_safe() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (width, height) = (67, 45);
    let pixels = noisy_scene(width, height);
    let input = compositor
        .upload_plane(width, height, &pack_rgba16f(&pixels))
        .expect("upload");
    let base = SpatialLook::for_process(ProcessVersion::V17).expect("a look");
    let plain = compositor
        .read_plane(&compositor.apply_spatial(&input, &base.kernel(Some(3200), 1.0)))
        .expect("readback");
    let defaults = compositor
        .read_plane(
            &compositor.apply_spatial(
                &input,
                &base
                    .with_noise_reduction(NoiseReductionControls::DEFAULT)
                    .kernel(Some(3200), 1.0),
            ),
        )
        .expect("readback");
    assert_eq!(
        plain, defaults,
        "the defaults are the old stage bit for bit"
    );
    for (controls, iso, scale) in [
        (
            NoiseReductionControls {
                luminance: 50.0,
                ..NoiseReductionControls::DEFAULT
            },
            Some(3200),
            1.0,
        ),
        (
            NoiseReductionControls {
                luminance: 100.0,
                luminance_detail: 20.0,
                luminance_contrast: 60.0,
                colour: 60.0,
                colour_detail: 80.0,
                colour_smoothness: 100.0,
            },
            Some(12_800),
            1.0,
        ),
        (
            NoiseReductionControls {
                luminance: 70.0,
                colour_smoothness: 0.0,
                ..NoiseReductionControls::DEFAULT
            },
            Some(6400),
            0.5,
        ),
        (
            NoiseReductionControls {
                luminance: 40.0,
                colour: 0.0,
                ..NoiseReductionControls::DEFAULT
            },
            None,
            0.25,
        ),
    ] {
        let what = format!("{controls:?} iso {iso:?} scale {scale}");
        let kernel = base.with_noise_reduction(controls).kernel(iso, scale);
        assert!(kernel.noise.is_active(), "{what}");
        let gpu = compositor
            .read_plane(&compositor.apply_noise(&input, &kernel.noise))
            .expect("readback");
        let cpu = kernel.noise.apply(width as usize, height as usize, &pixels);
        let worst = worst_relative_error(&gpu, &cpu);
        assert!(worst < 2e-3, "{what}: relative error {worst}");
        assert!(cpu != pixels, "{what}: the pass smooths");

        let gpu = compositor
            .read_plane(&compositor.apply_spatial(&input, &kernel))
            .expect("readback");
        // The stage is the pre-pass's plane run through the old passes; the
        // pre-pass's plane is within one f16 step of the CPU's, which those
        // passes may sharpen, so the CPU twin is fed the GPU's own plane.
        let denoised = compositor.apply_noise(&input, &kernel.noise);
        let mut rest = kernel;
        rest.noise = image_domain::NoiseReductionKernel::OFF;
        let chained = compositor
            .read_plane(&compositor.apply_spatial(&denoised, &rest))
            .expect("readback");
        assert_eq!(gpu, chained, "{what}: the pre-pass feeds the old passes");
        let plane = compositor.read_plane(&denoised).expect("readback");
        let cpu = rest.apply(width as usize, height as usize, &plane);
        let worst = worst_relative_error(&gpu, &cpu);
        assert!(worst < 2e-3, "{what} in the stage: relative error {worst}");
        let whole = kernel.apply(width as usize, height as usize, &pixels);
        let worst = worst_relative_error(&gpu, &whole);
        assert!(worst < 1e-2, "{what} against the CPU stage: {worst}");

        let preview = kernel.with_preview(SpatialPreview::Noise);
        let gpu = compositor
            .read_plane(&compositor.apply_spatial(&input, &preview))
            .expect("readback");
        let cpu = preview.apply(width as usize, height as usize, &pixels);
        let worst = gpu
            .iter()
            .zip(&cpu)
            .flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs()))
            .fold(0.0_f32, f32::max);
        assert!(worst < 2e-3, "{what} mask: error {worst}");

        // Tiles: any crop with the stage's full reach around its core
        // renders that core exactly as the whole plane does, and a second
        // run is bit for bit the first.
        let again = compositor
            .read_plane(&compositor.apply_spatial(&input, &kernel))
            .expect("readback");
        assert_eq!(
            gpu_whole(&compositor, &input, &kernel),
            again,
            "{what}: deterministic"
        );
        let reach = kernel.full_reach() as usize;
        for (x0, y0, w, h) in [
            (0_usize, 0_usize, 30, 25),
            (17, 9, 33, 28),
            (37, 20, 30, 25),
        ] {
            let (cx0, cy0) = (x0.saturating_sub(reach), y0.saturating_sub(reach));
            let cx1 = (x0 + w + reach).min(width as usize);
            let cy1 = (y0 + h + reach).min(height as usize);
            let (cw, ch) = (cx1 - cx0, cy1 - cy0);
            let crop: Vec<[f32; 3]> = (cy0..cy1)
                .flat_map(|y| (cx0..cx1).map(move |x| (x, y)))
                .map(|(x, y)| pixels[y * width as usize + x])
                .collect();
            let tile = compositor
                .upload_plane(cw as u32, ch as u32, &pack_rgba16f(&crop))
                .expect("upload");
            let out = compositor
                .read_plane(&compositor.apply_spatial(&tile, &kernel))
                .expect("readback");
            for y in y0..(y0 + h).min(height as usize) {
                for x in x0..(x0 + w).min(width as usize) {
                    assert_eq!(
                        out[(y - cy0) * cw + (x - cx0)],
                        again[y * width as usize + x],
                        "{what}: seam at ({x}, {y}) in the tile at ({x0}, {y0})"
                    );
                }
            }
        }
    }
}

fn gpu_whole(
    compositor: &TiledCompositor,
    input: &TilePlane,
    kernel: &SpatialKernel,
) -> Vec<[f32; 3]> {
    compositor
        .read_plane(&compositor.apply_spatial(input, kernel))
        .expect("readback")
}

#[test]
fn the_parallel_cpu_compose_is_identical_to_the_reference() {
    let (plane, tiles) = layers();
    let mut reference = vec![plane.reference()];
    reference.extend(tiles.iter().map(Layer::reference));
    for (what, view) in views() {
        let expected = compose_reference(&view, &reference);
        for threads in [1, 3, 7, 1000] {
            assert_eq!(
                compose_reference_parallel(&view, &reference, threads),
                expected,
                "{what} on {threads} threads"
            );
        }
    }
}

/// Frames come from an exact-size pool with a byte cap, and composing
/// never reads anything back (#25).
#[test]
fn frames_are_pooled_within_a_byte_cap_and_composing_never_reads_back() {
    let Some((device, queue)) = device() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (_, view) = views().remove(1);
    let frame_bytes = u64::from(view.width) * u64::from(view.height) * 4;
    // Room for two frames of this size.
    let compositor =
        TiledCompositor::with_frame_pool(device, queue, 2 * frame_bytes).expect("compositor");
    let (plane, _) = layers();
    let gpu_plane = upload(&compositor, &plane);
    let draws = [TileDraw {
        plane: &gpu_plane,
        placement: plane.placement,
        correction: None,
    }];
    let reference = compose_reference(&view, &[plane.reference()]);

    // A slider drag: each tick replaces the frame on screen.
    let mut shown = compositor.compose(&view, &draws).expect("compose");
    for tick in 0..20 {
        let next = compositor
            .compose(
                &ComposeView {
                    exposure_scale: 0.5 + tick as f32 * 0.05,
                    ..view
                },
                &draws,
            )
            .expect("compose");
        assert!(
            !std::sync::Arc::ptr_eq(&next, &shown),
            "never the frame on screen"
        );
        shown = next;
    }
    let stats = compositor.frame_pool();
    assert_eq!((stats.allocations, stats.reuses), (2, 19), "{stats:?}");
    assert_eq!((stats.textures, stats.in_use), (2, 1), "{stats:?}");
    assert_eq!(stats.bytes, 2 * frame_bytes);
    assert_eq!(compositor.readbacks(), (0, 0), "a drag never reads back");

    // Beyond the cap, frames are made outside the pool and freed on drop.
    let held = compositor.compose(&view, &draws).expect("compose");
    let extra = compositor.compose(&view, &draws).expect("compose");
    let stats = compositor.frame_pool();
    assert_eq!(stats.unpooled, 1, "{stats:?}");
    assert!(stats.high_water <= stats.budget, "{stats:?}");
    drop((held, extra));

    // A reused frame shows only what was composed into it.
    let readable = compositor.compose_readable(&view, &draws).expect("compose");
    drop(readable);
    let readable = compositor.compose_readable(&view, &draws).expect("compose");
    assert_close(
        &compositor.read_rgba8(&readable).expect("readback"),
        &reference,
        "reused frame",
    );
    assert_eq!(compositor.readbacks(), (1, frame_bytes));

    // A resize leaves frames of the old size behind; they make room.
    drop((shown, readable));
    let resized = ComposeView {
        width: view.width * 2,
        ..view
    };
    let _wide = compositor.compose(&resized, &draws).expect("compose");
    let stats = compositor.frame_pool();
    assert!(
        stats.evictions >= 1 && stats.bytes <= stats.budget,
        "{stats:?}"
    );
    compositor.trim_frame_pool();
    assert_eq!(
        compositor.frame_pool().in_use,
        compositor.frame_pool().textures
    );
}

/// A drag tick's stage runs (#138): recorded, and submitted in batches of
/// [`STAGE_RUNS_PER_SUBMIT`] or with the compose that draws them, which
/// submits the rest and the frame at once; their intermediates come from a
/// pool. The outputs are bit-identical to runs submitted and read back one
/// at a time.
#[test]
fn stage_runs_share_pooled_intermediates_and_batch_their_submits_bit_for_bit() {
    let Some(alone) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let Some(batched) = compositor() else {
        return;
    };
    let sizes = [(61, 37), (61, 37), (40, 52), (61, 37), (40, 52), (61, 37)];
    let kernels = [
        SpatialLook::BASE_V6.kernel(Some(400), 1.0),
        SpatialLook::BASE_V6
            .with_sharpening(SharpeningControls {
                amount: 120.0,
                masking: 40.0,
                ..SharpeningControls::DEFAULT
            })
            .kernel(Some(100), 0.5),
    ];
    let runs: Vec<_> = sizes
        .iter()
        .enumerate()
        .map(|(index, &(width, height))| {
            let pixels = noisy_scene(width, height);
            let kernel = kernels[index % 2];
            let matrix = [1.1, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.05, 0.9];
            (width, height, pack_rgba16f(&pixels), kernel, matrix)
        })
        .collect();

    let expected: Vec<Vec<u16>> = runs
        .iter()
        .map(|(width, height, rgba16f, kernel, matrix)| {
            let input = alone
                .upload_plane(*width, *height, rgba16f)
                .expect("upload");
            let linear = alone.apply_linear(&input, *matrix);
            alone.wait_idle().expect("idle");
            let output = alone.apply_spatial(&linear, kernel);
            alone.read_plane_rgba16f(&output).expect("readback")
        })
        .collect();

    let submits = batched.submits();
    let outputs: Vec<TilePlane> = runs
        .iter()
        .map(|(width, height, rgba16f, kernel, matrix)| {
            let input = batched
                .upload_plane(*width, *height, rgba16f)
                .expect("upload");
            batched.apply_spatial(&batched.apply_linear(&input, *matrix), kernel)
        })
        .collect();
    // Six linear and six spatial runs: one full batch went, four wait.
    let recorded = 2 * runs.len() as u64;
    let batches = recorded / u64::from(STAGE_RUNS_PER_SUBMIT);
    assert_eq!((recorded, batches), (12, 1));
    assert_eq!(
        batched.submits(),
        submits + batches,
        "stage runs are recorded and submitted in batches"
    );
    let (_, view) = views().remove(0);
    let draws: Vec<TileDraw<'_>> = outputs
        .iter()
        .map(|plane| TileDraw {
            plane,
            placement: DrawPlacement {
                level_scale: 1.0,
                level_origin: (0.0, 0.0),
                texel_origin: (0, 0),
                core: [
                    0.0,
                    0.0,
                    f64::from(plane.width()),
                    f64::from(plane.height()),
                ],
            },
            correction: None,
        })
        .collect();
    let _frame = batched.compose(&view, &draws).expect("compose");
    assert_eq!(
        batched.submits(),
        submits + batches + 1,
        "the compose submits the rest with the frame"
    );

    let scratch = batched.spatial_scratch_pool();
    // One set per size and mask, reused by every later run.
    assert_eq!((scratch.allocations, scratch.reuses), (3, 3), "{scratch:?}");
    for (index, output) in outputs.iter().enumerate() {
        assert!(
            batched.read_plane_rgba16f(output).expect("readback") == expected[index],
            "run {index} differs from the run submitted alone"
        );
    }
    batched.trim_frame_pool();
    assert_eq!(batched.spatial_scratch_pool().textures, 0);
}

/// The histogram of a composed frame (#144) counts the same display codes
/// on the GPU as its CPU reference over the photo's pixels, and the
/// clipping overlay marks the same pixels; neither reads a frame back.
#[test]
fn histogram_and_clipping_overlay_match_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    if !compositor.has_histogram() {
        eprintln!("skipping: no compute shaders");
        return;
    }
    let (plane, tiles) = layers();
    let gpu_plane = upload(&compositor, &plane);
    let gpu_tiles: Vec<TilePlane> = tiles.iter().map(|tile| upload(&compositor, tile)).collect();
    let mut draws = vec![TileDraw {
        plane: &gpu_plane,
        placement: plane.placement,
        correction: None,
    }];
    for (tile, gpu) in tiles.iter().zip(&gpu_tiles) {
        draws.push(TileDraw {
            plane: gpu,
            placement: tile.placement,
            correction: None,
        });
    }
    // The scene's level-1 frame, in stored pixels.
    let developed = (64, 48);
    let sides = [
        ClippingOverlay::BOTH,
        ClippingOverlay {
            highlights: true,
            shadows: false,
        },
        ClippingOverlay {
            highlights: false,
            shadows: true,
        },
    ];
    for (what, view) in views() {
        for exposure_scale in [0.0005_f32, 1.0, 3.0] {
            let view = ComposeView {
                exposure_scale,
                ..view
            };
            let frame = compositor.compose_readable(&view, &draws).expect("compose");
            let rgba8 = compositor.read_rgba8(&frame).expect("readback");
            let readbacks = compositor.readbacks();
            let submits = compositor.submits();
            let pending = compositor
                .histogram(&frame, &view, developed)
                .expect("histogram");
            assert_eq!(compositor.submits(), submits + 1, "one submit (#138)");
            let gpu = compositor.wait_histogram(&pending).expect("histogram");
            let cpu = histogram_reference(&view, developed, &rgba8);
            let edge = u64::from(2 * (view.width + view.height));
            let off: u64 = gpu
                .channels()
                .iter()
                .zip(cpu.channels())
                .flat_map(|(a, b)| a.iter().zip(b.iter()))
                .map(|(a, b)| u64::from(a.abs_diff(*b)))
                .sum();
            assert!(
                off <= 4 * edge,
                "{what} x{exposure_scale}: {off} counts off ({gpu:?} vs {cpu:?})"
            );
            assert!(cpu.pixels() > 0, "{what}: the photo shows");
            assert!(
                cpu.pixels() <= u64::from(view.width * view.height),
                "{what}"
            );
            if exposure_scale > 2.0 {
                assert!(
                    gpu.highlights().iter().any(|&count| count > 0),
                    "{what}: x3 clips highlights"
                );
            }
            if exposure_scale < 0.01 {
                assert!(
                    gpu.shadows().iter().any(|&count| count > 0),
                    "{what}: x0.0005 crushes shadows"
                );
            }
            for sides in sides {
                let marked = compositor
                    .clipping_overlay(&frame, sides, true)
                    .expect("overlay");
                let mut expected = rgba8.clone();
                apply_clipping_overlay(&mut expected, view.width, sides);
                assert_eq!(
                    compositor.read_rgba8(&marked).expect("readback"),
                    expected,
                    "{what} x{exposure_scale} {sides:?}"
                );
            }
            assert_eq!(
                compositor.readbacks().0,
                readbacks.0 + sides.len() as u64,
                "only the test reads frames back"
            );
        }
    }
    assert!(compositor.histogram_readbacks() > 0);
}

/// Averages `factor × factor` blocks of a plane: a stand-in for the
/// pyramid's coarsest binned level, from which Clarity's base is built.
fn binned(width: u32, height: u32, pixels: &[[f32; 3]], factor: u32) -> (u32, u32, Vec<[f32; 3]>) {
    let (w, h) = (width.div_ceil(factor), height.div_ceil(factor));
    let mut sums = vec![([0.0_f32; 3], 0_u32); (w * h) as usize];
    for y in 0..height {
        for x in 0..width {
            let sum = &mut sums[((y / factor) * w + x / factor) as usize];
            let pixel = pixels[(y * width + x) as usize];
            for (total, value) in sum.0.iter_mut().zip(pixel) {
                *total += value;
            }
            sum.1 += 1;
        }
    }
    let level = sums
        .into_iter()
        .map(|(sum, count)| sum.map(|value| value / count as f32))
        .collect();
    (w, h, level)
}

fn worst_relative_error(gpu: &[[f32; 3]], cpu: &[[f32; 3]]) -> f32 {
    let mut worst = 0.0_f32;
    for (actual, expected) in gpu.iter().zip(cpu) {
        for c in 0..3 {
            let error = (actual[c] - expected[c]).abs() / expected[c].abs().max(0.05);
            worst = worst.max(error);
        }
    }
    worst
}

/// Texture and Clarity (#128), positive and negative, with and without
/// Masking's edge mask and the previews, match the CPU twin at full and
/// coarse level scales, Clarity reading the photo's base through the
/// plane's placement on it.
#[test]
fn texture_and_clarity_match_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (width, height) = (61, 37);
    let pixels = noisy_scene(width, height);
    let input = compositor
        .upload_plane(width, height, &pack_rgba16f(&pixels))
        .expect("upload");
    let (bw, bh, level) = binned(width, height, &pixels, 4);
    let floor = SpatialLook::BASE_V6.sharpening.floor;
    let base = ClarityBase::from_binned(bw, bh, &level, 4, (0, 0), floor);
    let uploaded = compositor.upload_clarity_base(&base);
    let presence = |texture, clarity| PresenceControls {
        texture,
        clarity,
        ..PresenceControls::DEFAULT
    };
    let mut runs = 0;
    for (controls, masking, iso, scale) in [
        (presence(100.0, 0.0), 0.0, Some(100), 1.0),
        (presence(-100.0, 0.0), 0.0, Some(1600), 1.0),
        (presence(0.0, 100.0), 0.0, Some(100), 1.0),
        (presence(0.0, -100.0), 60.0, Some(100), 1.0),
        (presence(55.0, -40.0), 0.0, Some(400), 0.5),
        (presence(-70.0, 85.0), 80.0, None, 0.25),
    ] {
        let look = SpatialLook::BASE_V6
            .with_sharpening(SharpeningControls {
                masking,
                ..SharpeningControls::DEFAULT
            })
            .with_presence(controls);
        // Plane pixel `i`'s centre is developed pixel `(i + 0.5) / scale`.
        let placement = base.placement((0.5 / scale, 0.5 / scale), (1.0 / scale, 1.0 / scale));
        for preview in [
            SpatialPreview::Off,
            SpatialPreview::Mask,
            SpatialPreview::Detail,
        ] {
            let kernel = look.kernel(iso, scale).with_preview(preview);
            assert!(kernel.is_rich());
            let gpu = compositor
                .read_plane(&compositor.apply_spatial_with(
                    &input,
                    &kernel,
                    Some((&uploaded, placement)),
                ))
                .expect("readback");
            let cpu = kernel.apply_with(
                width as usize,
                height as usize,
                &pixels,
                Some(ClaritySampling {
                    base: &base,
                    placement,
                }),
            );
            let worst = worst_relative_error(&gpu, &cpu);
            assert!(
                worst < 2e-3,
                "{controls:?} masking {masking} iso {iso:?} scale {scale} {preview:?}: relative error {worst}"
            );
            if preview == SpatialPreview::Off {
                let plain = compositor
                    .read_plane(
                        &compositor.apply_spatial(&input, &SpatialLook::BASE_V6.kernel(iso, scale)),
                    )
                    .expect("readback");
                assert!(
                    worst_relative_error(&gpu, &plain) > 1e-2,
                    "{controls:?} must change the plane"
                );
            }
            runs += 1;
        }
    }
    assert_eq!(runs, 6 * 3);
}

/// A kernel's own spatial passes, their tap loops unrolled over its radii
/// (#152), render exactly what the generic passes, compiled as loops, do:
/// plain, masked and rich kernels, the previews, level scales, Clarity,
/// and planes narrower and shorter than the kernels' reach.
#[test]
fn unrolled_tap_loops_render_the_rolled_loops_bit_for_bit() {
    let Some((device, queue)) = device() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let unrolled = TiledCompositor::new(device.clone(), queue.clone()).expect("compositor");
    let rolled = TiledCompositor::new(device, queue)
        .expect("compositor")
        .with_rolled_spatial_loops();
    let controls = |amount, radius, masking| SharpeningControls {
        amount,
        radius,
        masking,
        ..SharpeningControls::DEFAULT
    };
    let presence = |texture, clarity| PresenceControls {
        texture,
        clarity,
        ..PresenceControls::DEFAULT
    };
    let looks = [
        SpatialLook::BASE_V6,
        SpatialLook::BASE_V6.with_sharpening(controls(150.0, 3.0, 50.0)),
        SpatialLook::BASE_V6.with_presence(presence(100.0, 0.0)),
        SpatialLook::BASE_V6
            .with_sharpening(controls(90.0, 1.0, 80.0))
            .with_presence(presence(-55.0, 70.0)),
        SpatialLook::BASE_V9.with_presence(presence(100.0, -60.0)),
        SpatialLook::BASE_V9
            .with_sharpening(controls(90.0, 1.0, 80.0))
            .with_presence(presence(-55.0, 70.0)),
        SpatialLook::BASE_V11,
        SpatialLook::BASE_V11
            .with_sharpening(controls(150.0, 0.5, 30.0))
            .with_presence(presence(60.0, 40.0)),
    ];
    let mut runs = 0;
    for (width, height) in [(61, 37), (130, 71), (9, 5)] {
        let pixels = noisy_scene(width, height);
        let packed = pack_rgba16f(&pixels);
        let (bw, bh, level) = binned(width, height, &pixels, 4);
        let base = ClarityBase::from_binned(
            bw,
            bh,
            &level,
            4,
            (0, 0),
            SpatialLook::BASE_V6.sharpening.floor,
        );
        let inputs = [&unrolled, &rolled].map(|compositor| {
            (
                compositor
                    .upload_plane(width, height, &packed)
                    .expect("upload"),
                compositor.upload_clarity_base(&base),
            )
        });
        for look in looks {
            for (iso, scale) in [
                (Some(100), 1.0),
                (Some(3200), 1.0),
                (None, 0.5),
                (Some(800), 0.25),
            ] {
                let placement =
                    base.placement((0.5 / scale, 0.5 / scale), (1.0 / scale, 1.0 / scale));
                for preview in [
                    SpatialPreview::Off,
                    SpatialPreview::Mask,
                    SpatialPreview::Detail,
                ] {
                    let kernel = look.kernel(iso, scale).with_preview(preview);
                    assert!(unrolled.prepare_spatial(&kernel));
                    assert!(!rolled.prepare_spatial(&kernel));
                    let [unrolled_bits, rolled_bits] = [&unrolled, &rolled]
                        .into_iter()
                        .zip(&inputs)
                        .map(|(compositor, (input, clarity))| {
                            let output = compositor.apply_spatial_with(
                                input,
                                &kernel,
                                Some((clarity, placement)),
                            );
                            compositor.read_plane_rgba16f(&output).expect("readback")
                        })
                        .collect::<Vec<_>>()
                        .try_into()
                        .expect("two renders");
                    assert!(
                        unrolled_bits == rolled_bits,
                        "{width}x{height} {look:?} iso {iso:?} scale {scale} {preview:?}"
                    );
                    runs += 1;
                }
            }
        }
    }
    assert_eq!(runs, 3 * 8 * 4 * 3);
}

/// Process 9's Texture and Clarity (#172), with their coarse moments on
/// cells of two level pixels or one (#152), match the CPU twin: positive
/// and negative, Threshold and Size, masked, the previews, planes whose
/// origin puts the cells' edges off their first pixel, and Texture without
/// a base.
#[test]
fn process_nine_presence_matches_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let floor = SpatialLook::BASE_V9.sharpening.floor;
    let detail = |texture, clarity, texture_threshold, clarity_size| PresenceControls {
        texture,
        clarity,
        texture_threshold,
        clarity_size,
    };
    let mut runs = 0;
    for (width, height) in [(61, 37), (130, 71)] {
        let pixels = noisy_scene(width, height);
        let input = compositor
            .upload_plane(width, height, &pack_rgba16f(&pixels))
            .expect("upload");
        let (bw, bh, level) = binned(width, height, &pixels, 4);
        let level = ClarityLevel::from_binned(bw, bh, &level, 4, (0, 0), floor);
        for (controls, masking, iso, scale, origin) in [
            (detail(100.0, 0.0, 50.0, 50.0), 0.0, Some(100), 1.0, (0, 0)),
            (
                detail(-100.0, 0.0, 50.0, 50.0),
                0.0,
                Some(1600),
                1.0,
                (1, 0),
            ),
            (detail(100.0, 0.0, 0.0, 50.0), 0.0, Some(3200), 1.0, (0, 0)),
            (detail(0.0, 100.0, 50.0, 50.0), 0.0, Some(100), 1.0, (0, 1)),
            (detail(0.0, -100.0, 50.0, 0.0), 60.0, Some(100), 1.0, (3, 5)),
            (
                detail(55.0, -40.0, 100.0, 100.0),
                0.0,
                Some(400),
                0.5,
                (0, 0),
            ),
            (detail(-70.0, 85.0, 20.0, 80.0), 80.0, None, 0.25, (0, 0)),
        ] {
            let look = SpatialLook::BASE_V9
                .with_sharpening(SharpeningControls {
                    masking,
                    ..SharpeningControls::DEFAULT
                })
                .with_presence(controls)
                .with_presence_detail(controls);
            let base = level.base(look.clarity_cells_across());
            let uploaded = compositor.upload_clarity_base(&base);
            let placement = base.placement((0.5 / scale, 0.5 / scale), (1.0 / scale, 1.0 / scale));
            for preview in [
                SpatialPreview::Off,
                SpatialPreview::Mask,
                SpatialPreview::Detail,
            ] {
                let kernel = look
                    .kernel(iso, scale)
                    .with_origin(origin.0, origin.1)
                    .with_preview(preview);
                assert!(kernel.has_moments());
                let gpu = compositor
                    .read_plane(&compositor.apply_spatial_with(
                        &input,
                        &kernel,
                        Some((&uploaded, placement)),
                    ))
                    .expect("readback");
                let cpu = kernel.apply_with(
                    width as usize,
                    height as usize,
                    &pixels,
                    Some(ClaritySampling {
                        base: &base,
                        placement,
                    }),
                );
                let worst = worst_relative_error(&gpu, &cpu);
                assert!(
                    worst < 2e-3,
                    "{width}x{height} {controls:?} masking {masking} iso {iso:?} scale {scale} \
                     origin {origin:?} {preview:?}: relative error {worst}"
                );
                runs += 1;
            }
            if controls.clarity == 0.0 {
                continue;
            }
            // Texture without a base: Clarity is skipped on both twins.
            let kernel = look.kernel(iso, scale).with_origin(origin.0, origin.1);
            let gpu = compositor
                .read_plane(&compositor.apply_spatial(&input, &kernel))
                .expect("readback");
            let cpu = kernel.apply(width as usize, height as usize, &pixels);
            let worst = worst_relative_error(&gpu, &cpu);
            assert!(worst < 2e-3, "{controls:?} without a base: {worst}");
        }
    }
    assert_eq!(runs, 2 * 7 * 3);
}

/// Local Texture and Clarity (#198) match the CPU twin on the rich and
/// process 9 passes: masks summed onto the global controls and clamped, at
/// full and coarse level scales, over planes placed anywhere in the frame,
/// and the global look wherever no mask reaches.
#[test]
fn local_texture_and_clarity_match_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (width, height) = (61, 37);
    let pixels = noisy_scene(width, height);
    let input = compositor
        .upload_plane(width, height, &pack_rgba16f(&pixels))
        .expect("upload");
    let (bw, bh, level) = binned(width, height, &pixels, 4);
    let mask = |shape, texture, clarity| LocalMask {
        parts: LocalParts::NONE,
        shape,
        invert: false,
        edits: LocalEdits {
            texture,
            clarity,
            ..LocalEdits::NONE
        },
    };
    let corner = LocalShape::Radial {
        centre: (0.3, 0.35),
        radius: (0.25, 0.3),
        angle: 0.4,
        feather: 0.6,
        roundness: 0.5,
    };
    let band = LocalShape::Linear {
        start: (0.0, 0.6),
        end: (0.1, 0.2),
    };
    // A brush mask (step 5) painted over the plane's part of the frame.
    let brush = LocalShape::Brush(BrushStrokes::new([
        stroke(
            &[(0.05, 0.1), (0.3, 0.4), (0.1, 0.45)],
            0.06,
            60.0,
            90.0,
            false,
        ),
        stroke(&[(0.2, 0.2), (0.25, 0.35)], 0.02, 30.0, 100.0, true),
    ]));
    let masks = [
        LocalMasks::new([mask(corner, 70.0, -80.0), mask(band, -50.0, 60.0)]),
        LocalMasks::new([mask(corner, 0.0, 90.0)]),
        LocalMasks::new([mask(band, 100.0, 0.0), mask(band, 100.0, 0.0)]),
        LocalMasks::new([mask(brush, 80.0, -60.0), mask(corner, -30.0, 0.0)]),
        // Ranges (step 6): read from the plane's own pixel under the
        // scene (Lens ▸ Vignetting and the photo's exposure), as the final
        // pass reads it.
        LocalMasks::new([
            LocalMask {
                parts: LocalParts::new([(
                    MaskMode::Intersect,
                    LocalShape::Luminance {
                        low: 30.0,
                        high: 70.0,
                        feather: 0.5,
                    },
                )]),
                ..mask(corner, 70.0, -50.0)
            },
            LocalMask {
                invert: true,
                ..mask(
                    LocalShape::Colour {
                        hue: 30.0,
                        saturation: 0.3,
                        range: 0.5,
                        feather: 0.5,
                    },
                    -60.0,
                    40.0,
                )
            },
        ]),
    ];
    let presence = |texture, clarity| PresenceControls {
        texture,
        clarity,
        ..PresenceControls::DEFAULT
    };
    let mut runs = 0;
    for base_look in [SpatialLook::BASE_V6, SpatialLook::BASE_V9] {
        let floor = base_look.sharpening.floor;
        for (global, iso, scale, origin) in [
            ((0.0, 0.0), Some(100), 1.0, (0, 0)),
            ((30.0, -20.0), Some(1600), 1.0, (3, 5)),
            ((-40.0, 50.0), Some(400), 0.5, (0, 0)),
            ((0.0, 0.0), None, 0.5, (40, 20)),
        ] {
            let controls = presence(global.0, global.1);
            let look = base_look
                .with_presence(controls)
                .with_presence_detail(controls);
            let base = if base_look == SpatialLook::BASE_V9 {
                ClarityLevel::from_binned(bw, bh, &level, 4, (0, 0), floor)
                    .base(look.clarity_cells_across())
            } else {
                ClarityBase::from_binned(bw, bh, &level, 4, (0, 0), floor)
            };
            let uploaded = compositor.upload_clarity_base(&base);
            let step = 1.0 / scale;
            let first = (
                (f64::from(origin.0) + 0.5) * step,
                (f64::from(origin.1) + 0.5) * step,
            );
            let placement = base.placement(first, (step, step));
            // A developed frame larger than the plane: the masks reach
            // part of it.
            let frame = (
                2.0 * f64::from(width + origin.0) * step,
                2.0 * f64::from(height + origin.1) * step,
            );
            let global_kernel = look.kernel(iso, scale).with_origin(origin.0, origin.1);
            let global_gpu = compositor
                .read_plane(&compositor.apply_spatial_with(
                    &input,
                    &global_kernel,
                    Some((&uploaded, placement)),
                ))
                .expect("readback");
            for masks in &masks {
                let (texture, clarity) = masks.detail_terms();
                let fields = masks.detail_fields(frame, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
                let lens = LensVignetting {
                    amount: 90.0,
                    midpoint: 30.0,
                    hardness: 60.0,
                    roundness: 50.0,
                    offset_x: 20.0,
                    offset_y: -10.0,
                };
                let scene = RangeScene {
                    lens: lens.field(frame, lens.offset()),
                    exposure: 1.5,
                };
                assert!(scene.lens.is_some());
                let detail = LocalDetail {
                    fields: &fields,
                    scene,
                    texture: global.0,
                    clarity: global.1,
                    first,
                    step: (step, step),
                };
                let kernel = look
                    .with_local(LocalTerms { texture, clarity })
                    .kernel(iso, scale)
                    .with_origin(origin.0, origin.1);
                assert!(kernel.is_local() && kernel.is_rich());
                let gpu = compositor
                    .read_plane(&compositor.apply_spatial_local(
                        &input,
                        &kernel,
                        Some((&uploaded, placement)),
                        Some(&detail),
                    ))
                    .expect("readback");
                let cpu = kernel.apply_local(
                    width as usize,
                    height as usize,
                    &pixels,
                    Some(ClaritySampling {
                        base: &base,
                        placement,
                    }),
                    Some(detail),
                );
                let what = format!("{base_look:?} {global:?} iso {iso:?} scale {scale} {origin:?}");
                let worst = worst_relative_error(&gpu, &cpu);
                assert!(worst < 2e-3, "{what}: relative error {worst}");
                let (mut inside, mut changed) = (0, 0);
                for y in 0..height as usize {
                    for x in 0..width as usize {
                        let i = y * width as usize + x;
                        let point = detail.point(x, y);
                        if fields.detail_at(point, scene.pixel(pixels[i], point)) == (0.0, 0.0) {
                            let worst = worst_relative_error(&gpu[i..=i], &global_gpu[i..=i]);
                            assert!(worst < 1e-5, "{what}: outside at {x},{y}: {worst}");
                        } else {
                            inside += 1;
                            changed += usize::from(
                                worst_relative_error(&gpu[i..=i], &global_gpu[i..=i]) > 1e-3,
                            );
                        }
                    }
                }
                assert!(inside > 0 && changed > 0, "{what}: {inside} {changed}");
                // Without its masks, the local kernel renders the global look.
                let without = compositor
                    .read_plane(&compositor.apply_spatial_local(
                        &input,
                        &kernel,
                        Some((&uploaded, placement)),
                        None,
                    ))
                    .expect("readback");
                assert_eq!(without, global_gpu, "{what}");
                runs += 1;
            }
        }
    }
    assert_eq!(runs, 2 * 4 * 5);
}

/// Process 11's noise-aware sharpening (#176) matches the CPU twin: the
/// automatic edge mask above base ISO at full and coarse level scales, none
/// at base or unknown ISO, Masking above it, with Texture and Clarity, and
/// the previews.
#[test]
fn process_eleven_sharpening_matches_the_cpu_reference() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (width, height) = (61, 37);
    let pixels = noisy_scene(width, height);
    let input = compositor
        .upload_plane(width, height, &pack_rgba16f(&pixels))
        .expect("upload");
    let floor = SpatialLook::BASE_V11.sharpening.floor;
    let (bw, bh, level) = binned(width, height, &pixels, 4);
    let level = ClarityLevel::from_binned(bw, bh, &level, 4, (0, 0), floor);
    let masking = |masking| SharpeningControls {
        masking,
        ..SharpeningControls::DEFAULT
    };
    let detail = |texture, clarity| PresenceControls {
        texture,
        clarity,
        ..PresenceControls::DEFAULT
    };
    let mut masked = 0;
    for (sharpening, presence, iso, scale) in [
        (masking(0.0), detail(0.0, 0.0), Some(100), 1.0),
        (masking(0.0), detail(0.0, 0.0), None, 1.0),
        (masking(0.0), detail(0.0, 0.0), Some(1600), 1.0),
        (masking(0.0), detail(0.0, 0.0), Some(3200), 0.5),
        (masking(0.0), detail(0.0, 0.0), Some(800), 0.25),
        (masking(40.0), detail(0.0, 0.0), Some(400), 0.5),
        (masking(70.0), detail(0.0, 0.0), Some(100), 1.0),
        (masking(0.0), detail(80.0, 50.0), Some(1600), 1.0),
    ] {
        let look = SpatialLook::BASE_V11
            .with_sharpening(sharpening)
            .with_presence(presence)
            .with_presence_detail(presence);
        let base = level.base(look.clarity_cells_across());
        let uploaded = compositor.upload_clarity_base(&base);
        let placement = base.placement((0.5 / scale, 0.5 / scale), (1.0 / scale, 1.0 / scale));
        for preview in [
            SpatialPreview::Off,
            SpatialPreview::Mask,
            SpatialPreview::Detail,
        ] {
            let kernel = look.kernel(iso, scale).with_preview(preview);
            masked += usize::from(kernel.is_masked());
            let gpu = compositor
                .read_plane(&compositor.apply_spatial_with(
                    &input,
                    &kernel,
                    Some((&uploaded, placement)),
                ))
                .expect("readback");
            let cpu = kernel.apply_with(
                width as usize,
                height as usize,
                &pixels,
                Some(ClaritySampling {
                    base: &base,
                    placement,
                }),
            );
            let worst = worst_relative_error(&gpu, &cpu);
            assert!(
                worst < 2e-3,
                "{sharpening:?} {presence:?} iso {iso:?} scale {scale} {preview:?}: \
                 relative error {worst}"
            );
        }
    }
    assert_eq!(masked, 6 * 3, "the automatic mask runs above base ISO");
}

/// Consecutive process 9 runs recorded into one batch (#184), each on a
/// set of intermediates the last few runs do not hold, render exactly the
/// runs submitted alone, on planes wider and taller than one cell step's
/// workgroup run, masked and not.
#[test]
fn batched_process_nine_runs_hold_their_intermediates_bit_for_bit() {
    let Some(alone) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let Some(batched) = compositor() else {
        return;
    };
    let (width, height) = (203, 157);
    let pixels = noisy_scene(width, height);
    let rgba16f = pack_rgba16f(&pixels);
    let floor = SpatialLook::BASE_V9.sharpening.floor;
    let (bw, bh, level) = binned(width, height, &pixels, 4);
    let level = ClarityLevel::from_binned(bw, bh, &level, 4, (0, 0), floor);
    let controls = PresenceControls {
        texture: 60.0,
        clarity: -45.0,
        texture_threshold: 30.0,
        clarity_size: 70.0,
    };
    let kernels: Vec<SpatialKernel> = [0.0, 0.0, 0.0, 0.0, 0.0, 50.0, 50.0]
        .into_iter()
        .map(|masking| {
            SpatialLook::BASE_V9
                .with_sharpening(SharpeningControls {
                    masking,
                    ..SharpeningControls::DEFAULT
                })
                .with_presence(controls)
                .with_presence_detail(controls)
                .kernel(Some(400), 1.0)
                .with_origin(3, 5)
        })
        .collect();
    let look = SpatialLook::BASE_V9.with_presence(controls);
    let base = level.base(look.clarity_cells_across());
    let placement = base.placement((0.5, 0.5), (1.0, 1.0));

    let uploaded = alone.upload_clarity_base(&base);
    let input = alone.upload_plane(width, height, &rgba16f).expect("upload");
    let expected: Vec<Vec<u16>> = kernels
        .iter()
        .map(|kernel| {
            assert!(kernel.has_moments());
            alone.wait_idle().expect("idle");
            let output = alone.apply_spatial_with(&input, kernel, Some((&uploaded, placement)));
            alone.read_plane_rgba16f(&output).expect("readback")
        })
        .collect();

    let uploaded = batched.upload_clarity_base(&base);
    let input = batched
        .upload_plane(width, height, &rgba16f)
        .expect("upload");
    let outputs: Vec<TilePlane> = kernels
        .iter()
        .map(|kernel| batched.apply_spatial_with(&input, kernel, Some((&uploaded, placement))))
        .collect();
    for (index, output) in outputs.iter().enumerate() {
        assert!(
            batched.read_plane_rgba16f(output).expect("readback") == expected[index],
            "run {index} differs from the run submitted alone"
        );
    }
    let scratch = batched.spatial_scratch_pool();
    // The unmasked runs take four sets, the fifth reusing the first once
    // the last three hold the others; the masked runs two more.
    assert_eq!((scratch.allocations, scratch.reuses), (6, 1), "{scratch:?}");
    batched.trim_frame_pool();
    assert_eq!(batched.spatial_scratch_pool().textures, 0);
}

/// Without a base, Clarity is skipped on both twins, so a Clarity-only
/// kernel renders exactly the stage without it, and Texture alone needs no
/// base.
#[test]
fn clarity_without_a_base_is_skipped_and_texture_needs_none() {
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (width, height) = (61, 37);
    let pixels = noisy_scene(width, height);
    let input = compositor
        .upload_plane(width, height, &pack_rgba16f(&pixels))
        .expect("upload");
    let read = |kernel: &SpatialKernel| {
        compositor
            .read_plane(&compositor.apply_spatial(&input, kernel))
            .expect("readback")
    };
    let clarity = SpatialLook::BASE_V6.with_presence(PresenceControls {
        texture: 0.0,
        clarity: 80.0,
        ..PresenceControls::DEFAULT
    });
    let plain = read(&SpatialLook::BASE_V6.kernel(Some(100), 1.0));
    assert_eq!(read(&clarity.kernel(Some(100), 1.0)), plain);
    assert_eq!(
        read(&clarity.without_clarity().kernel(Some(100), 1.0)),
        plain
    );

    let texture = clarity.with_presence(PresenceControls {
        texture: 60.0,
        clarity: 80.0,
        ..PresenceControls::DEFAULT
    });
    let kernel = texture.kernel(Some(100), 0.5);
    let gpu = read(&kernel);
    let cpu = kernel.apply(width as usize, height as usize, &pixels);
    let worst = worst_relative_error(&gpu, &cpu);
    assert!(
        worst < 2e-3,
        "texture without a base: relative error {worst}"
    );
    let texture_only = texture.without_clarity().kernel(Some(100), 0.5);
    assert_eq!(gpu, read(&texture_only));
}

/// Spot removal (#131): the GPU heal and clone, their blend and the
/// visualise-spots overlay match the CPU twin, reading whole planes and
/// contexts assembled from tiles alike.
#[test]
fn spots_match_the_cpu_twin() {
    use image_domain::{PixelBounds, Region, Spot, SpotMode, spot_patch};
    use viewport_renderer::{SpotContext, SpotVisualise, apply_spot_visualise};
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (width, height) = (96_u32, 80_u32);
    let pixels = noisy_scene(width, height);
    let plane = compositor
        .upload_plane(width, height, &pack_rgba16f(&pixels))
        .expect("upload");
    let frame = PixelBounds {
        x0: 0,
        y0: 0,
        x1: width as i32,
        y1: height as i32,
    };
    let whole = Region {
        bounds: frame,
        pixels: &pixels,
    };
    let spot = |mode, x: f32, y: f32, sx: f32, sy: f32, radius: f32| {
        Spot {
            mode,
            x: x / width as f32,
            y: y / height as f32,
            source_x: sx / width as f32,
            source_y: sy / height as f32,
            radius: radius / width as f32,
            feather: 0.4,
            opacity: 0.9,
        }
        .on_level((width, height), 1.0, (0.0, 0.0))
    };
    let spots = [
        spot(SpotMode::Heal, 40.3, 35.7, 70.2, 50.1, 9.5),
        spot(SpotMode::Clone, 20.0, 60.0, 50.0, 18.0, 7.0),
        // Near the corner: the samples clamp at the frame.
        spot(SpotMode::Heal, 4.0, 3.0, 30.0, 12.0, 6.0),
    ];
    let mut expected = pixels.clone();
    let mut patches = Vec::new();
    for level in &spots {
        let cpu = spot_patch(level, &whole, &whole);
        cpu.blend_into(&mut expected, frame);
        let context = SpotContext {
            plane: &plane,
            origin: (0, 0),
        };
        let gpu = compositor
            .spot_patch(level, context, context)
            .expect("a patch");
        assert_eq!(gpu.bounds(), cpu.bounds);
        let read = compositor
            .read_plane_rgba16f(gpu.plane())
            .expect("readback");
        let mut worst = 0.0_f32;
        for (actual, wanted) in read.chunks_exact(4).zip(&cpu.rgba) {
            for c in 0..4 {
                let actual = f16::from_bits(actual[c]).to_f32();
                let error = (actual - wanted[c]).abs() / wanted[c].abs().max(0.05);
                worst = worst.max(error);
            }
        }
        assert!(
            worst < 2e-3,
            "{:?}: patch relative error {worst}",
            level.mode
        );
        // The same patch from contexts cut to the spot and assembled from
        // four quadrant tiles, as a tiled level reads them.
        let cut = |bounds: PixelBounds| {
            let bounds = bounds.intersect(&frame);
            let (half_x, half_y) = (width / 2, height / 2);
            let quadrants = [
                (0, 0, half_x, half_y),
                (half_x, 0, width, half_y),
                (0, half_y, half_x, height),
                (half_x, half_y, width, height),
            ];
            let tiles: Vec<_> = quadrants
                .iter()
                .map(|&(x0, y0, x1, y1)| {
                    let tile: Vec<_> = (y0..y1)
                        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                        .map(|(x, y)| pixels[(y * width + x) as usize])
                        .collect();
                    let gpu = compositor
                        .upload_plane(x1 - x0, y1 - y0, &pack_rgba16f(&tile))
                        .expect("upload");
                    (gpu, (x0, y0, x1, y1))
                })
                .collect();
            let parts: Vec<_> = tiles
                .iter()
                .filter_map(|(tile, (x0, y0, x1, y1))| {
                    let core = PixelBounds {
                        x0: *x0 as i32,
                        y0: *y0 as i32,
                        x1: *x1 as i32,
                        y1: *y1 as i32,
                    }
                    .intersect(&bounds);
                    (!core.is_empty()).then(|| {
                        (
                            tile,
                            ((core.x0 - *x0 as i32) as u32, (core.y0 - *y0 as i32) as u32),
                            ((core.x0 - bounds.x0) as u32, (core.y0 - bounds.y0) as u32),
                            (core.width(), core.height()),
                        )
                    })
                })
                .collect();
            (
                compositor.assemble_plane(bounds.width(), bounds.height(), &parts),
                (bounds.x0, bounds.y0),
            )
        };
        let (dest, dest_origin) = cut(level.dest_context());
        let (source, source_origin) = cut(level.source_context());
        let assembled = compositor
            .spot_patch(
                level,
                SpotContext {
                    plane: &dest,
                    origin: dest_origin,
                },
                SpotContext {
                    plane: &source,
                    origin: source_origin,
                },
            )
            .expect("a patch");
        assert_eq!(
            compositor
                .read_plane_rgba16f(assembled.plane())
                .expect("readback"),
            read,
            "{:?}: assembled contexts heal exactly like the whole plane",
            level.mode
        );
        patches.push(gpu);
    }
    // Blended over a tile whose texel (0, 0) is level pixel (8, 4).
    let origin = (8, 4);
    let tile_size = (70_u32, 66_u32);
    let tile: Vec<_> = (0..tile_size.1)
        .flat_map(|y| (0..tile_size.0).map(move |x| (x, y)))
        .map(|(x, y)| pixels[((y + 4) * width + x + 8) as usize])
        .collect();
    let tile_plane = compositor
        .upload_plane(tile_size.0, tile_size.1, &pack_rgba16f(&tile))
        .expect("upload");
    let refs: Vec<_> = patches.iter().collect();
    let blended = compositor.apply_spots(&tile_plane, origin, &refs);
    let gpu = compositor.read_plane(&blended).expect("readback");
    let mut worst = 0.0_f32;
    let mut changed = 0;
    for y in 0..tile_size.1 {
        for x in 0..tile_size.0 {
            let actual = gpu[(y * tile_size.0 + x) as usize];
            let wanted = expected[((y + 4) * width + x + 8) as usize];
            let before = pixels[((y + 4) * width + x + 8) as usize];
            changed += usize::from(wanted != before);
            for c in 0..3 {
                worst = worst.max((actual[c] - wanted[c]).abs() / wanted[c].abs().max(0.05));
            }
        }
    }
    assert!(changed > 100, "the spots change the tile ({changed})");
    assert!(worst < 3e-3, "blend relative error {worst}");

    // Visualise spots, exactly.
    let (fw, fh) = (37_u32, 29_u32);
    let rgba8: Vec<u8> = (0..fw * fh)
        .flat_map(|i| {
            let v = (i * 37 % 251) as u8;
            [v, v.wrapping_mul(3), 255 - v, 255]
        })
        .collect();
    let texture = compositor
        .device()
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("visualise input"),
            size: wgpu::Extent3d {
                width: fw,
                height: fh,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
    compositor.queue().write_texture(
        texture.as_image_copy(),
        &rgba8,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(fw * 4),
            rows_per_image: Some(fh),
        },
        wgpu::Extent3d {
            width: fw,
            height: fh,
            depth_or_array_layers: 1,
        },
    );
    for threshold in [0, 50, 100] {
        let visualise = SpotVisualise {
            enabled: true,
            threshold,
        };
        let output = compositor
            .spot_visualise(&texture, visualise, true)
            .expect("visualise");
        let gpu = compositor.read_rgba8(&output).expect("readback");
        let mut cpu = rgba8.clone();
        apply_spot_visualise(&mut cpu, fw, fh, visualise);
        assert_eq!(gpu, cpu, "threshold {threshold}");
    }
}

/// A stand-in film (#479): a tone curve, a 3×3 blur within the window and
/// "grain" hashed from frame positions, so the windows and their margins
/// are exercised as a real film's would be.
struct StandInFilm {
    gpu_refuses: bool,
    margin: usize,
}

/// The film renderer is one per process: the film tests take turns.
fn film_turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl viewport_renderer::film::FilmRenderer for StandInFilm {
    fn margin(&self, key: u64, _: f64) -> Result<usize, viewport_renderer::film::FilmError> {
        if key == 7 {
            Ok(self.margin)
        } else {
            Err(viewport_renderer::film::FilmError::Failed(
                "unknown look".to_owned(),
            ))
        }
    }

    fn render_cpu(
        &self,
        request: &viewport_renderer::film::FilmRequest<'_>,
    ) -> Result<Vec<f32>, viewport_renderer::film::FilmError> {
        let (w, h) = (request.width, request.height);
        let toned: Vec<f32> = request
            .input
            .iter()
            .map(|value| value.signum() * (value.abs() / (value.abs() + 0.4)).sqrt())
            .collect();
        let mut out = vec![0.0; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let (gx, gy) = (request.origin.0 + x, request.origin.1 + y);
                let grain =
                    ((gx * 7919 + gy * 104_729 + request.seed as usize) % 17) as f32 / 17.0 * 0.04;
                for c in 0..3 {
                    let mut sum = 0.0;
                    for dy in [-1_i64, 0, 1] {
                        for dx in [-1_i64, 0, 1] {
                            let sx = (x as i64 + dx).clamp(0, w as i64 - 1) as usize;
                            let sy = (y as i64 + dy).clamp(0, h as i64 - 1) as usize;
                            sum += toned[(sy * w + sx) * 3 + c];
                        }
                    }
                    out[(y * w + x) * 3 + c] = sum / 9.0 + grain;
                }
            }
        }
        Ok(out)
    }

    fn render_gpu(
        &self,
        gpu: Option<(&wgpu::Device, &wgpu::Queue)>,
        request: &viewport_renderer::film::FilmRequest<'_>,
    ) -> Result<Vec<f32>, viewport_renderer::film::FilmError> {
        assert!(gpu.is_some(), "the compositor passes its device");
        if self.gpu_refuses {
            return Err(viewport_renderer::film::FilmError::Refused(
                "refused in the test".to_owned(),
            ));
        }
        self.render_cpu(request)
    }
}

/// The film stage (#479) composes on the GPU as on the CPU in every view:
/// the pass before the film, the film window and its sampling, and the
/// LUT, the post-crop vignette (both styles) and grain after it; a GPU
/// that refuses the film sends it to the CPU.
#[test]
fn the_film_stage_matches_the_cpu_reference_in_every_view() {
    use std::sync::Arc;
    use viewport_renderer::film::{FilmPath, install_film_renderer};
    let _turn = film_turn();
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (plane, tiles) = layers();
    let gpu_plane = upload(&compositor, &plane);
    let gpu_tiles: Vec<TilePlane> = tiles.iter().map(|tile| upload(&compositor, tile)).collect();
    let mut draws = vec![TileDraw {
        plane: &gpu_plane,
        placement: plane.placement,
        correction: None,
    }];
    let mut reference = vec![plane.reference()];
    for (tile, gpu) in tiles.iter().zip(&gpu_tiles) {
        draws.push(TileDraw {
            plane: gpu,
            placement: tile.placement,
            correction: None,
        });
        reference.push(tile.reference());
    }
    let lut = LookLut {
        table: graded_lut(9),
        input: LutInput::FLog,
        strength: 0.7,
    };
    for gpu_refuses in [false, true] {
        install_film_renderer(Some(Arc::new(StandInFilm {
            gpu_refuses,
            margin: 1,
        })));
        for (what, view) in views() {
            let frame =
                view.clip
                    .unwrap_or([0.0, 0.0, f64::from(view.width), f64::from(view.height)]);
            let film = image_domain::FilmField {
                key: 7,
                seed: 3,
                frame,
                stored_long_edge: 64.0,
                draft: false,
                content: 0,
            };
            // Process 19 hands the film signed colour: a Saturation boost
            // takes the scene's strongest colours past the gamut.
            let signed = ToneAdjustments {
                saturation: 90.0,
                ..ToneAdjustments::IDENTITY
            };
            for (style, lut, tone_curve, tone) in [
                (VignetteStyle::Exposure, None, ToneCurve::BASE_V4, view.tone),
                (
                    VignetteStyle::Paint,
                    Some(lut),
                    ToneCurve::BASE_V4,
                    view.tone,
                ),
                (VignetteStyle::Exposure, None, ToneCurve::BASE_V19, signed),
            ] {
                let vignette = PostCropVignette {
                    amount: -60.0,
                    style,
                    ..PostCropVignette::OFF
                };
                let filmed = ComposeView {
                    lut,
                    tone_curve: Some(tone_curve),
                    tone,
                    vignettes: Vignettes {
                        post_crop: vignette.field(frame),
                        film: Some(film),
                        ..view.vignettes
                    },
                    ..view
                };
                let gpu = compositor
                    .compose_readable(&filmed, &draws)
                    .expect("compose");
                let actual = compositor.read_rgba8(&gpu).expect("readback");
                let expected = compose_reference(&filmed, &reference);
                assert_close(
                    &actual,
                    &expected,
                    &format!("{what}, film, {style:?}, {:?}", tone_curve.signed),
                );
                let stats = compositor.film_stats().expect("a film frame");
                assert_eq!(
                    stats.path,
                    if gpu_refuses {
                        FilmPath::Cpu
                    } else {
                        FilmPath::Gpu
                    }
                );
                let unfilmed = ComposeView {
                    vignettes: Vignettes {
                        film: None,
                        ..filmed.vignettes
                    },
                    ..filmed
                };
                assert_ne!(
                    expected,
                    compose_reference(&unfilmed, &reference),
                    "{what}: the film changes the frame"
                );
                // An unknown look renders without its film.
                let unknown = ComposeView {
                    vignettes: Vignettes {
                        film: Some(image_domain::FilmField { key: 8, ..film }),
                        ..filmed.vignettes
                    },
                    ..filmed
                };
                assert_eq!(
                    compose_reference(&unknown, &reference),
                    compose_reference(&unfilmed, &reference)
                );
            }
        }
    }
    install_film_renderer(None);
}

/// The film (#479) reads a margin past what is drawn. `film_reach` names
/// the stored pixels it reads; where no drawn plane covers them, the film
/// reads black there, which its stats report.
#[test]
fn the_film_reads_its_margin_and_reports_pixels_no_plane_covers() {
    use std::sync::Arc;
    use viewport_renderer::film::{film_reach, install_film_renderer};
    let _turn = film_turn();
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (_, tiles) = layers();
    let gpu_tiles: Vec<TilePlane> = tiles.iter().map(|tile| upload(&compositor, tile)).collect();
    let draws: Vec<TileDraw<'_>> = tiles
        .iter()
        .zip(&gpu_tiles)
        .map(|(tile, gpu)| TileDraw {
            plane: gpu,
            placement: tile.placement,
            correction: None,
        })
        .collect();
    install_film_renderer(Some(Arc::new(StandInFilm {
        gpu_refuses: false,
        margin: 6,
    })));
    // 1:1 over stored (8, 4)–(56, 44); the frame is the whole 64×48 image.
    let (_, one_to_one) = views().swap_remove(1);
    let view = ComposeView {
        vignettes: Vignettes {
            film: Some(image_domain::FilmField {
                key: 7,
                seed: 3,
                frame: [-8.0, -4.0, 56.0, 44.0],
                stored_long_edge: 64.0,
                draft: false,
                content: 0,
            }),
            ..one_to_one.vignettes
        },
        ..one_to_one
    };
    // The drawn part with 6 pixels each side, within the image.
    assert_eq!(film_reach(&view), Some([2.0, 0.0, 62.0, 48.0]));
    compositor.compose_readable(&view, &draws).expect("compose");
    assert_eq!(compositor.film_stats().expect("a film frame").uncovered, 0);
    // Only the top-left tile: the film's input has holes.
    compositor
        .compose_readable(&view, &draws[..1])
        .expect("compose");
    assert!(compositor.film_stats().expect("a film frame").uncovered > 0);
    install_film_renderer(None);
}

/// A film draft (#336) renders a smaller window with coarser pixels and
/// looks like the full-quality frame apart from detail; the settled frame
/// after it is exactly what a compositor that never drafted composes; and a
/// draft that changes only a slider after the film reuses the full-quality
/// output rather than drafting.
#[test]
fn a_film_draft_is_cheaper_and_the_settled_frame_is_unchanged() {
    use std::sync::Arc;
    use viewport_renderer::film::{DRAFT_PIXELS, install_film_renderer};
    let _turn = film_turn();
    let (Some(compositor), Some(fresh)) = (compositor(), compositor()) else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (width, height) = (1600_u32, 1000_u32);
    let level: Vec<[f32; 3]> = (0..height)
        .flat_map(|y| {
            (0..width).map(move |x| {
                let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
                let edge = if (x / 50 + y / 50) % 5 == 0 { 0.6 } else { 0.0 };
                [0.05 + 0.6 * u + edge, 0.1 + 0.3 * v, 0.2 + 0.2 * u * v]
            })
        })
        .collect();
    let plane = |compositor: &TiledCompositor| {
        compositor
            .upload_plane(width, height, &pack_rgba16f(&level))
            .expect("plane")
    };
    let (plane, fresh_plane) = (plane(&compositor), plane(&fresh));
    let placement = DrawPlacement {
        level_scale: 0.25,
        level_origin: (0.0, 0.0),
        texel_origin: (0, 0),
        core: [0.0, 0.0, f64::from(width), f64::from(height)],
    };
    let frame = [0.0, 0.0, f64::from(width), f64::from(height)];
    let view = |exposure_scale: f32, draft: bool, grading: Option<ColourGrading>| ComposeView {
        width,
        height,
        screen_to_stored: [4.0, 0.0, 0.0, 4.0, 0.0, 0.0].into(),
        exposure_scale,
        tone_curve: None,
        tone: ToneAdjustments::IDENTITY,
        clip: Some(frame),
        lut: None,
        curves: None,
        grading,
        vignettes: Vignettes {
            film: Some(image_domain::FilmField {
                key: 7,
                seed: 3,
                frame,
                stored_long_edge: 6400.0,
                draft,
                content: 0,
            }),
            ..Vignettes::OFF
        },
        profile: None,
        output: OutputSpace::Srgb,
    };
    install_film_renderer(Some(Arc::new(StandInFilm {
        gpu_refuses: false,
        margin: 4,
    })));
    let compose = |compositor: &TiledCompositor, plane: &TilePlane, view: &ComposeView| {
        let draws = [TileDraw {
            plane,
            placement,
            correction: None,
        }];
        let frame = compositor.compose_readable(view, &draws).expect("compose");
        let pixels = compositor.read_rgba8(&frame).expect("readback");
        (pixels, compositor.film_stats().expect("a film frame"))
    };
    let (expected, full) = compose(&fresh, &fresh_plane, &view(1.0, false, None));
    assert_eq!((full.draft, full.window), (1, (1600, 1000)));

    let (_, moved) = compose(&compositor, &plane, &view(1.2, true, None));
    assert_eq!(moved.draft, 2);
    assert!(!moved.reused);
    let (draft, back) = compose(&compositor, &plane, &view(1.0, true, None));
    assert_eq!((back.draft, back.window), (2, (800, 500)));
    assert!(back.window.0 * back.window.1 <= DRAFT_PIXELS);
    // The same look, softer: the mean difference is small.
    let difference = draft
        .iter()
        .zip(&expected)
        .map(|(a, b)| f64::from(a.abs_diff(*b)))
        .sum::<f64>()
        / draft.len() as f64;
    assert!(
        difference < 3.0,
        "the draft differs by {difference} on average"
    );

    let (settled, stats) = compose(&compositor, &plane, &view(1.0, false, None));
    assert_eq!((stats.draft, stats.reused), (1, false));
    assert_eq!(settled, expected, "the settled frame after a draft");

    // Only Colour Grading moves: the full-quality film output is kept.
    let grading = ColourGrading {
        shadows: GradeRange {
            hue: 210.0,
            saturation: 30.0,
            luminance: 0.0,
        },
        ..ColourGrading::NEUTRAL
    };
    let (_, graded) = compose(&compositor, &plane, &view(1.0, true, Some(grading)));
    assert_eq!((graded.draft, graded.reused), (1, true));
    assert_eq!(graded.before, std::time::Duration::ZERO);
    install_film_renderer(None);
}

/// While the view moves (#336), a film draft shows the full-quality film
/// output moved or scaled. The whole frame backs uncovered zoomed views;
/// revisiting a settled window needs neither a draft nor a new render.
#[test]
fn a_moving_view_shows_the_film_output_moved_or_scaled() {
    use std::sync::Arc;
    use viewport_renderer::film::install_film_renderer;
    let _turn = film_turn();
    let Some(compositor) = compositor() else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let (width, height) = (1600_u32, 1000_u32);
    let level: Vec<[f32; 3]> = (0..height)
        .flat_map(|y| {
            (0..width).map(move |x| {
                let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
                let edge = if (x / 50 + y / 50) % 5 == 0 { 0.6 } else { 0.0 };
                [0.05 + 0.6 * u + edge, 0.1 + 0.3 * v, 0.2 + 0.2 * u * v]
            })
        })
        .collect();
    let plane = compositor
        .upload_plane(width, height, &pack_rgba16f(&level))
        .expect("plane");
    let draws = [TileDraw {
        plane: &plane,
        placement: DrawPlacement {
            level_scale: 1.0,
            level_origin: (0.0, 0.0),
            texel_origin: (0, 0),
            core: [0.0, 0.0, f64::from(width), f64::from(height)],
        },
        correction: None,
    }];
    // `scale` stored pixels a screen pixel, the photo's (0, 0) at `at`.
    let view_of = |scale: f64, at: (f64, f64), exposure_scale: f32, draft: bool, content: u64| {
        let frame = [
            at.0,
            at.1,
            at.0 + f64::from(width) / scale,
            at.1 + f64::from(height) / scale,
        ];
        ComposeView {
            width: 800,
            height: 500,
            screen_to_stored: [scale, 0.0, 0.0, scale, -at.0 * scale, -at.1 * scale].into(),
            exposure_scale,
            tone_curve: None,
            tone: ToneAdjustments::IDENTITY,
            clip: Some(frame),
            lut: None,
            curves: None,
            grading: None,
            vignettes: Vignettes {
                film: Some(image_domain::FilmField {
                    key: 7,
                    seed: 3,
                    frame,
                    stored_long_edge: 1600.0,
                    draft,
                    content,
                }),
                ..Vignettes::OFF
            },
            profile: None,
            output: OutputSpace::Srgb,
        }
    };
    let view = |scale: f64, at: (f64, f64), exposure_scale: f32, draft: bool| {
        view_of(scale, at, exposure_scale, draft, 0)
    };
    install_film_renderer(Some(Arc::new(StandInFilm {
        gpu_refuses: false,
        margin: 4,
    })));
    let compose_over = |view: &ComposeView, draws: &[TileDraw<'_>]| {
        let frame = compositor.compose_readable(view, draws).expect("compose");
        let pixels = compositor.read_rgba8(&frame).expect("readback");
        (pixels, compositor.film_stats().expect("a film frame"))
    };
    let compose = |view: &ComposeView| compose_over(view, &draws);
    // Fit: the whole photo, at 2 stored pixels a screen pixel.
    let (settled, stats) = compose(&view(2.0, (0.0, 0.0), 1.0, false));
    assert!(!stats.reused);
    // With the view still, a draft is for something the view does not
    // show, which renders: a white balance drag (a new correction on the
    // planes) and a tile developed again (a new plane).
    let corrected = [TileDraw {
        correction: Some([1.2, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.8]),
        ..draws[0]
    }];
    let (_, stats) = compose_over(&view(2.0, (0.0, 0.0), 1.0, true), &corrected);
    assert!(!stats.reused, "{stats:?}");
    let redeveloped_plane = compositor
        .upload_plane(width, height, &pack_rgba16f(&level))
        .expect("plane");
    let redeveloped = [TileDraw {
        plane: &redeveloped_plane,
        ..draws[0]
    }];
    let (_, stats) = compose_over(&view(2.0, (0.0, 0.0), 1.0, true), &redeveloped);
    assert!(!stats.reused, "{stats:?}");
    // A pan by whole pixels shows the same pixels, moved.
    let (panned, stats) = compose(&view(2.0, (-30.0, -20.0), 1.0, true));
    assert!(stats.reused, "{stats:?}");
    assert_eq!(stats.film, std::time::Duration::ZERO);
    let at = |pixels: &[u8], x: usize, y: usize| pixels[(y * 800 + x) * 4..][..4].to_vec();
    for (x, y) in [(40, 30), (400, 250), (700, 470)] {
        assert_eq!(
            at(&panned, x - 30, y - 20),
            at(&settled, x, y),
            "({x}, {y})"
        );
    }
    let (_, stats) = compose(&view(2.5, (40.0, 30.0), 1.0, true));
    assert!(stats.reused, "{stats:?}");
    let (_, stats) = compose(&view(1.6, (-50.0, -40.0), 1.0, true));
    assert!(stats.reused, "even a coarser Fit base can back a gesture");
    let close = view(1.0, (-200.0, -100.0), 1.0, false);
    let (closer, cold) = compose(&close);
    assert!(!cold.reused);
    let (fit_again, stats) = compose(&view(2.0, (0.0, 0.0), 1.0, false));
    assert_eq!((stats.reused, stats.draft), (true, 1));
    assert_eq!(fit_again, settled);
    let (close_again, stats) = compose(&close);
    assert_eq!((stats.reused, stats.draft), (true, 1));
    assert_eq!(close_again, closer);
    // The 1:1 output does not cover a pan past its window, but Fit does.
    let other = view(1.0, (-500.0, -100.0), 1.0, true);
    let (_, stats) = compose(&other);
    assert_eq!((stats.reused, stats.window), (true, (800, 500)));
    // A narrower view entirely inside the 1:1 film window takes its
    // visible pixels and blur margin from exactly the same grain grid.
    let inside = ComposeView {
        width: 700,
        height: 440,
        ..view(1.0, (-230.0, -120.0), 1.0, false)
    };
    let (kept, stats) = compose(&inside);
    assert!(stats.reused, "{stats:?}");
    compositor.clear_film_cache(0);
    let (fresh, stats) = compose(&inside);
    assert!(!stats.reused);
    assert_eq!(kept, fresh, "same-scale reuse preserves every grain pixel");
    // A fractional pan shifts the grid, so only a fresh settle is exact.
    let fraction = ComposeView {
        width: 650,
        height: 400,
        ..view(1.0, (-250.25, -140.0), 1.0, false)
    };
    let (_, stats) = compose(&fraction);
    assert!(!stats.reused, "{stats:?}");
    // A changed look renders a draft and invalidates the old windows.
    let (_, stats) = compose(&view(1.0, (-200.0, -100.0), 1.3, true));
    assert!(!stats.reused);
    let (_, stats) = compose(&close);
    assert!(!stats.reused);
    // A moving view does not show another photo or other edits (a new
    // content generation) with the film of the last.
    let (_, stats) = compose(&view_of(2.0, (-60.0, -40.0), 1.0, true, 1));
    assert!(!stats.reused, "{stats:?}");

    // Two panes keep separate outputs in a single compositor. Clearing
    // one on a photo switch leaves the other pane's output alive.
    use viewport_renderer::film::FilmCachePolicy;
    let fit = view(2.0, (0.0, 0.0), 1.0, false);
    let in_pane_as = |view: &ComposeView, scope, enabled| {
        compositor
            .compose_with_film(
                view,
                &draws,
                false,
                FilmCachePolicy {
                    scope,
                    enabled,
                    ..FilmCachePolicy::default()
                },
            )
            .expect("compose pane");
        compositor.film_stats().expect("film pane").reused
    };
    let in_pane = |scope| in_pane_as(&fit, scope, true);
    compositor.clear_film_cache(0);
    assert!(!in_pane(1));
    let one = compositor.film_cache_bytes();
    assert!(!in_pane(2));
    assert_eq!(compositor.film_cache_bytes(), one * 2);
    assert!(in_pane(1));
    compositor.clear_film_cache(1);
    assert_eq!(compositor.film_cache_bytes(), one);
    assert!(in_pane(2));
    assert!(!in_pane(1));
    // A pane outside Develop and the Loupe (a Survey tile) keeps only its
    // last output: the same view again reuses it, another view replaces it.
    compositor.clear_film_cache(1);
    compositor.clear_film_cache(2);
    let closer = view(1.0, (-200.0, -100.0), 1.0, false);
    assert!(!in_pane_as(&fit, 3, false));
    assert!(in_pane_as(&fit, 3, false));
    let one = compositor.film_cache_bytes();
    assert!(!in_pane_as(&closer, 3, false));
    assert!(in_pane_as(&closer, 3, false));
    assert!(!in_pane_as(&fit, 3, false));
    assert_eq!(compositor.film_cache_bytes(), one);

    // A machine whose cap is smaller than one output (an 8 GB Mac at 1:1
    // on a 5K display): the view's last output stays, so a slider after
    // the film still reuses it; older outputs leave.
    compositor.clear_film_cache(3);
    compositor.set_film_cache_cap(one / 4);
    assert!(!in_pane_as(&fit, 4, true));
    assert_eq!(compositor.film_cache_bytes(), one);
    for grade in [20.0, 40.0, 60.0] {
        let graded = ComposeView {
            grading: Some(ColourGrading {
                shadows: GradeRange {
                    hue: grade,
                    saturation: 30.0,
                    luminance: 0.0,
                },
                ..ColourGrading::NEUTRAL
            }),
            ..fit
        };
        assert!(in_pane_as(&graded, 4, true), "graded {grade}");
    }
    assert!(!in_pane_as(&closer, 4, true));
    assert!(!in_pane_as(&fit, 4, true), "the older output left");
    assert_eq!(compositor.film_cache_bytes(), one);
    install_film_renderer(None);
}

/// A film window whose buffers a device cannot bind goes through the CPU
/// instead of failing validation (which panics), and looks the same.
#[test]
fn a_film_window_too_large_to_bind_goes_through_the_cpu() {
    use std::sync::Arc;
    use viewport_renderer::film::install_film_renderer;
    let _turn = film_turn();
    let small = wgpu::Limits {
        max_storage_buffer_binding_size: 8 << 20,
        ..wgpu::Limits::default()
    };
    let (Some(compositor), Some((device, queue))) = (compositor(), device_with(small)) else {
        eprintln!("skipping: no compatible adapter");
        return;
    };
    let small = TiledCompositor::new(device, queue).expect("compositor");
    let (width, height) = (1600_u32, 1000_u32);
    let level = scene(width, height, 0, 0);
    let frame = [0.0, 0.0, f64::from(width), f64::from(height)];
    let view = ComposeView {
        width,
        height,
        screen_to_stored: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into(),
        exposure_scale: 1.0,
        tone_curve: None,
        tone: ToneAdjustments::IDENTITY,
        clip: Some(frame),
        lut: None,
        curves: None,
        grading: None,
        vignettes: Vignettes {
            film: Some(image_domain::FilmField {
                key: 7,
                seed: 3,
                frame,
                stored_long_edge: 1600.0,
                draft: false,
                content: 0,
            }),
            ..Vignettes::OFF
        },
        profile: None,
        output: OutputSpace::Srgb,
    };
    install_film_renderer(Some(Arc::new(StandInFilm {
        gpu_refuses: false,
        margin: 2,
    })));
    let render = |compositor: &TiledCompositor| {
        let plane = compositor
            .upload_plane(width, height, &pack_rgba16f(&level))
            .expect("plane");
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
        let frame = compositor.compose_readable(&view, &draws).expect("compose");
        let pixels = compositor.read_rgba8(&frame).expect("readback");
        (pixels, compositor.film_stats().expect("a film frame"))
    };
    // 1600 × 1000 RGBA32F is 25 MB, over the 8 MB binding.
    let (pixels, stats) = render(&small);
    let (expected, _) = render(&compositor);
    install_film_renderer(None);
    assert_eq!(stats.window, (1600, 1000));
    assert!(pixels == expected, "the CPU path looks the same");
}
