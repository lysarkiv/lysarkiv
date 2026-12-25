//! Film looks by key (#479). The render parameters are small `Copy`
//! values, so a film look travels to the renderer as a key: a digest of
//! the look's canonical JSON. The film renderer finds the look again here.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::film::FilmLook;

/// How many looks the registry keeps: far more than one session edits
/// between renders. A look evicted while still in use is registered again
/// the next time its settings are read.
const CAPACITY: usize = 256;

#[derive(Default)]
struct Registry {
    looks: HashMap<u64, FilmLook>,
    order: VecDeque<u64>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

/// The key of `look`, registered so [`film_look_for_key`] finds it: the
/// first eight bytes of the SHA-256 of its canonical JSON. Equal looks have
/// equal keys; any change to a setting or a data hash is another key.
pub fn film_key(look: &FilmLook) -> u64 {
    let json = serde_json::to_vec(look).expect("a film look serialises");
    let digest = Sha256::digest(&json);
    let key = u64::from_le_bytes(digest[..8].try_into().expect("eight bytes"));
    let mut registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    let registry = registry.get_or_insert_with(Registry::default);
    if registry.looks.insert(key, look.clone()).is_none() {
        registry.order.push_back(key);
        while registry.order.len() > CAPACITY {
            if let Some(old) = registry.order.pop_front() {
                registry.looks.remove(&old);
            }
        }
    }
    key
}

/// The look registered under `key` by [`film_key`], if it is still kept.
pub fn film_look_for_key(key: u64) -> Option<FilmLook> {
    let registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry.as_ref()?.looks.get(&key).cloned()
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
}
