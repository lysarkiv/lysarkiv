use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    relink(client, demo.photos, demo.folder, demo.dir)
}

/// A disk image mounted under /Volumes standing in for Thomas's NAS share,
/// detached when dropped; a plain folder where `hdiutil` is not there.
struct Share {
    root: PathBuf,
    image: Option<PathBuf>,
}

impl Share {
    fn new(dir: &Path, bytes: u64) -> Result<Self, Box<dyn Error>> {
        let image = dir.join("relink-share.dmg");
        let _ = fs::remove_file(&image);
        let name = format!("lysarkiv-share-{}", std::process::id());
        let megabytes = (bytes / 1_000_000 + 32).to_string();
        let created = Command::new("hdiutil")
            .args(["create", "-quiet", "-size"])
            .arg(format!("{megabytes}m"))
            .args(["-fs", "HFS+", "-volname", &name])
            .arg(&image)
            .stdin(Stdio::null())
            .status();
        if created.is_ok_and(|status| status.success()) {
            let attached = Command::new("hdiutil")
                .args(["attach", "-plist"])
                .arg(&image)
                .stdin(Stdio::null())
                .output()?;
            let plist = String::from_utf8_lossy(&attached.stdout);
            if let Some(mount) = plist
                .split("<string>")
                .filter_map(|part| part.split("</string>").next())
                .find(|text| text.starts_with("/Volumes/"))
            {
                return Ok(Self {
                    root: PathBuf::from(mount),
                    image: Some(image),
                });
            }
            let _ = fs::remove_file(&image);
        }
        let root = dir.join("relink-share");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        Ok(Self { root, image: None })
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        if let Some(image) = &self.image {
            let _ = Command::new("hdiutil")
                .args(["detach", "-quiet", "-force"])
                .arg(&self.root)
                .stdin(Stdio::null())
                .status();
            let _ = fs::remove_file(image);
        }
    }
}

/// Missing photos and relinking (#227 step 4), as Thomas works: a folder
/// is copied to the share (a disk image under /Volumes), the local copy
/// goes to the Trash, the next scans propose the move, and Review… and
/// Relink point the catalog at the share's copy with each photo's id and
/// culling. Undo and redo; then Remove from Catalog… takes the folders
/// out again, so later steps see the catalog as before.
///
/// Rome's photos are content-unique copies (a marker appended), so no
/// file an earlier step catalogued is their twin. One deliberate stray
/// copy sits in a catalogued Selects folder: the move still goes to the
/// share's Rome, and Selects is offered in Review…'s To list.
fn relink(
    client: &mut Client,
    photos: u64,
    folder: &Path,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    let wait = |client: &mut Client,
                what: &str,
                done: &dyn Fn(&Value) -> bool|
     -> Result<(Value, u128), Box<dyn Error>> {
        let started = Instant::now();
        loop {
            let library = client.call("ui.inspect", json!({}))?["library"].clone();
            if done(&library) {
                return Ok((library, started.elapsed().as_millis()));
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!(
                    "timed out waiting for {what}: {} {}",
                    library["relink"], library["move_candidates"]
                )
                .into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let idle = |library: &Value| library["scans"].as_array().is_some_and(Vec::is_empty);
    let text = |path: &Path| -> Result<String, Box<dyn Error>> {
        Ok(path.to_str().ok_or("not UTF-8")?.to_owned())
    };

    // The two smallest photos of the folder, made unique, in Pictures/Rome.
    let mut originals: Vec<(u64, PathBuf)> = fs::read_dir(folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| raw_loader::formats::is_raw_path(path))
        .filter_map(|path| Some((fs::metadata(&path).ok()?.len(), path)))
        .collect();
    originals.sort();
    originals.truncate(2);
    let count = originals.len() as u64;
    let bytes = originals.iter().map(|(size, _)| size).sum();
    let pictures = dir.join("relink").join("Pictures");
    let _ = fs::remove_dir_all(dir.join("relink"));
    let rome = pictures.join("Rome");
    fs::create_dir_all(&rome)?;
    for (_, original) in &originals {
        let to = rome.join(original.file_name().ok_or("no file name")?);
        fs::copy(original, &to)?;
        fs::OpenOptions::new()
            .append(true)
            .open(&to)?
            .write_all(b"\0control-demo relink step\0")?;
    }
    // A stray copy of Rome's first photo, catalogued outside Pictures.
    let selects = dir.join("relink").join("Selects");
    fs::create_dir_all(&selects)?;
    let stray = originals[0].1.file_name().ok_or("no file name")?;
    fs::copy(rome.join(stray), selects.join(stray))?;
    let selects = text(&selects.canonicalize()?)?;
    let pictures = text(&pictures.canonicalize()?)?;
    let share = Share::new(dir, bytes)?;
    let archive = share.root.join("Archive");
    fs::create_dir_all(&archive)?;
    let archive_text = text(&archive.canonicalize()?)?;
    eprintln!(
        "relink: the share is {} ({})",
        share.root.display(),
        if share.image.is_some() {
            "a disk image"
        } else {
            "a folder"
        }
    );

    // All three catalogued; Rome's first photo picked.
    client.execute("library.folder.add", json!({ "path": archive_text }))?;
    client.execute("library.folder.add", json!({ "path": selects }))?;
    client.execute("library.open_folder", json!({ "path": pictures }))?;
    wait(client, "Pictures catalogued", &|library| {
        idle(library) && library["photos"] == count
    })?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("cull.flag", json!({ "flag": "pick" }))?;

    // rsync to the share, the local copy to the Trash, then the scans.
    let copy = archive.join("Rome");
    fs::create_dir_all(&copy)?;
    for entry in fs::read_dir(&rome)? {
        let entry = entry?;
        fs::copy(entry.path(), copy.join(entry.file_name()))?;
    }
    let trash = dir.join("relink").join("Trash");
    fs::create_dir_all(&trash)?;
    fs::rename(&rome, trash.join("Rome"))?;
    // Sync Folder… on the share (#399) reviews the copies; Import adds them.
    client.execute("library.folder.sync", json!({ "folder": archive_text }))?;
    wait(client, "the share's review", &|library| {
        library["import"]["sheet"]["open"] == true && library["import"]["sheet"]["listing"] == false
    })?;
    client.execute("library.import.start", json!({}))?;
    wait(client, "the share's import", &|library| {
        library["import"]["running"].is_null() && idle(library)
    })?;
    client.execute("library.import.dismiss", json!({}))?;
    // The import showed Previous Import; back to Pictures, then check it:
    // it finds Rome gone and adds nothing.
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": pictures }),
    )?;
    wait(client, "Pictures shown", &|library| idle(library))?;
    client.execute(
        "library.folder.sync",
        json!({ "folder": pictures, "check": true }),
    )?;
    let (library, took) = wait(client, "the detected move", &|library| {
        idle(library)
            && library["move_candidates"]
                .as_array()
                .is_some_and(|moves| moves.len() == 1)
    })?;
    eprintln!(
        "relink: {} missing, move detected {took} ms after the scan: {}",
        library["missing"], library["move_candidates"][0]
    );
    check(
        library["missing"] == count
            && library["move_candidates"][0]["photos"] == count
            && library["move_candidates"][0]["from"]
                .as_str()
                .is_some_and(|from| from.ends_with("Pictures ▸ Rome"))
            && library["move_candidates"][0]["to"]
                .as_str()
                .is_some_and(|to| to.ends_with("Archive ▸ Rome"))
            && library["move_candidates"][0]["alternatives"]
                .as_array()
                .is_some_and(|others| {
                    others.len() == 1
                        && others[0]["photos"] == 1
                        && others[0]["to_path"]
                            .as_str()
                            .is_some_and(|to| to.ends_with("relink/Selects"))
                }),
        "the scans propose Rome's move to the share, not to the stray copy, \
         without applying it",
    )?;
    client.screenshot("02-relink-banner")?;

    // Review…: the dry run, off the UI thread.
    client.execute("library.relink.review", json!({ "index": 0 }))?;
    let (library, _) = wait(client, "the plan", &|library| {
        library["relink"]["phase"] == "ready"
    })?;
    let plan = &library["relink"];
    eprintln!(
        "relink plan: {} found, {} by name, {} not found, {} merges in {} ms",
        plan["found"], plan["by_name"], plan["not_found"], plan["merges"], plan["plan_ms"]
    );
    check(
        plan["found"] == count
            && plan["confirm"] == count
            && plan["not_found"] == 0
            && plan["destinations"]
                .as_array()
                .is_some_and(|to| to.len() == 2),
        "the plan matches every photo on name, size, content and capture time, \
         and offers the stray copy's folder as another destination",
    )?;
    client.screenshot("02-relink-plan")?;
    client.check_labelled("the relink sheet")?;
    client.execute("library.relink.confirm", json!({}))?;
    let (library, took) = wait(client, "the relink", &|library| {
        library["relink"]["open"] == false && library["last_relink"]["relinked"] == count
    })?;
    eprintln!("relink: applied in {took} ms: {}", library["last_relink"]);
    check(
        library["missing"] == 0 && library["move_candidates"] == json!([]),
        "one click relinks Rome to the share",
    )?;
    let copy_text = text(&copy.canonicalize()?)?;
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": copy_text }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("library.select", json!({ "index": 0 }))?;
    let library = client.call("ui.inspect", json!({}))?["library"].clone();
    check(
        library["photos"] == count && library["culling"]["flag"] == "pick",
        "the share's Rome holds the photos, the pick kept",
    )?;
    client.execute("library.undo", json!({}))?;
    wait(client, "the undo", &|library| library["missing"] == count)?;
    client.execute("library.redo", json!({}))?;
    wait(client, "the redo", &|library| library["missing"] == 0)?;

    // Remove from Catalog…, all three folders, so the later steps see the
    // catalog as it was.
    for path in [&archive_text, &selects, &pictures] {
        client.execute(
            "library.folder.remove",
            json!({ "folder": path, "confirm": true }),
        )?;
    }
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": folder.to_str().ok_or("the folder is not UTF-8")? }),
    )?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        back["inspect"]["library"]["source"]["kind"] == "folder"
            && back["inspect"]["library"]["photos"] == photos,
        "the folder is the source again",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    drop(share);
    Ok(())
}
