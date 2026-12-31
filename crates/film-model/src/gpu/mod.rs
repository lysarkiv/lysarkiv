// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! The model's GPU side (#480): the WGSL, the look's data as GPU buffers,
//! and, for one render, the list of compute dispatches in the model's
//! order. The caller owns the device: it compiles [`shader`] once, uploads
//! [`Plan::uniform_bytes`] and [`Plan::table_bytes`] per look, and runs a
//! [`Program`] per region. This module has no GPU dependency of its own.
//!
//! The GPU computes in `f32` and follows [`Plan::render_region`] step by
//! step, on the same crops, so a region matches the CPU's region and the
//! whole frame the same way the CPU does. Two things are written
//! differently, with the same result:
//!
//! - The recursive Gaussian (Young-van Vliet) runs as three first-order
//!   sections (one real pole, a complex pair) instead of one third-order
//!   recursion. It is the same filter with the same edge handling, but the
//!   third-order form loses all precision in `f32` at the large sigmas of
//!   the coupler tail and halation (its gain is about 1e-6 at sigma 150).
//! - The enlarger light is folded into the paper's sensitivity.
//!
//! The grain's random numbers are the same hashes as the CPU's, so the GPU
//! draws the same particles, apart from rare draws that `f32` rounding
//! moves across a whole-particle boundary.
//!
//! # Buffers
//!
//! Every dispatch binds a subset of these (see [`Entry::bindings`]); no
//! entry point uses more than seven storage buffers, so the WebGPU default
//! limit of eight is enough.
//!
//! | Binding | Name | Type | Holds |
//! |---|---|---|---|
//! | 0 | `tables` | storage, read | [`Plan::table_bytes`]: curves, the exposure table, spectra, the gamut table (`f32`) |
//! | 1 | `look` | uniform | [`Plan::uniform_bytes`]: sizes, offsets into `tables`, matrices, flags |
//! | 2 | `pass_` | uniform | [`Dispatch::params`] ([`PASS_BYTES`]) |
//! | 3 | `input` | storage, read | the input crop [`Program::crops`]`[0]`, interleaved RGB `f32` (or another layout, [`Dispatch::read_input`]) |
//! | 4 | `output` | storage, read-write | the region [`Program::crops`]`[4]`, interleaved RGB `f32` (or another layout, [`Dispatch::write_output`]) |
//! | 5-10 | `r0`-`r5` | storage, read | planes ([`Dispatch::reads`]) |
//! | 11-16 | `w0`-`w5` | storage, read-write | planes ([`Dispatch::writes`]) |
//!
//! A plane is one channel of the input crop's size (`f32`, row-major).
//! [`Program::planes`] says how many a render needs; the caller can keep
//! them between renders.

mod program;

use crate::colour::{Encoding, M3, tables as ct};
use crate::data::WAVELENGTHS as WL;
use crate::gamut::{OKLCH_H_STEPS, OKLCH_L_STEPS};
use crate::interp::Curve;
use crate::plan::Plan;

pub use program::{Combine, Dispatch, Program, Rect, Slot};

/// Lays out named `u32` words: a module of word offsets, a list of
/// `(name, length)` for the WGSL header, and the total.
macro_rules! layout {
    ($m:ident, $list:ident, $total:ident; $($name:ident : $len:expr),* $(,)?) => {
        #[allow(dead_code)]
        mod $m {
            layout!(@c 0usize; $($name : $len),*);
        }
        const $list: &[(&str, usize)] = &[$((stringify!($name), $len)),*];
        const $total: usize = 0 $(+ $len)*;
    };
    (@c $i:expr; $name:ident : $len:expr $(, $rn:ident : $rl:expr)*) => {
        pub const $name: usize = $i;
        layout!(@c $i + $len; $($rn : $rl),*);
    };
    (@c $i:expr;) => {};
}

layout!(lk, LOOK_LAYOUT, LOOK_WORDS;
    NF: 1, NP: 1, NS: 1, FLAGS: 1,
    EXP_LUT: 1, EXP_SIZE: 1, EXP_SCALE: 1, RGB_TO_XYZ: 9,
    FILM_CURVE: 3,
    CPL_MATRIX: 9, CPL_DONOR_K: 3, CPL_DREF: 3, CPL_KR: 3, CPL_CREF: 3, CPL_DMAX: 3,
    CPL_CURVE: 3,
    FILM_BASE: 1, FILM_DYES: 1,
    PRT_LS: 1, PRT_FACTOR: 3, PRT_EXPOSURE: 1, PRT_CURVE: 3,
    SCN_BASE: 1, SCN_DYES: 1, SCN_CMFS: 1, XYZ_TO_RGB: 9,
    GMT_TO_XYZ: 9, GMT_FROM_XYZ: 9, GMT_KNEE: 3, GMT_LKNEE: 3, GMT_CMAX: 1,
    ENC_MATRIX: 9,
);

/// Look flags (word `FLAGS`).
const F_COUPLERS: u32 = 1 << 0;
const F_POSITIVE: u32 = 1 << 1;
const F_DONOR_K: u32 = 1 << 2;
const F_RECEIVER: u32 = 1 << 3;
const F_PRINT: u32 = 1 << 4;
const F_GAMUT: u32 = 1 << 5;
const F_LIGHTNESS: u32 = 1 << 6;
const F_SRGB: u32 = 1 << 7;
const F_CROSSTALK: u32 = 1 << 16;
const F_GREY_REFERENCED: u32 = 1 << 17;
const FLAGS: &[(&str, u32)] = &[
    ("F_COUPLERS", F_COUPLERS),
    ("F_POSITIVE", F_POSITIVE),
    ("F_DONOR_K", F_DONOR_K),
    ("F_RECEIVER", F_RECEIVER),
    ("F_PRINT", F_PRINT),
    ("F_GAMUT", F_GAMUT),
    ("F_LIGHTNESS", F_LIGHTNESS),
    ("F_SRGB", F_SRGB),
    ("F_CROSSTALK", F_CROSSTALK),
    ("F_GREY_REFERENCED", F_GREY_REFERENCED),
];
/// Bits 8-10: the donor's Langmuir constant is finite, per channel; bits
/// 11-13: the receiver's.
const DONOR_FINITE_SHIFT: u32 = 8;
const RECEIVER_FINITE_SHIFT: u32 = 11;

/// The size of one dispatch's parameters, bytes (a multiple of 256, the
/// largest uniform offset alignment WebGPU allows).
pub const PASS_BYTES: usize = 1024;
/// [`PASS_BYTES`] in `u32` words.
pub const PASS_WORDS: usize = PASS_BYTES / 4;
/// Where the generic `u32` and `f32` parameters start in a pass.
const PASS_U: usize = 8;
const PASS_F: usize = 24;

/// The WGSL entry points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Entry {
    Expose,
    DevelopStart,
    DevelopFinish,
    Mix,
    Affine,
    GrainDraw,
    GrainClumps,
    GrainFinish,
    PrintScan,
    Encode,
    FirV,
    FirH,
    /// Both FIR passes in one dispatch (what the programs use).
    Fir,
    /// One direction of a recursive blur down the columns, in chunks
    /// carried from one to the next (r to w, or w in place).
    IirScan,
    /// Planes transposed (r to w, combined), so rows blur as columns.
    Transpose,
    Copy,
    DiffusionReduce,
    DiffusionExpand,
}

/// One binding of the shader's bind group 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Binding {
    Tables,
    Look,
    Pass,
    Input,
    Output,
    /// Read-only plane `r0`-`r5`.
    Read(u8),
    /// Read-write plane `w0`-`w5`.
    Write(u8),
}

impl Binding {
    /// The binding number.
    pub fn number(self) -> u32 {
        match self {
            Binding::Tables => 0,
            Binding::Look => 1,
            Binding::Pass => 2,
            Binding::Input => 3,
            Binding::Output => 4,
            Binding::Read(i) => 5 + i as u32,
            Binding::Write(i) => 11 + i as u32,
        }
    }
}

use Binding::{Input, Look, Output, Pass, Read as R, Tables, Write as W};

impl Entry {
    /// Every entry point, for compiling them up front.
    pub const ALL: [Entry; 18] = [
        Entry::Expose,
        Entry::DevelopStart,
        Entry::DevelopFinish,
        Entry::Mix,
        Entry::Affine,
        Entry::GrainDraw,
        Entry::GrainClumps,
        Entry::GrainFinish,
        Entry::PrintScan,
        Entry::Encode,
        Entry::FirV,
        Entry::FirH,
        Entry::Fir,
        Entry::IirScan,
        Entry::Transpose,
        Entry::Copy,
        Entry::DiffusionReduce,
        Entry::DiffusionExpand,
    ];

    /// The WGSL function name.
    pub fn name(self) -> &'static str {
        match self {
            Entry::Expose => "expose",
            Entry::DevelopStart => "develop_start",
            Entry::DevelopFinish => "develop_finish",
            Entry::Mix => "mix_planes",
            Entry::Affine => "affine",
            Entry::GrainDraw => "grain_draw",
            Entry::GrainClumps => "grain_clumps",
            Entry::GrainFinish => "grain_finish",
            Entry::PrintScan => "print_scan",
            Entry::Encode => "encode",
            Entry::FirV => "fir_v",
            Entry::FirH => "fir_h",
            Entry::Fir => "fir",
            Entry::IirScan => "iir_scan",
            Entry::Transpose => "transpose",
            Entry::Copy => "copy_planes",
            Entry::DiffusionReduce => "diffusion_reduce",
            Entry::DiffusionExpand => "diffusion_expand",
        }
    }

    /// Exactly the bindings the entry point uses (a pipeline layout built
    /// from them must match the shader).
    pub fn bindings(self) -> &'static [Binding] {
        const PLANES_IN_OUT: &[Binding] = &[Pass, R(0), R(1), R(2), W(0), W(1), W(2)];
        match self {
            Entry::Expose => &[Tables, Look, Pass, Input, W(0), W(1), W(2)],
            Entry::DevelopStart => &[Tables, Look, Pass, W(0), W(1), W(2), W(3), W(4), W(5)],
            Entry::DevelopFinish | Entry::PrintScan => {
                &[Tables, Look, Pass, R(0), R(1), R(2), W(0), W(1), W(2)]
            }
            Entry::GrainDraw => &[Tables, Pass, R(0), R(1), R(2), W(0), W(1), W(2)],
            Entry::Affine | Entry::GrainClumps => &[Pass, W(0), W(1), W(2)],
            Entry::Encode => &[Look, Pass, R(0), R(1), R(2), R(3), R(4), R(5), Output],
            Entry::Mix
            | Entry::GrainFinish
            | Entry::FirV
            | Entry::FirH
            | Entry::Fir
            | Entry::IirScan
            | Entry::Transpose
            | Entry::Copy
            | Entry::DiffusionReduce
            | Entry::DiffusionExpand => PLANES_IN_OUT,
        }
    }

    /// Workgroups of columns (64 threads, each a chunk of a column) rather
    /// than of pixels (16 × 16).
    pub fn per_line(self) -> bool {
        matches!(self, Entry::IirScan)
    }
}

/// The WGSL module: one source for every look, so pipelines can be built
/// once per device.
#[derive(Clone, Debug)]
pub struct ShaderStage {
    pub label: &'static str,
    pub source: String,
    pub entries: &'static [Entry],
}

const BODY: &str = include_str!("film.wgsl");

fn wgsl_matrix(m: &M3) -> String {
    // WGSL matrices are column-major.
    let col = |j: usize| format!("vec3<f32>({:e}, {:e}, {:e})", m[0][j], m[1][j], m[2][j]);
    format!("mat3x3<f32>({}, {}, {})", col(0), col(1), col(2))
}

/// The film stage's WGSL.
pub fn shader() -> ShaderStage {
    use std::fmt::Write;
    let mut s = String::from("// Generated by film-model's gpu module.\n");
    let mut at = 0;
    for (name, len) in LOOK_LAYOUT {
        let _ = writeln!(s, "const LK_{name}: u32 = {at}u;");
        at += len;
    }
    let _ = writeln!(s, "const LOOK_VEC4S: u32 = {}u;", LOOK_WORDS.div_ceil(4));
    for (name, bit) in FLAGS {
        let _ = writeln!(s, "const {name}: u32 = {bit}u;");
    }
    let _ = writeln!(s, "const DONOR_FINITE_SHIFT: u32 = {DONOR_FINITE_SHIFT}u;");
    let _ = writeln!(
        s,
        "const RECEIVER_FINITE_SHIFT: u32 = {RECEIVER_FINITE_SHIFT}u;"
    );
    let _ = writeln!(s, "const PASS_U_VEC4S: u32 = {}u;", (PASS_F - PASS_U) / 4);
    let _ = writeln!(
        s,
        "const PASS_F_VEC4S: u32 = {}u;",
        (PASS_WORDS - PASS_F) / 4
    );
    let _ = writeln!(s, "const BANDS: u32 = {WL}u;");
    let _ = writeln!(
        s,
        "const SOFT_STEP: f32 = {:?};",
        crate::grain::SOFT_STEP as f32
    );
    let _ = writeln!(
        s,
        "const INVERSE_Z_MAX: f32 = {:?};",
        crate::grain::INVERSE_Z_MAX as f32
    );
    let _ = writeln!(
        s,
        "const POISSON_BLEND: f32 = {:?};",
        crate::grain::POISSON_BLEND as f32
    );
    let _ = writeln!(s, "const OKLCH_L_STEPS: u32 = {OKLCH_L_STEPS}u;");
    let _ = writeln!(s, "const OKLCH_H_STEPS: u32 = {OKLCH_H_STEPS}u;");
    for (name, m) in [
        ("OKLAB_M1", &ct::OKLAB_M1),
        ("OKLAB_M2", &ct::OKLAB_M2),
        ("OKLAB_M1_INV", &ct::OKLAB_M1_INV),
        ("OKLAB_M2_INV", &ct::OKLAB_M2_INV),
    ] {
        let _ = writeln!(s, "const {name} = {};", wgsl_matrix(m));
    }
    s.push_str(BODY);
    ShaderStage {
        label: "film stage",
        source: s,
        entries: &Entry::ALL,
    }
}

/// A look's GPU data: the uniform words and the `f32` tables.
#[derive(Clone, Debug)]
pub struct GpuData {
    pub look: Vec<u32>,
    pub tables: Vec<f32>,
}

impl GpuData {
    /// The look uniform, little-endian.
    pub fn look_bytes(&self) -> Vec<u8> {
        self.look.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// The tables, little-endian.
    pub fn table_bytes(&self) -> Vec<u8> {
        self.tables.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
}

struct Packer {
    look: Vec<u32>,
    tables: Vec<f32>,
}

impl Packer {
    fn u(&mut self, at: usize, v: u32) {
        self.look[at] = v;
    }
    fn f(&mut self, at: usize, v: f64) {
        self.look[at] = (v as f32).to_bits();
    }
    fn fs(&mut self, at: usize, v: &[f64]) {
        for (k, &x) in v.iter().enumerate() {
            self.f(at + k, x);
        }
    }
    fn m3(&mut self, at: usize, m: &M3) {
        for (r, row) in m.iter().enumerate() {
            self.fs(at + r * 3, row);
        }
    }
    /// Appends values to the tables, returning their offset.
    fn table(&mut self, v: impl IntoIterator<Item = f64>) -> u32 {
        let at = self.tables.len() as u32;
        self.tables.extend(v.into_iter().map(|x| x as f32));
        at
    }
    /// A base density and channel-major dye densities. The CPU lets no
    /// light through a band whose density is NaN; such a band is packed
    /// as a huge base density with zero dyes, so the shader needs no NaN
    /// test (and GPUs may not keep NaNs).
    fn densities(&mut self, base: &[f64], dyes: &[f64]) -> (u32, u32) {
        let n = base.len();
        let channels = dyes.len() / n;
        let opaque: Vec<bool> = (0..n)
            .map(|i| base[i].is_nan() || (0..channels).any(|c| dyes[c * n + i].is_nan()))
            .collect();
        let b = self.table((0..n).map(|i| if opaque[i] { 1e30 } else { base[i] }));
        let d = self.table((0..channels * n).map(|k| if opaque[k % n] { 0.0 } else { dyes[k] }));
        (b, d)
    }
    /// A curve record: `[n, x[0..n], y[0..n]]`.
    fn curve(&mut self, c: &Curve) -> u32 {
        let n = c.x().len();
        self.table(
            std::iter::once(n as f64)
                .chain(c.x().iter().copied())
                .chain(c.y().iter().copied()),
        )
    }
}

impl Plan {
    /// The film stage's WGSL ([`shader`]); the same for every look.
    pub fn shaders(&self) -> Vec<ShaderStage> {
        vec![shader()]
    }

    /// The look uniform (binding 1), little-endian `u32` words.
    pub fn uniform_bytes(&self) -> Vec<u8> {
        self.gpu_data().look_bytes()
    }

    /// The look's tables (binding 0), little-endian `f32`.
    pub fn table_bytes(&self) -> Vec<u8> {
        self.gpu_data().table_bytes()
    }

    /// Both buffers at once.
    pub fn gpu_data(&self) -> GpuData {
        let mut p = Packer {
            look: vec![0; LOOK_WORDS.div_ceil(4) * 4],
            tables: Vec::new(),
        };
        let mut flags = 0u32;
        p.u(lk::NF, self.film_channels as u32);
        p.u(lk::NS, self.scan.channels as u32);

        // The grain's curves first, so dispatches can find them
        // (`grain_curve_offsets`).
        if let Some(g) = &self.grain {
            for curve in &g.layer_curves {
                p.curve(curve);
            }
        }
        let e = &self.expose;
        let lut = p.table(e.lut.iter().copied());
        p.u(lk::EXP_LUT, lut);
        p.u(lk::EXP_SIZE, e.lut_size as u32);
        p.f(lk::EXP_SCALE, e.exposure_scale);
        p.m3(lk::RGB_TO_XYZ, &e.rgb_to_xyz);
        for (c, curve) in self.film_curves.iter().enumerate() {
            let at = p.curve(curve);
            p.u(lk::FILM_CURVE + c, at);
        }

        if let Some(cp) = &self.couplers {
            flags |= F_COUPLERS;
            if cp.positive {
                flags |= F_POSITIVE;
            }
            if cp.crosstalk {
                flags |= F_CROSSTALK;
            }
            if cp.grey_referenced {
                flags |= F_GREY_REFERENCED;
            }
            p.m3(lk::CPL_MATRIX, &cp.matrix);
            if let Some(k) = cp.donor_k {
                flags |= F_DONOR_K;
                for (c, &v) in k.iter().enumerate() {
                    if v.is_finite() {
                        flags |= 1 << (DONOR_FINITE_SHIFT + c as u32);
                        p.f(lk::CPL_DONOR_K + c, v);
                    }
                }
            }
            p.fs(lk::CPL_DREF, &cp.d_ref);
            if let Some((kr, c_ref)) = &cp.receiver {
                flags |= F_RECEIVER;
                for (c, &v) in kr.iter().enumerate() {
                    if v.is_finite() {
                        flags |= 1 << (RECEIVER_FINITE_SHIFT + c as u32);
                        p.f(lk::CPL_KR + c, v);
                    }
                }
                p.fs(lk::CPL_CREF, c_ref);
            }
            p.fs(lk::CPL_DMAX, &cp.d_max);
            for (c, curve) in cp.curves_before.iter().enumerate() {
                let at = p.curve(curve);
                p.u(lk::CPL_CURVE + c, at);
            }
        }

        let (base, dyes) = p.densities(&self.film_base_density, &self.film_channel_density);
        p.u(lk::FILM_BASE, base);
        p.u(lk::FILM_DYES, dyes);
        if let Some(pp) = &self.print {
            flags |= F_PRINT;
            p.u(lk::NP, pp.channels as u32);
            let ls = p.table(
                (0..pp.channels)
                    .flat_map(|c| (0..WL).map(move |i| pp.light[i] * pp.sensitivity[c * WL + i])),
            );
            p.u(lk::PRT_LS, ls);
            p.fs(lk::PRT_FACTOR, &pp.factor);
            p.f(lk::PRT_EXPOSURE, pp.print_exposure);
            for (c, curve) in pp.curves.iter().enumerate() {
                let at = p.curve(curve);
                p.u(lk::PRT_CURVE + c, at);
            }
        }
        let s = &self.scan;
        let (sb, sd) = p.densities(&s.base_density, &s.channel_density);
        p.u(lk::SCN_BASE, sb);
        p.u(lk::SCN_DYES, sd);
        let cm = p.table(s.light_cmfs.iter().copied());
        p.u(lk::SCN_CMFS, cm);
        p.m3(lk::XYZ_TO_RGB, &s.xyz_to_rgb);
        if let Some(g) = &self.output_gamut {
            flags |= F_GAMUT;
            p.m3(lk::GMT_TO_XYZ, &g.to_xyz);
            p.m3(lk::GMT_FROM_XYZ, &g.from_xyz);
            p.fs(lk::GMT_KNEE, &[g.knee.0, g.knee.1, g.knee.2]);
            if let Some(l) = g.lightness {
                flags |= F_LIGHTNESS;
                p.fs(lk::GMT_LKNEE, &[l.0, l.1, l.2]);
            }
            let at = p.table(g.c_max.iter().copied());
            p.u(lk::GMT_CMAX, at);
        }
        if self.encoding == Encoding::Srgb {
            flags |= F_SRGB;
        }
        p.m3(lk::ENC_MATRIX, &self.encode_matrix);
        p.u(lk::FLAGS, flags);
        GpuData {
            look: p.look,
            tables: p.tables,
        }
    }

    /// Where each grain layer curve `[channel][sub-layer]` starts in the
    /// tables: they are packed first, in order.
    fn grain_curve_offsets(&self) -> Vec<u32> {
        let Some(g) = &self.grain else {
            return Vec::new();
        };
        let mut at = 0;
        g.layer_curves
            .iter()
            .map(|c| {
                let o = at as u32;
                at += 1 + 2 * c.x().len();
                o
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_lists_every_look_word_once() {
        let s = shader().source;
        for (name, _) in LOOK_LAYOUT {
            assert_eq!(s.matches(&format!("const LK_{name}:")).count(), 1, "{name}");
        }
        assert_eq!(lk::ENC_MATRIX + 9, LOOK_WORDS);
        for e in Entry::ALL {
            assert!(s.contains(&format!("fn {}(", e.name())), "{}", e.name());
            let storage = e
                .bindings()
                .iter()
                .filter(|b| !matches!(b, Binding::Look | Binding::Pass))
                .count();
            assert!(storage <= 7, "{e:?} uses {storage} storage buffers");
        }
    }
}
