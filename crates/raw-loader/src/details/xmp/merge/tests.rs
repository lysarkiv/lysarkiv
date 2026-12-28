use photo_metadata::{CameraDetails, Location, PhotoDetails};

use super::super::{properties, read};
use super::*;

const LIGHTROOM_SIDECAR: &str = include_str!("../../../../fixtures/xmp/lightroom-classic.xmp");
const CAPTURE_ONE_SIDECAR: &str = include_str!("../../../../fixtures/xmp/capture-one.xmp");
const DARKTABLE_SIDECAR: &str = include_str!("../../../../fixtures/xmp/darktable.RAF.xmp");
const FIXTURES: [(&str, &str); 3] = [
    ("lightroom", LIGHTROOM_SIDECAR),
    ("capture one", CAPTURE_ONE_SIDECAR),
    ("darktable", DARKTABLE_SIDECAR),
];

fn ours() -> Descriptive {
    Descriptive {
        title: Some("Morgen i havnen".into()),
        headline: Some("Nyhavn & the boats".into()),
        caption: Some("Line one\nline <two> with \"quotes\" — æøå".into()),
        keywords: vec!["harbour".into(), "Copenhagen".into(), "boats".into()],
        hierarchical_keywords: vec!["Places|Denmark|Copenhagen".into(), "Subjects|boats".into()],
        creators: vec!["Thomas Kjær".into()],
        copyright: Some("© 2026 Thomas Kjær".into()),
        creator_contact: None,
        location: Location {
            sublocation: Some("Nyhavn".into()),
            city: Some("København".into()),
            state: Some("Hovedstaden".into()),
            country: Some("Danmark".into()),
            country_code: Some("DK".into()),
        },
        rating: Some(-1),
        label: Some("Blue".into()),
    }
}

fn update<'a>(descriptive: &'a Descriptive, fields: &'a [SidecarField]) -> SidecarUpdate<'a> {
    SidecarUpdate {
        descriptive,
        fields,
        metadata_date: None,
    }
}

fn merged(existing: Option<&str>, descriptive: &Descriptive, fields: &[SidecarField]) -> String {
    let bytes = merge_xmp_packet(existing.map(str::as_bytes), &update(descriptive, fields))
        .expect("merged");
    String::from_utf8(bytes).expect("UTF-8")
}

fn is_owned(property: &XmpProperty, fields: &[SidecarField]) -> bool {
    fields
        .iter()
        .flat_map(|field| field.properties())
        .any(|owned| owned.namespace == property.namespace && owned.local == property.name)
}

fn foreign(packet: &str, fields: &[SidecarField]) -> Vec<XmpProperty> {
    properties(packet.as_bytes())
        .expect("readable")
        .into_iter()
        .filter(|property| !is_owned(property, fields))
        .collect()
}

#[test]
fn a_new_sidecar_reads_back_every_field() {
    let packet = merged(None, &ours(), &SidecarField::ALL);
    assert!(packet.starts_with("<x:xmpmeta"), "{packet}");
    assert_eq!(read(packet.as_bytes()), Some(ours()));
}

#[test]
fn merging_keeps_other_apps_properties_and_bytes() {
    for (app, sidecar) in FIXTURES {
        let packet = merged(Some(sidecar), &ours(), &SidecarField::ALL);
        let expected = Descriptive {
            creator_contact: read(sidecar.as_bytes()).unwrap().creator_contact,
            ..ours()
        };
        assert_eq!(read(packet.as_bytes()), Some(expected), "{app}");
        assert_eq!(
            foreign(&packet, &SidecarField::ALL),
            foreign(sidecar, &SidecarField::ALL),
            "{app}"
        );
        // Whole blocks we don't own are kept byte for byte.
        for line in sidecar.lines() {
            let ours = [
                "dc:",
                "lr:hierarchical",
                "photoshop:",
                "Iptc4xmpCore:Location",
                "xmp:Rating",
                "xmp:Label",
            ];
            let owned_line = ours.iter().any(|name| line.contains(name))
                && !line.contains("xmlns:")
                && !line.contains("CaptionWriter")
                && !line.contains("DateCreated")
                && !line.contains("CreatorContactInfo")
                && !line.contains("dc:format");
            let inside_owned_list =
                line.trim_start().starts_with("<rdf:") || line.trim_start().starts_with("</rdf:");
            if !owned_line && !inside_owned_list {
                // New namespace declarations go just before a `>`.
                let line = line.trim_end_matches('>');
                assert!(packet.contains(line), "{app}: lost {line:?}");
            }
        }
        // Merging the same values again changes nothing.
        assert_eq!(
            merged(Some(&packet), &ours(), &SidecarField::ALL),
            packet,
            "{app}"
        );
    }
}

#[test]
fn each_app_keeps_its_own_settings() {
    let lightroom = merged(Some(LIGHTROOM_SIDECAR), &ours(), &SidecarField::ALL);
    for kept in [
        "   <crs:Look>\n    <rdf:Description\n     crs:Name=\"Adobe Color\"",
        "     <rdf:li>64, 58</rdf:li>",
        "   crs:Exposure2012=\"+0.35\"",
        "      stEvt:softwareAgent=\"Adobe Photoshop Lightroom Classic 13.0 (Macintosh)\"",
        "   aux:SerialNumber=\"SYNTHETIC-BODY-0001\"",
        "   exif:GPSLatitude=\"55,40.5N\"",
    ] {
        assert!(lightroom.contains(kept), "{kept}");
    }
    // The other language of the title stays; ours is the default.
    let title = properties(lightroom.as_bytes())
        .unwrap()
        .into_iter()
        .find(|property| property.namespace == DC && property.name == "title")
        .unwrap();
    assert_eq!(
        title.value,
        XmpValue::Alternative(vec![
            ("x-default".into(), "Morgen i havnen".into()),
            ("da".into(), "Havnemorgen".into()),
        ])
    );

    let capture_one = merged(Some(CAPTURE_ONE_SIDECAR), &ours(), &SidecarField::ALL);
    assert!(capture_one.starts_with("<?xpacket begin=\"\u{feff}\""));
    assert!(capture_one.ends_with(&format!("{}\n<?xpacket end=\"w\"?>\n", " ".repeat(100))));
    assert!(capture_one.contains(
        "   <Iptc4xmpCore:CreatorContactInfo rdf:parseType=\"Resource\">\n    \
         <Iptc4xmpCore:CiEmailWork>photo@example.com</Iptc4xmpCore:CiEmailWork>"
    ));
    assert!(capture_one.contains("   photoshop:CaptionWriter=\"C1 User\""));
    assert!(!capture_one.contains("Old headline"));
    assert!(!capture_one.contains("xmp:Rating=\"4\""));

    let darktable = merged(Some(DARKTABLE_SIDECAR), &ours(), &SidecarField::ALL);
    assert!(darktable.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"));
    assert!(darktable.contains("      darktable:operation=\"exposure\""));
    assert!(darktable.contains("   <darktable:masks_history>\n    <rdf:Seq/>"));
    assert!(!darktable.contains("darktable|format|raf"));
}

#[test]
fn fields_not_listed_are_left_alone_and_empty_ones_removed() {
    let cleared = Descriptive {
        title: Some("Only the title".into()),
        ..Descriptive::default()
    };
    let packet = merged(
        Some(LIGHTROOM_SIDECAR),
        &cleared,
        &[
            SidecarField::Title,
            SidecarField::Caption,
            SidecarField::Rating,
        ],
    );
    let read = read(packet.as_bytes()).unwrap();
    assert_eq!(read.title.as_deref(), Some("Only the title"));
    assert_eq!(read.caption, None);
    assert_eq!(read.rating, None);
    // Untouched: keywords, creator, location and label from Lightroom.
    assert_eq!(read.keywords, ["Copenhagen", "Denmark", "harbour"]);
    assert_eq!(read.creators, ["Lightroom User"]);
    assert_eq!(read.location.city.as_deref(), Some("Copenhagen"));
    assert_eq!(read.label.as_deref(), Some("Red"));
    assert!(!packet.contains("dc:description"));
    assert!(!packet.contains("xmp:Rating"));
}

#[test]
fn only_the_metadata_date_is_set_when_asked() {
    let descriptive = Descriptive::default();
    let bytes = merge_xmp_packet(
        Some(LIGHTROOM_SIDECAR.as_bytes()),
        &SidecarUpdate {
            descriptive: &descriptive,
            fields: &[],
            metadata_date: Some("2026-12-13T15:46:51-08:00"),
        },
    )
    .unwrap();
    let packet = String::from_utf8(bytes).unwrap();
    assert!(packet.contains("<xmp:MetadataDate>2026-12-13T15:46:51-08:00</xmp:MetadataDate>"));
    assert!(!packet.contains("2026-06-02T09:00:00+02:00\"\n   xmp:CreatorTool"));
    assert_eq!(read(packet.as_bytes()), read(LIGHTROOM_SIDECAR.as_bytes()));
    let invalid = SidecarUpdate {
        descriptive: &descriptive,
        fields: &[],
        metadata_date: Some("yesterday"),
    };
    assert_eq!(
        merge_xmp_packet(None, &invalid),
        Err(MergeError::Invalid("xmp:MetadataDate".into()))
    );
}

#[test]
fn prefixes_follow_the_packet() {
    // `dc` is bound to something else; Dublin Core is `d`; `photoshop` is
    // taken; nothing is bound to Lightroom's namespace.
    let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:dc="urn:not-dublin-core/"><r:Description r:about="" xmlns:d="http://purl.org/dc/elements/1.1/" xmlns:photoshop="urn:other/" photoshop:City="kept" dc:title="kept"/></r:RDF></x:xmpmeta>"#;
    let out = merged(Some(packet), &ours(), &SidecarField::ALL);
    assert_eq!(read(out.as_bytes()), Some(ours()));
    assert!(out.contains("<d:title>\n"), "{out}");
    assert!(out.contains("<r:Alt>"), "{out}");
    assert!(
        out.contains("xmlns:photoshop2=\"http://ns.adobe.com/photoshop/1.0/\""),
        "{out}"
    );
    assert!(
        out.contains("xmlns:lr=\"http://ns.adobe.com/lightroom/1.0/\""),
        "{out}"
    );
    assert!(
        out.contains("photoshop:City=\"kept\" dc:title=\"kept\""),
        "{out}"
    );
}

#[test]
fn owned_properties_go_from_every_description_into_the_first() {
    let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="2"/>
  <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:o="urn:o/" o:Kept="1">
   <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Old</rdf:li></rdf:Alt></dc:title>
   <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Duplicate</rdf:li></rdf:Alt></dc:title>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;
    let out = merged(Some(packet), &ours(), &SidecarField::ALL);
    assert_eq!(read(out.as_bytes()), Some(ours()));
    assert!(!out.contains("Old") && !out.contains("Duplicate"), "{out}");
    assert!(out.contains("o:Kept=\"1\""), "{out}");
    let first = out.find("<rdf:Description").unwrap();
    let second = out[first + 1..].find("<rdf:Description").unwrap() + first + 1;
    assert!(out[first..second].contains("<dc:title>"), "{out}");
}

#[test]
fn empty_descriptions_and_rdf_elements_are_filled() {
    let empty_rdf = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"/></x:xmpmeta>"#;
    let open_rdf = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"></rdf:RDF></x:xmpmeta>"#;
    let bare = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description/></rdf:RDF>"#;
    for packet in [empty_rdf, open_rdf, bare] {
        let out = merged(Some(packet), &ours(), &SidecarField::ALL);
        assert_eq!(read(out.as_bytes()), Some(ours()), "{out}");
    }
    // Removing from an empty packet changes nothing.
    let none = Descriptive::default();
    assert_eq!(
        merged(Some(empty_rdf), &none, &SidecarField::ALL),
        empty_rdf
    );
}

#[test]
fn attributes_without_whitespace_between_them_stay_apart() {
    let packet = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="2"rdf:about=""xmp:Label="Red"/></rdf:RDF>"#;
    let out = merged(Some(packet), &ours(), &SidecarField::ALL);
    assert!(
        out.contains(r#"xmlns:xmp="http://ns.adobe.com/xap/1.0/" rdf:about="""#),
        "{out}"
    );
    assert_eq!(read(out.as_bytes()), Some(ours()));
}

#[test]
fn a_byte_order_mark_is_kept() {
    let packet = format!("\u{feff}{LIGHTROOM_SIDECAR}");
    let out = merged(Some(&packet), &ours(), &SidecarField::ALL);
    assert!(out.starts_with('\u{feff}'));
    assert_eq!(read(out.as_bytes()), Some(ours()));
}

#[test]
fn unreadable_packets_are_refused_not_replaced() {
    let fields = &SidecarField::ALL;
    let descriptive = ours();
    for packet in [
        "",
        "not xml",
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>",
        "<a><b></a>",
        "<!DOCTYPE x><x/>",
        &LIGHTROOM_SIDECAR[..LIGHTROOM_SIDECAR.len() / 2],
    ] {
        assert_eq!(
            merge_xmp_packet(Some(packet.as_bytes()), &update(&descriptive, fields)),
            Err(MergeError::Unreadable),
            "{packet}"
        );
    }
    assert_eq!(
        merge_xmp_packet(Some(b"<a>\xff</a>"), &update(&descriptive, fields)),
        Err(MergeError::Unreadable)
    );
    let huge = format!("{LIGHTROOM_SIDECAR}{}", " ".repeat(MAX_XMP));
    assert_eq!(
        merge_xmp_packet(Some(huge.as_bytes()), &update(&descriptive, fields)),
        Err(MergeError::Unreadable)
    );
    // Room for the old packet but not for ours.
    let padded = format!(
        "{LIGHTROOM_SIDECAR}{}",
        " ".repeat(MAX_XMP - LIGHTROOM_SIDECAR.len())
    );
    let long = Descriptive {
        caption: Some("x".repeat(MAX_TEXT)),
        ..descriptive
    };
    assert_eq!(
        merge_xmp_packet(Some(padded.as_bytes()), &update(&long, fields)),
        Err(MergeError::TooLarge)
    );
}

#[test]
fn values_are_written_as_the_reader_reads_them() {
    let messy = Descriptive {
        title: Some("  \u{1}tab\there\r\n \u{fffe}".into()),
        keywords: vec!["  ".into(), "a\u{7}b".into(), "<&>".into()],
        label: Some(" ".into()),
        ..Descriptive::default()
    };
    let out = merged(None, &messy, &SidecarField::ALL);
    let read = read(out.as_bytes()).unwrap();
    assert_eq!(read.title.as_deref(), Some("tab\there"));
    assert_eq!(read.keywords, ["ab", "<&>"]);
    assert_eq!(read.label, None);
    assert!(out.contains("<rdf:li>&lt;&amp;&gt;</rdf:li>"));

    let too_long = Descriptive {
        caption: Some("x".repeat(MAX_TEXT + 1)),
        ..Descriptive::default()
    };
    assert_eq!(
        merge_xmp_packet(None, &update(&too_long, &SidecarField::ALL)),
        Err(MergeError::Invalid("dc:description".into()))
    );
    let longest = Descriptive {
        caption: Some("x".repeat(MAX_TEXT)),
        ..Descriptive::default()
    };
    assert!(merge_xmp_packet(None, &update(&longest, &SidecarField::ALL)).is_ok());
    let too_many = Descriptive {
        keywords: (0..=MAX_LIST).map(|n| n.to_string()).collect(),
        ..Descriptive::default()
    };
    assert_eq!(
        merge_xmp_packet(None, &update(&too_many, &SidecarField::ALL)),
        Err(MergeError::Invalid("dc:subject".into()))
    );
    for rating in [-2, 6] {
        let out_of_range = Descriptive {
            rating: Some(rating),
            ..Descriptive::default()
        };
        assert_eq!(
            merge_xmp_packet(None, &update(&out_of_range, &SidecarField::ALL)),
            Err(MergeError::Invalid("xmp:Rating".into()))
        );
    }
}

#[test]
fn camera_serial_numbers_are_never_written() {
    let details = PhotoDetails {
        camera: CameraDetails {
            serial_number: Some("BODY-SERIAL-77".into()),
            lens_serial_number: Some("LENS-SERIAL-88".into()),
            ..CameraDetails::default()
        },
        embedded: ours(),
        ..PhotoDetails::default()
    };
    let out = merged(None, &details.descriptive(), &SidecarField::ALL);
    for absent in ["SERIAL", "Serial", "aux:", "exif:", "tiff:"] {
        assert!(!out.contains(absent), "{absent} in {out}");
    }
    // Every property the writer can own is descriptive.
    for field in SidecarField::ALL {
        for property in field.properties() {
            assert!([DC, PHOTOSHOP, IPTC_CORE, LIGHTROOM, XMP_BASIC].contains(&property.namespace));
            assert!(!property.local.to_ascii_lowercase().contains("serial"));
        }
    }
}

/// A small deterministic generator (SplitMix64), so a failing case can be
/// replayed from its seed.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn text(&mut self) -> Option<String> {
        const PIECES: [&str; 14] = [
            "a", "Æ", " ", "\n", "\t", "\r", "<", "&", "\"", "]]>", "\u{0}", "\u{fffe}", "😀", "|",
        ];
        match self.below(4) {
            0 => None,
            _ => Some(
                (0..self.below(12))
                    .map(|_| PIECES[self.below(PIECES.len())])
                    .collect(),
            ),
        }
    }

    fn list(&mut self) -> Vec<String> {
        (0..self.below(5)).filter_map(|_| self.text()).collect()
    }

    fn descriptive(&mut self) -> Descriptive {
        Descriptive {
            title: self.text(),
            headline: self.text(),
            caption: self.text(),
            keywords: self.list(),
            hierarchical_keywords: self.list(),
            creators: self.list(),
            copyright: self.text(),
            creator_contact: None,
            location: Location {
                sublocation: self.text(),
                city: self.text(),
                state: self.text(),
                country: self.text(),
                country_code: self.text(),
            },
            rating: (self.below(3) > 0).then(|| self.below(7) as i32 - 1),
            label: self.text(),
        }
    }

    fn fields(&mut self) -> Vec<SidecarField> {
        SidecarField::ALL
            .into_iter()
            .filter(|_| self.below(3) > 0)
            .collect()
    }

    /// One of the fixtures, cut, spliced or with bytes changed.
    fn packet(&mut self) -> Vec<u8> {
        let mut bytes = FIXTURES[self.below(FIXTURES.len())].1.as_bytes().to_vec();
        for _ in 0..self.below(4) {
            match self.below(5) {
                0 => {
                    let at = self.below(bytes.len());
                    bytes[at] = self.next() as u8;
                }
                1 => {
                    let at = self.below(bytes.len());
                    let len = self.below(64).min(bytes.len() - at);
                    bytes.drain(at..at + len);
                }
                2 => {
                    let from = self.below(bytes.len());
                    let len = self.below(256).min(bytes.len() - from);
                    let piece = bytes[from..from + len].to_vec();
                    let at = self.below(bytes.len());
                    bytes.splice(at..at, piece);
                }
                3 => {
                    const MARKUP: [&str; 8] = [
                        "<dc:title>x</dc:title>",
                        " xmp:Rating=\"9\"",
                        "<rdf:Description/>",
                        "</rdf:Description>",
                        "<!-- c -->",
                        "<![CDATA[<x>]]>",
                        " xmlns:dc=\"urn:x/\"",
                        "&amp;",
                    ];
                    let at = self.below(bytes.len());
                    let piece = MARKUP[self.below(MARKUP.len())].as_bytes();
                    bytes.splice(at..at, piece.iter().copied());
                }
                _ => bytes.truncate(self.below(bytes.len())),
            }
            if bytes.is_empty() {
                break;
            }
        }
        bytes
    }
}

/// Fuzzes the merge with mutated fixtures and random values for
/// `LYSARKIV_XMP_FUZZ_SECONDS` (default 1; `LYSARKIV_XMP_FUZZ_SEED` replays a case):
/// it never panics; only a packet the reader cannot read is refused; a
/// merge always verifies; and a merged packet reads, keeps every other
/// top-level property, reads back the values written (or not at all, when
/// removed), and merging it again changes nothing.
#[test]
fn fuzz_merges_keep_sidecars_whole() {
    let seconds: f64 = lysarkiv_env::var("LYSARKIV_XMP_FUZZ_SECONDS")
        .and_then(|value| value.parse().ok())
        .unwrap_or(1.0);
    let seed: u64 = lysarkiv_env::var("LYSARKIV_XMP_FUZZ_SEED")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0x5eed);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
    let (mut cases, mut merged_cases, mut refused) = (0_u64, 0_u64, 0_u64);
    while std::time::Instant::now() < deadline {
        let case_seed = seed.wrapping_add(cases);
        let mut random = Random(case_seed);
        cases += 1;
        let packet = random.packet();
        let descriptive = random.descriptive();
        let fields = random.fields();
        let update = update(&descriptive, &fields);
        let result = merge_xmp_packet(Some(&packet), &update);
        let readable = properties(&packet).is_some()
            && std::str::from_utf8(packet.strip_prefix(BOM).unwrap_or(&packet))
                .ok()
                .and_then(parse)
                .is_some_and(|root| {
                    let mut found = Vec::new();
                    find_rdf(&root, &mut Vec::new(), &mut found);
                    !found.is_empty()
                });
        let out = match result {
            Ok(out) => out,
            Err(MergeError::Unreadable) => {
                assert!(!readable, "seed {case_seed}: a readable packet was refused");
                refused += 1;
                continue;
            }
            Err(MergeError::Invalid(_) | MergeError::TooLarge) => continue,
            Err(MergeError::Unverified) => panic!(
                "seed {case_seed}: a merge did not verify:\n{}",
                String::from_utf8_lossy(&packet)
            ),
        };
        merged_cases += 1;
        assert!(readable, "seed {case_seed}: merged an unreadable packet");
        let before: Vec<XmpProperty> = properties(&packet)
            .unwrap()
            .into_iter()
            .filter(|property| !is_owned(property, &fields))
            .collect();
        let after = properties(&out).expect("merged packet reads");
        let kept: Vec<XmpProperty> = after
            .iter()
            .filter(|property| !is_owned(property, &fields))
            .cloned()
            .collect();
        assert_eq!(before, kept, "seed {case_seed}");
        let plan = plan(&update).unwrap();
        for owned in &plan.owned {
            let count = after
                .iter()
                .filter(|property| {
                    property.namespace == owned.namespace && property.name == owned.local
                })
                .count();
            let set = plan
                .planned
                .iter()
                .any(|planned| planned.property == *owned);
            assert_eq!(
                count,
                usize::from(set),
                "seed {case_seed}: {}",
                owned.name()
            );
        }
        assert_eq!(
            merge_xmp_packet(Some(&out), &update).as_deref(),
            Ok(out.as_slice()),
            "seed {case_seed}: not idempotent"
        );
    }
    eprintln!(
        "xmp merge fuzz: {cases} cases in {seconds} s: {merged_cases} merged, \
         {refused} unreadable ones refused"
    );
    assert!(merged_cases > 0);
}

#[test]
fn only_well_formed_prefixes_are_reused() {
    let packet = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:Iptc4xmpCore="http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/" xmlns:a:b="http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/"/></rdf:RDF>"#;
    let out = merged(Some(packet), &ours(), &SidecarField::ALL);
    assert!(
        out.contains("<Iptc4xmpCore:Location>Nyhavn</Iptc4xmpCore:Location>"),
        "{out}"
    );
    assert_eq!(read(out.as_bytes()), Some(ours()));
}
