//! Launch context: whether the app runs from a macOS `.app` bundle, where a
//! bundled launch writes its log, and which photo opens without arguments.

use std::path::{Path, PathBuf};

const LOG_DIRECTORY: &str = "Lysarkiv";
const LOG_FILE: &str = "lysarkiv.log";
#[cfg(target_os = "macos")]
const LOG_ROTATE_BYTES: u64 = 8 * 1024 * 1024;

/// Whether the running executable is `<Name>.app/Contents/MacOS/<binary>`.
pub fn running_from_app_bundle() -> bool {
    cfg!(target_os = "macos")
        && std::env::current_exe().is_ok_and(|executable| is_app_bundle_executable(&executable))
}

fn is_app_bundle_executable(executable: &Path) -> bool {
    let mut ancestors = executable.ancestors().skip(1);
    let (Some(macos), Some(contents), Some(bundle)) =
        (ancestors.next(), ancestors.next(), ancestors.next())
    else {
        return false;
    };
    macos.file_name().is_some_and(|name| name == "MacOS")
        && contents.file_name().is_some_and(|name| name == "Contents")
        && bundle
            .extension()
            .is_some_and(|extension| extension == "app")
}

/// The photo opened when no RAW path is given: the reviewed Pentax fixture,
/// but only for a source-checkout run where it still exists. A bundled app
/// must not depend on the checkout it was built from, so it opens empty.
pub fn default_raw_path(in_app_bundle: bool) -> Option<PathBuf> {
    if in_app_bundle {
        return None;
    }
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    fixture.is_file().then_some(fixture)
}

/// `~/Library/Logs/Lysarkiv/lysarkiv.log`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn log_path(home: &Path) -> PathBuf {
    home.join("Library/Logs").join(LOG_DIRECTORY).join(LOG_FILE)
}

/// Sends this process's stdout and stderr to the bundle log, so a Finder
/// launch keeps its warnings, errors and panics. Failure leaves output as is.
pub fn start_bundle_log() {
    #[cfg(target_os = "macos")]
    if let Err(error) = redirect_output_to_log() {
        eprintln!("lysarkiv warning: could not open the log file: {error}");
    }
}

#[cfg(target_os = "macos")]
fn redirect_output_to_log() -> std::io::Result<()> {
    use std::io::Write;
    use std::os::fd::AsRawFd;

    unsafe extern "C" {
        fn dup2(source: std::ffi::c_int, target: std::ffi::c_int) -> std::ffi::c_int;
    }

    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .ok_or_else(|| std::io::Error::other("HOME is not set"))?;
    let path = log_path(Path::new(&home));
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    if std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > LOG_ROTATE_BYTES) {
        std::fs::rename(&path, path.with_extension("log.1"))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    let launched = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    writeln!(
        file,
        "--- launch {} ({}) pid {} unix-time {launched}",
        env!("CARGO_PKG_VERSION"),
        option_env!("LYSARKIV_BUILD_GIT_HASH")
            .or(option_env!("PWL_BUILD_GIT_HASH"))
            .unwrap_or("unknown build"),
        std::process::id(),
    )?;
    std::io::stdout().flush()?;
    for target in [1, 2] {
        // SAFETY: `file` is an open descriptor owned for this whole call, and
        // 1 and 2 are the process's standard streams. `dup2` atomically makes
        // them refer to the log; the duplicates stay open after `file` drops,
        // and Rust's std handles keep writing to descriptors 1 and 2.
        if unsafe { dup2(file.as_raw_fd(), target) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/raw_test_guard.rs"
    ));
    use super::*;

    #[test]
    fn app_bundle_executables_are_recognised_by_their_layout() {
        for (path, expected) in [
            ("/Applications/Lysarkiv.app/Contents/MacOS/lysarkiv", true),
            ("/repo/target/release/lysarkiv", false),
            ("/x.app/Contents/Resources/lysarkiv", false),
            ("/x/Contents/MacOS/lysarkiv", false),
            ("lysarkiv", false),
        ] {
            assert_eq!(
                is_app_bundle_executable(Path::new(path)),
                expected,
                "{path}"
            );
        }
    }

    #[test]
    fn a_bundled_launch_never_falls_back_to_the_checkout_fixture() {
        assert_eq!(default_raw_path(true), None);
    }

    #[test]
    fn a_checkout_launch_falls_back_to_the_checkout_fixture() {
        require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
        let fixture = default_raw_path(false).expect("checkout fixture");
        assert!(fixture.ends_with("fixtures/raw/pentax-k10d-iso100.pef"));
    }

    #[test]
    fn the_log_lives_in_the_user_library_logs_folder() {
        assert_eq!(
            log_path(Path::new("/Users/someone")),
            Path::new("/Users/someone/Library/Logs/Lysarkiv/lysarkiv.log")
        );
    }
}
