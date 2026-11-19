//! The camera's as-shot dynamic range setting and its baseline exposure
//! (#174).
//!
//! Fujifilm cameras offer a dynamic range (DR) setting of 100 %, 200 % or
//! 400 %, chosen by hand or by the camera (DR Auto). At 200 % and 400 % the
//! camera exposes the RAW one or two stops below the metered exposure, so
//! highlights up to two or four times brighter than at 100 % stay below
//! sensor saturation, and its JPEG engine lifts the picture back with a
//! curve that compresses those highlights. The RAF records the setting in
//! the maker notes of its embedded JPEG (read by the bounded parser in
//! `raf.rs`): whether it was set by hand or automatically, the percentage
//! set by hand (`DevelopmentDynamicRange`) and the percentage DR Auto chose
//! (`AutoDynamicRange`).
//!
//! **What the values mean** was derived from observation, not from any
//! decoder's code: on 15 private photos (GFX 50R, X-Pro2 and XF10 at DR
//! 100 %, X-Pro2 DR Auto choosing 200 %, XF10 at DR 400 %) our process 7
//! render's mid-tones were within 0.1 stop of the camera's JPEG at 100 %,
//! 1.4 display stops darker at 200 % and 2.2 at 400 % (our base curve's
//! mid-tone slope is about 1.2), and adding +1 or +2 EV brought each group
//! within a third of a stop. The cameras also record a minimum ISO of 400
//! and 800 for those settings, consistent with one and two stops of
//! sensor headroom.
//!
//! [`BaselineExposure`] puts that exposure back in scene-linear light
//! ([`DynamicRangeCompensation::AsShot`], process 8): every developed pixel
//! is multiplied by `2^stops` and then goes through a highlight roll-off,
//! so the highlights the camera protected are not clipped again by the base
//! tone curve. The roll-off is our own design: it is the identity up to a
//! knee and above it compresses the pixel's largest channel `m` by
//! `k + a·ln(1 + (m − k)/a)`, scaling the pixel's channels together so its
//! hue and saturation are kept. The curve is continuous with slope 1 at
//! the knee, strictly increasing and unbounded (reconstructed highlights
//! above the clip keep rising), and `a` is chosen so the brightest
//! unclipped level, `2^stops`, lands at [`BASELINE_ROLLOFF_WHITE`]. Like the
//! vignetting gain it reads only the pixel itself, so regions, the whole
//! frame and binned levels stay consistent bit for bit.

use image_domain::ProcessVersion;

/// Scene-linear level, after the baseline gain, where the highlight
/// roll-off starts: about one stop above mid grey, above the mid-tones the
/// camera's JPEG places like a plain gain.
pub const BASELINE_ROLLOFF_KNEE: f32 = 0.35;
/// Where the brightest level the sensor recorded unclipped (`2^stops` after
/// the gain) lands after the roll-off: a little below the 100 % clip, so
/// the base tone curve's shoulder shows it as near white without clipping
/// it. Tuned against the camera JPEGs (#174): with these two constants the
/// reviewed DR 200 % and 400 % photos clip about as many pixels as the
/// camera's JPEG, none of the highlights it kept, and place their upper
/// tones like our DR 100 % renders do.
pub const BASELINE_ROLLOFF_WHITE: f32 = 0.9;

/// How the dynamic range setting was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DynamicRangeMode {
    /// DR Auto: the camera chose the percentage, recorded as
    /// [`AsShotDynamicRange::auto`].
    Auto,
    /// Set by hand, recorded as [`AsShotDynamicRange::development`].
    Manual,
    /// A value not seen on any reviewed file; no baseline is derived from it.
    Other(u16),
}

/// The dynamic range setting a RAF records. `None` (on
/// [`crate::CameraMetadata::dynamic_range`]) for PEF files and RAF files
/// without readable maker notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AsShotDynamicRange {
    pub mode: DynamicRangeMode,
    /// The percentage set by hand (`DevelopmentDynamicRange`), if recorded.
    pub development: Option<u16>,
    /// The percentage DR Auto chose (`AutoDynamicRange`), if recorded.
    pub auto: Option<u16>,
}

impl AsShotDynamicRange {
    /// From the raw tag values: `setting` 0 is Auto and 1 Manual. `None`
    /// without a setting.
    pub(crate) fn from_tags(
        setting: Option<u16>,
        development: Option<u16>,
        auto: Option<u16>,
    ) -> Option<Self> {
        let mode = match setting? {
            0 => DynamicRangeMode::Auto,
            1 => DynamicRangeMode::Manual,
            other => DynamicRangeMode::Other(other),
        };
        Some(Self {
            mode,
            development,
            auto,
        })
    }

    /// The percentage the RAW was exposed for: DR Auto's choice, or the
    /// one set by hand.
    pub fn percent(&self) -> Option<u16> {
        match self.mode {
            DynamicRangeMode::Auto => self.auto,
            DynamicRangeMode::Manual => self.development,
            DynamicRangeMode::Other(_) => None,
        }
    }

    /// Stops of baseline exposure the setting implies: 0 at 100 %, 1 at
    /// 200 % and 2 at 400 %. `None` for any other or a missing percentage.
    pub fn baseline_stops(&self) -> Option<u8> {
        match self.percent()? {
            100 => Some(0),
            200 => Some(1),
            400 => Some(2),
            _ => None,
        }
    }
}

/// Whether the as-shot development compensates the camera's dynamic range
/// setting (#174).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DynamicRangeCompensation {
    /// None: the development of processes 1 to 7.
    Off,
    /// The baseline exposure of the file's recorded setting, if any. The
    /// development of [`ProcessVersion::V8`] and later.
    AsShot,
}

impl Default for DynamicRangeCompensation {
    fn default() -> Self {
        Self::LATEST
    }
}

impl DynamicRangeCompensation {
    /// The compensation of [`ProcessVersion::LATEST`].
    pub const LATEST: Self = Self::for_process(ProcessVersion::LATEST);

    /// The compensation a photo's process version develops with.
    pub const fn for_process(process: ProcessVersion) -> Self {
        if process.compensates_dynamic_range() {
            Self::AsShot
        } else {
            Self::Off
        }
    }

    /// The baseline this compensation applies to a file recording
    /// `dynamic_range`, or `None` when it applies none (always for DR
    /// 100 %).
    pub fn baseline(self, dynamic_range: Option<&AsShotDynamicRange>) -> Option<BaselineExposure> {
        match self {
            Self::Off => None,
            Self::AsShot => BaselineExposure::new(dynamic_range?.baseline_stops()?),
        }
    }
}

/// A baseline exposure of one or two stops with its highlight roll-off; see
/// the module documentation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BaselineExposure {
    stops: u8,
    gain: f32,
    knee: f32,
    softness: f32,
    inverse_softness: f32,
}

impl BaselineExposure {
    /// `None` for 0 stops (nothing to apply) and above 2 (no camera records
    /// more than 400 %).
    pub fn new(stops: u8) -> Option<Self> {
        if !(1..=2).contains(&stops) {
            return None;
        }
        let white = f64::from(1_u8 << stops);
        let softness = rolloff_softness(
            f64::from(BASELINE_ROLLOFF_KNEE),
            white,
            f64::from(BASELINE_ROLLOFF_WHITE),
        );
        Some(Self {
            stops,
            gain: f32::from(1_u8 << stops),
            knee: BASELINE_ROLLOFF_KNEE,
            softness: softness as f32,
            inverse_softness: (1.0 / softness) as f32,
        })
    }

    /// Whole stops of exposure added.
    pub fn stops(self) -> u8 {
        self.stops
    }

    /// The exposure added, in EV.
    pub fn ev(self) -> f32 {
        f32::from(self.stops)
    }

    /// The roll-off on one scene-linear level after the gain.
    pub fn rolloff(self, level: f32) -> f32 {
        if level <= self.knee {
            level
        } else {
            self.knee + self.softness * ((level - self.knee) * self.inverse_softness).ln_1p()
        }
    }

    /// The baseline on one developed pixel: the gain, then the roll-off on
    /// its largest channel, scaling every channel alike.
    #[inline]
    pub fn apply_pixel(self, pixel: [f32; 3]) -> [f32; 3] {
        let exposed = pixel.map(|channel| channel * self.gain);
        let high = exposed[0].max(exposed[1]).max(exposed[2]);
        if high <= self.knee {
            return exposed;
        }
        let scale = self.rolloff(high) / high;
        exposed.map(|channel| channel * scale)
    }

    /// [`Self::apply_pixel`] on every pixel.
    pub(crate) fn apply(self, pixels: &mut [[f32; 3]]) {
        for pixel in pixels {
            *pixel = self.apply_pixel(*pixel);
        }
    }
}

/// The softness `a` for which `k + a·ln(1 + (white − k)/a)` is `target`
/// (`k < target < white`): that expression rises from `k` towards `white`
/// as `a` grows, so a bisection on a logarithmic scale finds it.
fn rolloff_softness(knee: f64, white: f64, target: f64) -> f64 {
    let at = |softness: f64| knee + softness * ((white - knee) / softness).ln_1p();
    let (mut low, mut high) = (1e-6_f64, 1e6_f64);
    for _ in 0..200 {
        let middle = (low * high).sqrt();
        if at(middle) < target {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low * high).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dr(
        mode: DynamicRangeMode,
        development: Option<u16>,
        auto: Option<u16>,
    ) -> AsShotDynamicRange {
        AsShotDynamicRange {
            mode,
            development,
            auto,
        }
    }

    #[test]
    fn the_percentage_comes_from_the_mode() {
        use DynamicRangeMode::{Auto, Manual, Other};
        assert_eq!(dr(Manual, Some(400), None).baseline_stops(), Some(2));
        assert_eq!(dr(Manual, Some(200), Some(100)).baseline_stops(), Some(1));
        assert_eq!(dr(Manual, Some(100), None).baseline_stops(), Some(0));
        assert_eq!(dr(Auto, Some(100), Some(200)).baseline_stops(), Some(1));
        assert_eq!(dr(Auto, None, Some(100)).baseline_stops(), Some(0));
        // Missing, unknown or unexpected values derive nothing.
        assert_eq!(dr(Auto, Some(200), None).baseline_stops(), None);
        assert_eq!(dr(Manual, Some(230), None).baseline_stops(), None);
        assert_eq!(dr(Other(0x200), Some(200), Some(200)).percent(), None);
        assert_eq!(
            AsShotDynamicRange::from_tags(Some(0), None, Some(200)),
            Some(dr(Auto, None, Some(200)))
        );
        assert_eq!(AsShotDynamicRange::from_tags(None, Some(200), None), None);
    }

    #[test]
    fn only_process_eight_compensates_and_never_at_100_percent() {
        let two = dr(DynamicRangeMode::Manual, Some(400), None);
        for process in ProcessVersion::ALL {
            let baseline = DynamicRangeCompensation::for_process(process).baseline(Some(&two));
            assert_eq!(
                baseline.is_some(),
                process >= ProcessVersion::V8,
                "{process}"
            );
        }
        let compensation = DynamicRangeCompensation::AsShot;
        assert_eq!(
            compensation.baseline(Some(&dr(DynamicRangeMode::Manual, Some(100), None))),
            None
        );
        assert_eq!(compensation.baseline(None), None);
        assert_eq!(
            compensation.baseline(Some(&two)).map(BaselineExposure::ev),
            Some(2.0)
        );
        assert_eq!(BaselineExposure::new(0), None);
        assert_eq!(BaselineExposure::new(3), None);
    }

    #[test]
    fn the_baseline_lifts_mid_tones_exactly_and_rolls_highlights_off() {
        for stops in [1, 2] {
            let baseline = BaselineExposure::new(stops).expect("baseline");
            let gain = f32::from(1_u8 << stops);
            // Below the knee: the plain gain, bit for bit.
            let mid = [0.045, 0.02, 0.01];
            assert_eq!(baseline.apply_pixel(mid), mid.map(|c| c * gain));
            // The brightest unclipped level lands at the target.
            let white = baseline.rolloff(gain);
            assert!(
                (white - BASELINE_ROLLOFF_WHITE).abs() < 1e-4,
                "{stops}: {white}"
            );
            // Continuous with slope 1 at the knee, then strictly rising with
            // a falling slope, and unbounded.
            let at = |x: f32| baseline.rolloff(x);
            let epsilon = 1e-3;
            assert!(
                (at(BASELINE_ROLLOFF_KNEE + epsilon) - BASELINE_ROLLOFF_KNEE - epsilon).abs()
                    < 1e-5
            );
            let mut previous = (at(BASELINE_ROLLOFF_KNEE), 1.0_f32);
            for step in 1..=400 {
                let x = BASELINE_ROLLOFF_KNEE + step as f32 * 0.05;
                let y = at(x);
                let slope = (y - previous.0) / 0.05;
                assert!(y > previous.0 && slope <= previous.1 + 1e-4, "at {x}");
                previous = (y, slope);
            }
            assert!(at(1_000.0) > at(100.0));
            // Hue is kept: channels scale together.
            let bright = baseline.apply_pixel([1.0, 0.5, 0.25]);
            assert!((bright[1] / bright[0] - 0.5).abs() < 1e-6);
            assert!((bright[2] / bright[0] - 0.25).abs() < 1e-6);
        }
    }
}
