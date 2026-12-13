use std::time::{Duration, Instant};

use lightroom_import::synthetic;
use slint::ComponentHandle;

use super::{Harness, test_library};
use crate::{LightroomState, install_library, library};

#[test]
fn lightroom_read_shows_advancing_count_and_cancel_discards_the_worker() {
    let dir = std::env::temp_dir().join(format!("pwl335-progress-ui-{}", std::process::id()));
    let fixture = synthetic::create_large(&dir.join("source"), 142_416).unwrap();
    let catalog = dir.join("library.sqlite3");
    let mut ui = Harness::start(&catalog);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog: catalog.clone(),
            cache_dir: dir.join("cache"),
        },
    );
    let installed = install_library(&ui.app, &library, &ui.editor);
    let source_before = std::fs::read(&fixture.catalog).unwrap();
    let target_before = std::fs::read(&catalog).unwrap();
    let app = ui.app.clone_strong();
    let state = app.global::<LightroomState>();
    installed
        .lightroom
        .borrow_mut()
        .open(fixture.catalog.clone());
    assert_eq!(state.get_progress_done(), 0.0);
    assert!(state.get_busy() && state.get_cancellable());
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        installed.lightroom.borrow_mut().drain();
        if state.get_progress_step() == "Matching photos to files on disk"
            && state.get_progress_done() > 0.0
            && state.get_progress_done() < state.get_progress_total()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "did not observe matching progress"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(state.get_progress_count().contains(" of "));
    assert!(state.get_progress_detail().contains("Photos"));
    assert!(state.get_progress_elapsed().starts_with("Elapsed: "));
    ui.render();
    assert!(crate::control::widgets::find(&app, "lightroom.progress").is_ok());
    let cancel = crate::control::widgets::find(&app, "lightroom.close")
        .unwrap()
        .point(0.5, 0.5);
    ui.click(cancel.x, cancel.y);
    assert!(!state.get_dialog_open() && !state.get_busy() && !state.get_cancellable());
    let stopped = Instant::now();
    installed.lightroom.borrow_mut().wait();
    assert!(
        stopped.elapsed() < Duration::from_millis(500),
        "cancel must stop, not finish a large read"
    );
    installed.lightroom.borrow_mut().drain();
    assert!(!state.get_has_report());
    assert_eq!(source_before, std::fs::read(&fixture.catalog).unwrap());
    assert_eq!(target_before, std::fs::read(&catalog).unwrap());

    // A previous worker cannot overwrite the next dialog.
    let small = synthetic::create(&dir.join("next")).unwrap();
    installed.lightroom.borrow_mut().open(small.catalog);
    installed.lightroom.borrow_mut().wait();
    assert!(state.get_has_report());
    assert_eq!(state.get_import_label(), "Import 3 Photos");
    state.invoke_close_dialog();
    installed.lightroom.borrow_mut().shutdown();
    drop(installed);
    drop(library);
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}
