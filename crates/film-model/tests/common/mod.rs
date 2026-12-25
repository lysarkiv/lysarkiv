// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Shared test helpers: spektrafilm's data folder, the committed Python
//! vectors, and looks built like the oracle builds them.
//!
//! The model's data (profiles, presets, the 6 MB spectral table) is not in
//! the repository. Point `FILM_MODEL_DATA` at spektrafilm's
//! `src/spektrafilm/data` (commit 28bf883); the files are checked against
//! the sha256 sums in `tests/vectors/manifest.json`. Without it the tests
//! that need it print a note and pass; set `FILM_MODEL_REQUIRE_DATA=1` to
//! make that a failure.

#![allow(dead_code)]

use film_model::data::filter::{FilterCurve, Scale};
use film_model::data::npy;
use film_model::data::presets::{CouplerPresets, GrainPresets, NeutralFilters};
use film_model::data::profile::Profile;
use film_model::data::table::SpectralTable;
use film_model::{EnlargerFilters, Look, Output, StockData};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Through `..`, so film-gpu's tests (which include this file) find them too.
pub const VECTORS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../film-model/tests/vectors");

pub fn vector_bytes(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(VECTORS).join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

pub fn vector_json(name: &str) -> Value {
    serde_json::from_slice(&vector_bytes(name)).expect("vector JSON")
}

/// An `(rows, 3)` or `(h, w, 3)` float32 vector, flat.
pub fn vector_rgb(name: &str) -> Vec<f32> {
    let a = npy::read(&vector_bytes(name), 1 << 24).expect("vector npy");
    a.data.iter().map(|&v| v as f32).collect()
}

pub struct Data {
    pub root: PathBuf,
    pub table: SpectralTable,
    pub filters: EnlargerFilters,
    pub stock: StockData,
}

impl Data {
    pub fn read(&self, rel: &str) -> Vec<u8> {
        std::fs::read(self.root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    pub fn profile(&self, name: &str) -> Profile {
        Profile::load(&self.read(&format!("profiles/{name}.json")))
            .unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    /// The look the oracle builds for a case (`mode` "core", "spatial" or
    /// "grain").
    pub fn look(&self, film: &str, paper: &str, mode: &str, ev: f64) -> Look {
        let output = if paper == "scan" {
            Output::Scan
        } else {
            Output::Print(Box::new(self.profile(paper)))
        };
        let mut look = Look::new(self.profile(film), output, &self.stock).expect("look");
        look.exposure_ev = ev;
        match mode {
            "core" => look.without_spatial_effects().without_grain(),
            "spatial" => look.without_grain(),
            _ => look,
        }
    }
}

/// spektrafilm's data, loaded once, or `None` (with a note) when
/// `FILM_MODEL_DATA` is not set.
pub fn data() -> Option<&'static Data> {
    static DATA: OnceLock<Option<Data>> = OnceLock::new();
    DATA.get_or_init(|| {
        let Some(root) = std::env::var_os("FILM_MODEL_DATA").map(PathBuf::from) else {
            if std::env::var("FILM_MODEL_REQUIRE_DATA").is_ok_and(|v| v == "1") {
                panic!("FILM_MODEL_REQUIRE_DATA=1 but FILM_MODEL_DATA is not set");
            }
            eprintln!(
                "note: FILM_MODEL_DATA is not set; skipping the comparison with Python spektrafilm"
            );
            return None;
        };
        let manifest = vector_json("manifest.json");
        for (rel, sum) in manifest["files"].as_object().expect("manifest files") {
            let bytes = std::fs::read(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
            let got = format!("{:x}", Sha256::digest(&bytes));
            assert_eq!(
                &got,
                sum.as_str().expect("sha256"),
                "{rel} is not the file the vectors were made from"
            );
        }
        let read =
            |rel: &str| std::fs::read(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let t = "luts/spectral_upsampling/arctic2026beta04_reflectance_xy_tc";
        let table = SpectralTable::load(&read(&format!("{t}.npy")), &read(&format!("{t}.toml")))
            .expect("table");
        let kg3 = FilterCurve::from_csv(
            &read("filters/heat_absorbing/schott/KG3.csv"),
            Scale::Fraction,
        )
        .expect("KG3");
        let stock = StockData {
            couplers: Some(CouplerPresets::load(&read("presets/couplers.toml")).expect("couplers")),
            grain: Some(GrainPresets::load(&read("presets/grain.toml")).expect("grain")),
            neutral_filters: Some(
                NeutralFilters::load(&read("filters/neutral_print_filters.json")).expect("filters"),
            ),
        };
        Some(Data {
            root,
            table,
            filters: EnlargerFilters {
                kg3: Some(kg3),
                ..Default::default()
            },
            stock,
        })
    })
    .as_ref()
}

/// The manifest's cases: `(name, film, paper, ev)`.
pub fn cases() -> Vec<(String, String, String, f64)> {
    vector_json("manifest.json")["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .map(|c| {
            (
                c["name"].as_str().unwrap().to_string(),
                c["film"].as_str().unwrap().to_string(),
                c["paper"].as_str().unwrap().to_string(),
                c["ev"].as_f64().unwrap(),
            )
        })
        .collect()
}

/// Max and mean CIEDE2000 between two sRGB-encoded interleaved images.
/// Panics on a non-finite ΔE, which `f64::max` would otherwise drop.
pub fn delta_e(a: &[f32], b: &[f32]) -> (f64, f64) {
    assert_eq!(a.len(), b.len());
    let (mut max, mut sum) = (0.0f64, 0.0);
    for (i, (x, y)) in a.chunks_exact(3).zip(b.chunks_exact(3)).enumerate() {
        let d = film_model::colour::delta_e2000_srgb(
            [x[0] as f64, x[1] as f64, x[2] as f64],
            [y[0] as f64, y[1] as f64, y[2] as f64],
        );
        assert!(d.is_finite(), "pixel {i}: ΔE00 {d} ({x:?} vs {y:?})");
        max = max.max(d);
        sum += d;
    }
    (max, sum / (a.len() / 3) as f64)
}
