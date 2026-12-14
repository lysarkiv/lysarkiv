//! Read-only photo metadata for the Info panel (#191, phase 1): EXIF, the
//! Fujifilm maker notes' recipe, the Nikon maker notes' Picture Control
//! (#274), embedded IPTC-IIM and XMP, and existing `.xmp` sidecars, into
//! [`photo_metadata::PhotoDetails`].
//!
//! Clean-room and bounded: tag ids come from the published EXIF 2.32
//! (CIPA DC-008), TIFF 6.0, IPTC-IIM 4.2 and XMP (ISO 16684-1)
//! specifications, and the Fujifilm and Nikon maker-note ids from
//! ExifTool's published FujiFilm and Nikon tag tables, checked against
//! exiftool dumps used as a black box.
//! No exiftool, Exiv2 or LibRaw code is used. Every read is bounds-checked
//! and capped ([`limits`]); malformed or oversized data reads as absent and
//! never fails the inspection.

mod fujifilm;
mod iptc;
mod jpeg;
pub(crate) mod nikon;
mod orientation;
mod sidecar_write;
pub(crate) mod tiff;
mod xmp;

use std::path::{Path, PathBuf};

use photo_metadata::{
    CameraDetails, CaptureDetails, Descriptive, ExposureDetails, GpsPosition, LensSpecification,
    PhotoDetails, Sidecar, SidecarStamp,
};

use tiff::{Ifd, Tiff};

pub use orientation::{read_file_orientation, read_orientation};
pub use sidecar_write::{
    SIDECAR_BACKUP_SUFFIX, SidecarBackup, SidecarExisting, SidecarExpectation, SidecarInstall,
    SidecarWrite, SidecarWriteError, SidecarWritten, sidecar_path_for_writing, write_xmp_sidecar,
    write_xmp_sidecar_with,
};
pub use xmp::merge::{MergeError, SidecarField, SidecarUpdate, merge_xmp_packet};
pub use xmp::{XmpProperty, XmpValue};

pub(crate) mod limits {
    /// Entries in one IFD.
    pub(crate) const MAX_IFD_ENTRIES: usize = 1024;
    /// One TIFF entry's value.
    pub(crate) const MAX_VALUE_BYTES: usize = 4 << 20;
    /// One text value, in UTF-8 bytes.
    pub(crate) const MAX_TEXT: usize = 4096;
    /// Keywords, creators or array items.
    pub(crate) const MAX_LIST: usize = 1024;
    /// An XMP packet or sidecar.
    pub(crate) const MAX_XMP: usize = 2 << 20;
    /// Photoshop image resources walked in an `APP13` segment.
    pub(crate) const MAX_RESOURCES: usize = 256;
    /// JPEG marker segments walked before the scan.
    pub(crate) const MAX_JPEG_SEGMENTS: usize = 64;
    /// XML element nesting.
    pub(crate) const MAX_DEPTH: usize = 64;
    /// XML elements in one packet.
    pub(crate) const MAX_ELEMENTS: usize = 65_536;
}

const RAF_MAGIC: &[u8] = b"FUJIFILMCCD-RAW ";
const RAF_JPEG_POINTER: usize = 0x54;

// TIFF IFD0 (TIFF 6.0, EXIF 2.32 §4.6.4).
const IMAGE_DESCRIPTION: u16 = 0x010e;
const SOFTWARE: u16 = 0x0131;
const ARTIST: u16 = 0x013b;
const XMP_PACKET: u16 = 0x02bc;
const COPYRIGHT: u16 = 0x8298;
const IPTC_NAA: u16 = 0x83bb;
const EXIF_IFD: u16 = 0x8769;
const GPS_IFD: u16 = 0x8825;
// Exif IFD.
const EXPOSURE_PROGRAM: u16 = 0x8822;
const DATE_TIME_ORIGINAL: u16 = 0x9003;
const OFFSET_TIME_ORIGINAL: u16 = 0x9011;
const EXPOSURE_BIAS: u16 = 0x9204;
const METERING_MODE: u16 = 0x9207;
const LIGHT_SOURCE: u16 = 0x9208;
const FLASH: u16 = 0x9209;
const MAKER_NOTE: u16 = 0x927c;
const SUBSEC_TIME_ORIGINAL: u16 = 0x9291;
const EXPOSURE_MODE: u16 = 0xa402;
const WHITE_BALANCE: u16 = 0xa403;
const FOCAL_LENGTH_35MM: u16 = 0xa405;
const BODY_SERIAL_NUMBER: u16 = 0xa431;
const LENS_SPECIFICATION: u16 = 0xa432;
const LENS_MAKE: u16 = 0xa433;
const LENS_MODEL: u16 = 0xa434;
const LENS_SERIAL_NUMBER: u16 = 0xa435;
// GPS IFD.
const GPS_LATITUDE_REF: u16 = 1;
const GPS_LATITUDE: u16 = 2;
const GPS_LONGITUDE_REF: u16 = 3;
const GPS_LONGITUDE: u16 = 4;
const GPS_ALTITUDE_REF: u16 = 5;
const GPS_ALTITUDE: u16 = 6;

/// The metadata of a supported RAW file's bytes: a RAF (from its embedded
/// JPEG), a TIFF-based RAW such as PEF, or a JPEG. Anything else is empty.
pub fn read_metadata(file: &[u8]) -> PhotoDetails {
    if file.starts_with(RAF_MAGIC) {
        return raf_jpeg(file).map(read_jpeg_metadata).unwrap_or_default();
    }
    if file.starts_with(&[0xff, 0xd8]) {
        return read_jpeg_metadata(file);
    }
    let Some(tiff) = Tiff::parse(file) else {
        return PhotoDetails::default();
    };
    let mut exif = read_exif(tiff);
    exif.details.embedded_gps = exif.xmp.and_then(xmp::gps);
    let xmp = exif.xmp.and_then(xmp::read);
    let iptc = exif.iptc.map(iptc::read);
    exif.details.embedded = merge(xmp, iptc, exif.descriptive);
    exif.details
}

/// The metadata in a JPEG's Exif, XMP and IPTC segments.
pub fn read_jpeg_metadata(jpeg: &[u8]) -> PhotoDetails {
    let segments = jpeg::segments(jpeg);
    let mut exif = segments
        .exif
        .and_then(Tiff::parse)
        .map(read_exif)
        .unwrap_or_default();
    let packet = segments.xmp.or(exif.xmp);
    exif.details.embedded_gps = packet.and_then(xmp::gps);
    let xmp = packet.and_then(xmp::read);
    let iptc = segments
        .photoshop
        .and_then(iptc::from_resources)
        .or(exif.iptc)
        .map(iptc::read);
    exif.details.embedded = merge(xmp, iptc, exif.descriptive);
    exif.details
}

/// The descriptive fields of an XMP packet; `None` when malformed or
/// oversized.
pub fn read_xmp_packet(packet: &[u8]) -> Option<Descriptive> {
    xmp::read(packet)
}

/// Every top-level property of an XMP packet, for readers of namespaces
/// other than the descriptive ones (Lightroom develop presets, #175);
/// `None` when malformed or oversized.
pub fn read_xmp_properties(packet: &[u8]) -> Option<Vec<XmpProperty>> {
    xmp::properties(packet)
}

/// An existing `.xmp` sidecar of `photo`, read-only: `NAME.xmp` (as
/// Lightroom and Capture One write it), else `NAME.EXT.xmp` (darktable).
/// A paired JPEG or DNG prefers its own readable `NAME.EXT.xmp`, but
/// keeps reading the shared sidecar until its own is available.
/// A missing, unreadable, oversized or malformed sidecar is `None`.
pub fn read_xmp_sidecar(photo: &Path) -> Option<Sidecar> {
    let mut candidates = sidecar_candidates(photo);
    if candidates.last().is_some_and(|path| path.is_file())
        && sidecar_write::uses_private_sidecar(photo)
    {
        candidates.rotate_right(1);
    }
    candidates.into_iter().find_map(|path| {
        let metadata = std::fs::metadata(&path).ok()?;
        if !metadata.is_file() || metadata.len() > limits::MAX_XMP as u64 {
            return None;
        }
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(&path)
            .ok()?
            .take(limits::MAX_XMP as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        Some(Sidecar {
            file_name: path.file_name()?.to_string_lossy().into_owned(),
            descriptive: xmp::read(&bytes)?,
            gps: xmp::gps(&bytes),
        })
    })
}

/// Stats all candidates, so creation, removal and priority changes are noticed.
pub fn xmp_sidecar_stamps(photo: &Path) -> Vec<SidecarStamp> {
    sidecar_candidates(photo)
        .into_iter()
        .filter_map(|path| {
            let metadata = std::fs::metadata(&path).ok()?;
            if !metadata.is_file() {
                return None;
            }
            let modified = metadata
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?;
            Some(SidecarStamp {
                file_name: path.file_name()?.to_string_lossy().into_owned(),
                byte_size: metadata.len(),
                modified_ns: i64::try_from(modified.as_nanos()).ok()?,
            })
        })
        .collect()
}

fn sidecar_candidates(photo: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![photo.with_extension("xmp"), photo.with_extension("XMP")];
    if let Some(name) = photo.file_name() {
        let mut name = name.to_os_string();
        name.push(".xmp");
        candidates.push(photo.with_file_name(name));
    }
    candidates.dedup();
    candidates
}

/// XMP over IPTC-IIM over EXIF, field by field.
fn merge(xmp: Option<Descriptive>, iptc: Option<Descriptive>, exif: Descriptive) -> Descriptive {
    let iptc = iptc.unwrap_or_default().or(&exif);
    xmp.unwrap_or_default().or(&iptc)
}

fn raf_jpeg(file: &[u8]) -> Option<&[u8]> {
    let word = |at: usize| -> Option<usize> {
        let bytes = file.get(at..at + 4)?;
        usize::try_from(u32::from_be_bytes(bytes.try_into().ok()?)).ok()
    };
    let (offset, length) = (word(RAF_JPEG_POINTER)?, word(RAF_JPEG_POINTER + 4)?);
    file.get(offset..offset.checked_add(length)?)
}

#[derive(Default)]
struct Exif<'a> {
    details: PhotoDetails,
    descriptive: Descriptive,
    xmp: Option<&'a [u8]>,
    iptc: Option<&'a [u8]>,
}

fn read_exif(tiff: Tiff<'_>) -> Exif<'_> {
    let Some(ifd0) = tiff.first_ifd() else {
        return Exif::default();
    };
    let exif = ifd0.sub_ifd(EXIF_IFD);
    let text = |ifd: Option<Ifd<'_>>, tag| ifd.and_then(|ifd| ifd.entry(tag)?.text());
    let short = |ifd: Option<Ifd<'_>>, tag| ifd.and_then(|ifd| ifd.entry(tag)?.uint16());
    let camera = CameraDetails {
        serial_number: text(exif, BODY_SERIAL_NUMBER),
        firmware: text(Some(ifd0), SOFTWARE),
        lens_make: text(exif, LENS_MAKE),
        lens_model: text(exif, LENS_MODEL),
        lens_serial_number: text(exif, LENS_SERIAL_NUMBER),
        lens_specification: exif.and_then(lens_specification),
    };
    let exposure = ExposureDetails {
        exposure_bias_ev: exif.and_then(|ifd| ifd.entry(EXPOSURE_BIAS)?.rational(0)),
        metering_mode: short(exif, METERING_MODE),
        exposure_program: short(exif, EXPOSURE_PROGRAM),
        exposure_mode: short(exif, EXPOSURE_MODE),
        flash: short(exif, FLASH),
        white_balance: short(exif, WHITE_BALANCE),
        light_source: short(exif, LIGHT_SOURCE),
        focal_length_35mm: short(exif, FOCAL_LENGTH_35MM).filter(|mm| *mm > 0),
    };
    let capture = CaptureDetails {
        date_time_original: text(exif, DATE_TIME_ORIGINAL),
        offset_time_original: text(exif, OFFSET_TIME_ORIGINAL),
        subsec_time_original: text(exif, SUBSEC_TIME_ORIGINAL)
            .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit())),
        gps: ifd0.sub_ifd(GPS_IFD).and_then(gps),
    };
    let maker_note = exif
        .and_then(|ifd| ifd.entry(MAKER_NOTE))
        .filter(|note| note.field_type == tiff::UNDEFINED);
    let fujifilm = maker_note.and_then(|note| fujifilm::recipe(note.data));
    let nikon = maker_note.and_then(|note| nikon::picture_control(note.data));
    let descriptive = Descriptive {
        caption: text(Some(ifd0), IMAGE_DESCRIPTION),
        creators: text(Some(ifd0), ARTIST).into_iter().collect(),
        copyright: text(Some(ifd0), COPYRIGHT),
        ..Descriptive::default()
    };
    let bytes = |tag| {
        ifd0.entry(tag)
            .filter(|entry| matches!(entry.field_type, tiff::BYTE | tiff::UNDEFINED | tiff::LONG))
            .map(|entry| entry.data)
    };
    Exif {
        details: PhotoDetails {
            camera,
            exposure,
            capture,
            fujifilm,
            nikon,
            ..PhotoDetails::default()
        },
        descriptive,
        xmp: bytes(XMP_PACKET),
        iptc: bytes(IPTC_NAA),
    }
}

fn lens_specification(exif: Ifd<'_>) -> Option<LensSpecification> {
    let entry = exif.entry(LENS_SPECIFICATION)?;
    if entry.count != 4 {
        return None;
    }
    let positive = |index| entry.rational(index).filter(|value| *value > 0.0);
    let (focal_min_mm, focal_max_mm) = (positive(0)?, positive(1)?);
    (focal_max_mm >= focal_min_mm).then(|| LensSpecification {
        focal_min_mm,
        focal_max_mm,
        aperture_at_min: positive(2),
        aperture_at_max: positive(3),
    })
}

fn gps(ifd: Ifd<'_>) -> Option<GpsPosition> {
    let degrees = |tag, reference, positive: &str, negative: &str, limit: f64| -> Option<f64> {
        let entry = ifd.entry(tag)?;
        if entry.count != 3 {
            return None;
        }
        let value = entry.rational(0)? + entry.rational(1)? / 60.0 + entry.rational(2)? / 3600.0;
        if !(0.0..=limit).contains(&value) {
            return None;
        }
        let reference = ifd.entry(reference)?.text()?;
        if reference.eq_ignore_ascii_case(positive) {
            Some(value)
        } else if reference.eq_ignore_ascii_case(negative) {
            Some(-value)
        } else {
            None
        }
    };
    let latitude = degrees(GPS_LATITUDE, GPS_LATITUDE_REF, "N", "S", 90.0)?;
    let longitude = degrees(GPS_LONGITUDE, GPS_LONGITUDE_REF, "E", "W", 180.0)?;
    let altitude_m = ifd
        .entry(GPS_ALTITUDE)
        .and_then(|entry| entry.rational(0))
        .filter(|metres| *metres < 100_000.0)
        .map(
            |metres| match ifd.entry(GPS_ALTITUDE_REF).and_then(|entry| entry.int(0)) {
                Some(1) => -metres,
                _ => metres,
            },
        );
    Some(GpsPosition {
        latitude,
        longitude,
        altitude_m,
    })
}

/// Text in UTF-8 when it is valid UTF-8, else ISO 8859-1; see [`clean`].
fn text(bytes: &[u8]) -> Option<String> {
    match std::str::from_utf8(bytes) {
        Ok(text) => clean(text),
        Err(_) => clean(
            &bytes
                .iter()
                .map(|&byte| char::from(byte))
                .collect::<String>(),
        ),
    }
}

/// Trimmed text without control characters other than newlines and tabs;
/// empty or longer than [`limits::MAX_TEXT`] bytes is `None`.
fn clean(text: &str) -> Option<String> {
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if text.is_empty() || text.len() > limits::MAX_TEXT {
        return None;
    }
    let text: String = text
        .chars()
        .filter(|&c| !c.is_control() || c == '\n' || c == '\t')
        .collect();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests;
