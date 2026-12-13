use serde_json::{Value, json};
use slint::ComponentHandle;

use super as inspect;
use super::super::Host;
use crate::{AppWindow, window_chrome};

pub(in crate::control) fn add(inspected: &mut Value, host: &Host, app: &AppWindow) {
    let report = host.editor.develop.render_report();
    let error = host.render_error(app);
    let mut render = inspect::render(&report, error.as_deref());
    // The banner's few words (#109), e.g. "file truncated".
    let reason = app.get_unavailable_reason();
    render["reason"] = json!((error.is_some() && !reason.is_empty()).then_some(reason.as_str()));
    let captures = host.captures.get();
    let window = app.window();
    let size = window.size();
    let visibility = window_chrome::visibility(app);
    super::extend(
        inspected,
        json!({
            // Resident and peak resident bytes, where the platform says.
            "memory": crate::memory::report(),
            // Descriptors open, the soft limit (raised at launch) and the
            // budget (#180).
            "open_files": crate::open_files::report(),
            "render": render,
            "frames": {
                "rendered": inspect::frames(&report.frames),
                "window": report.frames.count.saturating_sub(captures.count),
                "offscreen": captures.count,
                "offscreen_last_ms": inspect::ms(captures.last),
                "offscreen_total_ms": inspect::ms(captures.total),
            },
            "window": {
                "width": size.width,
                "height": size.height,
                "scale_factor": window.scale_factor(),
                "visible": visibility.map(|v| v.visible),
                "on_active_space": visibility.map(|v| v.on_active_space),
                "app_active": visibility.map(|v| v.app_active),
            },
            "uptime_ms": inspect::ms(host.started.elapsed()),
        }),
    );
}
