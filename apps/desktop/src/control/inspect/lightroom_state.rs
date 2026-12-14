use serde_json::Value;
use slint::ComponentHandle;

use super as inspect;
use super::super::Host;
use crate::{AppWindow, LightroomState};

pub(in crate::control) fn add(inspected: &mut Value, host: &Host, app: &AppWindow) {
    inspected["lightroom"] = inspect::lightroom(&app.global::<LightroomState>());
    let state = app.global::<LightroomState>();
    inspected["lightroom"]["progress"] = serde_json::json!({
        "step": state.get_progress_step().as_str(),
        "done": state.get_progress_done(),
        "total": state.get_progress_total(),
        "count": state.get_progress_count().as_str(),
        "detail": state.get_progress_detail().as_str(),
        "elapsed": state.get_progress_elapsed().as_str(),
        "cancellable": state.get_cancellable(),
        "edits_paused": state.get_edits_paused(),
        "edit_pause_reason": state.get_edit_pause_reason().as_str(),
    });
    // #364: an import running with its dialog closed, the status bar and
    // Cancel import? ("quit" or "switch").
    inspected["lightroom"]["background"] = serde_json::json!({
        "running": state.get_background(),
        "status_visible": state.get_status_visible(),
        "status": state.get_status_label().as_str(),
        "problem": state.get_status_problem().as_str(),
        "confirm": state.get_confirm().as_str(),
        "quit_requested": state.get_quit_requested(),
    });
    inspected["lightroom"]["thumbnails"] = inspect::lightroom_thumbnails(
        host.library
            .try_borrow()
            .ok()
            .and_then(|library| library.lightroom_thumbnail_progress()),
    );
    inspected["lightroom"]["delta_e"] = inspect::lightroom_delta_e(
        host.library
            .try_borrow()
            .ok()
            .and_then(|library| library.lightroom_delta_e_progress()),
    );
    // Lightroom's preview beside our develop (#185): shown, the
    // source (extracted or the cache), its size, level and profile.
    inspected["reference"] = host
        .library
        .try_borrow()
        .map_or(Value::Null, |library| library.reference_report());
}
