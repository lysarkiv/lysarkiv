use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    black_white(client, &demo.dir.join("black-white"))
}

/// Black & White (#130): the button converts the photo, a filter and a mix
/// change re-run only the final pass, the export is grey, and off again the
/// export is byte-identical to the colour one.
fn black_white(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const TOGGLE: &str = "develop.black_white.enabled";
    const EDGE: &str = "512";
    const BLUE: f64 = -60.0;
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [
            &runs["source"],
            &runs["linear"],
            &runs["spatial"],
            &runs["final"],
        ]
        .map(|value| value.as_u64())
    };
    let state = |shot: &Value| shot["inspect"]["black_white"].clone();
    let grey = |jpeg: &[u8]| -> Result<bool, Box<dyn Error>> {
        let image = image::load_from_memory(jpeg)?.to_rgb8();
        Ok(image.pixels().all(|pixel| {
            let [r, g, b] = pixel.0.map(i16::from);
            (r - g).abs() <= 2 && (g - b).abs() <= 2
        }))
    };
    // The heading's row sits just below Colour's last slider.
    show_panel_row(client, "slider.color.saturation")?;
    let colour = client.screenshot("03-bw-before")?;
    check(
        state(&colour) == json!({ "enabled": false, "filter": "neutral" }),
        "the photo starts in colour",
    )?;
    let plain = export_once(client, &dir.join("colour"), EDGE)?;
    check(!grey(&plain)?, "the colour export is not grey")?;

    client.call("ui.click", json!({ "id": TOGGLE }))?;
    show_panel_row(client, "slider.black_white.magenta")?;
    let neutral = client.screenshot("03-bw-neutral")?;
    check(
        state(&neutral) == json!({ "enabled": true, "filter": "neutral" }),
        "the switch turns black & white on",
    )?;
    let toggle = client.call("ui.widgets", json!({ "contains": TOGGLE }))?;
    check(
        toggle["widgets"].as_array().is_some_and(|widgets| {
            widgets.iter().any(|widget| {
                widget["id"] == TOGGLE && widget["role"] == "switch" && widget["checked"] == true
            })
        }),
        &format!("Black & White is a switch, on (#264): {toggle}"),
    )?;
    check(
        neutral["inspect"]["history"]["undo"] == "Undo Black & White",
        "turning it on is one step",
    )?;
    let only_final = |before: &Value, after: &Value| {
        let (before, after) = (runs(before), runs(after));
        before[..3] == after[..3] && after[3] > before[3]
    };
    eprintln!(
        "black & white: stage runs {:?} -> {:?}",
        runs(&colour),
        runs(&neutral)
    );
    check(
        only_final(&colour, &neutral),
        "black & white re-runs the final pass and nothing before it",
    )?;

    client.execute("develop.black_white_filter", json!({ "filter": "red" }))?;
    let red = client.screenshot("03-bw-red")?;
    check(
        state(&red) == json!({ "enabled": true, "filter": "red" }),
        "the Red filter is chosen",
    )?;
    check(
        red["inspect"]["controls"]["black_white.red"].as_f64() > Some(0.0)
            && red["inspect"]["controls"]["black_white.blue"].as_f64() < Some(0.0),
        "the Red filter lightens red and darkens blue",
    )?;
    check(
        only_final(&neutral, &red),
        "a filter re-runs only the final pass",
    )?;
    let filtered = export_once(client, &dir.join("red"), EDGE)?;
    check(grey(&filtered)?, "the export is black and white")?;

    client.execute("develop.set", json!({ "black_white.blue": BLUE }))?;
    let custom = client.screenshot("03-bw-custom")?;
    check(
        state(&custom) == json!({ "enabled": true, "filter": "custom" }),
        "a mix slider makes a custom mix",
    )?;
    check(
        only_final(&red, &custom),
        "a mix change re-runs only the final pass",
    )?;
    let mixed = export_once(client, &dir.join("custom"), EDGE)?;
    check(
        grey(&mixed)? && mixed != filtered,
        "the export follows the mix",
    )?;

    // Off keeps the mix and shows the colour photo again.
    show_panel_row(client, "slider.color.saturation")?;
    client.call("ui.click", json!({ "id": TOGGLE }))?;
    let off = client.screenshot("03-bw-off")?;
    check(
        state(&off) == json!({ "enabled": false, "filter": "custom" })
            && off["inspect"]["controls"]["black_white.blue"].as_f64() == Some(BLUE),
        "off keeps the mix",
    )?;
    let again = export_once(client, &dir.join("off"), EDGE)?;
    check(
        again == plain,
        "off again the export is byte-identical to the colour one",
    )?;
    for _ in 0..4 {
        client.execute("develop.undo", json!({}))?;
    }
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        state(&undone) == json!({ "enabled": false, "filter": "neutral" })
            && undone["inspect"]["controls"] == colour["inspect"]["controls"],
        "undo returns to the colour photo's settings",
    )?;
    eprintln!("black & white: neutral, red, blue {BLUE:+}, off, undone");
    Ok(())
}
