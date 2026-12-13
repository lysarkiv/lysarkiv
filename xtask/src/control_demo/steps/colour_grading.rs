use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    colour_grading(client, &demo.dir.join("colour-grading"))
}

/// Colour Grading (#267): its heading opens on Shadows; a shadows and a
/// highlights tint (the second through the range buttons) re-run only the
/// final pass, are named on the collapsed heading and reach the export;
/// undone, the export is byte-identical. Its exports go to its own folder
/// and it changes no file or catalog row another step reads.
fn colour_grading(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "512";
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
    let grading = |shot: &Value| shot["inspect"]["color_grading"].clone();
    let settle =
        |client: &mut Client| client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }));

    show_panel_row(client, "develop.section.color_grading")?;
    let before = settle(client)?;
    check(
        grading(&before) == json!({ "view": "shadows", "changed": "" }),
        &format!("the photo starts ungraded ({})", grading(&before)),
    )?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;

    client.call("ui.click", json!({ "id": "develop.section.color_grading" }))?;
    client.execute(
        "develop.set",
        json!({ "color_grading.shadow_hue": 215, "color_grading.shadow_saturation": 35 }),
    )?;
    show_panel_row(client, "slider.color_grading.balance")?;
    let shadows = client.screenshot("03-grading-shadows")?;
    check(
        grading(&shadows)["changed"] == "Shadows",
        &format!("a shadows tint is named ({})", grading(&shadows)),
    )?;
    let (before_runs, after_runs) = (runs(&before), runs(&shadows));
    check(
        before_runs[..3] == after_runs[..3] && after_runs[3] > before_runs[3],
        "Colour Grading re-runs the final pass and nothing before it",
    )?;
    show_panel_row(client, "develop.color_grading.range.highlights")?;
    client.call(
        "ui.click",
        json!({ "id": "develop.color_grading.range.highlights" }),
    )?;
    client.execute(
        "develop.set",
        json!({ "color_grading.highlight_hue": 45, "color_grading.highlight_saturation": 25 }),
    )?;
    show_panel_row(client, "slider.color_grading.highlight_saturation")?;
    let split = client.screenshot("03-grading-highlights")?;
    check(
        grading(&split) == json!({ "view": "highlights", "changed": "Shadows, Highlights" }),
        &format!("the range buttons show Highlights ({})", grading(&split)),
    )?;
    client.check_labelled("Colour Grading")?;
    let toned = export_once(client, &dir.join("split"), EDGE)?;
    check(toned != plain, "the export follows the grading")?;

    for _ in 0..2 {
        client.execute("develop.undo", json!({}))?;
    }
    let undone = settle(client)?;
    check(
        undone["inspect"]["controls"] == before["inspect"]["controls"],
        "undo returns to the photo's settings",
    )?;
    let again = export_once(client, &dir.join("undone"), EDGE)?;
    check(
        again == plain,
        "undone, the export is byte-identical to the one before",
    )?;
    client.execute("develop.color_grading.view", json!({ "view": "shadows" }))?;
    client.execute(
        "develop.section",
        json!({ "section": "color_grading", "expanded": false }),
    )?;
    eprintln!("colour grading: shadows and highlights tinted, exported, undone");
    Ok(())
}
