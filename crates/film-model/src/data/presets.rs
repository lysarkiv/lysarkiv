// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Stock presets: `data/presets/couplers.toml` and `grain.toml`
//! (`data/presets_loader.py`, applied as `runtime/params_builder.py` does),
//! and `data/filters/neutral_print_filters.json`.

use super::profile::{ChannelModel, Polarity, Profile, StockUse};
use super::{check_name, check_size, limits};
use crate::couplers::Couplers;
use crate::error::{Error, Result};
use crate::grain::GrainParams;
use std::collections::BTreeMap;
use toml::{Table, Value};

fn parse_toml(what: &'static str, bytes: &[u8]) -> Result<Table> {
    check_size(what, bytes, limits::TOML_BYTES)?;
    let text = std::str::from_utf8(bytes).map_err(|_| Error::data(what, "not UTF-8"))?;
    text.parse::<Table>()
        .map_err(|e| Error::data(what, format!("TOML: {e}")))
}

fn any_number(what: &'static str, key: &str, v: &Value) -> Result<f64> {
    match v {
        Value::Float(f) => Ok(*f),
        Value::Integer(i) => Ok(*i as f64),
        _ => Err(Error::data(what, format!("{key} must be a number"))),
    }
}

fn number(what: &'static str, key: &str, v: &Value) -> Result<f64> {
    let x = any_number(what, key, v)?;
    if x.is_finite() {
        Ok(x)
    } else {
        Err(Error::data(what, format!("{key} must be finite")))
    }
}

fn numbers(what: &'static str, key: &str, v: &Value) -> Result<Vec<f64>> {
    match v {
        Value::Array(a) if a.len() <= limits::LAYERS => {
            a.iter().map(|x| number(what, key, x)).collect()
        }
        Value::Array(_) => Err(Error::data(what, format!("{key} has too many values"))),
        other => Ok(vec![number(what, key, other)?]),
    }
}

fn table<'a>(what: &'static str, key: &str, v: &'a Value) -> Result<&'a Table> {
    v.as_table()
        .ok_or_else(|| Error::data(what, format!("{key} must be a table")))
}

/// `defaults.<color|bw>.<positive|negative>` for a film.
fn class_path(film: &Profile) -> (&'static str, &'static str) {
    let model = match film.info.channel_model {
        ChannelModel::Colour => "color",
        ChannelModel::Bw => "bw",
    };
    let polarity = match film.info.polarity {
        Polarity::Positive => "positive",
        Polarity::Negative => "negative",
    };
    (model, polarity)
}

/// The stock's own table; never the class defaults, whatever the profile
/// calls itself.
fn stock_table<'a>(root: &'a Table, film: &Profile) -> Option<&'a Table> {
    (film.info.stock != "defaults")
        .then(|| root.get(&film.info.stock)?.as_table())
        .flatten()
}

fn class_table<'a>(root: &'a Table, film: &Profile) -> Option<&'a Table> {
    let (model, polarity) = class_path(film);
    root.get("defaults")?.get(model)?.get(polarity)?.as_table()
}

const COUPLERS: &str = "couplers.toml";

/// `couplers.toml`, checked.
#[derive(Clone, Debug)]
pub struct CouplerPresets {
    root: Table,
}

fn set_coupler(c: &mut Couplers, key: &str, v: &Value) -> Result<()> {
    let w = COUPLERS;
    let fixed = |n: usize| -> Result<Vec<f64>> {
        let a = numbers(w, key, v)?;
        if a.len() == n {
            Ok(a)
        } else {
            Err(Error::data(w, format!("{key} needs {n} values")))
        }
    };
    // A Langmuir constant may be +inf (a linear response).
    let langmuir = || -> Result<Vec<f64>> {
        let a = v
            .as_array()
            .filter(|a| a.len() == 3)
            .ok_or_else(|| Error::data(w, format!("{key} needs 3 values")))?;
        a.iter()
            .map(|x| any_number(w, key, x))
            .map(|x| {
                x.and_then(|x| {
                    if x.is_nan() {
                        Err(Error::data(w, format!("{key} is NaN")))
                    } else {
                        Ok(x)
                    }
                })
            })
            .collect()
    };
    match key {
        "active" => {
            c.active = v
                .as_bool()
                .ok_or_else(|| Error::data(w, "active must be true or false"))?
        }
        "amount" => c.amount = number(w, key, v)?,
        "inhibition_samelayer" => c.inhibition_samelayer = number(w, key, v)?,
        "inhibition_interlayer" => c.inhibition_interlayer = number(w, key, v)?,
        "diffusion_size_um" => c.diffusion_size_um = number(w, key, v)?,
        "diffusion_tail_um" => c.diffusion_tail_um = number(w, key, v)?,
        "diffusion_tail_weight" => c.diffusion_tail_weight = number(w, key, v)?,
        "gamma_samelayer_rgb" => c.gamma_samelayer_rgb.copy_from_slice(&fixed(3)?),
        "gamma_interlayer_r_to_gb" => c.gamma_interlayer_r_to_gb.copy_from_slice(&fixed(2)?),
        "gamma_interlayer_g_to_rb" => c.gamma_interlayer_g_to_rb.copy_from_slice(&fixed(2)?),
        "gamma_interlayer_b_to_rg" => c.gamma_interlayer_b_to_rg.copy_from_slice(&fixed(2)?),
        "langmuir_donor_k_rgb" => c.langmuir_donor_k_rgb.copy_from_slice(&langmuir()?),
        "langmuir_receiver_k_rgb" => c.langmuir_receiver_k_rgb.copy_from_slice(&langmuir()?),
        // Overrides of the ratios derived from the dyes; rows not given
        // stay zero once one is.
        "crosstalk_r_from_gb" => {
            c.crosstalk_rgb.get_or_insert_default()[0].copy_from_slice(&fixed(2)?)
        }
        "crosstalk_g_from_rb" => {
            c.crosstalk_rgb.get_or_insert_default()[1].copy_from_slice(&fixed(2)?)
        }
        "crosstalk_b_from_rg" => {
            c.crosstalk_rgb.get_or_insert_default()[2].copy_from_slice(&fixed(2)?)
        }
        "crosstalk_strength" => c.crosstalk_strength = Some(number(w, key, v)?),
        "grey_referenced" => {
            c.grey_referenced = v
                .as_bool()
                .ok_or_else(|| Error::data(w, "grey_referenced must be true or false"))?
        }
        other => return Err(Error::data(w, format!("unknown setting {other:?}"))),
    }
    Ok(())
}

fn apply_couplers(c: &mut Couplers, t: &Table, allow_cine: bool) -> Result<()> {
    for (k, v) in t {
        if allow_cine && k == "cine" {
            continue;
        }
        set_coupler(c, k, v)?;
    }
    Ok(())
}

impl CouplerPresets {
    /// Parses and checks every table, so a bad file fails here and not
    /// when a particular stock is chosen.
    pub fn load(bytes: &[u8]) -> Result<CouplerPresets> {
        let root = parse_toml(COUPLERS, bytes)?;
        let mut probe = Couplers::default();
        for (stock, v) in &root {
            check_name(COUPLERS, "stock", stock)?;
            let t = table(COUPLERS, stock, v)?;
            if stock != "defaults" {
                apply_couplers(&mut probe, t, false)?;
                continue;
            }
            for (model, v) in t {
                if !matches!(model.as_str(), "color" | "bw") {
                    return Err(Error::data(
                        COUPLERS,
                        format!("unknown class defaults.{model}"),
                    ));
                }
                for (polarity, v) in table(COUPLERS, model, v)? {
                    if !matches!(polarity.as_str(), "positive" | "negative") {
                        return Err(Error::data(
                            COUPLERS,
                            format!("unknown class defaults.{model}.{polarity}"),
                        ));
                    }
                    let class = table(COUPLERS, polarity, v)?;
                    apply_couplers(&mut probe, class, true)?;
                    if let Some(cine) = class.get("cine") {
                        for (branch, v) in table(COUPLERS, "cine", cine)? {
                            if !matches!(branch.as_str(), "daylight" | "tungsten") {
                                return Err(Error::data(
                                    COUPLERS,
                                    format!("unknown cine branch {branch:?}"),
                                ));
                            }
                            apply_couplers(&mut probe, table(COUPLERS, branch, v)?, false)?;
                        }
                    }
                }
            }
        }
        Ok(CouplerPresets { root })
    }

    /// `_apply_couplers_preset`: the schema defaults, the film's class
    /// defaults (for colour negative cine stock, its tungsten or daylight
    /// branch), then the stock's own table.
    pub fn for_film(&self, film: &Profile) -> Result<Couplers> {
        let mut c = Couplers::default();
        if let Some(class) = class_table(&self.root, film) {
            apply_couplers(&mut c, class, true)?;
            let colour_negative_cine = film.info.channel_model == ChannelModel::Colour
                && film.info.polarity == Polarity::Negative
                && film.info.stock_use == StockUse::Cine;
            if colour_negative_cine {
                let branch = if film
                    .info
                    .reference_illuminant
                    .to_uppercase()
                    .starts_with('T')
                {
                    "tungsten"
                } else {
                    "daylight"
                };
                if let Some(t) = class
                    .get("cine")
                    .and_then(|c| c.get(branch))
                    .and_then(Value::as_table)
                {
                    apply_couplers(&mut c, t, false)?;
                }
            }
        }
        if let Some(t) = stock_table(&self.root, film) {
            apply_couplers(&mut c, t, false)?;
        }
        Ok(c)
    }
}

const GRAIN: &str = "grain.toml";

/// `grain.toml`, checked.
#[derive(Clone, Debug)]
pub struct GrainPresets {
    root: Table,
}

/// `_to_grain_values`: lists padded with "missing" (NaN) or cut to three.
fn three(v: Vec<f64>) -> [f64; 3] {
    std::array::from_fn(|i| v.get(i).copied().unwrap_or(f64::NAN))
}

fn set_grain(g: &mut GrainParams, key: &str, v: &Value) -> Result<()> {
    let w = GRAIN;
    match key {
        "active" => {
            g.active = v
                .as_bool()
                .ok_or_else(|| Error::data(w, "active must be true or false"))?
        }
        "rms_granularity" => g.rms_granularity = three(numbers(w, key, v)?),
        "density_min" => g.density_min = three(numbers(w, key, v)?),
        "uniformity" => g.uniformity = three(numbers(w, key, v)?),
        "particle_scale_sublayers" => {
            let mut s = numbers(w, key, v)?;
            s.truncate(3);
            g.particle_scale_sublayers = s;
        }
        "blur" => g.blur = number(w, key, v)?,
        "mult_usm_sigma" => g.mult_usm_sigma = number(w, key, v)?,
        "mult_usm_amount" => g.mult_usm_amount = number(w, key, v)?,
        "blur_dye_clouds_um" => g.blur_dye_clouds_um = number(w, key, v)?,
        "micro_structure" => {
            let m = numbers(w, key, v)?;
            if m.len() != 2 {
                return Err(Error::data(w, "micro_structure needs 2 values"));
            }
            g.micro_structure = (m[0], m[1]);
        }
        // In the schema but unused by the model.
        "micro_sublayers" => {
            number(w, key, v)?;
        }
        other => return Err(Error::data(w, format!("unknown setting {other:?}"))),
    }
    Ok(())
}

fn apply_grain(g: &mut GrainParams, t: &Table) -> Result<()> {
    t.iter().try_for_each(|(k, v)| set_grain(g, k, v))
}

impl GrainPresets {
    /// Parses and checks every table.
    pub fn load(bytes: &[u8]) -> Result<GrainPresets> {
        let root = parse_toml(GRAIN, bytes)?;
        let mut probe = GrainParams::default();
        for (stock, v) in &root {
            check_name(GRAIN, "stock", stock)?;
            let t = table(GRAIN, stock, v)?;
            if stock != "defaults" {
                apply_grain(&mut probe, t)?;
                continue;
            }
            for (model, v) in t {
                if !matches!(model.as_str(), "color" | "bw") {
                    return Err(Error::data(
                        GRAIN,
                        format!("unknown class defaults.{model}"),
                    ));
                }
                for (polarity, v) in table(GRAIN, model, v)? {
                    if !matches!(polarity.as_str(), "positive" | "negative") {
                        return Err(Error::data(
                            GRAIN,
                            format!("unknown class defaults.{model}.{polarity}"),
                        ));
                    }
                    apply_grain(&mut probe, table(GRAIN, polarity, v)?)?;
                }
            }
        }
        Ok(GrainPresets { root })
    }

    /// `_apply_grain_preset`: only for stocks listed in the file. Their
    /// class defaults, then their own table, over the schema defaults.
    pub fn for_film(&self, film: &Profile) -> Result<GrainParams> {
        let mut g = GrainParams::default();
        let Some(stock) = stock_table(&self.root, film) else {
            return Ok(g);
        };
        if let Some(class) = class_table(&self.root, film) {
            apply_grain(&mut g, class)?;
        }
        apply_grain(&mut g, stock)?;
        Ok(g)
    }
}

const FILTERS: &str = "neutral print filters";

/// `neutral_print_filters.json`: `[paper][enlarger illuminant][film]` to
/// the enlarger's neutral C, M, Y filters (Kodak CC units).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NeutralFilters {
    entries: BTreeMap<(String, String, String), [f64; 3]>,
}

impl NeutralFilters {
    /// spektrafilm's fallback when a combination is missing.
    pub const FALLBACK: [f64; 3] = [0.0, 50.0, 50.0];

    pub fn load(bytes: &[u8]) -> Result<NeutralFilters> {
        check_size(FILTERS, bytes, limits::FILTERS_JSON_BYTES)?;
        let root: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|e| Error::data(FILTERS, format!("JSON: {e}")))?;
        let object = |v: &serde_json::Value, at: &str| {
            v.as_object()
                .cloned()
                .ok_or_else(|| Error::data(FILTERS, format!("{at} must be an object")))
        };
        let mut entries = BTreeMap::new();
        for (paper, v) in object(&root, "the file")? {
            check_name(FILTERS, "paper", &paper)?;
            for (illuminant, v) in object(&v, &paper)? {
                check_name(FILTERS, "illuminant", &illuminant)?;
                for (film, v) in object(&v, &illuminant)? {
                    check_name(FILTERS, "film", &film)?;
                    let a = v.as_array().filter(|a| a.len() == 3).ok_or_else(|| {
                        Error::data(
                            FILTERS,
                            format!("{paper}/{illuminant}/{film} needs 3 numbers"),
                        )
                    })?;
                    let mut cmy = [0.0; 3];
                    for (o, x) in cmy.iter_mut().zip(a) {
                        *o = x.as_f64().filter(|x| x.is_finite()).ok_or_else(|| {
                            Error::data(
                                FILTERS,
                                format!("{paper}/{illuminant}/{film} needs 3 finite numbers"),
                            )
                        })?;
                    }
                    entries.insert((paper.clone(), illuminant.clone(), film), cmy);
                }
            }
        }
        Ok(NeutralFilters { entries })
    }

    /// The filters for a combination, if the file has them.
    pub fn get(&self, paper: &str, illuminant: &str, film: &str) -> Option<[f64; 3]> {
        self.entries
            .get(&(paper.to_string(), illuminant.to_string(), film.to_string()))
            .copied()
    }

    /// Adds or replaces one combination (for re-solved filters).
    pub fn insert(&mut self, paper: &str, illuminant: &str, film: &str, cmy: [f64; 3]) {
        self.entries.insert(
            (paper.to_string(), illuminant.to_string(), film.to_string()),
            cmy,
        );
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::data::profile::tests::synthetic_json;

    pub(crate) const COUPLERS_TOML: &str = r#"
[defaults.color.negative]
gamma_samelayer_rgb = [0.5, 0.6, 0.3]

[defaults.color.negative.cine.tungsten]
gamma_samelayer_rgb = [0.4, 0.4, 0.4]

[synthetic]
amount = 0.5
"#;

    #[test]
    fn coupler_presets_merge_like_python() {
        let p = CouplerPresets::load(COUPLERS_TOML.as_bytes()).unwrap();
        let mut film = Profile::load(synthetic_json("negative", "color").as_bytes()).unwrap();
        let c = p.for_film(&film).unwrap();
        assert_eq!(c.gamma_samelayer_rgb, [0.5, 0.6, 0.3]);
        assert_eq!(c.amount, 0.5);
        film.info.stock_use = StockUse::Cine;
        film.info.reference_illuminant = "T".into();
        assert_eq!(
            p.for_film(&film).unwrap().gamma_samelayer_rgb,
            [0.4, 0.4, 0.4]
        );
        assert!(CouplerPresets::load(b"[x]\nsurprise = 1\n").is_err());
        assert!(CouplerPresets::load(b"[x]\ngamma_samelayer_rgb = [1, 2]\n").is_err());
        assert!(CouplerPresets::load(b"[x]\ngrey_referenced = true\n").is_ok());
        assert!(CouplerPresets::load(b"[x]\ngrey_referenced = 1\n").is_err());
    }

    #[test]
    fn grain_presets_apply_only_to_listed_stocks() {
        let toml = "[defaults.color.negative]\nuniformity = [0.9, 0.9, 0.9]\n[synthetic]\nrms_granularity = [4.0]\n";
        let p = GrainPresets::load(toml.as_bytes()).unwrap();
        let mut film = Profile::load(synthetic_json("negative", "color").as_bytes()).unwrap();
        let g = p.for_film(&film).unwrap();
        assert_eq!(g.uniformity, [0.9; 3]);
        assert_eq!(g.rms_granularity[0], 4.0);
        assert!(g.rms_granularity[1].is_nan());
        film.info.stock = "defaults".into();
        assert_eq!(p.for_film(&film).unwrap(), GrainParams::default());
        let c = CouplerPresets::load(COUPLERS_TOML.as_bytes()).unwrap();
        assert_eq!(
            c.for_film(&film).unwrap().gamma_samelayer_rgb,
            [0.5, 0.6, 0.3]
        );
        film.info.stock = "other".into();
        assert_eq!(p.for_film(&film).unwrap(), GrainParams::default());
        assert!(GrainPresets::load(b"[x]\nsparkle = 1\n").is_err());
    }

    #[test]
    fn neutral_filters_load_and_refuse_bad_entries() {
        let f = NeutralFilters::load(br#"{"paper": {"TH-KG3": {"film": [0, 45.5, 60]}}}"#).unwrap();
        assert_eq!(f.get("paper", "TH-KG3", "film"), Some([0.0, 45.5, 60.0]));
        assert_eq!(f.get("paper", "TH-KG3", "other"), None);
        assert!(NeutralFilters::load(br#"{"paper": {"TH-KG3": {"film": [0, 45]}}}"#).is_err());
        assert!(NeutralFilters::load(br#"{"paper": {"TH-KG3": {"film": [0, null, 1]}}}"#).is_err());
    }

    #[test]
    fn preset_loaders_survive_truncation_and_byte_flips() {
        let inputs: [&[u8]; 2] = [
            COUPLERS_TOML.as_bytes(),
            br#"{"paper": {"TH-KG3": {"film": [0, 45.5, 60]}}}"#,
        ];
        for bytes in inputs {
            for n in 0..bytes.len() {
                let _ = CouplerPresets::load(&bytes[..n]);
                let _ = GrainPresets::load(&bytes[..n]);
                let _ = NeutralFilters::load(&bytes[..n]);
            }
            for i in 0..bytes.len() {
                let mut b = bytes.to_vec();
                b[i] ^= 0x20;
                let _ = CouplerPresets::load(&b);
                let _ = GrainPresets::load(&b);
                let _ = NeutralFilters::load(&b);
            }
        }
    }
}
