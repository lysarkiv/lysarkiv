use serde_json::{Value, json};
use slint::{ComponentHandle, Model};

use crate::{AppWindow, ExportState};

pub(in crate::control) fn add(inspected: &mut Value, app: &AppWindow) {
    let export = app.global::<ExportState>();
    // Output sharpening (#300): `off` or `screen`, the level, and the
    // values the Custom sliders show (the level's unless Custom).
    let sharpen_level = ["low", "standard", "high", "custom"]
        .get(usize::try_from(export.get_sharpen_level()).unwrap_or(1))
        .copied()
        .unwrap_or("standard");
    let sharpen = json!({
        "for": if export.get_sharpen_mode() == 1 { "screen" } else { "off" },
        "level": sharpen_level,
        "amount": export.get_sharpen_amount(),
        "radius": f64::from((export.get_sharpen_radius() * 10.0).round()) / 10.0,
        "threshold": export.get_sharpen_threshold(),
    });
    // The export dialog (#62, #298), apart to keep `json!` shallow.
    let export_state = json!({
        "dialog_open": export.get_dialog_open(),
        "folder": export.get_folder().as_str(),
        "problem": export.get_problem().as_str(),
        // A folder Export creates (#298).
        "folder_note": export.get_folder_note().as_str(),
        // The file-name template and the first photo's path (#298).
        "template": export.get_template().as_str(),
        "example": export.get_example().as_str(),
        // Export profiles (#298): File > Export with's names, the
        // dialog's choice (null for none) and whether its fields
        // still match it.
        "profiles": export.get_profile_names().iter().map(|name| name.to_string()).collect::<Vec<_>>(),
        "profile": usize::try_from(export.get_profile_index() - 1)
            .ok()
            .and_then(|index| export.get_profile_names().row_data(index))
            .map(|name| name.to_string()),
        "profile_modified": export.get_profile_modified(),
        "profile_note": export.get_profile_note().as_str(),
        // The chosen profile's size, quality and sharpening (#300).
        "profile_summary": export.get_profile_summary().as_str(),
        "sharpen": sharpen,
        "metadata": crate::export::metadata_choice(export.get_metadata_index()).as_str(),
        // The Keywords choice (#228): `hierarchy` or `leaves`.
        "keywords": crate::export::keyword_choice(export.get_keywords_mode()).as_str(),
        // The files' colour space: `srgb` or `display-p3`.
        "colour_space": crate::export::colour_space_choice(export.get_colour_space_index()).as_str(),
        // Photos left out, e.g. offline originals (#227 step 3).
        "note": export.get_note().as_str(),
        "running": export.get_running(),
        "progress": export.get_progress(),
        "status": export.get_status_visible().then(|| export.get_progress_label().to_string()),
    });
    inspected["export"] = export_state;
}
