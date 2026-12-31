// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Crosstalk development on real profiles: the ratios derived from the dyes
//! against an independent Python implementation, and which films it applies
//! to. Needs the Negs pack's profiles: point `FILM_TEST_PACK` at the pack
//! folder. Without it the tests print a note and pass, unless
//! `FILM_MODEL_REQUIRE_DATA=1`.

use std::path::PathBuf;

use film_model::couplers::{Couplers, crosstalk_applies, records_complements, status_a_crosstalk};
use film_model::data::profile::Profile;
use film_model::{Look, Output, StockData};

/// (stock, the film's maximum normalised density per layer, R[receiver][donor]).
type Reference = (&'static str, [f64; 3], [[f64; 3]; 3]);

const REFERENCE: [Reference; 2] = [
    (
        "fujifilm_velvia_50",
        [3.258386, 3.706114, 3.605924],
        [
            [0.0, 0.167431, 0.014509],
            [0.172869, 0.0, 0.166325],
            [0.071327, 0.212723, 0.0],
        ],
    ),
    (
        "fujifilm_provia_100f",
        [2.553693, 2.546964, 2.073881],
        [
            [0.0, 0.170611, 0.030549],
            [0.210899, 0.0, 0.095696],
            [0.161583, 0.215214, 0.0],
        ],
    ),
];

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

fn load(pack: &std::path::Path, stock: &str) -> Profile {
    let bytes = std::fs::read(pack.join(format!("profiles/{stock}.json"))).unwrap();
    Profile::load(&bytes).unwrap()
}

/// The crosstalk strength a scanned look of `stock` gets with the switch.
fn strength(pack: &std::path::Path, stock: &str, on: bool) -> Option<f64> {
    let mut look = Look::new(load(pack, stock), Output::Scan, &StockData::default()).unwrap();
    look.develop_crosstalk(on);
    look.couplers.crosstalk_strength
}

#[test]
fn crosstalk_ratios_match_the_reference() {
    let Some(pack) = pack() else { return };
    for (stock, d_max, want) in REFERENCE {
        let r = status_a_crosstalk(&load(&pack, stock), d_max.map(|v| 0.5 * v)).unwrap();
        for (got, w) in r.iter().flatten().zip(want.iter().flatten()) {
            assert!((got - w).abs() < 1e-4, "{stock}: {r:?} against {want:?}");
        }
        println!("{stock}: {r:.4?}");
    }
}

/// Slides record red, green and blue; colour infrared films record other
/// colours and keep spektrafilm's couplers.
#[test]
fn crosstalk_applies_to_true_colour_slides_only() {
    let Some(pack) = pack() else { return };
    for stock in [
        "fujifilm_velvia_50",
        "fujifilm_provia_100f",
        "kodak_kodachrome_64",
        "kodak_ektachrome_100",
    ] {
        assert!(crosstalk_applies(&load(&pack, stock)), "{stock}");
        assert_eq!(
            strength(&pack, stock, true),
            Some(Couplers::CROSSTALK_STRENGTH)
        );
        assert_eq!(strength(&pack, stock, false), Some(0.0));
    }
    for stock in [
        "fotufilm_infrared_color",
        "kodak_aerochrome_1443",
        "kodak_portra_400",
    ] {
        let film = load(&pack, stock);
        assert!(
            stock == "kodak_portra_400" || !records_complements(&film),
            "{stock}"
        );
        assert!(!crosstalk_applies(&film), "{stock}");
        assert_eq!(strength(&pack, stock, true), None, "{stock}");
    }
}
