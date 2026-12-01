//! The Nikon maker notes (#274): their layout, shared with `nef.rs`, and the
//! Picture Control the Info panel shows.
//!
//! A Nikon maker note starts with `Nikon\0` and a four-byte version, then a
//! whole TIFF structure (header included) whose offsets are relative to its
//! own header at byte 10. Tag ids and names come from ExifTool's published
//! Nikon tag table, checked against exiftool dumps (as a black box) of the
//! Z 50 fixtures and of Z 30, Z fc and Z 8 files.
//!
//! `PictureControlData` (`0x0023`) is a binary record. In version `03xx`
//! (every reviewed Z body) the Picture Control's name is the 20 bytes of
//! ASCII at byte 8 and the one it is based on the 20 at byte 28. Earlier
//! versions are laid out differently and are not read.

use photo_metadata::NikonPictureControl;

use super::tiff::{Ifd, Tiff, UNDEFINED};

const MAGIC: &[u8] = b"Nikon\0";
/// The maker note's own TIFF header, after the magic and version.
const TIFF_START: usize = 10;
const PICTURE_CONTROL_DATA: u16 = 0x0023;
const PICTURE_CONTROL_VERSION: &[u8] = b"03";
const NAME: std::ops::Range<usize> = 8..28;
const BASE: std::ops::Range<usize> = 28..48;

/// IFD0 of a Nikon maker note; `None` for other notes.
pub(crate) fn maker_note(note: &[u8]) -> Option<Ifd<'_>> {
    if !note.starts_with(MAGIC) {
        return None;
    }
    Tiff::parse(note.get(TIFF_START..)?)?.first_ifd()
}

/// The Picture Control a Nikon maker note records, or `None` when it is not
/// a Nikon note, has no `03xx` Picture Control record or no name in it.
pub(crate) fn picture_control(note: &[u8]) -> Option<NikonPictureControl> {
    let entry = maker_note(note)?
        .entry(PICTURE_CONTROL_DATA)
        .filter(|entry| entry.field_type == UNDEFINED)?;
    let data = entry.data;
    if !data.starts_with(PICTURE_CONTROL_VERSION) || data.len() < BASE.end {
        return None;
    }
    let text = |range: std::ops::Range<usize>| {
        let field = &data[range];
        let end = field
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(field.len());
        let field = &field[..end];
        field
            .iter()
            .all(|byte| byte.is_ascii_graphic() || *byte == b' ')
            .then(|| super::text(field))
            .flatten()
    };
    Some(NikonPictureControl {
        name: text(NAME)?,
        base: text(BASE),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::tiff::build::{Field, Writer};
    use super::super::tiff::{LONG, UNDEFINED};
    use super::*;

    /// A Nikon maker note with `fields`: magic, version, then a TIFF.
    pub(crate) fn note(little_endian: bool, fields: Vec<Field>) -> Vec<u8> {
        let writer = Writer { little_endian };
        let mut note = MAGIC.to_vec();
        note.extend_from_slice(&[0x02, 0x10, 0x00, 0x00]);
        note.extend(writer.tiff(fields));
        note
    }

    pub(crate) fn picture_control_record(version: &[u8; 4], name: &[u8], base: &[u8]) -> Field {
        let mut value = vec![0_u8; 108];
        value[..4].copy_from_slice(version);
        value[4..8].copy_from_slice(version);
        value[NAME.start..NAME.start + name.len()].copy_from_slice(name);
        value[BASE.start..BASE.start + base.len()].copy_from_slice(base);
        Field {
            tag: PICTURE_CONTROL_DATA,
            field_type: UNDEFINED,
            count: 108,
            value,
        }
    }

    #[test]
    fn reads_the_name_and_base_in_either_byte_order() {
        for little_endian in [true, false] {
            let note = note(
                little_endian,
                vec![picture_control_record(
                    b"0300",
                    b"MY LANDSCAPE",
                    b"LANDSCAPE",
                )],
            );
            assert_eq!(
                picture_control(&note),
                Some(NikonPictureControl {
                    name: "MY LANDSCAPE".into(),
                    base: Some("LANDSCAPE".into()),
                })
            );
        }
    }

    #[test]
    fn other_versions_notes_and_malformed_records_are_none() {
        let read = |field| picture_control(&note(true, vec![field]));
        assert_eq!(
            read(picture_control_record(b"0100", b"STANDARD", b"")),
            None
        );
        assert_eq!(read(picture_control_record(b"0310", b"", b"AUTO")), None);
        assert_eq!(read(picture_control_record(b"0310", b"BAD\x01", b"")), None);
        assert_eq!(
            read(picture_control_record(b"0302", b"STANDARD", b"")),
            Some(NikonPictureControl {
                name: "STANDARD".into(),
                base: None,
            })
        );
        let short = Field {
            tag: PICTURE_CONTROL_DATA,
            field_type: UNDEFINED,
            count: 30,
            value: b"03000300AUTO\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0".to_vec(),
        };
        assert_eq!(read(short), None);
        let wrong_type = Field {
            tag: PICTURE_CONTROL_DATA,
            field_type: LONG,
            count: 1,
            value: vec![0; 4],
        };
        assert_eq!(read(wrong_type), None);
        let mut fuji = b"FUJIFILM".to_vec();
        fuji.extend_from_slice(&[0; 64]);
        assert_eq!(picture_control(&fuji), None);
        let good = note(
            true,
            vec![picture_control_record(b"0300", b"AUTO", b"AUTO")],
        );
        for cut in 0..good.len() {
            let _ = picture_control(&good[..cut]);
        }
    }
}
