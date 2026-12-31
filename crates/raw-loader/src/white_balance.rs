//! Custom white balance on the camera's own colour model (#59).
//!
//! Development multiplies scaled camera RGB by per-channel white balance
//! multipliers before highlight handling and the camera-to-working matrix
//! (see [`crate::RawDeveloper`]). The camera's as-shot multipliers come from
//! the raw file; a custom white balance replaces them.
//!
//! [`CameraWhiteBalance`] maps between multipliers and the user-facing
//! [`TemperatureTint`] through the camera's XYZ-to-camera colour matrices:
//!
//! - The camera response to an illuminant with chromaticity `xy` (luminance
//!   `Y = 1`) is `n = CM · XYZ(xy)`; multipliers `1 / n` make that illuminant
//!   neutral, because the working matrix maps balanced camera `(1, 1, 1)` to
//!   working white. This is the "camera neutral" model of the Adobe DNG
//!   Specification 1.6, chapter 6 ("Mapping Camera Color Space to CIE XYZ
//!   Space").
//! - Up to process 18 only the D65 matrix is used, and the camera-to-working
//!   matrix stays fixed: a von Kries scaling in camera space.
//! - From process 19 ([`image_domain::CameraCalibrations`]), when the camera
//!   has two calibrated illuminants (usually Standard A and D65), `CM` is
//!   interpolated between them by inverse temperature, as the DNG
//!   specification describes, and the camera-to-working matrix is rebuilt for
//!   each white balance with a Bradford adaptation to D50. Hues then stay
//!   right under warm light instead of drifting by up to about 13 degrees.
//!   A DNG's matrices are its own, with its `AnalogBalance` and
//!   `CameraCalibration` folded in per calibration (`CM' = AB * CC * CM`),
//!   so the camera neutral is the stored (unbalanced) camera response. A
//!   DNG 1.6 file with a third calibration has all three weighted by how
//!   close the white is to each illuminant, as the DNG SDK does.
//! - Multipliers are normalised so green equals the as-shot green
//!   multiplier, which keeps overall brightness close to the as-shot render.
//! - The inverse reads the neutral `n = 1 / multipliers`, maps it back to XYZ
//!   with the inverse matrix and finds its temperature and tint with
//!   [`TemperatureTint::from_chromaticity`].
//!
//! The eyedropper and Auto both estimate the camera response of the
//! illuminant and neutralise it: the eyedropper from the mean of a developed
//! patch mapped back to camera RGB, Auto with the shades-of-grey estimate (Finlayson and Trezzi, "Shades of
//! Gray and Colour Constancy", Color and Imaging Conference 2004) with
//! Minkowski norm `p = 6` over unclipped CFA periods. A grey-world family
//! estimate fails on scenes dominated by one colour (foliage reads as a green
//! illuminant), so Auto is then constrained to plausible illuminants:
//! [`AUTO_TEMPERATURE_K`] and a tint within [`AUTO_TINT_LIMIT`] of the
//! Planckian locus, about the ±0.006 Duv ANSI C78.377 allows white lamps.

use image_domain::{CameraCalibrations, Chromaticity, TemperatureTint, WhiteBalance};

use crate::developer::{DevelopError, WorkingCalibration};
use crate::highlights::HIGHLIGHT_ROLLOFF_START;
use crate::region::{MosaicSource, PixelRect};

/// The smallest channel response, relative to the largest, that
/// [`CameraWhiteBalance::multipliers_for`] neutralises.
pub const MIN_RELATIVE_RESPONSE: f64 = 0.02;

/// Minkowski norm of the Auto (shades-of-grey) estimate.
pub const AUTO_WHITE_BALANCE_NORM: f64 = 6.0;

/// The temperatures Auto may choose: from tungsten to deep shade.
pub const AUTO_TEMPERATURE_K: std::ops::RangeInclusive<f32> = 2500.0..=10000.0;

/// The largest tint Auto may choose (±0.0067 Duv).
pub const AUTO_TINT_LIMIT: f32 = 20.0;

/// A camera's white balance model: its as-shot multipliers and the matrices
/// that relate multipliers to illuminant chromaticity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraWhiteBalance {
    as_shot: [f32; 3],
    xyz_to_camera: [[f64; 3]; 3],
    camera_to_xyz: Option<[[f64; 3]; 3]>,
    camera_to_working: [[f64; 3]; 3],
    working_to_camera: Option<[[f64; 3]; 3]>,
    auto: Option<[f32; 3]>,
    /// The two-illuminant model (process 19): neutrals and whites relate
    /// through the colour matrix blended for the white's temperature, and
    /// the camera-to-working matrix follows the multipliers.
    calibrations: Option<CameraCalibrations>,
}

impl CameraWhiteBalance {
    pub(crate) fn new(calibration: &WorkingCalibration, auto: Option<[f32; 3]>) -> Self {
        let widen = |matrix: [[f32; 3]; 3]| matrix.map(|row| row.map(f64::from));
        let xyz_to_camera = widen(calibration.xyz_to_camera());
        let camera_to_working = widen(calibration.camera_to_working());
        Self {
            as_shot: calibration.as_shot_multipliers(),
            xyz_to_camera,
            camera_to_xyz: invert(xyz_to_camera),
            camera_to_working,
            working_to_camera: invert(camera_to_working),
            auto,
            calibrations: calibration.calibrations(),
        }
    }

    /// The camera's as-shot multipliers (red, green, blue) as development
    /// applies them.
    pub fn as_shot_multipliers(&self) -> [f32; 3] {
        self.as_shot
    }

    /// The matrix development takes camera RGB white-balanced with the
    /// as-shot multipliers to working RGB with.
    pub fn camera_to_working(&self) -> [[f64; 3]; 3] {
        self.camera_to_working
    }

    /// The matrix development takes camera RGB white-balanced with
    /// `multipliers` to working RGB with; a camera profile (#254) is bound
    /// to it. Under the two-illuminant model it follows the multipliers;
    /// otherwise it is [`Self::camera_to_working`].
    pub fn camera_to_working_for(&self, multipliers: [f32; 3]) -> [[f64; 3]; 3] {
        self.calibrations
            .filter(|_| multipliers != self.as_shot)
            .and_then(|calibrations| {
                calibrations.balanced_to_working(multipliers.map(|value| 1.0 / f64::from(value)))
            })
            // The develop holds the matrix in single precision.
            .map(|matrix| matrix.map(|row| row.map(|value| f64::from(value as f32))))
            .unwrap_or(self.camera_to_working)
    }

    /// The multipliers that develop `white_balance`: [`Self::multipliers`],
    /// or the as-shot ones where those develop.
    pub fn developed_multipliers(&self, white_balance: WhiteBalance) -> [f32; 3] {
        self.multipliers(white_balance).unwrap_or(self.as_shot)
    }

    /// The multipliers that develop `white_balance`, or `None` for
    /// [`WhiteBalance::AsShot`], which develops with the as-shot multipliers
    /// unchanged (as does Auto when the photo gave no estimate).
    pub fn multipliers(&self, white_balance: WhiteBalance) -> Option<[f32; 3]> {
        match white_balance {
            WhiteBalance::AsShot => None,
            WhiteBalance::Auto => self.auto,
            WhiteBalance::Custom(setting) => Some(self.multipliers_for(setting.chromaticity())),
        }
    }

    /// The multipliers that make an illuminant of `chromaticity` neutral.
    ///
    /// Extreme settings (very warm and strongly tinted, for example) can
    /// name a chromaticity outside the spectral locus, for which the camera
    /// response of a channel is not positive; each channel response is then
    /// floored at [`MIN_RELATIVE_RESPONSE`] of the largest, so the
    /// multipliers stay finite and keep moving the same way.
    pub fn multipliers_for(&self, chromaticity: Chromaticity) -> [f32; 3] {
        let response = match &self.calibrations {
            Some(calibrations) => calibrations.neutral_for_white(chromaticity),
            None => multiply(&self.xyz_to_camera, chromaticity.xyz()),
        };
        let largest = response.iter().copied().fold(f64::MIN, f64::max);
        if largest.is_nan() || largest <= 0.0 {
            return self.as_shot;
        }
        let floored = response.map(|value| value.max(largest * MIN_RELATIVE_RESPONSE));
        self.neutralising_f64(floored).unwrap_or(self.as_shot)
    }

    /// The Auto multipliers for an estimated camera response of the
    /// illuminant: the neutralising multipliers, moved to the nearest
    /// plausible illuminant ([`AUTO_TEMPERATURE_K`], [`AUTO_TINT_LIMIT`])
    /// when the estimate lies outside it.
    pub fn auto_for(&self, illuminant_rgb: [f32; 3]) -> Option<[f32; 3]> {
        let multipliers = self.neutralising(illuminant_rgb)?;
        let estimate = self.temperature_tint(multipliers)?;
        let constrained = TemperatureTint::new(
            estimate
                .temperature_k
                .clamp(*AUTO_TEMPERATURE_K.start(), *AUTO_TEMPERATURE_K.end()),
            estimate.tint.clamp(-AUTO_TINT_LIMIT, AUTO_TINT_LIMIT),
        );
        Some(if constrained == estimate {
            multipliers
        } else {
            self.multipliers_for(constrained.chromaticity())
        })
    }

    /// The multipliers that make camera RGB `camera_rgb` (scaled, before
    /// white balance) neutral, or `None` when a channel is not positive.
    pub fn neutralising(&self, camera_rgb: [f32; 3]) -> Option<[f32; 3]> {
        self.neutralising_f64(camera_rgb.map(f64::from))
    }

    fn neutralising_f64(&self, response: [f64; 3]) -> Option<[f32; 3]> {
        if response
            .iter()
            .any(|&value| !value.is_finite() || value <= 0.0)
        {
            return None;
        }
        let green = f64::from(self.as_shot[1]) * response[1];
        let multipliers = response.map(|value| (green / value) as f32);
        multipliers
            .iter()
            .all(|value| value.is_finite() && *value > 0.0)
            .then_some(multipliers)
    }

    /// The temperature and tint whose illuminant `multipliers` neutralise,
    /// or `None` when the matrix is singular or the neutral falls outside
    /// the visible gamut.
    pub fn temperature_tint(&self, multipliers: [f32; 3]) -> Option<TemperatureTint> {
        if multipliers
            .iter()
            .any(|&value| value.is_nan() || value <= 0.0)
        {
            return None;
        }
        let neutral = multipliers.map(|value| 1.0 / f64::from(value));
        let white = match &self.calibrations {
            Some(calibrations) => calibrations.white_for_neutral(neutral)?,
            None => Chromaticity::from_xyz(multiply(self.camera_to_xyz.as_ref()?, neutral))?,
        };
        Some(TemperatureTint::from_chromaticity(white))
    }

    /// The temperature and tint of the as-shot multipliers.
    pub fn as_shot(&self) -> Option<TemperatureTint> {
        self.temperature_tint(self.as_shot)
    }

    /// The multipliers that develop `white_balance`, with the as-shot ones
    /// for `None`.
    pub fn resolved(&self, white_balance: WhiteBalance) -> [f32; 3] {
        self.multipliers(white_balance).unwrap_or(self.as_shot)
    }

    /// The temperature and tint `white_balance` develops with on this
    /// photo: the as-shot or Auto estimate's values, or the custom ones.
    pub fn temperature_tint_of(&self, white_balance: WhiteBalance) -> Option<TemperatureTint> {
        match white_balance {
            WhiteBalance::Custom(setting) => Some(setting),
            WhiteBalance::AsShot | WhiteBalance::Auto => {
                self.temperature_tint(self.resolved(white_balance))
            }
        }
    }

    /// Scaled camera RGB (as [`CameraPatch::mean`]) developed with
    /// `multipliers`, in the working space: `M · (multipliers ⊙ camera)`,
    /// with `M` the camera-to-working matrix for `multipliers`.
    pub fn working(&self, camera: [f32; 3], multipliers: [f32; 3]) -> [f32; 3] {
        let matrix = self.camera_to_working_for(multipliers);
        let scaled: [f64; 3] =
            std::array::from_fn(|c| f64::from(camera[c]) * f64::from(multipliers[c]));
        std::array::from_fn(|row| (0..3).map(|k| matrix[row][k] * scaled[k]).sum::<f64>() as f32)
    }

    /// The working-RGB matrix (row-major 3×3) that turns pixels developed
    /// with multipliers `from` into pixels developed with `to`:
    /// `M_to · diag(to / from) · M_from⁻¹` for the camera-to-working
    /// matrices of each (one matrix `M` but for the two-illuminant model).
    /// It is exact wherever highlight reconstruction left the pixel alone
    /// (every channel below [`HIGHLIGHT_ROLLOFF_START`]); the preview uses it
    /// to show a white balance change on tiles developed under an earlier
    /// one until they are redeveloped. `None` when `M` is singular.
    pub fn correction(&self, from: [f32; 3], to: [f32; 3]) -> Option<[f32; 9]> {
        let (forward, inverse) = match self.calibrations {
            Some(_) => (
                self.camera_to_working_for(to),
                invert(self.camera_to_working_for(from))?,
            ),
            None => (self.camera_to_working, self.working_to_camera?),
        };
        let ratio: [f64; 3] = std::array::from_fn(|c| f64::from(to[c]) / f64::from(from[c]));
        let mut out = [0.0_f32; 9];
        for row in 0..3 {
            for column in 0..3 {
                let value: f64 = (0..3)
                    .map(|k| forward[row][k] * ratio[k] * inverse[k][column])
                    .sum();
                out[row * 3 + column] = value as f32;
            }
        }
        Some(out)
    }
}

/// The developed pixels under an eyedropper patch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraPatch {
    /// Mean scaled camera RGB of the unclipped pixels.
    pub mean: [f32; 3],
    /// Pixels under the patch.
    pub samples: u32,
    /// Pixels skipped at or above the highlight roll-off.
    pub clipped: u32,
}

impl MosaicSource {
    /// The white balance model of this photo: the camera's colour model
    /// and as-shot multipliers, and the Auto estimate (computed once, on
    /// first use).
    pub fn camera_white_balance(&self) -> CameraWhiteBalance {
        let calibration = self.calibration();
        let auto = *self.auto_white_balance_cell().get_or_init(|| {
            let model = CameraWhiteBalance::new(calibration, None);
            self.auto_white_balance_rgb()
                .ok()
                .flatten()
                .and_then(|rgb| model.auto_for(rgb))
        });
        CameraWhiteBalance::new(calibration, auto)
    }

    /// The multipliers that develop `white_balance` on this photo, or
    /// `None` to develop as shot (see [`CameraWhiteBalance::multipliers`]).
    pub fn white_balance_multipliers(&self, white_balance: WhiteBalance) -> Option<[f32; 3]> {
        match white_balance {
            WhiteBalance::AsShot => None,
            WhiteBalance::Auto | WhiteBalance::Custom(_) => {
                self.camera_white_balance().multipliers(white_balance)
            }
        }
    }

    /// The mean scaled camera RGB (before white balance) of the developed
    /// pixels under `region`, in developed-frame coordinates; the
    /// eyedropper neutralises it with [`CameraWhiteBalance::neutralising`].
    ///
    /// The patch is developed as shot and each pixel is mapped back through
    /// the camera-to-working matrix and the as-shot multipliers, which is
    /// exact where highlight reconstruction left the pixel alone. Pixels with
    /// a channel at or above the highlight roll-off are skipped (and
    /// counted), so a patch with a specular still reads its measured colour,
    /// and developing with the neutralising multipliers makes the mean of
    /// the remaining pixels neutral. `None` when no pixel qualifies.
    pub fn sample_patch(&self, region: PixelRect) -> Result<Option<CameraPatch>, DevelopError> {
        // The recorded levels: the highlight test below is against the
        // sensor's clip, which a baseline exposure (#174) would move.
        let developed = self.develop_region_without_baseline(region)?;
        let model = CameraWhiteBalance::new(self.calibration(), None);
        let Some(inverse) = model.working_to_camera else {
            return Ok(None);
        };
        let as_shot = model.as_shot.map(f64::from);
        let mut sums = [0.0_f64; 3];
        let mut used = 0_u32;
        for pixel in developed.pixels() {
            let working = pixel.map(f64::from);
            let scaled: [f64; 3] =
                std::array::from_fn(|c| multiply(&inverse, working)[c] / as_shot[c]);
            if scaled
                .iter()
                .any(|&value| value >= f64::from(HIGHLIGHT_ROLLOFF_START))
            {
                continue;
            }
            for c in 0..3 {
                sums[c] += scaled[c];
            }
            used += 1;
        }
        let samples = region.width * region.height;
        if used == 0 {
            return Ok(None);
        }
        Ok(Some(CameraPatch {
            mean: sums.map(|sum| (sum / f64::from(used)) as f32),
            samples,
            clipped: samples - used,
        }))
    }

    /// The Auto white balance estimate: the shades-of-grey camera response
    /// of the illuminant (Minkowski norm [`AUTO_WHITE_BALANCE_NORM`]) over
    /// whole CFA periods of the developed frame, skipping periods with any
    /// sample at or above the highlight roll-off and near-black periods.
    /// Neutralise it with [`CameraWhiteBalance::neutralising`]; `None` when
    /// no period qualifies.
    ///
    /// A LinearRaw frame (#279) has every colour at every pixel, so its
    /// "periods" are single pixels.
    pub fn auto_white_balance_rgb(&self) -> Result<Option<[f32; 3]>, DevelopError> {
        const MAX_PERIODS_PER_AXIS: usize = 256;
        const DARK: f32 = 0.002;
        if self.layout() == crate::CfaLayout::Linear {
            return self.linear_auto_white_balance_rgb(MAX_PERIODS_PER_AXIS, DARK);
        }
        let mosaic = self.mosaic()?;
        let developed = self.developed_sensor_rect();
        let (pattern_width, pattern_height) = mosaic.pattern_size();
        let columns = developed.width / pattern_width;
        let rows = developed.height / pattern_height;
        let step_x = columns.div_ceil(MAX_PERIODS_PER_AXIS).max(1);
        let step_y = rows.div_ceil(MAX_PERIODS_PER_AXIS).max(1);
        let mut sums = [0.0_f64; 3];
        let mut periods = 0_u64;
        for row in (0..rows).step_by(step_y) {
            'period: for column in (0..columns).step_by(step_x) {
                let mut period = [0.0_f64; 3];
                let mut counts = [0_u32; 3];
                for dy in 0..pattern_height {
                    for dx in 0..pattern_width {
                        let x = developed.x + column * pattern_width + dx;
                        let y = developed.y + row * pattern_height + dy;
                        let value = mosaic.scaled(x, y);
                        if value >= HIGHLIGHT_ROLLOFF_START {
                            continue 'period;
                        }
                        let color = mosaic.color_at(x, y).min(2);
                        period[color] += f64::from(value);
                        counts[color] += 1;
                    }
                }
                if counts.contains(&0) {
                    continue;
                }
                let mean: [f64; 3] = std::array::from_fn(|c| period[c] / f64::from(counts[c]));
                if mean.iter().all(|&value| value < f64::from(DARK)) {
                    continue;
                }
                for c in 0..3 {
                    sums[c] += mean[c].powf(AUTO_WHITE_BALANCE_NORM);
                }
                periods += 1;
            }
        }
        if periods == 0 {
            return Ok(None);
        }
        Ok(Some(std::array::from_fn(|c| {
            (sums[c] / periods as f64).powf(1.0 / AUTO_WHITE_BALANCE_NORM) as f32
        })))
    }

    /// [`Self::auto_white_balance_rgb`] for a LinearRaw frame.
    fn linear_auto_white_balance_rgb(
        &self,
        max_per_axis: usize,
        dark: f32,
    ) -> Result<Option<[f32; 3]>, DevelopError> {
        let image = self.camera().linear_image()?;
        let developed = self.developed_sensor_rect();
        let step_x = developed.width.div_ceil(max_per_axis).max(1);
        let step_y = developed.height.div_ceil(max_per_axis).max(1);
        let mut sums = [0.0_f64; 3];
        let mut pixels = 0_u64;
        for y in (developed.y..developed.y + developed.height).step_by(step_y) {
            for x in (developed.x..developed.x + developed.width).step_by(step_x) {
                let value = image.scaled(x, y);
                if value.iter().any(|&v| v >= HIGHLIGHT_ROLLOFF_START)
                    || value.iter().all(|&v| v < dark)
                {
                    continue;
                }
                for c in 0..3 {
                    sums[c] += f64::from(value[c]).powf(AUTO_WHITE_BALANCE_NORM);
                }
                pixels += 1;
            }
        }
        if pixels == 0 {
            return Ok(None);
        }
        Ok(Some(std::array::from_fn(|c| {
            (sums[c] / pixels as f64).powf(1.0 / AUTO_WHITE_BALANCE_NORM) as f32
        })))
    }
}

fn multiply(matrix: &[[f64; 3]; 3], vector: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|row| (0..3).map(|k| matrix[row][k] * vector[k]).sum())
}

fn invert(m: [[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let cofactor =
        |r0: usize, r1: usize, c0: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    let adjugate = [
        [
            cofactor(1, 2, 1, 2),
            -cofactor(0, 2, 1, 2),
            cofactor(0, 1, 1, 2),
        ],
        [
            -cofactor(1, 2, 0, 2),
            cofactor(0, 2, 0, 2),
            -cofactor(0, 1, 0, 2),
        ],
        [
            cofactor(1, 2, 0, 1),
            -cofactor(0, 2, 0, 1),
            cofactor(0, 1, 0, 1),
        ],
    ];
    let determinant: f64 = (0..3).map(|k| m[0][k] * adjugate[k][0]).sum();
    if !determinant.is_finite() || determinant.abs() < 1e-12 {
        return None;
    }
    Some(adjugate.map(|row| row.map(|value| value / determinant)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> CameraWhiteBalance {
        // An arbitrary well-conditioned camera.
        let xyz_to_camera = [[0.6, 0.35, 0.05], [0.25, 0.8, -0.02], [0.02, 0.1, 0.9]];
        let camera_to_working = [[1.6, -0.5, -0.1], [-0.2, 1.4, -0.2], [0.0, -0.4, 1.4]];
        CameraWhiteBalance {
            as_shot: [2.0, 1.0, 1.5],
            xyz_to_camera,
            camera_to_xyz: invert(xyz_to_camera),
            camera_to_working,
            working_to_camera: invert(camera_to_working),
            auto: None,
            calibrations: None,
        }
    }

    /// The Fujifilm X-T3's tungsten (A) and daylight (D65) colour matrices
    /// (Adobe's, from rawler's camera data) in the two-illuminant model.
    fn dual_model() -> CameraWhiteBalance {
        let a = [
            [1.6064, -0.9942, 0.112],
            [-0.376, 1.2096, 0.1853],
            [-0.0007, 0.0545, 0.6654],
        ];
        let d65 = [
            [1.3426, -0.6334, -0.1177],
            [-0.4244, 1.2136, 0.2371],
            [-0.058, 0.1303, 0.598],
        ];
        let calibrations = CameraCalibrations::new(&[(17, a), (21, d65)]).unwrap();
        let as_shot = [1.9_f32, 1.0, 1.6];
        let xyz_to_camera = d65.map(|row| row.map(f64::from));
        let camera_to_working = calibrations
            .balanced_to_working(as_shot.map(|value| 1.0 / f64::from(value)))
            .unwrap()
            .map(|row| row.map(|value| f64::from(value as f32)));
        CameraWhiteBalance {
            as_shot,
            xyz_to_camera,
            camera_to_xyz: invert(xyz_to_camera),
            camera_to_working,
            working_to_camera: invert(camera_to_working),
            auto: None,
            calibrations: Some(calibrations),
        }
    }

    #[test]
    fn the_two_illuminant_model_round_trips_temperature_and_tint() {
        let m = dual_model();
        for temperature_k in [2500.0, 2856.0, 3200.0, 4500.0, 5500.0, 6504.0, 8000.0] {
            for tint in [-30.0, 0.0, 25.0] {
                let setting = TemperatureTint::new(temperature_k, tint);
                let multipliers = m.multipliers_for(setting.chromaticity());
                assert_eq!(multipliers[1], m.as_shot[1]);
                let back = m.temperature_tint(multipliers).unwrap();
                assert!(
                    (back.temperature_k - temperature_k).abs() < temperature_k * 1e-3,
                    "{setting:?} -> {back:?}"
                );
                assert!((back.tint - tint).abs() < 0.5, "{setting:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn the_two_illuminant_correction_reproduces_development() {
        let m = dual_model();
        let from = m.as_shot;
        let to = m.multipliers_for(TemperatureTint::new(3000.0, 5.0).chromaticity());
        let correction = m.correction(from, to).unwrap();
        let scaled = [0.3_f64, 0.5, 0.2];
        let develop = |wb: [f32; 3]| -> [f64; 3] {
            multiply(
                &m.camera_to_working_for(wb),
                std::array::from_fn(|c| scaled[c] * f64::from(wb[c])),
            )
        };
        let (before, after) = (develop(from), develop(to));
        for row in 0..3 {
            let corrected: f64 = (0..3)
                .map(|k| f64::from(correction[row * 3 + k]) * before[k])
                .sum();
            assert!((corrected - after[row]).abs() < 1e-5);
        }
        let worked = m.working(scaled.map(|value| value as f32), to);
        for row in 0..3 {
            assert!((f64::from(worked[row]) - after[row]).abs() < 1e-5);
        }
        // The matrix follows the white balance: the light's own colour
        // (balanced to 1, 1, 1) develops grey.
        let grey = multiply(&m.camera_to_working_for(to), [1.0; 3]);
        assert!((grey[0] - grey[1]).abs() < 1e-5 && (grey[2] - grey[1]).abs() < 1e-5);
    }

    #[test]
    fn inversion_round_trips() {
        let m = model();
        let product: Vec<f64> = (0..3)
            .flat_map(|r| {
                (0..3).map(move |c| {
                    (0..3)
                        .map(|k| m.xyz_to_camera[r][k] * m.camera_to_xyz.unwrap()[k][c])
                        .sum()
                })
            })
            .collect();
        for (index, value) in product.into_iter().enumerate() {
            let expected = if index % 4 == 0 { 1.0 } else { 0.0 };
            assert!((value - expected).abs() < 1e-12);
        }
    }

    #[test]
    fn temperature_tint_round_trips_through_multipliers() {
        let m = model();
        for temperature_k in [2500.0, 3200.0, 4500.0, 5500.0, 6500.0, 8000.0, 12000.0] {
            for tint in [-60.0, 0.0, 25.0, 100.0] {
                let setting = TemperatureTint::new(temperature_k, tint);
                if setting
                    .chromaticity()
                    .xyz()
                    .iter()
                    .any(|&value| value <= 0.0)
                {
                    // Outside the spectral locus; the response is floored.
                    continue;
                }
                let multipliers = m.multipliers_for(setting.chromaticity());
                assert_eq!(multipliers[1], m.as_shot[1]);
                let back = m.temperature_tint(multipliers).unwrap();
                assert!(
                    (back.temperature_k - temperature_k).abs() < temperature_k * 1e-3,
                    "{setting:?} -> {back:?}"
                );
                assert!((back.tint - tint).abs() < 0.5, "{setting:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn as_shot_maps_to_no_override_and_its_own_temperature() {
        let m = model();
        assert_eq!(m.multipliers(WhiteBalance::AsShot), None);
        let as_shot = m.as_shot().unwrap();
        let multipliers = m.multipliers(WhiteBalance::Custom(as_shot)).unwrap();
        for (custom, shot) in multipliers.iter().zip(m.as_shot) {
            assert!((custom - shot).abs() < shot * 2e-3);
        }
    }

    #[test]
    fn neutralising_makes_the_response_grey() {
        let m = model();
        let patch = [0.21, 0.4, 0.17];
        let multipliers = m.neutralising(patch).unwrap();
        let balanced: [f32; 3] = std::array::from_fn(|c| patch[c] * multipliers[c]);
        assert!((balanced[0] - balanced[1]).abs() < 1e-6);
        assert!((balanced[2] - balanced[1]).abs() < 1e-6);
        assert_eq!(m.neutralising([0.0, 0.3, 0.2]), None);
    }

    #[test]
    fn correction_reproduces_development_with_new_multipliers() {
        let m = model();
        let from = [2.0_f32, 1.0, 1.5];
        let to = [1.4_f32, 1.0, 2.1];
        let correction = m.correction(from, to).unwrap();
        let scaled = [0.3_f64, 0.5, 0.2];
        let develop = |wb: [f32; 3]| -> [f64; 3] {
            multiply(
                &m.camera_to_working,
                std::array::from_fn(|c| scaled[c] * f64::from(wb[c])),
            )
        };
        let before = develop(from);
        let after = develop(to);
        for row in 0..3 {
            let corrected: f64 = (0..3)
                .map(|k| f64::from(correction[row * 3 + k]) * before[k])
                .sum();
            assert!((corrected - after[row]).abs() < 1e-5);
        }
        // `working` develops a scaled camera colour the same way.
        let worked = m.working(scaled.map(|value| value as f32), to);
        for row in 0..3 {
            assert!((f64::from(worked[row]) - after[row]).abs() < 1e-5);
        }
        let identity = m.correction(from, from).unwrap();
        for (index, value) in identity.iter().enumerate() {
            let expected = if index % 4 == 0 { 1.0 } else { 0.0 };
            assert!((value - expected).abs() < 1e-5);
        }
    }
}
