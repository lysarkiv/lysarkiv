// SPDX-License-Identifier: GPL-3.0-only
// film-gpu: runs film-model's film stage on our wgpu device.
//! Shared by the tests: a made-up film and spectral table (so no
//! spektrafilm data is needed), a test scene, and what to do without a GPU.
#![allow(dead_code)]

use film_model::data::profile::Profile;
use film_model::data::table::SpectralTable;
use film_model::data::{WAVELENGTHS, npy, wavelength};
use film_model::{EnlargerFilters, Look, Output, Plan, StockData};

/// Called when there is no GPU adapter (or no device of the kind a test
/// wants). With `FILM_GPU_REQUIRE_ADAPTER=1` (set it on machines with a GPU)
/// that is a failure; otherwise the test prints a note and passes.
pub fn no_device(what: &str) {
    if std::env::var("FILM_GPU_REQUIRE_ADAPTER").as_deref() == Ok("1") {
        panic!("{what}, and FILM_GPU_REQUIRE_ADAPTER=1");
    }
    eprintln!("note: {what}; skipping");
}

/// A colour negative with Gaussian sensitivities and dyes and three-layer
/// curves (as film-model's own synthetic profile).
pub fn film() -> Profile {
    synthetic(false)
}

/// The same film as a slide: curves turned over, `type = "positive"`.
pub fn slide() -> Profile {
    synthetic(true)
}

fn synthetic(positive: bool) -> Profile {
    let bands = |f: &dyn Fn(usize, usize) -> f64| -> Vec<Vec<f64>> {
        (0..WAVELENGTHS)
            .map(|i| (0..3).map(|c| f(i, c)).collect())
            .collect()
    };
    let peaks = [610.0, 540.0, 450.0];
    let log_sens =
        bands(&|i, c| -((wavelength(i) - peaks[c]) / 40.0).powi(2) * 0.5 / std::f64::consts::LN_10);
    let dens = bands(&|i, c| (-((wavelength(i) - [650.0, 550.0, 440.0][c]) / 50.0).powi(2)).exp());
    let le: Vec<f64> = (0..64).map(|i| -3.0 + 7.0 * i as f64 / 63.0).collect();
    let layers = [(-0.5, 0.8, 0.4), (0.4, 0.7, 0.5), (1.3, 0.6, 0.6)];
    let curves: Vec<Vec<f64>> = le
        .iter()
        .map(|x| {
            (0..3)
                .map(|_| {
                    let d: f64 = layers
                        .iter()
                        .map(|(c, a, s)| a * film_model::curves::norm_cdf((x - c) / s))
                        .sum();
                    if positive { 2.1 - d } else { d }
                })
                .collect()
        })
        .collect();
    let model = |v: [f64; 3]| -> Vec<Vec<f64>> { (0..3).map(|_| v.to_vec()).collect() };
    let json = serde_json::json!({
        "info": {"stock": "synthetic", "name": "Synthetic", "type": if positive { "positive" } else { "negative" }, "support": "film", "stage": "filming",
                 "use": "still", "antihalation": "weak", "channel_model": "color",
                 "reference_illuminant": "D55", "viewing_illuminant": "D50"},
        "data": {"wavelengths": (0..WAVELENGTHS).map(wavelength).collect::<Vec<_>>(), "log_sensitivity": log_sens,
                 "channel_density": dens, "base_density": vec![0.05; WAVELENGTHS], "log_exposure": le,
                 "density_curves": curves,
                 "density_curves_model": {"model_type": "norm_cdfs", "centers": model([-0.5, 0.4, 1.3]),
                   "amplitudes": model([0.8, 0.7, 0.6]), "sigmas": model([0.4, 0.5, 0.6]), "alphas": null}}
    });
    Profile::load(json.to_string().as_bytes()).unwrap()
}

/// An 8 × 8 table of smooth reflectances that differ by cell, so colours
/// differ.
pub fn table() -> SpectralTable {
    const L: usize = 8;
    let mut v = Vec::with_capacity(L * L * WAVELENGTHS);
    for i in 0..L {
        for j in 0..L {
            let (a, b) = (i as f64 / (L - 1) as f64, j as f64 / (L - 1) as f64);
            for w in 0..WAVELENGTHS {
                let t = w as f64 / (WAVELENGTHS - 1) as f64;
                v.push(
                    (0.05 + 0.9 * (a * t + b * (1.0 - t)) * (0.6 + 0.4 * (6.0 * t).cos().abs()))
                        as f32,
                );
            }
        }
    }
    let descriptor = r#"
identifier = "synthetic"
file = "synthetic.npy"
kind = "reflectance"
title = "synthetic test table"

[array]
lut_size = 8
bands = 81
spectral_shape = [380, 780, 5]
dtype = "float32"
observer = "CIE 1931 2 Degree Standard Observer"

[reflectance]
scene_illuminant = "D65"
midgray = 0.184
bounded = true
"#;
    SpectralTable::load(
        &npy::write_f32(&[L, L, WAVELENGTHS], &v),
        descriptor.as_bytes(),
    )
    .unwrap()
}

pub fn plan(grain: bool) -> Plan {
    let mut look = Look::new(film(), Output::Scan, &StockData::default()).unwrap();
    plan_for(look_tweaks(&mut look, grain))
}

/// The slide with crosstalk development on.
pub fn slide_plan() -> Plan {
    let mut look = Look::new(slide(), Output::Scan, &StockData::default()).unwrap();
    look.couplers.crosstalk_strength = Some(1.25);
    plan_for(look_tweaks(&mut look, false))
}

/// A slide with grey-referenced couplers at twice the default gammas.
pub fn grey_referenced_slide_plan() -> Plan {
    let mut look = Look::new(slide(), Output::Scan, &StockData::default()).unwrap();
    let c = &mut look.couplers;
    c.grey_referenced = true;
    c.inhibition_samelayer *= 2.0;
    c.inhibition_interlayer *= 2.0;
    plan_for(look_tweaks(&mut look, false))
}

fn look_tweaks(look: &mut Look, grain: bool) -> &Look {
    // A shorter coupler tail than the default 200 µm, so the margin is well
    // inside the frame and the bands really cut.
    look.couplers.diffusion_tail_um = 40.0;
    look.grain.active = grain;
    look
}

fn plan_for(look: &Look) -> Plan {
    let p = look.plan(&table(), &EnlargerFilters::default()).unwrap();
    assert!(p.halation.is_some() && p.unsharp.is_some() && p.grain.is_some() == look.grain.active);
    p
}

pub fn scene(w: usize, h: usize) -> Vec<f32> {
    let mut img = vec![0.0f32; w * h * 3];
    for (i, px) in img.chunks_exact_mut(3).enumerate() {
        let (x, y) = (i % w, i / w);
        let v = 0.02 + 0.3 * ((x / 9 + y / 13) % 3) as f32 + 0.1 * (x as f32 / w as f32);
        px.copy_from_slice(&[v, v * 0.8 * (y as f32 / h as f32), v * 0.6]);
        if (x as isize - 150).abs() < 4 && (y as isize - 90).abs() < 4 {
            px.copy_from_slice(&[20.0, 18.0, 15.0]);
        }
    }
    img
}
