//! Output sharpening (#300): Sharpen for Screen, run on the finished 8-bit
//! render (sRGB or Display P3) at its output size, just before JPEG encoding, so a
//! downsized export (a 2000-pixel long edge for the web) does not look soft
//! and the same setting looks alike at any size.
//!
//! An unsharp mask on luma only: `Y' = 0.2126 R' + 0.7152 G' + 0.0722 B'`
//! of the encoded values, blurred by a variance-matched Gaussian of the
//! radius in output pixels ([`image_domain::gaussian_taps`]). The detail
//! `Y' − blur` is held back where it is under the threshold (none at or
//! under it, all of it from twice it, a ramp between), scaled by the
//! amount, and the sharpened luma is clamped to its 3 × 3 neighbourhood's
//! range widened by [`OVERSHOOT_LEVELS`], so edges gain contrast without a
//! halo. The same change is added to R', G' and B', which leaves the
//! colour differences (Cb, Cr) alone: colour edges do not fringe.
//!
//! The image is sharpened in bands of rows on the render's strip workers.
//! Each band reads its rows and the blur's reach around them (clamped at
//! the image's edges, never at the band's) from the unsharpened render and
//! writes only its own rows, so any band split gives the same bytes as one
//! whole-frame pass.

use std::fmt;
use std::sync::Mutex;

use image_domain::gaussian_taps;

use crate::render::{RenderControl, RenderError, RenderStep, run_strips};

/// How far a sharpened pixel's luma may go past the lightest or darkest of
/// its 3 × 3 neighbours, in 8-bit levels: enough to crisp an edge, too
/// little for a visible halo.
pub const OVERSHOOT_LEVELS: f32 = 6.0;

/// Output rows per band.
const BAND_ROWS: usize = 128;

/// Rec. 709 luma weights.
const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// One output sharpening's Amount, Radius and Threshold: whole percents,
/// tenths of an output pixel and whole 8-bit levels, so they read and
/// write exactly in settings files.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SharpenParams {
    amount: u8,
    radius_tenths: u8,
    threshold: u8,
}

impl SharpenParams {
    /// The largest Amount, in percent.
    pub const MAX_AMOUNT: u8 = 150;
    /// The smallest and largest Radius, in tenths of an output pixel.
    pub const MIN_RADIUS_TENTHS: u8 = 3;
    pub const MAX_RADIUS_TENTHS: u8 = 20;
    /// The largest Threshold, in 8-bit levels.
    pub const MAX_THRESHOLD: u8 = 20;

    /// `amount` percent (0–150), a radius of `radius_tenths` tenths of a
    /// pixel (3–20, 0.3–2.0 px) and `threshold` levels (0–20).
    pub const fn new(amount: u8, radius_tenths: u8, threshold: u8) -> Option<Self> {
        if amount <= Self::MAX_AMOUNT
            && radius_tenths >= Self::MIN_RADIUS_TENTHS
            && radius_tenths <= Self::MAX_RADIUS_TENTHS
            && threshold <= Self::MAX_THRESHOLD
        {
            Some(Self {
                amount,
                radius_tenths,
                threshold,
            })
        } else {
            None
        }
    }

    /// From a typed or stored Amount, Radius in pixels and Threshold: the
    /// radius to the nearest tenth, the others to whole numbers; `None`
    /// outside the ranges.
    pub fn from_values(amount: f64, radius: f64, threshold: f64) -> Option<Self> {
        let whole = |value: f64, max: u8| {
            let rounded = value.round();
            (value.is_finite() && (0.0..=f64::from(max)).contains(&rounded))
                .then_some(rounded as u8)
        };
        let tenths = (radius * 10.0).round();
        let tenths = (radius.is_finite()
            && (f64::from(Self::MIN_RADIUS_TENTHS)..=f64::from(Self::MAX_RADIUS_TENTHS))
                .contains(&tenths))
        .then_some(tenths as u8)?;
        Self::new(
            whole(amount, Self::MAX_AMOUNT)?,
            tenths,
            whole(threshold, Self::MAX_THRESHOLD)?,
        )
    }

    /// Percent, 0–150.
    pub const fn amount(self) -> u8 {
        self.amount
    }

    /// Output pixels, 0.3–2.0.
    pub fn radius(self) -> f64 {
        f64::from(self.radius_tenths) / 10.0
    }

    pub const fn radius_tenths(self) -> u8 {
        self.radius_tenths
    }

    /// 8-bit levels, 0–20.
    pub const fn threshold(self) -> u8 {
        self.threshold
    }
}

/// Low, Standard, High, or the photographer's own values.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum SharpenLevel {
    Low,
    #[default]
    Standard,
    High,
    Custom(SharpenParams),
}

impl SharpenLevel {
    /// The fixed levels, in the dialog's order.
    pub const PRESETS: [Self; 3] = [Self::Low, Self::Standard, Self::High];

    /// The level's Amount, Radius and Threshold. The fixed levels' values
    /// are documented in the user guide; Custom starts from them.
    pub const fn params(self) -> SharpenParams {
        match self {
            Self::Low => SharpenParams {
                amount: 40,
                radius_tenths: 6,
                threshold: 2,
            },
            Self::Standard => SharpenParams {
                amount: 70,
                radius_tenths: 7,
                threshold: 2,
            },
            Self::High => SharpenParams {
                amount: 110,
                radius_tenths: 8,
                threshold: 2,
            },
            Self::Custom(params) => params,
        }
    }

    /// `low`, `standard`, `high` or `custom`, as stored.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Standard => "standard",
            Self::High => "high",
            Self::Custom(_) => "custom",
        }
    }

    /// "Low", "Standard", "High" or "Custom".
    pub const fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Standard => "Standard",
            Self::High => "High",
            Self::Custom(_) => "Custom",
        }
    }

    /// A fixed level by its stored name (`custom` needs its values).
    pub fn preset(name: &str) -> Option<Self> {
        Self::PRESETS
            .into_iter()
            .find(|level| level.as_str() == name.trim())
    }
}

/// What the export is sharpened for. Print (Matte, Glossy) can follow as
/// more targets with the same operator.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum SharpenFor {
    #[default]
    Off,
    Screen,
}

impl SharpenFor {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Screen => "screen",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "off" => Some(Self::Off),
            "screen" => Some(Self::Screen),
            _ => None,
        }
    }
}

/// An export's output sharpening. Off keeps its level, so turning it on
/// again restores the choice.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct OutputSharpening {
    pub target: SharpenFor,
    pub level: SharpenLevel,
}

impl OutputSharpening {
    /// No sharpening: the export is the render, byte for byte.
    pub const OFF: Self = Self {
        target: SharpenFor::Off,
        level: SharpenLevel::Standard,
    };

    pub const fn screen(level: SharpenLevel) -> Self {
        Self {
            target: SharpenFor::Screen,
            level,
        }
    }

    /// What to sharpen with, or `None` when off.
    pub const fn active(self) -> Option<SharpenParams> {
        match self.target {
            SharpenFor::Off => None,
            SharpenFor::Screen => Some(self.level.params()),
        }
    }
}

impl fmt::Display for OutputSharpening {
    /// "Sharpen for Screen (Standard)", "Sharpen for Screen (Custom 80%,
    /// 0.8 px, 3)" or "No output sharpening".
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.target, self.level) {
            (SharpenFor::Off, _) => formatter.write_str("No output sharpening"),
            (SharpenFor::Screen, SharpenLevel::Custom(params)) => write!(
                formatter,
                "Sharpen for Screen (Custom {}%, {:.1} px, {})",
                params.amount(),
                params.radius(),
                params.threshold()
            ),
            (SharpenFor::Screen, level) => {
                write!(formatter, "Sharpen for Screen ({})", level.label())
            }
        }
    }
}

/// `rgb` (tightly packed 8-bit RGB rows of `width`) sharpened with
/// `params` on `control`'s workers.
pub fn sharpen_rgb8(
    rgb: &[u8],
    width: u32,
    params: SharpenParams,
    control: &RenderControl<'_>,
) -> Result<Vec<u8>, RenderError> {
    sharpen_in_bands(rgb, width as usize, params, BAND_ROWS, control)
}

/// [`sharpen_rgb8`] in bands of `band_rows` rows.
fn sharpen_in_bands(
    rgb: &[u8],
    width: usize,
    params: SharpenParams,
    band_rows: usize,
    control: &RenderControl<'_>,
) -> Result<Vec<u8>, RenderError> {
    if width == 0 || rgb.is_empty() {
        return Ok(rgb.to_vec());
    }
    let height = rgb.len() / (width * 3);
    let kernel = Kernel::new(params);
    let band_rows = band_rows.max(1);
    let bands = height.div_ceil(band_rows);
    let target = Mutex::new(rgb.to_vec());
    run_strips(bands, control, RenderStep::Sharpening, |band| {
        let top = band * band_rows;
        let rows = band_rows.min(height - top);
        let sharpened = kernel.band(rgb, width, height, top, rows);
        let mut target = target.lock().map_err(|_| RenderError::WorkerPanicked)?;
        target[top * width * 3..][..sharpened.len()].copy_from_slice(&sharpened);
        Ok(())
    })?;
    target.into_inner().map_err(|_| RenderError::WorkerPanicked)
}

/// The operator for one set of parameters.
struct Kernel {
    taps: Vec<f32>,
    /// The blur's reach in pixels.
    reach: usize,
    amount: f32,
    threshold: f32,
}

impl Kernel {
    fn new(params: SharpenParams) -> Self {
        let (taps, radius) = gaussian_taps(params.radius());
        let reach = radius as usize;
        Self {
            taps: taps[..=reach].to_vec(),
            reach,
            amount: f32::from(params.amount()) / 100.0,
            threshold: f32::from(params.threshold()),
        }
    }

    /// How much of `detail` sharpens: none at or under the threshold, all
    /// from twice it.
    fn kept(&self, detail: f32) -> f32 {
        if self.threshold == 0.0 {
            return detail;
        }
        let weight = ((detail.abs() - self.threshold) / self.threshold).clamp(0.0, 1.0);
        detail * weight
    }

    /// Output rows `top..top + rows` of the `width × height` image `rgb`,
    /// sharpened.
    fn band(&self, rgb: &[u8], width: usize, height: usize, top: usize, rows: usize) -> Vec<u8> {
        // The rows read: the band, the blur's reach and the 3 × 3 window's
        // row around it, within the image.
        let margin = self.reach.max(1);
        let first = top.saturating_sub(margin);
        let last = (top + rows + margin).min(height);
        let luma: Vec<Vec<f32>> = (first..last)
            .map(|y| {
                rgb[y * width * 3..][..width * 3]
                    .chunks_exact(3)
                    .map(|pixel| {
                        LUMA[0] * f32::from(pixel[0])
                            + LUMA[1] * f32::from(pixel[1])
                            + LUMA[2] * f32::from(pixel[2])
                    })
                    .collect()
            })
            .collect();
        let row = |y: usize| &luma[y - first];
        let clamp_x = |x: isize| x.clamp(0, width as isize - 1) as usize;
        let clamp_y = |y: isize| y.clamp(0, height as isize - 1) as usize;
        let reach = self.reach as isize;
        // The horizontal pass of every row read.
        let across: Vec<Vec<f32>> = luma
            .iter()
            .map(|line| {
                (0..width as isize)
                    .map(|x| {
                        let mut sum = self.taps[0] * line[x as usize];
                        for k in 1..=reach {
                            sum += self.taps[k as usize]
                                * (line[clamp_x(x - k)] + line[clamp_x(x + k)]);
                        }
                        sum
                    })
                    .collect()
            })
            .collect();
        let across_row = |y: usize| &across[y - first];

        let mut out = rgb[top * width * 3..][..rows * width * 3].to_vec();
        for y in top..top + rows {
            let centre = row(y);
            let (above, below) = (row(clamp_y(y as isize - 1)), row(clamp_y(y as isize + 1)));
            for x in 0..width {
                let mut blurred = self.taps[0] * across_row(y)[x];
                for k in 1..=reach {
                    blurred += self.taps[k as usize]
                        * (across_row(clamp_y(y as isize - k))[x]
                            + across_row(clamp_y(y as isize + k))[x]);
                }
                let luma = centre[x];
                let detail = self.kept(luma - blurred);
                if detail == 0.0 {
                    continue;
                }
                let (left, right) = (clamp_x(x as isize - 1), clamp_x(x as isize + 1));
                let (mut low, mut high) = (luma, luma);
                for line in [above, centre, below] {
                    for value in [line[left], line[x], line[right]] {
                        low = low.min(value);
                        high = high.max(value);
                    }
                }
                let sharpened = (luma + self.amount * detail)
                    .clamp(low - OVERSHOOT_LEVELS, high + OVERSHOOT_LEVELS);
                let change = sharpened - luma;
                let pixel = &mut out[((y - top) * width + x) * 3..][..3];
                for channel in pixel {
                    *channel = (f32::from(*channel) + change).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use super::*;

    /// A deterministic test image: a soft diagonal edge, a fine grating
    /// and a coloured patch.
    fn scene(width: usize, height: usize) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            for x in 0..width {
                let edge = if x + y / 2 < width / 2 { 60.0 } else { 190.0 };
                let grating = if (x / 2 + y / 3) % 2 == 0 {
                    12.0
                } else {
                    -12.0
                };
                let value = |offset: f32| (edge + grating + offset).clamp(0.0, 255.0) as u8;
                if x > width * 3 / 4 && y > height / 2 {
                    rgb.extend([value(40.0), value(-30.0), value(-50.0)]);
                } else {
                    rgb.extend([value(0.0), value(0.0), value(0.0)]);
                }
            }
        }
        rgb
    }

    fn workers(count: usize) -> RenderControl<'static> {
        RenderControl {
            workers: NonZeroUsize::new(count),
            ..RenderControl::default()
        }
    }

    #[test]
    fn a_band_split_equals_one_whole_frame_pass() {
        let (width, height) = (53, 41);
        let rgb = scene(width, height);
        for level in [
            SharpenLevel::Low,
            SharpenLevel::Standard,
            SharpenLevel::High,
            SharpenLevel::Custom(SharpenParams::new(150, 20, 0).expect("params")),
            SharpenLevel::Custom(SharpenParams::new(100, 3, 5).expect("params")),
        ] {
            let params = level.params();
            let whole = sharpen_in_bands(&rgb, width, params, height, &workers(1)).expect("whole");
            assert_ne!(whole, rgb, "{level:?} sharpens");
            for band_rows in [1, 2, 3, 5, 7, 16, 40] {
                let split =
                    sharpen_in_bands(&rgb, width, params, band_rows, &workers(3)).expect("split");
                assert!(split == whole, "{level:?} in bands of {band_rows}");
            }
        }
    }

    /// A 100 % crop of the K10D fixture's 2000-pixel render (the ruler, two
    /// patches and the card's grey), 80 × 60 RGB.
    const CROP: &[u8] = include_bytes!("testdata/k10d-2000px-80x60.rgb");

    fn fnv1a(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    #[test]
    fn each_level_is_pinned_on_a_fixture_crop() {
        assert_eq!(CROP.len(), 80 * 60 * 3);
        let mut changes = Vec::new();
        let mut hashes = Vec::new();
        for level in SharpenLevel::PRESETS {
            let out = sharpen_in_bands(CROP, 80, level.params(), BAND_ROWS, &workers(2))
                .expect("sharpen");
            changes.push(
                out.iter()
                    .zip(CROP)
                    .map(|(a, b)| u64::from(a.abs_diff(*b)))
                    .sum::<u64>(),
            );
            hashes.push(fnv1a(&out));
        }
        assert_eq!(
            hashes,
            [
                0x40ba_7880_c6c0_862b,
                0xf156_d32d_48a4_0443,
                0x32ff_dcac_17aa_9507
            ],
            "Low, Standard, High ({changes:?})"
        );
        assert!(
            changes[0] < changes[1] && changes[1] < changes[2],
            "{changes:?}"
        );
        assert_eq!(
            [
                SharpenLevel::Low,
                SharpenLevel::Standard,
                SharpenLevel::High
            ]
            .map(|level| {
                let params = level.params();
                (params.amount(), params.radius_tenths(), params.threshold())
            }),
            [(40, 6, 2), (70, 7, 2), (110, 8, 2)],
            "the documented values"
        );
    }

    #[test]
    fn the_threshold_leaves_a_flat_noisy_patch_alone() {
        let (width, height) = (40, 40);
        // ±1.5 levels of noise around a mid grey, e.g. a clear sky.
        let mut state = 0x2545_f491_u32;
        let rgb: Vec<u8> = (0..width * height)
            .flat_map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let noise = (state % 4) as u8;
                [118 + noise, 128 + noise, 140 + noise]
            })
            .collect();
        let with = |threshold| {
            let params = SharpenParams::new(150, 10, threshold).expect("params");
            sharpen_in_bands(&rgb, width, params, BAND_ROWS, &workers(2)).expect("sharpen")
        };
        assert_ne!(with(0), rgb, "without a threshold the noise is sharpened");
        assert!(with(4) == rgb, "a threshold of 4 levels leaves it alone");
        assert!(
            SharpenLevel::PRESETS
                .iter()
                .all(|level| level.params().threshold() > 0),
            "every fixed level has a threshold"
        );
    }

    #[test]
    fn a_step_gains_contrast_within_the_overshoot_limit_and_keeps_its_colour() {
        let (width, height) = (24, 4);
        let rgb: Vec<u8> = (0..height)
            .flat_map(|_| {
                (0..width).flat_map(|x| {
                    if x < width / 2 {
                        [40, 90, 60]
                    } else {
                        [160, 210, 180]
                    }
                })
            })
            .collect();
        let params = SharpenLevel::High.params();
        let out = sharpen_in_bands(&rgb, width, params, BAND_ROWS, &workers(1)).expect("sharpen");
        let at = |x: usize| &out[(width + x) * 3..][..3];
        let (dark, light) = (at(width / 2 - 1), at(width / 2));
        assert!(dark[1] < 90 && light[1] > 210, "{dark:?} {light:?}");
        assert!(
            f32::from(90 - dark[1]) <= OVERSHOOT_LEVELS + 0.5
                && f32::from(light[1] - 210) <= OVERSHOOT_LEVELS + 0.5,
            "no halo past the limit: {dark:?} {light:?}"
        );
        for pixel in [dark, light] {
            let differences = [
                i16::from(pixel[0]) - i16::from(pixel[1]),
                i16::from(pixel[2]) - i16::from(pixel[1]),
            ];
            assert!(
                (differences[0] + 50).abs() <= 1 && (differences[1] + 30).abs() <= 1,
                "luma only: {pixel:?}"
            );
        }
        assert_eq!(at(0), [40, 90, 60], "far from the edge nothing changes");
    }

    #[test]
    fn params_read_values_and_levels_read_names() {
        let custom = SharpenParams::from_values(80.0, 0.75, 3.0).expect("in range");
        assert_eq!(
            (custom.amount(), custom.radius_tenths(), custom.threshold()),
            (80, 8, 3)
        );
        for (amount, radius, threshold) in [
            (151.0, 1.0, 0.0),
            (-1.0, 1.0, 0.0),
            (50.0, 0.2, 0.0),
            (50.0, 2.1, 0.0),
            (50.0, 1.0, 21.0),
            (f64::NAN, 1.0, 0.0),
        ] {
            assert_eq!(
                SharpenParams::from_values(amount, radius, threshold),
                None,
                "{amount} {radius} {threshold}"
            );
        }
        for level in SharpenLevel::PRESETS {
            assert_eq!(SharpenLevel::preset(level.as_str()), Some(level));
        }
        assert_eq!(SharpenLevel::preset("custom"), None);
        assert_eq!(SharpenLevel::preset("extra"), None);
        assert_eq!(
            OutputSharpening::screen(SharpenLevel::Standard).to_string(),
            "Sharpen for Screen (Standard)"
        );
        assert_eq!(
            OutputSharpening::screen(SharpenLevel::Custom(custom)).to_string(),
            "Sharpen for Screen (Custom 80%, 0.8 px, 3)"
        );
        assert_eq!(OutputSharpening::OFF.active(), None);
        assert_eq!(OutputSharpening::default(), OutputSharpening::OFF);
    }
}
