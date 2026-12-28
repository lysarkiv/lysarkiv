//! Detail ▸ Noise Reduction (#321) on the real window: its six rows under
//! their own heading at the defaults; Option/Alt-dragging a Luminance
//! slider shows what is smoothed and is still one step, a Colour slider
//! has no grey view; `view.detail_preview` names the mode; `develop.set`
//! and undo reach the controls; and a photo on process 16 shows them
//! disabled, needing process 17.

use std::rc::Rc;

use catalog_sqlite::EditCatalog;
use develop_settings::{EditDocument, EditHistory, ProcessVersion};
use serde_json::{Value, json};
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model};

use super::{Harness, scroll_panel_to};
use crate::develop::detail_preview_name;
use crate::{ControlRow, DetailPreview, NoiseReductionState};

const IDS: [(&str, &str, f32); 6] = [
    ("detail.noise_luminance", "Luminance", 0.0),
    ("detail.noise_luminance_detail", "Luminance Detail", 50.0),
    ("detail.noise_luminance_contrast", "Luminance Contrast", 0.0),
    ("detail.noise_color", "Colour", 25.0),
    ("detail.noise_color_detail", "Colour Detail", 50.0),
    ("detail.noise_color_smoothness", "Colour Smoothness", 50.0),
];

fn row(ui: &Harness, id: &str) -> ControlRow {
    ui.editor
        .controls
        .iter()
        .find(|row| row.id == id)
        .unwrap_or_else(|| panic!("{id}"))
}

fn workspace(name: &str) -> std::path::PathBuf {
    let workspace = std::env::temp_dir().join(format!("lysarkiv321-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    workspace
}

#[test]
fn noise_reduction_rows_preview_set_and_undo() {
    let workspace = workspace("noise-ui");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let mode = |ui: &Harness| detail_preview_name(ui.editor.develop.detail_preview());
    let detail = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .detail
            .clone()
    };

    // A new photo is on the latest process: six enabled rows at the
    // defaults, under their own heading; Luminance's preview what is
    // smoothed, Colour's none.
    for (id, label, default) in IDS {
        let row = row(&ui, id);
        assert_eq!(row.label, label, "{id}");
        assert_eq!(row.default_value, default, "{id}");
        assert_eq!(row.value, default, "{id}");
        assert!(row.enabled, "{id}");
        assert_eq!(row.heading_id, "noise_reduction", "{id}");
        let preview = if id.starts_with("detail.noise_luminance") {
            "noise"
        } else {
            ""
        };
        assert_eq!(row.preview, preview, "{id}");
    }

    // Drags `id` 40 px right, reporting the preview mid-drag.
    let drag = |ui: &mut Harness, id: &str, alt: bool| {
        let slider = scroll_panel_to(ui, id);
        let from = slider.point(0.5, 0.5);
        if alt {
            ui.dispatch(WindowEvent::KeyPressed {
                text: Key::Alt.into(),
            });
        }
        ui.press(from.x, from.y);
        let mut during = Vec::new();
        for step in 1..=4 {
            ui.wait(16);
            ui.dispatch(WindowEvent::PointerMoved {
                position: LogicalPosition::new(from.x + 10.0 * step as f32, from.y),
            });
            during.push(mode(ui));
        }
        ui.release(from.x + 40.0, from.y);
        if alt {
            ui.dispatch(WindowEvent::KeyReleased {
                text: Key::Alt.into(),
            });
        }
        ui.wait(1_000);
        ui.render();
        during
    };
    let steps = ui.steps().0;
    assert_eq!(
        drag(&mut ui, "slider.detail.noise_luminance", true),
        ["noise"; 4]
    );
    assert_eq!(mode(&ui), "off", "released");
    assert_eq!(ui.steps().0, steps + 1, "an Alt-drag is still one step");
    assert!(detail(&ui).noise_luminance > 0.0);
    assert_eq!(
        drag(&mut ui, "slider.detail.noise_color", true),
        ["off"; 4],
        "Colour has no grey view"
    );
    assert_eq!(ui.steps().0, steps + 2);
    assert!(detail(&ui).noise_color > 25.0);

    // The heading starts collapsed and then names what is changed.
    assert!(crate::layout::COLLAPSED_BY_DEFAULT.contains(&"noise_reduction"));
    let summary = ui.app.global::<NoiseReductionState>().get_summary();
    assert!(
        summary.starts_with("Luminance ") && summary.contains(", Colour "),
        "{summary}"
    );

    // The command names the mode, and the UI global follows it.
    run("view.detail_preview", json!({ "mode": "noise" })).expect("noise");
    assert_eq!(mode(&ui), "noise");
    assert_eq!(ui.app.global::<DetailPreview>().get_mode(), "noise");
    run("view.detail_preview", json!({ "mode": "off" })).expect("off");

    // `develop.set` is one step; undo takes it back, then the drags.
    run(
        "develop.set",
        json!({
            "detail.noise_luminance_contrast": 30.0,
            "detail.noise_color_smoothness": 80.0,
        }),
    )
    .expect("set");
    ui.render();
    assert_eq!(ui.steps().0, steps + 3);
    let set = detail(&ui);
    assert_eq!(
        (set.noise_luminance_contrast, set.noise_color_smoothness),
        (30.0, 80.0)
    );
    assert_eq!(row(&ui, "detail.noise_color_smoothness").value, 80.0);
    run("develop.undo", json!({})).expect("undo");
    ui.render();
    let undone = detail(&ui);
    assert_eq!(
        (
            undone.noise_luminance_contrast,
            undone.noise_color_smoothness
        ),
        (0.0, 50.0)
    );
    assert!(undone.noise_color > 25.0, "the drag is kept");
    run("develop.undo", json!({})).expect("undo");
    run("develop.undo", json!({})).expect("undo");
    ui.render();
    assert!(detail(&ui).is_default(), "{:?}", detail(&ui));
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn noise_reduction_needs_process_17() {
    let workspace = workspace("noise-v16");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    {
        let document = EditDocument::new(
            develop_settings::DevelopSettings {
                process_version: ProcessVersion::V16,
                ..develop_settings::DevelopSettings::default()
            },
            EditHistory::default(),
        );
        let mut edits = EditCatalog::open(&catalog).expect("catalog");
        let photo = edits.photo_for_source(&source).expect("photo");
        edits.save(&photo, &document).expect("save");
    }
    let ui = Harness::new(&catalog, &source);
    for (id, ..) in IDS {
        let row = row(&ui, id);
        assert!(!row.enabled, "{id}");
        assert_eq!(row.needs_process, 17, "{id}");
    }
    // Sharpening keeps working on process 16.
    assert!(row(&ui, "detail.sharpen_amount").enabled);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Before process 17 the panel offers Update to Current Process exactly
/// once: on the Noise Reduction heading from process 6, even where the row
/// above it is Presence ▸ Detail needing process 9 (processes 6–8), and on
/// Sharpening's before process 6.
#[test]
fn one_update_button_on_every_older_process() {
    let workspace = workspace("noise-update");
    let catalog = workspace.join("catalog.sqlite3");
    let processes = [
        (ProcessVersion::V2, "sharpening"),
        (ProcessVersion::V5, "sharpening"),
        (ProcessVersion::V6, "noise_reduction"),
        (ProcessVersion::V7, "noise_reduction"),
        (ProcessVersion::V8, "noise_reduction"),
        (ProcessVersion::V9, "noise_reduction"),
        (ProcessVersion::V16, "noise_reduction"),
    ];
    let source = |process: ProcessVersion| workspace.join(format!("v{}.pef", process.number()));
    {
        let mut edits = EditCatalog::open(&catalog).expect("catalog");
        for (process, _) in processes {
            std::fs::write(source(process), b"raw").expect("source");
            let document = EditDocument::new(
                develop_settings::DevelopSettings {
                    process_version: process,
                    ..develop_settings::DevelopSettings::default()
                },
                EditHistory::default(),
            );
            let photo = edits.photo_for_source(&source(process)).expect("photo");
            edits.save(&photo, &document).expect("save");
        }
    }
    let mut ui = Harness::new(&catalog, &source(processes[0].0));
    for (process, heading) in processes {
        ui.open(&source(process));
        ui.render();
        let headings: Vec<String> = ui
            .app
            .get_sections()
            .iter()
            .filter(|span| span.offers_update)
            .map(|span| span.heading_id.to_string())
            .collect();
        let rows: Vec<String> = ui
            .editor
            .controls
            .iter()
            .filter(|row| row.offers_update)
            .map(|row| row.id.to_string())
            .collect();
        assert_eq!(
            (headings, rows),
            (vec![heading.to_owned()], vec![]),
            "{process:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The six rows' labels fit their column at the panel's normal width: beneath
/// the Luminance and Colour sub-headings they read Amount, Detail, Contrast
/// and Amount, Detail, Smoothness, never "Luminanc…" (#321). An elided
/// label ends in the dots of "…", a mark a pixel or two tall; one that
/// fits ends in a letter.
/// The accessible names keep the full, distinct labels.
#[test]
fn noise_reduction_labels_fit_beside_their_sliders() {
    use crate::control::widgets;
    let workspace = workspace("noise-labels");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let window = ui.app.window();
    let scale = window.scale_factor();
    let shorts = [
        "Amount",
        "Detail",
        "Contrast",
        "Amount",
        "Detail",
        "Smoothness",
    ];
    for ((id, label, _), short) in IDS.into_iter().zip(shorts) {
        let row = row(&ui, id);
        assert_eq!(row.short_label, short, "{id}");
        assert_eq!(row.label, label, "{id}");
        scroll_panel_to(&mut ui, &format!("slider.{id}"));
        let list = widgets::list(&ui.app);
        let find = |wanted: &str| {
            list.iter()
                .find(|widget| widget.id == wanted)
                .unwrap_or_else(|| panic!("no {wanted}"))
        };
        assert_eq!(find(&format!("slider.{id}")).to_json()["label"], label);
        let (left, top, width, height) = find(&format!("reset.{id}")).rect();
        let to_px = |value: f32| (value * scale).round() as u32;
        let (x0, x1) = (to_px(left), to_px(left + width));
        let (y0, y1) = (to_px(top), to_px(top + height));
        let background = ui.pixel(x1 - 1, y0);
        let differs = |pixel: (u8, u8, u8)| {
            pixel.0.abs_diff(background.0) as u32
                + pixel.1.abs_diff(background.1) as u32
                + pixel.2.abs_diff(background.2) as u32
                > 60
        };
        let inked = (x0..x1)
            .rev()
            .find(|&x| (y0..y1).any(|y| differs(ui.pixel(x, y))))
            .unwrap_or_else(|| panic!("{id}: no label ink"));
        // The last inked columns' height: a letter's, or the dots of "…".
        let rows: Vec<u32> = (y0..y1)
            .filter(|&y| (inked.saturating_sub(1)..=inked).any(|x| differs(ui.pixel(x, y))))
            .collect();
        let tall = rows
            .last()
            .zip(rows.first())
            .map_or(0, |(last, first)| last - first + 1);
        assert!(
            tall > to_px(3.0),
            "{id}: \"{short}\" ends in a {tall} px mark at {inked} of {x0}..{x1}: elided"
        );
    }
    let _ = std::fs::remove_dir_all(&workspace);
}
