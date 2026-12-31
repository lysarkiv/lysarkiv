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
