use super::*;

pub(super) fn prepare(
    context: &LaunchContext<'_>,
    _only: bool,
) -> Result<Option<App>, Box<dyn Error>> {
    let Some(folder) = context.dynamic_range_folder else {
        return Ok(None);
    };
    let _ = fs::remove_file(context.dir.join("control.json"));
    Ok(Some(context.launch(
        "app-dynamic-range.log",
        &context.dir.join(DYNAMIC_RANGE_CATALOG),
        Some(folder),
    )?))
}

pub(super) fn run(
    app: &mut App,
    context: &LaunchContext<'_>,
    _steps: &Steps,
) -> Result<(), Box<dyn Error>> {
    dynamic_range(app, context.dir)
}

/// The fixture the dynamic range step copies (#174), and the copies'
/// names: the plain copy records DR 100 %, as shot; the other is rewritten
/// to record DR 200 % set by hand.
pub(super) const DYNAMIC_RANGE_FIXTURE: &str = "fujifilm-x-pro2-iso500-compressed.raf";
const DR100_COPY: &str = "x-pro2-dr100.raf";
const DR200_COPY: &str = "x-pro2-dr200.raf";
const DYNAMIC_RANGE_CATALOG: &str = "dynamic-range.lysarkiv";

/// Writes the dynamic range step's folder (#174): no committed fixture was
/// shot at DR 200 % or 400 %, so it holds a copy of the X-Pro2 fixture and
/// a second copy whose maker notes record DR 200 %
/// (`raw_loader::set_development_dynamic_range`; the pixels are the
/// fixture's). Both are seeded at process 7 in the step's own catalog, so
/// the demo can show process 8 arriving, with Sharpening Amount 0, lens
/// Profile corrections off and nothing else edited: the fixture is ISO 500,
/// above base ISO, where process 11 masks default sharpening (#176), its
/// lens records a lateral chromatic aberration profile that process 12
/// corrects (#167), and the step checks that the DR 100 % copy's export
/// does not change when it updates.
pub(in crate::control_demo) fn seed_dynamic_range(
    folder: &Path,
    dir: &Path,
) -> Result<PathBuf, Box<dyn Error>> {
    use catalog_sqlite::EditCatalog;
    use develop_settings::{DevelopSettings, EditDocument, EditHistory, ProcessVersion};

    let source = folder.join(DYNAMIC_RANGE_FIXTURE);
    let target = dir.join("dynamic-range");
    fs::create_dir_all(&target)?;
    let plain = target.join(DR100_COPY);
    fs::copy(&source, &plain)?;
    let mut bytes = fs::read(&source)?;
    raw_loader::set_development_dynamic_range(&mut bytes, 200)
        .ok_or("the X-Pro2 fixture records no dynamic range setting")?;
    let dr200 = target.join(DR200_COPY);
    fs::write(&dr200, &bytes)?;
    let mut edits = EditCatalog::open(&seed_archive(&dir.join(DYNAMIC_RANGE_CATALOG))?)?;
    for path in [&plain, &dr200] {
        let photo = edits.photo_for_source(path)?;
        let mut settings = DevelopSettings {
            process_version: ProcessVersion::V7,
            ..DevelopSettings::default()
        };
        settings.adjustments.detail.sharpen_amount = 0.0;
        settings.adjustments.geometry.profile_corrections = false;
        let document = EditDocument::new(settings, EditHistory::default());
        edits.save(&photo, &document)?;
    }
    eprintln!(
        "wrote {DR100_COPY} and {DR200_COPY} (DR 200 %) into {}, seeded at process 7, Amount 0, profile off",
        target.display()
    );
    Ok(target)
}

/// Process 8's as-shot dynamic range (#174), in a third launch on
/// [`seed_dynamic_range`]'s folder. `10-dr200-before.png`: the DR 200 %
/// copy at process 7, its Light heading noting "DR 200 %: needs process
/// 8"; `10-dr200-after.png`: Update to Current Process adds the +1 EV
/// baseline with its highlight roll-off, the note reads "DR 200 %: +1 EV",
/// Exposure stays at 0 and its export's median is brighter than the DR
/// 100 % copy's (the same pixels without a baseline). The DR 100 % copy
/// shows no note, applies no baseline, and exports byte-identically at
/// process 7 and after the update (process 8 and later; Presence is off,
/// the seeded Sharpening Amount 0 leaves out process 11's masked
/// sharpening above base ISO, #176, and Profile corrections off process
/// 12's lateral chromatic aberration correction, #167).
fn dynamic_range(app: &mut App, dir: &Path) -> Result<(), Box<dyn Error>> {
    const NOTE: &str = "develop.light.dynamic_range";
    const EDGE: &str = "768";
    let latest = ProcessVersion::LATEST.number();
    let mut client = Client::connect(app, dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        settled["inspect"]["library"]["photos"] == 2,
        "the dynamic range folder has its two copies",
    )?;
    let note = |client: &mut Client| -> Result<Option<Value>, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": NOTE }))?;
        Ok(found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == NOTE).cloned()))
    };
    let open = |client: &mut Client, index: u64, name: &str| -> Result<Value, Box<dyn Error>> {
        if client.call("ui.inspect", json!({}))?["mode"] != "library" {
            client.execute("view.grid", json!({}))?;
        }
        client.execute("library.select", json!({ "index": index }))?;
        client.execute("library.open", json!({}))?;
        show_panel_row(client, "slider.light.exposure")?;
        let inspect = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        let inspect = inspect["inspect"].clone();
        check(
            inspect["file"]
                .as_str()
                .is_some_and(|file| file.ends_with(name)),
            &format!("{name} opens in Develop"),
        )?;
        eprintln!("dynamic range: {name}: {}", inspect["dynamic_range"]);
        Ok(inspect)
    };
    let update = |client: &mut Client| -> Result<(), Box<dyn Error>> {
        client.execute("develop.update_process", json!({}))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        client.call("ui.click", json!({ "id": "settings.confirm" }))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        Ok(())
    };

    // DR 200 % under process 7: the note says what it needs.
    let inspect = open(&mut client, 1, DR200_COPY)?;
    let dr = &inspect["dynamic_range"];
    check(
        inspect["process_version"] == 7
            && dr["setting"] == "manual"
            && dr["percent"] == 200
            && dr["baseline_ev"] == 1.0
            && dr["applied"] == false
            && dr["applied_ev"] == 0.0
            && dr["note"] == "DR 200 %: needs process 8",
        &format!("the DR 200 % copy at process 7 notes what it needs: {dr}"),
    )?;
    let before = client.screenshot("10-dr200-before")?;
    let shown = note(&mut client)?.ok_or("no dynamic range note")?;
    check(
        shown["role"] == "text" && shown["label"] == "DR 200 %: needs process 8",
        &format!("the Light heading shows the note: {shown}"),
    )?;
    client.check_labelled("Develop with the dynamic range note")?;

    // Update to Current Process: +1 EV, with the roll-off; Exposure stays 0.
    update(&mut client)?;
    let after = client.screenshot("10-dr200-after")?;
    let inspect = &after["inspect"];
    let dr = &inspect["dynamic_range"];
    check(
        inspect["process_version"] == latest
            && dr["applied"] == true
            && dr["applied_ev"] == 1.0
            && dr["note"] == "DR 200 %: +1 EV",
        &format!("process {latest} applies the +1 EV baseline: {dr}"),
    )?;
    check(
        inspect["controls"]["light.exposure"].as_f64() == Some(0.0)
            && inspect["controls"] == before["inspect"]["controls"],
        "the baseline moves no slider",
    )?;
    check(
        note(&mut client)?.is_some_and(|note| note["label"] == "DR 200 %: +1 EV"),
        "the note reads +1 EV",
    )?;
    let light = export_once(&mut client, &dir.join("dr200-updated"), EDGE)?;

    // DR 100 %: no note, no baseline, the same bytes under either process
    // (Sharpening Amount 0, seeded: process 11 masks it at this ISO, #176).
    let inspect = open(&mut client, 0, DR100_COPY)?;
    let dr = &inspect["dynamic_range"];
    check(
        inspect["process_version"] == 7
            && dr["percent"] == 100
            && dr["baseline_ev"] == 0.0
            && dr["applied"] == false
            && dr["note"].is_null(),
        &format!("the DR 100 % copy has no baseline: {dr}"),
    )?;
    check(note(&mut client)?.is_none(), "DR 100 % shows no note")?;
    let seven = export_once(&mut client, &dir.join("dr100-process-7"), EDGE)?;
    update(&mut client)?;
    let inspect = client.call("ui.inspect", json!({}))?;
    check(
        inspect["process_version"] == latest && inspect["dynamic_range"]["applied"] == false,
        &format!("the DR 100 % copy updates to process {latest} without a baseline"),
    )?;
    let eight = export_once(&mut client, &dir.join("dr100-updated"), EDGE)?;
    check(
        seven == eight,
        &format!("the DR 100 % copy exports byte-identically at process 7 and {latest}"),
    )?;
    // The two copies hold the same pixels, so the DR 100 % export is also
    // what the DR 200 % copy rendered before its baseline (one export
    // fewer under the settle timeout).
    let (dark, light) = (median_luma(&seven)?, median_luma(&light)?);
    eprintln!("dynamic range: export median luma {dark} without the baseline, {light} with +1 EV");
    check(
        light >= dark + 16,
        &format!("process {latest} brightens the DR 200 % copy's mid-tones"),
    )?;

    app.quit(&mut client)?;
    Ok(())
}
