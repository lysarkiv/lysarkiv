// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! One render as a list of compute dispatches, in the order of
//! [`Plan::render_region`]'s plane pipeline and on the same crops.

use super::{Entry, PASS_F, PASS_U, PASS_WORDS};
use crate::diffusion::Diffusion;
use crate::error::{Error, Result};
use crate::grain::{Stream, hash32};
use crate::plan::Plan;
use crate::render::{Region, RenderOptions};
use crate::spatial::{self, EXPONENTIAL_FIT, SMALL_SIGMA_MAX};

/// A rectangle in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// What a plane binding holds: a plane of the program, or nothing (the
/// caller binds any small buffer; the shader does not touch it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Plane(usize),
    Unused,
}

/// How a blur's result lands in its destination.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Combine {
    /// `dst = k · result`
    Set(f64),
    /// `dst += k · result`
    Add(f64),
    /// `dst *= result`
    Mul,
}

impl Combine {
    fn mode(self) -> (u32, f64) {
        match self {
            Combine::Set(k) => (0, k),
            Combine::Add(k) => (1, k),
            Combine::Mul => (2, 1.0),
        }
    }
}

/// One compute dispatch.
#[derive(Clone, Debug)]
pub struct Dispatch {
    pub entry: Entry,
    /// Planes for `r0`-`r5` (only those in [`Entry::bindings`] are bound).
    pub reads: [Slot; 6],
    /// Planes for `w0`-`w5`.
    pub writes: [Slot; 6],
    /// The `pass_` uniform, [`super::PASS_WORDS`] words.
    pub params: Vec<u32>,
    pub workgroups: [u32; 3],
}

impl Dispatch {
    /// Where an [`Entry::Expose`] reads the input crop: pixel `(x, y)` of
    /// it at float `offset + y row + x channels` of `input` (3 or 4
    /// channels; the program reads a packed RGB crop).
    pub fn read_input(&mut self, row: usize, channels: usize, offset: usize) {
        debug_assert_eq!(self.entry, Entry::Expose);
        self.params[PASS_U..PASS_U + 3].copy_from_slice(&[
            row as u32,
            channels as u32,
            offset as u32,
        ]);
    }

    /// Where an [`Entry::Encode`] writes the region: pixel `(x, y)` of it
    /// at float `offset + y row + x channels` of `output` (3, or 4 with
    /// alpha 1; the program writes a packed RGB region).
    pub fn write_output(&mut self, row: usize, channels: usize, offset: usize) {
        debug_assert_eq!(self.entry, Entry::Encode);
        self.params[PASS_U + 1..PASS_U + 4].copy_from_slice(&[
            row as u32,
            channels as u32,
            offset as u32,
        ]);
    }
}

/// Everything one region's render does on the GPU.
#[derive(Clone, Debug)]
pub struct Program {
    /// In frame pixels: the input crop (the planes' size), the crops the
    /// development, the grain and the print work on, and the region.
    pub crops: [Rect; 5],
    /// How many planes the dispatches use, each `crops[0].w × crops[0].h`
    /// `f32`.
    pub planes: usize,
    pub dispatches: Vec<Dispatch>,
}

impl Program {
    /// Values per plane.
    pub fn plane_len(&self) -> usize {
        self.crops[0].w * self.crops[0].h
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Copy,
    Fir,
    Iir,
}

fn kind(sigma: f64) -> Kind {
    // A kernel of radius 0 is the identity (its one weight is 1).
    if !(sigma > 0.0 && sigma.is_finite())
        || (sigma < SMALL_SIGMA_MAX && spatial::kernel(sigma).1 == 0)
    {
        Kind::Copy
    } else if sigma >= SMALL_SIGMA_MAX {
        Kind::Iir
    } else {
        Kind::Fir
    }
}

/// The largest FIR radius: sigma below 3, truncated at 3 sigma.
const FIR_MAX_TAPS: usize = 19;

/// The Young-van Vliet filter of this sigma as three first-order sections
/// `y += c (x - y)`: `[c1, re c2, im c2]`, the third section being the
/// conjugate of the second. Their product is the CPU's third-order
/// recursion `1 / (1 - b1 z⁻¹ - b2 z⁻² - b3 z⁻³)` with its gain `B`.
pub(crate) fn iir_sections(sigma: f64) -> [f64; 3] {
    let [_, b1, b2, b3] = spatial::yvv(sigma);
    // The poles are the roots of z³ - b1 z² - b2 z - b3: one real in
    // (0, 1) (the polynomial is -b3 < 0 at 0 and the gain B > 0 at 1) and
    // a complex pair.
    let f = |z: f64| ((z - b1) * z - b2) * z - b3;
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..200 {
        let m = 0.5 * (lo + hi);
        if f(m) < 0.0 {
            lo = m;
        } else {
            hi = m;
        }
    }
    let r = 0.5 * (lo + hi);
    // z³ - b1 z² - b2 z - b3 = (z - r)(z² + a z + b)
    let a = r - b1;
    let b = a * r - b2;
    let (re, im) = (-0.5 * a, (b - 0.25 * a * a).max(0.0).sqrt());
    [1.0 - r, 1.0 - re, -im]
}

/// A recursive blur's state: the real section's value, then the complex
/// pair's two (real and imaginary parts).
pub(crate) type IirState = [f64; 5];

/// One step of the sections (`y += c (x - y)` each), as the shader's
/// `iir_step`.
pub(crate) fn iir_step(c: &[f64; 3], s: &mut IirState, x: f64) -> f64 {
    let mul = |a: (f64, f64), b: (f64, f64)| (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0);
    s[0] += c[0] * (x - s[0]);
    let dv = mul((c[1], c[2]), (s[0] - s[1], -s[2]));
    s[1] += dv.0;
    s[2] += dv.1;
    let dq = mul((c[1], -c[2]), (s[1] - s[3], s[2] - s[4]));
    s[3] += dq.0;
    s[4] += dq.1;
    s[3]
}

/// The state after `len` steps on zero input, as a matrix of the state
/// before them: the sections are linear, so a chunk of a line started from
/// state `s` ends at `M s` plus where it ends from zero.
pub(crate) fn iir_carry(c: &[f64; 3], len: usize) -> [[f64; 5]; 5] {
    let mut step = [[0.0; 5]; 5];
    for j in 0..5 {
        let mut s = [0.0; 5];
        s[j] = 1.0;
        iir_step(c, &mut s, 0.0);
        for i in 0..5 {
            step[i][j] = s[i];
        }
    }
    let product = |a: &[[f64; 5]; 5], b: &[[f64; 5]; 5]| {
        std::array::from_fn(|i| std::array::from_fn(|j| (0..5).map(|k| a[i][k] * b[k][j]).sum()))
    };
    let mut out: [[f64; 5]; 5] =
        std::array::from_fn(|i| std::array::from_fn(|j| f64::from(i == j)));
    let (mut power, mut n) = (step, len);
    while n > 0 {
        if n & 1 == 1 {
            out = product(&out, &power);
        }
        power = product(&power, &power);
        n >>= 1;
    }
    out
}

/// Threads per workgroup of a recursive blur pass ([`Entry::IirScan`]).
const SCAN_THREADS: usize = 64;
/// Columns per workgroup, side by side in memory; each is cut into
/// `SCAN_THREADS / SCAN_COLUMNS` chunks.
const SCAN_COLUMNS: usize = 8;

struct Params(Vec<u32>);

impl Params {
    fn u(&mut self, i: usize, v: u32) {
        self.0[PASS_U + i] = v;
    }
    fn f(&mut self, i: usize, v: f64) {
        self.0[PASS_F + i] = (v as f32).to_bits();
    }
}

fn slots(planes: &[usize]) -> [Slot; 3] {
    std::array::from_fn(|i| planes.get(i).map_or(Slot::Unused, |&p| Slot::Plane(p)))
}

fn six(a: [Slot; 3], b: [Slot; 3]) -> [Slot; 6] {
    [a[0], a[1], a[2], b[0], b[1], b[2]]
}

const NONE3: [Slot; 3] = [Slot::Unused; 3];

struct Builder {
    /// Blur lane by lane where that needs fewer scratch planes.
    lean: bool,
    stride: usize,
    origin: (usize, usize),
    free: Vec<usize>,
    planes: usize,
    out: Vec<Dispatch>,
}

impl Builder {
    fn alloc(&mut self, n: usize) -> Vec<usize> {
        (0..n)
            .map(|_| {
                self.free.pop().unwrap_or_else(|| {
                    self.planes += 1;
                    self.planes - 1
                })
            })
            .collect()
    }

    fn release(&mut self, planes: &[usize]) {
        self.free.extend(planes.iter().rev());
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &mut self,
        entry: Entry,
        rect: Rect,
        lanes: usize,
        reads: [Slot; 6],
        writes: [Slot; 6],
        set: impl FnOnce(&mut Params),
    ) {
        let mut p = Params(vec![0; PASS_WORDS]);
        p.0[..8].copy_from_slice(&[
            rect.x as u32,
            rect.y as u32,
            rect.w as u32,
            rect.h as u32,
            self.stride as u32,
            lanes as u32,
            self.origin.0 as u32,
            self.origin.1 as u32,
        ]);
        set(&mut p);
        let workgroups = match entry {
            Entry::Fir => [
                rect.w.div_ceil(32) as u32,
                rect.h.div_ceil(32) as u32,
                lanes as u32,
            ],
            Entry::IirScan => [rect.w.div_ceil(SCAN_COLUMNS) as u32, lanes as u32, 1],
            _ => [rect.w.div_ceil(16) as u32, rect.h.div_ceil(16) as u32, 1],
        };
        self.out.push(Dispatch {
            entry,
            reads,
            writes,
            params: p.0,
            workgroups,
        });
    }

    /// Gaussian blurs of `src[l]` into `dst[l]` with `sigma[l]`, as
    /// `spatial::gaussian_into` (FIR below sigma 3, IIR above, a copy for
    /// zero), combined per lane.
    fn blur(
        &mut self,
        rect: Rect,
        src: &[usize],
        dst: &[usize],
        sigma: &[f64],
        combine: &[Combine],
    ) {
        for k in [Kind::Copy, Kind::Fir, Kind::Iir] {
            let lanes: Vec<usize> = (0..src.len()).filter(|&l| kind(sigma[l]) == k).collect();
            if lanes.is_empty() {
                continue;
            }
            let n = lanes.len();
            let s: Vec<usize> = lanes.iter().map(|&l| src[l]).collect();
            let d: Vec<usize> = lanes.iter().map(|&l| dst[l]).collect();
            let set_combine = |p: &mut Params| {
                for (i, &l) in lanes.iter().enumerate() {
                    let (mode, scale) = combine[l].mode();
                    p.u(4 + i, mode);
                    p.f(i, scale);
                }
            };
            match k {
                Kind::Copy => {
                    self.dispatch(
                        Entry::Copy,
                        rect,
                        n,
                        six(slots(&s), NONE3),
                        six(slots(&d), NONE3),
                        set_combine,
                    );
                }
                Kind::Fir => {
                    let kernels: Vec<(Vec<f64>, usize)> =
                        lanes.iter().map(|&l| spatial::kernel(sigma[l])).collect();
                    let set_kernels = |p: &mut Params| {
                        for (i, (w, r)) in kernels.iter().enumerate() {
                            debug_assert!(w.len() <= FIR_MAX_TAPS);
                            p.u(i, *r as u32);
                            for (t, &v) in w.iter().enumerate() {
                                p.f(3 + i * FIR_MAX_TAPS + t, v);
                            }
                        }
                    };
                    self.dispatch(
                        Entry::Fir,
                        rect,
                        n,
                        six(slots(&s), NONE3),
                        six(slots(&d), NONE3),
                        |p| {
                            set_kernels(p);
                            set_combine(p);
                        },
                    );
                }
                Kind::Iir => {
                    let coeffs: Vec<[f64; 3]> =
                        lanes.iter().map(|&l| iir_sections(sigma[l])).collect();
                    let combine: Vec<Combine> = lanes.iter().map(|&l| combine[l]).collect();
                    if self.lean && combine.iter().any(|c| !matches!(c, Combine::Set(_))) {
                        // Two scratch planes rather than two per lane.
                        for i in 0..n {
                            self.iir(rect, &s[i..=i], &d[i..=i], &coeffs[i..=i], &combine[i..=i]);
                        }
                    } else {
                        self.iir(rect, &s, &d, &coeffs, &combine);
                    }
                }
            }
        }
    }

    /// The recursive blur of `src` into `dst`, combined, per lane: down
    /// the columns, then along the rows as the columns of a transposed
    /// copy, transposed back into `dst` (a separable blur's axes can go in
    /// either order). A blur that sets `dst` uses it as its scratch.
    fn iir(
        &mut self,
        rect: Rect,
        src: &[usize],
        dst: &[usize],
        coeffs: &[[f64; 3]],
        combine: &[Combine],
    ) {
        let n = src.len();
        debug_assert!(src.iter().all(|p| !dst.contains(p)));
        let sets = combine.iter().all(|c| matches!(c, Combine::Set(_)));
        let tmp = if sets { dst.to_vec() } else { self.alloc(n) };
        let flipped = self.alloc(n);
        let set_coeffs = |p: &mut Params| {
            for (i, c) in coeffs.iter().enumerate() {
                for (j, &v) in c.iter().enumerate() {
                    p.f(3 + i * 3 + j, v);
                }
            }
        };
        let scan = |b: &mut Self, rect: Rect, from: Option<&[usize]>, to: &[usize]| {
            let chunk = rect.h.div_ceil(SCAN_THREADS / SCAN_COLUMNS);
            for backward in [false, true] {
                let reads = match from {
                    Some(from) if !backward => six(slots(from), NONE3),
                    _ => [Slot::Unused; 6],
                };
                b.dispatch(Entry::IirScan, rect, n, reads, six(slots(to), NONE3), |p| {
                    set_coeffs(p);
                    p.u(1, backward as u32);
                    p.u(2, chunk as u32);
                    p.u(3, (from.is_none() || backward) as u32);
                    for (i, c) in coeffs.iter().enumerate() {
                        let m = iir_carry(c, chunk);
                        for (k, &v) in m.iter().flatten().enumerate() {
                            p.f(16 + 25 * i + k, v);
                        }
                    }
                });
            }
        };
        scan(self, rect, Some(src), &tmp);
        let stride = self.stride;
        let at = (rect.y * stride + rect.x) as u32;
        let whole = Rect {
            x: 0,
            y: 0,
            w: rect.w,
            h: rect.h,
        };
        self.dispatch(
            Entry::Transpose,
            whole,
            n,
            six(slots(&tmp), NONE3),
            six(slots(&flipped), NONE3),
            |p| {
                p.u(0, at);
                p.u(1, stride as u32);
                p.u(2, 0);
                p.u(3, rect.h as u32);
                for i in 0..n {
                    p.u(4 + i, 0);
                    p.f(i, 1.0);
                }
            },
        );
        if !sets {
            self.release(&tmp);
        }
        self.stride = rect.h;
        let rows = Rect {
            x: 0,
            y: 0,
            w: rect.h,
            h: rect.w,
        };
        scan(self, rows, None, &flipped);
        self.dispatch(
            Entry::Transpose,
            rows,
            n,
            six(slots(&flipped), NONE3),
            six(slots(dst), NONE3),
            |p| {
                p.u(0, 0);
                p.u(1, rect.h as u32);
                p.u(2, at);
                p.u(3, stride as u32);
                for (i, c) in combine.iter().enumerate() {
                    let (mode, scale) = c.mode();
                    p.u(4 + i, mode);
                    p.f(i, scale);
                }
            },
        );
        self.stride = stride;
        self.release(&flipped);
    }

    /// `spatial::core_and_tail`: `(1 - w) gaussian(sigma) + w
    /// exponential(decay)`, per lane.
    fn core_and_tail(
        &mut self,
        rect: Rect,
        src: &[usize],
        dst: &[usize],
        sigma: &[f64],
        decay: &[f64],
        weight: &[f64],
    ) {
        let core: Vec<Combine> = weight.iter().map(|w| Combine::Set(1.0 - w)).collect();
        self.blur(rect, src, dst, sigma, &core);
        let tails: Vec<usize> = (0..src.len()).filter(|&l| weight[l] != 0.0).collect();
        if tails.is_empty() {
            return;
        }
        let s: Vec<usize> = tails.iter().map(|&l| src[l]).collect();
        let d: Vec<usize> = tails.iter().map(|&l| dst[l]).collect();
        for (amp, ratio) in EXPONENTIAL_FIT {
            let sig: Vec<f64> = tails.iter().map(|&l| ratio * decay[l]).collect();
            let comb: Vec<Combine> = tails
                .iter()
                .map(|&l| Combine::Add(weight[l] * amp))
                .collect();
            self.blur(rect, &s, &d, &sig, &comb);
        }
    }

    /// `dst = a · dst + b · src`, per lane.
    fn mix(&mut self, rect: Rect, dst: &[usize], src: &[usize], a: &[f64], b: &[f64]) {
        self.dispatch(
            Entry::Mix,
            rect,
            dst.len(),
            six(slots(src), NONE3),
            six(slots(dst), NONE3),
            |p| {
                for l in 0..dst.len() {
                    p.f(2 * l, a[l]);
                    p.f(2 * l + 1, b[l]);
                }
            },
        );
    }

    fn diffusion(&mut self, rect: Rect, out: Rect, raw: &[usize], model: &Diffusion, pitch: f64) {
        let nf = raw.len();
        let (direct, weights): (Vec<_>, Vec<_>) = (0..nf).map(|ch| model.blend(ch, pitch)).unzip();
        let sigma = Diffusion::taps(pitch);
        // The lobes of one grid (1: full resolution), each blurred and
        // added to `dst` with its weight (set by the first unless `add`).
        let blurs = |builder: &mut Self, rect, src: &[usize], dst: &[usize], scale, add: bool| {
            let mut first = !add;
            for (i, s) in sigma.into_iter().enumerate() {
                if Diffusion::grid(s) != scale {
                    continue;
                }
                let combine: Vec<_> = weights
                    .iter()
                    .map(|w| {
                        if first {
                            Combine::Set(w[i])
                        } else {
                            Combine::Add(w[i])
                        }
                    })
                    .collect();
                let s = if scale > 1 {
                    Diffusion::coarse_sigma(s, scale)
                } else {
                    s
                };
                builder.blur(rect, src, dst, &[s; 3][..nf], &combine);
                first = false;
            }
        };

        // Allocated after the first grid's blur, so diffusion needs no
        // more planes than halation (the half-resolution grid's lobes take
        // the small FIR, which needs no scratch).
        let mut acc: Option<Vec<usize>> = None;
        for scale in Diffusion::grids(pitch) {
            let reduced = self.alloc(nf);
            let blurred = self.alloc(nf);
            let small = Rect {
                x: 0,
                y: 0,
                w: Diffusion::coarse_size(rect.w, scale),
                h: Diffusion::coarse_size(rect.h, scale),
            };
            self.dispatch(
                Entry::DiffusionReduce,
                small,
                nf,
                six(slots(raw), NONE3),
                six(slots(&reduced), NONE3),
                |p| {
                    p.u(0, scale as u32);
                    p.u(1, rect.w as u32);
                    p.u(2, rect.h as u32);
                },
            );
            let stride = std::mem::replace(&mut self.stride, small.w);
            blurs(self, small, &reduced, &blurred, scale, false);
            self.stride = stride;
            self.release(&reduced);
            let add = acc.is_some();
            let dst = acc.get_or_insert_with(|| self.alloc(nf)).clone();
            // The mix reads only `out`.
            self.dispatch(
                Entry::DiffusionExpand,
                out,
                nf,
                six(slots(&blurred), NONE3),
                six(slots(&dst), NONE3),
                |p| {
                    p.u(0, scale as u32);
                    p.u(1, small.w as u32);
                    p.u(2, small.h as u32);
                    p.u(3, add as u32);
                },
            );
            self.release(&blurred);
        }
        let add = acc.is_some();
        let acc = acc.unwrap_or_else(|| self.alloc(nf));
        // As the CPU: the fine lobes blur `out` with their own reach, not
        // the whole exposure crop, which is there for the coarse grids.
        if sigma.into_iter().any(|s| Diffusion::grid(s) == 1) {
            let fine = intersect(
                grow(out, Diffusion::fine_reach(pitch), usize::MAX, usize::MAX),
                rect,
            );
            // Outside `out` `acc` holds nothing the mix reads.
            blurs(self, fine, raw, &acc, 1, add);
        }
        self.mix(out, raw, &acc, &direct, &[1.0; 3][..nf]);
        self.release(&acc);
    }

    /// `v = a · v + c`, then `max(v, 0)` if `clamp`, per lane.
    fn affine(&mut self, rect: Rect, planes: &[usize], a: &[f64], c: &[f64], clamp: bool) {
        self.dispatch(
            Entry::Affine,
            rect,
            planes.len(),
            [Slot::Unused; 6],
            six(slots(planes), NONE3),
            |p| {
                p.u(0, clamp as u32);
                for l in 0..planes.len() {
                    p.f(2 * l, a[l]);
                    p.f(2 * l + 1, c[l]);
                }
            },
        );
    }
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = ((a.x + a.w).min(b.x + b.w), (a.y + a.h).min(b.y + b.h));
    Rect {
        x: x0,
        y: y0,
        w: x1.saturating_sub(x0),
        h: y1.saturating_sub(y0),
    }
}

fn grow(r: Rect, m: usize, width: usize, height: usize) -> Rect {
    let (x0, y0) = (r.x.saturating_sub(m), r.y.saturating_sub(m));
    let (x1, y1) = (
        (r.x + r.w).saturating_add(m).min(width),
        (r.y + r.h).saturating_add(m).min(height),
    );
    Rect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

/// The seed part of `grain::pixel_key`.
fn seed_key(seed: u64) -> u32 {
    hash32(seed as u32 ^ hash32((seed >> 32) as u32 ^ 0x9e37_79b9))
}

impl Plan {
    /// The crops a region's render works on, in frame pixels, as
    /// [`Plan::render_region`] uses them: the input crop, then after
    /// camera diffusion and halation, after the couplers' spread, after the grain, and the region
    /// itself. Each is the next grown by the reach of the step in between,
    /// clamped to the frame.
    pub fn crops(&self, width: usize, height: usize, region: Region, pitch_um: f64) -> [Rect; 5] {
        let [r_halation, r_couplers, r_grain, r_unsharp] = self.reaches(pitch_um);
        let c4 = Rect {
            x: region.x,
            y: region.y,
            w: region.width,
            h: region.height,
        };
        let c3 = grow(c4, r_unsharp, width, height);
        let c2 = grow(c3, r_grain, width, height);
        let c1 = grow(c2, r_couplers, width, height);
        let c0 = grow(c1, r_halation, width, height);
        [c0, c1, c2, c3, c4]
    }

    /// The GPU dispatches that render `region` of a `width` × `height`
    /// frame, the same steps as [`Plan::render_region`].
    pub fn gpu_program(
        &self,
        width: usize,
        height: usize,
        region: Region,
        opts: &RenderOptions,
    ) -> Result<Program> {
        self.gpu_program_with(width, height, region, opts, false)
    }

    /// The same, with `lean` blurring lane by lane where that needs fewer
    /// scratch planes (slower, but bigger tiles fit).
    pub fn gpu_program_with(
        &self,
        width: usize,
        height: usize,
        region: Region,
        opts: &RenderOptions,
        lean: bool,
    ) -> Result<Program> {
        let pitch = opts.pixel_pitch_um;
        if !(pitch.is_finite() && pitch > 0.0) {
            return Err(Error::parameter("the pixel pitch must be above zero"));
        }
        if region.x.checked_add(region.width).is_none_or(|e| e > width)
            || region
                .y
                .checked_add(region.height)
                .is_none_or(|e| e > height)
            || region.width == 0
            || region.height == 0
        {
            return Err(Error::parameter(
                "the region must lie inside the frame and not be empty",
            ));
        }
        let crops = self.crops(width, height, region, pitch);
        let c0 = crops[0];
        if c0
            .w
            .checked_mul(c0.h)
            .is_none_or(|n| n > u32::MAX as usize / 4)
        {
            return Err(Error::parameter("the region is too large for one program"));
        }
        let local = |c: Rect| Rect {
            x: c.x - c0.x,
            y: c.y - c0.y,
            ..c
        };
        let [exposure, r1, r2, r3, r4] = crops.map(local);
        let r0 = if self.camera_diffusion.is_some() {
            local(grow(crops[1], self.halation_reach(pitch), width, height))
        } else {
            exposure
        };
        let nf = self.film_channels;
        let mut b = Builder {
            lean,
            stride: c0.w,
            origin: (c0.x, c0.y),
            free: Vec::new(),
            planes: 0,
            out: Vec::new(),
        };

        // Exposure, camera diffusion, then halation.
        let raw = b.alloc(nf);
        b.dispatch(
            Entry::Expose,
            exposure,
            nf,
            [Slot::Unused; 6],
            six(slots(&raw), NONE3),
            |p| {
                p.u(0, (c0.w * 3) as u32);
                p.u(1, 3);
            },
        );
        if let Some(diffusion) = &self.camera_diffusion {
            b.diffusion(exposure, r0, &raw, diffusion, pitch);
        }
        if let Some(h) = &self.halation {
            if h.scatters(nf) {
                let acc = b.alloc(nf);
                let core: Vec<f64> = (0..nf)
                    .map(|c| (h.scatter_core_um[c] / pitch).max(1e-6))
                    .collect();
                let tail: Vec<f64> = (0..nf)
                    .map(|c| (h.scatter_tail_um[c] / pitch).max(1e-6))
                    .collect();
                b.core_and_tail(r0, &raw, &acc, &core, &tail, &h.scatter_tail_weight[..nf]);
                let s = h.scatter_amount;
                b.mix(r0, &raw, &acc, &vec![1.0 - s; nf], &vec![s; nf]);
                b.release(&acc);
            }
            if h.bounces(nf) {
                let norm = |c: usize| {
                    if h.renormalize {
                        1.0 + h.strength[c]
                    } else {
                        1.0
                    }
                };
                // A channel of zero strength stays as it is (the CPU skips it too).
                let lanes: Vec<usize> = (0..nf)
                    .filter(|&c| !(h.strength[c] == 0.0 && norm(c) == 1.0))
                    .collect();
                if !lanes.is_empty() {
                    let n = lanes.len();
                    let src: Vec<usize> = lanes.iter().map(|&c| raw[c]).collect();
                    let acc = b.alloc(n);
                    for (k, &wk) in h.bounce_weights.iter().enumerate() {
                        let sigma: Vec<f64> = lanes
                            .iter()
                            .map(|&c| {
                                (h.first_sigma_um[c] / pitch * ((k + 1) as f64).sqrt()).max(1e-6)
                            })
                            .collect();
                        let comb = if k == 0 {
                            Combine::Set(wk)
                        } else {
                            Combine::Add(wk)
                        };
                        b.blur(r0, &src, &acc, &sigma, &vec![comb; n]);
                    }
                    let a: Vec<f64> = lanes.iter().map(|&c| 1.0 / norm(c)).collect();
                    let bb: Vec<f64> = lanes.iter().map(|&c| h.strength[c] / norm(c)).collect();
                    b.mix(r0, &src, &acc, &a, &bb);
                    b.release(&acc);
                }
            }
        }

        // Development, with the coupler correction spread over the
        // development crop.
        let density = match self.couplers.as_ref().and_then(|c| c.diffusion) {
            Some((size, tail, weight)) => {
                let corr = b.alloc(nf);
                b.dispatch(
                    Entry::DevelopStart,
                    r1,
                    nf,
                    [Slot::Unused; 6],
                    six(slots(&raw), slots(&corr)),
                    |p| p.u(0, 1),
                );
                let spread = b.alloc(nf);
                b.core_and_tail(
                    r1,
                    &corr,
                    &spread,
                    &vec![size / pitch; nf],
                    &vec![tail / pitch; nf],
                    &vec![weight; nf],
                );
                b.release(&corr);
                b.dispatch(
                    Entry::DevelopFinish,
                    r2,
                    nf,
                    six(slots(&raw), NONE3),
                    six(slots(&spread), NONE3),
                    |_| {},
                );
                b.release(&raw);
                spread
            }
            None => {
                b.dispatch(
                    Entry::DevelopStart,
                    r2,
                    nf,
                    [Slot::Unused; 6],
                    six(slots(&raw), NONE3),
                    |p| p.u(0, 0),
                );
                raw
            }
        };

        let density = match &self.grain {
            Some(g) => self.gpu_grain(&mut b, r2, density, pitch, opts.seed, g),
            None => density,
        };

        // Print, scan, sharpen, encode.
        let rgb = b.alloc(3);
        b.dispatch(
            Entry::PrintScan,
            r3,
            nf,
            six(slots(&density), NONE3),
            six(slots(&rgb), NONE3),
            |_| {},
        );
        b.release(&density);
        let (blurred, amount) = match self.unsharp {
            Some((sigma, amount)) => {
                let bl = b.alloc(3);
                b.blur(r3, &rgb, &bl, &[sigma; 3], &[Combine::Set(1.0); 3]);
                (bl, amount)
            }
            None => (rgb.clone(), 0.0),
        };
        b.dispatch(
            Entry::Encode,
            r4,
            3,
            six(slots(&rgb), slots(&blurred)),
            [Slot::Unused; 6],
            |p| {
                p.u(0, self.unsharp.is_some() as u32);
                p.u(1, (r4.w * 3) as u32);
                p.u(2, 3);
                p.f(0, amount);
            },
        );
        Ok(Program {
            crops,
            planes: b.planes,
            dispatches: b.out,
        })
    }

    /// `GrainPlan::apply` on the density planes; returns the planes that
    /// hold the grainy density.
    fn gpu_grain(
        &self,
        b: &mut Builder,
        rect: Rect,
        density: Vec<usize>,
        pitch: f64,
        seed: u64,
        g: &crate::grain::GrainPlan,
    ) -> Vec<usize> {
        let nf = g.channels.min(density.len());
        let curves = self.grain_curve_offsets();
        let key = seed_key(seed);
        let independent = (1.0 - g.luma).sqrt();
        let shared = g.luma.sqrt();
        let layer = b.alloc(nf);
        let mut acc = b.alloc(nf);
        for s in 0..g.sublayers {
            let idx = |c: usize| c * g.sublayers + s;
            let od: Vec<f64> = (0..nf)
                .map(|c| g.density_max_layers[idx(c)] / g.particles_per_pixel(idx(c), pitch))
                .collect();
            b.dispatch(
                Entry::GrainDraw,
                rect,
                nf,
                six(slots(&density), NONE3),
                six(slots(&layer), NONE3),
                |p| {
                    p.u(0, key);
                    p.u(1, Stream::SharedParticles { sublayer: s }.id());
                    p.u(8, g.positive as u32);
                    p.f(0, independent);
                    p.f(1, shared);
                    for (c, &od) in od.iter().enumerate() {
                        let i = idx(c);
                        p.u(2 + c, curves[i]);
                        p.u(
                            5 + c,
                            Stream::Particles {
                                channel: c,
                                sublayer: s,
                            }
                            .id(),
                        );
                        let lane = [
                            g.density_min_layers[i],
                            g.density_max_layers[i],
                            g.particles_per_pixel(i, pitch),
                            od,
                            g.uniformity[c],
                        ];
                        for (k, &v) in lane.iter().enumerate() {
                            p.f(2 + c * 5 + k, v);
                        }
                    }
                },
            );
            let sigma: Vec<f64> = od.iter().map(|od| g.blur_dye_clouds * od.sqrt()).collect();
            let comb = if s == 0 {
                Combine::Set(1.0)
            } else {
                Combine::Add(1.0)
            };
            b.blur(rect, &layer, &acc, &sigma, &vec![comb; nf]);
        }
        let gain = self.preview_grain_gain(pitch);
        let scaled = gain.iter().any(|&g| g != 1.0);
        if !scaled {
            b.release(&density);
        }
        let micro = g.micro_sigma(pitch);
        if micro > 0.05 {
            let s2 = micro.powi(2).ln_1p();
            b.dispatch(
                Entry::GrainClumps,
                rect,
                nf,
                [Slot::Unused; 6],
                six(slots(&layer), NONE3),
                |p| {
                    p.u(0, key);
                    p.u(1, Stream::SharedClumps.id());
                    for c in 0..nf {
                        p.u(2 + c, Stream::Clumps { channel: c }.id());
                    }
                    p.f(0, independent);
                    p.f(1, shared);
                    p.f(2, s2.sqrt());
                    p.f(3, s2);
                },
            );
            let sigma = g.micro_blur_px(pitch).unwrap_or(0.0);
            b.blur(
                rect,
                &layer,
                &acc,
                &vec![sigma; nf],
                &vec![Combine::Mul; nf],
            );
        }
        let mut layer = layer;
        if g.blur > 0.0 {
            b.blur(
                rect,
                &acc,
                &layer,
                &vec![g.blur; nf],
                &vec![Combine::Set(1.0); nf],
            );
            std::mem::swap(&mut acc, &mut layer);
        }
        let dmin: Vec<f64> = g.density_min[..nf].to_vec();
        let (us, ua) = g.usm;
        let out = if us > 0.0 && ua > 0.0 {
            b.affine(rect, &acc, &vec![1.0; nf], &vec![0.0; nf], true);
            b.blur(
                rect,
                &acc,
                &layer,
                &vec![us; nf],
                &vec![Combine::Set(1.0); nf],
            );
            b.dispatch(
                Entry::GrainFinish,
                rect,
                nf,
                six(slots(&acc), NONE3),
                six(slots(&layer), NONE3),
                |p| {
                    p.f(0, ua);
                    for (c, &d) in dmin.iter().enumerate() {
                        p.f(1 + c, d);
                    }
                },
            );
            b.release(&acc);
            layer
        } else {
            let neg: Vec<f64> = dmin.iter().map(|d| -d).collect();
            b.affine(rect, &acc, &vec![1.0; nf], &neg, false);
            b.release(&layer);
            acc
        };
        if scaled {
            // The grain's departure from the density, scaled.
            let rest: Vec<f64> = gain.iter().map(|g| 1.0 - g).collect();
            b.mix(rect, &out, &density, &gain, &rest);
            b.release(&density);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sections' product is the CPU's recursion: a step response and an
    /// impulse response run through both agree.
    #[test]
    fn sections_are_the_third_order_recursion() {
        for sigma in [3.0, 5.5, 17.0, 60.0, 150.0] {
            let [_, b1, b2, b3] = spatial::yvv(sigma);
            let [c1, cr, ci] = iir_sections(sigma);
            let n = 2000;
            let x: Vec<f64> = (0..n).map(|i| if i == 300 { 1.0 } else { 0.25 }).collect();
            // Direct form, started at steady state.
            let bb = 1.0 - (b1 + b2 + b3);
            let (mut w1, mut w2, mut w3) = (x[0], x[0], x[0]);
            let mut direct = Vec::new();
            for &v in &x {
                let w = bb * v + b1 * w1 + b2 * w2 + b3 * w3;
                direct.push(w);
                (w3, w2, w1) = (w2, w1, w);
            }
            // Sections.
            let mul = |a: (f64, f64), b: (f64, f64)| (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0);
            let (mut u, mut v, mut q) = (x[0], (x[0], 0.0), (x[0], 0.0));
            for (i, &xi) in x.iter().enumerate() {
                u += c1 * (xi - u);
                let d = mul((cr, ci), (u - v.0, -v.1));
                v = (v.0 + d.0, v.1 + d.1);
                let d = mul((cr, -ci), (v.0 - q.0, v.1 - q.1));
                q = (q.0 + d.0, q.1 + d.1);
                assert!(
                    (q.0 - direct[i]).abs() < 1e-9 && q.1.abs() < 1e-9,
                    "sigma {sigma} at {i}: {q:?} vs {}",
                    direct[i]
                );
            }
        }
    }

    /// A line cut into chunks, each run from zero and then carried from
    /// the chunk before (as the shader's `iir_scan`), equals the whole
    /// line run in one go.
    #[test]
    fn chunks_with_their_carry_match_the_whole_line() {
        for sigma in [3.0, 8.0, 40.0, 150.0] {
            let c = iir_sections(sigma);
            let n = 1000;
            // Steps, a spike and a ramp, up to 30.
            let x: Vec<f64> = (0..n)
                .map(|i| match i % 300 {
                    0..=29 => 30.0,
                    30..=199 => (i % 300) as f64 / 200.0,
                    _ => 0.05,
                })
                .collect();
            let mut s = [x[0]; 5];
            (s[2], s[4]) = (0.0, 0.0);
            let whole: Vec<f64> = x.iter().map(|&v| iir_step(&c, &mut s, v)).collect();
            for chunk in [1, 7, 64, 333] {
                let carry = iir_carry(&c, chunk);
                let mut start = [x[0], x[0], 0.0, x[0], 0.0];
                for (k, part) in x.chunks(chunk).enumerate() {
                    let mut s = start;
                    for (j, &v) in part.iter().enumerate() {
                        let y = iir_step(&c, &mut s, v);
                        let want = whole[k * chunk + j];
                        assert!(
                            (y - want).abs() < 1e-9 * 30.0,
                            "sigma {sigma}, chunk {chunk}, sample {}: {y} vs {want}",
                            k * chunk + j
                        );
                    }
                    // The next chunk's start, from this chunk's from zero.
                    let mut local = [0.0; 5];
                    for &v in part {
                        iir_step(&c, &mut local, v);
                    }
                    start = std::array::from_fn(|i| {
                        (0..5).map(|j| carry[i][j] * start[j]).sum::<f64>() + local[i]
                    });
                }
            }
        }
    }
}
