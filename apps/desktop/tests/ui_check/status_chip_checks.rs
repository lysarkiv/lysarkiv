//! The status chip on the photo says only what the user needs (#314,
//! #344): "Decoding RAW" or "Developing" while the photo loads, read-only,
//! or why it is unavailable; once the photo shows there is no chip. The
//! edit summary is never on it: it stays in Develop's panels,
//! `ui.inspect`'s `edit_summary`, the trace and the diagnostics overlay.
//! The frame identity (`image-… revision-… sequence-…`) stays in the
//! trace, the diagnostics overlay and `ui.inspect`'s
//! `render.presented_frame`.

use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::develop::{self, InputHost, install_input};
use serde_json::json;
use slint::ComponentHandle;

use super::{Harness, headless_compositor};
use crate::control::widgets;
use crate::{Appearance, LibraryState, Palette, Theme};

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
fn an_empty_label_hides_the_chip_and_a_state_shows_it() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-status-chip-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let mut ui = Harness::start(&workspace.join("catalog.sqlite3"));
    ui.app.global::<LibraryState>().set_active(false);

    ui.app.set_status_label(develop::DEVELOPING.into());
    ui.render();
    let text = chip(&ui, "Developing").expect("the chip shows while loading");
    let (left, top, _, height) = text.rect();
    // Inside the chip, left of its text: the chip's own fill.
    let (x, y) = ((left - 4.0) as u32, (top + height / 2.0) as u32);
    let filled = ui.pixel(x, y);
    ui.snapshot("status-chip-1-developing");

    ui.app.set_status_label("".into());
    ui.render();
    assert!(
        widgets::list(&ui.app).iter().all(|widget| {
            widget.role.as_deref() != Some("text") || widget.rect() != text.rect()
        }),
        "no chip for an empty label"
    );
    assert_ne!(ui.pixel(x, y), filled, "nothing drawn where the chip was");
    ui.snapshot("status-chip-2-shown");

    ui.app.set_status_label("Waiting for renderer".into());
    for theme in [Theme::Graphite, Theme::Warm] {
        ui.app.global::<Appearance>().set_theme(theme);
        ui.render();
        let (left, top, width, height) = widgets::find(&ui.app, "develop.viewport")
            .expect("photo viewport")
            .rect();
        let pixel = ui.pixel((left + width / 4.0) as u32, (top + height / 2.0) as u32);
        let surround = ui.app.global::<Palette>().get_surround();
        assert_eq!(
            pixel,
            (surround.red(), surround.green(), surround.blue()),
            "{theme:?}: the viewport should match the renderer's surround before a frame arrives",
        );
    }

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn the_chip_reads_developing_while_loading_and_is_hidden_once_shown() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef", "canon-eos-5d-iso400.cr2"]);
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
    let status = |ui: &Harness| ui.app.get_status_label().to_string();
    // Pumps until the photo is shown and settled, and returns every chip
    // text seen on the way.
    let settle = |ui: &Harness, stage: &str| {
        let deadline = Instant::now() + Duration::from_secs(300);
        let mut seen = vec![status(ui)];
        loop {
            let report = ui.editor.develop.render_report();
            if report.settled && report.presented.is_some() {
                return (report, seen);
            }
            assert!(Instant::now() < deadline, "{stage}: did not settle");
            assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
            ui.editor.develop.pump();
            slint::platform::update_timers_and_animations();
            let label = status(ui);
            if seen.last() != Some(&label) {
                seen.push(label);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    };

    // Unedited: "Decoding RAW", maybe "Developing", then no chip.
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    assert_eq!(status(&ui), "Decoding RAW");
    let (report, seen) = settle(&ui, "open");
    assert_eq!(status(&ui), "", "no chip once the photo shows: {seen:?}");
    assert_eq!(ui.editor.edits.borrow().summary(), "");
    let presented = report.presented.expect("presented").to_string();
    assert!(identity_like(&presented), "{presented}");
    // ui.inspect still names the frame.
    let inspect = crate::control::inspect::render(&report, None);
    assert_eq!(inspect["presented_frame"], json!(presented));

    // An edit: still no chip, while it renders or after; the summary is
    // the editor's (ui.inspect's edit_summary).
    let commands = Rc::clone(&ui.editor.commands);
    commands
        .execute("develop.set", &json!({ "light.exposure": 1.0 }))
        .expect("develop.set");
    assert_eq!(status(&ui), "", "no chip while an edit renders");
    let (report, seen) = settle(&ui, "exposure");
    assert_eq!(seen, [""], "no chip at all while editing");
    let summary = ui.editor.edits.borrow().summary();
    assert!(summary.starts_with("Exposure +1"), "{summary}");
    let presented = report.presented.expect("presented").to_string();
    assert!(identity_like(&presented), "{presented}");
    assert!(
        widgets::list(&ui.app).iter().all(|widget| {
            !widget
                .label
                .as_deref()
                .is_some_and(|label| identity_like(label) || label.contains("Exposure +1"))
        }),
        "no widget on the photo shows the frame identity or the summary"
    );

    // Another photo, then the edited one again: it shows from its parked
    // view without reading the RAW again (#526), so the chip shows at most
    // "Developing" alone (never with the summary), then nothing.
    let other = source.with_file_name("canon-eos-5d-iso400.cr2");
    ui.editor
        .open_photo(&other, develop::Surroundings::default());
    settle(&ui, "other");
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    assert!(
        ui.editor
            .edits
            .borrow()
            .summary()
            .starts_with("Exposure +1")
    );
    let (_, seen) = settle(&ui, "reopen");
    assert!(
        !seen.iter().any(|label| label == "Decoding RAW"),
        "{seen:?}"
    );
    assert_eq!(seen.last().map(String::as_str), Some(""), "{seen:?}");
    assert!(
        seen.iter()
            .all(|label| [develop::DEVELOPING, ""].contains(&label.as_str())),
        "only the loading states: {seen:?}"
    );

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
