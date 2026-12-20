use std::process::Command;

use serde_json::Value;

#[test]
fn cli_reports_drift_for_both_recipes_on_one_camera() {
    // Process 4 added the base tone curve, so this comparison must measure drift.
    let report = report_for("3", "4", "K10D");
    assert_eq!(report["old_process"], 3);
    assert_eq!(report["new_process"], 4);
    let rows = assert_drift(&report, "K10D", 3872, 2592);
    assert_ne!(rows[0]["mean_delta_e00"], rows[1]["mean_delta_e00"]);
}

#[test]
fn cli_detects_process_18_exposure_bias_correction() {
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
    assert_eq!(rows.len(), 2);
    for (row, recipe) in rows.iter().zip(["defaults", "typical"]) {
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
    rows
}
