//! The DNG tags this crate reads beyond `rawler` (#279).

use crate::details::tiff::Tiff;

const DNG_VERSION: u16 = 0xc612;
const BASELINE_EXPOSURE: u16 = 0xc62a;
const BASELINE_EXPOSURE_OFFSET: u16 = 0xc7a5;
const ANALOG_BALANCE: u16 = 0xc627;

/// Whether the file is a DNG: a TIFF whose IFD0 has `DNGVersion`, which is
/// also how `rawler` picks its DNG decoder.
pub(crate) fn is_dng(file: &[u8]) -> bool {
    Tiff::parse(file)
        .and_then(|tiff| tiff.first_ifd())
        .is_some_and(|ifd| ifd.entry(DNG_VERSION).is_some())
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
}
