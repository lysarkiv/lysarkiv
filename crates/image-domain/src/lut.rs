//! 3D LUTs (#81): a creative look applied at the end of the final pass.
//!
//! A [`Lut3d`] is parsed from an Adobe/Resolve `.cube` file
//! ([`Lut3d::parse_cube`]) and evaluated with tetrahedral interpolation
//! ([`Lut3d::apply`]). A photo's LUT application ([`LookLut`]) also says how
//! the pixel is encoded for the table ([`LutInput`]) and how strongly the
//! result replaces the photo's own look:
//!
//! - **Display** (sRGB / Rec. 709, the default): the table reads the
//!   finished display pixel, after every other final-pass control, the
//!   base tone curve and the sRGB encoding. This suits creative LUTs made
//!   for graded footage or photos.
//! - **F-Log / F-Log2**: camera-log LUTs (Fujifilm's ETERNA and film
//!   simulation LUTs). The table reads the pixel after exposure, black &
//!   white and the tone and colour controls, still scene-linear, converted
//!   to F-Gamut (ITU-R BT.2020 primaries, D65) and encoded with Fujifilm's
//!   published F-Log or F-Log2 curve ([`f_log`], [`f_log2`]); the table's
//!   output is used as Rec. 709 display code values, in place of the base
//!   tone curve and the sRGB encoding.
//!
//! Strength blends the table's output with the photo's own display pixel
//! (`own + (table − own) · strength`); at 0 the pass is skipped entirely,
//! so the pixels are exactly those without a LUT.
//!
//! The CPU evaluation here and the WGSL in `viewport-renderer`
//! (`display.wgsl`'s `look`) use the same operations in the same order.

use std::fmt;

use crate::ToneCurve;

/// The smallest and largest supported `LUT_3D_SIZE`.
pub const LUT_MIN_SIZE: usize = 2;
pub const LUT_MAX_SIZE: usize = 65;
/// The largest `.cube` file read, in bytes: a 65³ table with generous
/// number formatting fits several times over.
pub const MAX_CUBE_BYTES: usize = 48 * 1024 * 1024;
/// The longest line accepted, in bytes.
pub const MAX_CUBE_LINE: usize = 4096;

/// Why a `.cube` file was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LutError {
    TooLarge {
        bytes: usize,
    },
    NotText,
    LineTooLong {
        line: usize,
    },
    /// A 1D LUT (`LUT_1D_SIZE`): only 3D tables are supported.
    OneDimensional,
    MissingSize,
    UnsupportedSize {
        size: u64,
    },
    DuplicateKeyword {
        line: usize,
        keyword: String,
    },
    /// A keyword after the table started.
    KeywordInTable {
        line: usize,
    },
    Malformed {
        line: usize,
        reason: String,
    },
    NotFinite {
        line: usize,
    },
    InvalidDomain,
    WrongEntryCount {
        expected: usize,
        found: usize,
    },
}

impl fmt::Display for LutError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { bytes } => write!(
                formatter,
                "the file is too large for a LUT ({bytes} bytes; at most {MAX_CUBE_BYTES})"
            ),
            Self::NotText => write!(formatter, "the file is not a text .cube LUT"),
            Self::LineTooLong { line } => {
                write!(
                    formatter,
                    "line {line} is longer than {MAX_CUBE_LINE} bytes"
                )
            }
            Self::OneDimensional => write!(
                formatter,
                "1D LUTs are not supported; choose a 3D LUT (LUT_3D_SIZE)"
            ),
            Self::MissingSize => write!(formatter, "no LUT_3D_SIZE: not a 3D .cube LUT"),
            Self::UnsupportedSize { size } => write!(
                formatter,
                "LUT_3D_SIZE {size} is not supported (between {LUT_MIN_SIZE} and {LUT_MAX_SIZE})"
            ),
            Self::DuplicateKeyword { line, keyword } => {
                write!(formatter, "line {line}: {keyword} appears twice")
            }
            Self::KeywordInTable { line } => {
                write!(formatter, "line {line}: a keyword inside the table")
            }
            Self::Malformed { line, reason } => write!(formatter, "line {line}: {reason}"),
            Self::NotFinite { line } => {
                write!(formatter, "line {line}: a value is not a finite number")
            }
            Self::InvalidDomain => write!(
                formatter,
                "DOMAIN_MIN must be below DOMAIN_MAX in every channel"
            ),
            Self::WrongEntryCount { expected, found } => write!(
                formatter,
                "the table has {found} entries; LUT_3D_SIZE needs {expected}"
            ),
        }
    }
}

impl std::error::Error for LutError {}

/// A parsed 3D LUT: `size³` RGB entries, red fastest, then green, then
/// blue, over the input domain `domain_min..=domain_max` per channel.
#[derive(Clone, PartialEq)]
pub struct Lut3d {
    title: Option<String>,
    size: usize,
    domain_min: [f32; 3],
    domain_max: [f32; 3],
    /// Whether the domain is exactly `[0, 1]`, as most tables' is.
    unit_domain: bool,
    table: Box<[[f32; 3]]>,
}

impl fmt::Debug for Lut3d {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Lut3d")
            .field("title", &self.title)
            .field("size", &self.size)
            .field("domain_min", &self.domain_min)
            .field("domain_max", &self.domain_max)
            .finish_non_exhaustive()
    }
}

impl Lut3d {
    /// A table from `size³` entries (red fastest) over `[0, 1]`.
    pub fn new(size: usize, table: Vec<[f32; 3]>) -> Result<Self, LutError> {
        if !(LUT_MIN_SIZE..=LUT_MAX_SIZE).contains(&size) {
            return Err(LutError::UnsupportedSize { size: size as u64 });
        }
        let expected = size * size * size;
        if table.len() != expected {
            return Err(LutError::WrongEntryCount {
                expected,
                found: table.len(),
            });
        }
        if table.iter().flatten().any(|value| !value.is_finite()) {
            return Err(LutError::NotFinite { line: 0 });
        }
        Ok(Self {
            title: None,
            size,
            domain_min: [0.0; 3],
            domain_max: [1.0; 3],
            unit_domain: true,
            table: table.into_boxed_slice(),
        })
    }

    /// A table sampling `grade` on a `size³` grid over `[0, 1]`: how the
    /// tests make LUTs with a known analytic result.
    pub fn from_fn(size: usize, grade: impl Fn([f32; 3]) -> [f32; 3]) -> Result<Self, LutError> {
        if !(LUT_MIN_SIZE..=LUT_MAX_SIZE).contains(&size) {
            return Err(LutError::UnsupportedSize { size: size as u64 });
        }
        let last = (size - 1) as f32;
        let mut table = Vec::with_capacity(size * size * size);
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    table.push(grade([r as f32 / last, g as f32 / last, b as f32 / last]));
                }
            }
        }
        Self::new(size, table)
    }

    /// The same table under a `TITLE`.
    #[must_use]
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub const fn size(&self) -> usize {
        self.size
    }

    pub const fn domain_min(&self) -> [f32; 3] {
        self.domain_min
    }

    pub const fn domain_max(&self) -> [f32; 3] {
        self.domain_max
    }

    /// The entries, red fastest.
    pub fn table(&self) -> &[[f32; 3]] {
        &self.table
    }

    /// Heap bytes the table holds.
    pub fn bytes(&self) -> usize {
        self.table.len() * std::mem::size_of::<[f32; 3]>()
    }

    /// Writes the table as a `.cube` file (the format [`Self::parse_cube`]
    /// reads), with nine decimals: what tests and the control demo import.
    pub fn to_cube(&self) -> String {
        let mut text = String::with_capacity(self.table.len() * 36 + 128);
        if let Some(title) = &self.title {
            text.push_str(&format!("TITLE \"{}\"\n", title.replace('"', "'")));
        }
        text.push_str(&format!("LUT_3D_SIZE {}\n", self.size));
        if self.domain_min != [0.0; 3] || self.domain_max != [1.0; 3] {
            let [r, g, b] = self.domain_min;
            text.push_str(&format!("DOMAIN_MIN {r} {g} {b}\n"));
            let [r, g, b] = self.domain_max;
            text.push_str(&format!("DOMAIN_MAX {r} {g} {b}\n"));
        }
        for [r, g, b] in self.table.iter() {
            text.push_str(&format!("{r:.9} {g:.9} {b:.9}\n"));
        }
        text
    }

    /// Parses an Adobe/Resolve `.cube` 3D LUT: `TITLE`, `LUT_3D_SIZE`
    /// (2 to 65), `DOMAIN_MIN`, `DOMAIN_MAX` (or Resolve's
    /// `LUT_3D_INPUT_RANGE`), `#` comments and blank lines, then `size³`
    /// lines of three numbers. Unknown keywords before the table are
    /// ignored. 1D tables, other sizes, malformed lines, non-finite values
    /// and a wrong entry count are errors.
    ///
    /// The parse is bounded: at most [`MAX_CUBE_BYTES`] and lines of at
    /// most [`MAX_CUBE_LINE`] bytes are read, and the table is allocated
    /// only once its size is known to be at most 65³. It never panics.
    pub fn parse_cube(bytes: &[u8]) -> Result<Self, LutError> {
        if bytes.len() > MAX_CUBE_BYTES {
            return Err(LutError::TooLarge { bytes: bytes.len() });
        }
        let text = std::str::from_utf8(bytes).map_err(|_| LutError::NotText)?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut title = None;
        let mut size: Option<usize> = None;
        let mut domain_min: Option<[f32; 3]> = None;
        let mut domain_max: Option<[f32; 3]> = None;
        let mut table: Vec<[f32; 3]> = Vec::new();
        let mut expected = 0;
        for (index, raw) in text.split('\n').enumerate() {
            let line = index + 1;
            if raw.len() > MAX_CUBE_LINE {
                return Err(LutError::LineTooLong { line });
            }
            let content = raw.split('#').next().unwrap_or("").trim();
            if content.is_empty() {
                continue;
            }
            // A line whose first word is a number (including `nan` and
            // `inf`, rejected below) is table data; anything else a keyword.
            let first = content.split_ascii_whitespace().next().unwrap_or("");
            if first.parse::<f32>().is_ok() {
                let Some(size) = size else {
                    return Err(LutError::Malformed {
                        line,
                        reason: "table data before LUT_3D_SIZE".into(),
                    });
                };
                if table.len() >= expected {
                    return Err(LutError::WrongEntryCount {
                        expected: size * size * size,
                        found: table.len() + 1,
                    });
                }
                table.push(triple(content, line)?);
                continue;
            }
            if !table.is_empty() {
                return Err(LutError::KeywordInTable { line });
            }
            let (keyword, rest) = content
                .split_once(|c: char| c.is_ascii_whitespace())
                .map_or((content, ""), |(keyword, rest)| (keyword, rest.trim()));
            let duplicate = || LutError::DuplicateKeyword {
                line,
                keyword: keyword.to_owned(),
            };
            match keyword {
                "TITLE" => {
                    if title.is_some() {
                        return Err(duplicate());
                    }
                    let unquoted = rest
                        .strip_prefix('"')
                        .and_then(|rest| rest.strip_suffix('"'))
                        .unwrap_or(rest);
                    title = Some(unquoted.chars().take(256).collect::<String>());
                }
                "LUT_1D_SIZE" | "LUT_1D_INPUT_RANGE" => return Err(LutError::OneDimensional),
                "LUT_3D_SIZE" => {
                    if size.is_some() {
                        return Err(duplicate());
                    }
                    let value: u64 = rest.parse().map_err(|_| LutError::Malformed {
                        line,
                        reason: format!("LUT_3D_SIZE '{rest}' is not a whole number"),
                    })?;
                    if !(LUT_MIN_SIZE as u64..=LUT_MAX_SIZE as u64).contains(&value) {
                        return Err(LutError::UnsupportedSize { size: value });
                    }
                    let value = value as usize;
                    expected = value * value * value;
                    table = Vec::with_capacity(expected);
                    size = Some(value);
                }
                "DOMAIN_MIN" => {
                    if domain_min.is_some() {
                        return Err(duplicate());
                    }
                    domain_min = Some(triple(rest, line)?);
                }
                "DOMAIN_MAX" => {
                    if domain_max.is_some() {
                        return Err(duplicate());
                    }
                    domain_max = Some(triple(rest, line)?);
                }
                "LUT_3D_INPUT_RANGE" => {
                    if domain_min.is_some() || domain_max.is_some() {
                        return Err(duplicate());
                    }
                    let [low, high] = numbers::<2>(rest, line)?;
                    domain_min = Some([low; 3]);
                    domain_max = Some([high; 3]);
                }
                // Other keywords (vendor extensions) are ignored.
                _ => {}
            }
        }
        let size = size.ok_or(LutError::MissingSize)?;
        if table.len() != expected {
            return Err(LutError::WrongEntryCount {
                expected,
                found: table.len(),
            });
        }
        let domain_min = domain_min.unwrap_or([0.0; 3]);
        let domain_max = domain_max.unwrap_or([1.0; 3]);
        if (0..3)
            .any(|c| domain_min[c].partial_cmp(&domain_max[c]) != Some(std::cmp::Ordering::Less))
        {
            return Err(LutError::InvalidDomain);
        }
        Ok(Self {
            title: title.filter(|title| !title.is_empty()),
            size,
            domain_min,
            domain_max,
            // By bits: a `-0` low edge takes the general path.
            unit_domain: domain_min.map(f32::to_bits) == [0; 3]
                && domain_max.map(f32::to_bits) == [1.0_f32.to_bits(); 3],
            table: table.into_boxed_slice(),
        })
    }

    /// Looks `rgb` up with tetrahedral interpolation. Inputs outside the
    /// domain are clamped to it; the output is clamped to `[0, 1]`.
    #[inline]
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let size = self.size;
        let last = (size - 1) as f32;
        // Over `[0, 1]` `(v - 0) / (1 - 0)` is `v` exactly, so the
        // division is skipped.
        let unit = self.unit_domain;
        let mut base = [0_usize; 3];
        let mut fraction = [0_f32; 3];
        for channel in 0..3 {
            let t = if unit {
                rgb[channel]
            } else {
                let low = self.domain_min[channel];
                (rgb[channel] - low) / (self.domain_max[channel] - low)
            };
            // NaN lands on the domain's low edge.
            let t = if t >= 0.0 { t.min(1.0) } else { 0.0 };
            let scaled = t * last;
            let cell = scaled.floor().min(last - 1.0);
            base[channel] = cell as usize;
            fraction[channel] = scaled - cell;
        }
        let [r, g, b] = base;
        let [fr, fg, fb] = fraction;
        let plane = size * size;
        let (o1, o2, w) = tetrahedron(fr, fg, fb, [1, size, plane]);
        // The cube's corners, from `c000` up to `c111` at `1 + size + plane`.
        let cube = &self.table[(b * size + g) * size + r..][..=1 + size + plane];
        let (c000, c1, c2, c111) = (cube[0], cube[o1], cube[o2], cube[1 + size + plane]);
        std::array::from_fn(|c| {
            let value = w[0] * c000[c] + w[1] * c1[c] + w[2] * c2[c] + w[3] * c111[c];
            value.clamp(0.0, 1.0)
        })
    }
}

/// The tetrahedron of a unit cube holding the point `(fr, fg, fb)`: the
/// table offsets of its two middle corners, given the offsets `step` of
/// one red, green and blue step, and the weights of `c000`, those two
/// corners and `c111`. Ties go to the same tetrahedron as in `display.wgsl`.
/// The case indexes a table rather than each case returning its own
/// corners and weights: neighbouring pixels often fall in different
/// tetrahedra, and this form was clearly faster in `final_pass_bench`
/// (#370).
#[inline]
fn tetrahedron(fr: f32, fg: f32, fb: f32, step: [usize; 3]) -> (usize, usize, [f32; 4]) {
    // The channels from the largest fraction to the smallest, per case.
    const ORDER: [[usize; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [2, 0, 1],
        [2, 1, 0],
        [1, 2, 0],
        [1, 0, 2],
    ];
    let case = if fr > fg {
        if fg > fb {
            0
        } else if fr > fb {
            1
        } else {
            2
        }
    } else if fb > fg {
        3
    } else if fb > fr {
        4
    } else {
        5
    };
    let [high, middle, low] = ORDER[case];
    let f = [fr, fg, fb];
    (
        step[high],
        step[high] + step[middle],
        [
            1.0 - f[high],
            f[high] - f[middle],
            f[middle] - f[low],
            f[low],
        ],
    )
}

fn numbers<const N: usize>(text: &str, line: usize) -> Result<[f32; N], LutError> {
    let mut values = [0.0_f32; N];
    let mut parts = text.split_ascii_whitespace();
    for value in &mut values {
        let part = parts.next().ok_or_else(|| LutError::Malformed {
            line,
            reason: format!("expected {N} numbers"),
        })?;
        *value = part.parse().map_err(|_| LutError::Malformed {
            line,
            reason: format!(
                "'{}' is not a number",
                part.chars().take(32).collect::<String>()
            ),
        })?;
        if !value.is_finite() {
            return Err(LutError::NotFinite { line });
        }
    }
    if parts.next().is_some() {
        return Err(LutError::Malformed {
            line,
            reason: format!("expected {N} numbers"),
        });
    }
    Ok(values)
}

fn triple(text: &str, line: usize) -> Result<[f32; 3], LutError> {
    numbers::<3>(text, line)
}

/// How a pixel is encoded for a LUT (#81).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LutInput {
    /// The finished display pixel (sRGB, as Rec. 709 LUTs expect).
    #[default]
    Display,
    /// Scene-linear in F-Gamut, F-Log encoded; the output is Rec. 709.
    FLog,
    /// Scene-linear in F-Gamut, F-Log2 encoded; the output is Rec. 709.
    FLog2,
}

impl LutInput {
    pub const ALL: [Self; 3] = [Self::Display, Self::FLog, Self::FLog2];

    /// The stable id stored in settings and used by commands.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Display => "display",
            Self::FLog => "f_log",
            Self::FLog2 => "f_log2",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Display => "Display (sRGB / Rec. 709)",
            Self::FLog => "F-Log",
            Self::FLog2 => "F-Log2",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|input| input.id() == id)
    }

    /// The input a LUT's name or title suggests: camera-log LUTs say so
    /// ("F-Log2", "FLog"); anything else reads display pixels.
    pub fn guess(name: &str) -> Self {
        let squashed: String = name
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if squashed.contains("flog2") {
            Self::FLog2
        } else if squashed.contains("flog") {
            Self::FLog
        } else {
            Self::Display
        }
    }

    /// The shader's mode number (`lut_a.x` in `display.wgsl`); 0 is off.
    pub const fn code(self) -> f32 {
        match self {
            Self::Display => 1.0,
            Self::FLog => 2.0,
            Self::FLog2 => 3.0,
        }
    }
}

/// Fujifilm's log curve parameters, from the F-Log and F-Log2 data sheets:
/// `out = c·log10(a·in + b) + d` from `cut1` up, `e·in + f` below, where
/// `in` is scene-linear reflection (0.18 is 18 % grey) and `out` is the
/// full-range code value divided by 1023.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogCurve {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
    pub cut1: f32,
}

/// F-Log (F-Log Data Sheet Ver. 1.0/1.2): 18 % grey at code 470/1023.
pub const F_LOG: LogCurve = LogCurve {
    a: 0.555_556,
    b: 0.009_468,
    c: 0.344_676,
    d: 0.790_453,
    e: 8.735_631,
    f: 0.092_864,
    cut1: 0.000_89,
};

/// F-Log2 (F-Log2 Data Sheet Ver. 1.0): 18 % grey at code 400/1023.
pub const F_LOG2: LogCurve = LogCurve {
    a: 5.555_556,
    b: 0.064_829,
    c: 0.245_281,
    d: 0.384_316,
    e: 8.799_461,
    f: 0.092_864,
    cut1: 0.000_889,
};

impl LogCurve {
    /// Encodes one scene-linear value. `log10` is evaluated as
    /// `log2 · log10(2)`, as the shader does.
    #[inline]
    pub fn encode(self, linear: f32) -> f32 {
        if linear >= self.cut1 {
            self.c * ((self.a * linear + self.b).log2() * std::f32::consts::LOG10_2) + self.d
        } else {
            self.e * linear + self.f
        }
    }

    /// The shader uniform: `a, b, c, d`, then `e, f, cut1, 0`.
    pub const fn uniform(self) -> [f32; 8] {
        [
            self.a, self.b, self.c, self.d, self.e, self.f, self.cut1, 0.0,
        ]
    }
}

/// F-Log encoding of one scene-linear value.
pub fn f_log(linear: f32) -> f32 {
    F_LOG.encode(linear)
}

/// F-Log2 encoding of one scene-linear value.
pub fn f_log2(linear: f32) -> f32 {
    F_LOG2.encode(linear)
}

/// Linear sRGB / Rec. 709 primaries to F-Gamut (ITU-R BT.2020 primaries),
/// both D65, row-major: the ITU-R BT.2087 matrix, derived from the
/// primaries (the tests check it).
pub const REC709_TO_F_GAMUT: [f32; 9] = [
    0.627_403_9,
    0.329_283_04,
    0.043_313_06,
    0.069_097_29,
    0.919_540_4,
    0.011_362_32,
    0.016_391_44,
    0.088_013_31,
    0.895_595_2,
];

/// A photo's LUT, ready to render: the table, how pixels are encoded for
/// it and the strength (`0..=1`). The table is shared for the life of the
/// process (see `develop_settings::luts`), so the application is `Copy`
/// like the rest of [`crate::EditParameters`]; two applications are equal
/// when they use the same table (by identity), input and strength.
#[derive(Clone, Copy)]
pub struct LookLut {
    pub table: &'static Lut3d,
    pub input: LutInput,
    /// `0..=1`; 0 renders exactly as without a LUT.
    pub strength: f32,
}

impl PartialEq for LookLut {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.table, other.table)
            && self.input == other.input
            && self.strength.to_bits() == other.strength.to_bits()
    }
}

impl fmt::Debug for LookLut {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LookLut")
            .field("table", &(self.table as *const Lut3d))
            .field("size", &self.table.size)
            .field("input", &self.input)
            .field("strength", &self.strength)
            .finish()
    }
}

/// The scale a camera-log input gives the scene before encoding it: the
/// process's mid-grey lift. A base tone curve shows scene grey brighter
/// than the display's own grey (process 4's shows 0.18 at about 0.336, +0.9
/// stop, as camera JPEGs show a RAW's metered grey), while a log LUT shows
/// its 18 % grey at about display 0.18 (sRGB 118). The lift keeps the
/// photo's mid-tone brightness the same with and without a log LUT, as
/// the LUT replaces the curve. Without a curve (processes 1 to 3) it is 1.
pub fn log_input_gain(tone_curve: Option<ToneCurve>) -> f32 {
    tone_curve.map_or(1.0, |curve| curve.apply([curve.pivot; 3])[1] / curve.pivot)
}

impl LookLut {
    /// Whether the LUT changes anything: a strength above 0.
    pub fn is_active(&self) -> bool {
        self.strength > 0.0
    }

    /// The LUT ready for one render's CPU final pass under `tone_curve`,
    /// the process's base curve, which a log input replaces (see
    /// [`log_input_gain`]); `None` when it changes nothing (a strength of
    /// 0). Made once per render, not per pixel, as
    /// [`crate::ToneCurves::table`] and [`crate::ColourGrading::prepare`] are.
    pub fn prepare(&self, tone_curve: Option<ToneCurve>) -> Option<PreparedLut> {
        self.is_active().then(|| PreparedLut {
            lut: *self,
            gain: log_input_gain(tone_curve),
        })
    }

    /// The shader uniform (`lut_a`, `lut_b`, `lut_c` in `tiled.wgsl`):
    /// mode, strength, size and the log input's gain; the domain's low
    /// corner; its high corner.
    pub fn uniform(&self, tone_curve: Option<ToneCurve>) -> [f32; 12] {
        let [r0, g0, b0] = self.table.domain_min;
        let [r1, g1, b1] = self.table.domain_max;
        [
            self.input.code(),
            self.strength,
            self.table.size as f32,
            log_input_gain(tone_curve),
            r0,
            g0,
            b0,
            0.0,
            r1,
            g1,
            b1,
            0.0,
        ]
    }
}

/// An active [`LookLut`] with its per-render part worked out once: the log
/// input's gain, which runs the whole base tone curve. See
/// [`LookLut::prepare`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreparedLut {
    lut: LookLut,
    gain: f32,
}

impl PreparedLut {
    /// The table's input for a pixel: `display` (sRGB-encoded, `[0, 1]`)
    /// or, for a camera-log input, `adjusted` (exposed scene-linear after
    /// the tone and colour controls) lifted by [`log_input_gain`], in
    /// F-Gamut, log-encoded.
    #[inline]
    pub fn table_input(&self, display: [f32; 3], adjusted: [f32; 3]) -> [f32; 3] {
        let curve = match self.lut.input {
            LutInput::Display => return display,
            LutInput::FLog => F_LOG,
            LutInput::FLog2 => F_LOG2,
        };
        let m = REC709_TO_F_GAMUT;
        std::array::from_fn(|row| {
            let wide = m[row * 3] * adjusted[0]
                + m[row * 3 + 1] * adjusted[1]
                + m[row * 3 + 2] * adjusted[2];
            curve.encode(wide * self.gain)
        })
    }

    /// The final display pixel (`[0, 1]`, display-encoded): the table's
    /// output blended over the photo's own `display` pixel by strength.
    #[inline]
    pub fn apply(&self, display: [f32; 3], adjusted: [f32; 3]) -> [f32; 3] {
        let looked = self.lut.table.apply(self.table_input(display, adjusted));
        std::array::from_fn(|c| display[c] + (looked[c] - display[c]) * self.lut.strength)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(size: usize) -> Lut3d {
        Lut3d::from_fn(size, |rgb| rgb).expect("identity")
    }

    #[test]
    fn parses_keywords_comments_and_the_table_red_fastest() {
        let text = "# a comment\r\nTITLE \"Swap\"\r\n\r\nLUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 1 1 1\nVENDOR_THING 7\n\
                    0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1 # last\n";
        let lut = Lut3d::parse_cube(text.as_bytes()).expect("parse");
        assert_eq!(lut.title(), Some("Swap"));
        assert_eq!(lut.size(), 2);
        assert_eq!(lut.table()[1], [1.0, 0.0, 0.0], "red fastest");
        assert_eq!(lut.table()[4], [0.0, 0.0, 1.0], "blue slowest");
        assert_eq!(lut.apply([0.25, 0.5, 0.75]), [0.25, 0.5, 0.75]);
        let again = Lut3d::parse_cube(lut.to_cube().as_bytes()).expect("round trip");
        assert_eq!(again, lut);
        let resolve = "LUT_3D_INPUT_RANGE 0 2\nLUT_3D_SIZE 2\n".to_owned() + &"0 0 0\n".repeat(8);
        let ranged = Lut3d::parse_cube(resolve.as_bytes()).expect("range");
        assert_eq!(ranged.domain_max(), [2.0; 3]);
    }

    #[test]
    fn malformed_files_are_clear_errors_and_never_panic() {
        let body = |size: usize| "0 0 0\n".repeat(size * size * size);
        let cases: Vec<(String, &str)> = vec![
            (String::new(), "no LUT_3D_SIZE"),
            ("LUT_1D_SIZE 1024\n0 0 0\n".into(), "1D LUTs"),
            (format!("LUT_3D_SIZE 1\n{}", body(1)), "LUT_3D_SIZE 1"),
            ("LUT_3D_SIZE 66\n".into(), "LUT_3D_SIZE 66"),
            ("LUT_3D_SIZE 99999999999999999999\n".into(), "whole number"),
            ("LUT_3D_SIZE -3\n".into(), "whole number"),
            ("LUT_3D_SIZE 2\n0 0 0\n".into(), "has 1 entries"),
            (
                format!("LUT_3D_SIZE 2\n{}0 0 0\n", body(2)),
                "has 9 entries",
            ),
            (
                format!("LUT_3D_SIZE 2\n{}", body(2).replacen("0 0 0", "0 nan 0", 1)),
                "finite",
            ),
            (
                format!("LUT_3D_SIZE 2\n{}", body(2).replacen("0 0 0", "inf 0 0", 1)),
                "finite",
            ),
            (
                format!("LUT_3D_SIZE 2\n{}", body(2).replacen("0 0 0", "0 0", 1)),
                "3 numbers",
            ),
            (
                format!("LUT_3D_SIZE 2\n{}", body(2).replacen("0 0 0", "0 0 0 0", 1)),
                "3 numbers",
            ),
            (
                format!("LUT_3D_SIZE 2\n{}", body(2).replacen("0 0 0", "0 x 0", 1)),
                "not a number",
            ),
            ("0 0 0\nLUT_3D_SIZE 2\n".into(), "before LUT_3D_SIZE"),
            (
                format!("LUT_3D_SIZE 2\n0 0 0\nTITLE \"x\"\n{}", body(2)),
                "keyword inside",
            ),
            (
                format!("LUT_3D_SIZE 2\nLUT_3D_SIZE 2\n{}", body(2)),
                "twice",
            ),
            (
                format!("DOMAIN_MIN 1 0 0\nLUT_3D_SIZE 2\n{}", body(2)),
                "DOMAIN_MIN must",
            ),
            (
                format!("{}\nLUT_3D_SIZE 2\n{}", "#".repeat(5000), body(2)),
                "longer than",
            ),
        ];
        for (text, needle) in cases {
            let error = Lut3d::parse_cube(text.as_bytes()).expect_err(needle);
            assert!(error.to_string().contains(needle), "{error} lacks {needle}");
        }
        assert_eq!(
            Lut3d::parse_cube(&[0xff, 0xfe, 0x00]),
            Err(LutError::NotText)
        );
        let huge = vec![b'#'; MAX_CUBE_BYTES + 1];
        assert!(matches!(
            Lut3d::parse_cube(&huge),
            Err(LutError::TooLarge { .. })
        ));
    }

    /// A cheap fuzz: every prefix and many byte flips of a valid file
    /// parse or fail without panicking, and a success is a sound table.
    #[test]
    fn truncated_and_corrupted_files_never_panic() {
        let valid = Lut3d::from_fn(3, |[r, g, b]| [g, b, r])
            .expect("lut")
            .with_title("fuzz")
            .to_cube();
        let bytes = valid.as_bytes();
        let mut seed = 0x9e37_79b9_u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for end in 0..bytes.len() {
            if let Ok(lut) = Lut3d::parse_cube(&bytes[..end]) {
                assert_eq!(lut.table().len(), lut.size().pow(3));
            }
        }
        for _ in 0..4000 {
            let mut corrupted = bytes.to_vec();
            for _ in 0..1 + next() % 4 {
                let at = next() as usize % corrupted.len();
                corrupted[at] = (next() % 256) as u8;
            }
            if let Ok(lut) = Lut3d::parse_cube(&corrupted) {
                assert_eq!(lut.table().len(), lut.size().pow(3));
                let out = lut.apply([0.3, f32::NAN, 2.0]);
                assert!(out.iter().all(|v| (0.0..=1.0).contains(v)));
            }
        }
    }

    #[test]
    fn tetrahedral_interpolation_is_exact_on_the_grid_and_for_linear_grades() {
        // A linear grade (here a channel swap with a gain) is reproduced
        // exactly between grid points by every tetrahedron.
        let grade = |[r, g, b]: [f32; 3]| [0.5 * b + 0.25, r, 0.8 * g];
        let lut = Lut3d::from_fn(5, grade).expect("lut");
        for r in 0..=20 {
            for g in 0..=20 {
                for b in 0..=20 {
                    let rgb = [r as f32 / 20.0, g as f32 / 20.0, b as f32 / 20.0];
                    let expected = grade(rgb);
                    let found = lut.apply(rgb);
                    for c in 0..3 {
                        assert!((found[c] - expected[c]).abs() < 1e-5, "{rgb:?}");
                    }
                }
            }
        }
        // Outside the domain the input clamps; so does the output.
        let id = identity(2);
        assert_eq!(id.apply([-1.0, 2.0, 0.5]), [0.0, 1.0, 0.5]);
        // A non-linear table is interpolated within its cells, and is
        // exact at its grid points.
        let gamma = Lut3d::from_fn(17, |rgb| rgb.map(|v| v.powf(1.0 / 2.2))).expect("gamma");
        assert_eq!(
            gamma.apply([0.5, 0.5, 0.5]),
            gamma.table()[8 + 8 * 17 + 8 * 289]
        );
        let mid = gamma.apply([0.3, 0.3, 0.3])[0];
        assert!((mid - 0.3_f32.powf(1.0 / 2.2)).abs() < 2e-3, "{mid}");
    }

    #[test]
    fn the_lookup_matches_the_plain_formula_bit_for_bit() {
        // #370: the lookup skips the division over `[0, 1]` and picks its
        // tetrahedron with selects. Neither may change a bit of the result
        // against the plain formula, the CPU twin of `display.wgsl`'s.
        fn plain(lut: &Lut3d, rgb: [f32; 3]) -> [f32; 3] {
            let size = lut.size();
            let last = (size - 1) as f32;
            let mut base = [0_usize; 3];
            let mut fraction = [0_f32; 3];
            for c in 0..3 {
                let low = lut.domain_min()[c];
                let t = (rgb[c] - low) / (lut.domain_max()[c] - low);
                let t = if t >= 0.0 { t.min(1.0) } else { 0.0 };
                let scaled = t * last;
                let cell = scaled.floor().min(last - 1.0);
                base[c] = cell as usize;
                fraction[c] = scaled - cell;
            }
            let [r, g, b] = base;
            let [fr, fg, fb] = fraction;
            let ((o1, o2), w) = if fr > fg {
                if fg > fb {
                    (([1, 0, 0], [1, 1, 0]), [1.0 - fr, fr - fg, fg - fb, fb])
                } else if fr > fb {
                    (([1, 0, 0], [1, 0, 1]), [1.0 - fr, fr - fb, fb - fg, fg])
                } else {
                    (([0, 0, 1], [1, 0, 1]), [1.0 - fb, fb - fr, fr - fg, fg])
                }
            } else if fb > fg {
                (([0, 0, 1], [0, 1, 1]), [1.0 - fb, fb - fg, fg - fr, fr])
            } else if fb > fr {
                (([0, 1, 0], [0, 1, 1]), [1.0 - fg, fg - fb, fb - fr, fr])
            } else {
                (([0, 1, 0], [1, 1, 0]), [1.0 - fg, fg - fr, fr - fb, fb])
            };
            let entry =
                |[dr, dg, db]: [usize; 3]| lut.table()[((b + db) * size + g + dg) * size + r + dr];
            let (c000, c1, c2, c111) = (entry([0; 3]), entry(o1), entry(o2), entry([1; 3]));
            std::array::from_fn(|c| {
                (w[0] * c000[c] + w[1] * c1[c] + w[2] * c2[c] + w[3] * c111[c]).clamp(0.0, 1.0)
            })
        }
        let grade = |[r, g, b]: [f32; 3]| {
            [
                (0.9 * r + 0.1 * b).powf(0.8),
                g * g * (3.0 - 2.0 * g),
                0.2 + 0.6 * b - 0.3 * r,
            ]
        };
        let unit = Lut3d::from_fn(9, grade).expect("lut");
        let wide = Lut3d::parse_cube(
            unit.to_cube()
                .replace(
                    "LUT_3D_SIZE 9",
                    "LUT_3D_SIZE 9\nDOMAIN_MIN -0.1 0 -0\nDOMAIN_MAX 1.5 1 2",
                )
                .as_bytes(),
        )
        .expect("wide");
        let signed_zero = Lut3d::parse_cube(
            unit.to_cube()
                .replace("LUT_3D_SIZE 9", "LUT_3D_SIZE 9\nDOMAIN_MIN -0 -0 -0")
                .as_bytes(),
        )
        .expect("signed zero");
        // Steps of 1/64 land on cell edges, cell centres and every tie
        // between channels; the extra values are outside the domain.
        let mut values: Vec<f32> = (0..=64).map(|step| step as f32 / 64.0).collect();
        values.extend([-0.0, -0.3, 1.2, 1.0 - f32::EPSILON, 0.333, f32::NAN]);
        for lut in [&unit, &wide, &signed_zero] {
            for &r in &values {
                for &g in &values {
                    for &b in &values {
                        let rgb = [r, g, b];
                        assert_eq!(
                            lut.apply(rgb).map(f32::to_bits),
                            plain(lut, rgb).map(f32::to_bits),
                            "{rgb:?} over {:?}..{:?}",
                            lut.domain_min(),
                            lut.domain_max()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn grey_lands_where_fujifilm_says() {
        // 18 % grey at 470/1023 (F-Log) and 400/1023 (F-Log2); 0 % at
        // 95/1023; 90 % at 705/1023 and 570/1023.
        let code = |value: f32| (value * 1023.0).round() as i32;
        assert_eq!(code(f_log(0.18)), 470);
        assert_eq!(code(f_log2(0.18)), 400);
        assert_eq!(code(f_log(0.0)), 95);
        assert_eq!(code(f_log2(0.0)), 95);
        assert_eq!(code(f_log(0.90)), 705);
        assert_eq!(code(f_log2(0.90)), 570);
        // The two branches meet at cut1 (within the data sheets' rounding).
        for curve in [F_LOG, F_LOG2] {
            let below = curve.e * curve.cut1 + curve.f;
            assert!((curve.encode(curve.cut1) - below).abs() < 2e-4);
        }
        // Grey stays grey through F-Gamut.
        let look = LookLut {
            table: Box::leak(Box::new(identity(2))),
            input: LutInput::FLog2,
            strength: 1.0,
        };
        let input = look
            .prepare(None)
            .expect("active")
            .table_input([0.0; 3], [0.18; 3]);
        for value in input {
            assert!((value - f_log2(0.18)).abs() < 1e-5, "{input:?}");
        }
        // Under a base curve the scene is lifted as the curve lifts grey.
        let curve = ToneCurve::BASE_V4;
        let gain = log_input_gain(Some(curve));
        assert!((gain.log2() - 0.9).abs() < 0.05, "{gain}");
        let input = look
            .prepare(Some(curve))
            .expect("active")
            .table_input([0.0; 3], [0.18; 3]);
        for value in input {
            assert!((value - f_log2(0.18 * gain)).abs() < 1e-5, "{input:?}");
        }
    }

    #[test]
    fn the_f_gamut_matrix_follows_from_the_primaries() {
        fn rgb_to_xyz(primaries: [[f64; 2]; 3], white: [f64; 2]) -> [[f64; 3]; 3] {
            let xyz = |[x, y]: [f64; 2]| [x / y, 1.0, (1.0 - x - y) / y];
            let p = primaries.map(xyz);
            let m = [
                [p[0][0], p[1][0], p[2][0]],
                [p[0][1], p[1][1], p[2][1]],
                [p[0][2], p[1][2], p[2][2]],
            ];
            let s = solve(m, xyz(white));
            std::array::from_fn(|r| std::array::from_fn(|c| m[r][c] * s[c]))
        }
        fn det(m: [[f64; 3]; 3]) -> f64 {
            m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
        }
        fn solve(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
            let d = det(m);
            std::array::from_fn(|c| {
                let mut replaced = m;
                for r in 0..3 {
                    replaced[r][c] = v[r];
                }
                det(replaced) / d
            })
        }
        let d65 = [0.3127, 0.3290];
        let rec709 = rgb_to_xyz([[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]], d65);
        let rec2020 = rgb_to_xyz([[0.708, 0.292], [0.170, 0.797], [0.131, 0.046]], d65);
        for c in 0..3 {
            let column = [rec709[0][c], rec709[1][c], rec709[2][c]];
            let wide = solve(rec2020, column);
            for r in 0..3 {
                let constant = f64::from(REC709_TO_F_GAMUT[r * 3 + c]);
                assert!((constant - wide[r]).abs() < 1e-6, "{r},{c}: {}", wide[r]);
            }
        }
        // Rows sum to one: white stays white.
        for row in REC709_TO_F_GAMUT.chunks(3) {
            assert!((row.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn strength_blends_in_display_space_and_inputs_parse() {
        let invert = Box::leak(Box::new(
            Lut3d::from_fn(3, |rgb| rgb.map(|v| 1.0 - v)).expect("lut"),
        ));
        let half = LookLut {
            table: invert,
            input: LutInput::Display,
            strength: 0.25,
        };
        let out = half
            .prepare(None)
            .expect("active")
            .apply([0.2, 0.4, 1.0], [9.0; 3]);
        for (found, expected) in out.iter().zip([0.35, 0.45, 0.75]) {
            assert!((found - expected).abs() < 1e-6, "{out:?}");
        }
        let off = LookLut {
            strength: 0.0,
            ..half
        };
        assert!(!off.is_active());
        assert_eq!(off.prepare(None), None);
        for input in LutInput::ALL {
            assert_eq!(LutInput::from_id(input.id()), Some(input));
        }
        assert_eq!(
            LutInput::guess("ETERNA_FLog2_to_WDR_BT.709_33grid"),
            LutInput::FLog2
        );
        assert_eq!(LutInput::guess("XH2S_F-Log_PROVIA"), LutInput::FLog);
        assert_eq!(LutInput::guess("Teal and Orange"), LutInput::Display);
    }
}
