use std::process::Command;

use serde_json::Value;

#[test]
fn cli_reports_drift_for_both_recipes_on_one_camera() {
    // Process 4 added the base tone curve, so this comparison must measure drift.
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["look-drift", "3", "4", "--only", "K10D", "--offline"])
        .output()
        .expect("run look-drift");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("JSON report");
    assert_eq!(report["old_process"], 3);
    assert_eq!(report["new_process"], 4);
    let rows = report["rows"].as_array().expect("report rows");
    assert_eq!(rows.len(), 2);
    for (row, recipe) in rows.iter().zip(["defaults", "typical"]) {
        assert_eq!(row["camera"], "K10D");
        assert_eq!(row["recipe"], recipe);
        assert_eq!(row["width"], 3872);
        assert_eq!(row["height"], 2592);
        assert_eq!(row["byte_identical"], false);
        assert_eq!(row["within_tolerance"], false);
        let mean = row["mean_delta_e00"].as_f64().expect("mean drift");
        let max = row["max_delta_e00"].as_f64().expect("max drift");
        assert!(mean > 0.5 && max > mean, "{row}");
    }
    assert_ne!(rows[0]["mean_delta_e00"], rows[1]["mean_delta_e00"]);
}
