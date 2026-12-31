// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Grey-referenced couplers on real slide profiles: greys stay on the
//! published curves and no layer folds, at up to four times the default
//! coupler strength. Point `FILM_TEST_PACK` at a pack folder; every colour
//! positive in its `profiles/` is checked. Without it the test prints a note
//! and passes, unless `FILM_MODEL_REQUIRE_DATA=1`.

use std::path::PathBuf;

use film_model::couplers::{CouplerPlan, Couplers};
use film_model::curves::morphed_curves;
use film_model::data::profile::{Matrix, Profile};
use film_model::{Look, Output, StockData};

fn pack() -> Option<PathBuf> {
    let Some(pack) = std::env::var_os("FILM_TEST_PACK") else {
        if std::env::var("FILM_MODEL_REQUIRE_DATA").is_ok_and(|v| v == "1") {
            panic!("FILM_MODEL_REQUIRE_DATA=1 but FILM_TEST_PACK is not set");
        }
        eprintln!("note: FILM_TEST_PACK is not set; skipping");
        return None;
    };
    Some(PathBuf::from(pack))
}

/// The film's curves as the plan normalises them (minimum of each layer at 0).
fn normalized(look: &Look) -> Matrix {
    let mut m = morphed_curves(&look.film, &look.film_chemistry)
        .unwrap()
        .total;
    for c in 0..m.cols {
        let min = m
            .col(c)
            .into_iter()
            .filter(|v| !v.is_nan())
            .fold(f64::INFINITY, f64::min);
        for r in 0..m.rows {
            m.set(r, c, m.at(r, c) - min);
        }
    }
    m
}

fn slides(pack: &std::path::Path) -> Vec<(String, Look)> {
    let mut out = Vec::new();
    let mut paths: Vec<_> = std::fs::read_dir(pack.join("profiles"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    for path in paths {
        let Ok(film) = Profile::load(&std::fs::read(&path).unwrap()) else {
            continue;
        };
        if !film.is_positive() || film.channels() != 3 {
            continue;
        }
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        out.push((
            name,
            Look::new(film, Output::Scan, &StockData::default()).unwrap(),
        ));
    }
    out
}

#[test]
fn grey_referenced_slides_hold_greys_and_never_fold() {
    let Some(pack) = pack() else { return };
    let looks = slides(&pack);
    assert!(!looks.is_empty(), "no colour slides in {}", pack.display());
    for (name, look) in &looks {
        let norm = normalized(look);
        let le = &look.film.log_exposure;
        let (lo, hi) = (le[0], le[le.len() - 1]);
        for k in [1.0, 2.0, 4.0] {
            let c = Couplers {
                inhibition_samelayer: k,
                inhibition_interlayer: k,
                grey_referenced: true,
                ..Couplers::default()
            };
            let p = CouplerPlan::new(&c, &norm, le, true, Some(&look.film)).unwrap();
            let film = |lr: [f64; 3]| -> [f64; 3] {
                std::array::from_fn(|ch| p.curves_before[ch].eval(lr[ch]))
            };
            let dev = |lr: [f64; 3]| p.develop(lr, p.correction(film(lr)));
            let steps = 200;
            let at = |i: usize| lo + (hi - lo) * i as f64 / steps as f64;
            let mut worst_grey: f64 = 0.0;
            for i in 0..=steps {
                let lr = [at(i); 3];
                let (want, got) = (film(lr), dev(lr));
                for ch in 0..3 {
                    worst_grey = worst_grey.max((got[ch] - want[ch]).abs());
                }
            }
            assert!(worst_grey < 1e-9, "{name} x{k}: grey off by {worst_grey}");
            // Each layer against its own exposure, the others held at five
            // levels: never rising (a slide), never outside 0 to D_max.
            for others in [0.1, 0.3, 0.5, 0.7, 0.9].map(|f| lo + f * (hi - lo)) {
                for r in 0..3 {
                    let mut last = f64::INFINITY;
                    for i in 0..=steps {
                        let mut lr = [others; 3];
                        lr[r] = at(i);
                        let d = dev(lr)[r];
                        assert!(
                            d.is_finite() && d >= -1e-12 && d <= p.d_max[r] + 1e-12,
                            "{name} x{k}: layer {r} density {d}"
                        );
                        assert!(
                            d <= last + 1e-9,
                            "{name} x{k}: layer {r} folds at log E {} ({d} after {last})",
                            at(i)
                        );
                        last = d;
                    }
                }
            }
        }
        println!("{name}: greys exact, no fold at 1x, 2x, 4x");
    }
}

/// The switch on every colour slide: off always turns grey-referenced
/// couplers off; on turns them on with gammas that follow the film's dyes
/// when its presets give none (here no presets).
#[test]
fn grey_referenced_switch_follows_the_dyes() {
    let Some(pack) = pack() else { return };
    for (name, look) in slides(&pack) {
        let mut off = look.clone();
        off.couplers.grey_referenced = true;
        off.develop_grey_referenced(false).unwrap();
        assert!(!off.couplers.grey_referenced, "{name}");
        let mut on = look.clone();
        on.develop_grey_referenced(true).unwrap();
        if !film_model::couplers::crosstalk_applies(&look.film) {
            assert_eq!(on.couplers, look.couplers, "{name}");
            continue;
        }
        assert!(on.couplers.grey_referenced, "{name}");
        let side = film_model::couplers::side_absorption(&look.film).unwrap();
        let k = Couplers::GREY_REFERENCED_LEVEL * side / Couplers::REFERENCE_SIDE_ABSORPTION;
        for (got, class) in on.couplers.gammas().iter().zip(Couplers::POSITIVE_GAMMAS) {
            assert!((got - k * class).abs() < 1e-12, "{name}");
        }
        // Presets that turn them on keep their own gammas.
        let mut preset = look.clone();
        preset.couplers.grey_referenced = true;
        preset.develop_grey_referenced(true).unwrap();
        assert_eq!(preset.couplers, {
            let mut c = look.couplers.clone();
            c.grey_referenced = true;
            c
        });
        println!(
            "{name}: {} side absorption {side:.6}, level x {:.4}",
            look.film.info.stock, k
        );
        // An independent Python implementation on the template dyes. Other
        // packs' profiles differ a little.
        let python = [
            ("fujifilm_provia_100f", 0.147_391),
            ("fujifilm_velvia_50", 0.132_710),
            ("fujifilm_velvia_100", 0.063_190),
            ("kodak_kodachrome_64", 0.101_000),
        ];
        if let Some((_, want)) = python.iter().find(|(s, _)| *s == look.film.info.stock) {
            assert!((side - want).abs() < 0.003, "{name}: {side} against {want}");
        }
    }
}
