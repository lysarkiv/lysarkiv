//! How far each camera is supported (#275).
//!
//! - **Validated**: the body is in [`VALIDATED_BODIES`], with a pinned CC0
//!   fixture and reference develop in `fixtures/raw`. It gets the in-file
//!   lens corrections its maker's reader applies.
//! - **Opens**: any other file that decodes to an RGB colour filter array
//!   mosaic (2×2 Bayer or 6×6 X-Trans), or a LinearRaw DNG of one or three
//!   integer channels (#279, [`crate::CfaLayout::Linear`]). It develops
//!   fully with the
//!   decoder's colour matrix or a DCP, and no in-file corrections, except
//!   Fujifilm's FujiIFD lens profiles, which were applied to every RAF
//!   before the tiers existed and still are
//!   ([`crate::Maker::trusts_lens_data_for_all_bodies`]). The Info panel
//!   says "Camera not validated".
//! - **Unsupported**: the decoder or [`develop_input_refusal`] refuses it,
//!   with a reason for the banner.
//!
//! The formats themselves are listed in [`crate::formats`].

use rawler::RawImage;
use rawler::rawimage::{RawImageData, RawPhotometricInterpretation};

use crate::decoder::CameraRaw;
use crate::formats::SupportTier;
use crate::inspect::CaptureMetadata;
use crate::metadata::CameraMetadata;

/// A camera body with a pinned fixture and reference develop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidatedBody {
    /// The make and model as [`CameraMetadata`] reports them.
    pub make: &'static str,
    pub model: &'static str,
    /// Its pinned fixtures, file names in `fixtures/raw`.
    pub fixtures: &'static [&'static str],
}

/// Every validated body, sorted by make and model.
pub const VALIDATED_BODIES: [ValidatedBody; 6] = [
    ValidatedBody {
        make: "Canon",
        model: "EOS 5D",
        fixtures: &["canon-eos-5d-iso400.cr2"],
    },
    ValidatedBody {
        make: "Canon",
        model: "EOS 5D Mark II",
        fixtures: &["canon-eos-5d-mark-ii-iso800.cr2"],
    },
    ValidatedBody {
        make: "Fujifilm",
        model: "GFX 50R",
        fixtures: &["fujifilm-gfx-50r-iso100-compressed.raf"],
    },
    ValidatedBody {
        make: "Fujifilm",
        model: "X-Pro2",
        fixtures: &["fujifilm-x-pro2-iso500-compressed.raf"],
    },
    ValidatedBody {
        make: "Nikon",
        model: "Z 50",
        fixtures: &[
            "nikon-z-50-iso250-12bit-lossless.nef",
            "nikon-z-50-iso250-14bit-lossless.nef",
        ],
    },
    ValidatedBody {
        make: "Pentax",
        model: "K10D",
        fixtures: &["pentax-k10d-iso100.pef"],
    },
];

/// The tier of a camera that decodes: [`SupportTier::Validated`] for a
/// body in [`VALIDATED_BODIES`] (make and model compared
/// case-insensitively), else [`SupportTier::Opens`].
pub fn camera_tier(make: &str, model: &str) -> SupportTier {
    let (make, model) = (make.trim(), model.trim());
    if VALIDATED_BODIES
        .iter()
        .any(|body| body.make.eq_ignore_ascii_case(make) && body.model.eq_ignore_ascii_case(model))
    {
        SupportTier::Validated
    } else {
        SupportTier::Opens
    }
}

impl CameraMetadata {
    /// This decoded camera's tier: validated or opens.
    pub fn support_tier(&self) -> SupportTier {
        camera_tier(&self.make, &self.model)
    }
}

impl CaptureMetadata {
    /// This inspected camera's tier: validated or opens. A file that cannot
    /// be developed fails its inspection instead.
    pub fn support_tier(&self) -> SupportTier {
        camera_tier(&self.make, &self.model)
    }
}

impl CameraRaw {
    /// [`CameraMetadata::support_tier`].
    pub fn support_tier(&self) -> SupportTier {
        self.metadata().support_tier()
    }
}

/// Why a decoded frame cannot be developed, for the banner; `None` when it
/// is an RGB colour filter array mosaic the developer reads (one sample per
/// pixel, a 2×2 Bayer or 6×6 X-Trans pattern), or a LinearRaw DNG of one or
/// three integer channels (#279: Apple ProRAW, film scans). Checked at
/// decode and inspection, so such a file is unsupported in the Library, not
/// a failure in Develop. `file` is the whole file, to tell a DNG from
/// another container.
pub(crate) fn develop_input_refusal(raw: &RawImage, file: &[u8]) -> Option<String> {
    match &raw.photometric {
        RawPhotometricInterpretation::LinearRaw if !crate::dng::is_dng(file) => Some(
            "demosaiced (LinearRaw) raws from a camera container, such as Canon sRAW and \
             mRAW, are not supported"
                .to_owned(),
        ),
        RawPhotometricInterpretation::LinearRaw if !matches!(raw.cpp, 1 | 3) => Some(format!(
            "{}-component LinearRaw DNGs are not supported",
            raw.cpp
        )),
        RawPhotometricInterpretation::LinearRaw => match raw.data {
            RawImageData::Integer(_) => None,
            RawImageData::Float(_) => Some(
                "floating-point LinearRaw DNGs (such as HDR merges) are not supported yet"
                    .to_owned(),
            ),
        },
        RawPhotometricInterpretation::BlackIsZero => Some(
            "monochrome raws (a sensor without a colour filter array) are not supported".to_owned(),
        ),
        RawPhotometricInterpretation::Cfa(_) if raw.cpp != 1 => Some(format!(
            "{}-component raws (such as sRAW and mRAW) are not supported",
            raw.cpp
        )),
        RawPhotometricInterpretation::Cfa(config) => {
            let (width, height) = (config.cfa.width, config.cfa.height);
            let pattern = matches!((width, height), (2, 2) | (6, 6));
            (!pattern || !config.cfa.is_rgb()).then(|| {
                format!(
                    "the {width}×{height} {} colour filter array is not supported",
                    config.cfa.name
                )
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validated_bodies_are_sorted_and_have_fixtures() {
        for pair in VALIDATED_BODIES.windows(2) {
            assert!(
                (pair[0].make, pair[0].model) < (pair[1].make, pair[1].model),
                "{pair:?}"
            );
        }
        for body in VALIDATED_BODIES {
            assert!(!body.fixtures.is_empty(), "{body:?}");
        }
    }

    #[test]
    fn the_format_list_covers_every_rawler_extension() {
        let ours: Vec<&str> = crate::formats::raw_extensions().collect();
        let rawler: Vec<String> = rawler::decoders::supported_extensions()
            .iter()
            .map(|extension| extension.to_ascii_lowercase())
            .collect();
        for extension in &rawler {
            assert!(ours.contains(&extension.as_str()), "{extension} is missing");
        }
        let extra: Vec<&str> = ours
            .iter()
            .copied()
            .filter(|extension| !rawler.iter().any(|other| other == extension))
            .collect();
        // Sony's older containers, which rawler's ARW decoder reads.
        // format-list: ok (the registry's additions)
        assert_eq!(extra, ["sr2", "srf"]);
    }

    #[test]
    fn a_format_is_validated_exactly_when_a_validated_body_uses_it() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
        let sums = std::fs::read_to_string(root.join("SHA256SUMS")).expect("SHA256SUMS");
        let mut validated = std::collections::BTreeSet::new();
        for body in VALIDATED_BODIES {
            for fixture in body.fixtures {
                let format = crate::formats::raw_format_of(std::path::Path::new(fixture))
                    .unwrap_or_else(|| panic!("{fixture} is not an accepted format"));
                validated.insert(format.extension);
                assert!(
                    root.join(fixture).is_file(),
                    "{fixture} is not in fixtures/raw"
                );
                assert!(
                    sums.lines()
                        .any(|line| line.ends_with(&format!("  {fixture}"))),
                    "{fixture} is not in SHA256SUMS"
                );
            }
        }
        for format in crate::RAW_FORMATS {
            assert_eq!(
                format.tier == SupportTier::Validated,
                validated.contains(format.extension),
                "{format:?}"
            );
        }
    }

    #[test]
    fn only_listed_bodies_are_validated() {
        assert_eq!(camera_tier("Nikon", "Z 50"), SupportTier::Validated);
        assert_eq!(camera_tier(" fujifilm ", "x-pro2"), SupportTier::Validated);
        assert_eq!(camera_tier("Fujifilm", "X-Pro1"), SupportTier::Opens);
        assert_eq!(camera_tier("Nikon", "Z 5"), SupportTier::Opens);
        assert_eq!(
            camera_tier("Canon", "EOS 5D Mark II"),
            SupportTier::Validated
        );
        assert_eq!(camera_tier("Canon", "EOS 5D"), SupportTier::Validated);
        assert_eq!(camera_tier("Canon", "EOS 5D Mark III"), SupportTier::Opens);
        assert_eq!(camera_tier("Canon", "EOS-1D Mark II"), SupportTier::Opens);
        assert_eq!(camera_tier("", ""), SupportTier::Opens);
    }
}
