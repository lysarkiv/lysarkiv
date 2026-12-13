use super::survey::SURVEY_PHOTOS;
use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    survey_folder(client, demo.folder, demo.dir)
}

/// Survey's folder (#132): [`SURVEY_PHOTOS`] photos of `folder` (repeated
/// as needed), hard-linked into `dir/survey` (copied where links fail),
/// the second one edited so its tile is a render of its settings. Ends in
/// the grid of `folder` again.
pub(super) fn survey_folder(
    client: &mut Client,
    folder: &Path,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    let mut sources: Vec<PathBuf> = fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    sources.retain(|path| raw_loader::formats::is_raw_path(path));
    sources.sort();
    check(!sources.is_empty(), "the folder has RAW files to survey")?;
    let survey_dir = dir.join("survey");
    fs::create_dir_all(&survey_dir)?;
    for index in 0..SURVEY_PHOTOS {
        let source = &sources[index % sources.len()];
        let name = source.file_name().ok_or("a RAW file has no name")?;
        let target = survey_dir.join(format!("{index:02}-{}", name.to_string_lossy()));
        if fs::hard_link(source, &target).is_err() {
            fs::copy(source, &target)?;
        }
    }
    client.execute(
        "library.open_folder",
        json!({ "path": survey_dir.to_str().ok_or("the survey path is not UTF-8")? }),
    )?;
    let opened = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        opened["inspect"]["library"]["photos"] == SURVEY_PHOTOS,
        &format!("the survey folder has {SURVEY_PHOTOS} photos"),
    )?;
    // An edited photo: its tile renders its settings.
    client.execute("library.select", json!({ "index": 1 }))?;
    client.execute("library.open", json!({}))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute(
        "develop.set",
        json!({ "light.exposure": EXPOSURE, "light.contrast": CONTRAST }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("view.grid", json!({}))?;
    client.execute(
        "library.open_folder",
        json!({ "path": folder.to_str().ok_or("the folder path is not UTF-8")? }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    Ok(())
}
