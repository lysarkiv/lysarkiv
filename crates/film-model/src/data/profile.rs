// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! spektrafilm profiles (`data/profiles/*.json`), checked as
//! `data/profiles_loader.py` does, and stricter: unknown fields are refused.

use super::{
    NdArray, WAVELENGTHS, check_name, check_size, json_array, json_number, limits, wavelength,
};
use crate::error::{Error, Result};
use serde_json::{Map, Value};

const WHAT: &str = "profile";

/// A row-major matrix of `f64`, flat so it uploads as-is.
#[derive(Clone, Debug, PartialEq)]
pub struct Matrix {
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<f64>,
}

impl Matrix {
    /// A matrix of zeros.
    pub fn zeros(rows: usize, cols: usize) -> Matrix {
        Matrix {
            rows,
            cols,
            data: vec![0.0; rows * cols],
        }
    }

    /// The element at `(r, c)`.
    #[inline]
    pub fn at(&self, r: usize, c: usize) -> f64 {
        self.data[r * self.cols + c]
    }

    /// Sets the element at `(r, c)`.
    #[inline]
    pub fn set(&mut self, r: usize, c: usize, v: f64) {
        self.data[r * self.cols + c] = v;
    }

    /// Column `c`, copied.
    pub fn col(&self, c: usize) -> Vec<f64> {
        (0..self.rows).map(|r| self.at(r, c)).collect()
    }

    /// Row `r`.
    pub fn row(&self, r: usize) -> &[f64] {
        &self.data[r * self.cols..(r + 1) * self.cols]
    }

    fn from_nd(a: NdArray) -> Matrix {
        match a.shape.as_slice() {
            [n] => Matrix {
                rows: *n,
                cols: 1,
                data: a.data,
            },
            [r, c] => Matrix {
                rows: *r,
                cols: *c,
                data: a.data,
            },
            _ => Matrix {
                rows: 0,
                cols: 0,
                data: Vec::new(),
            },
        }
    }
}

/// Negative or positive (reversal) material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Polarity {
    Negative,
    Positive,
}

/// Film or paper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Film,
    Paper,
}

/// Camera film or print material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Filming,
    Printing,
}

/// Still or motion-picture stock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StockUse {
    Still,
    Cine,
}

/// How well the film's backing stops halation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Antihalation {
    Strong,
    Weak,
    No,
}

/// Colour (three dye layers) or black and white (one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelModel {
    Colour,
    Bw,
}

/// The shape of each sub-layer's characteristic curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveShape {
    /// Normal CDFs (`norm_cdfs`), every upstream profile.
    NormCdfs,
    /// Septic smoothstep CDFs with an optional skew (`sept_norm_cdfs`).
    SeptNormCdfs,
}

/// The parametric density-curve model: per row (channel, or development time
/// in a B&W family) and sub-layer, a centre, an amplitude and a width.
#[derive(Clone, Debug, PartialEq)]
pub struct CurveModel {
    pub shape: CurveShape,
    pub centers: Matrix,
    pub amplitudes: Matrix,
    pub sigmas: Matrix,
    pub alphas: Option<Matrix>,
}

impl CurveModel {
    /// Sub-layers per channel.
    pub fn layers(&self) -> usize {
        self.centers.cols
    }
}

/// The descriptive part of a profile (`info`).
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileInfo {
    pub stock: String,
    pub name: String,
    pub polarity: Polarity,
    pub support: Support,
    pub stage: Stage,
    pub stock_use: StockUse,
    pub antihalation: Antihalation,
    pub target_print: Option<String>,
    pub channel_model: ChannelModel,
    pub densitometer: String,
    pub reference_illuminant: String,
    pub viewing_illuminant: String,
}

/// A film or paper profile.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub info: ProfileInfo,
    /// log10 spectral sensitivity, (81, channels); NaN where unknown.
    pub log_sensitivity: Matrix,
    /// Spectral density of each dye at unit density, (81, channels).
    pub channel_density: Matrix,
    /// Base (and fog) density, (81, 1), or (81, times) for a B&W family.
    pub base_density: Matrix,
    /// The log-exposure axis the curves are sampled on.
    pub log_exposure: Vec<f64>,
    /// The density-curve model the runtime evaluates.
    pub model: CurveModel,
    /// Development times of a B&W family (minutes), one per model row.
    pub development_time: Option<Vec<f64>>,
    /// The development time to use when none is asked for (a field added by
    /// Negs's converted profiles; Python spektrafilm ignores it).
    pub default_development_time: Option<f64>,
}

const TOP_KEYS: &[&str] = &["metadata", "info", "data"];
const METADATA_KEYS: &[&str] = &[
    "version",
    "copyright",
    "created",
    "license",
    "citation",
    "datasource",
    // Negs's converted profiles.
    "approximate",
    "estimated_development_times",
    "manufacturer_data",
];
const INFO_KEYS: &[&str] = &[
    "stock",
    "name",
    "type",
    "support",
    "stage",
    "use",
    "antihalation",
    "target_print",
    "channel_model",
    "densitometer",
    "log_sensitivity_density_over_min",
    "reference_illuminant",
    "viewing_illuminant",
    // Legacy keys the Python loader drops.
    "fitted_cmy_midscale_neutral_density",
    "log_exposure_midscale_neutral",
];
const DATA_KEYS: &[&str] = &[
    "wavelengths",
    "log_sensitivity",
    "channel_density",
    "base_density",
    "midscale_neutral_density",
    "log_exposure",
    "density_curves",
    "density_curves_layers",
    "density_curves_model",
    "development_time",
    "hanatos2025_adaptation_window_params",
    "hanatos2025_adaptation_surface_params",
    // Negs's converted profiles.
    "default_development_time",
];
const MODEL_KEYS: &[&str] = &["model_type", "centers", "amplitudes", "sigmas", "alphas"];

fn check_keys(map: &Map<String, Value>, allowed: &[&str], section: &str) -> Result<()> {
    if let Some(k) = map.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(Error::data(WHAT, format!("unknown field {section}.{k}")));
    }
    Ok(())
}

fn object<'a>(v: &'a Value, field: &str) -> Result<&'a Map<String, Value>> {
    v.as_object()
        .ok_or_else(|| Error::data(WHAT, format!("{field} must be an object")))
}

fn string(info: &Map<String, Value>, key: &str, default: &str) -> Result<String> {
    let s = match info.get(key) {
        None | Some(Value::Null) => default.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err(Error::data(WHAT, format!("info.{key} must be a string"))),
    };
    check_name(WHAT, key, &s)?;
    Ok(s)
}

fn choice<T: Copy>(
    info: &Map<String, Value>,
    key: &str,
    default: &str,
    options: &[(&str, T)],
) -> Result<T> {
    let s = string(info, key, default)?;
    options
        .iter()
        .find(|(name, _)| *name == s)
        .map(|(_, v)| *v)
        .ok_or_else(|| {
            Error::data(
                WHAT,
                format!("info.{key} = {s:?} is not one of the known values"),
            )
        })
}

fn optional_array(data: &Map<String, Value>, key: &str) -> Result<Option<NdArray>> {
    match data.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let a = json_array(WHAT, key, v)?;
            Ok((!a.data.is_empty()).then_some(a))
        }
    }
}

fn required_array(data: &Map<String, Value>, key: &str) -> Result<NdArray> {
    optional_array(data, key)?.ok_or_else(|| Error::data(WHAT, format!("missing data.{key}")))
}

fn all_finite(m: &Matrix, field: &str) -> Result<()> {
    if m.data.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(Error::data(
            WHAT,
            format!("{field} has a missing or non-finite value"),
        ))
    }
}

impl Profile {
    /// Parses and checks a profile's JSON.
    pub fn load(json: &[u8]) -> Result<Profile> {
        check_size(WHAT, json, limits::PROFILE_BYTES)?;
        let root: Value =
            serde_json::from_slice(json).map_err(|e| Error::data(WHAT, format!("JSON: {e}")))?;
        let root = object(&root, "the profile")?;
        check_keys(root, TOP_KEYS, "")?;
        if let Some(m) = root.get("metadata") {
            check_keys(object(m, "metadata")?, METADATA_KEYS, "metadata")?;
        }
        let info = object(
            root.get("info")
                .ok_or_else(|| Error::data(WHAT, "missing info"))?,
            "info",
        )?;
        check_keys(info, INFO_KEYS, "info")?;
        let data = object(
            root.get("data")
                .ok_or_else(|| Error::data(WHAT, "missing data"))?,
            "data",
        )?;
        check_keys(data, DATA_KEYS, "data")?;

        let channel_model = choice(
            info,
            "channel_model",
            "color",
            &[("color", ChannelModel::Colour), ("bw", ChannelModel::Bw)],
        )?;
        let target_print = match info.get("target_print") {
            None | Some(Value::Null) => None,
            Some(_) => Some(string(info, "target_print", "")?),
        };
        if let Some(v) = info.get("log_sensitivity_density_over_min") {
            json_number(WHAT, "info.log_sensitivity_density_over_min", v)?;
        }
        let info = ProfileInfo {
            stock: string(info, "stock", "")?,
            name: string(info, "name", "")?,
            polarity: choice(
                info,
                "type",
                "negative",
                &[
                    ("negative", Polarity::Negative),
                    ("positive", Polarity::Positive),
                ],
            )?,
            support: choice(
                info,
                "support",
                "film",
                &[("film", Support::Film), ("paper", Support::Paper)],
            )?,
            stage: choice(
                info,
                "stage",
                "filming",
                &[("filming", Stage::Filming), ("printing", Stage::Printing)],
            )?,
            stock_use: choice(
                info,
                "use",
                "still",
                &[("still", StockUse::Still), ("cine", StockUse::Cine)],
            )?,
            antihalation: choice(
                info,
                "antihalation",
                "weak",
                &[
                    ("strong", Antihalation::Strong),
                    ("weak", Antihalation::Weak),
                    ("no", Antihalation::No),
                ],
            )?,
            target_print,
            channel_model,
            densitometer: string(info, "densitometer", "status_M")?,
            reference_illuminant: string(info, "reference_illuminant", "D55")?,
            viewing_illuminant: string(info, "viewing_illuminant", "D50")?,
        };
        // The preset files keep their class defaults under this name.
        if info.stock == "defaults" {
            return Err(Error::data(WHAT, "info.stock may not be \"defaults\""));
        }
        if info.stock.is_empty() {
            return Err(Error::data(WHAT, "info.stock is missing"));
        }
        let n_ch = match channel_model {
            ChannelModel::Colour => 3,
            ChannelModel::Bw => 1,
        };

        let wavelengths = required_array(data, "wavelengths")?;
        if wavelengths.shape != [WAVELENGTHS]
            || wavelengths
                .data
                .iter()
                .enumerate()
                .any(|(i, w)| (w - wavelength(i)).abs() > 1e-6)
        {
            return Err(Error::data(
                WHAT,
                "wavelengths must be 380-780 nm in 5 nm steps",
            ));
        }
        let log_sensitivity = Matrix::from_nd(required_array(data, "log_sensitivity")?);
        let channel_density = Matrix::from_nd(required_array(data, "channel_density")?);
        for (m, field) in [
            (&log_sensitivity, "log_sensitivity"),
            (&channel_density, "channel_density"),
        ] {
            if m.rows != WAVELENGTHS || m.cols != n_ch {
                return Err(Error::data(
                    WHAT,
                    format!("{field} must be ({WAVELENGTHS}, {n_ch})"),
                ));
            }
        }
        if log_sensitivity.data.iter().any(|v| v.is_infinite()) {
            return Err(Error::data(WHAT, "log_sensitivity is infinite"));
        }
        let log_exposure = required_array(data, "log_exposure")?;
        if log_exposure.shape.len() != 1
            || log_exposure.data.len() < 2
            || log_exposure.data.len() > limits::LOG_EXPOSURE_POINTS
            || log_exposure.data.iter().any(|v| !v.is_finite())
            || log_exposure.data.windows(2).any(|w| w[1] <= w[0])
        {
            return Err(Error::data(
                WHAT,
                "log_exposure must be 2 to 4096 increasing finite values",
            ));
        }
        let n_le = log_exposure.data.len();
        let curves = required_array(data, "density_curves")?;
        if curves.shape.len() != 2 || curves.shape[0] != n_le || (n_ch == 3 && curves.shape[1] != 3)
        {
            return Err(Error::data(WHAT, "density_curves has the wrong shape"));
        }
        let n_curves = curves.shape[1];
        if n_curves == 0 || n_curves > limits::DEVELOPMENT_TIMES {
            return Err(Error::data(WHAT, "density_curves has the wrong shape"));
        }
        let base = required_array(data, "base_density")?;
        let base_density = match base.shape.as_slice() {
            [WAVELENGTHS] => Matrix::from_nd(base),
            [WAVELENGTHS, k] if n_ch == 1 && *k == n_curves => Matrix::from_nd(base),
            _ => return Err(Error::data(WHAT, "base_density has the wrong shape")),
        };
        if let Some(m) = optional_array(data, "midscale_neutral_density")?
            && m.shape != [WAVELENGTHS]
        {
            return Err(Error::data(
                WHAT,
                "midscale_neutral_density has the wrong shape",
            ));
        }
        if let Some(layers) = optional_array(data, "density_curves_layers")?
            && (layers.shape.len() != 3 || layers.shape[0] != n_le)
        {
            return Err(Error::data(
                WHAT,
                "density_curves_layers has the wrong shape",
            ));
        }
        for key in [
            "hanatos2025_adaptation_window_params",
            "hanatos2025_adaptation_surface_params",
        ] {
            optional_array(data, key)?;
        }
        let development_time = match optional_array(data, "development_time")? {
            None => None,
            Some(t) => {
                if t.shape != [n_curves] || t.data.iter().any(|v| !v.is_finite()) {
                    return Err(Error::data(
                        WHAT,
                        "development_time must have one finite value per density curve",
                    ));
                }
                Some(t.data)
            }
        };
        // Python keeps one density curve per film channel, except that a B&W
        // profile may hold one curve per development time.
        match (&development_time, n_ch) {
            (Some(_), 1) => {}
            (Some(_), _) => {
                return Err(Error::data(
                    WHAT,
                    "only a B&W profile may have development times",
                ));
            }
            (None, _) if n_curves != n_ch => {
                return Err(Error::data(
                    WHAT,
                    "density_curves needs one column per channel, or development times",
                ));
            }
            (None, _) => {}
        }
        let default_development_time = match data.get("default_development_time") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let t = json_number(WHAT, "data.default_development_time", v)?;
                if !t.is_finite() {
                    return Err(Error::data(WHAT, "default_development_time must be finite"));
                }
                Some(t)
            }
        };

        let model = object(
            data.get("density_curves_model").filter(|v| !v.is_null()).ok_or_else(|| {
                Error::data(WHAT, "missing data.density_curves_model (the runtime derives the curves from it)")
            })?,
            "data.density_curves_model",
        )?;
        check_keys(model, MODEL_KEYS, "data.density_curves_model")?;
        let shape = match model
            .get("model_type")
            .and_then(Value::as_str)
            .unwrap_or("norm_cdfs")
        {
            "norm_cdfs" => CurveShape::NormCdfs,
            "sept_norm_cdfs" => CurveShape::SeptNormCdfs,
            other => return Err(Error::data(WHAT, format!("unknown model_type {other:?}"))),
        };
        let part = |key: &str| -> Result<Option<Matrix>> {
            match model.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(v) => {
                    let a = json_array(WHAT, key, v)?;
                    if a.shape.len() != 2 {
                        return Err(Error::data(
                            WHAT,
                            format!("density_curves_model.{key} must be 2D"),
                        ));
                    }
                    Ok(Some(Matrix::from_nd(a)))
                }
            }
        };
        let need = |m: Option<Matrix>, key: &str| {
            m.ok_or_else(|| Error::data(WHAT, format!("missing density_curves_model.{key}")))
        };
        let centers = need(part("centers")?, "centers")?;
        let amplitudes = need(part("amplitudes")?, "amplitudes")?;
        let sigmas = need(part("sigmas")?, "sigmas")?;
        let alphas = part("alphas")?;
        let rows = centers.rows;
        let layers = centers.cols;
        if rows != n_curves || layers == 0 || layers > limits::LAYERS {
            return Err(Error::data(
                WHAT,
                "density_curves_model has the wrong shape",
            ));
        }
        for (m, key) in [(&amplitudes, "amplitudes"), (&sigmas, "sigmas")]
            .into_iter()
            .chain(alphas.as_ref().map(|a| (a, "alphas")))
        {
            if m.rows != rows || m.cols != layers {
                return Err(Error::data(
                    WHAT,
                    format!("density_curves_model.{key} has the wrong shape"),
                ));
            }
        }
        for (m, key) in [
            (&centers, "centers"),
            (&amplitudes, "amplitudes"),
            (&sigmas, "sigmas"),
        ] {
            all_finite(m, key)?;
        }
        if let Some(a) = &alphas {
            all_finite(a, "alphas")?;
        }
        if sigmas.data.iter().any(|s| *s <= 0.0) {
            return Err(Error::data(
                WHAT,
                "density_curves_model.sigmas must be positive",
            ));
        }

        Ok(Profile {
            info,
            log_sensitivity,
            channel_density,
            base_density,
            log_exposure: log_exposure.data,
            model: CurveModel {
                shape,
                centers,
                amplitudes,
                sigmas,
                alphas,
            },
            development_time,
            default_development_time,
        })
    }

    /// Dye channels: 3 for colour, 1 for B&W.
    pub fn channels(&self) -> usize {
        self.channel_density.cols
    }

    /// One image dye (or silver), even when several emulsions make it.
    pub fn has_monochrome_density(&self) -> bool {
        let density = &self.channel_density;
        (0..density.rows).all(|r| {
            let [first, rest @ ..] = density.row(r) else {
                return false;
            };
            rest.iter()
                .all(|v| v == first || (v.is_nan() && first.is_nan()))
        })
    }

    /// The paper for which Lysarkiv has measured enlarger settings by grade.
    pub fn has_calibrated_print_grades(&self) -> bool {
        self.info.stage == Stage::Printing
            && self.info.stock == "ilford_multigrade_fb_classic"
            && self.channels() == 3
            && self.has_monochrome_density()
    }

    /// Positive (reversal) material?
    pub fn is_positive(&self) -> bool {
        self.info.polarity == Polarity::Positive
    }

    /// `density_curves.select_development_time`: keeps the one member of a
    /// B&W development-time family nearest `requested` (or else the
    /// profile's `default_development_time`), or the middle one (rounding
    /// down) when neither is set. Profiles without a family are unchanged.
    pub fn select_development_time(&self, requested: Option<f64>) -> Profile {
        let mut p = self.clone();
        let Some(times) = &self.development_time else {
            return p;
        };
        let Some(index) =
            development_time_index(times, requested.or(self.default_development_time))
        else {
            return p;
        };
        p.development_time = Some(vec![times[index]]);
        if p.base_density.cols > 1 {
            p.base_density = Matrix {
                rows: WAVELENGTHS,
                cols: 1,
                data: self.base_density.col(index),
            };
        }
        let pick = |m: &Matrix| Matrix {
            rows: 1,
            cols: m.cols,
            data: m.row(index).to_vec(),
        };
        p.model.centers = pick(&self.model.centers);
        p.model.amplitudes = pick(&self.model.amplitudes);
        p.model.sigmas = pick(&self.model.sigmas);
        p.model.alphas = self.model.alphas.as_ref().map(pick);
        p
    }
}

/// Index of the nearest measured time, with the first curve winning ties.
/// Without a requested time, use the lower middle curve.
pub fn development_time_index(times: &[f64], requested: Option<f64>) -> Option<usize> {
    if times.is_empty() {
        return None;
    }
    Some(match requested {
        None => (times.len() - 1) / 2,
        Some(time) => {
            let mut best = 0;
            for (index, candidate) in times.iter().enumerate().skip(1) {
                if (candidate - time).abs() < (times[best] - time).abs() {
                    best = index;
                }
            }
            best
        }
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A small, made-up colour negative profile (not derived from any stock).
    /// Profiles that once loaded and then crashed the model (review of
    /// #484): the class-defaults stock name, development times on a colour
    /// film, and a B&W film with more curves than channels.
    pub(crate) fn crafted_jsons() -> Vec<(&'static str, String)> {
        let edit = |kind: &str, model: &str, f: &dyn Fn(&mut Value)| {
            let mut v: Value = serde_json::from_str(&synthetic_json(kind, model)).unwrap();
            f(&mut v);
            v.to_string()
        };
        vec![
            (
                "stock named defaults",
                edit("negative", "color", &|v| {
                    v["info"]["stock"] = "defaults".into()
                }),
            ),
            (
                "colour film with development times",
                edit("negative", "color", &|v| {
                    v["data"]["development_time"] = serde_json::json!([5.0, 6.0, 7.0])
                }),
            ),
            (
                "B&W film with four curves",
                edit("negative", "bw", &|v| {
                    for row in v["data"]["density_curves"].as_array_mut().unwrap() {
                        let x = row[0].clone();
                        *row = serde_json::json!([x, x, x, x]);
                    }
                }),
            ),
        ]
    }

    #[test]
    fn refuses_profiles_that_break_the_channel_rules() {
        let reasons = [
            "\"defaults\"",
            "development times",
            "one column per channel",
        ];
        for ((name, json), reason) in crafted_jsons().into_iter().zip(reasons) {
            let e = Profile::load(json.as_bytes()).expect_err(name).to_string();
            assert!(e.contains(reason), "{name}: {e}");
        }
    }

    pub(crate) fn synthetic_json(kind: &str, channel_model: &str) -> String {
        let n_ch = if channel_model == "bw" { 1 } else { 3 };
        let wl: Vec<f64> = (0..WAVELENGTHS).map(wavelength).collect();
        let bands = |f: &dyn Fn(usize, usize) -> f64| -> Vec<Vec<f64>> {
            (0..WAVELENGTHS)
                .map(|i| (0..n_ch).map(|c| f(i, c)).collect())
                .collect()
        };
        let peaks = [610.0, 540.0, 450.0];
        let log_sens = bands(&|i, c| {
            -((wavelength(i) - peaks[c]) / 40.0).powi(2) * 0.5 / std::f64::consts::LN_10
        });
        let dens =
            bands(&|i, c| (-((wavelength(i) - [650.0, 550.0, 440.0][c]) / 50.0).powi(2)).exp());
        let le: Vec<f64> = (0..64).map(|i| -3.0 + 7.0 * i as f64 / 63.0).collect();
        let rows = n_ch;
        let model = |v: [f64; 3]| -> Vec<Vec<f64>> { (0..rows).map(|_| v.to_vec()).collect() };
        let sign = if kind == "positive" { -1.0 } else { 1.0 };
        let curves: Vec<Vec<f64>> = le
            .iter()
            .map(|x| {
                (0..rows)
                    .map(|_| {
                        [(-0.5, 0.8, 0.4), (0.4, 0.7, 0.5), (1.3, 0.6, 0.6)]
                            .iter()
                            .map(|(c, a, s)| a * crate::curves::norm_cdf(sign * (x - c) / s))
                            .sum::<f64>()
                    })
                    .collect()
            })
            .collect();
        serde_json::json!({
            "info": {"stock": "synthetic", "name": "Synthetic", "type": kind, "support": "film", "stage": "filming",
                     "use": "still", "antihalation": "weak", "channel_model": channel_model,
                     "reference_illuminant": "D55", "viewing_illuminant": "D50"},
            "data": {"wavelengths": wl, "log_sensitivity": log_sens, "channel_density": dens,
                     "base_density": vec![0.05; WAVELENGTHS], "log_exposure": le, "density_curves": curves,
                     "density_curves_model": {"model_type": "norm_cdfs", "centers": model([-0.5, 0.4, 1.3]),
                       "amplitudes": model([0.8, 0.7, 0.6]), "sigmas": model([0.4, 0.5, 0.6]), "alphas": null}}
        })
        .to_string()
    }

    #[test]
    fn loads_a_synthetic_profile() {
        let p = Profile::load(synthetic_json("negative", "color").as_bytes()).unwrap();
        assert_eq!(p.channels(), 3);
        assert_eq!(p.model.layers(), 3);
        let bw = Profile::load(synthetic_json("positive", "bw").as_bytes()).unwrap();
        assert_eq!(bw.channels(), 1);
        assert!(bw.is_positive());
    }

    #[test]
    fn refuses_unknown_fields_and_bad_shapes() {
        let mut v: Value = serde_json::from_str(&synthetic_json("negative", "color")).unwrap();
        v["data"]["surprise"] = Value::from(1);
        assert!(matches!(
            Profile::load(v.to_string().as_bytes()),
            Err(Error::Data { .. })
        ));
        let mut v: Value = serde_json::from_str(&synthetic_json("negative", "color")).unwrap();
        v["data"]["log_exposure"] = serde_json::json!([0.0, 1.0, 0.5]);
        assert!(Profile::load(v.to_string().as_bytes()).is_err());
        let mut v: Value = serde_json::from_str(&synthetic_json("negative", "color")).unwrap();
        v["data"]["density_curves_model"]["sigmas"][0][0] = Value::from(0.0);
        assert!(Profile::load(v.to_string().as_bytes()).is_err());
        let mut v: Value = serde_json::from_str(&synthetic_json("negative", "color")).unwrap();
        v["info"]["type"] = Value::from("sideways");
        assert!(Profile::load(v.to_string().as_bytes()).is_err());
    }

    #[test]
    fn survives_truncation_and_byte_flips() {
        let json = synthetic_json("negative", "color").into_bytes();
        for n in (0..json.len()).step_by(97) {
            let _ = Profile::load(&json[..n]);
        }
        for i in (0..json.len()).step_by(13) {
            let mut b = json.clone();
            b[i] ^= 0x04;
            let _ = Profile::load(&b);
        }
    }
}
