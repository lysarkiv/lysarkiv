use super::survey_folder::survey_folder;
use super::*;

pub(super) fn prepare(
    context: &LaunchContext<'_>,
    _only: bool,
) -> Result<Option<App>, Box<dyn Error>> {
    Ok(Some(context.primary()?))
}

pub(super) fn run(
    app: &mut App,
    context: &LaunchContext<'_>,
    _steps: &Steps,
) -> Result<(), Box<dyn Error>> {
    leave_develop(app, context.dir, context.folder)
}

/// `--only relaunch`'s first launch: as the full demo's ends, the survey's
/// folder made and Develop open on a photo of the demo folder with its
/// panes resized.
fn leave_develop(app: &mut App, dir: &Path, folder: &Path) -> Result<(), Box<dyn Error>> {
    let mut client = Client::connect(app, dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    survey_folder(&mut client, folder, dir)?;
    client.execute("library.select", json!({ "index": 1 }))?;
    client.execute("library.open", json!({}))?;
    for (pane, size) in [("side", REMEMBERED_SIDE), ("filmstrip", REMEMBERED_STRIP)] {
        client.call("ui.layout", json!({ "pane": pane, "size": size }))?;
    }
    app.quit(&mut client)?;
    Ok(())
}
