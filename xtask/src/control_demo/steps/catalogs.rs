use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let original = demo.dir.join(PRIMARY_ARCHIVE).canonicalize()?;
    let trip = original
        .parent()
        .ok_or("the demo archive has no folder")?
        .join("Trip 2026.lysarkiv");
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
    #[cfg(target_os = "macos")]
    let native = lysarkiv_env::var_os("LYSARKIV_CATALOG_NATIVE_SHOTS").is_some();
    #[cfg(target_os = "macos")]
    if native {
        sheet_shot(demo, "catalog.new", "catalogs-new-sheet.png")?;
    }
    switch(demo, "catalog.new", &trip)?;
    check(
        trip.join("archive.sqlite3").is_file()
            && trip.join("lock").is_file()
            && ["previews", "thumbnails", "luts", "settings"]
                .iter()
                .all(|name| trip.join(name).is_dir()),
        "the database, lock, previews, thumbnails, LUTs and settings are all inside the bundle",
    )?;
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
        shot["inspect"]["catalog"]["title"] == "Trip 2026",
        "the window title names the new archive",
    )?;
    check(
        shot["inspect"]["library"]["photos"] == 0,
        "the new archive starts empty",
    )?;
    #[cfg(target_os = "macos")]
    if native {
        demo.client
            .as_mut()
            .expect("connected")
            .execute("catalog.info.close", json!({}))?;
        sheet_shot(demo, "catalog.open", "catalogs-open-sheet.png")?;
    }
    switch(demo, "catalog.open", &original)?;
    switch(demo, "catalog.recent", &trip)?;
    let recent = demo
        .client
        .as_mut()
        .expect("connected")
        .screenshot("catalogs-recent")?;
    check(
        recent["inspect"]["catalog"]["recent"]
            .as_array()
            .is_some_and(|entries| {
                entries.iter().any(|entry| {
                    entry["path"] == trip.to_str().unwrap_or_default() && entry["available"] == true
                })
            }),
        "Open Recent lists the bundle, not its database",
    )?;
    #[cfg(target_os = "macos")]
    if native {
        recent_shot(demo)?;
    }
    switch(demo, "catalog.open", &original)?;
    // The Escape above doesn't always close a menu opened through System
    // Events, so this switch often quits with the menu on screen (#516).
    #[cfg(target_os = "macos")]
    if native {
        let log = fs::read_to_string(&demo.app.log)?;
        if log.contains("quit: closing the open menu first") {
            eprintln!("catalogs: the switch closed the open menu first");
            check(
                log.contains("quit: menu freed"),
                "the archive switch waits until the open menu is freed",
            )?;
        }
    }
    // Only this step's own temporary catalog is removed, to simulate an
    // unplugged disk. The demo's catalog and the user's files stay intact.
    fs::remove_dir_all(&trip)?;
    let client = demo.client.as_mut().expect("connected");
    client.execute("catalog.missing", json!({}))?;
    let missing = client.screenshot("catalogs-missing")?;
    check(
        missing["inspect"]["problem"]
            .to_string()
            .contains("Trip 2026.lysarkiv"),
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
fn sheet_shot(demo: &mut Demo<'_>, command: &str, name: &str) -> Result<(), Box<dyn Error>> {
    demo.client
        .as_mut()
        .expect("connected")
        .execute(command, json!({}))?;
    let list_view = if command == "catalog.open" {
        "key code 19 using {command down}"
    } else {
        ""
    };
    native_shot(
        demo,
        name,
        &format!(
            r#"
repeat 50 times
    if exists sheet 1 of window 1 then
        set panel to sheet 1 of window 1
        exit repeat
    end if
    delay 0.1
end repeat
if not (exists sheet 1 of window 1) then error "Archive sheet did not open"
{list_view}
delay 0.3
"#
        ),
    )
}

#[cfg(target_os = "macos")]
fn recent_shot(demo: &Demo<'_>) -> Result<(), Box<dyn Error>> {
    native_shot(
        demo,
        "catalogs-recent-menu.png",
        r#"
click menu bar item "File" of menu bar 1
set recentItem to menu item "Open Recent" of menu 1 of menu bar item "File" of menu bar 1
click recentItem
delay 0.2
set panel to menu 1 of recentItem
"#,
    )
}

#[cfg(target_os = "macos")]
fn native_shot(demo: &Demo<'_>, name: &str, show: &str) -> Result<(), Box<dyn Error>> {
    let pid = demo.app.child.id();
    let script = format!(
        r#"tell application "System Events" to tell (first process whose unix id is {pid})
set frontmost to true
{show}
set p to position of panel
set s to size of panel
return (item 1 of p as text) & "," & (item 2 of p as text) & "," & (item 1 of s as text) & "," & (item 2 of s as text)
end tell"#
    );
    let opened = Command::new("osascript").args(["-e", &script]).output()?;
    let capture = if opened.status.success() {
        let region = String::from_utf8_lossy(&opened.stdout).trim().to_owned();
        Command::new("screencapture")
            .args(["-x", &format!("-R{region}")])
            .arg(demo.dir.join(name))
            .status()
    } else {
        Err(std::io::Error::other(
            String::from_utf8_lossy(&opened.stderr).into_owned(),
        ))
    };
    // Leave neither a sheet nor a menu open if capture failed.
    let closed = Command::new("osascript").args(["-e", &format!(
        "tell application \"System Events\" to tell (first process whose unix id is {pid}) to key code 53"
    )]).status()?;
    check(closed.success(), "close the native archive sheet or menu")?;
    check(capture?.success(), name)?;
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
