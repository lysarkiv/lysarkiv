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
//! For a scene-linear decode, and to inspect a file, `rawler` does not
//! decode an XYB frame's tiles itself (#296): it reads a proxy of the file
//! whose raw image is uncompressed zeros ([`JpegXlFrame::proxy`]), so that
//! everything but the samples (geometry, levels, colour, EXIF, previews) is
//! read as from the file, and the samples are then decoded here once. A
//! tone-mapped decode is left to `rawler`, which is faster at it. The
//! [`crate::CameraMetadata::fingerprint`] reads `rawler`'s tone-mapped
//! samples; a scene-linear decode computes those few samples tone-mapped
//! too, exactly ([`tone_mapped_segment`]).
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

use crate::details::tiff::{Entry, Ifd, LONG, SHORT, Tiff};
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
const LINEARIZATION_TABLE: u16 = 0xc618;
const ROW_INTERLEAVE_FACTOR: u16 = 0xc71f;
const COLUMN_INTERLEAVE_FACTOR: u16 = 0xcd43;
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
    /// The size of a tile (or a strip: the width by its rows) in the grid.
    tile_width: usize,
    tile_height: usize,
    /// Tiles, not strips.
    tiled: bool,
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
    /// The cube roots of `opsin_bias`.
    cube_root_bias: [f32; 3],
    /// Mixed LMS to 1.0 at the intensity target: 255 / intensity target.
    scale: f32,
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
        // `rawler` maps decoded samples through a linearization table and
        // de-interleaves them after decoding, which a decode here (placing
        // tiles as decoded) would not.
        let mapped_after_decoding = ifd.entry(LINEARIZATION_TABLE).is_some()
            || [ROW_INTERLEAVE_FACTOR, COLUMN_INTERLEAVE_FACTOR]
                .into_iter()
                .any(|tag| int(tag).is_some_and(|factor| factor != 1));
        let width = usize::try_from(int(IMAGE_WIDTH)?).ok()?;
        let height = usize::try_from(int(IMAGE_LENGTH)?).ok()?;
        if width == 0 || height == 0 {
            return None;
        }
        let (tile_width, tile_height, placements) = placements(ifd, width, height)?;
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
            // An XYB frame `rawler` maps after decoding cannot be decoded
            // again here, so its samples stay tone-mapped and it is left to
            // `rawler`. A lossless one is never decoded again: `rawler`'s
            // decode is final and the frame is kept.
            if mapped_after_decoding {
                return None;
            }
            let opsin = &metadata.opsin_inverse_matrix;
            Some(Xyb {
                opsin_bias: opsin.opsin_bias,
                cube_root_bias: opsin.opsin_bias.map(f32::cbrt),
                scale: 255.0 / metadata.tone_mapping.intensity_target,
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
            tile_width,
            tile_height,
            tiled: ifd.entry(TILE_OFFSETS).is_some(),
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

    /// `file` with its raw image's codestreams replaced, for `rawler`, by
    /// uncompressed zeros (#296): `Compression` 1, and every tile the same
    /// block of zeros, appended to the file, of a tile's size. `rawler` then
    /// reads every tag as in `file` and allocates the frame without decoding
    /// a codestream, and [`Self::decode_into`] decodes them once. `None` for
    /// a frame that is not decoded again, or when the layout cannot be
    /// patched so (strips, tables that are not `LONG`s, or a file too large
    /// for 32-bit offsets); `rawler` then decodes `file`.
    pub(crate) fn proxy(&self, file: &[u8]) -> Option<Vec<u8>> {
        #[cfg(test)]
        if NO_PROXY.with(std::cell::Cell::get) {
            return None;
        }
        self.xyb.as_ref()?;
        let ifd = Tiff::parse(file)
            .and_then(|tiff| tiff.first_ifd())
            .and_then(crate::gain_map::raw_image_ifd)?;
        let (offsets, counts) = (ifd.entry(TILE_OFFSETS)?, ifd.entry(TILE_BYTE_COUNTS)?);
        let compression = ifd.entry(COMPRESSION)?;
        if offsets.field_type != LONG
            || counts.field_type != LONG
            || compression.field_type != SHORT
            || offsets.count != self.tiles.len()
            || counts.count != self.tiles.len()
        {
            return None;
        }
        let bytes_per_sample = if self.white > 255.0 { 2 } else { 1 };
        let block = self
            .tile_width
            .checked_mul(self.tile_height)?
            .checked_mul(3 * bytes_per_sample)?;
        let zeros_at = u32::try_from(file.len()).ok()?;
        let block_bytes = u32::try_from(block).ok()?;
        zeros_at.checked_add(block_bytes)?;
        // Where an entry's value lies in `file`: `Ifd::entry` resolves it to
        // a slice of `file` itself.
        let at = |entry: &Entry<'_>| {
            let at = (entry.data.as_ptr() as usize).checked_sub(file.as_ptr() as usize)?;
            (at + entry.data.len() <= file.len()).then_some(at)
        };
        let (offsets_at, counts_at, compression_at) =
            (at(&offsets)?, at(&counts)?, at(&compression)?);
        let little_endian = file.first() == Some(&b'I');
        let long = |value: u32| {
            if little_endian {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }
        };
        let mut proxy = Vec::with_capacity(file.len() + block);
        proxy.extend_from_slice(file);
        proxy.resize(file.len() + block, 0);
        for index in 0..self.tiles.len() {
            proxy[offsets_at + index * 4..][..4].copy_from_slice(&long(zeros_at));
            proxy[counts_at + index * 4..][..4].copy_from_slice(&long(block_bytes));
        }
        let none = if little_endian {
            1_u16.to_le_bytes()
        } else {
            1_u16.to_be_bytes()
        };
        proxy[compression_at..][..2].copy_from_slice(&none);
        Some(proxy)
    }

    /// Decodes every tile as `decoding` into `raw`'s samples, in place, and
    /// returns the samples at `tone_mapped_at` (indices into `raw`'s
    /// samples) as [`JpegXlDecoding::ToneMapped`] decodes them, whatever
    /// `decoding` is: [`crate::CameraMetadata::fingerprint`]'s. Tiles decode
    /// on the available cores; `cancel` is checked between them. `raw` is
    /// unchanged when it is not this frame's size, and nothing is decoded
    /// for a frame that is not XYB-encoded (its samples are `rawler`'s).
    pub(crate) fn decode_into(
        &self,
        raw: &mut RawImage,
        decoding: JpegXlDecoding,
        cancel: Option<&AtomicBool>,
        tone_mapped_at: &[usize],
    ) -> Result<Vec<u16>, DevelopError> {
        let Some(xyb) = &self.xyb else {
            return Ok(Vec::new());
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
        // Each tile's samples wanted tone-mapped from a scene-linear decode:
        // (index in `tone_mapped_at`, column and row in the tile, channel).
        let mut wanted: Vec<Vec<(usize, usize, usize, usize)>> = vec![Vec::new(); self.tiles.len()];
        if tone_map.is_none() {
            let across = self.width.div_ceil(self.tile_width);
            for (slot, &index) in tone_mapped_at.iter().enumerate() {
                let (pixel, channel) = (index / 3, index % 3);
                let (x, y) = (pixel % self.width, pixel / self.width);
                if y >= self.height {
                    return Err(DevelopError::Development(format!(
                        "JPEG XL sample {index} is outside the frame"
                    )));
                }
                let tile = (y / self.tile_height) * across + x / self.tile_width;
                let at = self.tiles.get(tile).ok_or_else(|| {
                    DevelopError::Development("JPEG XL tile grid is malformed".to_owned())
                })?;
                wanted[tile].push((slot, x - at.x, y - at.y, channel));
            }
        }
        let tone_mapped = Mutex::new(vec![0_u16; tone_mapped_at.len()]);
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
                        let (Some(tile), Some(wanted)) = (self.tiles.get(index), wanted.get(index))
                        else {
                            break;
                        };
                        if crate::decoder::cancelled(cancel)
                            || failed.lock().map_or(true, |failed| failed.is_some())
                        {
                            break;
                        }
                        let decoded =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                self.decode_tile(tile, xyb, tone_map, &out, wanted, &tone_mapped)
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
        drop(out);
        if crate::decoder::cancelled(cancel) {
            return Err(DevelopError::Cancelled);
        }
        match failed.into_inner() {
            Ok(None) => {}
            Ok(Some(error)) => return Err(error),
            Err(_) => {
                return Err(DevelopError::Development(
                    "JPEG XL decode failed".to_owned(),
                ));
            }
        }
        if tone_map.is_some() {
            return tone_mapped_at
                .iter()
                .map(|&index| {
                    samples.get(index).copied().ok_or_else(|| {
                        DevelopError::Development(format!(
                            "JPEG XL sample {index} is outside the frame"
                        ))
                    })
                })
                .collect();
        }
        tone_mapped
            .into_inner()
            .map_err(|_| DevelopError::Development("JPEG XL decode failed".to_owned()))
    }

    /// Decodes `tile` as `tone_map` defines (scene-linear without one)
    /// into `out`, and the `wanted` samples of a scene-linear decode
    /// tone-mapped into `tone_mapped`.
    fn decode_tile(
        &self,
        tile: &Tile,
        xyb: &Xyb,
        tone_map: Option<&ColorTransform>,
        out: &Mutex<&mut [u16]>,
        wanted: &[(usize, usize, usize, usize)],
        tone_mapped: &Mutex<Vec<u16>>,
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
        // A codestream fills its tile exactly, as `rawler`'s decode asserts
        // row by row: a smaller one would leave part of the frame unwritten
        // (black, through the proxy) and a larger one would write into its
        // neighbours. The last strip (and only it) may stop at the frame's
        // last row.
        let last_strip = !self.tiled
            && tile.y + self.tile_height >= self.height
            && tile_height == self.height.saturating_sub(tile.y);
        if tile_width != self.tile_width || (tile_height != self.tile_height && !last_strip) {
            return Err(DevelopError::Development(format!(
                "a JPEG XL codestream is {tile_width}x{tile_height}, not its tile's {}x{}",
                self.tile_width, self.tile_height
            )));
        }
        let columns = tile_width.min(self.width.saturating_sub(tile.x));
        let rows = tile_height.min(self.height.saturating_sub(tile.y));
        let white = self.white;
        let quantize = |value: f32| (value * white + 0.5).clamp(0.0, white) as u16;
        let place = |samples: &[u16], first: usize, count: usize| {
            let mut out = out
                .lock()
                .map_err(|_| DevelopError::Development("JPEG XL decode failed".to_owned()))?;
            let stride = self.width * 3;
            for row in 0..count {
                let at = (tile.y + first + row) * stride + tile.x * 3;
                out[at..at + columns * 3]
                    .copy_from_slice(&samples[row * columns * 3..(row + 1) * columns * 3]);
            }
            Ok::<_, DevelopError>(())
        };

        let Some(transform) = tone_map else {
            // Scene-linear samples are mapped a pixel at a time, so the tile
            // streams through in bands of rows rather than whole. Every band
            // starts 8-aligned in the tile and all but the tile's last are a
            // multiple of 8 pixels long, so a wanted pixel's tone-mapped
            // segment within its band is its segment within the tile
            // ([`tone_mapped_segment`]).
            let band_rows = LINEAR_BAND_ROWS.min(tile_height);
            let mut band = vec![0.0_f32; tile_width * band_rows * 3];
            let mut samples = vec![0_u16; columns * band_rows * 3];
            let mut values = Vec::with_capacity(wanted.len());
            for first in (0..rows).step_by(band_rows) {
                let count = band_rows.min(tile_height - first);
                let band = &mut band[..tile_width * count * 3];
                if stream.write_to_buffer(band) != band.len() {
                    return Err(DevelopError::Development(
                        "JPEG XL tile is smaller than its header".to_owned(),
                    ));
                }
                for &(slot, column, row, channel) in wanted {
                    if (first..first + count).contains(&row) && column < columns {
                        let at = (row - first) * tile_width + column;
                        let rgb = tone_mapped_segment(band, at, &xyb.tone_mapped)?;
                        values.push((slot, quantize(rgb[channel])));
                    }
                }
                let used = count.min(rows - first);
                for row in 0..used {
                    for column in 0..columns {
                        let at = (row * tile_width + column) * 3;
                        let rgb = xyb.to_linear(&band[at..at + 3]);
                        let to = (row * columns + column) * 3;
                        for (sample, value) in samples[to..to + 3].iter_mut().zip(rgb) {
                            *sample = quantize(value);
                        }
                    }
                }
                place(&samples, first, used)?;
            }
            if values.len() != wanted.len() {
                return Err(DevelopError::Development(
                    "JPEG XL tile is smaller than its place".to_owned(),
                ));
            }
            if !values.is_empty() {
                let mut tone_mapped = tone_mapped
                    .lock()
                    .map_err(|_| DevelopError::Development("JPEG XL decode failed".to_owned()))?;
                for (slot, value) in values {
                    tone_mapped[slot] = value;
                }
            }
            return Ok(());
        };

        // The tone map runs on whole planes, as `jxl-oxide` runs it.
        let mut xyb_samples = vec![0.0_f32; tile_width * tile_height * 3];
        stream.write_to_buffer(&mut xyb_samples);
        drop(render);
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
        let mut samples = vec![0_u16; columns * rows * 3];
        for row in 0..rows {
            for column in 0..columns {
                let at = row * tile_width + column;
                let to = (row * columns + column) * 3;
                for (channel, sample) in samples[to..to + 3].iter_mut().enumerate() {
                    *sample = quantize(planes[channel][at]);
                }
            }
        }
        place(&samples, 0, rows)
    }
}

/// The rows of a tile a scene-linear decode maps at a time: a multiple of
/// 8, so that a band's pixels are too.
const LINEAR_BAND_ROWS: usize = 64;

/// The XYB pixel `at` of the interleaved `xyb` samples through `transform`,
/// exactly as `transform` maps it when run on the whole of `xyb`'s planes.
///
/// `jxl-color`'s operations map each pixel alone, but some step through a
/// plane in SIMD chunks of 8 and 4 samples from its start and finish its
/// last few samples one at a time, which may round differently. So the
/// pixel is mapped within its 8-aligned block of 8, which every such
/// operation takes in whole chunks as it does within the plane, or, for a
/// pixel in the plane's last partial block, within that block, which is
/// then the tail of both.
fn tone_mapped_segment(
    xyb: &[f32],
    at: usize,
    transform: &ColorTransform,
) -> Result<[f32; 3], DevelopError> {
    let length = xyb.len() / 3;
    let start = at - at % 8;
    let whole = length - length % 8;
    let end = if start + 8 <= whole {
        start + 8
    } else {
        length
    };
    let mut planes: [Vec<f32>; 3] =
        std::array::from_fn(|channel| (start..end).map(|pixel| xyb[pixel * 3 + channel]).collect());
    let [x, y, b] = &mut planes;
    transform
        .run(&mut [x.as_mut_slice(), y.as_mut_slice(), b.as_mut_slice()])
        .map_err(failed)?;
    Ok(std::array::from_fn(|channel| planes[channel][at - start]))
}

#[cfg(test)]
thread_local! {
    static NO_PROXY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `work` with [`JpegXlFrame::proxy`] off on this thread, so `rawler`
/// decodes every codestream itself, as before #296.
#[cfg(test)]
pub(crate) fn without_proxy<T>(work: impl FnOnce() -> T) -> T {
    NO_PROXY.with(|cell| cell.set(true));
    let result = work();
    NO_PROXY.with(|cell| cell.set(false));
    result
}

fn failed(error: impl std::fmt::Display) -> DevelopError {
    DevelopError::Development(format!("JPEG XL decode failed: {error}"))
}

/// The grid's tile (or strip) size and each tile's position and
/// codestream, `(x, y, offset, length)`, row by row. `None` when the layout
/// is malformed or does not cover the image.
type Placements = (usize, usize, Vec<(usize, usize, usize, usize)>);

fn placements(ifd: Ifd<'_>, width: usize, height: usize) -> Option<Placements> {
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
    let placements = (0..count)
        .map(|index| {
            Some((
                (index % across) * tile_width,
                (index / across) * tile_height,
                usize::try_from(offsets.int(index)?).ok()?,
                usize::try_from(counts.int(index)?).ok()?,
            ))
        })
        .collect::<Option<_>>()?;
    Some((tile_width, tile_height, placements))
}

impl Xyb {
    /// One pixel's XYB samples to the header's linear RGB, 1.0 at the
    /// intensity target: `jxl-color`'s `XybToMixedLms` arithmetic, then
    /// `to_rgb`.
    fn to_linear(&self, xyb: &[f32]) -> [f32; 3] {
        let (bias, cube_root_bias, to_rgb) = (self.opsin_bias, self.cube_root_bias, &self.to_rgb);
        let gamma = [
            xyb[1] + xyb[0] - cube_root_bias[0],
            xyb[1] - xyb[0] - cube_root_bias[1],
            xyb[2] - cube_root_bias[2],
        ];
        let lms: [f32; 3] = std::array::from_fn(|index| {
            (gamma[index] * gamma[index]).mul_add(gamma[index], bias[index]) * self.scale
        });
        std::array::from_fn(|row| {
            to_rgb[row][0] * lms[0] + to_rgb[row][1] * lms[1] + to_rgb[row][2] * lms[2]
        })
    }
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

    /// `raw` described in full, its maps in a fixed order.
    fn described(raw: &RawImage) -> String {
        fn sorted<K: std::fmt::Debug, V: std::fmt::Debug>(
            map: &mut std::collections::HashMap<K, V>,
        ) -> std::collections::BTreeMap<String, String> {
            map.drain()
                .map(|(key, value)| (format!("{key:?}"), format!("{value:?}")))
                .collect()
        }
        let mut raw = raw.clone();
        let maps = (
            sorted(&mut raw.color_matrix),
            sorted(&mut raw.camera.color_matrix),
            sorted(&mut raw.camera.params),
            sorted(&mut raw.dng_tags),
        );
        format!("{raw:?} {maps:?}")
    }

    fn at_path<T>(name: &str, file: &[u8], work: impl FnOnce(&std::path::Path) -> T) -> T {
        let path =
            std::env::temp_dir().join(format!("raw-loader-jxl-{}-{name}.dng", std::process::id()));
        std::fs::write(&path, file).expect("write");
        let result = work(&path);
        std::fs::remove_file(&path).expect("cleanup");
        result
    }

    /// Decoding through the proxy (#296) is decoding as `rawler` does and
    /// then as the process asks, field for field and sample for sample,
    /// the fingerprint included.
    #[test]
    fn decoding_through_the_proxy_is_decoding_as_rawler_does() {
        for (name, file, proxied) in [
            ("proxy-lossy", JpegXlLinearRawDng::tiles().to_bytes(), true),
            (
                "proxy-lossless",
                JpegXlLinearRawDng::lossless_tiles().to_bytes(),
                false,
            ),
        ] {
            let frame = JpegXlFrame::read(&file, None, None).expect("a JPEG XL frame");
            assert_eq!(frame.proxy(&file).is_some(), proxied, "{name}");
            at_path(name, &file, |path| {
                let rawler = without_proxy(|| RawDecoder.decode(path)).expect("decodes");
                assert_eq!(rawler.jpeg_xl_decoding(), Some(JpegXlDecoding::ToneMapped));
                for decoding in [JpegXlDecoding::ToneMapped, JpegXlDecoding::Linear] {
                    let mut expected = rawler.clone();
                    expected
                        .decode_jpeg_xl_as(decoding, None)
                        .expect("decodes again");
                    let mut camera = RawDecoder.decode_as(path, decoding, None).expect("decodes");
                    assert_eq!(camera.jpeg_xl_decoding(), Some(decoding), "{name}");
                    assert!(described(&camera.raw) == described(&expected.raw), "{name}");
                    assert_eq!(
                        format!("{:?}", camera.metadata()),
                        format!("{:?}", expected.metadata()),
                        "{name} {decoding:?}"
                    );
                    assert_eq!(camera.metadata().fingerprint, rawler.metadata().fingerprint);

                    // And back the other way, as before.
                    let other = match decoding {
                        JpegXlDecoding::ToneMapped => JpegXlDecoding::Linear,
                        JpegXlDecoding::Linear => JpegXlDecoding::ToneMapped,
                    };
                    camera
                        .decode_jpeg_xl_as(other, None)
                        .expect("decodes again");
                    expected
                        .decode_jpeg_xl_as(other, None)
                        .expect("decodes again");
                    assert!(described(&camera.raw) == described(&expected.raw), "{name}");
                    assert_eq!(
                        format!("{:?}", camera.metadata()),
                        format!("{:?}", expected.metadata()),
                        "{name}"
                    );
                }
                let decoded = RawDecoder.decode(path).expect("decodes");
                assert_eq!(
                    format!("{:?}", decoded.metadata()),
                    format!("{:?}", rawler.metadata())
                );
            });
        }
    }

    /// Inspecting through the proxy reads what inspecting the file does.
    #[test]
    fn inspecting_through_the_proxy_is_inspecting_the_file() {
        let options = crate::InspectOptions {
            embedded_preview: true,
        };
        let file = JpegXlLinearRawDng::tiles().to_bytes();
        at_path("proxy-inspect", &file, |path| {
            let source = rawler::rawsource::RawSource::new(path).expect("reads");
            assert!(crate::decoder::jpeg_xl_proxy(&source, path).is_some());
            let inspected = RawDecoder.inspect(path, options).expect("inspects");
            let expected = without_proxy(|| RawDecoder.inspect(path, options)).expect("inspects");
            assert_eq!(format!("{inspected:?}"), format!("{expected:?}"));
            assert!(inspected.capture.linear_raw);
            assert!(inspected.capture.dimensions.is_some());
        });
    }

    #[test]
    fn a_cancelled_decode_through_the_proxy_is_cancelled() {
        let file = JpegXlLinearRawDng::tiles().to_bytes();
        let cancel = AtomicBool::new(true);
        at_path("proxy-cancel", &file, |path| {
            for decoding in [JpegXlDecoding::ToneMapped, JpegXlDecoding::Linear] {
                assert!(matches!(
                    RawDecoder.decode_as(path, decoding, Some(&cancel)),
                    Err(crate::RawDecodeError::Cancelled)
                ));
            }
        });
    }

    /// An XYB frame whose samples `rawler` linearizes or de-interleaves
    /// after decoding is left to `rawler`; a lossless one is kept, as it is
    /// never decoded again (nor proxied).
    #[test]
    fn a_linearized_or_interleaved_xyb_frame_is_left_to_rawler() {
        let shorts = |values: &[u16]| -> Vec<u8> {
            values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect()
        };
        for field in [
            (LINEARIZATION_TABLE, 3, 2, shorts(&[0, 65535])),
            (ROW_INTERLEAVE_FACTOR, 3, 1, shorts(&[2])),
            (COLUMN_INTERLEAVE_FACTOR, 3, 1, shorts(&[2])),
        ] {
            let mut dng = JpegXlLinearRawDng::tiles();
            dng.extra_fields.push(field.clone());
            assert!(JpegXlFrame::read(&dng.to_bytes(), None, None).is_none());

            let mut dng = JpegXlLinearRawDng::lossless_tiles();
            dng.extra_fields.push(field);
            let file = dng.to_bytes();
            let frame = JpegXlFrame::read(&file, None, None).expect("a JPEG XL frame");
            assert!(!frame.redecodes());
            assert!(frame.proxy(&file).is_none());
        }
        let mut dng = JpegXlLinearRawDng::tiles();
        dng.extra_fields
            .push((ROW_INTERLEAVE_FACTOR, 3, 1, shorts(&[1])));
        assert!(JpegXlFrame::read(&dng.to_bytes(), None, None).is_some());
    }

    /// A codestream that does not fill its tile exactly fails the decode,
    /// as `rawler`'s does, rather than leaving the proxy's zeros (or
    /// writing into a neighbour).
    #[test]
    fn a_codestream_of_another_size_than_its_tile_fails() {
        // One 256×256 tile over the 200×150 frame, holding a 128×128
        // codestream; and 100×100 tiles holding 128×128 ones.
        let mut smaller = JpegXlLinearRawDng::tiles();
        (smaller.tile_width, smaller.tile_height) = (256, 256);
        smaller.tiles.truncate(1);
        let mut larger = JpegXlLinearRawDng::tiles();
        (larger.tile_width, larger.tile_height) = (100, 100);
        for (name, dng) in [("smaller", smaller), ("larger", larger)] {
            let file = dng.to_bytes();
            let frame = JpegXlFrame::read(&file, None, None).expect("a JPEG XL frame");
            assert!(frame.proxy(&file).is_some(), "{name}");
            at_path(name, &file, |path| {
                let error = RawDecoder
                    .decode_as(path, JpegXlDecoding::Linear, None)
                    .err()
                    .unwrap_or_else(|| panic!("{name} decodes"));
                assert!(error.to_string().contains("128x128"), "{name}: {error}");
            });
        }
    }

    /// Only the last strip may be shorter than a strip: a first strip
    /// whose codestream covers the whole frame (and so the second strip's
    /// rows) fails the decode.
    #[test]
    fn a_strip_codestream_over_its_neighbours_fails() {
        let file = JpegXlLinearRawDng::overlapping_strips().to_bytes();
        let frame = JpegXlFrame::read(&file, None, None).expect("a JPEG XL frame");
        assert!(!frame.tiled);
        assert!(frame.redecodes());
        at_path("overlapping", &file, |path| {
            let error = RawDecoder
                .decode_as(path, JpegXlDecoding::Linear, None)
                .err()
                .expect("overlapping strips decode");
            assert!(error.to_string().contains("128x128"), "{error}");
        });
    }

    /// A pixel mapped within its segment ([`tone_mapped_segment`]) is
    /// mapped exactly as within the whole plane, wherever it lies.
    #[test]
    fn a_pixel_tone_maps_alone_as_in_its_plane() {
        let file = JpegXlLinearRawDng::tiles().to_bytes();
        let frame = JpegXlFrame::read(&file, None, None).expect("a JPEG XL frame");
        let transform = &frame.xyb.as_ref().expect("XYB").tone_mapped;
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 40) as f32 / (1_u64 << 24) as f32
        };
        for length in [1, 7, 8, 13, 64, 1003, 4099] {
            let xyb: Vec<f32> = (0..length)
                .flat_map(|_| {
                    let y = next() * 0.9;
                    [(next() - 0.5) * 0.06, y, y * (0.6 + next() * 0.8)]
                })
                .collect();
            let mut planes: [Vec<f32>; 3] = std::array::from_fn(|channel| {
                xyb.iter().skip(channel).step_by(3).copied().collect()
            });
            let [x, y, b] = &mut planes;
            transform
                .run(&mut [x.as_mut_slice(), y.as_mut_slice(), b.as_mut_slice()])
                .expect("maps");
            for at in 0..length {
                let alone = tone_mapped_segment(&xyb, at, transform).expect("maps");
                for (channel, (value, plane)) in alone.iter().zip(&planes).enumerate() {
                    assert_eq!(
                        value.to_bits(),
                        plane[at].to_bits(),
                        "{length}: {at}.{channel}"
                    );
                }
            }
        }
    }

    /// On a real file (`LYSARKIV_JPEG_XL_DNG`, e.g. the iPhone 15 Pro corpus
    /// file): the proxy's decode is `rawler`'s, in both decodings.
    #[test]
    #[ignore = "needs LYSARKIV_JPEG_XL_DNG"]
    fn a_real_file_decodes_through_the_proxy_as_rawler_does() {
        let path = lysarkiv_env::var_os("LYSARKIV_JPEG_XL_DNG").expect("LYSARKIV_JPEG_XL_DNG");
        let rawler = without_proxy(|| RawDecoder.decode(&path)).expect("decodes");
        for decoding in [JpegXlDecoding::ToneMapped, JpegXlDecoding::Linear] {
            let mut expected = rawler.clone();
            expected.decode_jpeg_xl_as(decoding, None).expect("decodes");
            let camera = RawDecoder
                .decode_as(&path, decoding, None)
                .expect("decodes");
            assert_eq!(camera.jpeg_xl_decoding(), Some(decoding));
            assert!(
                described(&camera.raw) == described(&expected.raw),
                "{decoding:?}"
            );
            assert_eq!(
                format!("{:?}", camera.metadata()),
                format!("{:?}", expected.metadata()),
                "{decoding:?}"
            );
        }
        let options = crate::InspectOptions {
            embedded_preview: true,
        };
        let inspected = RawDecoder.inspect(&path, options).expect("inspects");
        let expected = without_proxy(|| RawDecoder.inspect(&path, options)).expect("inspects");
        assert_eq!(format!("{inspected:?}"), format!("{expected:?}"));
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
