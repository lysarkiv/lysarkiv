//! A minimal EXIF block for exports: camera, lens, capture time and exposure.
//!
//! The block is a little-endian TIFF structure (TIFF 6.0 / EXIF 2.32) with
//! IFD0 and an EXIF sub-IFD only. GPS, maker notes and thumbnails are never
//! written. `Orientation` is always 1 because exports are rendered upright.

use raw_loader::CaptureMetadata;

const ASCII: u16 = 2;
const SHORT: u16 = 3;
const LONG: u16 = 4;
const RATIONAL: u16 = 5;
const UNDEFINED: u16 = 7;

pub(crate) const TAG_MAKE: u16 = 0x010f;
pub(crate) const TAG_MODEL: u16 = 0x0110;
pub(crate) const TAG_ORIENTATION: u16 = 0x0112;
pub(crate) const TAG_SOFTWARE: u16 = 0x0131;
pub(crate) const TAG_EXIF_IFD: u16 = 0x8769;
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

struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    data: Vec<u8>,
}

impl Entry {
    fn ascii(tag: u16, text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() || !text.is_ascii() {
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
        let mut data = numerator.to_le_bytes().to_vec();
        data.extend_from_slice(&denominator.to_le_bytes());
        Self {
            tag,
            kind: RATIONAL,
            count: 1,
            data,
        }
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

/// The TIFF bytes of an EXIF block (without the `Exif\0\0` JPEG prefix) for
/// an upright `width` x `height` sRGB export.
pub fn exif_block(capture: &CaptureMetadata, width: u32, height: u32) -> Vec<u8> {
    let software = concat!("photo-workflow-lab ", env!("CARGO_PKG_VERSION"));
    let mut ifd0: Vec<Entry> = [
        Entry::ascii(TAG_MAKE, &capture.make),
        Entry::ascii(TAG_MODEL, &capture.model),
        Some(Entry::short(TAG_ORIENTATION, 1)),
        Entry::ascii(TAG_SOFTWARE, software),
    ]
    .into_iter()
    .flatten()
    .collect();

    let mut exif: Vec<Entry> = [
        capture
            .exposure_time
            .map(|time| Entry::rational(TAG_EXPOSURE_TIME, time.numerator, time.denominator)),
        capture
            .f_number
            .and_then(|value| Entry::tenths(TAG_F_NUMBER, value)),
        capture
            .iso
            .and_then(|iso| u16::try_from(iso).ok())
            .map(|iso| Entry::short(TAG_ISO, iso)),
        Some(Entry {
            tag: TAG_EXIF_VERSION,
            kind: UNDEFINED,
            count: 4,
            data: b"0232".to_vec(),
        }),
        capture
            .capture_time
            .as_deref()
            .filter(|time| is_exif_time(time))
            .and_then(|time| Entry::ascii(TAG_DATE_TIME_ORIGINAL, time)),
        capture
            .capture_utc_offset
            .as_deref()
            .filter(|offset| offset.len() == 6)
            .and_then(|offset| Entry::ascii(TAG_OFFSET_TIME_ORIGINAL, offset)),
        capture
            .focal_length_mm
            .and_then(|value| Entry::tenths(TAG_FOCAL_LENGTH, value)),
        Some(Entry::short(TAG_COLOR_SPACE, 1)),
        Some(Entry::long(TAG_PIXEL_X, width)),
        Some(Entry::long(TAG_PIXEL_Y, height)),
        capture
            .lens
            .as_deref()
            .and_then(|lens| Entry::ascii(TAG_LENS_MODEL, lens)),
    ]
    .into_iter()
    .flatten()
    .collect();

    // The EXIF pointer's value depends only on IFD0's size, which the pointer
    // itself is part of.
    ifd0.push(Entry::long(TAG_EXIF_IFD, 0));
    let exif_offset = 8 + ifd_len(&ifd0);
    if let Some(pointer) = ifd0.iter_mut().find(|entry| entry.tag == TAG_EXIF_IFD) {
        pointer.data = (exif_offset as u32).to_le_bytes().to_vec();
    }

    let mut out = Vec::with_capacity(exif_offset + ifd_len(&exif));
    out.extend_from_slice(b"II*\0");
    out.extend_from_slice(&8_u32.to_le_bytes());
    write_ifd(&mut out, &mut ifd0);
    debug_assert_eq!(out.len(), exif_offset);
    write_ifd(&mut out, &mut exif);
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
                RATIONAL => 8,
                _ => 1,
            } * count as usize;
            let value = if size <= 4 {
                block[at + 8..at + 8 + size].to_vec()
            } else {
                let offset = u32_at(at + 8) as usize;
                block[offset..offset + size].to_vec()
            };
            if tag == TAG_EXIF_IFD {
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
        let block = exif_block(&capture, 3000, 2250);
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
            entries.iter().all(|entry| entry.0 != 0x8825),
            "never a GPS IFD"
        );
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
        let entries = read_entries(&exif_block(&capture, 10, 10));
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
