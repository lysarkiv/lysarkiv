//! The DNG camera profile file format (`.dcp`), from Adobe's public DNG
//! specification 1.7.1.0: a TIFF-structured file whose header has the
//! magic number `0x4352` in place of TIFF's 42 ("IIRC" in little-endian
//! byte order), with the profile's tags in its first IFD.
//!
//! The reader is defensive: every offset and count is bounds-checked
//! against the file, the file size is capped ([`MAX_DCP_BYTES`]) and the
//! tables are validated by [`image_domain::CameraProfile::new`], so a
//! malformed or hostile file is refused, never trusted.

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use image_domain::{
    CameraProfile, HsvTable, Matrix3, ProfileCalibration, ProfileError, ProfileParts,
};

/// The largest `.dcp` file read (real ones are under 2 MiB).
pub const MAX_DCP_BYTES: u64 = 64 * 1024 * 1024;
/// The most IFD entries read.
const MAX_ENTRIES: usize = 4096;
/// The DCP magic number.
pub const DCP_MAGIC: u16 = 0x4352;

pub mod tag {
    pub const UNIQUE_CAMERA_MODEL: u16 = 50708;
    pub const COLOR_MATRIX_1: u16 = 50721;
    pub const COLOR_MATRIX_2: u16 = 50722;
    pub const CALIBRATION_ILLUMINANT_1: u16 = 50778;
    pub const CALIBRATION_ILLUMINANT_2: u16 = 50779;
    pub const PROFILE_CALIBRATION_SIGNATURE: u16 = 50932;
    pub const PROFILE_NAME: u16 = 50936;
    pub const PROFILE_HUE_SAT_MAP_DIMS: u16 = 50937;
    pub const PROFILE_HUE_SAT_MAP_DATA_1: u16 = 50938;
    pub const PROFILE_HUE_SAT_MAP_DATA_2: u16 = 50939;
    pub const PROFILE_TONE_CURVE: u16 = 50940;
    pub const PROFILE_EMBED_POLICY: u16 = 50941;
    pub const PROFILE_COPYRIGHT: u16 = 50942;
    pub const FORWARD_MATRIX_1: u16 = 50964;
    pub const FORWARD_MATRIX_2: u16 = 50965;
    pub const PROFILE_LOOK_TABLE_DIMS: u16 = 50981;
    pub const PROFILE_LOOK_TABLE_DATA: u16 = 50982;
    pub const PROFILE_HUE_SAT_MAP_ENCODING: u16 = 51107;
    pub const PROFILE_LOOK_TABLE_ENCODING: u16 = 51108;
    pub const BASELINE_EXPOSURE_OFFSET: u16 = 51109;
    pub const DEFAULT_BLACK_RENDER: u16 = 51110;
    pub const PROFILE_DYNAMIC_RANGE: u16 = 52551;
}

/// Why a `.dcp` file was refused.
#[derive(Debug)]
pub enum DcpError {
    Io(io::Error),
    /// Not a camera profile: the header is not "IIRC" (or "MMCR").
    NotAProfile,
    /// The file is larger than [`MAX_DCP_BYTES`].
    TooLarge,
    /// An offset, count or type is outside the file or the spec.
    Malformed(&'static str),
    /// A part the reader does not support (for example a four-colour
    /// camera's matrices or a high-dynamic-range profile).
    Unsupported(&'static str),
    Profile(ProfileError),
}

impl fmt::Display for DcpError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::NotAProfile => formatter.write_str("not a DNG camera profile (.dcp)"),
            Self::TooLarge => formatter.write_str("the file is too large for a camera profile"),
            Self::Malformed(what) => write!(formatter, "malformed camera profile: {what}"),
            Self::Unsupported(what) => write!(formatter, "unsupported camera profile: {what}"),
            Self::Profile(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for DcpError {}

impl From<io::Error> for DcpError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ProfileError> for DcpError {
    fn from(error: ProfileError) -> Self {
        Self::Profile(error)
    }
}

#[derive(Clone, Copy)]
struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    /// The value's offset in the file (the entry's own value field when
    /// the value fits in four bytes).
    offset: u64,
}

fn type_size(kind: u16) -> Option<u64> {
    Some(match kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 => 4,
        5 | 10 | 12 => 8,
        _ => return None,
    })
}

impl Entry {
    fn byte_len(&self) -> Option<u64> {
        type_size(self.kind)?.checked_mul(u64::from(self.count))
    }
}

/// Reads a header and IFD from `bytes` (the whole file, or its start).
struct Ifd {
    big_endian: bool,
    entries: Vec<Entry>,
}

fn u16_at(bytes: &[u8], at: usize, big_endian: bool) -> Option<u16> {
    let raw: [u8; 2] = bytes.get(at..at + 2)?.try_into().ok()?;
    Some(if big_endian {
        u16::from_be_bytes(raw)
    } else {
        u16::from_le_bytes(raw)
    })
}

fn u32_at(bytes: &[u8], at: usize, big_endian: bool) -> Option<u32> {
    let raw: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
    Some(if big_endian {
        u32::from_be_bytes(raw)
    } else {
        u32::from_le_bytes(raw)
    })
}

/// The byte order and IFD offset of a `.dcp` header.
fn header(bytes: &[u8]) -> Result<(bool, u64), DcpError> {
    header_with(bytes, DCP_MAGIC)
}

/// The byte order and IFD offset of a header with `magic`.
fn header_with(bytes: &[u8], magic: u16) -> Result<(bool, u64), DcpError> {
    let big_endian = match bytes.get(..2) {
        Some(b"II") => false,
        Some(b"MM") => true,
        _ => return Err(DcpError::NotAProfile),
    };
    if u16_at(bytes, 2, big_endian) != Some(magic) {
        return Err(DcpError::NotAProfile);
    }
    let offset = u32_at(bytes, 4, big_endian).ok_or(DcpError::NotAProfile)?;
    Ok((big_endian, u64::from(offset)))
}

/// Parses the IFD's entries from `ifd` (the count and the entries, read
/// at file offset `at`), checking each value lies inside a file of
/// `file_len` bytes.
fn entries(ifd: &[u8], at: u64, big_endian: bool, file_len: u64) -> Result<Vec<Entry>, DcpError> {
    let count = usize::from(u16_at(ifd, 0, big_endian).ok_or(DcpError::Malformed("IFD"))?);
    if count == 0 || count > MAX_ENTRIES {
        return Err(DcpError::Malformed("IFD entry count"));
    }
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let base = 2 + 12 * index;
        let field = |offset: usize| u16_at(ifd, base + offset, big_endian);
        let (Some(tag), Some(kind), Some(count), Some(value)) = (
            field(0),
            field(2),
            u32_at(ifd, base + 4, big_endian),
            u32_at(ifd, base + 8, big_endian),
        ) else {
            return Err(DcpError::Malformed("IFD entries"));
        };
        let mut entry = Entry {
            tag,
            kind,
            count,
            offset: at + base as u64 + 8,
        };
        let Some(length) = entry.byte_len() else {
            // Unknown types are skipped, as TIFF readers do.
            continue;
        };
        if length > 4 {
            entry.offset = u64::from(value);
        }
        let end = entry
            .offset
            .checked_add(length)
            .ok_or(DcpError::Malformed("tag offset"))?;
        if end > file_len {
            return Err(DcpError::Malformed("tag outside the file"));
        }
        entries.push(entry);
    }
    Ok(entries)
}

impl Ifd {
    fn parse(bytes: &[u8]) -> Result<Self, DcpError> {
        Self::parse_with(bytes, DCP_MAGIC)
    }

    /// The first IFD of a file whose header has `magic`.
    fn parse_with(bytes: &[u8], magic: u16) -> Result<Self, DcpError> {
        let (big_endian, at) = header_with(bytes, magic)?;
        let start = usize::try_from(at).map_err(|_| DcpError::Malformed("IFD offset"))?;
        let ifd = bytes
            .get(start..)
            .ok_or(DcpError::Malformed("IFD offset"))?;
        let entries = entries(ifd, at, big_endian, bytes.len() as u64)?;
        Ok(Self {
            big_endian,
            entries,
        })
    }

    fn find(&self, tag: u16) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.tag == tag)
    }
}

struct Values<'a> {
    bytes: &'a [u8],
    ifd: &'a Ifd,
}

impl Values<'_> {
    fn raw(&self, entry: &Entry) -> &[u8] {
        let start = entry.offset as usize;
        // In bounds: checked when the IFD was parsed.
        &self.bytes[start..start + entry.byte_len().unwrap_or(0) as usize]
    }

    fn text(&self, tag: u16) -> Option<String> {
        let entry = self.ifd.find(tag)?;
        if !matches!(entry.kind, 1 | 2 | 7) {
            return None;
        }
        let raw = self.raw(entry);
        let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
        let text = String::from_utf8_lossy(&raw[..end]).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }

    /// The tag's values as numbers, whatever their numeric type.
    fn numbers(&self, tag: u16) -> Result<Option<Vec<f64>>, DcpError> {
        let Some(entry) = self.ifd.find(tag) else {
            return Ok(None);
        };
        let raw = self.raw(entry);
        let big = self.ifd.big_endian;
        let u16_of = |at: usize| u16_at(raw, at, big).unwrap_or(0);
        let u32_of = |at: usize| u32_at(raw, at, big).unwrap_or(0);
        let count = entry.count as usize;
        let values: Vec<f64> = match entry.kind {
            1 | 7 => raw.iter().map(|value| f64::from(*value)).collect(),
            6 => raw.iter().map(|value| f64::from(*value as i8)).collect(),
            3 => (0..count).map(|i| f64::from(u16_of(2 * i))).collect(),
            8 => (0..count)
                .map(|i| f64::from(u16_of(2 * i) as i16))
                .collect(),
            4 => (0..count).map(|i| f64::from(u32_of(4 * i))).collect(),
            9 => (0..count)
                .map(|i| f64::from(u32_of(4 * i) as i32))
                .collect(),
            11 => (0..count)
                .map(|i| f64::from(f32::from_bits(u32_of(4 * i))))
                .collect(),
            12 => (0..count)
                .map(|i| {
                    let (high, low) = (u32_of(8 * i), u32_of(8 * i + 4));
                    let bits = if big {
                        (u64::from(high) << 32) | u64::from(low)
                    } else {
                        (u64::from(low) << 32) | u64::from(high)
                    };
                    f64::from_bits(bits)
                })
                .collect(),
            5 | 10 => (0..count)
                .map(|i| {
                    let (numerator, denominator) = (u32_of(8 * i), u32_of(8 * i + 4));
                    if entry.kind == 5 {
                        f64::from(numerator) / f64::from(denominator)
                    } else {
                        f64::from(numerator as i32) / f64::from(denominator as i32)
                    }
                })
                .collect(),
            _ => return Err(DcpError::Malformed("tag type")),
        };
        if values.iter().any(|value| !value.is_finite()) {
            return Err(DcpError::Malformed("a value that is not finite"));
        }
        Ok(Some(values))
    }

    fn integer(&self, tag: u16) -> Result<Option<u32>, DcpError> {
        Ok(match self.numbers(tag)?.as_deref() {
            Some([value, ..]) if *value >= 0.0 && *value <= f64::from(u32::MAX) => {
                Some(*value as u32)
            }
            Some(_) => return Err(DcpError::Malformed("an integer tag")),
            None => None,
        })
    }

    fn matrix(&self, tag: u16) -> Result<Option<Matrix3>, DcpError> {
        match self.numbers(tag)? {
            None => Ok(None),
            Some(values) if values.len() == 9 => Ok(Some(std::array::from_fn(|row| {
                std::array::from_fn(|column| values[row * 3 + column] as f32)
            }))),
            Some(values) if values.len() == 12 => {
                Err(DcpError::Unsupported("four-colour camera matrices"))
            }
            Some(_) => Err(DcpError::Malformed("a matrix")),
        }
    }

    fn table(
        &self,
        dims_tag: u16,
        data_tag: u16,
        encoding_tag: u16,
        which: &'static str,
    ) -> Result<Option<HsvTable>, DcpError> {
        let Some(data) = self.numbers(data_tag)? else {
            return Ok(None);
        };
        let dims = self
            .numbers(dims_tag)?
            .ok_or(DcpError::Malformed("an HSV table without dimensions"))?;
        let [hue, saturation, value] = dims.as_slice() else {
            return Err(DcpError::Malformed("HSV table dimensions"));
        };
        let dim = |value: f64| {
            (value >= 0.0 && value <= f64::from(u32::MAX))
                .then_some(value as u32)
                .ok_or(DcpError::Malformed("HSV table dimensions"))
        };
        let dims = [dim(*hue)?, dim(*saturation)?, dim(*value)?];
        if data.len() % 3 != 0 {
            return Err(DcpError::Malformed("HSV table data"));
        }
        let entries = data
            .chunks_exact(3)
            .map(|entry| [entry[0] as f32, entry[1] as f32, entry[2] as f32])
            .collect();
        let srgb = self.integer(encoding_tag)? == Some(1);
        Ok(Some(HsvTable::new(dims, srgb, entries, which)?))
    }
}

/// The profile in a `.dcp` file's bytes.
pub fn parse(bytes: &[u8]) -> Result<CameraProfile, DcpError> {
    if bytes.len() as u64 > MAX_DCP_BYTES {
        return Err(DcpError::TooLarge);
    }
    let ifd = Ifd::parse(bytes)?;
    Ok(CameraProfile::new(parts_of(&Values { bytes, ifd: &ifd })?)?)
}

/// The camera profile a DNG embeds (#284): the profile tags of its IFD0,
/// read as a `.dcp` file's are. The parts are not validated yet, so a
/// caller can adjust them first (fold the file's `AnalogBalance` into the
/// colour matrices, say) before [`CameraProfile::new`]. Fails as
/// [`parse`] does, and with [`DcpError::NotAProfile`] for a file that is
/// not a TIFF.
pub fn parse_dng(bytes: &[u8]) -> Result<ProfileParts, DcpError> {
    const TIFF_MAGIC: u16 = 42;
    let ifd = Ifd::parse_with(bytes, TIFF_MAGIC)?;
    parts_of(&Values { bytes, ifd: &ifd })
}

/// The profile tags of an IFD.
fn parts_of(values: &Values<'_>) -> Result<ProfileParts, DcpError> {
    let ifd = values.ifd;
    // ProfileDynamicRange: SHORT version, SHORT range (1 is HDR), FLOAT
    // hint, as eight undefined bytes in the file's byte order.
    if let Some(entry) = ifd.find(tag::PROFILE_DYNAMIC_RANGE)
        && u16_at(values.raw(entry), 2, ifd.big_endian) == Some(1)
    {
        return Err(DcpError::Unsupported("high-dynamic-range profiles"));
    }
    let color_1 = values
        .matrix(tag::COLOR_MATRIX_1)?
        .ok_or(DcpError::Profile(ProfileError::MissingColorMatrix))?;
    let illuminant = |tag| -> Result<u16, DcpError> {
        Ok(values
            .integer(tag)?
            .map_or(0, |value| u16::try_from(value).unwrap_or(0)))
    };
    let mut calibrations = vec![ProfileCalibration {
        illuminant: illuminant(tag::CALIBRATION_ILLUMINANT_1)?,
        color_matrix: color_1,
        forward_matrix: values.matrix(tag::FORWARD_MATRIX_1)?,
    }];
    if let Some(color_2) = values.matrix(tag::COLOR_MATRIX_2)? {
        calibrations.push(ProfileCalibration {
            illuminant: illuminant(tag::CALIBRATION_ILLUMINANT_2)?,
            color_matrix: color_2,
            forward_matrix: values.matrix(tag::FORWARD_MATRIX_2)?,
        });
    }
    let mut hue_sat_maps = Vec::new();
    let first = values.table(
        tag::PROFILE_HUE_SAT_MAP_DIMS,
        tag::PROFILE_HUE_SAT_MAP_DATA_1,
        tag::PROFILE_HUE_SAT_MAP_ENCODING,
        "ProfileHueSatMapData1",
    )?;
    let second = values.table(
        tag::PROFILE_HUE_SAT_MAP_DIMS,
        tag::PROFILE_HUE_SAT_MAP_DATA_2,
        tag::PROFILE_HUE_SAT_MAP_ENCODING,
        "ProfileHueSatMapData2",
    )?;
    match (first, second) {
        (Some(first), Some(second)) if calibrations.len() == 2 => {
            hue_sat_maps.extend([first, second]);
        }
        (Some(only), _) | (None, Some(only)) => hue_sat_maps.push(only),
        (None, None) => {}
    }
    let tone_curve = match values.numbers(tag::PROFILE_TONE_CURVE)? {
        Some(numbers) if numbers.len() % 2 == 0 => Some(
            numbers
                .chunks_exact(2)
                .map(|pair| [pair[0] as f32, pair[1] as f32])
                .collect(),
        ),
        Some(_) => return Err(DcpError::Malformed("ProfileToneCurve")),
        None => None,
    };
    let baseline_exposure_offset = match values.numbers(tag::BASELINE_EXPOSURE_OFFSET)? {
        Some(numbers) => numbers.first().copied().unwrap_or(0.0) as f32,
        None => 0.0,
    };
    let parts = ProfileParts {
        name: values.text(tag::PROFILE_NAME).unwrap_or_default(),
        camera_model: values.text(tag::UNIQUE_CAMERA_MODEL).unwrap_or_default(),
        calibrations,
        hue_sat_maps,
        look_table: values.table(
            tag::PROFILE_LOOK_TABLE_DIMS,
            tag::PROFILE_LOOK_TABLE_DATA,
            tag::PROFILE_LOOK_TABLE_ENCODING,
            "ProfileLookTableData",
        )?,
        tone_curve,
        baseline_exposure_offset,
        default_black_render: values.integer(tag::DEFAULT_BLACK_RENDER)?,
        embed_policy: values.integer(tag::PROFILE_EMBED_POLICY)?,
        copyright: values.text(tag::PROFILE_COPYRIGHT),
    };
    Ok(parts)
}

/// What the library index needs of a profile, read from its header and IFD
/// alone (a few hundred bytes, not the tables).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DcpHeader {
    /// ProfileName; empty when the file has none.
    pub name: String,
    /// UniqueCameraModel.
    pub camera_model: String,
    /// ProfileCopyright; empty when the file has none.
    pub copyright: String,
}

/// Reads a profile's name and camera from its file without reading its
/// tables.
pub fn read_header(path: &Path) -> Result<DcpHeader, DcpError> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len > MAX_DCP_BYTES {
        return Err(DcpError::TooLarge);
    }
    let mut start = [0_u8; 8];
    file.read_exact(&mut start)
        .map_err(|_| DcpError::NotAProfile)?;
    let (big_endian, at) = header(&start)?;
    file.seek(SeekFrom::Start(at))?;
    let mut count = [0_u8; 2];
    file.read_exact(&mut count)
        .map_err(|_| DcpError::Malformed("IFD offset"))?;
    let count = usize::from(u16_at(&count, 0, big_endian).unwrap_or(0));
    if count == 0 || count > MAX_ENTRIES {
        return Err(DcpError::Malformed("IFD entry count"));
    }
    let mut ifd = vec![0_u8; 2 + 12 * count];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut ifd)
        .map_err(|_| DcpError::Malformed("IFD entries"))?;
    let entries = entries(&ifd, at, big_endian, file_len)?;
    if !entries.iter().any(|entry| entry.tag == tag::COLOR_MATRIX_1) {
        return Err(DcpError::Profile(ProfileError::MissingColorMatrix));
    }
    let mut text = |tag: u16| -> Result<String, DcpError> {
        let Some(entry) = entries
            .iter()
            .find(|entry| entry.tag == tag && matches!(entry.kind, 1 | 2 | 7))
        else {
            return Ok(String::new());
        };
        let length = entry.byte_len().unwrap_or(0).min(4096) as usize;
        let mut raw = vec![0_u8; length];
        file.seek(SeekFrom::Start(entry.offset))?;
        file.read_exact(&mut raw)?;
        let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
        Ok(String::from_utf8_lossy(&raw[..end]).trim().to_owned())
    };
    Ok(DcpHeader {
        name: text(tag::PROFILE_NAME)?,
        camera_model: text(tag::UNIQUE_CAMERA_MODEL)?,
        copyright: text(tag::PROFILE_COPYRIGHT)?,
    })
}

/// Writes `parts` as a little-endian `.dcp` file: the format [`parse`]
/// reads, used for synthetic test and demo profiles (never to copy one).
pub fn write(parts: &ProfileParts) -> Vec<u8> {
    enum Value {
        Ascii(String),
        Short(u16),
        Long(Vec<u32>),
        SRational(Vec<f32>),
        Float(Vec<f32>),
    }
    let mut tags: Vec<(u16, Value)> = Vec::new();
    let srational = |matrix: &Matrix3| Value::SRational(matrix.iter().flatten().copied().collect());
    tags.push((
        tag::UNIQUE_CAMERA_MODEL,
        Value::Ascii(parts.camera_model.clone()),
    ));
    let illuminants = [tag::CALIBRATION_ILLUMINANT_1, tag::CALIBRATION_ILLUMINANT_2];
    let colors = [tag::COLOR_MATRIX_1, tag::COLOR_MATRIX_2];
    let forwards = [tag::FORWARD_MATRIX_1, tag::FORWARD_MATRIX_2];
    for (index, calibration) in parts.calibrations.iter().take(2).enumerate() {
        tags.push((colors[index], srational(&calibration.color_matrix)));
        tags.push((illuminants[index], Value::Short(calibration.illuminant)));
        if let Some(forward) = &calibration.forward_matrix {
            tags.push((forwards[index], srational(forward)));
        }
    }
    tags.push((tag::PROFILE_NAME, Value::Ascii(parts.name.clone())));
    let flatten =
        |table: &HsvTable| Value::Float(table.entries().iter().flatten().copied().collect());
    if let Some(first) = parts.hue_sat_maps.first() {
        tags.push((
            tag::PROFILE_HUE_SAT_MAP_DIMS,
            Value::Long(first.dims().to_vec()),
        ));
        tags.push((tag::PROFILE_HUE_SAT_MAP_DATA_1, flatten(first)));
        if let Some(second) = parts.hue_sat_maps.get(1) {
            tags.push((tag::PROFILE_HUE_SAT_MAP_DATA_2, flatten(second)));
        }
        if first.srgb_value() {
            tags.push((tag::PROFILE_HUE_SAT_MAP_ENCODING, Value::Long(vec![1])));
        }
    }
    if let Some(curve) = &parts.tone_curve {
        tags.push((
            tag::PROFILE_TONE_CURVE,
            Value::Float(curve.iter().flatten().copied().collect()),
        ));
    }
    if let Some(policy) = parts.embed_policy {
        tags.push((tag::PROFILE_EMBED_POLICY, Value::Long(vec![policy])));
    }
    if let Some(copyright) = &parts.copyright {
        tags.push((tag::PROFILE_COPYRIGHT, Value::Ascii(copyright.clone())));
    }
    if let Some(look) = &parts.look_table {
        tags.push((
            tag::PROFILE_LOOK_TABLE_DIMS,
            Value::Long(look.dims().to_vec()),
        ));
        tags.push((tag::PROFILE_LOOK_TABLE_DATA, flatten(look)));
        if look.srgb_value() {
            tags.push((tag::PROFILE_LOOK_TABLE_ENCODING, Value::Long(vec![1])));
        }
    }
    if parts.baseline_exposure_offset != 0.0 {
        tags.push((
            tag::BASELINE_EXPOSURE_OFFSET,
            Value::SRational(vec![parts.baseline_exposure_offset]),
        ));
    }
    if let Some(black) = parts.default_black_render {
        tags.push((tag::DEFAULT_BLACK_RENDER, Value::Long(vec![black])));
    }
    tags.sort_by_key(|(tag, _)| *tag);

    let ifd_len = 2 + 12 * tags.len() + 4;
    let mut data: Vec<u8> = Vec::new();
    let data_start = 8 + ifd_len;
    let mut ifd: Vec<u8> = Vec::with_capacity(ifd_len);
    ifd.extend_from_slice(&(tags.len() as u16).to_le_bytes());
    for (tag, value) in &tags {
        let (kind, count, bytes): (u16, usize, Vec<u8>) = match value {
            Value::Ascii(text) => {
                let mut bytes = text.as_bytes().to_vec();
                bytes.push(0);
                (2, bytes.len(), bytes)
            }
            Value::Short(value) => (3, 1, value.to_le_bytes().to_vec()),
            Value::Long(values) => (
                4,
                values.len(),
                values
                    .iter()
                    .flat_map(|value| value.to_le_bytes())
                    .collect(),
            ),
            Value::Float(values) => (
                11,
                values.len(),
                values
                    .iter()
                    .flat_map(|value| value.to_le_bytes())
                    .collect(),
            ),
            Value::SRational(values) => (
                10,
                values.len(),
                values
                    .iter()
                    .flat_map(|value| {
                        let denominator = 1_000_000_i32;
                        let numerator = (f64::from(*value) * f64::from(denominator)).round() as i32;
                        [numerator.to_le_bytes(), denominator.to_le_bytes()].concat()
                    })
                    .collect(),
            ),
        };
        ifd.extend_from_slice(&tag.to_le_bytes());
        ifd.extend_from_slice(&kind.to_le_bytes());
        ifd.extend_from_slice(&(count as u32).to_le_bytes());
        if bytes.len() <= 4 {
            let mut inline = [0_u8; 4];
            inline[..bytes.len()].copy_from_slice(&bytes);
            ifd.extend_from_slice(&inline);
        } else {
            if data.len() % 2 == 1 {
                data.push(0);
            }
            let offset = (data_start + data.len()) as u32;
            ifd.extend_from_slice(&offset.to_le_bytes());
            data.extend_from_slice(&bytes);
        }
    }
    ifd.extend_from_slice(&0_u32.to_le_bytes());
    let mut file = Vec::with_capacity(8 + ifd.len() + data.len());
    file.extend_from_slice(b"II");
    file.extend_from_slice(&DCP_MAGIC.to_le_bytes());
    file.extend_from_slice(&8_u32.to_le_bytes());
    file.extend_from_slice(&ifd);
    file.extend_from_slice(&data);
    file
}
