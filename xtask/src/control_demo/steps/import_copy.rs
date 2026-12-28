use super::import::card_photos;
use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    import_copy(client, demo.photos, demo.folder, demo.dir)
}

/// A small ExFAT disk image (EOS_DIGITAL standing in for a camera's card,
/// or the copies' destination drive), attached at `mount` (not under
/// /Volumes, so a real volume of that name is never in the way) and
/// detached when dropped.
struct Card {
    image: PathBuf,
    mount: PathBuf,
}

impl Card {
    fn create(image: &Path, mount: &Path, name: &str, size: &str) -> Result<Self, Box<dyn Error>> {
        let _ = fs::remove_file(image);
        let created = Command::new("hdiutil")
            .args(["create", "-quiet", "-size", size, "-fs", "ExFAT"])
            .args(["-volname", name])
            .arg(image)
            .stdin(Stdio::null())
            .status()?;
        check(created.success(), "hdiutil made the ExFAT image")?;
        let card = Self {
            image: image.to_path_buf(),
            mount: mount.to_path_buf(),
        };
        card.attach(false)?;
        Ok(card)
    }

    fn attach(&self, read_only: bool) -> Result<(), Box<dyn Error>> {
        fs::create_dir_all(&self.mount)?;
        let mut attach = Command::new("hdiutil");
        attach
            .args(["attach", "-quiet", "-mountpoint"])
            .arg(&self.mount);
        if read_only {
            attach.arg("-readonly");
        }
        let status = attach.arg(&self.image).stdin(Stdio::null()).status()?;
        check(status.success(), "hdiutil attached the ExFAT image")
    }

    fn detach(&self) {
        let _ = Command::new("hdiutil")
            .args(["detach", "-quiet", "-force"])
            .arg(&self.mount)
            .stdin(Stdio::null())
            .status();
    }

    fn mounted(&self) -> bool {
        mounted_at(&self.mount)
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        if self.mounted() {
            self.detach();
        }
        let _ = fs::remove_file(&self.image);
    }
}

/// Import's Copy mode (#305) from a card: an ExFAT disk image named
/// EOS_DIGITAL with DCIM/100CANON ([`card_photos`]: nine content-unique
/// photos over three days, one with an XMP sidecar) is attached; the import
/// bar offers it; Import… opens the sheet on it in Copy, which copies the
/// photos by date onto a second ExFAT image (a drive without an exclusive
/// rename or hard links), verified, catalogues the copies as Previous
/// Import and ejects the card. Attached again read-only, the card's files
/// are as they were. Remove from Catalog… then takes the destination out
/// again. Never ~/Pictures: the destination is set first.
fn import_copy(
    client: &mut Client,
    photos: u64,
    folder: &Path,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    if Command::new("hdiutil")
        .arg("help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_err()
    {
        eprintln!("import copy: no hdiutil; skipped");
        return Ok(());
    }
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
                return Err(
                    format!("timed out waiting for {what}: {:#}", library["import"]).into(),
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let text = |path: &Path| -> Result<String, Box<dyn Error>> {
        Ok(path.to_str().ok_or("not UTF-8")?.to_owned())
    };

    // The card's photos, made content-unique, a day of five among them.
    let contents = card_photos(folder, "photo-workflow import copy demo")?;
    let count = contents.len() as u64;
    check(count >= 2, "the folder has photos for the card")?;
    let work = dir.join("import-copy");
    // Detach images a failed run left at these mount points, including
    // the previous name for the copy destination.
    for name in ["EOS_DIGITAL", "LYSARKIV_CP", "PWL_COPIES"] {
        let mount = work
            .canonicalize()
            .unwrap_or_else(|_| work.clone())
            .join(name);
        if mounted_at(&mount) {
            let _ = Command::new("hdiutil")
                .args(["detach", "-quiet", "-force"])
                .arg(&mount)
                .stdin(Stdio::null())
                .status();
        }
    }
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work)?;
    let work = work.canonicalize()?;
    // The destination drive first: removable, so it may be offered for
    // import too; that offer is let go.
    let drive = Card::create(
        &work.join("copies.dmg"),
        &work.join("LYSARKIV_CP"),
        "LYSARKIV_CP",
        "256m",
    )?;
    let offered = Instant::now();
    while offered.elapsed() < Duration::from_secs(6) {
        let library = client.call("ui.inspect", json!({}))?["library"].clone();
        if library["import"]["card_offer"]["name"] == "LYSARKIV_CP" {
            client.execute("library.import.offer", json!({ "action": "dismiss" }))?;
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let card = Card::create(
        &work.join("card.dmg"),
        &work.join("EOS_DIGITAL"),
        "EOS_DIGITAL",
        "192m",
    )?;
    let dcim = card.mount.join("DCIM").join("100CANON");
    fs::create_dir_all(&dcim)?;
    for (name, bytes) in &contents {
        fs::write(dcim.join(name), bytes)?;
    }
    let first_stem = Path::new(&contents[0].0)
        .file_stem()
        .ok_or("no stem")?
        .to_owned();
    let mut sidecar_name = first_stem.clone();
    sidecar_name.push(".xmp");
    let sidecar = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>\n".to_vec();
    fs::write(dcim.join(&sidecar_name), &sidecar)?;
    fs::write(dcim.join("MVI_0001.MP4"), b"not really a clip")?;
    // Off and on again, as a card is put in, now that it holds photos.
    card.detach();
    std::thread::sleep(Duration::from_secs(3));
    card.attach(false)?;
    let mount_text = text(&card.mount)?;

    // The import bar offers the card.
    let (library, took) = wait(client, "the card offer", &|library| {
        library["import"]["card_offer"]["name"] == "EOS_DIGITAL"
    })?;
    eprintln!(
        "import copy: EOS_DIGITAL offered {took} ms after it was attached ({})",
        library["import"]["card_offer"]["path"]
    );
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.screenshot("import-4-card-offer")?;

    // Import… opens the sheet on the card, in Copy (a card's default).
    client.execute("library.import.offer", json!({ "action": "import" }))?;
    let (library, _) = wait(client, "the card's listing", &|library| {
        let sheet = &library["import"]["sheet"];
        sheet["listing"] == false && sheet["read"] == count && sheet["mode"] == "copy"
    })?;
    let sheet = &library["import"]["sheet"];
    check(
        sheet["source"] == mount_text.as_str()
            && sheet["card"] == "EOS_DIGITAL"
            && sheet["checked"] == count
            && sheet["duplicates"] == 0
            && sheet["skipped"]["videos"] == 1,
        "the sheet lists the card in Copy, every photo checked",
    )?;
    // A destination on the ExFAT drive, by date, the original names.
    let destination = drive.mount.join("Copies");
    client.execute(
        "library.import.destination",
        json!({ "path": text(&destination)? }),
    )?;
    client.execute("library.import.organise", json!({ "preset": "date" }))?;
    client.execute("library.import.rename", json!({ "preset": "original" }))?;
    client.execute("library.import.eject", json!({ "on": true }))?;
    let (library, _) = wait(client, "Copy's choices", &|library| {
        library["import"]["sheet"]["copy"]["destination"] == json!(destination)
            && library["import"]["sheet"]["eject"] == true
    })?;
    let copy = &library["import"]["sheet"]["copy"];
    let example = copy["example"].as_str().unwrap_or_default();
    check(
        copy["problem"].is_null() && example.contains("/import-copy/LYSARKIV_CP/Copies/"),
        "Copy's preview shows where the first photo goes",
    )?;
    eprintln!("import copy: e.g. {example}");
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.screenshot("import-5-copy-sheet")?;
    client.check_labelled("the import sheet in Copy")?;

    // Copy: verified, catalogued as they arrive, then the card ejected.
    let started = Instant::now();
    client.execute("library.import.start", json!({}))?;
    let (library, took) = wait(client, "the copy", &|library| {
        let import = &library["import"];
        import["running"].is_null()
            && import["last"]["copy"]["finished"] == true
            && import["previous_import"]["photos"] == count
            && library["source"]["kind"] == "import"
            && library["photos"] == count
            && import["last"]["copy"]["eject"]
                .as_str()
                .is_some_and(|eject| eject != "ejecting" && eject != "wanted")
    })?;
    let last = &library["import"]["last"];
    eprintln!(
        "import copy: {} photos copied ({} bytes) and catalogued in {} ms ({} ms to settle); {}",
        last["copy"]["copied"],
        last["copy"]["bytes"],
        last["ms"],
        took.max(started.elapsed().as_millis()),
        library["import"]["status"]["label"]
    );
    check(
        last["copy"]["copied"] == count
            && last["copy"]["failed"] == json!([])
            && last["copy"]["sidecars"] == 1
            && library["import"]["previous_import"]["mode"] == "copy"
            && library["import"]["previous_import"]["destination"] == json!(destination),
        "every photo was copied, verified and catalogued",
    )?;
    check(
        last["copy"]["eject"] == "ejected" && !card.mounted(),
        "the card was ejected after the import",
    )?;
    // Each copy is the card's photo, byte for byte, under YYYY/YYYY-MM-DD.
    let mut copies = Vec::new();
    let mut folders = vec![destination.clone()];
    while let Some(next) = folders.pop() {
        for entry in fs::read_dir(&next)?.flatten() {
            let path = entry.path();
            // Where macOS keeps extended attributes on ExFAT.
            if entry.file_name().to_string_lossy().starts_with("._") {
                continue;
            }
            if path.is_dir() {
                folders.push(path);
            } else {
                copies.push(path);
            }
        }
    }
    for (name, bytes) in &contents {
        let copy = copies
            .iter()
            .find(|copy| copy.file_name() == Some(name.as_os_str()))
            .ok_or_else(|| format!("no copy of {}", name.to_string_lossy()))?;
        let day = copy.parent().and_then(Path::file_name).ok_or("no day")?;
        let day = day.to_string_lossy();
        check(
            day.len() == 10 && day.as_bytes()[4] == b'-' && day.as_bytes()[7] == b'-',
            "the copies are organised by date",
        )?;
        check(&fs::read(copy)? == bytes, "each copy is identical")?;
    }
    check(
        copies
            .iter()
            .any(|copy| copy.file_name() == Some(sidecar_name.as_os_str())),
        "the sidecar was copied with its photo",
    )?;
    check(
        copies.len() == contents.len() + 1,
        "nothing else is in the destination (no unfinished copies)",
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.screenshot("import-6-copied")?;
    client.execute("library.import.dismiss", json!({}))?;

    // The card, attached again read-only, is as it was.
    card.attach(true)?;
    for (name, bytes) in &contents {
        check(
            &fs::read(dcim.join(name))? == bytes,
            "the card's photos are as they were",
        )?;
    }
    check(
        fs::read(dcim.join(&sidecar_name))? == sidecar,
        "the card's sidecar is as it was",
    )?;
    card.detach();
    drop(card);

    // Remove from Catalog…, so the later steps see the catalog as it was.
    client.execute(
        "library.folder.remove",
        json!({ "folder": text(&destination)?, "confirm": true }),
    )?;
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": text(folder)? }),
    )?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        back["inspect"]["library"]["source"]["kind"] == "folder"
            && back["inspect"]["library"]["photos"] == photos,
        "the folder is the source again",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    drive.detach();
    drop(drive);
    let _ = fs::remove_dir_all(&work);
    Ok(())
}
