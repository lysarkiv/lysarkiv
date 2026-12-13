use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    help_menu(client, &demo.dir.join("help"))
}

/// The Help menu (#255): the User Guide and Keyboard Shortcuts (recorded,
/// not opened: `PHOTO_WORKFLOW_NO_OPEN`), and Command Line Tool…, whose
/// Install links pwl into this step's own folder, never ~/.local/bin.
fn help_menu(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    let _ = fs::remove_dir_all(dir);
    let bin = dir.join("bin");
    client.execute("help.user_guide", json!({}))?;
    let guide = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let opened = guide["inspect"]["help"]["last_opened"].clone();
    check(
        opened.as_str().is_some_and(|path| {
            path.ends_with("user-guide.md") || path.ends_with("user-guide.html")
        }),
        &format!("Help opens the User Guide ({opened})"),
    )?;
    client.execute("help.shortcuts", json!({}))?;
    client.execute(
        "help.cli",
        json!({ "dir": bin.to_str().ok_or("the help folder is not UTF-8")? }),
    )?;
    let dialog = client.screenshot("03-help-command-line-tool")?;
    let help = &dialog["inspect"]["help"];
    eprintln!("help: pwl {} link {}", help["pwl"], help["cli"]["link"]);
    check(
        help["cli"]["open"] == true,
        "the Command Line Tool dialog is open",
    )?;
    client.check_labelled("the Command Line Tool dialog")?;
    if let Some(pwl) = help["pwl"].as_str() {
        client.call("ui.click", json!({ "id": "help.cli.install" }))?;
        let installed = client.screenshot("03-help-installed")?;
        check(
            fs::read_link(bin.join("pwl")).is_ok_and(|target| target == Path::new(pwl))
                && installed["inspect"]["help"]["cli"]["failed"] == false,
            "Install links pwl into the chosen folder",
        )?;
    } else {
        eprintln!("help: this build has no pwl beside the app (--no-build?); Install not tried");
    }
    client.call("ui.click", json!({ "id": "help.cli.close" }))?;
    let closed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        closed["inspect"]["help"]["cli"]["open"] == false,
        "Close puts the dialog away",
    )?;
    Ok(())
}
