use std::path::{Path, PathBuf};

pub const EXTENSION: &str = "lysarkiv";
const DATABASE: &str = "archive.sqlite3";
const LEGACY_DATABASE: &str = "pwl.sqlite3";
pub(super) const FOLDERS: [&str; 4] = [PREVIEWS, THUMBNAILS, LUTS, SETTINGS];
pub(super) const LOCK: &str = "lock";
pub(crate) const PREVIEWS: &str = "previews";
pub(crate) const LUTS: &str = "luts";
const THUMBNAILS: &str = "thumbnails";
const SETTINGS: &str = "settings";

pub fn has_extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(EXTENSION))
}

pub fn validate(path: &Path) -> Result<(), String> {
    if has_extension(path) {
        Ok(())
    } else {
        Err(format!(
            "{} is not a .lysarkiv archive. Older .sqlite3 archives are not supported.",
            path.display()
        ))
    }
}

pub fn database(bundle: &Path) -> PathBuf {
    let current = bundle.join(DATABASE);
    if current
        .symlink_metadata()
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        let legacy = bundle.join(LEGACY_DATABASE);
        if legacy
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_file())
        {
            return legacy;
        }
    }
    current
}

pub fn containing(catalog: &Path) -> Option<&Path> {
    catalog.parent().filter(|parent| {
        has_extension(parent)
            && catalog
                .file_name()
                .is_some_and(|n| n == DATABASE || n == LEGACY_DATABASE)
    })
}

pub fn is_available(bundle: &Path) -> bool {
    has_extension(bundle)
        && database(bundle)
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_file())
}

pub fn default_path() -> Option<PathBuf> {
    let pictures = if let Some(dir) = develop_settings::presets::user_data_dir_override() {
        dir
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("USERPROFILE").filter(|p| !p.is_empty())?).join("Pictures")
    } else {
        PathBuf::from(std::env::var_os("HOME").filter(|p| !p.is_empty())?).join("Pictures")
    };
    Some(pictures.join("Lysarkiv.lysarkiv"))
}

pub(crate) fn setting(catalog: &Path, file: &str) -> PathBuf {
    if let Some(bundle) = containing(catalog) {
        bundle.join(SETTINGS).join(file)
    } else {
        // Standalone database fixtures don't go through the app's archive open path.
        let mut name = catalog.file_name().unwrap_or_default().to_os_string();
        name.push(".");
        name.push(file);
        catalog.with_file_name(name)
    }
}

pub(super) fn ensure_folders(bundle: &Path) -> Result<(), String> {
    for name in FOLDERS {
        let path = bundle.join(name);
        match std::fs::create_dir(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let metadata = path
                    .symlink_metadata()
                    .map_err(|error| format!("Cannot check {}: {error}", path.display()))?;
                if !metadata.is_dir() {
                    return Err(format!(
                        "{} must be a folder inside the archive.",
                        path.display()
                    ));
                }
            }
            Err(error) => return Err(format!("Cannot create {}: {error}", path.display())),
        }
        #[cfg(target_os = "macos")]
        if name == THUMBNAILS
            && let Err(error) = exclude_from_backup(&path)
        {
            eprintln!(
                "archive: could not exclude {} from backup: {error}",
                path.display()
            );
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn exclude_from_backup(path: &Path) -> Result<(), String> {
    use objc2_foundation::{NSNumber, NSString, NSURL, NSURLIsExcludedFromBackupKey};

    let path = path.to_str().ok_or("path is not UTF-8")?;
    let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path), true);
    // SAFETY: NSURLIsExcludedFromBackupKey takes an NSNumber boolean.
    unsafe {
        url.setResourceValue_forKey_error(
            Some(&NSNumber::numberWithBool(true)),
            NSURLIsExcludedFromBackupKey,
        )
    }
    .map_err(|error| error.to_string())
}
