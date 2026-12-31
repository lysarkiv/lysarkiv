//! The slide meter's speed points (ISO 2240) on real slide profiles, against
//! the lab's own reading of the same developed neutral (lab notebook entry
//! 48). Needs the Negs pack (`negs-stocks-0.23.0`) unpacked: point
//! `FILM_TEST_PACK` at its folder. Without it the test prints a note and
//! passes, unless `FILM_MODEL_REQUIRE_DATA=1`.

#![cfg(feature = "film")]

use std::{fs, path::Path};

use film_model::data::presets::{CouplerPresets, GrainPresets, NeutralFilters};
use film_model::data::profile::Profile;
use film_model::data::table::SpectralTable;
use film_model::{ColourSpace, EnlargerFilters, Look, Output, Plan, StockData};
use render_core::film_match::SlideSpeed;

/// A new scan look's plan, grey-referenced couplers on, as the app builds it.
fn plan(pack: &Path, table: &SpectralTable, stock: &str) -> Plan {
    let read = |path: &str| fs::read(pack.join(path)).unwrap();
    let data = StockData {
        couplers: Some(CouplerPresets::load(&read("presets/couplers.toml")).unwrap()),
        grain: Some(GrainPresets::load(&read("presets/grain.toml")).unwrap()),
        neutral_filters: Some(
            NeutralFilters::load(&read("filters/neutral_print_filters.json")).unwrap(),
        ),
    };
    let profile = Profile::load(&read(&format!("profiles/{stock}.json"))).unwrap();
    let mut look = Look::new(profile, Output::Scan, &data).unwrap();
    look.input_space = ColourSpace::Srgb;
    look.develop_grey_referenced(true).unwrap();
    look.plan(table, &EnlargerFilters::default()).unwrap()
}

/// On ISO visual density the shadow point comes earlier than on green
/// Status A (the meter's reading before), and the speed points agree with
/// the lab's.
#[test]
fn slide_speed_reads_iso_visual_density() {
    let Some(pack) = std::env::var_os("FILM_TEST_PACK") else {
        assert!(
            std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref() != Ok("1"),
            "FILM_MODEL_REQUIRE_DATA=1 but FILM_TEST_PACK is not set"
        );
        eprintln!("note: FILM_TEST_PACK is not set; skipping");
        return;
    };
    let pack = Path::new(&pack);
    let npy = pack.join("luts/spectral_upsampling/arctic2026beta04_reflectance_xy_tc.npy");
    let table = SpectralTable::load(
        &fs::read(&npy).unwrap(),
        &fs::read(npy.with_extension("toml")).unwrap(),
    )
    .unwrap();
    // log H_m on visual density and on green Status A.
    for (stock, visual, green) in [
        ("fujifilm_velvia_50", -0.152, -0.130),
        ("fujifilm_provia_100f", -0.206, -0.167),
        ("kodak_kodachrome_64", -0.262, -0.174),
    ] {
        let plan = plan(pack, &table, stock);
        let speed = SlideSpeed::of(&plan).unwrap();
        assert!(
            (speed.log_h_m() - visual).abs() < 1e-3,
            "{stock}: {}",
            speed.log_h_m()
        );
        let curve: Vec<(f64, f64)> = (0..=800)
            .map(|i| {
                let log_e = -4.0 + 0.01 * f64::from(i);
                (log_e, plan.neutral_status_a(log_e).unwrap()[1])
            })
            .collect();
        let on_green = SlideSpeed::from_curve(&curve).unwrap();
        assert!((on_green.log_h_m() - green).abs() < 1e-3, "{stock}");
        assert!(speed.log_h_s < on_green.log_h_s, "{stock}");
    }
}
