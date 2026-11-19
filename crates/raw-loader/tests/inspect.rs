use std::path::{Path, PathBuf};

use raw_loader::{ExifOrientation, InspectOptions, RawDecodeError, RawDecoder};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw")
        .join(name)
}

const WITH_PREVIEW: InspectOptions = InspectOptions {
    embedded_preview: true,
};

#[test]
fn reviewed_fixtures_report_capture_metadata_and_embedded_previews() {
    for (name, make, model, expected) in [
        ("pentax-k10d-iso100.pef", "Pentax", "K10D", (640, 428)),
        (
            "fujifilm-x-pro2-iso500-compressed.raf",
            "Fujifilm",
            "X-Pro2",
            (1920, 1280),
        ),
        (
            "fujifilm-gfx-50r-iso100-compressed.raf",
            "Fujifilm",
            "GFX 50R",
            (4000, 3000),
        ),
    ] {
        let inspection = RawDecoder
            .inspect(fixture(name), WITH_PREVIEW)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let capture = &inspection.capture;
        assert_eq!(capture.make, make, "{name}");
        assert_eq!(capture.model, model, "{name}");
        assert_eq!(capture.orientation, ExifOrientation::Normal, "{name}");
        assert!(capture.capture_time.is_some(), "{name}: {capture:?}");
        assert!(capture.iso.is_some(), "{name}: {capture:?}");
        // The RAFs were shot at DR 100 % set by hand (#174).
        assert_eq!(
            capture.dynamic_range.and_then(|dr| dr.percent()),
            name.ends_with(".raf").then_some(100),
            "{name}"
        );
        let preview = inspection.preview.expect("embedded preview");
        let dimensions = preview.dimensions();
        assert_eq!(
            (dimensions.width(), dimensions.height()),
            expected,
            "{name}"
        );
        assert_eq!(
            preview.rgb8().len(),
            dimensions.pixel_count().expect("count") * 3
        );
    }
}

#[test]
fn inspection_dimensions_match_a_full_decode() {
    for name in [
        "pentax-k10d-iso100.pef",
        "fujifilm-x-pro2-iso500-compressed.raf",
    ] {
        let inspected = RawDecoder
            .inspect(fixture(name), InspectOptions::default())
            .expect("inspect");
        assert!(inspected.preview.is_none(), "not requested");
        let decoded = RawDecoder.decode(fixture(name)).expect("decode");
        assert_eq!(
            inspected.capture.dimensions,
            Some(decoded.metadata().dimensions),
            "{name}"
        );
        assert_eq!(
            inspected.capture.orientation,
            decoded.metadata().orientation
        );
        assert_eq!(inspected.capture.iso, decoded.metadata().iso, "{name}");
        assert!(decoded.metadata().iso.is_some(), "{name} records its ISO");
        assert_eq!(
            inspected.capture.in_camera_aspect,
            decoded.metadata().in_camera_aspect,
            "{name}"
        );
    }
}

#[test]
fn unsupported_and_malformed_files_fail_without_panicking() {
    let directory = std::env::temp_dir().join(format!("raw-loader-inspect-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("directory");
    let jpeg = directory.join("photo.jpg");
    std::fs::write(&jpeg, b"not inspected").expect("write");
    assert!(matches!(
        RawDecoder.inspect(&jpeg, WITH_PREVIEW),
        Err(RawDecodeError::UnsupportedFormat { .. })
    ));
    let truncated = directory.join("truncated.raf");
    let bytes = std::fs::read(fixture("fujifilm-x-pro2-iso500-compressed.raf")).expect("read");
    for length in [4, 100, 4096] {
        std::fs::write(&truncated, &bytes[..length]).expect("write");
        // A header-only file may still yield metadata, but never a preview.
        match RawDecoder.inspect(&truncated, WITH_PREVIEW) {
            Err(_) => {}
            Ok(inspection) => assert!(inspection.preview.is_none(), "{length}"),
        }
    }
    let garbage = directory.join("garbage.pef");
    std::fs::write(&garbage, vec![0x5a; 64 * 1024]).expect("write");
    assert!(RawDecoder.inspect(&garbage, WITH_PREVIEW).is_err());
    assert!(matches!(
        RawDecoder.inspect(directory.join("missing.pef"), WITH_PREVIEW),
        Err(RawDecodeError::Io { .. })
    ));
    let _ = std::fs::remove_dir_all(directory);
}
