// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! The colour-science pieces spektrafilm calls: RGB colour spaces, von Kries
//! adaptation (CAT16 on input, CAT02 on output), the sRGB transfer curve,
//! Oklab, and CIEDE2000 for tests and checks.

pub mod tables;

/// A 3×3 matrix, row-major.
pub type M3 = [[f64; 3]; 3];

/// The identity matrix.
pub const IDENTITY: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// `a · b`.
pub fn mul(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j])
    })
}

/// `m · v`.
#[inline]
pub fn apply(m: &M3, v: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

/// The inverse of `m` (cofactors; the matrices here are well conditioned).
pub fn inverse(m: &M3) -> M3 {
    let c =
        |r0: usize, c0: usize, r1: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    let det = m[0][0] * c(1, 1, 2, 2) - m[0][1] * c(1, 0, 2, 2) + m[0][2] * c(1, 0, 2, 1);
    [
        [
            c(1, 1, 2, 2) / det,
            -c(0, 1, 2, 2) / det,
            c(0, 1, 1, 2) / det,
        ],
        [
            -c(1, 0, 2, 2) / det,
            c(0, 0, 2, 2) / det,
            -c(0, 0, 1, 2) / det,
        ],
        [
            c(1, 0, 2, 1) / det,
            -c(0, 0, 2, 1) / det,
            c(0, 0, 1, 1) / det,
        ],
    ]
}

/// xy chromaticity to XYZ with Y = 1.
pub fn xy_to_xyz(xy: [f64; 2]) -> [f64; 3] {
    [xy[0] / xy[1], 1.0, (1.0 - xy[0] - xy[1]) / xy[1]]
}

/// XYZ to xy chromaticity.
pub fn xyz_to_xy(xyz: [f64; 3]) -> [f64; 2] {
    let s = xyz[0] + xyz[1] + xyz[2];
    [xyz[0] / s, xyz[1] / s]
}

/// The von Kries adaptation matrix from white `xy_w` to white `xy_wr`, as
/// `colour.adaptation.matrix_chromatic_adaptation_VonKries`.
pub fn von_kries(xy_w: [f64; 2], xy_wr: [f64; 2], cat: &M3) -> M3 {
    let w = apply(cat, xy_to_xyz(xy_w));
    let wr = apply(cat, xy_to_xyz(xy_wr));
    let d: M3 = [
        [wr[0] / w[0], 0.0, 0.0],
        [0.0, wr[1] / w[1], 0.0],
        [0.0, 0.0, wr[2] / w[2]],
    ];
    mul(&mul(&inverse(cat), &d), cat)
}

/// The linear RGB colour spaces the model can read and write. The matrices
/// are colour-science's, as Python spektrafilm uses them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColourSpace {
    /// sRGB and Rec. 709 primaries, D65.
    Srgb,
    /// Display P3, D65.
    DisplayP3,
    /// ITU-R BT.2020, D65.
    Rec2020,
    /// ProPhoto RGB (ROMM), D50.
    ProPhoto,
    /// ACEScg (AP1), ACES white.
    AcesCg,
    /// Adobe RGB (1998), D65.
    AdobeRgb,
}

impl ColourSpace {
    /// Linear RGB to XYZ (relative to the space's own white).
    pub fn to_xyz(self) -> M3 {
        use tables::*;
        match self {
            ColourSpace::Srgb => SRGB_TO_XYZ,
            ColourSpace::DisplayP3 => DISPLAY_P3_TO_XYZ,
            ColourSpace::Rec2020 => REC2020_TO_XYZ,
            ColourSpace::ProPhoto => PROPHOTO_TO_XYZ,
            ColourSpace::AcesCg => ACESCG_TO_XYZ,
            ColourSpace::AdobeRgb => ADOBE_RGB_TO_XYZ,
        }
    }

    /// XYZ to linear RGB.
    pub fn from_xyz(self) -> M3 {
        use tables::*;
        match self {
            ColourSpace::Srgb => XYZ_TO_SRGB,
            ColourSpace::DisplayP3 => XYZ_TO_DISPLAY_P3,
            ColourSpace::Rec2020 => XYZ_TO_REC2020,
            ColourSpace::ProPhoto => XYZ_TO_PROPHOTO,
            ColourSpace::AcesCg => XYZ_TO_ACESCG,
            ColourSpace::AdobeRgb => XYZ_TO_ADOBE_RGB,
        }
    }

    /// The space's whitepoint, xy.
    pub fn white(self) -> [f64; 2] {
        use tables::*;
        match self {
            ColourSpace::Srgb => SRGB_WHITE,
            ColourSpace::DisplayP3 => DISPLAY_P3_WHITE,
            ColourSpace::Rec2020 => REC2020_WHITE,
            ColourSpace::ProPhoto => PROPHOTO_WHITE,
            ColourSpace::AcesCg => ACESCG_WHITE,
            ColourSpace::AdobeRgb => ADOBE_RGB_WHITE,
        }
    }
}

/// How the output is encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Encoding {
    /// Linear values in the output colour space.
    Linear,
    /// The sRGB transfer curve (`colour.models.eotf_inverse_sRGB`), applied
    /// whatever the output primaries are.
    #[default]
    Srgb,
}

/// sRGB inverse EOTF, sign-preserving above the linear segment, as
/// colour-science's `eotf_inverse_sRGB`.
#[inline]
pub fn srgb_encode(l: f64) -> f64 {
    if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB EOTF (decode), the inverse of [`srgb_encode`].
#[inline]
pub fn srgb_decode(v: f64) -> f64 {
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn spow(x: f64, p: f64) -> f64 {
    x.signum() * x.abs().powf(p)
}

/// XYZ to Oklab (sign-preserving cube root, as colour-science).
#[inline]
pub fn xyz_to_oklab(xyz: [f64; 3]) -> [f64; 3] {
    let lms = apply(&tables::OKLAB_M1, xyz).map(|v| spow(v, 1.0 / 3.0));
    apply(&tables::OKLAB_M2, lms)
}

/// Oklab to XYZ.
#[inline]
pub fn oklab_to_xyz(lab: [f64; 3]) -> [f64; 3] {
    let lms = apply(&tables::OKLAB_M2_INV, lab).map(|v| v * v * v);
    apply(&tables::OKLAB_M1_INV, lms)
}

/// CIE L*a*b* of an sRGB-encoded colour, clipped to [0, 1] first, with the
/// D65 white. This is the comparison the #336 report used.
pub fn srgb_to_lab(rgb: [f64; 3]) -> [f64; 3] {
    let lin = rgb.map(|v| srgb_decode(v.clamp(0.0, 1.0)));
    let xyz = apply(&tables::SRGB_TO_XYZ, lin);
    let w = xy_to_xyz(tables::SRGB_WHITE);
    let f = |t: f64| {
        const E: f64 = 216.0 / 24389.0;
        const K: f64 = 24389.0 / 27.0;
        if t > E {
            t.cbrt()
        } else {
            (K * t + 16.0) / 116.0
        }
    };
    let (fx, fy, fz) = (f(xyz[0] / w[0]), f(xyz[1] / w[1]), f(xyz[2] / w[2]));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// CIEDE2000 colour difference between two L*a*b* colours.
pub fn delta_e2000(lab1: [f64; 3], lab2: [f64; 3]) -> f64 {
    use std::f64::consts::PI;
    let [l1, a1, b1] = lab1;
    let [l2, a2, b2] = lab2;
    let c1 = a1.hypot(b1);
    let c2 = a2.hypot(b2);
    let cb7 = ((c1 + c2) / 2.0).powi(7);
    let g = 0.5 * (1.0 - (cb7 / (cb7 + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1p, c2p) = (a1p.hypot(b1), a2p.hypot(b2));
    let hue = |b: f64, a: f64| {
        if a == 0.0 && b == 0.0 {
            0.0
        } else {
            let h = b.atan2(a).to_degrees();
            if h < 0.0 { h + 360.0 } else { h }
        }
    };
    let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));
    let dlp = l2 - l1;
    let dcp = c2p - c1p;
    let dhp = if c1p * c2p == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let dhp_big = 2.0 * (c1p * c2p).sqrt() * (dhp.to_radians() / 2.0).sin();
    let lbp = (l1 + l2) / 2.0;
    let cbp = (c1p + c2p) / 2.0;
    let hbp = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (hbp - 30.0).to_radians().cos()
        + 0.24 * (2.0 * hbp).to_radians().cos()
        + 0.32 * (3.0 * hbp + 6.0).to_radians().cos()
        - 0.20 * (4.0 * hbp - 63.0).to_radians().cos();
    let dtheta = 30.0 * (-((hbp - 275.0) / 25.0).powi(2)).exp();
    let cbp7 = cbp.powi(7);
    let rc = 2.0 * (cbp7 / (cbp7 + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lbp - 50.0).powi(2) / (20.0 + (lbp - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cbp;
    let sh = 1.0 + 0.015 * cbp * t;
    let rt = -(2.0 * dtheta * PI / 180.0).sin() * rc;
    ((dlp / sl).powi(2)
        + (dcp / sc).powi(2)
        + (dhp_big / sh).powi(2)
        + rt * (dcp / sc) * (dhp_big / sh))
        .sqrt()
}

/// CIEDE2000 between two sRGB-encoded colours (clipped to [0, 1], D65).
pub fn delta_e2000_srgb(a: [f64; 3], b: [f64; 3]) -> f64 {
    delta_e2000(srgb_to_lab(a), srgb_to_lab(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ciede2000_matches_sharma_reference_pairs() {
        // Sharma, Wu and Dalal (2005), test data pairs 1, 7 and 17.
        let cases = [
            ([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
            ([50.0, 0.0, 0.0], [50.0, -1.0, 2.0], 2.3669),
            ([50.0, 2.5, 0.0], [73.0, 25.0, -18.0], 27.1492),
        ];
        for (a, b, want) in cases {
            assert!((delta_e2000(a, b) - want).abs() < 1e-4, "{a:?} {b:?}");
        }
    }

    #[test]
    fn srgb_curve_round_trips() {
        for v in [0.0, 0.001, 0.04, 0.2, 0.5, 1.0, 2.0] {
            assert!((srgb_decode(srgb_encode(v)) - v).abs() < 1e-12);
        }
    }
}
