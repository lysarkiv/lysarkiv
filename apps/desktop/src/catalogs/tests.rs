use super::*;
use crate::test_support::when_released;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Workspace(PathBuf);
impl Workspace {
    fn new(name: &str) -> Self {
        // Unique per call, so tests and leftovers never share a catalog.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "lysarkiv333-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn create_never_replaces_and_open_refuses_missing_unrelated_or_locked_files() {
    let dir = Workspace::new("safe-open");
    let path = dir.0.join("Trip.lysarkiv");
    let db = bundle::database(&path);
    let held = prepare(&path, true).unwrap();
    assert!(
        prepare(&path, false)
            .err()
            .unwrap()
            .contains("already open")
    );
    let before = fs::read(&db).unwrap();
    assert!(prepare(&path, true).is_err());
    assert_eq!(fs::read(&db).unwrap(), before);
    drop(held);
    drop(when_released(|| prepare(&path, false)));
    let missing = dir.0.join("missing.lysarkiv");
    assert!(prepare(&missing, false).is_err());
    assert!(!missing.exists());
    let unrelated = dir.0.join("notes.lysarkiv");
    fs::write(&unrelated, b"not a catalog").unwrap();
    assert!(prepare(&unrelated, false).is_err());
    assert_eq!(fs::read(&unrelated).unwrap(), b"not a catalog");
    let legacy = dir.0.join("catalog.sqlite3");
    drop(catalog_sqlite::Library::open(&legacy).unwrap());
    let old_bytes = fs::read(&legacy).unwrap();
    assert!(prepare(&legacy, false).is_err());
    assert_eq!(fs::read(legacy).unwrap(), old_bytes);
}

#[test]
fn a_bundle_with_the_old_database_opens_in_place() {
    let dir = Workspace::new("old-database");
    let path = dir.0.join("Trip.lysarkiv");
    fs::create_dir(&path).unwrap();
    let path = path.canonicalize().unwrap();
    let old_db = path.join("pwl.sqlite3");
    let mut catalog = catalog_sqlite::Library::open(&old_db).unwrap();
    let collection = catalog
        .create_collection(catalog_sqlite::CollectionKind::Collection, "Trip", None)
        .unwrap();
    drop(catalog);

    assert!(bundle::is_available(&path));
    let lock = prepare(&path, false).unwrap();
    let database = bundle::database(&lock.path);
    assert_eq!(database, old_db);
    assert!(!path.join("archive.sqlite3").exists());
    let layout = crate::layout::Layout::path_for(&database);
    assert_eq!(layout, path.join("settings/layout"));
    let catalog = catalog_sqlite::Library::open(&database).unwrap();
    assert_eq!(
        catalog.collection(collection.id).unwrap().unwrap().name,
        "Trip"
    );
    drop(catalog);
    drop(lock);

    let current_db = path.join("archive.sqlite3");
    drop(catalog_sqlite::Library::open(&current_db).unwrap());
    assert_eq!(bundle::database(&path), current_db);
    assert!(old_db.is_file());
    fs::remove_file(&current_db).unwrap();
    fs::create_dir(&current_db).unwrap();
    assert!(!bundle::is_available(&path));
    assert!(prepare(&path, false).is_err());
}

#[test]
fn a_failed_lock_does_not_leave_a_bundle_that_blocks_retry() {
    let dir = Workspace::new("failed-lock");
    let path = dir.0.join("Trip.lysarkiv");
    let error = prepare_with_lock(&path, true, |bundle| {
        fs::File::create(bundle.join(bundle::LOCK)).unwrap();
        Err("volume does not support archive locks".into())
    })
    .err()
    .unwrap();
    assert_eq!(error, "volume does not support archive locks");
    assert!(!path.exists());
    drop(prepare(&path, true).unwrap());
}

#[test]
fn a_bundle_moves_with_its_settings_and_recreates_missing_thumbnails() {
    let dir = Workspace::new("move");
    let path = dir.0.join("Trip.lysarkiv");
    drop(prepare(&path, true).unwrap());
    assert!(path.join("lock").is_file());
    assert!(path.join("luts").is_dir());
    let layout = crate::layout::Layout::path_for(&bundle::database(&path));
    fs::write(&layout, "layout").unwrap();
    fs::write(path.join("previews").join("durable-preview"), "preview").unwrap();
    fs::remove_dir(path.join("thumbnails")).unwrap();
    let moved = dir.0.join("Moved.lysarkiv");
    fs::rename(path, &moved).unwrap();
    drop(when_released(|| prepare(&moved, false)));
    assert!(moved.join("thumbnails").is_dir());
    assert_eq!(fs::read(moved.join("settings/layout")).unwrap(), b"layout");
    assert_eq!(
        fs::read(moved.join("previews/durable-preview")).unwrap(),
        b"preview"
    );
    #[cfg(target_os = "macos")]
    for (path, expected) in [
        (&moved, false),
        (&moved.join("previews"), false),
        (&moved.join("thumbnails"), true),
    ] {
        use objc2_foundation::{NSArray, NSNumber, NSString, NSURL, NSURLIsExcludedFromBackupKey};
        let url =
            NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path.to_str().unwrap()), true);
        // SAFETY: Foundation provides an immutable resource-key string.
        let key = unsafe { NSURLIsExcludedFromBackupKey };
        let values = url
            .resourceValuesForKeys_error(&NSArray::from_slice(&[key]))
            .unwrap();
        let excluded = values
            .objectForKey(key)
            .and_then(|value| value.downcast::<NSNumber>().ok())
            .is_some_and(|value| value.boolValue());
        assert_eq!(excluded, expected, "{}", path.display());
    }
}

#[cfg(unix)]
#[test]
fn a_bundle_does_not_use_a_cache_folder_outside_the_archive() {
    let dir = Workspace::new("linked-cache");
    let path = dir.0.join("Trip.lysarkiv");
    drop(prepare(&path, true).unwrap());
    let outside = dir.0.join("outside");
    fs::create_dir(&outside).unwrap();
    let cache = path.join("thumbnails");
    fs::remove_dir(&cache).unwrap();
    std::os::unix::fs::symlink(&outside, &cache).unwrap();
    let error = prepare(&path, false).err().unwrap();
    assert!(
        error.contains("must be a folder inside the archive"),
        "{error}"
    );
    assert!(cache.symlink_metadata().unwrap().is_symlink());
}

#[cfg(unix)]
#[test]
fn the_default_catalog_is_recognised_under_any_path() {
    let dir = Workspace::new("default");
    let default = dir.0.join("Lysarkiv.lysarkiv");
    let other = dir.0.join("Trip.lysarkiv");
    fs::create_dir(&default).unwrap();
    fs::create_dir(&other).unwrap();
    let alias = dir.0.join("alias");
    std::os::unix::fs::symlink(&dir.0, &alias).unwrap();
    assert!(is_default(&alias.join("Lysarkiv.lysarkiv"), Some(&default)));
    assert!(!is_default(&other, Some(&default)));
    assert!(!is_default(&default, None));
}

#[test]
fn launch_fallback_override_and_shared_preferences_do_not_erase_each_other() {
    let dir = Workspace::new("preferences");
    let prefs_path = dir.0.join("preferences");
    crate::preferences::set_test_path(prefs_path.clone());
    fs::write(
        &prefs_path,
        "preferences=1\noverlay.size=larger\nappearance=warm\ncatalog.last=\"old.sqlite3\"\ncatalog.recent=[\"old.sqlite3\"]\n",
    )
    .unwrap();
    let default = dir.0.join("default.lysarkiv");
    assert!(Preferences::load().unwrap().recent.is_empty());
    assert_eq!(
        startup(None, Some(default.clone())).unwrap(),
        (default.clone(), None)
    );
    assert!(startup(Some(dir.0.join("old.sqlite3")), None).is_err());
    let missing = dir.0.join("unplugged.lysarkiv");
    Preferences::remember(&missing).unwrap();
    let (selected, note) = startup(None, Some(default.clone())).unwrap();
    assert_eq!(selected, default);
    assert!(note.unwrap().contains("unplugged.lysarkiv"));
    let explicit = dir.0.join("explicit.lysarkiv");
    assert_eq!(
        startup(Some(explicit.clone()), None).unwrap(),
        (explicit, None)
    );
    Preferences::change(|prefs| prefs.always_default = true).unwrap();
    assert_eq!(
        startup(None, Some(default.clone())).unwrap(),
        (default, None)
    );
    for index in 0..10 {
        Preferences::remember(&dir.0.join(format!("{index}.lysarkiv"))).unwrap();
    }
    let prefs = Preferences::load().unwrap();
    assert_eq!(prefs.recent.len(), 8);
    assert!(prefs.recent[0].ends_with("9.lysarkiv"));
    Preferences::change(|prefs| prefs.recent.clear()).unwrap();
    let text = fs::read_to_string(&prefs_path).unwrap();
    assert!(text.contains("overlay.size=larger\nappearance=warm\n"));
    assert!(
        Preferences::load()
            .unwrap()
            .last
            .unwrap()
            .ends_with("9.lysarkiv")
    );
    fs::write(
        &prefs_path,
        "preferences=1\npreferences=2\ncatalog.recent=[]\n",
    )
    .unwrap();
    assert!(Preferences::change(|prefs| prefs.recent.clear()).is_err());
    let (_, note) = startup(None, Some(dir.0.join("default.lysarkiv"))).unwrap();
    assert!(note.unwrap().contains("Could not read archive preferences"));
}

#[cfg(unix)]
#[test]
fn locks_survive_exec_but_old_and_failed_exec_locks_are_released() {
    let dir = Workspace::new("exec");
    let old = dir.0.join("old.lysarkiv");
    let next = dir.0.join("next.lysarkiv");
    drop(prepare(&old, true).unwrap());
    drop(prepare(&next, true).unwrap());
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "catalogs::tests::exec_lock_helper",
            "--nocapture",
        ])
        .env("LYSARKIV333_EXEC_TEST", &dir.0)
        .status()
        .unwrap();
    assert!(status.success());
    let old_lock = when_released(|| CatalogLock::acquire(&old));
    let next_lock = when_released(|| CatalogLock::acquire(&next));
    let error = next_lock.exec(&mut std::process::Command::new(
        dir.0.join("no-such-executable"),
    ));
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    drop(old_lock);
    drop(next_lock);
    drop(when_released(|| CatalogLock::acquire(&old)));
    drop(when_released(|| CatalogLock::acquire(&next)));
}

#[cfg(unix)]
#[test]
fn exec_lock_helper() {
    let Some(dir) = std::env::var_os("LYSARKIV333_EXEC_TEST").map(PathBuf::from) else {
        return;
    };
    let old = dir.join("old.lysarkiv");
    let next = dir.join("next.lysarkiv");
    if std::env::var_os("LYSARKIV333_EXEC_REPLACED").is_some() {
        let _next_lock = CatalogLock::acquire(&next).unwrap();
        assert!(CatalogLock::acquire(&next).is_err());
        drop(when_released(|| CatalogLock::acquire(&old)));
        assert_eq!(
            std::env::var("LYSARKIV333_EXEC_PID").unwrap(),
            std::process::id().to_string()
        );
        // Simulate process loss: no Rust destructors release the lock.
        std::process::exit(0);
    }
    let old_lock = when_released(|| CatalogLock::acquire(&old));
    let next_lock = when_released(|| CatalogLock::acquire(&next));
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "catalogs::tests::exec_lock_helper",
            "--nocapture",
        ])
        .env("LYSARKIV333_EXEC_REPLACED", "1")
        .env("LYSARKIV333_EXEC_PID", std::process::id().to_string());
    let error = next_lock.exec(&mut command);
    drop(old_lock);
    panic!("exec failed: {error}");
}
