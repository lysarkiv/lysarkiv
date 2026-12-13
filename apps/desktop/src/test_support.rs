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
