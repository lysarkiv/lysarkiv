//! Fixture-backed tests for supported PEF and RAF decoding and development.

use std::fs;
use std::path::{Path, PathBuf};

use image_domain::{Dimensions, WorkingLinearRgb};
use raw_loader::{CameraMetadata, RawDecodeError, RawDecoder, RawDeveloper};
use sha2::{Digest, Sha256};

struct Fixture {
    file_name: &'static str,
    size: u64,
    sha256: &'static str,
    make: &'static str,
    model: &'static str,
    decoded_dimensions: (u32, u32),
    developed_dimensions: (u32, u32),
    photometric: &'static str,
    black_level: &'static str,
    white_level: &'static str,
    white_balance: [f32; 3],
    developed_checksum: u64,
    developed_minimum_bits: [u32; 3],
    developed_maximum_bits: [u32; 3],
    developed_range_bits: [u32; 3],
}

const FIXTURES: [Fixture; 3] = [
    Fixture {
        file_name: "pentax-k10d-iso100.pef",
        size: 9_561_139,
        sha256: "e35ae4154a468be3154f5f462e884ba5941f010d3e8f23d347fbec14809f44d3",
        make: "Pentax",
        model: "K10D",
        decoded_dimensions: (3936, 2624),
        developed_dimensions: (3872, 2592),
        photometric: "Cfa(CFAConfig { cfa: CFA { RGGB }, colors: PlaneColors { [RED, GREEN, BLUE] } })",
        black_level: "RepeatDim: 2:2, cpp: 1, [0.0, 0.0, 0.0, 0.0]",
        white_level: "WhiteLevel([4095])",
        white_balance: [1.6796875, 1.0, 1.1523438],
        developed_checksum: 0x5185_3970_aa73_694f,
        developed_minimum_bits: [0xbd5a_ff56, 0x38c7_7664, 0xbc06_c734],
        developed_maximum_bits: [0x3f9b_cfcd, 0x3f84_11db, 0x3f98_1834],
        developed_range_bits: [0x3fa2_a7c8, 0x3f84_0ebd, 0x3f99_25c2],
    },
    Fixture {
        file_name: "fujifilm-x-pro2-iso500-compressed.raf",
        size: 26_801_696,
        sha256: "9502fddca2d32341999e52c9aa7f5f47b32a03468b26b8fe54880c72a496cf5a",
        make: "Fujifilm",
        model: "X-Pro2",
        decoded_dimensions: (6048, 4038),
        developed_dimensions: (5920, 4038),
        photometric: "Cfa(CFAConfig { cfa: CFA { GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG }, colors: PlaneColors { [RED, GREEN, BLUE] } })",
        black_level: "RepeatDim: 6:6, cpp: 1, [1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0]",
        white_level: "WhiteLevel([16383])",
        white_balance: [1.8245033, 1.0, 2.2251656],
        developed_checksum: 0x7019_33d5_a11a_694e,
        developed_minimum_bits: [0xbd9a_5ecd, 0xbd66_6593, 0xbed2_c85a],
        developed_maximum_bits: [0x3f0d_4bdf, 0x3fc2_d67e, 0x3f0c_a76a],
        developed_range_bits: [0x3f20_97b9, 0x3fca_09ab, 0x3f76_0b97],
    },
    Fixture {
        file_name: "fujifilm-gfx-50r-iso100-compressed.raf",
        size: 52_148_704,
        sha256: "35109fc20a849026c43c47674902431ef5a2d54b09b616995263dc75df17912f",
        make: "Fujifilm",
        model: "GFX 50R",
        decoded_dimensions: (9216, 6210),
        developed_dimensions: (8256, 6192),
        photometric: "Cfa(CFAConfig { cfa: CFA { RGGB }, colors: PlaneColors { [RED, GREEN, BLUE] } })",
        black_level: "RepeatDim: 2:2, cpp: 1, [65.0, 65.0, 65.0, 65.0]",
        white_level: "WhiteLevel([16383])",
        white_balance: [1.6357616, 1.0, 1.718543],
        developed_checksum: 0x1628_223c_0413_6801,
        developed_minimum_bits: [0xbe79_d4be, 0xbd91_31d0, 0xbdeb_5b1a],
        developed_maximum_bits: [0x4004_3d93, 0x3f93_3f95, 0x4018_855a],
        developed_range_bits: [0x4013_dadf, 0x3f9c_52b2, 0x401f_e033],
    },
];

fn fixture_path(fixture: &Fixture) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw")
        .join(fixture.file_name)
}

fn temp_path(case: &str, file_name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "raw-loader-test-{case}-{}-{}",
        std::process::id(),
        file_name
    ))
}

#[test]
fn reviewed_fixtures_match_exact_bytes_metadata_and_development_references() {
    for fixture in &FIXTURES {
        let path = fixture_path(fixture);
        let bytes = fs::read(&path).expect("fixture reads");
        assert_eq!(
            bytes.len() as u64,
            fixture.size,
            "{} size",
            fixture.file_name
        );

        let digest = Sha256::digest(&bytes);
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, fixture.sha256, "{} SHA-256", fixture.file_name);
        drop(bytes);

        let camera = RawDecoder.decode(&path).expect("reviewed RAW decodes");
        assert_metadata(camera.metadata(), fixture, &path);
        let developed = RawDeveloper
            .develop_as_shot(&camera)
            .expect("reviewed RAW develops");
        assert_eq!(
            developed.dimensions(),
            Dimensions::new(
                fixture.developed_dimensions.0,
                fixture.developed_dimensions.1
            )
            .expect("fixture dimensions"),
            "{} developed dimensions",
            fixture.file_name
        );
        let checksum = developed.checksum();
        let (minimum, maximum) = channel_extrema(&developed);
        let range = std::array::from_fn(|channel| maximum[channel] - minimum[channel]);
        assert_eq!(
            checksum, fixture.developed_checksum,
            "{} developed checksum",
            fixture.file_name
        );
        assert_eq!(
            minimum.map(f32::to_bits),
            fixture.developed_minimum_bits,
            "{} developed channel minima",
            fixture.file_name
        );
        assert_eq!(
            maximum.map(f32::to_bits),
            fixture.developed_maximum_bits,
            "{} developed channel maxima",
            fixture.file_name
        );
        assert!(
            maximum.into_iter().any(|value| value > 1.0),
            "{} retains no recoverable highlight headroom",
            fixture.file_name
        );
        assert_eq!(
            range.map(f32::to_bits),
            fixture.developed_range_bits,
            "{} developed channel ranges",
            fixture.file_name
        );
        drop(developed);

        let repeated = RawDeveloper
            .develop_as_shot(&camera)
            .expect("reviewed RAW development repeats");
        assert_eq!(
            repeated.checksum(),
            checksum,
            "{} development repeatability",
            fixture.file_name
        );
    }
}

fn channel_extrema(image: &WorkingLinearRgb) -> ([f32; 3], [f32; 3]) {
    image.pixels().iter().fold(
        ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]),
        |(mut minimum, mut maximum), pixel| {
            for channel in 0..3 {
                minimum[channel] = minimum[channel].min(pixel[channel]);
                maximum[channel] = maximum[channel].max(pixel[channel]);
            }
            (minimum, maximum)
        },
    )
}

fn assert_metadata(metadata: &CameraMetadata, fixture: &Fixture, path: &Path) {
    assert_eq!(metadata.make, fixture.make, "{} make", fixture.file_name);
    assert_eq!(metadata.model, fixture.model, "{} model", fixture.file_name);
    assert_eq!(
        metadata.dimensions,
        Dimensions::new(fixture.decoded_dimensions.0, fixture.decoded_dimensions.1)
            .expect("fixture dimensions"),
        "{} decoded dimensions",
        fixture.file_name
    );
    assert_eq!(metadata.bits_per_sample, 16, "{} bits", fixture.file_name);
    assert_eq!(
        metadata.components_per_pixel, 1,
        "{} components",
        fixture.file_name
    );
    assert_eq!(
        metadata.photometric, fixture.photometric,
        "{} photometric",
        fixture.file_name
    );
    assert_eq!(
        metadata.black_level, fixture.black_level,
        "{} black level",
        fixture.file_name
    );
    assert_eq!(
        metadata.white_level, fixture.white_level,
        "{} white level",
        fixture.file_name
    );
    assert_eq!(
        metadata.as_shot_white_balance[..3],
        fixture.white_balance,
        "{} white balance",
        fixture.file_name
    );
    assert!(
        metadata.as_shot_white_balance[3].is_nan(),
        "{} fourth white-balance component",
        fixture.file_name
    );
    assert_eq!(metadata.source, path, "{} source", fixture.file_name);
}

#[test]
fn unsupported_extension_is_rejected_before_reading_content() {
    let path = temp_path("unsupported", "not-raw.txt");
    fs::write(&path, b"not a raw file").expect("write unsupported file");
    let result = RawDecoder.decode(&path);
    fs::remove_file(&path).expect("cleanup");
    assert!(matches!(
        result,
        Err(RawDecodeError::UnsupportedFormat { .. })
    ));
}

#[test]
fn malformed_supported_raws_are_distinct_from_unsupported_formats() {
    for file_name in ["truncated.pef", "truncated.raf"] {
        let path = temp_path("malformed", file_name);
        fs::write(&path, b"II").expect("write malformed file");
        let result = RawDecoder.decode(&path);
        fs::remove_file(&path).expect("cleanup");
        assert!(matches!(result, Err(RawDecodeError::Malformed { .. })));
    }
}

#[test]
fn supported_extensions_are_case_insensitive() {
    for file_name in ["truncated.PEF", "truncated.RAF"] {
        let path = temp_path("case-insensitive", file_name);
        fs::write(&path, b"II").expect("write malformed file");
        let result = RawDecoder.decode(&path);
        fs::remove_file(&path).expect("cleanup");
        assert!(matches!(result, Err(RawDecodeError::Malformed { .. })));
    }
}

#[test]
fn missing_file_is_an_io_error_not_a_decode_error() {
    for file_name in ["missing.pef", "missing.raf"] {
        let path = temp_path("missing", file_name);
        assert!(matches!(
            RawDecoder.decode(&path),
            Err(RawDecodeError::Io { .. })
        ));
    }
}
