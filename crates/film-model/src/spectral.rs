// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Light sources and enlarger filters (`model/illuminants.py`,
//! `model/color_filters.py`). Measured filter curves are data the caller
//! passes in (`EnlargerFilters`); nothing is read from disk here.

use crate::colour::tables::{CMFS_1931, ILLUMINANTS, PLANCK_C1, PLANCK_C2};
use crate::data::filter::FilterCurve;
use crate::data::{WAVELENGTHS, wavelength};
use crate::error::{Error, Result};

/// A spectrum on the 81-band grid.
pub type Spectrum = [f64; WAVELENGTHS];

/// The measured filter curves the light sources and the enlarger can use.
/// Packs ship them under `filters/` (#476).
#[derive(Clone, Debug, Default)]
pub struct EnlargerFilters {
    /// Schott KG3 heat-absorbing glass
    /// (`filters/heat_absorbing/schott/KG3.csv`), for `TH-KG3` and
    /// `TH-KG3-L`.
    pub kg3: Option<FilterCurve>,
    /// A lens's transmittance
    /// (`filters/lens_transmission/canon/canon_24_f28_is.csv`, percent), for
    /// `TH-KG3-L`.
    pub lens: Option<FilterCurve>,
    /// Measured C, M and Y dichroic filters (for example
    /// `filters/dichroics/thorlabs/filter_{c,m,y}.csv`, percent). spektrafilm
    /// uses its analytic "custom" dichroics by default; set this to use
    /// measured ones instead.
    pub dichroics: Option<[FilterCurve; 3]>,
}

/// `colour.colorimetry.blackbody_spectral_radiance` (n = 1).
fn planck(wavelength_m: f64, temperature: f64) -> f64 {
    let d = 1.0 / (PLANCK_C2 / (wavelength_m * temperature)).exp_m1();
    (PLANCK_C1 * wavelength_m.powi(-5)) / std::f64::consts::PI * d
}

fn blackbody(temperature: f64) -> Spectrum {
    std::array::from_fn(|i| planck(wavelength(i) * 1e-9, temperature))
}

fn table(name: &str) -> Option<Spectrum> {
    ILLUMINANTS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, s)| *s)
}

fn need<'a>(curve: &'a Option<FilterCurve>, what: &str, name: &str) -> Result<&'a FilterCurve> {
    curve.as_ref().ok_or_else(|| {
        Error::unsupported(format!(
            "illuminant {name} needs the {what} filter curve, which was not given"
        ))
    })
}

/// `standard_illuminant`: a named light source, normalised to a mean of 1.
///
/// Names: `BB<kelvin>` (black body), `T` (incandescent), `K75P` (Kinoton 75P
/// projector), `TH-KG3` (3400 K halogen behind KG3 glass), `TH-KG3-L` (the
/// same through a lens), and the CIE illuminants A, C, D50, D55, D60, D65,
/// D75, E, FL2, FL7 and FL11.
pub fn illuminant(name: &str, filters: &EnlargerFilters) -> Result<Spectrum> {
    let spd: Spectrum = match name {
        "T" => table("Incandescent").expect("table"),
        "K75P" => table("Kinoton 75P").expect("table"),
        "TH-KG3" | "TH-KG3-L" => {
            let kg3 = need(&filters.kg3, "KG3", name)?;
            let mut s = blackbody(3400.0);
            for (v, t) in s.iter_mut().zip(&kg3.transmittance) {
                *v *= 1.0 - (1.0 - t);
            }
            if name == "TH-KG3-L" {
                let lens = need(&filters.lens, "lens", name)?;
                for (v, t) in s.iter_mut().zip(&lens.transmittance) {
                    *v *= 1.0 - (1.0 - t);
                }
            }
            s
        }
        n if n.starts_with("BB") => {
            let t: f64 = n[2..]
                .parse()
                .ok()
                .filter(|t: &f64| t.is_finite() && (500.0..=100_000.0).contains(t))
                .ok_or_else(|| {
                    Error::parameter(format!(
                        "{n:?}: the black-body temperature must be 500 to 100000 K"
                    ))
                })?;
            blackbody(t)
        }
        n => table(n).ok_or_else(|| Error::unsupported(format!("unknown illuminant {n:?}")))?,
    };
    let mean = spd.iter().sum::<f64>() / WAVELENGTHS as f64;
    Ok(spd.map(|v| v / mean))
}

/// `create_combined_dichroic_filter`: spektrafilm's analytic "custom"
/// dichroics, columns C, M, Y.
pub fn custom_dichroics() -> [[f64; 3]; WAVELENGTHS] {
    let (edges, transitions) = ([516.0, 500.0, 610.0, 607.0], [12.0, 8.0, 8.0, 8.0]);
    std::array::from_fn(|i| {
        let w = wavelength(i);
        let y = libm::erf((w - edges[0]) / transitions[0]);
        let m = if w <= 550.0 {
            -libm::erf((w - edges[1]) / transitions[1])
        } else {
            libm::erf((w - edges[2]) / transitions[2])
        };
        let c = -libm::erf((w - edges[3]) / transitions[3]);
        [c / 2.0 + 0.5, m / 2.0 + 0.5, y / 2.0 + 0.5]
    })
}

/// The dichroics in use: the measured ones if given, else the custom ones.
pub fn dichroics(filters: &EnlargerFilters) -> [[f64; 3]; WAVELENGTHS] {
    match &filters.dichroics {
        Some(f) => std::array::from_fn(|i| {
            [
                f[0].transmittance[i],
                f[1].transmittance[i],
                f[2].transmittance[i],
            ]
        }),
        None => custom_dichroics(),
    }
}

/// `color_enlarger`: the light through C, M and Y filters set in Kodak CC
/// units.
pub fn color_enlarger(
    light: &Spectrum,
    cc: [f64; 3],
    dichroics: &[[f64; 3]; WAVELENGTHS],
) -> Spectrum {
    let t: [f64; 3] = cc.map(|v| 10f64.powf(-(v / 100.0)));
    std::array::from_fn(|i| {
        let total: f64 = (0..3)
            .map(|k| 1.0 - (1.0 - dichroics[i][k]) * (1.0 - t[k]))
            .product();
        light[i] * total
    })
}

/// The 1931 colour-matching function `c` (0 = x̄, 1 = ȳ, 2 = z̄) at band `i`.
#[inline]
pub fn cmfs(i: usize, c: usize) -> f64 {
    CMFS_1931[i * 3 + c]
}

/// Σ spd · CMFS (unnormalised XYZ).
pub fn spectrum_xyz(spd: &Spectrum) -> [f64; 3] {
    let mut xyz = [0.0; 3];
    for (i, s) in spd.iter().enumerate() {
        for (c, v) in xyz.iter_mut().enumerate() {
            *v += s * cmfs(i, c);
        }
    }
    xyz
}

/// `_illuminant_to_xy`: a spectrum's chromaticity.
pub fn spectrum_xy(spd: &Spectrum) -> [f64; 2] {
    let xyz = spectrum_xyz(spd);
    let s = xyz[0] + xyz[1] + xyz[2];
    [xyz[0] / s, xyz[1] / s]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn illuminants_have_mean_one_and_known_white_points() {
        let none = EnlargerFilters::default();
        let d65 = illuminant("D65", &none).unwrap();
        assert!((d65.iter().sum::<f64>() / 81.0 - 1.0).abs() < 1e-12);
        let xy = spectrum_xy(&d65);
        assert!(
            (xy[0] - 0.3127).abs() < 2e-4 && (xy[1] - 0.3290).abs() < 2e-4,
            "{xy:?}"
        );
        let a = spectrum_xy(&illuminant("BB2856", &none).unwrap());
        assert!(
            (a[0] - 0.4476).abs() < 5e-4 && (a[1] - 0.4074).abs() < 5e-4,
            "{a:?}"
        );
        assert!(matches!(
            illuminant("TH-KG3", &none),
            Err(Error::Unsupported(_))
        ));
        assert!(illuminant("BBhot", &none).is_err());
        assert!(illuminant("D99", &none).is_err());
    }

    #[test]
    fn enlarger_filters_dim_their_band() {
        let flat = [1.0; WAVELENGTHS];
        let d = custom_dichroics();
        let open = color_enlarger(&flat, [0.0; 3], &d);
        assert!(open.iter().all(|v| (v - 1.0).abs() < 1e-15));
        let yellow = color_enlarger(&flat, [0.0, 0.0, 100.0], &d);
        assert!(yellow[(450 - 380) / 5] < 0.15 && yellow[(650 - 380) / 5] > 0.99);
    }
}
