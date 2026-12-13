use serde_json::{Value, json};
use slint::ComponentHandle;

use super as inspect;
use super::super::Host;
use crate::{AppWindow, AvailabilityStatus, CompareState};

pub(in crate::control) fn add(inspected: &mut Value, host: &Host, app: &AppWindow) {
    let compare = app.global::<CompareState>();
    super::extend(
        inspected,
        json!({
            // The colour theme (Settings window’s Appearance section, #94).
            "appearance": host.appearance(app),
            // The view, which of its panels show (#106) and their sizes
            // (#160).
            "layout": crate::layout::inspect(app),
            "compare": compare.get_active().then(|| json!({
                "select": compare.get_select_name().as_str(),
                "candidate": compare.get_candidate_name().as_str(),
                "active_pane": compare.get_active_pane(),
                "linked": compare.get_linked(),
                "candidate_ready": compare.get_candidate_ready(),
                "candidate_unavailable": (compare.get_candidate_availability()
                    == AvailabilityStatus::Unavailable)
                    .then(|| json!({
                        "error": compare.get_candidate_status().as_str(),
                        "reason": compare.get_candidate_reason().as_str(),
                    })),
            })),
            // Each pane's view: zoom, and the centre as a fraction of
            // the framed image (comparable across photos).
            "views": host.editor.develop.view_states().map(|view| view.map(inspect::view)),
            // How long zooms glide (#71); zero under Reduce Motion.
            "motion": {
                "zoom_ease_ms": inspect::ms(crate::motion::zoom_ease(app)),
                "reduced": crate::motion::reduced(),
            },
        }),
    );
    // The Help menu (#255): the guide's pages, the bundled pwl, the
    // Command Line Tool dialog and the last page opened; and the
    // problem banner's message, or null.
    inspected["help"] = crate::help::inspect(app);
    inspected["settings"] = crate::preferences::inspect();
    inspected["catalog"] = crate::catalogs::inspect(app);
    // The info overlay (#317): the mode (off, info1, info2), whether it
    // shows, its lines, both sets' templates and lines, and the values.
    inspected["info_overlay"] = crate::info_overlay::inspect(app);
    inspected["problem"] = crate::help::inspect_problem(app);
}
