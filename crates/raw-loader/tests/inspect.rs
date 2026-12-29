include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::path::{Path, PathBuf};

use raw_loader::{ExifOrientation, InspectOptions, MosaicSource, RawDecodeError, RawDecoder};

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
    require_raw_fixtures!([
        "pentax-k10d-iso100.pef",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "nikon-z-50-iso250-12bit-lossless.nef",
        "nikon-z-50-iso250-14bit-lossless.nef"
    ]);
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
        // The full-size JPEG in the NEF's first SubIFD.
        (
            "nikon-z-50-iso250-12bit-lossless.nef",
            "Nikon",
            "Z 50",
            (5568, 3712),
        ),
        (
            "nikon-z-50-iso250-14bit-lossless.nef",
            "Nikon",
            "Z 50",
            (5568, 3712),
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
    require_raw_fixtures!([
        "pentax-k10d-iso100.pef",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "nikon-z-50-iso250-12bit-lossless.nef"
    ]);
    for name in [
        "pentax-k10d-iso100.pef",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "nikon-z-50-iso250-12bit-lossless.nef",
    ] {
        let inspected = RawDecoder
            .inspect(fixture(name), InspectOptions::default())
            .expect("inspect");
        assert!(inspected.preview.is_none(), "not requested");
        let decoded = RawDecoder.decode(fixture(name)).expect("decode");
        // The developed size, without the margins a file may store (#519).
        let developed = MosaicSource::new(decoded.clone())
            .expect("mosaic")
            .developed_dimensions();
        assert_eq!(inspected.capture.dimensions, Some(developed), "{name}");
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
    require_raw_fixtures!(["fujifilm-x-pro2-iso500-compressed.raf"]);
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

/// The full metadata (#191) of the reviewed fixtures, as exiftool (used as
/// a black box) reports it.
#[test]
fn reviewed_fixtures_report_full_exif_and_the_recipe() {
    require_raw_fixtures!([
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "pentax-k10d-iso100.pef",
        "nikon-z-50-iso250-12bit-lossless.nef",
        "nikon-z-50-iso250-14bit-lossless.nef"
    ]);
    use photo_metadata::{FujifilmRecipe, LensSpecification, NikonPictureControl, labels};

    let details = |name: &str| {
        *RawDecoder
            .inspect(fixture(name), InspectOptions::default())
            .unwrap_or_else(|error| panic!("{name}: {error}"))
            .capture
            .details
    };

    let gfx = details("fujifilm-gfx-50r-iso100-compressed.raf");
    assert_eq!(gfx.camera.serial_number.as_deref(), Some("84055959"));
    assert_eq!(
        gfx.camera.firmware.as_deref(),
        Some("Digital Camera GFX 50R Ver1.00")
    );
    assert_eq!(gfx.camera.lens_make.as_deref(), Some("FUJIFILM"));
    assert_eq!(gfx.camera.lens_model.as_deref(), Some("GF45mmF2.8 R WR"));
    assert_eq!(gfx.camera.lens_serial_number.as_deref(), Some("2456152005"));
    assert_eq!(
        gfx.camera.lens_specification,
        Some(LensSpecification {
            focal_min_mm: 45.0,
            focal_max_mm: 45.0,
            aperture_at_min: Some(2.8),
            aperture_at_max: Some(2.8),
        })
    );
    assert_eq!(gfx.exposure.exposure_bias_ev, Some(0.0));
    assert_eq!(gfx.exposure.metering_mode, Some(5));
    assert_eq!(gfx.exposure.exposure_program, Some(3));
    assert_eq!(gfx.exposure.flash, Some(0));
    assert_eq!(gfx.exposure.white_balance, Some(1));
    assert_eq!(gfx.exposure.light_source, Some(1));
    assert_eq!(gfx.exposure.focal_length_35mm, Some(36));
    assert_eq!(
        gfx.capture.date_time_original.as_deref(),
        Some("2019:01:24 14:03:03")
    );
    assert_eq!(gfx.capture.gps, None);
    let recipe = gfx.fujifilm.clone().expect("GFX recipe");
    assert_eq!(
        recipe,
        FujifilmRecipe {
            film_mode: Some(0),
            saturation: Some(0),
            grain_roughness: Some(0),
            color_chrome: Some(0),
            white_balance: Some(0x100),
            white_balance_shift: Some([40, -20]),
            highlight_tone: Some(0),
            shadow_tone: Some(0),
            sharpness: Some(3),
            noise_reduction: Some(0),
            // 0x100B "n/a": superseded by 0x100E.
            noise_reduction_basic: Some(0x100),
            dynamic_range_setting: Some(1),
            development_dynamic_range: Some(100),
            ..FujifilmRecipe::default()
        }
    );
    assert_eq!(
        labels::film_simulation(&recipe).as_deref(),
        Some("Provia/Standard")
    );
    assert_eq!(labels::white_balance(0x100, None), "Daylight");
    assert_eq!(labels::white_balance_shift([40, -20]), "R +2, B \u{2212}1");
    assert_eq!(labels::dynamic_range(&recipe).as_deref(), Some("DR 100 %"));
    assert_eq!(gfx.embedded.creators, ["DANIEL LAWRENCE LU"]);
    assert_eq!(gfx.embedded.copyright, None);

    let x_pro2 = details("fujifilm-x-pro2-iso500-compressed.raf");
    assert_eq!(x_pro2.camera.serial_number, None);
    assert_eq!(
        x_pro2.camera.firmware.as_deref(),
        Some("Digital Camera X-Pro2 Ver3.11")
    );
    assert_eq!(x_pro2.camera.lens_model.as_deref(), Some("XF50mmF2 R WR"));
    assert_eq!(
        x_pro2.camera.lens_serial_number.as_deref(),
        Some("76A10428")
    );
    assert_eq!(x_pro2.exposure.focal_length_35mm, Some(75));
    assert_eq!(x_pro2.exposure.light_source, Some(0));
    let recipe = x_pro2.fujifilm.clone().expect("X-Pro2 recipe");
    assert_eq!(recipe.film_mode, Some(0));
    assert_eq!(recipe.saturation, Some(0x80));
    assert_eq!(recipe.grain_roughness, Some(32));
    assert_eq!(recipe.grain_size, None);
    assert_eq!(recipe.color_chrome, None);
    assert_eq!(recipe.white_balance, Some(0));
    assert_eq!(recipe.white_balance_shift, Some([0, 0]));
    assert_eq!(labels::color(0x80).as_deref(), Some("+1"));
    assert_eq!(labels::grain(Some(32), None).as_deref(), Some("Weak"));
    assert_eq!(x_pro2.embedded.creators, ["FRANCISCO CRIBARI"]);
    assert_eq!(
        x_pro2.embedded.copyright.as_deref(),
        Some("ALL RIGHTS RESERVED")
    );

    let k10d = details("pentax-k10d-iso100.pef");
    assert_eq!(k10d.camera.firmware.as_deref(), Some("K10D Ver 1.31"));
    assert_eq!(k10d.camera.lens_model, None);
    assert_eq!(k10d.exposure.exposure_bias_ev, Some(0.0));
    assert_eq!(k10d.exposure.metering_mode, Some(5));
    assert_eq!(k10d.exposure.flash, Some(16));
    assert_eq!(k10d.exposure.focal_length_35mm, Some(105));
    assert_eq!(
        k10d.capture.date_time_original.as_deref(),
        Some("2014:08:13 13:01:27")
    );
    assert_eq!(k10d.fujifilm, None);
    assert_eq!(k10d.nikon, None);
    assert!(k10d.embedded.is_empty());
    assert!(k10d.sidecar.is_none());

    for (name, taken) in [
        (
            "nikon-z-50-iso250-12bit-lossless.nef",
            "2019:12:30 12:44:45",
        ),
        (
            "nikon-z-50-iso250-14bit-lossless.nef",
            "2019:12:30 12:46:19",
        ),
    ] {
        let z50 = details(name);
        assert_eq!(z50.camera.serial_number.as_deref(), Some("6013942"));
        assert_eq!(z50.camera.firmware.as_deref(), Some("Ver.01.00"));
        assert_eq!(z50.camera.lens_make.as_deref(), Some("NIKON"));
        assert_eq!(
            z50.camera.lens_model.as_deref(),
            Some("NIKKOR Z DX 16-50mm f/3.5-6.3 VR")
        );
        assert_eq!(z50.camera.lens_serial_number.as_deref(), Some("20040934"));
        assert_eq!(z50.exposure.exposure_bias_ev, Some(0.0));
        assert_eq!(z50.exposure.metering_mode, Some(5));
        assert_eq!(z50.exposure.exposure_program, Some(1));
        assert_eq!(z50.exposure.flash, Some(16));
        assert_eq!(z50.exposure.focal_length_35mm, Some(30));
        assert_eq!(
            z50.capture.date_time_original.as_deref(),
            Some(taken),
            "{name}"
        );
        assert_eq!(z50.fujifilm, None);
        assert_eq!(
            z50.nikon,
            Some(NikonPictureControl {
                name: "AUTO".into(),
                base: Some("AUTO".into()),
            }),
            "{name}"
        );
        assert_eq!(labels::picture_control("AUTO"), "Auto");
    }
}

/// The XF10 is not among the committed fixtures. With
/// `LYSARKIV_PRIVATE_PHOTOS` set to a folder of read-only copies of the owner's
/// photos, every XF10 RAF there is checked for its recipe's shape.
#[test]
fn private_xf10_rafs_report_their_recipe_when_available() {
    let Some(folder) = lysarkiv_env::var_os("LYSARKIV_PRIVATE_PHOTOS") else {
        return;
    };
    let mut checked = 0;
    for entry in std::fs::read_dir(folder).expect("private folder").flatten() {
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("raf"))
        {
            continue;
        }
        let capture = RawDecoder
            .inspect(&path, InspectOptions::default())
            .expect("inspect")
            .capture;
        if capture.model != "XF10" {
            continue;
        }
        let recipe = capture.details.fujifilm.expect("XF10 recipe");
        assert!(recipe.film_mode.is_some(), "{}", path.display());
        assert!(recipe.white_balance_shift.is_some(), "{}", path.display());
        assert_eq!(recipe.grain_roughness, None, "{}", path.display());
        checked += 1;
    }
    assert!(checked > 0, "no XF10 RAF in LYSARKIV_PRIVATE_PHOTOS");
}

/// A decode reads the same capture metadata an inspection does, from the
/// file it already has open, so an export needs no second open.
#[test]
fn a_decode_reads_the_capture_metadata_an_inspection_reads() {
    let names = [
        "pentax-k10d-iso100.pef",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "nikon-z-50-iso250-12bit-lossless.nef",
        "nikon-z-50-iso250-14bit-lossless.nef",
        "canon-eos-5d-iso400.cr2",
        "canon-eos-5d-mark-ii-iso800.cr2",
        "canon-eos-10d.crw",
        "apple-iphone-16-pro-max-proraw.dng",
    ];
    require_raw_fixtures!(names);
    for name in names {
        let inspected = RawDecoder
            .inspect(fixture(name), InspectOptions::default())
            .expect("inspect");
        let decoded = RawDecoder.decode(fixture(name)).expect("decode");
        assert_eq!(decoded.capture(), Some(&inspected.capture), "{name}");
        assert!(decoded.file_unchanged(), "{name}");
    }
}
