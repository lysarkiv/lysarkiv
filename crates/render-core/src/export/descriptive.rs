//! Descriptive metadata in exported JPEGs (#191, phase 2): an XMP packet
//! (XMP part 1 and 3, `APP1`) and an IPTC-IIM 4.2 record in a Photoshop
//! image resource block (`APP13`), inserted after the encoder's own `APPn`
//! segments (JFIF, Exif, ICC).
//!
//! Both carry the same fields: title, headline, caption, keywords,
//! creators, copyright and the IPTC location. IIM is written as UTF-8
//! (record 1:90) and cut to IIM's per-dataset lengths at a character
//! boundary; XMP holds the full text. Hierarchical keywords, ratings and
//! labels are not written.

use photo_metadata::Descriptive;

const SOI: [u8; 2] = [0xff, 0xd8];
const APP1: u8 = 0xe1;
const APP13: u8 = 0xed;
const XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const PHOTOSHOP_HEADER: &[u8] = b"Photoshop 3.0\0";
/// The largest `APPn` body: the 16-bit length counts itself.
const MAX_SEGMENT_BODY: usize = 0xffff - 2;

/// `jpeg` with XMP and IPTC-IIM segments for `descriptive` inserted. An
/// empty `descriptive` or a stream that does not start like a JPEG is
/// returned unchanged.
pub fn embed_descriptive(jpeg: Vec<u8>, descriptive: &Descriptive) -> Vec<u8> {
    if !has_content(descriptive) || !jpeg.starts_with(&SOI) {
        return jpeg;
    }
    let mut segments = Vec::new();
    if let Some(packet) = fitting_xmp_packet(descriptive) {
        push_segment(&mut segments, APP1, &[XMP_HEADER, packet.as_bytes()]);
    }
    let resources = photoshop_resources(&iim_record(descriptive));
    if PHOTOSHOP_HEADER.len() + resources.len() <= MAX_SEGMENT_BODY {
        push_segment(&mut segments, APP13, &[PHOTOSHOP_HEADER, &resources]);
    }
    let at = after_leading_app_segments(&jpeg);
    let mut out = Vec::with_capacity(jpeg.len() + segments.len());
    out.extend_from_slice(&jpeg[..at]);
    out.extend_from_slice(&segments);
    out.extend_from_slice(&jpeg[at..]);
    out
}

fn has_content(descriptive: &Descriptive) -> bool {
    let location = &descriptive.location;
    [
        &descriptive.title,
        &descriptive.headline,
        &descriptive.caption,
        &descriptive.copyright,
        &location.sublocation,
        &location.city,
        &location.state,
        &location.country,
        &location.country_code,
    ]
    .iter()
    .any(|value| value.as_deref().is_some_and(|text| !text.trim().is_empty()))
        || !descriptive.keywords.is_empty()
        || !descriptive.creators.is_empty()
}

fn push_segment(out: &mut Vec<u8>, marker: u8, parts: &[&[u8]]) {
    let body: usize = parts.iter().map(|part| part.len()).sum();
    out.extend_from_slice(&[0xff, marker]);
    out.extend_from_slice(&((body + 2) as u16).to_be_bytes());
    for part in parts {
        out.extend_from_slice(part);
    }
}

/// The offset just past the start-of-image marker and every `APPn` segment
/// that follows it.
fn after_leading_app_segments(jpeg: &[u8]) -> usize {
    let mut at = SOI.len();
    while let (Some(&0xff), Some(&marker)) = (jpeg.get(at), jpeg.get(at + 1)) {
        if !(0xe0..=0xef).contains(&marker) {
            break;
        }
        let Some(length) = jpeg
            .get(at + 2..at + 4)
            .map(|bytes| usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
        else {
            break;
        };
        if length < 2 || at + 2 + length > jpeg.len() {
            break;
        }
        at += 2 + length;
    }
    at
}

/// The XMP packet, shortened until it fits one `APP1` segment: the caption
/// first, then keywords from the end. `None` if nothing makes it fit.
fn fitting_xmp_packet(descriptive: &Descriptive) -> Option<String> {
    let mut descriptive = descriptive.clone();
    loop {
        let packet = xmp_packet(&descriptive);
        if XMP_HEADER.len() + packet.len() <= MAX_SEGMENT_BODY {
            return Some(packet);
        }
        if let Some(caption) = descriptive.caption.as_mut().filter(|text| !text.is_empty()) {
            let keep = caption.chars().count() * 3 / 4;
            *caption = caption.chars().take(keep).collect();
        } else if descriptive.keywords.pop().is_none() {
            return None;
        }
    }
}

/// An XMP packet with the descriptive fields in the Dublin Core, Photoshop
/// and IPTC Core schemas.
pub(crate) fn xmp_packet(descriptive: &Descriptive) -> String {
    let mut body = String::new();
    let mut alt = |name: &str, value: &Option<String>| {
        if let Some(value) = non_empty(value) {
            body.push_str(&format!(
                "   <{name}>\n    <rdf:Alt>\n     <rdf:li xml:lang=\"x-default\">{}</rdf:li>\n    </rdf:Alt>\n   </{name}>\n",
                escape(value)
            ));
        }
    };
    alt("dc:title", &descriptive.title);
    alt("dc:description", &descriptive.caption);
    alt("dc:rights", &descriptive.copyright);
    let mut list = |name: &str, kind: &str, values: &[String]| {
        let values: Vec<&str> = values
            .iter()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .collect();
        if values.is_empty() {
            return;
        }
        body.push_str(&format!("   <{name}>\n    <rdf:{kind}>\n"));
        for value in values {
            body.push_str(&format!("     <rdf:li>{}</rdf:li>\n", escape(value)));
        }
        body.push_str(&format!("    </rdf:{kind}>\n   </{name}>\n"));
    };
    list("dc:subject", "Bag", &descriptive.keywords);
    list("dc:creator", "Seq", &descriptive.creators);
    let location = &descriptive.location;
    for (name, value) in [
        ("photoshop:Headline", &descriptive.headline),
        ("photoshop:City", &location.city),
        ("photoshop:State", &location.state),
        ("photoshop:Country", &location.country),
        ("Iptc4xmpCore:Location", &location.sublocation),
        ("Iptc4xmpCore:CountryCode", &location.country_code),
    ] {
        if let Some(value) = non_empty(value) {
            body.push_str(&format!("   <{name}>{}</{name}>\n", escape(value)));
        }
    }
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n \
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  \
         <rdf:Description rdf:about=\"\"\n    \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n    \
         xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\"\n    \
         xmlns:Iptc4xmpCore=\"http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/\">\n\
         {body}  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n\
         <?xpacket end=\"w\"?>"
    )
}

fn non_empty(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// XML character data: markup characters escaped, and characters XML 1.0
/// does not allow dropped.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(character),
            character if (character as u32) < 0x20 => {}
            '\u{fffe}' | '\u{ffff}' => {}
            character => out.push(character),
        }
    }
    out
}

const IIM_MARKER: u8 = 0x1c;
const RECORD_VERSION: u8 = 0;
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

/// An IPTC-IIM stream: record 1's coded character set (UTF-8) and record
/// 2's descriptive datasets, each cut to its IIM maximum length.
pub(crate) fn iim_record(descriptive: &Descriptive) -> Vec<u8> {
    let mut out = Vec::new();
    push_dataset(&mut out, 1, 90, b"\x1b%G");
    push_dataset(&mut out, 2, RECORD_VERSION, &4_u16.to_be_bytes());
    let location = &descriptive.location;
    let mut text = |dataset: u8, value: Option<&str>, limit: usize| {
        if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
            push_dataset(&mut out, 2, dataset, truncate(value, limit).as_bytes());
        }
    };
    text(OBJECT_NAME, descriptive.title.as_deref(), 64);
    for keyword in &descriptive.keywords {
        text(KEYWORDS, Some(keyword), 64);
    }
    for creator in &descriptive.creators {
        text(BY_LINE, Some(creator), 32);
    }
    text(CITY, location.city.as_deref(), 32);
    text(SUBLOCATION, location.sublocation.as_deref(), 32);
    text(PROVINCE_STATE, location.state.as_deref(), 32);
    text(COUNTRY_CODE, location.country_code.as_deref(), 3);
    text(COUNTRY_NAME, location.country.as_deref(), 64);
    text(HEADLINE, descriptive.headline.as_deref(), 256);
    text(COPYRIGHT_NOTICE, descriptive.copyright.as_deref(), 128);
    text(CAPTION, descriptive.caption.as_deref(), 2000);
    out
}

fn push_dataset(out: &mut Vec<u8>, record: u8, dataset: u8, data: &[u8]) {
    out.extend_from_slice(&[IIM_MARKER, record, dataset]);
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(data);
}

/// The longest prefix of `text` of at most `limit` bytes that ends on a
/// character boundary.
fn truncate(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// A Photoshop image resource block with one IPTC-NAA resource (0x0404).
fn photoshop_resources(iim: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(iim.len() + 13);
    out.extend_from_slice(b"8BIM");
    out.extend_from_slice(&0x0404_u16.to_be_bytes());
    // An empty Pascal name, padded to an even length.
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(iim.len() as u32).to_be_bytes());
    out.extend_from_slice(iim);
    if iim.len() % 2 == 1 {
        out.push(0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use photo_metadata::Location;

    fn sample() -> Descriptive {
        Descriptive {
            title: Some("Æblehøst <1>".into()),
            headline: Some("Harvest".into()),
            caption: Some("Apples & pears \"fresh\"".into()),
            keywords: vec!["æble".into(), "autumn".into()],
            creators: vec!["Ida Ørsted".into()],
            copyright: Some("© 2024 Ida Ørsted".into()),
            location: Location {
                sublocation: Some("Orchard".into()),
                city: Some("Odense".into()),
                state: Some("Fyn".into()),
                country: Some("Denmark".into()),
                country_code: Some("DNK".into()),
            },
            ..Descriptive::default()
        }
    }

    /// A minimal JPEG-like stream: SOI, APP0, DQT, EOI.
    fn jpeg() -> Vec<u8> {
        let mut out = vec![0xff, 0xd8];
        push_segment(&mut out, 0xe0, &[b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"]);
        out.extend_from_slice(&[0xff, 0xdb, 0x00, 0x03, 0x00, 0xff, 0xd9]);
        out
    }

    #[test]
    fn segments_go_after_the_app_segments_and_read_back() {
        let original = jpeg();
        let embedded = embed_descriptive(original.clone(), &sample());
        let app0_end = 2 + 2 + 16;
        assert_eq!(&embedded[..app0_end], &original[..app0_end]);
        assert_eq!(&embedded[app0_end..app0_end + 2], &[0xff, APP1]);
        assert!(embedded.ends_with(&[0xff, 0xdb, 0x00, 0x03, 0x00, 0xff, 0xd9]));
        let read = raw_loader::read_jpeg_metadata(&embedded).embedded;
        assert_eq!(read.title, sample().title);
        assert_eq!(read.headline, sample().headline);
        assert_eq!(read.caption, sample().caption);
        assert_eq!(read.keywords, sample().keywords);
        assert_eq!(read.creators, sample().creators);
        assert_eq!(read.copyright, sample().copyright);
        assert_eq!(read.location, sample().location);
    }

    #[test]
    fn the_iim_record_reads_back_on_its_own() {
        let mut resources_only = vec![0xff, 0xd8];
        push_segment(
            &mut resources_only,
            APP13,
            &[
                PHOTOSHOP_HEADER,
                &photoshop_resources(&iim_record(&sample())),
            ],
        );
        resources_only.extend_from_slice(&[0xff, 0xd9]);
        let read = raw_loader::read_jpeg_metadata(&resources_only).embedded;
        assert_eq!(read.title, sample().title);
        assert_eq!(read.keywords, sample().keywords);
        assert_eq!(read.creators, sample().creators);
        assert_eq!(read.location, sample().location);
        assert_eq!(read.copyright, sample().copyright);
    }

    #[test]
    fn iim_text_is_cut_at_a_character_boundary() {
        assert_eq!(truncate("ææææ", 3), "æ");
        assert_eq!(truncate("abc", 3), "abc");
        let descriptive = Descriptive {
            title: Some("ø".repeat(40)),
            ..Descriptive::default()
        };
        let record = iim_record(&descriptive);
        let title = record
            .windows(3)
            .position(|window| window == [IIM_MARKER, 2, OBJECT_NAME])
            .expect("title");
        let length = u16::from_be_bytes([record[title + 3], record[title + 4]]);
        assert_eq!(length, 64);
    }

    #[test]
    fn nothing_to_write_leaves_the_jpeg_alone() {
        assert_eq!(embed_descriptive(jpeg(), &Descriptive::default()), jpeg());
        let only_rating = Descriptive {
            rating: Some(4),
            hierarchical_keywords: vec!["a|b".into()],
            ..Descriptive::default()
        };
        assert_eq!(embed_descriptive(jpeg(), &only_rating), jpeg());
    }

    #[test]
    fn an_oversized_caption_is_shortened_to_fit_one_segment() {
        let descriptive = Descriptive {
            caption: Some("x".repeat(200_000)),
            ..Descriptive::default()
        };
        let packet = fitting_xmp_packet(&descriptive).expect("fits");
        assert!(XMP_HEADER.len() + packet.len() <= MAX_SEGMENT_BODY);
        let embedded = embed_descriptive(jpeg(), &descriptive);
        let read = raw_loader::read_jpeg_metadata(&embedded).embedded;
        assert!(read.caption.is_some_and(|caption| caption.len() > 1000));
    }

    #[test]
    fn control_characters_are_dropped_from_xml() {
        assert_eq!(escape("a\u{1}b<c>&\"\n"), "ab&lt;c&gt;&amp;&quot;\n");
    }
}
