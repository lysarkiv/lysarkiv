//! Fixture-backed tests for `.pef` decoding and as-shot development.
//!
//! These tests read the shared RAW fixture at
//! `fixtures/raw/pentax-k10d-iso100.pef` (repo root), resolved relative to
//! this crate's manifest directory since tests run with the crate as their
//! working directory.

use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use raw_loader::{RawDecodeError, RawDecoder, RawDeveloper};

const FIXTURE_SIZE: u64 = 9_561_139;
const FIXTURE_SHA256: &str = "e35ae4154a468be3154f5f462e884ba5941f010d3e8f23d347fbec14809f44d3";
const AS_SHOT_CHECKSUM: u64 = 0x1411_76fb_1d91_cffc;

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef")
}

fn temp_path(case: &str, file_name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "raw-loader-test-{case}-{}-{}",
        std::process::id(),
        file_name
    ))
}

#[test]
fn fixture_has_the_expected_exact_size_and_sha256() {
    let path = fixture_path();
    let bytes = fs::read(&path).expect("fixture reads");
    assert_eq!(bytes.len() as u64, FIXTURE_SIZE);

    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(hex, FIXTURE_SHA256);
}

#[test]
fn decodes_expected_pentax_k10d_metadata() {
    let camera = RawDecoder.decode(fixture_path()).expect("PEF decodes");
    let metadata = camera.metadata();
    assert_eq!(metadata.make, "Pentax");
    assert_eq!(metadata.model, "K10D");
    assert!(metadata.dimensions.width() > 3_000);
    assert!(metadata.dimensions.height() > 2_000);
    assert!(metadata.bits_per_sample > 0);
    assert!(metadata.components_per_pixel > 0);
    assert!(metadata.photometric.contains("Cfa"));
    assert!(metadata.as_shot_white_balance[0].is_finite());
    assert_eq!(metadata.source, fixture_path());
}

#[test]
fn as_shot_development_repeats_the_established_checksum() {
    let camera = RawDecoder.decode(fixture_path()).expect("PEF decodes");
    let first = RawDeveloper.develop_as_shot(&camera).expect("develops");
    let repeated = RawDeveloper.develop_as_shot(&camera).expect("repeats");
    assert_eq!(first, repeated);
    assert_eq!(first.checksum(), repeated.checksum());
    assert_eq!(first.checksum(), AS_SHOT_CHECKSUM);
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
fn malformed_tiny_pef_is_a_distinct_error_from_unsupported_format() {
    let path = temp_path("malformed", "truncated.pef");
    fs::write(&path, b"II").expect("write malformed file");
    let result = RawDecoder.decode(&path);
    fs::remove_file(&path).expect("cleanup");
    assert!(matches!(result, Err(RawDecodeError::Malformed { .. })));
}

#[test]
fn missing_file_is_an_io_error_not_a_decode_error() {
    let path = temp_path("missing", "missing.pef");
    assert!(matches!(
        RawDecoder.decode(&path),
        Err(RawDecodeError::Io { .. })
    ));
}
