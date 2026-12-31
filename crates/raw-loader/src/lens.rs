//! Lens corrections from profiles embedded in the RAW file (#78).
//!
//! Fujifilm RAF files record radial lens profiles in their FujiIFD (read by
//! the bounded parser in `raf.rs`). Each is a [`RadialProfile`]: values at
//! normalised radii, where radius 1 is [`RadialProfile::reference_radius`]
//! pixels from the frame centre. On every reviewed file that reference
//! radius is the half-diagonal of the recorded frame (GFX 50R
//! `645 × 8 = 5160` for 8256x6192, X-Pro2 and XF10 `327.73 × 11 = 3605` for
//! 6000x4000), so radius 1 is the corner.
//!
//! **Vignetting.** `VignettingParams` values are the relative illumination
//! in percent of the centre's (100 means no falloff), so the correcting gain
//! is `100 / v(r)`. [`VignettingCorrection::Embedded`] applies that gain to
//! developed scene-linear RGB as a function of the pixel's position in the
//! developed frame only. It reads no neighbours, so a region gets exactly
//! the gains of the same pixels in the whole frame, and a binned block gets
//! the gain at its centre. Between samples `v` is interpolated linearly in
//! `r²` (vignetting is close to polynomial in `r²`, and the GFX samples are
//! spaced evenly in `r²`); the centre is `100` and beyond the last sample
//! the last value holds. This interpolation is our own choice: nothing
//! about the camera's own interpolation is known.
//!
//! **Distortion** (`GeometricDistortionParams`, #92). The values are the
//! radial displacement in percent: the corrected point at radius `r` was
//! recorded at `r · (1 + v(r) / 100)`, so positive values correct
//! pincushion and negative ones barrel. That reading, its sign and the
//! radius unit were derived clean-room by aligning our uncorrected render
//! with the camera's own corrected JPEG on the X-Pro2 (XF50, +0.98 % at the
//! corner) and GFX 50R (GF45, −3.3 %) fixtures: the displacement field
//! between them is `α · v(r)` with `α` 0.96–0.97 plus a uniform scale, the
//! camera's fill scale (see `docs/technical-direction.md`).
//! [`DistortionCorrection::Embedded`] turns the profile into an
//! [`image_domain::LensDistortion`] for the developed frame: `v` is
//! interpolated linearly in `r²` from `0` at the centre (like vignetting;
//! held beyond the last sample), the radius rescaled from the profile's
//! reference to the frame's half-diagonal, and a three-term polynomial in
//! `r²` fitted to it (within 0.2 px of the table on the X-Pro2 fixture and
//! 0.6 px on the GFX one, at full resolution), which framing applies as a
//! warp. It never touches developed pixels, so the develop, regions and
//! binned levels are unchanged; only where a pixel is sampled from moves.
//!
//! **Recorded polynomial distortion** (Nikon NEF, #274). Nikon's
//! mirrorless bodies record the correction as a polynomial rather than a
//! table (read by `nef.rs`): the corrected point at radius `r` was recorded
//! at `σ · r · (1 + t₁ρ² + t₂ρ⁴ + t₃ρ⁶)`, `ρ = r / reference`, where `σ` is
//! the camera's own framing scale. [`DistortionPolynomial`] holds it;
//! [`DistortionCorrection::Embedded`] rescales the terms from the reference
//! radius to the frame's half-diagonal and frames at `σ` (see
//! [`image_domain::LensDistortion::with_scale`]), as the camera's JPEG
//! does. Its validation is in `nef.rs` and `docs/technical-direction.md`.
//!
//! **Lateral chromatic aberration** (`ChromaticAberrationParams`, #167) is
//! corrected on the CFA mosaic before demosaic; see the `chromatic` module.

use image_domain::{Dimensions, LensDistortion, ProcessVersion};

use crate::chromatic::ChromaticProfile;
use crate::region::PixelRect;

/// Illumination below this percentage (a gain above 5) is treated as
/// malformed data, not corrected.
const MIN_ILLUMINATION: f64 = 20.0;
/// Illumination above this percentage is treated as malformed data.
const MAX_ILLUMINATION: f64 = 200.0;
/// The reference radius must be within this factor of the developed frame's
/// half-diagonal, or the profile is not applied.
const MAX_REFERENCE_MISMATCH: f64 = 1.25;
/// Distortion beyond this many percent either way is treated as malformed
/// data (the widest reviewed lens, the XF18, records about −8 %).
const MAX_DISTORTION: f64 = 15.0;
/// A recorded polynomial term beyond this is treated as malformed data (the
/// reviewed Nikon files record at most 0.07).
const MAX_POLYNOMIAL_TERM: f64 = 1.0;
/// The camera framing scales a recorded polynomial may carry; others are
/// treated as malformed data (the reviewed Nikon files record 0.94 to 1.01).
const POLYNOMIAL_SCALES: std::ops::RangeInclusive<f64> = 0.75..=1.25;

/// A radial lens profile: values at normalised radii, where radius 1 is
/// [`Self::reference_radius`] pixels from the frame centre.
#[derive(Clone, Debug, PartialEq)]
pub struct RadialProfile {
    reference_radius: f64,
    radii: Box<[f64]>,
    values: Box<[f64]>,
}

impl RadialProfile {
    /// A profile from the file's `[scale, r_1..r_n, v_1..v_n]` layout: the
    /// reference radius is `scale × n` pixels. `None` unless the scale is
    /// positive, there are at least two samples, every value is finite and
    /// the radii rise strictly within `0..=1`.
    pub fn new(scale: f64, radii: &[f64], values: &[f64]) -> Option<Self> {
        let valid = scale.is_finite()
            && scale > 0.0
            && radii.len() >= 2
            && radii.len() == values.len()
            && values.iter().all(|value| value.is_finite())
            && radii
                .iter()
                .all(|radius| (0.0..=1.0 + 1e-6).contains(radius))
            && radii.windows(2).all(|pair| pair[0] < pair[1]);
        valid.then(|| Self {
            reference_radius: scale * radii.len() as f64,
            radii: radii.into(),
            values: values.into(),
        })
    }

    /// The pixel distance from the frame centre that radius 1 stands for.
    pub fn reference_radius(&self) -> f64 {
        self.reference_radius
    }

    /// Normalised sample radii, strictly rising.
    pub fn radii(&self) -> &[f64] {
        &self.radii
    }

    /// The value at each of [`Self::radii`].
    pub fn values(&self) -> &[f64] {
        &self.values
    }
}

/// A radial distortion polynomial recorded in the RAW file (Nikon NEF,
/// #274): the corrected point at radius `r` pixels from the frame centre
/// was recorded at `scale · r · (1 + t₁ρ² + t₂ρ⁴ + t₃ρ⁶)`, where
/// `ρ = r / reference_radius`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DistortionPolynomial {
    reference_radius: f64,
    terms: [f64; 3],
    scale: f64,
}

impl DistortionPolynomial {
    /// `None` unless every value is finite, the reference radius is
    /// positive, every term is within ±[`MAX_POLYNOMIAL_TERM`] and the
    /// scale within [`POLYNOMIAL_SCALES`].
    pub fn new(reference_radius: f64, terms: [f64; 3], scale: f64) -> Option<Self> {
        let valid = reference_radius.is_finite()
            && reference_radius > 0.0
            && terms
                .iter()
                .all(|term| term.is_finite() && term.abs() <= MAX_POLYNOMIAL_TERM)
            && POLYNOMIAL_SCALES.contains(&scale);
        valid.then_some(Self {
            reference_radius,
            terms,
            scale,
        })
    }

    /// The pixel distance from the frame centre that `ρ = 1` stands for.
    pub fn reference_radius(&self) -> f64 {
        self.reference_radius
    }

    /// `t₁, t₂, t₃`, the terms of `ρ²`, `ρ⁴` and `ρ⁶`.
    pub fn terms(&self) -> [f64; 3] {
        self.terms
    }

    /// The camera's framing scale `σ`.
    pub fn scale(&self) -> f64 {
        self.scale
    }
}

/// Lens profiles recorded in the RAW file. Empty for PEF files and for RAF
/// and NEF files without (or with malformed or unvalidated) lens data.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmbeddedLensData {
    /// Relative illumination in percent of the centre's.
    pub vignetting: Option<RadialProfile>,
    /// Radial displacement in percent (see the module docs).
    pub distortion: Option<RadialProfile>,
    /// A recorded distortion polynomial (Nikon NEF), used where there is
    /// no [`Self::distortion`] table.
    pub distortion_polynomial: Option<DistortionPolynomial>,
    /// Red's and blue's magnification relative to green (#167; see
    /// [`crate::ChromaticCorrection`]).
    pub chromatic: Option<ChromaticProfile>,
}

/// Whether framing corrects lens distortion (#92).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DistortionCorrection {
    /// No correction: the framing of processes 1 to 6.
    Off,
    /// The file's embedded distortion profile, where it has a usable one;
    /// otherwise none. The framing of [`ProcessVersion::V7`] and later.
    Embedded,
}

impl Default for DistortionCorrection {
    fn default() -> Self {
        Self::LATEST
    }
}

impl DistortionCorrection {
    /// The correction of [`ProcessVersion::LATEST`].
    pub const LATEST: Self = Self::for_process(ProcessVersion::LATEST);

    /// The distortion correction a photo's process version frames with.
    pub const fn for_process(process: ProcessVersion) -> Self {
        if process.corrects_lens_distortion() {
            Self::Embedded
        } else {
            Self::Off
        }
    }

    /// The warp this correction applies to a `frame`-sized developed frame
    /// with `lens` data, or `None` when it applies none.
    pub fn model(self, lens: &EmbeddedLensData, frame: Dimensions) -> Option<LensDistortion> {
        match self {
            Self::Off => None,
            Self::Embedded => match &lens.distortion {
                Some(profile) => embedded_distortion(profile, frame),
                None => polynomial_distortion(lens.distortion_polynomial.as_ref()?, frame),
            },
        }
    }
}

/// The lens distortion a recorded `polynomial` describes for a
/// `frame`-sized developed frame, its terms rescaled from the reference
/// radius to the frame's half-diagonal (`tᵢ · s²ⁱ`, `s` the ratio of the
/// two). `None` when the reference radius does not match the frame's
/// half-diagonal, or the polynomial corrects nothing, moves a point too
/// far or folds (see [`LensDistortion::new`]).
fn polynomial_distortion(
    polynomial: &DistortionPolynomial,
    frame: Dimensions,
) -> Option<LensDistortion> {
    let (width, height) = (f64::from(frame.width()), f64::from(frame.height()));
    let to_reference = 0.5 * width.hypot(height) / polynomial.reference_radius();
    if !(1.0 / MAX_REFERENCE_MISMATCH..=MAX_REFERENCE_MISMATCH).contains(&to_reference) {
        return None;
    }
    let s2 = to_reference * to_reference;
    let [t1, t2, t3] = polynomial.terms();
    LensDistortion::with_scale(
        (frame.width(), frame.height()),
        [t1 * s2, t2 * s2 * s2, t3 * s2 * s2 * s2],
        polynomial.scale(),
    )
}

/// The lens distortion `profile` describes for a `frame`-sized developed
/// frame. `None` for a profile that corrects nothing (all 0, as manual and
/// some fixed lenses record), has values outside ±[`MAX_DISTORTION`]
/// percent, or whose reference radius does not match the frame's
/// half-diagonal.
fn embedded_distortion(profile: &RadialProfile, frame: Dimensions) -> Option<LensDistortion> {
    let values = profile.values();
    if values
        .iter()
        .any(|value| !(-MAX_DISTORTION..=MAX_DISTORTION).contains(value))
        || values.iter().all(|&value| value == 0.0)
    {
        return None;
    }
    let (width, height) = (f64::from(frame.width()), f64::from(frame.height()));
    let half_diagonal = 0.5 * width.hypot(height);
    let mismatch = profile.reference_radius() / half_diagonal;
    if !(1.0 / MAX_REFERENCE_MISMATCH..=MAX_REFERENCE_MISMATCH).contains(&mismatch) {
        return None;
    }
    let mut knots = Vec::with_capacity(values.len() + 1);
    if profile.radii()[0] > 0.0 {
        knots.push((0.0, 0.0));
    }
    knots.extend(
        profile
            .radii()
            .iter()
            .zip(values)
            .map(|(&radius, &value)| (radius * radius, value)),
    );
    let to_reference = half_diagonal / profile.reference_radius();
    LensDistortion::fit((frame.width(), frame.height()), |r| {
        interpolate_r2(&knots, (r * to_reference).powi(2)) / 100.0
    })
}

/// `(r², value)` knots (rising `r²`) interpolated linearly at `r2`; the
/// first value before the first knot and the last beyond the last.
fn interpolate_r2(knots: &[(f64, f64)], r2: f64) -> f64 {
    let first = knots[0];
    if r2 <= first.0 {
        return first.1;
    }
    for pair in knots.windows(2) {
        let ((r0, v0), (r1, v1)) = (pair[0], pair[1]);
        if r2 <= r1 {
            return v0 + (v1 - v0) * ((r2 - r0) / (r1 - r0));
        }
    }
    knots[knots.len() - 1].1
}

/// Whether the as-shot development corrects lens vignetting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VignettingCorrection {
    /// No correction: the development of processes 1 to 4.
    Off,
    /// The file's embedded vignetting profile, where it has a usable one;
    /// otherwise none. The development of [`ProcessVersion::V5`] and later.
    Embedded,
}

impl Default for VignettingCorrection {
    fn default() -> Self {
        Self::LATEST
    }
}

impl VignettingCorrection {
    /// The correction of [`ProcessVersion::LATEST`].
    pub const LATEST: Self = Self::for_process(ProcessVersion::LATEST);

    /// The vignetting correction a photo's process version develops with.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn for_process(process: ProcessVersion) -> Self {
        match process {
            ProcessVersion::V1 | ProcessVersion::V2 | ProcessVersion::V3 | ProcessVersion::V4 => {
                Self::Off
            }
            ProcessVersion::V5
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
            | ProcessVersion::V19 => Self::Embedded,
        }
    }

    /// The gain field this correction applies to a `frame`-sized developed
    /// frame with `lens` data, or `None` when it applies none.
    pub(crate) fn gain(self, lens: &EmbeddedLensData, frame: Dimensions) -> Option<VignettingGain> {
        match self {
            Self::Off => None,
            Self::Embedded => VignettingGain::new(lens.vignetting.as_ref()?, frame),
        }
    }
}

/// A vignetting profile bound to a developed frame: the scene-linear gain at
/// any position. See the module documentation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct VignettingGain {
    centre: (f64, f64),
    inverse_reference_squared: f64,
    /// `(r², illumination percent)`, `r²` strictly rising from 0.
    knots: Vec<(f64, f64)>,
}

impl VignettingGain {
    /// `None` for a profile that corrects nothing (all 100), has values
    /// outside the plausible range, or whose reference radius does not match
    /// `frame`'s half-diagonal.
    pub(crate) fn new(profile: &RadialProfile, frame: Dimensions) -> Option<Self> {
        let values = profile.values();
        if values
            .iter()
            .any(|value| !(MIN_ILLUMINATION..=MAX_ILLUMINATION).contains(value))
            || values.iter().all(|&value| value == 100.0)
        {
            return None;
        }
        let (width, height) = (f64::from(frame.width()), f64::from(frame.height()));
        let half_diagonal = 0.5 * width.hypot(height);
        let mismatch = profile.reference_radius() / half_diagonal;
        if !(1.0 / MAX_REFERENCE_MISMATCH..=MAX_REFERENCE_MISMATCH).contains(&mismatch) {
            return None;
        }
        let mut knots = Vec::with_capacity(values.len() + 1);
        if profile.radii()[0] > 0.0 {
            knots.push((0.0, 100.0));
        }
        knots.extend(
            profile
                .radii()
                .iter()
                .zip(values)
                .map(|(&radius, &value)| (radius * radius, value)),
        );
        Some(Self {
            centre: (0.5 * width, 0.5 * height),
            inverse_reference_squared: profile.reference_radius().powi(-2),
            knots,
        })
    }

    /// The gain at developed-frame position `(x, y)` (pixel `(i, j)` covers
    /// `[i, i + 1) × [j, j + 1)`, so its centre is `(i + 0.5, j + 0.5)`).
    pub(crate) fn at(&self, x: f64, y: f64) -> f32 {
        let (dx, dy) = (x - self.centre.0, y - self.centre.1);
        let r2 = (dx * dx + dy * dy) * self.inverse_reference_squared;
        (100.0 / self.illumination(r2)) as f32
    }

    fn illumination(&self, r2: f64) -> f64 {
        interpolate_r2(&self.knots, r2)
    }

    /// Multiplies `pixels` (row-major, `region` in developed-frame pixels) by
    /// the gain at each pixel's centre.
    pub(crate) fn apply(&self, pixels: &mut [[f32; 3]], region: PixelRect) {
        let width = region.width as usize;
        for (row, line) in pixels.chunks_exact_mut(width).enumerate() {
            let y = f64::from(region.y) + row as f64 + 0.5;
            for (column, pixel) in line.iter_mut().enumerate() {
                let gain = self.at(f64::from(region.x) + column as f64 + 0.5, y);
                *pixel = pixel.map(|channel| channel * gain);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Dimensions {
        Dimensions::new(6000, 4000).expect("frame")
    }

    /// The X-Pro2 layout: 11 radii from 0 to 1, corner at `327.73 × 11`.
    fn profile(values: &[f64]) -> RadialProfile {
        let radii: Vec<f64> = (0..11).map(|step| f64::from(step) / 10.0).collect();
        RadialProfile::new(3605.0 / 11.0, &radii, values).expect("profile")
    }

    const FALLOFF: [f64; 11] = [
        100.0, 97.05, 93.61, 89.2, 83.36, 76.47, 69.51, 62.45, 55.42, 48.08, 40.78,
    ];

    #[test]
    fn the_centre_is_unchanged_and_the_corner_gets_the_last_sample() {
        let gain = VignettingGain::new(&profile(&FALLOFF), frame()).expect("gain");
        assert_eq!(gain.at(3000.0, 2000.0), 1.0);
        let corner = gain.at(0.0, 0.0);
        // The reference radius 3605 is just inside the 3605.55 corner.
        assert!((corner - (100.0 / 40.78) as f32).abs() < 1e-6, "{corner}");
        assert_eq!(gain.at(-100.0, -100.0), corner);
    }

    #[test]
    fn interpolation_is_linear_in_radius_squared_and_monotonic() {
        let gain = VignettingGain::new(&profile(&FALLOFF), frame()).expect("gain");
        // r² halfway between 0.5² and 0.6²: illumination halfway between.
        let radius = (0.5 * (0.25 + 0.36_f64)).sqrt() * 3605.0;
        let expected = 100.0 / (0.5 * (76.47 + 69.51));
        assert!((f64::from(gain.at(3000.0 + radius, 2000.0)) - expected).abs() < 1e-5);
        let mut previous = 0.0;
        for step in 0..=400 {
            let value = gain.at(3000.0 + f64::from(step) * 9.0, 2000.0);
            assert!(value >= previous, "step {step}: {value} < {previous}");
            previous = value;
        }
    }

    #[test]
    fn samples_that_start_off_centre_are_anchored_at_one_hundred() {
        let radii: Vec<f64> = (1..=8).map(|k| (f64::from(k) / 8.0).sqrt()).collect();
        let values = [97.66, 95.34, 93.39, 91.8, 89.86, 88.28, 86.0, 84.0];
        let profile = RadialProfile::new(645.0, &radii, &values).expect("profile");
        let gain =
            VignettingGain::new(&profile, Dimensions::new(8256, 6192).expect("frame")).expect("g");
        assert_eq!(gain.at(4128.0, 3096.0), 1.0);
        // Halfway to the first sample in r²: halfway to its illumination.
        let radius = (0.5_f64 / 8.0).sqrt() * 5160.0;
        let expected = 100.0 / (0.5 * (100.0 + 97.66));
        assert!((f64::from(gain.at(4128.0 + radius, 3096.0)) - expected).abs() < 1e-5);
    }

    #[test]
    fn flat_implausible_and_mismatched_profiles_correct_nothing() {
        assert_eq!(VignettingGain::new(&profile(&[100.0; 11]), frame()), None);
        let mut dark = FALLOFF;
        dark[10] = 15.0;
        assert_eq!(VignettingGain::new(&profile(&dark), frame()), None);
        let mut bright = FALLOFF;
        bright[3] = 250.0;
        assert_eq!(VignettingGain::new(&profile(&bright), frame()), None);
        let small = Dimensions::new(3000, 2000).expect("frame");
        assert_eq!(VignettingGain::new(&profile(&FALLOFF), small), None);
    }

    #[test]
    fn malformed_profiles_are_rejected() {
        assert!(RadialProfile::new(10.0, &[0.0, 1.0], &[100.0, 90.0]).is_some());
        assert!(RadialProfile::new(0.0, &[0.0, 1.0], &[100.0, 90.0]).is_none());
        assert!(RadialProfile::new(10.0, &[0.5], &[90.0]).is_none());
        assert!(RadialProfile::new(10.0, &[0.5, 0.5], &[90.0, 80.0]).is_none());
        assert!(RadialProfile::new(10.0, &[0.5, 1.5], &[90.0, 80.0]).is_none());
        assert!(RadialProfile::new(10.0, &[0.0, 1.0], &[100.0, f64::NAN]).is_none());
        assert!(RadialProfile::new(10.0, &[0.0, 1.0], &[100.0]).is_none());
    }

    #[test]
    fn regions_get_the_whole_frame_gains() {
        let gain = VignettingGain::new(&profile(&FALLOFF), frame()).expect("gain");
        let whole_region = PixelRect::new(0, 0, 60, 40);
        let mut whole = vec![[0.5_f32, 0.25, 0.125]; 60 * 40];
        gain.apply(&mut whole, whole_region);
        let region = PixelRect::new(17, 9, 23, 11);
        let mut part = vec![[0.5_f32, 0.25, 0.125]; 23 * 11];
        gain.apply(&mut part, region);
        for row in 0..11 {
            for column in 0..23 {
                assert_eq!(
                    part[row * 23 + column],
                    whole[(row + 9) * 60 + column + 17],
                    "({column}, {row})"
                );
            }
        }
    }

    /// The X-Pro2 fixture's (XF50) distortion, in percent.
    const PINCUSHION: [f64; 11] = [
        0.0, 0.022, 0.053, 0.101, 0.174, 0.273, 0.393, 0.536, 0.687, 0.845, 0.976,
    ];

    fn distortion(values: &[f64]) -> EmbeddedLensData {
        let radii: Vec<f64> = (0..values.len())
            .map(|step| f64::from(u32::try_from(step).expect("step")) / 10.0)
            .collect();
        EmbeddedLensData {
            vignetting: None,
            distortion: Some(RadialProfile::new(3605.0 / 11.0, &radii, values).expect("profile")),
            distortion_polynomial: None,
            chromatic: None,
        }
    }

    #[test]
    fn distortion_follows_the_table_in_radius_squared() {
        let lens = DistortionCorrection::Embedded
            .model(&distortion(&PINCUSHION), frame())
            .expect("a distortion");
        let to_reference = 3_605.551_275_463_989 / 3_605.0;
        for step in 0..=20 {
            let r = f64::from(step) / 20.0;
            let r2 = (r * to_reference).powi(2);
            let index = ((r2.sqrt() * 10.0).floor() as usize).min(9);
            let (r0, r1) = (index as f64 / 10.0, (index + 1) as f64 / 10.0);
            let t = ((r2 - r0 * r0) / (r1 * r1 - r0 * r0)).min(1.0);
            let table =
                (PINCUSHION[index] + t * (PINCUSHION[index + 1] - PINCUSHION[index])) / 100.0;
            // Within a fifth of a pixel at the 3605-pixel radius: the fit is
            // smooth where the table has corners.
            assert!(
                ((lens.displacement(r) - table) * r).abs() < 5.5e-5,
                "r {r}: {} against {table}",
                lens.displacement(r)
            );
        }
        assert!(lens.scale() < 1.0, "pincushion is corrected by shrinking");
    }

    #[test]
    fn flat_huge_and_mismatched_distortion_corrects_nothing() {
        let embedded = DistortionCorrection::Embedded;
        assert_eq!(embedded.model(&distortion(&[0.0; 11]), frame()), None);
        let mut huge = PINCUSHION;
        huge[10] = 16.0;
        assert_eq!(embedded.model(&distortion(&huge), frame()), None);
        let small = Dimensions::new(3000, 2000).expect("frame");
        assert_eq!(embedded.model(&distortion(&PINCUSHION), small), None);
        assert_eq!(
            embedded.model(&EmbeddedLensData::default(), frame()),
            None,
            "no profile"
        );
    }

    /// The Z 50 fixture's (16–50 mm at 20 mm) recorded polynomial and scale.
    fn polynomial(reference_radius: f64) -> EmbeddedLensData {
        EmbeddedLensData {
            distortion_polynomial: DistortionPolynomial::new(
                reference_radius,
                [-0.044, 0.00406, 0.02491],
                1.0 / (1.0 - 0.00542),
            ),
            ..EmbeddedLensData::default()
        }
    }

    #[test]
    fn a_recorded_polynomial_is_rescaled_to_the_frame_and_keeps_its_scale() {
        let frame = Dimensions::new(5568, 3712).expect("frame");
        let half_diagonal = 0.5 * 5568_f64.hypot(3712.0);
        let lens = DistortionCorrection::Embedded
            .model(&polynomial(half_diagonal), frame)
            .expect("a distortion");
        assert_eq!(lens.radial(), [-0.044, 0.00406, 0.02491]);
        assert!((lens.scale() - 1.0 / (1.0 - 0.00542)).abs() < 1e-12);
        // A reference radius 10 % larger: the same pixels move the same.
        let wider = DistortionCorrection::Embedded
            .model(&polynomial(half_diagonal * 1.1), frame)
            .expect("a distortion");
        for step in 0..=10 {
            let r = f64::from(step) / 10.0;
            let rho = r / 1.1;
            let rho2 = rho * rho;
            let expected = rho2 * (-0.044 + rho2 * (0.00406 + rho2 * 0.02491));
            assert!((wider.displacement(r) - expected).abs() < 1e-12, "r {r}");
        }
        let small = Dimensions::new(2784, 1856).expect("frame");
        assert_eq!(
            DistortionCorrection::Embedded.model(&polynomial(half_diagonal), small),
            None
        );
        assert_eq!(
            DistortionCorrection::Off.model(&polynomial(half_diagonal), frame),
            None
        );
    }

    #[test]
    fn a_table_wins_over_a_polynomial_and_malformed_polynomials_are_rejected() {
        let mut both = distortion(&PINCUSHION);
        both.distortion_polynomial = polynomial(3605.55).distortion_polynomial;
        let table = DistortionCorrection::Embedded.model(&distortion(&PINCUSHION), frame());
        assert_eq!(DistortionCorrection::Embedded.model(&both, frame()), table);
        assert!(DistortionPolynomial::new(3000.0, [0.1, 0.0, 0.0], 1.0).is_some());
        assert!(DistortionPolynomial::new(0.0, [0.1, 0.0, 0.0], 1.0).is_none());
        assert!(DistortionPolynomial::new(f64::NAN, [0.1, 0.0, 0.0], 1.0).is_none());
        assert!(DistortionPolynomial::new(3000.0, [1.5, 0.0, 0.0], 1.0).is_none());
        assert!(DistortionPolynomial::new(3000.0, [0.1, f64::NAN, 0.0], 1.0).is_none());
        assert!(DistortionPolynomial::new(3000.0, [0.1, 0.0, 0.0], 1.5).is_none());
        assert!(DistortionPolynomial::new(3000.0, [0.1, 0.0, 0.0], f64::NAN).is_none());
    }

    #[test]
    fn processes_before_seven_never_correct_distortion() {
        let lens = distortion(&PINCUSHION);
        for process in ProcessVersion::ALL {
            let model = DistortionCorrection::for_process(process).model(&lens, frame());
            assert_eq!(model.is_some(), process >= ProcessVersion::V7, "{process}");
        }
        assert_eq!(
            DistortionCorrection::default(),
            DistortionCorrection::LATEST
        );
    }

    #[test]
    fn processes_before_five_never_correct() {
        let lens = EmbeddedLensData {
            vignetting: Some(profile(&FALLOFF)),
            distortion: None,
            distortion_polynomial: None,
            chromatic: None,
        };
        for process in ProcessVersion::ALL {
            let gain = VignettingCorrection::for_process(process).gain(&lens, frame());
            assert_eq!(gain.is_some(), process >= ProcessVersion::V5, "{process}");
        }
        assert_eq!(
            VignettingCorrection::default(),
            VignettingCorrection::LATEST
        );
    }
}
