use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let Some(source) = lysarkiv_env::var_os("LYSARKIV_FILM_PACK") else {
        if std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref() == Ok("1") {
            return Err("Set LYSARKIV_FILM_PACK to the starter pack ZIP.".into());
        }
        eprintln!("Skipping the Film panel demo: set LYSARKIV_FILM_PACK to the starter pack ZIP.");
        return Ok(());
    };
    let client = demo.client.as_mut().expect("connected demo");
    if demo.only {
        client.execute("library.open", json!({}))?;
    }
    let panel = "develop.section.film";
    client.execute(
        "develop.section",
        json!({"section": "film", "expanded": true}),
    )?;
    show_panel_row(client, panel)?;
    client.call("ui.scroll", json!({"id": panel, "dx": 0, "dy": -2000}))?;
    let empty = client.screenshot("03-film-panel-empty")?;
    check(
        empty["inspect"]["film"]["look"].is_null(),
        "Film starts with no recipe",
    )?;
    let pack = demo.dir.join("film-starter.zip");
    fs::copy(source, &pack)?;
    client.execute("film.pack.install", json!({"path": pack}))?;
    let inspect = client.call("ui.inspect", json!({}))?;
    let stock = inspect["film"]["stocks"]
        .as_array()
        .and_then(|stocks| {
            stocks
                .iter()
                .find(|stock| stock["name"] == "Kodak Portra 400")
        })
        .ok_or("The starter pack did not install Portra 400.")?;
    client.execute("develop.film.stock", json!({"sha256": stock["sha256"]}))?;
    client.execute(
        "develop.film.set",
        json!({"exposure_ev": 0.5, "diffusion": 25}),
    )?;
    // Scroll past the other sections so Film's controls and status fit.
    show_panel_row(client, panel)?;
    client.call("ui.scroll", json!({"id": panel, "dx": 0, "dy": -2000}))?;
    let edit = client.screenshot("03-film-panel-stock")?;
    let look = &edit["inspect"]["film"]["look"];
    check(
        look["stock"]["name"] == "Kodak Portra 400"
            && look["paper"]["name"]
                .as_str()
                .is_some_and(|name| name.contains("Endura"))
            && look["exposure_ev"] == 0.5
            && look["diffusion"] == 25.0,
        "Film selects the usual paper and edits camera exposure and diffusion",
    )?;
    client.execute("film.pack.remove", json!({"id": "starter-1.0.0"}))?;
    client.execute(
        "develop.section",
        json!({"section": "film", "expanded": false}),
    )?;
    show_panel_row(client, "develop.film.summary")?;
    let missing = client.screenshot("03-film-panel-missing")?;
    check(
        missing["inspect"]["film"]["status"] == "missing"
            && &missing["inspect"]["film"]["look"] == look,
        "Removing the pack reports missing data and keeps the recipe",
    )?;
    let summary = client.call("ui.widgets", json!({"contains": "develop.film.summary"}))?;
    check(
        summary["widgets"].as_array().is_some_and(|widgets| {
            widgets.iter().any(|widget| {
                widget["id"] == "develop.film.summary" && widget["label"] == "Missing"
            })
        }),
        "The collapsed Film heading shows Missing",
    )?;
    client.execute("edit.undo", json!({}))?;
    client.execute("edit.undo", json!({}))?;
    fs::remove_file(pack)?;
    Ok(())
}
