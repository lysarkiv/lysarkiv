//! JPEG (ITU-T T.81 / JFIF) marker segments carrying metadata: `APP1` Exif
//! (EXIF 2.32), `APP1` XMP (XMP part 3) and `APP13` Photoshop resources with
//! IPTC-IIM. Segments are walked from the start of image to the start of
//! scan, never into the entropy-coded data.

use super::limits::MAX_JPEG_SEGMENTS;

const START_OF_IMAGE: [u8; 2] = [0xff, 0xd8];
const APP1: u8 = 0xe1;
const APP13: u8 = 0xed;
const START_OF_SCAN: u8 = 0xda;
const END_OF_IMAGE: u8 = 0xd9;
const EXIF_HEADER: &[u8] = b"Exif\0\0";
const XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const PHOTOSHOP_HEADER: &[u8] = b"Photoshop 3.0\0";

/// The metadata payloads of a JPEG; the first of each kind wins.
#[derive(Default)]
pub(crate) struct Segments<'a> {
    pub(crate) exif: Option<&'a [u8]>,
    pub(crate) xmp: Option<&'a [u8]>,
    pub(crate) photoshop: Option<&'a [u8]>,
}

pub(crate) fn segments(jpeg: &[u8]) -> Segments<'_> {
    let mut found = Segments::default();
    if jpeg.get(0..2) != Some(&START_OF_IMAGE[..]) {
        return found;
    }
    let mut at = 2_usize;
    for _ in 0..MAX_JPEG_SEGMENTS {
        // Markers may be preceded by fill bytes.
        while jpeg.get(at) == Some(&0xff) && jpeg.get(at + 1) == Some(&0xff) {
            at += 1;
        }
        let (Some(&0xff), Some(&marker)) = (jpeg.get(at), jpeg.get(at + 1)) else {
            break;
        };
        if matches!(marker, START_OF_SCAN | END_OF_IMAGE) {
            break;
        }
        // Standalone markers have no length.
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            at += 2;
            continue;
        }
        let Some(length) = jpeg
            .get(at + 2..at + 4)
            .map(|bytes| usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
        else {
            break;
        };
        if length < 2 {
            break;
        }
        let Some(body) = jpeg.get(at + 4..at + 2 + length) else {
            break;
        };
        match marker {
            APP1 if found.exif.is_none() && body.starts_with(EXIF_HEADER) => {
                found.exif = Some(&body[EXIF_HEADER.len()..]);
            }
            APP1 if found.xmp.is_none() && body.starts_with(XMP_HEADER) => {
                found.xmp = Some(&body[XMP_HEADER.len()..]);
            }
            APP13 if found.photoshop.is_none() && body.starts_with(PHOTOSHOP_HEADER) => {
                found.photoshop = Some(&body[PHOTOSHOP_HEADER.len()..]);
            }
            _ => {}
        }
        at += 2 + length;
    }
    found
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn segment(marker: u8, header: &[u8], body: &[u8]) -> Vec<u8> {
        let mut out = vec![0xff, marker];
        out.extend(((2 + header.len() + body.len()) as u16).to_be_bytes());
        out.extend(header);
        out.extend(body);
        out
    }

    /// A JPEG with the given metadata payloads and a token scan.
    pub(crate) fn jpeg(
        exif: Option<&[u8]>,
        xmp: Option<&[u8]>,
        iptc_block: Option<&[u8]>,
    ) -> Vec<u8> {
        let mut out = START_OF_IMAGE.to_vec();
        out.extend(segment(0xe0, b"JFIF\0", &[1, 2, 0, 0, 1, 0, 1, 0, 0]));
        if let Some(exif) = exif {
            out.extend(segment(APP1, EXIF_HEADER, exif));
        }
        if let Some(xmp) = xmp {
            out.extend(segment(APP1, XMP_HEADER, xmp));
        }
        if let Some(block) = iptc_block {
            out.extend(segment(APP13, PHOTOSHOP_HEADER, block));
        }
        out.extend(segment(START_OF_SCAN, &[], &[1, 1, 0, 0, 0x3f, 0]));
        out.extend([0x12, 0x34, 0xff, 0xd9]);
        out
    }

    #[test]
    fn finds_each_payload_before_the_scan() {
        let bytes = jpeg(Some(b"II*\0"), Some(b"<x/>"), Some(b"8BIM"));
        let found = segments(&bytes);
        assert_eq!(found.exif, Some(&b"II*\0"[..]));
        assert_eq!(found.xmp, Some(&b"<x/>"[..]));
        assert_eq!(found.photoshop, Some(&b"8BIM"[..]));
        let bare = jpeg(None, None, None);
        let none = segments(&bare);
        assert!(none.exif.is_none() && none.xmp.is_none() && none.photoshop.is_none());
    }

    #[test]
    fn truncated_and_malformed_segments_stop_the_walk() {
        let bytes = jpeg(Some(b"II*\0"), Some(b"<x/>"), Some(b"8BIM"));
        for length in 0..bytes.len() {
            let _ = segments(&bytes[..length]);
        }
        assert!(segments(b"\xff\xd8\xff\xe1\x00\x01").exif.is_none());
        assert!(segments(b"\xff\xd8\xff\xe1\xff\xff").exif.is_none());
        assert!(segments(b"not a jpeg").exif.is_none());
    }
}
