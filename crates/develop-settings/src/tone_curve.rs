//! The Tone Curve section (#248): Lightroom's parametric curve and point
//! curves, stored in Lightroom's own units so a preset's numbers can be
//! typed in as they are.
//!
//! The four region amounts are registry controls (`tone_curve.highlights`,
//! `.lights`, `.darks`, `.shadows`); the splits and the point curves are
//! the section's structured values, edited on the curve itself. Rendering
//! is `image_domain::ToneCurves`.

use image_domain::{CurveChannel, MAX_CURVE_POINTS, ParametricCurve, PointCurve, ToneCurves};
use serde::{Deserialize, Serialize};

use crate::error::SettingsError;

/// A point curve's points as stored: `[input, output]` in `0..=255`,
/// whole numbers with strictly increasing inputs (see [`sanitized_points`]);
/// empty for the straight line.
pub type CurvePoints = Vec<[f32; 2]>;

/// The ends of the straight line, which an untouched point curve shows.
pub const IDENTITY_POINTS: [[f32; 2]; 2] = [[0.0, 0.0], [255.0, 255.0]];

/// The Tone Curve section. Every field is omitted while it is neutral (and
/// the section while all are), so documents without a curve keep their
/// shape and their render keys.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToneCurveAdjustments {
    /// The parametric curve's regions, `-100..=100`, 0 neutral.
    #[serde(skip_serializing_if = "is_zero")]
    pub highlights: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub lights: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub darks: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub shadows: f32,
    /// The splits between the regions, in percent of the input range:
    /// Shadows | Darks, Darks | Lights, Lights | Highlights. Lightroom's 25,
    /// 50 and 75 by default.
    #[serde(skip_serializing_if = "is_default_shadow_split")]
    pub shadow_split: f32,
    #[serde(skip_serializing_if = "is_default_midtone_split")]
    pub midtone_split: f32,
    #[serde(skip_serializing_if = "is_default_highlight_split")]
    pub highlight_split: f32,
    /// The master point curve ("RGB"), on all three channels.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub point: CurvePoints,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub red: CurvePoints,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub green: CurvePoints,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blue: CurvePoints,
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

fn is_default_shadow_split(value: &f32) -> bool {
    *value == ParametricCurve::DEFAULT_SPLITS[0]
}

fn is_default_midtone_split(value: &f32) -> bool {
    *value == ParametricCurve::DEFAULT_SPLITS[1]
}

fn is_default_highlight_split(value: &f32) -> bool {
    *value == ParametricCurve::DEFAULT_SPLITS[2]
}

impl Default for ToneCurveAdjustments {
    fn default() -> Self {
        let [shadow_split, midtone_split, highlight_split] = ParametricCurve::DEFAULT_SPLITS;
        Self {
            highlights: 0.0,
            lights: 0.0,
            darks: 0.0,
            shadows: 0.0,
            shadow_split,
            midtone_split,
            highlight_split,
            point: Vec::new(),
            red: Vec::new(),
            green: Vec::new(),
            blue: Vec::new(),
        }
    }
}

impl ToneCurveAdjustments {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The splits, in order.
    pub fn splits(&self) -> [f32; 3] {
        [self.shadow_split, self.midtone_split, self.highlight_split]
    }

    /// Sets the splits, kept in range, in order and apart
    /// ([`ParametricCurve::sanitized_splits`]), rounded to whole percent.
    pub fn set_splits(&mut self, splits: [f32; 3]) {
        [self.shadow_split, self.midtone_split, self.highlight_split] =
            ParametricCurve::sanitized_splits(splits.map(f32::round));
    }

    /// Moves one split (0 Shadows | Darks, 1 Darks | Lights, 2 Lights |
    /// Highlights), stopping at its neighbours rather than pushing them.
    pub fn set_split(&mut self, index: usize, value: f32) {
        let mut splits = self.splits();
        let Some(split) = splits.get_mut(index) else {
            return;
        };
        let gap = ParametricCurve::SPLIT_GAP;
        let low = if index == 0 {
            ParametricCurve::SPLIT_MIN
        } else {
            self.splits()[index - 1] + gap
        };
        let high = if index == 2 {
            ParametricCurve::SPLIT_MAX
        } else {
            self.splits()[index + 1] - gap
        };
        if value.is_finite() {
            *split = value.round().clamp(low, high);
        }
        self.set_splits(splits);
    }

    /// The stored points of `channel`'s point curve (empty while it is the
    /// straight line, and for the parametric curve).
    pub fn points(&self, channel: CurveChannel) -> &[[f32; 2]] {
        match channel {
            CurveChannel::Parametric => &[],
            CurveChannel::Rgb => &self.point,
            CurveChannel::Red => &self.red,
            CurveChannel::Green => &self.green,
            CurveChannel::Blue => &self.blue,
        }
    }

    /// The points the editor shows for `channel`: the stored ones, or the
    /// straight line's ends.
    pub fn shown_points(&self, channel: CurveChannel) -> Vec<[f32; 2]> {
        match self.points(channel) {
            [] => IDENTITY_POINTS.to_vec(),
            points => points.to_vec(),
        }
    }

    /// Replaces `channel`'s points with `points`, sanitised
    /// ([`sanitized_points`]). The parametric curve has none, so it is
    /// left as it is.
    pub fn set_points(
        &mut self,
        channel: CurveChannel,
        points: &[[f32; 2]],
    ) -> Result<(), SettingsError> {
        let points = sanitized_points(points)?;
        match channel {
            CurveChannel::Parametric => {}
            CurveChannel::Rgb => self.point = points,
            CurveChannel::Red => self.red = points,
            CurveChannel::Green => self.green = points,
            CurveChannel::Blue => self.blue = points,
        }
        Ok(())
    }

    /// Whether `channel`'s curve changes the picture: a region amount for
    /// the parametric curve, a point off the straight line for the others.
    pub fn is_channel_identity(&self, channel: CurveChannel) -> bool {
        let curves = self.curves();
        match curves.point_curve(channel) {
            Some(curve) => curve.is_identity(),
            None => curves.parametric.is_identity(),
        }
    }

    /// The parametric curve.
    pub fn parametric(&self) -> ParametricCurve {
        ParametricCurve {
            highlights: self.highlights,
            lights: self.lights,
            darks: self.darks,
            shadows: self.shadows,
            splits: self.splits(),
        }
    }

    /// The render-facing curves.
    pub fn curves(&self) -> ToneCurves {
        let curve = |points: &[[f32; 2]]| {
            let points: Vec<[u8; 2]> = points
                .iter()
                .map(|point| point.map(|value| value.round().clamp(0.0, 255.0) as u8))
                .collect();
            PointCurve::new(&points).unwrap_or(PointCurve::IDENTITY)
        };
        ToneCurves {
            parametric: self.parametric(),
            point: curve(&self.point),
            red: curve(&self.red),
            green: curve(&self.green),
            blue: curve(&self.blue),
        }
    }

    /// Canonicalises loaded values: the splits in order and apart, the
    /// points sanitised. The amounts are registry controls, which the
    /// document clamps.
    pub(crate) fn sanitized(mut self) -> Result<Self, SettingsError> {
        let splits = self.splits();
        if splits.iter().any(|split| !split.is_finite()) {
            return Err(SettingsError::NonFiniteValue {
                control: "tone_curve.splits",
            });
        }
        self.set_splits(splits);
        for channel in [
            CurveChannel::Rgb,
            CurveChannel::Red,
            CurveChannel::Green,
            CurveChannel::Blue,
        ] {
            let points = self.points(channel).to_vec();
            self.set_points(channel, &points)?;
        }
        Ok(self)
    }
}

/// A point curve's points made storable: rounded to whole numbers in
/// `0..=255`, in input order, the first of any with the same input kept.
/// Fewer than two points, or just the straight line's ends, are stored as
/// none. A non-finite value fails, and so do more than
/// [`MAX_CURVE_POINTS`] (dropping some would bend the curve elsewhere,
/// the white end first).
pub fn sanitized_points(points: &[[f32; 2]]) -> Result<CurvePoints, SettingsError> {
    if points.iter().flatten().any(|value| !value.is_finite()) {
        return Err(SettingsError::NonFiniteValue {
            control: "tone_curve.points",
        });
    }
    let mut points: CurvePoints = points
        .iter()
        .map(|point| point.map(|value| value.round().clamp(0.0, 255.0) + 0.0))
        .collect();
    points.sort_by(|a, b| a[0].total_cmp(&b[0]));
    points.dedup_by(|later, earlier| later[0] == earlier[0]);
    if points.len() > MAX_CURVE_POINTS {
        return Err(SettingsError::Malformed(format!(
            "a tone curve has at most {MAX_CURVE_POINTS} points, not {}",
            points.len()
        )));
    }
    if points.len() < 2 || points == IDENTITY_POINTS {
        points.clear();
    }
    Ok(points)
}

/// Reads points written as `X:Y,X:Y,…` (inputs and outputs in `0..=255`,
/// as Lightroom shows them; the command line's `--curve` and the
/// desktop's `develop.tone_curve.points`). `off` (or nothing) is the
/// straight line. `None` when a point is malformed or out of range, or
/// there is just one, or more than [`MAX_CURVE_POINTS`]. The result is not yet sanitised: see
/// [`ToneCurveAdjustments::set_points`].
pub fn parse_curve_points(text: &str) -> Option<CurvePoints> {
    let text = text.trim();
    if text.is_empty() || text == "off" {
        return Some(Vec::new());
    }
    let points: CurvePoints = text
        .split(',')
        .map(|point| {
            let (x, y) = point.split_once(':')?;
            let parse = |value: &str| {
                value
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|value| (0.0..=255.0).contains(value))
            };
            Some([parse(x)?, parse(y)?])
        })
        .collect::<Option<_>>()?;
    (2..=MAX_CURVE_POINTS)
        .contains(&points.len())
        .then_some(points)
}

/// Writes points as [`parse_curve_points`] reads them; `off` for none.
pub fn format_curve_points(points: &[[f32; 2]]) -> String {
    if points.is_empty() {
        return "off".to_owned();
    }
    points
        .iter()
        .map(|[x, y]| format!("{x}:{y}"))
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A made-up preset's curve (#248): every structured value off its
    /// default.
    pub(crate) fn preset() -> ToneCurveAdjustments {
        let mut curve = ToneCurveAdjustments {
            highlights: 0.0,
            lights: 12.0,
            darks: -10.0,
            shadows: -16.0,
            ..ToneCurveAdjustments::default()
        };
        curve.set_splits([20.0, 42.0, 72.0]);
        for (channel, points) in [
            (
                CurveChannel::Rgb,
                &[[0.0, 0.0], [34.0, 40.0], [125.0, 125.0], [255.0, 255.0]][..],
            ),
            (
                CurveChannel::Red,
                &[
                    [0.0, 0.0],
                    [44.0, 24.0],
                    [110.0, 116.0],
                    [180.0, 198.0],
                    [255.0, 255.0],
                ],
            ),
            (
                CurveChannel::Green,
                &[
                    [0.0, 0.0],
                    [44.0, 22.0],
                    [117.0, 121.0],
                    [174.0, 197.0],
                    [255.0, 255.0],
                ],
            ),
            (
                CurveChannel::Blue,
                &[
                    [0.0, 0.0],
                    [44.0, 26.0],
                    [109.0, 119.0],
                    [180.0, 202.0],
                    [255.0, 255.0],
                ],
            ),
        ] {
            curve.set_points(channel, points).expect("finite");
        }
        curve
    }

    /// Gives `curve` the preset's splits and points, keeping its amounts.
    pub(crate) fn shape_like_preset(curve: &mut ToneCurveAdjustments) {
        *curve = ToneCurveAdjustments {
            highlights: curve.highlights,
            lights: curve.lights,
            darks: curve.darks,
            shadows: curve.shadows,
            ..preset()
        };
    }

    #[test]
    fn points_are_rounded_ordered_and_bounded() {
        assert_eq!(
            sanitized_points(&[[255.0, 250.2], [36.4, 41.6], [-3.0, 300.0], [36.0, 9.0]]).unwrap(),
            vec![[0.0, 255.0], [36.0, 42.0], [255.0, 250.0]]
        );
        assert!(sanitized_points(&[[0.0, 0.0]]).unwrap().is_empty());
        assert!(sanitized_points(&IDENTITY_POINTS).unwrap().is_empty());
        assert!(sanitized_points(&[[0.0, f32::NAN], [255.0, 255.0]]).is_err());
        let many: Vec<[f32; 2]> = (0..17).map(|i| [i as f32 * 15.0, i as f32]).collect();
        assert!(
            sanitized_points(&many).is_err(),
            "17 points are refused, not cut"
        );
        assert_eq!(
            sanitized_points(&many[1..]).unwrap().len(),
            MAX_CURVE_POINTS
        );
    }

    #[test]
    fn points_read_and_write_as_x_colon_y_pairs() {
        let points = parse_curve_points(" 0:0, 34:40 ,255:255").unwrap();
        assert_eq!(points, vec![[0.0, 0.0], [36.0, 42.0], [255.0, 255.0]]);
        assert_eq!(format_curve_points(&points), "0:0,34:40,255:255");
        assert_eq!(parse_curve_points("off"), Some(Vec::new()));
        assert_eq!(format_curve_points(&[]), "off");
        for bad in ["0:0", "0:0,300:2", "0,0,255,255", "a:b,1:1", "0:0,-1:4"] {
            assert_eq!(parse_curve_points(bad), None, "{bad}");
        }
        let format = |count: usize| {
            (0..count)
                .map(|i| format!("{}:{}", i * 15, i * 15))
                .collect::<Vec<_>>()
                .join(",")
        };
        assert_eq!(parse_curve_points(&format(16)).map(|p| p.len()), Some(16));
        assert_eq!(parse_curve_points(&format(17)), None, "no silent cut");
    }

    #[test]
    fn splits_move_between_their_neighbours() {
        let mut curve = ToneCurveAdjustments::default();
        curve.set_split(1, 90.0);
        assert_eq!(curve.splits(), [25.0, 70.0, 75.0]);
        curve.set_split(0, 2.4);
        assert_eq!(curve.splits(), [5.0, 70.0, 75.0]);
        curve.set_split(2, 40.0);
        assert_eq!(curve.splits(), [5.0, 70.0, 75.0]);
        curve.set_split(2, 99.0);
        assert_eq!(curve.splits(), [5.0, 70.0, 95.0]);
        curve.set_split(7, 50.0);
        assert_eq!(curve.splits(), [5.0, 70.0, 95.0]);
    }

    #[test]
    fn the_default_is_the_identity_and_shows_the_straight_line() {
        let curve = ToneCurveAdjustments::default();
        assert!(curve.curves().is_identity());
        assert_eq!(curve.shown_points(CurveChannel::Red), IDENTITY_POINTS);
        assert!(curve.points(CurveChannel::Parametric).is_empty());
        for channel in CurveChannel::ALL {
            assert!(curve.is_channel_identity(channel));
        }
    }

    #[test]
    fn channels_render_their_own_points() {
        let mut curve = ToneCurveAdjustments::default();
        curve
            .set_points(
                CurveChannel::Green,
                &[[0.0, 0.0], [41.0, 22.0], [255.0, 255.0]],
            )
            .unwrap();
        let curves = curve.curves();
        assert_eq!(curves.green.points(), &[[0, 0], [41, 22], [255, 255]]);
        assert!(curves.red.is_identity() && curves.point.is_identity());
        assert!(!curve.is_channel_identity(CurveChannel::Green));
        curve.shadows = -20.0;
        assert!(!curve.is_channel_identity(CurveChannel::Parametric));
    }
}
