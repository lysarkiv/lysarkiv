use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let original = demo.dir.join("catalog.sqlite3").canonicalize()?;
    let trip = demo.dir.join("Trip 2026.sqlite3");
    // A switch restarts the app in a fresh window; later steps expect this size.
    let before = demo
        .client
        .as_mut()
        .expect("connected")
        .call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    let window = &before["inspect"]["window"];
    let scale = number(&window["scale_factor"]).unwrap_or(1.0);
    let size = json!({
        "width": (number(&window["width"]).unwrap_or(0.0) / scale).round(),
        "height": (number(&window["height"]).unwrap_or(0.0) / scale).round(),
    });
    check(
        !trip.exists(),
        "the demo's new archive does not already exist",
    )?;
    switch(demo, "catalog.new", &trip)?;
    demo.client
        .as_mut()
        .expect("connected")
        .execute("catalog.info", json!({}))?;
    let shot = demo
        .client
        .as_mut()
        .expect("connected")
        .screenshot("catalogs-new")?;
    check(
        shot["inspect"]["catalog"]["title"] == "Trip 2026 — Lysarkiv",
        "the window title names the new archive",
    )?;
    #[cfg(target_os = "macos")]
    if std::env::var_os("LYSARKIV_CATALOG_NATIVE_SHOTS")
        .or_else(|| std::env::var_os("PHOTO_WORKFLOW_CATALOG_NATIVE_SHOTS"))
        .is_some()
    {
        native_shots(demo, &shot["inspect"]["catalog"])?;
    }
    check(
        shot["inspect"]["library"]["photos"] == 0,
        "the new archive starts empty",
    )?;
    switch(demo, "catalog.open", &original)?;
    switch(demo, "catalog.recent", &trip)?;
    demo.client
        .as_mut()
        .expect("connected")
        .screenshot("catalogs-recent")?;
    switch(demo, "catalog.open", &original)?;
    // Only this step's own temporary catalog is removed, to simulate an
    // unplugged disk. The demo's catalog and the user's files stay intact.
    fs::remove_file(&trip)?;
    let client = demo.client.as_mut().expect("connected");
    client.execute("catalog.missing", json!({}))?;
    let missing = client.screenshot("catalogs-missing")?;
    check(
        missing["inspect"]["problem"]
            .to_string()
            .contains("Trip 2026.sqlite3"),
        "the missing-archive note gives its former path",
    )?;
    client.execute("catalog.info", json!({}))?;
    let restored = client.screenshot("catalogs-restored")?;
    check(
        restored["inspect"]["catalog"]["path"] == original.to_str().ok_or("archive path")?,
        "the demo's own archive is restored for later steps",
    )?;
    client.execute("catalog.info.close", json!({}))?;
    client.call("window.resize", size)?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn native_shots(demo: &Demo<'_>, catalog: &Value) -> Result<(), Box<dyn Error>> {
    let window = catalog["native_window_id"]
        .as_i64()
        .ok_or("no native archive window")?;
    let title_path = demo.dir.join("catalogs-window-title.png");
    check(
        Command::new("screencapture")
            .args(["-x", "-o", &format!("-l{window}")])
            .arg(&title_path)
            .status()?
            .success(),
        "capture the app's window and title",
    )?;
    let pid = demo.app.child.id();
    let script = format!(
        r#"tell application "System Events" to tell (first process whose unix id is {pid})
set frontmost to true
click menu bar item "File" of menu bar 1
set p to position of menu 1 of menu bar item "File" of menu bar 1
set s to size of menu 1 of menu bar item "File" of menu bar 1
return (item 1 of p as text) & "," & (item 2 of p as text) & "," & (item 1 of s as text) & "," & (item 2 of s as text)
end tell"#
    );
    let opened = Command::new("osascript").args(["-e", &script]).output()?;
    let capture = if opened.status.success() {
        let region = String::from_utf8_lossy(&opened.stdout).trim().to_owned();
        Command::new("screencapture")
            .args(["-x", &format!("-R{region}")])
            .arg(demo.dir.join("catalogs-file-menu.png"))
            .status()
    } else {
        Err(std::io::Error::other(
            String::from_utf8_lossy(&opened.stderr).into_owned(),
        ))
    };
    // Close the menu even when capture fails; never leave the Mac in menu tracking.
    let closed = Command::new("osascript").args(["-e", &format!(
        "tell application \"System Events\" to tell (first process whose unix id is {pid}) to key code 53"
    )]).status()?;
    check(closed.success(), "close the native File menu")?;
    check(capture?.success(), "capture only the native File menu")?;
    Ok(())
}

fn switch(demo: &mut Demo<'_>, command: &str, path: &Path) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected");
    let token = client.token.clone();
    client.execute(command, json!({"path": path}))?;
    demo.client.take();
    let deadline = Instant::now() + LAUNCH_TIMEOUT;
    loop {
        if let Some(status) = demo.app.child.try_wait()? {
            return Err(format!("archive switch exited: {status}").into());
        }
        let changed = fs::read_to_string(demo.dir.join("control.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .is_some_and(|info| info["token"].as_str().is_some_and(|next| next != token));
        if changed {
            break;
        }
        check(
            Instant::now() < deadline,
            "the restarted archive opens its control channel",
        )?;
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut client = Client::connect(demo.app, demo.dir)?;
    let state = client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    check(
        state["inspect"]["catalog"]["path"]
            == path.canonicalize()?.to_str().ok_or("archive path")?,
        &format!("{command} opens the chosen archive"),
    )?;
    demo.client = Some(client);
    Ok(())
}
