use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    let pack = demo.dir.join("Synthetic Profile Pack");
    fs::create_dir_all(&pack)?;
    let film = camera_profiles::synthetic_parts("Demo Daylight Film", "Demo Camera 100", 1.0);
    fs::write(pack.join("Daylight.dcp"), camera_profiles::write(&film))?;
    for (name, profile) in [
        ("Colour", "Adobe Color"),
        ("Daylight Film", "Demo Daylight Film"),
        ("Night Film", "Demo Night Film"),
        ("Plain", ""),
    ] {
        fs::write(
            pack.join(format!("{name}.lrtemplate")),
            format!(
                "s = {{ title = \"{name}\", type = \"Develop\", value = {{ settings = \
                 {{ Contrast2012 = 8, CameraProfile = \"{profile}\", Dehaze = 5 }} }} }}"
            ),
        )?;
    }
    client.execute("preset_import.open", json!({ "path": pack }))?;
    let shot = client.screenshot("03-preset-profile-review")?;
    let review = &shot["inspect"]["presets"]["import"];
    let profiles = &review["profiles"];
    check(
        profiles[0]["choice"] == "without"
            && profiles[1]["choice"] == "skip"
            && profiles[1]["detail"]
                .as_str()
                .is_some_and(|detail| detail.starts_with("Your photos are from "))
            && profiles[2]["choice"] == "without"
            && review["to_import"] == 3,
        "the profile review uses the catalog's cameras and offers all three defaults",
    )?;
    client.check_labelled("the preset profile review")?;
    client.call("ui.click", json!({ "id": "preset_import.profiles.uncovered" }))?;
    client.screenshot("03-preset-profile-choices")?;
    client.call("ui.click", json!({ "id": "preset_import.profiles.uncovered.keep" }))?;
    let changed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        changed["inspect"]["presets"]["import"]["to_import"] == 4,
        "keeping uncovered presets updates the import count",
    )?;
    client.execute("preset_import.close", json!({}))?;
    Ok(())
}
