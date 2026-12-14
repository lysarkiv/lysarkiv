use super::*;

const COPY: &str = "sidecar-demo.pef";

pub(super) fn prepare(context: &LaunchContext<'_>, _: bool) -> Result<Option<App>, Box<dyn Error>> {
    let folder = context.dir.join("sidecar-writing");
    fs::create_dir_all(&folder)?;
    let fixture = context.root.join(FIXTURES).join("pentax-k10d-iso100.pef");
    fs::copy(fixture, folder.join(COPY))?;
    let catalog = context.dir.join("sidecar-writing.sqlite3");
    Ok(Some(context.launch("app-sidecars.log", &catalog, Some(&folder))?))
}

pub(super) fn run(
    app: &mut App,
    context: &LaunchContext<'_>,
    _: &Steps,
) -> Result<(), Box<dyn Error>> {
    let mut client = Client::connect(app, context.dir)?;
    let photo = context.dir.join("sidecar-writing").join(COPY);
    let sidecar = photo.with_extension("xmp");
    client.call("window.resize", json!({"width": 1440, "height": 900}))?;
    let view = settle(&mut client)?;
    check(view["library"]["sidecars"]["auto_write"] == false, "sidecars are off by default")?;
    client.execute("library.select", json!({"index": 0}))?;
    client.execute("info.set", json!({"field": "title", "value": "A walk by the harbour"}))?;
    settle(&mut client)?;
    check(!sidecar.exists(), "an edit while off does not write a sidecar")?;

    client.execute("app.settings", json!({}))?;
    client.call(
        "ui.click",
        json!({"id": "settings.sidecars.auto", "window": "settings"}),
    )?;
    let shot = client.call(
        "ui.screenshot",
        json!({"name": "sidecars-settings", "window": "settings"}),
    )?;
    check(
        shot["inspect"]["library"]["sidecars"]["auto_write"] == true,
        "Settings enables sidecars for this catalog",
    )?;
    client.execute("app.settings", json!({"shown": false}))?;
    client.execute("info.set", json!({"field": "caption", "value": "Morning light on the water"}))?;
    settle(&mut client)?;
    let written = raw_loader::read_xmp_sidecar(&photo).ok_or("automatic save did not create an XMP sidecar")?;
    check(
        written.descriptive.title.as_deref() == Some("A walk by the harbour")
            && written.descriptive.caption.as_deref() == Some("Morning light on the water"),
        "automatic save writes current catalog metadata",
    )?;
    client.execute("library.keyword.assign", json!({"keywords": "Places > Harbour"}))?;
    settle(&mut client)?;
    check(
        raw_loader::read_xmp_sidecar(&photo).is_some_and(|xmp| xmp.descriptive.hierarchical_keywords == ["Places|Harbour"]),
        "the sidecar includes keyword paths",
    )?;

    let outside = fs::read_to_string(&sidecar)?.replace("Morning light on the water", "A caption from another app");
    fs::write(&sidecar, &outside)?;
    client.execute("info.set", json!({"field": "caption", "value": "Updated caption in the catalog"}))?;
    let view = settle(&mut client)?;
    check(
        view["library"]["sidecars"]["conflicts"] == json!([COPY])
            && fs::read_to_string(&sidecar)? == outside,
        "an outside edit is reported and the file is unchanged",
    )?;
    client.execute("info.edit", json!({"on": true}))?;
    client.screenshot("sidecars-conflict")?;
    client.execute("app.settings", json!({}))?;
    client.call(
        "ui.screenshot",
        json!({"name": "sidecars-resolve", "window": "settings"}),
    )?;
    client.call(
        "ui.click",
        json!({"id": "settings.sidecars.resolve", "window": "settings"}),
    )?;
    let view = settle(&mut client)?;
    check(view["library"]["sidecars"]["conflicts"] == json!([]), "the conflict was resolved")?;
    check(
        fs::read_to_string(photo.with_extension("xmp.pwl-backup"))? == outside,
        "the external edit was backed up before merging",
    )?;
    check(
        raw_loader::read_xmp_sidecar(&photo).is_some_and(|xmp| xmp.descriptive.caption.as_deref() == Some("Updated caption in the catalog")),
        "the resolution wrote the catalog's caption",
    )?;
    client.execute("app.settings", json!({"shown": false}))?;
    app.quit(&mut client)?;
    Ok(())
}

fn settle(client: &mut Client) -> Result<Value, Box<dyn Error>> {
    Ok(client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?["inspect"].clone())
}
