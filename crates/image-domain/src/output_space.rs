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

#[cfg(test)]
mod tests {
    use super::*;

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
