use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    crop_lens_and_reset_geometry(client)
}

/// In the crop tool (#170), Vertical (by `develop.set`) and the Lens
/// heading's checkbox apply live: the tool stays open, the crop stays
/// inside the corrected frame, Cancel takes them back and Done commits them
/// as one Crop step. Reset Geometry (#169), in the tool (where Cancel takes
/// it back) and by `develop.reset_geometry`, returns the framing to as shot
/// as one step and keeps the exposure; undo restores it.
fn crop_lens_and_reset_geometry(client: &mut Client) -> Result<(), Box<dyn Error>> {
    const CHECKBOX: &str = "develop.lens.profile";
    const VERTICAL: &str = "geometry.perspective_vertical";
    let settle = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(
            client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
                .clone(),
        )
    };
    let start = settle(client)?;
    let has_profile = start["lens"]["applied"] == true;
    let exposure = start["controls"]["light.exposure"].clone();
    let corrected = |client: &mut Client| -> Result<(), Box<dyn Error>> {
        client.execute("crop.toggle", json!({}))?;
        client.execute("develop.set", json!({ VERTICAL: -40 }))?;
        if has_profile {
            show_panel_row(client, "slider.geometry.distortion")?;
            client.call("ui.click", json!({ "id": CHECKBOX }))?;
        }
        Ok(())
    };
    let in_tool = |inspect: &Value, how: &str| -> Result<(), Box<dyn Error>> {
        check(
            inspect["crop"].is_object() && inspect["crop"]["changed"] == true,
            &format!("{how}: the crop tool stays open"),
        )?;
        check(
            inspect["framing"]["outline_outside"] == 0,
            &format!("{how}: the crop stays inside: {}", inspect["framing"]),
        )?;
        check(
            inspect["history"]["undo"] == start["history"]["undo"],
            &format!("{how}: nothing is recorded while cropping"),
        )
    };

    corrected(client)?;
    let shot = client.screenshot("03-crop-lens")?;
    let inspect = &shot["inspect"];
    eprintln!("crop lens: {}", inspect["framing"]);
    in_tool(inspect, "Vertical and the profile")?;
    check(
        inspect["framing"]["warp"][0] == -40.0
            && inspect["framing"]["warped"] == true
            && inspect["framing"]["lens_profile"] == false,
        &format!(
            "the crop tool shows Vertical −40 without the profile: {}",
            inspect["framing"]
        ),
    )?;
    if has_profile {
        check(
            inspect["lens"]["enabled"] == false,
            "the checkbox follows the tool",
        )?;
    }
    client.execute("crop.cancel", json!({}))?;
    let cancelled = settle(client)?;
    check(
        cancelled["crop"].is_null()
            && cancelled["framing"] == start["framing"]
            && cancelled["lens"] == start["lens"]
            && cancelled["history"] == start["history"],
        "Cancel takes Vertical and the profile back",
    )?;

    corrected(client)?;
    client.execute("crop.done", json!({}))?;
    let done = settle(client)?;
    check(
        done["history"]["undo"] == "Undo Crop"
            && done["framing"]["warp"][0] == -40.0
            && done["framing"]["lens_profile"] == false
            && done["framing"]["outline_outside"] == 0,
        &format!("Done commits them as one step: {}", done["framing"]),
    )?;

    client.execute("crop.toggle", json!({}))?;
    client.call("ui.click", json!({ "id": "crop.reset_geometry" }))?;
    let shot = client.screenshot("03-reset-geometry")?;
    let inspect = &shot["inspect"];
    check(
        inspect["crop"]["changed"] == true
            && inspect["crop"]["preset"] == "Original"
            && inspect["framing"]["warp"] == json!([0.0, 0.0, 0.0])
            && inspect["framing"]["lens_profile"] == has_profile
            && inspect["history"] == done["history"],
        &format!(
            "the crop tool's Reset Geometry previews as shot: {}",
            inspect["framing"]
        ),
    )?;
    client.execute("crop.cancel", json!({}))?;
    check(
        settle(client)?["framing"] == done["framing"],
        "Cancel takes Reset Geometry back",
    )?;

    client.execute("develop.reset_geometry", json!({}))?;
    let reset = settle(client)?;
    check(
        reset["history"]["undo"] == "Undo Reset Geometry"
            && reset["framing"] == start["framing"]
            && reset["controls"]["light.exposure"] == exposure,
        &format!(
            "Reset Geometry is one step back to as shot, keeping the exposure: {}",
            reset["framing"]
        ),
    )?;
    client.execute("edit.undo", json!({}))?;
    check(
        settle(client)?["framing"] == done["framing"],
        "undo restores the framing",
    )?;
    client.execute("edit.undo", json!({}))?;
    check(
        settle(client)?["framing"] == start["framing"],
        "and undo takes the crop step back",
    )
}
