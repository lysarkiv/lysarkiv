use super::*;

pub(super) fn prepare(
    context: &LaunchContext<'_>,
    _only: bool,
) -> Result<Option<App>, Box<dyn Error>> {
    let removal = context.dir.join("remove-photos");
    let _ = fs::remove_file(context.dir.join("control.json"));
    let shoot = copy_removal_fixtures(&context.root.join(FIXTURES), &removal.join("Shoot"))?;
    Ok(Some(context.launch(
        "app-remove-photos.log",
        &removal.join("Archive.lysarkiv"),
        Some(&shoot),
    )?))
}

pub(super) fn run(
    app: &mut App,
    context: &LaunchContext<'_>,
    _steps: &Steps,
) -> Result<(), Box<dyn Error>> {
    remove_photos(app, context.dir, &context.dir.join("remove-photos/Shoot"))
}

/// The photos Delete Rejected Photos… works on (#316): copies of three
/// fixtures, never links, so Move to Trash can never move a fixture; the
/// Pentax gets a paired JPEG and an XMP sidecar, which go along with it.
fn copy_removal_fixtures(fixtures: &Path, shoot: &Path) -> Result<PathBuf, Box<dyn Error>> {
    if shoot.exists() {
        fs::remove_dir_all(shoot)?;
    }
    fs::create_dir_all(shoot)?;
    for name in REMOVAL_FIXTURES {
        fs::copy(fixtures.join(name), shoot.join(name))?;
    }
    fs::write(shoot.join("pentax-k10d-iso100.JPG"), b"paired jpeg")?;
    fs::write(shoot.join("pentax-k10d-iso100.xmp"), b"<x:xmpmeta/>")?;
    Ok(shoot.canonicalize()?)
}

const REMOVAL_FIXTURES: [&str; 3] = [
    "fujifilm-x-pro2-iso500-compressed.raf",
    "nikon-z-50-iso250-12bit-lossless.nef",
    "pentax-k10d-iso100.pef",
];

/// Photo ▸ Delete Rejected Photos… (#316), in a launch of its own: two of
/// the three copies rejected, the dialog (`remove-photos-dialog.png`, with
/// Remove from Catalog the default), Move to Trash, which takes the
/// Pentax's JPEG and sidecar along into the demo's trash folder, and one
/// undo, which moves every file back and restores the two photos with their
/// rejects.
fn remove_photos(app: &mut App, dir: &Path, shoot: &Path) -> Result<(), Box<dyn Error>> {
    let trash = dir.join("trash");
    let mut client = Client::connect(app, dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    let started = Instant::now();
    loop {
        let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        if settled["inspect"]["library"]["photos"] == 3 {
            break;
        }
        if started.elapsed() > Duration::from_secs(60) {
            return Err("the three copies were not indexed".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    for index in [0, 2] {
        client.execute("library.select", json!({ "index": index }))?;
        client.execute("cull.flag", json!({ "flag": "reject" }))?;
    }
    let inspect = client.call("ui.inspect", json!({}))?;
    check(
        inspect["library"]["remove_photos"]["rejected"] == 2,
        "two photos are rejected",
    )?;

    client.execute("library.photos.remove", json!({ "rejected": true }))?;
    let shot = client.screenshot("remove-photos-dialog")?;
    let dialog = &shot["inspect"]["library"]["remove_photos"]["dialog"];
    eprintln!("remove-photos: {dialog}");
    check(
        shot["inspect"]["library"]["remove_photos"]["open"] == true
            && dialog["title"] == "Delete 2 Rejected Photos"
            && dialog["can_trash"] == true,
        "Delete Rejected Photos… asks about the two rejected photos",
    )?;
    client.check_labelled("the remove photos dialog")?;
    let widgets = client.call("ui.widgets", json!({ "role": "button" }))?;
    let default = widgets["widgets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|widget| widget["id"] == "remove_photos.catalog");
    check(
        default.is_some_and(|widget| widget["label"] == "Remove from Archive"),
        "Remove from Archive is offered",
    )?;

    client.call("ui.click", json!({ "id": "remove_photos.trash" }))?;
    let inspect =
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"].clone();
    let status = inspect["library"]["status"].as_str().unwrap_or_default();
    eprintln!("remove-photos: {status}");
    let left = names_in(shoot)?;
    let trashed = names_in(&trash)?;
    eprintln!("remove-photos: left {left:?}, in the trash {trashed:?}");
    check(
        inspect["library"]["photos"] == 1 && inspect["library"]["remove_photos"]["open"] == false,
        "the two photos left the archive",
    )?;
    check(
        left == ["nikon-z-50-iso250-12bit-lossless.nef"],
        "the two photos' files, the JPEG and the sidecar left the folder",
    )?;
    check(
        trashed
            == [
                "fujifilm-x-pro2-iso500-compressed.raf",
                "pentax-k10d-iso100.JPG",
                "pentax-k10d-iso100.pef",
                "pentax-k10d-iso100.xmp",
            ],
        "they are in the demo's trash folder",
    )?;
    check(
        status.starts_with("Moved 2 photos to the Trash"),
        "the status line says what moved",
    )?;
    client.screenshot("remove-photos-trashed")?;

    client.execute("library.undo", json!({}))?;
    let inspect =
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"].clone();
    let left = names_in(shoot)?;
    eprintln!(
        "remove-photos: undo: {}; {left:?}",
        inspect["library"]["status"]
    );
    check(
        left.len() == 5 && names_in(&trash)?.is_empty(),
        "undo moved every file back",
    )?;
    check(
        inspect["library"]["photos"] == 3 && inspect["library"]["remove_photos"]["rejected"] == 2,
        "undo restored both photos, still rejected",
    )?;
    app.quit(&mut client)?;
    Ok(())
}

/// The names in `folder`, sorted; none when it does not exist.
fn names_in(folder: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    if !folder.exists() {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}
