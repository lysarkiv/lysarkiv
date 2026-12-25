// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Spectral-upsampling tables (`data/luts/spectral_upsampling/*.npy` with
//! their `.toml` descriptor): a reflectance spectrum for every cell of a
//! square chromaticity grid. Only `kind = "reflectance"` tables are
//! supported; the irradiance (Hanatos) table needs its own adaptation model.

use super::{WAVELENGTHS, check_name, check_size, limits, npy};
use crate::error::{Error, Result};
use toml::{Table, Value};

const WHAT: &str = "spectral table";

/// A reflectance table: `size x size` cells of 81 bands, row-major
/// `[x][y][band]`, flat for upload.
#[derive(Clone, Debug, PartialEq)]
pub struct SpectralTable {
    pub identifier: String,
    pub title: String,
    /// Grid side.
    pub size: usize,
    /// The illuminant the spectra were recovered under; the input RGB is
    /// projected with it.
    pub scene_illuminant: String,
    pub spectra: Vec<f64>,
}

fn keys(t: &Table, allowed: &[&str], section: &str) -> Result<()> {
    match t.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(Error::data(WHAT, format!("unknown field {section}{k}"))),
        None => Ok(()),
    }
}

fn string<'a>(t: &'a Table, key: &str, section: &str) -> Result<&'a str> {
    let s = t
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::data(WHAT, format!("{section}{key} must be a string")))?;
    check_name(WHAT, key, s)?;
    Ok(s)
}

fn integer(t: &Table, key: &str, section: &str) -> Result<i64> {
    t.get(key)
        .and_then(Value::as_integer)
        .ok_or_else(|| Error::data(WHAT, format!("{section}{key} must be an integer")))
}

fn sub<'a>(t: &'a Table, key: &str) -> Result<Option<&'a Table>> {
    match t.get(key) {
        None => Ok(None),
        Some(v) => v
            .as_table()
            .map(Some)
            .ok_or_else(|| Error::data(WHAT, format!("[{key}] must be a table"))),
    }
}

impl SpectralTable {
    /// Reads a table from its `.npy` and its `.toml` descriptor.
    pub fn load(npy_bytes: &[u8], toml_bytes: &[u8]) -> Result<SpectralTable> {
        check_size(WHAT, toml_bytes, limits::TOML_BYTES)?;
        check_size(WHAT, npy_bytes, limits::TABLE_BYTES)?;
        let text = std::str::from_utf8(toml_bytes)
            .map_err(|_| Error::data(WHAT, "descriptor is not UTF-8"))?;
        let root: Table = text
            .parse()
            .map_err(|e| Error::data(WHAT, format!("descriptor TOML: {e}")))?;
        keys(
            &root,
            &[
                "identifier",
                "file",
                "kind",
                "title",
                "array",
                "reflectance",
                "meta",
            ],
            "",
        )?;
        let identifier = string(&root, "identifier", "")?.to_string();
        string(&root, "file", "")?;
        let title = match root.get("title") {
            Some(_) => string(&root, "title", "")?.to_string(),
            None => identifier.clone(),
        };
        let kind = string(&root, "kind", "")?;
        if kind != "reflectance" {
            return Err(Error::unsupported(format!(
                "table {identifier:?} is kind {kind:?}; only reflectance tables are supported"
            )));
        }
        let array = sub(&root, "array")?.ok_or_else(|| Error::data(WHAT, "missing [array]"))?;
        keys(
            array,
            &["lut_size", "bands", "spectral_shape", "dtype", "observer"],
            "array.",
        )?;
        let size = integer(array, "lut_size", "array.")?;
        if !(2..=limits::TABLE_SIZE as i64).contains(&size) {
            return Err(Error::data(
                WHAT,
                format!("lut_size must be 2 to {}", limits::TABLE_SIZE),
            ));
        }
        let size = size as usize;
        if integer(array, "bands", "array.")? != WAVELENGTHS as i64 {
            return Err(Error::data(WHAT, "bands must be 81"));
        }
        let shape_ok = array
            .get("spectral_shape")
            .and_then(Value::as_array)
            .is_some_and(|a| {
                a.iter().map(Value::as_integer).collect::<Vec<_>>()
                    == [Some(380), Some(780), Some(5)]
            });
        if !shape_ok {
            return Err(Error::data(WHAT, "spectral_shape must be [380, 780, 5]"));
        }
        if array.contains_key("dtype") {
            string(array, "dtype", "array.")?;
        }
        if array.contains_key("observer")
            && string(array, "observer", "array.")? != "CIE 1931 2 Degree Standard Observer"
        {
            return Err(Error::unsupported(
                "only the CIE 1931 2 degree observer is supported",
            ));
        }
        let refl =
            sub(&root, "reflectance")?.ok_or_else(|| Error::data(WHAT, "missing [reflectance]"))?;
        keys(
            refl,
            &["scene_illuminant", "midgray", "bounded"],
            "reflectance.",
        )?;
        let scene_illuminant = string(refl, "scene_illuminant", "reflectance.")?.to_string();
        if let Some(meta) = sub(&root, "meta")?
            && (meta.len() > 64 || meta.values().any(|v| !v.is_str()))
        {
            return Err(Error::data(WHAT, "[meta] holds only text"));
        }

        let a = npy::read(npy_bytes, size * size * WAVELENGTHS)?;
        if a.shape != [size, size, WAVELENGTHS] {
            return Err(Error::data(
                WHAT,
                format!("array shape {:?} is not ({size}, {size}, 81)", a.shape),
            ));
        }
        if a.data.iter().any(|v| !v.is_finite()) {
            return Err(Error::data(WHAT, "the table has non-finite values"));
        }
        Ok(SpectralTable {
            identifier,
            title,
            size,
            scene_illuminant,
            spectra: a.data,
        })
    }

    /// The spectrum of cell `(i, j)`.
    pub fn cell(&self, i: usize, j: usize) -> &[f64] {
        let k = (i * self.size + j) * WAVELENGTHS;
        &self.spectra[k..k + WAVELENGTHS]
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const DESCRIPTOR: &str = r#"
identifier = "flat"
file = "flat.npy"
kind = "reflectance"
title = "flat test table"

[array]
lut_size = 4
bands = 81
spectral_shape = [380, 780, 5]
dtype = "float32"
observer = "CIE 1931 2 Degree Standard Observer"

[reflectance]
scene_illuminant = "D65"
midgray = 0.184
bounded = true
"#;

    pub(crate) fn flat_npy() -> Vec<u8> {
        npy::write_f32(&[4, 4, 81], &vec![0.5f32; 4 * 4 * 81])
    }

    #[test]
    fn loads_and_checks_a_table() {
        let t = SpectralTable::load(&flat_npy(), DESCRIPTOR.as_bytes()).unwrap();
        assert_eq!(t.size, 4);
        assert_eq!(t.cell(3, 3)[80], 0.5);
        let irradiance = DESCRIPTOR.replace("kind = \"reflectance\"", "kind = \"irradiance\"");
        assert!(matches!(
            SpectralTable::load(&flat_npy(), irradiance.as_bytes()),
            Err(Error::Unsupported(_))
        ));
        let extra = DESCRIPTOR.replace("[array]", "surprise = 1\n[array]");
        assert!(SpectralTable::load(&flat_npy(), extra.as_bytes()).is_err());
        let wrong = npy::write_f32(&[4, 5, 81], &vec![0.5f32; 4 * 5 * 81]);
        assert!(SpectralTable::load(&wrong, DESCRIPTOR.as_bytes()).is_err());
    }

    #[test]
    fn survives_truncated_and_flipped_descriptors() {
        let npy = flat_npy();
        let d = DESCRIPTOR.as_bytes();
        for n in 0..d.len() {
            let _ = SpectralTable::load(&npy, &d[..n]);
        }
        for i in 0..d.len() {
            let mut b = d.to_vec();
            b[i] ^= 0x01;
            let _ = SpectralTable::load(&npy, &b);
        }
    }
}
