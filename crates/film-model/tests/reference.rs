// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! The model against Python spektrafilm (vectors from `tools/oracle.py`).

mod common;

use common::{cases, data, delta_e, vector_json, vector_rgb};
use film_model::RenderOptions;

/// The issue asks for ΔE00 below 0.1 (colour model) and 0.5 (with spatial
/// effects). The port is far closer (about 1e-5), so the tests hold it to
/// 1e-3 to catch regressions early.
const CORE_LIMIT: f64 = 1e-3;
const SPATIAL_LIMIT: f64 = 1e-3;
// The separable camera filter is an approximation to Python's radial FFT
// filter; use the original spatial-effects limit for it.
const DIFFUSION_LIMIT: f64 = 0.5;

#[test]
fn colour_model_matches_python() {
    let Some(d) = data() else { return };
    let input = vector_rgb("core_input.npy");
    let mut worst = 0.0f64;
    for (name, film, paper, ev) in cases() {
        let plan = d
            .look(&film, &paper, "core", ev)
            .plan(&d.table, &d.filters)
            .expect("plan");
        assert!(plan.is_per_pixel());
        let ours: Vec<f32> = input
            .chunks_exact(3)
            .flat_map(|p| {
                plan.pixel([p[0] as f64, p[1] as f64, p[2] as f64])
                    .map(|v| v as f32)
            })
            .collect();
        let python = vector_rgb(&format!("core_{name}.npy"));
        let (max, mean) = delta_e(&ours, &python);
        println!("core {name}: ΔE00 max {max:.1e}, mean {mean:.1e}");
        worst = worst.max(max);
    }
    assert!(worst < CORE_LIMIT, "worst ΔE00 {worst}");
}

#[test]
fn spatial_effects_match_python() {
    let Some(d) = data() else { return };
    let input = vector_rgb("spatial_input.npy");
    let (w, h) = (64, 48);
    let mut worst = 0.0f64;
    for c in vector_json("manifest.json")["cases"].as_array().unwrap() {
        let Some(pitch) = c["spatial_pitch_um"].as_f64() else {
            continue;
        };
        let name = c["name"].as_str().unwrap();
        let look = d.look(
            c["film"].as_str().unwrap(),
            c["paper"].as_str().unwrap(),
            "spatial",
            0.0,
        );
        let plan = look.plan(&d.table, &d.filters).expect("plan");
        let ours = plan
            .render(
                &input,
                w,
                h,
                &RenderOptions {
                    pixel_pitch_um: pitch,
                    seed: 0,
                },
            )
            .unwrap();
        let python = vector_rgb(&format!("spatial_{name}.npy"));
        let (max, mean) = delta_e(&ours, &python);
        println!("spatial {name}: ΔE00 max {max:.1e}, mean {mean:.1e}");
        worst = worst.max(max);
    }
    assert!(worst < SPATIAL_LIMIT, "worst ΔE00 {worst}");
}

#[test]
fn camera_diffusion_matches_python() {
    let Some(d) = data() else { return };
    let fixture = vector_json("diffusion.json");
    let integer = |v: &serde_json::Value| v.as_u64().unwrap() as usize;
    let (w, h) = (integer(&fixture["size"][0]), integer(&fixture["size"][1]));
    let mut input = vec![0.09; w * h * 3];
    for (xs, ys, rgb) in [
        (290..320, 290..320, [2.0, 1.75, 1.5]),
        (390..420, 265..285, [0.12, 0.35, 0.5]),
    ] {
        for y in ys {
            for x in xs.clone() {
                input[(y * w + x) * 3..][..3].copy_from_slice(&rgb);
            }
        }
    }
    let xs = fixture["x"].as_array().unwrap();
    let ys = fixture["y"].as_array().unwrap();
    let mut look = d.look("kodak_portra_400", "scan", "core", 0.0);
    let off = look.plan(&d.table, &d.filters).unwrap();
    assert!(off.is_per_pixel());
    for case in fixture["cases"].as_array().unwrap() {
        let grade = case["grade"].as_f64().unwrap();
        look.camera_diffusion_strength = grade;
        let plan = look.plan(&d.table, &d.filters).unwrap();
        let opts = RenderOptions {
            pixel_pitch_um: case["pitch"].as_f64().unwrap(),
            seed: 0,
        };
        assert!(!plan.is_per_pixel());
        assert!(plan.margin(opts.pixel_pitch_um) > off.margin(opts.pixel_pitch_um));
        let render = plan.render(&input, w, h, &opts).unwrap();
        let ours: Vec<f32> = ys
            .iter()
            .flat_map(|y| xs.iter().map(move |x| (integer(y) * w + integer(x)) * 3))
            .flat_map(|i| &render[i..][..3])
            .copied()
            .collect();
        let python = vector_rgb(case["vector"].as_str().unwrap());
        let (max, mean) = delta_e(&ours, &python);
        println!("camera diffusion grade {grade}: ΔE00 max {max:.4}, mean {mean:.4}");
        assert!(max < DIFFUSION_LIMIT, "grade {grade}: ΔE00 {max}");
    }
}

#[test]
fn neutral_filter_solver_matches_python() {
    let Some(d) = data() else { return };
    let want = vector_json("neutral.json");
    for (name, film, paper, ev) in cases() {
        let Some(w) = want.get(&name) else { continue };
        let look = d.look(&film, &paper, "core", ev);
        let got = look
            .solve_neutral_filter_shifts(&d.table, &d.filters)
            .expect("solve");
        let (pm, py) = (
            w["m_filter_shift"].as_f64().unwrap(),
            w["y_filter_shift"].as_f64().unwrap(),
        );
        println!(
            "neutral {name}: ours ({:.4}, {:.4}) python ({pm:.4}, {py:.4}), residual {:.1e}, {} evaluations",
            got.m_filter_shift,
            got.y_filter_shift,
            got.residual[0].abs().max(got.residual[1].abs()),
            got.evaluations
        );
        assert!(
            (got.m_filter_shift - pm).abs() < 0.01 && (got.y_filter_shift - py).abs() < 0.01,
            "{name}"
        );
        assert!(
            got.residual.iter().all(|r| r.abs() < 1e-6),
            "{name}: {:?}",
            got.residual
        );
    }
}

fn grain_image(levels: &[f64], patch: usize) -> Vec<f32> {
    let w = patch * levels.len();
    let mut img = vec![0.0f32; w * patch * 3];
    for (i, px) in img.chunks_exact_mut(3).enumerate() {
        px.fill(levels[(i % w) / patch] as f32);
    }
    img
}

/// Mean and standard deviation per channel inside each patch (16 px in).
fn patch_stats(img: &[f32], levels: usize, patch: usize) -> Vec<([f64; 3], [f64; 3])> {
    let w = patch * levels;
    (0..levels)
        .map(|k| {
            let (mut s, mut s2, mut n) = ([0.0f64; 3], [0.0f64; 3], 0.0);
            for y in 16..patch - 16 {
                for x in k * patch + 16..(k + 1) * patch - 16 {
                    for c in 0..3 {
                        let v = img[(y * w + x) * 3 + c] as f64;
                        s[c] += v;
                        s2[c] += v * v;
                    }
                    n += 1.0;
                }
            }
            let mean = s.map(|v| v / n);
            (
                mean,
                std::array::from_fn(|c| (s2[c] / n - mean[c] * mean[c]).sqrt()),
            )
        })
        .collect()
}

#[test]
fn grain_statistics_match_python() {
    let Some(d) = data() else { return };
    let g = vector_json("grain.json");
    let patch = g["patch"].as_u64().unwrap() as usize;
    let pitch = g["pitch_um"].as_f64().unwrap();
    let levels: Vec<f64> = g["levels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let img = grain_image(&levels, patch);
    let mut worst = 0.0f64;
    for (name, film, paper, _) in cases() {
        let Some(want) = g["cases"].get(&name) else {
            continue;
        };
        let look = d.look(&film, &paper, "grain", 0.0);
        let plan = look.plan(&d.table, &d.filters).expect("plan");
        let out = plan
            .render(
                &img,
                patch * levels.len(),
                patch,
                &RenderOptions {
                    pixel_pitch_um: pitch,
                    seed: 1,
                },
            )
            .unwrap();
        for (k, (mean, std)) in patch_stats(&out, levels.len(), patch)
            .into_iter()
            .enumerate()
        {
            for c in 0..3 {
                let ws = want[k]["std"][c].as_f64().unwrap();
                let wm = want[k]["mean"][c].as_f64().unwrap();
                let ratio = std[c] / ws;
                println!(
                    "grain {name} level {} ch {c}: std ours/python {ratio:.3}, mean {:.4} vs {wm:.4}",
                    levels[k], mean[c]
                );
                assert!(
                    ratio.is_finite(),
                    "{name} level {k} ch {c}: std ratio {ratio}"
                );
                worst = worst.max((ratio - 1.0).abs());
                assert!(
                    (mean[c] - wm).abs() < 0.01,
                    "{name} level {k} ch {c}: mean {} vs {wm}",
                    mean[c]
                );
            }
        }
    }
    assert!(
        worst < 0.06,
        "grain strength differs by {:.1}%",
        worst * 100.0
    );
}
