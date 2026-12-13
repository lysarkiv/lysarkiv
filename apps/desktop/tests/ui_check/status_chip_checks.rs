//! Develop's status chip says only what was changed (#314): the edit
//! summary, and nothing at all for an unedited photo. The frame identity
//! (`image-… revision-… sequence-…`) stays in the trace, the diagnostics
//! overlay and `ui.inspect`'s `render.presented_frame`.

use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::develop::{self, InputHost, install_input};
use serde_json::json;
use slint::ComponentHandle;

use super::{Harness, headless_compositor};
use crate::LibraryState;
use crate::control::widgets;

fn identity_like(label: &str) -> bool {
    label.contains("image-") || label.contains("revision-") || label.contains("sequence-")
}

/// The chip's text, when it shows: the one text on screen that reads
/// `label`.
fn chip(ui: &Harness, label: &str) -> Option<widgets::Widget> {
    widgets::list(&ui.app).into_iter().find(|widget| {
        widget.role.as_deref() == Some("text") && widget.label.as_deref() == Some(label)
    })
}

#[test]
fn an_empty_summary_hides_the_chip_and_a_summary_shows_it() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-status-chip-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let mut ui = Harness::start(&workspace.join("catalog.sqlite3"));
    ui.app.global::<LibraryState>().set_active(false);

    ui.app.set_status_label("Exposure +1.00".into());
    ui.render();
    let text = chip(&ui, "Exposure +1.00").expect("the chip shows a summary");
    let (left, top, _, height) = text.rect();
    // Inside the chip, left of its text: the chip's own fill.
    let (x, y) = ((left - 4.0) as u32, (top + height / 2.0) as u32);
    let filled = ui.pixel(x, y);
    ui.snapshot("status-chip-1-summary");

    ui.app.set_status_label("".into());
    ui.render();
    assert!(
        widgets::list(&ui.app).iter().all(|widget| {
            widget.role.as_deref() != Some("text") || widget.rect() != text.rect()
        }),
        "no chip for an empty summary"
    );
    assert_ne!(ui.pixel(x, y), filled, "nothing drawn where the chip was");
    ui.snapshot("status-chip-2-unedited");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn an_unedited_photo_shows_no_chip_and_an_edit_shows_only_its_summary() {
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    let workspace = std::env::temp_dir().join(format!(
        "desktop-status-chip-gpu-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let ui = Harness::start(&workspace.join("catalog.sqlite3"));
    ui.editor.develop.start_on(compositor);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.app.global::<LibraryState>().set_active(false);
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    let settle = |ui: &Harness, stage: &str| {
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            let report = ui.editor.develop.render_report();
            if report.settled && report.presented.is_some() {
                return report;
            }
            assert!(Instant::now() < deadline, "{stage}: did not settle");
            assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
            ui.editor.develop.pump();
            slint::platform::update_timers_and_animations();
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let status = |ui: &Harness| ui.app.get_status_label().to_string();

    // Unedited: the frame is presented, and the chip has nothing to say.
    let report = settle(&ui, "open");
    assert_eq!(status(&ui), "", "an unedited photo has no chip");
    assert_eq!(ui.editor.edits.borrow().summary(), "");
    let presented = report.presented.expect("presented").to_string();
    assert!(identity_like(&presented), "{presented}");
    // ui.inspect still names the frame.
    let inspect = crate::control::inspect::render(&report, None);
    assert_eq!(inspect["presented_frame"], json!(presented));

    // An edit: the chip reads its summary, and only that.
    let commands = Rc::clone(&ui.editor.commands);
    commands
        .execute("develop.set", &json!({ "light.exposure": 1.0 }))
        .expect("develop.set");
    let report = settle(&ui, "exposure");
    let label = status(&ui);
    assert_eq!(label, ui.editor.edits.borrow().summary());
    assert!(label.starts_with("Exposure +1"), "{label}");
    assert!(!identity_like(&label), "{label}");
    let presented = report.presented.expect("presented").to_string();
    assert!(identity_like(&presented), "{presented}");
    assert!(
        widgets::list(&ui.app)
            .iter()
            .all(|widget| !widget.label.as_deref().is_some_and(identity_like)),
        "no widget shows the frame identity"
    );

    // Back to as shot: no chip again.
    commands
        .execute("develop.set", &json!({ "light.exposure": 0.0 }))
        .expect("develop.set");
    settle(&ui, "reset");
    assert_eq!(status(&ui), "");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
