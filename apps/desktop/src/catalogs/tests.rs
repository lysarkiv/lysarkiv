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
            "pwl333-{name}-{}-{}",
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
    let path = dir.0.join("Trip.sqlite3");
    let held = prepare(&path, true).unwrap();
    assert!(
        prepare(&path, false)
            .err()
            .unwrap()
            .contains("already open")
    );
    let before = fs::read(&path).unwrap();
    assert!(prepare(&path, true).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    drop(held);
    drop(when_released(|| prepare(&path, false)));
    assert!(prepare(&dir.0.join("missing.sqlite3"), false).is_err());
    assert!(!dir.0.join("missing.sqlite3").exists());
    let unrelated = dir.0.join("notes.txt");
    fs::write(&unrelated, b"not a catalog").unwrap();
    assert!(prepare(&unrelated, false).is_err());
    assert_eq!(fs::read(&unrelated).unwrap(), b"not a catalog");
}

#[test]
fn a_failed_new_catalog_removes_only_the_file_it_created() {
    let dir = Workspace::new("failed-new");
    let path = dir.0.join("Trip.sqlite3");
    // Another instance holds this name's lock, so New fails after creating it.
    let sidecar = fs::File::create(dir.0.join("Trip.sqlite3.lock")).unwrap();
    sidecar.try_lock().unwrap();
    assert!(prepare(&path, true).err().unwrap().contains("already open"));
    assert!(!path.exists(), "no empty file is left behind");
    drop(sidecar);
    drop(when_released(|| prepare(&path, true)));
    // A failed Open never removes an existing file.
    let held = when_released(|| CatalogLock::acquire(&path));
    assert!(prepare(&path, false).is_err());
    assert!(path.exists());
    drop(held);
}

#[cfg(unix)]
#[test]
fn the_default_catalog_is_recognised_under_any_path() {
    let dir = Workspace::new("default");
    let default = dir.0.join("catalog.sqlite3");
    let other = dir.0.join("Trip.sqlite3");
    fs::write(&default, b"").unwrap();
    fs::write(&other, b"").unwrap();
    let alias = dir.0.join("alias");
    std::os::unix::fs::symlink(&dir.0, &alias).unwrap();
    assert!(is_default(&alias.join("catalog.sqlite3"), Some(&default)));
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
        "preferences=1\noverlay.size=larger\nappearance=warm\n",
    )
    .unwrap();
    let missing = dir.0.join("unplugged.sqlite3");
    Preferences::remember(&missing).unwrap();
    let default = dir.0.join("default.sqlite3");
    let (selected, note) = startup(None, Some(default.clone())).unwrap();
    assert_eq!(selected, default);
    assert!(note.unwrap().contains("unplugged.sqlite3"));
    let explicit = dir.0.join("explicit.sqlite3");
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
        Preferences::remember(&dir.0.join(format!("{index}.sqlite3"))).unwrap();
    }
    let prefs = Preferences::load().unwrap();
    assert_eq!(prefs.recent.len(), 8);
    assert!(prefs.recent[0].ends_with("9.sqlite3"));
    Preferences::change(|prefs| prefs.recent.clear()).unwrap();
    let text = fs::read_to_string(&prefs_path).unwrap();
    assert!(text.contains("overlay.size=larger\nappearance=warm\n"));
    assert!(
        Preferences::load()
            .unwrap()
            .last
            .unwrap()
            .ends_with("9.sqlite3")
    );
    fs::write(
        &prefs_path,
        "preferences=1\npreferences=2\ncatalog.recent=[]\n",
    )
    .unwrap();
    assert!(Preferences::change(|prefs| prefs.recent.clear()).is_err());
    let (_, note) = startup(None, Some(dir.0.join("default.sqlite3"))).unwrap();
    assert!(note.unwrap().contains("Could not read archive preferences"));
}

#[cfg(unix)]
#[test]
fn locks_survive_exec_but_old_and_failed_exec_locks_are_released() {
    let dir = Workspace::new("exec");
    let old = dir.0.join("old.sqlite3");
    let next = dir.0.join("next.sqlite3");
    drop(prepare(&old, true).unwrap());
    drop(prepare(&next, true).unwrap());
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "catalogs::tests::exec_lock_helper",
            "--nocapture",
        ])
        .env("PWL333_EXEC_TEST", &dir.0)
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
    let Some(dir) = std::env::var_os("PWL333_EXEC_TEST").map(PathBuf::from) else {
        return;
    };
    let old = dir.join("old.sqlite3");
    let next = dir.join("next.sqlite3");
    if std::env::var_os("PWL333_EXEC_REPLACED").is_some() {
        let _next_lock = CatalogLock::acquire(&next).unwrap();
        assert!(CatalogLock::acquire(&next).is_err());
        drop(when_released(|| CatalogLock::acquire(&old)));
        assert_eq!(
            std::env::var("PWL333_EXEC_PID").unwrap(),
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
        .env("PWL333_EXEC_REPLACED", "1")
        .env("PWL333_EXEC_PID", std::process::id().to_string());
    let error = next_lock.exec(&mut command);
    drop(old_lock);
    panic!("exec failed: {error}");
}
