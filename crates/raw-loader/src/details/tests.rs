//! Synthetic EXIF/TIFF, JPEG and RAF containers, and fuzz-style malformed
//! input. Nothing here is a real photo's bytes.

use std::path::PathBuf;

use photo_metadata::{Descriptive, GpsPosition, LensSpecification, PhotoDetails};

use super::fujifilm::tests::{gfx_50r_recipe, note};
use super::iptc::tests::{dataset, resources, sample_stream};
use super::jpeg::tests::jpeg;
use super::tiff::build::{Field, Writer};
use super::tiff::{BYTE, LONG, UNDEFINED};
use super::xmp::tests::PACKET;
use super::*;

#[derive(Default)]
struct Sample {
    note: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
    iptc: Option<Vec<u8>>,
    gps: bool,
}

/// A TIFF with IFD0, an Exif IFD and (optionally) a GPS IFD, a Fujifilm
/// maker note, and IFD0's XMP and IPTC tags.
fn tiff(little_endian: bool, sample: &Sample) -> Vec<u8> {
    let writer = Writer { little_endian };
    let mut out = if little_endian {
        b"II*\0".to_vec()
    } else {
        b"MM\0*".to_vec()
    };
    out.extend([0; 4]);
    let mut exif = vec![
        writer.field_ascii(DATE_TIME_ORIGINAL, "2019:01:24 14:03:03"),
        writer.field_ascii(OFFSET_TIME_ORIGINAL, "+01:00"),
        writer.field_ascii(SUBSEC_TIME_ORIGINAL, "042"),
        writer.field_rationals(EXPOSURE_BIAS, true, &[(-2, 3)]),
        writer.field_u16(METERING_MODE, &[5]),
        writer.field_u16(EXPOSURE_PROGRAM, &[3]),
        writer.field_u16(EXPOSURE_MODE, &[0]),
        writer.field_u16(FLASH, &[16]),
        writer.field_u16(WHITE_BALANCE, &[1]),
        writer.field_u16(LIGHT_SOURCE, &[1]),
        writer.field_u16(FOCAL_LENGTH_35MM, &[36]),
        writer.field_ascii(BODY_SERIAL_NUMBER, "93050060"),
        writer.field_rationals(
            LENS_SPECIFICATION,
            false,
            &[(45, 1), (45, 1), (28, 10), (0, 0)],
        ),
        writer.field_ascii(LENS_MAKE, "FUJIFILM"),
        writer.field_ascii(LENS_MODEL, "GF45mmF2.8 R WR"),
        writer.field_ascii(LENS_SERIAL_NUMBER, "2456152005"),
    ];
    if let Some(note) = &sample.note {
        exif.push(writer.field_bytes(MAKER_NOTE, UNDEFINED, note));
    }
    let exif_at = writer.ifd(&mut out, 0, &mut exif);
    let gps_at = sample.gps.then(|| {
        let mut gps = vec![
            writer.field_ascii(GPS_LATITUDE_REF, "N"),
            writer.field_rationals(GPS_LATITUDE, false, &[(55, 1), (40, 1), (3360, 100)]),
            writer.field_ascii(GPS_LONGITUDE_REF, "W"),
            writer.field_rationals(GPS_LONGITUDE, false, &[(12, 1), (30, 1), (0, 1)]),
            writer.field_bytes(GPS_ALTITUDE_REF, BYTE, &[1]),
            writer.field_rationals(GPS_ALTITUDE, false, &[(35, 10)]),
        ];
        writer.ifd(&mut out, 0, &mut gps)
    });
    let mut ifd0 = vec![
        writer.field_ascii(SOFTWARE, "Digital Camera GFX 50R Ver3.11"),
        writer.field_ascii(IMAGE_DESCRIPTION, "EXIF caption"),
        writer.field_ascii(ARTIST, "EXIF artist"),
        writer.field_ascii(COPYRIGHT, "EXIF copyright\0editor"),
        writer.field_u32(EXIF_IFD, exif_at),
    ];
    if let Some(gps_at) = gps_at {
        ifd0.push(writer.field_u32(GPS_IFD, gps_at));
    }
    if let Some(xmp) = &sample.xmp {
        ifd0.push(writer.field_bytes(XMP_PACKET, BYTE, xmp));
    }
    if let Some(iptc) = &sample.iptc {
        ifd0.push(writer.field_bytes(IPTC_NAA, UNDEFINED, iptc));
    }
    let ifd0_at = writer.ifd(&mut out, 0, &mut ifd0);
    out[4..8].copy_from_slice(&writer.u32(ifd0_at));
    out
}

fn full_sample() -> Sample {
    Sample {
        note: Some(note(gfx_50r_recipe)),
        xmp: Some(PACKET.as_bytes().to_vec()),
        iptc: Some(sample_stream()),
        gps: true,
    }
}

/// A RAF header pointing at `jpeg`.
fn raf(jpeg: &[u8]) -> Vec<u8> {
    let mut out = RAF_MAGIC.to_vec();
    out.resize(0x100, 0);
    out[RAF_JPEG_POINTER..RAF_JPEG_POINTER + 4].copy_from_slice(&0x100_u32.to_be_bytes());
    out[RAF_JPEG_POINTER + 4..RAF_JPEG_POINTER + 8]
        .copy_from_slice(&(jpeg.len() as u32).to_be_bytes());
    out.extend(jpeg);
    out
}

fn check_exif(details: &PhotoDetails) {
    let camera = &details.camera;
    assert_eq!(camera.serial_number.as_deref(), Some("93050060"));
    assert_eq!(
        camera.firmware.as_deref(),
        Some("Digital Camera GFX 50R Ver3.11")
    );
    assert_eq!(camera.lens_make.as_deref(), Some("FUJIFILM"));
    assert_eq!(camera.lens_model.as_deref(), Some("GF45mmF2.8 R WR"));
    assert_eq!(camera.lens_serial_number.as_deref(), Some("2456152005"));
    assert_eq!(
        camera.lens_specification,
        Some(LensSpecification {
            focal_min_mm: 45.0,
            focal_max_mm: 45.0,
            aperture_at_min: Some(2.8),
            aperture_at_max: None,
        })
    );
    let exposure = &details.exposure;
    assert!((exposure.exposure_bias_ev.expect("bias") + 2.0 / 3.0).abs() < 1e-9);
    assert_eq!(exposure.metering_mode, Some(5));
    assert_eq!(exposure.exposure_program, Some(3));
    assert_eq!(exposure.exposure_mode, Some(0));
    assert_eq!(exposure.flash, Some(16));
    assert_eq!(exposure.white_balance, Some(1));
    assert_eq!(exposure.light_source, Some(1));
    assert_eq!(exposure.focal_length_35mm, Some(36));
    let capture = &details.capture;
    assert_eq!(
        capture.date_time_original.as_deref(),
        Some("2019:01:24 14:03:03")
    );
    assert_eq!(capture.offset_time_original.as_deref(), Some("+01:00"));
    assert_eq!(capture.subsec_time_original.as_deref(), Some("042"));
}

#[test]
fn reads_exif_gps_and_the_recipe_in_either_byte_order() {
    for little_endian in [true, false] {
        let details = read_metadata(&tiff(little_endian, &full_sample()));
        check_exif(&details);
        let gps = details.capture.gps.expect("gps");
        assert!((gps.latitude - (55.0 + 40.0 / 60.0 + 33.6 / 3600.0)).abs() < 1e-9);
        assert!((gps.longitude + 12.5).abs() < 1e-9);
        assert_eq!(gps.altitude_m, Some(-3.5));
        let recipe = details.fujifilm.as_ref().expect("recipe");
        assert_eq!(recipe.film_mode, Some(0));
        assert_eq!(recipe.white_balance_shift, Some([-40, 60]));
        assert_eq!(recipe.color_chrome, Some(64));
        // IFD0's XMP wins over its IPTC, which wins over EXIF.
        let embedded = &details.embedded;
        assert_eq!(embedded.title.as_deref(), Some("The bridge"));
        assert_eq!(embedded.caption.as_deref(), Some("Morning <light>"));
        assert_eq!(embedded.creators, ["Thomas Kjær"]);
        assert_eq!(
            embedded.location.sublocation.as_deref(),
            Some("Brooklyn Bridge")
        );
        assert!(details.sidecar.is_none());
    }
}

#[test]
fn exif_descriptive_fields_are_the_last_fallback() {
    let details = read_metadata(&tiff(true, &Sample::default()));
    check_exif(&details);
    assert_eq!(details.fujifilm, None);
    assert_eq!(details.capture.gps, None);
    assert_eq!(
        details.embedded,
        Descriptive {
            caption: Some("EXIF caption".into()),
            creators: vec!["EXIF artist".into()],
            copyright: Some("EXIF copyright".into()),
            ..Descriptive::default()
        }
    );
}

#[test]
fn a_synthetic_jpeg_with_iptc_and_xmp() {
    let exif = tiff(false, &Sample::default());
    let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">XMP title</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    let iptc = [
        dataset(2, 5, b"IPTC title"),
        dataset(2, 25, b"harbour"),
        dataset(2, 90, b"Aarhus"),
    ]
    .concat();
    let bytes = jpeg(Some(&exif), Some(xmp.as_bytes()), Some(&resources(&iptc)));
    let details = read_jpeg_metadata(&bytes);
    check_exif(&details);
    let embedded = &details.embedded;
    assert_eq!(embedded.title.as_deref(), Some("XMP title"));
    assert_eq!(embedded.rating, Some(4));
    assert_eq!(embedded.keywords, ["harbour"]);
    assert_eq!(embedded.location.city.as_deref(), Some("Aarhus"));
    assert_eq!(embedded.caption.as_deref(), Some("EXIF caption"));
    assert_eq!(embedded.copyright.as_deref(), Some("EXIF copyright"));
    assert_eq!(read_metadata(&bytes), details);
    // The same JPEG embedded in a RAF.
    assert_eq!(read_metadata(&raf(&bytes)), details);
}

#[test]
fn xmp_gps_overrides_exif_and_round_trips_without_losing_the_fallback() {
    let packet = br#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description xmlns:e="http://ns.adobe.com/exif/1.0/">
            <e:GPSLatitude>1,30S</e:GPSLatitude><e:GPSLongitude>2,15E</e:GPSLongitude>
            <e:GPSAltitude>50/2</e:GPSAltitude>
        </rdf:Description></rdf:RDF>"#;
    for bytes in [
        tiff(
            true,
            &Sample {
                gps: true,
                xmp: Some(packet.to_vec()),
                ..Default::default()
            },
        ),
        jpeg(Some(&tiff(false, &full_sample())), Some(packet), None),
    ] {
        let details = read_metadata(&bytes);
        assert_eq!(
            details.gps(),
            Some(GpsPosition {
                latitude: -1.5,
                longitude: 2.25,
                altitude_m: Some(25.0)
            })
        );
        assert_ne!(details.gps(), details.capture.gps);
        assert_eq!(PhotoDetails::decode(&details.encode()).unwrap(), details);
    }
}

#[test]
fn reads_the_raf_embedded_jpegs_exif_and_maker_notes() {
    let exif = tiff(true, &full_sample());
    let details = read_metadata(&raf(&jpeg(Some(&exif), None, None)));
    check_exif(&details);
    assert!(details.fujifilm.is_some());
}

#[test]
fn malformed_structures_read_as_absent() {
    assert!(read_metadata(b"").is_empty());
    assert!(read_metadata(b"II*\0\xff\xff\xff\xff").is_empty());
    assert!(read_metadata(b"MM\0*\0\0\0\x08\xff\xff").is_empty());
    assert!(read_metadata(&[0x5a; 4096]).is_empty());
    let mut raf_header = RAF_MAGIC.to_vec();
    raf_header.resize(0x60, 0xff);
    assert!(read_metadata(&raf_header).is_empty());

    // An Exif IFD pointing back at IFD0 (a cycle) is read once, not looped.
    let writer = Writer {
        little_endian: true,
    };
    let mut out = b"II*\0\x08\0\0\0".to_vec();
    let mut ifd0 = vec![
        writer.field_u32(EXIF_IFD, 8),
        writer.field_u32(GPS_IFD, 8),
        writer.field_ascii(SOFTWARE, "loop"),
    ];
    writer.ifd(&mut out, 0, &mut ifd0);
    let details = read_metadata(&out);
    assert_eq!(details.camera.firmware.as_deref(), Some("loop"));
    assert_eq!(details.capture.gps, None);

    // Out-of-range GPS, an unknown reference, reversed lens focal lengths,
    // oversized counts and text.
    let mut gps = vec![
        writer.field_ascii(GPS_LATITUDE_REF, "Q"),
        writer.field_rationals(GPS_LATITUDE, false, &[(10, 1), (0, 1), (0, 1)]),
        writer.field_ascii(GPS_LONGITUDE_REF, "E"),
        writer.field_rationals(GPS_LONGITUDE, false, &[(190, 1), (0, 1), (0, 1)]),
    ];
    let mut exif = vec![
        writer.field_rationals(
            LENS_SPECIFICATION,
            false,
            &[(55, 1), (16, 1), (0, 0), (0, 0)],
        ),
        writer.field_ascii(LENS_MODEL, &"x".repeat(limits::MAX_TEXT + 1)),
        Field {
            tag: BODY_SERIAL_NUMBER,
            field_type: 2,
            count: u32::MAX,
            value: vec![0; 4],
        },
        Field {
            tag: METERING_MODE,
            field_type: 99,
            count: 1,
            value: vec![5, 0],
        },
        writer.field_u32(MAKER_NOTE, 7),
    ];
    let mut out = b"II*\0\0\0\0\0".to_vec();
    let gps_at = writer.ifd(&mut out, 0, &mut gps);
    let exif_at = writer.ifd(&mut out, 0, &mut exif);
    let mut ifd0 = vec![
        writer.field_u32(EXIF_IFD, exif_at),
        writer.field_u32(GPS_IFD, gps_at),
        writer.field_bytes(XMP_PACKET, LONG, b"<a>"),
    ];
    let ifd0_at = writer.ifd(&mut out, 0, &mut ifd0);
    out[4..8].copy_from_slice(&ifd0_at.to_le_bytes());
    assert!(read_metadata(&out).is_empty());
}

/// A tiny deterministic generator for the fuzz-style tests.
struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }
}

fn samples() -> Vec<Vec<u8>> {
    let le = tiff(true, &full_sample());
    let be = tiff(false, &full_sample());
    let with_segments = jpeg(
        Some(&be),
        Some(PACKET.as_bytes()),
        Some(&resources(&sample_stream())),
    );
    vec![le, be, raf(&with_segments), with_segments]
}

#[test]
fn every_truncation_reads_without_panicking() {
    for sample in samples() {
        for length in 0..sample.len() {
            let _ = read_metadata(&sample[..length]);
        }
    }
}

#[test]
fn random_corruption_reads_without_panicking() {
    let mut random = XorShift(0x9e37_79b9_7f4a_7c15);
    for sample in samples() {
        for _ in 0..3000 {
            let mut bytes = sample.clone();
            for _ in 0..1 + random.below(8) {
                let at = random.below(bytes.len());
                bytes[at] = match random.below(4) {
                    0 => 0,
                    1 => 0xff,
                    _ => random.next() as u8,
                };
            }
            let _ = read_metadata(&bytes);
        }
    }
    for prefix in [&b"II*\0"[..], b"MM\0*", b"\xff\xd8", RAF_MAGIC] {
        for _ in 0..500 {
            let mut bytes = prefix.to_vec();
            let length = random.below(2048);
            bytes.extend((0..length).map(|_| random.next() as u8));
            let _ = read_metadata(&bytes);
        }
    }
}

#[test]
fn random_xmp_and_iptc_read_without_panicking() {
    let mut random = XorShift(0x2545_f491_4f6c_dd1d);
    let packet = PACKET.as_bytes();
    let stream = sample_stream();
    for _ in 0..3000 {
        let mut xmp = packet.to_vec();
        let mut iim = stream.clone();
        for _ in 0..1 + random.below(6) {
            let at = random.below(xmp.len());
            xmp[at] = b"<>/&;=\"' :x#"[random.below(12)];
            let at = random.below(iim.len());
            iim[at] = random.next() as u8;
        }
        let _ = xmp::read(&xmp);
        let _ = iptc::read(&iim);
    }
}

fn sidecar_directory(name: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("raw-loader-sidecar-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("directory");
    directory
}

#[test]
fn reads_an_existing_sidecar_read_only() {
    let directory = sidecar_directory("read");
    let photo = directory.join("DSCF0001.RAF");
    std::fs::write(&photo, b"raw").expect("photo");
    assert_eq!(read_xmp_sidecar(&photo), None);

    let sidecar = directory.join("DSCF0001.xmp");
    std::fs::write(&sidecar, PACKET).expect("sidecar");
    let modified = std::fs::metadata(&sidecar).and_then(|m| m.modified()).ok();
    let read = read_xmp_sidecar(&photo).expect("sidecar");
    assert_eq!(read.file_name, "DSCF0001.xmp");
    assert_eq!(read.descriptive.keywords, ["New York", "Places", "USA"]);
    assert_eq!(read.descriptive.rating, Some(3));
    assert_eq!(
        std::fs::read(&sidecar).expect("unchanged"),
        PACKET.as_bytes()
    );
    assert_eq!(
        std::fs::metadata(&sidecar).and_then(|m| m.modified()).ok(),
        modified
    );

    // darktable's NAME.EXT.xmp, when there is no NAME.xmp.
    std::fs::remove_file(&sidecar).expect("remove");
    let darktable = directory.join("DSCF0001.RAF.xmp");
    std::fs::write(&darktable, PACKET).expect("sidecar");
    assert_eq!(
        read_xmp_sidecar(&photo).map(|sidecar| sidecar.file_name),
        Some("DSCF0001.RAF.xmp".to_owned())
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn malformed_oversized_and_odd_sidecars_are_absent() {
    let directory = sidecar_directory("odd");
    let photo = directory.join("photo.pef");
    std::fs::write(directory.join("photo.xmp"), "<x:xmpmeta>").expect("sidecar");
    assert_eq!(read_xmp_sidecar(&photo), None);
    std::fs::write(directory.join("photo.xmp"), vec![b' '; limits::MAX_XMP + 1]).expect("big");
    assert_eq!(read_xmp_sidecar(&photo), None);
    std::fs::remove_file(directory.join("photo.xmp")).expect("remove");
    std::fs::create_dir(directory.join("photo.xmp")).expect("directory");
    assert_eq!(read_xmp_sidecar(&photo), None);
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn gps_positions_compare_in_the_shared_type() {
    // A guard that the GPS sign convention is the shared type's.
    let position = GpsPosition {
        latitude: -1.0,
        longitude: 1.0,
        altitude_m: None,
    };
    assert_eq!(
        photo_metadata::labels::gps_position(&position),
        "1.00000\u{b0} S, 1.00000\u{b0} E"
    );
}
