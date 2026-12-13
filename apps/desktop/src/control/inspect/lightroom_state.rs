use serde_json::Value;
use slint::ComponentHandle;

use super as inspect;
use super::super::Host;
use crate::{AppWindow, LightroomState};

pub(in crate::control) fn add(inspected: &mut Value, host: &Host, app: &AppWindow) {
    inspected["lightroom"] = inspect::lightroom(&app.global::<LightroomState>());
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
