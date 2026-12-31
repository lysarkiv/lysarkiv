/// Which photo metadata to embed in an export. The colour profile is always kept.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum MetadataMode {
    #[default]
    All,
    AllExceptLocation,
    CopyrightAndContactOnly,
    None,
}

impl MetadataMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::AllExceptLocation => "all-except-location",
            Self::CopyrightAndContactOnly => "copyright-and-contact-only",
            Self::None => "none",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "all" => Some(Self::All),
            "all-except-location" => Some(Self::AllExceptLocation),
            "copyright-and-contact-only" => Some(Self::CopyrightAndContactOnly),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    /// Old settings disabled metadata altogether or left its GPS position out.
    pub const fn from_legacy(metadata: bool, strip_gps: bool) -> Self {
        match (metadata, strip_gps) {
            (false, _) => Self::None,
            (true, true) => Self::AllExceptLocation,
            (true, false) => Self::All,
        }
    }
}
