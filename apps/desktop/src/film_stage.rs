//! The film stage (#479): installs the film renderer at startup when the
//! app is built with the `film` feature. It finds film data through the
//! film store (#481) the editor uses, so data added in the Film panel
//! renders at once. Without the feature, photos with a film look open and
//! say the film is not available.

use crate::film::store::FilmStore;

#[cfg(feature = "film")]
static STORE: std::sync::RwLock<Option<FilmStore>> = std::sync::RwLock::new(None);

/// Installs the film stage. It finds nothing until [`use_store`] names the
/// film store.
#[cfg(feature = "film")]
pub fn install() {
    use std::sync::{Arc, PoisonError};

    use render_core::film_stage::FilmAdapter;

    let adapter = FilmAdapter::new(|sha256: &str| {
        STORE
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()?
            .resolve(sha256)
    });
    render_core::film_stage::install(Arc::new(adapter));
}

/// Makes the film stage find its data in `store` (a clone shares its
/// index, so packs added or removed later are seen).
#[cfg(feature = "film")]
pub fn use_store(store: &FilmStore) {
    *STORE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(store.clone());
}

/// Without the `film` feature there is no film stage to install.
#[cfg(not(feature = "film"))]
pub fn install() {}

#[cfg(not(feature = "film"))]
pub fn use_store(_: &FilmStore) {}
