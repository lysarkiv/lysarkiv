//! Keep the pre-rename data together, including catalog sidecars.

#[cfg(target_os = "macos")]
use objc2_foundation::{NSString, NSUserDefaults};
use std::io;
use std::path::{Path, PathBuf};

use develop_settings::presets::{user_data_dir_override, user_data_dirs};

/// Returns a note for the user when old data stayed in the old folder.
#[cfg(target_os = "macos")]
pub fn migrate(bundled: bool) -> io::Result<Option<String>> {
    if user_data_dir_override().is_some() || crate::catalogs::lock::inherited_value().is_some() {
        return Ok(None);
    }
    let mut note = None;
    if let Some((current, legacy)) = user_data_dirs() {
        note = if present(&current)? || !present(&legacy)? {
            if present(&current)? && present(&legacy)? {
                both_folders_note(&current, &legacy)
            } else {
                None
            }
        } else if old_app_running() {
            Some(format!(
                "Photo Workflow Lab is still running, so Lysarkiv is using its data folder {} for now. Quit Photo Workflow Lab and reopen Lysarkiv to move the data to {}.",
                legacy.display(),
                current.display()
            ))
        } else {
            migrate_dir(&legacy, &current, move_unless_open)?
        };
    }
    if bundled {
        migrate_native_preferences(
            &NSUserDefaults::standardUserDefaults(),
            &NSString::from_str(LEGACY_BUNDLE_ID),
            &NSString::from_str("io.github.lysarkiv.lysarkiv"),
        );
    }
    Ok(note)
}

/// Logs on every launch, but tells the user only once that the old folder
/// was left alone; a marker in the new folder records that.
#[cfg(target_os = "macos")]
fn both_folders_note(current: &Path, legacy: &Path) -> Option<String> {
    eprintln!(
        "lysarkiv: using {}; the old data folder {} also exists and was not moved.",
        current.display(),
        legacy.display()
    );
    let marker = current.join(OLD_FOLDER_NOTED);
    if marker.exists() {
        return None;
    }
    if let Err(error) = std::fs::write(&marker, legacy.as_os_str().as_encoded_bytes()) {
        eprintln!("lysarkiv: could not write {}: {error}", marker.display());
    }
    Some(format!(
        "Lysarkiv uses its data folder {}. An older Photo Workflow Lab data folder, {}, also exists and was not moved or merged. Copy any presets, LUTs or settings you still need from it by hand.",
        current.display(),
        legacy.display()
    ))
}

#[cfg(target_os = "macos")]
const OLD_FOLDER_NOTED: &str = "old-data-folder-noted";

#[cfg(target_os = "macos")]
const LEGACY_BUNDLE_ID: &str = "io.github.tkjaer.photo-workflow-lab";

#[cfg(target_os = "macos")]
fn old_app_running() -> bool {
    use objc2_app_kit::NSRunningApplication;
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(
        LEGACY_BUNDLE_ID,
    ))
    .count()
        > 0
}

/// Moves the folder only while no archive in it is open elsewhere: the
/// default archive and every saved recent or last archive inside it.
#[cfg(target_os = "macos")]
fn move_unless_open(legacy: &Path, current: &Path) -> io::Result<()> {
    let mut archives = vec![legacy.join("catalog.sqlite3")];
    if let Ok(text) = crate::catalogs::preferences::read_text(&legacy.join("preferences"))
        && let Ok(saved) = crate::catalogs::preferences::Preferences::parse(&text, |path| path)
    {
        archives.extend(saved.recent);
        archives.extend(saved.last);
    }
    let mut locked = std::collections::HashSet::new();
    let mut locks = Vec::new();
    for archive in archives {
        if !archive.starts_with(legacy) || !archive.is_file() {
            continue;
        }
        if locked.insert(archive.canonicalize()?) {
            locks.push(
                crate::catalogs::lock::CatalogLock::acquire(&archive).map_err(io::Error::other)?,
            );
        }
    }
    rename_exclusive(legacy, current)
}

#[cfg(target_os = "macos")]
fn migrate_dir(
    legacy: &Path,
    current: &Path,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<Option<String>> {
    if present(current)? || !present(legacy)? {
        return Ok(None);
    }
    if let Err(error) = rename(legacy, current)
        && !present(current)?
    {
        if !present(legacy)? {
            return Err(error);
        }
        eprintln!(
            "lysarkiv: could not move {} to {}: {error}. Keeping the old data folder.",
            legacy.display(),
            current.display()
        );
        return Ok(Some(format!(
            "Could not move the data folder {} to {}: {error}. Lysarkiv is using the old folder for now; nothing was moved or deleted.",
            legacy.display(),
            current.display()
        )));
    }
    Ok(None)
}

fn present(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io::Error::new(
            error.kind(),
            format!("Cannot check {}: {error}", path.display()),
        )),
    }
}

#[cfg(target_os = "macos")]
fn rename_exclusive(legacy: &Path, current: &Path) -> io::Result<()> {
    use std::ffi::CString;
    let from = CString::new(legacy.as_os_str().as_encoded_bytes())?;
    let to = CString::new(current.as_os_str().as_encoded_bytes())?;
    // SAFETY: Both pointers refer to live, terminated pathname strings.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "macos")]
fn migrate_native_preferences(defaults: &NSUserDefaults, old: &NSString, new: &NSString) {
    if defaults.persistentDomainForName(new).is_none()
        && let Some(domain) = defaults.persistentDomainForName(old)
    {
        // SAFETY: `domain` came from UserDefaults, so all values are valid
        // preference property-list objects.
        unsafe { defaults.setPersistentDomain_forName(&domain, new) };
        if !defaults.synchronize() {
            eprintln!("lysarkiv: could not save the migrated macOS preferences");
        }
    }
}

pub fn archive_path(path: PathBuf) -> PathBuf {
    if crate::test_support::enabled() || user_data_dir_override().is_some() {
        return path;
    }
    if let Some((current, legacy)) = user_data_dirs() {
        return relocated_archive(path, &legacy, &current);
    }
    path
}

fn relocated_archive(path: PathBuf, legacy: &Path, current: &Path) -> PathBuf {
    if let Ok(relative) = path.strip_prefix(legacy)
        && matches!(present(legacy), Ok(false))
    {
        let moved = current.join(relative);
        if moved.is_file() {
            return moved;
        }
    }
    path
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn macos_preferences_are_copied_without_overwriting_an_existing_domain() {
        use objc2::runtime::AnyObject;
        use objc2_foundation::NSDictionary;

        let temp = tempfile::tempdir().unwrap();
        let suffix = temp.path().file_name().unwrap().to_string_lossy();
        let old = NSString::from_str(&format!("io.github.lysarkiv.test.old.{suffix}"));
        let new = NSString::from_str(&format!("io.github.lysarkiv.test.new.{suffix}"));
        let defaults = NSUserDefaults::standardUserDefaults();
        migrate_native_preferences(&defaults, &old, &new);
        let absent = defaults.persistentDomainForName(&new).is_none();

        let key = NSString::from_str("theme");
        let dark = NSString::from_str("dark");
        let light = NSString::from_str("light");
        let old_values = NSDictionary::<NSString, AnyObject>::from_slices(&[&*key], &[&dark]);
        let new_values = NSDictionary::<NSString, AnyObject>::from_slices(&[&*key], &[&light]);
        // SAFETY: Both dictionaries contain only preference property-list strings.
        unsafe { defaults.setPersistentDomain_forName(&old_values, &old) };
        migrate_native_preferences(&defaults, &old, &new);
        let copied = defaults.persistentDomainForName(&new);
        // SAFETY: The values have the same property-list types as above.
        unsafe { defaults.setPersistentDomain_forName(&new_values, &new) };
        migrate_native_preferences(&defaults, &old, &new);
        let preserved = defaults.persistentDomainForName(&new);
        let source = defaults.persistentDomainForName(&old);
        defaults.removePersistentDomainForName(&old);
        defaults.removePersistentDomainForName(&new);

        assert!(absent);
        assert!(copied.is_some_and(|values| values.isEqualToDictionary(&old_values)));
        assert!(preserved.is_some_and(|values| values.isEqualToDictionary(&new_values)));
        assert!(source.is_some_and(|values| values.isEqualToDictionary(&old_values)));
    }

    #[test]
    fn migration_moves_the_whole_data_folder_and_archive_preferences() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("Photo Workflow Lab");
        let new = temp.path().join("Lysarkiv");
        let archive = old.join("archives/Work.sqlite3");
        let external = temp.path().join("external.sqlite3");
        for path in [
            "archives/Work.sqlite3",
            "archives/Work.sqlite3.session",
            "Presets/My Looks/Warm.json",
            "LUTs/Warm.cube",
            "Film/starter/pack.toml",
        ] {
            let file = old.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, path).unwrap();
        }
        fs::write(
            old.join("preferences"),
            format!(
                "preferences=1\nappearance=dark\ncatalog.last={}\ncatalog.recent={}\n",
                serde_json::to_string(&archive).unwrap(),
                serde_json::to_string(&[&archive, &external]).unwrap(),
            ),
        )
        .unwrap();

        migrate_dir(&old, &new, rename_exclusive).unwrap();

        assert!(!old.exists());
        for path in [
            "archives/Work.sqlite3.session",
            "Presets/My Looks/Warm.json",
            "LUTs/Warm.cube",
            "Film/starter/pack.toml",
        ] {
            assert_eq!(fs::read_to_string(new.join(path)).unwrap(), path);
        }
        let preferences =
            crate::catalogs::preferences::read_text(&new.join("preferences")).unwrap();
        assert!(preferences.contains("appearance=dark"));
        let catalog = crate::catalogs::preferences::Preferences::parse(&preferences, |path| {
            relocated_archive(path, &old, &new)
        })
        .unwrap();
        let moved_archive = new.join("archives/Work.sqlite3");
        assert_eq!(catalog.last.as_ref(), Some(&moved_archive));
        assert_eq!(catalog.recent, [moved_archive, external]);
    }

    #[test]
    fn migration_leaves_existing_destination_and_legacy_data_alone() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        assert!(!new.exists());
        migrate_dir(&old, &new, |_, _| panic!("nothing to move")).unwrap();
        assert!(!new.exists());
        fs::create_dir(&new).unwrap();
        migrate_dir(&old, &new, |_, _| panic!("nothing to move")).unwrap();
        fs::create_dir(&old).unwrap();
        fs::write(old.join("catalog.sqlite3"), b"old").unwrap();
        fs::write(new.join("catalog.sqlite3"), b"new").unwrap();
        migrate_dir(&old, &new, |_, _| panic!("new data already exists")).unwrap();
        assert_eq!(fs::read(new.join("catalog.sqlite3")).unwrap(), b"new");
        let archive = old.join("catalog.sqlite3");
        assert_eq!(relocated_archive(archive.clone(), &old, &new), archive);
        assert_eq!(fs::read(archive).unwrap(), b"old");
    }

    #[test]
    fn both_folders_are_noted_once_and_left_alone() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        fs::create_dir(&old).unwrap();
        fs::create_dir(&new).unwrap();
        fs::write(old.join("preferences"), b"appearance=dark").unwrap();
        let note = both_folders_note(&new, &old).unwrap();
        assert!(note.contains(&*old.to_string_lossy()));
        assert_eq!(both_folders_note(&new, &old), None);
        assert_eq!(
            fs::read(old.join("preferences")).unwrap(),
            b"appearance=dark"
        );
        assert_eq!(fs::read_dir(&old).unwrap().count(), 1);
    }

    #[test]
    fn migration_failure_leaves_the_archive_in_the_old_folder() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        fs::create_dir(&old).unwrap();
        let archive = old.join("catalog.sqlite3");
        fs::write(&archive, b"old").unwrap();
        let note = migrate_dir(&old, &new, |_, _| {
            Err(io::ErrorKind::PermissionDenied.into())
        })
        .unwrap();
        assert!(note.is_some_and(|note| note.contains("using the old folder")));
        assert!(!new.exists());
        assert_eq!(relocated_archive(archive.clone(), &old, &new), archive);
        assert_eq!(fs::read(archive).unwrap(), b"old");
    }

    #[test]
    fn an_archive_open_elsewhere_keeps_the_data_in_the_old_folder() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        let archive = old.join("archives/Work.sqlite3");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        fs::write(&archive, b"work").unwrap();
        fs::write(old.join("catalog.sqlite3"), b"default").unwrap();
        fs::write(
            old.join("preferences"),
            format!(
                "preferences=1\ncatalog.recent={}\n",
                serde_json::to_string(&[&archive]).unwrap()
            ),
        )
        .unwrap();

        let open_elsewhere = crate::catalogs::lock::CatalogLock::acquire(&archive).unwrap();
        let note = migrate_dir(&old, &new, move_unless_open).unwrap();
        assert!(note.is_some_and(|note| note.contains("using the old folder")));
        assert!(!new.exists());
        assert_eq!(fs::read(&archive).unwrap(), b"work");

        drop(open_elsewhere);
        assert_eq!(migrate_dir(&old, &new, move_unless_open).unwrap(), None);
        assert!(!old.exists());
        assert_eq!(
            fs::read(new.join("archives/Work.sqlite3")).unwrap(),
            b"work"
        );
    }

    #[test]
    fn rename_never_replaces_a_destination_that_appeared_after_the_check() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        fs::create_dir(&old).unwrap();
        migrate_dir(&old, &new, |old, new| {
            fs::create_dir(new)?;
            rename_exclusive(old, new)
        })
        .unwrap();
        assert!(old.is_dir());
        assert!(new.is_dir());
    }
}
