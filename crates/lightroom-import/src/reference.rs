//! A photo's Lightroom reference (#185, phase 2): Lightroom's own preview
//! of the image, found through the photo's `lightroom_links`, extracted
//! once into this catalog's preview cache and kept there.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use catalog_sqlite::{
    CacheEntry, CatalogError, Library, LightroomLink, PhotoId, PreviewKind, PreviewOrigin,
};
use library_index::ThumbnailStore;
use sha2::{Digest, Sha256};

use crate::previews::{
    ExtractError, PreviewEntry, Previews, PreviewsError, extract, orientation_code, previews_beside,
};

/// Bump when what [`ensure_reference`] stores changes; older entries are
/// extracted again.
pub const REFERENCE_PIPELINE_VERSION: u32 = 1;

/// The long edge a reference is stored at.
pub const REFERENCE_LONG_EDGE: u32 = 2560;

/// Why a photo has no Lightroom reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoReference {
    /// The photo was not imported from a Lightroom catalog.
    NotLinked,
    /// The catalog's `… Previews.lrdata` is not where Lightroom keeps it.
    NoPreviewsFolder(PathBuf),
    /// Lightroom never rendered a preview of the image.
    NotRendered,
    /// `previews.db` lists a preview whose file is gone.
    FileMissing,
    /// The previews folder or file could not be read.
    Unreadable(String),
}

impl NoReference {
    /// A stable id for `ui.inspect` and tests.
    pub fn id(&self) -> &'static str {
        match self {
            Self::NotLinked => "not_linked",
            Self::NoPreviewsFolder(_) => "no_previews_folder",
            Self::NotRendered => "not_rendered",
            Self::FileMissing => "file_missing",
            Self::Unreadable(_) => "unreadable",
        }
    }
}

impl fmt::Display for NoReference {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotLinked => formatter.write_str("not imported from Lightroom"),
            Self::NoPreviewsFolder(path) => write!(
                formatter,
                "Lightroom's previews ({}) not found",
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ),
            Self::NotRendered => formatter.write_str("Lightroom never rendered a preview"),
            Self::FileMissing => formatter.write_str("Lightroom's preview file is missing"),
            Self::Unreadable(reason) => write!(formatter, "unreadable: {reason}"),
        }
    }
}

/// Where a shown reference came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// This catalog's preview cache; Lightroom's files were not read.
    Cache,
    /// Read out of Lightroom's previews just now, then cached.
    Extracted,
}

impl Source {
    pub fn id(self) -> &'static str {
        match self {
            Self::Cache => "cache",
            Self::Extracted => "extracted",
        }
    }
}

/// What a cached reference was made from, kept as its source fingerprint.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Provenance {
    /// Lightroom's preview: `<uuid>-<digest>`, as its file is named.
    pub preview: String,
    pub level: u32,
    pub quality: Option<String>,
    pub color_profile: String,
    /// Lightroom's orientation code.
    pub orientation: String,
}

impl Provenance {
    pub fn fingerprint(&self) -> String {
        format!(
            "{} level_{} {} {} {}",
            self.preview,
            self.level,
            self.quality.as_deref().unwrap_or("-"),
            self.color_profile,
            self.orientation
        )
    }

    /// The inverse of [`Self::fingerprint`].
    pub fn parse(fingerprint: &str) -> Self {
        let mut parts = fingerprint.split(' ');
        let preview = parts.next().unwrap_or_default().to_owned();
        let level = parts
            .next()
            .and_then(|level| level.strip_prefix("level_"))
            .and_then(|level| level.parse().ok())
            .unwrap_or(0);
        let quality = parts
            .next()
            .filter(|quality| *quality != "-")
            .map(str::to_owned);
        Self {
            preview,
            level,
            quality,
            color_profile: parts.next().unwrap_or_default().to_owned(),
            orientation: parts.next().unwrap_or_default().to_owned(),
        }
    }
}

/// A photo's reference, cached.
#[derive(Clone, Debug)]
pub struct Reference {
    pub entry: CacheEntry,
    /// The cached JPEG.
    pub path: PathBuf,
    pub source: Source,
    pub provenance: Provenance,
    pub catalog_path: PathBuf,
    /// The time spent reading Lightroom's file, when extracted.
    pub extract_time: Option<Duration>,
}

/// The link [`ensure_reference`] follows: the one from the latest import.
pub fn reference_link(links: &[LightroomLink]) -> Option<&LightroomLink> {
    links.iter().max_by_key(|link| link.import)
}

fn reference_key(photo: &PhotoId, link: &LightroomLink, entry: &PreviewEntry) -> String {
    let mut hasher = Sha256::new();
    for part in [
        photo.as_str(),
        &link.catalog_path.to_string_lossy(),
        &entry.uuid,
        &entry.digest,
        &REFERENCE_PIPELINE_VERSION.to_string(),
    ] {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    hasher
        .finalize()
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `photo`'s cached reference, if it is current and its file exists.
pub fn cached_reference(
    library: &Library,
    store: &ThumbnailStore,
    photo: &PhotoId,
) -> Result<Option<Reference>, CatalogError> {
    let Some(entry) = library.reference(photo)? else {
        return Ok(None);
    };
    let path = store.entry_path(&entry);
    if entry.pipeline_version != REFERENCE_PIPELINE_VERSION || !path.is_file() {
        return Ok(None);
    }
    let links = library.lightroom_links(photo)?;
    let catalog_path = reference_link(&links)
        .map(|link| link.catalog_path.clone())
        .unwrap_or_default();
    Ok(Some(Reference {
        provenance: Provenance::parse(&entry.source_fingerprint),
        entry,
        path,
        source: Source::Cache,
        catalog_path,
        extract_time: None,
    }))
}

/// `photo`'s reference: from this catalog's cache when it is there (then
/// Lightroom's files are not read at all), otherwise extracted from the
/// linked catalog's previews (read-only) and cached. `Ok(Err(_))` says why
/// there is none.
pub fn ensure_reference(
    library: &mut Library,
    store: &ThumbnailStore,
    photo: &PhotoId,
) -> Result<Result<Reference, NoReference>, CatalogError> {
    if let Some(cached) = cached_reference(library, store, photo)? {
        return Ok(Ok(cached));
    }
    let links = library.lightroom_links(photo)?;
    let Some(link) = reference_link(&links) else {
        return Ok(Err(NoReference::NotLinked));
    };
    let folder = previews_beside(&link.catalog_path);
    let previews = match Previews::open(&folder) {
        Ok(previews) => previews,
        Err(PreviewsError::NotFound(path)) => {
            return Ok(Err(NoReference::NoPreviewsFolder(path)));
        }
        Err(error) => return Ok(Err(NoReference::Unreadable(error.to_string()))),
    };
    let entry = match previews.entry(link.image.image_id) {
        Ok(Some(entry)) => entry,
        Ok(None) => return Ok(Err(NoReference::NotRendered)),
        Err(error) => return Ok(Err(NoReference::Unreadable(error.to_string()))),
    };
    if entry.relative_dir().is_none() {
        return Ok(Err(NoReference::Unreadable(
            "unexpected preview name".to_owned(),
        )));
    }
    let Some(source) = previews.locate(&entry) else {
        return Ok(Err(NoReference::FileMissing));
    };
    drop(previews);
    let extracted = match extract(
        &source,
        entry.exif_orientation(),
        entry.color_profile.as_deref(),
        REFERENCE_LONG_EDGE,
    ) {
        Ok(extracted) => extracted,
        Err(ExtractError::Missing(_)) => return Ok(Err(NoReference::FileMissing)),
        Err(error) => return Ok(Err(NoReference::Unreadable(error.to_string()))),
    };
    let provenance = Provenance {
        preview: format!("{}-{}", entry.uuid, entry.digest),
        level: extracted.level,
        quality: extracted.quality.clone().or(entry.quality.clone()),
        color_profile: extracted.color_profile.replace(' ', ""),
        orientation: orientation_code(extracted.orientation).to_owned(),
    };
    let key = reference_key(photo, link, &entry);
    let byte_size = store
        .write_reference(&key, &extracted.image)
        .map_err(CatalogError::Io)?;
    let cache_entry = CacheEntry {
        kind: PreviewKind::Reference,
        storage: catalog_sqlite::Storage::Cache,
        cache_key: key,
        pipeline_version: REFERENCE_PIPELINE_VERSION,
        origin: PreviewOrigin::Lightroom,
        width: extracted.image.width(),
        height: extracted.image.height(),
        byte_size,
        source_fingerprint: provenance.fingerprint(),
        edit_revision: None,
    };
    library.set_reference(photo, &cache_entry)?;
    Ok(Ok(Reference {
        path: store.entry_path(&cache_entry),
        entry: cache_entry,
        source: Source::Extracted,
        provenance,
        catalog_path: link.catalog_path.clone(),
        extract_time: Some(extracted.elapsed),
    }))
}

/// Whether `catalog`'s previews have a usable preview of `image_id`,
/// without decoding it: `Ok(())`, or why not.
pub fn preview_status(catalog: &Path, image_id: i64) -> Result<(), NoReference> {
    let folder = previews_beside(catalog);
    let previews = match Previews::open(&folder) {
        Ok(previews) => previews,
        Err(PreviewsError::NotFound(path)) => return Err(NoReference::NoPreviewsFolder(path)),
        Err(error) => return Err(NoReference::Unreadable(error.to_string())),
    };
    let entry = previews
        .entry(image_id)
        .map_err(|error| NoReference::Unreadable(error.to_string()))?
        .ok_or(NoReference::NotRendered)?;
    if entry.relative_dir().is_none() {
        return Err(NoReference::Unreadable(
            "unexpected preview name".to_owned(),
        ));
    }
    match previews.locate(&entry) {
        Some(_) => Ok(()),
        None => Err(NoReference::FileMissing),
    }
}
