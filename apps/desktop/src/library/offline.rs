//! Offline previews in the desktop app (#227, step 3).
//!
//! [`library_index::OfflinePreviews`] keeps them; this module hands them to
//! the stand-in loaders (Develop's, Compare's and Survey's) through a
//! [`StandinSlot`], one per UI thread, which the Library fills when its
//! catalog opens. Each loader then reads a photo's offline preview before
//! its file and hands back what it read from files, for As viewed.

use std::path::Path;
use std::sync::{Arc, RwLock};

use catalog_sqlite::{Availability, PreviewOrigin};
use develop_pyramid::{Orientation, PreviewImage};
use library_index::{OfflinePreviews, StoredView};
use preview_service::standin::{StandinOrigin, StandinStore, StoredStandin};

/// The Library's offline previews, as the stand-in loaders see them.
#[derive(Default)]
pub struct StandinSlot(RwLock<Option<Arc<OfflinePreviews>>>);

thread_local! {
    static SLOT: Arc<StandinSlot> = Arc::default();
}

/// This UI thread's slot.
pub fn standin_slot() -> Arc<StandinSlot> {
    SLOT.with(Arc::clone)
}

impl StandinSlot {
    pub fn set(&self, previews: Option<Arc<OfflinePreviews>>) {
        if let Ok(mut slot) = self.0.write() {
            *slot = previews;
        }
    }

    fn previews(&self) -> Option<Arc<OfflinePreviews>> {
        self.0.read().ok()?.clone()
    }
}

/// Whether a stored preview should stand in for the photo: one that shows
/// its current settings, its camera preview (what the file would give),
/// or anything at all while the original cannot be read.
pub fn usable(view: &StoredView) -> bool {
    view.current
        || view.photo.availability != Availability::Online
        || (view.entry.origin == PreviewOrigin::Embedded
            && view.photo.fingerprint.as_deref() == Some(view.entry.source_fingerprint.as_str()))
}

/// The thumbnail stands in for an offline original without an offline
/// preview ("Thumbnail only").
fn offline_thumbnail(previews: &OfflinePreviews, path: &Path) -> Option<StoredStandin> {
    let (photo, entry, pixels) = previews.offline_thumbnail(path)?;
    Some(thumbnail_standin(&photo, &entry, pixels))
}

fn thumbnail_standin(
    photo: &catalog_sqlite::LibraryPhoto,
    entry: &catalog_sqlite::CacheEntry,
    pixels: library_index::ThumbnailPixels,
) -> StoredStandin {
    let metadata = photo.metadata.as_ref();
    // A developed thumbnail (#291) is oriented and framed already.
    let framed = entry.origin == PreviewOrigin::Developed;
    StoredStandin {
        image: PreviewImage {
            width: pixels.width,
            height: pixels.height,
            rgba8: pixels.rgba8,
        },
        framed,
        orientation: Orientation::from_exif(metadata.map_or(1, |metadata| metadata.orientation)),
        in_camera_aspect: metadata.and_then(|metadata| metadata.in_camera_aspect),
        origin: StandinOrigin::Thumbnail,
    }
}

impl StandinStore for StandinSlot {
    fn stored(&self, path: &Path) -> Option<StoredStandin> {
        let previews = self.previews()?;
        let Some(view) = previews.stored_view(path) else {
            return offline_thumbnail(&previews, path);
        };
        preview_standin(&previews, &view)
    }

    fn stored_version(&self, path: &Path, version: &str) -> Option<StoredStandin> {
        let previews = self.previews()?;
        let version = catalog_sqlite::VersionId::from_catalog(version);
        previews
            .stored_version_view(path, &version)
            .and_then(|view| preview_standin(&previews, &view))
            .or_else(|| {
                let (photo, entry, pixels) = previews.version_thumbnail(&version)?;
                Some(thumbnail_standin(&photo, &entry, pixels))
            })
    }

    fn captured(&self, path: &Path, oriented: &PreviewImage) {
        if let Some(previews) = self.previews()
            && previews.may_keep(path)
        {
            previews.capture(
                path,
                oriented.width,
                oriented.height,
                oriented.rgba8.clone(),
            );
        }
    }
}

fn preview_standin(previews: &OfflinePreviews, view: &StoredView) -> Option<StoredStandin> {
    if !usable(view) {
        return None;
    }
    let image = previews.store().load_preview(&view.entry).ok()?;
    let (width, height) = image.dimensions();
    let rgba8 = image
        .pixels()
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
        .collect();
    let metadata = view.photo.metadata.as_ref();
    let developed = view.entry.origin == PreviewOrigin::Developed;
    Some(StoredStandin {
        image: PreviewImage {
            width,
            height,
            rgba8,
        },
        framed: developed,
        orientation: Orientation::from_exif(metadata.map_or(1, |metadata| metadata.orientation)),
        in_camera_aspect: metadata.and_then(|metadata| metadata.in_camera_aspect),
        origin: if developed {
            StandinOrigin::DevelopedPreview
        } else {
            StandinOrigin::OfflinePreview
        },
    })
}
