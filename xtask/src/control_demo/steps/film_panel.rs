use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let Some(source) = std::env::var_os("PHOTO_WORKFLOW_FILM_PACK") else {
        if std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref() == Ok("1") {
            return Err("Set PHOTO_WORKFLOW_FILM_PACK to the starter pack ZIP.".into());
        }
        eprintln!("Skipping the Film panel demo: set PHOTO_WORKFLOW_FILM_PACK to the starter pack ZIP.");
        return Ok(());
    };
    let client = demo.client.as_mut().expect("connected demo");
    if demo.only {
        client.execute("library.open", json!({}))?;
    }
    let panel = "develop.film.panel";
    show_panel_row(client, panel)?;
    client.call("ui.click", json!({"id": panel}))?;
    client.call("ui.scroll", json!({"id": panel, "dx": 0, "dy": -2000}))?;
    let empty = client.screenshot("03-film-panel-empty")?;
    let mib = |inspect: &Value| {
        number(&inspect["inspect"]["memory"]["resident"]).unwrap_or(0.0) / (1024.0 * 1024.0)
    };
    let resident_before = mib(&empty);
    check(empty["inspect"]["film"]["look"].is_null(), "Film starts with no recipe")?;
    let pack = demo.dir.join("film-starter.zip");
    fs::copy(source, &pack)?;
    client.execute("film.pack.install", json!({"path": pack}))?;
    let inspect = client.call("ui.inspect", json!({}))?;
    let stock = inspect["film"]["stocks"].as_array()
        .and_then(|stocks| stocks.iter().find(|stock| stock["name"] == "Kodak Portra 400"))
        .ok_or("The starter pack did not install Portra 400.")?;
    client.execute("develop.film.stock", json!({"sha256": stock["sha256"]}))?;
    client.execute("develop.film.set", json!({"exposure_ev": 0.5, "diffusion": 25}))?;
    // The screenshot waits for the stock previews (#481), as it waits for
    // the photo. Scroll on from the Stock row so all five previews fit.
    show_panel_row(client, "develop.film.stock")?;
    client.call("ui.scroll", json!({"id": "develop.film.stock", "dx": 0, "dy": -450}))?;
    let previews = client.screenshot("03-film-panel-previews")?;
    let stocks = previews["inspect"]["film"]["previews"]["stocks"].as_array();
    check(
        stocks.is_some_and(|stocks| {
            stocks.len() == 5
                && stocks.iter().all(|stock| stock["state"] == "ready")
                && stocks.iter().filter(|stock| stock["selected"] == true).count() == 1
        }),
        "Film shows the photo on each stock, with the chosen one marked",
    )?;
    // To the Library and back to the same photo: the previews return.
    client.execute("view.grid", json!({}))?;
    client.execute("view.develop", json!({}))?;
    let back = client.call("ui.settle", json!({}))?;
    check(
        back["inspect"]["film"]["previews"]["stocks"]
            .as_array()
            .is_some_and(|stocks| stocks.len() == 5 && stocks.iter().all(|stock| stock["state"] == "ready")),
        "Film shows the previews again after a trip to the Library",
    )?;
    // Film is the last section. Scroll from its heading so the controls
    // and status fit in the shot, even without other slider labels in view.
    show_panel_row(client, panel)?;
    client.call("ui.scroll", json!({"id": panel, "dx": 0, "dy": -2000}))?;
    let edit = client.screenshot("03-film-panel-stock")?;
    let look = &edit["inspect"]["film"]["look"];
    check(
        look["stock"]["name"] == "Kodak Portra 400"
            && look["paper"]["name"].as_str().is_some_and(|name| name.contains("Endura"))
            && look["exposure_ev"] == 0.5
            && look["diffusion"] == 25.0,
        "Film selects the usual paper and edits camera exposure and diffusion",
    )?;
    client.execute("film.pack.remove", json!({"id": "starter-1.0.0"}))?;
    show_panel_row(client, panel)?;
    client.call("ui.scroll", json!({"id": panel, "dx": 0, "dy": -2000}))?;
    let missing = client.screenshot("03-film-panel-missing")?;
    check(
        missing["inspect"]["film"]["status"] == "missing" && &missing["inspect"]["film"]["look"] == look,
        "Removing the pack reports missing data and keeps the recipe",
    )?;
    client.execute("edit.undo", json!({}))?;
    client.execute("edit.undo", json!({}))?;
    show_panel_row(client, panel)?;
    client.call("ui.click", json!({"id": panel}))?;
    let closed = client.call("ui.settle", json!({}))?;
    eprintln!(
        "film panel: resident {resident_before:.0} MiB before the previews, {:.0} MiB with \
         them, {:.0} MiB after closing the panel",
        mib(&previews),
        mib(&json!({"inspect": closed["inspect"]})),
    );
    fs::remove_file(pack)?;
    Ok(())
}
