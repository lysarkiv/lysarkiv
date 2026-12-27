//! Grid stacks (#320 step 3): a photo with two versions shows one cell with
//! a count badge; S opens the stack into a tinted cell per version, B puts
//! one exact version in the Quick Collection, and S closes it again.
use super::*;

pub(super) fn prepare(
    context: &LaunchContext<'_>,
    _only: bool,
) -> Result<Option<App>, Box<dyn Error>> {
    let folder = context.dir.join("stacks-photos");
    fs::create_dir_all(&folder)?;
    for (fixture, name) in [
        ("fujifilm-x-pro2-iso500-compressed.raf", "DSCF2001.raf"),
        ("fujifilm-gfx-50r-iso100-compressed.raf", "DSCF2002.raf"),
    ] {
        fs::copy(context.root.join(FIXTURES).join(fixture), folder.join(name))?;
    }
    Ok(Some(context.launch(
        "app-stacks.log",
        &context.dir.join("stacks.lysarkiv"),
        Some(&folder),
    )?))
}

fn stacks(inspect: &Value) -> &Value {
    &inspect["inspect"]["library"]["stacks"]
}

fn badges(inspect: &Value) -> Vec<String> {
    stacks(inspect)["badges"]
        .as_array()
        .map(|badges| {
            badges
                .iter()
                .filter_map(|badge| badge["badge"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn run(
    app: &mut App,
    context: &LaunchContext<'_>,
    _steps: &Steps,
) -> Result<(), Box<dyn Error>> {
    let mut client = Client::connect(app, context.dir)?;
    client.call("window.resize", json!({"width": 1440, "height": 900}))?;
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    client.execute("library.select", json!({"index": 0}))?;
    client.call("library.versions.new", json!({"name": "B&W"}))?;
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    client.execute("develop.black_white", json!({"enabled": true}))?;
    client.execute("view.grid", json!({}))?;
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;

    let closed = client.screenshot("stacks-closed")?;
    check(
        badges(&closed) == ["2"],
        "a photo with two versions shows one cell with a 2 badge",
    )?;
    check(
        stacks(&closed)["cells"] == 2,
        "the closed stack takes one cell",
    )?;

    client.execute("library.stack.toggle", json!({}))?;
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    let open = client.screenshot("stacks-open")?;
    check(
        badges(&open) == ["1/2", "2/2"],
        "S opens the stack into a cell per version",
    )?;
    check(stacks(&open)["cells"] == 3, "the open stack takes two cells")?;
    check(
        stacks(&open)["current_version"]["name"] == "B&W",
        "the current version's cell stays current",
    )?;
    check(
        open["inspect"]["library"]["photos"] == 2,
        "an open stack still counts as one photo",
    )?;

    client.execute("library.select", json!({"index": 0}))?;
    client.execute("library.collection.toggle", json!({}))?;
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    let collected = client.screenshot("stacks-collected")?;
    check(
        stacks(&collected)["badges"][0]["in_target"] == true
            && stacks(&collected)["badges"][1]["in_target"] == false,
        "B puts only the Original in the Quick Collection",
    )?;

    client.execute("library.stack.toggle", json!({}))?;
    let closed = client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    check(badges(&closed) == ["2"], "S closes the stack again")?;
    app.quit(&mut client)?;
    Ok(())
}
