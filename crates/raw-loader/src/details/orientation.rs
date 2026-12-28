//! Orientation alone, without mapping the original or asking the decoder
//! to prefetch its pixels. Offsets are sought, not read through.

#[cfg(test)]
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::limits::{MAX_IFD_ENTRIES, MAX_JPEG_SEGMENTS};
use super::tiff::{SHORT, Tiff};
use super::{RAF_JPEG_POINTER, RAF_MAGIC};
use crate::metadata::ExifOrientation;

const ORIENTATION: u16 = 0x0112;
const MAX_READ: usize = 128 * 1024;

/// Reads only orientation metadata, with a 128 KiB total read budget.
/// TIFF-based originals, JPEG, RAF, CRW and CR3 use direct metadata seeks.
/// Other containers use a bounded prefix with the existing metadata readers.
/// Like inspection, a parsed header with a missing, unknown or invalid
/// orientation is upright (1). Only an unreadable or unparseable header,
/// or one beyond the budget, is absent. No file is mapped, pixels decoded
/// or sidecars read.
pub fn read_file_orientation(path: &Path) -> Option<u8> {
    read_orientation(&mut std::fs::File::open(path).ok()?)
}

/// Reader form of [`read_file_orientation`], also used to measure I/O.
pub fn read_orientation(reader: &mut (impl Read + Seek)) -> Option<u8> {
    let mut input = Input {
        reader,
        remaining: MAX_READ,
        failed: false,
    };
    let header = input.bytes(0, 16)?;
    if crate::crw::is_ciff(&header) {
        let little = header.starts_with(b"II");
        let base = u64::from(Tiff::with_order(&header, little).u32_at(2)?);
        let end = input.reader.seek(SeekFrom::End(0)).ok()?;
        return match input.ciff(base, end, little, 0)? {
            Some(value) => Some(value),
            None => (!input.failed).then_some(1),
        };
    }
    if header.starts_with(RAF_MAGIC) {
        let pointer = input.bytes(RAF_JPEG_POINTER as u64, 8)?;
        let start = u64::from(u32::from_be_bytes(pointer[..4].try_into().ok()?));
        let length = u64::from(u32::from_be_bytes(pointer[4..].try_into().ok()?));
        return input.jpeg(start, start.checked_add(length)?);
    }
    if header.starts_with(&[0xff, 0xd8]) {
        return input.jpeg(0, u64::MAX);
    }
    if &header[4..8] == b"ftyp" && &header[8..12] == b"crx " {
        return input.boxes(0, u64::MAX, 0, &mut 256);
    }
    if matches!(
        &header[..4],
        b"II*\0" | b"MM\0*" | b"IIRO" | b"IIRS" | b"MMOR" | b"IIU\0"
    ) {
        return input.tiff(header, 0, u64::MAX);
    }
    input.prefix()
}

/// A TIFF orientation value as inspection reads it: anything outside
/// 1..=8 is upright.
fn exif(value: u16) -> u8 {
    ExifOrientation::from_exif(value).exif_value() as u8
}

struct Input<'a, R> {
    reader: &'a mut R,
    remaining: usize,
    /// A read failed or ran over the budget: absent, never upright.
    failed: bool,
}

impl<R: Read + Seek> Input<'_, R> {
    fn bytes(&mut self, offset: u64, length: usize) -> Option<Vec<u8>> {
        let bytes = self.read(offset, length);
        self.failed |= bytes.is_none();
        bytes
    }

    fn read(&mut self, offset: u64, length: usize) -> Option<Vec<u8>> {
        self.remaining = self.remaining.checked_sub(length)?;
        self.reader.seek(SeekFrom::Start(offset)).ok()?;
        let mut bytes = vec![0; length];
        self.reader.read_exact(&mut bytes).ok()?;
        Some(bytes)
    }

    fn prefix(&mut self) -> Option<u8> {
        self.reader.seek(SeekFrom::Start(0)).ok()?;
        let mut bytes = Vec::new();
        self.reader
            .take(self.remaining as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        self.remaining = 0;
        if let Some(value) = crate::maker::Maker::of_file(&bytes).orientation(&bytes) {
            return Some(value.exif_value() as u8);
        }
        crate::inspect::contain_panic(Path::new("orientation header"), || {
            let source =
                rawler::rawsource::RawSource::new_from_shared_vec(std::sync::Arc::new(bytes));
            let decoder = rawler::get_decoder(&source).ok()?;
            let metadata = decoder
                .raw_metadata(&source, &rawler::decoders::RawDecodeParams::default())
                .ok()?;
            // Parsed: a missing or unknown value is upright, as in inspection.
            Some(exif(metadata.exif.orientation.unwrap_or(1)))
        })
        .ok()
        .flatten()
    }

    /// The first `ImageInfo` rotation in this heap or the heaps it holds,
    /// depth first, as the CRW reader finds it. The outer `None` is an
    /// unreadable heap table; entries outside their heap are skipped.
    fn ciff(&mut self, base: u64, end: u64, little: bool, depth: usize) -> Option<Option<u8>> {
        use crate::crw::{HEAP_TYPES, IMAGE_INFO, LOCATION_BITS, MAX_DEPTH, TYPE_BITS};
        if depth > MAX_DEPTH || end.checked_sub(base)? < 4 {
            return None;
        }
        let offset = self.bytes(end.checked_sub(4)?, 4)?;
        let at = base.checked_add(u64::from(Tiff::with_order(&offset, little).u32_at(0)?))?;
        if at.checked_add(2)? > end.checked_sub(4)? {
            return None;
        }
        let count = self.bytes(at, 2)?;
        let count = usize::from(Tiff::with_order(&count, little).u16_at(0)?);
        if count > MAX_IFD_ENTRIES || at.checked_add(2 + count as u64 * 10)? > end - 4 {
            return None;
        }
        let entries = self.bytes(at.checked_add(2)?, count * 10)?;
        let table = Tiff::with_order(&entries, little);
        for index in 0..count {
            let entry = index * 10;
            let tag = table.u16_at(entry)?;
            let kind = tag & !LOCATION_BITS;
            if kind != IMAGE_INFO && !HEAP_TYPES.contains(&(kind & TYPE_BITS)) {
                continue;
            }
            match tag & LOCATION_BITS {
                0 => {}
                // An in-record ImageInfo is too short for a rotation.
                crate::crw::IN_RECORD if kind == IMAGE_INFO => return Some(Some(1)),
                _ => continue,
            }
            let size = u64::from(table.u32_at(entry + 2)?);
            let start = base.checked_add(u64::from(table.u32_at(entry + 6)?))?;
            let Some(stop) = start.checked_add(size).filter(|stop| *stop <= end) else {
                continue;
            };
            if kind == IMAGE_INFO {
                if size < 16 {
                    return Some(Some(1));
                }
                let bytes = self.bytes(start.checked_add(12)?, 4)?;
                let rotation = Tiff::with_order(&bytes, little).u32_at(0)? as i32;
                return Some(Some(
                    crate::crw::rotation_orientation(rotation)
                        .map_or(1, |value| value.exif_value() as u8),
                ));
            }
            if let Some(Some(value)) = self.ciff(start, stop, little, depth + 1) {
                return Some(Some(value));
            }
            if self.failed {
                return None;
            }
        }
        Some(None)
    }

    fn tiff(&mut self, mut header: Vec<u8>, base: u64, end: u64) -> Option<u8> {
        // ORF and RW2 use TIFF's IFD layout with their own magic.
        let magic = match &header[..4] {
            b"IIRO" | b"IIRS" | b"IIU\0" => *b"II*\0",
            b"MMOR" => *b"MM\0*",
            _ => header[..4].try_into().ok()?,
        };
        header[..4].copy_from_slice(&magic);
        let tiff = Tiff::parse(&header)?;
        let at = base.checked_add(u64::from(tiff.u32_at(4)?))?;
        if at.checked_add(2)? > end {
            return None;
        }
        let count = self.bytes(at, 2)?;
        let little = header.starts_with(b"II");
        let count = Tiff::with_order(&count, little).u16_at(0)?;
        if usize::from(count) > MAX_IFD_ENTRIES {
            return None;
        }
        let length = usize::from(count) * 12;
        if at.checked_add(2 + length as u64)? > end {
            return None;
        }
        let table = self.bytes(at.checked_add(2)?, length)?;
        let table = Tiff::with_order(&table, little);
        // As inspection reads it: no tag, another type or no value is
        // upright; a SHORT's first value counts.
        let Some(entry) = (0..usize::from(count))
            .map(|index| index * 12)
            .find(|&entry| table.u16_at(entry) == Some(ORIENTATION))
        else {
            return Some(1);
        };
        let values = table.u32_at(entry + 4)?;
        if table.u16_at(entry + 2)? != SHORT || values == 0 {
            return Some(1);
        }
        let value = if values <= 2 {
            table.u16_at(entry + 8)?
        } else {
            let at = base.checked_add(u64::from(table.u32_at(entry + 8)?))?;
            if at.checked_add(2)? > end {
                return None;
            }
            let bytes = self.bytes(at, 2)?;
            Tiff::with_order(&bytes, little).u16_at(0)?
        };
        Some(exif(value))
    }

    fn jpeg(&mut self, start: u64, end: u64) -> Option<u8> {
        if start.checked_add(2)? > end || self.bytes(start, 2)? != [0xff, 0xd8] {
            return None;
        }
        let mut at = start.checked_add(2)?;
        for _ in 0..MAX_JPEG_SEGMENTS {
            if at.checked_add(4)? > end {
                return None;
            }
            let marker = self.bytes(at, 2)?;
            if marker[0] != 0xff {
                return None;
            }
            match marker[1] {
                0xda | 0xd9 => return None,
                0xff => {
                    at = at.checked_add(1)?;
                    continue;
                }
                0x01 | 0xd0..=0xd7 => {
                    at = at.checked_add(2)?;
                    continue;
                }
                _ => {}
            }
            let length = self.bytes(at.checked_add(2)?, 2)?;
            let length = usize::from(u16::from_be_bytes(length.try_into().ok()?));
            let next = at.checked_add(2 + length as u64)?;
            if length < 2 || next > end {
                return None;
            }
            if marker[1] == 0xe1 && length >= 16 {
                let signature = self.bytes(at.checked_add(4)?, 6)?;
                if signature == b"Exif\0\0" {
                    let base = at.checked_add(10)?;
                    let header = self.bytes(base, 8)?;
                    return self.tiff(header, base, next);
                }
            }
            at = next;
        }
        None
    }

    fn boxes(&mut self, mut at: u64, end: u64, depth: u8, left: &mut usize) -> Option<u8> {
        // ISO BMFF box headers; Canon's descriptor UUID holds CMT1 TIFF.
        const CANON: [u8; 16] = [
            0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b,
            0x6a, 0x48,
        ];
        if depth > 2 {
            return None;
        }
        while at.checked_add(8)? <= end {
            *left = left.checked_sub(1)?;
            let header = self.bytes(at, 8)?;
            let size = u32::from_be_bytes(header[..4].try_into().ok()?);
            let mut body = at.checked_add(8)?;
            let size = if size == 1 {
                let extended = self.bytes(body, 8)?;
                body = body.checked_add(8)?;
                u64::from_be_bytes(extended.try_into().ok()?)
            } else if size == 0 {
                end.checked_sub(at)?
            } else {
                u64::from(size)
            };
            let next = at.checked_add(size)?;
            if next < body || next > end {
                return None;
            }
            match &header[4..8] {
                b"CMT1" if depth == 2 && body.checked_add(8)? <= next => {
                    let header = self.bytes(body, 8)?;
                    return self.tiff(header, body, next);
                }
                b"moov" if depth == 0 => {
                    if let Some(value) = self.boxes(body, next, depth + 1, left) {
                        return Some(value);
                    }
                }
                b"uuid" if depth == 1 && body.checked_add(16)? <= next => {
                    if self.bytes(body, 16)? == CANON
                        && let Some(value) =
                            self.boxes(body.checked_add(16)?, next, depth + 1, left)
                    {
                        return Some(value);
                    }
                }
                _ => {}
            }
            if next <= at {
                return None;
            }
            at = next;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Result};

    use super::*;
    use crate::details::jpeg::tests::jpeg;
    use crate::details::tiff::build::Writer;

    struct Counted<R> {
        inner: R,
        bytes: usize,
    }

    impl<R: Read> Read for Counted<R> {
        fn read(&mut self, out: &mut [u8]) -> Result<usize> {
            let count = self.inner.read(out)?;
            self.bytes += count;
            Ok(count)
        }
    }

    impl<R: Seek> Seek for Counted<R> {
        fn seek(&mut self, from: SeekFrom) -> Result<u64> {
            self.inner.seek(from)
        }
    }

    fn tiff(little_endian: bool, value: u16) -> Vec<u8> {
        let writer = Writer { little_endian };
        let mut bytes = if little_endian { b"II*\0" } else { b"MM\0*" }.to_vec();
        bytes.extend([0; 4]);
        let at = writer.ifd(
            &mut bytes,
            0,
            &mut [writer.field_u16(ORIENTATION, &[value])],
        );
        bytes[4..8].copy_from_slice(&writer.u32(at));
        bytes
    }

    #[test]
    fn orientation_reads_only_the_ifd_or_raf_exif_in_both_byte_orders() {
        for little in [true, false] {
            for value in 1..=8 {
                let tiff = tiff(little, value);
                let jpeg = jpeg(Some(&tiff), None, None);
                let mut raf = RAF_MAGIC.to_vec();
                raf.resize(256, 0);
                raf[0x54..0x58].copy_from_slice(&256_u32.to_be_bytes());
                raf[0x58..0x5c].copy_from_slice(&(jpeg.len() as u32).to_be_bytes());
                raf.extend(&jpeg);
                for mut bytes in [tiff, jpeg, raf] {
                    bytes.resize(8 * 1024 * 1024, 0);
                    let mut reader = Counted {
                        inner: Cursor::new(bytes),
                        bytes: 0,
                    };
                    assert_eq!(read_orientation(&mut reader), Some(value as u8));
                    assert!(reader.bytes < 256, "{}", reader.bytes);
                }
            }
        }
    }

    #[test]
    fn orientation_seeks_to_a_far_ifd_without_reading_the_pixels() {
        let tiff = tiff(true, 6);
        let mut bytes = tiff[..8].to_vec();
        bytes[4..8].copy_from_slice(&(4 * 1024 * 1024_u32).to_le_bytes());
        bytes.resize(4 * 1024 * 1024, 0);
        bytes.extend(&tiff[8..]);
        let mut reader = Counted {
            inner: Cursor::new(bytes),
            bytes: 0,
        };
        assert_eq!(read_orientation(&mut reader), Some(6));
        assert_eq!(reader.bytes, 30);
    }

    #[test]
    fn orientation_reads_cr3_metadata_boxes_without_the_media_payload() {
        fn boxed(kind: &[u8; 4], bytes: &[u8], extended: bool) -> Vec<u8> {
            let mut out = if extended {
                1_u32
            } else {
                (bytes.len() + 8) as u32
            }
            .to_be_bytes()
            .to_vec();
            out.extend(kind);
            if extended {
                out.extend(((bytes.len() + 16) as u64).to_be_bytes());
            }
            out.extend(bytes);
            out
        }
        for extended in [false, true] {
            let mut bytes = boxed(b"ftyp", b"crx \0\0\0\0", false);
            bytes.extend(boxed(b"free", &[0; 1024], extended));
            let mut uuid = vec![
                0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b,
                0x6a, 0x48,
            ];
            uuid.extend(boxed(b"CMT1", &tiff(false, 8), extended));
            bytes.extend(boxed(b"moov", &boxed(b"uuid", &uuid, extended), extended));
            bytes.extend(boxed(b"mdat", &[0; 1024 * 1024], false));
            let mut reader = Counted {
                inner: Cursor::new(bytes.clone()),
                bytes: 0,
            };
            assert_eq!(read_orientation(&mut reader), Some(8));
            assert!(reader.bytes < 256);
            // The metadata must not escape its CMT1 box.
            let at = bytes.windows(4).position(|w| w == b"MM\0*").unwrap();
            bytes[at + 4..at + 8].copy_from_slice(&0xffff_fff0_u32.to_be_bytes());
            assert_eq!(read_orientation(&mut Cursor::new(bytes)), None);
        }
        let mut no_tag = tiff(true, 6);
        no_tag[10..12].copy_from_slice(&0x0100_u16.to_le_bytes());
        assert_eq!(read_orientation(&mut Cursor::new(no_tag)), Some(1));
    }

    #[test]
    fn orientation_rejects_malformed_and_oversized_headers_with_bounded_io() {
        let valid = tiff(true, 6);
        for length in 0..22 {
            assert_eq!(read_orientation(&mut Cursor::new(&valid[..length])), None);
        }
        let mut oversized = valid.clone();
        oversized[8..10].copy_from_slice(&1025_u16.to_le_bytes());
        // A SHORT array outside the IFD that points past the file.
        let mut far = valid.clone();
        far[14..18].copy_from_slice(&3_u32.to_le_bytes());
        far[18..22].copy_from_slice(&0xffff_0000_u32.to_le_bytes());
        for bytes in [oversized, far, vec![0xff; 1 << 20]] {
            let mut reader = Counted {
                inner: Cursor::new(bytes),
                bytes: 0,
            };
            assert_eq!(read_orientation(&mut reader), None);
            assert!(reader.bytes <= MAX_READ);
        }
    }

    #[test]
    fn orientation_values_inspection_ignores_read_as_upright() {
        // Inspection reads these as upright (#365 review); absent would
        // instead keep Lightroom's orientation and drop the user's turn.
        let mut long = tiff(true, 6);
        long[12..14].copy_from_slice(&4_u16.to_le_bytes());
        let mut no_values = tiff(true, 6);
        no_values[14..18].copy_from_slice(&0_u32.to_le_bytes());
        let mut empty_ifd = tiff(true, 6);
        empty_ifd[8..10].copy_from_slice(&0_u16.to_le_bytes());
        for bytes in [tiff(true, 0), tiff(false, 9), long, no_values, empty_ifd] {
            assert_eq!(read_orientation(&mut Cursor::new(bytes)), Some(1));
        }
        // A SHORT array: its first value counts, inline or at its offset.
        let mut pair = tiff(true, 6);
        pair[14..18].copy_from_slice(&2_u32.to_le_bytes());
        assert_eq!(read_orientation(&mut Cursor::new(pair)), Some(6));
        let mut array = tiff(false, 1);
        let at = array.len() as u32;
        array.extend([0, 8, 0, 1, 0, 1]);
        array[14..18].copy_from_slice(&3_u32.to_be_bytes());
        array[18..22].copy_from_slice(&at.to_be_bytes());
        assert_eq!(read_orientation(&mut Cursor::new(array)), Some(8));
    }

    #[test]
    fn orientation_bytes_read_for_reviewed_corpus_originals() {
        let names = [
            "pentax-k10d-iso100.pef",
            "fujifilm-x-pro2-iso500-compressed.raf",
            "fujifilm-gfx-50r-iso100-compressed.raf",
            "nikon-z-50-iso250-12bit-lossless.nef",
            "canon-eos-5d-iso400.cr2",
            "apple-iphone-16-pro-max-proraw.dng",
            "canon-eos-10d.crw",
        ];
        require_raw_fixtures!(names);
        for name in names {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/raw")
                .join(name);
            let file = std::fs::File::open(&path).unwrap();
            let full_prefetch = file.metadata().unwrap().len();
            let mut reader = Counted {
                inner: file,
                bytes: 0,
            };
            let orientation = read_orientation(&mut reader);
            let before = crate::RawDecoder
                .inspect(&path, crate::InspectOptions::default())
                .unwrap();
            assert_eq!(
                orientation.map(u16::from),
                Some(before.capture.orientation.exif_value()),
                "{name}"
            );
            assert!(reader.bytes <= MAX_READ);
            assert!((reader.bytes as u64) < full_prefetch / 100);
            eprintln!(
                "{name}: old mmap advice {full_prefetch} bytes; orientation reader {} bytes",
                reader.bytes
            );
        }
    }
}
