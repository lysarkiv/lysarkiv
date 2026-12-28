//! Delete Rejected Photos… and Remove Photo… (#316) on the real window,
//! catalog and Library, with a folder Trash in a temporary workspace (never
//! the user's Trash, never the fixtures: the photos are copies). Three
//! rejected photos removed from the catalog with Return, then undone and
//! redone; Esc cancels; Move to Trash takes a RAW+JPEG pair's JPEG and the
//! XMP sidecars along and its undo moves them back; a photo whose volume
//! has no Trash is not moved and Remove from Catalog is offered for it; and
//! an undo after the Trash was emptied says what could not come back.
//! Photos removed from the catalog stay out when their folder is
//! synchronised; a file put back by hand (as Finder's Put Back does) still
//! lets the undo restore its photo; and with many files the moves run on
//! the worker thread, with progress in the status line: a flag set while
//! they move is undone before them, and the Loupe moves off a photo going
//! to the Trash. The file handling
//! itself is checked in `library-index` (`trash.rs`).

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use catalog_sqlite::{Availability, Flag, Library, PhotoId, VolumeState};
use library_index::FolderTrash;
use serde_json::{Value, json};
use slint::platform::Key;
use slint::{ComponentHandle, Model};

use super::{Harness, click_id};
use crate::control::widgets;
use crate::library::{self, LibraryController};
use crate::{
    Appearance, CollectionState, LibraryState, Metrics, Palette, RemovePhotosState, install_library,
};

fn removal(library: &RefCell<LibraryController>) -> Value {
    library.borrow().inspect_removal()
}

fn names(library: &RefCell<LibraryController>) -> Vec<String> {
    library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.file_name.clone())
        .collect()
}

fn id_of(library: &RefCell<LibraryController>, name: &str) -> PhotoId {
    library
        .borrow()
        .photos()
        .iter()
        .find(|photo| photo.file_name == name)
        .unwrap_or_else(|| panic!("no {name}"))
        .id
        .clone()
}

fn select(library: &RefCell<LibraryController>, wanted: &[&str]) {
    let ids: Vec<PhotoId> = wanted.iter().map(|name| id_of(library, name)).collect();
    library.borrow_mut().select_ids(&ids, &ids[0]);
}

fn wait_until(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    what: &str,
    done: impl Fn(&LibraryController) -> bool,
) {
    super::wait_for(ui, library, what, |_, library| done(library));
}

fn wait_for_share_grid(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    share: &Path,
    count: usize,
) {
    // Grid readiness alone does not cover the monitor's follow-up folder check.
    super::wait_for(ui, library, "initial share check", |ui, library| {
        library.volume_statuses().iter().any(|status| {
            status.volume.mount_path == share && status.volume.state == VolumeState::Online
        }) && !ui.app.global::<CollectionState>().get_busy()
    });
    super::wait_for_grid(ui, library, count);
}

fn files_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn delete_rejected_and_move_to_trash_are_undoable() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    let workspace = std::fs::canonicalize(std::env::temp_dir())
        .expect("temp")
        .join(format!("pwl316-remove-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let shoot = workspace.join("Shoot");
    std::fs::create_dir_all(&shoot).expect("shoot");
    // Copies, never links: Move to Trash must not move a fixture.
    for name in ["a.pef", "b.pef", "c.pef", "d.pef"] {
        std::fs::copy(&fixture, shoot.join(name)).expect("copy fixture");
    }
    // a.pef is a RAW+JPEG pair with a sidecar; b.pef has a NAME.RAW.xmp one.
    std::fs::write(shoot.join("a.JPG"), b"jpeg").expect("jpeg");
    std::fs::write(shoot.join("a.xmp"), b"xmp").expect("xmp");
    std::fs::write(shoot.join("b.pef.xmp"), b"xmp").expect("xmp");
    let trash_dir = workspace.join("Trash");
    let trash = Arc::new(FolderTrash::new(&trash_dir).expect("trash"));
    let catalog_path = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog_path.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog_path);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    library.borrow_mut().set_trash(trash.clone());
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let dialog = app.global::<RemovePhotosState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let status = || state.get_status_label().to_string();

    run("library.open_folder", json!({ "path": shoot })).expect("open the shoot");
    super::wait_for_grid(&mut ui, &library, 4);
    assert_eq!(names(&library), ["a.pef", "b.pef", "c.pef", "d.pef"]);
    let ids: Vec<PhotoId> = ["a.pef", "b.pef", "c.pef", "d.pef"]
        .iter()
        .map(|name| id_of(&library, name))
        .collect();

    // Reject three; a also gets three stars, to see it come back.
    select(&library, &["a.pef"]);
    run("cull.rate", json!({ "stars": 3 })).expect("rate");
    select(&library, &["a.pef", "b.pef", "c.pef"]);
    run("cull.flag", json!({ "flag": "reject" })).expect("reject");
    assert_eq!(removal(&library)["rejected"], 3);
    assert_eq!(dialog.get_rejected(), 3);
    assert_eq!(dialog.get_selected(), 3);

    // Delete Rejected acts on the source's rejected photos, the filter
    // notwithstanding: here it hides all three.
    run("library.filter", json!({ "flag": "unflagged", "on": true })).expect("filter");
    ui.render();
    assert_eq!(names(&library), ["d.pef"]);
    run("library.photos.remove", json!({ "rejected": true })).expect("Delete Rejected");
    ui.render();
    let report = removal(&library);
    assert!(dialog.get_open(), "{report}");
    assert_eq!(report["dialog"]["title"], "Delete 3 Rejected Photos");
    assert_eq!(
        report["dialog"]["names"],
        "a.pef, b.pef, c.pef (3 hidden by the filter)"
    );
    assert_eq!(report["dialog"]["can_trash"], true, "{report}");
    assert_eq!(
        report["dialog"]["trash_note"],
        "Move to Trash moves the files, with 2 XMP sidecars and 1 paired JPEG, to the Trash. \
         Nothing is deleted."
    );
    let note = report["dialog"]["note"].as_str().expect("note");
    assert!(
        note.starts_with("Remove from Archive leaves the files on disk.")
            && note.contains("culling on 3 photos"),
        "{note}"
    );
    for id in [
        "remove_photos.title",
        "remove_photos.cancel",
        "remove_photos.trash",
        "remove_photos.catalog",
    ] {
        widgets::find(&app, id).unwrap_or_else(|error| panic!("{id}: {error}"));
    }
    assert!(
        widgets::unlabelled(&app).is_empty(),
        "{:?}",
        widgets::unlabelled(&app)
    );
    ui.snapshot("remove-1-delete-rejected");

    // The review includes filtered photos. Leaving one out does not
    // unflag it, and Space only toggles a larger cached preview.
    wait_until(&mut ui, &library, "the reviewed thumbnails", |library| {
        library.inspect_removal()["dialog"]["tiles"]
            .as_array()
            .is_some_and(|tiles| {
                tiles.len() == 3
                    && tiles
                        .iter()
                        .all(|tile| tile["hidden"] == true && tile["has_thumbnail"] == true)
            })
    });
    click_id(&mut ui, "remove_photos.include.1");
    assert_eq!(
        removal(&library)["dialog"]["title"],
        "Delete 2 Rejected Photos"
    );
    assert_eq!(removal(&library)["dialog"]["tiles"][1]["included"], false);
    assert_eq!(removal(&library)["rejected"], 3);
    ui.key(' ');
    assert_eq!(removal(&library)["dialog"]["preview"], true);
    ui.key(' ');
    assert_eq!(removal(&library)["dialog"]["preview"], false);
    click_id(&mut ui, "remove_photos.include.1");

    // Return is Remove from Catalog: the files stay.
    ui.press_key(Key::Return);
    ui.render();
    assert!(!dialog.get_open());
    assert_eq!(status(), "Removed 3 photos from the archive");
    run("library.filter", json!({ "clear": true })).expect("clear the filter");
    ui.render();
    assert_eq!(names(&library), ["d.pef"]);
    assert_eq!(dialog.get_rejected(), 0);
    assert_eq!(
        files_in(&shoot),
        [
            "a.JPG",
            "a.pef",
            "a.xmp",
            "b.pef",
            "b.pef.xmp",
            "c.pef",
            "d.pef"
        ]
    );
    let catalog = Library::open(&catalog_path).expect("catalog");
    assert!(catalog.photo(&ids[0]).expect("read").is_none());
    // Sync Folder… does not bring them back (#399): its review offers
    // their files unchecked, as left out before, until the removal is
    // undone.
    run("library.folder.sync", json!({ "folder": shoot })).expect("Sync Folder…");
    wait_until(&mut ui, &library, "the review", |library| {
        let report = library.inspect_import();
        report["sheet"]["open"] == true && report["sheet"]["listing"] == false
    });
    let review = library.borrow().inspect_import();
    assert_eq!(review["sheet"]["left_out_before"], 3, "{review:#}");
    assert_eq!(review["sheet"]["checked"], 0, "{review:#}");
    run("library.import.cancel", json!({})).expect("close the review");
    assert_eq!(names(&library), ["d.pef"]);
    // Nor does opening the folder again, which lets in only what an
    // import left out.
    run("library.open_folder", json!({ "path": shoot })).expect("open the shoot again");
    wait_until(&mut ui, &library, "the scan", |library| {
        library.is_idle()
            && library.inspect_folders()["scans"]
                .as_array()
                .is_some_and(Vec::is_empty)
    });
    assert_eq!(names(&library), ["d.pef"]);

    // One undo puts all three back, culling and all; redo removes them.
    run("library.undo", json!({})).expect("undo");
    ui.render();
    assert_eq!(names(&library), ["a.pef", "b.pef", "c.pef", "d.pef"]);
    assert!(
        status().contains("Undid Remove from Archive (3 Photos)"),
        "{}",
        status()
    );
    let photo = catalog.photo(&ids[0]).expect("read").expect("a is back");
    assert_eq!(photo.culling.flag, Flag::Rejected);
    assert_eq!(photo.culling.rating, 3);
    run("library.redo", json!({})).expect("redo");
    ui.render();
    assert_eq!(names(&library), ["d.pef"]);
    run("library.undo", json!({})).expect("undo again");
    ui.render();
    assert_eq!(names(&library), ["a.pef", "b.pef", "c.pef", "d.pef"]);

    // Esc cancels Remove Photo… (Delete): nothing changes.
    select(&library, &["d.pef"]);
    run("library.photos.remove", json!({})).expect("Remove Photo…");
    ui.render();
    assert_eq!(removal(&library)["dialog"]["title"], "Remove 1 Photo");
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!dialog.get_open());
    assert_eq!(names(&library).len(), 4);

    // Move to Trash takes a's JPEG and sidecar and b's sidecar along.
    select(&library, &["a.pef", "b.pef"]);
    run("library.photos.remove", json!({})).expect("Remove 2 Photos…");
    ui.render();
    assert_eq!(removal(&library)["dialog"]["title"], "Remove 2 Photos");
    click_id(&mut ui, "remove_photos.trash");
    ui.render();
    assert!(!dialog.get_open(), "{}", removal(&library));
    assert_eq!(
        status(),
        "Moved 2 photos to the Trash (with 3 files that went with them)"
    );
    assert_eq!(names(&library), ["c.pef", "d.pef"]);
    assert_eq!(files_in(&shoot), ["c.pef", "d.pef"]);
    assert_eq!(
        files_in(&trash_dir),
        ["a.JPG", "a.pef", "a.xmp", "b.pef", "b.pef.xmp"]
    );
    assert!(catalog.photo(&ids[0]).expect("read").is_none());
    // Undo moves them back from the Trash, then puts the rows back.
    run("library.undo", json!({})).expect("undo the Trash");
    ui.render();
    assert!(
        status().contains("Undid Move to Trash (2 Photos)"),
        "{}",
        status()
    );
    assert_eq!(
        files_in(&shoot),
        [
            "a.JPG",
            "a.pef",
            "a.xmp",
            "b.pef",
            "b.pef.xmp",
            "c.pef",
            "d.pef"
        ]
    );
    assert!(files_in(&trash_dir).is_empty());
    assert_eq!(names(&library), ["a.pef", "b.pef", "c.pef", "d.pef"]);
    let photo = catalog.photo(&ids[0]).expect("read").expect("a is back");
    assert_eq!(photo.culling.rating, 3);
    // Redo moves them again, and undo brings them back.
    run("library.redo", json!({})).expect("redo the Trash");
    ui.render();
    assert_eq!(files_in(&shoot), ["c.pef", "d.pef"]);
    assert_eq!(names(&library), ["c.pef", "d.pef"]);
    run("library.undo", json!({})).expect("undo the Trash again");
    ui.render();
    assert_eq!(names(&library), ["a.pef", "b.pef", "c.pef", "d.pef"]);

    // d.pef's volume has no Trash: c moves, d stays and Remove from
    // Catalog is offered for it alone.
    trash.refuse_below(shoot.join("d.pef"));
    run(
        "library.photos.remove",
        json!({ "mode": "trash", "ids": [ids[2].as_str(), ids[3].as_str()] }),
    )
    .expect("Move to Trash");
    ui.render();
    assert_eq!(
        status(),
        "Moved 1 photo to the Trash; 1 could not be moved (no Trash on its volume)"
    );
    assert_eq!(names(&library), ["a.pef", "b.pef", "d.pef"]);
    assert!(shoot.join("d.pef").exists());
    let report = removal(&library);
    assert!(dialog.get_open(), "{report}");
    assert_eq!(
        report["dialog"]["title"],
        "1 Photo Was Not Moved to the Trash"
    );
    assert_eq!(report["dialog"]["names"], "d.pef");
    assert_eq!(report["dialog"]["can_trash"], false);
    assert_eq!(report["dialog"]["cancel_label"], "Keep");
    assert!(
        report["dialog"]["note"]
            .as_str()
            .is_some_and(|note| note.starts_with("No Trash on its volume. Remove them")),
        "{report}"
    );
    assert!(widgets::find(&app, "remove_photos.trash").is_err());
    ui.snapshot("remove-2-not-moved");
    click_id(&mut ui, "remove_photos.catalog");
    ui.render();
    assert_eq!(status(), "Removed 1 photo from the archive");
    assert_eq!(names(&library), ["a.pef", "b.pef"]);
    assert!(shoot.join("d.pef").exists());
    run("library.undo", json!({})).expect("undo the removal");
    run("library.undo", json!({})).expect("undo the Trash");
    ui.render();
    assert_eq!(names(&library), ["a.pef", "b.pef", "c.pef", "d.pef"]);
    assert!(shoot.join("c.pef").exists());

    // The Trash emptied before the undo: a cannot come back and says so;
    // its companions still in the Trash come back. (A pick on d follows
    // the Move to Trash, to redo past it.)
    select(&library, &["a.pef"]);
    run(
        "library.photos.remove",
        json!({ "mode": "trash", "ids": [ids[0].as_str()] }),
    )
    .expect("trash a");
    ui.render();
    select(&library, &["d.pef"]);
    run("cull.flag", json!({ "flag": "pick" })).expect("pick d");
    std::fs::remove_file(trash_dir.join("a.pef")).expect("empty the Trash of a.pef");
    run("library.undo", json!({})).expect("undo the pick");
    run("library.undo", json!({})).expect("undo");
    ui.render();
    assert!(
        status().contains("Undid Move to Trash (1 Photo); 1 photo could not come back")
            && status().contains("a.pef (no longer in the Trash)"),
        "{}",
        status()
    );
    assert_eq!(names(&library), ["b.pef", "c.pef", "d.pef"]);
    assert!(shoot.join("a.JPG").exists() && shoot.join("a.xmp").exists());
    // Its redo has nothing to move, and says so; the pick after it can
    // still be redone.
    run("library.redo", json!({})).expect("redo with nothing to move");
    ui.render();
    assert!(
        status().starts_with("Redid Move to Trash (1 Photo)")
            && status().contains("nothing was left to move to the Trash"),
        "{}",
        status()
    );
    assert_eq!(names(&library), ["b.pef", "c.pef", "d.pef"]);
    run("library.redo", json!({})).expect("redo the pick");
    ui.render();
    let flag_of = |id: &PhotoId| {
        catalog
            .photo(id)
            .expect("read")
            .expect("in the catalog")
            .culling
            .flag
    };
    assert_eq!(flag_of(&ids[3]), Flag::Picked, "{}", status());
    run("library.undo", json!({})).expect("undo the pick again");
    run("library.undo", json!({})).expect("undo the redo with nothing moved");
    ui.render();
    assert_eq!(status(), "Undid Move to Trash (1 Photo)");
    assert_eq!(flag_of(&ids[3]), Flag::Unflagged);
    assert_eq!(names(&library), ["b.pef", "c.pef", "d.pef"]);

    // Put back by hand (as Finder's Put Back does): undo finds the file
    // already back and restores the photo.
    run(
        "library.photos.remove",
        json!({ "mode": "trash", "ids": [ids[2].as_str()] }),
    )
    .expect("trash c");
    ui.render();
    assert_eq!(names(&library), ["b.pef", "d.pef"]);
    std::fs::rename(trash_dir.join("c.pef"), shoot.join("c.pef")).expect("put back by hand");
    run("library.undo", json!({})).expect("undo after Put Back");
    ui.render();
    assert_eq!(
        status(),
        "Undid Move to Trash (1 Photo)",
        "nothing is reported missing"
    );
    assert_eq!(names(&library), ["b.pef", "c.pef", "d.pef"]);

    // Many files move on the worker thread, with progress in the status
    // line; undo and redo wait for them, and the undo's moves back run
    // there too.
    library.borrow_mut().set_trash_background_from(1);
    run(
        "library.photos.remove",
        json!({ "mode": "trash", "ids": [ids[1].as_str()] }),
    )
    .expect("trash b on the worker thread");
    assert!(
        status().starts_with("Moving 1 photo to the Trash…"),
        "{}",
        status()
    );
    wait_until(&mut ui, &library, "the move", |library| {
        !library.trash_busy()
    });
    assert_eq!(
        status(),
        "Moved 1 photo to the Trash (with 1 file that went with them)"
    );
    assert_eq!(names(&library), ["c.pef", "d.pef"]);
    assert!(!shoot.join("b.pef").exists() && !shoot.join("b.pef.xmp").exists());
    run("library.undo", json!({})).expect("undo on the worker thread");
    assert!(
        status().starts_with("Putting 1 photo back from the Trash…"),
        "{}",
        status()
    );
    wait_until(&mut ui, &library, "the move back", |library| {
        !library.trash_busy()
    });
    assert_eq!(status(), "Undid Move to Trash (1 Photo)");
    assert_eq!(names(&library), ["b.pef", "c.pef", "d.pef"]);
    assert!(shoot.join("b.pef").exists() && shoot.join("b.pef.xmp").exists());
    // A flag set on the photo the redo is moving, while its files move:
    // the redo is done when its catalog change is, after the flag, so undo
    // brings the photo back (picked) and then takes the flag back.
    run("library.redo", json!({})).expect("redo on the worker thread");
    assert!(library.borrow().trash_busy());
    select(&library, &["b.pef"]);
    run("cull.flag", json!({ "flag": "pick" })).expect("pick b while it moves");
    wait_until(&mut ui, &library, "the redo", |library| {
        !library.trash_busy()
    });
    assert_eq!(status(), "Redid Move to Trash (1 Photo)");
    assert_eq!(names(&library), ["c.pef", "d.pef"]);
    run("library.undo", json!({})).expect("undo the redo");
    assert!(library.borrow().trash_busy(), "{}", status());
    wait_until(&mut ui, &library, "the last move back", |library| {
        !library.trash_busy()
    });
    assert_eq!(status(), "Undid Move to Trash (1 Photo)");
    assert_eq!(names(&library), ["b.pef", "c.pef", "d.pef"]);
    assert_eq!(flag_of(&ids[1]), Flag::Picked);
    run("library.undo", json!({})).expect("undo the pick");
    ui.render();
    assert_eq!(flag_of(&ids[1]), Flag::Rejected, "{}", status());

    // Remove Photo… in the Loupe moves it on to the next photo as soon as
    // the files start moving; the photo moving cannot be opened.
    select(&library, &["b.pef"]);
    run("view.loupe", Value::Null).expect("the Loupe");
    ui.render();
    assert!(crate::loupe::active(&app));
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    run("library.photos.remove", json!({ "mode": "trash" })).expect("trash the Loupe's photo");
    assert!(library.borrow().trash_busy());
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    assert!(crate::loupe::active(&app));
    assert!(library.borrow().trash_blocker(&ids[1]).is_some());
    let sequence = library.borrow().sequence();
    let b = sequence.position(&ids[1]).expect("b is in the grid");
    assert!(!sequence.entries()[b].developable);
    wait_until(&mut ui, &library, "the Loupe's move", |library| {
        !library.trash_busy()
    });
    assert_eq!(names(&library), ["c.pef", "d.pef"]);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    run("view.grid", Value::Null).expect("the grid");
    run("library.undo", json!({})).expect("undo the Loupe's removal");
    wait_until(&mut ui, &library, "its move back", |library| {
        !library.trash_busy()
    });
    assert_eq!(names(&library), ["b.pef", "c.pef", "d.pef"]);

    // The fixture is untouched.
    assert!(fixture.exists());
    drop(_installed);
    let _ = std::fs::remove_dir_all(&workspace);
}

struct DeleteWorkspace {
    dir: std::path::PathBuf,
    shoot: std::path::PathBuf,
    paths: library::LibraryPaths,
}

impl DeleteWorkspace {
    fn new(test: &str, names: &[&str]) -> Self {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("pwl372-{test}-{}", std::process::id()));
        std::fs::create_dir(&dir).expect("fresh test directory");
        let shoot = dir.join("share/Shoot");
        std::fs::create_dir_all(&shoot).unwrap();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
        for name in names {
            std::fs::copy(&fixture, shoot.join(name)).unwrap();
        }
        let paths = library::LibraryPaths {
            catalog: dir.join("catalog.sqlite3"),
            cache_dir: dir.join("cache"),
        };
        Self { dir, shoot, paths }
    }
}

impl Drop for DeleteWorkspace {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).expect("remove deletion test workspace");
    }
}

#[test]
fn photo_deletion_permanent_uses_the_confirmed_file_identities() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let workspace = DeleteWorkspace::new("permanent", &["a.pef", "b.pef", "shared.pef"]);
    let shoot = &workspace.shoot;
    std::fs::write(shoot.join("a.JPG"), b"jpeg").unwrap();
    std::fs::write(shoot.join("a.xmp"), b"sidecar").unwrap();
    let mut ui = Harness::start(&workspace.paths.catalog);
    let library = super::test_library(&ui, workspace.paths.clone());
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id, params| commands.execute(id, &params);
    let remove = |params| run("library.photos.remove", params);
    let answer = |value| remove(json!({"answer": value}));
    run("library.open_folder", json!({"path": shoot})).unwrap();
    super::wait_for_grid(&mut ui, &library, 3);
    select(&library, &["shared.pef"]);
    run("library.versions.new", json!({"name": "Second version"})).unwrap();
    crate::browse::show_grid(&ui.app, &library);
    select(&library, &["a.pef", "b.pef", "shared.pef"]);
    let ids: Vec<_> = ["a.pef", "b.pef", "shared.pef"]
        .map(|name| id_of(&library, name))
        .to_vec();
    let mut catalog = Library::open(&workspace.paths.catalog).unwrap();
    let earlier = catalog.remove_photos(&ids[..1], &[]).unwrap();
    catalog.restore_removed(&earlier).unwrap();

    remove(json!({})).unwrap();
    assert!(answer("confirm-permanent").is_err());
    let review = removal(&library);
    assert_eq!(
        review["dialog"]["can_trash"], false,
        "permanent deletion on a writable disk does not require a Trash"
    );
    assert_eq!(
        review["dialog"]["tiles"][2]["blocker"],
        "Other versions share this original"
    );
    answer("permanent").unwrap();
    let state = ui.app.global::<RemovePhotosState>();
    assert_eq!(state.get_mode(), "confirm");
    assert!(state.get_note().contains("4 files in 2 photos"));
    assert!(state.get_note().contains("Undo cannot restore"));
    ui.press_key(Key::Return);
    assert!(shoot.join("a.pef").is_file(), "Return must never confirm");
    ui.press_key(Key::Escape);
    assert!(!state.get_open(), "Esc cancels the deletion");
    assert!(shoot.join("a.pef").is_file());

    remove(json!({})).unwrap();
    answer("permanent").unwrap();
    // A same-sized replacement at the reviewed path is a different file.
    std::fs::copy(shoot.join("b.pef"), shoot.join("replacement")).unwrap();
    std::fs::rename(shoot.join("replacement"), shoot.join("b.pef")).unwrap();
    std::fs::write(shoot.join("a.xmp"), b"changed sidecar").unwrap();
    answer("confirm-permanent").unwrap();
    assert!(!shoot.join("a.pef").exists());
    assert!(!shoot.join("a.JPG").exists());
    assert!(shoot.join("a.xmp").is_file());
    assert!(shoot.join("b.pef").is_file());
    assert!(shoot.join("shared.pef").is_file());
    let report = removal(&library);
    let result = report["dialog"]["result"].as_array().unwrap();
    assert_eq!(result.len(), 4, "{result:?}");
    assert!(
        result
            .iter()
            .any(|line| line.as_str().unwrap().contains("a.xmp"))
    );
    assert!(
        result
            .iter()
            .any(|line| line.as_str().unwrap().contains("b.pef"))
    );
    assert!(catalog.photo(&ids[0]).unwrap().is_none());
    let undo = catalog.restore_removed(&earlier).unwrap();
    assert_eq!(
        undo.photos, 0,
        "an older snapshot cannot restore the deleted row"
    );
    assert_eq!(undo.conflicts, ["a.pef (permanently deleted)"]);
    assert!(catalog.photo(&ids[0]).unwrap().is_none());
    assert_eq!(catalog.photo(&ids[2]).unwrap().unwrap().version_count, 2);
    library.borrow_mut().shutdown();
}

#[test]
fn photo_deletion_holding_can_be_restored_after_restart_and_emptied_manually() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let workspace = DeleteWorkspace::new("holding", &["a.pef", "b.pef"]);
    let share = workspace.shoot.parent().unwrap();
    std::fs::write(workspace.shoot.join("a.xmp"), b"sidecar").unwrap();
    let holding = share.join(library_index::HOLDING_FOLDER);
    let mounts = super::fake_mounts::fake_mounts();
    mounts.add_share(share, false);

    // The headless platform is installed once per thread, as it is once per app run.
    let id = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut ui = Harness::start(&workspace.paths.catalog);
                let library = super::test_library_with_mounts(
                    &ui,
                    Some(workspace.paths.clone()),
                    mounts.clone(),
                );
                let _installed = install_library(&ui.app, &library, &ui.editor);
                let commands = Rc::clone(&ui.editor.commands);
                let run = |name, params| commands.execute(name, &params);
                run("library.open_folder", json!({"path": workspace.shoot})).unwrap();
                wait_for_share_grid(&mut ui, &library, share, 2);
                let id = id_of(&library, "a.pef");
                select(&library, &["a.pef"]);
                run("cull.rate", json!({"stars": 4})).unwrap();

                // A holding path which cannot be a folder must not delete or
                // move anything, and must leave Remove from Catalog available.
                std::fs::write(&holding, b"not a folder").unwrap();
                run("library.photos.remove", json!({"mode": "trash"})).unwrap();
                wait_until(&mut ui, &library, "failed move", |library| {
                    !library.trash_busy()
                });
                let report = removal(&library);
                assert_eq!(
                    report["dialog"]["can_trash"],
                    false,
                    "{}",
                    ui.app.global::<LibraryState>().get_status_label()
                );
                assert!(
                    report["dialog"]["note"]
                        .as_str()
                        .unwrap()
                        .contains("holding folder"),
                    "{report}"
                );
                assert!(workspace.shoot.join("a.pef").is_file());
                run("library.photos.remove", json!({"answer": "cancel"})).unwrap();
                std::fs::remove_file(&holding).unwrap();

                run("library.photos.remove", json!({})).unwrap();
                wait_until(&mut ui, &library, "network file review", |library| {
                    library.inspect_removal()["dialog"]["can_trash"] == true
                });
                let report = removal(&library);
                assert_eq!(report["dialog"]["tiles"][0]["has_trash"], false);
                assert!(
                    report["dialog"]["trash_note"]
                        .as_str()
                        .unwrap()
                        .contains("holding folder"),
                    "{report}"
                );
                run("library.photos.remove", json!({"answer": "trash"})).unwrap();
                wait_until(&mut ui, &library, "move to the share", |library| {
                    !library.trash_busy()
                });
                assert!(!workspace.shoot.join("a.pef").exists());
                let batch = std::fs::read_dir(&holding)
                    .unwrap()
                    .next()
                    .unwrap()
                    .unwrap()
                    .path();
                assert!(
                    batch.join("Shoot/a.pef").is_file(),
                    "relative path survives"
                );
                assert!(batch.join("Shoot/a.xmp").is_file());
                assert!(
                    removal(&library)["holding"]["summary"]
                        .as_str()
                        .unwrap()
                        .contains("2 deleted files")
                );
                run("library.undo", json!({})).unwrap();
                wait_until(&mut ui, &library, "undo share move", |library| {
                    !library.trash_busy()
                });
                assert!(workspace.shoot.join("a.pef").is_file());
                run("library.redo", json!({})).unwrap();
                wait_until(&mut ui, &library, "redo share move", |library| {
                    !library.trash_busy()
                });
                assert!(!workspace.shoot.join("a.pef").exists());
                library.borrow_mut().shutdown();
                id
            })
            .join()
            .expect("finish the first app run")
    });

    // Simulate a process dying after one file moved but before either the
    // catalog commit or the next planned move.
    let b = workspace.shoot.join("b.pef");
    let b_sidecar = workspace.shoot.join("b.xmp");
    std::fs::write(&b_sidecar, b"not moved before interruption").unwrap();
    let interrupted = holding.join("interrupted/Shoot");
    std::fs::create_dir_all(&interrupted).unwrap();
    let record = |path: &Path, name: &str| {
        let mut file = library_index::Trashed::record(path.to_path_buf(), path.to_path_buf());
        file.original = Path::new("Shoot").join(name);
        file.trashed = Path::new(".pwl-deleted/interrupted/Shoot").join(name);
        file
    };
    let mut catalog = Library::open(&workspace.paths.catalog).unwrap();
    let b_id = catalog.photo_at_path(&b).unwrap().unwrap().id;
    catalog
        .record_holding_intent(
            &b_id,
            &json!({
                "share": "smb://fake-host/share-0", "last_mount": share,
                "original": ".pwl-deleted/interrupted/Shoot/b.pef",
                "files": [record(&b, "b.pef"), record(&b_sidecar, "b.xmp")],
            })
            .to_string(),
            true,
        )
        .unwrap();
    std::fs::rename(&b, interrupted.join("b.pef")).unwrap();
    assert_eq!(
        catalog.held_photos().unwrap().len(),
        1,
        "pending files are not held"
    );
    change_saved_share_ids(&workspace.paths.catalog);

    let mut ui = Harness::start(&workspace.paths.catalog);
    let library =
        super::test_library_with_mounts(&ui, Some(workspace.paths.clone()), mounts.clone());
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |name, params| commands.execute(name, &params);
    wait_until(&mut ui, &library, "recover interrupted move", |library| {
        !library.trash_busy()
    });
    assert!(catalog.pending_holding().unwrap().is_empty());
    assert!(b.is_file() && b_sidecar.is_file());
    assert!(!interrupted.exists());
    assert!(catalog.photo(&b_id).unwrap().is_some());
    run("library.open_folder", json!({"path": workspace.shoot})).unwrap();
    wait_for_share_grid(&mut ui, &library, share, 1);
    select(&library, &["b.pef"]);
    mounts.set_read_only(share, true);
    run("library.photos.remove", json!({})).unwrap();
    let report = removal(&library);
    assert_eq!(report["dialog"]["can_trash"], false);
    assert_eq!(
        report["dialog"]["tiles"][0]["blocker"],
        "The volume is read-only"
    );
    assert!(run("library.photos.remove", json!({"answer": "permanent"})).is_err());
    run("library.photos.remove", json!({"answer": "cancel"})).unwrap();
    mounts.remove_mount(share);
    run("library.photos.remove", json!({})).unwrap();
    let report = removal(&library);
    assert_eq!(report["dialog"]["can_trash"], false);
    assert!(
        report["dialog"]["tiles"][0]["blocker"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("offline")
    );
    run("library.photos.remove", json!({"answer": "cancel"})).unwrap();
    mounts.add_share(share, false);

    run("library.deleted_photos", json!({})).unwrap();
    let report = removal(&library);
    assert!(
        report["holding"]["details"][0]
            .as_str()
            .unwrap()
            .contains("2 files (")
    );
    assert!(run("library.deleted_photos", json!({"answer": "confirm-empty"})).is_err());
    run("library.deleted_photos", json!({"answer": "restore"})).unwrap();
    wait_until(&mut ui, &library, "restore after restart", |library| {
        !library.trash_busy()
    });
    assert!(workspace.shoot.join("a.pef").is_file());
    assert!(workspace.shoot.join("a.xmp").is_file());
    let catalog = Library::open(&workspace.paths.catalog).unwrap();
    let restored = catalog.photo(&id).unwrap().unwrap();
    assert_eq!(restored.culling.rating, 4);
    assert_eq!(restored.availability, Availability::Online);

    super::wait_for_grid(&mut ui, &library, 2);
    select(&library, &["a.pef"]);
    run("library.photos.remove", json!({"mode": "trash"})).unwrap();
    wait_until(&mut ui, &library, "second share move", |library| {
        !library.trash_busy()
    });
    let batch = std::fs::read_dir(&holding)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::remove_file(batch.join("Shoot/a.xmp")).unwrap();
    run("library.undo", json!({})).unwrap();
    wait_until(&mut ui, &library, "partial share undo", |library| {
        !library.trash_busy()
    });
    assert!(workspace.shoot.join("a.pef").is_file());
    assert!(!workspace.shoot.join("a.xmp").exists());
    assert!(
        ui.app
            .global::<LibraryState>()
            .get_status_label()
            .contains("no longer in the holding folder")
    );
    run("library.redo", json!({})).unwrap();
    wait_until(&mut ui, &library, "redo partial share move", |library| {
        !library.trash_busy()
    });
    select(&library, &["b.pef"]);
    run("cull.rate", json!({"stars": 3})).unwrap();
    run("library.photos.remove", json!({"mode": "trash"})).unwrap();
    wait_until(&mut ui, &library, "hold b", |library| !library.trash_busy());
    // Fault only the catalog half of Undo. The companion record should
    // be cleared, but keep the original's snapshot so Empty can recover it.
    let raw = rusqlite::Connection::open(&workspace.paths.catalog).unwrap();
    raw.execute_batch("ALTER TABLE permanently_deleted RENAME TO unavailable_receipts")
        .unwrap();
    run("library.undo", json!({})).unwrap();
    wait_until(&mut ui, &library, "undo with a catalog error", |library| {
        !library.trash_busy()
    });
    raw.execute_batch("ALTER TABLE unavailable_receipts RENAME TO permanently_deleted")
        .unwrap();
    assert!(catalog.photo(&b_id).unwrap().is_none());
    assert!(b.is_file() && b_sidecar.is_file());
    let (_, b_held) = catalog
        .held_photos()
        .unwrap()
        .into_iter()
        .find(|(id, _)| id == &b_id)
        .unwrap();
    let b_held: Value = serde_json::from_str(&b_held).unwrap();
    assert_eq!(b_held["files"].as_array().unwrap().len(), 1);
    change_saved_share_ids(&workspace.paths.catalog);
    // Untracked content in the holding folder must not be emptied.
    std::fs::write(holding.join("unrelated"), b"leave alone").unwrap();
    run("library.deleted_photos", json!({})).unwrap();
    run("library.deleted_photos", json!({"answer": "empty"})).unwrap();
    ui.press_key(Key::Return);
    assert!(removal(&library)["holding"]["open"] == true);
    run("library.deleted_photos", json!({"answer": "confirm-empty"})).unwrap();
    wait_until(&mut ui, &library, "empty holding", |library| {
        !library.trash_busy()
    });
    assert_eq!(
        files_in(&holding),
        ["unrelated"],
        "only reviewed holding files are deleted"
    );
    assert!(catalog.photo(&id).unwrap().is_none());
    assert!(b.is_file());
    assert_eq!(catalog.photo(&b_id).unwrap().unwrap().culling.rating, 3);
    assert!(catalog.held_photos().unwrap().is_empty());
    run("library.deleted_photos", json!({"answer": "cancel"})).unwrap();
    run("library.undo", json!({})).unwrap();
    wait_until(&mut ui, &library, "undo after empty", |library| {
        !library.trash_busy()
    });
    assert!(!workspace.shoot.join("a.pef").exists());
    assert!(catalog.photo(&id).unwrap().is_none());
    library.borrow_mut().shutdown();
}

fn change_saved_share_ids(path: &Path) {
    let raw = rusqlite::Connection::open(path).unwrap();
    let catalog = Library::open(path).unwrap();
    for (id, files) in catalog.held_photos().unwrap() {
        let mut value: Value = serde_json::from_str(&files).unwrap();
        for file in value["files"].as_array_mut().unwrap() {
            file["stamp"]["inode"] = json!([0, 0]);
        }
        raw.execute(
            "UPDATE deleted_holding SET files = ?2 WHERE photo_id = ?1",
            rusqlite::params![id.as_str(), value.to_string()],
        )
        .unwrap();
    }
}

#[test]
fn photo_deletion_stuck_interrupted_moves_still_open_deleted_photos() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let workspace = DeleteWorkspace::new(
        "stuck",
        &[
            "c.pef", "d.pef", "e.pef", "f.pef", "g.pef", "h.pef", "i.pef",
        ],
    );
    let shoot = &workspace.shoot;
    let share = shoot.parent().unwrap();
    let holding = share.join(library_index::HOLDING_FOLDER);
    let mounts = super::fake_mounts::fake_mounts();
    mounts.add_share(share, false);
    let mut ui = Harness::start(&workspace.paths.catalog);
    let library =
        super::test_library_with_mounts(&ui, Some(workspace.paths.clone()), mounts.clone());
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |name, params| commands.execute(name, &params);
    run("library.open_folder", json!({"path": shoot})).unwrap();
    wait_for_share_grid(&mut ui, &library, share, 7);
    let ids: Vec<PhotoId> = [
        "c.pef", "d.pef", "e.pef", "f.pef", "g.pef", "h.pef", "i.pef",
    ]
    .iter()
    .map(|name| id_of(&library, name))
    .collect();
    // f is held normally and must stay manageable.
    select(&library, &["f.pef"]);
    run("library.photos.remove", json!({"mode": "trash"})).unwrap();
    wait_until(&mut ui, &library, "hold f", |library| !library.trash_busy());
    assert!(!shoot.join("f.pef").exists());

    // Interrupted moves that cannot simply be rolled back.
    let mut catalog = Library::open(&workspace.paths.catalog).unwrap();
    let batch = holding.join("stuck/Shoot");
    std::fs::create_dir_all(&batch).unwrap();
    let intend = |catalog: &mut Library, id: &PhotoId, name: &str| {
        let path = shoot.join(name);
        let mut file = library_index::Trashed::record(path.clone(), path);
        file.original = Path::new("Shoot").join(name);
        file.trashed = Path::new(".pwl-deleted/stuck/Shoot").join(name);
        catalog
            .record_holding_intent(
                id,
                &json!({
                    "share": "smb://fake-host/share-0", "last_mount": share,
                    "original": file.trashed, "files": [file],
                })
                .to_string(),
                true,
            )
            .unwrap();
    };
    let append = |path: &Path| {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(b"changed")
            .unwrap();
    };
    // c never moved, and then its original changed.
    intend(&mut catalog, &ids[0], "c.pef");
    append(&shoot.join("c.pef"));
    // d moved, and then a new file appeared at its original path.
    intend(&mut catalog, &ids[1], "d.pef");
    std::fs::rename(shoot.join("d.pef"), batch.join("d.pef")).unwrap();
    std::fs::write(shoot.join("d.pef"), b"new file").unwrap();
    // e moved, and then its held copy changed on the share.
    intend(&mut catalog, &ids[2], "e.pef");
    std::fs::rename(shoot.join("e.pef"), batch.join("e.pef")).unwrap();
    append(&batch.join("e.pef"));
    // g: the SMB fallback reserved the held name with an empty file, then
    // stopped before renaming the original over it.
    let original_bytes = std::fs::read(shoot.join("g.pef")).unwrap();
    intend(&mut catalog, &ids[4], "g.pef");
    std::fs::write(batch.join("g.pef"), b"").unwrap();
    let marker = batch.join(format!(
        "{}{}-0{}",
        library_index::IMPORT_TEMP_PREFIX,
        std::process::id(),
        library_index::IMPORT_RESERVE_SUFFIX
    ));
    {
        use std::os::unix::fs::MetadataExt;
        let reserved = std::fs::metadata(batch.join("g.pef")).unwrap();
        std::fs::write(
            &marker,
            format!("g.pef\n{} {}\n", reserved.dev(), reserved.ino()),
        )
        .unwrap();
    }
    // h: the hard-link fallback linked the held name, then stopped before
    // unlinking the original.
    intend(&mut catalog, &ids[5], "h.pef");
    std::fs::hard_link(shoot.join("h.pef"), batch.join("h.pef")).unwrap();
    // i never moved, and an empty file that no reservation marker names
    // sits at its held path: it is not Lysarkiv's, so it must stay.
    intend(&mut catalog, &ids[6], "i.pef");
    std::fs::write(batch.join("i.pef"), b"").unwrap();

    run("library.deleted_photos", json!({})).unwrap();
    wait_until(&mut ui, &library, "recovery then review", |library| {
        !library.trash_busy() && library.inspect_removal()["holding"]["open"] == true
    });
    assert!(catalog.pending_holding().unwrap().is_empty());
    let report = removal(&library);
    let details = report["holding"]["details"].to_string();
    assert!(
        details.contains("d.pef") && details.contains("e.pef"),
        "{report}"
    );
    for name in ["c.pef", "g.pef", "h.pef"] {
        assert!(!details.contains(name), "{name}: {report}");
    }
    assert!(
        details.contains("i.pef") && details.contains("left alone"),
        "{report}"
    );
    assert!(details.contains("kept in Deleted Photos"), "{report}");

    assert!(
        catalog.photo(&ids[0]).unwrap().is_some(),
        "c stays catalogued"
    );
    assert_eq!(std::fs::read(shoot.join("d.pef")).unwrap(), b"new file");
    assert!(batch.join("d.pef").is_file() && batch.join("e.pef").is_file());
    let held: Vec<PhotoId> = catalog
        .held_photos()
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    for id in &ids[1..4] {
        assert!(held.contains(id));
        assert!(catalog.photo(id).unwrap().is_none());
    }
    assert!(!held.contains(&ids[0]));
    // The originals never moved: they stay catalogued, nothing of theirs
    // is held, and only the leftover reservation and link went.
    for (id, name) in [(&ids[4], "g.pef"), (&ids[5], "h.pef")] {
        assert!(!held.contains(id), "{name}");
        assert!(catalog.photo(id).unwrap().is_some(), "{name}");
        assert_eq!(std::fs::read(shoot.join(name)).unwrap(), original_bytes);
        assert!(!batch.join(name).exists(), "{name}");
    }
    assert!(!marker.exists(), "the reservation's marker goes with it");
    assert!(!held.contains(&ids[6]));
    assert!(catalog.photo(&ids[6]).unwrap().is_some());
    assert_eq!(std::fs::read(shoot.join("i.pef")).unwrap(), original_bytes);
    assert!(
        batch.join("i.pef").is_file(),
        "an unproven empty file is left alone"
    );
    assert!(
        rusqlite::Connection::open(&workspace.paths.catalog)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM permanently_deleted", [], |row| row
                .get::<_, i64>(0))
            .unwrap()
            == 0
    );

    // Put Back still works for the healthy photo; stuck ones are reported.
    run("library.deleted_photos", json!({"answer": "restore"})).unwrap();
    wait_until(&mut ui, &library, "put back", |library| {
        !library.trash_busy()
    });
    assert!(shoot.join("f.pef").is_file());
    assert!(catalog.photo(&ids[3]).unwrap().is_some());
    assert_eq!(std::fs::read(shoot.join("d.pef")).unwrap(), b"new file");
    library.borrow_mut().shutdown();
}

/// The review tiles' captions sit below the thumbnail on the tile's own
/// background, not over the photo: the gap between the thumbnail box and
/// the file name is one plain colour.
#[test]
fn photo_removal_review_captions_sit_below_the_thumbnail() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let workspace = DeleteWorkspace::new("captions", &["a.pef"]);
    let mut ui = Harness::start(&workspace.paths.catalog);
    let library = super::test_library(&ui, workspace.paths.clone());
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |name, params| commands.execute(name, &params);
    run("library.open_folder", json!({"path": workspace.shoot})).unwrap();
    super::wait_for_grid(&mut ui, &library, 1);
    select(&library, &["a.pef"]);
    run("library.photos.remove", json!({})).unwrap();
    wait_until(&mut ui, &library, "review thumbnail", |library| {
        library.inspect_removal()["dialog"]["tiles"][0]["has_thumbnail"] == true
    });
    ui.render();

    let thumbnail = widgets::find(&ui.app, "remove_photos.select.0")
        .unwrap()
        .rect();
    let frame = ui.app.window().take_snapshot().expect("render the review");
    if let Some(prefix) = std::env::var_os("LYSARKIV_UI_SNAPSHOT")
        .or_else(|| std::env::var_os("PHOTO_WORKFLOW_UI_SNAPSHOT"))
    {
        let path = format!("{}-removal-review.png", Path::new(&prefix).display());
        crate::control::write_png(Path::new(&path), &frame).unwrap();
    }
    let scale = ui.app.window().scale_factor();
    let pixel = |x: f32, y: f32| {
        let (x, y) = ((x * scale) as u32, (y * scale) as u32);
        let pixel = frame.as_slice()[(y * frame.width() + x) as usize];
        (pixel.r, pixel.g, pixel.b)
    };
    // In the layout's spacing, just below the thumbnail box.
    let (x, y, width, height) = thumbnail;
    let row = y + height + 2.0;
    let colours: std::collections::HashSet<_> = (2..(width as u32 - 2))
        .map(|dx| pixel(x + dx as f32, row))
        .collect();
    assert_eq!(
        colours.len(),
        1,
        "the photo spills below its box: {colours:?}"
    );
    library.borrow_mut().shutdown();
}

#[test]
fn photo_removal_review_toggles_fit_with_even_padding() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let workspace = DeleteWorkspace::new("toggle-padding", &["a.pef", "b.pef"]);
    std::fs::write(workspace.shoot.join("a.JPG"), b"jpeg").unwrap();
    std::fs::write(workspace.shoot.join("a.xmp"), b"sidecar").unwrap();
    let mut ui = Harness::start(&workspace.paths.catalog);
    ui.set_scale(2.0);
    let library = super::test_library(&ui, workspace.paths.clone());
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |name, params| commands.execute(name, &params).unwrap();
    run("library.open_folder", json!({"path": workspace.shoot}));
    super::wait_for_grid(&mut ui, &library, 2);
    select(&library, &["a.pef", "b.pef"]);
    run("library.photos.remove", json!({}));
    run("library.photos.remove", json!({"index": 0, "toggle": true}));
    wait_until(&mut ui, &library, "review thumbnails", |library| {
        let review = library.inspect_removal();
        (0..2).all(|index| review["dialog"]["tiles"][index]["has_thumbnail"] == true)
    });

    let tiles = ui.app.global::<RemovePhotosState>().get_tiles();
    let with_extras = tiles.row_data(0).unwrap();
    let without_extras = tiles.row_data(1).unwrap();
    assert!(!with_extras.included && without_extras.included);
    for name in ["a.JPG", "a.xmp"] {
        assert!(with_extras.details.lines().any(|line| line == name));
        assert!(!without_extras.details.lines().any(|line| line == name));
    }

    for (text_size, larger) in [("normal", false), ("larger", true)] {
        ui.app.global::<Appearance>().set_larger_text(larger);
        ui.render();
        let frame = ui.app.window().take_snapshot().expect("render the review");
        if let Some(prefix) = std::env::var_os("LYSARKIV_UI_SNAPSHOT")
            .or_else(|| std::env::var_os("PHOTO_WORKFLOW_UI_SNAPSHOT"))
        {
            let path = format!(
                "{}-removal-toggles-{text_size}.png",
                Path::new(&prefix).display()
            );
            crate::control::write_png(Path::new(&path), &frame).unwrap();
        }
        let scale = ui.app.window().scale_factor();
        let pixel = |x: f32, y: f32| {
            let (x, y) = ((x * scale) as u32, (y * scale) as u32);
            let pixel = frame.as_slice()[(y * frame.width() + x) as usize];
            (pixel.r, pixel.g, pixel.b)
        };
        let rgb = |color: slint::Color| (color.red(), color.green(), color.blue());
        let metrics = ui.app.global::<Metrics>();
        let padding = metrics.get_space_xs();
        let half_border = metrics.get_divider_width() / 2.0;
        let palette = ui.app.global::<Palette>();
        let background = rgb(palette.get_background());
        for (index, tile) in [&with_extras, &without_extras].into_iter().enumerate() {
            let (_, image_top, _, _) =
                widgets::find(&ui.app, &format!("remove_photos.select.{index}"))
                    .unwrap()
                    .rect();
            let (left, top, width, height) =
                widgets::find(&ui.app, &format!("remove_photos.include.{index}"))
                    .unwrap()
                    .rect();
            // Sample away from the label and rounded corners.
            let x = left + width / 4.0;
            let bottom = top + height;
            let fill = rgb(if tile.included {
                palette.get_selected()
            } else {
                palette.get_raised()
            });
            let border = rgb(if tile.selected {
                palette.get_accent()
            } else {
                palette.get_border()
            });
            let context = format!("{text_size} text, {}", tile.name);
            assert_eq!(pixel(x, bottom - 1.0), fill, "{context}: toggle cut off");
            assert_eq!(
                pixel(x, bottom + padding / 2.0),
                background,
                "{context}: no bottom gap"
            );
            assert_eq!(
                pixel(x, bottom + padding - half_border),
                border,
                "{context}: bottom inset"
            );
            assert_eq!(
                pixel(x, image_top - padding + half_border),
                border,
                "{context}: top inset"
            );
        }
    }
    library.borrow_mut().shutdown();
}
