//! A Sigma X3F's embedded JPEG (#282), so the Library can show the photo
//! although its Foveon data is not decoded (#280).
//!
//! An X3F file starts with `FOVb`; its last four bytes (`u32`, little
//! endian) are the offset of the directory: `SECd`, a version and an entry
//! count (`u32`s), then twelve-byte entries of offset, length (`u32`s) and
//! kind (`IMAG` or `IMA2` for an image). An image section is `SECi`, a
//! version, a type, a format (`0x12` for JPEG), the width, height and row
//! stride (`u32`s), then the data.

const MAGIC: &[u8] = b"FOVb";
const DIRECTORY: &[u8] = b"SECd";
const IMAGE: &[u8] = b"SECi";
const IMAGE_KINDS: [&[u8]; 2] = [b"IMAG", b"IMA2"];
const JPEG: u32 = 0x12;
const IMAGE_HEADER: usize = 28;
/// More entries than any camera writes.
const MAX_ENTRIES: usize = 64;

/// The largest JPEG image section's bytes, if the file has one.
pub(crate) fn embedded_jpeg(file: &[u8]) -> Option<&[u8]> {
    if !file.starts_with(MAGIC) {
        return None;
    }
    let u32_at = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(
            file.get(at..at.checked_add(4)?)?.try_into().ok()?,
        ))
    };
    let directory = u32_at(file.len().checked_sub(4)?)? as usize;
    if file.get(directory..directory.checked_add(4)?)? != DIRECTORY {
        return None;
    }
    let count = (u32_at(directory + 8)? as usize).min(MAX_ENTRIES);
    (0..count)
        .filter_map(|index| {
            let entry = directory + 12 + index * 12;
            let kind = file.get(entry + 8..entry + 12)?;
            if !IMAGE_KINDS.contains(&kind) {
                return None;
            }
            let (offset, length) = (u32_at(entry)? as usize, u32_at(entry + 4)? as usize);
            let section = file.get(offset..offset.checked_add(length)?)?;
            let header = |at: usize| {
                Some(u32::from_le_bytes(
                    section.get(at..at + 4)?.try_into().ok()?,
                ))
            };
            if !section.starts_with(IMAGE) || header(12)? != JPEG {
                return None;
            }
            let area = u64::from(header(16)?) * u64::from(header(20)?);
            let jpeg = section.get(IMAGE_HEADER..)?;
            jpeg.starts_with(&[0xff, 0xd8]).then_some((area, jpeg))
        })
        .max_by_key(|(area, _)| *area)
        .map(|(_, jpeg)| jpeg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(format: u32, width: u32, height: u32, data: &[u8]) -> Vec<u8> {
        let mut section = IMAGE.to_vec();
        for value in [0x0002_0000, 2, format, width, height, 0] {
            section.extend_from_slice(&u32::to_le_bytes(value));
        }
        section.extend_from_slice(data);
        section
    }

    fn x3f(sections: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut file = MAGIC.to_vec();
        file.resize(256, 0);
        let mut entries = Vec::new();
        for (kind, section) in sections {
            entries.push((file.len() as u32, section.len() as u32, *kind));
            file.extend_from_slice(section);
        }
        let directory = file.len() as u32;
        file.extend_from_slice(DIRECTORY);
        file.extend_from_slice(&0x0002_0000_u32.to_le_bytes());
        file.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for (offset, length, kind) in entries {
            file.extend_from_slice(&offset.to_le_bytes());
            file.extend_from_slice(&length.to_le_bytes());
            file.extend_from_slice(kind);
        }
        file.extend_from_slice(&directory.to_le_bytes());
        file
    }

    #[test]
    fn the_largest_jpeg_image_is_found() {
        let file = x3f(&[
            (b"PROP", vec![1, 2, 3]),
            (b"IMAG", image(JPEG, 160, 120, b"\xff\xd8small")),
            (b"IMA2", image(3, 2640, 1760, b"raw rgb")),
            (b"IMA2", image(JPEG, 2640, 1760, b"\xff\xd8large")),
        ]);
        assert_eq!(embedded_jpeg(&file), Some(&b"\xff\xd8large"[..]));
    }

    #[test]
    fn foreign_or_truncated_input_reads_as_nothing() {
        let file = x3f(&[(b"IMAG", image(JPEG, 160, 120, b"\xff\xd8jpeg"))]);
        assert!(embedded_jpeg(&file).is_some());
        assert_eq!(embedded_jpeg(&file[..file.len() - 1]), None);
        assert_eq!(embedded_jpeg(b"II*\0 not an X3F"), None);
        let mut pointed_away = file.clone();
        let end = pointed_away.len();
        pointed_away[end - 4..].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(embedded_jpeg(&pointed_away), None);
        let not_jpeg = x3f(&[(b"IMAG", image(JPEG, 160, 120, b"no marker"))]);
        assert_eq!(embedded_jpeg(&not_jpeg), None);
    }
}
