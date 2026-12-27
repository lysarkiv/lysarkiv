use super::survey::survey;
use super::*;

pub(super) fn prepare(
    context: &LaunchContext<'_>,
    _only: bool,
) -> Result<Option<App>, Box<dyn Error>> {
    let _ = fs::remove_file(context.dir.join("control.json"));
    Ok(Some(context.launch(
        "app-relaunched.log",
        &context.dir.join(PRIMARY_ARCHIVE),
        None,
    )?))
}

pub(super) fn run(
    app: &mut App,
    context: &LaunchContext<'_>,
    steps: &Steps,
) -> Result<(), Box<dyn Error>> {
    relaunched(app, context.dir, context.folder, steps)
}

/// The second launch, without a folder, reopens where the first left off
/// (#315), as it kept it in `settings/session` in the archive: the view, the source
/// and the photo.
fn reopened(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    let path = dir.join(PRIMARY_ARCHIVE).join("settings/session");
    let saved: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
    let shot = client.screenshot("09-reopened")?;
    let inspect = &shot["inspect"];
    let source = &inspect["library"]["source"];
    let grid = &saved["grid"];
    eprintln!(
        "reopened: {} {} on {}",
        inspect["mode"], source["path"], inspect["library"]["current"]["file"]
    );
    check(
        saved["view"] == "develop" && inspect["mode"] == "develop",
        &format!("the relaunch reopens Develop ({})", saved["view"]),
    )?;
    check(
        source["kind"] == grid["source"]["kind"] && source["path"] == grid["source"]["path"],
        &format!("the relaunch reopens the source ({source})"),
    )?;
    let file = grid["current"]["path"]
        .as_str()
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str())
        .ok_or("the session keeps the current photo")?;
    check(
        inspect["library"]["current"]["file"] == file,
        &format!("the relaunch reopens {file}"),
    )?;
    let filter = &inspect["library"]["filter"];
    check(
        ["flags", "rating", "labels", "unreviewed", "availability"]
            .iter()
            .all(|part| filter[part] == grid["filter"][part]),
        &format!("the relaunch reopens the filter ({filter})"),
    )?;
    Ok(())
}

/// The second launch (#160): it reopens where the first left off (#315),
/// Develop shows the panes at the sizes the first launch left, and Compare
/// its filmstrip at its own default.
fn relaunched(
    app: &mut App,
    dir: &Path,
    folder: &Path,
    steps: &Steps,
) -> Result<(), Box<dyn Error>> {
    let mut client = Client::connect(app, dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    reopened(&mut client, dir)?;
    // 7. Survey, first, so the peak memory is the survey's.
    steps.time(super::survey::NAME, || survey(&mut client, folder, dir))?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.open", json!({}))?;
    let shot = client.screenshot("09-panes-relaunched")?;
    let panes = &shot["inspect"]["layout"]["panes"];
    eprintln!("relaunched: {panes}");
    check(
        shot["inspect"]["mode"] == "develop"
            && number(&panes["side"]["size"]) == Some(REMEMBERED_SIDE)
            && number(&panes["filmstrip"]["size"]) == Some(REMEMBERED_STRIP),
        "the next launch remembers Develop's pane sizes",
    )?;
    if client.call("ui.inspect", json!({}))?["library"]["photos"].as_u64() >= Some(2) {
        client.execute("view.grid", json!({}))?;
        client.execute("library.select", json!({ "index": 0 }))?;
        client.execute("library.compare", json!({}))?;
        let layout = client.call("ui.layout", json!({}))?;
        check(
            layout["view"] == "compare"
                && layout["panes"]["side"].is_null()
                && number(&layout["panes"]["filmstrip"]["size"]) == Some(80.0),
            &format!("Compare keeps its own filmstrip height: {layout}"),
        )?;
    }
    app.quit(&mut client)?;
    Ok(())
}
