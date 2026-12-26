//! Generated Slint components, shared by the app and its headless checks.

// `clippy --all-targets` checks a lib test target even with `test = false`.
// It must not compile a second copy of the generated UI.
#[cfg(not(test))]
slint::include_modules!();

#[cfg(not(test))]
pub mod about {
    include!(concat!(env!("OUT_DIR"), "/about.rs"));
}

/// The generated icon manifest, for checking that only used icons are embedded.
pub const ICONS_SOURCE: &str = include_str!(concat!(env!("OUT_DIR"), "/icons/icons.slint"));

/// The size of the generated UI module: its bytes, and how many `if` and
/// `for` bodies Slint generated (each costs about 15 KB of code however
/// small it is). See the generated-UI size check (#338).
#[derive(Clone, Copy, Debug)]
pub struct GeneratedUi {
    pub bytes: usize,
    pub bodies: usize,
}

pub const GENERATED_UI: GeneratedUi = include!(concat!(env!("OUT_DIR"), "/generated-ui.rs"));
