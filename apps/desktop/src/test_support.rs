//! Test mode for the headless checks: never reach the user's Trash,
//! preferences, browser or Finder.
//!
//! A runtime switch rather than a Cargo feature, so the app binary that
//! `cargo test` builds behaves like the shipped one. The `checks`
//! integration test turns it on as its binary loads; the library's unit
//! tests always run in it.

use std::sync::atomic::{AtomicBool, Ordering};

pub mod picker;

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Turns test mode on for the rest of the process.
pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

/// Whether test mode is on.
pub fn enabled() -> bool {
    cfg!(test) || ENABLED.load(Ordering::Relaxed)
}

/// Takes a catalog lock this test has just released.
///
/// On macOS, `posix_spawn` copies the parent's whole descriptor table into
/// the child before it closes the close-on-exec ones. So when another test
/// thread starts a subprocess just as a lock is dropped, the child keeps
/// that lock for a moment. Retry a "still open" refusal for up to 5 s;
/// any other error, or a lock still held after that, is a real failure.
pub fn when_released<T>(mut attempt: impl FnMut() -> Result<T, String>) -> T {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match attempt() {
            Ok(value) => return value,
            Err(error)
                if error.contains("already open") && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => panic!("the lock was not released: {error}"),
        }
    }
}
