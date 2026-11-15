//! The native "Open Folder…" picker.

use std::path::PathBuf;

/// Asks the user for a folder with the platform's own dialog. `Ok(None)`
/// means the user cancelled. Must be called on the UI (main) thread.
#[cfg(target_os = "macos")]
pub fn pick_folder() -> Result<Option<PathBuf>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::NSString;

    let main_thread =
        MainThreadMarker::new().ok_or("the folder picker must run on the main thread")?;
    let panel = NSOpenPanel::openPanel(main_thread);
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(false);
    panel.setPrompt(Some(&NSString::from_str("Open")));
    panel.setMessage(Some(&NSString::from_str(
        "Choose a folder of PEF or RAF photos. Originals are only read.",
    )));
    if panel.runModal() != NSModalResponseOK {
        return Ok(None);
    }
    let path = panel
        .URL()
        .and_then(|url| url.path())
        .ok_or("the folder picker returned no file path")?;
    Ok(Some(PathBuf::from(path.to_string())))
}

#[cfg(not(target_os = "macos"))]
pub fn pick_folder() -> Result<Option<PathBuf>, String> {
    Err("no native folder picker on this platform yet: pass a folder on the command line".into())
}
