//! The DNG tags this crate reads beyond `rawler` (#279).

use image_domain::ProfileRef;

use crate::details::tiff::Tiff;

const DNG_VERSION: u16 = 0xc612;
const BASELINE_EXPOSURE: u16 = 0xc62a;
const BASELINE_EXPOSURE_OFFSET: u16 = 0xc7a5;
const ANALOG_BALANCE: u16 = 0xc627;
const AS_SHOT_NEUTRAL: u16 = 0xc628;
const AS_SHOT_WHITE_XY: u16 = 0xc629;
const COMPRESSION: u16 = 0x0103;
/// JPEG XL (DNG 1.7).
const JPEG_XL: i64 = 52546;
const COLOR_MATRIX: [u16; 3] = [0xc621, 0xc622, 0xcd33];
const CAMERA_CALIBRATION: [u16; 3] = [0xc623, 0xc624, 0xcd32];
const CALIBRATION_ILLUMINANT: [u16; 3] = [0xc65a, 0xc65b, 0xcd31];
/// DNG 1.6: the white of an illuminant whose code is 255 ("other").
const ILLUMINANT_DATA: [u16; 3] = [0xcd35, 0xcd36, 0xcd37];
const CAMERA_CALIBRATION_SIGNATURE: u16 = 0xc6f3;
const PROFILE_CALIBRATION_SIGNATURE: u16 = 0xc6f4;

/// Whether the file is a DNG: a TIFF whose IFD0 has `DNGVersion`, which is
/// also how `rawler` picks its DNG decoder.
pub(crate) fn is_dng(file: &[u8]) -> bool {
    Tiff::parse(file)
        .and_then(|tiff| tiff.first_ifd())
        .is_some_and(|ifd| ifd.entry(DNG_VERSION).is_some())
}

/// Whether the raw image is JPEG XL-compressed. rawler 0.7.2 decodes such
/// tiles through jxl-oxide's tone map for an HDR intensity target, so they
/// are not scene-linear (#290) and the DNG rendering of #284 would land on
/// already tone-mapped values.
pub(crate) fn jpeg_xl_compressed(file: &[u8]) -> bool {
    Tiff::parse(file)
        .and_then(|tiff| tiff.first_ifd())
        .and_then(crate::gain_map::raw_image_ifd)
        .and_then(|ifd| ifd.entry(COMPRESSION)?.int(0))
        == Some(JPEG_XL)
}

/// IFD0's `BaselineExposure` plus `BaselineExposureOffset`, in EV: how far
/// the file's zero point is below a normally exposed rendering. `None`
/// without a readable `BaselineExposure`.
pub(crate) fn baseline_exposure(file: &[u8]) -> Option<f32> {
    let ifd = Tiff::parse(file)?.first_ifd()?;
    let baseline = ifd.entry(BASELINE_EXPOSURE)?.rational(0)?;
    let offset = ifd
        .entry(BASELINE_EXPOSURE_OFFSET)
        .and_then(|entry| entry.rational(0))
        .unwrap_or(0.0);
    let total = (baseline + offset) as f32;
    total.is_finite().then_some(total)
}

/// IFD0's three-channel `AnalogBalance`: the gains the camera applied
/// before the samples were stored. `None` without one, or when a gain is not
/// positive and finite.
pub(crate) fn analog_balance(file: &[u8]) -> Option<[f32; 3]> {
    let ifd = Tiff::parse(file)?.first_ifd()?;
    let entry = ifd.entry(ANALOG_BALANCE)?;
    let mut balance = [0.0_f32; 3];
    for (index, gain) in balance.iter_mut().enumerate() {
        *gain = entry.rational(index)? as f32;
    }
    balance
        .iter()
        .all(|gain| gain.is_finite() && *gain > 0.0)
        .then_some(balance)
}

/// Folds `balance` into a DNG `ColorMatrix` (XYZ to camera, a row per
/// camera channel), as the DNG specification's `AB * CC * CM` does: the
/// rawler 0.7 colour matrices leave it out. `CameraCalibration` is not
/// applied here; process 19 develops with [`DngColour`], which applies
/// both.
pub(crate) fn apply_analog_balance(matrix: &mut [f32], balance: [f32; 3]) {
    for (row, gain) in matrix.chunks_exact_mut(3).zip(balance) {
        for value in row {
            *value *= gain;
        }
    }
}

/// Folds IFD0's `AnalogBalance` into a decoded DNG's colour (#279):
/// each colour matrix, and the as-shot multipliers when `rawler` derived
/// them from `AsShotWhiteXY` (no `AsShotNeutral`), which it does as
/// `1 / (CM · white)` with the unbalanced matrix; the balanced ones are
/// `1 / (AB · CM · white)`. Multipliers from `AsShotNeutral` already are
/// the camera's. Returns whether the file had a balance to fold.
pub(crate) fn fold_analog_balance<'a>(
    file: &[u8],
    matrices: impl IntoIterator<Item = &'a mut Vec<f32>>,
    as_shot: &mut [f32; 4],
) -> bool {
    let Some(balance) = analog_balance(file) else {
        return false;
    };
    for matrix in matrices {
        apply_analog_balance(matrix, balance);
    }
    let from_white_xy = Tiff::parse(file)
        .and_then(|tiff| tiff.first_ifd())
        .is_some_and(|ifd| {
            ifd.entry(AS_SHOT_NEUTRAL).is_none() && ifd.entry(AS_SHOT_WHITE_XY).is_some()
        });
    if from_white_xy {
        for (multiplier, gain) in as_shot.iter_mut().zip(balance) {
            *multiplier /= gain;
        }
    }
    true
}

/// A three-colour DNG's own camera colour, read from IFD0 for process 19
/// (see [`crate::CameraColour::DualIlluminant`]): each calibration's
/// `ColorMatrix` with the file's `AnalogBalance` and that calibration's
/// `CameraCalibration` folded in, `AB * CC * CM`, as the DNG SDK folds
/// them before it interpolates between calibrations. rawler 0.7 reads the
/// first two colour matrices but neither balance nor calibration, nor
/// DNG 1.6's third calibration and `IlluminantData`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DngColour {
    /// The illuminant, its `IlluminantData` white and `AB * CC * CM` per
    /// calibration, in the file's order: the first, then the second and
    /// the third (DNG 1.6) when the file has them.
    pub(crate) calibrations: Vec<image_domain::IlluminantCalibration>,
    /// `AsShotWhiteXY` when the file records the as-shot white that way
    /// (and no `AsShotNeutral`): its as-shot multipliers then come from
    /// the whole model, balance and calibration included.
    pub(crate) as_shot_white: Option<image_domain::Chromaticity>,
}

/// IFD0's [`DngColour`]; `None` for a file that is not a DNG, or whose
/// `ColorMatrix1` is missing or not 3×3 (a four-colour camera).
///
/// `CameraCalibration` is used, as the specification and the DNG SDK use
/// it, only when it is 3×3 and the file's `CameraCalibrationSignature`
/// equals its `ProfileCalibrationSignature` (both missing counts as equal):
/// a calibration measured for one camera body is not applied to a profile
/// made for another. A missing or unusable `AnalogBalance` is unity.
pub(crate) fn dng_colour(file: &[u8]) -> Option<DngColour> {
    let ifd = Tiff::parse(file)?.first_ifd()?;
    ifd.entry(DNG_VERSION)?;
    let matrix = |tag: u16| -> Option<[[f64; 3]; 3]> {
        let entry = ifd.entry(tag)?;
        if entry.rational(9).is_some() {
            return None;
        }
        let mut matrix = [[0.0; 3]; 3];
        for (index, value) in matrix.iter_mut().flatten().enumerate() {
            *value = entry.rational(index)?;
        }
        Some(matrix)
    };
    let signature = |tag: u16| ifd.entry(tag).and_then(|entry| entry.text());
    let calibrated =
        signature(CAMERA_CALIBRATION_SIGNATURE) == signature(PROFILE_CALIBRATION_SIGNATURE);
    let balance = analog_balance(file).map_or([1.0; 3], |gains| gains.map(f64::from));
    let mut calibrations = Vec::new();
    for index in 0..3 {
        let Some(color) = matrix(COLOR_MATRIX[index]) else {
            break;
        };
        let illuminant = ifd
            .entry(CALIBRATION_ILLUMINANT[index])
            .and_then(|entry| entry.uint16())
            .unwrap_or(0);
        let camera = calibrated
            .then(|| matrix(CAMERA_CALIBRATION[index]))
            .flatten();
        calibrations.push(image_domain::IlluminantCalibration {
            illuminant,
            white: ifd
                .entry(ILLUMINANT_DATA[index])
                .and_then(|entry| illuminant_white(&entry)),
            color_matrix: fold_colour(balance, camera, &color),
        });
    }
    if calibrations.is_empty() {
        return None;
    }
    let as_shot_white = if ifd.entry(AS_SHOT_NEUTRAL).is_none() {
        ifd.entry(AS_SHOT_WHITE_XY).and_then(|entry| {
            let (x, y) = (entry.rational(0)?, entry.rational(1)?);
            (x > 0.0 && y > 0.0 && x + y < 1.0).then(|| image_domain::Chromaticity::new(x, y))
        })
    } else {
        None
    };
    Some(DngColour {
        calibrations,
        as_shot_white,
    })
}

/// The white an `IlluminantData` tag records as an `x`, `y` chromaticity
/// (data type 0). A spectral power distribution (data type 1) is `None`:
/// turning it into a white needs the CIE 1931 observer, which this crate
/// does not carry, so such an illuminant counts as unknown.
fn illuminant_white(entry: &crate::details::tiff::Entry<'_>) -> Option<image_domain::Chromaticity> {
    let data = entry.as_tiff();
    if data.u16_at(0)? != 0 {
        return None;
    }
    let rational = |at: usize| {
        let (numerator, denominator) = (data.u32_at(at)?, data.u32_at(at + 4)?);
        (denominator != 0).then(|| f64::from(numerator) / f64::from(denominator))
    };
    let (x, y) = (rational(2)?, rational(10)?);
    (x > 0.0 && y > 0.0 && x + y < 1.0).then(|| image_domain::Chromaticity::new(x, y))
}

/// `AB * CC * CM` (CC the identity when `None`), in `f64`, narrowed once.
fn fold_colour(
    balance: [f64; 3],
    calibration: Option<[[f64; 3]; 3]>,
    color: &[[f64; 3]; 3],
) -> image_domain::Matrix3 {
    let calibrated = match calibration {
        Some(camera) => std::array::from_fn(|row| {
            std::array::from_fn(|column| {
                (0..3)
                    .map(|k| camera[row][k] * color[k][column])
                    .sum::<f64>()
            })
        }),
        None => *color,
    };
    std::array::from_fn(|row| {
        std::array::from_fn(|column| (balance[row] * calibrated[row][column]) as f32)
    })
}

/// The camera profile a DNG embeds in IFD0, for rendering (#284; see
/// [`crate::CameraMetadata::embedded_profile`]): `None` without a
/// `ProfileToneCurve`, when the profile does not parse or validate, or
/// when a non-unity `AnalogBalance` meets a `ForwardMatrix` (the profile
/// stage has no place for the balance there).
pub(crate) fn embedded_profile(file: &[u8]) -> Option<ProfileRef> {
    let mut parts = camera_profiles::parse_dng(file).ok()?;
    parts.tone_curve.as_ref()?;
    if let Some(balance) = analog_balance(file).filter(|balance| *balance != [1.0; 3]) {
        for calibration in &mut parts.calibrations {
            if calibration.forward_matrix.is_some() {
                return None;
            }
            for (row, gain) in calibration.color_matrix.iter_mut().zip(balance) {
                for value in row {
                    *value *= gain;
                }
            }
        }
    }
    parts.baseline_exposure_offset = 0.0;
    camera_profiles::intern_embedded(parts).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::details::tiff::build::Writer;

    #[test]
    fn reads_the_version_and_the_baseline_with_its_offset() {
        for little_endian in [true, false] {
            let writer = Writer { little_endian };
            let version = || writer.field_bytes(DNG_VERSION, 1, &[1, 6, 0, 0]);
            let file = writer.tiff(vec![
                version(),
                writer.field_rationals(BASELINE_EXPOSURE, true, &[(3017, 1000)]),
            ]);
            assert!(is_dng(&file));
            assert_eq!(baseline_exposure(&file), Some(3.017));
            let file = writer.tiff(vec![
                version(),
                writer.field_rationals(BASELINE_EXPOSURE, true, &[(-1258, 1000)]),
                writer.field_rationals(BASELINE_EXPOSURE_OFFSET, true, &[(1, 2)]),
            ]);
            assert_eq!(baseline_exposure(&file), Some(-0.758));
            let file = writer.tiff(vec![
                version(),
                writer.field_rationals(BASELINE_EXPOSURE, true, &[(1, 0)]),
            ]);
            assert_eq!(baseline_exposure(&file), None, "zero denominator");
            let plain = writer.tiff(vec![writer.field_u32(0x0100, 16)]);
            assert!(!is_dng(&plain));
            assert_eq!(baseline_exposure(&plain), None);
        }
        assert!(!is_dng(b"not a tiff"));
    }

    #[test]
    fn tells_a_jpeg_xl_raw_image() {
        let writer = Writer {
            little_endian: true,
        };
        let jxl = writer.tiff(vec![writer.field_u32(COMPRESSION, 52546)]);
        assert!(jpeg_xl_compressed(&jxl));
        let ljpeg = writer.tiff(vec![writer.field_u32(COMPRESSION, 7)]);
        assert!(!jpeg_xl_compressed(&ljpeg));
        let preview = writer.tiff(vec![
            writer.field_u32(0x00fe, 1),
            writer.field_u32(COMPRESSION, 52546),
        ]);
        assert!(!jpeg_xl_compressed(&preview), "IFD0 a preview, no SubIFD");
        assert!(!jpeg_xl_compressed(b"not a tiff"));
    }

    #[test]
    fn reads_and_applies_the_analog_balance() {
        let writer = Writer {
            little_endian: true,
        };
        let file = writer.tiff(vec![writer.field_rationals(
            ANALOG_BALANCE,
            false,
            &[(2, 1), (1, 1), (7, 4)],
        )]);
        assert_eq!(analog_balance(&file), Some([2.0, 1.0, 1.75]));
        let zero = writer.tiff(vec![writer.field_rationals(
            ANALOG_BALANCE,
            false,
            &[(2, 1), (0, 1), (7, 4)],
        )]);
        assert_eq!(analog_balance(&zero), None);
        let plain = writer.tiff(vec![writer.field_u32(0x0100, 16)]);
        assert_eq!(analog_balance(&plain), None);
        let mut matrix = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0];
        apply_analog_balance(&mut matrix, [2.0, 1.0, 0.5]);
        assert_eq!(matrix, [2.0, 4.0, 6.0, 4.0, 5.0, 6.0, 3.5, 4.0, 4.5]);
    }

    /// As shot from `AsShotWhiteXY` is rawler's `1 / (CM · white)`; with
    /// the balance folded in it is `1 / (AB · CM · white)`, as from the
    /// balanced matrix. From `AsShotNeutral` it stays as read.
    #[test]
    fn as_shot_from_a_white_point_is_balanced_too() {
        use rawler::imgop::xyz::xy_whitepoint_to_wb_coeff;
        let writer = Writer {
            little_endian: true,
        };
        let balance = || writer.field_rationals(ANALOG_BALANCE, false, &[(9, 4), (1, 1), (7, 4)]);
        let white_xy =
            || writer.field_rationals(AS_SHOT_WHITE_XY, false, &[(3127, 10000), (3290, 10000)]);
        let matrix: Vec<f32> = vec![0.87, -0.30, -0.13, -0.42, 1.31, 0.09, -0.11, 0.26, 0.45];
        let rows = |flat: &[f32]| -> [[f32; 3]; 3] {
            std::array::from_fn(|row| std::array::from_fn(|column| flat[row * 3 + column]))
        };
        let (x, y) = (0.3127, 0.3290);
        let read = xy_whitepoint_to_wb_coeff(x, y, &rows(&matrix));

        let file = writer.tiff(vec![balance(), white_xy()]);
        let mut folded = matrix.clone();
        let mut as_shot = [read[0], read[1], read[2], f32::NAN];
        assert!(fold_analog_balance(&file, [&mut folded], &mut as_shot));
        let expected = xy_whitepoint_to_wb_coeff(x, y, &rows(&folded));
        for channel in 0..3 {
            let error = (as_shot[channel] - expected[channel]).abs() / expected[channel];
            assert!(error < 1e-5, "{as_shot:?} vs {expected:?}");
        }
        assert!((as_shot[0] / as_shot[1] - read[0] / read[1] / 2.25).abs() < 1e-5);
        assert!(as_shot[3].is_nan());

        let neutral = writer.field_rationals(AS_SHOT_NEUTRAL, false, &[(1, 2), (1, 1), (1, 2)]);
        let file = writer.tiff(vec![balance(), neutral, white_xy()]);
        let mut as_shot = [2.0, 1.0, 2.0, f32::NAN];
        let mut folded = matrix.clone();
        assert!(fold_analog_balance(&file, [&mut folded], &mut as_shot));
        assert_eq!(as_shot[..3], [2.0, 1.0, 2.0]);

        let plain = writer.tiff(vec![white_xy()]);
        let mut unchanged = matrix.clone();
        assert!(!fold_analog_balance(&plain, [&mut unchanged], &mut as_shot));
        assert_eq!(unchanged, matrix);
    }

    fn rationals(values: &[f64]) -> Vec<(i64, i64)> {
        values
            .iter()
            .map(|value| ((value * 10000.0).round() as i64, 10000))
            .collect()
    }

    const CM_A: [f64; 9] = [0.65, -0.12, -0.05, -0.38, 1.12, 0.29, -0.05, 0.17, 0.62];
    const CM_D65: [f64; 9] = [0.86, -0.32, -0.04, -0.42, 1.26, 0.18, -0.08, 0.21, 0.60];
    const CC_1: [f64; 9] = [1.05, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.95];
    const CC_2: [f64; 9] = [0.98, 0.01, 0.0, 0.0, 1.0, 0.0, 0.0, -0.02, 1.04];

    fn calibrated_dng(writer: &Writer, signatures: (Option<&str>, Option<&str>)) -> Vec<u8> {
        let mut fields = vec![
            writer.field_bytes(DNG_VERSION, 1, &[1, 6, 0, 0]),
            writer.field_rationals(COLOR_MATRIX[0], true, &rationals(&CM_A)),
            writer.field_rationals(COLOR_MATRIX[1], true, &rationals(&CM_D65)),
            writer.field_rationals(CAMERA_CALIBRATION[0], true, &rationals(&CC_1)),
            writer.field_rationals(CAMERA_CALIBRATION[1], true, &rationals(&CC_2)),
            writer.field_u16(CALIBRATION_ILLUMINANT[0], &[17]),
            writer.field_u16(CALIBRATION_ILLUMINANT[1], &[21]),
            writer.field_rationals(ANALOG_BALANCE, false, &[(2, 1), (1, 1), (3, 2)]),
            writer.field_rationals(AS_SHOT_WHITE_XY, false, &[(3457, 10000), (3585, 10000)]),
        ];
        if let Some(text) = signatures.0 {
            fields.push(writer.field_ascii(CAMERA_CALIBRATION_SIGNATURE, text));
        }
        if let Some(text) = signatures.1 {
            fields.push(writer.field_ascii(PROFILE_CALIBRATION_SIGNATURE, text));
        }
        writer.tiff(fields)
    }

    /// `AB * CC * CM`, written out by hand.
    fn folded(balance: [f64; 3], calibration: &[f64; 9], color: &[f64; 9]) -> [[f32; 3]; 3] {
        std::array::from_fn(|row| {
            std::array::from_fn(|column| {
                let sum: f64 = (0..3)
                    .map(|k| calibration[row * 3 + k] * color[k * 3 + column])
                    .sum();
                (balance[row] * sum) as f32
            })
        })
    }

    #[test]
    fn folds_the_balance_and_each_calibration_into_its_colour_matrix() {
        let writer = Writer {
            little_endian: false,
        };
        let identity = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        let balance = [2.0, 1.0, 1.5];
        for (signatures, applied) in [
            ((None, None), true),
            (
                (Some("com.example camera"), Some("com.example camera")),
                true,
            ),
            ((Some("com.example camera"), None), false),
            ((Some("com.example camera"), Some("another body")), false),
        ] {
            let colour = dng_colour(&calibrated_dng(&writer, signatures)).expect("colour");
            let (cc_1, cc_2) = if applied {
                (CC_1, CC_2)
            } else {
                (identity, identity)
            };
            assert_eq!(colour.calibrations.len(), 2);
            assert_eq!(colour.calibrations[0].illuminant, 17);
            assert_eq!(colour.calibrations[1].illuminant, 21);
            for (actual, expected) in [
                (
                    colour.calibrations[0].color_matrix,
                    folded(balance, &cc_1, &CM_A),
                ),
                (
                    colour.calibrations[1].color_matrix,
                    folded(balance, &cc_2, &CM_D65),
                ),
            ] {
                for (a, e) in actual.iter().flatten().zip(expected.iter().flatten()) {
                    assert!(
                        (a - e).abs() < 1e-6,
                        "{signatures:?}: {actual:?} vs {expected:?}"
                    );
                }
            }
            let white = colour.as_shot_white.expect("as-shot white");
            assert!((white.x - 0.3457).abs() < 1e-9 && (white.y - 0.3585).abs() < 1e-9);
        }
    }

    #[test]
    fn colour_is_read_only_from_a_three_colour_dng() {
        let writer = Writer {
            little_endian: true,
        };
        let four_colour = writer.tiff(vec![
            writer.field_bytes(DNG_VERSION, 1, &[1, 4, 0, 0]),
            writer.field_rationals(COLOR_MATRIX[0], true, &rationals(&[0.5; 12])),
        ]);
        assert_eq!(dng_colour(&four_colour), None);
        let not_dng = writer.tiff(vec![writer.field_rationals(
            COLOR_MATRIX[0],
            true,
            &rationals(&CM_D65),
        )]);
        assert_eq!(dng_colour(&not_dng), None);
        let single = writer.tiff(vec![
            writer.field_bytes(DNG_VERSION, 1, &[1, 4, 0, 0]),
            writer.field_rationals(COLOR_MATRIX[0], true, &rationals(&CM_D65)),
            writer.field_rationals(AS_SHOT_NEUTRAL, false, &[(1, 2), (1, 1), (1, 2)]),
            writer.field_rationals(AS_SHOT_WHITE_XY, false, &[(3127, 10000), (3290, 10000)]),
        ]);
        let colour = dng_colour(&single).expect("colour");
        assert_eq!(
            colour.calibrations,
            [image_domain::IlluminantCalibration {
                illuminant: 0,
                white: None,
                color_matrix: folded(
                    [1.0; 3],
                    &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                    &CM_D65
                ),
            }]
        );
        assert_eq!(colour.as_shot_white, None);
    }

    /// IlluminantData: data type 0, then `x` and `y` as RATIONALs, in the
    /// file's byte order.
    fn illuminant_data(writer: &Writer, data_type: u16, xy: (u32, u32)) -> Vec<u8> {
        let mut bytes = writer.u16(data_type).to_vec();
        for numerator in [xy.0, xy.1] {
            bytes.extend(writer.u32(numerator));
            bytes.extend(writer.u32(10000));
        }
        bytes
    }

    #[test]
    fn reads_a_third_calibration_and_an_other_illuminants_white() {
        for little_endian in [true, false] {
            let writer = Writer { little_endian };
            let cm_f2: [f64; 9] = [0.72, -0.20, -0.06, -0.40, 1.18, 0.24, -0.07, 0.19, 0.58];
            let file = writer.tiff(vec![
                writer.field_bytes(DNG_VERSION, 1, &[1, 6, 0, 0]),
                writer.field_rationals(COLOR_MATRIX[0], true, &rationals(&CM_A)),
                writer.field_rationals(COLOR_MATRIX[1], true, &rationals(&CM_D65)),
                writer.field_rationals(COLOR_MATRIX[2], true, &rationals(&cm_f2)),
                writer.field_rationals(CAMERA_CALIBRATION[2], true, &rationals(&CC_2)),
                writer.field_u16(CALIBRATION_ILLUMINANT[0], &[17]),
                writer.field_u16(CALIBRATION_ILLUMINANT[1], &[255]),
                writer.field_u16(CALIBRATION_ILLUMINANT[2], &[255]),
                writer.field_bytes(
                    ILLUMINANT_DATA[1],
                    7,
                    &illuminant_data(&writer, 0, (3127, 3290)),
                ),
                writer.field_bytes(
                    ILLUMINANT_DATA[2],
                    7,
                    &illuminant_data(&writer, 1, (3727, 3753)),
                ),
            ]);
            let colour = dng_colour(&file).expect("colour");
            let identity = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
            assert_eq!(colour.calibrations.len(), 3);
            let [first, second, third] = colour.calibrations[..] else {
                unreachable!()
            };
            assert_eq!((first.illuminant, first.white), (17, None));
            let white = second.white.expect("an x-y white");
            assert_eq!(second.illuminant, 255);
            assert!((white.x - 0.3127).abs() < 1e-9 && (white.y - 0.3290).abs() < 1e-9);
            // A spectral IlluminantData is not read.
            assert_eq!((third.illuminant, third.white), (255, None));
            assert_eq!(third.color_matrix, folded([1.0; 3], &CC_2, &cm_f2));
            assert_eq!(second.color_matrix, folded([1.0; 3], &identity, &CM_D65));
        }
    }
}
