use super::compare::compare_settled;
use super::*;

pub(super) fn prepare(
    context: &LaunchContext<'_>,
    _only: bool,
) -> Result<Option<App>, Box<dyn Error>> {
    let folder = context.dir.join("versions-photos");
    fs::create_dir_all(&folder)?;
    fs::copy(
        context
            .root
            .join(FIXTURES)
            .join("fujifilm-x-pro2-iso500-compressed.raf"),
        folder.join("DSCF1234.raf"),
    )?;
    Ok(Some(context.launch(
        "app-versions.log",
        &context.dir.join("versions.lysarkiv"),
        Some(&folder),
    )?))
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
    let original = client.call("library.versions.list", json!({}))?["versions"][0]["id"].clone();
    let created = client.call("library.versions.new", json!({}))?;
    let copy = created["open"].clone();
    check(
        copy.is_string() && copy != original,
        "New Version opens a different look of the same original",
    )?;
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    client.call("library.versions.rename", json!({"name": "B&W"}))?;
    client.execute("develop.black_white", json!({"enabled": true}))?;
    let developed = client.screenshot("versions-develop")?;
    check(
        developed["inspect"]["version_name"] == "B&W",
        "the Develop header names the open version",
    )?;
    check(
        developed["inspect"]["black_white"]["enabled"] == true,
        "the version is black and white",
    )?;

    let output = context.dir.join("versions-export");
    fs::create_dir_all(&output)?;
    client.execute("export.open", json!({}))?;
    client.execute("export.choose_folder", json!({"path": output}))?;
    client.execute(
        "export.profile.save",
        json!({"name": "Versions demo", "template": "{original}-{version}", "size": "768"}),
    )?;
    let exporting = client.screenshot("versions-export")?;
    check(
        exporting["inspect"]["export"]["example"] == "DSCF1234-B&W.jpg",
        "the template uses the open version's name",
    )?;
    client.execute("export.profile.delete", json!({}))?;
    client.execute("export.start", json!({}))?;
    let deadline = Instant::now() + Duration::from_millis(SETTLE_TIMEOUT_MS);
    while !output.join("DSCF1234-B&W.jpg").is_file() {
        let inspect = client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
        check(
            inspect["inspect"]["export"]["running"] == true
                || output.join("DSCF1234-B&W.jpg").is_file(),
            "the version was exported under that name",
        )?;
        check(
            Instant::now() < deadline,
            "the version export did not finish",
        )?;
        std::thread::sleep(Duration::from_millis(100));
    }

    client.call(
        "library.versions.compare",
        json!({"id": original, "right": copy}),
    )?;
    let sides = compare_settled(&mut client, "compare versions of DSCF1234")?;
    check(
        sides.names()
            == (
                "DSCF1234.raf (Original)".into(),
                "DSCF1234.raf (B&W)".into(),
            ),
        "Compare labels the two versions of the same file",
    )?;
    client.screenshot("versions-compare")?;
    app.quit(&mut client)?;
    Ok(())
}
