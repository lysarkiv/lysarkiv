//! Lateral chromatic aberration correction from the RAF's embedded profile
//! (#167, process 12).
//!
//! **The profile.** `ChromaticAberrationParams` (FujiIFD `0xF00F`) is a
//! signed-rational array `[scale, r_1..r_n, red_1..red_n, blue_1..blue_n]`
//! with the same radius convention as the other lens profiles
//! (`scale × n` pixels is radius 1, the half-diagonal of the recorded
//! frame): `n = 10` at radii 0.1..1.0 on the X-Trans cameras reviewed,
//! `n = 8` at radii `√(k/8)` on the GFX 50R. A value `v` is that channel's
//! radial magnification relative to green, as a fraction: the lens images a
//! point that green records at radius `ρ` from the centre at `ρ · (1 + v)`
//! in red (or blue). Reviewed values are below 0.1 % (about 3 px at the
//! corner of a 24 Mpx frame); manual lenses record all zeros.
//!
//! That reading was derived clean-room. On each reviewed file the red,
//! green and blue sensor planes were interpolated each from its own samples
//! only, and at strong edges near the corners the position of each
//! channel's step was measured along the radius. The red and blue edges are
//! off green's in the direction the profile records and, on the XF10's
//! Bayer files, by its size (+1.1 and −0.6 px at the corners of one, +1.3 and
//! −0.9 px of the other), and correcting the mosaic by the profile leaves
//! under 0.2 px. On the X-Pro2's X-Trans files with the XF18 the edges sit
//! at about 0.65 of what the profile records (0.6 to 0.8 by edge position
//! and by a least-squares fit of the profile's shape), and the camera's own
//! JPEG of those shots matches a correction by 0.65 of it, not by all of
//! it, so an X-Trans mosaic is corrected by [`X_TRANS_GAIN`] of the profile.
//! The GFX 50R's and the X-Pro2 fixture's profiles move edges by under
//! 0.5 px, within the measurement's noise (see `docs/technical-direction.md`).
//!
//! **The correction.** It is applied to the CFA mosaic, before any
//! demosaic: green samples are untouched, and each red or blue sample at
//! sensor position `p` is moved by the change in that channel's local level
//! between `p` and `q = c + (p − c) · (1 + g · v(|p − c| / D))`, where `c`
//! is the developed frame's centre, `D` its half-diagonal and `g` 1 on a
//! Bayer mosaic and [`X_TRANS_GAIN`] on an X-Trans one:
//!
//! `S'(p) = S(p) + K(q) − K(p)`,
//!
//! `K(x)` being the Gaussian-weighted (σ = [`KERNEL_SIGMA`] px) mean of the
//! channel's own samples within [`KERNEL_RADIUS`] px of `x`, clipped to the
//! interpolation rectangle. Where the channel is smooth `K(q) − K(p)` is
//! zero and the sample's own detail is kept; across an edge it moves the
//! edge by `q − p`. `v` is interpolated linearly in `r` between samples,
//! held below the first and beyond the last. The camera's own interpolation
//! is unknown.
//!
//! Correcting the mosaic rather than developed RGB (the framing warp's slot)
//! is a measured choice: our demosaics guide red and blue by green's high
//! frequencies, so a post-demosaic per-channel shift moves green's detail
//! along with red's and leaves fringes of the opposite sign (half to all of
//! the original, by the same alignment fit). Because the corrected mosaic
//! replaces the decoded one, whole-frame develops, regions, tiles, binned
//! levels and auto white balance all read the same samples and stay exact
//! with one another.

use std::num::NonZeroUsize;
use std::ops::RangeInclusive;
use std::sync::atomic::AtomicBool;

use image_domain::{Dimensions, ProcessVersion};
use rawler::rawimage::RawImageData;

use crate::decoder::CameraRaw;
use crate::developer::{DevelopError, is_xtrans};
use crate::lens::EmbeddedLensData;
use crate::mosaic::SensorRect;

/// The Gaussian kernel's standard deviation, in sensor pixels.
pub const KERNEL_SIGMA: f64 = 1.0;
/// The kernel's reach on each side, in sensor pixels.
pub const KERNEL_RADIUS: usize = 3;
/// Magnification beyond this fraction either way is treated as malformed
/// data (reviewed profiles stay below 0.001).
const MAX_MAGNIFICATION: f64 = 0.01;
/// The reference radius must be within this factor of the developed frame's
/// half-diagonal, or the profile is not applied (as for the other profiles).
const MAX_REFERENCE_MISMATCH: f64 = 1.25;
const MAX_WORKERS: usize = 8;
/// The share of the recorded magnification applied to an X-Trans mosaic.
/// Measured (see the module docs): on the X-Pro2's XF18 files the lateral
/// shift in the RAW, and the camera's own JPEG, show about 0.65 of what
/// the profile records, while on the XF10's Bayer files the full profile
/// lands on green.
pub const X_TRANS_GAIN: f64 = 0.65;
/// The fewest rows corrected per batch (see [`LateralShift::apply`]).
const MIN_BATCH_ROWS: usize = 128;

/// A lateral chromatic aberration profile: red's and blue's radial
/// magnification relative to green at normalised radii, where radius 1 is
/// [`Self::reference_radius`] pixels from the frame centre.
#[derive(Clone, Debug, PartialEq)]
pub struct ChromaticProfile {
    reference_radius: f64,
    radii: Box<[f64]>,
    red: Box<[f64]>,
    blue: Box<[f64]>,
}

impl ChromaticProfile {
    /// A profile from the file's `[scale, r_1..r_n, red_1..red_n,
    /// blue_1..blue_n]` layout: the reference radius is `scale × n` pixels.
    /// `None` unless the scale is positive, there are at least two samples,
    /// every value is finite and the radii rise strictly within `0..=1`.
    pub fn new(scale: f64, radii: &[f64], red: &[f64], blue: &[f64]) -> Option<Self> {
        let valid = scale.is_finite()
            && scale > 0.0
            && radii.len() >= 2
            && radii.len() == red.len()
            && radii.len() == blue.len()
            && red.iter().chain(blue).all(|value| value.is_finite())
            && radii
                .iter()
                .all(|radius| (0.0..=1.0 + 1e-6).contains(radius))
            && radii.windows(2).all(|pair| pair[0] < pair[1]);
        valid.then(|| Self {
            reference_radius: scale * radii.len() as f64,
            radii: radii.into(),
            red: red.into(),
            blue: blue.into(),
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

    /// Red's magnification relative to green at each of [`Self::radii`].
    pub fn red(&self) -> &[f64] {
        &self.red
    }

    /// Blue's magnification relative to green at each of [`Self::radii`].
    pub fn blue(&self) -> &[f64] {
        &self.blue
    }
}

/// Whether the as-shot development corrects lateral chromatic aberration
/// (#167).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChromaticCorrection {
    /// No correction: the development of processes 1 to 11, and of later
    /// processes with Profile corrections off.
    Off,
    /// The file's embedded profile, where it has a usable one; otherwise
    /// none. The development of [`ProcessVersion::V12`] and later.
    Embedded,
}

impl Default for ChromaticCorrection {
    fn default() -> Self {
        Self::LATEST
    }
}

impl ChromaticCorrection {
    /// The correction of [`ProcessVersion::LATEST`].
    pub const LATEST: Self = Self::for_process(ProcessVersion::LATEST);

    /// The chromatic aberration correction a photo's process version
    /// develops with, before the photo's Profile corrections setting.
    pub const fn for_process(process: ProcessVersion) -> Self {
        if process.corrects_lateral_chromatic_aberration() {
            Self::Embedded
        } else {
            Self::Off
        }
    }

    /// The correction this applies to a `frame`-sized developed frame with
    /// `lens` data, or `None` when it applies none.
    pub(crate) fn model(self, lens: &EmbeddedLensData, frame: Dimensions) -> Option<LateralShift> {
        match self {
            Self::Off => None,
            Self::Embedded => LateralShift::new(lens.chromatic.as_ref()?, frame),
        }
    }
}

/// A chromatic aberration profile bound to a developed frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LateralShift {
    inverse_half_diagonal: f64,
    radii: Box<[f64]>,
    /// Red's then blue's magnification at each radius.
    tables: [Box<[f64]>; 2],
}

impl LateralShift {
    /// `None` for a profile that corrects nothing (all 0, as manual lenses
    /// record), has values outside ±[`MAX_MAGNIFICATION`], or whose
    /// reference radius does not match `frame`'s half-diagonal.
    pub(crate) fn new(profile: &ChromaticProfile, frame: Dimensions) -> Option<Self> {
        let values = || profile.red().iter().chain(profile.blue());
        if values().any(|value| !(-MAX_MAGNIFICATION..=MAX_MAGNIFICATION).contains(value))
            || values().all(|&value| value == 0.0)
        {
            return None;
        }
        let half_diagonal = 0.5 * f64::from(frame.width()).hypot(f64::from(frame.height()));
        let mismatch = profile.reference_radius() / half_diagonal;
        if !(1.0 / MAX_REFERENCE_MISMATCH..=MAX_REFERENCE_MISMATCH).contains(&mismatch) {
            return None;
        }
        Some(Self {
            inverse_half_diagonal: half_diagonal.recip(),
            radii: profile.radii().into(),
            tables: [profile.red().into(), profile.blue().into()],
        })
    }

    /// The magnification of colour `channel` (0 red, 2 blue) at normalised
    /// radius `r`.
    fn magnification(&self, channel: usize, r: f64) -> f64 {
        let table = &self.tables[channel / 2];
        let radii = &self.radii;
        if r <= radii[0] {
            return table[0];
        }
        for index in 1..radii.len() {
            if r <= radii[index] {
                let t = (r - radii[index - 1]) / (radii[index] - radii[index - 1]);
                return table[index - 1] + t * (table[index] - table[index - 1]);
            }
        }
        table[table.len() - 1]
    }

    /// Corrects `camera`'s mosaic in place (see the module docs).
    ///
    /// Rows are corrected in batches of at least [`Self::reach`] rows, each
    /// into its own buffer from the uncorrected samples, and a batch is
    /// written back once the next one is corrected: no later batch reads its
    /// rows. The work therefore needs two batches of memory, not a second
    /// mosaic.
    pub(crate) fn apply(
        &self,
        camera: &mut CameraRaw,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), DevelopError> {
        let mosaic = camera.cfa_mosaic()?;
        let (width, height) = (mosaic.width(), mosaic.height());
        let developed = mosaic.developed_rect();
        let frame = mosaic.interpolation_rect();
        if !frame.fits_in(width, height) || frame.width == 0 || frame.height == 0 {
            return Err(DevelopError::Development(format!(
                "interpolation rectangle {frame:?} is outside a {width}x{height} mosaic"
            )));
        }
        let (pattern_width, pattern_height) = mosaic.pattern_size();
        let pattern: Vec<u8> = (0..pattern_height)
            .flat_map(|y| (0..pattern_width).map(move |x| (x, y)))
            .map(|(x, y)| mosaic.color_at(x, y) as u8)
            .collect();
        let centre = (
            developed.x as f64 + 0.5 * (developed.width as f64 - 1.0),
            developed.y as f64 + 0.5 * (developed.height as f64 - 1.0),
        );
        let gain = if is_xtrans(camera) { X_TRANS_GAIN } else { 1.0 };
        let RawImageData::Integer(data) = &mut camera.raw.data else {
            return Err(DevelopError::Development(
                "CFA mosaic is not integer sample data".into(),
            ));
        };
        if data.len() < width * height {
            return Err(DevelopError::Development(format!(
                "{} samples cannot hold a {width}x{height} mosaic",
                data.len()
            )));
        }
        let plane = Plane {
            samples: &[],
            width,
            frame,
            pattern: &pattern,
            pattern_width,
            pattern_height,
            centre,
            gain,
            site_weights: site_weights(),
            tap_weights: tap_weights(),
        };
        let batch = self.reach(frame, centre).max(MIN_BATCH_ROWS);
        if !self.correct_in_place(data, &plane, batch, cancel) {
            // Half corrected: the caller drops the frame.
            return Err(DevelopError::Cancelled);
        }
        camera.chromatic_corrected = true;
        Ok(())
    }

    /// Corrects `data`, laid out as `layout` describes (its `samples` are
    /// ignored), in batches of `batch` rows, which must be at least
    /// [`Self::reach`]. Returns `false`, with `data` partly corrected, when
    /// `cancel` was set before a batch.
    fn correct_in_place(
        &self,
        data: &mut [u16],
        layout: &Plane,
        batch: usize,
        cancel: Option<&AtomicBool>,
    ) -> bool {
        let (width, frame) = (layout.width, layout.frame);
        let workers = std::thread::available_parallelism()
            .map_or(1, NonZeroUsize::get)
            .min(MAX_WORKERS);
        let span = frame.x..frame.x + frame.width;
        let end = frame.y + frame.height;
        let (mut pending, mut spare): (Option<(usize, Vec<u16>)>, Vec<u16>) = (None, Vec::new());
        let mut y = frame.y;
        while y < end {
            if crate::decoder::cancelled(cancel) {
                return false;
            }
            let rows = batch.min(end - y);
            let mut corrected = std::mem::take(&mut spare);
            corrected.clear();
            for row in y..y + rows {
                corrected.extend_from_slice(&data[row * width..][span.clone()]);
            }
            let plane = Plane {
                samples: data,
                ..*layout
            };
            let per_worker = rows.div_ceil(workers) * frame.width;
            std::thread::scope(|scope| {
                for (index, chunk) in corrected.chunks_mut(per_worker).enumerate() {
                    let plane = &plane;
                    let first = y + index * (per_worker / frame.width);
                    scope.spawn(move || {
                        for (offset, row) in chunk.chunks_mut(frame.width).enumerate() {
                            plane.correct_row(self, first + offset, row);
                        }
                    });
                }
            });
            if let Some((first, done)) = pending.take() {
                write_rows(data, width, &span, first, &done);
                spare = done;
            }
            pending = Some((y, corrected));
            y += rows;
        }
        if let Some((first, done)) = pending {
            write_rows(data, width, &span, first, &done);
        }
        true
    }

    /// How many rows away from a corrected sample the correction reads: the
    /// largest shift `|q − p|` within `frame`, rounded up, plus the
    /// kernel's reach and a row for rounding `q`.
    fn reach(&self, frame: SensorRect, centre: (f64, f64)) -> usize {
        let largest = self
            .tables
            .iter()
            .flat_map(|table| table.iter())
            .fold(0.0_f64, |largest, value| largest.max(value.abs()));
        let corner = |edge: usize| (edge as f64 - centre.0).abs();
        let dx = corner(frame.x).max(corner(frame.x + frame.width - 1));
        let row = |edge: usize| (edge as f64 - centre.1).abs();
        let dy = row(frame.y).max(row(frame.y + frame.height - 1));
        (largest * dx.hypot(dy)).ceil() as usize + KERNEL_RADIUS + 2
    }
}

/// Writes corrected `rows` (each `span` wide) back from sensor row `first`.
fn write_rows(
    data: &mut [u16],
    width: usize,
    span: &std::ops::Range<usize>,
    first: usize,
    rows: &[u16],
) {
    for (offset, row) in rows.chunks(span.len()).enumerate() {
        data[(first + offset) * width..][span.clone()].copy_from_slice(row);
    }
}

/// The uncorrected mosaic, read while a batch of corrected rows is written.
#[derive(Clone, Copy)]
struct Plane<'a> {
    samples: &'a [u16],
    width: usize,
    frame: SensorRect,
    pattern: &'a [u8],
    pattern_width: usize,
    pattern_height: usize,
    centre: (f64, f64),
    /// The share of the profile's magnification applied.
    gain: f64,
    site_weights: [f64; TAPS],
    tap_weights: [f64; TAPS],
}

impl Plane<'_> {
    #[inline]
    fn color_at(&self, x: usize, y: usize) -> usize {
        usize::from(
            self.pattern[(y % self.pattern_height) * self.pattern_width + x % self.pattern_width],
        )
    }

    /// Corrects the red and blue samples of sensor row `y` within the
    /// interpolation rectangle; `row` holds that span of the row.
    fn correct_row(&self, shift: &LateralShift, y: usize, row: &mut [u16]) {
        let frame = self.frame;
        let dy = y as f64 - self.centre.1;
        let (left, right) = (frame.x as f64, (frame.x + frame.width - 1) as f64);
        let (top, bottom) = (frame.y as f64, (frame.y + frame.height - 1) as f64);
        for x in frame.x..frame.x + frame.width {
            let channel = self.color_at(x, y);
            if channel == 1 {
                continue;
            }
            let dx = x as f64 - self.centre.0;
            let r = dx.hypot(dy) * shift.inverse_half_diagonal;
            let scale = 1.0 + self.gain * shift.magnification(channel, r);
            let qx = (self.centre.0 + dx * scale).clamp(left, right);
            let qy = (self.centre.1 + dy * scale).clamp(top, bottom);
            let (Some(at_q), Some(at_p)) =
                (self.level(channel, qx, qy), self.site_level(channel, x, y))
            else {
                continue;
            };
            let sample = &mut row[x - frame.x];
            let value = f64::from(*sample) + at_q - at_p;
            *sample = value.round().clamp(0.0, f64::from(u16::MAX)) as u16;
        }
    }

    /// `K(x, y)`: the Gaussian-weighted mean of `channel`'s samples near
    /// `(x, y)`, or `None` when there are none.
    fn level(&self, channel: usize, x: f64, y: f64) -> Option<f64> {
        let (cx, cy) = (x.round() as isize, y.round() as isize);
        let columns = self.taps(cx, self.frame.x, self.frame.width);
        let rows = self.taps(cy, self.frame.y, self.frame.height);
        let column_weights = self.axis_weights(*columns.start(), x);
        let row_weights = self.axis_weights(*rows.start(), y);
        self.weighted_mean(channel, columns, &column_weights, rows, &row_weights)
    }

    /// The kernel's weights at taps `first, first + 1, …` around `centre`,
    /// up to a common factor, which the normalised mean cancels: with
    /// `d = first − centre`, `G(d + k) = G(d) · e^(−dk/σ²) · G(k)`, so one
    /// exponential serves every tap.
    fn axis_weights(&self, first: usize, centre: f64) -> [f64; TAPS] {
        let step = (-(first as f64 - centre) / (KERNEL_SIGMA * KERNEL_SIGMA)).exp();
        let mut factor = 1.0;
        std::array::from_fn(|tap| {
            let weight = factor * self.tap_weights[tap];
            factor *= step;
            weight
        })
    }

    /// [`Self::level`] at the sample site `(x, y)`, whose weights are the
    /// precomputed [`Self::site_weights`].
    fn site_level(&self, channel: usize, x: usize, y: usize) -> Option<f64> {
        let (columns, rows) = (
            self.taps(x as isize, self.frame.x, self.frame.width),
            self.taps(y as isize, self.frame.y, self.frame.height),
        );
        let reach = KERNEL_RADIUS as isize;
        let from =
            |start: usize, centre: usize| (start as isize - centre as isize + reach) as usize;
        let column_weights = &self.site_weights[from(*columns.start(), x)..];
        let row_weights = &self.site_weights[from(*rows.start(), y)..];
        self.weighted_mean(channel, columns, column_weights, rows, row_weights)
    }

    /// The kernel's taps around `centre` along one axis, within
    /// `start..start + length`.
    fn taps(&self, centre: isize, start: usize, length: usize) -> RangeInclusive<usize> {
        let reach = KERNEL_RADIUS as isize;
        let first = (centre - reach).max(start as isize) as usize;
        let last = (centre + reach).min((start + length - 1) as isize) as usize;
        first..=last
    }

    fn weighted_mean(
        &self,
        channel: usize,
        columns: RangeInclusive<usize>,
        column_weights: &[f64],
        rows: RangeInclusive<usize>,
        row_weights: &[f64],
    ) -> Option<f64> {
        let first_phase = columns.start() % self.pattern_width;
        let (mut sum, mut total) = (0.0, 0.0);
        for (sy, row_weight) in rows.zip(row_weights) {
            let samples = &self.samples[sy * self.width..][columns.clone()];
            let colours = &self.pattern[(sy % self.pattern_height) * self.pattern_width..]
                [..self.pattern_width];
            let (mut row_sum, mut row_total) = (0.0, 0.0);
            let mut phase = first_phase;
            for (sample, column) in samples.iter().zip(column_weights) {
                if usize::from(colours[phase]) == channel {
                    row_sum += column * f64::from(*sample);
                    row_total += column;
                }
                phase += 1;
                if phase == self.pattern_width {
                    phase = 0;
                }
            }
            sum += row_weight * row_sum;
            total += row_weight * row_total;
        }
        (total > 0.0).then(|| sum / total)
    }
}

/// The kernel's taps along one axis.
const TAPS: usize = 2 * KERNEL_RADIUS + 1;

/// The kernel's weight at `offset` sensor pixels.
fn gaussian(offset: f64) -> f64 {
    (-offset * offset / (2.0 * KERNEL_SIGMA * KERNEL_SIGMA)).exp()
}

/// The kernel's weights at whole-pixel offsets `-KERNEL_RADIUS..=KERNEL_RADIUS`.
fn site_weights() -> [f64; TAPS] {
    std::array::from_fn(|index| gaussian(index as f64 - KERNEL_RADIUS as f64))
}

/// The kernel's weights at whole-pixel offsets `0..TAPS`.
fn tap_weights() -> [f64; TAPS] {
    std::array::from_fn(|index| gaussian(index as f64))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(red: f64, blue: f64) -> ChromaticProfile {
        ChromaticProfile::new(1802.75, &[0.5, 1.0], &[red, red], &[blue, blue]).unwrap()
    }

    #[test]
    fn profiles_need_rising_radii_and_matching_rows() {
        assert!(ChromaticProfile::new(1.0, &[0.5], &[0.0], &[0.0]).is_none());
        assert!(ChromaticProfile::new(1.0, &[0.5, 0.4], &[0.0; 2], &[0.0; 2]).is_none());
        assert!(ChromaticProfile::new(1.0, &[0.5, 1.0], &[0.0; 2], &[0.0]).is_none());
        assert!(ChromaticProfile::new(0.0, &[0.5, 1.0], &[0.0; 2], &[0.0; 2]).is_none());
        assert!(ChromaticProfile::new(1.0, &[0.5, 1.0], &[f64::NAN, 0.0], &[0.0; 2]).is_none());
        let good = ChromaticProfile::new(2.0, &[0.5, 1.0], &[1e-4, 2e-4], &[-1e-4, 0.0]).unwrap();
        assert_eq!(good.reference_radius(), 4.0);
        assert_eq!(good.red(), &[1e-4, 2e-4]);
        assert_eq!(good.blue(), &[-1e-4, 0.0]);
    }

    #[test]
    fn zero_implausible_and_mismatched_profiles_correct_nothing() {
        let frame = Dimensions::new(6000, 4000).unwrap();
        assert!(LateralShift::new(&profile(0.0, 0.0), frame).is_none());
        assert!(LateralShift::new(&profile(0.02, 0.0), frame).is_none());
        assert!(LateralShift::new(&profile(5e-4, 0.0), frame).is_some());
        let small = Dimensions::new(3000, 2000).unwrap();
        assert!(LateralShift::new(&profile(5e-4, 0.0), small).is_none());
        let lens = EmbeddedLensData {
            chromatic: Some(profile(5e-4, -5e-4)),
            ..EmbeddedLensData::default()
        };
        assert!(ChromaticCorrection::Off.model(&lens, frame).is_none());
        assert!(ChromaticCorrection::Embedded.model(&lens, frame).is_some());
    }

    #[test]
    fn axis_weights_are_the_kernel_up_to_a_common_factor() {
        let plane = Plane {
            samples: &[],
            width: 16,
            frame: SensorRect {
                x: 0,
                y: 0,
                width: 16,
                height: 16,
            },
            pattern: &[0, 1, 1, 2],
            pattern_width: 2,
            pattern_height: 2,
            centre: (7.5, 7.5),
            gain: 1.0,
            site_weights: site_weights(),
            tap_weights: tap_weights(),
        };
        for centre in [3.49_f64, 5.3, 6.5, 7.0, 8.71] {
            let first = centre.round() as usize - KERNEL_RADIUS;
            let weights = plane.axis_weights(first, centre);
            let factor = weights[0] / gaussian(first as f64 - centre);
            for (tap, weight) in weights.iter().enumerate() {
                let expected = factor * gaussian((first + tap) as f64 - centre);
                assert!(
                    (weight - expected).abs() <= 1e-12 * expected,
                    "{centre} {tap}"
                );
            }
        }
    }

    #[test]
    fn magnification_is_linear_in_r_and_held_outside_the_samples() {
        let profile = ChromaticProfile::new(
            1.0,
            &[0.2, 0.6, 1.0],
            &[1e-4, 3e-4, 1e-4],
            &[0.0, -2e-4, 0.0],
        )
        .unwrap();
        let frame = Dimensions::new(3, 4).unwrap();
        let shift = LateralShift::new(&profile, frame).unwrap();
        assert_eq!(shift.magnification(0, 0.0), 1e-4);
        assert!((shift.magnification(0, 0.4) - 2e-4).abs() < 1e-12);
        assert!((shift.magnification(2, 0.8) + 1e-4).abs() < 1e-12);
        assert_eq!(shift.magnification(2, 1.5), 0.0);
    }

    /// A red edge recorded 5 % further from the centre than green's is
    /// moved back onto it: on an RGGB mosaic with a soft vertical edge at
    /// `x = 50` in green and `x ≈ 50.9` in red, the corrected red row
    /// crosses half height within 0.25 px of 50 (from 0.9 px before).
    #[test]
    fn a_magnified_red_edge_is_moved_onto_green() {
        const SIZE: usize = 64;
        let centre = 0.5 * (SIZE as f64 - 1.0);
        let red_edge = centre + (50.0 - centre) * 1.05;
        let samples: Vec<u16> = (0..SIZE * SIZE)
            .map(|index| {
                let (x, y) = (index % SIZE, index / SIZE);
                let edge = if x % 2 == 0 && y % 2 == 0 {
                    red_edge
                } else {
                    50.0
                };
                (1000.0 + 2000.0 / (1.0 + (-(x as f64 - edge) / 0.8).exp())).round() as u16
            })
            .collect();
        let plane = Plane {
            samples: &samples,
            width: SIZE,
            frame: SensorRect {
                x: 0,
                y: 0,
                width: SIZE,
                height: SIZE,
            },
            pattern: &[0, 1, 1, 2],
            pattern_width: 2,
            pattern_height: 2,
            centre: (centre, centre),
            gain: 1.0,
            site_weights: site_weights(),
            tap_weights: tap_weights(),
        };
        let shift = LateralShift {
            inverse_half_diagonal: (centre * std::f64::consts::SQRT_2).recip(),
            radii: [0.5, 1.0].into(),
            tables: [[0.05, 0.05].into(), [0.0, 0.0].into()],
        };
        let y = 32;
        let mut row = samples[y * SIZE..(y + 1) * SIZE].to_vec();
        plane.correct_row(&shift, y, &mut row);
        let crossing = |row: &[u16], parity: usize| {
            (40 + parity..SIZE - 2)
                .step_by(2)
                .find_map(|x| {
                    let (a, b) = (f64::from(row[x]), f64::from(row[x + 2]));
                    (a < 2000.0 && b >= 2000.0).then(|| x as f64 + 2.0 * (2000.0 - a) / (b - a))
                })
                .expect("an edge")
        };
        let original = &samples[y * SIZE..(y + 1) * SIZE];
        assert!((crossing(original, 1) - 50.0).abs() < 0.05);
        assert!((crossing(original, 0) - 50.0).abs() > 0.85);
        assert!((crossing(&row, 0) - 50.0).abs() < 0.25, "{row:?}");
        // Green samples are untouched.
        for x in (1..SIZE).step_by(2) {
            assert_eq!(row[x], original[x]);
        }
    }

    /// Correcting in place, batch by batch, gives what correcting every row
    /// from an untouched copy gives, with batches as short as the reach.
    #[test]
    fn batches_correct_in_place_as_from_a_copy() {
        const WIDTH: usize = 72;
        const HEIGHT: usize = 160;
        let samples: Vec<u16> = (0..WIDTH * HEIGHT)
            .map(|index| {
                let (x, y) = ((index % WIDTH) as f64, (index / WIDTH) as f64);
                let ring = (x - 30.0).hypot(y - 70.0);
                (900.0 + 1500.0 * (ring / 6.0).sin().abs() + 7.0 * ((x * y) % 11.0)) as u16
            })
            .collect();
        let frame = SensorRect {
            x: 3,
            y: 5,
            width: 64,
            height: 150,
        };
        let centre = (
            frame.x as f64 + 0.5 * (frame.width as f64 - 1.0),
            frame.y as f64 + 0.5 * (frame.height as f64 - 1.0),
        );
        let layout = Plane {
            samples: &samples,
            width: WIDTH,
            frame,
            pattern: &[0, 1, 1, 2],
            pattern_width: 2,
            pattern_height: 2,
            centre,
            gain: 1.0,
            site_weights: site_weights(),
            tap_weights: tap_weights(),
        };
        let shift = LateralShift {
            inverse_half_diagonal: (0.5 * 64.0_f64.hypot(150.0)).recip(),
            radii: [0.5, 1.0].into(),
            tables: [[0.02, 0.06].into(), [-0.03, -0.05].into()],
        };
        let reach = shift.reach(frame, centre);
        assert!(reach < frame.height / 8, "several batches: {reach}");
        let mut expected = samples.clone();
        for y in frame.y..frame.y + frame.height {
            let span = y * WIDTH + frame.x..y * WIDTH + frame.x + frame.width;
            layout.correct_row(&shift, y, &mut expected[span]);
        }
        assert_ne!(expected, samples);
        for batch in [reach, reach + 7, frame.height] {
            let mut data = samples.clone();
            assert!(shift.correct_in_place(&mut data, &layout, batch, None));
            assert!(data == expected, "batches of {batch} rows");
        }
        // Cancelled (#234): it stops before the next batch.
        let cancel = AtomicBool::new(true);
        let mut data = samples.clone();
        assert!(!shift.correct_in_place(&mut data, &layout, reach, Some(&cancel)));
        assert!(data == samples, "cancelled before the first batch");
    }

    #[test]
    fn only_process_twelve_and_later_correct() {
        for process in ProcessVersion::ALL {
            assert_eq!(
                ChromaticCorrection::for_process(process) == ChromaticCorrection::Embedded,
                process >= ProcessVersion::V12
            );
        }
        assert_eq!(ChromaticCorrection::LATEST, ChromaticCorrection::Embedded);
    }
}
