// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! The plan: everything a look needs, computed once (the spectral table
//! relit for the film, the curves, the enlarger light, the scanner
//! matrices), and the per-pixel steps of the model in its order
//! (`runtime/stages/{filming,printing,scanning}.py`).
//!
//! A plan does not depend on the pixel pitch, so one plan serves previews
//! and exports. Its tables are flat, row-major `f64` arrays, documented
//! where they are declared, so the GPU stage can upload them as they are.

use crate::colour::tables::{CAT02, CAT16};
use crate::colour::{self, ColourSpace, Encoding, M3};
use crate::couplers::CouplerPlan;
use crate::curves::{Curves, morphed_curves};
use crate::data::WAVELENGTHS as WL;
use crate::data::profile::{Matrix, Profile};
use crate::data::table::SpectralTable;
use crate::diffusion::Diffusion;
use crate::error::{Error, Result};
use crate::gamut::{OklchCompressor, remap_tc_lut};
use crate::grain::GrainPlan;
use crate::interp::{Curve, cubic_lut_2d};
use crate::look::{Enlarger, Halation, Look, Output};
use crate::spatial;
use crate::spectral::{self, EnlargerFilters, Spectrum, cmfs};
use rayon::prelude::*;

/// Channels are at most three (colour) and may be one (B&W).
pub const MAX_CHANNELS: usize = 3;

/// Light to the film's log exposure: the spectral table relit by the
/// film's reference light and integrated against its sensitivities.
#[derive(Clone, Debug)]
pub struct ExposePlan {
    /// Input linear RGB to XYZ, adapted (CAT16) to the table's scene white.
    pub rgb_to_xyz: M3,
    /// `(size, size, channels)`, row-major: the film's normalised raw
    /// response per chromaticity cell.
    pub lut: Vec<f64>,
    pub lut_size: usize,
    pub channels: usize,
    /// `2^exposure_ev`.
    pub exposure_scale: f64,
}

impl ExposePlan {
    /// `rgb_to_raw` (reflectance tables), without the exposure scale.
    #[inline]
    pub fn rgb_to_raw_with(&self, rgb_to_xyz: &M3, rgb: [f64; 3]) -> [f64; 3] {
        let xyz = colour::apply(rgb_to_xyz, rgb);
        let b = xyz[0] + xyz[1] + xyz[2];
        let bd = b.max(1e-10);
        let (tx, ty) = (xyz[0] / bd, xyz[1] / bd);
        let y = (ty / (1.0 - tx).max(1e-10)).clamp(0.0, 1.0);
        let x = ((1.0 - tx) * (1.0 - tx)).clamp(0.0, 1.0);
        let b = if b.is_nan() { 0.0 } else { b };
        let mut v = [0.0; MAX_CHANNELS];
        cubic_lut_2d(
            &self.lut,
            self.lut_size,
            self.channels,
            x,
            y,
            &mut v[..self.channels],
        );
        v.map(|c| c * b)
    }

    /// The film's raw exposure for one input pixel.
    #[inline]
    pub fn expose(&self, rgb: [f64; 3]) -> [f64; 3] {
        self.rgb_to_raw_with(&self.rgb_to_xyz, rgb)
            .map(|v| v * self.exposure_scale)
    }
}

/// The enlarger and the paper.
#[derive(Clone, Debug)]
pub struct PrintPlan {
    pub channels: usize,
    /// The filtered enlarger light, 81 bands.
    pub light: Spectrum,
    /// The paper's spectral sensitivity, `(channels, 81)` channel-major.
    pub sensitivity: Vec<f64>,
    /// The midgray exposure factor, per channel.
    pub factor: [f64; 3],
    pub print_exposure: f64,
    /// The film's spectral density at midgray, and at midgray times the
    /// camera exposure (when the print exposure compensates it).
    pub midgray: Spectrum,
    pub midgray_compensated: Option<Spectrum>,
    pub normalize_print_exposure: bool,
    /// The paper's curves after the chemistry morph, on its log exposure.
    pub curves: Vec<Curve>,
}

impl PrintPlan {
    /// Sets the enlarger light and the midgray exposure factor that
    /// follows from it (`_compute_exposure_factor_midgray`).
    pub fn relight(&mut self, light: Spectrum) {
        self.light = light;
        let np = self.channels;
        let mid = midgray_factor(&self.midgray, &light, &self.sensitivity, np);
        let factor = match (&self.midgray_compensated, self.normalize_print_exposure) {
            (Some(comp), false) => midgray_factor(comp, &light, &self.sensitivity, np) / mid,
            (Some(comp), true) => midgray_factor(comp, &light, &self.sensitivity, np),
            (None, true) => mid,
            (None, false) => 1.0,
        };
        self.factor = [factor; 3];
    }
}

/// The light through the scanned film or print, to output RGB.
#[derive(Clone, Debug)]
pub struct ScanPlan {
    pub channels: usize,
    /// Dye spectral densities, `(channels, 81)` channel-major.
    pub channel_density: Vec<f64>,
    /// Base density, 81 bands.
    pub base_density: Spectrum,
    /// Viewing light times the CMFS over its Y, `(3, 81)` channel-major.
    pub light_cmfs: Vec<f64>,
    /// XYZ (viewing white) to linear output RGB, adapted with CAT02.
    pub xyz_to_rgb: M3,
}

/// Halation and scatter in µm; pixels come from the pitch at render time.
#[derive(Clone, Debug)]
pub struct HalationPlan {
    pub scatter_amount: f64,
    pub scatter_core_um: [f64; 3],
    pub scatter_tail_um: [f64; 3],
    pub scatter_tail_weight: [f64; 3],
    pub strength: [f64; 3],
    pub first_sigma_um: [f64; 3],
    /// Normalised bounce weights.
    pub bounce_weights: Vec<f64>,
    pub renormalize: bool,
}

impl HalationPlan {
    fn new(h: &Halation) -> Result<Option<HalationPlan>> {
        if !h.active {
            return Ok(None);
        }
        let all = [
            h.scatter_amount,
            h.scatter_spatial_scale,
            h.halation_amount,
            h.halation_spatial_scale,
            h.halation_bounce_decay,
        ]
        .into_iter()
        .chain(h.scatter_core_um)
        .chain(h.scatter_tail_um)
        .chain(h.scatter_tail_weight)
        .chain(h.halation_strength)
        .chain(h.halation_first_sigma_um);
        if all.into_iter().any(|v| !v.is_finite()) || h.halation_n_bounces > 64 {
            return Err(Error::parameter(
                "halation settings must be finite, at most 64 bounces",
            ));
        }
        let decay: Vec<f64> = (0..h.halation_n_bounces)
            .map(|k| h.halation_bounce_decay.powi(k as i32))
            .collect();
        let sum: f64 = decay.iter().sum();
        Ok(Some(HalationPlan {
            scatter_amount: h.scatter_amount,
            scatter_core_um: h.scatter_core_um.map(|v| v * h.scatter_spatial_scale),
            scatter_tail_um: h.scatter_tail_um.map(|v| v * h.scatter_spatial_scale),
            scatter_tail_weight: h.scatter_tail_weight,
            strength: h.halation_strength.map(|v| v * h.halation_amount),
            first_sigma_um: h
                .halation_first_sigma_um
                .map(|v| v * h.halation_spatial_scale),
            bounce_weights: decay.iter().map(|d| d / sum).collect(),
            renormalize: h.halation_renormalize,
        }))
    }

    /// Does the scatter run (`s_amount > 0` and some width > 0)?
    pub fn scatters(&self, channels: usize) -> bool {
        self.scatter_amount > 0.0
            && (0..channels).any(|c| self.scatter_core_um[c] > 0.0 || self.scatter_tail_um[c] > 0.0)
    }

    /// Do the bounces run?
    pub fn bounces(&self, channels: usize) -> bool {
        !self.bounce_weights.is_empty()
            && (0..channels).any(|c| self.strength[c] > 0.0)
            && (0..channels).any(|c| self.first_sigma_um[c] > 0.0)
    }

    fn reach(&self, channels: usize, pitch: f64) -> usize {
        let mut r = 0;
        if self.scatters(channels) {
            r += (0..channels)
                .map(|c| {
                    spatial::reach((self.scatter_core_um[c] / pitch).max(1e-6)).max(
                        spatial::exponential_reach((self.scatter_tail_um[c] / pitch).max(1e-6)),
                    )
                })
                .max()
                .unwrap_or(0);
        }
        if self.bounces(channels) {
            let k = self.bounce_weights.len() as f64;
            r += (0..channels)
                .map(|c| spatial::reach((self.first_sigma_um[c] / pitch * k.sqrt()).max(1e-6)))
                .max()
                .unwrap_or(0);
        }
        r
    }
}

/// All the per-look data, and the model's per-pixel steps.
#[derive(Clone, Debug)]
pub struct Plan {
    /// Film dye channels (3 colour, 1 B&W).
    pub film_channels: usize,
    pub expose: ExposePlan,
    pub(crate) camera_diffusion: Option<Diffusion>,
    pub halation: Option<HalationPlan>,
    /// The film's normalised curves (`density - nanmin`), on its log exposure.
    pub film_curves: Vec<Curve>,
    /// The film's dye spectral densities, `(channels, 81)` channel-major.
    pub film_channel_density: Vec<f64>,
    /// The film's base density, 81 bands.
    pub film_base_density: Spectrum,
    pub couplers: Option<CouplerPlan>,
    pub grain: Option<GrainPlan>,
    pub print: Option<PrintPlan>,
    pub scan: ScanPlan,
    pub output_gamut: Option<OklchCompressor>,
    /// Scanner unsharp mask `(sigma px, amount)`, when on.
    pub unsharp: Option<(f64, f64)>,
    pub encoding: Encoding,
    /// For the sRGB encoding: colour-science's `RGB_to_RGB` from the output
    /// space to itself, `from_xyz · to_xyz`. Its published matrices are not
    /// exact inverses, so this is 1e-5 off the identity, and Python applies
    /// it before the transfer curve.
    pub encode_matrix: M3,
}

fn sensitivity(p: &Profile) -> Vec<f64> {
    p.log_sensitivity
        .data
        .iter()
        .map(|&v| {
            let s = 10f64.powf(v);
            if s.is_nan() { 0.0 } else { s.min(f64::MAX) }
        })
        .collect()
}

/// `(81, channels)` row-major to `(channels, 81)` channel-major.
fn channel_major(m: &[f64], channels: usize) -> Vec<f64> {
    (0..channels)
        .flat_map(|c| (0..WL).map(move |i| m[i * channels + c]))
        .collect()
}

/// `10^-d` for every band (`density_to_light` without the light); NaN
/// gives 0.
#[inline]
fn transmittance(d: &mut [f64; WL]) {
    for v in d.iter_mut() {
        let t = crate::fastmath::exp(-*v * std::f64::consts::LN_10);
        *v = if t.is_nan() { 0.0 } else { t };
    }
}

/// A dot product with four partial sums (vectorises).
#[inline]
fn dot(a: &[f64], b: &[f64]) -> f64 {
    let mut s = [0.0f64; 4];
    let (ca, cb) = (a.chunks_exact(4), b.chunks_exact(4));
    let tail: f64 = ca
        .remainder()
        .iter()
        .zip(cb.remainder())
        .map(|(x, y)| x * y)
        .sum();
    for (x, y) in ca.zip(cb) {
        for k in 0..4 {
            s[k] += x[k] * y[k];
        }
    }
    (s[0] + s[1]) + (s[2] + s[3]) + tail
}

/// The spectral density `base + Σ density_c · dye_c` (dyes channel-major).
#[inline]
fn spectral_density(base: &Spectrum, dyes: &[f64], density: &[f64]) -> [f64; WL] {
    let mut d = *base;
    for (c, &k) in density.iter().enumerate() {
        for (v, &dye) in d.iter_mut().zip(&dyes[c * WL..(c + 1) * WL]) {
            *v += k * dye;
        }
    }
    d
}

fn normalized(total: &Matrix) -> Matrix {
    let mut out = total.clone();
    for c in 0..total.cols {
        let min = total
            .col(c)
            .into_iter()
            .filter(|v| !v.is_nan())
            .fold(f64::INFINITY, f64::min);
        for r in 0..total.rows {
            out.set(r, c, total.at(r, c) - min);
        }
    }
    out
}

fn base(p: &Profile) -> Spectrum {
    std::array::from_fn(|i| p.base_density.at(i, 0))
}

fn curves_of(m: &Matrix, x: &[f64]) -> Vec<Curve> {
    (0..m.cols)
        .map(|c| Curve::new(x.to_vec(), m.col(c)))
        .collect()
}

/// `exposure_factor`: 1 / the geometric mean of the paper's raw exposure
/// to a film density spectrum.
fn midgray_factor(density: &Spectrum, light: &Spectrum, sens: &[f64], channels: usize) -> f64 {
    let mut raw = [0.0; MAX_CHANNELS];
    for i in 0..WL {
        let mut t = (-density[i] * std::f64::consts::LN_10).exp() * light[i];
        if t.is_nan() {
            t = 0.0;
        }
        for (c, r) in raw.iter_mut().enumerate().take(channels) {
            *r += t * sens[c * WL + i];
        }
    }
    let mean_log = raw[..channels]
        .iter()
        .map(|r| r.max(1e-10).ln())
        .sum::<f64>()
        / channels as f64;
    1.0 / mean_log.exp()
}

fn scan_plan(p: &Profile, output: ColourSpace, filters: &EnlargerFilters) -> Result<ScanPlan> {
    let light = spectral::illuminant(&p.info.viewing_illuminant, filters)?;
    let norm: f64 = (0..WL).map(|i| light[i] * cmfs(i, 1)).sum();
    let light_cmfs = (0..3)
        .flat_map(|c| (0..WL).map(move |i| light[i] * cmfs(i, c) / norm))
        .collect();
    let cat = colour::von_kries(spectral::spectrum_xy(&light), output.white(), &CAT02);
    Ok(ScanPlan {
        channels: p.channels(),
        channel_density: channel_major(&p.channel_density.data, p.channels()),
        base_density: base(p),
        light_cmfs,
        xyz_to_rgb: colour::mul(&output.from_xyz(), &cat),
    })
}

impl Look {
    /// Builds the plan. `filters` holds the measured filter curves the
    /// light sources need (KG3 for the default `TH-KG3` enlarger).
    pub fn plan(&self, table: &SpectralTable, filters: &EnlargerFilters) -> Result<Plan> {
        let film = self
            .film
            .select_development_time(self.film_chemistry.development_time);
        let Curves { total, layers } = morphed_curves(&film, &self.film_chemistry)?;
        let nf = film.channels();
        if total.cols != nf || nf > MAX_CHANNELS || layers.iter().any(|l| l.cols != nf) {
            return Err(Error::data(
                "profile",
                "the film needs one density curve per channel",
            ));
        }
        let positive = film.is_positive();
        let le = &film.log_exposure;
        let norm = normalized(&total);
        if !self.exposure_ev.is_finite() {
            return Err(Error::parameter("exposure_ev must be finite"));
        }

        // The spectral table relit by the film's reference light.
        let sens = sensitivity(&film);
        let e_ref = spectral::illuminant(&film.info.reference_illuminant, filters)?;
        let scene_xy =
            spectral::spectrum_xy(&spectral::illuminant(&table.scene_illuminant, filters)?);
        let l = table.size;
        let weights: Vec<f64> = (0..WL)
            .flat_map(|w| (0..nf).map(move |c| (w, c)))
            .map(|(w, c)| e_ref[w] * sens[w * nf + c])
            .collect();
        let relight = |spectrum: &[f64], out: &mut [f64]| {
            out.fill(0.0);
            for (w, s) in spectrum.iter().enumerate() {
                for (c, o) in out.iter_mut().enumerate() {
                    *o += s * weights[w * nf + c];
                }
            }
        };
        let mut lut = vec![0.0; l * l * nf];
        lut.par_chunks_mut(nf * l.max(1))
            .zip(table.spectra.par_chunks(WL * l.max(1)))
            .for_each(|(out, spectra)| {
                for (o, s) in out.chunks_exact_mut(nf).zip(spectra.chunks_exact(WL)) {
                    relight(s, o);
                }
            });
        let tx = scene_xy[0];
        let white_tc = [
            ((1.0 - tx) * (1.0 - tx)).clamp(0.0, 1.0),
            (scene_xy[1] / (1.0 - tx).max(1e-10)).clamp(0.0, 1.0),
        ];
        let mut neutral_spectrum = vec![0.0; WL];
        cubic_lut_2d(
            &table.spectra,
            l,
            WL,
            white_tc[0],
            white_tc[1],
            &mut neutral_spectrum,
        );
        let mut neutral = vec![0.0; nf];
        relight(&neutral_spectrum, &mut neutral);
        for cell in lut.chunks_mut(nf) {
            for (v, n) in cell.iter_mut().zip(&neutral) {
                *v /= n;
            }
        }
        if let Some(spec) = &self.input_gamut {
            spec.validate()?;
            lut = remap_tc_lut(&lut, l, nf, scene_xy, spec);
        }
        let to_scene = |space: ColourSpace| {
            colour::mul(
                &colour::von_kries(space.white(), scene_xy, &CAT16),
                &space.to_xyz(),
            )
        };
        let expose = ExposePlan {
            rgb_to_xyz: to_scene(self.input_space),
            lut,
            lut_size: l,
            channels: nf,
            exposure_scale: 2f64.powf(self.exposure_ev),
        };

        let couplers = if self.couplers.active {
            Some(CouplerPlan::new(
                &self.couplers,
                &norm,
                le,
                positive,
                Some(&film),
            )?)
        } else {
            None
        };
        let grain = if self.grain.active {
            Some(GrainPlan::new(&self.grain, &norm, &layers, positive)?)
        } else {
            None
        };

        let film_cd: Vec<f64> = film.channel_density.data.clone();
        let film_base = base(&film);
        let film_density_spectrum = |d: [f64; 3]| -> Spectrum {
            std::array::from_fn(|i| {
                film_base[i] + (0..nf).map(|c| d[c] * film_cd[i * nf + c]).sum::<f64>()
            })
        };

        let (print, scanned) = match &self.output {
            Output::Print(paper) => {
                let paper = paper.select_development_time(self.print_chemistry.development_time);
                let np = paper.channels();
                let print_curves = morphed_curves(&paper, &self.print_chemistry)?.total;
                if print_curves.cols != np || np > MAX_CHANNELS {
                    return Err(Error::data(
                        "profile",
                        "the paper needs one density curve per channel",
                    ));
                }
                let psens = sensitivity(&paper);
                let light = enlarger_light(&self.enlarger, filters)?;
                // Midgray balance: sRGB 0.184 through the same table, developed
                // on the film's (un-normalised) curves.
                let total_curves = curves_of(&total, le);
                let srgb_to_scene = to_scene(ColourSpace::Srgb);
                let midgray_density = |rgb: f64| -> Spectrum {
                    let raw = expose.rgb_to_raw_with(&srgb_to_scene, [rgb; 3]);
                    let d: [f64; 3] = std::array::from_fn(|c| {
                        if c < nf {
                            total_curves[c].eval((raw[c] + 1e-10).log10())
                        } else {
                            0.0
                        }
                    });
                    film_density_spectrum(d)
                };
                let e = &self.enlarger;
                if !(e.print_exposure.is_finite() && e.print_exposure >= 0.0) {
                    return Err(Error::parameter("print_exposure must be zero or more"));
                }
                let mut print = PrintPlan {
                    channels: np,
                    light,
                    sensitivity: channel_major(&psens, np),
                    factor: [1.0; 3],
                    print_exposure: e.print_exposure,
                    midgray: midgray_density(0.184),
                    midgray_compensated: e
                        .print_exposure_compensation
                        .then(|| midgray_density(0.184 * 2f64.powf(self.exposure_ev))),
                    normalize_print_exposure: e.normalize_print_exposure,
                    curves: curves_of(&print_curves, &paper.log_exposure),
                };
                print.relight(light);
                (Some(print), paper)
            }
            Output::Scan => (None, film.clone()),
        };
        let mut scan = scan_plan(&scanned, self.output_space, filters)?;
        let gain = self.scanner.view_gain;
        if !(gain.is_finite() && gain > 0.0) {
            return Err(Error::parameter(
                "the scanner's view gain must be finite and above zero",
            ));
        }
        for row in &mut scan.xyz_to_rgb {
            for v in row {
                *v *= gain;
            }
        }
        let output_gamut = match &self.output_gamut {
            Some(spec) => {
                spec.validate()?;
                Some(OklchCompressor::new(self.output_space, spec))
            }
            None => None,
        };
        let (us, ua) = self.scanner.unsharp_mask;
        if !(us.is_finite() && ua.is_finite()) {
            return Err(Error::parameter(
                "the scanner's unsharp mask must be finite",
            ));
        }
        Ok(Plan {
            film_channels: nf,
            expose,
            camera_diffusion: Diffusion::new(self.camera_diffusion_strength)?,
            halation: HalationPlan::new(&self.halation)?,
            film_curves: curves_of(&norm, le),
            film_channel_density: channel_major(&film_cd, nf),
            film_base_density: film_base,
            couplers,
            grain,
            print,
            scan,
            output_gamut,
            unsharp: (us > 0.0 && ua > 0.0).then_some((us, ua)),
            encoding: self.encoding,
            encode_matrix: colour::mul(&self.output_space.from_xyz(), &self.output_space.to_xyz()),
        })
    }
}

impl Plan {
    /// Makes renders at a pitch coarser than `export_pitch_um` (previews)
    /// scale their grain so its strength matches the export shrunk to the
    /// preview's size; `None` turns it off. Grain is defined per pixel of
    /// film, but its blurs and the sharpening are in pixels, so a render at
    /// a coarse pitch is otherwise smoother than the shrunk export.
    pub fn match_preview_grain(&mut self, export_pitch_um: Option<f64>) {
        if let Some(g) = &mut self.grain {
            g.export_pitch_um = export_pitch_um;
        }
    }

    /// The factor each film channel's grain is scaled by at this pitch (see
    /// [`Plan::match_preview_grain`]): 1 without an export pitch or at or
    /// below it.
    pub fn preview_grain_gain(&self, pixel_pitch_um: f64) -> Vec<f64> {
        let ones = vec![1.0; self.film_channels];
        let Some(g) = &self.grain else { return ones };
        let Some(export) = g.export_pitch_um else {
            return ones;
        };
        if !(export > 0.0 && pixel_pitch_um > export) {
            return ones;
        }
        let sharpen: Vec<(f64, f64)> = self.unsharp.into_iter().collect();
        (0..self.film_channels.min(g.channels))
            .map(|c| {
                let shrunk = g.noise_variance(c, export, &sharpen, pixel_pitch_um / export);
                let preview = g.noise_variance(c, pixel_pitch_um, &sharpen, 1.0);
                if shrunk > 0.0 && preview > 0.0 {
                    (shrunk / preview).sqrt()
                } else {
                    1.0
                }
            })
            .collect()
    }
}

/// The enlarger's filtered light (`enlarger_filtered_illuminant`).
pub fn enlarger_light(e: &Enlarger, filters: &EnlargerFilters) -> Result<Spectrum> {
    let source = spectral::illuminant(&e.illuminant, filters)?;
    let [c, m, y] = e.neutral_filters;
    let cc = [c, m + e.m_filter_shift, y + e.y_filter_shift];
    if cc.iter().any(|v| !v.is_finite()) {
        return Err(Error::parameter("enlarger filters must be finite"));
    }
    Ok(spectral::color_enlarger(
        &source,
        cc,
        &spectral::dichroics(filters),
    ))
}

/// `pixel_size_um`: spektrafilm spreads the film format's long side over the
/// image's long side.
pub fn pixel_pitch_um(width: usize, height: usize, film_format_mm: f64) -> f64 {
    film_format_mm * 1000.0 / width.max(height) as f64
}

impl Plan {
    /// `log10(max(raw, 0) + 1e-10)`.
    #[inline]
    pub fn log_raw(&self, raw: [f64; 3]) -> [f64; 3] {
        raw.map(|v| (v.max(0.0) + 1e-10).log10())
    }

    /// Development, first half: the density on the film's curves, and the
    /// coupler correction that the spread step blurs (zero without
    /// couplers).
    #[inline]
    pub fn develop_start(&self, log_raw: [f64; 3]) -> ([f64; 3], [f64; 3]) {
        let mut d = [0.0; 3];
        for (c, v) in d.iter_mut().enumerate().take(self.film_channels) {
            *v = self.film_curves[c].eval(log_raw[c]);
        }
        match &self.couplers {
            Some(cp) => (d, cp.correction(d)),
            None => (d, [0.0; 3]),
        }
    }

    /// Development, second half: the density with the spread coupler
    /// correction.
    #[inline]
    pub fn develop_finish(
        &self,
        log_raw: [f64; 3],
        density: [f64; 3],
        spread: [f64; 3],
    ) -> [f64; 3] {
        match &self.couplers {
            Some(cp) => cp.develop(log_raw, spread),
            None => density,
        }
    }

    /// The developed film's spectral density (base included) where every
    /// layer has log exposure `log_e`: a large even neutral patch, so the
    /// couplers' spread is their own correction. `None` for a B&W film.
    /// A dye or base value the profile leaves unknown (NaN) adds no
    /// density, as in [`crate::couplers::status_a_crosstalk`], so a
    /// densitometer reading over the band sees the rest of the film.
    pub fn neutral_density(&self, log_e: f64) -> Option<[f64; WL]> {
        if self.film_channels != 3 {
            return None;
        }
        let log_raw = [log_e; 3];
        let (density, correction) = self.develop_start(log_raw);
        let film = self.develop_finish(log_raw, density, correction);
        let finite = |v: f64| if v.is_finite() { v } else { 0.0 };
        Some(std::array::from_fn(|w| {
            finite(self.film_base_density[w])
                + (0..3)
                    .map(|c| film[c] * finite(self.film_channel_density[c * WL + w]))
                    .sum::<f64>()
        }))
    }

    /// [`Plan::neutral_density`] read in Status A (red, green, blue).
    pub fn neutral_status_a(&self, log_e: f64) -> Option<[f64; 3]> {
        self.neutral_density(log_e)
            .map(|d| crate::couplers::status_a(&d))
    }

    /// [`Plan::neutral_density`] read as ISO visual density
    /// ([`crate::couplers::iso_visual`]).
    pub fn neutral_visual(&self, log_e: f64) -> Option<f64> {
        self.neutral_density(log_e)
            .map(|d| crate::couplers::iso_visual(&d))
    }

    /// Print (if any) and scan one film density to linear output RGB, with
    /// the output gamut compression.
    #[inline]
    pub fn print_and_scan(&self, film: [f64; 3]) -> [f64; 3] {
        let nf = self.film_channels;
        let scanned = match &self.print {
            Some(pp) => {
                let np = pp.channels;
                let mut t = spectral_density(
                    &self.film_base_density,
                    &self.film_channel_density,
                    &film[..nf],
                );
                transmittance(&mut t);
                for (v, l) in t.iter_mut().zip(&pp.light) {
                    *v *= l;
                }
                let mut out = [0.0; 3];
                for (c, o) in out.iter_mut().enumerate().take(np) {
                    let raw = dot(&t, &pp.sensitivity[c * WL..(c + 1) * WL]);
                    // Python's `10 ** log10(max(raw, 0) + 1e-10)`, without the
                    // round trip (it only adds rounding).
                    let exposed = ((raw * pp.factor[c]).max(0.0) + 1e-10) * pp.print_exposure;
                    *o = pp.curves[c].eval((exposed.max(0.0) + 1e-10).log10());
                }
                out
            }
            None => film,
        };
        let s = &self.scan;
        let mut t = spectral_density(&s.base_density, &s.channel_density, &scanned[..s.channels]);
        transmittance(&mut t);
        let xyz: [f64; 3] =
            std::array::from_fn(|k| dot(&t, &s.light_cmfs[k * WL..(k + 1) * WL]).max(0.0) + 1e-10);
        let rgb = colour::apply(&s.xyz_to_rgb, xyz);
        match &self.output_gamut {
            Some(g) => g.compress(rgb),
            None => rgb,
        }
    }

    /// The output encoding of one linear colour.
    #[inline]
    pub fn encode(&self, rgb: [f64; 3]) -> [f64; 3] {
        match self.encoding {
            Encoding::Linear => rgb,
            Encoding::Srgb => colour::apply(&self.encode_matrix, rgb).map(colour::srgb_encode),
        }
    }

    /// The whole model for one pixel, valid when no spatial effect and no
    /// grain is on ([`Plan::is_per_pixel`]).
    #[inline]
    pub fn pixel(&self, rgb: [f64; 3]) -> [f64; 3] {
        let log_raw = self.log_raw(self.expose.expose(rgb));
        let (d, correction) = self.develop_start(log_raw);
        let film = self.develop_finish(log_raw, d, correction);
        self.encode(self.print_and_scan(film))
    }

    /// True when every step is per pixel (no halation, coupler spread,
    /// grain or sharpening), so [`Plan::pixel`] is the whole model.
    /// The plan without its spatial and random steps (diffusion, halation
    /// and scatter, the couplers' spread, grain and sharpening): the colour
    /// model alone, which renders pixel by pixel.
    pub fn without_spatial_effects(mut self) -> Plan {
        self.camera_diffusion = None;
        self.halation = None;
        if let Some(couplers) = &mut self.couplers {
            couplers.diffusion = None;
        }
        self.grain = None;
        self.unsharp = None;
        self
    }

    pub fn is_per_pixel(&self) -> bool {
        let halation = self
            .halation
            .as_ref()
            .is_some_and(|h| h.scatters(self.film_channels) || h.bounces(self.film_channels));
        let spread = self
            .couplers
            .as_ref()
            .is_some_and(|c| c.diffusion.is_some());
        self.camera_diffusion.is_none()
            && !halation
            && !spread
            && self.grain.is_none()
            && self.unsharp.is_none()
    }

    /// How far, in pixels, each spatial step reads at this pixel pitch, in
    /// pipeline order: camera diffusion and halation, coupler spread, grain,
    /// scanner sharpening.
    pub fn reaches(&self, pixel_pitch_um: f64) -> [usize; 4] {
        let [couplers, grain, unsharp] = self.later_reaches(pixel_pitch_um);
        [
            self.halation_reach(pixel_pitch_um)
                .saturating_add(self.diffusion_reach(pixel_pitch_um)),
            couplers,
            grain,
            unsharp,
        ]
    }

    /// The reaches of the couplers' spread, grain and sharpening.
    fn later_reaches(&self, pixel_pitch_um: f64) -> [usize; 3] {
        let couplers =
            self.couplers
                .as_ref()
                .and_then(|c| c.diffusion)
                .map_or(0, |(size, tail, _)| {
                    spatial::reach(size / pixel_pitch_um)
                        .max(spatial::exponential_reach(tail / pixel_pitch_um))
                });
        [
            couplers,
            self.grain.as_ref().map_or(0, |g| g.reach(pixel_pitch_um)),
            self.unsharp.map_or(0, |(s, _)| spatial::reach(s)),
        ]
    }

    pub(crate) fn halation_reach(&self, pitch: f64) -> usize {
        self.halation
            .as_ref()
            .map_or(0, |h| h.reach(self.film_channels, pitch))
    }

    /// How far camera diffusion reads past what the later steps read. A
    /// region's own pixels need its whole reach, but the steps after it
    /// (halation, the couplers' spread, grain, sharpening) already need a
    /// wide margin, and the far end of each of their reaches weighs too
    /// little for the far end of diffusion's to show: half of it there
    /// keeps a region within ΔE00 0.03 of the whole frame, even next to
    /// lights 400 times white (#336).
    pub(crate) fn diffusion_reach(&self, pitch: f64) -> usize {
        self.camera_diffusion.as_ref().map_or(0, |_| {
            let reach = Diffusion::reach(pitch);
            let later = self
                .later_reaches(pitch)
                .into_iter()
                .fold(self.halation_reach(pitch), usize::saturating_add);
            reach.saturating_sub(later).max(reach.div_ceil(2))
        })
    }

    /// The margin, in pixels, a region needs on each side for its pixels to
    /// match the whole frame: the sum of [`Plan::reaches`].
    pub fn margin(&self, pixel_pitch_um: f64) -> usize {
        self.reaches(pixel_pitch_um)
            .into_iter()
            .fold(0, usize::saturating_add)
    }
}
