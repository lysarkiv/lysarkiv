//! Keep the pre-rename data together, including catalog sidecars.

#[cfg(target_os = "macos")]
use objc2_foundation::{NSString, NSUserDefaults};
use std::io;
use std::path::{Path, PathBuf};

use develop_settings::presets::{user_data_dir_override, user_data_dirs};

#[cfg(target_os = "macos")]
pub fn migrate(bundled: bool) -> io::Result<()> {
    if user_data_dir_override().is_some() || crate::catalogs::lock::inherited_value().is_some() {
        return Ok(());
    }
    if let Some((current, legacy)) = user_data_dirs() {
        migrate_dir(&legacy, &current, |legacy, current| {
            let default = legacy.join("catalog.sqlite3");
            let _lock = if present(&default)? {
                Some(
                    crate::catalogs::lock::CatalogLock::acquire(&default)
                        .map_err(io::Error::other)?,
                )
            } else {
                None
            };
            rename_exclusive(legacy, current)
        })?;
    }
    if bundled {
        migrate_native_preferences(
            &NSUserDefaults::standardUserDefaults(),
            &NSString::from_str("io.github.tkjaer.photo-workflow-lab"),
            &NSString::from_str("io.github.lysarkiv.lysarkiv"),
        );
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn migrate_dir(
    legacy: &Path,
    current: &Path,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    if present(current)? || !present(legacy)? {
        return Ok(());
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
    }
    Ok(())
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
    fn migration_failure_leaves_the_archive_in_the_old_folder() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        fs::create_dir(&old).unwrap();
        let archive = old.join("catalog.sqlite3");
        fs::write(&archive, b"old").unwrap();
        migrate_dir(&old, &new, |_, _| {
            Err(io::ErrorKind::PermissionDenied.into())
        })
        .unwrap();
        assert!(!new.exists());
        assert_eq!(relocated_archive(archive.clone(), &old, &new), archive);
        assert_eq!(fs::read(archive).unwrap(), b"old");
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
