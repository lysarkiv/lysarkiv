//! Offline previews on the real window, catalog, Library and background
//! pass (#227, step 3): Archive ▸ Offline Previews…, the Available Offline
//! and Not Offline marks, the availability filter's new choices, the
//! Loupe's chip and Develop's notice for an offline original, and File ▸
//! Export…'s report of the photos it skips. The fixtures' folder is on this
//! Mac, so the catalog is told it is a share, and the monitor's events are
//! injected where a test cannot unplug one.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use catalog_sqlite::{
    Availability, CollectionId, Library, PhotoId, VolumeId, VolumeIdentity, VolumeKind, VolumeState,
};
use library_index::VolumeEvent;
use serde_json::{Value, json};
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, Model};

use super::{Harness, wait_for_grid};
use crate::control::widgets;
use crate::export;
use crate::library::{self, LibraryController};
use crate::{
    CollectionState, ExportState, LibraryState, OfflinePreviewsState, OfflineViewState,
    install_library,
};

const ORIGINALS: [&str; 3] = [
    "fujifilm-gfx-50r-iso100-compressed.raf",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "pentax-k10d-iso100.pef",
];

/// Drains until `done` holds.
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

/// The monitor's last report with `volume` a share in `state`.
fn as_share(
    library: &RefCell<LibraryController>,
    volume: VolumeId,
    state: VolumeState,
) -> Vec<library_index::VolumeStatus> {
    let mut statuses = library.borrow().volume_statuses().to_vec();
    let status = statuses
        .iter_mut()
        .find(|status| status.volume.id == volume)
        .expect("the folder's volume is reported");
    status.volume.kind = VolumeKind::Network;
    status.volume.share_url = Some("smb://lysarkiv227s3b/photos".to_owned());
    status.volume.label = Some("Studio NAS".to_owned());
    status.volume.state = state;
    statuses
}

fn sidebar_row(app: &crate::AppWindow, key: &str) -> (usize, crate::SidebarRow) {
    app.global::<CollectionState>()
        .get_rows()
        .iter()
        .enumerate()
        .find(|(_, row)| row.key == key)
        .unwrap_or_else(|| panic!("no sidebar row {key}"))
}

fn click(ui: &mut Harness, id: &str) {
    let widget = widgets::find(&ui.app, id).unwrap_or_else(|error| panic!("{id}: {error}"));
    for (delay, event) in widgets::click(widget.point(0.5, 0.5), PointerEventButton::Left) {
        ui.wait(delay.as_millis() as u64);
        ui.dispatch(event);
    }
    ui.render();
}

fn badges(app: &crate::AppWindow) -> Vec<String> {
    app.global::<LibraryState>()
        .get_tiles()
        .iter()
        .filter(|tile| tile.shown)
        .map(|tile| tile.offline_badge.to_string())
        .collect()
}

#[test]
fn offline_previews_sheet_marks_filter_loupe_develop_and_export() {
    require_raw_fixtures!(ORIGINALS);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        PathBuf::from("/tmp").join(format!("lysarkiv227s3b-offline-ui-{}", std::process::id()));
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
    let installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let sheet = app.global::<OfflinePreviewsState>();
    let view = app.global::<OfflineViewState>();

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
    let ids: Vec<PhotoId> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();

    // The folder's volume becomes a share, as the monitor would find it.
    Library::open(&catalog)
        .expect("catalog")
        .bind_volume(
            volume,
            &VolumeIdentity {
                kind: Some(VolumeKind::Network),
                share_url: Some("smb://lysarkiv227s3b/photos".to_owned()),
                ..VolumeIdentity::default()
            },
        )
        .expect("a share");
    let volumes = as_share(&library, volume, VolumeState::Online);
    library
        .borrow_mut()
        .inject_volume_events(vec![VolumeEvent::Volumes {
            volumes,
            came_online: Vec::new(),
            went_offline: Vec::new(),
        }]);

    // Archive ▸ Previews… (#526, Offline Previews… before): the disk every
    // saved preview takes, the share, its policy, what each choice costs;
    // one click switches.
    assert!(commands.is_enabled("library.previews.show"));
    run("library.previews.show", Value::Null).expect("show the sheet");
    ui.render();
    assert!(sheet.get_open());
    wait_until(&mut ui, &library, "the share in the sheet", |_| {
        sheet.get_volumes().row_count() == 1
    });
    let row = sheet.get_volumes().row_data(0).expect("the share");
    assert_eq!(row.name, "Studio NAS");
    // v10 gave the startup disk the trial default, Selected; v21 moves
    // drives on it to As viewed (#526).
    assert_eq!(row.policy, "viewed", "the default");
    let choices: Vec<String> = row
        .choices
        .iter()
        .map(|choice| choice.policy.to_string())
        .collect();
    assert_eq!(choices, ["none", "viewed", "selected", "all"]);
    let all = row.choices.row_data(3).expect("All");
    assert!(
        all.cost.contains("MB") || all.cost.contains("KB") || all.cost.contains("GB"),
        "All's cost reads in bytes: {}",
        all.cost
    );
    assert!(widgets::find(&app, "offline_previews.0.policy.all").is_ok());
    assert!(widgets::find(&app, "offline_previews.budget").is_ok());
    assert!(widgets::find(&app, "offline_previews.free").is_ok());
    let report = library.borrow().offline_view_report(&app);
    assert_eq!(report["sheet"]["open"], true, "{report}");
    let total = report["sheet"]["total"].as_str().unwrap_or_default();
    let stored = report["stored"].as_u64().expect("stored previews");
    assert!(
        total.starts_with(&format!("{stored} preview")) && total.ends_with(" on this Mac"),
        "the total counts every saved preview: {report}"
    );
    assert!(widgets::find(&app, "offline_previews.total").is_ok());
    assert!(
        report["sheet"]["about"]
            .as_str()
            .is_some_and(|about| about.contains(" 2048 px ")),
        "unknown screen: {report}"
    );
    ui.snapshot("offline-1-sheet");

    // A click is not lost when the sheet shows news while the button is
    // down: here the volume is renamed between the press and the release.
    let widget = widgets::find(&app, "offline_previews.0.policy.viewed").expect("As viewed");
    let mut gesture = widgets::click(widget.point(0.5, 0.5), PointerEventButton::Left);
    let release = gesture.pop_back().expect("the release").1;
    for (_, event) in gesture {
        ui.dispatch(event);
    }
    let mut volumes = as_share(&library, volume, VolumeState::Online);
    for status in &mut volumes {
        if status.volume.id == volume {
            status.volume.label = Some("Studio NAS 2".to_owned());
        }
    }
    library
        .borrow_mut()
        .inject_volume_events(vec![VolumeEvent::Volumes {
            volumes,
            came_online: Vec::new(),
            went_offline: Vec::new(),
        }]);
    wait_until(&mut ui, &library, "the new name in the sheet", |_| {
        sheet
            .get_volumes()
            .row_data(0)
            .is_some_and(|row| row.name == "Studio NAS 2")
    });
    ui.dispatch(release);
    ui.render();
    let row = sheet.get_volumes().row_data(0).expect("the share");
    assert_eq!(row.policy, "viewed", "the click lands on a refreshed sheet");

    // On a 13" MacBook the sheet, its rules open, fits the window.
    sheet.set_expanded(i32::try_from(volume.value()).expect("id"));
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    for id in [
        "offline_previews",
        "offline_previews.0.rule.picked",
        "offline_previews.done",
    ] {
        let (x, y, width, height) = widgets::find(&app, id)
            .unwrap_or_else(|error| panic!("{id}: {error}"))
            .rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + width <= 1440.0 && y + height <= 891.0,
            "{id} at {x} {y} {width} {height}"
        );
    }
    ui.app
        .window()
        .set_size(slint::PhysicalSize::new(super::WIDTH, super::HEIGHT));
    ui.render();

    // Selected keeps the picked photo: the first.
    run(
        "library.previews.policy",
        json!({ "volume": volume.value(), "policy": "selected", "picked": true }),
    )
    .expect("picked");
    ui.render();
    let row = sheet.get_volumes().row_data(0).expect("the share");
    assert!(row.picked, "the rule shows at once");
    run("library.select", json!({ "index": 0 })).expect("select");
    run("cull.flag", json!({ "flag": "pick" })).expect("pick");
    wait_until(&mut ui, &library, "the picked photo's preview", |library| {
        library.stored_preview(&ids[0]).is_some()
    });
    assert_eq!(library.borrow().stored_preview(&ids[1]), None);
    click(&mut ui, "offline_previews.done");
    assert!(!sheet.get_open(), "Done closes it");

    // FOLDERS: Available Offline and Not Offline on the folder's row, a
    // second click clears; the volume's row offers them too.
    let folder_key = {
        let rows = app.global::<CollectionState>().get_rows();
        rows.iter()
            .find(|row| row.kind == "folder")
            .map(|row| row.key.to_string())
            .expect("the folder's row")
    };
    let (index, row) = sidebar_row(&app, &folder_key);
    assert!(row.offline_capable);
    assert_eq!(row.offline, "");
    let action = |index: usize, action: &str| {
        app.global::<CollectionState>()
            .invoke_row_action(index as i32, action.into());
    };
    action(index, "offline-pin");
    ui.render();
    let (index, row) = sidebar_row(&app, &folder_key);
    assert_eq!(row.offline, "pin");
    assert!(widgets::find(&app, &format!("sidebar.offline.{folder_key}")).is_ok());
    ui.snapshot("offline-2-folder-badge");
    action(index, "offline-exclude");
    let (index, row) = sidebar_row(&app, &folder_key);
    assert_eq!(row.offline, "exclude");
    action(index, "offline-exclude");
    let (_, row) = sidebar_row(&app, &folder_key);
    assert_eq!(row.offline, "", "choosing its mark again clears it");
    let (_, share) = sidebar_row(&app, &format!("volume.{}", volume.value()));
    assert!(share.offline_capable);

    // COLLECTIONS: Available Offline only.
    run(
        "library.collection.new",
        json!({ "name": "Trip", "add": "none" }),
    )
    .expect("collection");
    let (index, trip) = {
        let rows = app.global::<CollectionState>().get_rows();
        rows.iter()
            .enumerate()
            .find(|(_, row)| row.kind == "collection" && row.name == "Trip")
            .expect("Trip")
    };
    assert!(trip.offline_capable);
    action(index, "offline-pin");
    let (index, trip) = sidebar_row(&app, &trip.key);
    assert_eq!(trip.offline, "pin");
    assert!(
        library
            .borrow()
            .collection_marked(CollectionId::from_catalog(i64::from(trip.id)))
    );
    action(index, "offline-pin");
    assert_eq!(sidebar_row(&app, &trip.key).1.offline, "");

    // The share goes away.
    let volumes = as_share(&library, volume, VolumeState::Offline);
    library
        .borrow_mut()
        .inject_volume_events(vec![VolumeEvent::Volumes {
            volumes,
            came_online: Vec::new(),
            went_offline: vec![volume],
        }]);
    wait_until(&mut ui, &library, "the photos offline", |library| {
        library
            .photos()
            .iter()
            .all(|photo| photo.availability == Availability::Offline)
    });
    ui.render();
    // ◌: only the thumbnail is kept.
    assert_eq!(badges(&app), ["", "◌", "◌"]);
    assert!(widgets::find(&app, "grid.1.offline_badge").is_ok());

    // The availability filter's new choices.
    run(
        "library.filter",
        json!({ "availability": "available_offline" }),
    )
    .expect("available offline");
    assert_eq!(library.borrow().shown_count(), 1);
    let state = app.global::<LibraryState>();
    assert_eq!(state.get_filter().availability, "available_offline");
    assert_eq!(state.get_filter().availability_label, "Available offline");
    assert!(state.get_filter().active);
    run(
        "library.filter",
        json!({ "availability": "thumbnail_only" }),
    )
    .expect("thumbnail only");
    assert_eq!(library.borrow().shown_count(), 2);
    run("library.filter", json!({ "availability": "online" })).expect("online");
    assert_eq!(library.borrow().shown_count(), 0);
    run("library.filter", json!({ "availability": "any" })).expect("any");
    assert_eq!(library.borrow().shown_count(), 3);
    assert!(!state.get_filter().active);

    // The Loupe opens the offline photo from its stored preview, with a
    // chip; Develop shows it read-only with a notice and Connect.
    run("library.select", json!({ "index": 0 })).expect("select");
    run("view.loupe", Value::Null).expect("the Loupe opens offline");
    ui.render();
    assert!(crate::loupe::active(&app));
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[0]));
    assert!(ui.editor.develop.is_offline(), "read-only");
    assert!(view.get_active());
    assert_eq!(view.get_kind(), "preview");
    assert_eq!(view.get_chip(), "Original offline");
    assert!(widgets::find(&app, "loupe.offline_chip").is_ok());
    // "Read-only" is a chip sized to its text, not an empty-looking bar.
    let read_only = widgets::find(&app, "text:Read-only").expect("Read-only");
    let (_, _, width, height) = read_only.rect();
    let chip = widgets::find(&app, "loupe.offline_chip")
        .expect("chip")
        .rect();
    assert!(width < 120.0 && height <= chip.3, "{width}×{height}");
    ui.snapshot("offline-3-loupe");
    // The next photo has only its thumbnail.
    ui.press_key(slint::platform::Key::RightArrow);
    ui.render();
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    assert_eq!(view.get_kind(), "thumbnail");
    assert_eq!(view.get_chip(), "Thumbnail only, original offline");
    ui.press_key(slint::platform::Key::LeftArrow);
    run("view.develop", Value::Null).expect("Develop opens offline");
    ui.render();
    assert!(!crate::loupe::active(&app));
    assert!(widgets::find(&app, "develop.offline_notice").is_ok());
    assert!(
        view.get_notice().contains("Studio NAS") && view.get_notice().contains("not connected"),
        "{}",
        view.get_notice()
    );
    assert!(view.get_connectable(), "a share offers Connect");
    assert!(widgets::find(&app, "develop.offline_connect").is_ok());
    ui.snapshot("offline-4-develop");
    let report = library.borrow().offline_view_report(&app);
    assert_eq!(report["kind"], "preview", "{report}");
    assert_eq!(report["connectable"], true, "{report}");

    // File ▸ Export… skips the offline photos and says so.
    let (jobs, left_out) = export::jobs(&app, &library, &ui.editor);
    assert!(jobs.is_empty());
    assert_eq!(left_out.offline_count(), 1, "{left_out:?}");
    run("view.grid", Value::Null).expect("the grid");
    ui.render();
    run("library.select_all", Value::Null).expect("select all");
    let (jobs, left_out) = export::jobs(&app, &library, &ui.editor);
    assert!(jobs.is_empty());
    assert_eq!(left_out.offline_count(), 3, "{left_out:?}");
    assert!(
        left_out
            .note()
            .starts_with("3 photos skipped: their originals are offline on “Studio NAS”"),
        "{}",
        left_out.note()
    );
    installed.export.borrow_mut().open(jobs, left_out);
    let label = app.global::<ExportState>().get_progress_label().to_string();
    assert!(
        label.starts_with("Nothing to export: 3 photos skipped"),
        "{label}"
    );
    ui.snapshot("offline-5-export");

    library.borrow_mut().shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
