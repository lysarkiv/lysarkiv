//! Canon CRW (CIFF) reads `rawler` 0.7.2 lacks (#275): the embedded JPEG
//! the camera wrote beside the raw data (`JpgFromRaw`, tag `0x2007` in the
//! root heap), for the Library's thumbnail. `rawler`'s CRW decoder exposes
//! no preview, so without this a CRW shows an empty tile.
//!
//! A CIFF file is a byte-order mark (`II` or `MM`), the header length
//! (`u32`), the signature `HEAPCCDR`, then the root heap up to the end of
//! the file. A heap's last four bytes are the offset of its table: a `u16`
//! entry count, then ten-byte entries of tag (`u16`), size and offset
//! (`u32`s, relative to the heap's start). A tag whose top two bits are
//! clear keeps its data in the heap.

const SIGNATURE: &[u8] = b"HEAPCCDR";
const JPG_FROM_RAW: u16 = 0x2007;
const LOCATION_BITS: u16 = 0xc000;
const JPEG_START: &[u8] = &[0xff, 0xd8];

/// Whether `file` starts like a CIFF file.
pub(crate) fn is_ciff(file: &[u8]) -> bool {
    matches!(file.get(..2), Some(b"II" | b"MM")) && file.get(6..14) == Some(SIGNATURE)
}

/// The embedded JPEG's bytes, if the root heap has one.
pub(crate) fn embedded_jpeg(file: &[u8]) -> Option<&[u8]> {
    if !is_ciff(file) {
        return None;
    }
    let little = file.starts_with(b"II");
    let u16_at = |bytes: &[u8], at: usize| {
        let pair: [u8; 2] = bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        })
    };
    let u32_at = |bytes: &[u8], at: usize| {
        let quad: [u8; 4] = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(quad)
        } else {
            u32::from_be_bytes(quad)
        } as usize)
    };
    let heap = file.get(u32_at(file, 2)?..)?;
    let table = u32_at(heap, heap.len().checked_sub(4)?)?;
    let count = usize::from(u16_at(heap, table)?);
    (0..count).find_map(|index| {
        let entry = table.checked_add(2)?.checked_add(index.checked_mul(10)?)?;
        let tag = u16_at(heap, entry)?;
        if tag & LOCATION_BITS != 0 || tag != JPG_FROM_RAW {
            return None;
        }
        let size = u32_at(heap, entry + 2)?;
        let offset = u32_at(heap, entry + 6)?;
        heap.get(offset..offset.checked_add(size)?)
            .filter(|jpeg| jpeg.starts_with(JPEG_START))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A little-endian CIFF file whose root heap holds `entries` (tag and
    /// data), each stored in the heap.
    fn ciff(entries: &[(u16, &[u8])]) -> Vec<u8> {
        let mut file = b"II".to_vec();
        file.extend_from_slice(&26_u32.to_le_bytes());
        file.extend_from_slice(SIGNATURE);
        file.resize(26, 0);
        let mut heap = Vec::new();
        let mut table = (entries.len() as u16).to_le_bytes().to_vec();
        for (tag, data) in entries {
            table.extend_from_slice(&tag.to_le_bytes());
            table.extend_from_slice(&(data.len() as u32).to_le_bytes());
            table.extend_from_slice(&(heap.len() as u32).to_le_bytes());
            heap.extend_from_slice(data);
        }
        let at = heap.len() as u32;
        heap.extend_from_slice(&table);
        heap.extend_from_slice(&at.to_le_bytes());
        file.extend_from_slice(&heap);
        file
    }

    #[test]
    fn the_root_heap_s_jpeg_is_found() {
        let jpeg: &[u8] = &[0xff, 0xd8, 1, 2, 3, 0xff, 0xd9];
        let file = ciff(&[(0x2005, b"raw data"), (JPG_FROM_RAW, jpeg)]);
        assert!(is_ciff(&file));
        assert_eq!(embedded_jpeg(&file), Some(jpeg));
        assert_eq!(embedded_jpeg(&ciff(&[(0x2005, b"raw data")])), None);
        assert_eq!(embedded_jpeg(&ciff(&[(JPG_FROM_RAW, b"not a jpeg")])), None);
    }

    #[test]
    fn foreign_and_truncated_input_reads_as_nothing() {
        let file = ciff(&[(JPG_FROM_RAW, &[0xff, 0xd8, 0, 0xff, 0xd9])]);
        for cut in 0..file.len() {
            let _ = embedded_jpeg(&file[..cut]);
        }
        let mut wild = file.clone();
        let table = wild.len() - 4;
        wild[table..].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(embedded_jpeg(&wild), None);
        assert!(!is_ciff(b"II*\0\x08\0\0\0"));
        assert_eq!(embedded_jpeg(b"FUJIFILMCCD-RAW "), None);
    }
}
