//! The colour space a render is encoded in for its output.

/// The output colour space of a render: the primaries the display encoding
/// targets. Both use the sRGB transfer curve and the D65 white, so greys
/// encode the same in each; Display P3 keeps the saturated colours that lie
/// outside sRGB but inside its wider gamut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OutputSpace {
    /// sRGB (Rec. 709 primaries), what every render gave before.
    #[default]
    Srgb,
    /// Display P3 (DCI-P3 primaries, D65 white, sRGB transfer curve).
    DisplayP3,
}

/// Linear Rec. 709 RGB to linear Display P3 RGB, both D65. Each row sums
/// to 1, so white stays white.
pub const REC709_TO_DISPLAY_P3: [[f32; 3]; 3] = [
    [0.822_461_97, 0.177_538_03, 0.0],
    [0.033_194_2, 0.966_805_8, 0.0],
    [0.017_082_63, 0.072_397_44, 0.910_519_93],
];

impl OutputSpace {
    /// The name settings files and commands use: `srgb` or `display-p3`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Srgb => "srgb",
            Self::DisplayP3 => "display-p3",
        }
    }

    /// The space `name` ([`Self::as_str`]) names, if any.
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "srgb" => Some(Self::Srgb),
            "display-p3" | "p3" => Some(Self::DisplayP3),
            _ => None,
        }
    }

    /// How people call it: "sRGB" or "Display P3".
    pub fn label(self) -> &'static str {
        match self {
            Self::Srgb => "sRGB",
            Self::DisplayP3 => "Display P3",
        }
    }

    /// Linear Rec. 709 RGB as linear RGB in this space's primaries: the
    /// same for sRGB, converted for Display P3. Out-of-range values are
    /// kept; the display encoding clips them.
    pub fn from_rec709(self, rgb: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Srgb => rgb,
            Self::DisplayP3 => {
                REC709_TO_DISPLAY_P3.map(|row| row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2])
            }
        }
    }
}

/// Linear Rec. 709 RGB to the cone responses OkLab starts from (Björn
/// Ottosson's matrix).
const REC709_TO_LMS: [[f32; 3]; 3] = [
    [0.412_221_46, 0.536_332_55, 0.051_445_995],
    [0.211_903_5, 0.680_699_5, 0.107_396_96],
    [0.088_302_46, 0.281_718_85, 0.629_978_7],
];

/// The cube-rooted cone responses to OkLab.
const LMS_TO_OKLAB: [[f32; 3]; 3] = [
    [0.210_454_26, 0.793_617_8, -0.004_072_047],
    [1.977_998_5, -2.428_592_2, 0.450_593_7],
    [0.025_904_037, 0.782_771_77, -0.808_675_77],
];

/// OkLab to the cube-rooted cone responses.
const OKLAB_TO_LMS: [[f32; 3]; 3] = [
    [1.0, 0.396_337_78, 0.215_803_76],
    [1.0, -0.105_561_346, -0.063_854_17],
    [1.0, -0.089_484_18, -1.291_485_5],
];

/// The cone responses to linear Rec. 709 RGB.
const LMS_TO_REC709: [[f32; 3]; 3] = [
    [4.076_741_7, -3.307_711_6, 0.230_969_94],
    [-1.268_438, 2.609_757_4, -0.341_319_4],
    [-0.004_196_086_3, -0.703_418_6, 1.707_614_7],
];

/// The soft compression's knee as a fraction of the gamut edge's chroma:
/// below `GAMUT_KNEE_START` nothing changes, and chroma beyond it rolls
/// towards the edge with the film model's knee (`film_model::reinhard_knee`
/// with threshold 0.95, limit 1 and power 1.6).
pub const GAMUT_KNEE_START: f32 = 0.95;
const GAMUT_KNEE_POWER: f32 = 1.6;
/// Bisection steps that find the gamut edge's chroma, to about 1e-6.
const GAMUT_EDGE_STEPS: u32 = 20;

fn rows(matrix: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    matrix.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

fn signed_cbrt(value: f32) -> f32 {
    if value < 0.0 {
        -(-value).powf(1.0 / 3.0)
    } else {
        value.powf(1.0 / 3.0)
    }
}

/// OkLab `[lightness, a·scale, b·scale]` as linear RGB in `output`.
fn oklab_scaled_to(output: OutputSpace, lab: [f32; 3], scale: f32) -> [f32; 3] {
    let cones = rows(&OKLAB_TO_LMS, [lab[0], lab[1] * scale, lab[2] * scale])
        .map(|value| value * value * value);
    output.from_rec709(rows(&LMS_TO_REC709, cones))
}

/// OkLab `[lightness, a, b]` of linear Rec. 709 `rgb`, negative channels
/// included (signed cube roots).
pub(crate) fn oklab_of(rgb: [f32; 3]) -> [f32; 3] {
    rows(&LMS_TO_OKLAB, rows(&REC709_TO_LMS, rgb).map(signed_cbrt))
}

/// Linear Rec. 709 RGB of OkLab `lab`.
pub(crate) fn rec709_of(lab: [f32; 3]) -> [f32; 3] {
    oklab_scaled_to(OutputSpace::Srgb, lab, 1.0)
}

fn in_display_gamut(rgb: [f32; 3]) -> bool {
    rgb.iter().all(|value| (0.0..=1.0).contains(value))
}

/// Process 19's display gamut compression: display-linear Rec. 709 RGB
/// (after the tone curve) as linear RGB in `output`, its OkLab chroma
/// rolled softly into the output gamut at the same lightness and hue
/// instead of each channel being clipped, which shifts hue. Colours well
/// inside the gamut (chroma below [`GAMUT_KNEE_START`] of the edge's at
/// their lightness and hue) come back exactly as
/// [`OutputSpace::from_rec709`] gives them. Lightness at or above white
/// gives white, at or below black gives black. The CPU twin of
/// `compress_gamut` in the viewport renderer's `display.wgsl`.
pub fn compress_display_gamut(rgb: [f32; 3], output: OutputSpace) -> [f32; 3] {
    let lab = rows(&LMS_TO_OKLAB, rows(&REC709_TO_LMS, rgb).map(signed_cbrt));
    if lab[0] >= 1.0 {
        return [1.0; 3];
    }
    // NaN lightness counts as black too.
    if lab[0].partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
        return [0.0; 3];
    }
    let reach = 1.0 / GAMUT_KNEE_START;
    if in_display_gamut(oklab_scaled_to(output, lab, reach)) {
        return output.from_rec709(rgb);
    }
    // The edge's chroma as a fraction of the pixel's, by bisection; the
    // grey at the same lightness (fraction 0) is always inside.
    let (mut inside, mut outside) = (0.0_f32, reach);
    for _ in 0..GAMUT_EDGE_STEPS {
        let middle = 0.5 * (inside + outside);
        if in_display_gamut(oklab_scaled_to(output, lab, middle)) {
            inside = middle;
        } else {
            outside = middle;
        }
    }
    if inside <= 0.0 {
        return oklab_scaled_to(output, lab, 0.0);
    }
    // `reinhard_knee(1 / inside, (0.95, 1.0, 1.6))`, as a fraction of the
    // pixel's chroma.
    let x = (1.0 / inside - GAMUT_KNEE_START) / (1.0 - GAMUT_KNEE_START);
    let kneed = GAMUT_KNEE_START
        + (1.0 - GAMUT_KNEE_START)
            * (x / (1.0 + x.powf(GAMUT_KNEE_POWER)).powf(1.0 / GAMUT_KNEE_POWER));
    oklab_scaled_to(output, lab, kneed * inside)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oklch(rgb: [f32; 3]) -> [f32; 3] {
        let lab = rows(&LMS_TO_OKLAB, rows(&REC709_TO_LMS, rgb).map(signed_cbrt));
        [
            lab[0],
            lab[1].hypot(lab[2]),
            lab[2].atan2(lab[1]).to_degrees(),
        ]
    }

    #[test]
    fn colours_inside_the_gamut_are_left_exactly_alone() {
        for rgb in [[0.18; 3], [0.5, 0.3, 0.2], [0.05, 0.4, 0.9], [0.0; 3]] {
            for output in [OutputSpace::Srgb, OutputSpace::DisplayP3] {
                assert_eq!(compress_display_gamut(rgb, output), output.from_rec709(rgb));
            }
        }
    }

    #[test]
    fn colours_outside_come_inside_at_the_same_lightness_and_hue() {
        for rgb in [
            [0.9, -0.05, 0.02],
            [-0.2, 0.6, 0.1],
            [0.1, 0.2, 1.3],
            [1.4, 0.7, -0.1],
            [0.02, -0.004, 0.08],
        ] {
            for output in [OutputSpace::Srgb, OutputSpace::DisplayP3] {
                let out = compress_display_gamut(rgb, output);
                assert!(
                    out.iter().all(|v| (-1e-4..=1.0 + 1e-4).contains(v)),
                    "{rgb:?} -> {out:?} in {output:?}"
                );
                let back = match output {
                    OutputSpace::Srgb => out,
                    OutputSpace::DisplayP3 => p3_to_rec709(out),
                };
                let (before, after) = (oklch(rgb), oklch(back));
                assert!((before[0] - after[0]).abs() < 1e-3, "{before:?} {after:?}");
                assert!((before[2] - after[2]).abs() < 0.1, "{before:?} {after:?}");
                assert!(after[1] < before[1]);
            }
        }
    }

    fn p3_to_rec709(rgb: [f32; 3]) -> [f32; 3] {
        // Solves REC709_TO_DISPLAY_P3 · x = rgb by Cramer's rule.
        let m = REC709_TO_DISPLAY_P3;
        let det = |m: [[f32; 3]; 3]| {
            m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
        };
        let d = det(m);
        std::array::from_fn(|column| {
            let mut n = m;
            for row in 0..3 {
                n[row][column] = rgb[row];
            }
            det(n) / d
        })
    }

    #[test]
    fn the_compression_is_continuous_at_the_knee() {
        // Saturating a red step by step never jumps.
        let mut last: Option<[f32; 3]> = None;
        for step in 0..=400 {
            let t = step as f32 / 400.0;
            let rgb = [0.5 + 0.6 * t, 0.3 - 0.4 * t, 0.25 - 0.35 * t];
            let out = compress_display_gamut(rgb, OutputSpace::Srgb);
            if let Some(last) = last {
                let jump = (0..3).map(|i| (out[i] - last[i]).abs()).fold(0.0, f32::max);
                assert!(jump < 0.02, "jump {jump} at {rgb:?}");
            }
            last = Some(out);
        }
    }

    #[test]
    fn names_round_trip() {
        for space in [OutputSpace::Srgb, OutputSpace::DisplayP3] {
            assert_eq!(OutputSpace::parse(space.as_str()), Some(space));
        }
        assert_eq!(OutputSpace::parse("adobe"), None);
        assert_eq!(OutputSpace::default(), OutputSpace::Srgb);
    }

    #[test]
    fn white_stays_white_and_pure_red_lands_inside_p3() {
        let white = OutputSpace::DisplayP3.from_rec709([1.0; 3]);
        assert!(white.iter().all(|c| (c - 1.0).abs() < 1e-6), "{white:?}");
        // sRGB red is inside P3: no channel below 0 or above 1.
        let red = OutputSpace::DisplayP3.from_rec709([1.0, 0.0, 0.0]);
        assert!(red.iter().all(|c| (0.0..=1.0).contains(c)), "{red:?}");
        assert!(red[0] < 0.9, "{red:?}");
        // A green outside sRGB (negative red) is P3 (0.1, 0.6, 0.1).
        let wide = OutputSpace::DisplayP3.from_rec709([-0.012_47, 0.621_03, 0.060_69]);
        for (got, want) in wide.iter().zip([0.1, 0.6, 0.1]) {
            assert!((got - want).abs() < 1e-4, "{wide:?}");
        }
    }
}
