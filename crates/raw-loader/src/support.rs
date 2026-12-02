//! How far each camera is supported (#275).
//!
//! - **Validated**: the body is in [`VALIDATED_BODIES`], with a pinned CC0
//!   reference develop, and the file is in the format it was validated in
//!   and is not LinearRaw. The reference is either a fixture in
//!   `fixtures/raw`, checked by this crate's tests, or a file of the RAW
//!   corpus (`xtask/raw-corpus.json`, #281), downloaded by SHA-256 and
//!   checked by `cargo xtask raw-corpus`; a test there holds every body to
//!   one or the other. It gets the in-file lens
//!   corrections its maker's reader applies. The same body's DNG (a
//!   conversion, or a demosaiced LinearRaw one) holds other data and opens.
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

use std::path::Path;

use rawler::RawImage;
use rawler::rawimage::{RawImageData, RawPhotometricInterpretation};

use crate::decoder::CameraRaw;
use crate::formats::SupportTier;
use crate::inspect::CaptureMetadata;
use crate::metadata::CameraMetadata;

/// A camera body with a pinned reference develop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidatedBody {
    /// The make and model as [`CameraMetadata`] reports them.
    pub make: &'static str,
    pub model: &'static str,
    /// The format it is validated in: an extension, lower case.
    pub format: &'static str,
    /// Its pinned fixtures, file names in `fixtures/raw`. Empty for a body
    /// pinned in the RAW corpus instead (`xtask/raw-corpus.json`), whose
    /// files are not in the repository.
    pub fixtures: &'static [&'static str],
}

/// Every validated body, sorted by make and model.
// format-list: ok (each body's own format)
pub const VALIDATED_BODIES: [ValidatedBody; 14] = [
    ValidatedBody {
        make: "Canon",
        model: "EOS 20D",
        format: "cr2",
        fixtures: &[],
    },
    ValidatedBody {
        make: "Canon",
        model: "EOS 30D",
        format: "cr2",
        fixtures: &[],
    },
    ValidatedBody {
        make: "Canon",
        model: "EOS 5D",
        format: "cr2",
        fixtures: &["canon-eos-5d-iso400.cr2"],
    },
    ValidatedBody {
        make: "Canon",
        model: "EOS 5D Mark II",
        format: "cr2",
        fixtures: &["canon-eos-5d-mark-ii-iso800.cr2"],
    },
    ValidatedBody {
        make: "Canon",
        model: "EOS 5D Mark III",
        format: "cr2",
        fixtures: &[],
    },
    ValidatedBody {
        make: "Canon",
        model: "EOS 6D",
        format: "cr2",
        fixtures: &[],
    },
    ValidatedBody {
        make: "Canon",
        model: "EOS-1D Mark III",
        format: "cr2",
        fixtures: &[],
    },
    ValidatedBody {
        make: "Fujifilm",
        model: "GFX 50R",
        format: "raf",
        fixtures: &["fujifilm-gfx-50r-iso100-compressed.raf"],
    },
    ValidatedBody {
        make: "Fujifilm",
        model: "GFX 50S",
        format: "raf",
        fixtures: &[],
    },
    ValidatedBody {
        make: "Fujifilm",
        model: "X-Pro1",
        format: "raf",
        fixtures: &[],
    },
    ValidatedBody {
        make: "Fujifilm",
        model: "X-Pro2",
        format: "raf",
        fixtures: &["fujifilm-x-pro2-iso500-compressed.raf"],
    },
    ValidatedBody {
        make: "Fujifilm",
        model: "XF10",
        format: "raf",
        fixtures: &[],
    },
    ValidatedBody {
        make: "Nikon",
        model: "Z 50",
        format: "nef",
        fixtures: &[
            "nikon-z-50-iso250-12bit-lossless.nef",
            "nikon-z-50-iso250-14bit-lossless.nef",
        ],
    },
    ValidatedBody {
        make: "Pentax",
        model: "K10D",
        format: "pef",
        fixtures: &["pentax-k10d-iso100.pef"],
    },
];

impl ValidatedBody {
    /// Whether this body was validated on files of `format` (an extension,
    /// any case).
    pub fn validates(&self, format: &str) -> bool {
        self.format.eq_ignore_ascii_case(format.trim())
    }
}

/// The tier of a camera that decodes, in a file of `format` (its
/// extension, any case): [`SupportTier::Validated`] for a body in
/// [`VALIDATED_BODIES`] (make and model compared case-insensitively)
/// validated on that format, else [`SupportTier::Opens`].
///
/// A LinearRaw file is never validated ([`file_tier`]). This needs no
/// photometric: LinearRaw opens only as a DNG, and no body is validated on
/// a DNG (a test holds that), so the catalog's make, model and format give a
/// photo's tier.
pub fn camera_tier(make: &str, model: &str, format: &str) -> SupportTier {
    let (make, model) = (make.trim(), model.trim());
    if VALIDATED_BODIES.iter().any(|body| {
        body.make.eq_ignore_ascii_case(make)
            && body.model.eq_ignore_ascii_case(model)
            && body.validates(format)
    }) {
        SupportTier::Validated
    } else {
        SupportTier::Opens
    }
}

/// The tier of the file at `path`: [`camera_tier`] for its extension,
/// capped at [`SupportTier::Opens`] when it is LinearRaw (#279), whose
/// demosaiced samples no validated develop covers.
pub(crate) fn file_tier(make: &str, model: &str, path: &Path, linear: bool) -> SupportTier {
    if linear {
        return SupportTier::Opens;
    }
    let format = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    camera_tier(make, model, format)
}

impl CameraMetadata {
    /// This decoded file's tier: validated or opens ([`file_tier`]).
    pub fn support_tier(&self) -> SupportTier {
        file_tier(&self.make, &self.model, &self.source, self.is_linear_raw())
    }

    /// Whether the frame is demosaiced (LinearRaw) rather than a mosaic.
    pub fn is_linear_raw(&self) -> bool {
        self.photometric == LINEAR_RAW
    }
}

/// [`CameraMetadata::photometric`] of a LinearRaw frame.
pub(crate) const LINEAR_RAW: &str = "LinearRaw";

impl CaptureMetadata {
    /// This inspected file's tier: validated or opens, as
    /// [`CameraMetadata::support_tier`] gives it for `path`, the file
    /// inspected. A file that cannot be developed fails its inspection
    /// instead.
    pub fn support_tier(&self, path: &Path) -> SupportTier {
        file_tier(&self.make, &self.model, path, self.linear_raw)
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
    fn validated_bodies_are_sorted_and_in_a_known_format() {
        for pair in VALIDATED_BODIES.windows(2) {
            assert!(
                (pair[0].make, pair[0].model) < (pair[1].make, pair[1].model),
                "{pair:?}"
            );
        }
        for body in VALIDATED_BODIES {
            let format = crate::formats::raw_format(body.format)
                .unwrap_or_else(|| panic!("{body:?} is not in an accepted format"));
            assert_eq!(format.extension, body.format, "{body:?}");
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
            validated.insert(body.format);
            for fixture in body.fixtures {
                let format = crate::formats::raw_format_of(std::path::Path::new(fixture))
                    .unwrap_or_else(|| panic!("{fixture} is not an accepted format"));
                assert_eq!(format.extension, body.format, "{fixture}");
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
        use SupportTier::{Opens, Validated};
        // Each row's format is the file's own; this is no list of formats.
        let cases = [
            ("Nikon", "Z 50", "nef", Validated),            // format-list: ok
            (" fujifilm ", "x-pro2", "RAF", Validated),     // format-list: ok
            ("Fujifilm", "X-Pro1", "raf", Validated),       // format-list: ok
            ("Fujifilm", "X-E1", "raf", Opens),             // format-list: ok
            ("Nikon", "Z 5", "nef", Opens),                 // format-list: ok
            ("Canon", "EOS 5D Mark II", "cr2", Validated),  // format-list: ok
            ("Canon", "EOS 5D", "cr2", Validated),          // format-list: ok
            ("Canon", "EOS 5D Mark III", "cr2", Validated), // format-list: ok
            ("canon", "eos-1d mark iii", "CR2", Validated), // format-list: ok
            ("Canon", "EOS 5D Mark IV", "cr2", Opens),      // format-list: ok
            ("Canon", "EOS-1D Mark II", "cr2", Opens),      // format-list: ok
            ("", "", "dng", Opens),                         // format-list: ok
        ];
        for (make, model, format, tier) in cases {
            assert_eq!(
                camera_tier(make, model, format),
                tier,
                "{make} {model} {format}"
            );
        }
    }

    /// A validated body's file in another format, or a LinearRaw one,
    /// opens: a Z 50 or 5D Mark II DNG (a conversion, or sRAW to DNG).
    #[test]
    fn a_validated_body_is_validated_only_on_its_own_format() {
        assert_eq!(camera_tier("Nikon", "Z 50", "dng"), SupportTier::Opens);
        assert_eq!(
            camera_tier("Canon", "EOS 5D Mark II", "dng"),
            SupportTier::Opens
        );
        assert_eq!(camera_tier("Pentax", "K10D", "dng"), SupportTier::Opens);
        assert_eq!(camera_tier("Nikon", "Z 50", ""), SupportTier::Opens);
        let nef = Path::new("/photos/DSC_0001.NEF");
        assert_eq!(
            file_tier("Nikon", "Z 50", nef, false),
            SupportTier::Validated
        );
        assert_eq!(file_tier("Nikon", "Z 50", nef, true), SupportTier::Opens);
        assert_eq!(
            file_tier("Nikon", "Z 50", Path::new("/photos/DSC_0001.dng"), false),
            SupportTier::Opens
        );
        // Which lets the catalog, which keeps no photometric, give the tier.
        for body in VALIDATED_BODIES {
            assert!(!body.validates("dng"), "{body:?}");
        }
    }
}
