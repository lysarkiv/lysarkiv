use std::os::unix::fs::PermissionsExt;

use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    let trip = demo.dir.join("messages").join("Trip");
    let locked = trip.join("Locked");
    let result = messages(client, demo.folder, &trip, &locked);
    // Readable again whatever happened, so the demo folder can be removed.
    if locked.exists() {
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
    }
    result
}

/// The Library header's messages (#411): a folder with an unreadable
/// subfolder and a Photos library inside. The header keeps its short
/// counts, the package is skipped quietly, and the unreadable folder is
/// one message in the list behind the header's messages button, in both
/// themes. The message is dismissed and the demo folder shown again.
fn messages(
    client: &mut Client,
    folder: &Path,
    trip: &Path,
    locked: &Path,
) -> Result<(), Box<dyn Error>> {
    let mut originals: Vec<PathBuf> = fs::read_dir(folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| raw_loader::formats::is_raw_path(path))
        .collect();
    originals.sort();
    let package = trip.join("Photos Library.photoslibrary");
    for into in [trip, locked, &package] {
        fs::create_dir_all(into)?;
    }
    for (original, into) in originals.iter().zip([trip, locked, &package]) {
        let to = into.join(original.file_name().ok_or("no file name")?);
        if !to.exists() && fs::hard_link(original, &to).is_err() {
            fs::copy(original, &to)?;
        }
    }
    fs::set_permissions(locked, fs::Permissions::from_mode(0o000))?;

    let trip_path = trip.canonicalize()?;
    let trip_text = trip_path.to_str().ok_or("the trip is not UTF-8")?;
    client.execute("library.open_folder", json!({ "path": trip_text }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    // The scan's problems arrive as it finishes.
    let started = Instant::now();
    let library = loop {
        let library = client.call("ui.inspect", json!({}))?["library"].clone();
        let listed = library["messages"].as_array().is_some_and(|list| !list.is_empty());
        if (library["idle"] == true && library["photos"] == 1 && listed)
            || started.elapsed() > Duration::from_secs(10)
        {
            break library;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!(
        "MESSAGES: status {}; {}",
        library["status"], library["messages"]
    );
    // On a build without the messages button, the header alone (#411's
    // before).
    let button = widget(client, "header.messages").is_ok();
    for theme in ["graphite", "warm"] {
        client.call("ui.theme", json!({ "name": theme, "accent": "theme" }))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        client.screenshot(&format!("library-messages-{theme}"))?;
        if button {
            client.call("ui.click", json!({ "id": "header.messages" }))?;
            client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
            client.screenshot(&format!("library-messages-{theme}-open"))?;
            // A click outside closes the list.
            client.call("ui.click", json!({ "id": "mode.library" }))?;
            client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        }
    }
    client.call("ui.theme", json!({ "name": "graphite", "accent": "theme" }))?;
    if button {
        check(
            library["photos"] == 1,
            "Trip shows its one readable photo, not the Photos library's",
        )?;
        let messages = library["messages"].as_array().cloned().unwrap_or_default();
        check(
            messages.len() == 1
                && messages[0].to_string().contains("Locked")
                && !messages[0].to_string().contains("photoslibrary"),
            "one message, for the locked folder; the Photos library is skipped quietly",
        )?;
        client.execute("library.message.dismiss", json!({ "index": 0 }))?;
    }
    let folder_text = folder.to_str().ok_or("the folder is not UTF-8")?;
    client.execute("library.open_folder", json!({ "path": folder_text }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    Ok(())
}
