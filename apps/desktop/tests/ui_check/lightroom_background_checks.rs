//! #364: a Lightroom import keeps going with its dialog closed. Its
//! progress and Cancel Import move to the grid's status bar, only one
//! runs at a time, and quitting or switching catalogs asks Cancel import?
//! first, going on once the import has rolled back.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lightroom_import::synthetic;
use serde_json::json;
use slint::ComponentHandle;

use super::{Harness, test_library};
use crate::catalogs;
use crate::control::widgets;
use crate::test_support::when_released;
use crate::{LightroomState, install_library, library};

struct HeldWrite {
    release: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HeldWrite {
    fn start(path: &Path) -> Self {
        let worker_path = path.to_owned();
        let (entered, waiting) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut catalog = catalog_sqlite::Library::open(&worker_path).unwrap();
            let mut checkpoints = 0;
            catalog
                .import_lightroom_observed(
                    &catalog_sqlite::LightroomImport {
                        catalog_path: worker_path.with_extension("lrcat"),
                        policy: "fill-empty".into(),
                        summary_json: "{}".into(),
                        ..Default::default()
                    },
                    &catalog_sqlite::LightroomTree::default(),
                    &[],
                    |_, _| unreachable!(),
                    |_| {
                        checkpoints += 1;
                        if checkpoints == 2 {
                            entered.send(()).unwrap();
                            released.recv_timeout(Duration::from_secs(30)).unwrap();
                        }
                        Ok(())
                    },
                )
                .unwrap();
        });
        waiting.recv_timeout(Duration::from_secs(30)).unwrap();
        catalog_sqlite::fail_fast_during_long_writes(path);
        Self {
            release: Some(release),
            thread: Some(thread),
        }
    }
}

impl Drop for HeldWrite {
    fn drop(&mut self) {
        let _ = self.release.take().unwrap().send(());
        self.thread.take().unwrap().join().unwrap();
    }
}

fn tool_cancellation_during_write(mask: bool) {
    use super::*;
    let name = if mask { "mask" } else { "spot" };
    let (mut ui, dir, _) = crop_view_harness(&format!("lightroom-cancel-{name}"));
    ui.key(if mask { 'm' } else { 'q' });
    ui.render();
    let canvas = widgets::find(&ui.app, &format!("{name}.canvas")).unwrap();
    let from = canvas.point(0.5, 0.3);
    if mask {
        ui.key('l');
        let to = canvas.point(0.5, 0.7);
        ui.press(from.x, from.y);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(to.x, to.y),
        });
        ui.release(to.x, to.y);
    } else {
        ui.click(from.x, from.y);
    }
    let accepted = ui.editor.edits.borrow().document().clone();
    assert_eq!(accepted.history().len(), 1);
    let gate = ui.editor.commands.catalog_writing();
    let held = HeldWrite::start(&dir.join("catalog.sqlite3"));
    for paused in [true, false] {
        // False exercises the lock-race path: Undo is refused by SQLite
        // after passing the UI gate, without advancing history.
        gate.store(paused, std::sync::atomic::Ordering::Release);
        let started = Instant::now();
        ui.press_key(Key::Escape);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(ui.editor.edits.borrow().document(), &accepted);
        assert!(if mask {
            ui.app.global::<MaskState>().get_active()
        } else {
            ui.app.global::<SpotState>().get_active()
        });
        assert!(
            ui.editor
                .edits
                .borrow()
                .warning()
                .unwrap()
                .contains("not applied")
        );
    }
    drop(held);
    ui.press_key(Key::Escape);
    assert!(!if mask {
        ui.app.global::<MaskState>().get_active()
    } else {
        ui.app.global::<SpotState>().get_active()
    });
    assert_eq!(ui.editor.edits.borrow().document().history().cursor(), 0);
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn lightroom_write_pause_refuses_mask_cancellation_without_spinning_or_closing() {
    tool_cancellation_during_write(true);
}

#[test]
fn lightroom_write_pause_refuses_spot_cancellation_without_spinning_or_closing() {
    tool_cancellation_during_write(false);
}

#[test]
fn lightroom_write_pause_discards_crop_drags_before_done_navigation_and_busy_save() {
    use super::*;
    let (mut ui, dir, origin) = crop_view_harness("lightroom-crop-pause");
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog: dir.join("catalog.sqlite3"),
            cache_dir: dir.join("cache"),
        },
    );
    let installed = install_library(&ui.app, &library, &ui.editor);
    let source = dir.join("photo.raf");
    let other = dir.join("other.raf");
    std::fs::write(&other, b"raw").unwrap();
    let accepted = ui.editor.edits.borrow().document().clone();
    let gate = ui.editor.commands.catalog_writing();
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    for navigate in [false, true] {
        ui.key('r');
        ui.editor.publish_crop();
        let corner = (origin.0 + crop.get_x0(), origin.1 + crop.get_y0());
        ui.press(corner.0, corner.1);
        // This preview starts in preparation, but is not yet committed.
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(corner.0 + 40.0, corner.1 + 40.0),
        });
        assert_ne!(ui.editor.edits.borrow().document(), &accepted);
        gate.store(true, std::sync::atomic::Ordering::Release);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(corner.0 + 80.0, corner.1 + 80.0),
        });
        ui.release(corner.0 + 80.0, corner.1 + 80.0);
        assert_eq!(ui.editor.edits.borrow().document(), &accepted);
        assert!(!crop.get_changed());
        // Simulate a metadata-only import finishing, without reloading
        // Develop. Neither Done nor navigation may resurrect the drag.
        gate.store(false, std::sync::atomic::Ordering::Release);
        if navigate {
            ui.open(&other);
            ui.open(&source);
        } else {
            crop.invoke_done();
        }
        assert_eq!(ui.editor.edits.borrow().document(), &accepted);
    }
    // A worker can take SQLite's lock after the gate check. A refused
    // commit must also discard the session and its guides.
    ui.key('r');
    assert!(crop.get_active());
    crop.invoke_straighten_changed(7.0);
    assert_ne!(ui.editor.edits.borrow().document(), &accepted);
    let held = HeldWrite::start(&dir.join("catalog.sqlite3"));
    crop.invoke_done();
    assert!(!crop.get_active());
    assert_eq!(ui.editor.edits.borrow().document(), &accepted);
    drop(held);
    ui.open(&other);
    ui.open(&source);
    assert_eq!(ui.editor.edits.borrow().document(), &accepted);
    // With no further pointer input, the write-phase wake must also
    // discard the session before completion can reopen editing.
    ui.key('r');
    crop.invoke_straighten_changed(4.0);
    assert!(crop.get_changed());
    gate.store(true, std::sync::atomic::Ordering::Release);
    app.global::<LightroomState>().invoke_wake();
    assert_eq!(ui.editor.edits.borrow().document(), &accepted);
    assert!(!crop.get_changed());
    gate.store(false, std::sync::atomic::Ordering::Release);
    crop.invoke_done();
    ui.open(&other);
    ui.open(&source);
    assert_eq!(ui.editor.edits.borrow().document(), &accepted);
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(installed);
    drop(library);
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

struct InfoDraftFixture {
    dir: PathBuf,
    source: PathBuf,
    path: PathBuf,
    ui: Harness,
    library: std::rc::Rc<std::cell::RefCell<library::LibraryController>>,
    id: catalog_sqlite::PhotoId,
}

impl InfoDraftFixture {
    fn start(name: &str, filtered: bool) -> Self {
        use super::*;
        let dir = std::env::temp_dir().join(format!("lysarkiv-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("photos")).unwrap();
        let source = dir.join("photos/photo.pef");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef"),
            &source,
        )
        .unwrap();
        let source = std::fs::canonicalize(source).unwrap();
        if filtered {
            // A second photo the search keeps showing, after `photo.pef`.
            std::fs::copy(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../fixtures/raw/canon-eos-5d-iso400.cr2"),
                dir.join("photos/zz-other.cr2"),
            )
            .unwrap();
        }
        let count = if filtered { 2 } else { 1 };
        let path = dir.join("catalog.sqlite3");
        let mut ui = Harness::start(&path);
        let library = test_library(
            &ui,
            library::LibraryPaths {
                catalog: path.clone(),
                cache_dir: dir.join("cache"),
            },
        );
        library
            .borrow_mut()
            .open_folder(source.parent().unwrap())
            .unwrap();
        browse::show_grid(&ui.app, &library);
        wait_for(&mut ui, &library, "indexed photo", |_, library| {
            library.is_idle() && library.photos().len() == count
        });
        if filtered {
            // The search matches the caption the import replaces, so the
            // completion refresh hides the photo and moves the selection to
            // the other one, before the import's undo step is recorded.
            for index in [1, 0] {
                library.borrow_mut().select_index(index);
                library
                    .borrow_mut()
                    .edit_descriptive(photo_metadata::EditField::Caption, "Harbour")
                    .unwrap();
            }
            library.borrow_mut().search("harbour");
        }
        library.borrow_mut().select_index(0);
        let id = library.borrow().selected_id().unwrap().clone();
        Self {
            dir,
            source,
            path,
            ui,
            library,
            id,
        }
    }

    /// Imports a caption (and, with `collections`, one collection) on
    /// another connection, as the worker does, and hands the outcome to
    /// the Library.
    fn import(&self, collections: bool) {
        self.import_with(collections, false);
    }

    /// As [`Self::import`]; with `rate_and_add`, the import also rates the
    /// photo and adds a new one, so the Library reloads its source.
    fn import_with(&self, collections: bool, rate_and_add: bool) {
        use catalog_sqlite::{
            ImportDecision, ImportState, LightroomImage, LightroomImport, LightroomPhoto,
            LightroomTree, TreeCollection,
        };
        let tree = LightroomTree {
            keywords: Vec::new(),
            collections: if collections {
                vec![TreeCollection {
                    parent: None,
                    name: "Trip".into(),
                    item: "1".into(),
                    set: false,
                    rules: None,
                }]
            } else {
                Vec::new()
            },
        };
        let mut photos = vec![LightroomPhoto {
            path: self.source.clone(),
            image: LightroomImage::default(),
            collections: if collections { vec![0] } else { Vec::new() },
            copies: Vec::new(),
        }];
        if rate_and_add {
            let added = self.dir.join("added/added.cr2");
            std::fs::create_dir_all(added.parent().unwrap()).unwrap();
            std::fs::copy(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../fixtures/raw/canon-eos-5d-iso400.cr2"),
                &added,
            )
            .unwrap();
            photos.push(LightroomPhoto {
                path: std::fs::canonicalize(added).unwrap(),
                image: LightroomImage::default(),
                collections: Vec::new(),
                copies: Vec::new(),
            });
        }
        let outcome = catalog_sqlite::Library::open(&self.path)
            .unwrap()
            .import_lightroom(
                &LightroomImport {
                    catalog_path: self.dir.join("source.lrcat"),
                    policy: "fill-empty".into(),
                    summary_json: "{}".into(),
                    ..Default::default()
                },
                &tree,
                &photos,
                |_, current| {
                    let mut edits = current.edits.clone();
                    edits.caption = Some("Imported caption".into());
                    let mut culling = current.culling;
                    if rate_and_add {
                        culling.rating = 3;
                        culling.reviewed = true;
                    }
                    ImportDecision {
                        state: ImportState { culling, edits },
                        ..Default::default()
                    }
                },
            )
            .unwrap();
        self.library
            .borrow_mut()
            .lightroom_imported(&outcome)
            .unwrap();
    }

    /// The photo's title and caption, as the Library, the Info panel and a
    /// reopened catalog show them.
    fn values(&mut self) -> (Option<String>, Option<String>) {
        use super::*;
        use photo_metadata::EditField;
        let reopened = catalog_sqlite::Library::open(&self.path)
            .unwrap()
            .photo(&self.id)
            .unwrap()
            .unwrap()
            .effective_descriptive()
            .cloned()
            .unwrap_or_default();
        // A photo no longer in the source is checked in the catalog only.
        let shown = self.library.borrow().photo(&self.id).map_or_else(
            || reopened.clone(),
            |photo| photo.effective_descriptive().cloned().unwrap_or_default(),
        );
        assert_eq!(reopened, shown);
        if self.library.borrow().selected_id() == Some(&self.id) {
            for field in [EditField::Title, EditField::Caption] {
                let value = self
                    .ui
                    .app
                    .global::<InfoState>()
                    .get_fields()
                    .iter()
                    .find(|item| item.id == field.id())
                    .unwrap()
                    .value
                    .to_string();
                assert_eq!(value, field.text(&shown));
            }
        }
        (shown.title, shown.caption)
    }

    fn undo(&self) -> String {
        self.library.borrow_mut().undo().unwrap().unwrap().label
    }

    fn finish(self) {
        self.library.borrow_mut().shutdown();
        drop(self.library);
        drop(self.ui);
        std::fs::remove_dir_all(self.dir).unwrap();
    }
}

fn info_draft_survives_completion(filtered: bool) {
    use photo_metadata::EditField;
    let name = if filtered {
        "lightroom-info-draft-filtered"
    } else {
        "lightroom-info-draft"
    };
    let mut fixture = InfoDraftFixture::start(name, filtered);
    fixture
        .library
        .borrow_mut()
        .stage_descriptive(EditField::Title, "My pending title")
        .unwrap();
    fixture.import(filtered);
    if filtered {
        let moved = fixture.library.borrow().selected_id().cloned();
        assert!(moved.is_some_and(|other| other != fixture.id));
        // Show the hidden photo again to read its Info fields.
        fixture.library.borrow_mut().search("");
        fixture.library.borrow_mut().select_index(0);
        assert_eq!(fixture.library.borrow().selected_id(), Some(&fixture.id));
    }
    let both = (
        Some("My pending title".into()),
        Some("Imported caption".into()),
    );
    assert_eq!(fixture.values(), both);
    // Undo goes in write order: the draft was saved after the import.
    assert!(fixture.undo().contains("Title"));
    assert_eq!(fixture.values(), (None, Some("Imported caption".into())));
    assert!(fixture.undo().contains("Lightroom"));
    let earlier = filtered.then(|| "Harbour".to_owned());
    assert_eq!(fixture.values(), (None, earlier));
    fixture.library.borrow_mut().redo().unwrap();
    assert_eq!(fixture.values(), (None, Some("Imported caption".into())));
    fixture.library.borrow_mut().redo().unwrap();
    assert_eq!(fixture.values(), both);
    fixture.finish();
}

#[test]
fn lightroom_completion_merges_an_info_draft_after_the_import_in_undo_order() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    info_draft_survives_completion(false);
}

#[test]
fn lightroom_completion_holds_an_info_draft_through_filter_and_collection_refreshes() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef", "canon-eos-5d-iso400.cr2"]);
    info_draft_survives_completion(true);
}

#[test]
fn lightroom_completion_saves_an_info_draft_for_a_photo_the_refresh_takes_out_of_the_source() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef", "canon-eos-5d-iso400.cr2"]);
    use catalog_sqlite::{CollectionRule, CollectionRules, RuleField, RuleOp};
    use photo_metadata::EditField;
    let mut fixture = InfoDraftFixture::start("lightroom-info-smart", false);
    let (unrated, _) = fixture
        .library
        .borrow_mut()
        .create_smart_collection(
            "Unrated",
            None,
            &CollectionRules::one(CollectionRule::new(RuleField::Rating, RuleOp::Eq, json!(0))),
        )
        .unwrap();
    fixture
        .library
        .borrow_mut()
        .show_source(library::Source::Collection(unrated))
        .unwrap();
    assert_eq!(fixture.library.borrow().photos().len(), 1);
    fixture.library.borrow_mut().select_index(0);
    assert_eq!(fixture.library.borrow().selected_id(), Some(&fixture.id));
    fixture
        .library
        .borrow_mut()
        .stage_descriptive(EditField::Title, "My pending title")
        .unwrap();
    // The import rates the photo and adds another: the source is read
    // again, without the photo the title was typed for.
    fixture.import_with(false, true);
    assert!(fixture.library.borrow().photo(&fixture.id).is_none());
    let both = (
        Some("My pending title".into()),
        Some("Imported caption".into()),
    );
    assert_eq!(fixture.values(), both);
    assert!(fixture.undo().contains("Title"));
    assert_eq!(fixture.values(), (None, Some("Imported caption".into())));
    assert!(fixture.undo().contains("Lightroom"));
    assert_eq!(fixture.values(), (None, None));
    fixture.library.borrow_mut().redo().unwrap();
    fixture.library.borrow_mut().redo().unwrap();
    assert_eq!(fixture.values(), both);
    fixture.finish();
}

#[test]
fn switching_source_with_an_info_draft_still_drops_it_without_an_import() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use catalog_sqlite::{CollectionRule, CollectionRules, RuleField, RuleOp};
    use photo_metadata::EditField;
    let mut fixture = InfoDraftFixture::start("info-draft-source-switch", false);
    fixture
        .library
        .borrow_mut()
        .stage_descriptive(EditField::Title, "Typed before switching")
        .unwrap();
    // No import runs: the draft's photo is not in the new source, and the
    // draft is dropped as before, not saved through the catalog.
    let (rated, _) = fixture
        .library
        .borrow_mut()
        .create_smart_collection(
            "Rated",
            None,
            &CollectionRules::one(CollectionRule::new(
                RuleField::Rating,
                RuleOp::Gte,
                json!(1),
            )),
        )
        .unwrap();
    fixture
        .library
        .borrow_mut()
        .show_source(library::Source::Collection(rated))
        .unwrap();
    assert!(fixture.library.borrow().photo(&fixture.id).is_none());
    assert_eq!(fixture.values(), (None, None));
    assert!(!fixture.undo().contains("Title"));
    fixture.finish();
}

#[test]
fn lightroom_completion_does_not_retry_a_refused_info_save() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use photo_metadata::EditField;
    let mut fixture = InfoDraftFixture::start("lightroom-info-refused", false);
    {
        let _held = HeldWrite::start(&fixture.path);
        fixture
            .library
            .borrow_mut()
            .stage_descriptive(EditField::Title, "Refused title")
            .unwrap();
        // Return while the import writes: refused at once, and dropped.
        assert!(fixture.library.borrow_mut().commit_descriptive().is_err());
    }
    fixture.import(false);
    assert_eq!(fixture.values(), (None, Some("Imported caption".into())));
    assert!(fixture.undo().contains("Lightroom"));
    assert_eq!(fixture.values(), (None, None));
    assert!(fixture.library.borrow_mut().undo().unwrap().is_none());
    fixture.finish();
}

fn click(ui: &mut Harness, id: &str) {
    ui.render();
    let point = widgets::find(&ui.app, id)
        .unwrap_or_else(|error| panic!("{id}: {error}"))
        .point(0.5, 0.5);
    ui.click(point.x, point.y);
}

fn imports(catalog: &Path) -> usize {
    catalog_sqlite::Library::open(catalog)
        .unwrap()
        .lightroom_imports()
        .unwrap()
        .len()
}

#[test]
fn lightroom_write_pause_refuses_direct_develop_callbacks_and_keeps_browsing() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let dir = std::env::temp_dir().join(format!(
        "lysarkiv-background-edit-ui-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    let other = dir.join("other.pef");
    std::fs::write(&other, b"raw").unwrap();
    let mut ui = Harness::new(&dir.join("catalog.sqlite3"), &source);
    let exposure = develop_settings::ControlId::EXPOSURE.as_str();
    ui.app.invoke_control_changed(exposure.into(), 0.5);
    ui.app.invoke_control_released(exposure.into());
    let accepted = ui.editor.edits.borrow().document().clone();
    assert!(ui.editor.commands.is_enabled("develop.set"));
    ui.app.invoke_control_changed(exposure.into(), 1.0);
    let gate = ui.editor.commands.catalog_writing();
    gate.store(true, std::sync::atomic::Ordering::Release);
    ui.app.global::<LightroomState>().set_edits_paused(true);
    assert!(!ui.editor.commands.is_enabled("develop.set"));
    assert!(!ui.editor.commands.is_enabled("edit.undo"));
    assert!(ui.editor.commands.is_enabled("view.zoom"));
    ui.app.invoke_control_released(exposure.into());
    ui.app.invoke_control_changed(exposure.into(), 2.0);
    ui.app.invoke_control_released(exposure.into());
    assert_eq!(ui.editor.edits.borrow().document(), &accepted);
    assert!(
        ui.editor
            .edits
            .borrow()
            .warning()
            .unwrap()
            .contains("not applied")
    );
    ui.open(&other);
    ui.open(&source);
    assert_eq!(ui.editor.edits.borrow().document(), &accepted);
    // The replacement controller has the same gate.
    ui.app.invoke_control_changed(exposure.into(), 3.0);
    ui.app.invoke_control_released(exposure.into());
    assert_eq!(ui.editor.edits.borrow().document(), &accepted);
    gate.store(false, std::sync::atomic::Ordering::Release);
    ui.app.global::<LightroomState>().set_edits_paused(false);
    assert!(ui.editor.commands.is_enabled("develop.set"));
    ui.render();
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn lightroom_import_runs_in_the_background_and_asks_before_quit_or_switch() {
    let dir: PathBuf = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("lysarkiv364-background-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let fixture = synthetic::create_import_progress(&dir.join("source"), 50_000).unwrap();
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
    let commands = std::rc::Rc::clone(&ui.editor.commands);
    let app = ui.app.clone_strong();
    let state = app.global::<LightroomState>();
    let lightroom = &installed.lightroom;
    let start = |ui: &mut Harness| {
        commands
            .execute("lightroom.open", &json!({ "path": fixture.catalog }))
            .unwrap();
        lightroom.borrow_mut().wait();
        assert!(state.get_has_report(), "{}", state.get_problem());
        lightroom.borrow_mut().start_import();
        assert!(state.get_importing() && state.get_dialog_open());
        ui.render();
        assert_eq!(
            widgets::find(&ui.app, "lightroom.close")
                .unwrap()
                .label
                .as_deref(),
            Some("Continue in background")
        );
        // Continue in background leaves it running, in the status bar.
        click(ui, "lightroom.close");
        assert!(!state.get_dialog_open() && state.get_importing());
        assert!(state.get_background() && state.get_status_visible());
    };

    // Quit: Keep Importing stays; Cancel Import and Quit rolls back first.
    start(&mut ui);
    assert!(
        state.get_status_label().starts_with("Importing from ") || state.get_edits_paused(),
        "{}",
        state.get_status_label()
    );
    ui.render();
    assert!(widgets::find(&app, "lightroom.status").is_ok());
    assert_eq!(
        widgets::find(&app, "lightroom.status.show")
            .unwrap()
            .label
            .as_deref(),
        Some("Show Lightroom import progress")
    );
    assert!(widgets::find(&app, "lightroom.status.progress").is_ok());
    assert!(widgets::find(&app, "lightroom.progress").is_err());
    assert!(!commands.is_enabled("lightroom.open"), "one at a time");
    assert!(commands.is_enabled("lightroom.show") && commands.is_enabled("lightroom.stop"));
    // Show reopens the same progress; closing again hides it.
    click(&mut ui, "lightroom.status.show");
    assert!(state.get_dialog_open() && !state.get_background() && !state.get_status_visible());
    commands.execute("lightroom.cancel", &json!({})).unwrap();
    assert!(state.get_background() && state.get_importing());
    commands.execute("app.quit", &json!({})).unwrap();
    assert_eq!(state.get_confirm(), "quit");
    click(&mut ui, "lightroom.confirm.keep");
    assert_eq!(state.get_confirm(), "");
    assert!(state.get_importing() && !state.get_quit_requested());
    commands.execute("app.quit", &json!({})).unwrap();
    click(&mut ui, "lightroom.confirm.cancel");
    assert!(!state.get_cancellable() && !state.get_quit_requested());
    lightroom.borrow_mut().wait();
    state.invoke_wake();
    assert!(state.get_quit_requested(), "quits once rolled back");
    assert_eq!(
        state.get_status_problem(),
        "Import cancelled; nothing was changed."
    );
    assert!(state.get_status_visible() && !state.get_background());
    assert_eq!(imports(&catalog), 0);
    click(&mut ui, "lightroom.status.dismiss");
    assert!(!state.get_status_visible());
    state.set_quit_requested(false);

    // Cancel Import in the status bar, then one left to finish: its
    // photos appear when it commits, as one undo step.
    start(&mut ui);
    click(&mut ui, "lightroom.status.cancel");
    lightroom.borrow_mut().wait();
    state.invoke_wake();
    assert_eq!(imports(&catalog), 0);
    commands.execute("lightroom.dismiss", &json!({})).unwrap();
    assert!(commands.is_enabled("library.folder.add"));
    start(&mut ui);
    let writing = commands.catalog_writing();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !writing.load(std::sync::atomic::Ordering::Acquire) {
        assert!(Instant::now() < deadline, "the import starts writing");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!commands.is_enabled("library.folder.add"));
    assert!(commands.is_enabled("lightroom.show"));
    assert!(commands.is_enabled("lightroom.stop"));
    state.invoke_wake();
    assert!(state.get_edits_paused());
    assert!(
        state
            .get_status_label()
            .starts_with(catalog_sqlite::LONG_WRITE_BUSY)
    );
    assert!(!state.get_progress_count().is_empty());
    click(&mut ui, "lightroom.status.show");
    assert!(state.get_dialog_open() && state.get_edits_paused());
    assert!(widgets::find(&app, "lightroom.edits-paused").is_ok());
    click(&mut ui, "lightroom.close");
    assert!(state.get_background());
    commands.execute("app.quit", &json!({})).unwrap();
    let started = Instant::now();
    while lightroom.borrow().import_running() {
        assert!(started.elapsed() < Duration::from_secs(120), "import ends");
        state.invoke_wake();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!state.get_status_visible() && !state.get_importing());
    assert!(!state.get_dialog_open(), "a finished import stays closed");
    assert!(!state.get_quit_requested());
    assert_eq!(
        state.get_confirm(),
        "quit",
        "completion still waits for the user's choice"
    );
    commands
        .execute("lightroom.confirm", &json!({ "answer": "keep" }))
        .unwrap();
    assert!(!state.get_quit_requested());
    assert_eq!(imports(&catalog), 1);
    assert!(!state.get_edits_paused());
    assert!(commands.is_enabled("library.folder.add"));

    // Switching catalogs asks too, and switches once rolled back.
    start(&mut ui);
    let other = dir.join("Other.lysarkiv");
    commands
        .execute("catalog.new", &json!({ "path": other }))
        .unwrap();
    assert_eq!(state.get_confirm(), "switch");
    assert_eq!(catalogs::inspect(&ui.app)["switching"], false);
    commands
        .execute("lightroom.confirm", &json!({ "answer": "cancel" }))
        .unwrap();
    lightroom.borrow_mut().wait();
    state.invoke_wake();
    assert_eq!(imports(&catalog), 1, "the cancelled import changed nothing");
    assert_eq!(
        catalogs::inspect(&ui.app)["pending"],
        other.to_str().unwrap()
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while !installed.catalogs.restarting() {
        assert!(Instant::now() < deadline, "the switch settles");
        ui.wait(40);
        ui.render();
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(
        installed
            .catalogs
            .exec_target()
            .expect("a settled switch restarts"),
    );
    drop(when_released(|| catalogs::prepare(&other, false)));
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(installed);
    drop(library);
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

/// #371: a Dock Quit or logout request waits for Cancel import? and gets
/// exactly one answer: no on Keep Importing, yes once the import has rolled
/// back or finished. Requests arriving meanwhile join the first.
#[test]
fn native_quit_requests_wait_for_cancel_import_and_get_one_answer_each() {
    let dir: PathBuf = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("lysarkiv371-native-quit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let fixture = synthetic::create_import_progress(&dir.join("source"), 50_000).unwrap();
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
    let commands = std::rc::Rc::clone(&ui.editor.commands);
    let app = ui.app.clone_strong();
    let state = app.global::<LightroomState>();
    let lightroom = &installed.lightroom;
    let answers = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    // What the Apple Event handler does: hold the request, then app.quit.
    let request = |n: u8| {
        let answers = std::rc::Rc::clone(&answers);
        crate::quit_event::receive(Box::new(move |quit| answers.borrow_mut().push((n, quit))))
    };
    let start = || {
        commands
            .execute("lightroom.open", &json!({ "path": fixture.catalog }))
            .unwrap();
        lightroom.borrow_mut().wait();
        lightroom.borrow_mut().start_import();
        commands.execute("lightroom.cancel", &json!({})).unwrap();
        assert!(state.get_background() && state.get_importing());
    };

    // No import: quits at once.
    assert!(request(0));
    commands.execute("app.quit", &json!({})).unwrap();
    assert_eq!(*answers.borrow(), [(0, true)]);
    assert!(state.get_quit_requested());
    state.set_quit_requested(false);

    // Two requests during an import; Keep Importing refuses both, once.
    start();
    assert!(request(1));
    assert!(!request(2), "joins the waiting request");
    commands.execute("app.quit", &json!({})).unwrap();
    assert_eq!(state.get_confirm(), "quit");
    assert_eq!(answers.borrow().len(), 1, "waits for the answer");
    click(&mut ui, "lightroom.confirm.keep");
    assert_eq!(answers.borrow()[1..], [(1, false), (2, false)]);
    assert!(state.get_importing() && !state.get_quit_requested());

    // Asked again, Cancel Import: answered only after the rollback.
    assert!(request(3));
    commands.execute("app.quit", &json!({})).unwrap();
    click(&mut ui, "lightroom.confirm.cancel");
    assert_eq!(answers.borrow().len(), 3, "rollback first");
    lightroom.borrow_mut().wait();
    state.invoke_wake();
    assert_eq!(answers.borrow().last(), Some(&(3, true)));
    assert!(state.get_quit_requested());
    assert_eq!(imports(&catalog), 0);
    commands.execute("lightroom.dismiss", &json!({})).unwrap();
    state.set_quit_requested(false);

    // It finishes while asking: still waits, then quits on Cancel Import.
    start();
    assert!(request(4));
    commands.execute("app.quit", &json!({})).unwrap();
    let started = Instant::now();
    while lightroom.borrow().import_running() {
        assert!(started.elapsed() < Duration::from_secs(120), "import ends");
        state.invoke_wake();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(state.get_confirm(), "quit");
    assert_eq!(answers.borrow().len(), 4, "waits for the user's choice");
    commands
        .execute("lightroom.confirm", &json!({ "answer": "cancel" }))
        .unwrap();
    assert_eq!(answers.borrow().last(), Some(&(4, true)));
    assert!(state.get_quit_requested());
    assert_eq!(imports(&catalog), 1);
    assert_eq!(crate::quit_event::waiting(), 0);
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(installed);
    drop(library);
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

/// #371 review: a catalog switch asked while a Dock Quit or logout waits
/// (at the prompt, during or after the rollback, or after the import
/// finished) is refused, and a quit request arriving during Cancel Import
/// and Switch wins over the switch. Each request gets one answer and later
/// ones still work.
#[test]
fn a_catalog_switch_never_strands_a_waiting_native_quit_request() {
    let dir: PathBuf = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("lysarkiv371-quit-switch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let fixture = synthetic::create_import_progress(&dir.join("source"), 50_000).unwrap();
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
    let commands = std::rc::Rc::clone(&ui.editor.commands);
    let app = ui.app.clone_strong();
    let state = app.global::<LightroomState>();
    let lightroom = &installed.lightroom;
    let answers = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let request = |n: u8| {
        let answers = std::rc::Rc::clone(&answers);
        crate::quit_event::receive(Box::new(move |quit| answers.borrow_mut().push((n, quit))))
    };
    let switch = |name: &str| {
        commands
            .execute("catalog.new", &json!({ "path": dir.join(name) }))
            .unwrap();
    };
    let unswitched = |ui: &Harness| {
        let catalogs = catalogs::inspect(&ui.app);
        assert_eq!(catalogs["switching"], false);
        assert_eq!(catalogs["pending"], "");
        assert!(!installed.catalogs.restarting());
    };
    let start = || {
        commands
            .execute("lightroom.open", &json!({ "path": fixture.catalog }))
            .unwrap();
        lightroom.borrow_mut().wait();
        lightroom.borrow_mut().start_import();
        commands.execute("lightroom.cancel", &json!({})).unwrap();
        assert!(state.get_background() && state.get_importing());
    };
    start();

    // At the prompt: the switch is refused, Keep Importing answers no.
    assert!(request(1));
    commands.execute("app.quit", &json!({})).unwrap();
    switch("Asked.lysarkiv");
    assert_eq!(state.get_confirm(), "quit", "still asking about quitting");
    unswitched(&ui);
    click(&mut ui, "lightroom.confirm.keep");
    assert_eq!(*answers.borrow(), [(1, false)]);
    assert!(state.get_importing() && !state.get_quit_requested());

    // During the rollback: refused too, and the quit is answered yes.
    assert!(request(2), "a later request is asked about again");
    commands.execute("app.quit", &json!({})).unwrap();
    click(&mut ui, "lightroom.confirm.cancel");
    switch("RollingBack.lysarkiv");
    assert!(state.get_confirm().is_empty());
    assert_eq!(answers.borrow().len(), 1, "rollback first");
    lightroom.borrow_mut().wait();
    // Rolled back, the quit not yet carried out: still refused.
    assert!(!lightroom.borrow().import_running());
    switch("RolledBack.lysarkiv");
    assert_eq!(answers.borrow().len(), 1, "quits on the wake");
    state.invoke_wake();
    assert_eq!(answers.borrow()[1..], [(2, true)]);
    assert!(state.get_quit_requested());
    unswitched(&ui);
    assert_eq!(imports(&catalog), 0);
    for name in [
        "Asked.lysarkiv",
        "RollingBack.lysarkiv",
        "RolledBack.lysarkiv",
    ] {
        assert!(!dir.join(name).exists(), "{name} was not created");
    }
    commands.execute("lightroom.dismiss", &json!({})).unwrap();
    state.set_quit_requested(false);

    // It finishes while asking: the switch is still refused, and Cancel
    // Import then quits with one yes.
    start();
    assert!(request(3));
    commands.execute("app.quit", &json!({})).unwrap();
    let started = Instant::now();
    while lightroom.borrow().import_running() {
        assert!(started.elapsed() < Duration::from_secs(120), "import ends");
        state.invoke_wake();
        std::thread::sleep(Duration::from_millis(5));
    }
    switch("Finished.lysarkiv");
    assert_eq!(state.get_confirm(), "quit", "still asking about quitting");
    assert_eq!(answers.borrow().len(), 2, "waits for the user's choice");
    unswitched(&ui);
    commands
        .execute("lightroom.confirm", &json!({ "answer": "cancel" }))
        .unwrap();
    assert_eq!(answers.borrow()[2..], [(3, true)]);
    assert!(state.get_quit_requested());
    assert_eq!(imports(&catalog), 1);
    unswitched(&ui);
    state.set_quit_requested(false);

    // A quit request arrives during Cancel Import and Switch, before its
    // app.quit runs: the quit wins and gets one yes, the switch is dropped.
    start();
    switch("Switching.lysarkiv");
    assert_eq!(state.get_confirm(), "switch");
    assert!(request(4));
    commands
        .execute("lightroom.confirm", &json!({ "answer": "cancel" }))
        .unwrap();
    lightroom.borrow_mut().wait();
    state.invoke_wake();
    assert_eq!(answers.borrow()[3..], [(4, true)]);
    assert!(state.get_quit_requested());
    unswitched(&ui);
    // The handler's app.quit then runs and answers nothing more.
    commands.execute("app.quit", &json!({})).unwrap();
    assert_eq!(answers.borrow().len(), 4);
    assert_eq!(imports(&catalog), 1, "the cancelled import changed nothing");
    commands.execute("lightroom.dismiss", &json!({})).unwrap();
    state.set_quit_requested(false);

    // Nothing is stranded: the next request quits at once, and a switch
    // asked before its app.quit runs is refused.
    assert!(request(5));
    switch("Waiting.lysarkiv");
    unswitched(&ui);
    assert_eq!(answers.borrow().len(), 4);
    commands.execute("app.quit", &json!({})).unwrap();
    assert_eq!(answers.borrow()[4..], [(5, true)]);
    assert_eq!(crate::quit_event::waiting(), 0);
    for name in [
        "Finished.lysarkiv",
        "Switching.lysarkiv",
        "Waiting.lysarkiv",
    ] {
        assert!(!dir.join(name).exists(), "{name} was not created");
    }
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(installed);
    drop(library);
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}
