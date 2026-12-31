//! As-shot RAW development into the project's unbounded working-space image.

use std::collections::HashMap;
use std::fmt;

use rawler::cfa::CFA;
use rawler::imgop::Rect;
use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};
use rawler::imgop::matrix::{multiply, normalize, pseudo_inverse};
use rawler::imgop::xyz::{Illuminant, SRGB_TO_XYZ_D65, XYZ_TO_SRGB_D65};
use rawler::rawimage::RawPhotometricInterpretation;

use image_domain::{Dimensions, DomainError, ProcessVersion, WorkingLinearRgb};

use crate::chromatic::ChromaticCorrection;
use crate::decoder::CameraRaw;
use crate::highlights::HighlightMode;
use crate::linear::develop_linear;
use crate::options::DevelopOptions;
use crate::region::PixelRect;
use crate::xtrans::{XTransDemosaic, develop_residual};

/// Develops a decoded [`CameraRaw`] into a [`WorkingLinearRgb`] using the
/// camera's as-shot white balance.
#[derive(Clone, Copy, Debug, Default)]
pub struct RawDeveloper;

impl RawDeveloper {
    /// Develops `camera` at its as-shot white balance as
    /// [`ProcessVersion::LATEST`] defines ([`DevelopOptions::LATEST`]).
    pub fn develop_as_shot(&self, camera: &CameraRaw) -> Result<WorkingLinearRgb, DevelopError> {
        self.develop_as_shot_with_options(camera, DevelopOptions::LATEST)
    }

    /// Develops `camera` at its as-shot white balance as `process` defines.
    pub fn develop_for_process(
        &self,
        camera: &CameraRaw,
        process: ProcessVersion,
    ) -> Result<WorkingLinearRgb, DevelopError> {
        self.develop_as_shot_with_options(camera, DevelopOptions::for_process(process))
    }

    /// Develops `camera` at its as-shot white balance with `highlights` and
    /// the latest X-Trans demosaic ([`DevelopOptions::with_highlights`]).
    pub fn develop_as_shot_with(
        &self,
        camera: &CameraRaw,
        highlights: HighlightMode,
    ) -> Result<WorkingLinearRgb, DevelopError> {
        self.develop_as_shot_with_options(camera, DevelopOptions::with_highlights(highlights))
    }

    /// Develops `camera` at its as-shot white balance with `options`.
    ///
    /// Bayer inputs use rawler's Rescale, Demosaic, and CropActiveArea steps,
    /// followed by project-owned as-shot white balance, highlight handling
    /// and camera calibration, with no exposure applied. CropDefault is included only
    /// when its geometry is contained by the active area. X-Trans inputs use
    /// the same scaling, white balance, and calibration data with the
    /// project-owned demosaic `options.xtrans_demosaic`.
    ///
    /// The returned developed scene-linear channels remain finite but are not
    /// clamped: negative values and highlight values above one are retained for
    /// later edits. This is developed RGB, not untouched sensor mosaic data.
    ///
    /// With [`crate::ChromaticCorrection::Embedded`] and a usable embedded
    /// profile, the mosaic's lateral chromatic aberration is corrected first,
    /// on a copy (see [`crate::ChromaticCorrection`]); a `camera` that is
    /// already corrected ([`CameraRaw::is_chromatic_corrected`]) is used as
    /// is.
    ///
    /// With [`crate::VignettingCorrection::Embedded`] and a usable embedded
    /// profile, each pixel is then scaled by the vignetting gain at its
    /// position (see the `lens` module). With
    /// [`crate::GainTableMapping::Embedded`] and a LinearRaw DNG that records
    /// a `ProfileGainTableMap`, each pixel is then scaled by the map's gain
    /// (#284). With
    /// [`crate::DynamicRangeCompensation::AsShot`] and a file recording DR
    /// 200 % or 400 %, each pixel then gets the baseline exposure and its
    /// highlight roll-off (see [`crate::BaselineExposure`]).
    pub fn develop_as_shot_with_options(
        &self,
        camera: &CameraRaw,
        options: DevelopOptions,
    ) -> Result<WorkingLinearRgb, DevelopError> {
        self.develop(camera, options, None)
    }

    /// As [`Self::develop_as_shot_with_options`], but with the white balance
    /// `multipliers` (red, green, blue, applied to scaled camera RGB) in
    /// place of the camera's as-shot ones (#59). They are applied where the
    /// as-shot multipliers are, before highlight handling and the camera
    /// matrix; [`crate::CameraWhiteBalance`] derives them from a temperature
    /// and tint.
    pub fn develop_with_white_balance(
        &self,
        camera: &CameraRaw,
        options: DevelopOptions,
        multipliers: [f32; 3],
    ) -> Result<WorkingLinearRgb, DevelopError> {
        self.develop(camera, options, Some(multipliers))
    }

    fn develop(
        &self,
        camera: &CameraRaw,
        options: DevelopOptions,
        multipliers: Option<[f32; 3]>,
    ) -> Result<WorkingLinearRgb, DevelopError> {
        let decoded = jpeg_xl_decoded(camera, options)?;
        let camera = decoded.as_ref().unwrap_or(camera);
        let corrected = chromatic_corrected(camera, options)?;
        let camera = corrected.as_ref().unwrap_or(camera);
        let developed = develop_uncorrected(camera, options, multipliers)?;
        let dimensions = developed.dimensions();
        let vignetting = options
            .vignetting
            .gain(&camera.metadata().embedded_lens, dimensions);
        let gain_map = if camera.is_linear() {
            options
                .gain_table_map
                .stage(camera, camera.linear_image()?.developed_rect())
        } else {
            None
        };
        let baseline = options
            .dynamic_range
            .baseline_for(camera.metadata())
            .map(|baseline| match gain_map {
                Some(_) => baseline.without_rolloff(),
                None => baseline,
            });
        if vignetting.is_none() && gain_map.is_none() && baseline.is_none() {
            return Ok(developed);
        }
        let frame = PixelRect::new(0, 0, dimensions.width(), dimensions.height());
        let mut pixels = developed.into_pixels();
        if let Some(vignetting) = vignetting {
            vignetting.apply(&mut pixels, frame);
        }
        if let Some(gain_map) = gain_map {
            gain_map.apply(&mut pixels, frame);
        }
        if let Some(baseline) = baseline {
            baseline.apply(&mut pixels);
        }
        WorkingLinearRgb::new(dimensions, pixels).map_err(DevelopError::InvalidDomain)
    }
}

/// A copy of a JPEG XL compressed LinearRaw DNG's `camera` decoded as
/// `options` define (#290), or `None` when `camera` is already so decoded.
fn jpeg_xl_decoded(
    camera: &CameraRaw,
    options: DevelopOptions,
) -> Result<Option<CameraRaw>, DevelopError> {
    if camera.is_decoded_as(options.jpeg_xl) {
        return Ok(None);
    }
    let mut decoded = camera.clone();
    decoded.decode_jpeg_xl_as(options.jpeg_xl, None)?;
    Ok(Some(decoded))
}

/// A copy of `camera` with its mosaic's lateral chromatic aberration
/// corrected, or `None` when `options` and the file call for no correction
/// or `camera` is already corrected.
fn chromatic_corrected(
    camera: &CameraRaw,
    options: DevelopOptions,
) -> Result<Option<CameraRaw>, DevelopError> {
    // A LinearRaw frame is demosaiced already: there is no mosaic to shift.
    if camera.chromatic_corrected
        || options.chromatic == ChromaticCorrection::Off
        || camera.is_linear()
    {
        return Ok(None);
    }
    let developed = camera.cfa_mosaic()?.developed_rect();
    let frame = Dimensions::new(
        u32::try_from(developed.width).map_err(|_| DomainError::DimensionsTooLarge)?,
        u32::try_from(developed.height).map_err(|_| DomainError::DimensionsTooLarge)?,
    )?;
    let Some(shift) = options
        .chromatic
        .model(&camera.metadata().embedded_lens, frame)
    else {
        return Ok(None);
    };
    let mut corrected = camera.clone();
    shift.apply(&mut corrected, None)?;
    Ok(Some(corrected))
}

/// The as-shot develop before any vignetting correction or baseline exposure.
fn develop_uncorrected(
    camera: &CameraRaw,
    options: DevelopOptions,
    multipliers: Option<[f32; 3]>,
) -> Result<WorkingLinearRgb, DevelopError> {
    let highlights = options.highlights;
    if camera.is_linear() {
        let image = camera.linear_image()?;
        let developed = image.developed_rect();
        let dimensions = Dimensions::new(
            u32::try_from(developed.width).map_err(|_| DomainError::DimensionsTooLarge)?,
            u32::try_from(developed.height).map_err(|_| DomainError::DimensionsTooLarge)?,
        )?;
        let calibration =
            WorkingCalibration::for_linear(camera, highlights, options.camera_colour)?
                .with_multipliers(multipliers);
        let pixels = develop_linear(&image, developed, &calibration);
        return WorkingLinearRgb::new(dimensions, pixels).map_err(DevelopError::InvalidDomain);
    }
    if is_xtrans(camera) {
        let calibration =
            WorkingCalibration::for_xtrans(camera, highlights, options.camera_colour)?
                .with_multipliers(multipliers);
        return match options.xtrans_demosaic {
            XTransDemosaic::NearestShell => develop_xtrans_as_shot(camera, &calibration),
            XTransDemosaic::ResidualInterpolation => develop_xtrans_residual(camera, &calibration),
        };
    }

    let mut steps = vec![
        ProcessingStep::Rescale,
        ProcessingStep::Demosaic,
        ProcessingStep::CropActiveArea,
    ];
    // rawler 0.7.2 otherwise panics while adapting Fujifilm default crops
    // that are not contained by the active-area crop already applied.
    if default_crop_fits_active_area(camera) {
        steps.push(ProcessingStep::CropDefault);
    }
    let develop = RawDevelop { steps };
    let intermediate = develop
        .develop_intermediate(&camera.raw)
        .map_err(|message| DevelopError::Development(message.to_string()))?;
    let Intermediate::ThreeColor(image) = intermediate else {
        return Err(DevelopError::UnsupportedComponents);
    };
    let dimensions = Dimensions::new(
        u32::try_from(image.width).map_err(|_| DomainError::DimensionsTooLarge)?,
        u32::try_from(image.height).map_err(|_| DomainError::DimensionsTooLarge)?,
    )?;
    let calibration = WorkingCalibration::for_bayer(camera, highlights, options.camera_colour)?
        .with_multipliers(multipliers);
    let pixels = image
        .into_inner()
        .into_iter()
        .map(|pixel| calibration.apply(pixel))
        .collect();
    WorkingLinearRgb::new(dimensions, pixels).map_err(DevelopError::InvalidDomain)
}

pub(crate) fn is_xtrans(camera: &CameraRaw) -> bool {
    is_xtrans_raw(&camera.raw)
}

pub(crate) fn is_xtrans_raw(raw: &rawler::RawImage) -> bool {
    matches!(
        &raw.photometric,
        RawPhotometricInterpretation::Cfa(config) if config.cfa.flat_pattern().len() == 36
    )
}

fn develop_xtrans_residual(
    camera: &CameraRaw,
    calibration: &WorkingCalibration,
) -> Result<WorkingLinearRgb, DevelopError> {
    let mosaic = camera.cfa_mosaic()?;
    let developed = mosaic.developed_rect();
    let frame = mosaic.interpolation_rect();
    if !frame.contains(developed) || !frame.fits_in(mosaic.width(), mosaic.height()) {
        return Err(DevelopError::Development(format!(
            "X-Trans frame {frame:?} does not hold the developed rectangle {developed:?} \
             inside the decoded {}x{} frame",
            mosaic.width(),
            mosaic.height()
        )));
    }
    let dimensions = Dimensions::new(
        u32::try_from(developed.width).map_err(|_| DomainError::DimensionsTooLarge)?,
        u32::try_from(developed.height).map_err(|_| DomainError::DimensionsTooLarge)?,
    )?;
    let pixels = develop_residual(&mosaic, frame, developed, calibration);
    WorkingLinearRgb::new(dimensions, pixels).map_err(DevelopError::InvalidDomain)
}

fn develop_xtrans_as_shot(
    camera: &CameraRaw,
    calibration: &WorkingCalibration,
) -> Result<WorkingLinearRgb, DevelopError> {
    let mut raw = camera.raw.clone();
    raw.apply_scaling()
        .map_err(|message| DevelopError::Development(message.to_string()))?;
    let RawPhotometricInterpretation::Cfa(config) = &raw.photometric else {
        return Err(DevelopError::UnsupportedComponents);
    };
    let active = xtrans_frame(camera);
    let active_right = active
        .x()
        .checked_add(active.width())
        .ok_or(DomainError::DimensionsTooLarge)?;
    let active_bottom = active
        .y()
        .checked_add(active.height())
        .ok_or(DomainError::DimensionsTooLarge)?;
    if active_right > raw.width || active_bottom > raw.height {
        return Err(DevelopError::Development(format!(
            "X-Trans frame {:?} exceeds decoded {}x{} frame",
            active, raw.width, raw.height
        )));
    }
    let pixels = raw.data.as_f32();
    let offsets = xtrans_neighbor_offsets(&config.cfa);
    let pixel_count = active
        .width()
        .checked_mul(active.height())
        .ok_or(DomainError::DimensionsTooLarge)?;
    let mut developed = Vec::with_capacity(pixel_count);

    for output_y in 0..active.height() {
        let raw_y = active.y() + output_y;
        for output_x in 0..active.width() {
            let raw_x = active.x() + output_x;
            let known_channel = config.cfa.color_at(raw_y, raw_x);
            let phase = (raw_y % 6) * 6 + raw_x % 6;
            let mut pixel = [0.0; 3];
            for channel in 0..3 {
                pixel[channel] = if channel == known_channel {
                    pixels[raw_y * raw.width + raw_x]
                } else {
                    interpolate_xtrans_channel(
                        &pixels,
                        raw.width,
                        active,
                        raw_y,
                        raw_x,
                        &offsets[phase][channel],
                    )?
                };
            }
            developed.push(pixel);
        }
    }

    for pixel in &mut developed {
        *pixel = calibration.apply(*pixel);
    }

    let dimensions = Dimensions::new(
        u32::try_from(active.width()).map_err(|_| DomainError::DimensionsTooLarge)?,
        u32::try_from(active.height()).map_err(|_| DomainError::DimensionsTooLarge)?,
    )?;
    WorkingLinearRgb::new(dimensions, developed).map_err(DevelopError::InvalidDomain)
}

/// The D65 colour matrix, or without one the matrix whose illuminant is
/// nearest D65 in reciprocal colour temperature (mired). Illuminants with no
/// known temperature come last; ties go to the lower EXIF LightSource code.
///
/// rawler keeps the matrices in a `HashMap`, whose iteration order changes
/// from one run to the next, so taking its first value would not pick the
/// same matrix every time.
pub(crate) fn daylight_or_nearest_matrix(
    matrices: &HashMap<Illuminant, Vec<f32>>,
) -> Option<&Vec<f32>> {
    const D65_MIRED: f64 = 1.0e6 / 6504.0;
    if let Some(matrix) = matrices.get(&Illuminant::D65) {
        return Some(matrix);
    }
    let rank = |illuminant: Illuminant| {
        let distance = image_domain::illuminant_temperature(illuminant as u16)
            .map_or(f64::INFINITY, |kelvin| (1.0e6 / kelvin - D65_MIRED).abs());
        (distance, illuminant as u16)
    };
    matrices
        .iter()
        .min_by(|(a, _), (b, _)| rank(**a).partial_cmp(&rank(**b)).expect("not NaN"))
        .map(|(_, matrix)| matrix)
}

/// How camera RGB becomes working RGB for a raw without a camera profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CameraColour {
    /// Process 18 and earlier: one colour matrix (the daylight one where
    /// the camera has it), fixed whatever the white balance, which scales
    /// camera RGB channel by channel.
    SingleMatrix,
    /// Process 19: the DNG specification's model. The white balance's
    /// temperature blends the camera's two colour matrices (tungsten and
    /// daylight, for most cameras) and the scene white is adapted to the
    /// working white with Bradford, so colours under warm light keep their
    /// hue. A camera with one usable matrix uses it at every white balance,
    /// still with the adaptation; a four-colour matrix keeps the single
    /// matrix model.
    #[default]
    DualIlluminant,
}

impl CameraColour {
    /// The choice of [`ProcessVersion::LATEST`].
    pub const LATEST: Self = Self::for_process(ProcessVersion::LATEST);

    /// The choice a photo's process version makes.
    pub const fn for_process(process: ProcessVersion) -> Self {
        if process.has_signed_colour() {
            Self::DualIlluminant
        } else {
            Self::SingleMatrix
        }
    }
}

/// The camera's colour model for [`CameraColour::DualIlluminant`]: the two
/// 3×3 colour matrices whose illuminants are furthest apart in temperature
/// (in mired), or the one usable matrix. `None` for a four-colour camera or
/// one whose matrices are not usable.
fn camera_calibrations(
    matrices: &HashMap<Illuminant, Vec<f32>>,
) -> Option<image_domain::CameraCalibrations> {
    let as_matrix = |values: &Vec<f32>| -> Option<image_domain::Matrix3> {
        (values.len() == 9)
            .then(|| std::array::from_fn(|row| std::array::from_fn(|k| values[row * 3 + k])))
    };
    let mut known: Vec<(f64, u16, image_domain::Matrix3)> = matrices
        .iter()
        .filter_map(|(illuminant, values)| {
            let code = *illuminant as u16;
            let kelvin = image_domain::illuminant_temperature(code)?;
            Some((1.0e6 / kelvin, code, as_matrix(values)?))
        })
        .collect();
    known.sort_by(|a, b| (a.0, a.1).partial_cmp(&(b.0, b.1)).expect("not NaN"));
    match known.as_slice() {
        [] => {
            let single = daylight_or_nearest_matrix(matrices)?;
            image_domain::CameraCalibrations::new(&[(Illuminant::D65 as u16, as_matrix(single)?)])
        }
        [only] => image_domain::CameraCalibrations::new(&[(only.1, only.2)]),
        [coolest, .., warmest] => {
            image_domain::CameraCalibrations::new(&[(warmest.1, warmest.2), (coolest.1, coolest.2)])
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct WorkingCalibration {
    camera_to_rgb: [[f32; 4]; 3],
    white_balance: [f32; 4],
    highlights: HighlightMode,
    xyz_to_camera: [[f32; 3]; 4],
    as_shot: [f32; 4],
    /// The camera's colour model under [`CameraColour::DualIlluminant`]:
    /// the matrix then follows the white balance.
    calibrations: Option<image_domain::CameraCalibrations>,
    colour: CameraColour,
}

impl WorkingCalibration {
    pub(crate) fn for_bayer(
        camera: &CameraRaw,
        highlights: HighlightMode,
        colour: CameraColour,
    ) -> Result<Self, DevelopError> {
        let matrix = daylight_or_nearest_matrix(&camera.raw.color_matrix)
            .ok_or_else(|| DevelopError::Development("camera color matrix is missing".into()))?;
        Self::new(matrix, camera.raw.wb_coeffs, highlights, "Bayer")?.with_colour(camera, colour)
    }

    pub(crate) fn for_xtrans(
        camera: &CameraRaw,
        highlights: HighlightMode,
        colour: CameraColour,
    ) -> Result<Self, DevelopError> {
        let matrix = camera
            .raw
            .color_matrix
            .get(&Illuminant::D65)
            .ok_or_else(|| {
                DevelopError::Development("X-Trans D65 color matrix is missing".into())
            })?;
        Self::new(matrix, camera.raw.wb_coeffs, highlights, "X-Trans D65")?
            .with_colour(camera, colour)
    }

    /// The calibration of a LinearRaw frame (#279): an RGB frame's colour
    /// matrix and as-shot white balance as for a Bayer mosaic. A monochrome
    /// frame, or an RGB one without a colour matrix (some scanner DNGs), is
    /// taken as working RGB already: grey stays grey, exactly. A float
    /// frame's values past white are scene highlights, not clipped ones, so
    /// none is reconstructed (#285).
    pub(crate) fn for_linear(
        camera: &CameraRaw,
        highlights: HighlightMode,
        colour: CameraColour,
    ) -> Result<Self, DevelopError> {
        let highlights = match camera.raw.data {
            rawler::rawimage::RawImageData::Integer(_) => highlights,
            rawler::rawimage::RawImageData::Float(_) => HighlightMode::Unclipped,
        };
        if camera.raw.cpp == 3
            && let Some(matrix) = daylight_or_nearest_matrix(&camera.raw.color_matrix)
        {
            return Self::new(matrix, camera.raw.wb_coeffs, highlights, "LinearRaw")?
                .with_colour(camera, colour);
        }
        let white_balance = if camera.raw.cpp == 3 && !camera.raw.wb_coeffs[0].is_nan() {
            camera.raw.wb_coeffs
        } else {
            [1.0; 4]
        };
        Ok(Self {
            colour,
            ..Self::working(white_balance, highlights)
        })
    }

    /// Camera RGB that is working RGB: the identity matrix, with the colour
    /// matrix of working RGB itself for white balance models.
    fn working(white_balance: [f32; 4], highlights: HighlightMode) -> Self {
        let mut xyz_to_camera = [[0.0; 3]; 4];
        xyz_to_camera[..3].copy_from_slice(&XYZ_TO_SRGB_D65);
        let mut camera_to_rgb = [[0.0; 4]; 3];
        for (row, values) in camera_to_rgb.iter_mut().enumerate() {
            values[row] = 1.0;
        }
        Self {
            camera_to_rgb,
            white_balance,
            highlights,
            xyz_to_camera,
            as_shot: white_balance,
            calibrations: None,
            colour: CameraColour::SingleMatrix,
        }
    }

    fn new(
        matrix: &[f32],
        mut white_balance: [f32; 4],
        highlights: HighlightMode,
        matrix_name: &str,
    ) -> Result<Self, DevelopError> {
        if matrix.len() < 9 || !matrix.len().is_multiple_of(3) || matrix.len() > 12 {
            return Err(DevelopError::Development(format!(
                "{matrix_name} color matrix has {} values; expected 9 or 12",
                matrix.len()
            )));
        }
        let mut xyz_to_camera = [[0.0; 3]; 4];
        for (row, values) in matrix.chunks_exact(3).enumerate() {
            xyz_to_camera[row].copy_from_slice(values);
        }
        if white_balance[0].is_nan() {
            white_balance = [1.0; 4];
        }
        Ok(Self {
            camera_to_rgb: pseudo_inverse(normalize(multiply(&xyz_to_camera, &SRGB_TO_XYZ_D65))),
            white_balance,
            highlights,
            xyz_to_camera,
            as_shot: white_balance,
            calibrations: None,
            colour: CameraColour::SingleMatrix,
        })
    }

    /// This calibration under `colour`: for
    /// [`CameraColour::DualIlluminant`], the camera's colour matrices
    /// (when it has usable three-colour ones), with the camera-to-working
    /// matrix for the as-shot white balance. A DNG's are its own, with its
    /// `AnalogBalance` and `CameraCalibration` folded in
    /// ([`crate::dng::DngColour`]), and an as-shot white recorded as
    /// `AsShotWhiteXY` is turned into multipliers through them.
    fn with_colour(self, camera: &CameraRaw, colour: CameraColour) -> Result<Self, DevelopError> {
        self.with_model(colour, camera.dng_colour.as_ref(), &camera.raw.color_matrix)
    }

    /// [`Self::with_colour`] for a camera with the DNG colour `dng` (when
    /// it is a DNG) and `rawler`'s colour `matrices`.
    fn with_model(
        mut self,
        colour: CameraColour,
        dng: Option<&crate::dng::DngColour>,
        matrices: &HashMap<Illuminant, Vec<f32>>,
    ) -> Result<Self, DevelopError> {
        self.colour = colour;
        if colour == CameraColour::DualIlluminant {
            self.calibrations = match dng {
                Some(dng) => image_domain::CameraCalibrations::from_dng(&dng.calibrations),
                None => camera_calibrations(matrices),
            };
            if let Some(calibrations) = &self.calibrations {
                if let Some(white) = dng.and_then(|dng| dng.as_shot_white) {
                    let neutral = calibrations.neutral_for_white(white);
                    if neutral
                        .iter()
                        .all(|value| value.is_finite() && *value > 0.0)
                    {
                        let green = f64::from(self.white_balance[1]) * neutral[1];
                        for (multiplier, value) in self.white_balance.iter_mut().zip(neutral) {
                            *multiplier = (green / value) as f32;
                        }
                        self.as_shot = self.white_balance;
                    }
                }
                let neutral = self.white_balance_neutral();
                let matrix = calibrations.balanced_to_working(neutral).ok_or_else(|| {
                    DevelopError::Development("camera colour matrices are singular".into())
                })?;
                self.camera_to_rgb = narrow(matrix);
            }
        }
        Ok(self)
    }

    /// The camera neutral of the current white balance (`1 / multipliers`).
    fn white_balance_neutral(&self) -> [f64; 3] {
        std::array::from_fn(|c| 1.0 / f64::from(self.white_balance[c]))
    }

    pub(crate) fn highlights(&self) -> HighlightMode {
        self.highlights
    }

    pub(crate) fn camera_colour(&self) -> CameraColour {
        self.colour
    }

    /// The camera's colour model, when the camera-to-working matrix follows
    /// the white balance ([`CameraColour::DualIlluminant`]).
    pub(crate) fn calibrations(&self) -> Option<image_domain::CameraCalibrations> {
        self.calibrations
    }

    /// This calibration with `multipliers` in place of the as-shot white
    /// balance; `None` keeps the as-shot multipliers. Under
    /// [`CameraColour::DualIlluminant`] the camera-to-working matrix
    /// follows them (kept when the model has none for them).
    pub(crate) fn with_multipliers(mut self, multipliers: Option<[f32; 3]>) -> Self {
        if let Some([red, green, blue]) = multipliers {
            self.white_balance = [red, green, blue, self.as_shot[3]];
            if let Some(matrix) = self.calibrations.and_then(|calibrations| {
                calibrations.balanced_to_working(self.white_balance_neutral())
            }) {
                self.camera_to_rgb = narrow(matrix);
            }
        }
        self
    }

    /// The camera's as-shot multipliers (red, green, blue) as applied.
    pub(crate) fn as_shot_multipliers(&self) -> [f32; 3] {
        [self.as_shot[0], self.as_shot[1], self.as_shot[2]]
    }

    /// The colour matrix rows (XYZ to camera red, green and blue).
    pub(crate) fn xyz_to_camera(&self) -> [[f32; 3]; 3] {
        [
            self.xyz_to_camera[0],
            self.xyz_to_camera[1],
            self.xyz_to_camera[2],
        ]
    }

    /// The white-balanced camera RGB to working RGB matrix.
    pub(crate) fn camera_to_working(&self) -> [[f32; 3]; 3] {
        std::array::from_fn(|row| std::array::from_fn(|column| self.camera_to_rgb[row][column]))
    }

    pub(crate) fn apply(&self, pixel: [f32; 3]) -> [f32; 3] {
        let balanced = [
            pixel[0] * self.white_balance[0],
            pixel[1] * self.white_balance[1],
            pixel[2] * self.white_balance[2],
        ];
        let camera_rgb = self.highlights.apply(pixel, balanced);
        std::array::from_fn(|output| {
            self.camera_to_rgb[output][0] * camera_rgb[0]
                + self.camera_to_rgb[output][1] * camera_rgb[1]
                + self.camera_to_rgb[output][2] * camera_rgb[2]
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct NeighborOffset {
    x: isize,
    y: isize,
    radius: usize,
}

/// Per output channel, the same-colour neighbours of one X-Trans phase in
/// search order (by Chebyshev radius 1..=3, then row, then column).
pub(crate) type NeighborOffsets = [Vec<NeighborOffset>; 3];

/// The neighbour search order for each of the 36 X-Trans phases, indexed by
/// `(y % 6) * 6 + x % 6` in sensor coordinates.
pub(crate) fn xtrans_neighbor_offsets(cfa: &CFA) -> Vec<NeighborOffsets> {
    (0..36)
        .map(|phase| {
            let phase_y = phase / 6;
            let phase_x = phase % 6;
            std::array::from_fn(|channel| {
                let mut offsets = Vec::new();
                for radius in 1_isize..=3 {
                    for y in -radius..=radius {
                        for x in -radius..=radius {
                            if x.abs().max(y.abs()) != radius {
                                continue;
                            }
                            let sample_y = (phase_y as isize + y).rem_euclid(6) as usize;
                            let sample_x = (phase_x as isize + x).rem_euclid(6) as usize;
                            if cfa.color_at(sample_y, sample_x) == channel {
                                offsets.push(NeighborOffset {
                                    x,
                                    y,
                                    radius: radius as usize,
                                });
                            }
                        }
                    }
                }
                offsets
            })
        })
        .collect()
}

/// Averages the nearest shell of same-colour neighbours of `(raw_x, raw_y)`
/// that lie inside `active`. `pixels` is a row-major plane `width` samples
/// wide in the same coordinates as `active`.
pub(crate) fn interpolate_xtrans_channel(
    pixels: &[f32],
    width: usize,
    active: Rect,
    raw_y: usize,
    raw_x: usize,
    offsets: &[NeighborOffset],
) -> Result<f32, DevelopError> {
    let active_right = active.x() + active.width();
    let active_bottom = active.y() + active.height();
    let mut radius = 0;
    let mut sum = 0.0;
    let mut count = 0;

    for offset in offsets {
        if offset.radius != radius {
            if count > 0 {
                return Ok(sum / count as f32);
            }
            radius = offset.radius;
        }
        let Some(y) = raw_y.checked_add_signed(offset.y) else {
            continue;
        };
        let Some(x) = raw_x.checked_add_signed(offset.x) else {
            continue;
        };
        if y >= active.y() && y < active_bottom && x >= active.x() && x < active_right {
            sum += pixels[y * width + x];
            count += 1;
        }
    }

    if count == 0 {
        Err(DevelopError::Development(format!(
            "X-Trans interpolation found no neighbor at ({raw_x}, {raw_y})"
        )))
    } else {
        Ok(sum / count as f32)
    }
}

/// The sensor rectangle an X-Trans frame develops, which is also the
/// rectangle its interpolation treats as the whole image.
///
/// This is the crop the RAF records (`RawImageCropTopLeft` and
/// `RawImageCroppedSize`) when it lies inside the decoded mosaic, and the
/// active area otherwise. The bundled X-Trans active areas can include
/// unexposed rows and omit exposed columns (X-Pro2: 5920x4038 at the origin,
/// with five black rows on top, against the recorded 6000x4000 at left 16,
/// top 21), so the recorded crop is preferred.
pub(crate) fn xtrans_frame(camera: &CameraRaw) -> Rect {
    xtrans_frame_of(&camera.raw)
}

pub(crate) fn xtrans_frame_of(raw: &rawler::RawImage) -> Rect {
    let full = Rect::new(Default::default(), raw.dim());
    match raw.crop_area {
        Some(crop)
            if crop.width() > 0
                && crop.height() > 0
                && crop
                    .x()
                    .checked_add(crop.width())
                    .is_some_and(|right| right <= raw.width)
                && crop
                    .y()
                    .checked_add(crop.height())
                    .is_some_and(|bottom| bottom <= raw.height) =>
        {
            crop
        }
        _ => raw.active_area.unwrap_or(full),
    }
}

pub(crate) fn default_crop_fits_active_area(camera: &CameraRaw) -> bool {
    crop_fits_active_area(&camera.raw)
}

pub(crate) fn crop_fits_active_area(raw: &rawler::RawImage) -> bool {
    let Some(crop) = raw.crop_area else {
        return true;
    };
    let Some(active) = raw.active_area else {
        return true;
    };

    crop.x() >= active.x()
        && crop.y() >= active.y()
        && crop.x().checked_add(crop.width()) <= active.x().checked_add(active.width())
        && crop.y().checked_add(crop.height()) <= active.y().checked_add(active.height())
}

/// A failure while developing a decoded RAW frame.
#[derive(Debug)]
pub enum DevelopError {
    /// The underlying rawler development pipeline failed.
    Development(String),
    /// The development pipeline did not produce three-color RGB output.
    UnsupportedComponents,
    /// The developed frame did not satisfy this crate's domain invariants.
    InvalidDomain(DomainError),
    /// A requested region is empty or not inside the developed frame (or,
    /// for binning, the block grid).
    InvalidRegion {
        region: crate::region::PixelRect,
        frame: Dimensions,
    },
    /// The binning factor is not supported for this CFA layout, or the grid
    /// does not belong to this source.
    UnsupportedBinFactor {
        factor: u32,
        layout: crate::region::CfaLayout,
    },
    /// The work was cancelled ([`crate::MosaicSource::with_options_cancellable`]).
    Cancelled,
}

impl fmt::Display for DevelopError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Development(message) => write!(formatter, "RAW development failed: {message}"),
            Self::UnsupportedComponents => {
                write!(formatter, "RAW development did not produce three-color RGB")
            }
            Self::InvalidDomain(source) => write!(formatter, "invalid working image: {source}"),
            Self::InvalidRegion { region, frame } => write!(
                formatter,
                "region {}x{} at ({}, {}) is empty or outside the {}x{} frame",
                region.width,
                region.height,
                region.x,
                region.y,
                frame.width(),
                frame.height()
            ),
            Self::UnsupportedBinFactor { factor, layout } => write!(
                formatter,
                "binning factor {factor} is not supported for {layout} mosaics (supported: {:?})",
                layout.bin_factors()
            ),
            Self::Cancelled => write!(formatter, "RAW development cancelled"),
        }
    }
}

impl std::error::Error for DevelopError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidDomain(source) => Some(source),
            _ => None,
        }
    }
}

impl From<DomainError> for DevelopError {
    fn from(source: DomainError) -> Self {
        Self::InvalidDomain(source)
    }
}

/// A 3×3 camera-to-working matrix in the calibration's layout (the
/// fourth camera channel unused).
fn narrow(matrix: [[f64; 3]; 3]) -> [[f32; 4]; 3] {
    matrix.map(|row| [row[0] as f32, row[1] as f32, row[2] as f32, 0.0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fallback_matrix_is_the_same_whatever_the_map_order() {
        // Each `HashMap` gets its own random seed, so the order its values
        // come out in varies between maps and between runs.
        let entries = [
            (Illuminant::A, vec![1.0; 9]),
            (Illuminant::D50, vec![2.0; 9]),
            (Illuminant::Unknown, vec![3.0; 9]),
            (Illuminant::D75, vec![4.0; 9]),
        ];
        for round in 0..64 {
            let mut matrices = HashMap::new();
            for index in 0..entries.len() {
                let (illuminant, matrix) = &entries[(index + round) % entries.len()];
                matrices.insert(*illuminant, matrix.clone());
            }
            // D75 (133 mired) is nearer D65 (154) than D50 (200).
            assert_eq!(daylight_or_nearest_matrix(&matrices), Some(&vec![4.0; 9]));
            matrices.remove(&Illuminant::D75);
            assert_eq!(daylight_or_nearest_matrix(&matrices), Some(&vec![2.0; 9]));
            matrices.remove(&Illuminant::D50);
            assert_eq!(daylight_or_nearest_matrix(&matrices), Some(&vec![1.0; 9]));
            matrices.remove(&Illuminant::A);
            assert_eq!(daylight_or_nearest_matrix(&matrices), Some(&vec![3.0; 9]));
            matrices.insert(Illuminant::D65, vec![5.0; 9]);
            assert_eq!(daylight_or_nearest_matrix(&matrices), Some(&vec![5.0; 9]));
        }
    }

    #[test]
    fn equally_near_illuminants_resolve_to_the_lower_code() {
        // Daylight (1), Flash (4) and FineWeather (9) are all 5500 K.
        for _ in 0..64 {
            let matrices = HashMap::from([
                (Illuminant::FineWeather, vec![9.0; 9]),
                (Illuminant::Flash, vec![4.0; 9]),
                (Illuminant::Daylight, vec![1.0; 9]),
            ]);
            assert_eq!(daylight_or_nearest_matrix(&matrices), Some(&vec![1.0; 9]));
        }
    }

    /// The Fujifilm X-T3's colour matrices from rawler's camera data
    /// (Adobe's ColorMatrix1 and 2).
    fn x_t3() -> HashMap<Illuminant, Vec<f32>> {
        HashMap::from([
            (
                Illuminant::A,
                vec![
                    1.6064, -0.9942, 0.112, -0.376, 1.2096, 0.1853, -0.0007, 0.0545, 0.6654,
                ],
            ),
            (
                Illuminant::D65,
                vec![
                    1.3426, -0.6334, -0.1177, -0.4244, 1.2136, 0.2371, -0.058, 0.1303, 0.598,
                ],
            ),
        ])
    }

    const SRGB_TO_XYZ: [[f64; 3]; 3] = [
        [0.4124564, 0.3575761, 0.1804375],
        [0.2126729, 0.7151522, 0.0721750],
        [0.0193339, 0.1191920, 0.9503041],
    ];

    fn mul(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|r| (0..3).map(|k| m[r][k] * v[k]).sum())
    }

    /// Linear Bradford from the white `from` to `to` (both XYZ, Y = 1).
    fn bradford(from: [f64; 3], to: [f64; 3]) -> [[f64; 3]; 3] {
        const B: [[f64; 3]; 3] = [
            [0.8951, 0.2664, -0.1614],
            [-0.7502, 1.7135, 0.0367],
            [0.0389, -0.0685, 1.0296],
        ];
        const B_INV: [[f64; 3]; 3] = [
            [0.9869929, -0.1470543, 0.1599627],
            [0.4323053, 0.5183603, 0.0492912],
            [-0.0085287, 0.0400428, 0.9684867],
        ];
        let (cf, ct) = (mul(&B, from), mul(&B, to));
        let scaled: [[f64; 3]; 3] = std::array::from_fn(|r| B[r].map(|v| v * ct[r] / cf[r]));
        std::array::from_fn(|r| {
            std::array::from_fn(|c| (0..3).map(|k| B_INV[r][k] * scaled[k][c]).sum())
        })
    }

    /// CIELAB hue angle (degrees) of linear sRGB, white D65.
    fn hue(rgb: [f64; 3]) -> f64 {
        let xyz = mul(&SRGB_TO_XYZ, rgb);
        let white = [0.95047, 1.0, 1.08883];
        let f = |t: f64| {
            if t > 216.0 / 24389.0 {
                t.cbrt()
            } else {
                (24389.0 / 27.0 * t + 16.0) / 116.0
            }
        };
        let [fx, fy, fz] = std::array::from_fn(|c| f(xyz[c] / white[c]));
        (200.0 * (fy - fz)).atan2(500.0 * (fx - fy)).to_degrees()
    }

    /// Scene colours (linear sRGB under D65) lit by `white` (XYZ, Y = 1)
    /// instead, taking the camera's matrix for that light as its true
    /// response, white-balanced on the light and developed by the single
    /// matrix and by the two-illuminant model. Returns the largest hue
    /// error of each against the scene colours, in degrees.
    fn hue_errors(light: &[f32], white: [f64; 3]) -> (f64, f64) {
        let cm: [[f64; 3]; 3] =
            std::array::from_fn(|r| std::array::from_fn(|c| f64::from(light[r * 3 + c])));
        let d65 = [0.95047, 1.0, 1.08883];
        let to_light = bradford(d65, white);
        let neutral = mul(&cm, white);
        let multipliers = neutral.map(|value| (neutral[1] / value) as f32);
        let matrices = x_t3();
        let single = WorkingCalibration::new(
            &matrices[&Illuminant::D65],
            [multipliers[0], multipliers[1], multipliers[2], f32::NAN],
            HighlightMode::Unclipped,
            "test",
        )
        .unwrap()
        .camera_to_working()
        .map(|row| row.map(f64::from));
        let dual = camera_calibrations(&matrices)
            .unwrap()
            .balanced_to_working(multipliers.map(|value| 1.0 / f64::from(value)))
            .unwrap();
        let scene = [
            [0.40, 0.05, 0.04], // red
            [0.04, 0.06, 0.35], // blue
            [0.42, 0.26, 0.18], // skin
            [0.03, 0.30, 0.38], // cyan
            [0.55, 0.45, 0.03], // yellow
            [0.06, 0.28, 0.05], // green
        ];
        let (mut worst_single, mut worst_dual) = (0.0_f64, 0.0_f64);
        for colour in scene {
            let camera = mul(&cm, mul(&to_light, mul(&SRGB_TO_XYZ, colour)));
            let balanced: [f64; 3] = std::array::from_fn(|c| camera[c] * f64::from(multipliers[c]));
            let error = |developed: [f64; 3]| {
                let difference = (hue(developed) - hue(colour) + 540.0).rem_euclid(360.0) - 180.0;
                difference.abs()
            };
            worst_single = worst_single.max(error(mul(&single, balanced)));
            worst_dual = worst_dual.max(error(mul(&dual, balanced)));
        }
        (worst_single, worst_dual)
    }

    /// A DNG whose camera applied an analogue balance and whose body has a
    /// calibration (X-T3 D65 matrix as `ColorMatrix1`): process 19 develops
    /// scene colours to their own values, while the bare colour matrix (as
    /// rawler reads it) is off by the balance and calibration.
    #[test]
    fn a_dng_develops_through_its_balance_and_calibration() {
        let cm: [[f64; 3]; 3] = std::array::from_fn(|r| {
            std::array::from_fn(|c| f64::from(x_t3()[&Illuminant::D65][r * 3 + c]))
        });
        let balance = [1.6, 1.0, 1.3];
        let calibration = [[1.08, 0.0, 0.01], [0.0, 1.0, 0.0], [-0.02, 0.0, 0.93]];
        let response: [[f64; 3]; 3] = std::array::from_fn(|r| {
            std::array::from_fn(|c| {
                balance[r] * (0..3).map(|k| calibration[r][k] * cm[k][c]).sum::<f64>()
            })
        });
        let dng = crate::dng::DngColour {
            calibrations: vec![image_domain::IlluminantCalibration {
                illuminant: 21,
                white: None,
                color_matrix: response.map(|row| row.map(|value| value as f32)),
            }],
            as_shot_white: None,
        };
        let d65 = [0.95047, 1.0, 1.08883];
        let neutral = mul(&response, d65);
        let multipliers = neutral.map(|value| (neutral[1] / value) as f32);
        let wb = [multipliers[0], multipliers[1], multipliers[2], f32::NAN];
        let matrix = &x_t3()[&Illuminant::D65];
        let develop = |dng: Option<&crate::dng::DngColour>| {
            WorkingCalibration::new(matrix, wb, HighlightMode::Unclipped, "test")
                .unwrap()
                .with_model(CameraColour::DualIlluminant, dng, &x_t3())
                .unwrap()
                .camera_to_working()
                .map(|row| row.map(f64::from))
        };
        let (with_dng, bare) = (develop(Some(&dng)), develop(None));
        let (mut worst_dng, mut worst_bare) = (0.0_f64, 0.0_f64);
        for colour in [
            [0.40, 0.05, 0.04],
            [0.04, 0.06, 0.35],
            [0.42, 0.26, 0.18],
            [0.03, 0.30, 0.38],
        ] {
            let camera = mul(&response, mul(&SRGB_TO_XYZ, colour));
            let balanced: [f64; 3] = std::array::from_fn(|c| camera[c] * f64::from(multipliers[c]));
            // The develop puts the white at the neutral's green, not at 1.
            let error = |developed: [f64; 3]| {
                (0..3)
                    .map(|c| (developed[c] / neutral[1] - colour[c]).abs())
                    .fold(0.0, f64::max)
            };
            worst_dng = worst_dng.max(error(mul(&with_dng, balanced)));
            worst_bare = worst_bare.max(error(mul(&bare, balanced)));
        }
        assert!(worst_dng < 2e-3, "with balance and calibration {worst_dng}");
        assert!(worst_bare > 2e-2, "bare matrix {worst_bare}");

        // An as-shot white recorded as AsShotWhiteXY becomes the multipliers
        // of that white through the whole model.
        let from_white = crate::dng::DngColour {
            as_shot_white: Some(image_domain::Chromaticity::new(0.31271, 0.32902)),
            ..dng
        };
        let as_shot = WorkingCalibration::new(
            matrix,
            [1.0, 1.0, 1.0, f32::NAN],
            HighlightMode::Unclipped,
            "test",
        )
        .unwrap()
        .with_model(CameraColour::DualIlluminant, Some(&from_white), &x_t3())
        .unwrap()
        .as_shot_multipliers();
        for c in 0..3 {
            assert!(
                (as_shot[c] - multipliers[c]).abs() < 2e-3,
                "{as_shot:?} vs {multipliers:?}"
            );
        }
    }

    #[test]
    fn two_matrices_keep_hues_under_tungsten() {
        let matrices = x_t3();
        // Illuminant A, 2856 K.
        let a_white = [1.09850, 1.0, 0.35585];
        let (single, dual) = hue_errors(&matrices[&Illuminant::A], a_white);
        assert!(single > 5.0, "single matrix {single:.2}°");
        assert!(dual < 0.5, "two matrices {dual:.2}°");
    }

    #[test]
    fn two_matrices_change_little_in_daylight() {
        let matrices = x_t3();
        let d65_white = [0.95047, 1.0, 1.08883];
        let (single, dual) = hue_errors(&matrices[&Illuminant::D65], d65_white);
        assert!(single < 0.5 && dual < 0.5, "{single:.2}° and {dual:.2}°");
    }

    #[test]
    fn the_single_matrix_process_keeps_its_matrix() {
        let camera_free = WorkingCalibration::new(
            &x_t3()[&Illuminant::D65],
            [2.0, 1.0, 1.5, f32::NAN],
            HighlightMode::Unclipped,
            "test",
        )
        .unwrap();
        let before = camera_free.camera_to_working();
        let after = camera_free
            .with_multipliers(Some([1.2, 1.0, 2.4]))
            .camera_to_working();
        assert_eq!(before, after);
    }
}
