//! The native pickers: a folder of photos, Import's source and destination
//! (#305), the export destination, a LUT to import (#81), a Lightroom
//! catalog and its moved folders (#185), and a preset to import or the
//! folder to export one to (#188).

use std::path::{Path, PathBuf};

/// Asks the user for a folder of photos to open with the platform's own
/// dialog. `Ok(None)` means the user cancelled. Must be called on the UI
/// (main) thread.
pub fn pick_folder() -> Result<Option<PathBuf>, String> {
    choose(
        "Open",
        "Choose a folder of RAW photos. Originals are only read unless you move them to the Trash.",
        Choose::Folder { can_create: false },
        None,
    )
}

/// Asks the user for a folder (or card) to import photos from (#305).
pub fn pick_import_folder(start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    choose(
        "Choose",
        "Choose a folder or memory card to import photos from. Originals are only read unless you move them to the Trash.",
        Choose::Folder { can_create: false },
        start,
    )
}

/// Asks the user where Import's Copy puts the copies (#305), starting in
/// `start`. New folders can be created in the dialog.
pub fn pick_import_destination(start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    choose(
        "Choose",
        "Choose the folder Import copies photos into. Nothing there is overwritten.",
        Choose::Folder { can_create: true },
        start,
    )
}

/// Asks the user for the folder that now holds missing photos (#227 step
/// 4): Find Missing Folder… and Locate…. The catalog is only changed after
/// the plan is confirmed.
pub fn pick_relink_folder(name: &str, start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    choose(
        "Choose",
        &format!("Choose the folder that now holds “{name}”. Nothing on disk is changed."),
        Choose::Folder { can_create: false },
        start,
    )
}

/// Asks the user where exported JPEGs go, starting in `start` when given.
/// New folders can be created in the dialog.
pub fn pick_export_folder(start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    choose(
        "Choose",
        "Choose the folder the exported JPEGs are written to.",
        Choose::Folder { can_create: true },
        start,
    )
}

/// Asks the user for a `.cube` 3D LUT to import (#81). Any file can be
/// chosen; the import checks it and says what is wrong.
pub fn pick_lut_file() -> Result<Option<PathBuf>, String> {
    choose(
        "Import",
        "Choose a 3D LUT (.cube) to import. It is copied into the catalog.",
        Choose::File,
        None,
    )
}

/// Asks the user for a Lightroom Classic catalog (`.lrcat`) to import
/// from (#185). It is only read.
pub fn pick_lightroom_catalog() -> Result<Option<PathBuf>, String> {
    choose(
        "Choose",
        "Choose a Lightroom Classic catalog (.lrcat). It is only read, never changed.",
        Choose::File,
        None,
    )
}

/// Asks the user for the folder a Lightroom root folder `name` moved to,
/// starting in `start` when given.
pub fn pick_replacement_root(name: &str, start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    choose(
        "Choose",
        &format!("Choose the folder that now holds Lightroom's folder “{name}”."),
        Choose::Folder { can_create: false },
        start,
    )
}

/// Asks the user for presets to import (#175, #255): PWL's own, or
/// Lightroom or Camera Raw develop presets; a file, or a folder of them.
pub fn pick_presets() -> Result<Option<PathBuf>, String> {
    choose(
        "Review",
        "Choose a preset (PWL, Lightroom .lrtemplate or Camera Raw .xmp, whatever its \
         extension) or a folder of them. They are read, never changed; you review the \
         import before anything is written.",
        Choose::FileOrFolder,
        None,
    )
}

/// Asks the user for the folder a preset is exported to (#188).
pub fn pick_preset_export_folder() -> Result<Option<PathBuf>, String> {
    choose(
        "Export",
        "Choose the folder the preset (.json) is written to.",
        Choose::Folder { can_create: true },
        None,
    )
}

/// What a picker chooses.
#[derive(Clone, Copy)]
enum Choose {
    Folder { can_create: bool },
    File,
    FileOrFolder,
}

#[cfg(target_os = "macos")]
fn choose(
    prompt: &str,
    message: &str,
    what: Choose,
    start: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::{NSString, NSURL};

    let main_thread = MainThreadMarker::new().ok_or("the picker must run on the main thread")?;
    let panel = NSOpenPanel::openPanel(main_thread);
    panel.setCanChooseDirectories(!matches!(what, Choose::File));
    panel.setCanChooseFiles(!matches!(what, Choose::Folder { .. }));
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(matches!(what, Choose::Folder { can_create: true }));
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
        .ok_or("the picker returned no file path")?;
    Ok(Some(PathBuf::from(path.to_string())))
}

#[cfg(not(target_os = "macos"))]
fn choose(
    _prompt: &str,
    _message: &str,
    what: Choose,
    _start: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    Err(match what {
        Choose::Folder { .. } => {
            "no native folder picker on this platform yet: pass a folder on the command line"
        }
        Choose::File | Choose::FileOrFolder => {
            "no native file picker on this platform yet: pass a path to the command"
        }
    }
    .into())
}
