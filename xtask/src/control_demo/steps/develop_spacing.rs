use super::process::to_grid;
use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    // The default fixture set has one photo seeded on process 7.
    if demo.outdated.is_none() || demo.photos < 3 {
        eprintln!("develop spacing: skipped without the older process fixture");
        return Ok(());
    }
    let client = demo.client.as_mut().expect("connected demo");
    to_grid(client)?;
    let mut found = false;
    for index in 0..demo.photos {
        client.execute("library.select", json!({ "index": index }))?;
        if client.call("ui.inspect", json!({}))?["process_version"] == 7 {
            found = true;
            break;
        }
    }
    check(found, "the archive has the seeded process 7 photo")?;
    client.execute("library.open", json!({}))?;
    let was_open = widget(client, "develop.section.noise_reduction")?["expanded"] == true;
    client.execute(
        "develop.section",
        json!({ "section": "noise_reduction", "expanded": true }),
    )?;
    let inspect = client.call("ui.inspect", json!({}))?;
    let side = &inspect["layout"]["panes"]["side"];
    let previous = side["size"].as_f64().ok_or("no side panel width")?;
    let narrow = side["default"].as_f64().ok_or("no minimum panel width")?;
    let max = side["max"].as_f64().ok_or("no maximum panel width")?;
    let normal = 360.0_f64.min(max);
    check(normal > narrow, "the window fits both panel widths")?;

    for (width, name) in [(narrow, "narrow"), (normal, "normal")] {
        client.execute("view.pane_size", json!({ "pane": "side", "size": width }))?;
        show_panel_row(client, "slider.detail.noise_color_smoothness")?;
        client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
        let heading = widget(client, "develop.section.noise_reduction")?;
        let update = widget(client, "develop.update_process")?;
        let smoothness = widget(client, "slider.detail.noise_color_smoothness")?;
        check(
            heading["label"] == "NOISE REDUCTION"
                && update["enabled"] == true
                && smoothness["enabled"] == false,
            "the Noise Reduction title, Update button and disabled Smoothness slider are in view",
        )?;
        let shot = client.screenshot(&format!("03-develop-spacing-{name}"))?;
        check(
            shot["inspect"]["layout"]["panes"]["side"]["size"] == width,
            &format!("the {name} panel is {width}px wide"),
        )?;
    }
    client.execute(
        "view.pane_size",
        json!({ "pane": "side", "size": previous }),
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "noise_reduction", "expanded": was_open }),
    )?;
    Ok(())
}
