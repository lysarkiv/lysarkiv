//! Film looks by key (#479). The render parameters are small `Copy`
//! values, so a film look travels to the renderer as a key: a digest of
//! the look's canonical JSON. The film renderer finds the look again here.
//!
//! The registry keeps every look for the life of the process. A key can sit
//! in stored render parameters (an export job, a cached preview) for as long
//! as it likes, so dropping a look would make that render lose its film. A
//! look is about 1 KB, so even 10,000 different Film slider values in one
//! session take about 10 MB.

use std::collections::HashMap;
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::film::FilmLook;

static REGISTRY: Mutex<Option<HashMap<u64, FilmLook>>> = Mutex::new(None);

/// The key of `look`, registered so [`film_look_for_key`] finds it: the
/// first eight bytes of the SHA-256 of its canonical JSON. Equal looks have
/// equal keys; any change to a setting or a data hash is another key.
pub fn film_key(look: &FilmLook) -> u64 {
    let json = serde_json::to_vec(look).expect("a film look serialises");
    let digest = Sha256::digest(&json);
    let key = u64::from_le_bytes(digest[..8].try_into().expect("eight bytes"));
    let mut registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry
        .get_or_insert_with(HashMap::new)
        .entry(key)
        .or_insert_with(|| look.clone());
    key
}

/// The look registered under `key` by [`film_key`]; `None` only for a key
/// this process never made.
pub fn film_look_for_key(key: u64) -> Option<FilmLook> {
    let registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry.as_ref()?.get(&key).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::FilmData;

    fn look(exposure_ev: f32) -> FilmLook {
        FilmLook {
            exposure_ev,
            ..FilmLook::new(
                FilmData::new("a".repeat(64), "Stock"),
                None,
                FilmData::new("b".repeat(64), "Table"),
            )
        }
    }

    #[test]
    fn keys_name_looks() {
        let (a, b) = (film_key(&look(0.0)), film_key(&look(0.5)));
        assert_ne!(a, b);
        assert_eq!(a, film_key(&look(0.0)));
        assert_eq!(film_look_for_key(b), Some(look(0.5)));
        assert_eq!(film_look_for_key(a ^ b ^ 1), None);
    }

    #[test]
    fn camera_diffusion_changes_the_render_key() {
        let off = look(0.0);
        let on = FilmLook {
            diffusion: 50.0,
            ..off.clone()
        };
        assert_ne!(film_key(&off), film_key(&on));
        assert_eq!(film_look_for_key(film_key(&on)), Some(on));
    }

    /// An export job keeps only the key, so a look must still be found
    /// after many newer slider values.
    #[test]
    fn old_keys_stay_known() {
        let first = film_key(&look(-3.0));
        for step in 0..1000 {
            film_key(&look(f32::from(step as u16) * 0.001));
        }
        assert_eq!(film_look_for_key(first), Some(look(-3.0)));
    }
}
