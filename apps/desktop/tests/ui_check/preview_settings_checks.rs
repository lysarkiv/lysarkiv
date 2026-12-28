//! Stored previews for photos on this Mac, and Settings ▸ Previews (#441),
//! on the real window, catalog, Library and background pass. The fixtures'
//! folder is on this Mac's startup disk.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use catalog_sqlite::{Library, PhotoId, UNLIMITED_PREVIEW_BUDGET};
use serde_json::{Value, json};

use super::preferences_checks::click_setting;
use super::support::settings_widget;
use super::{Harness, wait_for_grid};
use crate::library::{self, LibraryController};
use crate::{install_library, preferences};

const ORIGINALS: [&str; 3] = [
    "fujifilm-gfx-50r-iso100-compressed.raf",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "pentax-k10d-iso100.pef",
];

fn wait_until(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    what: &str,
    done: impl Fn(&LibraryController) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if done(&library.borrow()) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn stored(library: &LibraryController, ids: &[PhotoId]) -> usize {
    ids.iter()
        .filter(|id| library.stored_preview(id).is_some())
        .count()
}

#[test]
fn previews_of_photos_on_this_mac_and_settings_previews() {
    require_raw_fixtures!(ORIGINALS);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        PathBuf::from("/tmp").join(format!("lysarkiv441-local-previews-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let folder = workspace.join("photos");
    std::fs::create_dir_all(&folder).expect("workspace");
    for name in ORIGINALS {
        let (source, target) = (fixtures.join(name), folder.join(name));
        if std::fs::hard_link(&source, &target).is_err() {
            std::fs::copy(&source, &target).expect("copy fixture");
        }
    }
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);

    run("library.open_folder", json!({ "path": folder })).expect("open folder");
    wait_for_grid(&mut ui, &library, 3);
    wait_until(&mut ui, &library, "the folder's volume", |library| {
        library.folder().is_some_and(|(_, volume)| volume.is_some())
    });
    let volume = library
        .borrow()
        .folder()
        .and_then(|(_, volume)| volume)
        .expect("volume");
    let kind = Library::open(&catalog)
        .expect("catalog")
        .volume(volume)
        .expect("volume")
        .expect("known")
        .kind;
    assert!(
        !kind.offline_capable(),
        "the temp disk is this Mac's: {kind:?}"
    );
    let ids: Vec<PhotoId> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    let report = || library.borrow().previews_report();
    wait_until(&mut ui, &library, "the first pass", |library| {
        library.previews_report()["passes"].as_u64() > Some(0)
    });
    assert_eq!(report()["local"]["setting"], "viewed", "the default");
    assert_eq!(stored(&library.borrow(), &ids), 0, "none until viewed");

    // Viewing a photo stores its preview; showing it again uses it.
    run("library.select", json!({ "index": 1 })).expect("select");
    run("view.loupe", Value::Null).expect("the Loupe");
    wait_until(&mut ui, &library, "the viewed photo's preview", |library| {
        library.stored_preview(&ids[1]).is_some()
    });
    assert_eq!(stored(&library.borrow(), &ids), 1);
    let local = report()["local"].clone();
    assert_eq!(local["previews"], 1, "{local}");
    run("view.grid", Value::Null).expect("the grid");
    ui.render();

    // Settings ▸ Previews.
    run("app.settings", json!({ "shown": true })).expect("Settings");
    ui.render();
    click_setting("settings.nav.previews");
    ui.render();
    let settings = || preferences::inspect()["previews"].clone();
    assert_eq!(settings()["local"], "viewed", "{}", settings());
    assert_eq!(settings()["budget_gb"], "20");
    assert_eq!(settings()["unlimited"], false);
    assert!(
        settings()["usage"]
            .as_str()
            .is_some_and(|usage| usage.contains("for 1 photo on this Mac")),
        "{}",
        settings()
    );
    for id in [
        "settings.previews.local.off",
        "settings.previews.local.viewed",
        "settings.previews.local.all",
        "settings.previews.budget",
        "settings.previews.unlimited",
        "settings.previews.clear",
    ] {
        let (_, y, _, height) = settings_widget(id).rect();
        assert!(y >= 0.0 && height > 0.0, "{id} is shown");
    }
    assert_eq!(
        settings_widget("settings.previews.local.viewed").to_json()["checked"],
        true
    );

    // All photos: the rest are made in the background.
    click_setting("settings.previews.local.all");
    wait_until(&mut ui, &library, "every photo's preview", |library| {
        stored(library, &ids) == 3
    });
    assert_eq!(settings()["local"], "all");
    // Unlimited, and back.
    click_setting("settings.previews.unlimited");
    ui.render();
    assert_eq!(settings()["unlimited"], true);
    assert_eq!(
        Library::open(&catalog).unwrap().preview_budget().unwrap(),
        UNLIMITED_PREVIEW_BUDGET
    );
    assert_eq!(
        settings_widget("settings.previews.unlimited").to_json()["checked"],
        true
    );
    ui.snapshot("previews-settings");
    click_setting("settings.previews.unlimited");
    ui.render();
    assert_eq!(settings()["unlimited"], false);
    assert_eq!(
        Library::open(&catalog).unwrap().preview_budget().unwrap(),
        20_000_000_000
    );

    // Off, then Clear Previews… asks, and deletes them.
    click_setting("settings.previews.local.off");
    ui.render();
    assert_eq!(settings()["local"], "off");
    click_setting("settings.previews.clear");
    ui.render();
    let question = settings_widget("settings.previews.clear.question").to_json();
    assert!(
        question["label"]
            .as_str()
            .is_some_and(|label| label.starts_with("Delete ")),
        "{question}"
    );
    click_setting("settings.previews.clear");
    wait_until(&mut ui, &library, "the previews cleared", |library| {
        stored(library, &ids) == 0
    });
    let local = report()["local"].clone();
    assert_eq!(local["previews"], 0, "{local}");

    library.borrow_mut().shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
