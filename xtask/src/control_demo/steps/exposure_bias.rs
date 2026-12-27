use super::*;

const COPY: &str = "synthetic-exposure-bias.raf";

pub(super) fn prepare(
    context: &LaunchContext<'_>,
    _only: bool,
) -> Result<Option<App>, Box<dyn Error>> {
    use catalog_sqlite::EditCatalog;
    use develop_settings::{DevelopSettings, EditDocument, EditHistory};

    let folder = context.dir.join("exposure-bias");
    fs::create_dir_all(&folder)?;
    let source = context
        .root
        .join(FIXTURES)
        .join(dynamic_range::DYNAMIC_RANGE_FIXTURE);
    let mut bytes = fs::read(source)?;
    // Public fixture pixels, synthetic metadata: no private capture is copied.
    raw_loader::set_raw_exposure_bias(&mut bytes, -2.72).ok_or("no RAF bias record")?;
    let path = folder.join(COPY);
    fs::write(&path, bytes)?;
    let catalog = context.dir.join("exposure-bias.lysarkiv");
    let mut edits = EditCatalog::open(&seed_archive(&catalog)?)?;
    let photo = edits.photo_for_source(&path)?;
    edits.save(
        &photo,
        &EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V17,
                ..DevelopSettings::default()
            },
            EditHistory::default(),
        ),
    )?;
    drop(edits);
    Ok(Some(context.launch(
        "app-exposure-bias.log",
        &catalog,
        Some(&folder),
    )?))
}

pub(super) fn run(
    app: &mut App,
    context: &LaunchContext<'_>,
    _steps: &Steps,
) -> Result<(), Box<dyn Error>> {
    let mut client = Client::connect(app, context.dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.open", json!({}))?;
    show_panel_row(&mut client, "slider.light.exposure")?;
    let before = client.screenshot("18-exposure-bias-before")?;
    check(
        before["inspect"]["process_version"] == 17,
        "synthetic RAF starts on process 17",
    )?;
    let dark = export_once(&mut client, &context.dir.join("bias-before"), "768")?;
    client.execute("develop.update_process", json!({}))?;
    let preview = client.screenshot("18-exposure-bias-update-preview")?;
    check(
        preview["inspect"]["process_version"] == 17
            && widget(&mut client, "settings.note")?["label"]
                == "Exposure bias correction (process 18): +2.00 EV for this photo.",
        "the preview explains the +2 EV correction without applying it",
    )?;
    client.call("ui.click", json!({ "id": "settings.confirm" }))?;
    let after = client.screenshot("18-exposure-bias-after")?;
    check(
        after["inspect"]["process_version"] == 18,
        "updates to process 18",
    )?;
    check(
        after["inspect"]["controls"] == before["inspect"]["controls"],
        "baseline correction changes no edit control",
    )?;
    let light = export_once(&mut client, &context.dir.join("bias-after"), "768")?;
    let (dark, light) = (median_luma(&dark)?, median_luma(&light)?);
    eprintln!("synthetic exposure bias: median luma {dark} -> {light}");
    check(
        light > dark + 16,
        "V18 applies the synthetic RAF's +2 EV baseline",
    )?;
    app.quit(&mut client)?;
    Ok(())
}
