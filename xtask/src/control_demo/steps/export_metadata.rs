use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    if demo.only {
        client.execute("library.select", json!({ "index": 0 }))?;
    }
    client.execute("export.open", json!({}))?;
    let before = client.call("ui.inspect", json!({}))?;
    let previous = before["export"]["metadata"].clone();
    client.call("ui.click", json!({ "id": "export.metadata" }))?;
    client.screenshot("04-export-metadata-choices")?;
    client.call("ui.click", json!({ "id": "export.metadata.2" }))?;
    let chosen = client.call("ui.inspect", json!({}))?;
    check(
        chosen["export"]["metadata"] == "copyright-and-contact-only",
        "the export privacy choice keeps copyright and creator",
    )?;
    let index = match previous.as_str() {
        Some("all") => 0,
        Some("all-except-location") => 1,
        Some("copyright-and-contact-only") => 2,
        Some("none") => 3,
        _ => return Err(format!("unknown export metadata choice: {previous}").into()),
    };
    client.call("ui.click", json!({ "id": "export.metadata" }))?;
    client.call("ui.click", json!({ "id": format!("export.metadata.{index}") }))?;
    client.call("ui.click", json!({ "id": "export.close" }))?;
    Ok(())
}
