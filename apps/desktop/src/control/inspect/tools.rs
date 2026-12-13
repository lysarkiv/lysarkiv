use serde_json::{Value, json};
use slint::ComponentHandle;

use super as inspect;
use super::super::Host;
use crate::{AppWindow, CropState, RulerState};

pub(in crate::control) fn add(
    inspected: &mut Value,
    host: &Host,
    app: &AppWindow,
    in_develop: bool,
) {
    let crop = app.global::<CropState>();
    let ruler = app.global::<RulerState>();
    super::extend(
        inspected,
        json!({
            // The crop tool while it is open, its straighten ruler (#120),
            // guided perspective (#129) and its view's zoom and fit (#142).
            "crop": crop.get_active().then(|| json!({
                "preset": crop.get_preset().as_str(),
                "portrait": crop.get_portrait(),
                "locked": crop.get_locked(),
                "overlay": crop.get_overlay().as_str(),
                "custom_open": crop.get_custom_open(),
                "straighten": crop.get_straighten(),
                "changed": crop.get_changed(),
                // The crop on screen (physical viewport pixels) and what
                // the pointer is over there (#186).
                "rect": [crop.get_x0(), crop.get_y0(), crop.get_x1(), crop.get_y1()],
                "cursor": crop.get_cursor().as_str(),
                "ruler": ruler.get_active(),
                "ruler_drawing": ruler.get_drawing(),
                "guided": host.editor.inspect_guides(),
                "view": host.editor.inspect_crop_view(),
            })),
            // The open photo's healed and cloned spots (#131), live, in the
            // stored (sensor) frame: fractions of its width and height, the
            // radius a fraction of its long side.
            "spots": in_develop.then(|| {
                crate::spots::inspect_spots(
                    host.editor.edits.borrow().spots(),
                    host.editor.develop.framing(),
                )
            }),
            // The spot tool while it is open: its selection, brush,
            // visualise mode and the spots on screen.
            "spot_tool": host.editor.inspect_spot_tool(),
            // The open photo's guided-perspective guides kept with its
            // committed edit (#136), as shot (fractions of the frame before
            // the user's turns and flip), and the values they solve from.
            "guides": in_develop.then(|| {
                let edits = host.editor.edits.borrow();
                let kept = &edits.document().committed().guides;
                let base = kept.base();
                json!({
                    "guides": crate::guides::inspect_kept(kept.guides()),
                    "base": {
                        "vertical": base.vertical,
                        "horizontal": base.horizontal,
                        "straighten": base.straighten_degrees,
                    },
                })
            }),
            // The open photo's framing at its developed size (#121): what
            // an export at the original size measures.
            "framing": in_develop
                .then(|| host.editor.develop.crop_source())
                .flatten()
                .map(|(stored, exif, default_crop)| {
                    let geometry = host.editor.edits.borrow().geometry();
                    inspect::framing(&develop_pyramid::Framing::with_lens(
                        stored,
                        exif,
                        geometry,
                        default_crop,
                        host.editor.develop.lens(),
                    ))
                }),
        }),
    );
    // The open photo's masked local adjustments (#198), live, in the
    // as-shot frame: fractions of its width and height, radii
    // fractions of its long side; null outside Develop.
    inspected["masks"] = if in_develop {
        crate::masks::inspect_masks(host.editor.edits.borrow().masks()).into()
    } else {
        Value::Null
    };
    // The Masks tool while it is open (#198): its selection, armed
    // shape, drag, overlay and the marks on screen.
    inspected["mask_tool"] = host.editor.inspect_mask_tool().unwrap_or(Value::Null);
}
