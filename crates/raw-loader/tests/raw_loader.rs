//! Fixture-backed tests for RAW decoding and development: the reviewed
//! (validated) NEF, PEF and RAF fixtures, and the refusals that make a file
//! unsupported rather than broken (#275).

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use image_domain::{Dimensions, ProcessVersion, WorkingLinearRgb};
use raw_loader::{
    AsShotDynamicRange, BaselineExposure, CameraMetadata, ChromaticCorrection, DevelopOptions,
    DynamicRangeMode, ExifOrientation, HIGHLIGHT_ROLLOFF_START, InspectOptions, MosaicSource,
    PixelRect, RawDecodeError, RawDecoder, RawDeveloper, SupportTier,
};
use sha2::{Digest, Sha256};

struct Fixture {
    file_name: &'static str,
    size: u64,
    sha256: &'static str,
    make: &'static str,
    model: &'static str,
    decoded_dimensions: (u32, u32),
    developed_dimensions: (u32, u32),
    /// Sensor coordinate of developed pixel (0, 0).
    developed_origin: (usize, usize),
    /// The recorded in-camera aspect ratio, width:height.
    in_camera_aspect: Option<(u16, u16)>,
    /// The recorded dynamic range setting, as a percentage set by hand.
    dynamic_range: Option<u16>,
    photometric: &'static str,
    black_level: &'static str,
    white_level: &'static str,
    white_balance: [f32; 3],
    developed_checksum: u64,
    developed_minimum_bits: [u32; 3],
    developed_maximum_bits: [u32; 3],
    developed_range_bits: [u32; 3],
}

const FIXTURES: [Fixture; 7] = [
    Fixture {
        file_name: "pentax-k10d-iso100.pef",
        size: 9_561_139,
        sha256: "e35ae4154a468be3154f5f462e884ba5941f010d3e8f23d347fbec14809f44d3",
        make: "Pentax",
        model: "K10D",
        decoded_dimensions: (3936, 2624),
        developed_dimensions: (3872, 2592),
        developed_origin: (8, 8),
        in_camera_aspect: None,
        dynamic_range: None,
        photometric: "Cfa(CFAConfig { cfa: CFA { RGGB }, colors: PlaneColors { [RED, GREEN, BLUE] } })",
        black_level: "RepeatDim: 2:2, cpp: 1, [0.0, 0.0, 0.0, 0.0]",
        white_level: "WhiteLevel([4095])",
        white_balance: [1.6796875, 1.0, 1.1523438],
        developed_checksum: 0x3a98_ecac_ccbb_bccc,
        developed_minimum_bits: [0xbd5a_ff56, 0x38c7_7664, 0xbc06_c734],
        developed_maximum_bits: [0x3f93_2bcb, 0x3f95_255e, 0x3f93_fb7b],
        developed_range_bits: [0x3f9a_03c6, 0x3f95_2240, 0x3f95_0909],
    },
    Fixture {
        file_name: "fujifilm-x-pro2-iso500-compressed.raf",
        size: 26_801_696,
        sha256: "9502fddca2d32341999e52c9aa7f5f47b32a03468b26b8fe54880c72a496cf5a",
        make: "Fujifilm",
        model: "X-Pro2",
        decoded_dimensions: (6048, 4038),
        // The RAF's recorded crop (RawImageCropTopLeft 21 16,
        // RawImageCroppedSize 4000x6000), not rawler's 5920x4038 active area
        // with its unexposed rows.
        developed_dimensions: (6000, 4000),
        // The developed references are process 3 (residual X-Trans demosaic);
        // process 2 is pinned in `earlier_processes_keep_their_development`.
        developed_origin: (16, 21),
        in_camera_aspect: Some((3, 2)),
        dynamic_range: Some(100),
        photometric: "Cfa(CFAConfig { cfa: CFA { GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG }, colors: PlaneColors { [RED, GREEN, BLUE] } })",
        black_level: "RepeatDim: 6:6, cpp: 1, [1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0, 1022.0]",
        white_level: "WhiteLevel([16383])",
        white_balance: [1.8245033, 1.0, 2.2251656],
        developed_checksum: 0x8831_a71f_3749_e65d,
        developed_minimum_bits: [0xbd43_8322, 0x3b44_3654, 0xbe8e_6a01],
        developed_maximum_bits: [0x3f22_ae0b, 0x3fba_2679, 0x3f26_1aa2],
        developed_range_bits: [0x3f2e_e63d, 0x3fb9_c45e, 0x3f6d_4fa2],
    },
    Fixture {
        file_name: "fujifilm-gfx-50r-iso100-compressed.raf",
        size: 52_148_704,
        sha256: "35109fc20a849026c43c47674902431ef5a2d54b09b616995263dc75df17912f",
        make: "Fujifilm",
        model: "GFX 50R",
        decoded_dimensions: (9216, 6210),
        developed_dimensions: (8256, 6192),
        developed_origin: (12, 8),
        in_camera_aspect: Some((4, 3)),
        dynamic_range: Some(100),
        photometric: "Cfa(CFAConfig { cfa: CFA { RGGB }, colors: PlaneColors { [RED, GREEN, BLUE] } })",
        black_level: "RepeatDim: 2:2, cpp: 1, [65.0, 65.0, 65.0, 65.0]",
        white_level: "WhiteLevel([16383])",
        white_balance: [1.6357616, 1.0, 1.718543],
        developed_checksum: 0x1b76_efc6_e88a_8d1b,
        developed_minimum_bits: [0xbe79_d4be, 0xbd91_31d0, 0xbdeb_5b1a],
        developed_maximum_bits: [0x4004_3d93, 0x3ffd_f3a6, 0x400f_670f],
        developed_range_bits: [0x4013_dadf, 0x4003_8362, 0x4016_c1e8],
    },
    Fixture {
        file_name: "nikon-z-50-iso250-12bit-lossless.nef",
        size: 26_472_394,
        sha256: "b25081cf9adcd51fec020b6d227ff094bc0327cbd26d76bad7e1dee3fb4c034a",
        make: "Nikon",
        model: "Z 50",
        decoded_dimensions: (5600, 3728),
        // The maker note's CropArea (16 8 5568 3712), the image area of the
        // camera's JPEG.
        developed_dimensions: (5568, 3712),
        developed_origin: (16, 8),
        in_camera_aspect: Some((3, 2)),
        dynamic_range: None,
        photometric: "Cfa(CFAConfig { cfa: CFA { RGGB }, colors: PlaneColors { [RED, GREEN, BLUE] } })",
        black_level: "RepeatDim: 2:2, cpp: 1, [252.0, 252.0, 252.0, 252.0]",
        white_level: "WhiteLevel([3880])",
        white_balance: [1.859375, 1.0, 1.5644531],
        developed_checksum: 0x8f04_d091_7f84_2801,
        developed_minimum_bits: [0xbdb2_2eb6, 0xbd5b_c188, 0xbcfd_3124],
        developed_maximum_bits: [0x4011_7bd0, 0x401d_b8eb, 0x4013_8a42],
        developed_range_bits: [0x4017_0d46, 0x4021_27f1, 0x4015_84a4],
    },
    Fixture {
        file_name: "nikon-z-50-iso250-14bit-lossless.nef",
        size: 31_261_568,
        sha256: "5e93735923229117abee2779d81f114f180f361e8ae553c9dd9bdaaedb0d9e02",
        make: "Nikon",
        model: "Z 50",
        decoded_dimensions: (5600, 3728),
        developed_dimensions: (5568, 3712),
        developed_origin: (16, 8),
        in_camera_aspect: Some((3, 2)),
        dynamic_range: None,
        photometric: "Cfa(CFAConfig { cfa: CFA { RGGB }, colors: PlaneColors { [RED, GREEN, BLUE] } })",
        black_level: "RepeatDim: 2:2, cpp: 1, [1008.0, 1008.0, 1008.0, 1008.0]",
        white_level: "WhiteLevel([15520])",
        white_balance: [1.921875, 1.0, 1.4882813],
        developed_checksum: 0x3ec5_fa87_ae43_457d,
        developed_minimum_bits: [0xbe3e_8e29, 0x39a8_0518, 0xbdc7_5f78],
        developed_maximum_bits: [0x4017_b1d3, 0x401d_0901, 0x4007_229b],
        developed_range_bits: [0x4023_9ab6, 0x401d_03c1, 0x400d_5d97],
    },
    Fixture {
        file_name: "canon-eos-5d-mark-ii-iso800.cr2",
        size: 27_110_065,
        sha256: "12b3ad6aed9fbcd19ba3bfffcd0769aa5a041d610205eee840bf4b2c420dffae",
        make: "Canon",
        model: "EOS 5D Mark II",
        decoded_dimensions: (5792, 3804),
        // The CR2's sensor crop, the image area of the camera's JPEG.
        developed_dimensions: (5616, 3744),
        developed_origin: (168, 56),
        in_camera_aspect: None,
        dynamic_range: None,
        photometric: "Cfa(CFAConfig { cfa: CFA { GBRG }, colors: PlaneColors { [RED, GREEN, BLUE] } })",
        black_level: "RepeatDim: 2:2, cpp: 1, [1024.0, 1024.0, 1023.0, 1023.0]",
        white_level: "WhiteLevel([15312])",
        white_balance: [1.96875, 1.0, 2.2802734],
        developed_checksum: 0x2b1c_fc6b_f8af_3da4,
        developed_minimum_bits: [0xbe74_ddc4, 0xbcae_cf0c, 0xbde9_32ac],
        developed_maximum_bits: [0x4046_2fc8, 0x401e_0164, 0x3f69_98a3],
        developed_range_bits: [0x4055_7da4, 0x401f_5f02, 0x3f83_5f7c],
    },
    Fixture {
        file_name: "canon-eos-5d-iso400.cr2",
        size: 12_841_893,
        sha256: "b30089172973388d03e192a14a63f750e22914dfc01db5713b6b3bce3c9baeee",
        make: "Canon",
        model: "EOS 5D",
        decoded_dimensions: (4476, 2954),
        developed_dimensions: (4368, 2912),
        developed_origin: (100, 39),
        in_camera_aspect: None,
        dynamic_range: None,
        photometric: "Cfa(CFAConfig { cfa: CFA { RGGB }, colors: PlaneColors { [RED, GREEN, BLUE] } })",
        black_level: "RepeatDim: 2:2, cpp: 1, [128.0, 128.0, 128.0, 128.0]",
        white_level: "WhiteLevel([3692])",
        white_balance: [2.1074219, 1.0, 1.3496094],
        developed_checksum: 0xd2f8_fce7_0f54_71cf,
        developed_minimum_bits: [0xbd6e_1eb2, 0xbb17_68a7, 0xbcbc_21b8],
        developed_maximum_bits: [0x3f85_98aa, 0x3f8b_ee93, 0x3f8a_fe8d],
        developed_range_bits: [0x3f8d_09a0, 0x3f8c_3a47, 0x3f8d_ef14],
    },
];

/// The heaviest tests here each use 2.5–5 GB in a release build; together
/// with eight test threads they reached 12 GB, enough to swap a 16 GB
/// laptop (#338). They take this lock to run one at a time; the rest still
/// run beside them.
static HEAVY: Mutex<()> = Mutex::new(());

fn one_heavy_test_at_a_time() -> MutexGuard<'static, ()> {
    HEAVY.lock().unwrap_or_else(PoisonError::into_inner)
}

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
    require_raw_fixtures!(FIXTURES.iter().map(|fixture| fixture.file_name));
    let _heavy = one_heavy_test_at_a_time();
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
        // The references are process 4; `process_five_corrects_embedded_vignetting`
        // pins what process 5 adds.
        let developed = RawDeveloper
            .develop_for_process(&camera, ProcessVersion::V4)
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
        assert_edges_are_exposed(&developed, fixture.file_name);
        let aspect_crop = camera
            .in_camera_aspect_crop()
            .expect("reviewed RAW has a mosaic");
        assert_eq!(
            aspect_crop,
            fixture.in_camera_aspect.map(|_| PixelRect::new(
                0,
                0,
                fixture.developed_dimensions.0,
                fixture.developed_dimensions.1
            )),
            "{} in-camera aspect crop (the fixtures' aspect matches their frame)",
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
            .develop_for_process(&camera, ProcessVersion::V4)
            .expect("reviewed RAW development repeats");
        assert_eq!(
            repeated.checksum(),
            checksum,
            "{} development repeatability",
            fixture.file_name
        );
    }
}

/// Process 2 keeps its pinned development: process 3 changes only the X-Trans
/// demosaic, so a process 2 X-Pro2 develop is the earlier reference and a
/// Bayer develop is the same under both.
#[test]
fn earlier_processes_keep_their_development() {
    require_raw_fixtures!([FIXTURES[0].file_name, FIXTURES[1].file_name]);
    let x_pro2 = &FIXTURES[1];
    let camera = RawDecoder
        .decode(fixture_path(x_pro2))
        .expect("reviewed RAW decodes");
    let developed = RawDeveloper
        .develop_for_process(&camera, ProcessVersion::V2)
        .expect("reviewed RAW develops");
    assert_eq!(
        developed.checksum(),
        0x38db_fa6d_9d98_c5be,
        "X-Pro2 process 2"
    );
    let three = RawDeveloper
        .develop_for_process(&camera, ProcessVersion::V3)
        .expect("reviewed RAW develops");
    assert_ne!(three.checksum(), developed.checksum(), "X-Pro2 process 3");
    assert_eq!(
        three.checksum(),
        x_pro2.developed_checksum,
        "X-Pro2 process 3"
    );

    let k10d = &FIXTURES[0];
    let camera = RawDecoder
        .decode(fixture_path(k10d))
        .expect("reviewed RAW decodes");
    for process in [ProcessVersion::V2, ProcessVersion::V3, ProcessVersion::V4] {
        let developed = RawDeveloper
            .develop_for_process(&camera, process)
            .expect("reviewed RAW develops");
        assert_eq!(
            developed.checksum(),
            k10d.developed_checksum,
            "K10D {process}"
        );
    }
}

/// Process 5 scales process 4's development by the embedded vignetting
/// gain: 1 at the centre, `100 / v` at the corner for the profile's last
/// illumination `v`. Files without a profile develop exactly as process 4.
#[test]
fn process_five_corrects_embedded_vignetting() {
    require_raw_fixtures!(FIXTURES[..5].iter().map(|fixture| fixture.file_name));
    let _heavy = one_heavy_test_at_a_time();
    // (fixture, profile samples, first and last illumination, process 5 checksum)
    let cases = [
        (&FIXTURES[0], None, 0x3a98_ecac_ccbb_bccc),
        (
            &FIXTURES[1],
            Some((11, 100.0, 55.29)),
            0xbb4e_9a19_cc92_a5ac,
        ),
        (
            &FIXTURES[2],
            Some((8, 97.663, 84.768)),
            0xfb68_4fe8_a5c2_7bda,
        ),
        (&FIXTURES[3], None, 0x8f04_d091_7f84_2801),
        (&FIXTURES[4], None, 0x3ec5_fa87_ae43_457d),
    ];
    for (fixture, profile, checksum) in cases {
        let camera = RawDecoder
            .decode(fixture_path(fixture))
            .expect("reviewed RAW decodes");
        let lens = &camera.metadata().embedded_lens;
        let four = RawDeveloper
            .develop_for_process(&camera, ProcessVersion::V4)
            .expect("reviewed RAW develops");
        let five = RawDeveloper
            .develop_for_process(&camera, ProcessVersion::V5)
            .expect("reviewed RAW develops");
        eprintln!(
            "{} {:#x} {:?}",
            fixture.file_name,
            five.checksum(),
            lens.vignetting
        );
        assert_eq!(five.checksum(), checksum, "{} process 5", fixture.file_name);
        let Some((samples, first, last)) = profile else {
            assert_eq!(lens.vignetting, None, "{}", fixture.file_name);
            assert_eq!(lens.distortion, None, "{}", fixture.file_name);
            assert_eq!(
                four.checksum(),
                five.checksum(),
                "{} process 4",
                fixture.file_name
            );
            continue;
        };
        let vignetting = lens.vignetting.as_ref().expect("RAF vignetting profile");
        assert_eq!(vignetting.radii().len(), samples, "{}", fixture.file_name);
        let values = vignetting.values();
        assert!(
            (values[0] - first).abs() < 0.005,
            "{} {values:?}",
            fixture.file_name
        );
        assert!(
            (values[samples - 1] - last).abs() < 0.005,
            "{} {values:?}",
            fixture.file_name
        );
        let (width, height) = fixture.developed_dimensions;
        let half_diagonal = 0.5 * f64::from(width).hypot(f64::from(height));
        assert!(
            (vignetting.reference_radius() / half_diagonal - 1.0).abs() < 0.001,
            "{} reference radius {} against half-diagonal {half_diagonal}",
            fixture.file_name,
            vignetting.reference_radius()
        );
        assert!(lens.distortion.is_some(), "{}", fixture.file_name);
        let ratio = |x: u32, y: u32| {
            let index = (y * width + x) as usize;
            let (a, b) = (four.pixels()[index][1], five.pixels()[index][1]);
            f64::from(b) / f64::from(a)
        };
        let centre = ratio(width / 2, height / 2);
        assert!(
            (centre - 1.0).abs() < 1e-3,
            "{} centre {centre}",
            fixture.file_name
        );
        let corner = ratio(0, 0);
        let expected = 100.0 / last;
        assert!(
            (corner / expected - 1.0).abs() < 1e-3,
            "{} corner gain {corner}, expected {expected}",
            fixture.file_name
        );
    }
}

/// Process 7 corrects the embedded distortion in framing, not in the
/// develop: its pixels are process 6's, and the source reports the warp
/// (the displacement at the frame's corner, as a fraction of the radius).
/// The PEF has no profile, so it gets none; the NEFs' is Nikon's recorded
/// polynomial (#274).
#[test]
fn process_seven_frames_with_the_embedded_distortion() {
    require_raw_fixtures!(FIXTURES[..5].iter().map(|fixture| fixture.file_name));
    let _heavy = one_heavy_test_at_a_time();
    let cases = [
        (&FIXTURES[0], None),
        (&FIXTURES[1], Some(0.009_76)),
        (&FIXTURES[2], Some(-0.033_04)),
        (&FIXTURES[3], Some(-0.015_33)),
        (&FIXTURES[4], Some(-0.015_02)),
    ];
    for (fixture, corner) in cases {
        let camera = RawDecoder
            .decode(fixture_path(fixture))
            .expect("reviewed RAW decodes");
        let six = RawDeveloper
            .develop_for_process(&camera, ProcessVersion::V6)
            .expect("reviewed RAW develops");
        let seven = RawDeveloper
            .develop_for_process(&camera, ProcessVersion::V7)
            .expect("reviewed RAW develops");
        assert_eq!(six.checksum(), seven.checksum(), "{}", fixture.file_name);
        for process in ProcessVersion::ALL {
            let source = MosaicSource::for_process(camera.clone(), process)
                .expect("reviewed RAW is a supported mosaic");
            let lens = source.lens_distortion();
            if process < ProcessVersion::V7 || corner.is_none() {
                assert_eq!(lens, None, "{} {process}", fixture.file_name);
                continue;
            }
            let lens = lens.expect("a distortion profile");
            let at_corner = lens.displacement(1.0);
            let expected = corner.expect("corner");
            assert!(
                (at_corner - expected).abs() < 3e-4,
                "{} corner displacement {at_corner}, expected {expected}",
                fixture.file_name
            );
            // Barrel distortion is corrected by enlarging, pincushion by
            // shrinking, to just fill the frame (as the camera's JPEG does).
            assert_eq!(lens.scale() > 1.0, expected < 0.0, "{}", fixture.file_name);
            if fixture.file_name.ends_with(".nef") {
                // The camera's own framing, 1 / (1 + q), not the fill scale.
                let polynomial = source
                    .metadata()
                    .embedded_lens
                    .distortion_polynomial
                    .expect("a recorded polynomial");
                assert_eq!(lens.scale(), polynomial.scale(), "{}", fixture.file_name);
                assert!(lens.scale() < 1.006, "{}", fixture.file_name);
            }
        }
    }
}

/// Process 12 corrects the embedded lateral chromatic aberration on the
/// mosaic (#167). The PEF and NEFs have no profile and develop as process 11; the
/// RAFs' red and blue samples move, green's do not, and with the correction
/// off (Profile corrections off) they develop as process 11 too.
#[test]
fn process_twelve_corrects_the_embedded_lateral_chromatic_aberration() {
    require_raw_fixtures!(FIXTURES[..5].iter().map(|fixture| fixture.file_name));
    let _heavy = one_heavy_test_at_a_time();
    // (fixture, profile samples, red and blue at the last radius, the
    // process 12 checksum)
    let cases = [
        (&FIXTURES[0], None),
        (
            &FIXTURES[1],
            Some((10, 6.1e-5, 3.0e-5, 0x560c_ab3f_c59c_7ef9)),
        ),
        (
            &FIXTURES[2],
            Some((8, 6.10e-5, 9.16e-5, 0x8d25_147d_e8c2_f15b)),
        ),
        (&FIXTURES[3], None),
        (&FIXTURES[4], None),
    ];
    for (fixture, profile) in cases {
        let camera = RawDecoder
            .decode(fixture_path(fixture))
            .expect("reviewed RAW decodes");
        let lens = &camera.metadata().embedded_lens;
        let eleven = RawDeveloper
            .develop_for_process(&camera, ProcessVersion::V11)
            .expect("reviewed RAW develops");
        let twelve = RawDeveloper
            .develop_for_process(&camera, ProcessVersion::V12)
            .expect("reviewed RAW develops");
        let off = RawDeveloper
            .develop_as_shot_with_options(
                &camera,
                DevelopOptions {
                    chromatic: ChromaticCorrection::Off,
                    ..DevelopOptions::for_process(ProcessVersion::V12)
                },
            )
            .expect("reviewed RAW develops");
        assert_eq!(off.checksum(), eleven.checksum(), "{}", fixture.file_name);
        let source = MosaicSource::for_process(camera.clone(), ProcessVersion::V12)
            .expect("reviewed RAW is a supported mosaic");
        assert_eq!(
            source.corrects_chromatic_aberration(),
            profile.is_some(),
            "{}",
            fixture.file_name
        );
        assert_eq!(source.has_chromatic_profile(), profile.is_some());
        assert!(source.develops_as(DevelopOptions::for_process(ProcessVersion::V12)));
        let Some((samples, red, blue, checksum)) = profile else {
            assert_eq!(lens.chromatic, None, "{}", fixture.file_name);
            assert_eq!(
                twelve.checksum(),
                eleven.checksum(),
                "{}",
                fixture.file_name
            );
            // Without a profile the correction changes nothing, so a source
            // opened either way develops as both.
            assert!(source.develops_as(DevelopOptions {
                chromatic: ChromaticCorrection::Off,
                ..DevelopOptions::for_process(ProcessVersion::V12)
            }));
            continue;
        };
        assert!(!source.develops_as(DevelopOptions {
            chromatic: ChromaticCorrection::Off,
            ..DevelopOptions::for_process(ProcessVersion::V12)
        }));
        let chromatic = lens.chromatic.as_ref().expect("RAF chromatic profile");
        assert_eq!(chromatic.radii().len(), samples, "{}", fixture.file_name);
        assert!(
            (chromatic.red()[samples - 1] - red).abs() < 1e-6,
            "{chromatic:?}"
        );
        assert!(
            (chromatic.blue()[samples - 1] - blue).abs() < 1e-6,
            "{chromatic:?}"
        );
        assert_ne!(
            twelve.checksum(),
            eleven.checksum(),
            "{}",
            fixture.file_name
        );
        assert_eq!(twelve.checksum(), checksum, "{}", fixture.file_name);

        // Only red and blue samples change.
        let before = camera.cfa_mosaic().expect("mosaic");
        let after = source.camera().cfa_mosaic().expect("mosaic");
        let (mut changed, mut red_or_blue) = (0_usize, 0_usize);
        for y in 0..before.height() {
            for x in 0..before.width() {
                let index = y * before.width() + x;
                let (a, b) = (before.samples()[index], after.samples()[index]);
                if before.color_at(x, y) == 1 {
                    assert_eq!(a, b, "{} green at ({x}, {y})", fixture.file_name);
                } else {
                    red_or_blue += 1;
                    changed += usize::from(a != b);
                }
            }
        }
        eprintln!(
            "{} {:#x}: {changed} of {red_or_blue} red and blue samples change",
            fixture.file_name,
            twelve.checksum()
        );
        assert!(changed > 0, "{}", fixture.file_name);
        // The retained, corrected frame develops as process 12 whatever the
        // options, so the correction is never applied twice.
        assert!(source.camera().is_chromatic_corrected());
        let again = RawDeveloper
            .develop_for_process(source.camera(), ProcessVersion::V12)
            .expect("reviewed RAW develops");
        assert_eq!(again.checksum(), twelve.checksum(), "{}", fixture.file_name);
    }
}

/// Process 8 compensates the camera's dynamic range setting (#174). The
/// reviewed fixtures were shot at DR 100 %, so their process 8 develop is
/// process 7's, bit for bit. A copy of the X-Pro2 RAF whose maker notes
/// record DR 200 % develops as the original under process 7 and with the
/// one-stop baseline and its highlight roll-off under process 8: exactly
/// the baseline applied to process 7's pixels.
#[test]
fn process_eight_compensates_the_recorded_dynamic_range() {
    require_raw_fixtures!(FIXTURES.iter().map(|fixture| fixture.file_name));
    let _heavy = one_heavy_test_at_a_time();
    for fixture in &FIXTURES {
        let camera = RawDecoder
            .decode(fixture_path(fixture))
            .expect("reviewed RAW decodes");
        let seven = RawDeveloper
            .develop_for_process(&camera, ProcessVersion::V7)
            .expect("reviewed RAW develops");
        let eight = RawDeveloper
            .develop_for_process(&camera, ProcessVersion::V8)
            .expect("reviewed RAW develops");
        assert_eq!(seven.checksum(), eight.checksum(), "{}", fixture.file_name);
        let source = MosaicSource::for_process(camera, ProcessVersion::V8)
            .expect("reviewed RAW is a supported mosaic");
        assert_eq!(source.baseline_exposure(), None, "{}", fixture.file_name);
    }

    let x_pro2 = &FIXTURES[1];
    let mut bytes = fs::read(fixture_path(x_pro2)).expect("read fixture");
    let original = RawDecoder
        .decode(fixture_path(x_pro2))
        .expect("reviewed RAW decodes");
    raw_loader::set_development_dynamic_range(&mut bytes, 200).expect("maker notes");
    let path = temp_path("dr200", x_pro2.file_name);
    fs::write(&path, &bytes).expect("write DR 200 % copy");
    let camera = RawDecoder.decode(&path).expect("DR 200 % copy decodes");
    fs::remove_file(&path).expect("remove DR 200 % copy");
    assert_eq!(
        camera.metadata().dynamic_range,
        Some(AsShotDynamicRange {
            mode: DynamicRangeMode::Manual,
            development: Some(200),
            auto: None,
        })
    );
    let seven = RawDeveloper
        .develop_for_process(&camera, ProcessVersion::V7)
        .expect("copy develops");
    let original_seven = RawDeveloper
        .develop_for_process(&original, ProcessVersion::V7)
        .expect("reviewed RAW develops");
    assert_eq!(seven.checksum(), original_seven.checksum(), "process 7");
    let eight = RawDeveloper
        .develop_for_process(&camera, ProcessVersion::V8)
        .expect("copy develops");
    let baseline = BaselineExposure::new(1).expect("one stop");
    let mut rolled_off = 0;
    for (index, (&before, &after)) in seven.pixels().iter().zip(eight.pixels()).enumerate() {
        assert_eq!(after, baseline.apply_pixel(before), "pixel {index}");
        rolled_off += usize::from(after != before.map(|channel| channel * 2.0));
    }
    assert!(rolled_off > 0, "some highlights are rolled off");
    for process in ProcessVersion::ALL {
        let source =
            MosaicSource::for_process(camera.clone(), process).expect("copy is a supported mosaic");
        assert_eq!(
            source.baseline_exposure().map(BaselineExposure::stops),
            (process >= ProcessVersion::V8).then_some(1),
            "{process}"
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

/// Every outermost developed row and column carries image, not the unexposed
/// border some sensors decode with: its mean green is at least a tenth of the
/// frame's, or (where the scene itself is dark, as at the foot of the Z 50
/// fixtures) at least half that of the line 16 pixels in.
fn assert_edges_are_exposed(image: &WorkingLinearRgb, file_name: &str) {
    const INSIDE: usize = 16;
    let width = image.dimensions().width() as usize;
    let height = image.dimensions().height() as usize;
    let green = |x: usize, y: usize| f64::from(image.pixels()[y * width + x][1]);
    let frame =
        image.pixels().iter().map(|p| f64::from(p[1])).sum::<f64>() / (width * height) as f64;
    let row = |y: usize| (0..width).map(|x| green(x, y)).sum::<f64>() / width as f64;
    let column = |x: usize| (0..height).map(|y| green(x, y)).sum::<f64>() / height as f64;
    for (edge, mean, inside) in [
        ("top row", row(0), row(INSIDE)),
        ("bottom row", row(height - 1), row(height - 1 - INSIDE)),
        ("left column", column(0), column(INSIDE)),
        (
            "right column",
            column(width - 1),
            column(width - 1 - INSIDE),
        ),
    ] {
        assert!(
            mean >= frame / 10.0 || mean >= inside / 2.0,
            "{file_name} {edge} mean green {mean} against frame mean {frame} \
             and {inside} {INSIDE} pixels in"
        );
    }
}

fn assert_metadata(metadata: &CameraMetadata, fixture: &Fixture, path: &Path) {
    assert_eq!(metadata.make, fixture.make, "{} make", fixture.file_name);
    // Their EXIF records the ISO: no maker's ISO stands in for it (#288),
    // so process 16 denoises them as process 15 does.
    assert_eq!(metadata.maker_note_iso, None, "{}", fixture.file_name);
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
        metadata
            .in_camera_aspect
            .map(|aspect| (aspect.width(), aspect.height())),
        fixture.in_camera_aspect,
        "{} in-camera aspect ratio",
        fixture.file_name
    );
    assert_eq!(
        metadata.dynamic_range,
        fixture.dynamic_range.map(|percent| AsShotDynamicRange {
            mode: DynamicRangeMode::Manual,
            development: Some(percent),
            auto: None,
        }),
        "{} dynamic range",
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
    assert_eq!(
        metadata.orientation,
        ExifOrientation::Normal,
        "{} orientation",
        fixture.file_name
    );
    assert_eq!(metadata.source, path, "{} source", fixture.file_name);
}

/// Every reviewed fixture is a validated body, and the bodies' fixture
/// list is exactly these files (#275).
#[test]
fn reviewed_fixtures_are_the_validated_bodies() {
    let mut listed: Vec<&str> = raw_loader::VALIDATED_BODIES
        .iter()
        .flat_map(|body| body.fixtures.iter().copied())
        .collect();
    listed.sort_unstable();
    let mut reviewed: Vec<&str> = FIXTURES.iter().map(|fixture| fixture.file_name).collect();
    reviewed.sort_unstable();
    assert_eq!(listed, reviewed);
    require_raw_fixtures!(reviewed);
    for fixture in &FIXTURES {
        let path = fixture_path(fixture);
        let inspection = RawDecoder
            .inspect(
                &path,
                InspectOptions {
                    embedded_preview: false,
                },
            )
            .expect("inspects");
        assert_eq!(
            inspection.capture.support_tier(&path),
            SupportTier::Validated,
            "{}",
            fixture.file_name
        );
        assert_eq!(
            raw_loader::camera_tier(
                fixture.make,
                fixture.model,
                fixture.file_name.rsplit_once('.').expect("extension").1
            ),
            SupportTier::Validated,
            "{}",
            fixture.file_name
        );
        assert_eq!(SupportTier::Validated.note(), None);
    }
    assert_eq!(
        raw_loader::camera_tier("Canon", "EOS 10D", "crw").note(),
        Some("Camera not validated")
    );
}

/// A camera outside the validated bodies opens and develops fully at the
/// Opens tier, with no in-file corrections (#275): the Canon EOS 10D CRW,
/// RawDB CC0 like the reviewed fixtures. Its develop is pinned too, so a
/// change to the generic path is seen, but the body is not validated.
#[test]
fn an_unvalidated_camera_opens_and_develops() {
    require_raw_fixtures!(["canon-eos-10d.crw"]);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/canon-eos-10d.crw");
    let bytes = fs::read(&path).expect("fixture reads");
    let hex: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        hex,
        "b0730eb3a67cc2281a32e0b2ee104199246928d954a68b7e5b72366514c73d02"
    );
    let inspection = RawDecoder
        .inspect(
            &path,
            InspectOptions {
                embedded_preview: true,
            },
        )
        .expect("inspects");
    assert_eq!(
        (
            inspection.capture.make.as_str(),
            inspection.capture.model.as_str()
        ),
        ("Canon", "EOS 10D")
    );
    assert_eq!(inspection.capture.support_tier(&path), SupportTier::Opens);
    // rawler exposes no CRW EXIF; the loader reads the CIFF TimeStamp and
    // ImageInfo rotation.
    assert_eq!(
        inspection.capture.capture_time.as_deref(),
        Some("2008:12:06 14:33:42")
    );
    assert_eq!(inspection.capture.orientation, ExifOrientation::Normal);
    // And the CIFF ShotInfo and FocalLength, as ExifTool reads them.
    assert_eq!(inspection.capture.iso, Some(200));
    assert_eq!(
        inspection
            .capture
            .f_number
            .map(|f| (f * 10.0).round() / 10.0),
        Some(5.9)
    );
    assert_eq!(
        inspection.capture.exposure_time,
        Some(raw_loader::ExposureTime {
            numerator: 1,
            denominator: 91
        })
    );
    assert_eq!(inspection.capture.focal_length_mm, Some(24.0));
    // rawler exposes no CRW preview; the loader reads the CIFF JpgFromRaw.
    assert_eq!(
        inspection
            .preview
            .as_ref()
            .map(|preview| preview.dimensions()),
        Some(Dimensions::new(1536, 1024).expect("dimensions"))
    );
    let camera = RawDecoder.decode(&path).expect("decodes");
    assert_eq!(camera.support_tier(), SupportTier::Opens);
    assert_eq!(camera.metadata().support_tier(), SupportTier::Opens);
    assert_eq!(camera.metadata().orientation, ExifOrientation::Normal);
    // A CRW records no EXIF ISO: its CIFF ISO is kept apart, and only a
    // source opened for process 16 denoises by it (#288). Its develop is
    // the same either way, so a source may serve the other process only
    // for files without one.
    assert_eq!(camera.metadata().iso, None);
    assert_eq!(camera.metadata().maker_note_iso, Some(200));
    let fifteen = MosaicSource::for_process(camera.clone(), ProcessVersion::V15).expect("opens");
    let sixteen = MosaicSource::for_process(camera.clone(), ProcessVersion::V16).expect("opens");
    assert_eq!(fifteen.metadata().iso, None);
    assert_eq!(sixteen.metadata().iso, Some(200));
    let options = DevelopOptions::for_process;
    assert!(!fifteen.develops_as(options(ProcessVersion::V16)));
    assert!(!sixteen.develops_as(options(ProcessVersion::V15)));
    assert!(fifteen.develops_as(options(ProcessVersion::V14)));
    // A source reopened from another process's camera takes its own.
    let reopened = MosaicSource::for_process(fifteen.camera().clone(), ProcessVersion::V16);
    assert_eq!(reopened.expect("opens").metadata().iso, Some(200));
    let back = MosaicSource::for_process(sixteen.camera().clone(), ProcessVersion::V15);
    assert_eq!(back.expect("opens").metadata().iso, None);
    assert_eq!(
        *camera.metadata().embedded_lens,
        raw_loader::EmbeddedLensData::default()
    );
    assert_eq!(camera.in_camera_aspect_crop().expect("a mosaic"), None);
    let developed = RawDeveloper
        .develop_for_process(&camera, ProcessVersion::V4)
        .expect("develops");
    assert_eq!(
        developed.dimensions(),
        Dimensions::new(3088, 2056).expect("dimensions")
    );
    assert!(
        developed
            .pixels()
            .iter()
            .all(|pixel| pixel.iter().all(|value| value.is_finite()))
    );
    assert_eq!(
        developed.checksum(),
        0xdf1f_a24b_00b0_9dbb,
        "Canon EOS 10D developed checksum"
    );
}

/// A floating-point LinearRaw DNG, as an HDR merge saves it (#285), opens
/// and develops at the Opens tier: white is 1.0, so a float frame of an
/// integer frame's samples over 65,535 develops as that frame does; values
/// past white are highlights, never clipped or reconstructed, so they
/// develop linearly; and a sample that is not finite reads as black.
#[test]
fn a_floating_point_linear_raw_dng_develops_unclipped() {
    use raw_loader::samples::{LinearRawDng, LinearSamples};

    let directory = std::env::temp_dir().join(format!("raw-loader-float-{}", std::process::id()));
    fs::create_dir_all(&directory).expect("temp dir");
    let write = |dng: &LinearRawDng, name: &str| {
        let path = directory.join(format!("{name}.dng"));
        fs::write(&path, dng.to_bytes()).expect("writes");
        path
    };
    // Below the highlight roll-off, where an integer frame is reconstructed
    // and a float one is not.
    let mut integer = LinearRawDng::gradient(48, 32, 3, false);
    let LinearSamples::U16(samples) = &mut integer.samples else {
        unreachable!("integer samples")
    };
    for sample in samples.iter_mut() {
        *sample = (f32::from(*sample) * 0.85) as u16;
    }
    let samples = samples.clone();
    let mut float = integer.clone();
    float.samples = LinearSamples::F32(samples.iter().map(|&v| f32::from(v) / 65535.0).collect());
    let mut bright = integer.clone();
    bright.samples = LinearSamples::F32(
        samples
            .iter()
            .map(|&v| f32::from(v) / 65535.0 * 4.0)
            .collect(),
    );
    let mut broken = float.clone();
    if let LinearSamples::F32(samples) = &mut broken.samples {
        samples[0] = f32::NAN;
        samples[4] = f32::INFINITY;
        samples[8] = f32::NEG_INFINITY;
    }

    let develop = |path: &Path| {
        let camera = RawDecoder.decode(path).expect("decodes");
        assert_eq!(camera.support_tier(), SupportTier::Opens);
        assert!(camera.metadata().is_linear_raw());
        assert_eq!(camera.metadata().decode_reduction, None);
        let developed = RawDeveloper
            .develop_for_process(&camera, ProcessVersion::LATEST)
            .expect("develops");
        assert!(
            developed
                .pixels()
                .iter()
                .all(|pixel| pixel.iter().all(|value| value.is_finite()))
        );
        let float = matches!(camera.metadata().bits_per_sample, 32);
        let source = MosaicSource::for_process(camera, ProcessVersion::LATEST).expect("source");
        assert_eq!(
            source.mosaic_bytes(),
            48 * 32 * 3 * if float { 4 } else { 2 }
        );
        let clipped = source
            .bin(2)
            .expect("bins")
            .clip_mask()
            .iter()
            .filter(|mask| mask.any())
            .count();
        (developed, clipped)
    };
    let integer_path = write(&integer, "integer");
    let float_path = write(&float, "float");
    let inspection = RawDecoder
        .inspect(
            &float_path,
            InspectOptions {
                embedded_preview: false,
            },
        )
        .expect("inspects");
    assert_eq!(
        inspection.capture.support_tier(&float_path),
        SupportTier::Opens
    );
    assert_eq!(
        inspection.capture.dimensions,
        Some(Dimensions::new(48, 32).expect("dimensions"))
    );
    let (from_integer, _) = develop(&integer_path);
    let (from_float, float_clipped) = develop(&float_path);
    let mut low_white = integer.clone();
    low_white.white_level = Some(40_000);
    let (_, integer_clipped) = develop(&write(&low_white, "low-white"));
    for (a, b) in from_integer.pixels().iter().zip(from_float.pixels()) {
        for channel in 0..3 {
            assert!((a[channel] - b[channel]).abs() < 1e-5, "{a:?} vs {b:?}");
        }
    }
    assert!(integer_clipped > 0, "an integer frame past its white clips");
    assert_eq!(float_clipped, 0, "a float frame does not clip");

    let (from_bright, bright_clipped) = develop(&write(&bright, "bright"));
    assert_eq!(bright_clipped, 0, "values past white are not clipped");
    // Linear past white: no highlight is reconstructed, so every colour
    // keeps its hue at four times the level.
    for (bright, plain) in from_bright.pixels().iter().zip(from_float.pixels()) {
        for channel in 0..3 {
            assert!(
                (bright[channel] - 4.0 * plain[channel]).abs()
                    <= 1e-5 * bright[channel].abs().max(1.0),
                "{bright:?} vs 4 × {plain:?}"
            );
        }
    }
    assert!(
        from_bright
            .pixels()
            .iter()
            .any(|pixel| pixel.iter().all(|&value| value > 1.5)),
        "past white develops past white"
    );

    let (from_broken, _) = develop(&write(&broken, "broken"));
    assert_eq!(from_broken.pixels()[3..], from_float.pixels()[3..]);
    let _ = fs::remove_dir_all(&directory);
}

/// A LinearRaw DNG opens and develops at the Opens tier (#279): Apple
/// ProRAW from an iPhone 16 Pro Max, RawDB CC0 like the reviewed fixtures.
/// Its pixels are their own three samples through the file's colour matrix,
/// with the DNG's `BaselineExposure`; regions are the whole frame bit for
/// bit, and binned levels are the means of the samples.
#[test]
fn a_linear_raw_dng_opens_and_develops() {
    require_raw_fixtures!(["apple-iphone-16-pro-max-proraw.dng"]);
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw/apple-iphone-16-pro-max-proraw.dng");
    let bytes = fs::read(&path).expect("fixture reads");
    let hex: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        hex,
        "5a65e5bf3d68e336e1ea98a2ee0828c7e9c0805d03f8c6aea7c8f9c070e79b03"
    );
    let inspection = RawDecoder
        .inspect(
            &path,
            InspectOptions {
                embedded_preview: false,
            },
        )
        .expect("inspects");
    assert_eq!(
        (
            inspection.capture.make.as_str(),
            inspection.capture.model.as_str()
        ),
        ("Apple", "iPhone 16 Pro Max")
    );
    assert_eq!(inspection.capture.support_tier(&path), SupportTier::Opens);
    assert_eq!(
        inspection.capture.dimensions,
        Some(Dimensions::new(4032, 3024).expect("dimensions"))
    );
    assert_eq!(inspection.capture.orientation, ExifOrientation::Normal);

    let camera = RawDecoder.decode(&path).expect("decodes");
    assert_eq!(camera.support_tier(), SupportTier::Opens);
    assert!(camera.metadata().is_linear_raw());
    // From a validated body, even in its validated format, LinearRaw opens:
    // no validated develop covers demosaiced samples.
    let nef = path.with_extension("nef");
    let mut as_z_50 = inspection.capture.clone();
    (as_z_50.make, as_z_50.model) = ("Nikon".to_owned(), "Z 50".to_owned());
    assert!(as_z_50.linear_raw);
    assert_eq!(as_z_50.support_tier(&nef), SupportTier::Opens);
    as_z_50.linear_raw = false;
    assert_eq!(as_z_50.support_tier(&nef), SupportTier::Validated);
    assert_eq!(as_z_50.support_tier(&path), SupportTier::Opens, "a DNG");
    let mut as_z_50 = camera.metadata().clone();
    (as_z_50.make, as_z_50.model) = ("Nikon".to_owned(), "Z 50".to_owned());
    as_z_50.source = nef;
    assert_eq!(as_z_50.support_tier(), SupportTier::Opens);
    assert_eq!(camera.metadata().components_per_pixel, 3);
    assert_eq!(camera.metadata().baseline_exposure, Some(-1.258_367_7));
    assert_eq!(camera.in_camera_aspect_crop().expect("a frame"), None);
    let developed = RawDeveloper
        .develop_for_process(&camera, ProcessVersion::V4)
        .expect("develops");
    assert_eq!(
        developed.dimensions(),
        Dimensions::new(4032, 3024).expect("dimensions")
    );
    assert!(
        developed
            .pixels()
            .iter()
            .all(|pixel| pixel.iter().all(|value| value.is_finite()))
    );
    assert_eq!(
        developed.checksum(),
        0xa4ae_403e_4d37_8c5f,
        "iPhone 16 Pro Max developed checksum"
    );

    let source = MosaicSource::for_process(camera, ProcessVersion::V4).expect("source");
    assert_eq!(source.layout(), raw_loader::CfaLayout::Linear);
    assert_eq!(source.demosaic_margin(), 0);
    assert_eq!(source.mosaic_bytes(), 4032 * 3024 * 3 * 2);
    assert_eq!(
        source.baseline_exposure().map(BaselineExposure::ev),
        Some(-1.258_367_7)
    );
    assert!(!source.has_chromatic_profile());
    for region in [
        PixelRect::new(0, 0, 4032, 3024),
        PixelRect::new(0, 0, 1, 1),
        PixelRect::new(1234, 567, 301, 199),
        PixelRect::new(4031, 3023, 1, 1),
    ] {
        let tile = source.develop_region(region).expect("region");
        for row in 0..region.height as usize {
            let start = (region.y as usize + row) * 4032 + region.x as usize;
            let expected = &developed.pixels()[start..start + region.width as usize];
            let got = &tile.pixels()[row * region.width as usize..][..region.width as usize];
            assert!(
                expected
                    .iter()
                    .zip(got)
                    .all(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits)),
                "{region:?} row {row}"
            );
        }
    }
    for factor in [2, 4] {
        let grid = source.bin_grid(factor).expect("grid");
        assert_eq!(grid.origin(), (0, 0));
        assert_eq!(
            grid.dimensions(),
            Dimensions::new(4032 / factor, 3024 / factor).expect("dimensions")
        );
        let level = source.bin(factor).expect("bins");
        let part = source
            .bin_region(grid, PixelRect::new(17, 9, 40, 30))
            .expect("bins a region");
        for row in 0..30 {
            let start = (9 + row) * grid.dimensions().width() as usize + 17;
            assert_eq!(
                &level.image().pixels()[start..start + 40],
                &part.image().pixels()[row * 40..][..40],
                "factor {factor} row {row}"
            );
        }
        // Below the highlight roll-off, a block is the mean of its pixels
        // (calibration and baseline are linear there).
        let (mut compared, k) = (0, factor as usize);
        for (index, block) in level.image().pixels().iter().enumerate().step_by(97) {
            let (bx, by) = (index % (4032 / k), index / (4032 / k));
            let mut mean = [0.0_f64; 3];
            let mut bright = false;
            for y in by * k..(by + 1) * k {
                for x in bx * k..(bx + 1) * k {
                    let pixel = developed.pixels()[y * 4032 + x];
                    bright |= pixel.iter().any(|&c| c > 0.25);
                    for c in 0..3 {
                        mean[c] += f64::from(pixel[c]) / (k * k) as f64;
                    }
                }
            }
            if bright {
                continue;
            }
            for c in 0..3 {
                assert!(
                    (f64::from(block[c]) - mean[c]).abs() < 1e-5,
                    "factor {factor} block {bx},{by}: {block:?} vs {mean:?}"
                );
            }
            compared += 1;
        }
        assert!(
            compared > 1000,
            "factor {factor}: {compared} blocks compared"
        );
    }
    let auto = source
        .auto_white_balance_rgb()
        .expect("estimates")
        .expect("an estimate");
    assert!(auto.iter().all(|c| c.is_finite() && *c > 0.0), "{auto:?}");
    // The file stores AsShotNeutral 1 1 1 after an AnalogBalance of
    // 2.35 1 1.76: folded into the colour matrix, as shot reads as the
    // daylight it was, not the matrix's own white.
    let as_shot = source
        .camera_white_balance()
        .as_shot()
        .expect("as-shot temperature");
    assert!(
        (5300.0..5550.0).contains(&as_shot.temperature_k) && (0.0..25.0).contains(&as_shot.tint),
        "{as_shot:?}"
    );
    assert!(!source.applies_gain_table_map(), "process 4");

    // Process 14 (#284) applies the file's ProfileGainTableMap (12 × 16
    // points of 257) before its BaselineExposure, which is then a plain
    // gain. Process 13 and earlier develop as before.
    let camera = source.into_camera();
    let map = camera.metadata().gain_table_map.as_ref().expect("a map");
    assert_eq!(map.points(), (12, 16, 257));
    assert!(camera.metadata().embedded_profile.is_some());
    let thirteen = RawDeveloper
        .develop_for_process(&camera, ProcessVersion::V13)
        .expect("develops");
    assert_eq!(
        thirteen.checksum(),
        0xc308_dd8f_8be0_265a,
        "iPhone 16 Pro Max process 13 developed checksum, as before #284"
    );
    let fourteen = RawDeveloper
        .develop_for_process(&camera, ProcessVersion::V14)
        .expect("develops");
    assert_eq!(
        fourteen.checksum(),
        0x391a_9814_6cb2_1c62,
        "iPhone 16 Pro Max process 14 developed checksum"
    );
    let source = MosaicSource::for_process(camera, ProcessVersion::V14).expect("source");
    assert!(source.applies_gain_table_map());
    let region = PixelRect::new(1234, 567, 301, 199);
    let tile = source.develop_region(region).expect("region");
    for row in 0..region.height as usize {
        let start = (region.y as usize + row) * 4032 + region.x as usize;
        assert_eq!(
            &fourteen.pixels()[start..start + region.width as usize],
            &tile.pixels()[row * region.width as usize..][..region.width as usize],
            "process 14 row {row}"
        );
    }
}

/// A JPEG XL compressed LinearRaw DNG (#290): process 14 and earlier
/// develop `rawler`'s tone-mapped decode without the file's gain table map
/// and embedded profile, as before; process 15 decodes it scene-linear and
/// applies both. A frame decoded for one process develops for the other
/// exactly as a fresh decode does.
#[test]
fn a_jpeg_xl_linear_raw_dng_develops_scene_linear_from_process_fifteen() {
    use raw_loader::JpegXlDecoding;
    use raw_loader::samples::{JpegXlLinearRawDng, LinearRawDng};

    let mut dng = JpegXlLinearRawDng::tiles();
    dng.extra_fields = proraw_rendering();
    let path = temp_path("jpeg-xl", "proraw.dng");
    fs::write(&path, dng.to_bytes()).expect("write");
    let camera = RawDecoder.decode(&path).expect("decodes");
    fs::remove_file(&path).expect("cleanup");
    assert_eq!(camera.support_tier(), SupportTier::Opens);
    assert_eq!(camera.jpeg_xl_decoding(), Some(JpegXlDecoding::ToneMapped));
    assert!(camera.metadata().gain_table_map.is_none());
    assert!(camera.metadata().embedded_profile.is_none());

    let fourteen = MosaicSource::for_process(camera.clone(), ProcessVersion::V14).expect("source");
    assert_eq!(
        fourteen.camera().jpeg_xl_decoding(),
        Some(JpegXlDecoding::ToneMapped)
    );
    assert!(!fourteen.applies_gain_table_map());
    assert!(fourteen.metadata().embedded_profile.is_none());
    let fifteen = MosaicSource::for_process(camera.clone(), ProcessVersion::V15).expect("source");
    assert_eq!(
        fifteen.camera().jpeg_xl_decoding(),
        Some(JpegXlDecoding::Linear)
    );
    assert!(fifteen.applies_gain_table_map());
    assert!(fifteen.metadata().embedded_profile.is_some());
    assert!(!fifteen.develops_as(DevelopOptions::for_process(ProcessVersion::V14)));
    assert!(!fourteen.develops_as(DevelopOptions::for_process(ProcessVersion::V15)));

    let frame = PixelRect::new(0, 0, 200, 150);
    let region_14 = fourteen.develop_region(frame).expect("develops");
    let region_15 = fifteen.develop_region(frame).expect("develops");
    for (process, region) in [
        (ProcessVersion::V14, &region_14),
        (ProcessVersion::V15, &region_15),
    ] {
        let whole = RawDeveloper
            .develop_for_process(&camera, process)
            .expect("develops");
        assert!(whole.pixels() == region.pixels(), "{process:?}");
    }
    // Process 15's samples are scene-linear, about 2 EV below the tone
    // map in the neutral mid-tones, then doubled by the map.
    let unmapped = RawDeveloper
        .develop_as_shot_with_options(
            &camera,
            DevelopOptions {
                gain_table_map: raw_loader::GainTableMapping::Off,
                ..DevelopOptions::for_process(ProcessVersion::V15)
            },
        )
        .expect("develops");
    let mut compared = 0;
    for y in 0..48 {
        for x in 0..200 {
            let at = y * 200 + x;
            let linear = unmapped.pixels()[at][1];
            if !(0.005..0.1).contains(&linear) {
                continue;
            }
            let mapped = region_15.pixels()[at][1] / linear;
            assert!((1.98..2.02).contains(&mapped), "{x},{y}: {mapped}");
            let tone_mapped = region_14.pixels()[at][1] / linear;
            assert!((3.0..4.5).contains(&tone_mapped), "{x},{y}: {tone_mapped}");
            compared += 1;
        }
    }
    assert!(compared > 1000, "{compared} pixels compared");

    // A frame decoded for one process, reused for the other, develops as a
    // fresh decode: the samples are decoded again, the metadata follows.
    let reused_14 =
        MosaicSource::for_process(fifteen.into_camera(), ProcessVersion::V14).expect("source");
    assert!(!reused_14.applies_gain_table_map());
    assert!(reused_14.develop_region(frame).expect("develops").pixels() == region_14.pixels());
    let reused_15 =
        MosaicSource::for_process(reused_14.into_camera(), ProcessVersion::V15).expect("source");
    assert!(reused_15.develop_region(frame).expect("develops").pixels() == region_15.pixels());
    let decoded_15 = reused_15.into_camera();
    let whole_14 = RawDeveloper
        .develop_for_process(&decoded_15, ProcessVersion::V14)
        .expect("develops");
    assert!(whole_14.pixels() == region_14.pixels());
    assert_eq!(decoded_15.jpeg_xl_decoding(), Some(JpegXlDecoding::Linear));

    // Any other file develops the same under both decodings, so a source
    // opened for process 14 serves process 15.
    let path = temp_path("jpeg-xl", "scan.dng");
    fs::write(&path, LinearRawDng::gradient(16, 8, 3, false).to_bytes()).expect("write");
    let scan = RawDecoder.decode(&path).expect("decodes");
    fs::remove_file(&path).expect("cleanup");
    assert_eq!(scan.jpeg_xl_decoding(), None);
    let source = MosaicSource::for_process(scan, ProcessVersion::V14).expect("source");
    assert!(source.develops_as(DevelopOptions::for_process(ProcessVersion::V15)));
}

/// IFD0 fields of Apple's DNG rendering for a synthetic ProRAW: a gain
/// table map of one point whose gain is 2 at every weight, and an identity
/// `ProfileToneCurve`, so the colour matrix is an embedded profile.
fn proraw_rendering() -> Vec<(u16, u16, u32, Vec<u8>)> {
    let mut map = Vec::new();
    map.extend(1_u32.to_le_bytes());
    map.extend(1_u32.to_le_bytes());
    for value in [1.0_f64, 1.0, 0.0, 0.0] {
        map.extend(value.to_le_bytes());
    }
    map.extend(2_u32.to_le_bytes());
    for value in [0.0_f32, 0.0, 0.0, 0.0, 1.0, 2.0, 2.0] {
        map.extend(value.to_le_bytes());
    }
    let curve: Vec<u8> = [0.0_f32, 0.0, 1.0, 1.0]
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    vec![(0xcd2d, 7, map.len() as u32, map), (0xc6fc, 11, 4, curve)]
}

/// A lossless (not XYB) JPEG XL frame's samples are scene-linear as
/// `rawler` decodes them (#290): process 15 does not decode it again, yet
/// lifts process 14's exclusion of its gain map and embedded profile, so a
/// source of one process still cannot serve the other. A lossless frame
/// whose header is not linear is not taken as scene-linear under any.
#[test]
fn a_lossless_jpeg_xl_frame_takes_the_dng_rendering_from_process_fifteen() {
    use raw_loader::JpegXlDecoding;
    use raw_loader::samples::JpegXlLinearRawDng;

    let decode = |mut dng: JpegXlLinearRawDng, name: &str| {
        dng.extra_fields = proraw_rendering();
        let path = temp_path("jpeg-xl", name);
        fs::write(&path, dng.to_bytes()).expect("write");
        let camera = RawDecoder.decode(&path).expect("decodes");
        fs::remove_file(&path).expect("cleanup");
        camera
    };
    let camera = decode(JpegXlLinearRawDng::lossless_tiles(), "lossless.dng");
    assert_eq!(camera.jpeg_xl_decoding(), Some(JpegXlDecoding::ToneMapped));
    assert!(!camera.jpeg_xl_decoding_changes_samples());
    let fourteen = MosaicSource::for_process(camera.clone(), ProcessVersion::V14).expect("source");
    assert!(!fourteen.applies_gain_table_map());
    assert!(fourteen.metadata().embedded_profile.is_none());
    let fifteen = MosaicSource::for_process(camera.clone(), ProcessVersion::V15).expect("source");
    assert!(fifteen.applies_gain_table_map());
    assert!(fifteen.metadata().embedded_profile.is_some());
    assert!(!fifteen.develops_as(DevelopOptions::for_process(ProcessVersion::V14)));
    assert!(!fourteen.develops_as(DevelopOptions::for_process(ProcessVersion::V15)));
    // Not decoded again: without the map, process 15 develops process 14's
    // bytes exactly.
    let unmapped = RawDeveloper
        .develop_as_shot_with_options(
            &camera,
            DevelopOptions {
                gain_table_map: raw_loader::GainTableMapping::Off,
                ..DevelopOptions::for_process(ProcessVersion::V15)
            },
        )
        .expect("develops");
    let whole_14 = RawDeveloper
        .develop_for_process(&camera, ProcessVersion::V14)
        .expect("develops");
    assert!(unmapped.pixels() == whole_14.pixels());
    let frame = PixelRect::new(0, 0, 200, 150);
    assert!(fourteen.develop_region(frame).expect("develops").pixels() == whole_14.pixels());
    let mapped = fifteen.develop_region(frame).expect("develops");
    assert!(mapped.pixels() != whole_14.pixels());

    let srgb = decode(JpegXlLinearRawDng::srgb_lossless(), "srgb.dng");
    assert_eq!(srgb.jpeg_xl_decoding(), None);
    let source = MosaicSource::for_process(srgb, ProcessVersion::V15).expect("source");
    assert!(!source.applies_gain_table_map());
    assert!(source.metadata().embedded_profile.is_none());
    assert!(source.develops_as(DevelopOptions::for_process(ProcessVersion::V14)));
}

/// A lossless JPEG XL frame that `rawler` linearizes or de-interleaves
/// after decoding (#296) is still a JPEG XL frame: it is never decoded
/// again (nor proxied), so `rawler`'s decode is final under every process,
/// and process 15 still lifts process 14's exclusion of its gain map and
/// embedded profile.
#[test]
fn a_mapped_lossless_jpeg_xl_frame_keeps_its_dng_rendering() {
    use raw_loader::JpegXlDecoding;
    use raw_loader::samples::JpegXlLinearRawDng;

    let shorts = |values: &[u16]| -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    };
    let linearized = vec![(0xc618, 3, 2, shorts(&[0, 65535]))];
    let interleaved = vec![(0xc71f, 3, 1, shorts(&[2])), (0xcd43, 3, 1, shorts(&[2]))];
    for (name, fields) in [("linearized", linearized), ("interleaved", interleaved)] {
        let mut dng = JpegXlLinearRawDng::lossless_tiles();
        dng.extra_fields = proraw_rendering();
        dng.extra_fields.extend(fields);
        let path = temp_path("jpeg-xl", &format!("{name}.dng"));
        fs::write(&path, dng.to_bytes()).expect("write");
        let camera = RawDecoder.decode(&path).expect("decodes");
        let linear = RawDecoder
            .decode_as(&path, JpegXlDecoding::Linear, None)
            .expect("decodes");
        fs::remove_file(&path).expect("cleanup");
        assert_eq!(camera.jpeg_xl_decoding(), Some(JpegXlDecoding::ToneMapped));
        assert!(!camera.jpeg_xl_decoding_changes_samples(), "{name}");
        assert_eq!(linear.jpeg_xl_decoding(), Some(JpegXlDecoding::Linear));
        let develop = |camera: &raw_loader::CameraRaw| {
            RawDeveloper
                .develop_for_process(camera, ProcessVersion::V14)
                .expect("develops")
        };
        assert!(
            develop(&linear).pixels() == develop(&camera).pixels(),
            "{name}: decoded again"
        );
        let fourteen =
            MosaicSource::for_process(camera.clone(), ProcessVersion::V14).expect("source");
        assert!(!fourteen.applies_gain_table_map(), "{name}");
        assert!(fourteen.metadata().embedded_profile.is_none(), "{name}");
        let fifteen = MosaicSource::for_process(camera, ProcessVersion::V15).expect("source");
        assert!(fifteen.applies_gain_table_map(), "{name}");
        assert!(fifteen.metadata().embedded_profile.is_some(), "{name}");
    }
}

/// A little-endian TIFF whose IFD0 holds `Make`, `Model` and an RGB
/// `PhotometricInterpretation`: the shape of a Nikon Scan NEF.
fn rgb_tiff(make: &str, model: &str) -> Vec<u8> {
    let ascii = |text: &str| {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        bytes
    };
    let (make, model) = (ascii(make), ascii(model));
    let entries = 3_u16;
    let data = 8 + 2 + 12 * u32::from(entries) + 4;
    let mut tiff = b"II*\0".to_vec();
    tiff.extend_from_slice(&8_u32.to_le_bytes());
    tiff.extend_from_slice(&entries.to_le_bytes());
    let mut entry = |tag: u16, kind: u16, count: u32, value: u32| {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&kind.to_le_bytes());
        tiff.extend_from_slice(&count.to_le_bytes());
        tiff.extend_from_slice(&value.to_le_bytes());
    };
    entry(0x0106, 3, 1, 2);
    entry(0x010F, 2, make.len() as u32, data);
    entry(0x0110, 2, model.len() as u32, data + make.len() as u32);
    tiff.extend_from_slice(&0_u32.to_le_bytes());
    tiff.extend_from_slice(&make);
    tiff.extend_from_slice(&model);
    tiff
}

fn assert_refused(file_name: &str, bytes: &[u8], expected: &str) {
    let path = temp_path("refused", file_name);
    fs::write(&path, bytes).expect("write");
    let decoded = RawDecoder.decode(&path).err();
    let inspected = RawDecoder
        .inspect(
            &path,
            InspectOptions {
                embedded_preview: true,
            },
        )
        .err();
    fs::remove_file(&path).expect("cleanup");
    for error in [decoded, inspected] {
        let error = error.expect("refused");
        assert!(
            matches!(&error, RawDecodeError::UnsupportedCamera { message } if message.contains(expected)),
            "{file_name}: {error}"
        );
        assert_eq!(error.reason(), "unsupported camera", "{file_name}");
    }
}

/// Files whose extension is accepted but that cannot be developed are an
/// unsupported camera or mode, with a reason for the banner, never a panic
/// or a corrupt file (#275): Sigma's Foveon X3F, which rawler 0.7.2 reads
/// only as far as its metadata, and the RGB film scans Nikon Scan saves as
/// `.nef`.
#[test]
fn foveon_and_film_scan_files_are_unsupported() {
    let mut x3f = b"FOVb".to_vec();
    x3f.resize(4096, 0);
    assert_refused("SDIM0001.X3F", &x3f, "Sigma X3F (Foveon)");
    assert_refused(
        "ROLL1_8.nef",
        &rgb_tiff("Nikon", "Nikon COOLSCAN V ED"),
        "Nikon COOLSCAN V ED is a film scan from Nikon Scan, not a camera raw",
    );
    assert_refused(
        "scan.NEF",
        &rgb_tiff("NIKON", "LS-5000"),
        "LS-5000 is a film scan",
    );
}

/// A film scan the decoder refuses still shows its picture in the Library
/// (#282): [`RawDecoder::unsupported_preview`] reads the scan's RGB image.
#[test]
fn a_refused_film_scan_still_has_a_preview() {
    let scan = raw_loader::samples::film_scan_nef("Nikon", "Nikon SUPER COOLSCAN 5000 ED", 12, 8);
    assert_refused("ROLL2_3.nef", &scan, "is a film scan");
    let path = temp_path("refused-preview", "ROLL2_3.nef");
    fs::write(&path, &scan).expect("write");
    let read = RawDecoder.unsupported_preview(&path);
    let missing = RawDecoder.unsupported_preview(path.with_extension("missing.nef"));
    fs::write(&path, b"not a raw file").expect("overwrite");
    let garbage = RawDecoder.unsupported_preview(&path);
    fs::remove_file(&path).expect("cleanup");
    let (preview, orientation) = read.expect("a preview");
    assert_eq!(preview.dimensions(), Dimensions::new(12, 8).unwrap());
    assert_eq!(&preview.rgb8()[..3], &[0, 0, 0]);
    assert_eq!(
        &preview.rgb8()[preview.rgb8().len() - 3..],
        &[255, 255, 255]
    );
    assert_eq!(orientation, ExifOrientation::Normal);
    assert!(missing.is_none());
    assert!(garbage.is_none());
}

#[test]
fn a_rotated_film_scan_preview_keeps_its_orientation() {
    let scan = raw_loader::samples::rotated_film_scan_nef(
        "Nikon",
        "Nikon SUPER COOLSCAN 5000 ED",
        12,
        8,
        6,
    );
    assert_refused("ROLL2_4.nef", &scan, "is a film scan");
    let path = temp_path("rotated-preview", "ROLL2_4.nef");
    fs::write(&path, &scan).expect("write");
    let read = RawDecoder.unsupported_preview(&path);
    fs::remove_file(&path).expect("cleanup");
    let (preview, orientation) = read.expect("a preview");
    assert_eq!(preview.dimensions(), Dimensions::new(12, 8).unwrap());
    assert_eq!(orientation, ExifOrientation::Rotate90Cw);
}

#[test]
fn unsupported_extension_is_rejected_before_reading_content() {
    let path = temp_path("unsupported", "not-raw.txt");
    fs::write(&path, b"not a raw file").expect("write unsupported file");
    let result = RawDecoder.decode(&path);
    fs::remove_file(&path).expect("cleanup");
    let error = result.err().expect("refused");
    assert!(matches!(error, RawDecodeError::UnsupportedFormat { .. }));
    let message = error.to_string();
    assert!(
        message.contains(&raw_loader::formats::extension_list()),
        "{message}"
    );
}

#[test]
fn malformed_supported_raws_are_distinct_from_unsupported_formats() {
    for file_name in [
        "truncated.nef",
        "truncated.pef",
        "truncated.raf",
        "truncated.cr2",
        "truncated.crw",
        "truncated.dng",
        "truncated.arw",
        "truncated.rw2",
    ] {
        let path = temp_path("malformed", file_name);
        fs::write(&path, b"II").expect("write malformed file");
        let result = RawDecoder.decode(&path);
        fs::remove_file(&path).expect("cleanup");
        assert!(matches!(result, Err(RawDecodeError::Malformed { .. })));
    }
}

#[test]
fn supported_extensions_are_case_insensitive() {
    for file_name in [
        "truncated.NEF",
        "truncated.Nef",
        "truncated.PEF",
        "truncated.RAF",
        "truncated.CR2",
        "truncated.Dng",
    ] {
        let path = temp_path("case-insensitive", file_name);
        fs::write(&path, b"II").expect("write malformed file");
        let result = RawDecoder.decode(&path);
        fs::remove_file(&path).expect("cleanup");
        assert!(matches!(result, Err(RawDecodeError::Malformed { .. })));
    }
}

/// A file cut short after its embedded preview fails to decode with a
/// short reason for the banner; rawler's PEF bit pump panics on one, which
/// must not take the decode thread down (#109).
#[test]
fn truncated_raws_fail_with_a_reason_instead_of_panicking() {
    require_raw_fixtures!([0, 1, 3].map(|index| FIXTURES[index].file_name));
    for fixture in [&FIXTURES[0], &FIXTURES[1], &FIXTURES[3]] {
        let bytes = fs::read(fixture_path(fixture)).expect("fixture reads");
        let path = temp_path("half", fixture.file_name);
        fs::write(&path, &bytes[..bytes.len() / 2]).expect("write half a file");
        let result = RawDecoder.decode(&path);
        fs::remove_file(&path).expect("cleanup");
        let error = result.err().expect("half a file does not decode");
        assert!(
            matches!(error, RawDecodeError::Malformed { .. }),
            "{}: {error}",
            fixture.file_name
        );
        assert_eq!(error.reason(), "file truncated", "{error}");
    }
    let path = temp_path("reason", "photo.jpg");
    assert_eq!(
        RawDecoder.decode(&path).err().map(|error| error.reason()),
        Some("unsupported format")
    );
    let path = temp_path("reason", "missing.raf");
    assert_eq!(
        RawDecoder.decode(&path).err().map(|error| error.reason()),
        Some("file missing")
    );
    let path = temp_path("reason", "tiny.raf");
    fs::write(&path, b"II").expect("write");
    let result = RawDecoder.decode(&path);
    fs::remove_file(&path).expect("cleanup");
    assert_eq!(
        result.err().map(|error| error.reason()),
        Some("file truncated")
    );
}

#[test]
fn missing_file_is_an_io_error_not_a_decode_error() {
    for file_name in ["missing.nef", "missing.pef", "missing.raf"] {
        let path = temp_path("missing", file_name);
        assert!(matches!(
            RawDecoder.decode(&path),
            Err(RawDecodeError::Io { .. })
        ));
    }
}

/// High Efficiency NEFs (TicoRAW; Z50 II, Z 8, Z 9…) and compressions
/// `rawler` does not know fail as an unsupported mode, for the banner, in
/// both the decode and the inspection, not as a corrupt file or a panic
/// (#274). A copy of the 12-bit Z 50 fixture has its `NEFCompression`
/// (maker note `0x0051`, byte 10) rewritten.
#[test]
fn high_efficiency_nefs_are_an_unsupported_mode() {
    require_raw_fixtures!([FIXTURES[3].file_name]);
    /// The fixture's `NEFCompression`, a little-endian `u16`.
    const NEF_COMPRESSION_AT: usize = 16_794;
    let nef = &FIXTURES[3];
    let original = fs::read(fixture_path(nef)).expect("fixture reads");
    assert_eq!(
        original[NEF_COMPRESSION_AT..NEF_COMPRESSION_AT + 2],
        3_u16.to_le_bytes(),
        "lossless"
    );
    for (code, expected) in [
        (13_u16, "High Efficiency NEF"),
        (14, "High Efficiency* NEF"),
        (99, "unknown nef compression: 99"),
    ] {
        let mut bytes = original.clone();
        bytes[NEF_COMPRESSION_AT..NEF_COMPRESSION_AT + 2].copy_from_slice(&code.to_le_bytes());
        let path = temp_path(&format!("nef-compression-{code}"), nef.file_name);
        fs::write(&path, &bytes).expect("write copy");
        let decoded = RawDecoder.decode(&path).err();
        let inspected = RawDecoder
            .inspect(
                &path,
                InspectOptions {
                    embedded_preview: true,
                },
            )
            .err();
        fs::remove_file(&path).expect("cleanup");
        for error in [decoded, inspected] {
            let error = error.expect("the copy is refused");
            assert!(
                matches!(&error, RawDecodeError::UnsupportedCamera { message } if message.contains(expected)),
                "{code}: {error}"
            );
            assert_eq!(error.reason(), "unsupported camera", "{code}");
        }
    }
}

/// The mosaic view must describe exactly the samples, geometry, and
/// calibration the developer used: inverting the calibration on a developed
/// pixel recovers that pixel's own scaled CFA sample in its CFA channel.
#[test]
fn cfa_mosaic_registers_with_developed_frame_and_calibration() {
    require_raw_fixtures!(FIXTURES.iter().map(|fixture| fixture.file_name));
    let _heavy = one_heavy_test_at_a_time();
    for fixture in &FIXTURES {
        let camera = RawDecoder
            .decode(fixture_path(fixture))
            .expect("reviewed RAW decodes");
        let mosaic = camera.cfa_mosaic().expect("reviewed RAW exposes a mosaic");
        let calibration = camera
            .as_shot_calibration_for(DevelopOptions::for_process(ProcessVersion::V4))
            .expect("reviewed RAW has a calibration");
        // Process 4: the calibration covers no position-dependent gain.
        let developed = RawDeveloper
            .develop_for_process(&camera, ProcessVersion::V4)
            .expect("reviewed RAW develops");
        let rect = mosaic.developed_rect();
        assert_eq!(
            (rect.x, rect.y),
            fixture.developed_origin,
            "{} developed origin",
            fixture.file_name
        );
        assert_eq!(
            (rect.width as u32, rect.height as u32),
            fixture.developed_dimensions,
            "{} developed rectangle",
            fixture.file_name
        );
        assert_eq!(mosaic.width() as u32, fixture.decoded_dimensions.0);
        assert_eq!(mosaic.height() as u32, fixture.decoded_dimensions.1);
        assert_eq!(mosaic.samples().len(), mosaic.width() * mosaic.height());
        let interpolated = mosaic.interpolation_rect();
        assert!(
            interpolated.x <= rect.x
                && interpolated.y <= rect.y
                && rect.x + rect.width <= interpolated.x + interpolated.width
                && rect.y + rect.height <= interpolated.y + interpolated.height
                && interpolated.x + interpolated.width <= mosaic.width()
                && interpolated.y + interpolated.height <= mosaic.height(),
            "{} interpolation rectangle {interpolated:?} must contain {rect:?}",
            fixture.file_name
        );
        if mosaic.pattern_size() == (6, 6) {
            assert_eq!(interpolated, rect, "X-Trans develops its active area");
        }

        let inverse = inverse_calibration(&calibration);
        let width = rect.width;
        let mut checked = 0;
        let mut skipped = 0;
        for y in (8..rect.height - 8).step_by(97) {
            for x in (8..width - 8).step_by(89) {
                let camera_rgb = apply_matrix(&inverse, developed.pixels()[y * width + x]);
                // Highlight reconstruction only raises channels, so a pixel it
                // changed inverts to at least the roll-off in some channel.
                if camera_rgb
                    .iter()
                    .any(|&value| value >= f64::from(HIGHLIGHT_ROLLOFF_START) - 1e-4)
                {
                    skipped += 1;
                    continue;
                }
                let channel = mosaic.color_at(rect.x + x, rect.y + y);
                let scaled = mosaic.scaled(rect.x + x, rect.y + y);
                assert!(
                    (f64::from(scaled) - camera_rgb[channel]).abs() <= 1e-4,
                    "{} ({x}, {y}) channel {channel}: scaled {scaled} vs {}",
                    fixture.file_name,
                    camera_rgb[channel]
                );
                checked += 1;
            }
        }
        assert!(checked > 500, "{} checked {checked}", fixture.file_name);
        assert!(
            skipped * 20 < checked,
            "{} skipped {skipped} highlight samples",
            fixture.file_name
        );
    }
}

fn inverse_calibration(calibration: &raw_loader::AsShotCalibration) -> [[f64; 3]; 3] {
    let columns: [[f32; 3]; 3] = std::array::from_fn(|column| {
        let mut unit = [0.0; 3];
        unit[column] = 1.0;
        calibration.apply(unit)
    });
    let m: [[f64; 3]; 3] =
        std::array::from_fn(|row| std::array::from_fn(|column| f64::from(columns[column][row])));
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    assert!(det.abs() > 1e-9, "calibration is invertible");
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            let (r0, r1) = ((column + 1) % 3, (column + 2) % 3);
            let (c0, c1) = ((row + 1) % 3, (row + 2) % 3);
            (m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0]) / det
        })
    })
}

fn apply_matrix(matrix: &[[f64; 3]; 3], pixel: [f32; 3]) -> [f64; 3] {
    std::array::from_fn(|row| {
        (0..3)
            .map(|column| matrix[row][column] * f64::from(pixel[column]))
            .sum()
    })
}
