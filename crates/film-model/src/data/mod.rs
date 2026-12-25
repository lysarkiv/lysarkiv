// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Loading spektrafilm's data from bytes: profiles, presets, neutral print
//! filters, spectral tables and filter curves. Every loader checks sizes,
//! shapes and numbers, refuses fields it does not know and never reads files
//! itself: the caller passes the bytes in.

pub mod filter;
#[cfg(test)]
mod fuzz;
pub mod npy;
pub mod presets;
pub mod profile;
pub mod table;

use crate::error::{Error, Result};
use serde_json::Value;

/// Size limits for the inputs (design section 6). Upstream profiles are
/// about 0.2 MB, the spectral tables 6 MB (f16), the presets a few kB.
pub mod limits {
    /// A profile's JSON.
    pub const PROFILE_BYTES: usize = 2 << 20;
    /// `couplers.toml`, `grain.toml` and a table's `.toml` descriptor.
    pub const TOML_BYTES: usize = 1 << 20;
    /// `neutral_print_filters.json`.
    pub const FILTERS_JSON_BYTES: usize = 4 << 20;
    /// A spectral table's `.npy`.
    pub const TABLE_BYTES: usize = 16 << 20;
    /// A filter curve's CSV.
    pub const CSV_BYTES: usize = 1 << 20;
    /// Points on a profile's log-exposure axis.
    pub const LOG_EXPOSURE_POINTS: usize = 4096;
    /// Sub-layers per channel in a density-curve model.
    pub const LAYERS: usize = 8;
    /// Development times in a B&W family.
    pub const DEVELOPMENT_TIMES: usize = 64;
    /// Side of a spectral table's chromaticity grid.
    pub const TABLE_SIZE: usize = 256;
    /// Rows in a filter curve's CSV.
    pub const CSV_ROWS: usize = 20_000;
    /// Length of a name (stock, illuminant, identifier).
    pub const NAME_CHARS: usize = 256;
}

/// The spectral grid every profile and table uses: 380-780 nm in 5 nm steps.
pub const WAVELENGTHS: usize = 81;

/// The wavelength of band `i`, in nm.
pub fn wavelength(i: usize) -> f64 {
    380.0 + 5.0 * i as f64
}

pub(crate) fn check_size(what: &'static str, bytes: &[u8], limit: usize) -> Result<()> {
    if bytes.len() > limit {
        return Err(Error::data(
            what,
            format!("{} bytes is over the limit of {limit}", bytes.len()),
        ));
    }
    Ok(())
}

pub(crate) fn check_name(what: &'static str, field: &str, s: &str) -> Result<()> {
    if s.chars().count() > limits::NAME_CHARS || s.chars().any(char::is_control) {
        return Err(Error::data(
            what,
            format!("{field} is too long or has control characters"),
        ));
    }
    Ok(())
}

/// A JSON number, or `null` read as NaN (spektrafilm writes NaN as null).
pub(crate) fn json_number(what: &'static str, field: &str, v: &Value) -> Result<f64> {
    match v {
        Value::Number(n) => n
            .as_f64()
            .ok_or_else(|| Error::data(what, format!("{field}: number out of range"))),
        Value::Null => Ok(f64::NAN),
        _ => Err(Error::data(what, format!("{field}: expected a number"))),
    }
}

/// A row-major numeric array of any rank up to 3, with its shape.
pub(crate) struct NdArray {
    pub shape: Vec<usize>,
    pub data: Vec<f64>,
}

pub(crate) fn json_array(what: &'static str, field: &str, v: &Value) -> Result<NdArray> {
    fn walk(
        what: &'static str,
        field: &str,
        v: &Value,
        depth: usize,
        shape: &mut Vec<usize>,
        out: &mut Vec<f64>,
    ) -> Result<()> {
        match v {
            Value::Array(items) => {
                if depth >= 3 {
                    return Err(Error::data(
                        what,
                        format!("{field}: more than three dimensions"),
                    ));
                }
                if shape.len() == depth {
                    shape.push(items.len());
                } else if shape[depth] != items.len() {
                    return Err(Error::data(what, format!("{field}: ragged array")));
                }
                for item in items {
                    walk(what, field, item, depth + 1, shape, out)?;
                }
                Ok(())
            }
            _ => {
                if shape.len() != depth {
                    return Err(Error::data(what, format!("{field}: ragged array")));
                }
                out.push(json_number(what, field, v)?);
                Ok(())
            }
        }
    }
    let mut shape = Vec::new();
    let mut data = Vec::new();
    walk(what, field, v, 0, &mut shape, &mut data)?;
    if !matches!(v, Value::Array(_)) {
        return Err(Error::data(what, format!("{field}: expected an array")));
    }
    if shape.iter().product::<usize>() != data.len() {
        return Err(Error::data(what, format!("{field}: ragged array")));
    }
    Ok(NdArray { shape, data })
}
