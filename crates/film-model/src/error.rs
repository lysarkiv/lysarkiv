// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! The crate's error type.

use std::fmt;

/// Everything that can go wrong when loading data or building a plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Input data is malformed, breaks a limit or has an unexpected shape.
    /// `what` names the input (for example "profile" or "spectral table").
    Data { what: &'static str, message: String },
    /// Valid data or a setting this crate does not handle (yet).
    Unsupported(String),
    /// A look parameter or a call argument is out of range.
    Parameter(String),
}

impl Error {
    pub(crate) fn data(what: &'static str, message: impl Into<String>) -> Error {
        Error::Data {
            what,
            message: message.into(),
        }
    }

    pub(crate) fn parameter(message: impl Into<String>) -> Error {
        Error::Parameter(message.into())
    }

    pub(crate) fn unsupported(message: impl Into<String>) -> Error {
        Error::Unsupported(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Data { what, message } => write!(f, "invalid {what}: {message}"),
            Error::Unsupported(message) => write!(f, "not supported: {message}"),
            Error::Parameter(message) => write!(f, "invalid parameter: {message}"),
        }
    }
}

impl std::error::Error for Error {}

/// Shorthand for results in this crate.
pub type Result<T> = std::result::Result<T, Error>;
