//! Errors for settings documents, controls, and history.

use std::fmt;

#[derive(Debug)]
pub enum SettingsError {
    /// The document is not valid JSON or does not have the settings shape.
    Malformed(String),
    /// The document was written by a newer build with a newer schema.
    NewerSchema { found: u32, supported: u32 },
    /// The document's schema is older than any migration this build knows.
    UnsupportedSchema(u32),
    /// The document names a process version this build cannot evaluate.
    UnknownProcess(u32),
    /// A control value was NaN or infinite.
    NonFiniteValue { control: &'static str },
    /// The settings cannot be expressed as validated render parameters.
    Domain(image_domain::DomainError),
    /// Persisted history entries are inconsistent with their cursor.
    InvalidHistory(&'static str),
    /// No registry control has this id.
    UnknownControl(String),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(reason) => write!(formatter, "malformed develop settings: {reason}"),
            Self::NewerSchema { found, supported } => write!(
                formatter,
                "develop settings schema {found} is newer than supported schema {supported}"
            ),
            Self::UnsupportedSchema(found) => {
                write!(
                    formatter,
                    "develop settings schema {found} is not supported"
                )
            }
            Self::UnknownProcess(found) => {
                write!(
                    formatter,
                    "develop process version {found} is not supported"
                )
            }
            Self::NonFiniteValue { control } => {
                write!(formatter, "develop control {control} must be finite")
            }
            Self::Domain(error) => write!(formatter, "{error}"),
            Self::InvalidHistory(reason) => write!(formatter, "invalid edit history: {reason}"),
            Self::UnknownControl(id) => write!(formatter, "unknown develop control {id:?}"),
        }
    }
}

impl std::error::Error for SettingsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Domain(error) => Some(error),
            _ => None,
        }
    }
}

impl From<image_domain::DomainError> for SettingsError {
    fn from(error: image_domain::DomainError) -> Self {
        Self::Domain(error)
    }
}
