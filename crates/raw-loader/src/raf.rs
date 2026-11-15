//! Project-owned reads of RAF header values that `rawler` does not expose.
//!
//! A RAF file starts with the 16-byte magic `FUJIFILMCCD-RAW `. The big-endian
//! `u32` pair at byte 0x5C is the offset and length of a directory of
//! untyped records: a `u32` count, then per record a `u16` tag, a `u16` byte
//! length and the value. Two-value size records store the vertical value
//! first. Tag IDs and names follow ExifTool's published FujiFilm RAF tag
//! table; the layout was checked against the reviewed fixtures.

use crate::metadata::AspectRatio;

const MAGIC: &[u8] = b"FUJIFILMCCD-RAW ";
const DIRECTORY_POINTER: usize = 0x5c;
/// `RawImageAspectRatio`: the in-camera image aspect setting.
const ASPECT_RATIO_TAG: u16 = 0x0115;

/// The in-camera aspect ratio recorded in a RAF file's header directory, or
/// `None` for other formats and for missing, malformed or zero values.
pub(crate) fn aspect_ratio(file: &[u8]) -> Option<AspectRatio> {
    let value = directory_value(file, ASPECT_RATIO_TAG)?;
    if value.len() != 4 {
        return None;
    }
    AspectRatio::new(be_u16(value, 2)?, be_u16(value, 0)?)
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
