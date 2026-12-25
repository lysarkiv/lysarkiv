use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    film_look(client)
}

/// A film look (#478) is a group of its own: Copy Settings and Save
/// Preset list Film, ticked by default like the LUT. There is no Film
/// panel yet (#481), so the open photo has no film look to show.
fn film_look(client: &mut Client) -> Result<(), Box<dyn Error>> {
    const FILM: &str = "settings.group.film";
    client.execute("settings.copy", json!({}))?;
    client.screenshot("03-film-copy-settings")?;
    let found = client.call("ui.widgets", json!({ "contains": FILM }))?;
    check(
        found["widgets"].as_array().is_some_and(|widgets| {
            widgets
                .iter()
                .any(|widget| widget["id"] == FILM && widget["checked"] == true)
        }),
        "Copy Settings lists Film, ticked",
    )?;
    client.check_labelled("the Copy Settings dialog")?;
    client.call("ui.click", json!({ "id": "settings.cancel" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;

    client.execute("develop.preset.new", json!({}))?;
    let dialog = client.screenshot("03-film-save-preset")?;
    check(
        dialog["inspect"]["presets"]["panel"]["dialog"]["parts"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|part| part == "film")),
        "Save Preset ticks Film",
    )?;
    client.call("ui.click", json!({ "id": "preset.dialog.cancel" }))?;
    let closed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        closed["inspect"]["presets"]["panel"]["dialog"].is_null(),
        "Cancel closes the Save Preset dialog",
    )?;
    Ok(())
}
