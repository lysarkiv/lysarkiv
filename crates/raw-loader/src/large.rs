//! LinearRaw DNGs too large for `rawler` (#285), such as an Epson V700
//! film scan of 13920×14095 RGB pixels (588 million samples). `rawler`
//! 0.7.2 refuses to allocate a frame of more than 500 million samples or
//! 50,000 samples a row, and would need 1.2 GB for this one as `u16`.
//!
//! Such a frame is read at an integer fraction of its size instead: each
//! output sample is the mean of a `factor`×`factor` block of the stored
//! samples (fewer at the right and bottom edges), read row by row from the
//! file, so memory holds only the reduced frame. `factor` is the smallest
//! from 2 up that fits the reduced frame under [`BUDGET_BYTES`] as well as
//! under `rawler`'s limits.
//!
//! `rawler` still reads everything else (camera, colour matrices, white
//! balance, black and white levels, orientation, EXIF), from a proxy of
//! the file: a buffer of the file's length holding every byte but the raw
//! image's strips (zero, never touched), with the raw IFD's size set to
//! 1×1 and its crop tags hidden. Its 1×1 frame is then replaced by the
//! reduced one, with the active area and default crop scaled to it.
//!
//! Only uncompressed, chunky strips of 8- or 16-bit integer or 32-bit float
//! samples, one or three per pixel, with one black level per channel and
//! no linearization table, are read this way: the layout film scanners
//! write. Any other frame over the limits stays unsupported.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rawler::imgop::{Dim2, Point, Rect};
use rawler::rawimage::{RawImage, RawImageData};
use rawler::rawsource::RawSource;

use crate::decoder::{RawDecodeError, cancelled};
use crate::details::limits::MAX_VALUE_BYTES;
use crate::details::tiff::{Ifd, Tiff, type_size};

const NEW_SUBFILE_TYPE: u16 = 0x00fe;
const IMAGE_WIDTH: u16 = 0x0100;
const IMAGE_LENGTH: u16 = 0x0101;
const BITS_PER_SAMPLE: u16 = 0x0102;
const COMPRESSION: u16 = 0x0103;
const PHOTOMETRIC: u16 = 0x0106;
const STRIP_OFFSETS: u16 = 0x0111;
const SAMPLES_PER_PIXEL: u16 = 0x0115;
const ROWS_PER_STRIP: u16 = 0x0116;
const STRIP_BYTE_COUNTS: u16 = 0x0117;
const PLANAR_CONFIGURATION: u16 = 0x011c;
const TILE_OFFSETS: u16 = 0x0144;
const SUB_IFDS: u16 = 0x014a;
const SAMPLE_FORMAT: u16 = 0x0153;
const DNG_VERSION: u16 = 0xc612;
const LINEARIZATION_TABLE: u16 = 0xc618;
const BLACK_LEVEL_REPEAT_DIM: u16 = 0xc619;
const BLACK_LEVEL_DELTA_H: u16 = 0xc61b;
const BLACK_LEVEL_DELTA_V: u16 = 0xc61c;
const DEFAULT_CROP_ORIGIN: u16 = 0xc61f;
const DEFAULT_CROP_SIZE: u16 = 0xc620;
const ACTIVE_AREA: u16 = 0xc68d;
const MASKED_AREAS: u16 = 0xc68e;
const LINEAR_RAW: i64 = 34892;
/// The private tag a hidden crop tag is renamed to in the proxy.
const HIDDEN: u16 = 0xfde8;

/// `rawler` 0.7.2's limits (`alloc_image_plain!`): samples in a frame, and
/// samples in a row or rows in a frame.
const RAWLER_MAX_SAMPLES: usize = 500_000_000;
const RAWLER_MAX_SIDE: usize = 50_000;
/// The most a reduced frame may hold, in bytes of decoded samples (`u16`,
/// or `f32` for a float frame): 200 million integer samples, about the
/// largest frame that develops in the memory of a whole-frame develop of a
/// 50-megapixel RGB scan.
pub(crate) const BUDGET_BYTES: usize = 400_000_000;
/// The largest reduction tried.
const MAX_FACTOR: usize = 64;

/// The limits a file is held to; [`Limits::DEFAULT`] but in tests.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub(crate) max_samples: usize,
    pub(crate) max_side: usize,
    pub(crate) budget_bytes: usize,
}

impl Limits {
    pub(crate) const DEFAULT: Self = Self {
        max_samples: RAWLER_MAX_SAMPLES,
        max_side: RAWLER_MAX_SIDE,
        budget_bytes: BUDGET_BYTES,
    };
}

#[cfg(test)]
thread_local! {
    static TEST_LIMITS: std::cell::Cell<Option<Limits>> = const { std::cell::Cell::new(None) };
}

/// Runs `work` with `limits` in place of [`Limits::DEFAULT`] on this
/// thread, so a small synthetic file takes the reduced path.
#[cfg(test)]
pub(crate) fn with_limits<T>(limits: Limits, work: impl FnOnce() -> T) -> T {
    TEST_LIMITS.with(|cell| cell.set(Some(limits)));
    let result = work();
    TEST_LIMITS.with(|cell| cell.set(None));
    result
}

fn limits() -> Limits {
    #[cfg(test)]
    if let Some(limits) = TEST_LIMITS.with(std::cell::Cell::get) {
        return limits;
    }
    Limits::DEFAULT
}

/// A source `rawler` reads: the file, or for a frame over its limits the
/// proxy and how to read the frame reduced.
pub(crate) struct Opened {
    pub(crate) source: RawSource,
    pub(crate) large: Option<Large>,
    /// The file's size and modification time as it was opened.
    pub(crate) stamp: crate::FileStamp,
}

/// Opens `path` for `rawler`: mapped on local macOS volumes, read into memory
/// otherwise, or opened as a proxy for a LinearRaw DNG over `rawler`'s limits.
///
/// Only a `.dng` is probed (no other format is read reduced): its header
/// and IFDs alone are read into a zeroed buffer of the file's length.
/// Untouched pages are never allocated. The rest of the proxy is read
/// only for a frame over the limits.
pub(crate) fn open(path: &Path, cancel: Option<&AtomicBool>) -> Result<Opened, RawDecodeError> {
    let io = |source| RawDecodeError::Io {
        path: path.to_path_buf(),
        source,
    };
    let limits = limits();
    let file_metadata = std::fs::metadata(path).map_err(io)?;
    let stamp = crate::FileStamp::from_metadata(&file_metadata);
    let length = file_metadata.len();
    let dng = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("dng"));
    if dng && length >= 8 {
        let mut file = File::open(path).map_err(io)?;
        if let Some((proxy, large)) = Large::probe(path, &mut file, length, &limits)? {
            let source = RawSource::new_from_shared_vec(Arc::new(proxy)).with_path(path);
            return Ok(Opened {
                source,
                large: Some(large),
                stamp,
            });
        }
    }
    Ok(Opened {
        source: crate::source::open(path, cancel)?,
        large: None,
        stamp,
    })
}

/// How a stored sample is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sample {
    U8,
    U16,
    F32,
}

impl Sample {
    fn bytes(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::U16 => 2,
            Self::F32 => 4,
        }
    }

    /// Bytes per decoded sample (`u16`, or `f32`).
    fn decoded_bytes(self) -> usize {
        match self {
            Self::U8 | Self::U16 => 2,
            Self::F32 => 4,
        }
    }
}

/// A frame over `rawler`'s limits and how it is read reduced.
#[derive(Clone, Debug)]
pub(crate) struct Large {
    path: PathBuf,
    little_endian: bool,
    width: usize,
    height: usize,
    channels: usize,
    sample: Sample,
    rows_per_strip: usize,
    /// Each strip's offset and byte count.
    strips: Vec<(u64, u64)>,
    factor: usize,
    /// `ActiveArea` (top, left, bottom, right) and the default crop
    /// (x, y, width, height relative to it), in stored samples.
    active_area: Option<[f64; 4]>,
    crop: Option<[f64; 4]>,
}

impl Large {
    /// The reduction: each side is divided by it.
    pub(crate) fn factor(&self) -> usize {
        self.factor
    }

    /// The reduced frame's width and height.
    pub(crate) fn reduced_size(&self) -> (usize, usize) {
        (
            self.width.div_ceil(self.factor),
            self.height.div_ceil(self.factor),
        )
    }

    /// The proxy and plan for a LinearRaw DNG over `limits`; `None` for any
    /// other file, which `rawler` reads itself. A DNG over the limits in a
    /// layout not read here is unsupported, with the reason.
    fn probe(
        path: &Path,
        file: &mut File,
        length: u64,
        limits: &Limits,
    ) -> Result<Option<(Vec<u8>, Large)>, RawDecodeError> {
        let io = |source| RawDecodeError::Io {
            path: path.to_path_buf(),
            source,
        };
        let length = usize::try_from(length).map_err(|_| RawDecodeError::UnsupportedCamera {
            message: "the file is too large to address".to_owned(),
        })?;
        let mut proxy = Sparse {
            file,
            bytes: vec![0; length],
        };
        proxy.fill(0, 8).map_err(io)?;
        let Some(tiff) = Tiff::parse(&proxy.bytes) else {
            return Ok(None);
        };
        let little_endian = proxy.bytes[0] == b'I';
        let Some(ifd0) = tiff.u32_at(4) else {
            return Ok(None);
        };
        proxy.fill_ifd(ifd0, little_endian).map_err(io)?;
        let sub_ifds: Vec<u32> = {
            let tiff = Tiff::parse(&proxy.bytes).expect("parsed above");
            let Some(first) = tiff.ifd(ifd0) else {
                return Ok(None);
            };
            if first.entry(DNG_VERSION).is_none() {
                return Ok(None);
            }
            first
                .entry(SUB_IFDS)
                .map(|entry| {
                    (0..entry.count.min(16))
                        .filter_map(|i| entry.int(i))
                        .collect::<Vec<i64>>()
                })
                .unwrap_or_default()
                .into_iter()
                .filter_map(|offset| u32::try_from(offset).ok())
                .collect()
        };
        for &offset in &sub_ifds {
            proxy.fill_ifd(offset, little_endian).map_err(io)?;
        }
        let tiff = Tiff::parse(&proxy.bytes).expect("parsed above");
        let is_raw = |ifd: &Ifd<'_>| {
            ifd.entry(NEW_SUBFILE_TYPE)
                .and_then(|entry| entry.int(0))
                .is_none_or(|kind| kind == 0)
        };
        let Some(raw_at) = std::iter::once(ifd0)
            .chain(sub_ifds)
            .find(|&offset| tiff.ifd(offset).is_some_and(|ifd| is_raw(&ifd)))
        else {
            return Ok(None);
        };
        let raw = tiff.ifd(raw_at).expect("found above");
        let number = |tag: u16| -> Option<usize> { usize::try_from(raw.entry(tag)?.int(0)?).ok() };
        let (Some(width), Some(height)) = (number(IMAGE_WIDTH), number(IMAGE_LENGTH)) else {
            return Ok(None);
        };
        // An empty frame is `rawler`'s to refuse.
        if width == 0 || height == 0 {
            return Ok(None);
        }
        let channels = number(SAMPLES_PER_PIXEL).unwrap_or(1);
        let samples = width.saturating_mul(height).saturating_mul(channels);
        let row_samples = width.saturating_mul(channels);
        if samples <= limits.max_samples
            && row_samples <= limits.max_side
            && height <= limits.max_side
        {
            return Ok(None);
        }
        let refuse = |why: &str| {
            Err(RawDecodeError::UnsupportedCamera {
                message: format!(
                    "a {width}×{height} frame is over the 500 million samples, or 50,000 \
                     samples a side, read whole; {why}"
                ),
            })
        };
        if raw.entry(PHOTOMETRIC).and_then(|entry| entry.int(0)) != Some(LINEAR_RAW) {
            return refuse("only a LinearRaw DNG is read reduced");
        }
        if !matches!(channels, 1 | 3) {
            return refuse("only one or three samples a pixel are read reduced");
        }
        let all = |tag: u16, default: i64| -> Option<i64> {
            let Some(entry) = raw.entry(tag) else {
                return Some(default);
            };
            let first = entry.int(0)?;
            (1..entry.count)
                .all(|i| entry.int(i) == Some(first))
                .then_some(first)
        };
        if all(COMPRESSION, 1) != Some(1) {
            return refuse("only an uncompressed frame is read reduced");
        }
        if all(PLANAR_CONFIGURATION, 1) != Some(1) || raw.entry(TILE_OFFSETS).is_some() {
            return refuse("only chunky strips are read reduced");
        }
        let sample = match (all(BITS_PER_SAMPLE, 1), all(SAMPLE_FORMAT, 1)) {
            (Some(8), Some(1)) => Sample::U8,
            (Some(16), Some(1)) => Sample::U16,
            (Some(32), Some(3)) => Sample::F32,
            _ => {
                return refuse(
                    "only 8- or 16-bit integer or 32-bit float samples are read reduced",
                );
            }
        };
        if raw.entry(LINEARIZATION_TABLE).is_some() {
            return refuse("a frame with a linearization table is not read reduced");
        }
        let repeat = raw.entry(BLACK_LEVEL_REPEAT_DIM);
        if repeat.is_some_and(|entry| (0..entry.count).any(|i| entry.int(i) != Some(1)))
            || raw.entry(BLACK_LEVEL_DELTA_H).is_some()
            || raw.entry(BLACK_LEVEL_DELTA_V).is_some()
        {
            return refuse("a frame whose black level varies by position is not read reduced");
        }
        let decoded = sample.decoded_bytes();
        let fits = |factor: usize| {
            let (w, h) = (width.div_ceil(factor), height.div_ceil(factor));
            let samples = w * h * channels;
            samples <= limits.max_samples
                && w * channels <= limits.max_side
                && h <= limits.max_side
                && samples.saturating_mul(decoded) <= limits.budget_bytes
        };
        let Some(factor) = (2..=MAX_FACTOR).find(|&factor| fits(factor)) else {
            return refuse("it is too large to read even at 1/64 of its size");
        };
        let ints = |tag: u16| -> Option<Vec<u64>> {
            let entry = raw.entry(tag)?;
            (0..entry.count)
                .map(|i| entry.int(i).and_then(|value| u64::try_from(value).ok()))
                .collect()
        };
        let (Some(offsets), Some(counts)) = (ints(STRIP_OFFSETS), ints(STRIP_BYTE_COUNTS)) else {
            return refuse("its strip table is unreadable");
        };
        let rows_per_strip = number(ROWS_PER_STRIP).unwrap_or(height).clamp(1, height);
        if offsets.len() != counts.len() || offsets.len() != height.div_ceil(rows_per_strip) {
            return refuse("its strip table does not match its size");
        }
        let row_bytes = (row_samples * sample.bytes()) as u64;
        for (strip, (&offset, &count)) in offsets.iter().zip(&counts).enumerate() {
            let rows = rows_per_strip.min(height - strip * rows_per_strip) as u64;
            let end = offset.checked_add(rows * row_bytes);
            if count < rows * row_bytes || end.is_none_or(|end| end > length as u64) {
                return Err(RawDecodeError::Malformed {
                    path: path.to_path_buf(),
                    message: format!("strip {strip} is shorter than its rows"),
                });
            }
        }
        let float = |entry: Option<crate::details::tiff::Entry<'_>>, n: usize| {
            let entry = entry?;
            (0..n)
                .map(|i| entry.int(i).map(|v| v as f64).or_else(|| entry.rational(i)))
                .collect::<Option<Vec<f64>>>()
        };
        let active_area = float(raw.entry(ACTIVE_AREA), 4).map(|v| [v[0], v[1], v[2], v[3]]);
        let crop = float(raw.entry(DEFAULT_CROP_ORIGIN), 2)
            .zip(float(raw.entry(DEFAULT_CROP_SIZE), 2))
            .map(|(origin, size)| [origin[0], origin[1], size[0], size[1]]);
        // Positions in the raw IFD to patch: its size to 1×1, and the crop
        // tags renamed so `rawler` reads none against that size.
        let mut patches = Vec::new();
        let entries = usize::from(tiff.u16_at(raw_at as usize).unwrap_or(0));
        for index in 0..entries {
            let at = raw_at as usize + 2 + index * 12;
            let (Some(tag), Some(field_type)) = (tiff.u16_at(at), tiff.u16_at(at + 2)) else {
                continue;
            };
            match tag {
                IMAGE_WIDTH | IMAGE_LENGTH => patches.push(Patch::One { at, field_type }),
                DEFAULT_CROP_ORIGIN | DEFAULT_CROP_SIZE | ACTIVE_AREA | MASKED_AREAS => {
                    patches.push(Patch::Hide { at })
                }
                _ => {}
            }
        }
        let large = Large {
            path: path.to_path_buf(),
            little_endian,
            width,
            height,
            channels,
            sample,
            rows_per_strip,
            strips: offsets.into_iter().zip(counts).collect(),
            factor,
            active_area,
            crop,
        };
        // Everything but the strips, so every other tag, EXIF and maker
        // note reads as in the file.
        let mut ranges: Vec<(u64, u64)> = large
            .strips
            .iter()
            .map(|&(offset, count)| (offset, offset + count))
            .collect();
        ranges.sort_unstable();
        let mut at = 0;
        for (start, end) in ranges {
            if start > at {
                proxy.fill(at as usize, (start - at) as usize).map_err(io)?;
            }
            at = at.max(end);
        }
        if (at as usize) < length {
            proxy.fill(at as usize, length - at as usize).map_err(io)?;
        }
        let mut bytes = proxy.bytes;
        for patch in patches {
            patch.apply(&mut bytes, little_endian);
        }
        Ok(Some((bytes, large)))
    }

    /// Replaces the 1×1 frame `rawler` read from the proxy with the reduced
    /// frame, its active area and default crop scaled to it.
    pub(crate) fn read_into(
        &self,
        raw: &mut RawImage,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), RawDecodeError> {
        let (width, height) = self.reduced_size();
        raw.data = self.reduce(cancel)?;
        raw.width = width;
        raw.height = height;
        let scale = |value: f64, max: usize| {
            ((value / self.factor as f64).round().max(0.0) as usize).min(max)
        };
        let rect = |left: f64, top: f64, right: f64, bottom: f64| {
            let (x0, y0) = (scale(left, width), scale(top, height));
            let (x1, y1) = (scale(right, width).max(x0), scale(bottom, height).max(y0));
            Rect::new(Point::new(x0, y0), Dim2::new(x1 - x0, y1 - y0))
        };
        let (left, top) = match self.active_area {
            Some([top, left, bottom, right]) => {
                raw.active_area = Some(rect(left, top, right, bottom));
                (left, top)
            }
            None => (0.0, 0.0),
        };
        if let Some([x, y, w, h]) = self.crop {
            let (x, y) = (left + x, top + y);
            raw.crop_area = Some(rect(x, y, x + w, y + h));
        }
        Ok(())
    }

    /// Reads the strips row by row, each reduced sample the mean of its
    /// block's stored samples.
    fn reduce(&self, cancel: Option<&AtomicBool>) -> Result<RawImageData, RawDecodeError> {
        let io = |source| RawDecodeError::Io {
            path: self.path.clone(),
            source,
        };
        let mut file = File::open(&self.path).map_err(io)?;
        let factor = self.factor;
        let (out_width, out_height) = self.reduced_size();
        let row_samples = self.width * self.channels;
        let row_bytes = row_samples * self.sample.bytes();
        let out_row = out_width * self.channels;
        let mut sums = vec![0.0_f64; out_row];
        let mut integers = Vec::new();
        let mut floats = Vec::new();
        match self.sample {
            Sample::F32 => floats.reserve_exact(out_row * out_height),
            Sample::U8 | Sample::U16 => integers.reserve_exact(out_row * out_height),
        }
        // Up to 4 MiB of whole rows a read.
        let chunk_rows = (4 << 20) / row_bytes.max(1);
        let mut buffer = vec![0_u8; row_bytes * chunk_rows.max(1)];
        let mut y = 0;
        for (strip, &(offset, _)) in self.strips.iter().enumerate() {
            let rows = self
                .rows_per_strip
                .min(self.height - strip * self.rows_per_strip);
            let mut done = 0;
            while done < rows {
                if cancelled(cancel) {
                    return Err(RawDecodeError::Cancelled);
                }
                let take = (rows - done).min(chunk_rows.max(1));
                let bytes = &mut buffer[..take * row_bytes];
                file.seek(SeekFrom::Start(offset + (done * row_bytes) as u64))
                    .and_then(|_| file.read_exact(bytes))
                    .map_err(io)?;
                for row in bytes.chunks_exact(row_bytes) {
                    self.accumulate(row, &mut sums);
                    y += 1;
                    if y % factor == 0 || y == self.height {
                        let block_rows = (y - 1) % factor + 1;
                        for (x, sum) in sums.iter_mut().enumerate() {
                            let column = x / self.channels;
                            let block_columns = factor.min(self.width - column * factor);
                            let mean = *sum / (block_rows * block_columns) as f64;
                            match self.sample {
                                Sample::F32 => floats.push(mean as f32),
                                Sample::U8 | Sample::U16 => {
                                    integers.push(mean.round().clamp(0.0, 65535.0) as u16)
                                }
                            }
                            *sum = 0.0;
                        }
                    }
                }
                done += take;
            }
        }
        Ok(match self.sample {
            Sample::F32 => RawImageData::Float(floats),
            Sample::U8 | Sample::U16 => RawImageData::Integer(integers),
        })
    }

    /// Adds one stored row's samples into their blocks' sums.
    fn accumulate(&self, row: &[u8], sums: &mut [f64]) {
        let (factor, channels) = (self.factor, self.channels);
        let block = |index: usize| (index / channels / factor) * channels + index % channels;
        match self.sample {
            Sample::U8 => {
                for (index, &value) in row.iter().enumerate() {
                    sums[block(index)] += f64::from(value);
                }
            }
            Sample::U16 => {
                for (index, bytes) in row.chunks_exact(2).enumerate() {
                    let bytes = [bytes[0], bytes[1]];
                    let value = if self.little_endian {
                        u16::from_le_bytes(bytes)
                    } else {
                        u16::from_be_bytes(bytes)
                    };
                    sums[block(index)] += f64::from(value);
                }
            }
            Sample::F32 => {
                for (index, bytes) in row.chunks_exact(4).enumerate() {
                    let bytes = [bytes[0], bytes[1], bytes[2], bytes[3]];
                    let value = if self.little_endian {
                        f32::from_le_bytes(bytes)
                    } else {
                        f32::from_be_bytes(bytes)
                    };
                    // As the developer reads a sample that is not finite.
                    if value.is_finite() {
                        sums[block(index)] += f64::from(value);
                    }
                }
            }
        }
    }
}

/// An edit to the proxy's raw IFD entry at `at`.
#[derive(Clone, Copy, Debug)]
enum Patch {
    /// Its SHORT or LONG value becomes 1.
    One { at: usize, field_type: u16 },
    /// Its tag becomes [`HIDDEN`], which `rawler` does not read.
    Hide { at: usize },
}

impl Patch {
    fn apply(self, bytes: &mut [u8], little_endian: bool) {
        let mut put = |at: usize, value: &[u8]| {
            if let Some(slot) = bytes.get_mut(at..at + value.len()) {
                slot.copy_from_slice(value);
            }
        };
        match self {
            Self::One { at, field_type } => {
                let value: Vec<u8> = match (field_type, little_endian) {
                    (crate::details::tiff::SHORT, true) => 1_u16.to_le_bytes().to_vec(),
                    (crate::details::tiff::SHORT, false) => 1_u16.to_be_bytes().to_vec(),
                    (_, true) => 1_u32.to_le_bytes().to_vec(),
                    (_, false) => 1_u32.to_be_bytes().to_vec(),
                };
                put(at + 8, &value);
            }
            Self::Hide { at } => {
                let tag = if little_endian {
                    HIDDEN.to_le_bytes()
                } else {
                    HIDDEN.to_be_bytes()
                };
                put(at, &tag);
            }
        }
    }
}

/// A file-length buffer filled from the file only where asked.
struct Sparse<'a> {
    file: &'a mut File,
    bytes: Vec<u8>,
}

impl Sparse<'_> {
    /// Reads `length` bytes at `at` (clipped to the file).
    fn fill(&mut self, at: usize, length: usize) -> std::io::Result<()> {
        let end = at.saturating_add(length).min(self.bytes.len());
        if at >= end {
            return Ok(());
        }
        self.file.seek(SeekFrom::Start(at as u64))?;
        self.file.read_exact(&mut self.bytes[at..end])
    }

    /// Reads the IFD at `offset`, then each entry's out-of-line value.
    fn fill_ifd(&mut self, offset: u32, little_endian: bool) -> std::io::Result<()> {
        let at = offset as usize;
        self.fill(at, 2)?;
        let read16 = |bytes: &[u8], at: usize| -> Option<u16> {
            let pair = [*bytes.get(at)?, *bytes.get(at + 1)?];
            Some(if little_endian {
                u16::from_le_bytes(pair)
            } else {
                u16::from_be_bytes(pair)
            })
        };
        let read32 = |bytes: &[u8], at: usize| -> Option<u32> {
            let quad = bytes.get(at..at + 4)?.try_into().ok()?;
            Some(if little_endian {
                u32::from_le_bytes(quad)
            } else {
                u32::from_be_bytes(quad)
            })
        };
        let Some(count) = read16(&self.bytes, at) else {
            return Ok(());
        };
        let count = usize::from(count);
        self.fill(at + 2, count * 12 + 4)?;
        for index in 0..count {
            let entry = at + 2 + index * 12;
            let (Some(field_type), Some(values), Some(offset)) = (
                read16(&self.bytes, entry + 2),
                read32(&self.bytes, entry + 4),
                read32(&self.bytes, entry + 8),
            ) else {
                continue;
            };
            let size = type_size(field_type).and_then(|size| size.checked_mul(values as usize));
            if let Some(size) = size.filter(|&size| size > 4 && size <= MAX_VALUE_BYTES) {
                self.fill(offset as usize, size)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use rawler::rawimage::RawImageData;

    use super::{Limits, with_limits};
    use crate::decoder::{RawDecodeError, RawDecoder};
    use crate::inspect::InspectOptions;
    use crate::samples::{LinearRawDng, LinearSamples};

    /// Limits under which a frame of more than `max_samples` samples is
    /// read reduced.
    fn limits(max_samples: usize) -> Limits {
        Limits {
            max_samples,
            ..Limits::DEFAULT
        }
    }

    /// A scratch file, removed when dropped.
    struct Scratch(std::path::PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn scratch(bytes: &[u8], name: &str) -> (Scratch, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "raw-loader-large-{}-{name}.dng",
            std::process::id()
        ));
        std::fs::write(&path, bytes).expect("writes");
        (Scratch(path.clone()), path)
    }

    fn write(dng: &LinearRawDng, name: &str) -> (Scratch, std::path::PathBuf) {
        scratch(&dng.to_bytes(), name)
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn buffered_and_local_raw_reads_decode_the_same_image() {
        let (_file, path) = write(&LinearRawDng::gradient(37, 23, 3, false), "buffered");
        let parent = path.parent().unwrap();
        let path = parent
            .join("..")
            .join(parent.file_name().unwrap())
            .join(path.file_name().unwrap());
        let opened = super::open(&path, None).expect("opens local RAW");
        let buffered = crate::source::with_buffered(|| super::open(&path, None))
            .expect("opens RAW through ordinary reads");
        // rawler keeps the caller's path for an in-memory source and canonicalizes a mapped one.
        assert_eq!(opened.source.path(), path.canonicalize().unwrap());
        assert_eq!(buffered.source.path(), path);
        assert_eq!(opened.source.buf(), buffered.source.buf());

        let mapped = RawDecoder.decode(&path).expect("decodes mapped RAW");
        let buffered = crate::source::with_buffered(|| RawDecoder.decode(&path))
            .expect("decodes buffered RAW");
        assert_eq!(mapped.metadata().dimensions, buffered.metadata().dimensions);
        match (&mapped.raw.data, &buffered.raw.data) {
            (RawImageData::Integer(mapped), RawImageData::Integer(buffered)) => {
                assert_eq!(mapped, buffered);
            }
            _ => panic!("expected integer samples"),
        }
    }

    /// Each sample of `dng` reduced by `factor`: the mean of its block.
    fn box_means(dng: &LinearRawDng, factor: usize) -> Vec<f64> {
        let (width, height, channels) = (
            dng.width as usize,
            dng.height as usize,
            dng.channels as usize,
        );
        let sample = |x: usize, y: usize, c: usize| {
            let index = (y * width + x) * channels + c;
            match &dng.samples {
                LinearSamples::U16(samples) => f64::from(samples[index]),
                LinearSamples::F32(samples) => f64::from(samples[index]),
            }
        };
        let (out_w, out_h) = (width.div_ceil(factor), height.div_ceil(factor));
        let mut means = Vec::new();
        for by in 0..out_h {
            for bx in 0..out_w {
                for c in 0..channels {
                    let (mut sum, mut n) = (0.0, 0.0);
                    for y in by * factor..((by + 1) * factor).min(height) {
                        for x in bx * factor..((bx + 1) * factor).min(width) {
                            sum += sample(x, y, c);
                            n += 1.0;
                        }
                    }
                    means.push(sum / n);
                }
            }
        }
        means
    }

    /// A frame over the limits decodes at the smallest factor that fits,
    /// each sample the mean of its block (rounded for integers), its active
    /// area and default crop scaled, its colour read from the file; and
    /// inspect reports the same reduced size.
    #[test]
    fn a_frame_over_the_limits_reads_reduced_to_block_means() {
        for (channels, float, rows_per_strip) in [(3, false, 1), (3, true, 4), (1, false, 7)] {
            let mut dng = LinearRawDng::gradient(37, 23, channels, float);
            dng.rows_per_strip = rows_per_strip;
            dng.active_area = Some([1, 2, 23, 37]);
            dng.default_crop = Some([3, 1, 30, 20]);
            let (_dir, path) = write(&dng, &format!("reduced-{channels}-{float}"));
            let whole = RawDecoder.decode(&path).expect("decodes whole");
            assert_eq!(whole.metadata().decode_reduction, None);
            let samples = 37 * 23 * channels as usize;
            for (max_samples, factor) in [(samples - 1, 2), (samples / 5, 3)] {
                let label = format!("{channels} channels, float {float}, factor {factor}");
                let (camera, inspection) = with_limits(limits(max_samples), || {
                    (
                        RawDecoder.decode(&path).expect("decodes reduced"),
                        RawDecoder
                            .inspect(
                                &path,
                                InspectOptions {
                                    embedded_preview: false,
                                },
                            )
                            .expect("inspects reduced"),
                    )
                });
                let (w, h) = (37_usize.div_ceil(factor), 23_usize.div_ceil(factor));
                assert_eq!(
                    camera.metadata().decode_reduction,
                    Some(factor as u32),
                    "{label}"
                );
                assert_eq!((camera.raw.width, camera.raw.height), (w, h), "{label}");
                let dimensions = camera.metadata().dimensions;
                assert_eq!(
                    (dimensions.width() as usize, dimensions.height() as usize),
                    (w, h),
                    "{label}"
                );
                assert_eq!(inspection.capture.dimensions, Some(dimensions), "{label}");
                let means = box_means(&dng, factor);
                match &camera.raw.data {
                    RawImageData::Integer(got) => {
                        assert!(!float, "{label}");
                        let expected: Vec<u16> =
                            means.iter().map(|mean| mean.round() as u16).collect();
                        assert_eq!(got, &expected, "{label}");
                    }
                    RawImageData::Float(got) => {
                        assert!(float, "{label}");
                        let expected: Vec<f32> = means.iter().map(|&mean| mean as f32).collect();
                        assert_eq!(got, &expected, "{label}");
                    }
                }
                let scale = |value: usize| (value as f64 / factor as f64).round() as usize;
                let active = camera.raw.active_area.expect("active area");
                assert_eq!(
                    (active.p.x, active.p.y, active.d.w, active.d.h),
                    (
                        scale(2),
                        scale(1),
                        scale(37) - scale(2),
                        scale(23) - scale(1)
                    ),
                    "{label}"
                );
                let crop = camera.raw.crop_area.expect("crop");
                assert_eq!(
                    (crop.p.x, crop.p.y, crop.d.w, crop.d.h),
                    (
                        scale(5),
                        scale(2),
                        scale(35) - scale(5),
                        scale(22) - scale(2)
                    ),
                    "{label}"
                );
                assert_eq!(camera.raw.cpp, whole.raw.cpp, "{label}");
                assert_eq!(camera.raw.color_matrix, whole.raw.color_matrix, "{label}");
                assert_eq!(camera.raw.whitelevel, whole.raw.whitelevel, "{label}");
                assert_eq!(camera.raw.blacklevel, whole.raw.blacklevel, "{label}");
                assert_eq!(
                    camera.metadata().as_shot_white_balance.map(f32::to_bits),
                    whole.metadata().as_shot_white_balance.map(f32::to_bits),
                    "{label}"
                );
                assert_eq!(camera.metadata().make, whole.metadata().make, "{label}");
                assert_eq!(camera.metadata().model, whole.metadata().model, "{label}");
                crate::RawDeveloper
                    .develop_for_process(&camera, image_domain::ProcessVersion::LATEST)
                    .expect("develops reduced");
            }
        }
    }

    /// The reduction is chosen within the memory budget as well as within
    /// `rawler`'s limits, and a frame too large even at 1/64 is refused.
    #[test]
    fn the_budget_sets_the_factor_and_bounds_what_is_read() {
        let dng = LinearRawDng::gradient(40, 30, 3, false);
        let (_dir, path) = write(&dng, "budget");
        let budget = |budget_bytes| Limits {
            max_samples: 40 * 30 * 3 - 1,
            budget_bytes,
            ..Limits::DEFAULT
        };
        // 2 bytes a sample: 20×15×3 needs 1800 bytes, 14×10×3 840 and
        // 10×8×3 480.
        let camera = with_limits(budget(800), || RawDecoder.decode(&path)).expect("decodes");
        assert_eq!(camera.metadata().decode_reduction, Some(4));
        let refused = with_limits(budget(1), || RawDecoder.decode(&path));
        assert!(
            matches!(
                &refused,
                Err(RawDecodeError::UnsupportedCamera { message })
                    if message.contains("too large to read even at 1/64")
            ),
            "{:?}",
            refused.err()
        );
    }

    /// Over the limits, a layout this module does not read is refused with
    /// the reason; under them, `rawler` reads it as before.
    #[test]
    fn an_unread_layout_over_the_limits_is_refused_with_the_reason() {
        let mut bytes = LinearRawDng::gradient(16, 8, 3, false).to_bytes();
        // Compression (0x0103) 1 → 8 (Deflate): the entry's inline value.
        let entry = (0..)
            .map(|index| 10 + index * 12)
            .find(|&at| bytes[at..at + 2] == 0x0103_u16.to_le_bytes())
            .expect("compression entry");
        bytes[entry + 8..entry + 10].copy_from_slice(&8_u16.to_le_bytes());
        let (_scratch, path) = scratch(&bytes, "deflate");
        let refused = with_limits(limits(16 * 8 * 3 - 1), || RawDecoder.decode(&path));
        assert!(
            matches!(
                &refused,
                Err(RawDecodeError::UnsupportedCamera { message })
                    if message.contains("16×8 frame")
                        && message.contains("only an uncompressed frame is read reduced")
            ),
            "{:?}",
            refused.err()
        );
    }

    /// Reading a reduced frame stops when it is cancelled.
    #[test]
    fn reading_reduced_honours_cancellation() {
        let dng = LinearRawDng::gradient(16, 8, 3, false);
        let (_dir, path) = write(&dng, "cancel");
        let cancel = AtomicBool::new(true);
        let opened =
            with_limits(limits(16 * 8 * 3 - 1), || super::open(&path, None)).expect("opens");
        let large = opened.large.expect("read reduced");
        let mut camera = RawDecoder.decode(&path).expect("decodes whole");
        assert!(matches!(
            large.read_into(&mut camera.raw, Some(&cancel)),
            Err(RawDecodeError::Cancelled)
        ));
    }

    /// A file under the limits is not probed: `rawler` maps it as before.
    #[test]
    fn a_frame_under_the_limits_is_read_whole() {
        let dng = LinearRawDng::gradient(16, 8, 3, true);
        let (_dir, path) = write(&dng, "under");
        let opened = super::open(&path, None).expect("opens");
        assert!(opened.large.is_none());
        let opened = with_limits(limits(16 * 8 * 3), || super::open(&path, None)).expect("opens");
        assert!(opened.large.is_none());
    }

    /// A frame over `rawler`'s 50,000 samples a row is read reduced however
    /// short it is, and so however small the file (#285 review: a
    /// 21165×7055 8-bit RGB scan is 448 MB).
    #[test]
    fn a_wide_short_frame_reads_reduced() {
        let dng = LinearRawDng::gradient(50, 4, 3, false);
        let (_dir, path) = write(&dng, "wide");
        let wide = Limits {
            max_side: 100,
            ..Limits::DEFAULT
        };
        let camera = with_limits(wide, || RawDecoder.decode(&path)).expect("decodes");
        assert_eq!(camera.metadata().decode_reduction, Some(2));
        assert_eq!((camera.raw.width, camera.raw.height), (25, 2));
        let mut tall = LinearRawDng::gradient(4, 50, 1, false);
        tall.rows_per_strip = 3;
        let (_dir, path) = write(&tall, "tall");
        let tall = Limits {
            max_side: 40,
            ..Limits::DEFAULT
        };
        let camera = with_limits(tall, || RawDecoder.decode(&path)).expect("decodes");
        assert_eq!(camera.metadata().decode_reduction, Some(2));
        assert_eq!((camera.raw.width, camera.raw.height), (2, 25));
    }

    /// A frame with no rows or no columns is left to `rawler`, which
    /// refuses to decode it: no panic escapes, in inspect or decode.
    #[test]
    fn an_empty_frame_is_not_read_reduced() {
        for (name, width, height, max_side) in [("no-rows", 40, 0, 30), ("no-columns", 0, 60, 30)] {
            let dng = LinearRawDng::gradient(width, height, 3, false);
            let (_dir, path) = write(&dng, name);
            let limits = Limits {
                max_side,
                ..Limits::DEFAULT
            };
            with_limits(limits, || {
                let opened = super::open(&path, None).expect("opens");
                assert!(opened.large.is_none(), "{name}");
                assert!(RawDecoder.decode(&path).is_err(), "{name}");
                // Inspect is lenient: the file may list with no size.
                if let Ok(inspection) = RawDecoder.inspect(
                    &path,
                    InspectOptions {
                        embedded_preview: false,
                    },
                ) {
                    assert_eq!(inspection.capture.dimensions, None, "{name}");
                }
            });
        }
    }
}
