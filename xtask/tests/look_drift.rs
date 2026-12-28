use std::path::Path;
use std::process::Command;

use serde_json::Value;

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../fixtures/raw_test_guard.rs"
));

const RAW_FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixtures/raw");
const RAW_FIXTURE_SUMS: &str = include_str!("../../fixtures/raw/SHA256SUMS");

#[test]
fn cli_reports_drift_for_every_recipe_on_one_camera() {
    require_raw_fixtures!(@in_dir Path::new(RAW_FIXTURES), RAW_FIXTURE_SUMS, ["pentax-k10d-iso100.pef"]);
    // Process 4 added the base tone curve, so this comparison must measure drift.
    let report = report_for("3", "4", "K10D");
    assert_eq!(report["old_process"], 3);
    assert_eq!(report["new_process"], 4);
    let rows = assert_drift(&report, "K10D", 3872, 2592);
    assert_ne!(rows[0]["mean_delta_e00"], rows[1]["mean_delta_e00"]);
}

#[test]
fn cli_detects_process_18_exposure_bias_correction() {
    require_raw_fixtures!(@in_dir Path::new(RAW_FIXTURES), RAW_FIXTURE_SUMS, ["fujifilm-x-pro2-iso500-compressed.raf"]);
    let camera = "X-Pro2 (synthetic bias)";
    let report = report_for("17", "18", camera);
    assert_drift(&report, camera, 6000, 4000);
}

fn report_for(old: &str, new: &str, camera: &str) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["look-drift", old, new, "--only", camera, "--offline"])
        .output()
        .expect("run look-drift");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("JSON report")
}

fn assert_drift<'a>(report: &'a Value, camera: &str, width: u32, height: u32) -> &'a [Value] {
    let rows = report["rows"].as_array().expect("report rows");
    assert_eq!(rows.len(), 3);
    for (row, recipe) in rows.iter().zip(["defaults", "typical", "film"]) {
        assert_eq!(row["camera"], camera);
        assert_eq!(row["recipe"], recipe);
        assert_eq!(row["width"], width);
        assert_eq!(row["height"], height);
        assert_eq!(row["byte_identical"], false);
        assert_eq!(row["within_tolerance"], false);
        let mean = row["mean_delta_e00"].as_f64().expect("mean drift");
        let max = row["max_delta_e00"].as_f64().expect("max drift");
        assert!(mean > 0.5 && max > mean, "{row}");
    }
    // Only the film recipe has a film look (#478). No build renders film
    // yet, so it says why and renders exactly as the typical recipe.
    assert!(rows[0]["film_not_rendered"].is_null());
    assert!(rows[1]["film_not_rendered"].is_null());
    assert!(
        rows[2]["film_not_rendered"]
            .as_str()
            .is_some_and(|why| why.starts_with("Film simulation is not available")),
        "{}",
        rows[2]
    );
    for key in ["mean_delta_e00", "max_delta_e00"] {
        assert_eq!(rows[2][key], rows[1][key], "{key}");
    }
    rows
}
