// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Filter transmittance curves from spektrafilm's CSV files
//! (`data/filters/...`), resampled as `utils/io.load_filter` does: unique
//! wavelengths (first occurrence), then scipy's Akima interpolation onto
//! 380-780 nm.

use super::{WAVELENGTHS, check_size, limits, wavelength};
use crate::error::{Error, Result};
use crate::interp::akima;

const WHAT: &str = "filter CSV";

/// A transmittance curve on the model's 81-band grid, as fractions (0-1).
#[derive(Clone, Debug, PartialEq)]
pub struct FilterCurve {
    pub transmittance: [f64; WAVELENGTHS],
}

/// How a CSV gives its transmittance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    /// Fractions, 0 to 1 (the heat-absorbing filters).
    Fraction,
    /// Percent, 0 to 100 (the dichroics and lens transmission).
    Percent,
}

impl FilterCurve {
    /// Reads `wavelength_nm, transmittance` rows. Blank lines and lines
    /// starting with `#` are skipped. The data must cover 380-780 nm.
    pub fn from_csv(bytes: &[u8], scale: Scale) -> Result<FilterCurve> {
        check_size(WHAT, bytes, limits::CSV_BYTES)?;
        let text = std::str::from_utf8(bytes).map_err(|_| Error::data(WHAT, "not UTF-8"))?;
        let mut rows: Vec<(f64, f64)> = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut cols = line.split(',').map(str::trim);
            let parse = |c: Option<&str>| -> Result<f64> {
                c.and_then(|s| s.parse::<f64>().ok())
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| {
                        Error::data(WHAT, format!("line {}: expected two finite numbers", n + 1))
                    })
            };
            let w = parse(cols.next())?;
            let t = parse(cols.next())?;
            if cols.next().is_some() {
                return Err(Error::data(
                    WHAT,
                    format!("line {}: more than two columns", n + 1),
                ));
            }
            rows.push((w, t));
            if rows.len() > limits::CSV_ROWS {
                return Err(Error::data(
                    WHAT,
                    format!("more than {} rows", limits::CSV_ROWS),
                ));
            }
        }
        // np.unique(return_index=True): sorted unique wavelengths, first occurrence.
        let mut order: Vec<usize> = (0..rows.len()).collect();
        order.sort_by(|&a, &b| rows[a].0.total_cmp(&rows[b].0).then(a.cmp(&b)));
        let mut unique: Vec<(f64, f64)> = Vec::with_capacity(rows.len());
        for i in order {
            if unique.last().is_none_or(|u| u.0 != rows[i].0) {
                unique.push(rows[i]);
            }
        }
        if unique.len() < 3 {
            return Err(Error::data(
                WHAT,
                "needs at least three distinct wavelengths",
            ));
        }
        if unique[0].0 > wavelength(0) || unique[unique.len() - 1].0 < wavelength(WAVELENGTHS - 1) {
            return Err(Error::data(WHAT, "does not cover 380-780 nm"));
        }
        let divisor = match scale {
            Scale::Fraction => 1.0,
            Scale::Percent => 100.0,
        };
        let x: Vec<f64> = unique.iter().map(|r| r.0).collect();
        let y: Vec<f64> = unique.iter().map(|r| r.1 / divisor).collect();
        let grid: Vec<f64> = (0..WAVELENGTHS).map(wavelength).collect();
        let t = akima(&x, &y, &grid);
        Ok(FilterCurve {
            transmittance: std::array::from_fn(|i| t[i]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_resamples() {
        let csv = b"# test\n370, 50\n370, 99\n800, 50\n500, 50\n\n";
        let f = FilterCurve::from_csv(csv, Scale::Percent).unwrap();
        assert!(f.transmittance.iter().all(|t| (t - 0.5).abs() < 1e-12));
    }

    #[test]
    fn refuses_bad_rows_and_short_ranges() {
        assert!(FilterCurve::from_csv(b"370, x\n500, 1\n800, 1\n", Scale::Fraction).is_err());
        assert!(FilterCurve::from_csv(b"370, 1, 2\n500, 1\n800, 1\n", Scale::Fraction).is_err());
        assert!(FilterCurve::from_csv(b"400, 1\n500, 1\n800, 1\n", Scale::Fraction).is_err());
        assert!(FilterCurve::from_csv(b"370, inf\n500, 1\n800, 1\n", Scale::Fraction).is_err());
    }

    #[test]
    fn survives_byte_flips_and_prefixes() {
        let csv = b"370, 0.5\n420, 0.6\n500, 0.7\n650, 0.2\n800, 0.1\n";
        for n in 0..csv.len() {
            let _ = FilterCurve::from_csv(&csv[..n], Scale::Fraction);
        }
        for i in 0..csv.len() {
            for flip in [0x01u8, 0x10, 0x80] {
                let mut b = csv.to_vec();
                b[i] ^= flip;
                let _ = FilterCurve::from_csv(&b, Scale::Fraction);
            }
        }
    }
}
