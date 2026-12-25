// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! A small, strict `.npy` reader: little-endian f2, f4 or f8, C order,
//! format versions 1 to 3.

use crate::error::{Error, Result};

const WHAT: &str = "npy array";

/// A decoded array: its shape and values, row-major.
#[derive(Clone, Debug)]
pub struct Array {
    pub shape: Vec<usize>,
    pub data: Vec<f64>,
}

/// Reads an `.npy` file from bytes. At most `max_values` values.
pub fn read(bytes: &[u8], max_values: usize) -> Result<Array> {
    if bytes.len() < 10 || &bytes[..6] != b"\x93NUMPY" {
        return Err(Error::data(WHAT, "missing the .npy magic"));
    }
    let (header_len, offset): (usize, usize) = match bytes[6] {
        1 => (u16::from_le_bytes([bytes[8], bytes[9]]) as usize, 10),
        2 | 3 => {
            if bytes.len() < 12 {
                return Err(Error::data(WHAT, "truncated header"));
            }
            (
                u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize,
                12,
            )
        }
        v => return Err(Error::data(WHAT, format!("unknown format version {v}"))),
    };
    if header_len > 64 * 1024 {
        return Err(Error::data(WHAT, "header too long"));
    }
    let end = offset
        .checked_add(header_len)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| Error::data(WHAT, "truncated header"))?;
    let header = std::str::from_utf8(&bytes[offset..end])
        .map_err(|_| Error::data(WHAT, "header is not UTF-8"))?;
    let header = parse_header(header)?;
    let n = header
        .shape
        .iter()
        .try_fold(1usize, |acc, &d| acc.checked_mul(d))
        .filter(|&n| n <= max_values)
        .ok_or_else(|| Error::data(WHAT, format!("more than {max_values} values")))?;
    let width = match header.descr.as_str() {
        "<f2" => 2,
        "<f4" => 4,
        "<f8" => 8,
        d => {
            return Err(Error::data(
                WHAT,
                format!("unsupported dtype {d:?} (want little-endian f2, f4 or f8)"),
            ));
        }
    };
    let body = &bytes[end..];
    if body.len() != n * width {
        return Err(Error::data(
            WHAT,
            format!("{} data bytes, the header says {}", body.len(), n * width),
        ));
    }
    let data: Vec<f64> = match width {
        2 => body
            .chunks_exact(2)
            .map(|c| half::f16::from_le_bytes([c[0], c[1]]).to_f64())
            .collect(),
        4 => body
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f64)
            .collect(),
        _ => body
            .chunks_exact(8)
            .map(|c| f64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
            .collect(),
    };
    Ok(Array {
        shape: header.shape,
        data,
    })
}

struct Header {
    descr: String,
    shape: Vec<usize>,
}

/// Parses the header's Python dict literal: exactly the keys `descr`,
/// `fortran_order` and `shape`.
fn parse_header(h: &str) -> Result<Header> {
    let bad = |m: &str| Error::data(WHAT, format!("header: {m}"));
    let s = h.trim_end_matches(['\n', ' ', '\0']).trim_start();
    let s = s
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .ok_or_else(|| bad("not a dict"))?;
    let mut descr = None;
    let mut fortran = None;
    let mut shape = None;
    let mut rest = s.trim();
    while !rest.is_empty() {
        let (key, after) = quoted(rest).ok_or_else(|| bad("expected a quoted key"))?;
        let after = after
            .trim_start()
            .strip_prefix(':')
            .ok_or_else(|| bad("expected ':'"))?
            .trim_start();
        let after = match key {
            "descr" => {
                let (v, a) = quoted(after).ok_or_else(|| bad("descr must be a string"))?;
                descr = Some(v.to_string());
                a
            }
            "fortran_order" => {
                if let Some(a) = after.strip_prefix("False") {
                    fortran = Some(false);
                    a
                } else if let Some(a) = after.strip_prefix("True") {
                    fortran = Some(true);
                    a
                } else {
                    return Err(bad("fortran_order must be True or False"));
                }
            }
            "shape" => {
                let inner = after
                    .strip_prefix('(')
                    .ok_or_else(|| bad("shape must be a tuple"))?;
                let close = inner.find(')').ok_or_else(|| bad("unclosed shape"))?;
                let mut dims = Vec::new();
                for part in inner[..close].split(',') {
                    let p = part.trim();
                    if p.is_empty() {
                        continue;
                    }
                    dims.push(
                        p.parse::<usize>()
                            .map_err(|_| bad("shape has a non-integer"))?,
                    );
                    if dims.len() > 8 {
                        return Err(bad("too many dimensions"));
                    }
                }
                shape = Some(dims);
                &inner[close + 1..]
            }
            k => return Err(bad(&format!("unknown key {k:?}"))),
        };
        rest = after.trim_start();
        rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
    }
    if fortran.ok_or_else(|| bad("missing fortran_order"))? {
        return Err(Error::unsupported("Fortran-ordered .npy arrays"));
    }
    Ok(Header {
        descr: descr.ok_or_else(|| bad("missing descr"))?,
        shape: shape.ok_or_else(|| bad("missing shape"))?,
    })
}

fn quoted(s: &str) -> Option<(&str, &str)> {
    let q = s.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let body = &s[1..];
    let end = body.find(q)?;
    Some((&body[..end], &body[end + 1..]))
}

/// Writes little-endian f4 or f8 `.npy` bytes (used by the tools and tests).
pub fn write_f64(shape: &[usize], data: &[f64]) -> Vec<u8> {
    write(shape, "<f8", data.len() * 8, |out| {
        data.iter()
            .for_each(|v| out.extend_from_slice(&v.to_le_bytes()))
    })
}

/// Writes little-endian f4 `.npy` bytes.
pub fn write_f32(shape: &[usize], data: &[f32]) -> Vec<u8> {
    write(shape, "<f4", data.len() * 4, |out| {
        data.iter()
            .for_each(|v| out.extend_from_slice(&v.to_le_bytes()))
    })
}

fn write(shape: &[usize], descr: &str, body: usize, fill: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let dims: Vec<String> = shape.iter().map(|s| s.to_string()).collect();
    let dims = if shape.len() == 1 {
        format!("{},", dims[0])
    } else {
        dims.join(", ")
    };
    let mut header = format!("{{'descr': '{descr}', 'fortran_order': False, 'shape': ({dims}), }}");
    let total = 10 + header.len() + 1;
    header.push_str(&" ".repeat((64 - total % 64) % 64));
    header.push('\n');
    let mut out = Vec::with_capacity(10 + header.len() + body);
    out.extend_from_slice(b"\x93NUMPY\x01\x00");
    out.extend_from_slice(&(header.len() as u16).to_le_bytes());
    out.extend_from_slice(header.as_bytes());
    fill(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_checks_shape() {
        let bytes = write_f64(&[2, 3], &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        let a = read(&bytes, 100).unwrap();
        assert_eq!(a.shape, vec![2, 3]);
        assert_eq!(a.data[5], 6.0);
        assert!(read(&bytes, 5).is_err());
        assert!(read(&bytes[..bytes.len() - 1], 100).is_err());
    }

    #[test]
    fn refuses_unknown_header_keys_and_dtypes() {
        let mut bytes = write_f32(&[2], &[1.0, 2.0]);
        let h = String::from_utf8_lossy(&bytes).replace("'descr': '<f4'", "'descr': '>f4'");
        bytes = h.into_bytes();
        assert!(read(&bytes, 10).is_err());
        assert!(
            parse_header("{'descr': '<f4', 'fortran_order': False, 'shape': (2,), 'x': 1}")
                .is_err()
        );
    }

    #[test]
    fn survives_byte_flips_and_prefixes() {
        let bytes = write_f32(&[3, 4], &[0.5; 12]);
        for n in 0..bytes.len() {
            let _ = read(&bytes[..n], 1000);
        }
        for i in 0..bytes.len() {
            for flip in [0x01u8, 0x80, 0xff] {
                let mut b = bytes.clone();
                b[i] ^= flip;
                let _ = read(&b, 1000);
            }
        }
    }
}
