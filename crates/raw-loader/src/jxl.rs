//! JPEG XL compressed LinearRaw DNGs (Apple ProRAW from the iPhone 14 Pro
//! on) decoded scene-linear (#290).
//!
//! `rawler` decodes a JPEG XL tile through `jxl-oxide` into the colour
//! encoding the codestream's header records (for ProRAW, linear BT.2100
//! primaries). For an XYB (lossy) codestream whose intensity target is
//! above 255 nits, `jxl-oxide` then tone-maps to 255 nits for display
//! (Rec. 2408) and gamut-maps, so the samples are not scene-linear. Here the
//! tiles are decoded again with the XYB encoding requested, which
//! `jxl-oxide` returns as is, and inverted with `jxl-color`'s own XYB
//! arithmetic: XYB to mixed LMS (cube plus the opsin bias, scaled so the
//! intensity target is 1.0), the opsin inverse matrix to linear sRGB, then
//! the 3×3 change of primaries to the header's. That is `jxl-oxide`'s
//! pipeline without the tone map and without its gamut map. The same tiles
//! decode back to `rawler`'s tone-mapped samples, bit for bit, through
//! `jxl-color`'s own transform ([`JpegXlDecoding::ToneMapped`]).
//!
//! Samples are stored as `rawler` stores them: integers of the file's bit
//! depth, white at its maximum, rounded to nearest. Values below zero (out
//! of the header's gamut) are clamped to zero and values above white to
//! white, as `jxl-oxide` clamps its own output, so nothing wraps.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use image_domain::{ProcessVersion, ProfileRef};
use jxl_color::consts::{ILLUMINANT_D65, PRIMARIES_SRGB};
use jxl_color::{
    AsPrimaries, ColorTransform, ColourEncoding, ColourSpace, EnumColourEncoding, RenderingIntent,
    TransferFunction, WhitePoint,
};
use jxl_oxide::JxlImage;
use rawler::RawImage;
use rawler::rawimage::RawImageData;

use crate::details::tiff::{Ifd, Tiff};
use crate::developer::DevelopError;
use crate::gain_map::GainTableMap;

const COMPRESSION: u16 = 0x0103;
const PHOTOMETRIC: u16 = 0x0106;
const IMAGE_WIDTH: u16 = 0x0100;
const IMAGE_LENGTH: u16 = 0x0101;
const BITS_PER_SAMPLE: u16 = 0x0102;
const SAMPLES_PER_PIXEL: u16 = 0x0115;
const STRIP_OFFSETS: u16 = 0x0111;
const ROWS_PER_STRIP: u16 = 0x0116;
const STRIP_BYTE_COUNTS: u16 = 0x0117;
const TILE_WIDTH: u16 = 0x0142;
const TILE_LENGTH: u16 = 0x0143;
const TILE_OFFSETS: u16 = 0x0144;
const TILE_BYTE_COUNTS: u16 = 0x0145;
const LINEAR_RAW: i64 = 34892;
const JPEG_XL: i64 = 52546;

/// How a JPEG XL compressed LinearRaw DNG's XYB samples are decoded (#290).
/// Frames that are not XYB-encoded decode the same either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum JpegXlDecoding {
    /// Through `jxl-oxide`'s tone map to 255 nits, as `rawler` decodes
    /// them (process 14 and earlier). The file's gain table map and
    /// embedded profile are not applied on top of it.
    ToneMapped,
    /// Scene-linear, 1.0 at the codestream's intensity target (process
    /// 15); the file's gain table map and embedded profile then apply as
    /// for any other LinearRaw DNG.
    #[default]
    Linear,
}

impl JpegXlDecoding {
    /// The decoding of [`ProcessVersion::LATEST`].
    pub const LATEST: Self = Self::for_process(ProcessVersion::LATEST);

    /// The decoding a photo's process version develops with.
    pub const fn for_process(process: ProcessVersion) -> Self {
        if process.decodes_jpeg_xl_linear() {
            Self::Linear
        } else {
            Self::ToneMapped
        }
    }
}

/// A JPEG XL compressed LinearRaw DNG's raw image, kept beside its decoded
/// frame so it can be decoded the other way, and the DNG rendering that
/// applies only to a scene-linear decode.
pub(crate) struct JpegXlFrame {
    /// Every tile's (or strip's) codestream, back to back; empty when the
    /// frame is not XYB-encoded, as it is never decoded again.
    data: Vec<u8>,
    tiles: Vec<Tile>,
    width: usize,
    height: usize,
    /// White: the largest sample of the file's bit depth.
    white: f32,
    /// How the codestreams' XYB samples invert, `None` when they are not
    /// XYB-encoded (`rawler`'s samples are then already scene-linear).
    xyb: Option<Xyb>,
    pub(crate) gain_table_map: Option<Arc<GainTableMap>>,
    pub(crate) embedded_profile: Option<ProfileRef>,
}

struct Tile {
    x: usize,
    y: usize,
    bytes: Range<usize>,
}

/// How XYB samples invert, from the first codestream's header.
struct Xyb {
    opsin_bias: [f32; 3],
    intensity_target: f32,
    /// Mixed LMS to the header's linear RGB: the opsin inverse matrix, then
    /// linear sRGB to the header's primaries.
    to_rgb: [[f32; 3]; 3],
    /// `jxl-oxide`'s own transform to the header's encoding, tone map
    /// included: `rawler`'s samples.
    tone_mapped: ColorTransform,
}

impl JpegXlFrame {
    /// The raw image of `file` when it is a JPEG XL compressed LinearRaw
    /// DNG whose decode this module handles: three samples a pixel, 8 or 16
    /// bits, in tiles or strips, and a header colour encoding of linear RGB
    /// with a D65 white. `None` otherwise (`rawler`'s samples are then not
    /// known to be scene-linear, and the file's DNG rendering never
    /// applies).
    pub(crate) fn read(
        file: &[u8],
        gain_table_map: Option<Arc<GainTableMap>>,
        embedded_profile: Option<ProfileRef>,
    ) -> Option<Self> {
        let ifd = Tiff::parse(file)
            .and_then(|tiff| tiff.first_ifd())
            .and_then(crate::gain_map::raw_image_ifd)?;
        let int = |tag| ifd.entry(tag).and_then(|entry| entry.int(0));
        if int(COMPRESSION)? != JPEG_XL
            || int(PHOTOMETRIC)? != LINEAR_RAW
            || int(SAMPLES_PER_PIXEL)? != 3
        {
            return None;
        }
        let bits = int(BITS_PER_SAMPLE)?;
        if bits != 8 && bits != 16 {
            return None;
        }
        let width = usize::try_from(int(IMAGE_WIDTH)?).ok()?;
        let height = usize::try_from(int(IMAGE_LENGTH)?).ok()?;
        if width == 0 || height == 0 {
            return None;
        }
        let placements = placements(ifd, width, height)?;
        let codestream = |&(_, _, at, length): &(usize, usize, usize, usize)| {
            file.get(at..at.checked_add(length)?)
        };
        let first = JxlImage::builder()
            .read(codestream(placements.first()?)?)
            .ok()?;
        let metadata = &first.image_header().metadata;
        // Only a linear RGB header with a D65 white is scene-linear: a
        // lossless frame's samples are in it as stored (`jxl-oxide`'s
        // transform to it is a no-op), and an XYB frame's invert to it.
        let ColourEncoding::Enum(encoding) = &metadata.colour_encoding else {
            return None;
        };
        if encoding.colour_space != ColourSpace::Rgb
            || encoding.white_point != WhitePoint::D65
            || encoding.tf != TransferFunction::Linear
        {
            return None;
        }
        let xyb = if metadata.xyb_encoded {
            let opsin = &metadata.opsin_inverse_matrix;
            Some(Xyb {
                opsin_bias: opsin.opsin_bias,
                intensity_target: metadata.tone_mapping.intensity_target,
                to_rgb: mixed_lms_to(opsin.inv_mat, &encoding.primaries),
                tone_mapped: ColorTransform::xyb_to_enum(
                    RenderingIntent::Perceptual,
                    encoding,
                    opsin,
                    &metadata.tone_mapping,
                )
                .ok()?,
            })
        } else {
            None
        };
        // The codestreams are kept only to decode them again: a frame that
        // is not XYB-encoded decodes the same either way and keeps none.
        let (mut data, mut tiles) = (Vec::new(), Vec::new());
        if xyb.is_some() {
            for placement in &placements {
                let bytes = codestream(placement)?;
                tiles.push(Tile {
                    x: placement.0,
                    y: placement.1,
                    bytes: data.len()..data.len() + bytes.len(),
                });
                data.extend_from_slice(bytes);
            }
        }
        Some(Self {
            data,
            tiles,
            width,
            height,
            white: ((1_u32 << bits) - 1) as f32,
            xyb,
            gain_table_map,
            embedded_profile,
        })
    }

    /// Whether decoding the other way changes the samples: the codestreams
    /// are XYB-encoded.
    pub(crate) fn redecodes(&self) -> bool {
        self.xyb.is_some()
    }

    /// Decodes every tile as `decoding` into `raw`'s samples, in place.
    /// Tiles decode on the available cores; `cancel` is checked between
    /// them. `raw` is unchanged when it is not this frame's size.
    pub(crate) fn decode_into(
        &self,
        raw: &mut RawImage,
        decoding: JpegXlDecoding,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), DevelopError> {
        let Some(xyb) = &self.xyb else {
            return Ok(());
        };
        if raw.width != self.width || raw.height != self.height || raw.cpp != 3 {
            return Err(DevelopError::Development(format!(
                "JPEG XL frame is {}x{}, decoded {}x{}x{}",
                self.width, self.height, raw.width, raw.height, raw.cpp
            )));
        }
        let RawImageData::Integer(samples) = &mut raw.data else {
            return Err(DevelopError::UnsupportedComponents);
        };
        let tone_map = match decoding {
            JpegXlDecoding::Linear => None,
            JpegXlDecoding::ToneMapped => Some(&xyb.tone_mapped),
        };
        let out = Mutex::new(samples.as_mut_slice());
        let next = AtomicUsize::new(0);
        let failed: Mutex<Option<DevelopError>> = Mutex::new(None);
        let workers = std::thread::available_parallelism()
            .map_or(1, |count| count.get())
            .min(self.tiles.len());
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(tile) = self.tiles.get(index) else {
                            break;
                        };
                        if crate::decoder::cancelled(cancel)
                            || failed.lock().map_or(true, |failed| failed.is_some())
                        {
                            break;
                        }
                        let decoded =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                self.decode_tile(tile, xyb, tone_map, &out)
                            }))
                            .unwrap_or_else(|panic| {
                                let cause = panic
                                    .downcast_ref::<&str>()
                                    .copied()
                                    .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                                    .unwrap_or("unknown cause");
                                Err(DevelopError::Development(format!(
                                    "JPEG XL decoder panicked: {cause}"
                                )))
                            });
                        if let Err(error) = decoded
                            && let Ok(mut failed) = failed.lock()
                        {
                            failed.get_or_insert(error);
                        }
                    }
                });
            }
        });
        if crate::decoder::cancelled(cancel) {
            return Err(DevelopError::Cancelled);
        }
        match failed.into_inner() {
            Ok(None) => Ok(()),
            Ok(Some(error)) => Err(error),
            Err(_) => Err(DevelopError::Development(
                "JPEG XL decode failed".to_owned(),
            )),
        }
    }

    fn decode_tile(
        &self,
        tile: &Tile,
        xyb: &Xyb,
        tone_map: Option<&ColorTransform>,
        out: &Mutex<&mut [u16]>,
    ) -> Result<(), DevelopError> {
        let mut image = JxlImage::builder()
            .read(&self.data[tile.bytes.clone()])
            .map_err(failed)?;
        image.request_color_encoding(EnumColourEncoding::xyb(RenderingIntent::Perceptual));
        let render = image.render_frame(0).map_err(failed)?;
        let mut stream = render.stream_no_alpha();
        let (tile_width, tile_height) = (stream.width() as usize, stream.height() as usize);
        if stream.channels() != 3 {
            return Err(DevelopError::UnsupportedComponents);
        }
        let mut xyb_samples = vec![0.0_f32; tile_width * tile_height * 3];
        stream.write_to_buffer(&mut xyb_samples);
        drop(render);

        let columns = tile_width.min(self.width.saturating_sub(tile.x));
        let rows = tile_height.min(self.height.saturating_sub(tile.y));
        let white = self.white;
        let quantize = |value: f32| (value * white + 0.5).clamp(0.0, white) as u16;
        let mut samples = vec![0_u16; columns * rows * 3];
        match tone_map {
            None => {
                let (intensity_target, bias) = (xyb.intensity_target, xyb.opsin_bias);
                for row in 0..rows {
                    for column in 0..columns {
                        let at = (row * tile_width + column) * 3;
                        let rgb = xyb_to_linear(
                            &xyb_samples[at..at + 3],
                            bias,
                            &xyb.to_rgb,
                            intensity_target,
                        );
                        let to = (row * columns + column) * 3;
                        for (sample, value) in samples[to..to + 3].iter_mut().zip(rgb) {
                            *sample = quantize(value);
                        }
                    }
                }
            }
            Some(transform) => {
                let plane = tile_width * tile_height;
                let mut planes = [vec![0.0; plane], vec![0.0; plane], vec![0.0; plane]];
                for (index, pixel) in xyb_samples.chunks_exact(3).enumerate() {
                    for (channel, value) in pixel.iter().enumerate() {
                        planes[channel][index] = *value;
                    }
                }
                drop(xyb_samples);
                let [x, y, b] = &mut planes;
                transform
                    .run(&mut [x.as_mut_slice(), y.as_mut_slice(), b.as_mut_slice()])
                    .map_err(failed)?;
                for row in 0..rows {
                    for column in 0..columns {
                        let at = row * tile_width + column;
                        let to = (row * columns + column) * 3;
                        for (channel, sample) in samples[to..to + 3].iter_mut().enumerate() {
                            *sample = quantize(planes[channel][at]);
                        }
                    }
                }
            }
        }

        let mut out = out
            .lock()
            .map_err(|_| DevelopError::Development("JPEG XL decode failed".to_owned()))?;
        let stride = self.width * 3;
        for row in 0..rows {
            let at = (tile.y + row) * stride + tile.x * 3;
            out[at..at + columns * 3]
                .copy_from_slice(&samples[row * columns * 3..(row + 1) * columns * 3]);
        }
        Ok(())
    }
}

fn failed(error: impl std::fmt::Display) -> DevelopError {
    DevelopError::Development(format!("JPEG XL decode failed: {error}"))
}

/// Each tile's (or strip's) position and codestream: `(x, y, offset,
/// length)`, row by row. `None` when the layout is malformed or does not
/// cover the image.
fn placements(
    ifd: Ifd<'_>,
    width: usize,
    height: usize,
) -> Option<Vec<(usize, usize, usize, usize)>> {
    let int = |tag| ifd.entry(tag).and_then(|entry| entry.int(0));
    let (tile_width, tile_height, offsets, counts) = if ifd.entry(TILE_OFFSETS).is_some() {
        (
            usize::try_from(int(TILE_WIDTH)?).ok()?,
            usize::try_from(int(TILE_LENGTH)?).ok()?,
            ifd.entry(TILE_OFFSETS)?,
            ifd.entry(TILE_BYTE_COUNTS)?,
        )
    } else {
        let rows = int(ROWS_PER_STRIP).map_or(Some(height), |rows| usize::try_from(rows).ok())?;
        (
            width,
            rows.min(height),
            ifd.entry(STRIP_OFFSETS)?,
            ifd.entry(STRIP_BYTE_COUNTS)?,
        )
    };
    if tile_width == 0 || tile_height == 0 {
        return None;
    }
    let across = width.div_ceil(tile_width);
    let down = height.div_ceil(tile_height);
    let count = across.checked_mul(down)?;
    if offsets.count != count || counts.count != count {
        return None;
    }
    (0..count)
        .map(|index| {
            Some((
                (index % across) * tile_width,
                (index / across) * tile_height,
                usize::try_from(offsets.int(index)?).ok()?,
                usize::try_from(counts.int(index)?).ok()?,
            ))
        })
        .collect()
}

/// One pixel's XYB samples to the header's linear RGB, 1.0 at
/// `intensity_target`: `jxl-color`'s `XybToMixedLms` arithmetic, then
/// `to_rgb`.
fn xyb_to_linear(
    xyb: &[f32],
    bias: [f32; 3],
    to_rgb: &[[f32; 3]; 3],
    intensity_target: f32,
) -> [f32; 3] {
    let scale = 255.0 / intensity_target;
    let cube_root_bias = bias.map(f32::cbrt);
    let gamma = [
        xyb[1] + xyb[0] - cube_root_bias[0],
        xyb[1] - xyb[0] - cube_root_bias[1],
        xyb[2] - cube_root_bias[2],
    ];
    let lms: [f32; 3] = std::array::from_fn(|index| {
        (gamma[index] * gamma[index]).mul_add(gamma[index], bias[index]) * scale
    });
    std::array::from_fn(|row| {
        to_rgb[row][0] * lms[0] + to_rgb[row][1] * lms[1] + to_rgb[row][2] * lms[2]
    })
}

/// Mixed LMS to linear RGB of `primaries` (D65): `opsin_inverse` to linear
/// sRGB, then sRGB to `primaries`, composed in `f64`.
fn mixed_lms_to(opsin_inverse: [[f32; 3]; 3], primaries: &impl AsPrimaries) -> [[f32; 3]; 3] {
    let white = ILLUMINANT_D65;
    let srgb_to_xyz = rgb_to_xyz(PRIMARIES_SRGB, white);
    let xyz_to_target = invert(rgb_to_xyz(primaries.as_primaries(), white));
    let srgb_to_target = multiply(xyz_to_target, srgb_to_xyz);
    multiply(srgb_to_target, opsin_inverse.map(|row| row.map(f64::from)))
        .map(|row| row.map(|value| value as f32))
}

/// Linear RGB of `primaries` (CIE xy) with `white` (CIE xy) to XYZ.
fn rgb_to_xyz(primaries: [[f32; 2]; 3], white: [f32; 2]) -> [[f64; 3]; 3] {
    let p = primaries.map(|xy| xy.map(f64::from));
    let [wx, wy] = white.map(f64::from);
    let chromaticities = [
        [p[0][0], p[1][0], p[2][0]],
        [p[0][1], p[1][1], p[2][1]],
        [
            1.0 - p[0][0] - p[0][1],
            1.0 - p[1][0] - p[1][1],
            1.0 - p[2][0] - p[2][1],
        ],
    ];
    let white_xyz = [wx / wy, 1.0, (1.0 - wx - wy) / wy];
    let inverse = invert(chromaticities);
    let scale: [f64; 3] =
        std::array::from_fn(|row| (0..3).map(|k| inverse[row][k] * white_xyz[k]).sum());
    chromaticities.map(|row| std::array::from_fn(|column| row[column] * scale[column]))
}

fn multiply(a: [[f64; 3]; 3], b: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| (0..3).map(|k| a[row][k] * b[k][column]).sum())
    })
}

fn invert(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let determinant = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            let (r1, r2) = ((column + 1) % 3, (column + 2) % 3);
            let (c1, c2) = ((row + 1) % 3, (row + 2) % 3);
            (m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1]) / determinant
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RawDecoder;
    use crate::samples::{JpegXlLinearRawDng, LinearRawDng, jpeg_xl_tile_source};

    const WIDTH: usize = 200;
    const HEIGHT: usize = 150;

    fn samples(camera: &crate::CameraRaw) -> Vec<u16> {
        match &camera.raw.data {
            RawImageData::Integer(samples) => samples.clone(),
            RawImageData::Float(_) => panic!("integer samples"),
        }
    }

    fn decoded(name: &str, file: &[u8]) -> crate::CameraRaw {
        let path =
            std::env::temp_dir().join(format!("raw-loader-jxl-{}-{name}.dng", std::process::id()));
        std::fs::write(&path, file).expect("write");
        let camera = RawDecoder.decode(&path);
        std::fs::remove_file(&path).expect("cleanup");
        camera.expect("decodes")
    }

    #[test]
    fn decodes_scene_linear_and_back_to_the_tone_map_exactly() {
        let mut camera = decoded("linear", &JpegXlLinearRawDng::tiles().to_bytes());
        assert_eq!(camera.jpeg_xl_decoding(), Some(JpegXlDecoding::ToneMapped));
        assert!(camera.jpeg_xl_decoding_changes_samples());
        let tone_mapped = samples(&camera);

        camera
            .decode_jpeg_xl_as(JpegXlDecoding::Linear, None)
            .expect("decodes linear");
        assert_eq!(camera.jpeg_xl_decoding(), Some(JpegXlDecoding::Linear));
        let linear = samples(&camera);
        let mut worst = 0.0_f64;
        let mut neutral = [0.0_f64; 2];
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let source = jpeg_xl_tile_source(x as u32, y as u32).map(|v| v * 65535.0);
                let peak = source.iter().copied().fold(0.0, f64::max);
                let at = (y * WIDTH + x) * 3;
                // The codestreams are lossy (distance 1), coarser in a
                // colour's small channels and at the colour bands' edges.
                let edge = [52, 78, 104, 130].iter().any(|band| y.abs_diff(*band) <= 2);
                for (channel, expected) in source.iter().enumerate() {
                    let error = (f64::from(linear[at + channel]) - expected).abs();
                    if !edge {
                        worst = worst.max(error / (0.1 * peak + 16.0));
                    }
                }
                if y < 48 {
                    neutral[0] += f64::from(linear[at + 1]);
                    neutral[1] += source[1];
                }
                // Deep shadows stay deep, and out-of-gamut values clamp to
                // zero rather than wrapping to white.
                if x < 20 {
                    assert!(linear[at..at + 3].iter().all(|v| *v < 100), "{x},{y}");
                }
                // Neutral mid-tones: the tone map lifts them about 2 EV.
                if y < 50 && (200.0..8_000.0).contains(&peak) {
                    let ratio = f64::from(tone_mapped[at + 1]) / f64::from(linear[at + 1]);
                    assert!((3.0..4.5).contains(&ratio), "{x},{y}: {ratio}");
                }
            }
        }
        assert!(worst <= 1.0, "worst error {worst} of the tolerance");
        let ratio = neutral[0] / neutral[1];
        assert!((0.995..1.005).contains(&ratio), "neutral ramp {ratio}");
        // White decodes to white, nothing wraps past it.
        let white = (10 * WIDTH + WIDTH - 1) * 3;
        assert!(linear[white..white + 3].iter().all(|v| *v > 64_000));

        camera
            .decode_jpeg_xl_as(JpegXlDecoding::ToneMapped, None)
            .expect("decodes tone-mapped");
        assert!(
            samples(&camera) == tone_mapped,
            "rawler's samples, bit for bit"
        );
        camera
            .decode_jpeg_xl_as(JpegXlDecoding::Linear, None)
            .expect("decodes linear");
        assert!(samples(&camera) == linear);
    }

    #[test]
    fn a_cancelled_decode_is_redone_whole() {
        let mut camera = decoded("cancel", &JpegXlLinearRawDng::tiles().to_bytes());
        let tone_mapped = samples(&camera);
        let cancel = AtomicBool::new(true);
        assert!(matches!(
            camera.decode_jpeg_xl_as(JpegXlDecoding::Linear, Some(&cancel)),
            Err(DevelopError::Cancelled)
        ));
        assert_eq!(camera.jpeg_xl_decoding(), None);
        assert!(!camera.is_decoded_as(JpegXlDecoding::ToneMapped));
        assert!(!camera.is_decoded_as(JpegXlDecoding::Linear));
        camera
            .decode_jpeg_xl_as(JpegXlDecoding::ToneMapped, None)
            .expect("decodes");
        assert!(samples(&camera) == tone_mapped);
    }

    #[test]
    fn only_a_jpeg_xl_linear_raw_dng_has_a_decoding() {
        let mut camera = decoded("plain", &LinearRawDng::gradient(16, 8, 3, false).to_bytes());
        let before = samples(&camera);
        assert_eq!(camera.jpeg_xl_decoding(), None);
        assert!(!camera.jpeg_xl_decoding_changes_samples());
        assert!(camera.is_decoded_as(JpegXlDecoding::ToneMapped));
        assert!(camera.is_decoded_as(JpegXlDecoding::Linear));
        camera
            .decode_jpeg_xl_as(JpegXlDecoding::Linear, None)
            .expect("nothing to decode");
        assert!(samples(&camera) == before);
    }

    #[test]
    fn a_lossless_frame_keeps_no_tiles_and_is_not_decoded_again() {
        let lossy = JpegXlLinearRawDng::tiles().to_bytes();
        let frame = JpegXlFrame::read(&lossy, None, None).expect("a JPEG XL frame");
        assert!(frame.redecodes());
        assert_eq!(frame.tiles.len(), 4);
        assert_eq!(
            frame.data.len(),
            crate::samples::JPEG_XL_TILES
                .iter()
                .map(|tile| tile.len())
                .sum::<usize>()
        );

        let lossless = JpegXlLinearRawDng::lossless_tiles().to_bytes();
        let frame = JpegXlFrame::read(&lossless, None, None).expect("a JPEG XL frame");
        assert!(!frame.redecodes());
        assert!(frame.data.is_empty() && frame.tiles.is_empty());
        let mut camera = decoded("lossless", &lossless);
        assert_eq!(camera.jpeg_xl_decoding(), Some(JpegXlDecoding::ToneMapped));
        assert!(!camera.jpeg_xl_decoding_changes_samples());
        // `rawler`'s samples are the PPMs', exactly: scene-linear already.
        let stored = samples(&camera);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let source = jpeg_xl_tile_source(x as u32, y as u32);
                for (channel, value) in source.iter().enumerate() {
                    let expected = (value * 65535.0).round() as u16;
                    assert_eq!(stored[(y * WIDTH + x) * 3 + channel], expected, "{x},{y}");
                }
            }
        }
        camera
            .decode_jpeg_xl_as(JpegXlDecoding::Linear, None)
            .expect("nothing to decode");
        assert_eq!(camera.jpeg_xl_decoding(), Some(JpegXlDecoding::Linear));
        assert!(samples(&camera) == stored);

        // A header that is not linear: the samples are not scene-linear, so
        // the frame is not taken as one.
        let srgb = JpegXlLinearRawDng::srgb_lossless().to_bytes();
        assert!(JpegXlFrame::read(&srgb, None, None).is_none());
        assert_eq!(decoded("srgb", &srgb).jpeg_xl_decoding(), None);
    }

    #[test]
    fn the_processes_choose_the_decoding() {
        for process in ProcessVersion::ALL {
            assert_eq!(
                JpegXlDecoding::for_process(process),
                if process >= ProcessVersion::V15 {
                    JpegXlDecoding::Linear
                } else {
                    JpegXlDecoding::ToneMapped
                },
                "{process:?}"
            );
        }
        assert_eq!(JpegXlDecoding::LATEST, JpegXlDecoding::default());
    }

    #[test]
    fn the_change_of_primaries_is_exact() {
        let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let srgb = rgb_to_xyz(PRIMARIES_SRGB, ILLUMINANT_D65);
        // White maps to the white point's XYZ.
        let white: [f64; 3] = std::array::from_fn(|row| srgb[row].iter().sum());
        let [wx, wy] = ILLUMINANT_D65.map(f64::from);
        for (value, expected) in white.iter().zip([wx / wy, 1.0, (1.0 - wx - wy) / wy]) {
            assert!((value - expected).abs() < 1e-12, "{white:?}");
        }
        let product = multiply(invert(srgb), srgb);
        for (row, expected) in product.iter().zip(identity) {
            for (value, expected) in row.iter().zip(expected) {
                assert!((value - expected).abs() < 1e-12, "{product:?}");
            }
        }
        // To sRGB itself the composition is the opsin inverse matrix.
        let opsin_inverse = [
            [11.03, -9.87, -0.16],
            [-3.25, 4.42, -0.17],
            [-3.66, 2.71, 1.95],
        ];
        let to_srgb = mixed_lms_to(opsin_inverse, &PRIMARIES_SRGB);
        for (row, expected) in to_srgb.iter().zip(opsin_inverse) {
            for (value, expected) in row.iter().zip(expected) {
                assert!((value - expected).abs() < 1e-5, "{to_srgb:?}");
            }
        }
    }
}
