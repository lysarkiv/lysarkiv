use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    panels(client)
}

/// Develop's panels (#106): Tab hides the side panel, Shift+Tab every
/// panel; both come back. Headings of the Develop panel collapse and
/// expand.
fn panels(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let layout = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["layout"].clone())
    };
    let shown = layout(client)?;
    check(
        shown["view"] == "develop"
            && shown["header"] == true
            && shown["side_panel"] == true
            && shown["filmstrip"] == true
            // LUT (#81), Transform and Effects (#189), Tone Curve (#248),
            // Calibration (#249), Profile (#254) and the disclosures
            // (#172, #189, #265) start collapsed.
            && shown["collapsed"] == json!(DEFAULT_COLLAPSED),
        &format!("Develop shows its panels: {shown}"),
    )?;
    client.execute("view.side_panel", json!({}))?;
    let side = layout(client)?;
    check(
        side["side_panel"] == false && side["header"] == true,
        "Tab hides the side panel",
    )?;
    client.execute("view.side_panel", json!({}))?;
    client.execute("view.toggle_panels", json!({}))?;
    let hidden = client.screenshot("03-panels-hidden")?;
    let hidden = &hidden["inspect"]["layout"];
    check(
        hidden["all_hidden"] == true
            && hidden["header"] == false
            && hidden["side_panel"] == false
            && hidden["filmstrip"] == false,
        &format!("Shift+Tab hides every panel: {hidden}"),
    )?;
    client.execute("view.toggle_panels", json!({}))?;
    check(layout(client)? == shown, "Shift+Tab shows the panels again")?;

    // A click on a heading collapses its sliders; `develop.section`
    // expands them all again.
    let sliders = |client: &mut Client, id: &str| -> Result<usize, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        Ok(found["widgets"].as_array().map_or(0, Vec::len))
    };
    check(
        sliders(client, "slider.detail.sharpen_")? == 4,
        "Sharpening shows its four sliders",
    )?;
    client.call("ui.click", json!({ "id": "develop.section.sharpening" }))?;
    // Lens starts collapsed (#204): toggled, it opens.
    client.execute("develop.section", json!({ "section": "lens" }))?;
    let collapsed = client.screenshot("03-sections-collapsed")?;
    let collapsed = &collapsed["inspect"]["layout"]["collapsed"];
    check(
        *collapsed
            == json!([
                "luts",
                "sharpening",
                "noise_reduction",
                "transform",
                "effects",
                "tone_curve",
                "color_grading",
                "calibration",
                "film",
                "profile",
                "presence_detail",
                "lens_vignetting",
                "lens_defringe",
                "effects_detail",
                "effects_grain",
                "color_mixer"
            ]),
        &format!("the clicked heading collapses and Lens opens: {collapsed}"),
    )?;
    check(
        sliders(client, "slider.detail.sharpen_")? == 0
            && sliders(client, "slider.detail.")? == 2
            && sliders(client, "slider.light.")? == 6,
        "a collapsed heading hides only its own sliders",
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "all", "expanded": true }),
    )?;
    check(
        layout(client)?["collapsed"] == json!([]),
        "every heading expands again",
    )?;
    for section in DEFAULT_COLLAPSED {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": false }),
        )?;
    }
    check(
        layout(client)? == shown,
        "the headings collapsed by default collapse again",
    )
}
