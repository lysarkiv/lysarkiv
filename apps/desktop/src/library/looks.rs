//! What each tile shows (#87, #108): a photo's *look* is its embedded
//! thumbnail framed by its geometry, or, once its develop settings change
//! more than the framing, its developed thumbnail. A photo that has no
//! embedded thumbnail but can be developed shows its developed thumbnail
//! even unedited (#291).
//!
//! [`Looks`] keeps the decoded images (an LRU shared by the grid, the
//! filmstrip and Develop's stand-ins), each photo's committed settings, and
//! the image each photo showed last. A tile always shows the newest image
//! it has: while a new look decodes or renders, the last one shown stays
//! (an edited photo never flashes unedited, nor a crop a placeholder). A
//! developed thumbnail is first looked for in the cache (by the decode
//! workers); only when it is missing does the renderer make it, and only
//! then does the tile fall back to the framed embedded thumbnail if it has
//! shown nothing yet.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use catalog_sqlite::{
    Availability, CacheEntry, LibraryPhoto, PhotoId, PreviewOrigin, VersionId, VolumeId,
};
use develop_settings::{DevelopSettings, RenderKey};
use library_index::{
    RebuildOutcome, developed_entry, developed_key, developed_look, photo_camera,
    photo_develops_without_preview, shows_develop_edits,
};
use raw_loader::MosaicSource;

use super::developed::{DevelopedRenderer, RenderJob};
use super::lru::Lru;
use super::thumbnails::{DEVELOPED_PREFIX, Decoded, Frame, ThumbnailLoader, image_key};

/// How a photo's thumbnail is made.
#[derive(Clone, Debug)]
enum Look {
    /// The cached embedded thumbnail, framed (#87).
    Embedded {
        entry: CacheEntry,
        frame: Option<Frame>,
    },
    /// A developed thumbnail (#108).
    Developed {
        entry: CacheEntry,
        settings: Box<DevelopSettings>,
        /// The settings' render key with the camera profile resolved for
        /// `camera` (#254), as in the entry's key.
        render_key: RenderKey,
        camera: Option<String>,
    },
    /// A developed thumbnail whose camera profile (#254) is still being
    /// read in the background: its key is not known yet, so the tile
    /// keeps what it showed (else the framed embedded thumbnail) until
    /// profile resolution settles.
    Pending { photo: PhotoId },
}

impl Look {
    fn key(&self) -> String {
        match self {
            Self::Embedded { entry, frame } => image_key(entry, frame.as_ref()),
            Self::Developed { entry, .. } => image_key(entry, None),
            Self::Pending { photo } => format!("pending:{}", photo.as_str()),
        }
    }
}

/// Where a tile's image comes from: the decode workers and the renderer.
pub(super) struct Sources<'a> {
    pub loader: Option<&'a ThumbnailLoader>,
    pub renderer: Option<&'a DevelopedRenderer>,
}

pub(super) struct Looks {
    pub images: Lru<String, slint::Image>,
    /// Images that cannot be decoded or rendered, with the photo they
    /// are for when known: an update of the photo asks for them again.
    pub unreadable: HashMap<String, Option<PhotoId>>,
    /// Embedded or Lightroom thumbnails whose cached file is gone, by
    /// image key, while they are made again: not asked for meanwhile.
    missing: HashMap<String, PhotoId>,
    /// Photos whose thumbnail file was found gone, to make again.
    pub rebuild: Vec<PhotoId>,
    /// The committed settings of photos read from the catalog (or changed
    /// in Develop). Others are unedited.
    settings: HashMap<PhotoId, DevelopSettings>,
    /// The image each photo showed last, kept on screen while a new look
    /// is made.
    shown: HashMap<PhotoId, String>,
    /// Developed thumbnails that are being rendered (not in the cache).
    rendering: HashSet<String>,
    /// Photos whose cells asked for an image in the last tile update.
    pub visible: HashSet<PhotoId>,
    /// Volumes known to be internal disks, which are never offline: their
    /// photos' last developed thumbnails are not recorded.
    local_volumes: HashSet<VolumeId>,
    /// The committed settings of versions shown in cells of their own
    /// (#320 step 3), other than a photo's current one; `None` unedited.
    version_settings: HashMap<VersionId, Option<DevelopSettings>>,
    /// The image each such version showed last.
    version_shown: HashMap<VersionId, String>,
    /// Which version wants an image key, so a developed thumbnail missing
    /// from the cache is rendered with that version's settings.
    version_keys: HashMap<String, VersionId>,
}

impl Looks {
    pub fn new(capacity: usize) -> Self {
        Self {
            images: Lru::new(capacity),
            unreadable: HashMap::new(),
            missing: HashMap::new(),
            rebuild: Vec::new(),
            settings: HashMap::new(),
            shown: HashMap::new(),
            rendering: HashSet::new(),
            visible: HashSet::new(),
            local_volumes: HashSet::new(),
            version_settings: HashMap::new(),
            version_shown: HashMap::new(),
            version_keys: HashMap::new(),
        }
    }

    /// Forgets the folder's photos (another folder opens).
    pub fn clear(&mut self) {
        self.unreadable.clear();
        self.missing.clear();
        self.rebuild.clear();
        self.settings.clear();
        self.rendering.clear();
        self.forget_versions();
    }

    /// Forgets the versions' settings read for their cells: they are read
    /// again when shown.
    pub fn forget_versions(&mut self) {
        self.version_settings.clear();
        self.version_keys.clear();
    }

    /// Whether `version`'s settings are read.
    pub fn has_version_settings(&self, version: &VersionId) -> bool {
        self.version_settings.contains_key(version)
    }

    /// Records `version`'s committed settings (`None`: unedited). Returns
    /// whether they changed.
    pub fn set_version_settings(
        &mut self,
        version: &VersionId,
        settings: impl Into<Option<DevelopSettings>>,
    ) -> bool {
        let mut settings = settings.into();
        if let Some(settings) = &mut settings {
            settings.guides = Default::default();
        }
        if self.version_settings.get(version) == Some(&settings) {
            return false;
        }
        self.version_settings.insert(version.clone(), settings);
        true
    }

    /// The look of `version` of `photo`, from its own settings.
    fn version_look(&self, photo: &LibraryPhoto, version: &VersionId) -> Option<Look> {
        let settings = self.version_settings.get(version).and_then(Option::as_ref);
        self.developed_look(photo, settings)
            .or_else(|| self.embedded_with(photo, settings))
    }

    /// The image for the cell of `version`, a version of `photo` other than
    /// its current one, and whether its look is unreadable; as
    /// [`Self::fetch`] does for the photo.
    pub fn fetch_version(
        &mut self,
        photo: &LibraryPhoto,
        version: &VersionId,
        sources: &Sources<'_>,
        wanted: &mut HashSet<String>,
    ) -> (Option<slint::Image>, bool) {
        self.visible.insert(photo.id.clone());
        let Some(look) = self.version_look(photo, version) else {
            return (None, false);
        };
        let key = look.key();
        wanted.insert(key.clone());
        self.version_keys.insert(key.clone(), version.clone());
        if let Some(image) = self.images.get(&key) {
            self.version_shown.insert(version.clone(), key);
            return (Some(image.clone()), false);
        }
        let unreadable = self.unreadable.contains_key(&key);
        let mut fall_back = unreadable;
        match &look {
            Look::Embedded { entry, frame } => {
                if !unreadable
                    && !self.missing.contains_key(&key)
                    && let Some(loader) = sources.loader
                {
                    loader.request(photo.id.clone(), entry.clone(), *frame);
                }
            }
            Look::Developed { entry, .. } if !unreadable => {
                if self.rendering.contains(&key) {
                    fall_back = true;
                    if let Some(renderer) = sources.renderer
                        && photo.availability == Availability::Online
                    {
                        let mut job = render_job(photo, &look, &key, None, false);
                        job.version = Some(version.clone());
                        renderer.request(job);
                    }
                } else if let Some(loader) = sources.loader {
                    loader.request(photo.id.clone(), entry.clone(), None);
                }
            }
            Look::Developed { .. } => {}
            Look::Pending { .. } => fall_back = true,
        }
        if let Some(image) = self
            .version_shown
            .get(version)
            .and_then(|shown| self.images.get(shown))
        {
            return (Some(image.clone()), false);
        }
        let settings = self.version_settings.get(version).and_then(Option::as_ref);
        if fall_back && let Some(embedded) = self.embedded_with(photo, settings) {
            let (image, _) = self.fetch_look(photo, &embedded, sources, wanted);
            return (image, false);
        }
        (None, unreadable)
    }

    /// The volumes that are not offline-capable (internal disks), from the
    /// volume monitor's list.
    pub fn set_local_volumes(&mut self, volumes: impl IntoIterator<Item = VolumeId>) {
        self.local_volumes = volumes.into_iter().collect();
    }

    /// Whether `photo`'s developed thumbnail is recorded as its last one
    /// ([`library_index::ThumbnailStore::remember_developed`]): it has no
    /// embedded preview to show while away, and its volume can be away
    /// (or is not known yet; the offline previews' pass deletes the record
    /// otherwise).
    fn remembers(&self, photo: &LibraryPhoto) -> bool {
        photo_develops_without_preview(photo) && !self.local_volumes.contains(&photo.volume)
    }

    pub fn has_settings(&self, photo: &PhotoId) -> bool {
        self.settings.contains_key(photo)
    }

    pub fn forget_shown(&mut self, photo: &PhotoId) {
        self.shown.remove(photo);
    }

    /// `photo`'s committed settings, once read (edited photos only).
    pub fn settings(&self, photo: &PhotoId) -> Option<&DevelopSettings> {
        self.settings.get(photo)
    }

    /// Records `photo`'s committed settings. Returns whether they changed
    /// in a way a thumbnail shows: guided perspective's guides (#136) never
    /// render, so they are not kept here.
    pub fn set_settings(&mut self, photo: &PhotoId, mut settings: DevelopSettings) -> bool {
        settings.guides = Default::default();
        if self.settings.get(photo) == Some(&settings) {
            return false;
        }
        self.settings.insert(photo.clone(), settings);
        true
    }

    fn look(&self, photo: &LibraryPhoto) -> Option<Look> {
        self.developed_look(photo, self.settings.get(&photo.id))
            .or_else(|| self.embedded(photo))
    }

    fn developed_look(
        &self,
        photo: &LibraryPhoto,
        settings: Option<&DevelopSettings>,
    ) -> Option<Look> {
        let settings = developed_look(settings, photo_develops_without_preview(photo));
        if let (Some(settings), Some(fingerprint)) = (settings, &photo.fingerprint) {
            let camera = photo_camera(photo.metadata.as_ref());
            let Some(render_key) = settings.settled_render_key_for(camera.as_deref()) else {
                return Some(Look::Pending {
                    photo: photo.id.clone(),
                });
            };
            let key = developed_key(&photo.id, fingerprint, &render_key);
            return Some(Look::Developed {
                entry: developed_entry(&key, fingerprint, &render_key),
                settings: Box::new(settings),
                render_key,
                camera,
            });
        }
        None
    }

    pub fn render_version(
        &self,
        photo: &LibraryPhoto,
        version: &catalog_sqlite::VersionId,
        settings: &DevelopSettings,
        renderer: &DevelopedRenderer,
        delay: std::time::Duration,
        mosaic: Option<Arc<MosaicSource>>,
    ) {
        if photo.availability != Availability::Online {
            return;
        }
        if let Some(look @ Look::Developed { .. }) = self.developed_look(photo, Some(settings)) {
            let mut job = render_job(
                photo,
                &look,
                &look.key(),
                Some(Instant::now() + delay),
                false,
            );
            job.version = Some(version.clone());
            job.mosaic = mosaic;
            renderer.request(job);
        }
    }

    fn embedded(&self, photo: &LibraryPhoto) -> Option<Look> {
        self.embedded_with(photo, self.settings.get(&photo.id))
    }

    /// The embedded thumbnail framed by `settings`' geometry.
    fn embedded_with(
        &self,
        photo: &LibraryPhoto,
        settings: Option<&DevelopSettings>,
    ) -> Option<Look> {
        let entry = photo.thumbnail.clone()?;
        let geometry = settings
            .map(|settings| settings.adjustments.for_render().geometry)
            .unwrap_or_default();
        // Lightroom's previews show its crop already (#519); framing them
        // again would crop twice.
        let frame = match entry.origin {
            PreviewOrigin::Lightroom => None,
            _ => Frame::of(photo, geometry),
        };
        Some(Look::Embedded { entry, frame })
    }

    /// The key of the image `photo` should show now.
    pub fn current_key(&self, photo: &LibraryPhoto) -> Option<String> {
        self.look(photo).map(|look| look.key())
    }

    /// The kind of `photo`'s look: "embedded", "developed" or "pending".
    pub fn kind(&self, photo: &LibraryPhoto) -> Option<&'static str> {
        self.look(photo).map(|look| match look {
            Look::Embedded { .. } => "embedded",
            Look::Developed { .. } => "developed",
            Look::Pending { .. } => "pending",
        })
    }

    /// The developed thumbnail `photo` should show now, when its look is
    /// developed and its camera profile settled.
    pub fn developed_entry(&self, photo: &LibraryPhoto) -> Option<CacheEntry> {
        match self.look(photo)? {
            Look::Developed { entry, .. } => Some(entry),
            _ => None,
        }
    }

    /// Whether `photo`'s committed settings change its look
    /// ([`shows_develop_edits`]).
    pub fn has_develop_edits(&self, photo: &PhotoId) -> bool {
        self.settings.get(photo).is_some_and(shows_develop_edits)
    }

    /// Whether the image `photo` should show now is decoded (or rendered).
    pub fn has_current_image(&self, photo: &LibraryPhoto) -> bool {
        self.current_key(photo)
            .is_some_and(|key| self.images.contains(&key))
    }

    /// Whether `photo`'s developed thumbnail waits to be rendered: it shows
    /// older settings meanwhile (↻ while its original is offline).
    pub fn waiting(&self, photo: &LibraryPhoto) -> bool {
        self.current_key(photo)
            .is_some_and(|key| self.rendering.contains(&key))
    }

    /// The image for `photo`'s tile, and whether its look is unreadable,
    /// asking for the image when it is missing. Its key goes in `wanted`.
    pub fn fetch(
        &mut self,
        photo: &LibraryPhoto,
        sources: &Sources<'_>,
        wanted: &mut HashSet<String>,
    ) -> (Option<slint::Image>, bool) {
        self.visible.insert(photo.id.clone());
        let Some(look) = self.look(photo) else {
            return (None, false);
        };
        let key = look.key();
        wanted.insert(key.clone());
        if let Some(image) = self.images.get(&key) {
            return (Some(image.clone()), false);
        }
        let unreadable = self.unreadable.contains_key(&key);
        let mut fall_back = unreadable;
        match &look {
            Look::Embedded { entry, frame } => {
                if !unreadable
                    && !self.missing.contains_key(&key)
                    && let Some(loader) = sources.loader
                {
                    loader.request(photo.id.clone(), entry.clone(), *frame);
                }
            }
            Look::Developed { entry, .. } if !unreadable => {
                if self.rendering.contains(&key) {
                    fall_back = true;
                    if let Some(renderer) = sources.renderer
                        && photo.availability == Availability::Online
                    {
                        renderer.request(render_job(
                            photo,
                            &look,
                            &key,
                            None,
                            self.remembers(photo),
                        ));
                    }
                } else if let Some(loader) = sources.loader {
                    if photo_develops_without_preview(photo) {
                        loader.request_with_fallback(photo.id.clone(), entry.clone());
                    } else {
                        loader.request(photo.id.clone(), entry.clone(), None);
                    }
                }
            }
            Look::Developed { .. } => {}
            Look::Pending { .. } => fall_back = true,
        }
        if let Some(image) = self
            .shown
            .get(&photo.id)
            .and_then(|shown| self.images.get(shown))
        {
            return (Some(image.clone()), false);
        }
        if fall_back && let Some(embedded) = self.embedded(photo) {
            // A developed thumbnail that cannot be made yet (or at all)
            // shows the framed embedded one meanwhile.
            let (image, _) = self.fetch_look(photo, &embedded, sources, wanted);
            return (image, false);
        }
        (None, unreadable)
    }

    fn fetch_look(
        &mut self,
        photo: &LibraryPhoto,
        look: &Look,
        sources: &Sources<'_>,
        wanted: &mut HashSet<String>,
    ) -> (Option<slint::Image>, bool) {
        let key = look.key();
        wanted.insert(key.clone());
        if let Some(image) = self.images.get(&key) {
            return (Some(image.clone()), false);
        }
        let unreadable = self.unreadable.contains_key(&key);
        if let (Look::Embedded { entry, frame }, false, false, Some(loader)) = (
            look,
            unreadable,
            self.missing.contains_key(&key),
            sources.loader,
        ) {
            loader.request(photo.id.clone(), entry.clone(), *frame);
        }
        (None, unreadable)
    }

    /// Takes a decoded image. A missing developed thumbnail is rendered.
    /// Returns whether a tile may change.
    pub fn decoded(
        &mut self,
        photo: Option<&LibraryPhoto>,
        decoded: Decoded,
        renderer: Option<&DevelopedRenderer>,
    ) -> bool {
        match decoded.pixels {
            Ok(pixels) => {
                self.insert(photo, decoded.key, slint::Image::from_rgba8(pixels));
                true
            }
            Err(_) if decoded.missing && decoded.key.starts_with(DEVELOPED_PREFIX) => {
                self.render_missing(photo, &decoded.key, renderer);
                if let (Some(photo), Some((key, pixels))) = (photo, decoded.fallback) {
                    self.show_meanwhile(photo, key, slint::Image::from_rgba8(pixels));
                }
                true
            }
            // The cache was emptied (macOS may do so at any time): the
            // thumbnail is made again from the original.
            Err(_) if decoded.missing => {
                if !self.missing.values().any(|photo| *photo == decoded.photo) {
                    self.rebuild.push(decoded.photo.clone());
                }
                self.missing.insert(decoded.key, decoded.photo);
                false
            }
            Err(error) => {
                eprintln!(
                    "library: thumbnail for {} unreadable: {error}",
                    decoded.photo.as_str()
                );
                self.unreadable.insert(decoded.key, Some(decoded.photo));
                true
            }
        }
    }

    /// What became of `photo`'s missing thumbnail: made again, so its
    /// images are asked for anew; not readable from its file, so they show
    /// unreadable; or not makeable now (its drive is away, or the file
    /// changed), so they wait for an update of the photo.
    pub fn rebuilt(&mut self, photo: &PhotoId, outcome: RebuildOutcome) {
        if outcome == RebuildOutcome::Later {
            return;
        }
        let keys: Vec<String> = self
            .missing
            .iter()
            .filter(|(_, missing)| *missing == photo)
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            self.missing.remove(&key);
            if outcome == RebuildOutcome::Unreadable {
                self.unreadable.insert(key, Some(photo.clone()));
            }
        }
    }

    /// Asks for `photo`'s images again, missing or unreadable ones too:
    /// the photo changed (a scan read it, or its drive came back).
    pub fn forget_failures(&mut self, photo: &PhotoId) {
        self.missing.retain(|_, missing| missing != photo);
        self.unreadable
            .retain(|_, unreadable| unreadable.as_ref() != Some(photo));
    }

    fn render_missing(
        &mut self,
        photo: Option<&LibraryPhoto>,
        key: &str,
        renderer: Option<&DevelopedRenderer>,
    ) {
        let Some(photo) = photo else {
            return;
        };
        let version = self.version_keys.get(key).cloned();
        let look = match &version {
            Some(version) => self.version_look(photo, version),
            None => self.look(photo),
        };
        let Some(look @ Look::Developed { .. }) = look else {
            return;
        };
        if look.key() != key {
            return;
        }
        self.rendering.insert(key.to_owned());
        if let Some(renderer) = renderer
            && photo.availability == Availability::Online
        {
            let remember = version.is_none() && self.remembers(photo);
            let mut job = render_job(photo, &look, key, None, remember);
            job.version = version;
            renderer.request(job);
        }
    }

    /// Takes a rendered (or cached) developed thumbnail. Returns whether a
    /// tile may change.
    pub fn rendered(
        &mut self,
        photo: Option<&LibraryPhoto>,
        key: String,
        pixels: Result<Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>, String>,
    ) -> bool {
        self.rendering.remove(&key);
        match pixels {
            Ok(Some(pixels)) => {
                let wanted = photo.is_some_and(|photo| self.visible.contains(&photo.id));
                if wanted {
                    self.insert(photo, key, slint::Image::from_rgba8(pixels));
                }
                wanted
            }
            // Cached for later; decoded when a cell shows it.
            Ok(None) => false,
            Err(error) => {
                if let Some(photo) = photo {
                    eprintln!(
                        "library: could not develop the thumbnail of {}: {error}",
                        photo.id.as_str()
                    );
                }
                self.unreadable
                    .insert(key, photo.map(|photo| photo.id.clone()));
                true
            }
        }
    }

    /// Shows `image`, `photo`'s last developed thumbnail, until its current
    /// one is made, unless it shows something already: a photo with no
    /// embedded preview whose look changed (its settings, process or
    /// camera profile) has nothing else, and while its original is away
    /// the current one cannot be made (#291 review).
    fn show_meanwhile(&mut self, photo: &LibraryPhoto, key: String, image: slint::Image) {
        let showing = self
            .shown
            .get(&photo.id)
            .is_some_and(|shown| self.images.contains(shown));
        if !showing {
            self.shown.insert(photo.id.clone(), key.clone());
        }
        self.images.insert(key, image);
    }

    fn insert(&mut self, photo: Option<&LibraryPhoto>, key: String, image: slint::Image) {
        if let Some(photo) = photo
            && self.current_key(photo).as_ref() == Some(&key)
        {
            self.shown.insert(photo.id.clone(), key.clone());
        }
        if let Some(version) = self.version_keys.get(&key) {
            self.version_shown.insert(version.clone(), key.clone());
        }
        self.images.insert(key, image);
    }

    /// Asks for `photo`'s developed thumbnail at once, e.g. after its
    /// settings changed, rendering it even off screen; `delay` debounces a
    /// burst of changes. A photo that no longer needs one cancels its
    /// render.
    pub fn refresh(
        &mut self,
        photo: &LibraryPhoto,
        renderer: Option<&DevelopedRenderer>,
        delay: std::time::Duration,
        mosaic: Option<Arc<MosaicSource>>,
    ) {
        let Some(renderer) = renderer else {
            return;
        };
        match self.look(photo) {
            Some(look @ Look::Developed { .. }) => {
                let key = look.key();
                if self.images.contains(&key) || photo.availability != Availability::Online {
                    return;
                }
                self.rendering.insert(key.clone());
                let not_before = Instant::now() + delay;
                let mut job =
                    render_job(photo, &look, &key, Some(not_before), self.remembers(photo));
                job.mosaic = mosaic;
                renderer.request(job);
            }
            // Asked for again once its profile is read (a tile update).
            Some(Look::Pending { .. }) => {}
            _ => renderer.forget(&photo.id),
        }
    }

    /// `photo`'s thumbnail as shown now (the stand-in Develop shows until
    /// its own preview is ready), and whether it shows develop edits.
    pub fn thumbnail(&mut self, photo: &LibraryPhoto) -> Option<(slint::Image, bool)> {
        let current = self.current_key(photo);
        let shown = self.shown.get(&photo.id).cloned();
        let embedded = self.embedded(photo).map(|look| look.key());
        [current, shown, embedded]
            .into_iter()
            .flatten()
            .find_map(|key| {
                let image = self.images.get(&key)?.clone();
                Some((image, key.starts_with(DEVELOPED_PREFIX)))
            })
    }

    pub(super) fn review_thumbnail(
        &mut self,
        photo: &LibraryPhoto,
        loader: Option<&ThumbnailLoader>,
        wanted: &mut HashSet<String>,
    ) -> Option<slint::Image> {
        if let Some((image, _)) = self.thumbnail(photo) {
            return Some(image);
        }
        let embedded = self.embedded(photo)?;
        self.fetch_look(
            photo,
            &embedded,
            &Sources {
                loader,
                renderer: None,
            },
            wanted,
        )
        .0
    }
}

/// The job that makes `look`, a [`Look::Developed`].
fn render_job(
    photo: &LibraryPhoto,
    look: &Look,
    key: &str,
    eager_after: Option<Instant>,
    remember: bool,
) -> RenderJob {
    let Look::Developed {
        entry,
        settings,
        render_key,
        camera,
    } = look
    else {
        unreachable!("only a developed look is rendered");
    };
    RenderJob {
        photo: photo.id.clone(),
        version: None,
        key: key.to_owned(),
        cache_key: entry.cache_key.clone(),
        path: photo.path.clone(),
        fingerprint: entry.source_fingerprint.clone(),
        settings: (**settings).clone(),
        render_key: *render_key,
        camera: camera.clone(),
        not_before: eager_after.unwrap_or_else(Instant::now),
        eager: eager_after.is_some(),
        mosaic: None,
        remember,
    }
}

#[cfg(test)]
mod tests {
    use catalog_sqlite::IndexState;

    use super::*;

    fn settled(looks: &Looks, photo: &LibraryPhoto) -> Option<Look> {
        let deadline = Instant::now() + std::time::Duration::from_secs(60);
        loop {
            match looks.look(photo) {
                Some(Look::Pending { .. }) => {}
                other => return other,
            }
            assert!(Instant::now() < deadline, "never settled");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// A photo the indexer read but whose file has no embedded preview
    /// shows its developed look even unedited (#291): the defaults, keyed
    /// like an edit's (so a new process version renders it again). A photo
    /// with a thumbnail keeps it, and an unsupported or pending one is never
    /// developed.
    #[test]
    fn a_photo_without_an_embedded_preview_is_developed_unedited() {
        let mut photo = crate::library::info::tests::photo(IndexState::Indexed);
        photo.fingerprint = Some("fp".into());
        let looks = Looks::new(8);
        let Some(look @ Look::Developed { .. }) = settled(&looks, &photo) else {
            panic!("{:?}", looks.look(&photo));
        };
        assert_eq!(looks.kind(&photo), Some("developed"));
        let Look::Developed {
            settings,
            render_key,
            camera,
            ..
        } = &look
        else {
            unreachable!()
        };
        assert_eq!(**settings, DevelopSettings::default());
        let expected = DevelopSettings::default().resolved_render_key_for(camera.as_deref());
        assert_eq!(*render_key, expected);
        assert_eq!(
            look.key(),
            image_key(
                &developed_entry(&developed_key(&photo.id, "fp", &expected), "fp", &expected),
                None
            )
        );

        // Framing alone is rendered too: there is no preview to frame.
        let mut looks = Looks::new(8);
        let mut framed = DevelopSettings::default();
        framed.adjustments.geometry.quarter_turns = 1;
        looks.set_settings(&photo.id, framed);
        let turned = settled(&looks, &photo).expect("a look");
        assert!(matches!(turned, Look::Developed { .. }));
        assert_ne!(turned.key(), look.key());

        let mut with_thumbnail = photo.clone();
        with_thumbnail.thumbnail = Some(developed_entry("t", "fp", &expected));
        with_thumbnail.thumbnail.as_mut().unwrap().origin = catalog_sqlite::PreviewOrigin::Embedded;
        assert_eq!(Looks::new(8).kind(&with_thumbnail), Some("embedded"));

        for state in [
            IndexState::Unsupported,
            IndexState::Pending,
            IndexState::Failed,
        ] {
            let mut other = photo.clone();
            other.index_state = state;
            assert_eq!(Looks::new(8).kind(&other), None, "{state:?}");
        }
        let mut opened = photo.clone();
        opened.fingerprint = None;
        assert_eq!(Looks::new(8).kind(&opened), None, "not seen by a scan");
    }

    /// The look of a photo with no embedded preview changed while its
    /// original is away (#291 review): its new developed thumbnail cannot
    /// be made, so the last one, which the decode workers send back with
    /// the miss, shows meanwhile; it has no edits pending, so no ↻.
    #[test]
    fn a_photo_without_an_embedded_preview_shows_its_last_look_while_away() {
        let mut photo = crate::library::info::tests::photo(IndexState::Indexed);
        photo.fingerprint = Some("fp".into());
        photo.availability = Availability::Offline;
        let mut looks = Looks::new(8);
        let key = settled(&looks, &photo).expect("a look").key();
        let sources = Sources {
            loader: None,
            renderer: None,
        };
        let mut wanted = HashSet::new();
        assert!(looks.fetch(&photo, &sources, &mut wanted).0.is_none());
        let pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(4, 3);
        let decoded = Decoded {
            photo: photo.id.clone(),
            key: key.clone(),
            pixels: Err("missing".into()),
            missing: true,
            fallback: Some((format!("{DEVELOPED_PREFIX}old"), pixels)),
        };
        assert!(looks.decoded(Some(&photo), decoded, None));
        let (image, unreadable) = looks.fetch(&photo, &sources, &mut wanted);
        assert!(!unreadable);
        assert_eq!(image.expect("the last look").size().width, 4);
        assert!(looks.waiting(&photo), "the current look is not made");
        assert!(!looks.has_develop_edits(&photo.id), "but nothing is edited");
        assert!(looks.thumbnail(&photo).is_some(), "Develop's stand-in");
    }

    /// A tile from Lightroom's preview is not framed again (#519): the
    /// preview shows Lightroom's crop, and the in-camera aspect would crop
    /// it a second time. An embedded thumbnail is framed as before.
    #[test]
    fn a_lightroom_thumbnail_is_not_framed_again() {
        let mut photo = crate::library::info::tests::photo(IndexState::Indexed);
        if let Some(metadata) = &mut photo.metadata {
            metadata.in_camera_aspect = Some((65, 24));
        }
        let render_key = DevelopSettings::default().render_key();
        let looks = Looks::new(8);
        for (origin, framed) in [
            (PreviewOrigin::Lightroom, false),
            (PreviewOrigin::Embedded, true),
        ] {
            let mut entry = library_index::developed_entry("t", "fp", &render_key);
            entry.origin = origin;
            photo.thumbnail = Some(entry);
            let Some(Look::Embedded { frame, .. }) = looks.embedded(&photo) else {
                panic!("{origin:?}");
            };
            assert_eq!(frame.is_some(), framed, "{origin:?}");
        }
    }

    /// Only a photo with no embedded preview on a volume that can be away
    /// (or not known yet) has its last developed thumbnail recorded.
    #[test]
    fn the_last_look_is_recorded_only_where_it_can_be_needed() {
        let photo = crate::library::info::tests::photo(IndexState::Indexed);
        let mut looks = Looks::new(8);
        assert!(looks.remembers(&photo), "its volume is not known yet");
        looks.set_local_volumes([photo.volume]);
        assert!(!looks.remembers(&photo), "an internal disk");
        looks.set_local_volumes([]);
        assert!(looks.remembers(&photo));
        let mut previewed = photo.clone();
        let render_key = DevelopSettings::default().render_key();
        // Any thumbnail entry: an embedded preview's in the catalog.
        previewed.thumbnail = Some(library_index::developed_entry("k", "fp", &render_key));
        assert!(!looks.remembers(&previewed), "it has its embedded preview");
    }

    /// A tile's key (#254) waits for the photo's camera profile to settle,
    /// then names the file its own camera resolves to, and so does the job
    /// that renders it: installing the profile makes a new thumbnail.
    #[test]
    fn a_tile_keys_the_profile_its_camera_resolves_to() {
        crate::camera_profile::synthetic_profiles_for_tests();
        let mut photo = crate::library::info::tests::photo(IndexState::Indexed);
        photo.fingerprint = Some("fp".into());
        if let Some(metadata) = &mut photo.metadata {
            metadata.make = Some("Lysarkiv".into());
            metadata.model = Some("Looks Camera Y2".into());
        }
        let mut settings = DevelopSettings::default();
        settings.adjustments.light.exposure_ev = 0.5;
        settings.adjustments.profile =
            develop_settings::ProfileAdjustments::named("Lysarkiv Looks Later");
        let mut looks = Looks::new(8);
        looks.set_settings(&photo.id, settings);
        let developed = |looks: &Looks| {
            let deadline = Instant::now() + std::time::Duration::from_secs(60);
            loop {
                match looks.look(&photo) {
                    Some(look @ Look::Developed { .. }) => return look,
                    Some(Look::Pending { .. }) => {}
                    other => panic!("{other:?}"),
                }
                assert!(Instant::now() < deadline, "never settled");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let before = developed(&looks);
        crate::camera_profile::install_later_for_tests(
            "looks-later.dcp",
            "Lysarkiv Looks Later",
            "Lysarkiv Looks Camera Y2",
        );
        let after = developed(&looks);
        assert_ne!(after.key(), before.key(), "keyed on the photo's camera");
        let job = render_job(&photo, &after, &after.key(), None, true);
        assert_eq!(job.camera.as_deref(), Some("Lysarkiv Looks Camera Y2"));
        let Look::Developed { render_key, .. } = after else {
            unreachable!()
        };
        assert_eq!(
            job.settings.resolved_render_key_for(job.camera.as_deref()),
            render_key,
            "the render is kept under the key"
        );
    }
}
