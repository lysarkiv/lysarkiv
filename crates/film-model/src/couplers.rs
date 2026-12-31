// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! DIR couplers (`model/couplers.py`): development inhibitors released where
//! a layer develops lower the exposure of the same and the other layers,
//! after spreading sideways. The spread is the one spatial step between two
//! per-pixel ones, which is why [`crate::Plan`] splits development in two.

use crate::data::profile::{Matrix, Profile};
use crate::data::{WAVELENGTHS, wavelength};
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
    /// Crosstalk development (our addition; spektrafilm has none), for
    /// three-layer colour positives: an optional override of the crosstalk
    /// ratios. For each receiver r, the Status A density its band gets per
    /// unit of each other dye, over its own dye's (`[g, b]` into red,
    /// `[r, b]` into green, `[r, g]` into blue). `None` (the default)
    /// derives them from the profile's dyes ([`status_a_crosstalk`]).
    pub crosstalk_rgb: Option<[[f64; 2]; 3]>,
    /// How much of the dyes' crosstalk development cancels (see
    /// [`CouplerPlan::develop`]). Above zero, on a three-layer colour
    /// positive, it replaces the exposure-shift couplers; zero keeps them.
    /// `None` when the stock's presets leave it to the caller, which counts
    /// as zero ([`crate::Look::develop_crosstalk`] sets it).
    pub crosstalk_strength: Option<f64>,
    /// Grey-referenced couplers (our addition; spektrafilm has none): the
    /// gamma presets act on how far each layer's exposure lies from the
    /// others', so a grey develops exactly on the published curves with no
    /// pre-correction, and the curves cannot fold at any strength (see
    /// [`CouplerPlan::develop`]). When set it is the only interimage:
    /// `crosstalk_strength` is ignored. Off (the default) keeps spektrafilm's
    /// pre-corrected couplers.
    pub grey_referenced: bool,
}

impl Couplers {
    /// The crosstalk strength a slide gets when crosstalk development is
    /// on and its presets do not set one: development cancels all of the
    /// dyes' crosstalk. One number for every slide film; on the Fujifilm
    /// Velvia 50 chart (Ishimaru 1992, Fig. 19) it brings the error from
    /// 14.8 to 11.5 and the chroma against the real slides from 0.83 to
    /// 0.94.
    pub const CROSSTALK_STRENGTH: f64 = 1.0;

    /// The coupler level of grey-referenced couplers when a slide's presets
    /// do not give their own strengths ([`grey_referenced_gammas`]). Fitted
    /// on Fujifilm's published colour differences between Provia 100F,
    /// Velvia 50, Velvia 100 and Astia 100F.
    pub const GREY_REFERENCED_LEVEL: f64 = 1.52;

    /// spektrafilm's coupler gammas for colour positives (the
    /// `[defaults.color.positive]` table of its presets at 28bf883): same
    /// layer red, green, blue, then red into green and blue, green into red
    /// and blue, blue into red and green.
    pub const POSITIVE_GAMMAS: [f64; 9] = [
        0.2291, 0.1029, 0.2651, 0.1449, 0.1560, 0.0496, 0.0874, 0.0571, 0.2462,
    ];

    /// The side absorption ([`side_absorption`]) of Fujifilm Provia 100F's
    /// dyes, the film [`Couplers::GREY_REFERENCED_LEVEL`] is measured
    /// against, from the lab's Provia 100F profile (template dyes).
    pub const REFERENCE_SIDE_ABSORPTION: f64 = 0.147_390_884_841_407;

    /// The nine gammas in [`Couplers::POSITIVE_GAMMAS`] order.
    pub fn gammas(&self) -> [f64; 9] {
        let (s, r, g, b) = (
            self.gamma_samelayer_rgb,
            self.gamma_interlayer_r_to_gb,
            self.gamma_interlayer_g_to_rb,
            self.gamma_interlayer_b_to_rg,
        );
        [s[0], s[1], s[2], r[0], r[1], g[0], g[1], b[0], b[1]]
    }

    /// Sets the nine gammas, in [`Couplers::POSITIVE_GAMMAS`] order.
    pub fn set_gammas(&mut self, v: [f64; 9]) {
        self.gamma_samelayer_rgb = [v[0], v[1], v[2]];
        self.gamma_interlayer_r_to_gb = [v[3], v[4]];
        self.gamma_interlayer_g_to_rb = [v[5], v[6]];
        self.gamma_interlayer_b_to_rg = [v[7], v[8]];
    }
}

/// How much a film's dyes absorb outside their own band: the mean of the
/// six ratios of [`status_a_crosstalk`] at half of each layer's maximum on
/// the published curves (normal development).
pub fn side_absorption(film: &Profile) -> Result<f64> {
    let curves = crate::curves::morphed_curves(film, &crate::curves::Chemistry::default())?.total;
    if curves.cols != 3 {
        return Err(Error::parameter("side absorption needs three layers"));
    }
    let half = std::array::from_fn(|c| {
        let (lo, hi) = curves
            .col(c)
            .into_iter()
            .filter(|v| !v.is_nan())
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                (lo.min(v), hi.max(v))
            });
        0.5 * (hi - lo)
    });
    let r = status_a_crosstalk(film, half)?;
    Ok(r.iter().flatten().sum::<f64>() / 6.0)
}

/// Grey-referenced coupler gammas for a colour slide whose presets do not
/// give them: spektrafilm's positive gammas times
/// [`Couplers::GREY_REFERENCED_LEVEL`] times the film's side absorption over
/// Provia 100F's. Films whose dyes absorb more outside their own band need
/// more interimage to reach the same colour, so the strength follows the
/// dyes.
pub fn grey_referenced_gammas(film: &Profile) -> Result<[f64; 9]> {
    let k = Couplers::GREY_REFERENCED_LEVEL * side_absorption(film)?
        / Couplers::REFERENCE_SIDE_ABSORPTION;
    Ok(Couplers::POSITIVE_GAMMAS.map(|g| g * k))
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
            crosstalk_rgb: None,
            crosstalk_strength: None,
            grey_referenced: false,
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
    /// Crosstalk development: `matrix` holds the crosstalk `[donor][receiver]`
    /// times the strength, `curves_before` the film's curves unchanged.
    pub crosstalk: bool,
    /// Grey-referenced couplers: `curves_before` are the film's curves
    /// unchanged and there is no receiver saturation.
    pub grey_referenced: bool,
}

impl CouplerPlan {
    /// `normalized`: the film's normalised curves on `log_exposure`. `film`
    /// gives the dyes for crosstalk development; without it that mode needs
    /// `crosstalk_rgb`.
    pub fn new(
        c: &Couplers,
        normalized: &Matrix,
        log_exposure: &[f64],
        positive: bool,
        film: Option<&Profile>,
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
        .chain(c.crosstalk_rgb.into_iter().flatten().flatten())
        .chain(c.crosstalk_strength)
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
        let strength = c.crosstalk_strength.unwrap_or(0.0);
        if strength < 0.0 {
            return Err(Error::parameter("crosstalk strength must be zero or more"));
        }
        if strength > 0.0 && positive && n == 3 && !c.grey_referenced {
            return Self::crosstalk(c, strength, normalized, log_exposure, film);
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
        let receiver = (positive && !c.grey_referenced).then(|| {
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
            crosstalk: false,
            grey_referenced: c.grey_referenced,
        };
        if c.grey_referenced {
            plan.curves_before = (0..n)
                .map(|ch| Curve::new(log_exposure.to_vec(), normalized.col(ch)))
                .collect();
            return Ok(plan);
        }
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

    /// Development that cancels the dyes' crosstalk, in density. In real
    /// film each layer holds back the others as it develops (interimage);
    /// here each layer loses `strength × crosstalk` times how far each other
    /// layer's density lies from what that layer would have at this layer's
    /// exposure. Zero on greys by construction, so the curves need no
    /// pre-correction and cannot fold. Our addition; spektrafilm has none.
    fn crosstalk(
        c: &Couplers,
        strength: f64,
        normalized: &Matrix,
        log_exposure: &[f64],
        film: Option<&Profile>,
    ) -> Result<CouplerPlan> {
        let mut d_max = [0.0; 3];
        for (ch, v) in d_max.iter_mut().enumerate() {
            *v = normalized
                .col(ch)
                .into_iter()
                .filter(|v| !v.is_nan())
                .fold(f64::NEG_INFINITY, f64::max);
        }
        let ratios = match (c.crosstalk_rgb, film) {
            (Some(x), _) => {
                let mut r = [[0.0; 3]; 3];
                for (recv, x) in x.iter().enumerate() {
                    for (j, d) in (0..3).filter(|&d| d != recv).enumerate() {
                        r[recv][d] = x[j];
                    }
                }
                r
            }
            (None, Some(film)) => status_a_crosstalk(film, d_max.map(|v| 0.5 * v))?,
            (None, None) => {
                return Err(Error::parameter(
                    "crosstalk development needs the film's dyes or crosstalk ratios",
                ));
            }
        };
        let mut m = [[0.0; 3]; 3];
        for (r, row) in ratios.iter().enumerate() {
            for (d, x) in row.iter().enumerate() {
                if d != r {
                    m[d][r] = x * strength * c.amount;
                }
            }
        }
        if m.iter().flatten().all(|v| *v == 0.0) && c.amount != 0.0 {
            return Err(Error::parameter(
                "crosstalk strength is set but the crosstalk ratios are all zero",
            ));
        }
        Ok(CouplerPlan {
            channels: 3,
            matrix: m,
            donor_k: None,
            d_ref: d_max.map(|v| 0.5 * v),
            receiver: None,
            d_max,
            positive: true,
            curves_before: (0..3)
                .map(|ch| Curve::new(log_exposure.to_vec(), normalized.col(ch)))
                .collect(),
            diffusion: (c.diffusion_size_um > 0.0).then_some((
                c.diffusion_size_um,
                c.diffusion_tail_um,
                c.diffusion_tail_weight,
            )),
            crosstalk: true,
            grey_referenced: false,
        })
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
        if self.crosstalk {
            // spread[r] = sum_d m[d][r] (d_max_d - D_d(log_raw_d)), the same
            // sum at this layer's own exposure is subtracted.
            return std::array::from_fn(|r| {
                let local: f64 = (0..3)
                    .map(|d| {
                        self.matrix[d][r] * (self.d_max[d] - self.curves_before[d].eval(log_raw[r]))
                    })
                    .sum();
                let own = self.curves_before[r].eval(log_raw[r]);
                (own + spread[r] - local).clamp(0.0, self.d_max[r])
            });
        }
        if self.grey_referenced {
            // The inhibitor each layer gets, less what it would get if every
            // layer had this layer's exposure: zero on a grey, so the curves
            // need no pre-correction. The argument rises with log_raw[r] at
            // any strength (the subtracted local sum rises with it), so the
            // response cannot fold.
            let mut out = [0.0; 3];
            for (r, o) in out.iter_mut().enumerate().take(self.channels) {
                let at_own: [f64; 3] = std::array::from_fn(|d| {
                    if d < self.channels {
                        self.curves_before[d].eval(log_raw[r])
                    } else {
                        0.0
                    }
                });
                let local = self.correction(at_own)[r];
                *o = self.curves_before[r].eval(log_raw[r] - (spread[r] - local));
            }
            return out;
        }
        let k = self.receive(spread);
        let mut out = [0.0; 3];
        for ch in 0..self.channels {
            out[ch] = self.curves_before[ch].eval(log_raw[ch] - k[ch]);
        }
        out
    }
}

/// Whether crosstalk development can change `film`: a positive whose layers
/// record red, green and blue ([`records_complements`]). This is the check
/// [`crate::look::Look::develop_crosstalk`] makes, so a caller can tell
/// where it would do nothing. A pack can still set the strength to 0
/// for a stock that passes.
pub fn crosstalk_applies(film: &Profile) -> bool {
    film.is_positive() && records_complements(film)
}

/// Whether a film has three layers that record red, green and blue in that
/// order, so each dye absorbs the colour its layer saw: the layers'
/// sensitivity peaks lie at 600 nm or above, from 500 to 600 nm, and below
/// 500 nm. False-colour films (colour infrared) fail, and crosstalk
/// development does not apply to them: their dyes do not absorb the colour
/// their layer saw, so a grey's density in one layer says nothing about how
/// much the others hold it back, and the model would shift their colours
/// the wrong way. They keep spektrafilm's couplers without any pack
/// setting.
pub fn records_complements(film: &Profile) -> bool {
    let s = &film.log_sensitivity;
    if s.cols != 3 || s.rows != WAVELENGTHS {
        return false;
    }
    let peak = |c: usize| {
        (0..WAVELENGTHS)
            .filter(|&w| s.at(w, c).is_finite())
            .max_by(|&a, &b| s.at(a, c).total_cmp(&s.at(b, c)))
            .map(wavelength)
    };
    matches!(
        (peak(0), peak(1), peak(2)),
        (Some(r), Some(g), Some(b)) if r >= 600.0 && (500.0..600.0).contains(&g) && b < 500.0
    )
}

/// ISO Status A log10 spectral products (Hunt, The Reproduction of Colour,
/// 6th ed., Table 14.1): `(nm, value)` for red, green, blue.
const STATUS_A: [&[(f64, f64)]; 3] = [
    &[
        (600.0, 2.568),
        (610.0, 4.638),
        (620.0, 5.000),
        (630.0, 4.871),
        (640.0, 4.604),
        (650.0, 4.286),
        (660.0, 3.900),
        (670.0, 3.551),
        (680.0, 3.165),
        (690.0, 2.776),
        (700.0, 2.383),
        (710.0, 1.970),
        (720.0, 1.551),
        (730.0, 1.141),
        (740.0, 0.741),
        (750.0, 0.341),
    ],
    &[
        (500.0, 1.650),
        (510.0, 3.822),
        (520.0, 4.782),
        (530.0, 5.000),
        (540.0, 4.906),
        (550.0, 4.644),
        (560.0, 4.221),
        (570.0, 3.609),
        (580.0, 2.766),
        (590.0, 1.579),
    ],
    &[
        (420.0, 3.602),
        (430.0, 4.819),
        (440.0, 5.000),
        (450.0, 4.912),
        (460.0, 4.620),
        (470.0, 4.040),
        (480.0, 2.989),
        (490.0, 1.566),
        (500.0, 0.165),
    ],
];

/// The Status A bands' spectral products on the 81-band grid, linear.
fn status_a_bands() -> &'static [[f64; WAVELENGTHS]; 3] {
    static BANDS: std::sync::OnceLock<[[f64; WAVELENGTHS]; 3]> = std::sync::OnceLock::new();
    BANDS.get_or_init(|| {
        std::array::from_fn(|b| {
            let x: Vec<f64> = STATUS_A[b].iter().map(|p| p.0).collect();
            let y: Vec<f64> = STATUS_A[b].iter().map(|p| 10f64.powf(p.1 - 5.0)).collect();
            std::array::from_fn(|w| {
                let wl = wavelength(w);
                if wl >= x[0] && wl <= x[x.len() - 1] {
                    np_interp(wl, &x, &y)
                } else {
                    0.0
                }
            })
        })
    })
}

/// Status A density (red, green, blue) of a spectral density on the
/// 81-band grid, as a densitometer reads it. Non-finite bands count as
/// zero, as in [`status_a_crosstalk`].
pub fn status_a(spectral_density: &[f64]) -> [f64; 3] {
    std::array::from_fn(|b| {
        let (mut num, mut den) = (0.0, 0.0);
        for (weight, &d) in status_a_bands()[b].iter().zip(spectral_density) {
            let d = if d.is_finite() { d } else { 0.0 };
            num += weight * 10f64.powf(-d);
            den += weight;
        }
        -(num / den).log10()
    })
}

/// The ISO visual spectral product on the 81-band grid: CIE illuminant A
/// times V(lambda) (the CIE 1931 y-bar), as ISO 5-3 defines it.
fn iso_visual_band() -> &'static [f64; WAVELENGTHS] {
    static BAND: std::sync::OnceLock<[f64; WAVELENGTHS]> = std::sync::OnceLock::new();
    BAND.get_or_init(|| {
        let a = crate::colour::tables::ILLUMINANTS
            .iter()
            .find(|(name, _)| *name == "A")
            .expect("illuminant A is in the table")
            .1;
        std::array::from_fn(|w| a[w] * crate::spectral::cmfs(w, 1))
    })
}

/// ISO standard visual density (ISO 5-3: V(lambda) times CIE illuminant A)
/// of a spectral density on the 81-band grid, as a visual densitometer
/// reads it. Non-finite bands count as zero, as in [`status_a`].
pub fn iso_visual(spectral_density: &[f64]) -> f64 {
    let (mut num, mut den) = (0.0, 0.0);
    for (weight, &d) in iso_visual_band().iter().zip(spectral_density) {
        let d = if d.is_finite() { d } else { 0.0 };
        num += weight * 10f64.powf(-d);
        den += weight;
    }
    -(num / den).log10()
}

/// The film's dye crosstalk in Status A: `R[r][d]` is the slope of band r's
/// density with dye d's amount over the slope with dye r's own, at the dye
/// amounts `at` (the coupler model uses half of each layer's maximum);
/// zero on the diagonal. Non-finite dye or base values count as zero.
pub fn status_a_crosstalk(film: &Profile, at: [f64; 3]) -> Result<[[f64; 3]; 3]> {
    let dyes = &film.channel_density;
    if dyes.rows != WAVELENGTHS || dyes.cols != 3 || film.base_density.rows != WAVELENGTHS {
        return Err(Error::parameter(
            "crosstalk development needs three dyes on the 81-band grid",
        ));
    }
    let finite = |v: f64| if v.is_finite() { v } else { 0.0 };
    let bands = status_a_bands();
    let density = |a: [f64; 3]| -> [f64; 3] {
        std::array::from_fn(|b| {
            let (mut num, mut den) = (0.0, 0.0);
            for (w, weight) in bands[b].iter().enumerate() {
                let d: f64 = (0..3).map(|c| finite(dyes.at(w, c)) * a[c]).sum::<f64>()
                    + finite(film.base_density.at(w, 0));
                num += weight * 10f64.powf(-d);
                den += weight;
            }
            -(num / den).log10()
        })
    };
    const EPS: f64 = 1e-3;
    let mut slope = [[0.0; 3]; 3];
    for d in 0..3 {
        let (mut lo, mut hi) = (at, at);
        lo[d] -= EPS;
        hi[d] += EPS;
        let (lo, hi) = (density(lo), density(hi));
        for b in 0..3 {
            slope[b][d] = (hi[b] - lo[b]) / (2.0 * EPS);
        }
    }
    let mut r = [[0.0; 3]; 3];
    for b in 0..3 {
        if slope[b][b].is_nan() || slope[b][b] <= 0.0 {
            return Err(Error::parameter(
                "a dye does not absorb in its own Status A band",
            ));
        }
        for d in (0..3).filter(|&d| d != b) {
            r[b][d] = slope[b][d] / slope[b][b];
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_a_reads_a_flat_density_as_itself() {
        let d = status_a(&[0.7; WAVELENGTHS]);
        assert!(d.iter().all(|v| (v - 0.7).abs() < 1e-12), "{d:?}");
        // A band without data (NaN in a profile) reads as no density.
        let mut gap = [0.7; WAVELENGTHS];
        gap[0] = f64::NAN;
        assert!(status_a(&gap).iter().all(|v| v.is_finite()));
    }

    #[test]
    fn iso_visual_reads_a_flat_density_as_itself() {
        let d = iso_visual(&[0.7; WAVELENGTHS]);
        assert!((d - 0.7).abs() < 1e-12, "{d}");
        let mut gap = [0.7; WAVELENGTHS];
        gap[0] = f64::NAN;
        assert!(iso_visual(&gap).is_finite());
        // V(lambda) times illuminant A peaks in the yellow-green.
        let band = iso_visual_band();
        let peak = (0..WAVELENGTHS)
            .max_by(|&a, &b| band[a].total_cmp(&band[b]))
            .map(wavelength)
            .unwrap();
        assert!((555.0..=575.0).contains(&peak), "{peak}");
        // A density only outside the visible range barely reads.
        let mut uv = [0.0; WAVELENGTHS];
        uv[..4].fill(3.0);
        assert!(iso_visual(&uv) < 1e-3);
    }

    fn plan(strength: f64) -> CouplerPlan {
        let le: Vec<f64> = (0..41).map(|i| -2.0 + 0.1 * f64::from(i)).collect();
        let mut data = Vec::new();
        for x in &le {
            for top in [3.2, 3.0, 2.8] {
                data.push(top / (1.0 + (2.0 * x).exp()));
            }
        }
        let normalized = Matrix {
            rows: le.len(),
            cols: 3,
            data,
        };
        let c = Couplers {
            crosstalk_rgb: Some([[0.17, 0.02], [0.17, 0.17], [0.07, 0.21]]),
            crosstalk_strength: Some(strength),
            ..Couplers::default()
        };
        CouplerPlan::new(&c, &normalized, &le, true, None).unwrap()
    }

    fn silver(p: &CouplerPlan, lr: [f64; 3]) -> [f64; 3] {
        let mut s = [0.0; 3];
        for (r, v) in s.iter_mut().enumerate() {
            *v = (0..3)
                .map(|d| p.matrix[d][r] * (p.d_max[d] - p.curves_before[d].eval(lr[d])))
                .sum();
        }
        s
    }

    #[test]
    fn crosstalk_keeps_greys_and_cancels_colour() {
        let p = plan(1.25);
        assert!(p.crosstalk);
        let grey = [0.3; 3];
        let out = p.develop(grey, silver(&p, grey));
        for (ch, v) in out.iter().enumerate() {
            assert!((v - p.curves_before[ch].eval(0.3)).abs() < 1e-12);
        }
        // Red light only: the cyan layer is thin, the others dense, so red
        // loses density (more red) and the others gain nothing.
        let red = [1.0, -1.0, -1.0];
        let out = p.develop(red, silver(&p, red));
        assert!(out[0] < p.curves_before[0].eval(1.0));
        assert!(out[1] >= p.curves_before[1].eval(-1.0) - 1e-12);
    }

    /// Grey-referenced couplers on the synthetic slide at `k` times the
    /// default gammas, crosstalk strength set (it must be ignored).
    fn grey_plan(k: f64) -> CouplerPlan {
        let base = plan(0.0);
        let le = base.curves_before[0].x().to_vec();
        let mut data = Vec::new();
        for x in &le {
            for top in [3.2, 3.0, 2.8] {
                data.push(top / (1.0 + (2.0 * x).exp()));
            }
        }
        let normalized = Matrix {
            rows: le.len(),
            cols: 3,
            data,
        };
        let c = Couplers {
            inhibition_samelayer: k,
            inhibition_interlayer: k,
            crosstalk_strength: Some(1.0),
            grey_referenced: true,
            ..Couplers::default()
        };
        CouplerPlan::new(&c, &normalized, &le, true, None).unwrap()
    }

    #[test]
    fn grey_referenced_keeps_greys_on_the_curves() {
        for k in [1.0, 2.0, 8.0] {
            let p = grey_plan(k);
            assert!(p.grey_referenced && !p.crosstalk && p.receiver.is_none());
            for i in 0..=40 {
                let x = -2.0 + 0.1 * f64::from(i);
                let lr = [x; 3];
                let film: [f64; 3] = std::array::from_fn(|c| p.curves_before[c].eval(x));
                let out = p.develop(lr, p.correction(film));
                for c in 0..3 {
                    assert!(
                        (out[c] - film[c]).abs() < 1e-12,
                        "k {k} x {x}: {out:?} {film:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn grey_referenced_cannot_fold_and_raises_colour() {
        let p = grey_plan(8.0);
        let dev = |lr: [f64; 3]| {
            let film: [f64; 3] = std::array::from_fn(|c| p.curves_before[c].eval(lr[c]));
            p.develop(lr, p.correction(film))
        };
        // Each layer's density falls as its own exposure rises, whatever the
        // others get.
        for others in [-1.5, 0.0, 1.5] {
            for r in 0..3 {
                let mut last = f64::INFINITY;
                for i in 0..=80 {
                    let mut lr = [others; 3];
                    lr[r] = -2.0 + 0.05 * f64::from(i);
                    let d = dev(lr)[r];
                    assert!(
                        d <= last + 1e-12,
                        "layer {r}, others {others}: {d} after {last}"
                    );
                    last = d;
                }
            }
        }
        // Red light only: cyan thinner, magenta and yellow denser than the
        // curves alone give (interimage).
        let red = [0.5, -0.5, -0.5];
        let out = dev(red);
        assert!(out[0] < p.curves_before[0].eval(0.5));
        assert!(out[1] > p.curves_before[1].eval(-0.5));
        assert!(out[2] > p.curves_before[2].eval(-0.5));
    }

    #[test]
    fn grey_referenced_is_off_by_default() {
        assert!(!Couplers::default().grey_referenced);
        let p = plan(0.0);
        assert!(!p.grey_referenced && p.receiver.is_some());
    }

    #[test]
    fn zero_crosstalk_strength_keeps_the_old_couplers() {
        assert!(!plan(0.0).crosstalk);
    }

    #[test]
    fn crosstalk_without_ratios_is_an_error() {
        let le: Vec<f64> = (0..5).map(f64::from).collect();
        let normalized = Matrix {
            rows: 5,
            cols: 3,
            data: le.iter().flat_map(|x| [3.0 - 0.5 * x; 3]).collect(),
        };
        for ratios in [None, Some([[0.0; 2]; 3])] {
            let c = Couplers {
                crosstalk_rgb: ratios,
                crosstalk_strength: Some(1.0),
                ..Couplers::default()
            };
            assert!(CouplerPlan::new(&c, &normalized, &le, true, None).is_err());
        }
    }
}
