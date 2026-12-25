// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Density curves from the parametric model (`model/density_curves.py`) and
//! the s023 coupled-gamma chemistry morph (`utils/morph_curves.py`).

use crate::data::profile::{CurveModel, CurveShape, Matrix, Polarity, Profile};
use crate::error::{Error, Result};

/// The smallest sub-layer width the morph allows (profile-creator's
/// `NormCdfsFitConfig.sigma_floor`).
pub const SIGMA_FLOOR: f64 = 0.05;
const SEPT_K: f64 = 5.8013;

/// The chemistry controls for a film or a paper (`FilmChemistryParams`,
/// `PrintChemistryParams`). The defaults leave the curves as the profile
/// has them, apart from the sigma floor.
#[derive(Clone, Debug, PartialEq)]
pub struct Chemistry {
    /// Which member of a B&W development-time family to use (minutes).
    pub development_time: Option<f64>,
    /// Morph on or off. Off evaluates the model as it is, without the floor.
    pub active: bool,
    pub gamma_factor: f64,
    pub gamma_factor_fast: f64,
    pub gamma_factor_slow: f64,
    pub gamma_factor_red: f64,
    pub gamma_factor_green: f64,
    pub gamma_factor_blue: f64,
    /// 0 to 1: blends every sub-layer towards a Gumbel CDF.
    pub developer_exhaustion: f64,
}

impl Default for Chemistry {
    fn default() -> Self {
        Chemistry {
            development_time: None,
            active: true,
            gamma_factor: 1.0,
            gamma_factor_fast: 1.0,
            gamma_factor_slow: 1.0,
            gamma_factor_red: 1.0,
            gamma_factor_green: 1.0,
            gamma_factor_blue: 1.0,
            developer_exhaustion: 0.0,
        }
    }
}

impl Chemistry {
    fn validate(&self) -> Result<()> {
        for (name, v) in [
            ("gamma_factor", self.gamma_factor),
            ("gamma_factor_fast", self.gamma_factor_fast),
            ("gamma_factor_slow", self.gamma_factor_slow),
            ("gamma_factor_red", self.gamma_factor_red),
            ("gamma_factor_green", self.gamma_factor_green),
            ("gamma_factor_blue", self.gamma_factor_blue),
        ] {
            if !(v > 0.0 && v.is_finite()) {
                return Err(Error::parameter(format!(
                    "{name} must be positive (got {v})"
                )));
            }
        }
        if !(0.0..=1.0).contains(&self.developer_exhaustion) {
            return Err(Error::parameter(format!(
                "developer_exhaustion must be in [0, 1] (got {})",
                self.developer_exhaustion
            )));
        }
        Ok(())
    }
}

/// `scipy.special.ndtr`, the standard normal CDF.
pub fn norm_cdf(a: f64) -> f64 {
    let x = a * std::f64::consts::FRAC_1_SQRT_2;
    let z = x.abs();
    if z < std::f64::consts::FRAC_1_SQRT_2 {
        0.5 + 0.5 * libm::erf(x)
    } else {
        let y = 0.5 * libm::erfc(z);
        if x > 0.0 { 1.0 - y } else { y }
    }
}

fn septic_cdf(z: f64, alpha: f64) -> f64 {
    let u = (z / SEPT_K + 0.5).clamp(0.0, 1.0);
    let v = if alpha != 0.0 {
        let t = 2.0 * u - 1.0;
        (u + alpha * u * (1.0 - u) * t * t).clamp(0.0, 1.0)
    } else {
        u
    };
    let v2 = v * v;
    (v2 * v2) * (35.0 + v * (-84.0 + v * (70.0 - 20.0 * v)))
}

const GUMBEL_LOCATION: f64 = -0.366_512_920_581_664_35; // -ln(ln 2)
fn gumbel_width() -> f64 {
    0.5 * std::f64::consts::LN_2 * (2.0 * std::f64::consts::PI).sqrt()
}

#[inline]
fn layer_cdf(z: f64, polarity: Polarity, shape: CurveShape, alpha: f64, gumbel_mix: f64) -> f64 {
    let zs = if polarity == Polarity::Positive {
        -z
    } else {
        z
    };
    let cdf = match shape {
        CurveShape::NormCdfs => norm_cdf(zs),
        CurveShape::SeptNormCdfs => septic_cdf(zs, alpha),
    };
    if gumbel_mix > 0.0 {
        let g = (-(-(zs / gumbel_width() + GUMBEL_LOCATION)).exp()).exp();
        (1.0 - gumbel_mix) * cdf + gumbel_mix * g
    } else {
        cdf
    }
}

/// One channel's sub-layer parameters, after the morph.
#[derive(Clone, Debug)]
struct ChannelLayers {
    centers: Vec<f64>,
    amplitudes: Vec<f64>,
    sigmas: Vec<f64>,
    alphas: Vec<f64>,
    gumbel_mix: Vec<f64>,
}

impl ChannelLayers {
    fn layer(&self, i: usize, x: f64, polarity: Polarity, shape: CurveShape) -> f64 {
        let z = (x - self.centers[i]) / self.sigmas[i];
        self.amplitudes[i] * layer_cdf(z, polarity, shape, self.alphas[i], self.gumbel_mix[i])
    }

    fn density(&self, x: f64, polarity: Polarity, shape: CurveShape) -> f64 {
        (0..self.centers.len())
            .map(|i| self.layer(i, x, polarity, shape))
            .sum()
    }
}

fn channel_layers(model: &CurveModel, ch: usize) -> ChannelLayers {
    let n = model.layers();
    ChannelLayers {
        centers: model.centers.row(ch).to_vec(),
        amplitudes: model.amplitudes.row(ch).to_vec(),
        sigmas: model.sigmas.row(ch).to_vec(),
        alphas: model
            .alphas
            .as_ref()
            .map_or_else(|| vec![0.0; n], |a| a.row(ch).to_vec()),
        gumbel_mix: vec![0.0; n],
    }
}

/// `_morph_channel_params`: fast, mid and slow sub-layers by ascending
/// centre, each scaled by its effective gamma (applied in that order, so a
/// layer that is both fast and mid is scaled twice, as in Python).
fn morph_channel(
    model: &CurveModel,
    chem: &Chemistry,
    ch: usize,
    polarity: Polarity,
) -> ChannelLayers {
    let mut p = channel_layers(model, ch);
    let n = p.centers.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| p.centers[a].total_cmp(&p.centers[b]));
    let (i_fast, i_mid, i_slow) = (order[0], order[n / 2], order[n - 1]);
    let channel_gamma = [
        chem.gamma_factor_red,
        chem.gamma_factor_green,
        chem.gamma_factor_blue,
    ][ch.min(2)];
    let base = chem.gamma_factor * channel_gamma;
    let (g_fast, g_mid, g_slow) = (
        base * chem.gamma_factor_fast,
        base * chem.gamma_factor_slow,
        base * chem.gamma_factor_slow,
    );
    for (i, g) in [(i_fast, g_fast), (i_mid, g_mid), (i_slow, g_slow)] {
        p.sigmas[i] = (p.sigmas[i] / g).max(SIGMA_FLOOR);
        p.centers[i] /= g;
    }
    p.gumbel_mix = vec![chem.developer_exhaustion; n];
    let offset = exhaustion_offset(&p, polarity, model.shape);
    for c in p.centers.iter_mut() {
        *c += offset;
    }
    p
}

/// `_developer_exhaustion_center_offset`: the common shift that keeps D(0)
/// unchanged once the Gumbel blend is on.
fn exhaustion_offset(p: &ChannelLayers, polarity: Polarity, shape: CurveShape) -> f64 {
    if p.gumbel_mix.iter().all(|m| m.abs() <= 1e-8) {
        return 0.0;
    }
    let plain = ChannelLayers {
        gumbel_mix: vec![0.0; p.centers.len()],
        ..p.clone()
    };
    let target = plain.density(0.0, polarity, shape);
    let residual = |offset: f64| {
        let shifted = ChannelLayers {
            centers: p.centers.iter().map(|c| c + offset).collect(),
            ..p.clone()
        };
        shifted.density(0.0, polarity, shape) - target
    };
    if residual(0.0).abs() <= 1e-12 {
        return 0.0;
    }
    let (mut lo, mut hi) = (-0.25, 0.25);
    let (mut r_lo, mut r_hi) = (residual(lo), residual(hi));
    for _ in 0..12 {
        if r_lo == 0.0 {
            return lo;
        }
        if r_hi == 0.0 {
            return hi;
        }
        if r_lo * r_hi < 0.0 {
            // Bisection to well below brentq's xtol of 1e-10.
            for _ in 0..200 {
                let mid = 0.5 * (lo + hi);
                let r_mid = residual(mid);
                if r_mid == 0.0 || (hi - lo) < 1e-14 {
                    return mid;
                }
                if (r_mid < 0.0) == (r_lo < 0.0) {
                    lo = mid;
                    r_lo = r_mid;
                } else {
                    hi = mid;
                }
            }
            return 0.5 * (lo + hi);
        }
        lo *= 2.0;
        hi *= 2.0;
        r_lo = residual(lo);
        r_hi = residual(hi);
    }
    0.0
}

/// A profile's curves on its log-exposure axis, after the chemistry morph:
/// the total per channel and each sub-layer's share.
#[derive(Clone, Debug)]
pub struct Curves {
    /// `(n_le, channels)`.
    pub total: Matrix,
    /// One `(n_le, channels)` matrix per sub-layer; their sum is `total`.
    /// Empty when the model has a single sub-layer, as in Python.
    pub layers: Vec<Matrix>,
}

/// `apply_print_curves_morph_with_layers` (and, for the total alone,
/// `apply_print_curves_morph`). `profile` should already have its
/// development time selected.
pub fn morphed_curves(profile: &Profile, chem: &Chemistry) -> Result<Curves> {
    if chem.active {
        chem.validate()?;
    }
    let model = &profile.model;
    let n_ch = model.centers.rows;
    let n_layers = model.layers();
    let le = &profile.log_exposure;
    let polarity = profile.info.polarity;
    let mut total = Matrix::zeros(le.len(), n_ch);
    let mut layers = vec![Matrix::zeros(le.len(), n_ch); n_layers];
    for ch in 0..n_ch {
        let p = if chem.active {
            morph_channel(model, chem, ch, polarity)
        } else {
            channel_layers(model, ch)
        };
        for (k, &x) in le.iter().enumerate() {
            let mut sum = 0.0;
            for (i, layer) in layers.iter_mut().enumerate() {
                let d = p.layer(i, x, polarity, model.shape);
                layer.set(k, ch, d);
                sum += d;
            }
            total.set(k, ch, sum);
        }
    }
    if n_layers <= 1 {
        layers.clear();
    }
    Ok(Curves { total, layers })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::profile::tests::synthetic_json;

    #[test]
    fn ndtr_matches_known_values() {
        assert!((norm_cdf(0.0) - 0.5).abs() < 1e-16);
        assert!((norm_cdf(1.0) - 0.841_344_746_068_542_9).abs() < 1e-15);
        assert!((norm_cdf(-3.0) - 0.001_349_898_031_630_094_6).abs() < 1e-17);
    }

    #[test]
    fn default_chemistry_keeps_the_curves_and_exhaustion_keeps_d0() {
        let p = Profile::load(synthetic_json("negative", "color").as_bytes()).unwrap();
        let plain = morphed_curves(
            &p,
            &Chemistry {
                active: false,
                ..Chemistry::default()
            },
        )
        .unwrap();
        let morphed = morphed_curves(&p, &Chemistry::default()).unwrap();
        for (a, b) in plain.total.data.iter().zip(&morphed.total.data) {
            assert!((a - b).abs() < 1e-15);
        }
        let ex = Chemistry {
            developer_exhaustion: 0.6,
            ..Chemistry::default()
        };
        let mp = morph_channel(&p.model, &ex, 0, p.info.polarity);
        let d0 = mp.density(0.0, p.info.polarity, p.model.shape);
        let d0_plain = channel_layers(&p.model, 0).density(0.0, p.info.polarity, p.model.shape);
        assert!((d0 - d0_plain).abs() < 1e-9);
    }
}
