//! JPEG export on a real RAW (#62): dimensions, orientation, ICC and EXIF,
//! agreement with the render, settings, cancel and overwrite policies.
//!
//! Each test skips with a visible message when its fixture is absent.

use std::io::Cursor;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use develop_settings::DevelopSettings;
use image::ImageDecoder;
use image::codecs::jpeg::JpegDecoder;
use photo_metadata::{CreatorContact, Descriptive, ExportKeywords, KeywordExport, Location};
use raw_loader::read_jpeg_metadata;
use render_core::export::{
    DecodedSource, ExportBatch, ExportCulling, ExportJob, ExportOptions, ExportOutcome, ExportSize,
    FilenameTemplate, MetadataMode, NamingFacts, OutputSharpening, OverwritePolicy, Placed,
    SharpenLevel, TEMP_PREFIX, display_p3_icc_profile, encode_jpeg, export_jpeg, run_batch,
    run_batch_with_steps, sharpen_rgb8, srgb_icc_profile,
};
use render_core::{
    EditParameters, OutputSpace, RenderControl, RenderRequest, RenderStep, Rendered, render,
};

const PEF: &str = "pentax-k10d-iso100.pef";
const EDGE: u32 = 160;

#[test]
fn develop_switch_export_matches_default_pixels_and_restores_the_edit() {
    use develop_settings::SectionSwitch;

    let Some(source) = fixture(PEF) else { return };
    let folder = scratch("develop-switch");
    let options = options(ExportSize::LongEdge(EDGE));
    let capture = |settings: &DevelopSettings, name: &str| {
        let request = RenderRequest {
            long_edge: Some(EDGE),
            ..RenderRequest::for_settings(settings).unwrap()
        };
        (
            render(&source, &request).unwrap().rgb,
            std::fs::read(export_ok(
                &source,
                request.edits,
                &options,
                &folder.join(name),
            ))
            .unwrap(),
        )
    };
    let neutral = capture(&DevelopSettings::default(), "neutral.jpg");
    let mut edits = DevelopSettings::default();
    edits.adjustments.tone_curve.shadows = -60.0;
    edits.adjustments.tone_curve.darks = -55.0;
    let on = capture(&edits, "on.jpg");
    assert_ne!(on.0, neutral.0);
    assert_ne!(on.1, neutral.1);

    edits
        .adjustments
        .set_section_enabled(SectionSwitch::ToneCurve, false);
    assert_eq!(capture(&edits, "off.jpg"), neutral);
    edits
        .adjustments
        .set_section_enabled(SectionSwitch::ToneCurve, true);
    assert_eq!(capture(&edits, "restored.jpg"), on);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn jpeg_metadata_privacy_modes_round_trip() {
    let Some(fixture) = fixture(PEF) else { return };
    let folder = scratch("xmp-gps");
    let source = folder.join("source.pef");
    std::fs::copy(fixture, &source).unwrap();
    std::fs::write(
        source.with_extension("xmp"),
        r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description xmlns:e="http://ns.adobe.com/exif/1.0/"
            xmlns:p="http://ns.adobe.com/photoshop/1.0/"
            xmlns:d="http://purl.org/dc/elements/1.1/" xmlns:x="http://ns.adobe.com/xap/1.0/"
            xmlns:i="http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/"
            e:GPSLatitude="55,30N" e:GPSLongitude="12,15W" e:GPSAltitude="7/2"
            e:GPSAltitudeRef="1" p:City="Odense" x:Rating="3" x:Label="R&amp;D">
            <d:creator><rdf:Seq><rdf:li>Ida</rdf:li></rdf:Seq></d:creator>
            <d:title><rdf:Alt><rdf:li xml:lang="x-default">New title</rdf:li></rdf:Alt></d:title>
            <d:subject><rdf:Bag><rdf:li>Spring</rdf:li></rdf:Bag></d:subject>
            <d:rights><rdf:Alt><rdf:li xml:lang="x-default">Copyright Ida</rdf:li></rdf:Alt></d:rights>
            <i:CreatorContactInfo rdf:parseType="Resource">
                <i:CiAdrCity>Publisher city</i:CiAdrCity>
                <i:CiEmailWork>photos@example.invalid</i:CiEmailWork>
            </i:CreatorContactInfo>
        </rdf:Description></rdf:RDF>"#,
    )
    .unwrap();
    for metadata in [
        MetadataMode::All,
        MetadataMode::AllExceptLocation,
        MetadataMode::CopyrightAndContactOnly,
        MetadataMode::None,
    ] {
        let output = folder.join(format!("{}.jpg", metadata.as_str()));
        let options = ExportOptions {
            metadata,
            ..options(ExportSize::LongEdge(EDGE))
        };
        export_ok(&source, edits(0.0), &options, &output);
        let bytes = std::fs::read(output).unwrap();
        for (element, expected) in [
            (
                "<xmp:Rating>",
                usize::from(matches!(
                    metadata,
                    MetadataMode::All | MetadataMode::AllExceptLocation
                )),
            ),
            (
                "<Iptc4xmpCore:CreatorContactInfo ",
                usize::from(metadata != MetadataMode::None),
            ),
        ] {
            assert_eq!(
                bytes
                    .windows(element.len())
                    .filter(|window| *window == element.as_bytes())
                    .count(),
                expected,
                "{metadata:?}: {element}"
            );
        }
        let read = read_jpeg_metadata(&bytes);
        let mut decoder = JpegDecoder::new(Cursor::new(&bytes)).unwrap();
        assert_eq!(decoder.icc_profile().unwrap().unwrap(), srgb_icc_profile());
        if metadata == MetadataMode::All {
            let gps = read.gps().unwrap();
            assert_eq!(gps.latitude, 55.5);
            assert_eq!(gps.longitude, -12.25);
            assert_eq!(gps.altitude_m, Some(-3.5));
            assert_eq!(read.embedded.location.city.as_deref(), Some("Odense"));
            assert_eq!(
                read.embedded
                    .creator_contact
                    .as_ref()
                    .unwrap()
                    .city
                    .as_deref(),
                Some("Publisher city")
            );
        } else {
            assert!(read.gps().is_none());
            assert!(read.embedded.location.is_empty());
        }
        assert!(read.camera.serial_number.is_none());
        assert!(read.camera.lens_serial_number.is_none());
        if matches!(
            metadata,
            MetadataMode::All | MetadataMode::AllExceptLocation
        ) {
            assert!(decoder.exif_metadata().unwrap().is_some());
            assert!(read.capture.date_time_original.is_some());
            assert_eq!(read.embedded.rating, Some(3));
            assert_eq!(read.embedded.label.as_deref(), Some("R&D"));
            assert_eq!(read.embedded.title.as_deref(), Some("New title"));
            assert_eq!(read.embedded.keywords, ["Spring"]);
            let contact = read.embedded.creator_contact.as_ref().expect("contact");
            assert_eq!(contact.email.as_deref(), Some("photos@example.invalid"));
            if metadata == MetadataMode::AllExceptLocation {
                assert!(contact.city.is_none());
            }
        } else {
            assert!(decoder.exif_metadata().unwrap().is_none());
            let expected = if metadata == MetadataMode::CopyrightAndContactOnly {
                Descriptive {
                    creators: vec!["Ida".into()],
                    copyright: Some("Copyright Ida".into()),
                    creator_contact: Some(Box::new(CreatorContact {
                        city: Some("Publisher city".into()),
                        email: Some("photos@example.invalid".into()),
                        ..CreatorContact::default()
                    })),
                    ..Descriptive::default()
                }
            } else {
                Descriptive::default()
            };
            assert_eq!(read.embedded, expected);
        }
    }
    std::fs::remove_dir_all(folder).unwrap();
}

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

fn fixture(name: &str) -> Option<PathBuf> {
    require_raw_fixtures!(@available [name]).then(|| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/raw")
            .join(name)
    })
}

/// A fresh, empty folder under the system temp directory.
fn scratch(name: &str) -> PathBuf {
    let folder =
        std::env::temp_dir().join(format!("lysarkiv-export-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("scratch folder");
    folder
}

fn listing(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("readable folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn edits(exposure_ev: f32) -> EditParameters {
    let mut settings = DevelopSettings::default();
    settings.adjustments.light.exposure_ev = exposure_ev;
    settings.to_edit_parameters().expect("valid settings")
}

fn options(size: ExportSize) -> ExportOptions {
    ExportOptions {
        size,
        ..ExportOptions::default()
    }
}

fn export_ok(source: &Path, edits: EditParameters, options: &ExportOptions, to: &Path) -> PathBuf {
    let exported = export_jpeg(
        source,
        edits,
        options,
        to,
        OverwritePolicy::Overwrite,
        &RenderControl::default(),
    )
    .unwrap_or_else(|error| panic!("{} exports: {error}", source.display()));
    match exported.placed {
        Placed::Written(path) => path,
        Placed::Skipped(path) => panic!("unexpected skip of {}", path.display()),
    }
}

struct Decoded {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
    icc: Option<Vec<u8>>,
    exif: Option<Vec<u8>>,
}

fn decode(path: &Path) -> Decoded {
    let bytes = std::fs::read(path).expect("written JPEG");
    let mut decoder = JpegDecoder::new(Cursor::new(bytes)).expect("a JPEG");
    let (width, height) = decoder.dimensions();
    let icc = decoder.icc_profile().expect("readable ICC");
    let exif = decoder.exif_metadata().expect("readable EXIF");
    let mut rgb = vec![0; decoder.total_bytes() as usize];
    decoder.read_image(&mut rgb).expect("decodes");
    Decoded {
        width,
        height,
        rgb,
        icc,
        exif,
    }
}

/// The value of a SHORT tag in IFD0 of a little-endian TIFF/EXIF block.
fn ifd0_short(exif: &[u8], wanted: u16) -> Option<u16> {
    let u16_at = |at: usize| u16::from_le_bytes([exif[at], exif[at + 1]]);
    assert_eq!(&exif[..4], b"II*\0", "little-endian TIFF header");
    let ifd = u32::from_le_bytes(exif[4..8].try_into().unwrap()) as usize;
    (0..usize::from(u16_at(ifd)))
        .map(|index| ifd + 2 + 12 * index)
        .find(|&entry| u16_at(entry) == wanted)
        .map(|entry| u16_at(entry + 8))
}

fn mean_abs_difference(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(&x, &y)| f64::from(x.abs_diff(y)))
        .sum::<f64>()
        / a.len() as f64
}

fn render_at(source: &Path, edits: EditParameters, long_edge: u32) -> Rendered {
    render(
        source,
        &RenderRequest {
            edits,
            long_edge: Some(long_edge),
            ..RenderRequest::default()
        },
    )
    .expect("renders")
}

/// A copy of `source` (a big- or little-endian TIFF-based RAW) whose IFD0
/// Orientation tag is `orientation`.
fn with_orientation(source: &Path, orientation: u16, folder: &Path) -> PathBuf {
    let mut bytes = std::fs::read(source).expect("readable RAW");
    let big = &bytes[..2] == b"MM";
    let u16_at = |bytes: &[u8], at: usize| {
        let pair = [bytes[at], bytes[at + 1]];
        if big {
            u16::from_be_bytes(pair)
        } else {
            u16::from_le_bytes(pair)
        }
    };
    let quad = [bytes[4], bytes[5], bytes[6], bytes[7]];
    let ifd = if big {
        u32::from_be_bytes(quad)
    } else {
        u32::from_le_bytes(quad)
    } as usize;
    let entry = (0..usize::from(u16_at(&bytes, ifd)))
        .map(|index| ifd + 2 + 12 * index)
        .find(|&entry| u16_at(&bytes, entry) == 0x0112)
        .expect("an Orientation tag in IFD0");
    let value = if big {
        orientation.to_be_bytes()
    } else {
        orientation.to_le_bytes()
    };
    bytes[entry + 8..entry + 10].copy_from_slice(&value);
    let path = folder.join(format!("oriented-{orientation}.pef"));
    std::fs::write(&path, bytes).expect("writable copy");
    path
}

#[test]
fn a_jpeg_has_exact_dimensions_the_srgb_profile_and_basic_exif() {
    let Some(source) = fixture(PEF) else { return };
    let folder = scratch("format");
    let path = export_ok(
        &source,
        edits(0.0),
        &options(ExportSize::LongEdge(EDGE)),
        &folder.join("k10d.jpg"),
    );
    let decoded = decode(&path);
    // 3872x2592 fitted inside 160 on the long edge.
    assert_eq!((decoded.width, decoded.height), (160, 107));
    assert_eq!(decoded.icc.as_deref(), Some(srgb_icc_profile()));
    let exif = decoded.exif.expect("an EXIF block");
    assert_eq!(
        ifd0_short(&exif, 0x0112),
        Some(1),
        "orientation is baked in"
    );
    let text = String::from_utf8_lossy(&exif);
    assert!(text.contains("PENTAX"), "camera make is recorded");

    let bare = export_ok(
        &source,
        edits(0.0),
        &ExportOptions {
            metadata: MetadataMode::None,
            ..options(ExportSize::LongEdge(EDGE))
        },
        &folder.join("bare.jpg"),
    );
    let bare = decode(&bare);
    assert!(bare.exif.is_none());
    assert_eq!(bare.icc.as_deref(), Some(srgb_icc_profile()));
    std::fs::remove_dir_all(folder).ok();
}

/// The EXIF `ColorSpace` value: the tag (0xa001, SHORT, count 1) in the
/// little-endian Exif IFD.
fn exif_colour_space(exif: &[u8]) -> Option<u16> {
    const ENTRY: [u8; 8] = [0x01, 0xa0, 3, 0, 1, 0, 0, 0];
    exif.windows(10)
        .find(|window| window[..8] == ENTRY)
        .map(|window| u16::from_le_bytes([window[8], window[9]]))
}

#[test]
fn a_display_p3_export_embeds_the_p3_profile_and_keeps_wider_colours() {
    let Some(source) = fixture(PEF) else { return };
    let folder = scratch("display-p3");
    let mut settings = DevelopSettings::default();
    settings.adjustments.color.saturation = 100.0;
    settings.adjustments.color.vibrance = 100.0;
    let saturated = settings.to_edit_parameters().expect("valid settings");
    let export = |colour_space, name: &str| {
        let options = ExportOptions {
            colour_space,
            ..options(ExportSize::LongEdge(EDGE))
        };
        decode(&export_ok(&source, saturated, &options, &folder.join(name)))
    };
    let srgb = export(OutputSpace::Srgb, "srgb.jpg");
    let p3 = export(OutputSpace::DisplayP3, "p3.jpg");
    assert_eq!(srgb.icc.as_deref(), Some(srgb_icc_profile()));
    assert_eq!(p3.icc.as_deref(), Some(display_p3_icc_profile()));
    assert_eq!(exif_colour_space(srgb.exif.as_deref().unwrap()), Some(1));
    assert_eq!(
        exif_colour_space(p3.exif.as_deref().unwrap()),
        Some(0xffff),
        "uncalibrated: the ICC profile tells the space"
    );
    assert_eq!((p3.width, p3.height), (srgb.width, srgb.height));
    // Colours outside sRGB clip a channel to 0 there; P3 holds more of them.
    let clipped = |rgb: &[u8]| rgb.chunks_exact(3).filter(|p| p.contains(&0)).count();
    assert!(
        clipped(&p3.rgb) < clipped(&srgb.rgb),
        "P3 {} vs sRGB {}",
        clipped(&p3.rgb),
        clipped(&srgb.rgb)
    );
    std::fs::remove_dir_all(folder).ok();
}

/// Descriptive metadata (#191): the catalog's values when the job carries
/// them, otherwise the file's own with an `.xmp` sidecar over it; written as
/// XMP and IPTC-IIM in UTF-8, and nothing at all without metadata.
#[test]
fn descriptive_metadata_is_embedded_from_the_job_or_the_sidecar() {
    let Some(fixture) = fixture(PEF) else { return };
    let folder = scratch("descriptive");
    let source = folder.join("k10d.pef");
    std::fs::copy(&fixture, &source).expect("copy");
    std::fs::write(
        folder.join("k10d.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF
            xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description
            xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title><rdf:Alt><rdf:li
            xml:lang="x-default">From the sidecar</rdf:li></rdf:Alt></dc:title>
            </rdf:Description></rdf:RDF></x:xmpmeta>"#,
    )
    .expect("sidecar");
    let catalog = Descriptive {
        title: Some("Æblehøst".into()),
        caption: Some("Two apples & a pear".into()),
        keywords: vec!["æble".into(), "autumn".into()],
        creators: vec!["Ida Ørsted".into()],
        copyright: Some("CC BY 4.0".into()),
        location: Location {
            city: Some("Odense".into()),
            country_code: Some("DK".into()),
            ..Location::default()
        },
        ..Descriptive::default()
    };
    let job = |descriptive: Option<Descriptive>| ExportJob {
        source: source.clone(),
        edits: edits(0.0),
        descriptive,
        culling: Some(ExportCulling {
            rating: 5,
            label: Some("Blue".into()),
        }),
        keywords: None,
        naming: None,
        version: None,
        decoded: None,
    };
    let run = |jobs: Vec<ExportJob>, options: ExportOptions, to: &str| -> Vec<PathBuf> {
        let batch = ExportBatch {
            jobs,
            options,
            folder: folder.join(to),
            template: FilenameTemplate::default(),
            profile: String::new(),
            policy: OverwritePolicy::Number,
            workers: NonZeroUsize::new(2),
            worker_start: None,
        };
        let summary = run_batch(&batch, &AtomicBool::new(false), |_| {});
        summary
            .outcomes
            .into_iter()
            .map(|(_, outcome)| match outcome {
                ExportOutcome::Written(path) => path,
                other => panic!("not written: {other:?}"),
            })
            .collect()
    };
    let written = run(
        vec![job(Some(catalog.clone())), job(None)],
        options(ExportSize::LongEdge(64)),
        "on",
    );
    let read = |path: &Path| read_jpeg_metadata(&std::fs::read(path).expect("written"));
    let from_catalog = read(&written[0]).embedded;
    assert_eq!(from_catalog.title, catalog.title);
    assert_eq!(from_catalog.caption, catalog.caption);
    assert_eq!(from_catalog.keywords, catalog.keywords);
    assert_eq!(from_catalog.creators, catalog.creators);
    assert_eq!(from_catalog.copyright, catalog.copyright);
    assert_eq!(from_catalog.location, catalog.location);
    assert_eq!(from_catalog.rating, Some(5));
    assert_eq!(from_catalog.label.as_deref(), Some("Blue"));
    let exif = decode(&written[0]).exif.expect("EXIF");
    let text = String::from_utf8_lossy(&exif);
    assert!(text.contains("Two apples & a pear"), "ImageDescription");
    assert!(text.contains("CC BY 4.0"), "Copyright");
    assert!(!text.contains("Ida"), "a non-ASCII Artist is left to XMP");
    let from_file = read(&written[1]).embedded;
    assert_eq!(from_file.title.as_deref(), Some("From the sidecar"));

    let bare = run(
        vec![job(Some(catalog))],
        ExportOptions {
            metadata: MetadataMode::None,
            ..options(ExportSize::LongEdge(64))
        },
        "off",
    );
    let bytes = std::fs::read(&bare[0]).expect("written");
    assert!(read_jpeg_metadata(&bytes).embedded.is_empty());
    assert!(
        !bytes.windows(4).any(|window| window == b"8BIM"),
        "no IPTC block"
    );
    assert!(decode(&bare[0]).exif.is_none());
    std::fs::remove_dir_all(folder).ok();
}

/// One tag as exiftool reads it, list items split; `None` when exiftool is
/// not installed. An independent reader for what the export wrote.
fn exiftool(path: &Path, tag: &str) -> Option<Vec<String>> {
    let output = std::process::Command::new("exiftool")
        .args(["-s3", "-sep", "␞", "-charset", "iptc=UTF8"])
        .arg(format!("-{tag}"))
        .arg(path)
        .output()
        .ok()?;
    assert!(
        output.status.success(),
        "exiftool failed on {}",
        path.display()
    );
    let text = String::from_utf8(output.stdout).expect("UTF-8");
    let text = text.trim_end_matches('\n');
    Some(if text.is_empty() {
        Vec::new()
    } else {
        text.split('␞').map(str::to_owned).collect()
    })
}

/// Keywords (#228, step 3): the job's lists for the chosen Keywords choice
/// replace the descriptive's, as `dc:subject`, IPTC keywords and (with
/// hierarchy) `lr:hierarchicalSubject`; without lists, the file's own paths
/// are kept with hierarchy and dropped for leaves only. Read back with
/// `raw-loader` and, when installed, exiftool.
#[test]
fn keyword_choices_are_embedded_and_read_back() {
    let Some(fixture) = fixture(PEF) else { return };
    let folder = scratch("keywords");
    let source = folder.join("k10d.pef");
    std::fs::copy(&fixture, &source).expect("copy");
    std::fs::write(
        folder.join("k10d.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF
            xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description
            xmlns:dc="http://purl.org/dc/elements/1.1/"
            xmlns:lr="http://ns.adobe.com/lightroom/1.0/">
            <dc:subject><rdf:Bag><rdf:li>Aarhus</rdf:li><rdf:li>Denmark</rdf:li></rdf:Bag></dc:subject>
            <lr:hierarchicalSubject><rdf:Bag><rdf:li>Places|Denmark|Aarhus</rdf:li></rdf:Bag></lr:hierarchicalSubject>
            </rdf:Description></rdf:RDF></x:xmpmeta>"#,
    )
    .expect("sidecar");
    let catalog = Descriptive {
        title: Some("Nyhavn".into()),
        keywords: vec!["Copenhagen".into()],
        hierarchical_keywords: vec!["Places|Denmark|Copenhagen".into()],
        ..Descriptive::default()
    };
    let keywords = ExportKeywords {
        with_hierarchy: vec!["Copenhagen".into(), "Places".into(), "København".into()],
        paths: vec!["Places".into()],
        leaves: vec!["Copenhagen".into()],
    };
    let job = |keywords: Option<ExportKeywords>, descriptive: Option<Descriptive>| ExportJob {
        source: source.clone(),
        edits: edits(0.0),
        descriptive,
        culling: None,
        keywords,
        naming: None,
        version: None,
        decoded: None,
    };
    let run = |choice: KeywordExport, to: &str| -> Vec<PathBuf> {
        let batch = ExportBatch {
            jobs: vec![
                job(Some(keywords.clone()), Some(catalog.clone())),
                job(None, None),
            ],
            options: ExportOptions {
                keywords: choice,
                ..options(ExportSize::LongEdge(64))
            },
            folder: folder.join(to),
            template: FilenameTemplate::default(),
            profile: String::new(),
            policy: OverwritePolicy::Number,
            workers: NonZeroUsize::new(2),
            worker_start: None,
        };
        run_batch(&batch, &AtomicBool::new(false), |_| {})
            .outcomes
            .into_iter()
            .map(|(_, outcome)| match outcome {
                ExportOutcome::Written(path) => path,
                other => panic!("not written: {other:?}"),
            })
            .collect()
    };
    let read = |path: &Path| read_jpeg_metadata(&std::fs::read(path).expect("written"));
    let check = |path: &Path, subjects: &[&str], paths: &[&str]| {
        let embedded = read(path).embedded;
        assert_eq!(embedded.keywords, subjects, "{}", path.display());
        assert_eq!(embedded.hierarchical_keywords, paths, "{}", path.display());
        let iptc = read_jpeg_metadata(&iptc_only(&std::fs::read(path).expect("written")));
        assert_eq!(iptc.embedded.keywords, subjects, "IPTC keywords");
        for (tag, expected) in [
            ("XMP-dc:Subject", subjects),
            ("XMP-lr:HierarchicalSubject", paths),
            ("IPTC:Keywords", subjects),
        ] {
            match exiftool(path, tag) {
                Some(found) => assert_eq!(found, expected, "exiftool {tag}"),
                None => eprintln!("SKIPPED: exiftool is not installed"),
            }
        }
    };

    let with_hierarchy = run(KeywordExport::WithHierarchy, "hierarchy");
    check(
        &with_hierarchy[0],
        &["Copenhagen", "Places", "København"],
        &["Places"],
    );
    let bytes = std::fs::read(&with_hierarchy[0]).expect("written");
    assert!(
        !bytes.windows(7).any(|window| window == b"Denmark"),
        "the excluded parent is nowhere in the file"
    );
    check(
        &with_hierarchy[1],
        &["Aarhus", "Denmark"],
        &["Places|Denmark|Aarhus"],
    );

    let leaves = run(KeywordExport::LeavesOnly, "leaves");
    check(&leaves[0], &["Copenhagen"], &[]);
    check(&leaves[1], &["Aarhus", "Denmark"], &[]);
    let bytes = std::fs::read(&leaves[0]).expect("written");
    assert!(
        !bytes
            .windows(21)
            .any(|window| window == b"lr:hierarchicalSubjec"),
        "no paths"
    );
    std::fs::remove_dir_all(folder).ok();
}

/// `jpeg` with only its SOI, APP13 segments and EOI: the IPTC record on its
/// own, so a reader cannot fall back to XMP.
fn iptc_only(jpeg: &[u8]) -> Vec<u8> {
    let mut out = vec![0xff, 0xd8];
    let mut at = 2;
    while at + 4 <= jpeg.len() && jpeg[at] == 0xff && (0xe0..=0xef).contains(&jpeg[at + 1]) {
        let length = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
        if jpeg[at + 1] == 0xed {
            out.extend_from_slice(&jpeg[at..at + 2 + length]);
        }
        at += 2 + length;
    }
    out.extend_from_slice(&[0xff, 0xd9]);
    out
}

/// The export matches the direct render for the same
/// settings and size; the JPEG is that render, lossily encoded.
#[test]
fn export_pixels_are_the_render_pixels() {
    let Some(source) = fixture(PEF) else { return };
    let options = ExportOptions {
        quality: 100,
        ..options(ExportSize::LongEdge(EDGE))
    };
    let edits = edits(0.4);
    let request = options.render_request(edits);
    let cli_request = RenderRequest {
        edits,
        long_edge: Some(EDGE),
        ..RenderRequest::default()
    };
    assert_eq!(request, cli_request);
    let rendered = render(&source, &request).expect("renders");

    let folder = scratch("pixels");
    let decoded = decode(&export_ok(
        &source,
        edits,
        &options,
        &folder.join("k10d.jpg"),
    ));
    assert_eq!(
        (decoded.width, decoded.height),
        (rendered.dimensions.width(), rendered.dimensions.height())
    );
    let difference = mean_abs_difference(&decoded.rgb, &rendered.rgb);
    assert!(
        difference < 1.5,
        "quality 100 differs by {difference:.2} codes on average"
    );
    std::fs::remove_dir_all(folder).ok();
}

/// Output sharpening (#300): Off writes exactly the bytes an export wrote
/// before it existed (the render, encoded), and Screen encodes the render
/// sharpened at the output size, the same with any number of workers.
#[test]
fn output_sharpening_off_is_the_plain_export_and_screen_sharpens_the_render() {
    let Some(source) = fixture(PEF) else { return };
    let edits = edits(0.0);
    let options = ExportOptions {
        metadata: MetadataMode::None,
        ..options(ExportSize::LongEdge(400))
    };
    assert_eq!(options.sharpening, OutputSharpening::OFF, "off by default");
    let rendered = render(&source, &options.render_request(edits)).expect("renders");
    let folder = scratch("sharpen");
    let off = export_ok(&source, edits, &options, &folder.join("off.jpg"));
    assert!(
        without_icc_date(std::fs::read(&off).expect("written"))
            == without_icc_date(encode_jpeg(&rendered, options.quality, None).expect("encodes")),
        "Off is bit-identical to encoding the render"
    );

    let standard = ExportOptions {
        sharpening: OutputSharpening::screen(SharpenLevel::Standard),
        ..options
    };
    let sharpened = sharpen_rgb8(
        &rendered.rgb,
        rendered.dimensions.width(),
        SharpenLevel::Standard.params(),
        &RenderControl::default(),
    )
    .expect("sharpens");
    assert!(sharpened != rendered.rgb);
    let expected = encode_jpeg(
        &Rendered {
            rgb: sharpened,
            ..rendered.clone()
        },
        options.quality,
        None,
    )
    .expect("encodes");
    let expected = without_icc_date(expected);
    for workers in [1, 4] {
        let exported = export_jpeg(
            &source,
            edits,
            &standard,
            &folder.join(format!("standard-{workers}.jpg")),
            OverwritePolicy::Overwrite,
            &RenderControl {
                workers: NonZeroUsize::new(workers),
                ..RenderControl::default()
            },
        )
        .expect("exports");
        let Placed::Written(path) = exported.placed else {
            panic!("written");
        };
        assert!(
            without_icc_date(std::fs::read(path).expect("written")) == expected,
            "Screen / Standard with {workers} workers"
        );
    }
    std::fs::remove_dir_all(folder).ok();
}

/// The file's bytes with its ICC profile's creation time (header bytes
/// 24..36, written when the file is) zeroed, so two exports compare.
fn without_icc_date(mut bytes: Vec<u8>) -> Vec<u8> {
    const MARKER: &[u8] = b"ICC_PROFILE\0";
    let at = bytes
        .windows(MARKER.len())
        .position(|window| window == MARKER)
        .expect("an ICC profile");
    let date = at + MARKER.len() + 2 + 24;
    bytes[date..date + 12].fill(0);
    bytes
}

#[test]
fn original_size_is_the_full_displayed_frame() {
    let Some(source) = fixture(PEF) else { return };
    assert_eq!(
        options(ExportSize::Original)
            .render_request(edits(0.0))
            .long_edge,
        None
    );
    let folder = scratch("original");
    let decoded = decode(&export_ok(
        &source,
        edits(0.0),
        &options(ExportSize::Original),
        &folder.join("k10d.jpg"),
    ));
    assert_eq!((decoded.width, decoded.height), (3872, 2592));
    std::fs::remove_dir_all(folder).ok();
}

/// EXIF orientation 6 (rotate 90° clockwise) is baked into the pixels: the
/// export is portrait, equals the landscape render turned clockwise and is
/// tagged as upright.
#[test]
fn orientation_is_baked_into_the_pixels() {
    let Some(source) = fixture(PEF) else { return };
    let folder = scratch("orientation");
    let rotated_source = with_orientation(&source, 6, &folder);
    let upright = render_at(&source, edits(0.0), EDGE);
    let rotated = render_at(&rotated_source, edits(0.0), EDGE);
    let (width, height) = (upright.dimensions.width(), upright.dimensions.height());
    assert_eq!(
        (rotated.dimensions.width(), rotated.dimensions.height()),
        (height, width)
    );
    // Displayed (x, y) of a clockwise turn is stored (y, height - 1 - x).
    for y in 0..width {
        for x in 0..height {
            let at = |rendered: &Rendered, x: u32, y: u32| {
                let start = ((y * rendered.dimensions.width() + x) * 3) as usize;
                rendered.rgb[start..start + 3].to_vec()
            };
            assert_eq!(at(&rotated, x, y), at(&upright, y, height - 1 - x));
        }
    }

    let decoded = decode(&export_ok(
        &rotated_source,
        edits(0.0),
        &options(ExportSize::LongEdge(EDGE)),
        &folder.join("rotated.jpg"),
    ));
    assert_eq!((decoded.width, decoded.height), (height, width));
    assert_eq!(ifd0_short(&decoded.exif.expect("EXIF"), 0x0112), Some(1));
    std::fs::remove_dir_all(folder).ok();
}

#[test]
fn stored_exposure_changes_the_export() {
    let Some(source) = fixture(PEF) else { return };
    let folder = scratch("exposure");
    let options = options(ExportSize::LongEdge(EDGE));
    let mean = |exposure: f32, name: &str| {
        let decoded = decode(&export_ok(
            &source,
            edits(exposure),
            &options,
            &folder.join(name),
        ));
        decoded.rgb.iter().map(|&v| f64::from(v)).sum::<f64>() / decoded.rgb.len() as f64
    };
    let (neutral, brighter) = (mean(0.0, "neutral.jpg"), mean(1.0, "brighter.jpg"));
    assert!(
        brighter > neutral + 10.0,
        "+1 EV: {neutral:.1} -> {brighter:.1}"
    );
    std::fs::remove_dir_all(folder).ok();
}

fn batch(source: &Path, copies: usize, folder: &Path, policy: OverwritePolicy) -> ExportBatch {
    ExportBatch {
        jobs: (0..copies)
            .map(|_| ExportJob {
                source: source.to_path_buf(),
                edits: edits(0.0),
                descriptive: None,
                culling: None,
                keywords: None,
                naming: None,
                version: None,
                decoded: None,
            })
            .collect(),
        options: options(ExportSize::LongEdge(64)),
        folder: folder.to_path_buf(),
        template: FilenameTemplate::with_suffix("-web").expect("valid suffix"),
        profile: String::new(),
        policy,
        workers: NonZeroUsize::new(2),
        worker_start: None,
    }
}

#[test]
fn each_photo_reports_its_steps_in_order() {
    let Some(source) = fixture(PEF) else { return };
    let folder = scratch("steps");
    let mut batch = batch(&source, 2, &folder, OverwritePolicy::Number);
    batch.options.sharpening = OutputSharpening::screen(SharpenLevel::Standard);
    let steps = std::sync::Mutex::new(Vec::new());
    let mut completed = Vec::new();
    let summary = run_batch_with_steps(
        &batch,
        &AtomicBool::new(false),
        |progress| {
            let mut steps = steps.lock().expect("steps");
            if progress.outcome.is_some() {
                completed.push((progress.index, std::mem::take(&mut *steps)));
            } else {
                assert!(steps.is_empty(), "steps before photo start: {steps:?}");
            }
        },
        &|step| steps.lock().expect("steps").push(step),
    );
    assert_eq!(summary.written(), 2);
    assert!(steps.into_inner().expect("steps").is_empty());
    let kind = |step: &RenderStep| match step {
        RenderStep::Reading => 0,
        RenderStep::Developing(_) => 1,
        RenderStep::Sharpening(_) => 2,
        RenderStep::Encoding => 3,
        RenderStep::Writing => 4,
    };
    assert_eq!(completed.len(), 2);
    for (expected, (index, steps)) in completed.into_iter().enumerate() {
        assert_eq!(index, expected);
        let mut kinds: Vec<_> = steps.iter().map(kind).collect();
        assert!(kinds.is_sorted(), "{steps:?}");
        kinds.dedup();
        assert_eq!(kinds, [0, 1, 2, 3, 4]);
        for (wanted, done) in [
            (1, RenderStep::Developing(1.0)),
            (2, RenderStep::Sharpening(1.0)),
        ] {
            let shares: Vec<_> = steps.iter().filter(|step| kind(step) == wanted).collect();
            assert!(shares.len() >= 2, "{steps:?}");
            assert!(shares.contains(&&done), "{steps:?}");
        }
    }
    std::fs::remove_dir_all(folder).ok();
}

#[test]
fn cancelling_mid_batch_leaves_only_finished_files() {
    let Some(source) = fixture(PEF) else { return };
    let folder = scratch("cancel");
    let batch = batch(&source, 3, &folder, OverwritePolicy::Number);
    let cancel = AtomicBool::new(false);
    let writes = AtomicUsize::new(0);
    let mut started = Vec::new();
    let summary = run_batch_with_steps(
        &batch,
        &cancel,
        |progress| {
            if progress.outcome.is_none() {
                started.push(progress.index);
            }
        },
        &|step| {
            if step == RenderStep::Writing && writes.fetch_add(1, Ordering::Relaxed) == 1 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    );
    assert!(summary.cancelled);
    assert_eq!(started, [0, 1]);
    assert_eq!(summary.written(), 1);
    let names = listing(&folder);
    assert_eq!(names, ["pentax-k10d-iso100-web.jpg"]);
    assert!(!names.iter().any(|name| name.starts_with(TEMP_PREFIX)));
    std::fs::remove_dir_all(folder).ok();
}

#[test]
fn a_read_ahead_error_does_not_stop_the_batch() {
    let Some(source) = fixture(PEF) else { return };
    let folder = scratch("read-ahead-error");
    let mut batch = batch(&source, 3, &folder, OverwritePolicy::Number);
    let missing = folder.join("missing.pef");
    batch.jobs[1].source.clone_from(&missing);
    let summary = run_batch(&batch, &AtomicBool::new(false), |_| {});

    assert!(!summary.cancelled);
    let [
        (first, ExportOutcome::Written(first_path)),
        (failed, ExportOutcome::Failed(_)),
        (last, ExportOutcome::Written(last_path)),
    ] = summary.outcomes.as_slice()
    else {
        panic!(
            "expected a failure between two writes: {:?}",
            summary.outcomes
        );
    };
    assert_eq!(first, &source);
    assert_eq!(failed, &missing);
    assert_eq!(last, &source);
    assert_eq!(first_path, &folder.join("pentax-k10d-iso100-web.jpg"));
    assert_eq!(last_path, &folder.join("pentax-k10d-iso100-web-2.jpg"));
    std::fs::remove_dir_all(folder).ok();
}

#[test]
fn overwrite_policies_are_honoured() {
    let Some(source) = fixture(PEF) else { return };
    let never = AtomicBool::new(false);
    let existing = b"not a jpeg".as_slice();
    let name = "pentax-k10d-iso100-web.jpg";
    let prepared = |label: &str| {
        let folder = scratch(label);
        std::fs::write(folder.join(name), existing).expect("existing file");
        folder
    };

    let folder = prepared("skip");
    let summary = run_batch(
        &batch(&source, 1, &folder, OverwritePolicy::Skip),
        &never,
        |_| {},
    );
    assert_eq!(summary.skipped(), 1);
    assert_eq!(std::fs::read(folder.join(name)).unwrap(), existing);
    assert_eq!(listing(&folder), [name]);
    std::fs::remove_dir_all(folder).ok();

    let folder = prepared("number");
    let summary = run_batch(
        &batch(&source, 2, &folder, OverwritePolicy::Number),
        &never,
        |_| {},
    );
    assert_eq!(summary.written(), 2);
    assert_eq!(std::fs::read(folder.join(name)).unwrap(), existing);
    assert_eq!(
        listing(&folder),
        [
            "pentax-k10d-iso100-web-2.jpg",
            "pentax-k10d-iso100-web-3.jpg",
            name
        ]
    );
    std::fs::remove_dir_all(folder).ok();

    // Overwrite replaces what was there before the batch, never a file the
    // batch itself just wrote.
    let folder = prepared("overwrite");
    let summary = run_batch(
        &batch(&source, 2, &folder, OverwritePolicy::Overwrite),
        &never,
        |_| {},
    );
    assert_eq!(summary.written(), 2);
    assert_eq!(listing(&folder), ["pentax-k10d-iso100-web-2.jpg", name]);
    assert_eq!(
        &std::fs::read(folder.join(name)).unwrap()[..2],
        [0xFF, 0xD8]
    );
    let outcomes: Vec<_> = summary
        .outcomes
        .iter()
        .map(|(_, outcome)| outcome)
        .collect();
    assert!(matches!(
        outcomes[..],
        [ExportOutcome::Written(_), ExportOutcome::Written(_)]
    ));
    std::fs::remove_dir_all(folder).ok();
}

/// Every file under `folder`, as `/`-separated relative paths.
fn tree(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(&directory).expect("readable folder") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let relative = path.strip_prefix(folder).expect("inside");
                found.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    found.sort();
    found
}

/// Templates with `/` put photos in subfolders of the destination, made
/// as needed (#298); the overwrite policy applies to each file in its own
/// subfolder, so two photos with the same date and name are numbered there.
#[test]
fn templates_make_subfolders_and_number_within_them() {
    let Some(source) = fixture(PEF) else { return };
    let folder = scratch("subfolders");
    let never = AtomicBool::new(false);
    let shot = |capture_time: &str| ExportJob {
        version: None,
        decoded: None,
        source: source.clone(),
        edits: edits(0.0),
        descriptive: None,
        culling: None,
        keywords: None,
        naming: Some(NamingFacts {
            capture_time: Some(capture_time.to_owned()),
            camera: Some("K10D".to_owned()),
            version: None,
        }),
    };
    let templated = |policy: OverwritePolicy| ExportBatch {
        jobs: vec![
            shot("2026-12-03T00:00:00"),
            shot("2026-12-03T23:59:59"),
            shot("2025-01-02T12:00:00"),
        ],
        policy,
        template: FilenameTemplate::new("{YYYY}/{YYYY}-{MM}/{date}-{original}").expect("valid"),
        ..batch(&source, 0, &folder, policy)
    };
    let summary = run_batch(&templated(OverwritePolicy::Number), &never, |_| {});
    assert_eq!(summary.written(), 3);
    assert_eq!(
        tree(&folder),
        [
            "2025/2025-01/20250102-pentax-k10d-iso100.jpg",
            "2026/2026-12/20261203-pentax-k10d-iso100-2.jpg",
            "2026/2026-12/20261203-pentax-k10d-iso100.jpg",
        ]
    );
    // Skip keeps each file in its subfolder; Number numbers past them there.
    let summary = run_batch(&templated(OverwritePolicy::Skip), &never, |_| {});
    assert_eq!(summary.skipped(), 3, "{:?}", summary.outcomes);
    assert_eq!(tree(&folder).len(), 3);
    let summary = run_batch(&templated(OverwritePolicy::Number), &never, |_| {});
    assert_eq!(summary.written(), 3);
    let files = tree(&folder);
    for name in [
        "2026/2026-12/20261203-pentax-k10d-iso100-3.jpg",
        "2026/2026-12/20261203-pentax-k10d-iso100-4.jpg",
        "2025/2025-01/20250102-pentax-k10d-iso100-2.jpg",
    ] {
        assert!(files.contains(&name.to_owned()), "{name} in {files:?}");
    }
    assert!(!tree(&folder).iter().any(|name| {
        name.rsplit('/')
            .next()
            .is_some_and(|name| name.starts_with(TEMP_PREFIX))
    }));
    std::fs::remove_dir_all(folder).ok();
}

/// Folders whose names differ only in case (`x/Trip` and `y/trip`) give
/// `{folder}/{original}` names that are one file on a case-insensitive
/// volume such as APFS: Overwrite and Skip still keep both photos, as two
/// files (case-sensitive) or a numbered one, and never report the batch's
/// own file as skipped (#298).
#[test]
fn names_differing_only_in_case_never_lose_a_photo() {
    let Some(fixture) = fixture(PEF) else { return };
    let work = scratch("case-names");
    let mut sources = Vec::new();
    for (parent, name) in [("x", "Trip"), ("y", "trip")] {
        let folder = work.join("in").join(parent).join(name);
        std::fs::create_dir_all(&folder).expect("source folder");
        let source = folder.join("P.PEF");
        if std::fs::hard_link(&fixture, &source).is_err() {
            std::fs::copy(&fixture, &source).expect("copy");
        }
        sources.push(source);
    }
    let never = AtomicBool::new(false);
    for policy in [OverwritePolicy::Overwrite, OverwritePolicy::Skip] {
        let folder = work.join(format!("out-{policy:?}"));
        std::fs::create_dir_all(&folder).expect("destination");
        let base = batch(&fixture, 0, &folder, policy);
        let named = ExportBatch {
            jobs: sources
                .iter()
                .map(|source| ExportJob {
                    source: source.clone(),
                    edits: edits(0.0),
                    descriptive: None,
                    culling: None,
                    keywords: None,
                    naming: None,
                    version: None,
                    decoded: None,
                })
                .collect(),
            template: FilenameTemplate::new("{folder}/{original}").expect("valid"),
            ..base
        };
        let summary = run_batch(&named, &never, |_| {});
        assert_eq!(summary.written(), 2, "{policy:?}: {:?}", summary.outcomes);
        assert_eq!(summary.skipped(), 0, "{policy:?}: {:?}", summary.outcomes);
        let files = tree(&folder);
        assert_eq!(files.len(), 2, "{policy:?}: {files:?}");
        assert!(
            files == ["Trip/P.jpg", "trip/P.jpg"] || files == ["Trip/P-2.jpg", "Trip/P.jpg"],
            "{policy:?}: {files:?}"
        );
    }
    std::fs::remove_dir_all(work).ok();
}

/// Without the catalog's facts the capture tokens read the file's EXIF;
/// `{camera}` and `{profile}` work in folder names; and a path longer than
/// the system allows fails that photo rather than being written elsewhere.
#[test]
fn capture_tokens_read_the_file_and_long_paths_fail() {
    let Some(source) = fixture(PEF) else { return };
    let facts = NamingFacts::read(&source);
    let capture = facts
        .capture_time
        .clone()
        .expect("the K10D fixture has a capture time");
    let camera = facts.camera.clone().expect("and a model");
    let folder = scratch("file-facts");
    let job = ExportJob {
        naming: None,
        ..batch(&source, 1, &folder, OverwritePolicy::Number).jobs[0].clone()
    };
    let named = ExportBatch {
        jobs: vec![job.clone()],
        template: FilenameTemplate::new("{profile}/{camera}/{date}").expect("valid"),
        profile: "Web & sharing".to_owned(),
        ..batch(&source, 0, &folder, OverwritePolicy::Number)
    };
    let date: String = capture
        .chars()
        .filter(char::is_ascii_digit)
        .take(8)
        .collect();
    let expected = format!(
        "Web & sharing/{}/{date}.jpg",
        render_core::export::sanitise(&camera)
    );
    assert_eq!(named.relative_path(&job).to_string(), expected);
    let summary = run_batch(&named, &AtomicBool::new(false), |_| {});
    assert_eq!(summary.written(), 1);
    assert_eq!(tree(&folder), [expected]);

    let deep = (0..5).fold(folder.clone(), |path, _| path.join("d".repeat(200)));
    let long = ExportBatch {
        folder: deep,
        ..named
    };
    let error = long.destination(&job).expect_err("too long");
    assert!(error.contains("longer than 1024"), "{error}");
    std::fs::remove_dir_all(folder).ok();
}

/// The long edge applies to the framed output: the settings' crop and
/// quarter turns (#61) shape the photo first, then it is fitted.
#[test]
fn the_long_edge_fits_the_framed_photo() {
    let Some(source) = fixture(PEF) else { return };
    let mut settings = DevelopSettings::default();
    settings.adjustments.geometry.quarter_turns = 1;
    // The left half of the turned (portrait, 2592x3872) frame.
    settings.adjustments.geometry.crop = Some(develop_settings::CropRect::new(0.0, 0.0, 0.5, 1.0));
    let edits = settings.to_edit_parameters().expect("valid settings");
    let folder = scratch("framed");
    let path = export_ok(
        &source,
        edits,
        &options(ExportSize::LongEdge(EDGE)),
        &folder.join("framed.jpg"),
    );
    let (width, height) = image::image_dimensions(&path).expect("jpeg");
    assert_eq!(height, EDGE, "the long edge is the framed height");
    assert!((53..=54).contains(&width), "{width}x{height}");
    let rendered = render(
        &source,
        &RenderRequest {
            edits,
            long_edge: Some(EDGE),
            ..RenderRequest::default()
        },
    )
    .expect("renders");
    assert_eq!(
        (rendered.dimensions.width(), rendered.dimensions.height()),
        (width, height)
    );
    let _ = std::fs::remove_dir_all(&folder);
}

/// A keystoned, distortion-corrected export at the original size (#121) is
/// the auto-fitted crop's size, smaller than the frame at its aspect, and
/// every corner is photo, not fill. The control demo exports only bounded
/// sizes, which a debug build manages under load (#148); this is its check
/// at the original size.
#[test]
fn an_original_size_warped_export_is_the_fitted_crop() {
    let Some(source) = fixture(PEF) else { return };
    let mut settings = DevelopSettings::default();
    let geometry = &mut settings.adjustments.geometry;
    geometry.perspective_vertical = -60.0;
    geometry.distortion = 40.0;
    let framing = develop_pyramid::Framing::new(
        (3872, 2592),
        develop_pyramid::Orientation::NORMAL,
        settings.adjustments.geometry,
        None,
    );
    let (fitted_width, fitted_height) = framing.output_size();
    assert!(fitted_width < 3872 && fitted_height < 2592);
    assert!(
        (f64::from(fitted_width) / f64::from(fitted_height) - 3872.0 / 2592.0).abs() < 0.01,
        "the fitted crop keeps the frame's aspect: {fitted_width}x{fitted_height}"
    );
    let edits = settings.to_edit_parameters().expect("valid settings");
    let folder = scratch("warped-original");
    let decoded = decode(&export_ok(
        &source,
        edits,
        &options(ExportSize::Original),
        &folder.join("warped.jpg"),
    ));
    assert_eq!(
        (decoded.width, decoded.height),
        (fitted_width, fitted_height)
    );
    let (width, height) = (decoded.width as usize, decoded.height as usize);
    for (x0, y0) in [
        (0, 0),
        (width - 4, 0),
        (0, height - 4),
        (width - 4, height - 4),
    ] {
        let fill = (y0..y0 + 4)
            .flat_map(|y| (x0..x0 + 4).map(move |x| (y * width + x) * 3))
            .all(|at| decoded.rgb[at..at + 3].iter().all(|&channel| channel <= 3));
        assert!(!fill, "the corner at {x0},{y0} is photo, not fill");
    }
    std::fs::remove_dir_all(folder).ok();
}

fn channel_means(rgb: &[u8]) -> [f64; 3] {
    let mut sums = [0.0_f64; 3];
    for pixel in rgb.chunks_exact(3) {
        for (sum, &value) in sums.iter_mut().zip(pixel) {
            *sum += f64::from(value);
        }
    }
    let count = (rgb.len() / 3) as f64;
    sums.map(|sum| sum / count)
}

/// A Custom white balance stored in the catalog (#59) reaches the export:
/// it differs from As Shot and is exactly the render of the same settings.
#[test]
fn stored_custom_white_balance_is_exported_as_rendered() {
    let Some(source) = fixture(PEF) else { return };
    let mut custom = DevelopSettings::default();
    custom.adjustments.white_balance = develop_settings::WhiteBalanceAdjustments::custom(
        image_domain::TemperatureTint::new(3200.0, 10.0),
    );
    // Through the catalog's stored form, as the desktop export reads it.
    let stored = DevelopSettings::decode(&custom.encode()).expect("stored settings load");
    assert_eq!(stored, custom);
    let options = ExportOptions {
        quality: 100,
        ..options(ExportSize::LongEdge(EDGE))
    };
    let export = |settings: &DevelopSettings, name: &str, folder: &Path| {
        let request = RenderRequest {
            long_edge: Some(EDGE),
            ..RenderRequest::for_settings(settings).expect("valid settings")
        };
        assert_eq!(options.render_request(request.edits), request);
        let decoded = decode(&export_ok(
            &source,
            request.edits,
            &options,
            &folder.join(name),
        ));
        (decoded, render(&source, &request).expect("renders"))
    };
    let folder = scratch("white-balance");
    let (as_shot, _) = export(&DevelopSettings::default(), "as-shot.jpg", &folder);
    let (balanced, rendered) = export(&stored, "custom.jpg", &folder);

    assert_eq!(
        (balanced.width, balanced.height),
        (rendered.dimensions.width(), rendered.dimensions.height())
    );
    let difference = mean_abs_difference(&balanced.rgb, &rendered.rgb);
    assert!(
        difference < 1.5,
        "the custom export differs from its render by {difference:.2} codes"
    );
    // Balancing for warm 3200 K light renders the scene cooler (bluer).
    let [as_shot_red, _, as_shot_blue] = channel_means(&as_shot.rgb);
    let [red, _, blue] = channel_means(&balanced.rgb);
    assert!(
        blue / red > as_shot_blue / as_shot_red * 1.2,
        "as shot b/r {:.3}, custom b/r {:.3}",
        as_shot_blue / as_shot_red,
        blue / red
    );
    std::fs::remove_dir_all(folder).ok();
}

/// Stored tone and colour controls (#56) reach the export: they are exactly
/// the render of the same settings, and saturation −100 exports greyscale.
#[test]
fn stored_tone_controls_are_exported_as_rendered() {
    let Some(source) = fixture(PEF) else { return };
    let mut toned = DevelopSettings::default();
    toned.adjustments.light.contrast = 30.0;
    toned.adjustments.light.highlights = -60.0;
    toned.adjustments.light.shadows = 40.0;
    toned.adjustments.color.saturation = -100.0;
    let stored = DevelopSettings::decode(&toned.encode()).expect("stored settings load");
    assert_eq!(stored, toned);
    let options = ExportOptions {
        quality: 100,
        ..options(ExportSize::LongEdge(EDGE))
    };
    let request = RenderRequest {
        long_edge: Some(EDGE),
        ..RenderRequest::for_settings(&stored).expect("valid settings")
    };
    assert_eq!(options.render_request(request.edits), request);
    let folder = scratch("tone");
    let exported = decode(&export_ok(
        &source,
        request.edits,
        &options,
        &folder.join("toned.jpg"),
    ));
    let rendered = render(&source, &request).expect("renders");
    let difference = mean_abs_difference(&exported.rgb, &rendered.rgb);
    assert!(
        difference < 1.5,
        "the toned export differs from its render by {difference:.2} codes"
    );
    let colourfulness = rendered
        .rgb
        .chunks_exact(3)
        .map(|pixel| {
            let high = pixel.iter().max().unwrap();
            let low = pixel.iter().min().unwrap();
            u32::from(high - low)
        })
        .max()
        .unwrap();
    assert!(
        colourfulness <= 1,
        "saturation −100 left {colourfulness} codes of colour"
    );
    std::fs::remove_dir_all(folder).ok();
}

/// One photo exported through a batch, with `decoded` offered.
fn export_decoded(
    source: &Path,
    edits: EditParameters,
    decoded: Option<&std::sync::Arc<raw_loader::MosaicSource>>,
    folder: &Path,
) -> (render_core::export::Exported, Vec<u8>) {
    let mut job = batch(source, 1, folder, OverwritePolicy::Overwrite);
    job.jobs[0].edits = edits;
    job.jobs[0].decoded = decoded.cloned().map(DecodedSource);
    let mut exported = None;
    let summary = run_batch(&job, &AtomicBool::new(false), |progress| {
        if let Some(details) = &progress.exported {
            exported = Some(details.clone());
        }
    });
    let path = match &summary.outcomes[0].1 {
        ExportOutcome::Written(path) => path.clone(),
        outcome => panic!("not written: {outcome:?}"),
    };
    (
        exported.expect("details"),
        std::fs::read(path).expect("exported"),
    )
}

/// Develop's decoded photo is rendered from, not decoded again, and the
/// file is the same, metadata included, as one decoded for the export.
#[test]
fn an_export_reuses_a_matching_decode_with_the_same_result() {
    let Some(source) = fixture(PEF) else { return };
    let folder = scratch("reuse");
    let edits = edits(0.0);
    let decoded = std::sync::Arc::new(
        render_core::develop_source(&source, edits, &RenderControl::default()).expect("decodes"),
    );
    let (fresh, fresh_bytes) = export_decoded(&source, edits, None, &folder);
    let (reused, reused_bytes) = export_decoded(&source, edits, Some(&decoded), &folder);
    assert!(!fresh.reused_decode);
    assert!(reused.reused_decode);
    assert!(reused.stage_times().starts_with("decode reused, "));
    assert_eq!(reused_bytes, fresh_bytes);
    std::fs::remove_dir_all(folder).ok();
}

/// A decode is not reused for other develop options, or once the file has
/// changed: the export then renders the file as it is now.
#[test]
fn an_export_decodes_again_for_other_options_or_a_changed_file() {
    let (Some(pef), Some(cr2)) = (fixture(PEF), fixture("canon-eos-5d-iso400.cr2")) else {
        return;
    };
    let folder = scratch("no-reuse");
    let edits = edits(0.0);
    let source = folder.join("photo.pef");
    std::fs::copy(&pef, &source).expect("copy");
    let decoded = std::sync::Arc::new(
        render_core::develop_source(&source, edits, &RenderControl::default()).expect("decodes"),
    );

    let older = DevelopSettings {
        process_version: develop_settings::ProcessVersion::V1,
        ..DevelopSettings::default()
    }
    .to_edit_parameters()
    .expect("valid settings");
    assert!(!decoded.develops_as(render_core::source_options(&older)));
    let (exported, _) = export_decoded(&source, older, Some(&decoded), &folder);
    assert!(!exported.reused_decode);

    // Another photo under the same name: a different size.
    std::fs::copy(&cr2, &source).expect("replace");
    let (exported, bytes) = export_decoded(&source, edits, Some(&decoded), &folder);
    assert!(!exported.reused_decode);
    let (_, expected) = export_decoded(&cr2, edits, None, &folder);
    assert_eq!(bytes, expected);
    std::fs::remove_dir_all(folder).ok();
}
