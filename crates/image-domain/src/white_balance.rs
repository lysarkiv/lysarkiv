//! White balance as correlated colour temperature and tint (#59).
//!
//! A white balance names the illuminant a photo should be corrected for by
//! its chromaticity, written as a correlated colour temperature (CCT, in
//! kelvin) plus a tint: the signed distance from the Planckian (black-body)
//! locus. This module is pure colourimetry with no camera dependency;
//! `raw_loader` maps a chromaticity to camera channel multipliers through the
//! camera's colour matrix.
//!
//! The model, all from published references:
//!
//! - Chromaticities are CIE 1931 `xy` and CIE 1960 `uv`
//!   (`u = 4x / (-2x + 12y + 3)`, `v = 6y / (-2x + 12y + 3)`), as in
//!   CIE 15:2004 *Colorimetry*. CCT and the distance from the locus (`Duv`)
//!   are defined in the 1960 `uv` diagram, where lines of equal CCT are
//!   normal to the locus (Robertson, "Computation of correlated color
//!   temperature and distribution temperature", JOSA 58(11), 1968).
//! - The Planckian locus is Krystek's rational approximation in `uv`
//!   (Krystek, "An algorithm to calculate correlated colour temperature",
//!   Color Research & Application 10(1), 1985), accurate to better than
//!   `1e-4` in `u` and `v` from 1000 K to 15000 K.
//! - CCT of a chromaticity is the temperature whose locus point's normal
//!   passes through it, found by bisection in mireds (`1e6 / T`), where the
//!   locus is close to uniformly spaced. `Duv` is the signed distance along
//!   that normal, positive above the locus (towards green).
//! - **Tint** is the project's slider scale for `Duv`: `tint = 3000 * Duv`.
//!   A positive tint names a greener illuminant, so correcting for it moves
//!   the picture towards magenta, the direction photographers expect of a
//!   positive tint. The factor puts everyday light (daylight is about
//!   `Duv = +0.003`) at a tint of about +10.
//! - Presets are CIE standard illuminant chromaticities for the 2° observer
//!   (CIE 15:2004, table T.3 and T.8): Daylight D55, Cloudy D65, Shade D75,
//!   Tungsten illuminant A, Fluorescent F2 (cool white) and Flash a 5500 K
//!   black body.

use std::fmt;

/// Lowest temperature the white balance controls accept.
pub const TEMPERATURE_MIN_K: f32 = 2000.0;
/// Highest temperature the white balance controls accept; the upper end of
/// the locus approximation's documented accuracy.
pub const TEMPERATURE_MAX_K: f32 = 15000.0;
/// Tint bounds (`3000 * Duv`, so `Duv` of ±0.05).
pub const TINT_MIN: f32 = -150.0;
pub const TINT_MAX: f32 = 150.0;
/// Tint units per unit of `Duv`.
pub const TINT_PER_DUV: f64 = 3000.0;

/// A CIE 1931 `xy` chromaticity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chromaticity {
    pub x: f64,
    pub y: f64,
}

impl Chromaticity {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    /// CIE 1960 `uv`.
    pub fn uv(self) -> (f64, f64) {
        let denominator = -2.0 * self.x + 12.0 * self.y + 3.0;
        (4.0 * self.x / denominator, 6.0 * self.y / denominator)
    }

    pub fn from_uv(u: f64, v: f64) -> Self {
        let denominator = 2.0 * u - 8.0 * v + 4.0;
        Self {
            x: 3.0 * u / denominator,
            y: 2.0 * v / denominator,
        }
    }

    /// CIE XYZ with `Y = 1`.
    pub fn xyz(self) -> [f64; 3] {
        [self.x / self.y, 1.0, (1.0 - self.x - self.y) / self.y]
    }

    /// The chromaticity of tristimulus values; `None` when they sum to zero
    /// or are not finite.
    pub fn from_xyz(xyz: [f64; 3]) -> Option<Self> {
        let sum = xyz[0] + xyz[1] + xyz[2];
        (sum.is_finite() && sum.abs() > f64::EPSILON).then(|| Self {
            x: xyz[0] / sum,
            y: xyz[1] / sum,
        })
    }
}

/// CIE standard illuminants used by the presets (CIE 15:2004, 2° observer).
pub mod illuminant {
    use super::Chromaticity;

    pub const A: Chromaticity = Chromaticity::new(0.44757, 0.40745);
    pub const D55: Chromaticity = Chromaticity::new(0.33242, 0.34743);
    pub const D65: Chromaticity = Chromaticity::new(0.31271, 0.32902);
    pub const D75: Chromaticity = Chromaticity::new(0.29902, 0.31485);
    pub const F2: Chromaticity = Chromaticity::new(0.37208, 0.37529);
}

/// Krystek's approximation of the Planckian locus in CIE 1960 `uv`.
pub fn planckian_uv(temperature_k: f64) -> (f64, f64) {
    let t = temperature_k;
    let t2 = t * t;
    let u = (0.860_117_757 + 1.541_182_54e-4 * t + 1.286_412_12e-7 * t2)
        / (1.0 + 8.424_202_35e-4 * t + 7.081_451_63e-7 * t2);
    let v = (0.317_398_726 + 4.228_062_45e-5 * t + 4.204_816_91e-8 * t2)
        / (1.0 - 2.897_418_16e-5 * t + 1.614_560_53e-7 * t2);
    (u, v)
}

/// The unit normal of the locus at `temperature_k`, pointing above the locus
/// (towards larger `v`, green).
fn locus_normal(temperature_k: f64) -> (f64, f64) {
    let step = temperature_k * 1e-4;
    let (u0, v0) = planckian_uv(temperature_k - step);
    let (u1, v1) = planckian_uv(temperature_k + step);
    let (du, dv) = (u1 - u0, v1 - v0);
    let length = du.hypot(dv);
    let (nu, nv) = (dv / length, -du / length);
    if nv < 0.0 { (-nu, -nv) } else { (nu, nv) }
}

/// A white balance as correlated colour temperature and tint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TemperatureTint {
    pub temperature_k: f32,
    pub tint: f32,
}

impl TemperatureTint {
    pub const fn new(temperature_k: f32, tint: f32) -> Self {
        Self {
            temperature_k,
            tint,
        }
    }

    /// The illuminant chromaticity this white balance corrects for.
    pub fn chromaticity(self) -> Chromaticity {
        let temperature = f64::from(self.temperature_k);
        let (u, v) = planckian_uv(temperature);
        let (nu, nv) = locus_normal(temperature);
        let duv = f64::from(self.tint) / TINT_PER_DUV;
        Chromaticity::from_uv(u + duv * nu, v + duv * nv)
    }

    /// The temperature and tint of a chromaticity: the locus point closest
    /// to it in `uv` (so its normal passes through it), searched from 1000 K
    /// to 25000 K, and the signed distance along that normal. Values are not
    /// clamped to the control ranges.
    pub fn from_chromaticity(chromaticity: Chromaticity) -> Self {
        let (u, v) = chromaticity.uv();
        let distance = |mired: f64| {
            let (lu, lv) = planckian_uv(1e6 / mired);
            (u - lu).hypot(v - lv)
        };
        // A coarse scan in mireds, then a golden-section refinement around
        // the best sample.
        let (mut best, mut best_distance) = (40.0_f64, f64::INFINITY);
        let mut mired = 40.0;
        while mired <= 1000.0 {
            let d = distance(mired);
            if d < best_distance {
                (best, best_distance) = (mired, d);
            }
            mired += 1.0;
        }
        let (mut low, mut high) = ((best - 1.0).max(40.0), (best + 1.0).min(1000.0));
        let ratio = 0.5 * (5.0_f64.sqrt() - 1.0);
        for _ in 0..60 {
            let a = high - ratio * (high - low);
            let b = low + ratio * (high - low);
            if distance(a) < distance(b) {
                high = b;
            } else {
                low = a;
            }
        }
        let temperature = 1e6 / (0.5 * (low + high));
        let (lu, lv) = planckian_uv(temperature);
        let (nu, nv) = locus_normal(temperature);
        let duv = (u - lu) * nu + (v - lv) * nv;
        Self {
            temperature_k: temperature as f32,
            tint: (duv * TINT_PER_DUV) as f32,
        }
    }

    /// Clamped into the control ranges.
    pub fn clamped(self) -> Self {
        Self {
            temperature_k: self
                .temperature_k
                .clamp(TEMPERATURE_MIN_K, TEMPERATURE_MAX_K),
            tint: self.tint.clamp(TINT_MIN, TINT_MAX),
        }
    }

    /// Whether both values are finite and inside the control ranges.
    pub fn is_valid(self) -> bool {
        (TEMPERATURE_MIN_K..=TEMPERATURE_MAX_K).contains(&self.temperature_k)
            && (TINT_MIN..=TINT_MAX).contains(&self.tint)
    }
}

/// The white balance a photo is developed with.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum WhiteBalance {
    /// The camera's recorded multipliers, exactly as before #59.
    #[default]
    AsShot,
    /// An estimate from the photo's own pixels, resolved per photo (so it
    /// stays Auto when copied to another photo).
    Auto,
    /// Multipliers derived from a temperature and tint through the camera's
    /// colour matrix.
    Custom(TemperatureTint),
}

/// The named white balances of the preset menu (besides As Shot, Auto and
/// Custom, which are not fixed chromaticities).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WhiteBalancePreset {
    Daylight,
    Cloudy,
    Shade,
    Tungsten,
    Fluorescent,
    Flash,
}

impl WhiteBalancePreset {
    pub const ALL: [Self; 6] = [
        Self::Daylight,
        Self::Cloudy,
        Self::Shade,
        Self::Tungsten,
        Self::Fluorescent,
        Self::Flash,
    ];

    /// The illuminant chromaticity of the preset.
    pub fn chromaticity(self) -> Chromaticity {
        match self {
            Self::Daylight => illuminant::D55,
            Self::Cloudy => illuminant::D65,
            Self::Shade => illuminant::D75,
            Self::Tungsten => illuminant::A,
            Self::Fluorescent => illuminant::F2,
            Self::Flash => TemperatureTint::new(5500.0, 0.0).chromaticity(),
        }
    }

    /// The preset as temperature and tint, rounded to whole kelvin and tint
    /// units (the controls' display precision).
    pub fn temperature_tint(self) -> TemperatureTint {
        let exact = TemperatureTint::from_chromaticity(self.chromaticity());
        TemperatureTint::new(exact.temperature_k.round(), exact.tint.round())
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Daylight => "Daylight",
            Self::Cloudy => "Cloudy",
            Self::Shade => "Shade",
            Self::Tungsten => "Tungsten",
            Self::Fluorescent => "Fluorescent",
            Self::Flash => "Flash",
        }
    }
}

impl fmt::Display for WhiteBalancePreset {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tolerance: f64) -> bool {
        (a - b).abs() <= tolerance
    }

    #[test]
    fn locus_matches_published_black_body_chromaticities() {
        // CIE 15:2004 illuminant A is a 2856 K black body.
        let (u, v) = planckian_uv(2856.0);
        let (au, av) = illuminant::A.uv();
        assert!(close(u, au, 2e-4) && close(v, av, 2e-4), "{u} {v}");
    }

    #[test]
    fn standard_illuminants_have_their_published_cct_and_duv() {
        let a = TemperatureTint::from_chromaticity(illuminant::A);
        assert!(close(f64::from(a.temperature_k), 2856.0, 10.0), "{a:?}");
        assert!(a.tint.abs() < 1.0, "{a:?}");
        // D65: CCT about 6504 K, Duv about +0.0032.
        let d65 = TemperatureTint::from_chromaticity(illuminant::D65);
        assert!(close(f64::from(d65.temperature_k), 6504.0, 15.0), "{d65:?}");
        assert!(close(f64::from(d65.tint), 3000.0 * 0.0032, 1.0), "{d65:?}");
        let d55 = TemperatureTint::from_chromaticity(illuminant::D55);
        assert!(close(f64::from(d55.temperature_k), 5503.0, 15.0), "{d55:?}");
    }

    #[test]
    fn temperature_and_tint_round_trip_through_chromaticity() {
        for temperature in [2000.0, 2856.0, 4000.0, 5500.0, 6504.0, 9000.0, 15000.0] {
            for tint in [-150.0, -40.0, 0.0, 10.0, 75.0, 150.0] {
                let original = TemperatureTint::new(temperature, tint);
                let back = TemperatureTint::from_chromaticity(original.chromaticity());
                assert!(
                    (back.temperature_k - temperature).abs() <= temperature * 1e-4,
                    "{original:?} -> {back:?}"
                );
                assert!((back.tint - tint).abs() <= 0.01, "{original:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn warmer_temperatures_lie_towards_red_and_tint_towards_green() {
        let warm = TemperatureTint::new(3000.0, 0.0).chromaticity();
        let cool = TemperatureTint::new(8000.0, 0.0).chromaticity();
        assert!(warm.x > cool.x);
        let green = TemperatureTint::new(5000.0, 50.0).chromaticity();
        let magenta = TemperatureTint::new(5000.0, -50.0).chromaticity();
        assert!(green.y > magenta.y);
    }

    #[test]
    fn xy_uv_and_xyz_conversions_invert() {
        let d65 = illuminant::D65;
        let (u, v) = d65.uv();
        let back = Chromaticity::from_uv(u, v);
        assert!(close(back.x, d65.x, 1e-12) && close(back.y, d65.y, 1e-12));
        let again = Chromaticity::from_xyz(d65.xyz()).expect("xyz");
        assert!(close(again.x, d65.x, 1e-12) && close(again.y, d65.y, 1e-12));
        assert!(Chromaticity::from_xyz([0.0; 3]).is_none());
    }

    #[test]
    fn presets_are_in_range_and_ordered_by_temperature() {
        for preset in WhiteBalancePreset::ALL {
            assert!(preset.temperature_tint().is_valid(), "{preset}");
        }
        let t = |preset: WhiteBalancePreset| preset.temperature_tint().temperature_k;
        use WhiteBalancePreset::*;
        assert!(t(Tungsten) < t(Fluorescent));
        assert!(t(Fluorescent) < t(Daylight));
        assert!(t(Daylight) < t(Cloudy));
        assert!(t(Cloudy) < t(Shade));
        assert_eq!(Flash.temperature_tint(), TemperatureTint::new(5500.0, 0.0));
    }
}
