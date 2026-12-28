//! The Tone Curve (#248): a parametric curve, a point curve on all three
//! channels and a point curve per channel, on display values.
//!
//! The curves read and write the finished, encoded display pixel (sRGB code
//! values in `0..=1`): after the base tone curve, the sRGB encoding and the
//! LUT look (#81), before the post-crop vignette's Paint style and the mask
//! overlay. A curve drawn over the histogram therefore moves exactly the
//! tones the histogram shows, as Lightroom's does.
//!
//! Composition, per channel `c`: `channel_c(point(parametric(v)))`, where
//!
//! - [`ParametricCurve`] lifts or lowers four tonal regions (Shadows,
//!   Darks, Lights, Highlights) bounded by three splits. It is a monotone
//!   cubic (Fritsch and Carlson's construction with Brodlie's weighted
//!   harmonic mean of the neighbouring secants) through `(0, 0)`, one knot
//!   at the centre of each region and `(1, 1)`. A region's amount moves its
//!   knot by up to half the region's width, so at ±100 the knot reaches the
//!   region's edge and the curve stays monotone: no amount can invert
//!   tones.
//! - [`PointCurve`]s (the master "RGB" curve and the red, green and blue
//!   curves) are natural cubic splines through up to
//!   [`MAX_CURVE_POINTS`] points in Lightroom's `0..=255` units, flat
//!   beyond the first and last point and clamped to `0..=1`.
//!
//! The master curve applies to each channel alike (not hue-preserving),
//! which is what Lightroom's point curve does: a contrast curve adds
//! saturation, and a matched preset needs that.
//!
//! The renderers do not evaluate the splines per pixel: [`ToneCurves::table`]
//! samples the composed curve of each channel at [`CURVE_TABLE_SIZE`] evenly
//! spaced inputs, and [`CurveTable::apply`] interpolates linearly between
//! them, the same operations as `tiled.wgsl`'s `tone_curves`. Curves at
//! their identity ([`ToneCurves::is_identity`]) are skipped altogether, so
//! a photo without a curve renders exactly as before the Tone Curve
//! existed.

/// The most points a [`PointCurve`] holds, its two ends included.
pub const MAX_CURVE_POINTS: usize = 16;
/// The samples of a [`CurveTable`]: inputs `0, 1/256, …, 1`.
pub const CURVE_TABLE_SIZE: usize = 257;
/// The `f32`s a [`CurveTable`] occupies in a uniform buffer: four per
/// sample (red, green, blue and the master composite).
pub const CURVE_UNIFORM_LEN: usize = CURVE_TABLE_SIZE * 4;

/// A point curve in Lightroom's units: `(input, output)` code values in
/// `0..=255`, inputs strictly increasing. `Copy`, like the rest of
/// [`crate::EditParameters`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PointCurve {
    len: u8,
    points: [[u8; 2]; MAX_CURVE_POINTS],
}

impl Default for PointCurve {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl PointCurve {
    /// The straight line from black to white.
    pub const IDENTITY: Self = {
        let mut points = [[0; 2]; MAX_CURVE_POINTS];
        points[1] = [255, 255];
        Self { len: 2, points }
    };

    /// A curve through `points`, or `None` unless there are 2 to
    /// [`MAX_CURVE_POINTS`] of them with strictly increasing inputs.
    pub fn new(points: &[[u8; 2]]) -> Option<Self> {
        if !(2..=MAX_CURVE_POINTS).contains(&points.len())
            || points.windows(2).any(|pair| pair[0][0] >= pair[1][0])
        {
            return None;
        }
        let mut stored = [[0; 2]; MAX_CURVE_POINTS];
        stored[..points.len()].copy_from_slice(points);
        Some(Self {
            len: points.len() as u8,
            points: stored,
        })
    }

    pub fn points(&self) -> &[[u8; 2]] {
        &self.points[..usize::from(self.len)]
    }

    /// Whether the curve leaves every value as it is: every point on the
    /// diagonal, from black to white.
    pub fn is_identity(&self) -> bool {
        let points = self.points();
        points.iter().all(|[x, y]| x == y)
            && points[0][0] == 0
            && points[points.len() - 1][0] == 255
    }

    /// The curve's output for an input in `0..=1`.
    pub fn evaluate(&self, value: f32) -> f32 {
        Spline::through(self).evaluate(value)
    }

    /// The curve's outputs at `count` evenly spaced inputs from 0 to 1 (at
    /// least two), for drawing it.
    pub fn samples(&self, count: usize) -> Vec<f32> {
        let spline = Spline::through(self);
        evenly(count).map(|value| spline.evaluate(value)).collect()
    }
}

/// A natural cubic spline through a [`PointCurve`]'s points, in `0..=1`.
struct Spline {
    x: [f32; MAX_CURVE_POINTS],
    y: [f32; MAX_CURVE_POINTS],
    /// Second derivatives at the points; 0 at both ends (natural).
    second: [f32; MAX_CURVE_POINTS],
    len: usize,
}

impl Spline {
    fn through(curve: &PointCurve) -> Self {
        let points = curve.points();
        let len = points.len();
        let mut x = [0.0; MAX_CURVE_POINTS];
        let mut y = [0.0; MAX_CURVE_POINTS];
        for (index, [px, py]) in points.iter().enumerate() {
            x[index] = f32::from(*px) / 255.0;
            y[index] = f32::from(*py) / 255.0;
        }
        // The tridiagonal system for the interior second derivatives,
        // solved by forward elimination and back substitution.
        let mut second = [0.0_f32; MAX_CURVE_POINTS];
        let mut diagonal = [0.0_f32; MAX_CURVE_POINTS];
        let mut right = [0.0_f32; MAX_CURVE_POINTS];
        for index in 1..len.saturating_sub(1) {
            let before = x[index] - x[index - 1];
            let after = x[index + 1] - x[index];
            diagonal[index] = 2.0 * (before + after);
            right[index] =
                6.0 * ((y[index + 1] - y[index]) / after - (y[index] - y[index - 1]) / before);
            if index > 1 {
                let factor = before / diagonal[index - 1];
                diagonal[index] -= factor * before;
                right[index] -= factor * right[index - 1];
            }
        }
        for index in (1..len.saturating_sub(1)).rev() {
            let after = x[index + 1] - x[index];
            second[index] = (right[index] - after * second[index + 1]) / diagonal[index];
        }
        Self { x, y, second, len }
    }

    fn evaluate(&self, value: f32) -> f32 {
        let last = self.len - 1;
        if value <= self.x[0] {
            return self.y[0].clamp(0.0, 1.0);
        }
        if value >= self.x[last] {
            return self.y[last].clamp(0.0, 1.0);
        }
        let index = (0..last)
            .find(|&index| value < self.x[index + 1])
            .unwrap_or(last - 1);
        let width = self.x[index + 1] - self.x[index];
        let a = (self.x[index + 1] - value) / width;
        let b = 1.0 - a;
        let curved = a * self.y[index]
            + b * self.y[index + 1]
            + ((a * a * a - a) * self.second[index] + (b * b * b - b) * self.second[index + 1])
                * width
                * width
                / 6.0;
        curved.clamp(0.0, 1.0)
    }
}

/// The parametric curve: four regions' amounts (`-100..=100`, 0 neutral)
/// and the three splits between them (percent of the input range).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParametricCurve {
    pub highlights: f32,
    pub lights: f32,
    pub darks: f32,
    pub shadows: f32,
    /// Shadows | Darks, Darks | Lights and Lights | Highlights, in percent,
    /// increasing (see [`Self::sanitized_splits`]).
    pub splits: [f32; 3],
}

impl Default for ParametricCurve {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl ParametricCurve {
    pub const AMOUNT_MIN: f32 = -100.0;
    pub const AMOUNT_MAX: f32 = 100.0;
    /// Lightroom's default splits.
    pub const DEFAULT_SPLITS: [f32; 3] = [25.0, 50.0, 75.0];
    /// The splits' range and the least distance between neighbours, so no
    /// region vanishes.
    pub const SPLIT_MIN: f32 = 5.0;
    pub const SPLIT_MAX: f32 = 95.0;
    pub const SPLIT_GAP: f32 = 5.0;

    pub const IDENTITY: Self = Self {
        highlights: 0.0,
        lights: 0.0,
        darks: 0.0,
        shadows: 0.0,
        splits: Self::DEFAULT_SPLITS,
    };

    /// Whether every amount is 0: the splits alone change nothing.
    pub fn is_identity(&self) -> bool {
        [self.highlights, self.lights, self.darks, self.shadows]
            .iter()
            .all(|amount| *amount == 0.0)
    }

    /// The splits clamped into range, increasing and at least
    /// [`Self::SPLIT_GAP`] apart, moving as little as possible: each is
    /// first clamped to where it can lie at all, then the middle one
    /// between its neighbours, then the outer ones beside it.
    pub fn sanitized_splits(splits: [f32; 3]) -> [f32; 3] {
        let gap = Self::SPLIT_GAP;
        let finite = |value: f32, default: f32| if value.is_finite() { value } else { default };
        let [shadow, midtone, highlight] = [
            finite(splits[0], Self::DEFAULT_SPLITS[0]),
            finite(splits[1], Self::DEFAULT_SPLITS[1]),
            finite(splits[2], Self::DEFAULT_SPLITS[2]),
        ];
        let midtone = midtone.clamp(Self::SPLIT_MIN + gap, Self::SPLIT_MAX - gap);
        let shadow = shadow.clamp(Self::SPLIT_MIN, midtone - gap);
        let highlight = highlight.clamp(midtone + gap, Self::SPLIT_MAX);
        [shadow + 0.0, midtone + 0.0, highlight + 0.0]
    }

    /// The curve's knots: black, the four regions' centres moved by their
    /// amounts, and white.
    fn knots(&self) -> ([f32; 6], [f32; 6]) {
        let [shadow, midtone, highlight] = Self::sanitized_splits(self.splits).map(|s| s / 100.0);
        let edges = [0.0, shadow, midtone, highlight, 1.0];
        let amounts = [self.shadows, self.darks, self.lights, self.highlights]
            .map(|amount| amount.clamp(Self::AMOUNT_MIN, Self::AMOUNT_MAX) / 100.0);
        let mut x = [0.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        let mut y = [0.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        for region in 0..4 {
            let width = edges[region + 1] - edges[region];
            let centre = edges[region] + 0.5 * width;
            x[region + 1] = centre;
            y[region + 1] = centre + amounts[region] * 0.5 * width;
        }
        (x, y)
    }

    /// The curve's output for an input in `0..=1`.
    pub fn evaluate(&self, value: f32) -> f32 {
        Monotone::through(self.knots()).evaluate(value)
    }

    /// The curve's outputs at `count` evenly spaced inputs from 0 to 1.
    pub fn samples(&self, count: usize) -> Vec<f32> {
        let monotone = Monotone::through(self.knots());
        evenly(count)
            .map(|value| monotone.evaluate(value))
            .collect()
    }
}

/// A monotone cubic Hermite interpolant through six knots.
struct Monotone {
    x: [f32; 6],
    y: [f32; 6],
    slope: [f32; 6],
}

impl Monotone {
    fn through((x, y): ([f32; 6], [f32; 6])) -> Self {
        let mut secant = [0.0_f32; 5];
        for index in 0..5 {
            secant[index] = (y[index + 1] - y[index]) / (x[index + 1] - x[index]);
        }
        let mut slope = [0.0_f32; 6];
        slope[0] = secant[0];
        slope[5] = secant[4];
        for index in 1..5 {
            let (before, after) = (secant[index - 1], secant[index]);
            slope[index] = if before * after <= 0.0 {
                0.0
            } else {
                let h0 = x[index] - x[index - 1];
                let h1 = x[index + 1] - x[index];
                3.0 * (h0 + h1) / ((2.0 * h1 + h0) / before + (h1 + 2.0 * h0) / after)
            };
        }
        Self { x, y, slope }
    }

    fn evaluate(&self, value: f32) -> f32 {
        let value = value.clamp(0.0, 1.0);
        let index = (0..5)
            .find(|&index| value <= self.x[index + 1])
            .unwrap_or(4);
        let width = self.x[index + 1] - self.x[index];
        let s = (value - self.x[index]) / width;
        let (s2, s3) = (s * s, s * s * s);
        let curved = (2.0 * s3 - 3.0 * s2 + 1.0) * self.y[index]
            + (s3 - 2.0 * s2 + s) * width * self.slope[index]
            + (-2.0 * s3 + 3.0 * s2) * self.y[index + 1]
            + (s3 - s2) * width * self.slope[index + 1];
        curved.clamp(0.0, 1.0)
    }
}

fn evenly(count: usize) -> impl Iterator<Item = f32> {
    let count = count.max(2);
    (0..count).map(move |index| index as f32 / (count - 1) as f32)
}

/// Which curve the Tone Curve's editor shows and the target adjustment tool
/// moves.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CurveChannel {
    Parametric,
    /// The master point curve, on all three channels.
    Rgb,
    Red,
    Green,
    Blue,
}

impl CurveChannel {
    pub const ALL: [Self; 5] = [
        Self::Parametric,
        Self::Rgb,
        Self::Red,
        Self::Green,
        Self::Blue,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Parametric => "parametric",
            Self::Rgb => "rgb",
            Self::Red => "red",
            Self::Green => "green",
            Self::Blue => "blue",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Parametric => "Parametric",
            Self::Rgb => "RGB",
            Self::Red => "Red",
            Self::Green => "Green",
            Self::Blue => "Blue",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|channel| channel.id() == id)
    }
}

/// The photo's whole Tone Curve.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ToneCurves {
    pub parametric: ParametricCurve,
    /// The master point curve ("RGB").
    pub point: PointCurve,
    pub red: PointCurve,
    pub green: PointCurve,
    pub blue: PointCurve,
}

impl ToneCurves {
    pub const IDENTITY: Self = Self {
        parametric: ParametricCurve::IDENTITY,
        point: PointCurve::IDENTITY,
        red: PointCurve::IDENTITY,
        green: PointCurve::IDENTITY,
        blue: PointCurve::IDENTITY,
    };

    /// Whether every curve leaves values as they are, so the renderers
    /// skip the step.
    pub fn is_identity(&self) -> bool {
        self.parametric.is_identity()
            && [self.point, self.red, self.green, self.blue]
                .iter()
                .all(PointCurve::is_identity)
    }

    /// The curves, unless they are the identity.
    pub fn active(self) -> Option<Self> {
        (!self.is_identity()).then_some(self)
    }

    /// The point curve of `channel`; `None` for the parametric curve.
    pub fn point_curve(&self, channel: CurveChannel) -> Option<&PointCurve> {
        match channel {
            CurveChannel::Parametric => None,
            CurveChannel::Rgb => Some(&self.point),
            CurveChannel::Red => Some(&self.red),
            CurveChannel::Green => Some(&self.green),
            CurveChannel::Blue => Some(&self.blue),
        }
    }

    /// The master composite (the point curve after the parametric curve)
    /// for an input in `0..=1`.
    pub fn master(&self, value: f32) -> f32 {
        self.point.evaluate(self.parametric.evaluate(value))
    }

    /// The composed curves sampled for [`CurveTable::apply`] and the GPU.
    pub fn table(&self) -> CurveTable {
        let parametric = self.parametric.samples(CURVE_TABLE_SIZE);
        let point = Spline::through(&self.point);
        let channels = [
            Spline::through(&self.red),
            Spline::through(&self.green),
            Spline::through(&self.blue),
        ];
        let samples = parametric
            .into_iter()
            .map(|value| {
                let master = point.evaluate(value);
                [
                    channels[0].evaluate(master),
                    channels[1].evaluate(master),
                    channels[2].evaluate(master),
                    master,
                ]
            })
            .collect();
        CurveTable { samples }
    }
}

/// [`ToneCurves`] sampled at [`CURVE_TABLE_SIZE`] inputs: red, green, blue
/// and the master composite at each.
#[derive(Clone, Debug, PartialEq)]
pub struct CurveTable {
    samples: Vec<[f32; 4]>,
}

impl CurveTable {
    /// The samples in input order, as the GPU's uniform array takes them.
    pub fn samples(&self) -> &[[f32; 4]] {
        &self.samples
    }

    /// The curves on one encoded display pixel (`0..=1` per channel): each
    /// channel interpolated linearly in its own column. The CPU twin of
    /// `tiled.wgsl`'s `tone_curves`.
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let last = (CURVE_TABLE_SIZE - 1) as f32;
        std::array::from_fn(|channel| {
            let position = rgb[channel].clamp(0.0, 1.0) * last;
            let index = (position.floor() as usize).min(CURVE_TABLE_SIZE - 2);
            let fraction = position - index as f32;
            let low = self.samples[index][channel];
            let high = self.samples[index + 1][channel];
            low + (high - low) * fraction
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up preset (#248) using every kind of curve, as Lightroom
    /// stores it.
    fn preset() -> ToneCurves {
        ToneCurves {
            parametric: ParametricCurve {
                highlights: 0.0,
                lights: 12.0,
                darks: -10.0,
                shadows: -16.0,
                splits: [20.0, 42.0, 72.0],
            },
            point: PointCurve::new(&[[0, 0], [34, 40], [125, 125], [255, 255]]).unwrap(),
            red: PointCurve::new(&[[0, 0], [44, 24], [110, 116], [180, 198], [255, 255]]).unwrap(),
            green: PointCurve::new(&[[0, 0], [44, 22], [117, 121], [174, 197], [255, 255]])
                .unwrap(),
            blue: PointCurve::new(&[[0, 0], [44, 26], [109, 119], [180, 202], [255, 255]]).unwrap(),
        }
    }

    #[test]
    fn point_curves_validate_their_points() {
        assert!(PointCurve::new(&[[0, 0]]).is_none());
        assert!(PointCurve::new(&[[0, 0], [0, 255]]).is_none());
        assert!(PointCurve::new(&[[10, 0], [5, 255]]).is_none());
        assert!(PointCurve::new(&[[0, 0]; MAX_CURVE_POINTS + 1]).is_none());
        let many: Vec<[u8; 2]> = (0..MAX_CURVE_POINTS as u8).map(|i| [i * 16, i]).collect();
        assert_eq!(PointCurve::new(&many).unwrap().points(), &many[..]);
        assert_eq!(PointCurve::default(), PointCurve::IDENTITY);
    }

    #[test]
    fn identity_is_recognised_and_exact() {
        assert!(ToneCurves::IDENTITY.is_identity());
        assert_eq!(ToneCurves::IDENTITY.active(), None);
        let diagonal = PointCurve::new(&[[0, 0], [100, 100], [255, 255]]).unwrap();
        assert!(diagonal.is_identity());
        // A curve starting above black is not the identity: it lifts black.
        assert!(
            !PointCurve::new(&[[10, 10], [255, 255]])
                .unwrap()
                .is_identity()
        );
        // Splits alone do nothing.
        let splits = ParametricCurve {
            splits: [10.0, 30.0, 60.0],
            ..ParametricCurve::IDENTITY
        };
        assert!(splits.is_identity());
        for index in 0..=255 {
            let value = index as f32 / 255.0;
            assert!((diagonal.evaluate(value) - value).abs() < 1e-5);
            assert!((splits.evaluate(value) - value).abs() < 1e-5);
        }
    }

    #[test]
    fn point_curves_pass_through_their_points_and_are_flat_outside() {
        let curve = preset().point;
        for [x, y] in curve.points() {
            let out = curve.evaluate(f32::from(*x) / 255.0) * 255.0;
            assert!((out - f32::from(*y)).abs() < 1e-3, "{x} -> {out}, not {y}");
        }
        let inset = PointCurve::new(&[[20, 30], [200, 220]]).unwrap();
        assert!((inset.evaluate(0.0) * 255.0 - 30.0).abs() < 1e-3);
        assert!((inset.evaluate(1.0) * 255.0 - 220.0).abs() < 1e-3);
        // A steep curve overshoots and is clamped.
        let steep = PointCurve::new(&[[0, 0], [60, 250], [70, 5], [255, 255]]).unwrap();
        assert!(steep.samples(512).iter().all(|y| (0.0..=1.0).contains(y)));
    }

    #[test]
    fn parametric_regions_move_their_tones_and_never_invert() {
        let lift = |region: usize, amount: f32| {
            let mut curve = ParametricCurve::IDENTITY;
            *[
                &mut curve.shadows,
                &mut curve.darks,
                &mut curve.lights,
                &mut curve.highlights,
            ][region] = amount;
            curve
        };
        let centres = [0.125, 0.375, 0.625, 0.875];
        for (region, centre) in centres.into_iter().enumerate() {
            assert!(lift(region, 50.0).evaluate(centre) > centre + 0.05);
            assert!(lift(region, -50.0).evaluate(centre) < centre - 0.05);
        }
        for shadows in [-100.0, 0.0, 100.0] {
            for darks in [-100.0, 100.0] {
                for lights in [-100.0, 100.0] {
                    for highlights in [-100.0, 0.0, 100.0] {
                        for splits in [[25.0, 50.0, 75.0], [5.0, 10.0, 15.0], [85.0, 90.0, 95.0]] {
                            let curve = ParametricCurve {
                                shadows,
                                darks,
                                lights,
                                highlights,
                                splits,
                            };
                            let samples = curve.samples(1024);
                            assert!(samples.windows(2).all(|pair| pair[1] >= pair[0] - 1e-6));
                            assert!(samples[0].abs() < 1e-6);
                            assert!((samples[1023] - 1.0).abs() < 1e-6);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn splits_are_kept_ordered_and_apart() {
        let sanitized = ParametricCurve::sanitized_splits;
        assert_eq!(sanitized([25.0, 50.0, 75.0]), [25.0, 50.0, 75.0]);
        assert_eq!(sanitized([60.0, 50.0, 40.0]), [45.0, 50.0, 55.0]);
        assert_eq!(sanitized([0.0, 0.0, 0.0]), [5.0, 10.0, 15.0]);
        assert_eq!(sanitized([100.0, 100.0, 100.0]), [85.0, 90.0, 95.0]);
        assert_eq!(sanitized([f32::NAN, 50.0, 75.0]), [25.0, 50.0, 75.0]);
    }

    #[test]
    fn table_interpolates_the_composed_curves() {
        let curves = preset();
        let table = curves.table();
        assert_eq!(table.samples().len(), CURVE_TABLE_SIZE);
        let red = &curves.red;
        let mut worst = 0.0_f32;
        for index in 0..=1000 {
            let value = index as f32 / 1000.0;
            let master = curves.master(value);
            let exact = [
                red.evaluate(master),
                curves.green.evaluate(master),
                curves.blue.evaluate(master),
            ];
            let shown = table.apply([value; 3]);
            for channel in 0..3 {
                worst = worst.max((shown[channel] - exact[channel]).abs());
            }
        }
        // Well under one 8-bit step.
        assert!(worst < 0.25 / 255.0, "worst {worst}");
        assert_eq!(table.apply([-1.0, 2.0, 0.0])[1], table.samples()[256][1]);
    }

    #[test]
    fn the_preset_crushes_shadows_and_lifts_highlights() {
        let table = preset().table();
        // The preset's point curves lift deep shadows on the master but
        // crush them per channel: 44 → 22–26.
        let shadow = table.apply([44.0 / 255.0; 3]).map(|v| v * 255.0);
        assert!(
            shadow.iter().all(|v| (15.0..35.0).contains(v)),
            "{shadow:?}"
        );
        let highlight = table.apply([180.0 / 255.0; 3]).map(|v| v * 255.0);
        assert!(highlight.iter().all(|v| *v > 185.0), "{highlight:?}");
    }

    #[test]
    fn channels_round_trip_their_ids() {
        for channel in CurveChannel::ALL {
            assert_eq!(CurveChannel::from_id(channel.id()), Some(channel));
        }
        assert_eq!(CurveChannel::from_id("luma"), None);
        let curves = preset();
        assert_eq!(curves.point_curve(CurveChannel::Parametric), None);
        assert_eq!(curves.point_curve(CurveChannel::Green), Some(&curves.green));
    }
}
