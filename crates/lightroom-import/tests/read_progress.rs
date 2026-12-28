use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use catalog_sqlite::Library;
use lightroom_import::{Catalog, Plan, Policy, ReadError, ReadObserver, synthetic};

#[test]
fn read_progress_is_ordered_and_counted() {
    let dir = std::env::temp_dir().join(format!("lysarkiv335-progress-{}", std::process::id()));
    let fixture = synthetic::create(&dir).unwrap();
    let library = Library::open(&dir.join("library.sqlite3")).unwrap();
    let original = std::fs::read(&fixture.catalog).unwrap();
    let reports = RefCell::new(Vec::new());
    let cancel = AtomicBool::new(false);
    let report = |update| reports.borrow_mut().push(update);
    let observer = ReadObserver::new(&cancel, &report);
    let catalog = Catalog::read_observed(&fixture.catalog, &observer).unwrap();
    let plan = Plan::new_observed(catalog, &library, &observer).unwrap();
    let scan = plan.scan_develop_observed(&observer).unwrap();
    observer.finish();
    assert_eq!(scan.images.len(), 4);
    assert_eq!(plan.report(Policy::default(), false).new_photos, 3);
    assert_eq!(original, std::fs::read(&fixture.catalog).unwrap());
    let reports = reports.borrow();
    let mut previous: Option<&lightroom_import::ReadProgress> = None;
    let mut steps = Vec::new();
    for update in reports.iter() {
        if let Some(before) = previous
            && update.step == before.step
        {
            assert!(update.done >= before.done, "{update:?}");
            assert!(update.elapsed >= before.elapsed);
        }
        if previous.is_none_or(|before| before.step != update.step) {
            steps.push(update.step);
        }
        if let Some(total) = update.total {
            assert!(update.done <= total, "{update:?}");
        }
        previous = Some(update);
    }
    let position = |step| steps.iter().position(|found| *found == step).unwrap();
    assert!(position("Opening the Lightroom catalog") < position("Reading folders and volumes"));
    assert!(
        position("Reading folders and volumes") < position("Reading photos and virtual copies")
    );
    assert!(position("Reading keywords") < position("Reading collections and smart collections"));
    assert!(
        position("Indexing Lightroom's previews") < position("Matching photos to files on disk")
    );
    assert!(
        position("Matching photos to files on disk")
            < position("Checking for photos already in this archive")
    );
    for (index, update) in reports.iter().enumerate() {
        if let Some(total) = update.total
            && reports
                .get(index + 1)
                .is_none_or(|next| next.step != update.step)
        {
            assert_eq!(update.done, total, "{update:?}");
        }
    }
    drop(observer);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cancelling_during_matching_returns_no_partial_plan_and_writes_nothing() {
    let dir = std::env::temp_dir().join(format!("lysarkiv335-cancel-match-{}", std::process::id()));
    let fixture = synthetic::create(&dir).unwrap();
    let library = Library::open(&dir.join("library.sqlite3")).unwrap();
    let source_before = std::fs::read(&fixture.catalog).unwrap();
    let target_before = std::fs::read(dir.join("library.sqlite3")).unwrap();
    let catalog = Catalog::read(&fixture.catalog).unwrap();
    let cancel = AtomicBool::new(false);
    let cancelled_at = RefCell::new(None);
    let report = |update: lightroom_import::ReadProgress| {
        if update.step == "Matching photos to files on disk" {
            if update.done == 0 {
                // Force the next real file checkpoint past the report throttle.
                std::thread::sleep(Duration::from_millis(110));
            } else {
                cancel.store(true, Ordering::Relaxed);
                *cancelled_at.borrow_mut() = Some(Instant::now());
            }
        }
    };
    let observer = ReadObserver::new(&cancel, &report);
    let error = Plan::new_observed(catalog, &library, &observer).unwrap_err();
    assert!(matches!(error, catalog_sqlite::CatalogError::Io(ref error)
        if error.kind() == std::io::ErrorKind::Interrupted));
    assert!(cancelled_at.borrow().unwrap().elapsed() < Duration::from_secs(1));
    assert_eq!(source_before, std::fs::read(&fixture.catalog).unwrap());
    assert_eq!(
        target_before,
        std::fs::read(dir.join("library.sqlite3")).unwrap()
    );
    let connection = rusqlite::Connection::open(dir.join("library.sqlite3")).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT COUNT(*) FROM lightroom_imports", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(observer);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn catalog_preview_and_develop_reads_respect_cancellation() {
    let dir = std::env::temp_dir().join(format!("lysarkiv335-cancel-read-{}", std::process::id()));
    let fixture = synthetic::create(&dir).unwrap();
    for step in [
        "Reading photos and virtual copies",
        "Indexing Lightroom's previews",
    ] {
        let cancel = AtomicBool::new(false);
        let report = |update: lightroom_import::ReadProgress| {
            if update.step == step {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        assert!(matches!(
            Catalog::read_observed(&fixture.catalog, &ReadObserver::new(&cancel, &report)),
            Err(ReadError::Cancelled)
        ));
    }
    let library = Library::open(&dir.join("library.sqlite3")).unwrap();
    let plan = Plan::new(Catalog::read(&fixture.catalog).unwrap(), &library).unwrap();
    let cancel = AtomicBool::new(false);
    let report = |update: lightroom_import::ReadProgress| {
        if update.step == "Reading develop settings" {
            if update.done == 0 {
                std::thread::sleep(Duration::from_millis(110));
            } else {
                cancel.store(true, Ordering::Relaxed);
            }
        }
    };
    assert!(matches!(
        plan.scan_develop_observed(&ReadObserver::new(&cancel, &report)),
        Err(ReadError::Cancelled)
    ));
    assert!(plan.develop.is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn import_reports_preparation_and_writes_and_cancel_rolls_back() {
    use lightroom_import::{DevelopPolicy, ReadProgress};
    for stop in [
        None,
        Some("Reading orientation and develop settings"),
        Some("Writing photos to the archive"),
    ] {
        let dir =
            std::env::temp_dir().join(format!("lysarkiv364-apply-{}-{stop:?}", std::process::id()));
        let fixture = synthetic::create(&dir).unwrap();
        let target = dir.join("library.sqlite3");
        let mut library = Library::open(&target).unwrap();
        let plan = Plan::new(Catalog::read(&fixture.catalog).unwrap(), &library).unwrap();
        let source_before = std::fs::read(&fixture.catalog).unwrap();
        let target_before = std::fs::read(&target).unwrap();
        let count_tables = || {
            let connection = rusqlite::Connection::open(&target).unwrap();
            [
                "photos",
                "versions",
                "lightroom_imports",
                "keywords",
                "collections",
                "photo_sidecar_pending",
            ]
            .map(|table| {
                connection
                    .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .unwrap()
            })
        };
        let tables_before = count_tables();
        let cancel = AtomicBool::new(false);
        let reports = RefCell::new(Vec::new());
        let report = |update: ReadProgress| {
            if Some(update.step) == stop {
                if update.done == 0 {
                    std::thread::sleep(Duration::from_millis(110));
                } else {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            reports.borrow_mut().push(update);
        };
        let observer = ReadObserver::new(&cancel, &report);
        let result = plan.apply_with_observed(
            Policy::FillEmpty,
            false,
            Some(DevelopPolicy::Unedited),
            &mut library,
            &observer,
        );
        observer.finish();
        assert_eq!(source_before, std::fs::read(&fixture.catalog).unwrap());
        if stop.is_some() {
            assert!(
                matches!(result, Err(catalog_sqlite::CatalogError::Io(ref io)) if io.kind() == std::io::ErrorKind::Interrupted)
            );
            assert_eq!(target_before, std::fs::read(&target).unwrap());
            assert_eq!(tables_before, count_tables());
        } else {
            assert_eq!(result.unwrap().outcome.linked.len(), 3);
            let reports = reports.borrow();
            assert!(reports.iter().any(|update| update.step
                == "Reading orientation and develop settings"
                && update.done == 4
                && update.total == Some(4)));
            assert!(
                reports
                    .iter()
                    .any(|update| update.step == "Writing photos to the archive"
                        && update.done == 3
                        && update.total == Some(3))
            );
        }
        drop(observer);
        drop(library);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
