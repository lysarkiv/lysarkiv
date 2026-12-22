use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    settings_previews(client)
}

/// Settings ▸ Previews (#441): which photos on this Mac keep a stored
/// preview, the space for previews and Clear Previews…. Chooses *All
/// photos* and Unlimited for `settings-previews.png`, then goes back to the
/// defaults with Settings closed.
fn settings_previews(client: &mut Client) -> Result<(), Box<dyn Error>> {
    client.execute("app.settings", json!({"shown": true}))?;
    client.call("ui.click", json!({ "id": "settings.nav.previews" }))?;
    let previews = client.call("ui.inspect", json!({}))?["settings"]["previews"].clone();
    check(
        previews["local"] == "viewed" && previews["unlimited"] == false,
        &format!("Photos I've viewed and 20 GB by default: {previews}"),
    )?;
    client.call("ui.click", json!({ "id": "settings.previews.local.all" }))?;
    client.call("ui.click", json!({ "id": "settings.previews.unlimited" }))?;
    // The background pass makes the rest; Settings shows what they use.
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let library = client.call("ui.inspect", json!({}))?["library"]["offline_previews"].clone();
        let local = &library["local"];
        if library["settled"] == true
            && library["unlimited"] == true
            && local["setting"] == "all"
            && local["previews"] == local["photos"]
        {
            break;
        }
        check(
            Instant::now() < deadline,
            &format!("every photo on this Mac gets its preview: {library}"),
        )?;
        std::thread::sleep(Duration::from_millis(100));
    }
    let shot = client.call("ui.screenshot", json!({ "name": "settings-previews" }))?;
    let previews = &shot["inspect"]["settings"]["previews"];
    check(
        previews["local"] == "all"
            && previews["unlimited"] == true
            && previews["usage"]
                .as_str()
                .is_some_and(|usage| usage.contains("on this Mac")),
        &format!("Settings shows All photos, Unlimited and the space used: {previews}"),
    )?;
    client.execute("library.previews.local", json!({"store": "viewed"}))?;
    client.execute("library.previews.budget", json!({"gb": 20}))?;
    client.execute("app.settings", json!({"shown": false}))?;
    Ok(())
}
