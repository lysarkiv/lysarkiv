use image_domain::{
    CurveTable, Dimensions, EditParameters, GrainPlan, OutputSpace, PreparedGrading, PreparedLut,
    PreparedTone, ProcessVersion, ProfileStage, ToneCurve, Vignettes, WorkingLinearRgb,
    compress_display_gamut,
};

pub fn linear_to_srgb(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

/// The final pass on one pixel: exposed, adjusted scene-linear RGB through
/// the process's tone curve, if any, to 8-bit sRGB, then the LUT look
/// (#81), if any, then the Tone Curve (#248), if any, then Colour Grading
/// (#267), if any. Without a curve, values are clipped by the display
/// encoding alone (processes 1 to 3). Callers prepare the LUT once per
/// render with `LookLut::prepare`, which gives none at a strength of 0, so
/// without a LUT, a Tone Curve table or a grade their steps are skipped and
/// the bytes are exactly those of a render without them. A camera profile (#254) first applies its
/// LookTable to `adjusted` and, when it has one, its tone curve in place of
/// the process's. This is the CPU twin of `display()` and `look()` in
/// `display.wgsl`, `profile_look` and `profile_tone` in `profile.wgsl` and
/// `tone_curves` and `grade` in `tiled.wgsl`.
pub fn display_rgb8(
    adjusted: [f32; 3],
    tone_curve: Option<ToneCurve>,
    lut: Option<&PreparedLut>,
    curves: Option<&CurveTable>,
    grading: Option<&PreparedGrading>,
    profile: Option<&ProfileStage>,
) -> [u8; 3] {
    display_rgb(adjusted, tone_curve, lut, curves, grading, profile).map(quantize)
}

/// [`display_rgb8`] before the 8-bit quantisation: encoded sRGB in
/// `0..=1`, which the post-crop vignette's Paint style (#189) reads.
pub fn display_rgb(
    adjusted: [f32; 3],
    tone_curve: Option<ToneCurve>,
    lut: Option<&PreparedLut>,
    curves: Option<&CurveTable>,
    grading: Option<&PreparedGrading>,
    profile: Option<&ProfileStage>,
) -> [f32; 3] {
    display_rgb_in(
        OutputSpace::Srgb,
        adjusted,
        tone_curve,
        lut,
        curves,
        grading,
        profile,
    )
}

/// [`display_rgb`] encoded for `output`: Display P3 converts the curved
/// linear Rec. 709 to P3's primaries before the encoding's clip, so colours
/// outside sRGB but inside P3 are kept. The LUT (display input), the Tone
/// Curve and Colour Grading then work on the P3-encoded values.
pub fn display_rgb_in(
    output: OutputSpace,
    adjusted: [f32; 3],
    tone_curve: Option<ToneCurve>,
    lut: Option<&PreparedLut>,
    curves: Option<&CurveTable>,
    grading: Option<&PreparedGrading>,
    profile: Option<&ProfileStage>,
) -> [f32; 3] {
    let profile_tone = profile.is_some_and(ProfileStage::has_tone_curve);
    let signed = ToneCurve::is_signed(tone_curve);
    let (adjusted, curved) = match profile {
        Some(profile) => {
            let looked = profile.look(adjusted);
            let curved = if profile_tone && signed {
                profile.tone_signed(looked)
            } else if profile_tone {
                profile.tone(looked)
            } else {
                tone_curve.map_or(looked, |curve| curve.apply(looked))
            };
            (looked, curved)
        }
        None => (
            adjusted,
            tone_curve.map_or(adjusted, |curve| curve.apply(adjusted)),
        ),
    };
    // Process 19 compresses the gamut softly where earlier processes clip
    // each channel.
    let display = match output {
        _ if signed => compress_display_gamut(curved, output).map(linear_to_srgb),
        OutputSpace::Srgb => curved.map(linear_to_srgb),
        OutputSpace::DisplayP3 => output.from_rec709(curved).map(linear_to_srgb),
    };
    let shown = match lut {
        Some(lut) => lut.apply(display, adjusted),
        None => display,
    };
    let shown = match curves {
        Some(table) => table.apply(shown),
        None => shown,
    };
    match grading {
        Some(grading) => grading.apply(shown),
        None => shown,
    }
}

/// An encoded `0..=1` value as an 8-bit code.
pub fn quantize(value: f32) -> u8 {
    (value * 255.0).round() as u8
}

/// The final pass on one scene-linear pixel: `2^EV` exposure, the tone
/// controls (#56) and black & white (#130), then [`display_rgb8`] (tone
/// curve, sRGB, the LUT, #81, the Tone Curve's table, #248, which callers
/// sample once per render with `ToneCurves::table`, and Colour Grading,
/// #267, prepared once with `ColourGrading::prepare`), with a camera
/// profile's (#254) scene step before exposure. This is the per-pixel body of
/// [`render_reference`] and the final pass of `render-core`'s export render,
/// so the two agree exactly. `tone` is prepared once per render
/// ([`image_domain::ToneAdjustments::prepare`]), not per pixel.
// The final pass's per-render parts, each passed as the GPU's uniforms are.
#[allow(clippy::too_many_arguments)]
pub fn final_pass_rgb8(
    linear: [f32; 3],
    exposure_scale: f32,
    tone: &PreparedTone,
    tone_curve: Option<ToneCurve>,
    lut: Option<&PreparedLut>,
    curves: Option<&CurveTable>,
    grading: Option<&PreparedGrading>,
    profile: Option<&ProfileStage>,
) -> [u8; 3] {
    final_pass_rgb8_in(
        OutputSpace::Srgb,
        linear,
        exposure_scale,
        tone,
        tone_curve,
        lut,
        curves,
        grading,
        profile,
    )
}

/// [`final_pass_rgb8`] encoded for `output` ([`display_rgb_in`]).
#[allow(clippy::too_many_arguments)]
pub fn final_pass_rgb8_in(
    output: OutputSpace,
    linear: [f32; 3],
    exposure_scale: f32,
    tone: &PreparedTone,
    tone_curve: Option<ToneCurve>,
    lut: Option<&PreparedLut>,
    curves: Option<&CurveTable>,
    grading: Option<&PreparedGrading>,
    profile: Option<&ProfileStage>,
) -> [u8; 3] {
    let linear = profile.map_or(linear, |profile| profile.scene(linear));
    display_rgb_in(
        output,
        tone.apply(linear.map(|channel| channel * exposure_scale)),
        tone_curve,
        lut,
        curves,
        grading,
        profile,
    )
    .map(quantize)
}

/// Where a pixel is, for the vignettes (#189): its developed-frame
/// (stored) point, if it has one, for the lens correction, and its point in
/// the frame the post-crop vignette was resolved over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelAt {
    pub stored: Option<(f64, f64)>,
    pub frame: (f64, f64),
}

/// [`final_pass_rgb8`] with the vignettes (#189): process 10's lens gain
/// on `linear` before exposure and the post-crop vignette, on the exposed
/// values before the tone controls (#197's Exposure style) or on the
/// display values last (Paint). The local masks (#198) at the stored point
/// add their exposure after the photo's and their tone edits to the tone
/// controls; the Masks tool's overlay tints the display values last. A
/// camera profile's (#254) scene step follows the lens gain; range masks
/// read the exposed pixel before it, as the spatial stage's ranges and the
/// colour range eyedropper do. The grain (#265), resolved for the pixel's
/// size ([`Vignettes::grain_plans`]), offsets the display values after the
/// painted vignette and before the overlay. With [`Vignettes::OFF`] and no
/// grain the bytes are exactly [`final_pass_rgb8`]'s. The CPU twin of
/// `tiled.wgsl`'s final pass.
// The final pass's per-render parts, each passed as the GPU's uniforms are.
#[allow(clippy::too_many_arguments)]
pub fn final_pass_at_rgb8(
    linear: [f32; 3],
    exposure_scale: f32,
    tone: &PreparedTone,
    tone_curve: Option<ToneCurve>,
    lut: Option<&PreparedLut>,
    curves: Option<&CurveTable>,
    grading: Option<&PreparedGrading>,
    vignettes: &Vignettes,
    at: PixelAt,
    profile: Option<&ProfileStage>,
    grain: Option<&GrainPlan>,
) -> [u8; 3] {
    final_pass_at_rgb8_in(
        OutputSpace::Srgb,
        linear,
        exposure_scale,
        tone,
        tone_curve,
        lut,
        curves,
        grading,
        vignettes,
        at,
        profile,
        grain,
    )
}

/// [`final_pass_at_rgb8`] encoded for `output` ([`display_rgb_in`]).
#[allow(clippy::too_many_arguments)]
pub fn final_pass_at_rgb8_in(
    output: OutputSpace,
    linear: [f32; 3],
    exposure_scale: f32,
    tone: &PreparedTone,
    tone_curve: Option<ToneCurve>,
    lut: Option<&PreparedLut>,
    curves: Option<&CurveTable>,
    grading: Option<&PreparedGrading>,
    vignettes: &Vignettes,
    at: PixelAt,
    profile: Option<&ProfileStage>,
    grain: Option<&GrainPlan>,
) -> [u8; 3] {
    let linear = match (vignettes.lens, at.stored) {
        (Some(lens), Some(stored)) => lens.apply(linear, stored),
        _ => linear,
    };
    let scene = linear.map(|channel| channel * exposure_scale);
    let linear = profile.map_or(linear, |profile| profile.scene(linear));
    let exposed = linear.map(|channel| channel * exposure_scale);
    let local;
    let (exposed, tone) = match at.stored {
        Some(stored) if !vignettes.masks.is_empty() => {
            let (exposed, adjusted) =
                vignettes
                    .masks
                    .apply_reading(exposed, scene, tone.adjustments(), stored);
            local = tone.with_controls(&adjusted);
            (exposed, &local)
        }
        _ => (exposed, tone),
    };
    let overlay = vignettes.overlay.zip(at.stored);
    let grain = grain.zip(at.stored);
    match (vignettes.post_crop, overlay, grain) {
        (None, None, None) => display_rgb_in(
            output,
            tone.apply(exposed),
            tone_curve,
            lut,
            curves,
            grading,
            profile,
        )
        .map(quantize),
        (post_crop, overlay, grain) => {
            let adjusted = match post_crop {
                Some(vignette) => tone.apply(vignette.apply_exposed(exposed, at.frame)),
                None => tone.apply(exposed),
            };
            let mut shown =
                display_rgb_in(output, adjusted, tone_curve, lut, curves, grading, profile);
            if let Some(vignette) = post_crop {
                shown = vignette.apply_display(shown, at.frame);
            }
            if let Some((grain, stored)) = grain {
                shown = grain.apply(shown, stored);
            }
            if let Some((overlay, stored)) = overlay {
                shown = overlay.apply(shown, stored, scene);
            }
            shown.map(quantize)
        }
    }
}

/// The linear develop stage on one pixel: `rgb' = M · rgb` with a row-major
/// matrix, the CPU twin of `TiledCompositor::apply_linear`.
pub fn linear_stage(matrix: [f32; 9], rgb: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|row| {
        matrix[row * 3] * rgb[0] + matrix[row * 3 + 1] * rgb[1] + matrix[row * 3 + 2] * rgb[2]
    })
}

/// CPU reference for the viewport pass, evaluated under the edits' own
/// process version. It fits the stored image with no framing, so it leaves
/// out the vignettes (#189), which need the frame: [`final_pass_at_rgb8`]
/// and `compose_reference` are their twins, and the camera profile (#254), which
/// needs the camera. Like the GPU parameter path, the process match must stay
/// exhaustive and wildcard-free. Process 6's spatial stage is not per pixel:
/// callers apply it to `image` first (`image_domain::SpatialKernel::apply`),
/// as the Develop view does before composing.
#[deny(clippy::wildcard_enum_match_arm)]
pub fn render_reference(
    image: &WorkingLinearRgb,
    output: Dimensions,
    edits: EditParameters,
) -> Vec<u8> {
    let source = image.dimensions();
    let source_aspect = source.width() as f32 / source.height() as f32;
    let output_aspect = output.width() as f32 / output.height() as f32;
    let (fit_width, fit_height) = if output_aspect > source_aspect {
        (
            output.height() as f32 * source_aspect,
            output.height() as f32,
        )
    } else {
        (output.width() as f32, output.width() as f32 / source_aspect)
    };
    let offset_x = (output.width() as f32 - fit_width) * 0.5;
    let offset_y = (output.height() as f32 - fit_height) * 0.5;
    let (scale, tone, tone_curve) = match edits.process {
        ProcessVersion::V1
        | ProcessVersion::V2
        | ProcessVersion::V3
        | ProcessVersion::V4
        | ProcessVersion::V5
        | ProcessVersion::V6
        | ProcessVersion::V7
        | ProcessVersion::V8
        | ProcessVersion::V9
        | ProcessVersion::V10
        | ProcessVersion::V11
        | ProcessVersion::V12
        | ProcessVersion::V13
        | ProcessVersion::V14
        | ProcessVersion::V15
        | ProcessVersion::V16
        | ProcessVersion::V17
        | ProcessVersion::V18
        | ProcessVersion::V19 => (
            edits.exposure.scale(),
            edits
                .tone
                .prepare_for(ToneCurve::for_process(edits.process)),
            ToneCurve::for_process(edits.process),
        ),
    };
    let curves = edits.curves.active().map(|curves| curves.table());
    let grading = edits.grading.active().map(|grading| grading.prepare());
    let lut = edits.lut.and_then(|lut| lut.prepare(tone_curve));
    let mut bytes = Vec::with_capacity(output.pixel_count().unwrap_or_default() * 4);

    for y in 0..output.height() {
        for x in 0..output.width() {
            let u = (x as f32 + 0.5 - offset_x) / fit_width;
            let v = (y as f32 + 0.5 - offset_y) / fit_height;
            if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                bytes.extend_from_slice(&[14, 15, 13, 255]);
                continue;
            }
            let source_x = ((u * source.width() as f32).floor() as u32).min(source.width() - 1);
            let source_y = ((v * source.height() as f32).floor() as u32).min(source.height() - 1);
            let index = (source_y * source.width() + source_x) as usize;
            bytes.extend_from_slice(&final_pass_rgb8(
                image.pixels()[index],
                scale,
                &tone,
                tone_curve,
                lut.as_ref(),
                curves.as_ref(),
                grading.as_ref(),
                None,
            ));
            bytes.push(255);
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use image_domain::{DomainError, ExposureEv};

    /// Range masks (#198 step 6) read the exposed pixel before the camera
    /// profile (#254), as the spatial stage's ranges and the colour range
    /// eyedropper do: a pixel a luminance range selects without the
    /// profile is the one it selects with it, also where the profiled
    /// pixel falls on the other side of the range.
    #[test]
    fn range_masks_read_the_pixel_before_the_camera_profile() {
        use image_domain::{
            CameraProfile, LocalEdits, LocalMask, LocalMasks, LocalParts, LocalShape, ProfileRef,
        };
        let parts =
            camera_profiles::synthetic_parts("Lysarkiv Synthetic", "Lysarkiv Test Camera", 2.0);
        let profile: &'static CameraProfile =
            Box::leak(Box::new(CameraProfile::new(parts).expect("valid")));
        let stage = ProfileStage::bind(
            ProfileRef(profile),
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [1.0, 1.0, 1.0],
        )
        .expect("binds");
        let range = LocalShape::Luminance {
            low: 30.0,
            high: 60.0,
            feather: 0.0,
        };
        let mask = LocalMask {
            parts: LocalParts::NONE,
            shape: range,
            invert: false,
            edits: LocalEdits {
                exposure: 1.0,
                ..LocalEdits::NONE
            },
        };
        let stored = (8.0, 8.0);
        let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let fields = LocalMasks::new([mask]).fields(stored, identity);
        let masked = Vignettes {
            masks: fields,
            ..Vignettes::OFF
        };
        let tone = image_domain::ToneAdjustments::default().prepare();
        let at = PixelAt {
            stored: Some((4.0, 4.0)),
            frame: (4.0, 4.0),
        };
        let render = |rgb: [f32; 3], vignettes: &Vignettes| {
            final_pass_at_rgb8(
                rgb,
                1.0,
                &tone,
                None,
                None,
                None,
                None,
                vignettes,
                at,
                Some(&stage),
                None,
            )
        };
        let (mut selected, mut unselected, mut crossing) = (0, 0, 0);
        let tints = [
            [1.1, 1.0, 0.85],
            [1.8, 0.7, 0.3],
            [0.3, 0.9, 1.6],
            [0.5, 1.5, 0.4],
        ];
        for step in 0..256 {
            let grey = 0.01 + (step / 4) as f32 * 0.015;
            let rgb = tints[step % 4].map(|tint| grey * tint);
            let plain = fields.at((4.0, 4.0), rgb).exposure > 0.0;
            let profiled = fields.at((4.0, 4.0), stage.scene(rgb)).exposure > 0.0;
            crossing += usize::from(plain != profiled);
            let lifted = render(rgb, &masked) != render(rgb, &Vignettes::OFF);
            assert_eq!(lifted, plain, "{rgb:?}");
            if plain {
                selected += 1;
            } else {
                unselected += 1;
            }
        }
        assert!(selected > 0 && unselected > 0);
        assert!(
            crossing > 0,
            "the profile moves some pixels across the range"
        );
    }

    /// A green outside sRGB (negative red in Rec. 709) clips red to 0 in
    /// sRGB but keeps it in Display P3; a grey encodes the same in both.
    #[test]
    fn display_p3_keeps_a_green_that_srgb_clips() {
        let green = [-0.012_47, 0.621_03, 0.060_69];
        let encode = |output, rgb| display_rgb_in(output, rgb, None, None, None, None, None);
        let srgb = encode(OutputSpace::Srgb, green);
        let p3 = encode(OutputSpace::DisplayP3, green);
        assert_eq!(srgb, display_rgb(green, None, None, None, None, None));
        assert_eq!(srgb[0], 0.0);
        let expected = [0.1, 0.6, 0.1].map(linear_to_srgb);
        for (got, want) in p3.iter().zip(expected) {
            assert!((got - want).abs() < 2e-3, "{p3:?} vs {expected:?}");
        }
        let grey = [0.18; 3];
        let (a, b) = (
            encode(OutputSpace::Srgb, grey).map(quantize),
            encode(OutputSpace::DisplayP3, grey).map(quantize),
        );
        assert_eq!(a, b);
    }

    #[test]
    fn srgb_transfer_pins_linear_and_nonlinear_branches() {
        assert!((linear_to_srgb(0.0) - 0.0).abs() < f32::EPSILON);
        assert!((linear_to_srgb(0.003_130_8) - 0.040_449_936).abs() < 1e-6);
        assert!((linear_to_srgb(1.0) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn fit_reference_letterboxes_and_applies_exposure() -> Result<(), DomainError> {
        let source_dimensions = Dimensions::new(2, 1)?;
        let image =
            WorkingLinearRgb::new(source_dimensions, vec![[0.25, 0.0, 0.0], [0.0, 0.25, 0.0]])?;
        let output = Dimensions::new(2, 2)?;
        let rendered = render_reference(&image, output, EditParameters::new(ExposureEv::new(1.0)?));

        assert!(rendered[0] > 180);
        assert!(rendered[5] > 180);
        assert_eq!(&rendered[8..16], &[14, 15, 13, 255, 14, 15, 13, 255]);
        Ok(())
    }

    /// FNV-1a, so the pinned values do not depend on a hasher's version.
    fn fnv1a(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// A ramp over the whole scene-linear range, including negative and
    /// above-white values, with varied colour.
    fn pinned_scene() -> Result<WorkingLinearRgb, DomainError> {
        let dimensions = Dimensions::new(64, 16)?;
        let pixels = (0..16)
            .flat_map(|y| {
                (0..64).map(move |x| {
                    let t = x as f32 / 63.0;
                    let level = -0.05 + 8.0 * t * t * t;
                    let tint = y as f32 / 15.0;
                    [
                        level,
                        level * (0.4 + 0.6 * tint),
                        level * (1.0 - 0.7 * tint),
                    ]
                })
            })
            .collect();
        WorkingLinearRgb::new(dimensions, pixels)
    }

    #[test]
    fn processes_one_to_three_keep_their_pinned_output() -> Result<(), DomainError> {
        let image = pinned_scene()?;
        let output = Dimensions::new(64, 16)?;
        for process in [ProcessVersion::V1, ProcessVersion::V2, ProcessVersion::V3] {
            for (stops, expected) in [
                (-2.0, 0xfff3_8b9d_2fbb_e92c_u64),
                (0.0, 0x9e92_1701_4b00_e6e5),
                (1.5, 0xcc78_99eb_87e9_2cd1),
            ] {
                let edits = EditParameters::with_process(process, ExposureEv::new(stops)?);
                let hash = fnv1a(&render_reference(&image, output, edits));
                assert_eq!(hash, expected, "{process} at {stops:+} EV: {hash:#018x}");
            }
        }
        Ok(())
    }

    #[test]
    fn without_a_curve_unbounded_values_clip_only_after_exposure() -> Result<(), DomainError> {
        let dimensions = Dimensions::new(3, 1)?;
        let image = WorkingLinearRgb::new(
            dimensions,
            vec![[4.0, 0.0, 0.0], [0.0, 0.001, 0.0], [-0.25, 0.0, 0.0]],
        )?;

        let darker = render_reference(
            &image,
            dimensions,
            EditParameters::with_process(ProcessVersion::V3, ExposureEv::new(-3.0)?),
        );
        assert_eq!(darker[0], 188, "highlight headroom survives negative EV");
        let brighter = render_reference(
            &image,
            dimensions,
            EditParameters::with_process(ProcessVersion::V3, ExposureEv::new(3.0)?),
        );
        assert_eq!(brighter[5], 22, "tiny positive shadow becomes visible");
        assert_eq!(brighter[8], 0, "negative working value displays as black");
        assert_eq!(image.pixels()[2][0], -0.25);
        Ok(())
    }

    #[test]
    fn process_four_tones_through_the_base_curve() -> Result<(), DomainError> {
        let dimensions = Dimensions::new(4, 1)?;
        let image = WorkingLinearRgb::new(
            dimensions,
            vec![
                [0.18, 0.18, 0.18],
                [1.0, 0.0, 0.0],
                [-0.25, 0.0, 0.0],
                [4.4, 4.0, 2.5],
            ],
        )?;
        let exposure = ExposureEv::new(0.0)?;
        let v3 = render_reference(
            &image,
            dimensions,
            EditParameters::with_process(ProcessVersion::V3, exposure),
        );
        let v4 = render_reference(
            &image,
            dimensions,
            EditParameters::with_process(ProcessVersion::V4, exposure),
        );
        assert_eq!(&v3[0..3], &[118, 118, 118]);
        assert_eq!(
            &v4[0..3],
            &[157, 157, 157],
            "mid grey lifts about +0.9 stop"
        );
        assert_eq!(v3[4], 255, "raw clip saturates without a curve");
        assert!(v4[4] < 255, "the shoulder rolls raw clip towards white");
        assert_eq!(v4[8], 0, "negative values still display as black");
        let lamp = &v4[12..15];
        assert!(
            lamp.iter().all(|value| *value >= 254),
            "lamp {lamp:?} ends near white"
        );
        assert!(lamp.iter().max().unwrap_or(&0) - lamp.iter().min().unwrap_or(&0) <= 1);
        assert_eq!(
            display_rgb8(
                [0.18; 3],
                ToneCurve::for_process(ProcessVersion::V4),
                None,
                None,
                None,
                None
            ),
            [157; 3]
        );
        Ok(())
    }
}
