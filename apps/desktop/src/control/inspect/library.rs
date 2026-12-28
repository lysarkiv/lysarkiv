use serde_json::{Value, json};
use slint::ComponentHandle;

use super as inspect;
use super::super::Host;
use crate::{AppWindow, LibraryState};

pub(in crate::control) fn add(
    inspected: &mut Value,
    host: &Host,
    app: &AppWindow,
    in_develop: bool,
) {
    // The photo culling applies to: the open one in Develop, else the
    // grid's selection.
    let active = if in_develop {
        host.editor.edits.borrow().photo_id().cloned()
    } else {
        None
    };
    let library_state = app.global::<LibraryState>();
    let library = host.library.try_borrow().ok().map(|library| {
        let photo = active.as_ref().or(library.selected_id());
        let volumes = library.volumes_report();
        let current = photo.and_then(|photo| library.photo(photo));
        let mut report = json!({
            "photos": library.photos().len(),
            // Photos whose whole catalog row is in (#520): those near the
            // screen.
            "details_held": library.details_held(),
            "shown": library.shown_count(),
            "filter": inspect::filter(library.filter(), library.availability_filter()),
            "status": library_state.get_status_label().as_str(),
            "selected": library.selected_index(),
            "selection": library.selection_ids().len(),
            "culling": photo
                .and_then(|photo| library.culling_of(photo))
                .map(|culling| inspect::culling(&culling)),
            "idle": library.is_idle(),
            "first_thumbnail_ms": library.first_thumbnail_latency().map(inspect::ms),
            // Whether that photo shows ● (#228).
            "in_target": photo.is_some_and(|photo| library.in_target(photo)),
            // The catalog's volumes (#227), the open folder's, the
            // content-probe question waiting for an answer, and how
            // many of the folder's photos are online, offline and
            // missing.
            "volumes": volumes["volumes"],
            "folder_volume": volumes["folder_volume"],
            "volume_question": volumes["question"],
            "availability": volumes["availability"],
            // The current photo's availability and volume.
            "current": current.map(|photo| json!({
                "file": photo.file_name,
                "availability": photo.availability.as_str(),
                // An unsupported file's picture (#282).
                "index_state": format!("{:?}", photo.index_state).to_lowercase(),
                "thumbnail": photo.thumbnail.as_ref().map(|entry| format!("{}x{}", entry.width, entry.height)),
                // What its tile shows: developed even unedited without an
                // embedded preview (#291), and whether it is on screen.
                "tile": tile(library.tile_look(&photo)),
                "volume": photo.volume.value(),
                // What it shows while away (#227 step 3).
                "offline_shows": library
                    .row(&photo.id)
                    .and_then(|row| library.offline_shows(row))
                    .map(|shows| shows.kind()),
                "stored_preview": library.stored_preview(&photo.id).map(|stale| {
                    if stale { "stale" } else { "current" }
                }),
            })),
        });
        // The source, the sidebar, the target and the collections
        // (#228).
        if let (Some(report), Value::Object(collections)) =
            (report.as_object_mut(), library.inspect_collections())
        {
            report.extend(collections);
        }
        // FOLDERS' volumes and folders and the background walks
        // (#227).
        if let (Some(report), Value::Object(folders)) =
            (report.as_object_mut(), library.inspect_folders())
        {
            report.extend(folders);
        }
        // Offline previews: the pass, the budget and each volume's
        // policy, rules, usage and the cost of each choice (#227).
        report["offline_previews"] = library.previews_report();
        // The open photo's chip and notice, the candidate's chip and
        // Previews… as shown (#227 step 3, #526).
        report["offline_view"] = library.offline_view_report(app);
        report["folder_render"] = library.folder_render_report(app);
        // Missing Photos, the detected moves and the relink sheet
        // (#227 step 4).
        if let (Some(report), Value::Object(relink)) =
            (report.as_object_mut(), library.inspect_relink())
        {
            report.extend(relink);
        }
        // File ▸ Import Photos…'s sheet, the running import and
        // Previous Import (#305).
        report["import"] = library.inspect_import();
        report["sidecars"] = library.inspect_sidecars();
        // Delete Rejected Photos… and Remove Photo…'s dialog (#316).
        report["remove_photos"] = library.inspect_removal();
        // The grid's stacks of versions (#320 step 3).
        report["stacks"] = library.inspect_stacks();
        // The header's messages (#411), newest first.
        report["messages"] = library.inspect_messages();
        report["sidebar"]["shown"] = json!(library_state.get_sidebar_shown());
        report["sidebar"]["width"] = json!(app.get_library_sidebar_width());
        report
    });
    let info = host
        .library
        .try_borrow()
        .ok()
        .and_then(|library| library.info_report());
    super::extend(
        inspected,
        json!({
            "library": library,
            // The survey (#132): its photos, the active one and each
            // tile's cell and photo rectangles (stage logical px).
            "survey": host
                .library
                .try_borrow()
                .ok()
                .and_then(|library| library.survey_report()),
        }),
    );
    // The grid's current photo's metadata as the Info panel shows it
    // (#191), with the stored details; null with no photo. Outside
    // `json!`, which is at its recursion limit.
    inspected["info"] = info.unwrap_or(Value::Null);
}

/// A tile's look and whether it is on screen (#291).
fn tile((look, shown): (Option<&str>, bool)) -> Value {
    json!({ "look": look, "shown": shown })
}
