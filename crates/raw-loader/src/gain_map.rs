//! A DNG `ProfileGainTableMap` (#284): the local tone mapping Apple ProRAW
//! records. Written from Adobe's DNG specification 1.7.1.0 (the
//! `ProfileGainTableMap` and `ProfileGainTableMap2` tags) and checked
//! against the order of operations of the DNG SDK's reference renderer.
//!
//! The map is a grid of tables over the image area. At each pixel the
//! table is looked up by a weight computed from the pixel's linear ProPhoto
//! RGB (`MapInputWeights`: red, green, blue, minimum and maximum), and the
//! gain found, interpolated over the grid and the table, scales all three
//! channels alike. The specification places the step after
//! `BaselineExposure`; the develop applies the baseline later, so here the
//! weight is scaled by `2^BaselineExposure` instead, as the SDK's renderer
//! does. Where a map applies, the baseline is then a plain gain like the
//! SDK's ([`crate::BaselineExposure::without_rolloff`]): the map has
//! already compressed the highlights the baseline lifts, and the roll-off
//! on top of it left Apple's highlights about a third of a stop low.
//!
//! The image area is the DNG's active area: the map's normalized
//! coordinates `(0, 0)`–`(1, 1)` span it, and a pixel's position is its
//! centre. The developed frame is the default crop inside it, so a bound
//! map ([`GainMapStage`]) offsets developed-frame positions by the crop's
//! origin.

use std::fmt;
use std::sync::Arc;

use image_domain::{ProcessVersion, WORKING_TO_PROPHOTO};

use crate::decoder::CameraRaw;
use crate::details::tiff::{Ifd, Tiff};
use crate::mosaic::SensorRect;
use crate::region::PixelRect;

const NEW_SUBFILE_TYPE: u16 = 0x00fe;
const SUB_IFDS: u16 = 0x014a;
/// `ProfileGainTableMap`, in the raw image's IFD (DNG 1.6).
const PROFILE_GAIN_TABLE_MAP: u16 = 0xcd2d;
/// `ProfileGainTableMap2`, in IFD0 (DNG 1.7); preferred over the first.
const PROFILE_GAIN_TABLE_MAP_2: u16 = 0xcd40;

/// The most grid points on either axis, and the most table points.
const MAX_POINTS: u32 = 4096;
/// The most gains a map may hold (16 MB of `f32`).
const MAX_GAINS: usize = 4 << 20;

/// A parsed `ProfileGainTableMap` or `ProfileGainTableMap2`.
#[derive(Clone, PartialEq)]
pub struct GainTableMap {
    points_v: usize,
    points_h: usize,
    spacing_v: f64,
    spacing_h: f64,
    origin_v: f64,
    origin_h: f64,
    table_points: usize,
    /// `MapInputWeights`: red, green, blue, minimum and maximum.
    weights: [f32; 5],
    gamma: f32,
    /// `[row][column][table point]`, row-major.
    gains: Vec<f32>,
}

impl fmt::Debug for GainTableMap {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GainTableMap")
            .field("points", &(self.points_v, self.points_h))
            .field("table_points", &self.table_points)
            .field("weights", &self.weights)
            .field("gamma", &self.gamma)
            .finish_non_exhaustive()
    }
}

/// The raw image's IFD: IFD0 when it is the full-resolution image (as in
/// ProRAW), else the first such SubIFD.
pub(crate) fn raw_image_ifd(ifd0: Ifd<'_>) -> Option<Ifd<'_>> {
    let is_raw = |ifd: &Ifd<'_>| {
        ifd.entry(NEW_SUBFILE_TYPE)
            .and_then(|entry| entry.int(0))
            .is_none_or(|kind| kind == 0)
    };
    if is_raw(&ifd0) {
        Some(ifd0)
    } else {
        ifd0.sub_ifds(SUB_IFDS).find(is_raw)
    }
}

impl GainTableMap {
    /// The map's rows, columns and table points per position.
    pub fn points(&self) -> (usize, usize, usize) {
        (self.points_v, self.points_h, self.table_points)
    }

    /// The map a DNG records: `ProfileGainTableMap2` in IFD0, else
    /// `ProfileGainTableMap` in the raw image's IFD (IFD0 when it is the
    /// full-resolution image, as in ProRAW, else the first such SubIFD).
    /// `None` without one, or when it is malformed.
    pub(crate) fn read(file: &[u8]) -> Option<Self> {
        let tiff = Tiff::parse(file)?;
        let ifd0 = tiff.first_ifd()?;
        if let Some(entry) = ifd0.entry(PROFILE_GAIN_TABLE_MAP_2) {
            return Self::parse(entry.as_tiff(), entry.data.len(), true);
        }
        let entry = raw_image_ifd(ifd0)?.entry(PROFILE_GAIN_TABLE_MAP)?;
        Self::parse(entry.as_tiff(), entry.data.len(), false)
    }

    /// Parses the tag's value (`len` bytes, in the file's byte order);
    /// `version_2` reads `ProfileGainTableMap2`'s data type, gamma and gain
    /// range.
    fn parse(data: Tiff<'_>, len: usize, version_2: bool) -> Option<Self> {
        let u32_at = |at: usize| data.u32_at(at);
        let f32_at = |at: usize| u32_at(at).map(f32::from_bits);
        let f64_at = |at: usize| data.u64_at(at).map(f64::from_bits);
        let points_v = u32_at(0)?;
        let points_h = u32_at(4)?;
        let mut spacing_v = f64_at(8)?;
        let mut spacing_h = f64_at(16)?;
        let mut origin_v = f64_at(24)?;
        let mut origin_h = f64_at(32)?;
        let table_points = u32_at(40)?;
        let weights: [f32; 5] = [
            f32_at(44)?,
            f32_at(48)?,
            f32_at(52)?,
            f32_at(56)?,
            f32_at(60)?,
        ];
        let (data_type, gamma, gain_min, gain_max, mut at) = if version_2 {
            (u32_at(64)?, f32_at(68)?, f32_at(72)?, f32_at(76)?, 80)
        } else {
            (3, 1.0, 1.0, 1.0, 64_usize)
        };
        if points_v == 1 {
            spacing_v = 1.0;
            origin_v = 0.0;
        }
        if points_h == 1 {
            spacing_h = 1.0;
            origin_h = 0.0;
        }
        let in_range = |points: u32| (1..=MAX_POINTS).contains(&points);
        if !(in_range(points_v) && in_range(points_h) && in_range(table_points))
            || !(spacing_v.is_finite() && spacing_v > 0.0)
            || !(spacing_h.is_finite() && spacing_h > 0.0)
            || !origin_v.is_finite()
            || !origin_h.is_finite()
            || weights.iter().any(|weight| !weight.is_finite())
            || !(gamma.is_finite() && gamma > 0.0)
            || !(gain_min.is_finite() && gain_max.is_finite())
        {
            return None;
        }
        let count = (points_v as usize)
            .checked_mul(points_h as usize)?
            .checked_mul(table_points as usize)?;
        let size = match data_type {
            0 => 1,
            1 | 2 => 2,
            3 => 4,
            _ => return None,
        };
        if count > MAX_GAINS || at.checked_add(count.checked_mul(size)?)? > len {
            return None;
        }
        let mut gains = Vec::with_capacity(count);
        for _ in 0..count {
            let gain = match data_type {
                0 => gain_min + f32::from(data.byte_at(at)?) / 255.0 * (gain_max - gain_min),
                1 => gain_min + f32::from(data.u16_at(at)?) / 65535.0 * (gain_max - gain_min),
                2 => half_to_f32(data.u16_at(at)?),
                _ => f32_at(at)?,
            };
            if !(gain.is_finite() && gain >= 0.0) {
                return None;
            }
            gains.push(gain);
            at += size;
        }
        Some(Self {
            points_v: points_v as usize,
            points_h: points_h as usize,
            spacing_v,
            spacing_h,
            origin_v,
            origin_h,
            table_points: table_points as usize,
            weights,
            gamma,
            gains,
        })
    }

    /// The map's input weight for linear ProPhoto RGB `rgb`, before the
    /// exposure scaling.
    fn weight(&self, rgb: [f32; 3]) -> f32 {
        let [r, g, b] = rgb;
        let [w_r, w_g, w_b, w_min, w_max] = self.weights;
        w_r * r + w_g * g + w_b * b + w_min * r.min(g).min(b) + w_max * r.max(g).max(b)
    }

    /// The gain at image-area position `(u, v)` (normalized, `0..=1` over
    /// the area) for `weight` (after the exposure scaling).
    fn gain(&self, u: f64, v: f64, weight: f32) -> f32 {
        let axis = |position: f64, origin: f64, spacing: f64, points: usize| {
            let last = points - 1;
            let mapped = ((position - origin) / spacing).clamp(0.0, last as f64);
            let low = mapped as usize;
            (low, (low + 1).min(last), (mapped - low as f64) as f32)
        };
        let (x0, x1, xf) = axis(u, self.origin_h, self.spacing_h, self.points_h);
        let (y0, y1, yf) = axis(v, self.origin_v, self.spacing_v, self.points_v);
        let mut weight = if weight.is_nan() {
            0.0
        } else {
            weight.clamp(0.0, 1.0)
        };
        if self.gamma != 1.0 {
            weight = weight.powf(self.gamma);
        }
        let last = self.table_points - 1;
        let scaled = weight * self.table_points as f32;
        let w0 = (scaled as usize).min(last);
        let w1 = (w0 + 1).min(last);
        let wf = scaled - w0 as f32;
        let entry = |row: usize, column: usize| {
            let base = (row * self.points_h + column) * self.table_points;
            lerp(self.gains[base + w0], self.gains[base + w1], wf)
        };
        let top = lerp(entry(y0, x0), entry(y0, x1), xf);
        let bottom = lerp(entry(y1, x0), entry(y1, x1), xf);
        lerp(top, bottom, yf)
    }
}

fn lerp(from: f32, to: f32, fraction: f32) -> f32 {
    from + (to - from) * fraction
}

/// An IEEE 754 half-precision value.
fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    match exponent {
        0 => sign * mantissa * 2.0_f32.powi(-24),
        31 if mantissa == 0.0 => sign * f32::INFINITY,
        31 => f32::NAN,
        _ => sign * (1.0 + mantissa / 1024.0) * 2.0_f32.powi(exponent - 15),
    }
}

/// Whether the as-shot development applies a LinearRaw DNG's
/// [`GainTableMap`] (#284).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GainTableMapping {
    /// The map is ignored (process 13 and earlier).
    Off,
    /// The file's map is applied (process 14).
    #[default]
    Embedded,
}

impl GainTableMapping {
    /// The mapping of [`ProcessVersion::LATEST`].
    pub const LATEST: Self = Self::for_process(ProcessVersion::LATEST);

    /// The mapping a photo's process version develops with.
    pub const fn for_process(process: ProcessVersion) -> Self {
        if process.applies_dng_rendering() {
            Self::Embedded
        } else {
            Self::Off
        }
    }

    /// The map this mapping applies to `camera`'s developed frame
    /// (`developed`, in sensor coordinates), or `None` when it applies
    /// none: the mapping is off, or `camera` is not a LinearRaw frame with
    /// a map.
    pub(crate) fn stage(self, camera: &CameraRaw, developed: SensorRect) -> Option<GainMapStage> {
        if self == Self::Off || !camera.is_linear() {
            return None;
        }
        let metadata = camera.metadata();
        let map = metadata.gain_table_map.clone()?;
        let raw = &camera.raw;
        let area = raw.active_area.map_or(
            SensorRect {
                x: 0,
                y: 0,
                width: raw.width,
                height: raw.height,
            },
            |area| SensorRect {
                x: area.x(),
                y: area.y(),
                width: area.width(),
                height: area.height(),
            },
        );
        if area.width == 0 || area.height == 0 || developed.x < area.x || developed.y < area.y {
            return None;
        }
        Some(GainMapStage {
            map,
            offset: ((developed.x - area.x) as f64, (developed.y - area.y) as f64),
            area: (area.width as f64, area.height as f64),
            weight_gain: 2.0_f32.powf(metadata.baseline_exposure.unwrap_or(0.0)),
        })
    }
}

/// A [`GainTableMap`] bound to a developed frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GainMapStage {
    map: Arc<GainTableMap>,
    /// The developed frame's origin in the image area, in pixels.
    offset: (f64, f64),
    /// The image area's size in pixels.
    area: (f64, f64),
    /// `2^BaselineExposure`: the weight's exposure scaling.
    weight_gain: f32,
}

impl GainMapStage {
    /// `pixel` (working RGB) at developed-frame position `(x, y)` (pixel
    /// `(i, j)`'s centre is `(i + 0.5, j + 0.5)`) scaled by the map's gain.
    pub(crate) fn apply_pixel(&self, x: f64, y: f64, pixel: [f32; 3]) -> [f32; 3] {
        let prophoto = WORKING_TO_PROPHOTO
            .map(|row| row[0] * pixel[0] + row[1] * pixel[1] + row[2] * pixel[2]);
        let weight = self.map.weight(prophoto) * self.weight_gain;
        let gain = self.map.gain(
            (x + self.offset.0) / self.area.0,
            (y + self.offset.1) / self.area.1,
            weight,
        );
        pixel.map(|channel| channel * gain)
    }

    /// Applies the map to `pixels` (row-major, `region` in developed-frame
    /// pixels), each at its own centre.
    pub(crate) fn apply(&self, pixels: &mut [[f32; 3]], region: PixelRect) {
        let width = region.width as usize;
        for (row, line) in pixels.chunks_exact_mut(width).enumerate() {
            let y = f64::from(region.y) + row as f64 + 0.5;
            for (column, pixel) in line.iter_mut().enumerate() {
                *pixel = self.apply_pixel(f64::from(region.x) + column as f64 + 0.5, y, *pixel);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::details::tiff::build::Writer;

    /// A version 1 map's bytes, big-endian as Apple writes them.
    fn map_bytes(
        points: (u32, u32),
        spacing: (f64, f64),
        origin: (f64, f64),
        table_points: u32,
        weights: [f32; 5],
        gains: &[f32],
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(points.0.to_be_bytes());
        bytes.extend(points.1.to_be_bytes());
        for value in [spacing.0, spacing.1, origin.0, origin.1] {
            bytes.extend(value.to_be_bytes());
        }
        bytes.extend(table_points.to_be_bytes());
        for weight in weights {
            bytes.extend(weight.to_be_bytes());
        }
        for gain in gains {
            bytes.extend(gain.to_be_bytes());
        }
        bytes
    }

    fn parse_v1(bytes: &[u8]) -> Option<GainTableMap> {
        GainTableMap::parse(Tiff::with_order(bytes, false), bytes.len(), false)
    }

    /// One grid point whose table rises linearly from 4 to 1 over the
    /// weight: the maximum channel.
    fn flat_map() -> GainTableMap {
        parse_v1(&map_bytes(
            (1, 1),
            (0.5, 0.5),
            (0.25, 0.25),
            4,
            [0.0, 0.0, 0.0, 0.0, 1.0],
            &[4.0, 3.0, 2.0, 1.0],
        ))
        .expect("map")
    }

    #[test]
    fn parses_a_version_one_map_and_resets_a_single_point_axis() {
        let map = flat_map();
        assert_eq!((map.points_v, map.points_h, map.table_points), (1, 1, 4));
        assert_eq!((map.spacing_v, map.origin_v), (1.0, 0.0));
        assert_eq!(map.gains, [4.0, 3.0, 2.0, 1.0]);
    }

    #[test]
    fn the_weight_indexes_the_table_as_the_reference_does() {
        let map = flat_map();
        // weight · N: 0 → entry 0; 0.125 → halfway from entry 0 to 1;
        // 1 → the last entry.
        assert_eq!(map.gain(0.5, 0.5, 0.0), 4.0);
        assert_eq!(map.gain(0.5, 0.5, 0.125), 3.5);
        assert_eq!(map.gain(0.5, 0.5, 0.5), 2.0);
        assert_eq!(map.gain(0.5, 0.5, 1.0), 1.0);
        // Clamped, and NaN reads as 0.
        assert_eq!(map.gain(0.5, 0.5, 7.0), 1.0);
        assert_eq!(map.gain(0.5, 0.5, -1.0), 4.0);
        assert_eq!(map.gain(0.5, 0.5, f32::NAN), 4.0);
    }

    #[test]
    fn interpolates_over_the_grid_and_clamps_outside_it() {
        // 2 × 2 points at u, v = 0.25 and 0.75, one table point each.
        let map = parse_v1(&map_bytes(
            (2, 2),
            (0.5, 0.5),
            (0.25, 0.25),
            1,
            [1.0, 0.0, 0.0, 0.0, 0.0],
            &[1.0, 2.0, 3.0, 4.0],
        ))
        .expect("map");
        assert_eq!(map.gain(0.25, 0.25, 0.3), 1.0);
        assert_eq!(map.gain(0.75, 0.25, 0.3), 2.0);
        assert_eq!(map.gain(0.25, 0.75, 0.3), 3.0);
        assert_eq!(map.gain(0.5, 0.5, 0.3), 2.5);
        assert_eq!(map.gain(0.0, 0.0, 0.3), 1.0);
        assert_eq!(map.gain(1.0, 1.0, 0.3), 4.0);
    }

    #[test]
    fn version_two_reads_integer_and_half_gains_and_gamma() {
        let mut bytes = map_bytes((1, 1), (1.0, 1.0), (0.0, 0.0), 2, [0.0; 5], &[]);
        bytes.extend(1_u32.to_be_bytes());
        bytes.extend(2.0_f32.to_be_bytes());
        bytes.extend(1.0_f32.to_be_bytes());
        bytes.extend(3.0_f32.to_be_bytes());
        bytes.extend(0_u16.to_be_bytes());
        bytes.extend(65535_u16.to_be_bytes());
        let map =
            GainTableMap::parse(Tiff::with_order(&bytes, false), bytes.len(), true).expect("map");
        assert_eq!(map.gains, [1.0, 3.0]);
        assert_eq!(map.gamma, 2.0);
        // weight 0.5 → 0.25 after gamma → scaled 0.5: halfway.
        assert_eq!(map.gain(0.5, 0.5, 0.5), 2.0);

        let mut half = map_bytes((1, 1), (1.0, 1.0), (0.0, 0.0), 1, [0.0; 5], &[]);
        half.extend(2_u32.to_be_bytes());
        for value in [1.0_f32, 0.0, 0.0] {
            half.extend(value.to_be_bytes());
        }
        half.extend(0x3e00_u16.to_be_bytes());
        let map =
            GainTableMap::parse(Tiff::with_order(&half, false), half.len(), true).expect("map");
        assert_eq!(map.gains, [1.5]);
    }

    #[test]
    fn rejects_malformed_maps() {
        let good = map_bytes((1, 1), (1.0, 1.0), (0.0, 0.0), 2, [0.0; 5], &[1.0, 2.0]);
        assert!(parse_v1(&good).is_some());
        // Truncated gains, no table points, a non-finite gain or weight,
        // and a non-positive spacing on an axis with several points.
        assert!(parse_v1(&good[..good.len() - 1]).is_none());
        assert!(parse_v1(&map_bytes((1, 1), (1.0, 1.0), (0.0, 0.0), 0, [0.0; 5], &[])).is_none());
        assert!(
            parse_v1(&map_bytes(
                (1, 1),
                (1.0, 1.0),
                (0.0, 0.0),
                1,
                [0.0; 5],
                &[f32::NAN]
            ))
            .is_none()
        );
        assert!(
            parse_v1(&map_bytes(
                (1, 1),
                (1.0, 1.0),
                (0.0, 0.0),
                1,
                [f32::INFINITY, 0.0, 0.0, 0.0, 0.0],
                &[1.0]
            ))
            .is_none()
        );
        assert!(
            parse_v1(&map_bytes(
                (2, 1),
                (0.0, 1.0),
                (0.0, 0.0),
                1,
                [0.0; 5],
                &[1.0, 1.0]
            ))
            .is_none()
        );
    }

    #[test]
    fn reads_the_map_from_ifd0_of_a_dng() {
        let writer = Writer {
            little_endian: false,
        };
        let value = map_bytes(
            (1, 1),
            (1.0, 1.0),
            (0.0, 0.0),
            4,
            [0.0, 0.0, 0.0, 0.0, 1.0],
            &[4.0, 3.0, 2.0, 1.0],
        );
        let file = writer.tiff(vec![writer.field_bytes(PROFILE_GAIN_TABLE_MAP, 7, &value)]);
        assert_eq!(GainTableMap::read(&file), Some(flat_map()));
        let plain = writer.tiff(vec![writer.field_u32(NEW_SUBFILE_TYPE, 0)]);
        assert_eq!(GainTableMap::read(&plain), None);
    }

    #[test]
    fn a_bound_map_offsets_positions_and_scales_the_weight() {
        let map = Arc::new(
            parse_v1(&map_bytes(
                (1, 2),
                (1.0, 0.5),
                (0.0, 0.25),
                2,
                [0.0, 0.0, 0.0, 0.0, 1.0],
                &[2.0, 1.0, 4.0, 3.0],
            ))
            .expect("map"),
        );
        // A 100-wide area; the developed frame starts 25 pixels in.
        let stage = GainMapStage {
            map,
            offset: (25.0, 0.0),
            area: (100.0, 10.0),
            weight_gain: 1.0,
        };
        // Developed x = 0 is area u = 0.25 (the left point); x = 50 is
        // u = 0.75 (the right one). Black has weight 0.
        assert_eq!(stage.apply_pixel(0.0, 5.0, [0.0; 3]), [0.0; 3]);
        let grey = [0.25_f32; 3];
        let left = stage.apply_pixel(0.0, 5.0, grey);
        let right = stage.apply_pixel(50.0, 5.0, grey);
        assert!(right[0] > left[0] + 0.4, "{left:?} {right:?}");
        // Doubling the weight's gain moves further along the table (lower
        // gains).
        let brighter = GainMapStage {
            weight_gain: 2.0,
            ..stage.clone()
        };
        assert!(brighter.apply_pixel(0.0, 5.0, grey)[0] < left[0]);
        // `apply` is `apply_pixel` at each pixel's centre.
        let mut pixels = vec![grey; 4];
        stage.apply(&mut pixels, PixelRect::new(10, 2, 2, 2));
        assert_eq!(pixels[3], stage.apply_pixel(11.5, 3.5, grey));
    }

    #[test]
    fn process_fourteen_applies_the_map() {
        assert_eq!(GainTableMapping::LATEST, GainTableMapping::Embedded);
        for process in ProcessVersion::ALL {
            assert_eq!(
                GainTableMapping::for_process(process) == GainTableMapping::Embedded,
                process >= ProcessVersion::V14
            );
        }
    }

    #[test]
    fn half_floats_decode() {
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
        assert_eq!(half_to_f32(0x0001), 2.0_f32.powi(-24));
        assert!(half_to_f32(0x7c00).is_infinite());
    }
}
