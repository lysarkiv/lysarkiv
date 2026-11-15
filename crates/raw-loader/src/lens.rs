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
//! **Distortion** (`GeometricDistortionParams`) is parsed but not applied:
//! it moves pixels, so it belongs with the crop and geometry work (#61).
//! See the geometry note in `docs/technical-direction.md`.

use image_domain::{Dimensions, ProcessVersion};

use crate::region::PixelRect;

/// Illumination below this percentage (a gain above 5) is treated as
/// malformed data, not corrected.
const MIN_ILLUMINATION: f64 = 20.0;
/// Illumination above this percentage is treated as malformed data.
const MAX_ILLUMINATION: f64 = 200.0;
/// The reference radius must be within this factor of the developed frame's
/// half-diagonal, or the profile is not applied.
const MAX_REFERENCE_MISMATCH: f64 = 1.25;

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

/// Lens profiles recorded in the RAW file. Empty for PEF files and for RAF
/// files without (or with malformed) lens data.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmbeddedLensData {
    /// Relative illumination in percent of the centre's.
    pub vignetting: Option<RadialProfile>,
    /// Radial distortion; parsed, not applied (see the module docs).
    pub distortion: Option<RadialProfile>,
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
            ProcessVersion::V5 | ProcessVersion::V6 => Self::Embedded,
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
        let first = self.knots[0];
        if r2 <= first.0 {
            return first.1;
        }
        for pair in self.knots.windows(2) {
            let ((r0, v0), (r1, v1)) = (pair[0], pair[1]);
            if r2 <= r1 {
                return v0 + (v1 - v0) * ((r2 - r0) / (r1 - r0));
            }
        }
        self.knots[self.knots.len() - 1].1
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

    #[test]
    fn processes_before_five_never_correct() {
        let lens = EmbeddedLensData {
            vignetting: Some(profile(&FALLOFF)),
            distortion: None,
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
