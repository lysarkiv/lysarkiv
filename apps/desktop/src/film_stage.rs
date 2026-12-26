//! The film stage (#479): installs the film renderer at startup when the
//! app is built with the `film` feature. Without it, photos with a film
//! look open and say the film is not available.

/// Installs the film stage over the installed film packs.
#[cfg(feature = "film")]
pub fn install() {
    use std::path::PathBuf;
    use std::sync::Arc;

    use render_core::film_stage::{FilmAdapter, folder_resolver};

    // The film store (#481) replaces this folder index with
    // `FilmStore::resolve`.
    let root = std::env::var_os("PHOTO_WORKFLOW_FILM_PACKS")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| develop_settings::presets::user_data_dir().map(|dir| dir.join("film")));
    let adapter = match root {
        Some(root) => FilmAdapter::new(folder_resolver(&root)),
        None => FilmAdapter::new(|_: &str| None),
    };
    render_core::film_stage::install(Arc::new(adapter));
}

/// Without the `film` feature there is no film stage to install.
#[cfg(not(feature = "film"))]
pub fn install() {}
