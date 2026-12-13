use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    let export = demo.export;
    client.execute("export.open", json!({}))?;
    client.execute(
        "export.choose_folder",
        json!({ "path": export.to_str().ok_or("the export path is not UTF-8")? }),
    )?;
    let dialog = client.screenshot("04-export-dialog")?;
    let state = &dialog["inspect"]["export"];
    check(state["dialog_open"] == true, "the export dialog is open")?;
    client.check_labelled("the export dialog")?;
    check(
        state["problem"] == "",
        &format!("the export dialog has no problem ({})", state["problem"]),
    )?;
    let started = Instant::now();
    // The dialog's default size; the perspective step exported others.
    client.execute("export.start", json!({ "size": "2048" }))?;
    let done = client.screenshot("05-exported")?;
    let state = &done["inspect"]["export"];
    eprintln!(
        "exported in {:.0} ms: {}",
        started.elapsed().as_secs_f64() * 1000.0,
        state["status"]
    );
    check(state["running"] == false, "the export finished")?;
    let written: Vec<PathBuf> = fs::read_dir(export)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    check(written.len() == 1, "the export wrote one file")?;
    check_jpeg(&written[0])?;
    check_embedded(&written[0])?;
    eprintln!("wrote {}", written[0].display());
    Ok(())
}
