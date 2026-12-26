use serde_json::{Map, Value, json};
use slint::{ComponentHandle, Model};

use super::super::{Host, dynamic_range_report, lens_report};
use crate::AppWindow;

pub(in crate::control) fn add(
    inspected: &mut Value,
    host: &Host,
    app: &AppWindow,
    in_develop: bool,
) {
    let controls: Map<String, Value> = host
        .editor
        .controls
        .iter()
        .map(|row| (row.id.to_string(), json!(row.value)))
        .collect();
    let process_version = if in_develop {
        (host.editor.photo().is_some())
            .then(|| host.editor.edits.borrow().process_version().number())
    } else {
        host.library.try_borrow().ok().and_then(|library| {
            library
                .selected_id()
                .map(|photo| library.process_of(photo).number())
        })
    };
    super::extend(
        inspected,
        json!({
            "controls_enabled": app.get_controls_enabled(),
            // The process version (#140) of the photo open in Develop, or
            // of the grid's current photo.
            "process_version": process_version,
            "latest_process": develop_settings::ProcessVersion::LATEST.number(),
            "controls": controls,
            // The open photo's edit summary ("Exposure +0.50 EV"; empty as
            // shot), which the status chip leaves out (#344).
            "edit_summary": in_develop.then(|| host.editor.edits.borrow().summary()),
            // Black & white (#130): on or off, and the filter preset its
            // mix matches ("custom" for none). The mix is in `controls`.
            "black_white": in_develop.then(|| {
                let edits = host.editor.edits.borrow();
                json!({
                    "enabled": edits.black_white_enabled(),
                    "filter": edits
                        .black_white_filter()
                        .map_or("custom", develop_settings::BlackWhiteFilter::id),
                })
            }),
            // The photo's LUT (#81): id, name, strength, input and whether
            // its file is missing; null for none.
            "lut": in_develop.then(|| crate::lut::inspect(host.editor.edits.borrow().lut())),
            "film": crate::film::inspect(&host.editor, in_develop),
            // The app-wide LUT store's LUTs (#368): id, name, folder, input.
            "luts": host.editor.luts.borrow().inspect(),
            // The store's folder and what moving older LUT folders into it did.
            "luts_store": host.editor.luts.borrow().inspect_store(),
            // The LUTs panel: rows, filter, highlight, preview and dialog.
            "luts_panel": crate::lut::inspect_panel(app, &host.editor),
            // The app's camera profile store and Settings › Profiles (#368).
            "profiles_store": host.editor.profiles.borrow().inspect(),
            "migrate": crate::migrate::inspect(&host.editor),
            // The lens profile corrections (#92).
            "lens": in_develop.then(|| lens_report(&host.editor)),
            "dynamic_range": in_develop.then(|| dynamic_range_report(&host.editor)),
            // The viewport's sharpening preview (#127): off, mask or detail.
            "detail_preview": crate::develop::detail_preview_name(
                host.editor.develop.detail_preview(),
            ),
            // The Develop panel's histogram of the frame on screen and the
            // clipping overlay (#144).
            "histogram_type": app.global::<crate::HistogramState>().get_mode().as_str(),
            "histogram": crate::develop::histogram::report(
                host.editor.develop.histogram().as_ref(),
            ),
            "clipping": {
                "highlights": host.editor.develop.clipping().highlights,
                "shadows": host.editor.develop.clipping().shadows,
                "shown": {
                    "highlights": host.editor.develop.shown_clipping().highlights,
                    "shadows": host.editor.develop.shown_clipping().shadows,
                },
            },
            // The Edit menu's undo and redo titles for Develop's photo.
            "history": {
                "undo": app.get_undo_label().as_str(),
                "redo": app.get_redo_label().as_str(),
            },
        }),
    );
    // The photo's camera profile (#254): name, file hash and whether it
    // is missing for the photo's camera, null for none; and the profiles
    // installed for its camera (name, file), null until it is open or
    // while the folders are read. Outside `json!`, which nests too deep.
    let camera = in_develop
        .then(|| host.editor.develop.camera_model())
        .flatten();
    inspected["profile"] = if in_develop {
        crate::camera_profile::inspect(host.editor.edits.borrow().profile(), camera.as_deref())
    } else {
        serde_json::Value::Null
    };
    // Process 14's DNG rendering (#284): whether the open photo's
    // ProfileGainTableMap applies, the profile its DNG embeds (used
    // unless a profile or *None* is chosen, #293) and the Profile
    // section's summary (the embedded profile's while it binds); null
    // until it is open.
    let profile_summary = app.global::<crate::ProfileState>().get_summary();
    inspected["dng_rendering"] = in_develop
        .then(|| host.editor.develop.dng_rendering())
        .flatten()
        .map_or(Value::Null, |(gain_map, embedded)| {
            json!({
                "gain_map": gain_map,
                "embedded_profile": embedded,
                "profile_summary": profile_summary.as_str(),
            })
        });
    inspected["camera_profiles"] = if in_develop {
        crate::camera_profile::inspect_installed(camera.as_deref())
    } else {
        serde_json::Value::Null
    };
    // The Colour Mixer (#249): the view (a band, or a channel across
    // the bands), the target tool, and the bands and Calibration
    // primaries changed. The sliders are in `controls`.
    inspected["color_mixer"] = json!(in_develop.then(|| host.editor.inspect_mixer()));
    // Colour Grading (#267): the range shown and the ranges changed.
    inspected["color_grading"] = json!(in_develop.then(|| host.editor.inspect_grading()));
    // The develop presets (#188): folders, presets, the last applied,
    // and the Develop panel's Presets section (`panel`).
    inspected["presets"] = crate::presets::inspect(app, &host.editor);
    // Mask presets (#417): the folder's groups and presets with their
    // edits, and the Masks panel's name field.
    inspected["mask_presets"] = crate::mask_presets::inspect(&host.editor);
    // The Tone Curve (#248): the shown channel, the target tool, the
    // edited channels, splits and stored points; null outside Develop.
    // The parametric amounts are in `controls`.
    inspected["tone_curve"] = if in_develop {
        crate::tone_curve::inspect(app, &host.editor.edits.borrow())
    } else {
        Value::Null
    };
}
