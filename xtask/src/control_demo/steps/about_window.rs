use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    let pack = std::env::var_os("PHOTO_WORKFLOW_FILM_PACK");
    if let Some(path) = &pack {
        let path = path.to_str().ok_or("The film pack path is not UTF-8")?;
        client.execute("film.pack.install", json!({ "path": path }))?;
    }
    for theme in ["graphite", "warm"] {
        client.call("ui.theme", json!({ "name": theme }))?;
        if cfg!(target_os = "macos") && theme == "graphite" {
            client.call("ui.about_menu", json!({}))?;
        } else {
            client.execute("app.about", json!({}))?;
        }
        let state = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        check(
            state["inspect"]["about"]["open"] == true,
            "the application menu opens About Lysarkiv",
        )?;
        for page in ["overview", "acknowledgements", "licence"] {
            if page != "overview" {
                client.execute("app.about", json!({ "page": page }))?;
            }
            let name = format!("about-{theme}-{page}.png");
            let shot = client.call("ui.about_screenshot", json!({ "name": name }))?;
            check_image(&demo.dir.join(name), &shot)?;
            let about = &shot["about"];
            check(
                about["page"] == page
                    && about["logo_visible"] == (page == "overview")
                    && about["version"].as_str().is_some_and(|v| !v.is_empty())
                    && about["build"].as_str().is_some_and(|v| !v.is_empty())
                    && about["runtime_notices"].as_u64().is_some_and(|v| v > 0),
                &format!("About shows {page} in {theme}"),
            )?;
        }
        client.execute("app.about", json!({ "shown": false }))?;
    }
    client.call("ui.theme", json!({ "name": "graphite" }))?;
    let state = client.call("ui.inspect", json!({}))?;
    check(state["about"]["open"] == false, "About closes")?;
    if pack.is_some() {
        let packs = state["film"]["packs"].as_array().ok_or("No film pack list")?;
        check(packs.len() == 1, "the About demo installed one film pack")?;
        client.execute("film.pack.remove", json!({ "id": packs[0]["id"] }))?;
    }
    Ok(())
}
