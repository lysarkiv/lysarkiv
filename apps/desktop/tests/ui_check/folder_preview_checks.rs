//! Render Previews for This Folder (#526): Archive's command makes the
//! saved preview of every photo in the folder in the background, with a bar
//! along the bottom of the window that shows how far it is and stops it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use catalog_sqlite::{Library, PreviewOrigin};
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::{Harness, three_fixtures, wait_for_grid};
use crate::control::widgets;
use crate::library::{self, LibraryController};
use crate::{AppWindow, OfflinePreviewsState, install_library};

fn wait_until(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    what: &str,
    done: impl Fn(&LibraryController) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if done(&library.borrow()) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn report(library: &LibraryController, app: &AppWindow) -> Value {
    library.folder_render_report(app)
}

#[test]
fn render_previews_for_this_folder_shows_progress_and_can_be_stopped() {
    require_raw_fixtures!(@three);
    let workspace =
        PathBuf::from("/tmp").join(format!("lysarkiv526-render-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let state = app.global::<OfflinePreviewsState>();

    let folder = three_fixtures();
    run("library.open_folder", json!({ "path": folder })).expect("open folder");
    wait_for_grid(&mut ui, &library, 3);
    let ids: Vec<_> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    let stored = || {
        let catalog = Library::open(&catalog).expect("catalog");
        ids.iter()
            .filter(|id| {
                catalog
                    .stored_preview(id)
                    .expect("catalog")
                    .is_some_and(|preview| {
                        preview.entry.origin == PreviewOrigin::Developed && !preview.stale
                    })
            })
            .count() as u64
    };
    assert_eq!(stored(), 0, "as viewed: none made by browsing the grid");
    assert!(!state.get_render_visible());
    assert!(!commands.is_enabled("library.previews.render_stop"));

    // The menu command starts it; the bar shows how far it is, with Stop.
    assert!(commands.is_enabled("library.previews.render_folder"));
    run("library.previews.render_folder", Value::Null).expect("render");
    wait_until(&mut ui, &library, "the first preview", |library| {
        report(library, &app)["made"].as_u64() >= Some(1)
    });
    let running = report(&library.borrow(), &app);
    assert_eq!(running["running"], true, "{running}");
    assert_eq!(running["total"], 3, "{running}");
    let name = folder.file_name().expect("name").to_string_lossy();
    assert!(
        running["label"]
            .as_str()
            .is_some_and(|label| label.starts_with(&format!("Rendering previews for {name}: "))),
        "{running}"
    );
    assert!(widgets::find(&app, "previews.render.stop").is_ok());
    assert!(commands.is_enabled("library.previews.render_stop"));

    // Stop: it stops, and what it made stays.
    run("library.previews.render_stop", Value::Null).expect("stop");
    wait_until(&mut ui, &library, "the stop", |library| {
        let report = report(library, &app);
        report["state"] == "stopped" && report["running"] == false
    });
    let stopped = report(&library.borrow(), &app);
    let made = stopped["made"].as_u64().expect("made");
    assert!(made < 3, "{stopped}");
    assert_eq!(stored(), made, "{stopped}");
    assert!(
        stopped["label"]
            .as_str()
            .is_some_and(|label| label.starts_with("Stopped rendering previews for")),
        "{stopped}"
    );
    assert!(widgets::find(&app, "previews.render.dismiss").is_ok());

    // Again: it makes only the rest.
    run("library.previews.render_folder", Value::Null).expect("render the rest");
    wait_until(&mut ui, &library, "the rest", |library| {
        let report = report(library, &app);
        report["state"] == "finished"
            && report["label"]
                .as_str()
                .is_some_and(|label| label.starts_with("Rendered "))
    });
    let finished = report(&library.borrow(), &app);
    assert_eq!(finished["total"], 3 - made, "{finished}");
    assert_eq!(finished["made"], 3 - made, "{finished}");
    assert_eq!(stored(), 3);
    assert_eq!(
        finished["label"],
        format!(
            "Rendered {} preview{} for {name}",
            3 - made,
            if 3 - made == 1 { "" } else { "s" }
        ),
        "{finished}"
    );

    // Once more: every preview is current.
    run("library.previews.render_folder", Value::Null).expect("render again");
    let up_to_date = format!("The previews for {name} are up to date");
    wait_until(&mut ui, &library, "nothing to do", |library| {
        report(library, &app)["label"] == up_to_date.as_str()
    });
    assert_eq!(report(&library.borrow(), &app)["total"], 0);

    // Dismiss hides the bar.
    run("library.previews.render_dismiss", Value::Null).expect("dismiss");
    ui.render();
    assert!(!state.get_render_visible());
    assert!(widgets::find(&app, "previews.render.dismiss").is_err());

    drop(installed);
    library.borrow_mut().shutdown();
    drop((library, ui));
    let _ = std::fs::remove_dir_all(&workspace);
}
