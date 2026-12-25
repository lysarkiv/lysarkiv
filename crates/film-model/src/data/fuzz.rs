// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! A time-budgeted mutation fuzzer for the loaders (no cargo-fuzz needed):
//!
//!     FILM_MODEL_FUZZ_SECS=60 cargo test --release -p film-model fuzz -- --ignored --nocapture
//!
//! Every loader must return `Ok` or `Err` on any input, never panic, hang
//! or allocate without bound. When a mutated profile is accepted, a plan is
//! built and a few pixels rendered, so accepted data cannot crash the model
//! either. Seeds are the synthetic test inputs, plus spektrafilm's real files
//! when `FILM_MODEL_DATA` points at them.

use super::filter::{FilterCurve, Scale};
use super::npy;
use super::presets::{CouplerPresets, GrainPresets, NeutralFilters};
use super::profile::{
    Profile,
    tests::{crafted_jsons, synthetic_json},
};
use super::table::{SpectralTable, tests::DESCRIPTOR, tests::flat_npy};
use crate::{EnlargerFilters, Look, Output, RenderOptions, StockData};
use std::time::{Duration, Instant};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

const TOKENS: &[&str] = &[
    "0",
    "-0",
    "1e309",
    "-1e309",
    "NaN",
    "nan",
    "inf",
    "1e-320",
    "999999999999",
    "-1",
    "null",
    "[]",
    "{}",
    "\"\"",
    "[[1,2],[3]]",
    "1.5",
    "\"x\"",
    "true",
];

fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut b = seed.to_vec();
    for _ in 0..1 + rng.below(4) {
        if b.is_empty() {
            b.push(b'{');
        }
        let i = rng.below(b.len());
        match rng.below(7) {
            0 => b[i] ^= 1 << rng.below(8),
            1 => b[i] = rng.next() as u8,
            2 => {
                b.truncate(i);
            }
            3 => {
                let j = (i + rng.below(64)).min(b.len());
                b.drain(i..j);
            }
            4 => {
                let j = (i + rng.below(64)).min(b.len());
                let chunk = b[i..j].to_vec();
                let k = rng.below(b.len());
                b.splice(k..k, chunk);
            }
            _ => {
                // Replace a number with an awkward token.
                let start = (i..b.len()).find(|&k| b[k].is_ascii_digit());
                if let Some(s) = start {
                    let e = (s..b.len())
                        .find(|&k| !matches!(b[k], b'0'..=b'9' | b'.' | b'e' | b'-'))
                        .unwrap_or(b.len());
                    let t = TOKENS[rng.below(TOKENS.len())].as_bytes();
                    b.splice(s..e, t.iter().copied());
                }
            }
        }
    }
    b
}

fn exercise_profile(p: Profile, table: &SpectralTable, stock: &StockData) {
    let Ok(mut look) = Look::new(p, Output::Scan, stock) else {
        return;
    };
    look.output_gamut = None;
    look.input_gamut = None;
    if let Ok(plan) = look.plan(table, &EnlargerFilters::default()) {
        let img = [
            0.0f32,
            0.1,
            0.2,
            0.5,
            0.5,
            0.5,
            2.0,
            1.0,
            0.1,
            1e6,
            -1.0,
            f32::NAN,
        ];
        let _ = plan.render(
            &img,
            2,
            2,
            &RenderOptions {
                pixel_pitch_um: 50.0,
                seed: 1,
            },
        );
    }
}

#[test]
#[ignore = "time-budgeted fuzzing; run with --ignored"]
fn fuzz_loaders() {
    let secs: u64 = std::env::var("FILM_MODEL_FUZZ_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);
    let mut profiles: Vec<Vec<u8>> = ["color", "bw"]
        .iter()
        .flat_map(|m| ["negative", "positive"].map(|k| synthetic_json(k, m).into_bytes()))
        .collect();
    profiles.extend(crafted_jsons().into_iter().map(|(_, j)| j.into_bytes()));
    let stock = StockData {
        couplers: Some(CouplerPresets::load(super::presets::tests::COUPLERS_TOML.as_bytes()).unwrap()),
        grain: Some(
            GrainPresets::load(
                b"[defaults.color.negative]\nuniformity = [0.9, 0.9, 0.9]\n[defaults.bw.negative]\nuniformity = [0.9, 0.9, 0.9]\n[synthetic]\nrms_granularity = [4.0]\n",
            )
            .unwrap(),
        ),
        neutral_filters: None,
    };
    let mut tomls: Vec<Vec<u8>> = vec![super::presets::tests::COUPLERS_TOML.as_bytes().to_vec()];
    let mut jsons: Vec<Vec<u8>> =
        vec![br#"{"paper": {"TH-KG3": {"film": [0, 45.5, 60]}}}"#.to_vec()];
    let mut csvs: Vec<Vec<u8>> = vec![
        (380..=780)
            .step_by(5)
            .map(|w| format!("{w}, {}\n", (w - 300) as f64 / 500.0))
            .collect::<String>()
            .into_bytes(),
    ];
    if let Some(root) = std::env::var_os("FILM_MODEL_DATA").map(std::path::PathBuf::from) {
        let read = |rel: &str| std::fs::read(root.join(rel)).ok();
        for name in [
            "kodak_portra_400",
            "kodak_portra_endura",
            "kodak_doublex",
            "fujifilm_provia_100f",
        ] {
            profiles.extend(read(&format!("profiles/{name}.json")));
        }
        tomls.extend(read("presets/couplers.toml"));
        tomls.extend(read("presets/grain.toml"));
        jsons.extend(read("filters/neutral_print_filters.json"));
        csvs.extend(read("filters/heat_absorbing/schott/KG3.csv"));
        csvs.extend(read("filters/dichroics/thorlabs/filter_c.csv"));
    }
    let npy_seed = flat_npy();
    let table = SpectralTable::load(&npy_seed, DESCRIPTOR.as_bytes()).unwrap();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let start = Instant::now();
    let mut runs = 0u64;
    let mut accepted = 0u64;
    while start.elapsed() < Duration::from_secs(secs) {
        let p = {
            let k = rng.below(profiles.len());
            mutate(&mut rng, &profiles[k])
        };
        if let Ok(profile) = Profile::load(&p) {
            accepted += 1;
            exercise_profile(profile, &table, &stock);
        }
        let t = {
            let k = rng.below(tomls.len());
            mutate(&mut rng, &tomls[k])
        };
        let _ = CouplerPresets::load(&t);
        let _ = GrainPresets::load(&t);
        let j = {
            let k = rng.below(jsons.len());
            mutate(&mut rng, &jsons[k])
        };
        let _ = NeutralFilters::load(&j);
        let c = {
            let k = rng.below(csvs.len());
            mutate(&mut rng, &csvs[k])
        };
        let _ = FilterCurve::from_csv(&c, Scale::Percent);
        let _ = FilterCurve::from_csv(&c, Scale::Fraction);
        let n = mutate(&mut rng, &npy_seed[..npy_seed.len().min(256)]);
        let _ = npy::read(&n, 1 << 16);
        let d = mutate(&mut rng, DESCRIPTOR.as_bytes());
        if let Ok(t) = SpectralTable::load(&npy_seed, &d) {
            let _ = t.cell(t.size - 1, t.size - 1);
        }
        runs += 1;
    }
    println!(
        "fuzzed the loaders for {:.0} s: {runs} rounds of 8 inputs, {accepted} mutated profiles accepted and rendered",
        start.elapsed().as_secs_f64()
    );
}
