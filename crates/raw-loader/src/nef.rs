//! Project-owned reads of NEF values that `rawler` does not expose (#274).
//!
//! A NEF is a TIFF file. IFD0 holds `Make` (`0x010F`), `Model` (`0x0110`),
//! the `ExifIFD` pointer (`0x8769`) and `SubIFDs` (`0x014A`), one of which
//! is the raw image. The `ExifIFD`'s `MakerNote` (`0x927C`) is Nikon's (see
//! `details/nikon.rs` for its layout). In it:
//!
//! - `CropArea` (`0x0045`), four `SHORT`s: left, top, width and height of
//!   the image area the camera's JPEG shows. `rawler` crops the developed
//!   frame to it, so the frame of a photo taken at 1:1 or 16:9 is already
//!   that shape; [`aspect_ratio`] reports it.
//! - `0x0051`, a binary record whose little-endian `u16` at byte 10 is the
//!   `NEFCompression` of the Z bodies; 13 and 14 are the High Efficiency
//!   (TicoRAW) modes, which `rawler` cannot decode ([`unsupported_compression`]).
//!
//! The raw SubIFD holds `NikonNEFInfo` (`0xC7D5`): `Nikon\0`, a four-byte
//! version and a TIFF structure (offsets relative to its header) with binary
//! records, read in that structure's byte order:
//!
//! - `DistortionInfo` (`0x0005`): `"0100"` at 0; the correction mode at 4
//!   (1 "On (Optional)", 3 "On (Required)", 0 none); a signed-rational
//!   normalisation radius in millimetres at 8 (21.6, the FX half-diagonal,
//!   in every reviewed file); a `u32` term count at 16 (4); signed-rational
//!   coefficients at 20, 28, 36 and 44 (the last zero); and at 64 a signed
//!   rational `q`, the camera's zoom.
//! - `0x0008`: `"0100"` at 0, then the optical centre's offset from the
//!   image area's centre in pixels, signed rationals x (right) at 4 and y
//!   (down) at 12. It is where in-body stabilisation left the sensor.
//!
//! Tag ids and the names `DistortionInfo`, `DistortionCorrection` and
//! `RadialDistortionCoefficient1`–`3` follow ExifTool's published Nikon
//! tag table; the field layout was read from exiftool's verbose dumps of
//! the reviewed files, used only as a black box. LightCraft's notes on this
//! tag (MIT/Apache-2.0, `docs/legal/technology-register.md`) described the
//! model; we adopted facts only and validated it ourselves.
//!
//! **The model.** From a point of the corrected image at radius `r` from
//! the optical centre to where it was recorded:
//!
//! ```text
//! ρ = r / half-diagonal of the image area
//! r_recorded = r · (1 + c₃ρ² + c₂ρ⁴ + c₁ρ⁶) / (1 + q)
//! ```
//!
//! with `c₁…c₃` the coefficients at 20, 28 and 36: the highest power is
//! stored first. We matched our uncorrected render of nine NEFs from six
//! bodies against the camera's own corrected JPEG (normalised
//! cross-correlation of the log-luminance detail, about 1,500 to 8,800
//! patches each): the Z 50 fixtures, a Z 30 at 40 mm and a Z fc at 50 mm
//! (the Z 50's sensor, so the half-diagonal holds for DX), a Z 6II, a
//! Z 8 with a −25.7 px sensor shift and a Z 9 at 18 mm. Outside the wide end of zooms the
//! median error is 0.4 to 1.1 px at full size; the other orders and radius
//! units are 2 to 25 times worse. `1 / (1 + q)` matches the free-fitted
//! zoom to within 0.0001.
//!
//! **The residual.** At their wide end Nikon's native Z zooms keep a
//! smooth edge error the recorded terms do not describe. In the Z 50
//! fixtures (kit lens at 20 mm) our corrected develop places detail 2.4,
//! 8.5 and 11.2 px farther from the centre than the camera's JPEG at 0.5,
//! 0.7 and 0.9 half-diagonals (full size), where uncorrected it sits 5.8,
//! 20.6 and 32.5 px closer: about two thirds of the barrel is removed and
//! the median shift over the frame drops from 6.1–6.6 px to 2.3 px.
//! LightCraft reports the same of the Z 24-70 at 24 mm; the rest is not
//! in any field we can read.
//!
//! **What is applied.** Only bodies in [`VALIDATED_BODIES`], at their full
//! image area (no in-camera crop), in a known layout (version `"0100"`,
//! mode 1 or 3, the 21.6 mm radius, four terms with the last zero) and with
//! the optical centre within [`MAX_CENTRE_OFFSET`] of the frame's (our warp
//! is centred). Vignetting (`0x0006`) and `0x0007` (perhaps lateral
//! chromatic aberration) are not read: their models are unknown.

use crate::details::nikon::maker_note;
use crate::details::tiff::{Ifd, Tiff, UNDEFINED};
use crate::lens::{DistortionPolynomial, EmbeddedLensData};
use crate::metadata::AspectRatio;

const MAKE: u16 = 0x010f;
const MODEL: u16 = 0x0110;
const SUB_IFDS: u16 = 0x014a;
const PHOTOMETRIC: u16 = 0x0106;
const PHOTOMETRIC_RGB: u16 = 2;
const EXIF_IFD: u16 = 0x8769;
const MAKER_NOTE: u16 = 0x927c;
const NEF_INFO: u16 = 0xc7d5;
/// In the maker note.
const CROP_AREA: u16 = 0x0045;
const MAKER_NOTES_0X51: u16 = 0x0051;
/// The byte of `0x0051` holding `NEFCompression`.
const NEF_COMPRESSION_AT: usize = 10;
/// In `NikonNEFInfo`.
const DISTORTION_INFO: u16 = 0x0005;
const OPTICAL_CENTRE: u16 = 0x0008;
const NEF_INFO_MAGIC: &[u8] = b"Nikon\0";
/// `NikonNEFInfo`'s TIFF header, after the magic and version.
const NEF_INFO_TIFF: usize = 10;
const RECORD_VERSION: &[u8] = b"0100";
const DISTORTION_RECORD_LEN: usize = 72;
const MODE_OPTIONAL: u8 = 1;
const MODE_REQUIRED: u8 = 3;
/// The normalisation radius every reviewed file records, in millimetres.
const RADIUS_MM: f64 = 21.6;
const TERMS: u32 = 4;
/// The largest optical-centre offset, in pixels, still corrected about the
/// frame's centre.
const MAX_CENTRE_OFFSET: f64 = 1.0;
/// The largest `|q|` treated as data rather than damage (the reviewed files
/// record −0.006 to 0.063).
const MAX_ZOOM: f64 = 0.2;

/// A body whose recorded distortion was checked against its own JPEGs: the
/// IFD0 `Model` and its full image area in pixels.
struct ValidatedBody {
    model: &'static str,
    image_area: (u16, u16),
}

/// The bodies whose recorded distortion is applied, with the image area
/// their record was checked at. A matching record on another body opens,
/// uncorrected, until its files are checked. They are the Nikon bodies of
/// [`crate::VALIDATED_BODIES`] (a test keeps the two lists equal), and
/// [`crate::Maker::embedded_lens_data`] gives no lens data to a Nikon body
/// that is not validated.
const VALIDATED_BODIES: [ValidatedBody; 1] = [ValidatedBody {
    model: "NIKON Z 50",
    image_area: (5568, 3712),
}];

/// The aspect ratios a Nikon crop area is reported as.
const ASPECTS: [(u16, u16); 5] = [(3, 2), (1, 1), (16, 9), (5, 4), (4, 3)];
/// How close a crop area's aspect must be to one of [`ASPECTS`].
const ASPECT_TOLERANCE: f64 = 0.01;

/// IFD0 of a Nikon NEF; `None` for other files.
fn nikon_ifd0(file: &[u8]) -> Option<Ifd<'_>> {
    let ifd0 = Tiff::parse(file)?.first_ifd()?;
    let make = ifd0.entry(MAKE)?.text()?;
    make.to_ascii_uppercase()
        .starts_with("NIKON")
        .then_some(ifd0)
}

/// The Nikon maker note of a NEF.
fn nef_maker_note(file: &[u8]) -> Option<Ifd<'_>> {
    let ifd0 = nikon_ifd0(file)?;
    let note = ifd0.sub_ifd(EXIF_IFD)?.entry(MAKER_NOTE)?;
    (note.field_type == UNDEFINED).then_some(())?;
    maker_note(note.data)
}

/// `CropArea`'s width and height.
fn crop_size(file: &[u8]) -> Option<(u16, u16)> {
    let crop = nef_maker_note(file)?.entry(CROP_AREA)?;
    if crop.count != 4 {
        return None;
    }
    let size = |index| u16::try_from(crop.int(index)?).ok().filter(|v| *v > 0);
    Some((size(2)?, size(3)?))
}

/// The image area's aspect ratio a NEF records (`CropArea`), in stored
/// orientation, when it is one of [`ASPECTS`]; `None` for other files and
/// for missing, malformed or unusual crop areas.
pub(crate) fn aspect_ratio(file: &[u8]) -> Option<AspectRatio> {
    let (width, height) = crop_size(file)?;
    let ratio = f64::from(width) / f64::from(height);
    ASPECTS
        .iter()
        .flat_map(|&(w, h)| [(w, h), (h, w)])
        .find(|&(w, h)| (ratio / (f64::from(w) / f64::from(h)) - 1.0).abs() <= ASPECT_TOLERANCE)
        .and_then(|(w, h)| AspectRatio::new(w, h))
}

/// Why `rawler` cannot decode a NEF's compression, when it is a High
/// Efficiency one; `None` for other files and modes.
pub(crate) fn unsupported_compression(file: &[u8]) -> Option<String> {
    let entry = nef_maker_note(file)?.entry(MAKER_NOTES_0X51)?;
    let code = u16::from_le_bytes(
        entry
            .data
            .get(NEF_COMPRESSION_AT..NEF_COMPRESSION_AT + 2)?
            .try_into()
            .ok()?,
    );
    match code {
        13 => Some("High Efficiency NEF (TicoRAW) compression is not supported".into()),
        14 => Some("High Efficiency* NEF (TicoRAW) compression is not supported".into()),
        _ => None,
    }
}

/// Why a Nikon Scan `.nef` is refused: it is a film scanner's RGB image
/// (a COOLSCAN, #275), not a camera raw. Recognised by the scanner's
/// model name, or by an RGB IFD0 with no raw `SubIFDs`. `None` for other
/// files.
pub(crate) fn film_scan(file: &[u8]) -> Option<String> {
    let ifd0 = nikon_ifd0(file)?;
    let model = ifd0.entry(MODEL).and_then(|entry| entry.text());
    let named = model
        .as_deref()
        .is_some_and(|model| model.to_ascii_uppercase().contains("COOLSCAN"));
    let rgb_without_raw = ifd0.entry(SUB_IFDS).is_none()
        && ifd0.entry(PHOTOMETRIC).and_then(|entry| entry.uint16()) == Some(PHOTOMETRIC_RGB);
    (named || rgb_without_raw).then(|| {
        format!(
            "{} is a film scan from Nikon Scan, not a camera raw",
            model.unwrap_or_else(|| "this NEF".to_owned())
        )
    })
}

/// The lens corrections a NEF records that this crate applies: Nikon's
/// distortion polynomial, on a validated body at its full image area (see
/// the module documentation). Empty for other files and for missing,
/// malformed, unvalidated or unrecognised data.
pub(crate) fn embedded_lens_data(file: &[u8]) -> EmbeddedLensData {
    EmbeddedLensData {
        distortion_polynomial: distortion(file),
        ..EmbeddedLensData::default()
    }
}

fn distortion(file: &[u8]) -> Option<DistortionPolynomial> {
    let ifd0 = nikon_ifd0(file)?;
    let model = ifd0.entry(MODEL)?.text()?;
    let body = VALIDATED_BODIES.iter().find(|body| body.model == model)?;
    if crop_size(file)? != body.image_area {
        return None;
    }
    let info = ifd0
        .sub_ifds(SUB_IFDS)
        .find_map(|raw| raw.entry(NEF_INFO))
        .filter(|entry| entry.field_type == UNDEFINED)?
        .data;
    if !info.starts_with(NEF_INFO_MAGIC) {
        return None;
    }
    let records = Tiff::parse(info.get(NEF_INFO_TIFF..)?)?.first_ifd()?;
    let record = |tag| {
        records
            .entry(tag)
            .filter(|entry| entry.field_type == UNDEFINED)
            .filter(|entry| entry.data.starts_with(RECORD_VERSION))
            .map(|entry| (entry.data, entry.as_tiff()))
    };
    let (bytes, distortion) = record(DISTORTION_INFO)?;
    if bytes.len() < DISTORTION_RECORD_LEN
        || !matches!(bytes[4], MODE_OPTIONAL | MODE_REQUIRED)
        || (distortion.srational_at(8)? - RADIUS_MM).abs() > 0.05
        || distortion.u32_at(16)? != TERMS
        || distortion.srational_at(44)? != 0.0
    {
        return None;
    }
    let (_, centre) = record(OPTICAL_CENTRE)?;
    if centre.srational_at(4)?.abs() > MAX_CENTRE_OFFSET
        || centre.srational_at(12)?.abs() > MAX_CENTRE_OFFSET
    {
        return None;
    }
    let zoom = distortion.srational_at(64)?;
    if zoom.abs() > MAX_ZOOM {
        return None;
    }
    let (width, height) = body.image_area;
    let half_diagonal = 0.5 * f64::from(width).hypot(f64::from(height));
    DistortionPolynomial::new(
        half_diagonal,
        [
            distortion.srational_at(36)?,
            distortion.srational_at(28)?,
            distortion.srational_at(20)?,
        ],
        1.0 / (1.0 + zoom),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::details::nikon::tests::note;
    use crate::details::tiff::LONG;
    use crate::details::tiff::build::{Field, Writer};

    /// The Z 50 14-bit fixture's `DistortionInfo`.
    fn distortion_record(writer: &Writer) -> Vec<u8> {
        let mut record = b"0100".to_vec();
        record.extend([MODE_REQUIRED, 1, 0, 0]);
        let rational = |numerator: i32, denominator: i32| {
            let mut bytes = writer.u32(numerator as u32).to_vec();
            bytes.extend(writer.u32(denominator as u32));
            bytes
        };
        record.extend(rational(88_474, 4096));
        record.extend(writer.u32(TERMS));
        record.extend(rational(26_123, 1 << 20));
        record.extend(rational(4_260, 1 << 20));
        record.extend(rational(-46_134, 1 << 20));
        record.extend(rational(0, 1));
        record.extend(rational(0, 1));
        record.extend([0; 4]);
        record.extend(rational(-5_684, 1 << 20));
        record.extend([0; 12]);
        assert_eq!(record.len(), 84);
        record
    }

    fn centre_record(writer: &Writer, x: (i32, i32), y: (i32, i32)) -> Vec<u8> {
        let mut record = b"0100".to_vec();
        for (numerator, denominator) in [x, y] {
            record.extend(writer.u32(numerator as u32));
            record.extend(writer.u32(denominator as u32));
        }
        record
    }

    struct Nef {
        model: &'static str,
        crop: [u16; 4],
        distortion: Option<Vec<u8>>,
        centre: Option<Vec<u8>>,
        compression: u16,
    }

    fn z50(writer: &Writer) -> Nef {
        Nef {
            model: "NIKON Z 50",
            crop: [16, 8, 5568, 3712],
            distortion: Some(distortion_record(writer)),
            centre: Some(centre_record(writer, (0, 256), (0, 256))),
            compression: 3,
        }
    }

    /// A NEF's metadata skeleton: IFD0 with `Make`, `Model`, an `ExifIFD`
    /// with a Nikon maker note and two `SubIFDs` (a preview, then the raw
    /// image with `NikonNEFInfo`).
    fn nef(little_endian: bool, build: impl FnOnce(&Writer) -> Nef) -> Vec<u8> {
        let writer = Writer { little_endian };
        let nef = build(&writer);
        let mut out = if little_endian {
            b"II*\0".to_vec()
        } else {
            b"MM\0*".to_vec()
        };
        out.extend([0; 4]);
        let mut record_0x51 = vec![0_u8; 24];
        record_0x51[NEF_COMPRESSION_AT..NEF_COMPRESSION_AT + 2]
            .copy_from_slice(&nef.compression.to_le_bytes());
        let maker_note = note(
            little_endian,
            vec![
                writer.field_u16(CROP_AREA, &nef.crop),
                writer.field_bytes(MAKER_NOTES_0X51, UNDEFINED, &record_0x51),
            ],
        );
        let exif_at = writer.ifd(
            &mut out,
            0,
            &mut [writer.field_bytes(MAKER_NOTE, UNDEFINED, &maker_note)],
        );
        let preview_at = writer.ifd(&mut out, 0, &mut [writer.field_u32(0x00fe, 1)]);
        let mut records = Vec::new();
        if let Some(distortion) = &nef.distortion {
            records.push(writer.field_bytes(DISTORTION_INFO, UNDEFINED, distortion));
        }
        if let Some(centre) = &nef.centre {
            records.push(writer.field_bytes(OPTICAL_CENTRE, UNDEFINED, centre));
        }
        let mut info = NEF_INFO_MAGIC.to_vec();
        info.extend([1, 1, 0, 0]);
        if !records.is_empty() {
            info.extend(writer.tiff(records));
        }
        let raw_at = writer.ifd(
            &mut out,
            0,
            &mut [
                writer.field_u32(0x00fe, 0),
                writer.field_bytes(NEF_INFO, UNDEFINED, &info),
            ],
        );
        let sub_ifds: Vec<u8> = [preview_at, raw_at]
            .iter()
            .flat_map(|at| writer.u32(*at))
            .collect();
        let ifd0_at = writer.ifd(
            &mut out,
            0,
            &mut [
                writer.field_ascii(MAKE, "NIKON CORPORATION"),
                writer.field_ascii(MODEL, nef.model),
                Field {
                    tag: SUB_IFDS,
                    field_type: LONG,
                    count: 2,
                    value: sub_ifds,
                },
                writer.field_u32(EXIF_IFD, exif_at),
            ],
        );
        out[4..8].copy_from_slice(&writer.u32(ifd0_at));
        out
    }

    #[test]
    fn reads_the_z_50_distortion_in_either_byte_order() {
        for little_endian in [true, false] {
            let lens = embedded_lens_data(&nef(little_endian, z50));
            let polynomial = lens.distortion_polynomial.expect("a polynomial");
            assert!((polynomial.reference_radius() - 0.5 * 5568_f64.hypot(3712.0)).abs() < 1e-9);
            let [t1, t2, t3] = polynomial.terms();
            assert!((t1 - -46_134.0 / 1_048_576.0).abs() < 1e-12);
            assert!((t2 - 4_260.0 / 1_048_576.0).abs() < 1e-12);
            assert!((t3 - 26_123.0 / 1_048_576.0).abs() < 1e-12);
            assert!((polynomial.scale() - 1.0 / (1.0 - 5_684.0 / 1_048_576.0)).abs() < 1e-12);
            assert_eq!(lens.distortion, None);
            assert_eq!(lens.vignetting, None);
            assert_eq!(lens.chromatic, None);
            assert_eq!(
                aspect_ratio(&nef(little_endian, z50)),
                AspectRatio::new(3, 2)
            );
            assert_eq!(unsupported_compression(&nef(little_endian, z50)), None);
        }
    }

    #[test]
    fn other_bodies_crops_layouts_and_shifted_centres_are_not_corrected() {
        let none = |build: &dyn Fn(&Writer) -> Nef| {
            embedded_lens_data(&nef(true, build)).distortion_polynomial
        };
        assert!(none(&z50).is_some());
        assert_eq!(
            none(&|w| Nef {
                model: "NIKON Z 30",
                ..z50(w)
            }),
            None
        );
        assert_eq!(
            none(&|w| Nef {
                crop: [944, 8, 3712, 3712],
                ..z50(w)
            }),
            None
        );
        assert_eq!(
            none(&|w| Nef {
                centre: Some(centre_record(w, (-90, 1), (18, 1))),
                ..z50(w)
            }),
            None
        );
        assert_eq!(
            none(&|w| Nef {
                centre: None,
                ..z50(w)
            }),
            None
        );
        let edited = |at: usize, bytes: Vec<u8>| {
            move |w: &Writer| {
                let mut nef = z50(w);
                let record = nef.distortion.as_mut().expect("record");
                record[at..at + bytes.len()].copy_from_slice(&bytes);
                nef
            }
        };
        // No correction, another version, radius, term count, a fourth term,
        // a huge zoom and a huge coefficient.
        assert_eq!(none(&edited(4, vec![0])), None);
        assert_eq!(none(&edited(0, b"0200".to_vec())), None);
        assert_eq!(none(&edited(8, 88_000_u32.to_le_bytes().to_vec())), None);
        assert_eq!(none(&edited(16, 3_u32.to_le_bytes().to_vec())), None);
        assert_eq!(none(&edited(44, 1_u32.to_le_bytes().to_vec())), None);
        assert_eq!(
            none(&edited(64, (-300_000_i32).to_le_bytes().to_vec())),
            None
        );
        assert_eq!(
            none(&edited(20, (2_000_000_i32).to_le_bytes().to_vec())),
            None
        );
        assert!(none(&edited(4, vec![MODE_OPTIONAL])).is_some());
        let short = |w: &Writer| Nef {
            distortion: Some(distortion_record(w)[..60].to_vec()),
            ..z50(w)
        };
        assert_eq!(none(&short), None);
    }

    #[test]
    fn the_corrected_bodies_are_the_validated_nikon_bodies() {
        let corrected: Vec<&str> = VALIDATED_BODIES
            .iter()
            .map(|body| body.model.trim_start_matches("NIKON "))
            .collect();
        let validated: Vec<&str> = crate::VALIDATED_BODIES
            .iter()
            .filter(|body| crate::Maker::from_make(body.make) == crate::Maker::Nikon)
            .map(|body| body.model)
            .collect();
        assert_eq!(corrected, validated);
    }

    #[test]
    fn crop_areas_report_their_aspect() {
        let aspect = |crop: [u16; 4]| aspect_ratio(&nef(true, |w| Nef { crop, ..z50(w) }));
        assert_eq!(aspect([944, 8, 3712, 3712]), AspectRatio::new(1, 1));
        assert_eq!(aspect([16, 300, 5568, 3128]), AspectRatio::new(16, 9));
        assert_eq!(aspect([16, 8, 3712, 5568]), AspectRatio::new(2, 3));
        assert_eq!(aspect([16, 8, 5000, 3712]), None);
        assert_eq!(aspect([16, 8, 0, 3712]), None);
    }

    #[test]
    fn high_efficiency_compression_is_named() {
        for (code, expected) in [(13, true), (14, true), (3, false), (1, false)] {
            let file = nef(true, |w| Nef {
                compression: code,
                ..z50(w)
            });
            assert_eq!(unsupported_compression(&file).is_some(), expected, "{code}");
        }
    }

    #[test]
    fn film_scans_are_named_and_camera_nefs_are_not() {
        assert_eq!(film_scan(&nef(true, z50)), None);
        let coolscan = nef(false, |w| Nef {
            model: "Nikon COOLSCAN V ED",
            ..z50(w)
        });
        assert_eq!(
            film_scan(&coolscan).as_deref(),
            Some("Nikon COOLSCAN V ED is a film scan from Nikon Scan, not a camera raw")
        );
        let writer = Writer {
            little_endian: true,
        };
        let rgb = writer.tiff(vec![
            writer.field_ascii(MAKE, "Nikon"),
            writer.field_ascii(MODEL, "Nikon SUPER SCAN"),
            writer.field_u16(PHOTOMETRIC, &[PHOTOMETRIC_RGB]),
        ]);
        assert!(film_scan(&rgb).is_some());
    }

    #[test]
    fn foreign_and_truncated_input_reads_as_nothing() {
        let good = nef(true, z50);
        for cut in 0..good.len() {
            let _ = embedded_lens_data(&good[..cut]);
            let _ = aspect_ratio(&good[..cut]);
            let _ = unsupported_compression(&good[..cut]);
            let _ = film_scan(&good[..cut]);
        }
        let mut pentax = good.clone();
        let make = pentax
            .windows(17)
            .position(|window| window == b"NIKON CORPORATION")
            .expect("make");
        pentax[make..make + 5].copy_from_slice(b"RICOH");
        assert_eq!(embedded_lens_data(&pentax), EmbeddedLensData::default());
        assert_eq!(aspect_ratio(&pentax), None);
        assert_eq!(
            embedded_lens_data(b"FUJIFILMCCD-RAW "),
            EmbeddedLensData::default()
        );
    }
}
