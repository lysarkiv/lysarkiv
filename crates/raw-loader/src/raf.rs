//! Project-owned reads of RAF header values that `rawler` does not expose.
//!
//! A RAF file starts with the 16-byte magic `FUJIFILMCCD-RAW `. The big-endian
//! `u32` pair at byte 0x5C is the offset and length of a directory of
//! untyped records: a `u32` count, then per record a `u16` tag, a `u16` byte
//! length and the value. Two-value size records store the vertical value
//! first. Tag IDs and names follow ExifTool's published FujiFilm RAF tag
//! table; the layout was checked against the reviewed fixtures.
//!
//! The big-endian `u32` pair at byte 0x64 is the offset and length of the
//! CFA section. It starts with a small TIFF structure (byte-order mark,
//! magic 42, first-IFD offset; offsets relative to the section start) whose
//! first IFD holds tag `0xF000`, the offset of the "FujiIFD". Its
//! `GeometricDistortionParams` (`0xF00B`) and `VignettingParams` (`0xF010`)
//! are signed-rational arrays `[scale, r_1..r_n, v_1..v_n]`; see
//! [`RadialProfile`]. Tag IDs and names follow ExifTool's published FujiIFD
//! tag table; the encoding was read from ExifTool's verbose dumps of the
//! reviewed fixtures, used only as a black box.

use crate::lens::{EmbeddedLensData, RadialProfile};
use crate::metadata::AspectRatio;

const MAGIC: &[u8] = b"FUJIFILMCCD-RAW ";
const DIRECTORY_POINTER: usize = 0x5c;
const CFA_SECTION_POINTER: usize = 0x64;
/// `RawImageAspectRatio`: the in-camera image aspect setting.
const ASPECT_RATIO_TAG: u16 = 0x0115;
/// The FujiIFD pointer in the CFA section's first IFD.
const FUJI_IFD_TAG: u16 = 0xf000;
const DISTORTION_TAG: u16 = 0xf00b;
const VIGNETTING_TAG: u16 = 0xf010;
/// TIFF field types.
const TYPE_LONG: u16 = 4;
const TYPE_SRATIONAL: u16 = 10;
const TYPE_IFD: u16 = 13;
/// Bounds on what the parser accepts, far above any reviewed file (16
/// FujiIFD entries, 8 or 11 radius samples).
const MAX_IFD_ENTRIES: usize = 1024;
const MAX_PROFILE_SAMPLES: usize = 64;

/// The in-camera aspect ratio recorded in a RAF file's header directory, or
/// `None` for other formats and for missing, malformed or zero values.
pub(crate) fn aspect_ratio(file: &[u8]) -> Option<AspectRatio> {
    let value = directory_value(file, ASPECT_RATIO_TAG)?;
    if value.len() != 4 {
        return None;
    }
    AspectRatio::new(be_u16(value, 2)?, be_u16(value, 0)?)
}

/// The lens-correction profiles in a RAF file's FujiIFD; empty for other
/// formats and for missing or malformed data.
pub(crate) fn embedded_lens_data(file: &[u8]) -> EmbeddedLensData {
    fuji_ifd(file).map_or_else(EmbeddedLensData::default, |tiff| EmbeddedLensData {
        vignetting: tiff.radial_profile(VIGNETTING_TAG),
        distortion: tiff.radial_profile(DISTORTION_TAG),
    })
}

/// A TIFF structure (bytes plus byte order) and one of its IFDs.
struct Ifd<'a> {
    tiff: &'a [u8],
    little_endian: bool,
    entries: &'a [u8],
}

/// One 12-byte IFD entry.
struct Entry {
    field_type: u16,
    count: u32,
    /// The value itself (when it fits in four bytes) or its offset.
    value: u32,
}

fn fuji_ifd(file: &[u8]) -> Option<Ifd<'_>> {
    if !file.starts_with(MAGIC) {
        return None;
    }
    let offset = usize::try_from(be_u32(file, CFA_SECTION_POINTER)?).ok()?;
    let length = usize::try_from(be_u32(file, CFA_SECTION_POINTER + 4)?).ok()?;
    let end = offset.checked_add(length)?.min(file.len());
    let tiff = file.get(offset..end)?;
    let little_endian = match tiff.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let first = Ifd {
        tiff,
        little_endian,
        entries: &[],
    };
    if first.u16_at(2)? != 42 {
        return None;
    }
    let first = first.ifd_at(first.u32_at(4)?)?;
    let pointer = first.entry(FUJI_IFD_TAG)?;
    if !matches!(pointer.field_type, TYPE_LONG | TYPE_IFD) || pointer.count != 1 {
        return None;
    }
    first.ifd_at(pointer.value)
}

impl<'a> Ifd<'a> {
    fn u16_at(&self, at: usize) -> Option<u16> {
        let bytes = self.tiff.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.little_endian {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    fn u32_at(&self, at: usize) -> Option<u32> {
        let bytes = self.tiff.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.little_endian {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    /// The IFD at `offset` in the same TIFF structure.
    fn ifd_at(&self, offset: u32) -> Option<Self> {
        let offset = usize::try_from(offset).ok()?;
        let count = usize::from(self.u16_at(offset)?);
        if count > MAX_IFD_ENTRIES {
            return None;
        }
        let start = offset.checked_add(2)?;
        let entries = self.tiff.get(start..start.checked_add(count * 12)?)?;
        Some(Self {
            tiff: self.tiff,
            little_endian: self.little_endian,
            entries,
        })
    }

    fn entry(&self, tag: u16) -> Option<Entry> {
        let local = Self {
            tiff: self.entries,
            little_endian: self.little_endian,
            entries: &[],
        };
        (0..self.entries.len() / 12)
            .map(|index| index * 12)
            .find(|&at| local.u16_at(at) == Some(tag))
            .and_then(|at| {
                Some(Entry {
                    field_type: local.u16_at(at + 2)?,
                    count: local.u32_at(at + 4)?,
                    value: local.u32_at(at + 8)?,
                })
            })
    }

    /// A `[scale, r_1..r_n, v_1..v_n]` signed-rational array, validated by
    /// [`RadialProfile::new`].
    fn radial_profile(&self, tag: u16) -> Option<RadialProfile> {
        let entry = self.entry(tag)?;
        let count = usize::try_from(entry.count).ok()?;
        if entry.field_type != TYPE_SRATIONAL
            || count < 5
            || count % 2 == 0
            || count > 1 + 2 * MAX_PROFILE_SAMPLES
        {
            return None;
        }
        let start = usize::try_from(entry.value).ok()?;
        let values = (0..count)
            .map(|index| {
                let at = start.checked_add(index * 8)?;
                let numerator = self.u32_at(at)? as i32;
                let denominator = self.u32_at(at + 4)? as i32;
                (denominator != 0).then(|| f64::from(numerator) / f64::from(denominator))
            })
            .collect::<Option<Vec<_>>>()?;
        let samples = (count - 1) / 2;
        RadialProfile::new(values[0], &values[1..=samples], &values[samples + 1..])
    }
}

fn directory_value(file: &[u8], wanted: u16) -> Option<&[u8]> {
    if !file.starts_with(MAGIC) {
        return None;
    }
    let offset = usize::try_from(be_u32(file, DIRECTORY_POINTER)?).ok()?;
    let length = usize::try_from(be_u32(file, DIRECTORY_POINTER + 4)?).ok()?;
    let directory = file.get(offset..offset.checked_add(length)?)?;
    let count = be_u32(directory, 0)?;
    let mut position = 4_usize;
    // Every record advances at least four bytes or ends the scan, so a
    // corrupt count cannot loop beyond the directory.
    for _ in 0..count {
        let tag = be_u16(directory, position)?;
        let size = usize::from(be_u16(directory, position + 2)?);
        let start = position + 4;
        let value = directory.get(start..start + size)?;
        if tag == wanted {
            return Some(value);
        }
        position = start + size;
    }
    None
}

fn be_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn be_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A RAF-shaped buffer whose directory holds `records`.
    fn raf(records: &[(u16, &[u8])]) -> Vec<u8> {
        let mut directory = (records.len() as u32).to_be_bytes().to_vec();
        for (tag, value) in records {
            directory.extend(tag.to_be_bytes());
            directory.extend((value.len() as u16).to_be_bytes());
            directory.extend(*value);
        }
        let mut file = MAGIC.to_vec();
        file.resize(0x80, 0);
        file[0x5c..0x60].copy_from_slice(&0x80_u32.to_be_bytes());
        file[0x60..0x64].copy_from_slice(&(directory.len() as u32).to_be_bytes());
        file.extend(directory);
        file
    }

    /// A RAF-shaped buffer whose CFA section is a TIFF structure in the
    /// given byte order with a FujiIFD holding `records` of signed
    /// rationals `(numerator, denominator)`.
    fn raf_with_fuji_ifd(little_endian: bool, records: &[(u16, &[(i32, i32)])]) -> Vec<u8> {
        let u16b = |value: u16| {
            if little_endian {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }
        };
        let u32b = |value: u32| {
            if little_endian {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }
        };
        let mut tiff = if little_endian {
            b"II".to_vec()
        } else {
            b"MM".to_vec()
        };
        tiff.extend(u16b(42));
        tiff.extend(u32b(8));
        // IFD0 at 8: one entry pointing at the FujiIFD at 26.
        tiff.extend(u16b(1));
        tiff.extend(u16b(FUJI_IFD_TAG));
        tiff.extend(u16b(TYPE_IFD));
        tiff.extend(u32b(1));
        tiff.extend(u32b(26));
        tiff.extend(u32b(0));
        assert_eq!(tiff.len(), 26);
        let data_start = 26 + 2 + records.len() * 12 + 4;
        let mut data = Vec::new();
        tiff.extend(u16b(records.len() as u16));
        for (tag, values) in records {
            tiff.extend(u16b(*tag));
            tiff.extend(u16b(TYPE_SRATIONAL));
            tiff.extend(u32b(values.len() as u32));
            tiff.extend(u32b((data_start + data.len()) as u32));
            for (numerator, denominator) in *values {
                data.extend(u32b(*numerator as u32));
                data.extend(u32b(*denominator as u32));
            }
        }
        tiff.extend(u32b(0));
        tiff.extend(data);
        let mut file = MAGIC.to_vec();
        file.resize(0x100, 0);
        file[0x64..0x68].copy_from_slice(&0x100_u32.to_be_bytes());
        file[0x68..0x6c].copy_from_slice(&(tiff.len() as u32).to_be_bytes());
        file.extend(tiff);
        file
    }

    const VIGNETTING: &[(i32, i32)] = &[
        (3605, 11),
        (0, 10),
        (5, 10),
        (10, 10),
        (100, 1),
        (9000, 100),
        (-8, 1),
    ];

    #[test]
    fn reads_vignetting_and_distortion_profiles_in_either_byte_order() {
        for little_endian in [true, false] {
            let file = raf_with_fuji_ifd(
                little_endian,
                &[(DISTORTION_TAG, VIGNETTING), (VIGNETTING_TAG, VIGNETTING)],
            );
            let lens = embedded_lens_data(&file);
            let profile = lens.vignetting.expect("vignetting");
            assert!((profile.reference_radius() - 3605.0 * 3.0 / 11.0).abs() < 1e-9);
            assert_eq!(profile.radii(), &[0.0, 0.5, 1.0]);
            assert_eq!(profile.values(), &[100.0, 90.0, -8.0]);
            assert_eq!(lens.distortion.as_ref(), Some(&profile));
        }
    }

    #[test]
    fn malformed_lens_data_is_empty() {
        let none = EmbeddedLensData::default();
        let lens = |records: &[(u16, &[(i32, i32)])]| {
            embedded_lens_data(&raf_with_fuji_ifd(true, records))
        };
        assert_eq!(lens(&[]), none);
        // An even count, a zero denominator and falling radii.
        assert_eq!(lens(&[(VIGNETTING_TAG, &VIGNETTING[..6])]), none);
        let mut zero = VIGNETTING.to_vec();
        zero[4] = (100, 0);
        assert_eq!(lens(&[(VIGNETTING_TAG, &zero)]), none);
        let mut falling = VIGNETTING.to_vec();
        falling[2] = (11, 10);
        assert_eq!(lens(&[(VIGNETTING_TAG, &falling)]), none);
        assert_eq!(embedded_lens_data(b"MMCR\0\0\0\0"), none);

        let good = raf_with_fuji_ifd(true, &[(VIGNETTING_TAG, VIGNETTING)]);
        for cut in [0x110, good.len() - 1] {
            assert_eq!(embedded_lens_data(&good[..cut]), none, "cut at {cut}");
        }
        let mut huge_count = good.clone();
        huge_count[0x100 + 26..0x100 + 28].copy_from_slice(&u16::MAX.to_le_bytes());
        assert_eq!(embedded_lens_data(&huge_count), none);
        let mut bad_section = good;
        bad_section[0x64..0x68].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(embedded_lens_data(&bad_section), none);
    }

    #[test]
    fn reads_the_aspect_ratio_horizontal_value_second() {
        let file = raf(&[(0x0110, &[0, 8, 0, 12]), (ASPECT_RATIO_TAG, &[0, 2, 0, 3])]);
        assert_eq!(aspect_ratio(&file), AspectRatio::new(3, 2));
        let file = raf(&[(ASPECT_RATIO_TAG, &[0, 1, 0, 1])]);
        assert_eq!(aspect_ratio(&file), AspectRatio::new(1, 1));
    }

    #[test]
    fn missing_malformed_and_foreign_input_is_none() {
        assert_eq!(aspect_ratio(&raf(&[(0x0110, &[0, 8, 0, 12])])), None);
        assert_eq!(
            aspect_ratio(&raf(&[(ASPECT_RATIO_TAG, &[0, 0, 0, 3])])),
            None
        );
        assert_eq!(aspect_ratio(&raf(&[(ASPECT_RATIO_TAG, &[0, 2])])), None);
        assert_eq!(aspect_ratio(b"MMCR\0\0\0\0"), None);
        assert_eq!(aspect_ratio(MAGIC), None);

        let mut truncated = raf(&[(ASPECT_RATIO_TAG, &[0, 2, 0, 3])]);
        truncated.truncate(truncated.len() - 1);
        assert_eq!(aspect_ratio(&truncated), None);

        let mut huge_count = raf(&[(0x0110, &[0, 8, 0, 12])]);
        huge_count[0x80..0x84].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(aspect_ratio(&huge_count), None);

        let mut bad_offset = raf(&[(ASPECT_RATIO_TAG, &[0, 2, 0, 3])]);
        bad_offset[0x5c..0x60].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(aspect_ratio(&bad_offset), None);
    }
}
