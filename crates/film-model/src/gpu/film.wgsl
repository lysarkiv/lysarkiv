// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//
// The film stage on the GPU. The header above (written by gpu/mod.rs)
// declares the look's word offsets and flags. Every function here mirrors
// one in the CPU reference, named in its comment; the arithmetic is f32.

struct LookBuf {
    w: array<vec4<u32>, LOOK_VEC4S>,
}

struct PassBuf {
    rect: vec4<u32>, // x, y, width, height, in plane pixels
    geo: vec4<u32>,  // plane stride, lanes, frame x and y of the plane's origin
    u: array<vec4<u32>, PASS_U_VEC4S>,
    f: array<vec4<f32>, PASS_F_VEC4S>,
}

@group(0) @binding(0) var<storage, read> tables: array<f32>;
@group(0) @binding(1) var<uniform> look: LookBuf;
@group(0) @binding(2) var<uniform> pass_: PassBuf;
@group(0) @binding(3) var<storage, read> input: array<f32>;
@group(0) @binding(4) var<storage, read_write> output: array<f32>;
@group(0) @binding(5) var<storage, read> r0: array<f32>;
@group(0) @binding(6) var<storage, read> r1: array<f32>;
@group(0) @binding(7) var<storage, read> r2: array<f32>;
@group(0) @binding(8) var<storage, read> r3: array<f32>;
@group(0) @binding(9) var<storage, read> r4: array<f32>;
@group(0) @binding(10) var<storage, read> r5: array<f32>;
@group(0) @binding(11) var<storage, read_write> w0: array<f32>;
@group(0) @binding(12) var<storage, read_write> w1: array<f32>;
@group(0) @binding(13) var<storage, read_write> w2: array<f32>;
@group(0) @binding(14) var<storage, read_write> w3: array<f32>;
@group(0) @binding(15) var<storage, read_write> w4: array<f32>;
@group(0) @binding(16) var<storage, read_write> w5: array<f32>;

const LN10: f32 = 2.302585092994046;
const PI: f32 = 3.141592653589793;
const TAU: f32 = 6.283185307179586;

// ---- Parameters ------------------------------------------------------

fn lu(i: u32) -> u32 {
    return look.w[i >> 2u][i & 3u];
}

fn lf(i: u32) -> f32 {
    return bitcast<f32>(lu(i));
}

fn lflag(bit: u32) -> bool {
    return (lu(LK_FLAGS) & bit) != 0u;
}

/// A row-major 3x3 matrix of the look.
fn lm3(i: u32) -> mat3x3<f32> {
    return mat3x3<f32>(
        vec3<f32>(lf(i), lf(i + 3u), lf(i + 6u)),
        vec3<f32>(lf(i + 1u), lf(i + 4u), lf(i + 7u)),
        vec3<f32>(lf(i + 2u), lf(i + 5u), lf(i + 8u)),
    );
}

fn pu(i: u32) -> u32 {
    return pass_.u[i >> 2u][i & 3u];
}

fn pf(i: u32) -> f32 {
    return pass_.f[i >> 2u][i & 3u];
}

fn lanes() -> u32 {
    return pass_.geo.y;
}

fn stride() -> u32 {
    return pass_.geo.x;
}

// ---- Planes, by lane --------------------------------------------------

fn rd(l: u32, i: u32) -> f32 {
    switch l {
        case 0u: { return r0[i]; }
        case 1u: { return r1[i]; }
        default: { return r2[i]; }
    }
}

fn rd_b(l: u32, i: u32) -> f32 {
    switch l {
        case 0u: { return r3[i]; }
        case 1u: { return r4[i]; }
        default: { return r5[i]; }
    }
}

fn wget(l: u32, i: u32) -> f32 {
    switch l {
        case 0u: { return w0[i]; }
        case 1u: { return w1[i]; }
        default: { return w2[i]; }
    }
}

fn wset(l: u32, i: u32, v: f32) {
    switch l {
        case 0u: { w0[i] = v; }
        case 1u: { w1[i] = v; }
        default: { w2[i] = v; }
    }
}

fn wget_b(l: u32, i: u32) -> f32 {
    switch l {
        case 0u: { return w3[i]; }
        case 1u: { return w4[i]; }
        default: { return w5[i]; }
    }
}

fn wset_b(l: u32, i: u32, v: f32) {
    switch l {
        case 0u: { w3[i] = v; }
        case 1u: { w4[i] = v; }
        default: { w5[i] = v; }
    }
}

/// Reads up to three lanes of the r planes, zero past `n`.
fn rd3(n: u32, i: u32) -> vec3<f32> {
    var v = vec3<f32>(0.0);
    for (var c = 0u; c < min(n, 3u); c++) {
        v[c] = rd(c, i);
    }
    return v;
}

fn wget3(n: u32, i: u32) -> vec3<f32> {
    var v = vec3<f32>(0.0);
    for (var c = 0u; c < min(n, 3u); c++) {
        v[c] = wget(c, i);
    }
    return v;
}

fn wset3(n: u32, i: u32, v: vec3<f32>) {
    for (var c = 0u; c < min(n, 3u); c++) {
        wset(c, i, v[c]);
    }
}

struct Px {
    ok: bool,
    x: u32, // in the rect
    y: u32,
    i: u32, // plane index
}

fn px(id: vec3<u32>) -> Px {
    let r = pass_.rect;
    var p: Px;
    p.ok = id.x < r.z && id.y < r.w;
    p.x = id.x;
    p.y = id.y;
    p.i = (r.y + id.y) * stride() + r.x + id.x;
    return p;
}

// ---- Interpolation (interp.rs) -----------------------------------------

/// `Curve::eval`: piecewise linear, clamped; the record is
/// `[n, x[0..n], y[0..n]]` in `tables`.
fn curve(off: u32, v: f32) -> f32 {
    let n = u32(tables[off]);
    let xs = off + 1u;
    let ys = xs + n;
    if v <= tables[xs] {
        return tables[ys];
    }
    // At or past the last point, or NaN: the last value.
    if !(v < tables[xs + n - 1u]) {
        return tables[ys + n - 1u];
    }
    // The last index with x <= v (searchsorted right - 1).
    var lo = 0u;
    var hi = n - 1u;
    loop {
        if hi - lo <= 1u {
            break;
        }
        let mid = (lo + hi) >> 1u;
        if tables[xs + mid] <= v {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let x0 = tables[xs + lo];
    let dx = tables[xs + lo + 1u] - x0;
    var t = 0.0;
    if dx != 0.0 {
        t = (v - x0) / dx;
    }
    let y0 = tables[ys + lo];
    return y0 + t * (tables[ys + lo + 1u] - y0);
}

fn mitchell(t: f32) -> f32 {
    let b = 1.0 / 3.0;
    let c = 1.0 / 3.0;
    let x = abs(t);
    if x < 1.0 {
        return (1.0 / 6.0) * ((12.0 - 9.0 * b - 6.0 * c) * x * x * x
            + (-18.0 + 12.0 * b + 6.0 * c) * x * x + (6.0 - 2.0 * b));
    }
    if x < 2.0 {
        return (1.0 / 6.0) * ((-b - 6.0 * c) * x * x * x + (6.0 * b + 30.0 * c) * x * x
            + (-12.0 * b - 48.0 * c) * x + (8.0 * b + 24.0 * c));
    }
    return 0.0;
}

/// `base_fraction`: the cell below `coord` and the fraction past it.
fn base_fraction(coord: f32, l: u32) -> vec2<f32> {
    let upper = f32(l - 1u);
    var c = coord;
    if !(c > 0.0) {
        c = 0.0;
    }
    if c >= upper {
        return vec2<f32>(f32(l) - 2.0, 1.0);
    }
    let b = floor(c);
    return vec2<f32>(b, c - b);
}

fn reflect_index(i: i32, l: i32) -> u32 {
    if i < 0 {
        return u32(-i);
    }
    if i >= l {
        return u32(2 * (l - 1) - i);
    }
    return u32(i);
}

// ---- Exposure (ExposePlan::expose) ------------------------------------

fn expose_px(rgb: vec3<f32>) -> vec3<f32> {
    let xyz = lm3(LK_RGB_TO_XYZ) * rgb;
    let b = xyz.x + xyz.y + xyz.z;
    let bd = max(b, 1e-10);
    let tx = xyz.x / bd;
    let ty = xyz.y / bd;
    let y = clamp(ty / max(1.0 - tx, 1e-10), 0.0, 1.0);
    let x = clamp((1.0 - tx) * (1.0 - tx), 0.0, 1.0);
    let l = lu(LK_EXP_SIZE);
    let nc = lu(LK_NF);
    let scale = f32(l - 1u);
    let bx = base_fraction(x * scale, l);
    let by = base_fraction(y * scale, l);
    var out = vec3<f32>(0.0);
    var wsum = 0.0;
    let lut = lu(LK_EXP_LUT);
    for (var i = 0; i < 4; i++) {
        let wx = mitchell(bx.y + 1.0 - f32(i));
        let xi = reflect_index(i32(bx.x) - 1 + i, i32(l));
        for (var j = 0; j < 4; j++) {
            let wy = mitchell(by.y + 1.0 - f32(j));
            let yj = reflect_index(i32(by.x) - 1 + j, i32(l));
            let w = wx * wy;
            wsum += w;
            let base = lut + (xi * l + yj) * nc;
            for (var k = 0u; k < nc; k++) {
                out[k] += w * tables[base + k];
            }
        }
    }
    if wsum != 0.0 {
        out = out / wsum;
    }
    return out * (b * lf(LK_EXP_SCALE));
}

@compute @workgroup_size(16, 16)
fn expose(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    let rgb = vec3<f32>(input[p.i * 3u], input[p.i * 3u + 1u], input[p.i * 3u + 2u]);
    wset3(lanes(), p.i, expose_px(rgb));
}

// ---- Development (Plan::develop_start / develop_finish, couplers.rs) ---

fn log_raw(v: f32) -> f32 {
    return log(max(v, 0.0) + 1e-10) / LN10;
}

fn langmuir(x: f32, k: f32, reference: f32) -> f32 {
    return x * (k + reference) / (k + x);
}

/// `CouplerPlan::correction`.
fn correction(d: vec3<f32>) -> vec3<f32> {
    let n = lu(LK_NF);
    let flags = lu(LK_FLAGS);
    var donor = vec3<f32>(0.0);
    for (var c = 0u; c < n; c++) {
        var silver = d[c];
        if (flags & F_POSITIVE) != 0u {
            silver = lf(LK_CPL_DMAX + c) - d[c];
        }
        if (flags & F_DONOR_K) != 0u && (flags & (1u << (DONOR_FINITE_SHIFT + c))) != 0u {
            silver = langmuir(silver, lf(LK_CPL_DONOR_K + c), lf(LK_CPL_DREF + c));
        }
        donor[c] = silver;
    }
    var out = vec3<f32>(0.0);
    for (var r = 0u; r < n; r++) {
        var s = 0.0;
        for (var k = 0u; k < n; k++) {
            s += donor[k] * lf(LK_CPL_MATRIX + k * 3u + r);
        }
        out[r] = s;
    }
    return out;
}

/// `CouplerPlan::develop`.
fn develop_couplers(lr: vec3<f32>, spread: vec3<f32>) -> vec3<f32> {
    let n = lu(LK_NF);
    let flags = lu(LK_FLAGS);
    var out = vec3<f32>(0.0);
    for (var c = 0u; c < n; c++) {
        var k = spread[c];
        if (flags & F_RECEIVER) != 0u && (flags & (1u << (RECEIVER_FINITE_SHIFT + c))) != 0u {
            k = langmuir(k, lf(LK_CPL_KR + c), lf(LK_CPL_CREF + c));
        }
        out[c] = curve(lu(LK_CPL_CURVE + c), lr[c] - k);
    }
    return out;
}

/// Raw exposure to log exposure in place (w0-w2); then either the coupler
/// correction into w3-w5 (`u0` = 1, the spread follows) or the finished
/// density in place (`u0` = 0).
@compute @workgroup_size(16, 16)
fn develop_start(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    let n = lanes();
    let raw = wget3(n, p.i);
    var lr = vec3<f32>(0.0);
    var d = vec3<f32>(0.0);
    for (var c = 0u; c < n; c++) {
        lr[c] = log_raw(raw[c]);
        d[c] = curve(lu(LK_FILM_CURVE + c), lr[c]);
    }
    let couplers = lflag(F_COUPLERS);
    if pu(0u) == 1u {
        wset3(n, p.i, lr);
        let corr = correction(d);
        for (var c = 0u; c < n; c++) {
            wset_b(c, p.i, corr[c]);
        }
    } else if couplers {
        wset3(n, p.i, develop_couplers(lr, correction(d)));
    } else {
        wset3(n, p.i, d);
    }
}

/// Log exposure (r0-r2) and spread correction (w0-w2) to density (w0-w2).
@compute @workgroup_size(16, 16)
fn develop_finish(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    let n = lanes();
    wset3(n, p.i, develop_couplers(rd3(n, p.i), wget3(n, p.i)));
}

// ---- Per-lane arithmetic -----------------------------------------------

/// `w = a w + b r`, per lane (`f[2l]`, `f[2l + 1]`).
@compute @workgroup_size(16, 16)
fn mix_planes(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    for (var l = 0u; l < lanes(); l++) {
        wset(l, p.i, pf(2u * l) * wget(l, p.i) + pf(2u * l + 1u) * rd(l, p.i));
    }
}

/// `w = a w + c`, then `max(w, 0)` if `u0`.
@compute @workgroup_size(16, 16)
fn affine(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    for (var l = 0u; l < lanes(); l++) {
        var v = pf(2u * l) * wget(l, p.i) + pf(2u * l + 1u);
        if pu(0u) != 0u {
            v = max(v, 0.0);
        }
        wset(l, p.i, v);
    }
}

// ---- Blurs (spatial.rs) -------------------------------------------------

/// Writes a blur result into lane `l`: set (`dst = k v`), add (`dst +=
/// k v`) or multiply (`dst *= v`), mode in `u[4 + l]`, `k` in `f[l]`.
fn combine(l: u32, i: u32, v: f32) {
    let mode = pu(4u + l);
    let k = pf(l);
    if mode == 0u {
        wset(l, i, k * v);
    } else if mode == 1u {
        wset(l, i, wget(l, i) + k * v);
    } else {
        wset(l, i, wget(l, i) * v);
    }
}

fn combine_b(l: u32, i: u32, v: f32) {
    let mode = pu(4u + l);
    let k = pf(l);
    if mode == 0u {
        wset_b(l, i, k * v);
    } else if mode == 1u {
        wset_b(l, i, wget_b(l, i) + k * v);
    } else {
        wset_b(l, i, wget_b(l, i) * v);
    }
}

/// `reflect` in spatial.rs: numpy's 'reflect' (-i - 1) at both ends,
/// repeated for offsets beyond one length.
fn reflect_px(i: i32, n: i32) -> i32 {
    if i >= 0 && i < n {
        return i;
    }
    if i >= -n && i < 0 {
        return -i - 1;
    }
    if i >= n && i < 2 * n {
        return 2 * n - 1 - i;
    }
    let p = 2 * n;
    var k = ((i % p) + p) % p;
    if k >= n {
        k = p - 1 - k;
    }
    return k;
}

/// Copies r into w with the combine rule (a blur of sigma zero).
@compute @workgroup_size(16, 16)
fn copy_planes(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    for (var l = 0u; l < lanes(); l++) {
        combine(l, p.i, rd(l, p.i));
    }
}

// Broad camera diffusion lobes use a coarse grid anchored in the frame,
// not the tile. This keeps the taps aligned in bands and in zoomed windows.
@compute @workgroup_size(16, 16)
fn diffusion_reduce(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    let scale = pu(0u);
    let phase = pass_.geo.zw % vec2<u32>(scale);
    let start = vec2<i32>(id.xy * scale) - vec2<i32>(phase);
    let end = vec2<i32>(i32(pu(1u)) - 1, i32(pu(2u)) - 1);
    for (var l = 0u; l < lanes(); l++) {
        var sum = 0.0;
        for (var dy = 0u; dy < scale; dy++) {
            let y = u32(clamp(start.y + i32(dy), 0, end.y));
            for (var dx = 0u; dx < scale; dx++) {
                let x = u32(clamp(start.x + i32(dx), 0, end.x));
                sum += rd(l, y * stride() + x);
            }
        }
        wset(l, p.y * pass_.rect.z + p.x, sum / f32(scale * scale));
    }
}

@compute @workgroup_size(16, 16)
fn diffusion_expand(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    let scale = pu(0u);
    let phase = pass_.geo.zw % vec2<u32>(scale);
    let end = vec2<u32>(pu(1u), pu(2u)) - vec2<u32>(1u);
    let q = clamp((vec2<f32>(id.xy + phase) + 0.5) / f32(scale) - 0.5,
                  vec2<f32>(0.0), vec2<f32>(end));
    let lo = vec2<u32>(q);
    let hi = min(lo + 1u, end);
    let f = fract(q);
    for (var l = 0u; l < lanes(); l++) {
        let top = mix(rd(l, lo.y * pu(1u) + lo.x), rd(l, lo.y * pu(1u) + hi.x), f.x);
        let bottom = mix(rd(l, hi.y * pu(1u) + lo.x), rd(l, hi.y * pu(1u) + hi.x), f.x);
        wset(l, p.i, mix(top, bottom, f.y));
    }
}

const FIR_TAPS: u32 = 19u;

/// The FIR's vertical pass (r to w); radius in `u[l]`, weights in
/// `f[3 + 19 l ..]`.
@compute @workgroup_size(16, 16)
fn fir_v(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    let r = pass_.rect;
    for (var l = 0u; l < lanes(); l++) {
        let rad = i32(pu(l));
        var s = 0.0;
        for (var k = 0; k <= 2 * rad; k++) {
            let yy = u32(reflect_px(i32(p.y) + k - rad, i32(r.w)));
            s += pf(3u + l * FIR_TAPS + u32(k)) * rd(l, (r.y + yy) * stride() + r.x + p.x);
        }
        wset(l, p.i, s);
    }
}

/// The FIR's horizontal pass (r to w, combined).
@compute @workgroup_size(16, 16)
fn fir_h(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    let r = pass_.rect;
    let row = (r.y + p.y) * stride() + r.x;
    for (var l = 0u; l < lanes(); l++) {
        let rad = i32(pu(l));
        var s = 0.0;
        for (var k = 0; k <= 2 * rad; k++) {
            let xx = u32(reflect_px(i32(p.x) + k - rad, i32(r.z)));
            s += pf(3u + l * FIR_TAPS + u32(k)) * rd(l, row + xx);
        }
        combine(l, p.i, s);
    }
}

/// The FIR's tile: 16 × 16 outputs and up to 9 pixels around them.
const FIR_SPAN_MAX: u32 = 34u;
var<workgroup> fir_in: array<f32, FIR_SPAN_MAX * FIR_SPAN_MAX>;
var<workgroup> fir_mid: array<f32, 16u * FIR_SPAN_MAX>;
var<workgroup> fir_w: array<f32, FIR_TAPS>;

/// Both FIR passes in one (r to w, combined): the workgroup loads its tile
/// with the margins (reflected as `reflect_px`), sums each column of it,
/// then each row of those sums, as `fir_v` then `fir_h` would.
@compute @workgroup_size(16, 16)
fn fir(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(workgroup_id) wg: vec3<u32>,
) {
    let p = px(id);
    let r = pass_.rect;
    let li = lid.y * 16u + lid.x;
    let x0 = i32(wg.x * 16u);
    let y0 = i32(wg.y * 16u);
    for (var l = 0u; l < lanes(); l++) {
        let rad = i32(pu(l));
        let span = 16u + 2u * u32(rad);
        let taps = 2u * u32(rad) + 1u;
        if li < taps {
            fir_w[li] = pf(3u + l * FIR_TAPS + li);
        }
        for (var ty = lid.y; ty < span; ty += 16u) {
            let yy = u32(reflect_px(y0 + i32(ty) - rad, i32(r.w)));
            let row = (r.y + yy) * stride() + r.x;
            for (var tx = lid.x; tx < span; tx += 16u) {
                let xx = u32(reflect_px(x0 + i32(tx) - rad, i32(r.z)));
                fir_in[ty * span + tx] = rd(l, row + xx);
            }
        }
        workgroupBarrier();
        for (var tx = lid.x; tx < span; tx += 16u) {
            var s = 0.0;
            for (var t = 0u; t < taps; t++) {
                s += fir_w[t] * fir_in[(lid.y + t) * span + tx];
            }
            fir_mid[lid.y * span + tx] = s;
        }
        workgroupBarrier();
        if p.ok {
            var s = 0.0;
            for (var t = 0u; t < taps; t++) {
                s += fir_w[t] * fir_mid[lid.y * span + lid.x + t];
            }
            combine(l, p.i, s);
        }
        workgroupBarrier();
    }
}

fn cmul(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x);
}

/// The recursive Gaussian as three first-order sections, each started at
/// steady state (the CPU's edge rule): coefficients `[c1, re c2, im c2]`
/// at `f[3 + 3 l ..]`.
struct Iir {
    c1: f32,
    c2: vec2<f32>,
    c3: vec2<f32>,
    u: f32,
    v: vec2<f32>,
    q: vec2<f32>,
}

fn iir_start(l: u32, x0: f32) -> Iir {
    var s: Iir;
    s.c1 = pf(3u + 3u * l);
    s.c2 = vec2<f32>(pf(4u + 3u * l), pf(5u + 3u * l));
    s.c3 = vec2<f32>(s.c2.x, -s.c2.y);
    s.u = x0;
    s.v = vec2<f32>(x0, 0.0);
    s.q = vec2<f32>(x0, 0.0);
    return s;
}

fn iir_step(s: ptr<function, Iir>, x: f32) -> f32 {
    (*s).u = (*s).u + (*s).c1 * (x - (*s).u);
    (*s).v = (*s).v + cmul((*s).c2, vec2<f32>((*s).u, 0.0) - (*s).v);
    (*s).q = (*s).q + cmul((*s).c3, (*s).v - (*s).q);
    return (*s).q.x;
}

/// Horizontal pass (r to w): one thread per lane and row, forward then
/// backward along the row.
@compute @workgroup_size(64)
fn iir_h(@builtin(global_invocation_id) id: vec3<u32>) {
    let r = pass_.rect;
    let t = id.x;
    if t >= lanes() * r.w {
        return;
    }
    let l = t / r.w;
    let row = (r.y + t % r.w) * stride() + r.x;
    let n = r.z;
    var s = iir_start(l, rd(l, row));
    for (var x = 0u; x < n; x++) {
        wset(l, row + x, iir_step(&s, rd(l, row + x)));
    }
    s = iir_start(l, wget(l, row + n - 1u));
    for (var x = n; x > 0u; x--) {
        wset(l, row + x - 1u, iir_step(&s, wget(l, row + x - 1u)));
    }
}

/// Vertical pass: forward in place on w0-w2, backward into w3-w5
/// (combined). One thread per lane and column.
@compute @workgroup_size(64)
fn iir_v(@builtin(global_invocation_id) id: vec3<u32>) {
    let r = pass_.rect;
    let t = id.x;
    if t >= lanes() * r.z {
        return;
    }
    let l = t / r.z;
    let col = r.y * stride() + r.x + t % r.z;
    let n = r.w;
    let st = stride();
    var s = iir_start(l, wget(l, col));
    for (var y = 0u; y < n; y++) {
        let i = col + y * st;
        wset(l, i, iir_step(&s, wget(l, i)));
    }
    s = iir_start(l, wget(l, col + (n - 1u) * st));
    for (var y = n; y > 0u; y--) {
        let i = col + (y - 1u) * st;
        combine_b(l, i, iir_step(&s, wget(l, i)));
    }
}

// ---- Grain (grain.rs) ----------------------------------------------------

/// `hash32` (lowbias32).
fn hash32(v: u32) -> u32 {
    var x = v;
    x ^= x >> 16u;
    x *= 0x7feb352du;
    x ^= x >> 15u;
    x *= 0x846ca68bu;
    x ^= x >> 16u;
    return x;
}

/// `pixel_key`, with the seed already hashed (`u0`).
fn pixel_key(p: Px) -> u32 {
    let gx = pass_.geo.z + pass_.rect.x + p.x;
    let gy = pass_.geo.w + pass_.rect.y + p.y;
    return hash32(hash32(pu(0u) ^ gx) ^ (gy * 0x85ebca6bu));
}

/// `normal`: Box-Muller on two hashed uniforms in (0, 1).
fn normal(key: u32, stream: u32) -> f32 {
    let a = hash32(key ^ (stream * 0xc2b2ae35u));
    let b = hash32(a + 0x27d4eb2fu);
    let u1 = (f32(a >> 8u) + (f32(a & 255u) + 0.5) / 256.0) / 16777216.0;
    let u2 = (f32(b >> 8u) + (f32(b & 255u) + 0.5) / 256.0) / 16777216.0;
    return sqrt(-2.0 * log(u1)) * cos(TAU * u2);
}

/// `coupled_normal`: `f0` independent, `f1` shared weight.
fn coupled_normal(key: u32, own: u32, shared_stream: u32) -> f32 {
    let ind = pf(0u);
    let sh = pf(1u);
    if sh == 0.0 {
        return normal(key, own);
    }
    if ind == 0.0 {
        return normal(key, shared_stream);
    }
    return ind * normal(key, own) + sh * normal(key, shared_stream);
}

/// erfc with a fractional error below 1.2e-7 (Chebyshev fit, Numerical
/// Recipes' `erfcc`).
fn erfc(x: f32) -> f32 {
    let z = abs(x);
    let t = 1.0 / (1.0 + 0.5 * z);
    let r = t * exp(-z * z - 1.26551223 + t * (1.00002368 + t * (0.37409196 + t * (0.09678418
        + t * (-0.18628806 + t * (0.27886807 + t * (-1.13520398 + t * (1.48851587
        + t * (-0.82215223 + t * 0.17087277)))))))));
    if x >= 0.0 {
        return r;
    }
    return 2.0 - r;
}

/// `norm_cdf`.
fn norm_cdf(z: f32) -> f32 {
    return 0.5 * erfc(-z * 0.7071067811865476);
}

/// `grain::poisson`: inversion below a mean of 30, the rounded normal
/// above, both with soft steps, blended over POISSON_BLEND.
fn poisson(lambda: f32, z: f32) -> f32 {
    if !(lambda > 0.0) {
        return 0.0;
    }
    let normal = max(soft_round(lambda + sqrt(lambda) * z), 0.0);
    let t = (lambda - 30.0) / POISSON_BLEND;
    if t >= 1.0 {
        return normal;
    }
    let k = poisson_inverse(lambda, z);
    if t > 0.0 {
        return k + t * (normal - k);
    }
    return k;
}

fn poisson_inverse(lambda: f32, z: f32) -> f32 {
    let u = norm_cdf(clamp(z, -INVERSE_Z_MAX, INVERSE_Z_MAX));
    var p = exp(-lambda);
    var below = 0.0;
    var p_below = 0.0;
    var cdf = p;
    var k = 0.0;
    let cap = lambda + 12.0 * sqrt(lambda) + 30.0;
    loop {
        if !(u > cdf && k < cap) {
            break;
        }
        k += 1.0;
        p_below = p;
        below = cdf;
        p *= lambda / k;
        cdf += p;
    }
    if u > cdf {
        return k;
    }
    let up = 0.5 * SOFT_STEP * min(p, p * lambda / (k + 1.0));
    if u > cdf - up {
        return k + 0.5 + (u - cdf) / (2.0 * up);
    }
    let down = 0.5 * SOFT_STEP * min(p, p_below);
    if k > 0.0 && u < below + down {
        return k - 0.5 + (u - below) / (2.0 * down);
    }
    return k;
}

/// `round` with soft steps (grain::soft_round).
fn soft_round(x: f32) -> f32 {
    let n = floor(x);
    return n + clamp((x - n - 0.5) / SOFT_STEP + 0.5, 0.0, 1.0);
}

/// One sub-layer's particle draws for each channel lane: density (r) to
/// the developed layer (w). `u0` seed key, `u1` shared stream, `u[2 + c]`
/// layer curve, `u[5 + c]` own stream, `u8` positive; `f[2 + 5c ..]`
/// density offset, max density, particles per pixel, density per particle,
/// uniformity.
@compute @workgroup_size(16, 16)
fn grain_draw(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    let key = pixel_key(p);
    let positive = pu(8u) != 0u;
    for (var c = 0u; c < lanes(); c++) {
        let o = 2u + 5u * c;
        let off = pf(o);
        let dmax = pf(o + 1u);
        let n = pf(o + 2u);
        let od = pf(o + 3u);
        let uni = pf(o + 4u);
        var d = rd(c, p.i);
        if positive {
            d = -d;
        }
        let dl = curve(pu(2u + c), d) + off;
        let pr = clamp(dl / dmax, 1e-6, 1.0 - 1e-6);
        let sat = 1.0 - pr * uni * (1.0 - 1e-6);
        let z = coupled_normal(key, pu(5u + c), pu(1u));
        wset(c, p.i, poisson(n * pr / sat, z) * od * sat);
    }
}

/// The micro-structure's lognormal clumps (`add_micro_structure`) into w:
/// `u0` seed key, `u1` shared stream, `u[2 + c]` own stream; `f2`
/// sqrt(s2), `f3` s2.
@compute @workgroup_size(16, 16)
fn grain_clumps(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    let key = pixel_key(p);
    for (var c = 0u; c < lanes(); c++) {
        let z = coupled_normal(key, pu(2u + c), pu(1u));
        wset(c, p.i, exp(z * pf(2u) - 0.5 * pf(3u)));
    }
}

/// The multiplicative unsharp mask's last step and the fog offset: image
/// (r, already clamped at zero) and its blur (w) to the density (w).
/// `f0` amount, `f[1 + c]` minimum density.
@compute @workgroup_size(16, 16)
fn grain_finish(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    let a = pf(0u);
    for (var c = 0u; c < lanes(); c++) {
        let d = rd(c, p.i);
        var v = 0.0;
        if d > 0.0 {
            v = pow(max(d, 1e-6), 1.0 + a) / pow(max(wget(c, p.i), 1e-6), a);
        }
        wset(c, p.i, v - pf(1u + c));
    }
}

// ---- Print and scan (Plan::print_and_scan, gamut.rs) -------------------

fn spow(x: f32, e: f32) -> f32 {
    return sign(x) * pow(abs(x), e);
}

fn xyz_to_oklab(xyz: vec3<f32>) -> vec3<f32> {
    let lms = OKLAB_M1 * xyz;
    let third = 1.0 / 3.0;
    return OKLAB_M2 * vec3<f32>(spow(lms.x, third), spow(lms.y, third), spow(lms.z, third));
}

fn oklab_to_xyz(lab: vec3<f32>) -> vec3<f32> {
    let lms = OKLAB_M2_INV * lab;
    return OKLAB_M1_INV * (lms * lms * lms);
}

fn reinhard_knee(d: f32, k: u32) -> f32 {
    let threshold = lf(k);
    let limit = lf(k + 1u);
    let power = lf(k + 2u);
    if d > threshold {
        let scale = limit - threshold;
        let x = (d - threshold) / scale;
        return threshold + scale * (x / pow(1.0 + pow(x, power), 1.0 / power));
    }
    return d;
}

/// `OklchCompressor::lookup`.
fn c_max(l_in: f32, h: f32) -> f32 {
    let l_min = 0.02;
    let l = clamp(l_in, l_min, 1.0);
    let h_step = TAU / f32(OKLCH_H_STEPS);
    let h_idx = (h + PI) / h_step;
    let hf = floor(h_idx);
    let nh = i32(OKLCH_H_STEPS);
    let h_lo = u32(((i32(hf) % nh) + nh) % nh);
    let h_hi = (h_lo + 1u) % OKLCH_H_STEPS;
    let h_frac = h_idx - hf;
    let l_idx = (l - l_min) / (1.0 - l_min) * f32(OKLCH_L_STEPS - 1u);
    let l_lo = u32(clamp(i32(floor(l_idx)), 0, i32(OKLCH_L_STEPS) - 2));
    let l_frac = l_idx - f32(l_lo);
    let t = lu(LK_GMT_CMAX);
    let a = t + l_lo * OKLCH_H_STEPS;
    let b = a + OKLCH_H_STEPS;
    return tables[a + h_lo] * (1.0 - l_frac) * (1.0 - h_frac)
        + tables[a + h_hi] * (1.0 - l_frac) * h_frac
        + tables[b + h_lo] * l_frac * (1.0 - h_frac)
        + tables[b + h_hi] * l_frac * h_frac;
}

/// `OklchCompressor::compress`.
fn compress(rgb: vec3<f32>) -> vec3<f32> {
    let lab = xyz_to_oklab(lm3(LK_GMT_TO_XYZ) * rgb);
    var l = lab.x;
    if lflag(F_LIGHTNESS) {
        l = reinhard_knee(l, LK_GMT_LKNEE);
    }
    let c = length(lab.yz);
    var h = 0.0;
    if c > 0.0 {
        h = atan2(lab.z, lab.y);
    }
    let cm = max(c_max(l, h), 1e-9);
    let cn = reinhard_knee(c / cm, LK_GMT_KNEE) * cm;
    return lm3(LK_GMT_FROM_XYZ) * oklab_to_xyz(vec3<f32>(l, cn * cos(h), cn * sin(h)));
}

// The spectral tables print_scan reads for every band, copied once per
// workgroup (zero past the profile's channels): the film's base and dye
// densities, the enlarger light times the paper's sensitivities, the scan
// densities and the viewing light times the CMFs.
var<workgroup> ps_film: array<vec4<f32>, BANDS>;
var<workgroup> ps_light: array<vec4<f32>, BANDS>;
var<workgroup> ps_scan: array<vec4<f32>, BANDS>;
var<workgroup> ps_cmfs: array<vec4<f32>, BANDS>;

fn ps_load(li: u32) {
    for (var i = li; i < BANDS; i += 256u) {
        let nf = lu(LK_NF);
        let ns = lu(LK_NS);
        if lflag(F_PRINT) {
            let np = lu(LK_NP);
            var f = vec4<f32>(tables[lu(LK_FILM_BASE) + i], 0.0, 0.0, 0.0);
            var l = vec4<f32>(0.0);
            for (var c = 0u; c < 3u; c++) {
                if c < nf {
                    f[c + 1u] = tables[lu(LK_FILM_DYES) + c * BANDS + i];
                }
                if c < np {
                    l[c] = tables[lu(LK_PRT_LS) + c * BANDS + i];
                }
            }
            ps_film[i] = f;
            ps_light[i] = l;
        }
        var d = vec4<f32>(tables[lu(LK_SCN_BASE) + i], 0.0, 0.0, 0.0);
        for (var c = 0u; c < 3u; c++) {
            if c < ns {
                d[c + 1u] = tables[lu(LK_SCN_DYES) + c * BANDS + i];
            }
        }
        ps_scan[i] = d;
        let cmfs = lu(LK_SCN_CMFS);
        ps_cmfs[i] = vec4<f32>(tables[cmfs + i], tables[cmfs + BANDS + i], tables[cmfs + 2u * BANDS + i], 0.0);
    }
}

/// `Plan::print_and_scan` (after `ps_load`).
fn print_scan_px(film: vec3<f32>) -> vec3<f32> {
    var scanned = film;
    if lflag(F_PRINT) {
        let np = lu(LK_NP);
        var raw = vec3<f32>(0.0);
        for (var i = 0u; i < BANDS; i++) {
            let a = ps_film[i];
            let d = a.x + film.x * a.y + film.y * a.z + film.z * a.w;
            raw += exp(-d * LN10) * ps_light[i].xyz;
        }
        scanned = vec3<f32>(0.0);
        for (var c = 0u; c < np; c++) {
            let exposed = (max(raw[c] * lf(LK_PRT_FACTOR + c), 0.0) + 1e-10) * lf(LK_PRT_EXPOSURE);
            scanned[c] = curve(lu(LK_PRT_CURVE + c), log_raw(exposed));
        }
    }
    var xyz = vec3<f32>(0.0);
    for (var i = 0u; i < BANDS; i++) {
        let a = ps_scan[i];
        let d = a.x + scanned.x * a.y + scanned.y * a.z + scanned.z * a.w;
        xyz += exp(-d * LN10) * ps_cmfs[i].xyz;
    }
    let rgb = lm3(LK_XYZ_TO_RGB) * (max(xyz, vec3<f32>(0.0)) + vec3<f32>(1e-10));
    if lflag(F_GAMUT) {
        return compress(rgb);
    }
    return rgb;
}

/// Film density (r, film lanes) to linear output RGB (w, three lanes).
@compute @workgroup_size(16, 16)
fn print_scan(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) li: u32,
) {
    ps_load(li);
    workgroupBarrier();
    let p = px(id);
    if !p.ok {
        return;
    }
    wset3(3u, p.i, print_scan_px(rd3(lanes(), p.i)));
}

// ---- Encode (Plan::encode) ----------------------------------------------

fn srgb_encode(l: f32) -> f32 {
    if l <= 0.0031308 {
        return l * 12.92;
    }
    return 1.055 * pow(l, 1.0 / 2.4) - 0.055;
}

/// Linear RGB (r0-r2), sharpened against its blur (r3-r5) when `u0`, by
/// `f0`, then encoded into the output region (interleaved, rect-sized).
@compute @workgroup_size(16, 16)
fn encode(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = px(id);
    if !p.ok {
        return;
    }
    var v = vec3<f32>(r0[p.i], r1[p.i], r2[p.i]);
    if pu(0u) != 0u {
        let b = vec3<f32>(r3[p.i], r4[p.i], r5[p.i]);
        v = v + pf(0u) * (v - b);
    }
    if lflag(F_SRGB) {
        let m = lm3(LK_ENC_MATRIX) * v;
        v = vec3<f32>(srgb_encode(m.x), srgb_encode(m.y), srgb_encode(m.z));
    }
    let o = (p.y * pass_.rect.z + p.x) * 3u;
    output[o] = v.x;
    output[o + 1u] = v.y;
    output[o + 2u] = v.z;
}

// ---- Recursive blur in runs (short lines) ------------------------------

struct Run {
    ok: bool,
    l: u32,
    base: u32,
    step: u32,
    s: u32,
    e: u32,
    backward: bool,
}

/// One run of a line (r to w, or w3-w5 combined): `u0` vertical, `u1`
/// backward, `u2` run length, `u[8 + lane]` warm-up.
fn iir_run_at(id: vec3<u32>) -> Run {
    var run: Run;
    let r = pass_.rect;
    let vertical = pu(0u) == 1u;
    run.backward = pu(1u) == 1u;
    let len = pu(2u);
    let n = select(r.z, r.w, vertical);
    let lines = select(r.w, r.z, vertical);
    let runs = (n + len - 1u) / len;
    let t = id.x;
    run.ok = t < lanes() * lines * runs;
    let line = t % lines;
    let k = (t / lines) % runs;
    run.l = t / (lines * runs);
    if vertical {
        run.base = r.y * stride() + r.x + line;
        run.step = stride();
    } else {
        run.base = (r.y + line) * stride() + r.x;
        run.step = 1u;
    }
    run.s = k * len;
    run.e = min(run.s + len, n);
    return run;
}

/// The filter state at the run's first sample (its last, going backward).
/// A forward run first steps through the warm-up samples before it,
/// starting from steady state there as a whole line starts at its first
/// sample; a backward run likewise through the samples after it. Past the
/// warm-up the start is forgotten (below 1e-8), so runs give the whole
/// line's result.
fn iir_run_state(run: Run) -> Iir {
    let warm = pu(8u + run.l);
    let n = select(pass_.rect.z, pass_.rect.w, pu(0u) == 1u);
    if !run.backward {
        let start = select(0u, run.s - warm, run.s > warm);
        var st = iir_start(run.l, rd(run.l, run.base + start * run.step));
        for (var i = start; i < run.s; i++) {
            iir_step(&st, rd(run.l, run.base + i * run.step));
        }
        return st;
    }
    let end = min(run.e + warm, n);
    var st = iir_start(run.l, rd(run.l, run.base + (end - 1u) * run.step));
    for (var i = end; i > run.e; i--) {
        iir_step(&st, rd(run.l, run.base + (i - 1u) * run.step));
    }
    return st;
}

/// The sample index of a run's `k`-th step.
fn iir_run_index(run: Run, k: u32) -> u32 {
    let i = select(run.s + k, run.e - 1u - k, run.backward);
    return run.base + i * run.step;
}

@compute @workgroup_size(64)
fn iir_run(@builtin(global_invocation_id) id: vec3<u32>) {
    let run = iir_run_at(id);
    if !run.ok {
        return;
    }
    var st = iir_run_state(run);
    for (var k = 0u; k < run.e - run.s; k++) {
        let at = iir_run_index(run, k);
        wset(run.l, at, iir_step(&st, rd(run.l, at)));
    }
}

@compute @workgroup_size(64)
fn iir_run_combine(@builtin(global_invocation_id) id: vec3<u32>) {
    let run = iir_run_at(id);
    if !run.ok {
        return;
    }
    var st = iir_run_state(run);
    for (var k = 0u; k < run.e - run.s; k++) {
        let at = iir_run_index(run, k);
        combine_b(run.l, at, iir_step(&st, rd(run.l, at)));
    }
}
