//! The Lightroom reference (#185): Lightroom's own preview of the photo
//! open in Develop, beside our develop, toggled with O (off by default).
//! A background worker with its own catalog connection finds the preview
//! through the photo's Lightroom link, extracts it once from the catalog's
//! Previews.lrdata (opened read only) into our preview cache, and decodes
//! the cached copy; later views read only the cache.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use catalog_sqlite::{Library, LightroomLink, PhotoId};
use library_index::ThumbnailStore;
use lightroom_import::{
    NoReference, REFERENCE_PIPELINE_VERSION, Reference, Source, ensure_reference, preview_status,
    reference_link,
};
use serde_json::{Value, json};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use super::thumbnails::Notify;
use crate::{AppWindow, CompareState, LibraryState, LoupeState, ReferenceState};

/// What the worker found for one photo.
enum Found {
    Shown(Box<Reference>, SharedPixelBuffer<Rgba8Pixel>),
    None(NoReference),
    Failed(String),
}

struct Loaded {
    photo: PhotoId,
    found: Found,
    took: Duration,
}

/// What the pane shows.
enum Current {
    Off,
    Loading(PhotoId),
    Shown {
        photo: PhotoId,
        reference: Box<Reference>,
        image: Image,
        took: Duration,
    },
    None {
        photo: PhotoId,
        reason: NoReference,
    },
    Failed {
        photo: PhotoId,
        error: String,
    },
}

impl Current {
    fn photo(&self) -> Option<&PhotoId> {
        match self {
            Self::Off => None,
            Self::Loading(photo)
            | Self::Shown { photo, .. }
            | Self::None { photo, .. }
            | Self::Failed { photo, .. } => Some(photo),
        }
    }
}

/// A photo's Lightroom reference as the Info panel reports it.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Cached: its size.
    Cached(u32, u32),
    /// None, and why.
    None(NoReference),
}

struct Worker {
    requests: mpsc::Sender<PhotoId>,
    results: mpsc::Receiver<Loaded>,
}

pub struct ReferenceView {
    catalog: Option<PathBuf>,
    store: Option<ThumbnailStore>,
    notify: Notify,
    worker: Option<Worker>,
    shown: bool,
    /// Read it while hidden too: the photo's original is offline and it
    /// has no offline preview, so Lightroom's preview stands in (#227 step
    /// 3).
    fallback: bool,
    /// The photo open in Develop.
    photo: Option<PhotoId>,
    current: Current,
    /// What a lookup found this session, per photo.
    known: HashMap<PhotoId, Status>,
    /// References extracted from Lightroom's files this session, and those
    /// read back from the cache.
    extracted: u32,
    from_cache: u32,
}

impl ReferenceView {
    pub fn new(catalog: Option<PathBuf>, store: Option<ThumbnailStore>, notify: Notify) -> Self {
        Self {
            catalog,
            store,
            notify,
            worker: None,
            shown: false,
            fallback: false,
            photo: None,
            current: Current::Off,
            known: HashMap::new(),
            extracted: 0,
            from_cache: 0,
        }
    }

    pub fn available(&self) -> bool {
        self.catalog.is_some() && self.store.is_some()
    }

    /// Reading the open photo's reference.
    pub fn loading(&self) -> bool {
        matches!(self.current, Current::Loading(_))
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// Shows or hides the reference.
    pub fn set_shown(&mut self, app: &AppWindow, shown: bool) {
        self.shown = shown;
        self.sync(app);
    }

    /// The photo open in Develop changed; with `fallback`, its reference
    /// is read even while hidden.
    pub fn set_photo(&mut self, app: &AppWindow, photo: Option<PhotoId>, fallback: bool) {
        self.photo = photo;
        self.fallback = fallback;
        self.sync(app);
    }

    /// Whether the open photo's reference stands in for it.
    pub fn set_fallback(&mut self, app: &AppWindow, fallback: bool) {
        if self.fallback != fallback {
            self.fallback = fallback;
            self.sync(app);
        }
    }

    /// The open photo's reference, when one stands in for it.
    pub fn fallback_image(&self) -> Option<Image> {
        match &self.current {
            Current::Shown { photo, image, .. }
                if self.fallback && self.photo.as_ref() == Some(photo) =>
            {
                Some(image.clone())
            }
            _ => None,
        }
    }

    /// Requests the open photo's reference when it shows and is not the
    /// one shown, and publishes the state.
    fn sync(&mut self, app: &AppWindow) {
        let wanted = self
            .photo
            .as_ref()
            .filter(|_| (self.shown || self.fallback) && self.available());
        match wanted {
            None => self.current = Current::Off,
            Some(photo) if self.current.photo() == Some(photo) => {}
            Some(photo) => {
                let photo = photo.clone();
                self.request(&photo);
                self.current = Current::Loading(photo);
            }
        }
        self.publish(app);
    }

    fn request(&mut self, photo: &PhotoId) {
        let (Some(catalog), Some(store)) = (&self.catalog, &self.store) else {
            return;
        };
        let worker = self
            .worker
            .get_or_insert_with(|| spawn(catalog.clone(), store.clone(), self.notify.clone()));
        let _ = worker.requests.send(photo.clone());
    }

    /// Applies the worker's results; true when the Info panel's status of
    /// a photo may have changed.
    pub fn drain(&mut self, app: Option<&AppWindow>) -> bool {
        let mut changed = false;
        while let Some(loaded) = self
            .worker
            .as_ref()
            .and_then(|worker| worker.results.try_recv().ok())
        {
            changed = true;
            self.apply(loaded);
        }
        if changed && let Some(app) = app {
            self.publish(app);
        }
        changed
    }

    fn apply(&mut self, loaded: Loaded) {
        let Loaded { photo, found, took } = loaded;
        let current = match found {
            Found::Shown(reference, pixels) => {
                match reference.source {
                    Source::Extracted => self.extracted += 1,
                    Source::Cache => self.from_cache += 1,
                }
                self.known.insert(
                    photo.clone(),
                    Status::Cached(reference.entry.width, reference.entry.height),
                );
                Current::Shown {
                    photo: photo.clone(),
                    reference,
                    image: Image::from_rgba8(pixels),
                    took,
                }
            }
            Found::None(reason) => {
                self.known
                    .insert(photo.clone(), Status::None(reason.clone()));
                Current::None {
                    photo: photo.clone(),
                    reason,
                }
            }
            Found::Failed(error) => Current::Failed {
                photo: photo.clone(),
                error,
            },
        };
        // A result for a photo stepped past is only remembered.
        if (self.shown || self.fallback) && self.photo.as_ref() == Some(&photo) {
            self.current = current;
        }
    }

    fn publish(&self, app: &AppWindow) {
        let state = app.global::<ReferenceState>();
        state.set_shown(self.shown);
        state.set_loading(matches!(self.current, Current::Loading(_)));
        let (image, chip, message) = match &self.current {
            Current::Off | Current::Loading(_) => (None, "Lightroom".to_owned(), String::new()),
            Current::Shown {
                reference, image, ..
            } => (Some(image.clone()), chip(reference), String::new()),
            Current::None { reason, .. } => (
                None,
                "Lightroom".to_owned(),
                format!("No Lightroom reference: {reason}."),
            ),
            Current::Failed { error, .. } => (
                None,
                "Lightroom".to_owned(),
                format!("Could not show the Lightroom reference: {error}."),
            ),
        };
        state.set_has_image(image.is_some());
        state.set_image(image.unwrap_or_default());
        state.set_chip(chip.into());
        state.set_message(message.into());
    }

    /// `photo`'s reference for the Info panel: cached, or why there is
    /// none, looking in Lightroom's previews index (read only, not the
    /// preview itself) once per photo per session.
    pub fn status(
        &mut self,
        library: &Library,
        photo: &PhotoId,
        links: &[LightroomLink],
    ) -> Option<Status> {
        let link = reference_link(links)?;
        if let Ok(Some(entry)) = library.reference(photo)
            && entry.pipeline_version == REFERENCE_PIPELINE_VERSION
        {
            return Some(Status::Cached(entry.width, entry.height));
        }
        if let Some(Status::None(reason)) = self.known.get(photo) {
            return Some(Status::None(reason.clone()));
        }
        let status = match preview_status(&link.catalog_path, link.image.image_id) {
            Ok(()) => return None,
            Err(reason) => Status::None(reason),
        };
        self.known.insert(photo.clone(), status.clone());
        Some(status)
    }

    /// `ui.inspect`'s `reference`.
    pub fn inspect(&self, app: &AppWindow) -> Value {
        let visible = self.shown
            && !app.global::<LibraryState>().get_active()
            && !app.global::<CompareState>().get_active()
            && !app.global::<LoupeState>().get_active();
        let mut report = json!({
            "available": self.available(),
            "shown": self.shown,
            "visible": visible,
            "photo": self.current.photo().map(PhotoId::as_str),
            "status": match self.current {
                Current::Off => "off",
                Current::Loading(_) => "loading",
                Current::Shown { .. } => "shown",
                Current::None { .. } => "none",
                Current::Failed { .. } => "failed",
            },
            "extracted": self.extracted,
            "from_cache": self.from_cache,
        });
        let state = app.global::<ReferenceState>();
        report["chip"] = json!(state.get_chip().as_str());
        report["message"] = json!(state.get_message().as_str());
        match &self.current {
            Current::Shown {
                reference, took, ..
            } => {
                report["source"] = json!(reference.source.id());
                report["width"] = json!(reference.entry.width);
                report["height"] = json!(reference.entry.height);
                report["byte_size"] = json!(reference.entry.byte_size);
                report["level"] = json!(reference.provenance.level);
                report["quality"] = json!(reference.provenance.quality);
                report["color_profile"] = json!(reference.provenance.color_profile);
                report["orientation"] = json!(reference.provenance.orientation);
                report["preview"] = json!(reference.provenance.preview);
                report["catalog"] = json!(file_name(&reference.catalog_path));
                report["extract_ms"] = reference.extract_time.map_or(Value::Null, ms);
                report["load_ms"] = ms(*took);
            }
            Current::None { reason, .. } => report["reason"] = json!(reason.id()),
            Current::Failed { error, .. } => report["error"] = json!(error),
            Current::Off | Current::Loading(_) => {}
        }
        report
    }
}

fn chip(reference: &Reference) -> String {
    match &reference.provenance.quality {
        Some(quality) => format!("Lightroom · {quality} preview"),
        None => "Lightroom preview".to_owned(),
    }
}

fn ms(duration: Duration) -> Value {
    json!((duration.as_secs_f64() * 1000.0 * 100.0).round() / 100.0)
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The worker: the latest request wins; one catalog connection, opened on
/// first use.
fn spawn(catalog: PathBuf, store: ThumbnailStore, notify: Notify) -> Worker {
    let (requests, incoming) = mpsc::channel::<PhotoId>();
    let (outgoing, results) = mpsc::channel();
    thread::Builder::new()
        .name("lightroom-reference".to_owned())
        .spawn(move || {
            let mut library: Option<Library> = None;
            while let Ok(mut photo) = incoming.recv() {
                while let Ok(newer) = incoming.try_recv() {
                    photo = newer;
                }
                let started = Instant::now();
                let found = load(&catalog, &mut library, &store, &photo);
                let loaded = Loaded {
                    photo,
                    found,
                    took: started.elapsed(),
                };
                if outgoing.send(loaded).is_err() {
                    return;
                }
                notify();
            }
        })
        .expect("could not start the Lightroom reference worker");
    Worker { requests, results }
}

fn load(
    catalog: &Path,
    library: &mut Option<Library>,
    store: &ThumbnailStore,
    photo: &PhotoId,
) -> Found {
    let library = match library {
        Some(library) => library,
        None => match Library::open(catalog) {
            Ok(opened) => library.insert(opened),
            Err(error) => return Found::Failed(error.to_string()),
        },
    };
    let reference = match ensure_reference(library, store, photo) {
        Ok(Ok(reference)) => reference,
        Ok(Err(reason)) => return Found::None(reason),
        Err(error) => return Found::Failed(error.to_string()),
    };
    match store.load(&reference.entry) {
        Ok(decoded) => {
            let pixels =
                SharedPixelBuffer::clone_from_slice(&decoded.rgba8, decoded.width, decoded.height);
            Found::Shown(Box::new(reference), pixels)
        }
        Err(error) => Found::Failed(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chip_names_lightroom_s_preview_quality() {
        let mut reference = Reference {
            entry: catalog_sqlite::CacheEntry {
                kind: catalog_sqlite::PreviewKind::Reference,
                storage: catalog_sqlite::Storage::Cache,
                cache_key: "k".to_owned(),
                pipeline_version: REFERENCE_PIPELINE_VERSION,
                origin: catalog_sqlite::PreviewOrigin::Lightroom,
                width: 2,
                height: 1,
                byte_size: 1,
                source_fingerprint: String::new(),
                edit_revision: None,
            },
            path: PathBuf::new(),
            source: Source::Cache,
            provenance: lightroom_import::Provenance::parse(""),
            catalog_path: PathBuf::new(),
            extract_time: None,
        };
        reference.provenance.quality = Some("standard".to_owned());
        assert_eq!(chip(&reference), "Lightroom · standard preview");
        reference.provenance.quality = None;
        assert_eq!(chip(&reference), "Lightroom preview");
    }
}
