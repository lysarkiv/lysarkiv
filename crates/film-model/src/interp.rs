// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Interpolation as spektrafilm does it: `utils/fast_interp.py` (piecewise
//! linear, clamped), `numpy.interp`, `utils/fast_interp_lut.py` (Mitchell
//! cubic 2D table lookup) and scipy's `Akima1DInterpolator`.

/// A piecewise-linear curve with `fast_interp` semantics: values outside the
/// axis clamp to the end values, the segment is found as
/// `searchsorted(side='right')`. The axis must be non-decreasing.
#[derive(Clone, Debug)]
pub struct Curve {
    x: Vec<f64>,
    y: Vec<f64>,
    inv_dx: Vec<f64>,
    /// For a (nearly) uniform axis: x[0] and 1 / mean step, for an O(1) first
    /// guess at the segment.
    uniform: Option<(f64, f64)>,
}

impl Curve {
    /// A curve through `(x, y)`; `x` non-decreasing, at least two points.
    pub fn new(x: Vec<f64>, y: Vec<f64>) -> Curve {
        assert!(
            x.len() >= 2 && x.len() == y.len(),
            "a curve needs two or more points"
        );
        let inv_dx: Vec<f64> = x
            .windows(2)
            .map(|w| {
                let d = w[1] - w[0];
                if d != 0.0 { 1.0 / d } else { 0.0 }
            })
            .collect();
        let n = x.len();
        let step = (x[n - 1] - x[0]) / (n - 1) as f64;
        let uniform = (step > 0.0
            && step.is_finite()
            && x.windows(2)
                .all(|w| ((w[1] - w[0]) - step).abs() <= 1e-3 * step))
        .then_some((x[0], 1.0 / step));
        Curve {
            x,
            y,
            inv_dx,
            uniform,
        }
    }

    /// The axis.
    pub fn x(&self) -> &[f64] {
        &self.x
    }

    /// The values.
    pub fn y(&self) -> &[f64] {
        &self.y
    }

    /// The value at `v`. NaN maps to the last value.
    #[inline]
    pub fn eval(&self, v: f64) -> f64 {
        let k = self.x.len();
        if v <= self.x[0] {
            return self.y[0];
        }
        if v >= self.x[k - 1] || v.is_nan() {
            return self.y[k - 1];
        }
        // low = searchsorted(x, v, side='right') - 1: the last index with x <= v.
        let low = match self.uniform {
            Some((x0, inv)) => {
                let mut i = (((v - x0) * inv) as usize).min(k - 2);
                while i + 1 < k - 1 && self.x[i + 1] <= v {
                    i += 1;
                }
                while i > 0 && self.x[i] > v {
                    i -= 1;
                }
                i
            }
            None => self.x.partition_point(|&xi| xi <= v) - 1,
        };
        let t = (v - self.x[low]) * self.inv_dx[low];
        self.y[low] + t * (self.y[low + 1] - self.y[low])
    }
}

/// `numpy.interp(x, xp, fp)` for one value; `xp` increasing.
pub fn np_interp(x: f64, xp: &[f64], fp: &[f64]) -> f64 {
    let n = xp.len();
    if x.is_nan() {
        return x;
    }
    if x <= xp[0] {
        return fp[0];
    }
    if x >= xp[n - 1] {
        return fp[n - 1];
    }
    let j = xp.partition_point(|&v| v <= x) - 1;
    if xp[j] == x {
        return fp[j];
    }
    let slope = (fp[j + 1] - fp[j]) / (xp[j + 1] - xp[j]);
    let r = slope * (x - xp[j]) + fp[j];
    if r.is_nan() {
        let r2 = slope * (x - xp[j + 1]) + fp[j + 1];
        if r2.is_nan() && fp[j] == fp[j + 1] {
            return fp[j];
        }
        return r2;
    }
    r
}

#[inline]
fn mitchell(t: f64) -> f64 {
    const B: f64 = 1.0 / 3.0;
    const C: f64 = 1.0 / 3.0;
    let x = t.abs();
    if x < 1.0 {
        (1.0 / 6.0)
            * ((12.0 - 9.0 * B - 6.0 * C) * x * x * x
                + (-18.0 + 12.0 * B + 6.0 * C) * x * x
                + (6.0 - 2.0 * B))
    } else if x < 2.0 {
        (1.0 / 6.0)
            * ((-B - 6.0 * C) * x * x * x
                + (6.0 * B + 30.0 * C) * x * x
                + (-12.0 * B - 48.0 * C) * x
                + (8.0 * B + 24.0 * C))
    } else {
        0.0
    }
}

#[inline]
fn base_fraction(coord: f64, l: usize) -> (i64, f64) {
    let upper = (l - 1) as f64;
    let c = if coord <= 0.0 {
        0.0
    } else if coord >= upper {
        upper
    } else if coord.is_nan() {
        0.0
    } else {
        coord
    };
    if c >= upper {
        return (l as i64 - 2, 1.0);
    }
    let b = c.floor();
    (b as i64, c - b)
}

#[inline]
fn reflect_index(i: i64, l: usize) -> usize {
    let l = l as i64;
    (if i < 0 {
        -i
    } else if i >= l {
        2 * (l - 1) - i
    } else {
        i
    }) as usize
}

/// `apply_lut_cubic_2d` for one point: `lut` is `(l, l, c)` row-major, the
/// coordinates are in [0, 1]. Writes `c` values to `out`.
#[inline]
pub fn cubic_lut_2d(lut: &[f64], l: usize, c: usize, tx: f64, ty: f64, out: &mut [f64]) {
    let scale = (l - 1) as f64;
    let (xb, xf) = base_fraction(tx * scale, l);
    let (yb, yf) = base_fraction(ty * scale, l);
    let wx = [
        mitchell(xf + 1.0),
        mitchell(xf),
        mitchell(xf - 1.0),
        mitchell(xf - 2.0),
    ];
    let wy = [
        mitchell(yf + 1.0),
        mitchell(yf),
        mitchell(yf - 1.0),
        mitchell(yf - 2.0),
    ];
    out[..c].fill(0.0);
    let mut wsum = 0.0;
    for (i, wxi) in wx.iter().enumerate() {
        let xi = reflect_index(xb - 1 + i as i64, l);
        for (j, wyj) in wy.iter().enumerate() {
            let yj = reflect_index(yb - 1 + j as i64, l);
            let w = wxi * wyj;
            wsum += w;
            let base = (xi * l + yj) * c;
            for k in 0..c {
                out[k] += w * lut[base + k];
            }
        }
    }
    if wsum != 0.0 {
        for o in out[..c].iter_mut() {
            *o /= wsum;
        }
    }
}

/// scipy's `Akima1DInterpolator(x, y)(xi)` (method 'akima', no
/// extrapolation: NaN outside `[x[0], x[n-1]]`). `x` strictly increasing,
/// at least three points.
pub fn akima(x: &[f64], y: &[f64], xi: &[f64]) -> Vec<f64> {
    let n = x.len();
    let dx: Vec<f64> = x.windows(2).map(|w| w[1] - w[0]).collect();
    let mut m = vec![0.0; n + 3];
    for i in 0..n - 1 {
        m[i + 2] = (y[i + 1] - y[i]) / dx[i];
    }
    m[1] = 2.0 * m[2] - m[3];
    m[0] = 2.0 * m[1] - m[2];
    m[n + 1] = 2.0 * m[n] - m[n - 1];
    m[n + 2] = 2.0 * m[n + 1] - m[n];
    let mut t: Vec<f64> = (0..n).map(|i| 0.5 * (m[i + 3] + m[i])).collect();
    let dm: Vec<f64> = m.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    let f1 = &dm[2..];
    let f2 = &dm[..dm.len() - 2];
    let f12: Vec<f64> = f1.iter().zip(f2).map(|(a, b)| a + b).collect();
    let max = f12.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    for i in 0..n {
        if f12[i] > 1e-9 * max {
            t[i] = m[i + 1] + (f2[i] / f12[i]) * (m[i + 2] - m[i + 1]);
        }
    }
    xi.iter()
        .map(|&v| {
            if !(v >= x[0] && v <= x[n - 1]) {
                return f64::NAN;
            }
            let k = x.partition_point(|&a| a <= v).saturating_sub(1).min(n - 2);
            let h = x[k + 1] - x[k];
            let s = v - x[k];
            let slope = (y[k + 1] - y[k]) / h;
            let c0 = (t[k] + t[k + 1] - 2.0 * slope) / (h * h);
            let c1 = (3.0 * slope - 2.0 * t[k] - t[k + 1]) / h;
            ((c0 * s + c1) * s + t[k]) * s + y[k]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_and_searched_segments_agree() {
        let x: Vec<f64> = (0..256).map(|i| -3.0 + 7.0 * i as f64 / 255.0).collect();
        let y: Vec<f64> = x.iter().map(|v| v.sin()).collect();
        let fast = Curve::new(x.clone(), y.clone());
        let mut slow = fast.clone();
        slow.uniform = None;
        for k in 0..10_000 {
            let v = -3.5 + 8.0 * k as f64 / 9_999.0;
            assert_eq!(fast.eval(v).to_bits(), slow.eval(v).to_bits(), "{v}");
        }
        for &v in &x {
            assert_eq!(fast.eval(v).to_bits(), slow.eval(v).to_bits(), "{v}");
        }
    }

    #[test]
    fn np_interp_clamps_and_interpolates() {
        let xp = [0.0, 1.0, 2.0];
        let fp = [0.0, 10.0, 0.0];
        assert_eq!(np_interp(-1.0, &xp, &fp), 0.0);
        assert_eq!(np_interp(0.5, &xp, &fp), 5.0);
        assert_eq!(np_interp(1.5, &xp, &fp), 5.0);
        assert_eq!(np_interp(3.0, &xp, &fp), 0.0);
    }
}
