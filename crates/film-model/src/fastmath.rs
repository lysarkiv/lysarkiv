// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! An `exp` without branches or library calls, so loops over spectra
//! vectorise. It is within 2 ulp of `f64::exp` (see the tests), far below
//! the model's tolerances.
//!
//! It needs `mul_add` and `round` to be single instructions. That is so on
//! aarch64, and on x86_64 only when FMA and SSE4.1 are enabled at compile
//! time (not in the baseline targets). Elsewhere each would be a library
//! call, slower than one `f64::exp`, so `exp` is `f64::exp` there.

/// `e^x` in f64. Infinities, NaN, overflow and underflow come out as from
/// `f64::exp` (subnormal results may differ in their last bits).
#[cfg(any(
    target_arch = "aarch64",
    all(target_feature = "fma", target_feature = "sse4.1")
))]
#[inline(always)]
pub(crate) fn exp(x: f64) -> f64 {
    const LN2_HI: f64 = 6.931_471_803_691_238e-1;
    const LN2_LO: f64 = 1.908_214_929_270_587_7e-10;
    // Past these e^x is 0 or infinite anyway; clamping keeps n in range.
    // NaN passes through (`max`/`min` would drop it, so compare).
    let xc = x.clamp(-746.0, 710.0);
    // x = n ln 2 + r, |r| <= ln 2 / 2.
    let n = (xc * std::f64::consts::LOG2_E).round();
    let r = (xc - n * LN2_HI) - n * LN2_LO;
    // Taylor to r^13: the remainder is below 4e-18 relative.
    const C: [f64; 14] = [
        1.0,
        1.0,
        1.0 / 2.0,
        1.0 / 6.0,
        1.0 / 24.0,
        1.0 / 120.0,
        1.0 / 720.0,
        1.0 / 5040.0,
        1.0 / 40320.0,
        1.0 / 362_880.0,
        1.0 / 3_628_800.0,
        1.0 / 39_916_800.0,
        1.0 / 479_001_600.0,
        1.0 / 6_227_020_800.0,
    ];
    let mut p = C[13];
    for &c in C[..13].iter().rev() {
        p = p.mul_add(r, c);
    }
    // 2^n in two halves, so n down to -1076 and up to 1024 stay exact.
    let n1 = (n * 0.5).floor();
    let n2 = n - n1;
    let scale = |k: f64| f64::from_bits(((k as i64 + 1023) as u64) << 52);
    p * scale(n1) * scale(n2)
}

/// `e^x` in f64: `f64::exp`, as this target has no fast `mul_add`.
#[cfg(not(any(
    target_arch = "aarch64",
    all(target_feature = "fma", target_feature = "sse4.1")
)))]
#[inline(always)]
pub(crate) fn exp(x: f64) -> f64 {
    x.exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ulps(a: f64, b: f64) -> u64 {
        (a.to_bits() as i64 - b.to_bits() as i64).unsigned_abs()
    }

    #[test]
    fn matches_std_exp() {
        let mut worst = 0;
        let mut x = -700.0f64;
        while x < 700.0 {
            worst = worst.max(ulps(exp(x), x.exp()));
            x += 0.013_7;
        }
        for x in [-30.0, -1e-9, 0.0, 1e-300, 0.5, -0.346, 0.3466, 709.7] {
            worst = worst.max(ulps(exp(x), x.exp()));
        }
        assert!(worst <= 2, "worst {worst} ulp");
    }

    #[test]
    fn edges_are_as_std() {
        assert_eq!(exp(0.0), 1.0);
        assert_eq!(exp(f64::NEG_INFINITY), 0.0);
        assert_eq!(exp(-800.0), 0.0);
        assert_eq!(exp(f64::INFINITY), f64::INFINITY);
        assert_eq!(exp(720.0), f64::INFINITY);
        assert!(exp(f64::NAN).is_nan());
        assert!((exp(-740.0) / (-740.0f64).exp() - 1.0).abs() < 1e-3);
    }
}
