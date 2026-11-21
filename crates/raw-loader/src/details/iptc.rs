//! IPTC-IIM (IPTC Information Interchange Model 4.2) record 2, and the
//! Photoshop image resource block (`8BIM`, resource 0x0404) that carries it
//! in a JPEG's `APP13` segment.

use photo_metadata::Descriptive;

use super::limits::{MAX_LIST, MAX_RESOURCES};

const TAG_MARKER: u8 = 0x1c;
const ENVELOPE: u8 = 1;
const APPLICATION: u8 = 2;
const CODED_CHARACTER_SET: u8 = 90;
const UTF8_ESCAPE: &[u8] = b"\x1b%G";

const OBJECT_NAME: u8 = 5;
const KEYWORDS: u8 = 25;
const BY_LINE: u8 = 80;
const CITY: u8 = 90;
const SUBLOCATION: u8 = 92;
const PROVINCE_STATE: u8 = 95;
const COUNTRY_CODE: u8 = 100;
const COUNTRY_NAME: u8 = 101;
const HEADLINE: u8 = 105;
const COPYRIGHT_NOTICE: u8 = 116;
const CAPTION: u8 = 120;

const IRB_SIGNATURE: &[u8] = b"8BIM";
const IPTC_RESOURCE: u16 = 0x0404;

/// The IPTC-IIM stream in a Photoshop image resource block.
pub(crate) fn from_resources(block: &[u8]) -> Option<&[u8]> {
    let mut at = 0_usize;
    for _ in 0..MAX_RESOURCES {
        let header = block.get(at..at.checked_add(6)?)?;
        if &header[..4] != IRB_SIGNATURE {
            return None;
        }
        let id = u16::from_be_bytes([header[4], header[5]]);
        // A Pascal name, padded so that length byte plus name is even.
        let name_length = usize::from(*block.get(at + 6)?);
        let name = (1 + name_length).next_multiple_of(2);
        let size_at = at.checked_add(6 + name)?;
        let size = usize::try_from(u32::from_be_bytes(
            block
                .get(size_at..size_at.checked_add(4)?)?
                .try_into()
                .ok()?,
        ))
        .ok()?;
        let data_at = size_at + 4;
        let data = block.get(data_at..data_at.checked_add(size)?)?;
        if id == IPTC_RESOURCE {
            return Some(data);
        }
        at = data_at + size.next_multiple_of(2);
        if at >= block.len() {
            return None;
        }
    }
    None
}

/// Record 2's descriptive datasets. A malformed stream keeps what was read
/// before the fault; an extended-length dataset (over 32 KiB) ends it.
pub(crate) fn read(stream: &[u8]) -> Descriptive {
    let mut descriptive = Descriptive::default();
    let mut utf8 = false;
    let mut keywords = Vec::new();
    let mut creators = Vec::new();
    let mut overflow = false;
    let mut at = 0_usize;
    while let Some(header) = stream.get(at..at + 5) {
        if header[0] != TAG_MARKER {
            break;
        }
        let (record, dataset) = (header[1], header[2]);
        let length = u16::from_be_bytes([header[3], header[4]]);
        if length & 0x8000 != 0 {
            break;
        }
        let Some(data) = stream.get(at + 5..at + 5 + usize::from(length)) else {
            break;
        };
        at += 5 + usize::from(length);
        if record == ENVELOPE && dataset == CODED_CHARACTER_SET {
            utf8 = data == UTF8_ESCAPE;
            continue;
        }
        if record != APPLICATION {
            continue;
        }
        let value = || decode(data, utf8);
        let set = |field: &mut Option<String>| {
            if field.is_none() {
                *field = value();
            }
        };
        match dataset {
            OBJECT_NAME => set(&mut descriptive.title),
            HEADLINE => set(&mut descriptive.headline),
            CAPTION => set(&mut descriptive.caption),
            COPYRIGHT_NOTICE => set(&mut descriptive.copyright),
            CITY => set(&mut descriptive.location.city),
            SUBLOCATION => set(&mut descriptive.location.sublocation),
            PROVINCE_STATE => set(&mut descriptive.location.state),
            COUNTRY_CODE => set(&mut descriptive.location.country_code),
            COUNTRY_NAME => set(&mut descriptive.location.country),
            KEYWORDS | BY_LINE => {
                let list = if dataset == KEYWORDS {
                    &mut keywords
                } else {
                    &mut creators
                };
                if let Some(value) = value() {
                    if list.len() >= MAX_LIST {
                        overflow = true;
                    } else {
                        list.push(value);
                    }
                }
            }
            _ => {}
        }
    }
    if !overflow {
        descriptive.keywords = keywords;
        descriptive.creators = creators;
    }
    descriptive
}

/// UTF-8 when declared (1:90) or when the bytes are valid UTF-8, else
/// ISO 8859-1.
fn decode(data: &[u8], utf8: bool) -> Option<String> {
    match std::str::from_utf8(data) {
        Ok(text) => super::clean(text),
        Err(_) if utf8 => None,
        Err(_) => super::clean(
            &data
                .iter()
                .map(|&byte| char::from(byte))
                .collect::<String>(),
        ),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn dataset(record: u8, dataset: u8, data: &[u8]) -> Vec<u8> {
        let mut out = vec![TAG_MARKER, record, dataset];
        out.extend((data.len() as u16).to_be_bytes());
        out.extend(data);
        out
    }

    pub(crate) fn sample_stream() -> Vec<u8> {
        [
            dataset(1, CODED_CHARACTER_SET, UTF8_ESCAPE),
            dataset(2, 0, &[0, 4]),
            dataset(2, OBJECT_NAME, "Nyhavn i regn".as_bytes()),
            dataset(2, CAPTION, "Både både og".as_bytes()),
            dataset(2, KEYWORDS, b"harbour"),
            dataset(2, KEYWORDS, "København".as_bytes()),
            dataset(2, BY_LINE, b"Thomas"),
            dataset(2, COPYRIGHT_NOTICE, "© 2026".as_bytes()),
            dataset(2, CITY, "København".as_bytes()),
            dataset(2, SUBLOCATION, b"Nyhavn"),
            dataset(2, COUNTRY_NAME, b"Denmark"),
            dataset(2, COUNTRY_CODE, b"DNK"),
            dataset(2, HEADLINE, b"Rain"),
        ]
        .concat()
    }

    /// A Photoshop resource block with a named resource before the IPTC.
    pub(crate) fn resources(iptc: &[u8]) -> Vec<u8> {
        let mut out = IRB_SIGNATURE.to_vec();
        out.extend(0x03ed_u16.to_be_bytes());
        out.extend([3, b'a', b'b', b'c']);
        out.extend(3_u32.to_be_bytes());
        out.extend([1, 2, 3, 0]);
        out.extend(IRB_SIGNATURE);
        out.extend(IPTC_RESOURCE.to_be_bytes());
        out.extend([0, 0]);
        out.extend((iptc.len() as u32).to_be_bytes());
        out.extend(iptc);
        if iptc.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    #[test]
    fn reads_record_two_in_utf8() {
        let descriptive = read(from_resources(&resources(&sample_stream())).expect("iptc"));
        assert_eq!(descriptive.title.as_deref(), Some("Nyhavn i regn"));
        assert_eq!(descriptive.caption.as_deref(), Some("Både både og"));
        assert_eq!(descriptive.keywords, ["harbour", "København"]);
        assert_eq!(descriptive.creators, ["Thomas"]);
        assert_eq!(descriptive.copyright.as_deref(), Some("© 2026"));
        assert_eq!(
            descriptive.location.summary().as_deref(),
            Some("Nyhavn, København, Denmark")
        );
        assert_eq!(descriptive.location.country_code.as_deref(), Some("DNK"));
        assert_eq!(descriptive.headline.as_deref(), Some("Rain"));
    }

    #[test]
    fn undeclared_non_utf8_text_is_latin_1() {
        let stream = dataset(2, CITY, b"K\xf8benhavn");
        assert_eq!(read(&stream).location.city.as_deref(), Some("København"));
        let declared = [dataset(1, CODED_CHARACTER_SET, UTF8_ESCAPE), stream].concat();
        assert_eq!(read(&declared).location.city, None);
    }

    #[test]
    fn malformed_streams_keep_what_came_before_the_fault() {
        let mut stream = dataset(2, OBJECT_NAME, b"kept");
        stream.extend([TAG_MARKER, 2, CAPTION, 0x80, 0x04, 0, 0, 0x10, 0]);
        stream.extend(dataset(2, HEADLINE, b"after"));
        let descriptive = read(&stream);
        assert_eq!(descriptive.title.as_deref(), Some("kept"));
        assert_eq!(descriptive.caption, None);
        assert_eq!(descriptive.headline, None);
        let mut short = dataset(2, CAPTION, b"0123456789");
        short.truncate(10);
        assert_eq!(read(&short), Descriptive::default());
        assert_eq!(read(b"\x1c"), Descriptive::default());
        assert_eq!(read(b"garbage"), Descriptive::default());
        // Too many keywords reads as no keywords.
        let many: Vec<u8> = (0..=MAX_LIST)
            .flat_map(|index| dataset(2, KEYWORDS, format!("k{index}").as_bytes()))
            .collect();
        assert!(read(&many).keywords.is_empty());
    }

    #[test]
    fn malformed_resource_blocks_have_no_iptc() {
        let block = resources(&sample_stream());
        for length in 0..block.len().min(40) {
            assert_eq!(from_resources(&block[..length]), None, "{length}");
        }
        assert_eq!(from_resources(b"8BIM\x04\x04\0\0\xff\xff\xff\xff"), None);
        assert_eq!(from_resources(b"XXXX\x04\x04\0\0\0\0\0\0"), None);
    }
}
