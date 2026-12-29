// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! DIR couplers (`model/couplers.py`): development inhibitors released where
//! a layer develops lower the exposure of the same and the other layers,
//! after spreading sideways. The spread is the one spatial step between two
//! per-pixel ones, which is why [`crate::Plan`] splits development in two.

use crate::data::profile::Matrix;
use crate::error::{Error, Result};
use crate::interp::{Curve, np_interp};

/// Coupler settings (`DirCouplersParams`); defaults are spektrafilm's schema
/// defaults, [`crate::Look`] applies `couplers.toml` on top.
#[derive(Clone, Debug, PartialEq)]
pub struct Couplers {
    pub active: bool,
    pub amount: f64,
    pub inhibition_samelayer: f64,
    pub inhibition_interlayer: f64,
    pub gamma_samelayer_rgb: [f64; 3],
    pub gamma_interlayer_r_to_gb: [f64; 2],
    pub gamma_interlayer_g_to_rb: [f64; 2],
    pub gamma_interlayer_b_to_rg: [f64; 2],
    /// Infinite means a linear donor.
    pub langmuir_donor_k_rgb: [f64; 3],
    /// Infinite means a linear receiver.
    pub langmuir_receiver_k_rgb: [f64; 3],
    pub diffusion_size_um: f64,
    pub diffusion_tail_um: f64,
    pub diffusion_tail_weight: f64,
}

impl Default for Couplers {
    fn default() -> Self {
        Couplers {
            active: true,
            amount: 1.0,
            inhibition_samelayer: 1.0,
            inhibition_interlayer: 1.0,
            gamma_samelayer_rgb: [0.341, 0.324, 0.273],
            gamma_interlayer_r_to_gb: [0.355, 0.305],
            gamma_interlayer_g_to_rb: [0.154, 0.358],
            gamma_interlayer_b_to_rg: [0.171, 0.225],
            langmuir_donor_k_rgb: [1.0; 3],
            langmuir_receiver_k_rgb: [1.0; 3],
            diffusion_size_um: 20.0,
            diffusion_tail_um: 200.0,
            diffusion_tail_weight: 0.03,
        }
    }
}

/// `langmuir_donor` / `receiver_langmuir` (an infinite `k` is linear).
#[inline]
fn langmuir(x: f64, k: f64, reference: f64) -> f64 {
    // No inhibitor has no effect. spektrafilm divides 0 by 0 here when every
    // coupler strength is zero (`k` and `reference` both 0) and carries the
    // NaN; the limit is 0.
    if x == 0.0 {
        return 0.0;
    }
    if k.is_finite() {
        x * (k + reference) / (k + x)
    } else {
        x
    }
}

/// The per-look coupler data. `matrix` is `[donor][receiver]`, row-major,
/// with `amount` applied.
#[derive(Clone, Debug)]
pub struct CouplerPlan {
    pub channels: usize,
    pub matrix: [[f64; 3]; 3],
    /// Donor saturation (negatives); `None` for positives' linear donor.
    pub donor_k: Option<[f64; 3]>,
    pub d_ref: [f64; 3],
    /// Receiver saturation `(kr, c_ref)` (positives only).
    pub receiver: Option<([f64; 3], [f64; 3])>,
    pub d_max: [f64; 3],
    pub positive: bool,
    /// The curves before the couplers' effect (`density_curves_0`).
    pub curves_before: Vec<Curve>,
    /// Diffusion `(size µm, tail µm, tail weight)`; `None` when off.
    pub diffusion: Option<(f64, f64, f64)>,
}

impl CouplerPlan {
    /// `normalized`: the film's normalised curves on `log_exposure`.
    pub fn new(
        c: &Couplers,
        normalized: &Matrix,
        log_exposure: &[f64],
        positive: bool,
    ) -> Result<CouplerPlan> {
        let n = normalized.cols;
        if !(1..=3).contains(&n) {
            return Err(Error::parameter("couplers need 1 to 3 channels of curves"));
        }
        let finite = [
            c.amount,
            c.inhibition_samelayer,
            c.inhibition_interlayer,
            c.diffusion_size_um,
            c.diffusion_tail_um,
        ]
        .into_iter()
        .chain(c.gamma_samelayer_rgb)
        .chain(c.gamma_interlayer_r_to_gb)
        .chain(c.gamma_interlayer_g_to_rb)
        .chain(c.gamma_interlayer_b_to_rg)
        .all(f64::is_finite);
        if !finite || !(0.0..=1.0).contains(&c.diffusion_tail_weight) {
            return Err(Error::parameter(
                "coupler settings must be finite, the tail weight in [0, 1]",
            ));
        }
        if c.diffusion_size_um < 0.0 || c.diffusion_tail_um < 0.0 {
            return Err(Error::parameter(
                "coupler diffusion sizes must be zero or more",
            ));
        }
        if c.langmuir_donor_k_rgb
            .iter()
            .chain(&c.langmuir_receiver_k_rgb)
            .any(|k| k.is_nan())
        {
            return Err(Error::parameter(
                "coupler Langmuir constants must not be NaN",
            ));
        }
        let mut m = [[0.0; 3]; 3];
        for (i, row) in m.iter_mut().enumerate().take(n) {
            row[i] = c.gamma_samelayer_rgb[i] * c.inhibition_samelayer;
        }
        if n == 3 {
            let ii = c.inhibition_interlayer;
            m[0][1] = c.gamma_interlayer_r_to_gb[0] * ii;
            m[0][2] = c.gamma_interlayer_r_to_gb[1] * ii;
            m[1][0] = c.gamma_interlayer_g_to_rb[0] * ii;
            m[1][2] = c.gamma_interlayer_g_to_rb[1] * ii;
            m[2][0] = c.gamma_interlayer_b_to_rg[0] * ii;
            m[2][1] = c.gamma_interlayer_b_to_rg[1] * ii;
        }
        let nanmax = |c: usize| {
            normalized
                .col(c)
                .into_iter()
                .filter(|v| !v.is_nan())
                .fold(f64::NEG_INFINITY, f64::max)
        };
        let mut d_max = [0.0; 3];
        let mut d_ref = [0.0; 3];
        let mut k = [0.0; 3];
        for ch in 0..n {
            d_max[ch] = nanmax(ch);
            d_ref[ch] = 0.5 * d_max[ch];
            k[ch] = c.langmuir_donor_k_rgb[ch] * d_max[ch];
        }
        let receiver = positive.then(|| {
            let mut kr = [0.0; 3];
            let mut c_ref = [0.0; 3];
            for r in 0..n {
                c_ref[r] = (0..n).map(|d| d_ref[d] * m[d][r]).sum();
                kr[r] = c.langmuir_receiver_k_rgb[r] * 2.0 * c_ref[r];
            }
            (kr, c_ref)
        });
        let donor_k = (!positive).then_some(k);
        for row in m.iter_mut() {
            for v in row.iter_mut() {
                *v *= c.amount;
            }
        }
        let mut plan = CouplerPlan {
            channels: n,
            matrix: m,
            donor_k,
            d_ref,
            receiver,
            d_max,
            positive,
            curves_before: Vec::new(),
            diffusion: (c.diffusion_size_um > 0.0).then_some((
                c.diffusion_size_um,
                c.diffusion_tail_um,
                c.diffusion_tail_weight,
            )),
        };
        // compute_density_curves_before_dir_couplers
        let rows = log_exposure.len();
        let mut shifted = vec![vec![0.0; rows]; n];
        for j in 0..rows {
            let d: [f64; 3] =
                std::array::from_fn(|ch| if ch < n { normalized.at(j, ch) } else { 0.0 });
            let correction = plan.correction(d);
            let correction = plan.receive(correction);
            for (ch, s) in shifted.iter_mut().enumerate() {
                s[j] = log_exposure[j] - correction[ch];
            }
        }
        plan.curves_before = (0..n)
            .map(|ch| {
                let col = normalized.col(ch);
                let y: Vec<f64> = if positive {
                    let neg: Vec<f64> = col.iter().map(|v| -v).collect();
                    log_exposure
                        .iter()
                        .map(|&x| -np_interp(x, &shifted[ch], &neg))
                        .collect()
                } else {
                    log_exposure
                        .iter()
                        .map(|&x| np_interp(x, &shifted[ch], &col))
                        .collect()
                };
                Curve::new(log_exposure.to_vec(), y)
            })
            .collect();
        Ok(plan)
    }

    /// The inhibitor each layer releases at density `d`, times the matrix
    /// (`log_raw_correction` before the spread).
    #[inline]
    pub fn correction(&self, d: [f64; 3]) -> [f64; 3] {
        let n = self.channels;
        let mut donor = [0.0; 3];
        for ch in 0..n {
            let silver = if self.positive {
                self.d_max[ch] - d[ch]
            } else {
                d[ch]
            };
            donor[ch] = match self.donor_k {
                Some(k) => langmuir(silver, k[ch], self.d_ref[ch]),
                None => silver,
            };
        }
        let mut out = [0.0; 3];
        for (r, o) in out.iter_mut().enumerate().take(n) {
            *o = (0..n).map(|k| donor[k] * self.matrix[k][r]).sum();
        }
        out
    }

    /// The receiver's saturation, after the spread.
    #[inline]
    pub fn receive(&self, correction: [f64; 3]) -> [f64; 3] {
        match &self.receiver {
            Some((kr, c_ref)) => {
                std::array::from_fn(|ch| langmuir(correction[ch], kr[ch], c_ref[ch]))
            }
            None => correction,
        }
    }

    /// Density from the log exposure and the spread correction.
    #[inline]
    pub fn develop(&self, log_raw: [f64; 3], spread: [f64; 3]) -> [f64; 3] {
        let k = self.receive(spread);
        let mut out = [0.0; 3];
        for ch in 0..self.channels {
            out[ch] = self.curves_before[ch].eval(log_raw[ch] - k[ch]);
        }
        out
    }
}
