use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    app_settings(client)
}

fn app_settings(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let commands = client.call("commands.list", json!({}))?;
    let commands = commands
        .as_array()
        .or_else(|| commands["commands"].as_array())
        .ok_or("commands.list has no commands")?;
    for (id, menu) in [
        ("app.settings", "Photo Workflow Lab"),
        ("settings.copy", "Photo"),
        ("settings.paste", "Photo"),
        ("develop.reset_all", "Photo"),
        ("view.before", "View"),
    ] {
        check(
            commands
                .iter()
                .any(|command| command["id"] == id && command["menu"] == menu),
            &format!("{id} belongs to {menu}"),
        )?;
    }
    check(
        !commands.iter().any(|command| {
            command["menu"]
                .as_str()
                .is_some_and(|menu| menu.starts_with("Settings"))
        }),
        "no former Settings menu remains",
    )?;
    #[cfg(target_os = "macos")]
    {
        let shortcut = client.call("ui.settings_shortcut", json!({}))?;
        check(shortcut["handled"] == true, "the native menu handles Cmd-,")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if client.call("ui.inspect", json!({}))?["settings"]["visible"] == true {
                break;
            }
            check(
                client.call("ui.inspect", json!({}))?["settings"]["open_requests"] == 1,
                "Cmd-, opens Settings exactly once",
            )?;
            check(Instant::now() < deadline, "Cmd-, opens Settings")?;
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    #[cfg(not(target_os = "macos"))]
    client.execute("app.settings", json!({}))?;
    for theme in ["graphite", "warm"] {
        client.execute("appearance.theme", json!({"name": theme}))?;
        let shot = client.call(
            "ui.screenshot",
            json!({
                "name": format!("settings-{theme}"), "window": "settings",
            }),
        )?;
        check(
            shot["inspect"]["settings"]["visible"] == true
                && shot["inspect"]["settings"]["theme"] == theme,
            "Settings follows the live app theme",
        )?;
    }
    #[cfg(target_os = "macos")]
    check(
        client.call("ui.settings_shortcut", json!({}))?["handled"] == true,
        "Cmd-, remains available while Settings is focused",
    )?;
    for open in ["import", "reopen"] {
        client.execute("app.at_launch", json!({"open": open}))?;
        let inspected = client.call("ui.inspect", json!({}))?;
        check(
            inspected["settings"]["launch_import"] == (open == "import"),
            "At Launch follows the stable command",
        )?;
    }
    client.execute("appearance.theme", json!({"name": "graphite"}))?;
    client.execute("app.settings", json!({"shown": false}))?;
    // Crop changes a tracked menu title and enabled states. This exercises
    // muda's teardown/rebuild after the native application menu was repaired.
    if client.call("ui.inspect", json!({}))?["mode"] != "develop" {
        client.execute("view.develop", json!({}))?;
    }
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    for command in ["crop.toggle", "crop.cancel"] {
        client.execute(command, json!({}))?;
        client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
        #[cfg(target_os = "macos")]
        {
            let before = client.call("ui.inspect", json!({}))?["settings"]["open_requests"]
                .as_u64()
                .ok_or("missing Settings open count")?;
            check(
                client.call("ui.settings_shortcut", json!({}))?["handled"] == true,
                "Cmd-, survives the menu rebuild",
            )?;
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let state = client.call("ui.inspect", json!({}))?;
                if state["settings"]["visible"] == true {
                    check(
                        state["settings"]["open_requests"] == before + 1,
                        "the rebuilt menu opens Settings exactly once",
                    )?;
                    break;
                }
                check(Instant::now() < deadline, "rebuilt Cmd-, opens Settings")?;
                std::thread::sleep(Duration::from_millis(20));
            }
            client.execute("app.settings", json!({"shown":false}))?;
        }
    }
    Ok(())
}
