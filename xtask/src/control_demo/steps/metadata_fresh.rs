use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    client.execute("library.select", json!({"index": 0}))?;
    client.execute("view.info", json!({"shown": true}))?;
    let report = client.call("ui.inspect", json!({}))?;
    let state = report["info"]["sections"].as_array().into_iter().flatten()
        .flat_map(|section| section["rows"].as_array().into_iter().flatten())
        .find(|row| row["label"] == "Sidecar state");
    check(state.is_some(), "Info reports the sidecar's read state")?;
    client.call("ui.scroll", json!({"id": "info.rows", "dx": 0, "dy": -2400}))?;
    client.screenshot("01-metadata-sidecar-state")?;
    client.call("ui.scroll", json!({"id": "info.rows", "dx": 0, "dy": 2400}))?;
    client.execute("view.info", json!({"shown": false}))?;
    client.execute("library.import.open", json!({"path": demo.folder}))?;
    let report = client.call("ui.inspect", json!({}))?;
    check(report["library"]["import"]["sheet"]["adopt_file_culling"] == true,
        "first-index ratings and labels are checked by default")?;
    client.screenshot("01-metadata-import-option")?;
    client.execute("library.import.file_culling", json!({"on": false}))?;
    let report = client.call("ui.inspect", json!({}))?;
    check(report["library"]["import"]["sheet"]["adopt_file_culling"] == false,
        "the import option can be disabled")?;
    client.execute("library.import.file_culling", json!({"on": true}))?;
    client.execute("library.import.cancel", json!({}))?;
    Ok(())
}
