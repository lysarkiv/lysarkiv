//! A bounded, read-only TIFF structure reader for EXIF (TIFF 6.0 and EXIF
//! 2.32 layout). Every read is bounds-checked; anything out of range or
//! oversized is `None`. Only the pointers a caller asks for are followed,
//! so a cycle in the file cannot loop.

use super::limits::{MAX_IFD_ENTRIES, MAX_VALUE_BYTES};

/// `SubIFDs` pointers followed (NEFs have two or three).
const MAX_SUB_IFDS: usize = 16;

pub(crate) const BYTE: u16 = 1;
pub(crate) const ASCII: u16 = 2;
pub(crate) const SHORT: u16 = 3;
pub(crate) const LONG: u16 = 4;
pub(crate) const RATIONAL: u16 = 5;
pub(crate) const SBYTE: u16 = 6;
pub(crate) const UNDEFINED: u16 = 7;
pub(crate) const SSHORT: u16 = 8;
pub(crate) const SLONG: u16 = 9;
pub(crate) const SRATIONAL: u16 = 10;
pub(crate) const IFD: u16 = 13;

pub(crate) fn type_size(field_type: u16) -> Option<usize> {
    Some(match field_type {
        BYTE | ASCII | SBYTE | UNDEFINED => 1,
        SHORT | SSHORT => 2,
        LONG | SLONG | IFD | 11 => 4,
        RATIONAL | SRATIONAL | 12 => 8,
        _ => return None,
    })
}

/// TIFF bytes and their byte order.
#[derive(Clone, Copy)]
pub(crate) struct Tiff<'a> {
    bytes: &'a [u8],
    little_endian: bool,
}

impl<'a> Tiff<'a> {
    /// A TIFF structure starting with its `II*\0` or `MM\0*` header.
    pub(crate) fn parse(bytes: &'a [u8]) -> Option<Self> {
        let little_endian = match bytes.get(0..2)? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        let tiff = Self {
            bytes,
            little_endian,
        };
        (tiff.u16_at(2)? == 42).then_some(tiff)
    }

    /// Bytes laid out like TIFF in a known byte order, without a header
    /// (a maker note).
    pub(crate) fn with_order(bytes: &'a [u8], little_endian: bool) -> Self {
        Self {
            bytes,
            little_endian,
        }
    }

    pub(crate) fn u16_at(&self, at: usize) -> Option<u16> {
        let bytes = self.bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.little_endian {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    pub(crate) fn u32_at(&self, at: usize) -> Option<u32> {
        let bytes = self.bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.little_endian {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    pub(crate) fn byte_at(&self, at: usize) -> Option<u8> {
        self.bytes.get(at).copied()
    }

    /// Eight bytes at `at` in the file's byte order (an IEEE double's bits).
    pub(crate) fn u64_at(&self, at: usize) -> Option<u64> {
        let bytes = self.bytes.get(at..at.checked_add(8)?)?.try_into().ok()?;
        Some(if self.little_endian {
            u64::from_le_bytes(bytes)
        } else {
            u64::from_be_bytes(bytes)
        })
    }

    /// Signed rational at byte `at` (numerator, then denominator); a zero
    /// denominator is `None`.
    pub(crate) fn srational_at(&self, at: usize) -> Option<f64> {
        let numerator = self.u32_at(at)? as i32;
        let denominator = self.u32_at(at.checked_add(4)?)? as i32;
        let value = f64::from(numerator) / f64::from(denominator);
        (denominator != 0 && value.is_finite()).then_some(value)
    }

    /// IFD0, from the header's pointer.
    pub(crate) fn first_ifd(&self) -> Option<Ifd<'a>> {
        self.ifd(self.u32_at(4)?)
    }

    /// The IFD at `offset`.
    pub(crate) fn ifd(&self, offset: u32) -> Option<Ifd<'a>> {
        let offset = usize::try_from(offset).ok()?;
        let count = usize::from(self.u16_at(offset)?);
        if count == 0 || count > MAX_IFD_ENTRIES {
            return None;
        }
        let start = offset.checked_add(2)?;
        let entries = self.bytes.get(start..start.checked_add(count * 12)?)?;
        Some(Ifd {
            tiff: *self,
            entries,
        })
    }
}

/// One IFD's entries.
#[derive(Clone, Copy)]
pub(crate) struct Ifd<'a> {
    tiff: Tiff<'a>,
    entries: &'a [u8],
}

/// One entry's type, count and value bytes (resolved and bounds-checked).
#[derive(Clone, Copy)]
pub(crate) struct Entry<'a> {
    pub(crate) field_type: u16,
    pub(crate) count: usize,
    pub(crate) data: &'a [u8],
    little_endian: bool,
}

impl<'a> Ifd<'a> {
    fn entry_at(&self, tag: u16) -> Option<usize> {
        let local = Tiff::with_order(self.entries, self.tiff.little_endian);
        (0..self.entries.len() / 12)
            .map(|index| index * 12)
            .find(|&at| local.u16_at(at) == Some(tag))
    }

    pub(crate) fn contains(&self, tag: u16) -> bool {
        self.entry_at(tag).is_some()
    }

    /// The first entry for `tag`, with its value resolved.
    pub(crate) fn entry(&self, tag: u16) -> Option<Entry<'a>> {
        let local = Tiff::with_order(self.entries, self.tiff.little_endian);
        let at = self.entry_at(tag)?;
        let field_type = local.u16_at(at + 2)?;
        let count = usize::try_from(local.u32_at(at + 4)?).ok()?;
        let size = type_size(field_type)?.checked_mul(count)?;
        if size == 0 || size > MAX_VALUE_BYTES {
            return None;
        }
        let data = if size <= 4 {
            self.entries.get(at + 8..at + 8 + size)?
        } else {
            let offset = usize::try_from(local.u32_at(at + 8)?).ok()?;
            self.tiff.bytes.get(offset..offset.checked_add(size)?)?
        };
        Some(Entry {
            field_type,
            count,
            data,
            little_endian: self.tiff.little_endian,
        })
    }

    /// The sub-IFD a LONG or IFD pointer entry points at, in the same
    /// TIFF structure.
    pub(crate) fn sub_ifd(&self, tag: u16) -> Option<Ifd<'a>> {
        let entry = self.entry(tag)?;
        if !matches!(entry.field_type, LONG | IFD) {
            return None;
        }
        self.tiff.ifd(entry.u32(0)?)
    }

    /// The sub-IFDs an array of LONG or IFD pointers points at (TIFF's
    /// `SubIFDs`), in order, up to [`MAX_SUB_IFDS`]; malformed ones are
    /// skipped.
    pub(crate) fn sub_ifds(&self, tag: u16) -> impl Iterator<Item = Ifd<'a>> + use<'a> {
        let entry = self
            .entry(tag)
            .filter(|entry| matches!(entry.field_type, LONG | IFD));
        let tiff = self.tiff;
        let count = entry.map_or(0, |entry| entry.count.min(MAX_SUB_IFDS));
        (0..count).filter_map(move |index| tiff.ifd(entry?.u32(index)?))
    }
}

impl<'a> Entry<'a> {
    /// The value bytes read as TIFF-laid-out data in the entry's byte
    /// order, for binary records (offsets relative to the value's start).
    pub(crate) fn as_tiff(&self) -> Tiff<'a> {
        Tiff::with_order(self.data, self.little_endian)
    }

    fn u16(&self, index: usize) -> Option<u16> {
        let at = index.checked_mul(2)?;
        Tiff::with_order(self.data, self.little_endian).u16_at(at)
    }

    fn u32(&self, index: usize) -> Option<u32> {
        let at = index.checked_mul(4)?;
        Tiff::with_order(self.data, self.little_endian).u32_at(at)
    }

    /// Integer value `index` of a BYTE, SHORT, LONG or signed type.
    pub(crate) fn int(&self, index: usize) -> Option<i64> {
        if index >= self.count {
            return None;
        }
        Some(match self.field_type {
            BYTE | UNDEFINED => i64::from(*self.data.get(index)?),
            SBYTE => i64::from(*self.data.get(index)? as i8),
            SHORT => i64::from(self.u16(index)?),
            SSHORT => i64::from(self.u16(index)? as i16),
            LONG | IFD => i64::from(self.u32(index)?),
            SLONG => i64::from(self.u32(index)? as i32),
            _ => return None,
        })
    }

    pub(crate) fn uint16(&self) -> Option<u16> {
        u16::try_from(self.int(0)?).ok()
    }

    pub(crate) fn int32(&self, index: usize) -> Option<i32> {
        i32::try_from(self.int(index)?).ok()
    }

    /// Rational value `index`; a zero denominator is `None`.
    pub(crate) fn rational(&self, index: usize) -> Option<f64> {
        if index >= self.count {
            return None;
        }
        let at = index.checked_mul(2)?;
        let (numerator, denominator) = (self.u32(at)?, self.u32(at + 1)?);
        let value = match self.field_type {
            RATIONAL => f64::from(numerator) / f64::from(denominator),
            SRATIONAL => f64::from(numerator as i32) / f64::from(denominator as i32),
            _ => return None,
        };
        (denominator != 0 && value.is_finite()).then_some(value)
    }

    /// ASCII (or BYTE/UNDEFINED) text up to the first NUL, trimmed;
    /// see [`super::text`].
    pub(crate) fn text(&self) -> Option<String> {
        if !matches!(self.field_type, ASCII | BYTE | UNDEFINED) {
            return None;
        }
        let end = self
            .data
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(self.data.len());
        super::text(&self.data[..end])
    }
}

#[cfg(test)]
pub(crate) mod build {
    //! A little-endian or big-endian TIFF writer for tests.

    /// One entry: tag, type, count and its value bytes (in the file's
    /// order; inlined when four bytes or fewer).
    pub(crate) struct Field {
        pub(crate) tag: u16,
        pub(crate) field_type: u16,
        pub(crate) count: u32,
        pub(crate) value: Vec<u8>,
    }

    pub(crate) struct Writer {
        pub(crate) little_endian: bool,
    }

    impl Writer {
        pub(crate) fn u16(&self, value: u16) -> [u8; 2] {
            if self.little_endian {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }
        }

        pub(crate) fn u32(&self, value: u32) -> [u8; 4] {
            if self.little_endian {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }
        }

        pub(crate) fn field_u16(&self, tag: u16, values: &[u16]) -> Field {
            Field {
                tag,
                field_type: super::SHORT,
                count: values.len() as u32,
                value: values.iter().flat_map(|v| self.u16(*v)).collect(),
            }
        }

        pub(crate) fn field_i32(&self, tag: u16, values: &[i32]) -> Field {
            Field {
                tag,
                field_type: super::SLONG,
                count: values.len() as u32,
                value: values.iter().flat_map(|v| self.u32(*v as u32)).collect(),
            }
        }

        pub(crate) fn field_u32(&self, tag: u16, value: u32) -> Field {
            Field {
                tag,
                field_type: super::LONG,
                count: 1,
                value: self.u32(value).to_vec(),
            }
        }

        pub(crate) fn field_ascii(&self, tag: u16, text: &str) -> Field {
            let mut value = text.as_bytes().to_vec();
            value.push(0);
            Field {
                tag,
                field_type: super::ASCII,
                count: value.len() as u32,
                value,
            }
        }

        pub(crate) fn field_bytes(&self, tag: u16, field_type: u16, value: &[u8]) -> Field {
            Field {
                tag,
                field_type,
                count: value.len() as u32,
                value: value.to_vec(),
            }
        }

        pub(crate) fn field_rationals(
            &self,
            tag: u16,
            signed: bool,
            values: &[(i64, i64)],
        ) -> Field {
            Field {
                tag,
                field_type: if signed {
                    super::SRATIONAL
                } else {
                    super::RATIONAL
                },
                count: values.len() as u32,
                value: values
                    .iter()
                    .flat_map(|(n, d)| {
                        let mut bytes = self.u32(*n as u32).to_vec();
                        bytes.extend(self.u32(*d as u32));
                        bytes
                    })
                    .collect(),
            }
        }

        /// A whole TIFF structure (header, then IFD0 of `fields`).
        pub(crate) fn tiff(&self, mut fields: Vec<Field>) -> Vec<u8> {
            let mut out = if self.little_endian {
                b"II".to_vec()
            } else {
                b"MM".to_vec()
            };
            out.extend(self.u16(42));
            out.extend(self.u32(8));
            self.ifd(&mut out, 0, &mut fields);
            out
        }

        /// Appends an IFD of `fields` (sorted by tag) at the end of `out`,
        /// its out-of-line values after it; returns the IFD's offset. Offsets
        /// are relative to `base` (the TIFF or maker-note start in `out`).
        pub(crate) fn ifd(&self, out: &mut Vec<u8>, base: usize, fields: &mut [Field]) -> u32 {
            fields.sort_by_key(|field| field.tag);
            let start = out.len();
            let mut data_at = start + 2 + fields.len() * 12 + 4;
            let mut data = Vec::new();
            out.extend(self.u16(fields.len() as u16));
            for field in fields.iter() {
                out.extend(self.u16(field.tag));
                out.extend(self.u16(field.field_type));
                out.extend(self.u32(field.count));
                if field.value.len() <= 4 {
                    let mut inline = field.value.clone();
                    inline.resize(4, 0);
                    out.extend(inline);
                } else {
                    out.extend(self.u32((data_at - base) as u32));
                    data.extend(&field.value);
                    if field.value.len() % 2 == 1 {
                        data.push(0);
                    }
                    data_at = start + 2 + fields.len() * 12 + 4 + data.len();
                }
            }
            out.extend([0; 4]);
            out.extend(data);
            (start - base) as u32
        }
    }
}
