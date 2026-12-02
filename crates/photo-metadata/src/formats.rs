//! The RAW formats the app accepts (#275): one list, which every other place
//! (the decoder's extension gate, the Library's discovery, the Lightroom
//! import, the smart collections' "Raw" file type, the pickers and the help
//! and error texts) imports rather than repeats. `raw-loader` re-exports it
//! beside the per-body support tiers.
//!
//! The list is every extension `rawler` 0.7.2 names as supported, plus
//! Sony's `.srf` and `.sr2`, which its ARW decoder reads. `rawler` picks
//! its decoder from the file's content, not its extension, so an extension
//! here only decides what is offered to it.

use std::path::Path;

/// How far the app supports a format, or a camera body (#275).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SupportTier {
    /// The body has a pinned fixture and reference develop, and gets the
    /// in-file lens corrections the loader reads. For a format: at least one
    /// of its bodies is validated.
    Validated,
    /// The file decodes to a colour filter array mosaic and develops fully
    /// with generic colour (the decoder's matrix or a DCP), without in-file
    /// corrections. The Info panel says "Camera not validated".
    Opens,
    /// The file cannot be developed: a clear banner says why. For a format:
    /// it is listed so its files are indexed and explained, not ignored.
    Unsupported,
}

impl SupportTier {
    /// The quiet line the Info panel shows, if any: only an [`Self::Opens`]
    /// camera has one.
    pub const fn note(self) -> Option<&'static str> {
        match self {
            Self::Opens => Some(NOT_VALIDATED),
            Self::Validated | Self::Unsupported => None,
        }
    }

    /// `validated`, `opens` or `unsupported`, for reports.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Validated => "validated",
            Self::Opens => "opens",
            Self::Unsupported => "unsupported",
        }
    }
}

/// What the Info panel says of a camera that opens but is not validated.
pub const NOT_VALIDATED: &str = "Camera not validated";

/// One accepted RAW format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawFormat {
    /// Lower-case, without the dot; matched case-insensitively.
    pub extension: &'static str,
    /// Who makes the format and what it is called, e.g. "Canon CR2".
    pub family: &'static str,
    /// The best tier any file of this format reaches.
    pub tier: SupportTier,
}

impl RawFormat {
    const fn new(extension: &'static str, family: &'static str, tier: SupportTier) -> Self {
        Self {
            extension,
            family,
            tier,
        }
    }
}

use SupportTier::{Opens, Unsupported, Validated};

/// Every accepted format, sorted by extension.
pub const RAW_FORMATS: [RawFormat; 31] = [
    RawFormat::new("3fr", "Hasselblad 3FR", Opens),
    RawFormat::new("ari", "ARRIRAW", Opens),
    RawFormat::new("arw", "Sony ARW", Opens),
    RawFormat::new("cr2", "Canon CR2", Validated),
    RawFormat::new("cr3", "Canon CR3", Opens),
    RawFormat::new("crm", "Canon Cinema RAW Light", Opens),
    RawFormat::new("crw", "Canon CRW", Opens),
    RawFormat::new("dcr", "Kodak DCR", Opens),
    RawFormat::new("dcs", "Kodak DCS", Opens),
    RawFormat::new("dng", "Adobe DNG", Opens),
    RawFormat::new("erf", "Epson ERF", Opens),
    RawFormat::new("fff", "Hasselblad FFF", Opens),
    RawFormat::new("iiq", "Phase One IIQ", Opens),
    RawFormat::new("kdc", "Kodak KDC", Opens),
    RawFormat::new("mef", "Mamiya MEF", Opens),
    RawFormat::new("mos", "Leaf MOS", Opens),
    RawFormat::new("mrw", "Minolta MRW", Opens),
    RawFormat::new("nef", "Nikon NEF", Validated),
    RawFormat::new("nrw", "Nikon NRW", Opens),
    RawFormat::new("orf", "Olympus ORF", Opens),
    RawFormat::new("ori", "Olympus ORI", Opens),
    RawFormat::new("pef", "Pentax PEF", Validated),
    RawFormat::new("qtk", "Apple QuickTake", Opens),
    RawFormat::new("raf", "Fujifilm RAF", Validated),
    RawFormat::new("raw", "Panasonic and Leica RAW", Opens),
    RawFormat::new("rw2", "Panasonic RW2", Opens),
    RawFormat::new("rwl", "Leica RWL", Opens),
    RawFormat::new("sr2", "Sony SR2", Opens),
    RawFormat::new("srf", "Sony SRF", Opens),
    RawFormat::new("srw", "Samsung SRW", Opens),
    RawFormat::new("x3f", "Sigma X3F (Foveon)", Unsupported),
];

/// The format of `extension` (without the dot, any case), if accepted.
pub fn raw_format(extension: &str) -> Option<&'static RawFormat> {
    RAW_FORMATS
        .iter()
        .find(|format| format.extension.eq_ignore_ascii_case(extension))
}

/// The format of the file at `path`, by its extension, if accepted.
pub fn raw_format_of(path: &Path) -> Option<&'static RawFormat> {
    raw_format(path.extension()?.to_str()?)
}

/// Whether `path`'s extension is an accepted RAW format.
pub fn is_raw_path(path: &Path) -> bool {
    raw_format_of(path).is_some()
}

/// Every accepted extension, lower-case, in [`RAW_FORMATS`] order.
pub fn raw_extensions() -> impl Iterator<Item = &'static str> {
    RAW_FORMATS.iter().map(|format| format.extension)
}

/// The accepted extensions in upper case, for help and error texts:
/// "3FR, ARI, ARW, … and X3F".
pub fn extension_list() -> String {
    let names: Vec<String> = raw_extensions()
        .map(|extension| extension.to_ascii_uppercase())
        .collect();
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_sorted_lower_case_and_unique() {
        for pair in RAW_FORMATS.windows(2) {
            assert!(pair[0].extension < pair[1].extension, "{pair:?}");
        }
        for format in RAW_FORMATS {
            assert_eq!(format.extension, format.extension.to_ascii_lowercase());
            assert!(!format.extension.contains('.'));
            assert!(!format.family.is_empty());
        }
    }

    #[test]
    fn extensions_match_in_any_case() {
        assert_eq!(raw_format("CR2").map(|f| f.family), Some("Canon CR2"));
        assert_eq!(raw_format("Nef").map(|f| f.tier), Some(Validated));
        assert_eq!(raw_format("x3f").map(|f| f.tier), Some(Unsupported));
        assert!(raw_format("jpg").is_none());
        assert!(raw_format("").is_none());
        assert!(is_raw_path(Path::new("/a/b/IMG_0001.CR2")));
        assert!(is_raw_path(Path::new("photo.dng")));
        assert!(!is_raw_path(Path::new("photo.xmp")));
        assert!(!is_raw_path(Path::new("cr2")));
    }

    #[test]
    fn texts_are_generated_from_the_list() {
        let list = extension_list();
        assert!(list.starts_with("3FR, ARI, ARW, CR2, CR3,"), "{list}");
        assert!(list.ends_with(", SRW and X3F"), "{list}");
        assert_eq!(list.matches(", ").count() + 1, RAW_FORMATS.len() - 1);
    }

    #[test]
    fn only_an_opens_camera_has_a_note() {
        assert_eq!(Opens.note(), Some("Camera not validated"));
        assert_eq!(Validated.note(), None);
        assert_eq!(Unsupported.note(), None);
    }
}
