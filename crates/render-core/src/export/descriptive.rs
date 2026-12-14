//! Descriptive metadata in exported JPEGs (#191, phase 2): an XMP packet
//! (XMP part 1 and 3, `APP1`) and an IPTC-IIM 4.2 record in a Photoshop
//! image resource block (`APP13`), inserted after the encoder's own `APPn`
//! segments (JFIF, Exif, ICC).
//!
//! Both carry the same fields: title, headline, caption, keywords,
//! creators, copyright and the IPTC location. IIM is written as UTF-8
//! (record 1:90) and cut to IIM's per-dataset lengths at a character
//! boundary; XMP holds the full text. XMP also carries the keyword paths
//! (`lr:hierarchicalSubject`, `|`-separated, #228), rating and label.
//! The Photoshop resources include the MD5 digest of the IPTC record as written.
//!
//! Each segment holds at most 64 KiB. When the XMP packet is larger it is
//! shortened in this order: keyword paths from the end, then the caption,
//! then the flat keywords from the end; when the IIM record is larger its
//! keywords are dropped from the end. Keyword lists come most important
//! first (assigned keywords, then parents, then synonyms), so what goes is
//! what matters least.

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
    if let Some(resources) = fitting_photoshop_resources(descriptive) {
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
        &descriptive.label,
        &location.sublocation,
        &location.city,
        &location.state,
        &location.country,
        &location.country_code,
    ]
    .iter()
    .any(|value| value.as_deref().is_some_and(|text| !text.trim().is_empty()))
        || !descriptive.keywords.is_empty()
        || !descriptive.hierarchical_keywords.is_empty()
        || !descriptive.creators.is_empty()
        || descriptive
            .creator_contact
            .as_ref()
            .is_some_and(|contact| !contact.is_empty())
        || xmp_rating(descriptive).is_some()
}

fn xmp_rating(descriptive: &Descriptive) -> Option<i32> {
    descriptive
        .rating
        .filter(|rating| (-1..=5).contains(rating))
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

/// The XMP packet, shortened until it fits one `APP1` segment: keyword
/// paths from the end, then the caption, then keywords from the end. `None`
/// if nothing makes it fit.
fn fitting_xmp_packet(descriptive: &Descriptive) -> Option<String> {
    let mut descriptive = descriptive.clone();
    loop {
        let packet = xmp_packet(&descriptive);
        let size = XMP_HEADER.len() + packet.len();
        if size <= MAX_SEGMENT_BODY {
            return Some(packet);
        }
        let excess = size - MAX_SEGMENT_BODY;
        if !descriptive.hierarchical_keywords.is_empty() {
            pop_list_items(&mut descriptive.hierarchical_keywords, excess);
        } else if let Some(caption) = descriptive.caption.as_mut().filter(|text| !text.is_empty()) {
            let keep = caption.chars().count() * 3 / 4;
            *caption = caption.chars().take(keep).collect();
        } else if descriptive.keywords.is_empty() {
            return None;
        } else {
            pop_list_items(&mut descriptive.keywords, excess);
        }
    }
}

/// Drops items from the end of `list` until the `rdf:li` elements they
/// were written as add up to at least `excess` bytes (or the list is
/// empty): the fewest that can make the packet `excess` bytes shorter.
fn pop_list_items(list: &mut Vec<String>, excess: usize) {
    let mut removed = 0;
    while removed < excess {
        let Some(item) = list.pop() else { return };
        let item = item.trim();
        if !item.is_empty() {
            removed += xmp_list_item(item).len();
        }
    }
}

/// One `rdf:li` line of an XMP list.
fn xmp_list_item(value: &str) -> String {
    format!("     <rdf:li>{}</rdf:li>\n", escape(value))
}

/// An XMP packet with the descriptive fields in the Dublin Core, Photoshop
/// and IPTC Core schemas, and the keyword paths in Lightroom's.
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
            body.push_str(&xmp_list_item(value));
        }
        body.push_str(&format!("    </rdf:{kind}>\n   </{name}>\n"));
    };
    list("dc:subject", "Bag", &descriptive.keywords);
    list("dc:creator", "Seq", &descriptive.creators);
    list(
        "lr:hierarchicalSubject",
        "Bag",
        &descriptive.hierarchical_keywords,
    );
    let location = &descriptive.location;
    for (name, value) in [
        ("photoshop:Headline", &descriptive.headline),
        ("photoshop:City", &location.city),
        ("photoshop:State", &location.state),
        ("photoshop:Country", &location.country),
        ("Iptc4xmpCore:Location", &location.sublocation),
        ("Iptc4xmpCore:CountryCode", &location.country_code),
        ("xmp:Label", &descriptive.label),
    ] {
        if let Some(value) = non_empty(value) {
            body.push_str(&format!("   <{name}>{}</{name}>\n", escape(value)));
        }
    }
    if let Some(rating) = xmp_rating(descriptive) {
        body.push_str(&format!("   <xmp:Rating>{rating}</xmp:Rating>\n"));
    }
    if let Some(contact) = &descriptive.creator_contact {
        let mut fields = String::new();
        for (name, value) in contact.fields() {
            if let Some(value) = non_empty(value) {
                fields.push_str(&format!(
                    "    <Iptc4xmpCore:{name}>{}</Iptc4xmpCore:{name}>\n",
                    escape(value)
                ));
            }
        }
        if !fields.is_empty() {
            body.push_str("   <Iptc4xmpCore:CreatorContactInfo rdf:parseType=\"Resource\">\n");
            body.push_str(&fields);
            body.push_str("   </Iptc4xmpCore:CreatorContactInfo>\n");
        }
    }
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n \
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  \
         <rdf:Description rdf:about=\"\"\n    \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n    \
         xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\"\n    \
         xmlns:Iptc4xmpCore=\"http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/\"\n    \
         xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n    \
         xmlns:lr=\"http://ns.adobe.com/lightroom/1.0/\">\n\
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
    out.extend_from_slice(IIM_HEADER);
    let location = &descriptive.location;
    let mut text = |dataset: u8, value: Option<&str>, limit: usize| {
        if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
            push_dataset(&mut out, 2, dataset, truncate(value, limit).as_bytes());
        }
    };
    text(OBJECT_NAME, descriptive.title.as_deref(), 64);
    // Cutting to IIM's length can make two keywords the same.
    let mut seen = std::collections::HashSet::new();
    for keyword in &descriptive.keywords {
        let keyword = truncate(keyword.trim(), 64);
        if seen.insert(keyword.to_lowercase()) {
            text(KEYWORDS, Some(keyword), 64);
        }
    }
    for creator in &descriptive.creators {
        text(BY_LINE, Some(creator), 32);
    }
    text(CITY, location.city.as_deref(), 32);
    text(SUBLOCATION, location.sublocation.as_deref(), 32);
    text(PROVINCE_STATE, location.state.as_deref(), 32);
    // IIM requires three letters; XMP can keep a two-letter code.
    let country_code = location
        .country_code
        .as_deref()
        .map(str::trim)
        .filter(|code| code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_alphabetic()));
    text(COUNTRY_CODE, country_code, 3);
    text(COUNTRY_NAME, location.country.as_deref(), 64);
    text(HEADLINE, descriptive.headline.as_deref(), 256);
    text(COPYRIGHT_NOTICE, descriptive.copyright.as_deref(), 128);
    text(CAPTION, descriptive.caption.as_deref(), 2000);
    out
}

// Record 1:90: UTF-8. Record 2:00: Application Record 4.
const IIM_HEADER: &[u8] = b"\x1c\x01\x5a\x00\x03\x1b%G\x1c\x02\x00\x00\x02\x00\x04";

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

/// The Photoshop resources with the IIM record, keywords dropped from the
/// end until they fit one `APP13` segment. `None` if nothing makes it fit.
fn fitting_photoshop_resources(descriptive: &Descriptive) -> Option<Vec<u8>> {
    let mut keywords = descriptive.keywords.len();
    loop {
        let shortened;
        let record = if keywords == descriptive.keywords.len() {
            iim_record(descriptive)
        } else {
            shortened = Descriptive {
                keywords: descriptive.keywords[..keywords].to_vec(),
                ..descriptive.clone()
            };
            iim_record(&shortened)
        };
        // A character encoding and record version alone are not IPTC content.
        if record.len() == IIM_HEADER.len() {
            return None;
        }
        let resources = photoshop_resources(&record);
        if PHOTOSHOP_HEADER.len() + resources.len() <= MAX_SEGMENT_BODY {
            return Some(resources);
        }
        // Each keyword dataset is at most 69 bytes: skip straight to a
        // count that could fit, then one at a time.
        let excess = PHOTOSHOP_HEADER.len() + resources.len() - MAX_SEGMENT_BODY;
        if keywords == 0 {
            return None;
        }
        keywords = keywords.saturating_sub(excess.div_ceil(5 + 64).max(1));
    }
}

/// The IPTC-NAA resource (0x0404) and its IPTC digest (0x0425).
fn photoshop_resources(iim: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(iim.len() + 41);
    push_resource(&mut out, 0x0404, iim);
    push_resource(&mut out, 0x0425, &md5::compute(iim).0);
    out
}

fn push_resource(out: &mut Vec<u8>, id: u16, data: &[u8]) {
    out.extend_from_slice(b"8BIM");
    out.extend_from_slice(&id.to_be_bytes());
    // An empty Pascal name, padded to an even length.
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use photo_metadata::{CreatorContact, Location};

    fn sample() -> Descriptive {
        Descriptive {
            title: Some("Æblehøst <1>".into()),
            headline: Some("Harvest".into()),
            caption: Some("Apples & pears \"fresh\"".into()),
            keywords: vec!["æble".into(), "autumn".into()],
            creators: vec!["Ida Ørsted".into()],
            copyright: Some("© 2024 Ida Ørsted".into()),
            rating: Some(4),
            label: Some("R&D".into()),
            creator_contact: Some(Box::new(CreatorContact {
                email: Some("photos@example.invalid".into()),
                ..CreatorContact::default()
            })),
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

    #[test]
    fn rating_and_creator_contact_are_written_once() {
        let packet = xmp_packet(&sample());
        assert_eq!(packet.matches("<xmp:Rating>").count(), 1);
        assert_eq!(
            packet.matches("<Iptc4xmpCore:CreatorContactInfo ").count(),
            1
        );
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
        assert_eq!(read.rating, sample().rating);
        assert_eq!(read.label, sample().label);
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
    fn rating_and_label_without_iptc_content_write_only_xmp() {
        assert_eq!(embed_descriptive(jpeg(), &Descriptive::default()), jpeg());
        let only_rating = Descriptive {
            rating: Some(4),
            label: Some("Red".into()),
            ..Descriptive::default()
        };
        let embedded = embed_descriptive(jpeg(), &only_rating);
        assert_eq!(
            raw_loader::read_jpeg_metadata(&embedded).embedded,
            only_rating
        );
        assert!(!embedded.windows(4).any(|window| window == b"8BIM"));
    }

    #[test]
    fn app13_pads_the_iptc_record_but_does_not_hash_its_padding() {
        let embedded = embed_descriptive(
            jpeg(),
            &Descriptive {
                copyright: Some("ABC".into()),
                ..Descriptive::default()
            },
        );
        let start = embedded
            .windows(PHOTOSHOP_HEADER.len())
            .position(|bytes| bytes == PHOTOSHOP_HEADER)
            .expect("Photoshop APP13");
        assert_eq!(&embedded[start - 4..start - 2], &[0xff, APP13]);
        let container_length = u16::from_be_bytes(embedded[start - 2..start].try_into().unwrap());
        let resources =
            &embedded[start + PHOTOSHOP_HEADER.len()..start - 2 + usize::from(container_length)];
        assert_eq!(
            resources,
            b"8BIM\x04\x04\0\0\0\0\0\x17\
              \x1c\x01\x5a\x00\x03\x1b%G\x1c\x02\x00\x00\x02\x00\x04\x1c\x02\x74\x00\x03ABC\0\
              8BIM\x04\x25\0\0\0\0\0\x10\
              \xeb\x26\x76\xec\x6e\xf5\x0f\xd3\x3a\x33\xbd\x75\x75\x34\x97\xeb"
        );
    }

    #[test]
    fn the_digest_covers_the_written_iptc_after_app13_trimming() {
        let mut descriptive = sample();
        descriptive.keywords = (0..1200)
            .map(|index| format!("{index:04}-{}", "x".repeat(59)))
            .collect();
        let resources = fitting_photoshop_resources(&descriptive).expect("fitting resources");
        assert!(resources.len() + PHOTOSHOP_HEADER.len() <= MAX_SEGMENT_BODY);
        assert_eq!(&resources[..8], b"8BIM\x04\x04\0\0");
        let size = u32::from_be_bytes(resources[8..12].try_into().unwrap()) as usize;
        let iptc = &resources[12..12 + size];
        assert!(
            size < iim_record(&descriptive).len(),
            "keywords were removed"
        );
        let digest = &resources[12 + size.next_multiple_of(2)..];
        assert_eq!(&digest[..12], b"8BIM\x04\x25\0\0\0\0\0\x10");
        assert_eq!(&digest[12..], &md5::compute(iptc).0);
    }

    #[test]
    fn keyword_paths_are_written_in_the_lightroom_namespace() {
        let descriptive = Descriptive {
            keywords: vec!["Copenhagen".into(), "Places".into()],
            hierarchical_keywords: vec!["Places|Denmark|Copenhagen".into(), "R&D".into()],
            ..Descriptive::default()
        };
        let packet = xmp_packet(&descriptive);
        assert!(packet.contains("xmlns:lr=\"http://ns.adobe.com/lightroom/1.0/\""));
        assert!(packet.contains("<rdf:li>R&amp;D</rdf:li>"));
        let read =
            raw_loader::read_jpeg_metadata(&embed_descriptive(jpeg(), &descriptive)).embedded;
        assert_eq!(read.keywords, descriptive.keywords);
        assert_eq!(
            read.hierarchical_keywords,
            descriptive.hierarchical_keywords
        );
        // Paths alone are content too.
        let only_paths = Descriptive {
            hierarchical_keywords: vec!["Places|Denmark".into()],
            ..Descriptive::default()
        };
        let read = raw_loader::read_jpeg_metadata(&embed_descriptive(jpeg(), &only_paths)).embedded;
        assert_eq!(read.hierarchical_keywords, ["Places|Denmark"]);
    }

    /// Paths go first, from the end; then the caption; flat keywords last.
    #[test]
    fn shortening_drops_paths_before_the_caption_and_keywords() {
        // Sizes keep each list under the reader's cap of 1024 entries.
        let pad = "x".repeat(40);
        let keywords: Vec<String> = (0..600)
            .map(|index| format!("keyword {index:04} {pad}"))
            .collect();
        let paths: Vec<String> = (0..2000)
            .map(|index| format!("Places|Region {index:04} {pad}|Town {index:04} {pad}"))
            .collect();
        let descriptive = Descriptive {
            caption: Some("A caption that stays whole.".into()),
            keywords: keywords.clone(),
            hierarchical_keywords: paths.clone(),
            ..Descriptive::default()
        };
        let packet = fitting_xmp_packet(&descriptive).expect("fits");
        assert!(XMP_HEADER.len() + packet.len() <= MAX_SEGMENT_BODY);
        let read =
            raw_loader::read_jpeg_metadata(&embed_descriptive(jpeg(), &descriptive)).embedded;
        assert_eq!(read.caption, descriptive.caption, "the caption is kept");
        assert_eq!(read.keywords, keywords, "every flat keyword is kept");
        let kept = read.hierarchical_keywords.len();
        assert!(kept > 50 && kept < paths.len(), "{kept} paths");
        assert_eq!(read.hierarchical_keywords, paths[..kept], "from the end");
        let one_more = Descriptive {
            hierarchical_keywords: paths[..kept + 1].to_vec(),
            ..descriptive.clone()
        };
        assert!(XMP_HEADER.len() + xmp_packet(&one_more).len() > MAX_SEGMENT_BODY);

        // With more keywords than fit, the paths are all gone first.
        let many: Vec<String> = (0..5000)
            .map(|index| format!("keyword {index:05} {pad}"))
            .collect();
        let descriptive = Descriptive {
            keywords: many.clone(),
            hierarchical_keywords: paths,
            ..Descriptive::default()
        };
        let read =
            raw_loader::read_jpeg_metadata(&embed_descriptive(jpeg(), &descriptive)).embedded;
        assert!(read.hierarchical_keywords.is_empty());
        let kept = read.keywords.len();
        assert!(kept > 500 && kept < many.len(), "{kept} keywords");
        assert_eq!(read.keywords, many[..kept]);
    }

    /// IIM keeps as many keywords as fit one segment, from the start, and
    /// does not repeat one that cutting to 64 bytes made the same.
    #[test]
    fn iim_keywords_are_dropped_from_the_end_to_fit() {
        let many: Vec<String> = (0..2000)
            .map(|index| format!("{index:05} {}", "x".repeat(58)))
            .collect();
        let descriptive = Descriptive {
            title: Some("Kept".into()),
            keywords: many.clone(),
            ..Descriptive::default()
        };
        let resources = fitting_photoshop_resources(&descriptive).expect("fits");
        assert!(PHOTOSHOP_HEADER.len() + resources.len() <= MAX_SEGMENT_BODY);
        let mut only_iim = vec![0xff, 0xd8];
        push_segment(&mut only_iim, APP13, &[PHOTOSHOP_HEADER, &resources]);
        only_iim.extend_from_slice(&[0xff, 0xd9]);
        let read = raw_loader::read_jpeg_metadata(&only_iim).embedded;
        assert_eq!(read.title.as_deref(), Some("Kept"));
        let kept = read.keywords.len();
        assert!(kept > 900 && kept < many.len(), "{kept} keywords");
        assert_eq!(read.keywords, many[..kept]);
        // One dataset more would not have fitted.
        let one_more = Descriptive {
            keywords: many[..kept + 1].to_vec(),
            ..descriptive.clone()
        };
        let resources = photoshop_resources(&iim_record(&one_more));
        assert!(PHOTOSHOP_HEADER.len() + resources.len() > MAX_SEGMENT_BODY);

        let long = format!("{}a", "ø".repeat(32));
        let same_when_cut = Descriptive {
            keywords: vec![long.clone(), format!("{}b", "ø".repeat(32)), "Ø".repeat(32)],
            ..Descriptive::default()
        };
        let record = iim_record(&same_when_cut);
        let count = record
            .windows(3)
            .filter(|window| *window == [IIM_MARKER, 2, KEYWORDS])
            .count();
        assert_eq!(count, 1, "ø×32 three times, cut and folded");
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
