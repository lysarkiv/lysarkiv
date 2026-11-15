//! The native folder pickers: "Open Folder…" and the export destination.

use std::path::{Path, PathBuf};

/// Asks the user for a folder of photos to open with the platform's own
/// dialog. `Ok(None)` means the user cancelled. Must be called on the UI
/// (main) thread.
pub fn pick_folder() -> Result<Option<PathBuf>, String> {
    choose_folder(
        "Open",
        "Choose a folder of PEF or RAF photos. Originals are only read.",
        false,
        None,
    )
}

/// Asks the user where exported JPEGs go, starting in `start` when given.
/// New folders can be created in the dialog.
pub fn pick_export_folder(start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    choose_folder(
        "Choose",
        "Choose the folder the exported JPEGs are written to.",
        true,
        start,
    )
}

#[cfg(target_os = "macos")]
fn choose_folder(
    prompt: &str,
    message: &str,
    can_create: bool,
    start: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::{NSString, NSURL};

    let main_thread =
        MainThreadMarker::new().ok_or("the folder picker must run on the main thread")?;
    let panel = NSOpenPanel::openPanel(main_thread);
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(can_create);
    panel.setPrompt(Some(&NSString::from_str(prompt)));
    panel.setMessage(Some(&NSString::from_str(message)));
    if let Some(start) = start.and_then(Path::to_str) {
        let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(start), true);
        panel.setDirectoryURL(Some(&url));
    }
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
fn choose_folder(
    _prompt: &str,
    _message: &str,
    _can_create: bool,
    _start: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    Err("no native folder picker on this platform yet: pass a folder on the command line".into())
}
