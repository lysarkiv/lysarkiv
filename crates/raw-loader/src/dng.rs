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
/// camera channel), as the DNG specification's `AB · CC · CM` does: the
/// rawler 0.7 colour matrices leave it out. `CameraCalibration` is not
/// applied.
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
}
