use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    if demo.only {
        client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    }
    import(client, demo.photos, demo.folder, demo.dir)
}

/// A photo for a card: its name and bytes.
type CardPhoto = (std::ffi::OsString, Vec<u8>);

/// The photos of the import steps' card (#305): the folder's three
/// smallest, then four more of the smallest and one more of each of the
/// others, each with its own name and capture time (minutes on), so the
/// sheet shows a day of five photos wrapping into a second row and days of
/// two. Every file gets `marker` and its own number appended, so none
/// has another's content or the folder's photo's (neither duplicate rule
/// takes it for one). Names and bytes, to be written to the card.
pub(super) fn card_photos(folder: &Path, marker: &str) -> Result<Vec<CardPhoto>, Box<dyn Error>> {
    let mut originals: Vec<(u64, PathBuf)> = fs::read_dir(folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| raw_loader::formats::is_raw_path(path))
        .filter_map(|path| Some((fs::metadata(&path).ok()?.len(), path)))
        .collect();
    originals.sort();
    originals.truncate(3);
    let mut photos = Vec::new();
    for (index, (_, original)) in originals.iter().enumerate() {
        let name = original.file_name().ok_or("no file name")?;
        let bytes = fs::read(original)?;
        let more = if index == 0 { 4 } else { 1 };
        for copy in 0..=more {
            let mut bytes = if copy == 0 {
                bytes.clone()
            } else {
                retimed(&bytes, copy)
            };
            bytes.extend_from_slice(format!("{marker} {}", photos.len()).as_bytes());
            let name = if copy == 0 {
                name.to_owned()
            } else {
                let path = Path::new(name);
                let mut numbered = path.file_stem().ok_or("no stem")?.to_owned();
                numbered.push(format!("-{}", copy + 1));
                if let Some(extension) = path.extension() {
                    numbered.push(".");
                    numbered.push(extension);
                }
                numbered
            };
            photos.push((name, bytes));
        }
    }
    Ok(photos)
}

/// `bytes` with every copy of its first EXIF date and time
/// (`YYYY:MM:DD HH:MM:SS`, NUL-ended) moved `minutes` on within its hour,
/// so it stays the same day; unchanged if it has none.
fn retimed(bytes: &[u8], minutes: u8) -> Vec<u8> {
    let stamp = |at: &[u8]| {
        at.len() == 20
            && at[19] == 0
            && at
                .iter()
                .take(19)
                .enumerate()
                .all(|(index, byte)| match index {
                    4 | 7 => *byte == b':',
                    10 => *byte == b' ',
                    13 | 16 => *byte == b':',
                    _ => byte.is_ascii_digit(),
                })
    };
    let Some(found) = bytes.windows(20).position(stamp) else {
        return bytes.to_vec();
    };
    let old = bytes[found..found + 20].to_vec();
    let mut new = old.clone();
    let minute = (old[14] - b'0') * 10 + (old[15] - b'0');
    let minute = (minute + minutes) % 60;
    new[14] = b'0' + minute / 10;
    new[15] = b'0' + minute % 10;
    let mut out = bytes.to_vec();
    let mut at = 0;
    while let Some(next) = out[at..].windows(20).position(|window| window == old) {
        let start = at + next;
        out[start..start + 20].copy_from_slice(&new);
        at = start + 20;
    }
    out
}

/// File ▸ Import Photos… in Add mode (#305): a card-like folder (DCIM,
/// photos, a clip) is listed by day with thumbnails, the clip skipped; one
/// photo is unchecked and the rest are added where they are, shown as
/// CATALOG ▸ Previous Import; listed again, those are dimmed as already in
/// the catalog. Remove from Catalog… then takes the folder out again, so
/// later steps see the catalog as before. The photos are content-unique
/// copies (a marker appended), like the relink step's, and are never
/// changed by the import.
fn import(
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

    // The folder's photos on a "card", a day of five among them.
    let originals = card_photos(folder, "photo-workflow import demo")?;
    let count = originals.len() as u64;
    check(count >= 2, "the folder has two photos to import")?;
    let _ = fs::remove_dir_all(dir.join("import"));
    let card = dir.join("import").join("CARD");
    let dcim = card.join("DCIM").join("100TEST");
    fs::create_dir_all(&dcim)?;
    let mut sources = Vec::new();
    for (name, bytes) in originals {
        let copy = dcim.join(name);
        fs::write(&copy, bytes)?;
        sources.push(copy);
    }
    fs::write(dcim.join("CLIP0001.MOV"), b"not really a clip")?;
    let card = card.canonicalize()?;
    let card_text = text(&card)?;
    let stamps = |paths: &[PathBuf]| -> Result<Vec<(u64, std::time::SystemTime)>, Box<dyn Error>> {
        paths
            .iter()
            .map(|path| {
                let metadata = fs::metadata(path)?;
                Ok((metadata.len(), metadata.modified()?))
            })
            .collect()
    };
    let before = stamps(&sources)?;

    // The sheet lists the card: every photo checked, the clip skipped.
    let started = Instant::now();
    client.execute("library.import.open", json!({ "path": card_text }))?;
    let (library, _) = wait(client, "the listing", &|library| {
        library["import"]["sheet"]["listing"] == false
            && library["import"]["sheet"]["read"] == count
    })?;
    let sheet = &library["import"]["sheet"];
    eprintln!(
        "import sheet: {} listed in {} ms, previews read in {} ms; {}",
        sheet["count"],
        sheet["listed_ms"],
        started.elapsed().as_millis(),
        sheet["summary"]
    );
    check(
        sheet["count"] == count
            && sheet["checked"] == count
            && sheet["catalogued"] == 0
            && sheet["skipped"]["videos"] == 1
            && sheet["mode"] == "add",
        "the sheet lists the card's photos, all checked, the clip skipped",
    )?;
    client.screenshot("import-1-sheet")?;
    client.check_labelled("the import sheet")?;

    // Leave the first one out; Add the rest.
    let left_out = sheet["candidates"][0]["index"].clone();
    client.execute(
        "library.import.check",
        json!({ "index": left_out, "checked": false }),
    )?;
    let started = Instant::now();
    client.execute("library.import.start", json!({}))?;
    let (library, took) = wait(client, "the import", &|library| {
        library["import"]["running"].is_null()
            && library["import"]["previous_import"]["photos"] == count - 1
            && library["source"]["kind"] == "import"
            && library["photos"] == count - 1
    })?;
    eprintln!(
        "import: {} photos added in {} ms ({} ms to settle); {}",
        count - 1,
        library["import"]["last"]["ms"],
        took.max(started.elapsed().as_millis()),
        library["import"]["status"]["label"]
    );
    check(
        library["import"]["sheet"]["open"] == false
            && library["import"]["last"]["added"] == count - 1,
        "Previous Import shows the photos added",
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.screenshot("import-2-previous")?;
    client.execute("library.import.dismiss", json!({}))?;

    // Listed again: what was added is dimmed and cannot be checked; the
    // one left out starts unchecked, as skipped before.
    client.execute("library.import.open", json!({ "path": card_text }))?;
    let (library, _) = wait(client, "the second listing", &|library| {
        library["import"]["sheet"]["listing"] == false
            && library["import"]["sheet"]["read"] == count
    })?;
    let sheet = &library["import"]["sheet"];
    check(
        sheet["catalogued"] == count - 1 && sheet["checked"] == 0 && sheet["left_out_before"] == 1,
        "the photos already added are dimmed and the one left out is unchecked",
    )?;
    client.screenshot("import-3-again")?;
    client.execute("library.import.cancel", json!({}))?;
    check(
        stamps(&sources)? == before,
        "the import left the card's files as they were",
    )?;

    // Remove from Catalog…, so the later steps see the catalog as it was.
    client.execute(
        "library.folder.remove",
        json!({ "folder": card_text, "confirm": true }),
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
    Ok(())
}
