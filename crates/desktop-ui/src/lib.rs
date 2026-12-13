//! Generated Slint components, shared by the app and its headless checks.

// `clippy --all-targets` checks a lib test target even with `test = false`.
// It must not compile a second copy of the generated UI.
#[cfg(not(test))]
slint::include_modules!();

/// The generated icon manifest, for checking that only used icons are embedded.
pub const ICONS_SOURCE: &str = include_str!(concat!(env!("OUT_DIR"), "/icons/icons.slint"));
