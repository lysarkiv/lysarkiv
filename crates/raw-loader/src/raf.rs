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
//! [`RadialProfile`]. `ChromaticAberrationParams` (`0xF00F`, #167) is
//! `[scale, r_1..r_n, red_1..red_n, blue_1..blue_n]`; see
//! [`ChromaticProfile`]. Tag IDs and names follow ExifTool's published
//! FujiIFD tag table; the encoding was read from ExifTool's verbose dumps of
//! the reviewed fixtures, used only as a black box.
//!
//! The big-endian `u32` pair at byte 0x54 is the offset and length of the
//! camera's embedded JPEG. Its `APP1` `Exif` segment is a TIFF structure
//! whose `ExifIFD` (`0x8769`) holds the `MakerNote` (`0x927C`, undefined
//! bytes). Fujifilm's maker notes start with `FUJIFILM` and a little-endian
//! `u32`, the offset of their IFD from the maker notes' own start; the IFD
//! is little-endian whatever the TIFF's byte order. The dynamic range tags
//! (#174) are single `u16` values within their entries:
//! `DynamicRangeSetting` (`0x1402`, 0 Auto, 1 Manual),
//! `DevelopmentDynamicRange` (`0x1403`, the percentage set by hand) and
//! `AutoDynamicRange` (`0x140B`, the percentage DR Auto chose). Tag IDs and
//! names follow ExifTool's published FujiFilm tag table; the layout was
//! read from ExifTool's verbose dumps of reviewed files, used only as a
//! black box, and what the values mean is derived in `dynamic_range.rs`.

use crate::chromatic::ChromaticProfile;
use crate::dynamic_range::AsShotDynamicRange;
use crate::lens::{EmbeddedLensData, RadialProfile};
use crate::metadata::AspectRatio;

const MAGIC: &[u8] = b"FUJIFILMCCD-RAW ";
const DIRECTORY_POINTER: usize = 0x5c;
const CFA_SECTION_POINTER: usize = 0x64;
const JPEG_POINTER: usize = 0x54;
/// `RawImageAspectRatio`: the in-camera image aspect setting.
const ASPECT_RATIO_TAG: u16 = 0x0115;
const RAW_EXPOSURE_BIAS_TAG: u16 = 0x9650;
/// The FujiIFD pointer in the CFA section's first IFD.
const FUJI_IFD_TAG: u16 = 0xf000;
const DISTORTION_TAG: u16 = 0xf00b;
const CHROMATIC_ABERRATION_TAG: u16 = 0xf00f;
const VIGNETTING_TAG: u16 = 0xf010;
/// The ExifIFD pointer in IFD0 and the maker notes in the ExifIFD.
const EXIF_IFD_TAG: u16 = 0x8769;
const MAKER_NOTE_TAG: u16 = 0x927c;
const MAKER_NOTE_MAGIC: &[u8] = b"FUJIFILM";
/// The dynamic range tags in the maker notes' IFD.
const DYNAMIC_RANGE_SETTING_TAG: u16 = 0x1402;
const DEVELOPMENT_DYNAMIC_RANGE_TAG: u16 = 0x1403;
const AUTO_DYNAMIC_RANGE_TAG: u16 = 0x140b;
/// TIFF field types.
const TYPE_SHORT: u16 = 3;
const TYPE_LONG: u16 = 4;
const TYPE_UNDEFINED: u16 = 7;
const TYPE_SRATIONAL: u16 = 10;
const TYPE_IFD: u16 = 13;
/// Bounds on what the parser accepts, far above any reviewed file (16
/// FujiIFD entries, 8 to 11 radius samples).
const MAX_IFD_ENTRIES: usize = 1024;
const MAX_PROFILE_SAMPLES: usize = 64;
/// JPEG segments read before giving up on finding `Exif` (reviewed files
/// have it first, after at most an `APP0`).
const MAX_JPEG_SEGMENTS: usize = 32;

/// The in-camera aspect ratio recorded in a RAF file's header directory, or
/// `None` for other formats and for missing, malformed or zero values.
pub(crate) fn aspect_ratio(file: &[u8]) -> Option<AspectRatio> {
    let value = directory_value(file, ASPECT_RATIO_TAG)?;
    if value.len() != 4 {
        return None;
    }
    AspectRatio::new(be_u16(value, 2)?, be_u16(value, 0)?)
}

/// RAF directory `RawExposureBias`: a big-endian signed 16-bit rational,
/// not a TIFF maker-note entry. Includes DR and high-ISO underexposure.
pub(crate) fn raw_exposure_bias(file: &[u8]) -> Option<f32> {
    let value = directory_value(file, RAW_EXPOSURE_BIAS_TAG)?;
    if value.len() != 4 {
        return None;
    }
    let numerator = be_u16(value, 0)? as i16;
    let denominator = be_u16(value, 2)? as i16;
    if denominator == 0 {
        return None;
    }
    let ev = f32::from(numerator) / f32::from(denominator);
    (ev.abs() <= 8.0).then_some(ev)
}

/// Rewrites an existing RAF bias record in a synthetic fixture copy.
/// Returns `None` without changing the file for missing or invalid values.
pub fn set_raw_exposure_bias(file: &mut [u8], ev: f32) -> Option<()> {
    if !ev.is_finite() || ev.abs() > 8.0 {
        return None;
    }
    let at = {
        let value = directory_value(file, RAW_EXPOSURE_BIAS_TAG)?;
        if value.len() != 4 {
            return None;
        }
        value.as_ptr() as usize - file.as_ptr() as usize
    };
    file[at..at + 2].copy_from_slice(&((ev * 100.0).round() as i16).to_be_bytes());
    file[at + 2..at + 4].copy_from_slice(&100_i16.to_be_bytes());
    Some(())
}

/// The lens-correction profiles in a RAF file's FujiIFD; empty for other
/// formats and for missing or malformed data.
pub(crate) fn embedded_lens_data(file: &[u8]) -> EmbeddedLensData {
    fuji_ifd(file).map_or_else(EmbeddedLensData::default, |tiff| EmbeddedLensData {
        vignetting: tiff.radial_profile(VIGNETTING_TAG),
        distortion: tiff.radial_profile(DISTORTION_TAG),
        distortion_polynomial: None,
        chromatic: tiff.chromatic_profile(CHROMATIC_ABERRATION_TAG),
    })
}

/// The dynamic range setting recorded in a RAF file's maker notes, or
/// `None` for other formats and for missing or malformed data.
pub(crate) fn as_shot_dynamic_range(file: &[u8]) -> Option<AsShotDynamicRange> {
    let notes = maker_notes(file)?;
    AsShotDynamicRange::from_tags(
        notes.short(DYNAMIC_RANGE_SETTING_TAG),
        notes.short(DEVELOPMENT_DYNAMIC_RANGE_TAG),
        notes.short(AUTO_DYNAMIC_RANGE_TAG),
    )
}

/// Rewrites the dynamic range setting a RAF file records to `percent` set
/// by hand, in place, for test and demonstration copies of fixtures (#174):
/// the reviewed fixtures were all shot at 100 %. `None`, leaving `file`
/// unchanged, when it lacks a `DynamicRangeSetting` or
/// `DevelopmentDynamicRange` entry holding a single `u16`.
pub fn set_development_dynamic_range(file: &mut [u8], percent: u16) -> Option<()> {
    let (setting, development) = {
        let notes = maker_notes(file)?;
        let at = |tag| {
            notes.short(tag)?;
            let entry = notes.entry_offset(tag)?;
            let entries = notes.entries.as_ptr() as usize - file.as_ptr() as usize;
            Some(entries + entry + 8)
        };
        (
            at(DYNAMIC_RANGE_SETTING_TAG)?,
            at(DEVELOPMENT_DYNAMIC_RANGE_TAG)?,
        )
    };
    // Keep the combined exposure record consistent with the rewritten DR.
    let new_stops = match percent {
        100 => Some(0_u8),
        200 => Some(1),
        400 => Some(2),
        _ => None,
    };
    if let Some(bias) = raw_exposure_bias(file)
        && let Some(old_stops) = as_shot_dynamic_range(file).and_then(|dr| dr.baseline_stops())
        && let Some(new_stops) = new_stops
    {
        set_raw_exposure_bias(file, bias + f32::from(old_stops) - f32::from(new_stops))?;
    }
    // The maker notes' IFD is little-endian.
    file[setting..setting + 2].copy_from_slice(&1_u16.to_le_bytes());
    file[development..development + 2].copy_from_slice(&percent.to_le_bytes());
    Some(())
}

/// The IFD of the Fujifilm maker notes in the embedded JPEG's Exif.
fn maker_notes(file: &[u8]) -> Option<Ifd<'_>> {
    if !file.starts_with(MAGIC) {
        return None;
    }
    let offset = usize::try_from(be_u32(file, JPEG_POINTER)?).ok()?;
    let length = usize::try_from(be_u32(file, JPEG_POINTER + 4)?).ok()?;
    let jpeg = file.get(offset..offset.checked_add(length)?)?;
    let tiff = exif_tiff(jpeg)?;
    let little_endian = match tiff.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let header = Ifd {
        tiff,
        little_endian,
        entries: &[],
    };
    if header.u16_at(2)? != 42 {
        return None;
    }
    let first = header.ifd_at(header.u32_at(4)?)?;
    let pointer = first.entry(EXIF_IFD_TAG)?;
    if !matches!(pointer.field_type, TYPE_LONG | TYPE_IFD) || pointer.count != 1 {
        return None;
    }
    let note = first.ifd_at(pointer.value)?.entry(MAKER_NOTE_TAG)?;
    if note.field_type != TYPE_UNDEFINED {
        return None;
    }
    let start = usize::try_from(note.value).ok()?;
    let count = usize::try_from(note.count).ok()?;
    let bytes = tiff.get(start..start.checked_add(count)?)?;
    if !bytes.starts_with(MAKER_NOTE_MAGIC) {
        return None;
    }
    let notes = Ifd {
        tiff: bytes,
        little_endian: true,
        entries: &[],
    };
    notes.ifd_at(notes.u32_at(MAKER_NOTE_MAGIC.len())?)
}

/// The TIFF structure in a JPEG's `APP1` `Exif` segment: the segments are
/// walked from the start of image up to the start of scan.
fn exif_tiff(jpeg: &[u8]) -> Option<&[u8]> {
    const START_OF_IMAGE: [u8; 2] = [0xff, 0xd8];
    const APP1: u8 = 0xe1;
    const START_OF_SCAN: u8 = 0xda;
    const EXIF_HEADER: &[u8] = b"Exif\0\0";
    if jpeg.get(0..2)? != START_OF_IMAGE {
        return None;
    }
    let mut at = 2_usize;
    for _ in 0..MAX_JPEG_SEGMENTS {
        let marker = jpeg.get(at..at.checked_add(2)?)?;
        if marker[0] != 0xff || marker[1] == START_OF_SCAN {
            return None;
        }
        // The length counts itself but not the marker.
        let length = usize::from(be_u16(jpeg, at + 2)?);
        let end = at.checked_add(2)?.checked_add(length)?;
        let body = jpeg.get(at + 4..end)?;
        if marker[1] == APP1 && body.starts_with(EXIF_HEADER) {
            return Some(&body[EXIF_HEADER.len()..]);
        }
        at = end;
    }
    None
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

    /// The offset of `tag`'s entry within [`Self::entries`].
    fn entry_offset(&self, tag: u16) -> Option<usize> {
        let local = Self {
            tiff: self.entries,
            little_endian: self.little_endian,
            entries: &[],
        };
        (0..self.entries.len() / 12)
            .map(|index| index * 12)
            .find(|&at| local.u16_at(at) == Some(tag))
    }

    fn entry(&self, tag: u16) -> Option<Entry> {
        let local = Self {
            tiff: self.entries,
            little_endian: self.little_endian,
            entries: &[],
        };
        self.entry_offset(tag).and_then(|at| {
            Some(Entry {
                field_type: local.u16_at(at + 2)?,
                count: local.u32_at(at + 4)?,
                value: local.u32_at(at + 8)?,
            })
        })
    }

    /// A single `u16` value stored within its entry.
    fn short(&self, tag: u16) -> Option<u16> {
        let entry = self.entry(tag)?;
        if entry.field_type != TYPE_SHORT || entry.count != 1 {
            return None;
        }
        // The entry's value field holds the value in its first two bytes.
        Some(if self.little_endian {
            entry.value as u16
        } else {
            (entry.value >> 16) as u16
        })
    }

    /// A `[scale, r_1..r_n, v_1..v_n]` signed-rational array, validated by
    /// [`RadialProfile::new`].
    fn radial_profile(&self, tag: u16) -> Option<RadialProfile> {
        let values = self.signed_rationals(tag, 2)?;
        let samples = (values.len() - 1) / 2;
        RadialProfile::new(values[0], &values[1..=samples], &values[samples + 1..])
    }

    /// A `[scale, r_1..r_n, red_1..red_n, blue_1..blue_n]` signed-rational
    /// array, validated by [`ChromaticProfile::new`].
    fn chromatic_profile(&self, tag: u16) -> Option<ChromaticProfile> {
        let values = self.signed_rationals(tag, 3)?;
        let samples = (values.len() - 1) / 3;
        ChromaticProfile::new(
            values[0],
            &values[1..=samples],
            &values[samples + 1..=2 * samples],
            &values[2 * samples + 1..],
        )
    }

    /// A signed-rational array of a scale and `rows` rows of at least two
    /// and at most [`MAX_PROFILE_SAMPLES`] values each.
    fn signed_rationals(&self, tag: u16, rows: usize) -> Option<Vec<f64>> {
        let entry = self.entry(tag)?;
        let count = usize::try_from(entry.count).ok()?;
        if entry.field_type != TYPE_SRATIONAL
            || count < 1 + 2 * rows
            || (count - 1) % rows != 0
            || count > 1 + rows * MAX_PROFILE_SAMPLES
        {
            return None;
        }
        let start = usize::try_from(entry.value).ok()?;
        (0..count)
            .map(|index| {
                let at = start.checked_add(index * 8)?;
                let numerator = self.u32_at(at)? as i32;
                let denominator = self.u32_at(at + 4)? as i32;
                (denominator != 0).then(|| f64::from(numerator) / f64::from(denominator))
            })
            .collect()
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
    fn reads_raw_exposure_bias_as_a_signed_directory_rational() {
        for (bytes, expected) in [
            ([0xff, 0xb8, 0, 100], Some(-0.72)),
            ([0xfe, 0x78, 0, 100], Some(-3.92)),
            ([0, 28, 0, 100], Some(0.28)),
            ([0, 0, 0, 100], Some(0.0)),
            ([0, 1, 0, 0], None),
            ([0x7f, 0xff, 0, 1], None),
        ] {
            let file = raf(&[(RAW_EXPOSURE_BIAS_TAG, &bytes)]);
            assert_eq!(raw_exposure_bias(&file), expected);
            assert_eq!(raw_exposure_bias(&file[..file.len() - 1]), None);
        }
        assert_eq!(raw_exposure_bias(&raf(&[])), None);
        assert_eq!(raw_exposure_bias(b"not RAF"), None);
        assert_eq!(
            raw_exposure_bias(&raf(&[(RAW_EXPOSURE_BIAS_TAG, &[0, 1])])),
            None
        );
    }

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

    const CHROMATIC: &[(i32, i32)] = &[
        (3605, 10),
        (5, 10),
        (10, 10),
        (61, 100_000),
        (-2, 10_000),
        (-184, 1_000_000),
        (3, 100_000),
    ];

    #[test]
    fn reads_the_chromatic_aberration_profile_in_either_byte_order() {
        for little_endian in [true, false] {
            let file = raf_with_fuji_ifd(little_endian, &[(CHROMATIC_ABERRATION_TAG, CHROMATIC)]);
            let lens = embedded_lens_data(&file);
            let profile = lens.chromatic.expect("chromatic aberration");
            assert!((profile.reference_radius() - 360.5 * 2.0).abs() < 1e-9);
            assert_eq!(profile.radii(), &[0.5, 1.0]);
            assert_eq!(profile.red(), &[0.00061, -0.0002]);
            assert_eq!(profile.blue(), &[-0.000184, 0.00003]);
            assert_eq!(lens.vignetting, None);
        }
    }

    #[test]
    fn malformed_chromatic_aberration_profiles_are_none() {
        let chromatic = |values: &[(i32, i32)]| {
            embedded_lens_data(&raf_with_fuji_ifd(
                true,
                &[(CHROMATIC_ABERRATION_TAG, values)],
            ))
            .chromatic
        };
        // A count that is not 3n + 1, one sample per row, a zero
        // denominator and falling radii.
        assert_eq!(chromatic(&CHROMATIC[..6]), None);
        assert_eq!(chromatic(&CHROMATIC[..4]), None);
        let mut zero = CHROMATIC.to_vec();
        zero[3] = (61, 0);
        assert_eq!(chromatic(&zero), None);
        let mut falling = CHROMATIC.to_vec();
        falling[2] = (4, 10);
        assert_eq!(chromatic(&falling), None);
        assert!(chromatic(CHROMATIC).is_some());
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

    /// A maker-note IFD entry: tag, type, count and the `u16` value.
    type NoteEntry = (u16, u16, u32, u16);

    const DR_ENTRIES: &[NoteEntry] = &[
        (0x1000, TYPE_SHORT, 1, 7),
        (DYNAMIC_RANGE_SETTING_TAG, TYPE_SHORT, 1, 0),
        (DEVELOPMENT_DYNAMIC_RANGE_TAG, TYPE_SHORT, 1, 100),
        (AUTO_DYNAMIC_RANGE_TAG, TYPE_SHORT, 1, 200),
    ];

    /// A RAF-shaped buffer whose embedded JPEG has an `APP0` and an `APP1`
    /// `Exif` segment, a TIFF structure in the given byte order whose
    /// ExifIFD holds Fujifilm maker notes with `entries`.
    fn raf_with_maker_notes(little_endian: bool, entries: &[NoteEntry]) -> Vec<u8> {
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
        // The maker notes: always little-endian, IFD at 12.
        let mut notes = MAKER_NOTE_MAGIC.to_vec();
        notes.extend(12_u32.to_le_bytes());
        notes.extend((entries.len() as u16).to_le_bytes());
        for (tag, field_type, count, value) in entries {
            notes.extend(tag.to_le_bytes());
            notes.extend(field_type.to_le_bytes());
            notes.extend(count.to_le_bytes());
            notes.extend(u32::from(*value).to_le_bytes());
        }
        notes.extend(0_u32.to_le_bytes());

        let mut tiff = if little_endian {
            b"II".to_vec()
        } else {
            b"MM".to_vec()
        };
        tiff.extend(u16b(42));
        tiff.extend(u32b(8));
        // IFD0 at 8: the ExifIFD pointer, to 26.
        tiff.extend(u16b(1));
        tiff.extend(u16b(EXIF_IFD_TAG));
        tiff.extend(u16b(TYPE_LONG));
        tiff.extend(u32b(1));
        tiff.extend(u32b(26));
        tiff.extend(u32b(0));
        // ExifIFD at 26: the maker notes, at 44.
        tiff.extend(u16b(1));
        tiff.extend(u16b(MAKER_NOTE_TAG));
        tiff.extend(u16b(TYPE_UNDEFINED));
        tiff.extend(u32b(notes.len() as u32));
        tiff.extend(u32b(44));
        tiff.extend(u32b(0));
        assert_eq!(tiff.len(), 44);
        tiff.extend(notes);

        let mut jpeg = vec![0xff, 0xd8];
        let mut segment = |marker: u8, body: &[u8]| {
            jpeg.extend([0xff, marker]);
            jpeg.extend(((body.len() + 2) as u16).to_be_bytes());
            jpeg.extend(body);
        };
        segment(0xe0, b"JFIF\0\x01\x01");
        let mut exif = b"Exif\0\0".to_vec();
        exif.extend(tiff);
        segment(0xe1, &exif);
        segment(0xda, &[0; 10]);
        jpeg.extend([0xff, 0xd9]);

        let mut file = MAGIC.to_vec();
        file.resize(0x100, 0);
        file[0x54..0x58].copy_from_slice(&0x100_u32.to_be_bytes());
        file[0x58..0x5c].copy_from_slice(&(jpeg.len() as u32).to_be_bytes());
        file.extend(jpeg);
        file
    }

    #[test]
    fn reads_the_dynamic_range_tags_in_either_tiff_byte_order() {
        use crate::dynamic_range::DynamicRangeMode;
        for little_endian in [true, false] {
            let file = raf_with_maker_notes(little_endian, DR_ENTRIES);
            let dynamic_range = as_shot_dynamic_range(&file).expect("dynamic range");
            assert_eq!(dynamic_range.mode, DynamicRangeMode::Auto);
            assert_eq!(dynamic_range.development, Some(100));
            assert_eq!(dynamic_range.auto, Some(200));
            assert_eq!(dynamic_range.baseline_stops(), Some(1));
        }
        // Only the setting is required; the others may be missing.
        let file = raf_with_maker_notes(true, &DR_ENTRIES[..2]);
        let dynamic_range = as_shot_dynamic_range(&file).expect("setting only");
        assert_eq!(
            (dynamic_range.development, dynamic_range.auto),
            (None, None)
        );
    }

    #[test]
    fn rewrites_the_development_dynamic_range_in_place() {
        use crate::dynamic_range::DynamicRangeMode;
        let mut file = raf_with_maker_notes(false, DR_ENTRIES);
        let length = file.len();
        assert_eq!(set_development_dynamic_range(&mut file, 400), Some(()));
        assert_eq!(file.len(), length);
        let dynamic_range = as_shot_dynamic_range(&file).expect("dynamic range");
        assert_eq!(dynamic_range.mode, DynamicRangeMode::Manual);
        assert_eq!(dynamic_range.percent(), Some(400));
        assert_eq!(dynamic_range.auto, Some(200));

        let mut no_development = raf_with_maker_notes(true, &DR_ENTRIES[..2]);
        let before = no_development.clone();
        assert_eq!(
            set_development_dynamic_range(&mut no_development, 200),
            None
        );
        assert_eq!(no_development, before);
        assert_eq!(
            set_development_dynamic_range(&mut b"MMCR".to_vec(), 200),
            None
        );
    }

    #[test]
    fn malformed_maker_notes_have_no_dynamic_range() {
        let dr = |file: &[u8]| as_shot_dynamic_range(file);
        let good = raf_with_maker_notes(true, DR_ENTRIES);
        assert!(dr(&good).is_some());
        assert_eq!(dr(b"MMCR\0\0\0\0"), None);
        assert_eq!(dr(MAGIC), None);
        // Wrong types or counts, and no setting at all.
        let entries = |setting: NoteEntry| {
            let mut entries = DR_ENTRIES.to_vec();
            entries[1] = setting;
            raf_with_maker_notes(true, &entries)
        };
        assert_eq!(
            dr(&entries((DYNAMIC_RANGE_SETTING_TAG, TYPE_LONG, 1, 0))),
            None
        );
        assert_eq!(
            dr(&entries((DYNAMIC_RANGE_SETTING_TAG, TYPE_SHORT, 2, 0))),
            None
        );
        assert_eq!(dr(&entries((0x1401, TYPE_SHORT, 1, 0))), None);
        // Truncated anywhere, a JPEG pointer out of range, a JPEG that is
        // not one, foreign maker notes, an oversized IFD count.
        for cut in [0x100, 0x104, 0x120, good.len() - 30] {
            assert_eq!(dr(&good[..cut]), None, "cut at {cut}");
        }
        let mut bad_pointer = good.clone();
        bad_pointer[0x58..0x5c].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(dr(&bad_pointer), None);
        let mut not_jpeg = good.clone();
        not_jpeg[0x101] = 0xd9;
        assert_eq!(dr(&not_jpeg), None);
        let notes = good
            .windows(MAKER_NOTE_MAGIC.len())
            .position(|window| window == MAKER_NOTE_MAGIC)
            .expect("maker notes");
        let mut foreign = good.clone();
        foreign[notes..notes + 8].copy_from_slice(b"NIKON\0\0\0");
        assert_eq!(dr(&foreign), None);
        let mut huge_count = good.clone();
        huge_count[notes + 12..notes + 14].copy_from_slice(&u16::MAX.to_le_bytes());
        assert_eq!(dr(&huge_count), None);
        // A segment length running past the JPEG, and a JPEG with only
        // segments that are not Exif before the start of scan.
        let mut long_segment = good.clone();
        long_segment[0x104..0x106].copy_from_slice(&u16::MAX.to_be_bytes());
        assert_eq!(dr(&long_segment), None);
        let mut no_exif = good;
        let exif = no_exif
            .windows(4)
            .position(|window| window == b"Exif")
            .expect("exif");
        no_exif[exif] = b'X';
        assert_eq!(dr(&no_exif), None);
    }
}
