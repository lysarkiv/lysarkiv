//! The EXIF block for exports: camera, lens, capture time, exposure,
//! the descriptive basics and, unless stripped, the GPS position.
//!
//! The block is a little-endian TIFF structure (TIFF 6.0 / EXIF 2.32) with
//! IFD0, an EXIF sub-IFD and an optional GPS sub-IFD. Maker notes and
//! thumbnails and camera/lens serial numbers are never written. `Orientation` is always 1 because exports
//! are rendered upright. EXIF 2.32's text tags are ASCII, so a caption,
//! creator or copyright with other characters is left to the XMP and IPTC
//! segments ([`super::descriptive`]) rather than written lossily.

use image_domain::OutputSpace;
use photo_metadata::{Descriptive, GpsPosition};
use raw_loader::CaptureMetadata;

const BYTE: u16 = 1;
const ASCII: u16 = 2;
const SHORT: u16 = 3;
const LONG: u16 = 4;
const RATIONAL: u16 = 5;
const UNDEFINED: u16 = 7;
const SRATIONAL: u16 = 10;

const TAG_X_RESOLUTION: u16 = 0x011a;
const TAG_Y_RESOLUTION: u16 = 0x011b;
const TAG_RESOLUTION_UNIT: u16 = 0x0128;
const TAG_YCBCR_POSITIONING: u16 = 0x0213;
const TAG_EXPOSURE_PROGRAM: u16 = 0x8822;
const TAG_COMPONENTS_CONFIGURATION: u16 = 0x9101;
const TAG_EXPOSURE_BIAS: u16 = 0x9204;
const TAG_METERING_MODE: u16 = 0x9207;
const TAG_LIGHT_SOURCE: u16 = 0x9208;
const TAG_FLASH: u16 = 0x9209;
const TAG_SUBSEC_TIME_ORIGINAL: u16 = 0x9291;
const TAG_FLASHPIX_VERSION: u16 = 0xa000;
const TAG_EXPOSURE_MODE: u16 = 0xa402;
const TAG_WHITE_BALANCE: u16 = 0xa403;
const TAG_FOCAL_LENGTH_35MM: u16 = 0xa405;
const TAG_LENS_SPECIFICATION: u16 = 0xa432;
const TAG_LENS_MAKE: u16 = 0xa433;

pub(crate) const TAG_MAKE: u16 = 0x010f;
pub(crate) const TAG_MODEL: u16 = 0x0110;
pub(crate) const TAG_IMAGE_DESCRIPTION: u16 = 0x010e;
pub(crate) const TAG_ORIENTATION: u16 = 0x0112;
pub(crate) const TAG_SOFTWARE: u16 = 0x0131;
pub(crate) const TAG_ARTIST: u16 = 0x013b;
pub(crate) const TAG_COPYRIGHT: u16 = 0x8298;
pub(crate) const TAG_EXIF_IFD: u16 = 0x8769;
pub(crate) const TAG_GPS_IFD: u16 = 0x8825;
pub(crate) const TAG_EXPOSURE_TIME: u16 = 0x829a;
pub(crate) const TAG_F_NUMBER: u16 = 0x829d;
pub(crate) const TAG_ISO: u16 = 0x8827;
pub(crate) const TAG_EXIF_VERSION: u16 = 0x9000;
pub(crate) const TAG_DATE_TIME_ORIGINAL: u16 = 0x9003;
pub(crate) const TAG_OFFSET_TIME_ORIGINAL: u16 = 0x9011;
pub(crate) const TAG_FOCAL_LENGTH: u16 = 0x920a;
pub(crate) const TAG_COLOR_SPACE: u16 = 0xa001;
pub(crate) const TAG_PIXEL_X: u16 = 0xa002;
pub(crate) const TAG_PIXEL_Y: u16 = 0xa003;
pub(crate) const TAG_LENS_MODEL: u16 = 0xa434;
pub(crate) const TAG_GPS_VERSION: u16 = 0x0000;
pub(crate) const TAG_GPS_LATITUDE_REF: u16 = 0x0001;
pub(crate) const TAG_GPS_LATITUDE: u16 = 0x0002;
pub(crate) const TAG_GPS_LONGITUDE_REF: u16 = 0x0003;
pub(crate) const TAG_GPS_LONGITUDE: u16 = 0x0004;
pub(crate) const TAG_GPS_ALTITUDE_REF: u16 = 0x0005;
pub(crate) const TAG_GPS_ALTITUDE: u16 = 0x0006;

/// What an export's EXIF block holds besides the capture metadata.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExifExtras<'a> {
    /// `ImageDescription`, `Artist` and `Copyright` come from here.
    pub descriptive: Option<&'a Descriptive>,
    /// Written as a GPS IFD when present.
    pub gps: Option<&'a GpsPosition>,
    /// The file's colour space: EXIF `ColorSpace` is 1 for sRGB and
    /// 0xFFFF (uncalibrated) for Display P3, whose ICC profile says what
    /// the pixels mean, as cameras and phones write it.
    pub colour_space: OutputSpace,
}

struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    data: Vec<u8>,
}

impl Entry {
    fn ascii(tag: u16, text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() || text.len() > 4096 || !text.is_ascii() || text.contains('\0') {
            return None;
        }
        let mut data = text.as_bytes().to_vec();
        data.push(0);
        Some(Self {
            tag,
            kind: ASCII,
            count: data.len() as u32,
            data,
        })
    }

    fn short(tag: u16, value: u16) -> Self {
        Self {
            tag,
            kind: SHORT,
            count: 1,
            data: value.to_le_bytes().to_vec(),
        }
    }

    fn long(tag: u16, value: u32) -> Self {
        Self {
            tag,
            kind: LONG,
            count: 1,
            data: value.to_le_bytes().to_vec(),
        }
    }

    fn rational(tag: u16, numerator: u32, denominator: u32) -> Self {
        Self::rationals(tag, &[(numerator, denominator)])
    }

    fn rationals(tag: u16, values: &[(u32, u32)]) -> Self {
        let mut data = Vec::with_capacity(values.len() * 8);
        for (numerator, denominator) in values {
            data.extend_from_slice(&numerator.to_le_bytes());
            data.extend_from_slice(&denominator.to_le_bytes());
        }
        Self {
            tag,
            kind: RATIONAL,
            count: values.len() as u32,
            data,
        }
    }

    fn bytes(tag: u16, values: &[u8]) -> Self {
        Self {
            tag,
            kind: BYTE,
            count: values.len() as u32,
            data: values.to_vec(),
        }
    }

    fn undefined(tag: u16, data: [u8; 4]) -> Self {
        Self {
            tag,
            kind: UNDEFINED,
            count: 4,
            data: data.to_vec(),
        }
    }

    fn exposure_bias(ev: f64) -> Option<Self> {
        let numerator = (ev * 1_000_000.0).round();
        (f64::from(i32::MIN)..=f64::from(i32::MAX))
            .contains(&numerator)
            .then(|| Self {
                tag: TAG_EXPOSURE_BIAS,
                kind: SRATIONAL,
                count: 1,
                data: [(numerator as i32).to_le_bytes(), 1_000_000i32.to_le_bytes()].concat(),
            })
    }

    /// Tenths, e.g. f/2.8 as 28/10.
    fn tenths(tag: u16, value: f32) -> Option<Self> {
        let tenths = (value * 10.0).round();
        (value.is_finite() && tenths >= 1.0 && tenths < u32::MAX as f32)
            .then(|| Self::rational(tag, tenths as u32, 10))
    }

    fn external_len(&self) -> usize {
        if self.data.len() > 4 {
            self.data.len() + self.data.len() % 2
        } else {
            0
        }
    }
}

fn ifd_len(entries: &[Entry]) -> usize {
    2 + 12 * entries.len() + 4 + entries.iter().map(Entry::external_len).sum::<usize>()
}

/// Appends one IFD, with its out-of-line values right after it.
fn write_ifd(out: &mut Vec<u8>, entries: &mut [Entry]) {
    entries.sort_by_key(|entry| entry.tag);
    let start = out.len();
    let mut data_offset = start + 2 + 12 * entries.len() + 4;
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for entry in entries.iter() {
        out.extend_from_slice(&entry.tag.to_le_bytes());
        out.extend_from_slice(&entry.kind.to_le_bytes());
        out.extend_from_slice(&entry.count.to_le_bytes());
        if entry.data.len() <= 4 {
            let mut inline = [0_u8; 4];
            inline[..entry.data.len()].copy_from_slice(&entry.data);
            out.extend_from_slice(&inline);
        } else {
            out.extend_from_slice(&(data_offset as u32).to_le_bytes());
            data_offset += entry.external_len();
        }
    }
    out.extend_from_slice(&0_u32.to_le_bytes());
    for entry in entries.iter().filter(|entry| entry.data.len() > 4) {
        out.extend_from_slice(&entry.data);
        if entry.data.len() % 2 == 1 {
            out.push(0);
        }
    }
}

/// `YYYY:MM:DD HH:MM:SS`, as EXIF requires.
fn is_exif_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 19
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b':',
            10 => *byte == b' ',
            13 | 16 => *byte == b':',
            _ => byte.is_ascii_digit(),
        })
}

fn is_exif_offset(text: &str) -> bool {
    let bytes = text.as_bytes();
    matches!(bytes, [b'+' | b'-', h1, h2, b':', m1, m2]
        if [h1, h2, m1, m2].into_iter().all(u8::is_ascii_digit) && *m1 <= b'5')
}

fn lens_specification(spec: photo_metadata::LensSpecification) -> Option<Entry> {
    let rational = |value: f64| {
        let scaled = (value * 1000.0).round();
        (1.0..=f64::from(u32::MAX))
            .contains(&scaled)
            .then_some((scaled as u32, 1000))
    };
    if spec.focal_max_mm < spec.focal_min_mm {
        return None;
    }
    Some(Entry::rationals(
        TAG_LENS_SPECIFICATION,
        &[
            rational(spec.focal_min_mm)?,
            rational(spec.focal_max_mm)?,
            spec.aperture_at_min.and_then(rational).unwrap_or((0, 0)),
            spec.aperture_at_max.and_then(rational).unwrap_or((0, 0)),
        ],
    ))
}

/// Degrees, minutes and seconds (to a thousandth) of an absolute angle.
fn dms(degrees: f64) -> [(u32, u32); 3] {
    let thousandths = (degrees.abs() * 3_600_000.0).round() as u64;
    let whole = (thousandths / 3_600_000) as u32;
    let minutes = (thousandths / 60_000 % 60) as u32;
    let seconds = (thousandths % 60_000) as u32;
    [(whole, 1), (minutes, 1), (seconds, 1000)]
}

/// The GPS IFD's entries, or none for a position outside WGS 84's range.
fn gps_entries(gps: &GpsPosition) -> Vec<Entry> {
    let valid = gps.latitude.is_finite()
        && gps.longitude.is_finite()
        && gps.latitude.abs() <= 90.0
        && gps.longitude.abs() <= 180.0;
    if !valid {
        return Vec::new();
    }
    let reference = |tag, text: &str| Entry::ascii(tag, text);
    let mut entries: Vec<Entry> = [
        Some(Entry::bytes(TAG_GPS_VERSION, &[2, 3, 0, 0])),
        reference(
            TAG_GPS_LATITUDE_REF,
            if gps.latitude < 0.0 { "S" } else { "N" },
        ),
        Some(Entry::rationals(TAG_GPS_LATITUDE, &dms(gps.latitude))),
        reference(
            TAG_GPS_LONGITUDE_REF,
            if gps.longitude < 0.0 { "W" } else { "E" },
        ),
        Some(Entry::rationals(TAG_GPS_LONGITUDE, &dms(gps.longitude))),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let Some(altitude) = gps
        .altitude_m
        .filter(|altitude| altitude.is_finite() && altitude.abs() < 1.0e6)
    {
        entries.push(Entry::bytes(
            TAG_GPS_ALTITUDE_REF,
            &[u8::from(altitude < 0.0)],
        ));
        let centimetres = (altitude.abs() * 100.0).round() as u32;
        entries.push(Entry::rational(TAG_GPS_ALTITUDE, centimetres, 100));
    }
    entries
}

/// The TIFF bytes of an EXIF block (without the `Exif\0\0` JPEG prefix) for
/// an upright `width` x `height` export in `extras.colour_space`.
pub fn exif_block(
    capture: &CaptureMetadata,
    extras: ExifExtras<'_>,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let software = concat!("Lysarkiv ", env!("CARGO_PKG_VERSION"));
    let descriptive = extras.descriptive;
    let details = &capture.details;
    let time = capture
        .capture_time
        .as_deref()
        .filter(|time| is_exif_time(time));
    let creators = descriptive
        .map(|descriptive| descriptive.creators.join("; "))
        .unwrap_or_default();
    fn text(value: Option<&String>) -> &str {
        value.map(String::as_str).unwrap_or_default()
    }
    let mut ifd0: Vec<Entry> = [
        Entry::ascii(
            TAG_IMAGE_DESCRIPTION,
            text(descriptive.and_then(|descriptive| descriptive.caption.as_ref())),
        ),
        Entry::ascii(TAG_MAKE, &capture.make),
        Entry::ascii(TAG_MODEL, &capture.model),
        Some(Entry::short(TAG_ORIENTATION, 1)),
        Some(Entry::rational(TAG_X_RESOLUTION, 72, 1)),
        Some(Entry::rational(TAG_Y_RESOLUTION, 72, 1)),
        Some(Entry::short(TAG_RESOLUTION_UNIT, 2)),
        Some(Entry::short(TAG_YCBCR_POSITIONING, 1)),
        Entry::ascii(TAG_SOFTWARE, software),
        Entry::ascii(TAG_ARTIST, &creators),
        Entry::ascii(
            TAG_COPYRIGHT,
            text(descriptive.and_then(|descriptive| descriptive.copyright.as_ref())),
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut gps = extras.gps.map(gps_entries).unwrap_or_default();

    let mut exif: Vec<Entry> = [
        capture
            .exposure_time
            .filter(|time| time.numerator > 0 && time.denominator > 0)
            .map(|time| Entry::rational(TAG_EXPOSURE_TIME, time.numerator, time.denominator)),
        capture
            .f_number
            .and_then(|value| Entry::tenths(TAG_F_NUMBER, value)),
        capture
            .iso
            .and_then(|iso| u16::try_from(iso).ok())
            .map(|iso| Entry::short(TAG_ISO, iso)),
        Some(Entry::undefined(TAG_EXIF_VERSION, *b"0232")),
        Some(Entry::undefined(TAG_COMPONENTS_CONFIGURATION, [1, 2, 3, 0])),
        Some(Entry::undefined(TAG_FLASHPIX_VERSION, *b"0100")),
        time.and_then(|time| Entry::ascii(TAG_DATE_TIME_ORIGINAL, time)),
        time.and(capture.capture_utc_offset.as_deref())
            .filter(|offset| is_exif_offset(offset))
            .and_then(|offset| Entry::ascii(TAG_OFFSET_TIME_ORIGINAL, offset)),
        time.and(details.capture.subsec_time_original.as_deref())
            .filter(|subsec| subsec.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|subsec| Entry::ascii(TAG_SUBSEC_TIME_ORIGINAL, subsec)),
        details
            .exposure
            .exposure_bias_ev
            .and_then(Entry::exposure_bias),
        capture
            .focal_length_mm
            .and_then(|value| Entry::tenths(TAG_FOCAL_LENGTH, value)),
        Some(Entry::short(
            TAG_COLOR_SPACE,
            match extras.colour_space {
                OutputSpace::Srgb => 1,
                OutputSpace::DisplayP3 => 0xffff,
            },
        )),
        Some(Entry::long(TAG_PIXEL_X, width)),
        Some(Entry::long(TAG_PIXEL_Y, height)),
        capture
            .lens
            .as_deref()
            .or(details.camera.lens_model.as_deref())
            .and_then(|lens| Entry::ascii(TAG_LENS_MODEL, lens)),
        details
            .camera
            .lens_make
            .as_deref()
            .and_then(|make| Entry::ascii(TAG_LENS_MAKE, make)),
        details
            .camera
            .lens_specification
            .and_then(lens_specification),
    ]
    .into_iter()
    .flatten()
    .collect();

    for (tag, value) in [
        (TAG_EXPOSURE_PROGRAM, details.exposure.exposure_program),
        (TAG_METERING_MODE, details.exposure.metering_mode),
        (TAG_LIGHT_SOURCE, details.exposure.light_source),
        (TAG_FLASH, details.exposure.flash),
        (TAG_EXPOSURE_MODE, details.exposure.exposure_mode),
        (TAG_WHITE_BALANCE, details.exposure.white_balance),
        (TAG_FOCAL_LENGTH_35MM, details.exposure.focal_length_35mm),
    ] {
        if let Some(value) = value {
            exif.push(Entry::short(tag, value));
        }
    }

    // The sub-IFD pointers' values depend only on IFD sizes, which the
    // (inline) pointers themselves are part of.
    ifd0.push(Entry::long(TAG_EXIF_IFD, 0));
    if !gps.is_empty() {
        ifd0.push(Entry::long(TAG_GPS_IFD, 0));
    }
    let exif_offset = 8 + ifd_len(&ifd0);
    let gps_offset = exif_offset + ifd_len(&exif);
    for pointer in &mut ifd0 {
        match pointer.tag {
            TAG_EXIF_IFD => pointer.data = (exif_offset as u32).to_le_bytes().to_vec(),
            TAG_GPS_IFD => pointer.data = (gps_offset as u32).to_le_bytes().to_vec(),
            _ => {}
        }
    }

    let mut out = Vec::with_capacity(gps_offset + ifd_len(&gps));
    out.extend_from_slice(b"II*\0");
    out.extend_from_slice(&8_u32.to_le_bytes());
    write_ifd(&mut out, &mut ifd0);
    debug_assert_eq!(out.len(), exif_offset);
    write_ifd(&mut out, &mut exif);
    if !gps.is_empty() {
        debug_assert_eq!(out.len(), gps_offset);
        write_ifd(&mut out, &mut gps);
    }
    out
}

/// A tiny reader for tests: every `(tag, type, count, value bytes)` of IFD0
/// and the EXIF IFD.
#[cfg(test)]
pub(crate) fn read_entries(block: &[u8]) -> Vec<(u16, u16, u32, Vec<u8>)> {
    let u16_at = |at: usize| u16::from_le_bytes([block[at], block[at + 1]]);
    let u32_at =
        |at: usize| u32::from_le_bytes([block[at], block[at + 1], block[at + 2], block[at + 3]]);
    assert_eq!(&block[..4], b"II*\0");
    let mut entries = Vec::new();
    let mut ifds = vec![u32_at(4) as usize];
    while let Some(start) = ifds.pop() {
        for index in 0..u16_at(start) as usize {
            let at = start + 2 + index * 12;
            let (tag, kind, count) = (u16_at(at), u16_at(at + 2), u32_at(at + 4));
            let size = match kind {
                SHORT => 2,
                LONG => 4,
                RATIONAL | SRATIONAL => 8,
                _ => 1,
            } * count as usize;
            let value = if size <= 4 {
                block[at + 8..at + 8 + size].to_vec()
            } else {
                let offset = u32_at(at + 8) as usize;
                block[offset..offset + size].to_vec()
            };
            if tag == TAG_EXIF_IFD || tag == TAG_GPS_IFD {
                ifds.push(u32_at(at + 8) as usize);
            }
            entries.push((tag, kind, count, value));
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use raw_loader::ExposureTime;

    fn find(entries: &[(u16, u16, u32, Vec<u8>)], tag: u16) -> Option<Vec<u8>> {
        entries
            .iter()
            .find(|entry| entry.0 == tag)
            .map(|entry| entry.3.clone())
    }

    #[test]
    fn writes_camera_lens_time_and_exposure() {
        let capture = CaptureMetadata {
            make: "FUJIFILM".into(),
            model: "GFX 50R".into(),
            lens: Some("GF63mmF2.8 R WR".into()),
            capture_time: Some("2024:05:06 07:08:09".into()),
            capture_utc_offset: Some("+02:00".into()),
            iso: Some(100),
            f_number: Some(2.8),
            exposure_time: Some(ExposureTime {
                numerator: 1,
                denominator: 250,
            }),
            focal_length_mm: Some(63.0),
            ..CaptureMetadata::default()
        };
        let block = exif_block(&capture, ExifExtras::default(), 3000, 2250);
        let entries = read_entries(&block);
        assert_eq!(
            find(&entries, TAG_MAKE).as_deref(),
            Some(&b"FUJIFILM\0"[..])
        );
        assert_eq!(
            find(&entries, TAG_MODEL).as_deref(),
            Some(&b"GFX 50R\0"[..])
        );
        assert_eq!(find(&entries, TAG_ORIENTATION), Some(vec![1, 0]));
        assert_eq!(
            find(&entries, TAG_DATE_TIME_ORIGINAL).as_deref(),
            Some(&b"2024:05:06 07:08:09\0"[..])
        );
        assert_eq!(
            find(&entries, TAG_OFFSET_TIME_ORIGINAL).as_deref(),
            Some(&b"+02:00\0"[..])
        );
        assert_eq!(
            find(&entries, TAG_LENS_MODEL).as_deref(),
            Some(&b"GF63mmF2.8 R WR\0"[..])
        );
        assert_eq!(find(&entries, TAG_ISO), Some(vec![100, 0]));
        assert_eq!(
            find(&entries, TAG_EXPOSURE_TIME),
            Some([1_u32.to_le_bytes(), 250_u32.to_le_bytes()].concat())
        );
        assert_eq!(
            find(&entries, TAG_F_NUMBER),
            Some([28_u32.to_le_bytes(), 10_u32.to_le_bytes()].concat())
        );
        assert_eq!(
            find(&entries, TAG_FOCAL_LENGTH),
            Some([630_u32.to_le_bytes(), 10_u32.to_le_bytes()].concat())
        );
        assert_eq!(find(&entries, TAG_COLOR_SPACE), Some(vec![1, 0]));
        assert_eq!(
            find(&entries, TAG_PIXEL_X),
            Some(3000_u32.to_le_bytes().to_vec())
        );
        assert_eq!(
            find(&entries, TAG_PIXEL_Y),
            Some(2250_u32.to_le_bytes().to_vec())
        );
        assert!(
            entries.iter().all(|entry| entry.0 != TAG_GPS_IFD),
            "no GPS IFD without a position"
        );
        for tag in [TAG_IMAGE_DESCRIPTION, TAG_ARTIST, TAG_COPYRIGHT] {
            assert!(find(&entries, tag).is_none(), "{tag:#06x}");
        }
    }

    #[test]
    fn fuller_capture_metadata_round_trips_without_serial_numbers() {
        use photo_metadata::{
            CameraDetails, CaptureDetails, ExposureDetails, LensSpecification, PhotoDetails,
        };

        let exposure = ExposureDetails {
            exposure_bias_ev: Some(-0.75),
            metering_mode: Some(5),
            exposure_program: Some(3),
            exposure_mode: Some(1),
            flash: Some(16),
            white_balance: Some(0),
            light_source: Some(1),
            focal_length_35mm: Some(36),
        };
        let spec = LensSpecification {
            focal_min_mm: 24.0,
            focal_max_mm: 70.0,
            aperture_at_min: Some(2.8),
            aperture_at_max: None,
        };
        let capture = CaptureMetadata {
            capture_time: Some("2024:05:06 07:08:09".into()),
            details: Box::new(PhotoDetails {
                camera: CameraDetails {
                    serial_number: Some("Private body ID".into()),
                    lens_serial_number: Some("Private lens ID".into()),
                    lens_make: Some("Lens maker".into()),
                    lens_model: Some("Zoom".into()),
                    lens_specification: Some(spec),
                    ..CameraDetails::default()
                },
                exposure: exposure.clone(),
                capture: CaptureDetails {
                    subsec_time_original: Some("042".into()),
                    ..CaptureDetails::default()
                },
                ..PhotoDetails::default()
            }),
            ..CaptureMetadata::default()
        };
        let block = exif_block(&capture, ExifExtras::default(), 10, 10);
        let entries = read_entries(&block);
        assert_eq!(
            find(&entries, TAG_COMPONENTS_CONFIGURATION),
            Some(vec![1, 2, 3, 0])
        );
        assert_eq!(find(&entries, TAG_YCBCR_POSITIONING), Some(vec![1, 0]));
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
        jpeg.extend_from_slice(&((block.len() + 8) as u16).to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&block);
        jpeg.extend_from_slice(&[0xff, 0xd9]);
        let read = raw_loader::read_jpeg_metadata(&jpeg);
        assert_eq!(read.exposure, exposure);
        assert_eq!(read.camera.lens_make.as_deref(), Some("Lens maker"));
        assert_eq!(read.camera.lens_model.as_deref(), Some("Zoom"));
        assert_eq!(read.camera.lens_specification, Some(spec));
        assert_eq!(read.capture.subsec_time_original.as_deref(), Some("042"));
        assert!(read.camera.serial_number.is_none());
        assert!(read.camera.lens_serial_number.is_none());
    }

    #[test]
    fn writes_descriptive_basics_and_the_gps_position() {
        let descriptive = Descriptive {
            caption: Some("Harbour at dawn".into()),
            creators: vec!["A. Person".into(), "B. Person".into()],
            copyright: Some("Ørsted 2024".into()),
            ..Descriptive::default()
        };
        let gps = GpsPosition {
            latitude: 55.676_098,
            longitude: -12.568_337,
            altitude_m: Some(-3.25),
        };
        let extras = ExifExtras {
            descriptive: Some(&descriptive),
            gps: Some(&gps),
            ..ExifExtras::default()
        };
        let block = exif_block(&CaptureMetadata::default(), extras, 10, 10);
        let entries = read_entries(&block);
        assert_eq!(
            find(&entries, TAG_IMAGE_DESCRIPTION).as_deref(),
            Some(&b"Harbour at dawn\0"[..])
        );
        assert_eq!(
            find(&entries, TAG_ARTIST).as_deref(),
            Some(&b"A. Person; B. Person\0"[..])
        );
        assert!(
            find(&entries, TAG_COPYRIGHT).is_none(),
            "non-ASCII text is left to XMP and IPTC"
        );
        assert_eq!(find(&entries, TAG_GPS_VERSION), Some(vec![2, 3, 0, 0]));
        assert_eq!(find(&entries, TAG_GPS_LATITUDE_REF), Some(b"N\0".to_vec()));
        assert_eq!(find(&entries, TAG_GPS_LONGITUDE_REF), Some(b"W\0".to_vec()));
        assert_eq!(find(&entries, TAG_GPS_ALTITUDE_REF), Some(vec![1]));
        let rationals = |bytes: Vec<u8>| -> Vec<f64> {
            bytes
                .chunks(8)
                .map(|pair| {
                    let numerator = u32::from_le_bytes(pair[..4].try_into().unwrap());
                    let denominator = u32::from_le_bytes(pair[4..].try_into().unwrap());
                    f64::from(numerator) / f64::from(denominator)
                })
                .collect()
        };
        let degrees = |parts: Vec<f64>| parts[0] + parts[1] / 60.0 + parts[2] / 3600.0;
        let latitude = degrees(rationals(find(&entries, TAG_GPS_LATITUDE).unwrap()));
        let longitude = degrees(rationals(find(&entries, TAG_GPS_LONGITUDE).unwrap()));
        assert!((latitude - 55.676_098).abs() < 1e-6, "{latitude}");
        assert!((longitude - 12.568_337).abs() < 1e-6, "{longitude}");
        assert_eq!(rationals(find(&entries, TAG_GPS_ALTITUDE).unwrap()), [3.25]);
        // The block reads back as the same position.
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
        jpeg.extend_from_slice(&((block.len() + 8) as u16).to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&block);
        jpeg.extend_from_slice(&[0xff, 0xd9]);
        let read = raw_loader::read_jpeg_metadata(&jpeg);
        let position = read.capture.gps.expect("gps");
        assert!((position.latitude - 55.676_098).abs() < 1e-6);
        assert!((position.longitude + 12.568_337).abs() < 1e-6);
        assert_eq!(position.altitude_m, Some(-3.25));
        assert_eq!(read.embedded.caption.as_deref(), Some("Harbour at dawn"));
    }

    #[test]
    fn an_impossible_position_writes_no_gps_ifd() {
        let gps = GpsPosition {
            latitude: 91.0,
            longitude: 0.0,
            altitude_m: None,
        };
        let extras = ExifExtras {
            descriptive: None,
            gps: Some(&gps),
            ..ExifExtras::default()
        };
        let entries = read_entries(&exif_block(&CaptureMetadata::default(), extras, 1, 1));
        assert!(find(&entries, TAG_GPS_IFD).is_none());
    }

    #[test]
    fn missing_or_malformed_values_are_omitted() {
        let capture = CaptureMetadata {
            make: "PENTAX".into(),
            model: String::new(),
            capture_time: Some("2024-05-06T07:08:09".into()),
            f_number: Some(0.0),
            ..CaptureMetadata::default()
        };
        let entries = read_entries(&exif_block(&capture, ExifExtras::default(), 10, 10));
        for tag in [
            TAG_MODEL,
            TAG_DATE_TIME_ORIGINAL,
            TAG_F_NUMBER,
            TAG_LENS_MODEL,
            TAG_EXPOSURE_TIME,
            TAG_ISO,
        ] {
            assert!(find(&entries, tag).is_none(), "{tag:#06x}");
        }
        assert!(find(&entries, TAG_MAKE).is_some());
    }
}
