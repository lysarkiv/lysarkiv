//! Big folders (#520): the Library keeps a small [`Row`] for every photo of
//! the source, with what filters, order, stacks, select all, counts and
//! Develop stepping read, and the photo's full catalog row (its metadata,
//! thumbnail and preview entries, file identity) only for photos near the
//! screen: the grid's and the filmstrip's visible cells with a margin, and
//! the photos the window shows apart from the grid (the current one,
//! Develop's, the compare candidate). Full rows far from the screen are
//! dropped now and then; [`LibraryController::photo`] reads one from the
//! catalog when it is needed anyway.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;

use catalog_sqlite::{
    Availability, CaptureFacts, Culling, IndexState, LibraryPhoto, PhotoId, PhotoKeywords,
    RowFacts, VolumeId,
};
use photo_metadata::{Descriptive, DescriptiveRecord};

use library_index::ThumbnailRequest;

use super::LibraryController;
use super::grid::OVERSCAN_ROWS;
use super::metadata_browser::{BucketIds, Index};

/// Screens of the grid above and below the visible one whose full rows are
/// read before they show, so scrolling finds them there.
const READ_SCREENS: usize = 1;

/// Screens above and below the visible one whose full rows stay when the
/// rest are dropped.
const KEEP_SCREENS: usize = 4;

/// How many full rows are read before those far from the screen are
/// dropped again.
pub(super) const DROP_AFTER: usize = 1_000;

/// What the Library keeps of every photo of the source. Its fields are
/// [`LibraryPhoto`]'s that filters, order, stacks, counts, the Info panel's
/// edits and Develop stepping read; the rest are in [`Self::details`] while
/// the photo is near the screen.
#[derive(Clone, Debug)]
pub struct Row {
    pub id: PhotoId,
    pub path: PathBuf,
    pub volume: VolumeId,
    pub file_name: String,
    pub format: String,
    pub availability: Availability,
    pub missing_when_scanned: bool,
    pub index_state: IndexState,
    pub index_message: Option<String>,
    pub culling: Culling,
    pub has_develop_state: bool,
    pub descriptive: Option<Box<DescriptiveRecord>>,
    pub keywords: PhotoKeywords,
    pub version_count: u32,
    /// Its values in the metadata browser's columns, as numbers into the
    /// Library's [`Index`].
    pub(super) buckets: BucketIds,
    /// The whole catalog row, whose fields above are kept equal to the
    /// row's own by [`Self::sync`].
    details: Option<Box<LibraryPhoto>>,
}

impl Row {
    /// The row of `photo`, keeping the whole of it when `details`, with
    /// its metadata browser values `buckets`.
    pub(super) fn new(photo: LibraryPhoto, details: bool, buckets: BucketIds) -> Self {
        if details {
            return Self {
                id: photo.id.clone(),
                path: photo.path.clone(),
                volume: photo.volume,
                file_name: photo.file_name.clone(),
                format: photo.format.clone(),
                availability: photo.availability,
                missing_when_scanned: photo.missing_when_scanned,
                index_state: photo.index_state,
                index_message: photo.index_message.clone(),
                culling: photo.culling,
                has_develop_state: photo.has_develop_state,
                descriptive: photo.descriptive.clone(),
                keywords: photo.keywords.clone(),
                version_count: photo.version_count,
                buckets,
                details: Some(Box::new(photo)),
            };
        }
        let LibraryPhoto {
            id,
            path,
            volume,
            file_name,
            format,
            availability,
            missing_when_scanned,
            index_state,
            index_message,
            culling,
            has_develop_state,
            descriptive,
            keywords,
            version_count,
            identity: _,
            fingerprint: _,
            metadata: _,
            thumbnail: _,
            preview: _,
        } = photo;
        Self {
            id,
            path,
            volume,
            file_name,
            format,
            availability,
            missing_when_scanned,
            index_state,
            index_message,
            culling,
            has_develop_state,
            descriptive,
            keywords,
            version_count,
            buckets,
            details: None,
        }
    }

    /// The photo's whole catalog row, while it is near the screen.
    pub fn details(&self) -> Option<&LibraryPhoto> {
        let details = self.details.as_deref()?;
        debug_assert!(self.agrees(details), "{} is out of sync", self.id.as_str());
        Some(details)
    }

    /// The descriptive metadata to show, search and export.
    pub fn effective_descriptive(&self) -> Option<&Descriptive> {
        RowFacts::effective_descriptive(self)
    }

    pub fn has_details(&self) -> bool {
        self.details.is_some()
    }

    /// Keeps `photo`, the photo's row as the catalog has it, as its
    /// details, with this row's own fields, which may be newer (culling and
    /// descriptive edits written this session, a volume gone offline).
    fn set_details(&mut self, photo: LibraryPhoto) {
        self.details = Some(Box::new(self.with_own_fields(photo)));
    }

    fn drop_details(&mut self) {
        self.details = None;
    }

    /// Copies the row's fields to its details after they changed.
    pub fn sync(&mut self) {
        if let Some(details) = self.details.take() {
            self.details = Some(Box::new(self.with_own_fields(*details)));
        }
    }

    /// The whole row: its details, or `catalog`'s copy (the catalog's row
    /// with this row's own fields), or failing that the row alone.
    fn photo(&self, catalog: Option<LibraryPhoto>) -> LibraryPhoto {
        if let Some(details) = self.details() {
            return details.clone();
        }
        let photo = catalog.unwrap_or_else(|| LibraryPhoto {
            id: self.id.clone(),
            path: PathBuf::new(),
            volume: self.volume,
            file_name: String::new(),
            format: String::new(),
            availability: self.availability,
            missing_when_scanned: false,
            index_state: self.index_state,
            index_message: None,
            identity: None,
            fingerprint: None,
            metadata: None,
            thumbnail: None,
            preview: None,
            culling: Culling::default(),
            has_develop_state: false,
            descriptive: None,
            keywords: PhotoKeywords::default(),
            version_count: 1,
        });
        self.with_own_fields(photo)
    }

    fn with_own_fields(&self, mut photo: LibraryPhoto) -> LibraryPhoto {
        photo.id.clone_from(&self.id);
        photo.path.clone_from(&self.path);
        photo.volume = self.volume;
        photo.file_name.clone_from(&self.file_name);
        photo.format.clone_from(&self.format);
        photo.availability = self.availability;
        photo.missing_when_scanned = self.missing_when_scanned;
        photo.index_state = self.index_state;
        photo.index_message.clone_from(&self.index_message);
        photo.culling = self.culling;
        photo.has_develop_state = self.has_develop_state;
        photo.descriptive.clone_from(&self.descriptive);
        photo.keywords.clone_from(&self.keywords);
        photo.version_count = self.version_count;
        photo
    }

    fn agrees(&self, photo: &LibraryPhoto) -> bool {
        photo.id == self.id
            && photo.path == self.path
            && photo.volume == self.volume
            && photo.file_name == self.file_name
            && photo.format == self.format
            && photo.availability == self.availability
            && photo.missing_when_scanned == self.missing_when_scanned
            && photo.index_state == self.index_state
            && photo.index_message == self.index_message
            && photo.culling == self.culling
            && photo.has_develop_state == self.has_develop_state
            && photo.descriptive == self.descriptive
            && photo.keywords == self.keywords
            && photo.version_count == self.version_count
    }
}

impl RowFacts for Row {
    fn photo_id(&self) -> &PhotoId {
        &self.id
    }

    fn file_name(&self) -> &str {
        &self.file_name
    }

    fn availability(&self) -> Availability {
        self.availability
    }

    fn index_state(&self) -> IndexState {
        self.index_state
    }

    fn index_message(&self) -> Option<&str> {
        self.index_message.as_deref()
    }

    fn culling(&self) -> &Culling {
        &self.culling
    }

    fn keywords(&self) -> &PhotoKeywords {
        &self.keywords
    }

    fn effective_descriptive(&self) -> Option<&Descriptive> {
        self.descriptive
            .as_deref()
            .map(DescriptiveRecord::effective)
    }
}

/// The rows of `photos`, without their details, and their metadata for
/// the metadata browser.
pub(super) fn rows_of(photos: Vec<LibraryPhoto>) -> (Vec<Row>, Index) {
    let mut index = Index::default();
    let rows = photos
        .into_iter()
        .map(|photo| {
            let buckets = index.insert(&photo);
            Row::new(photo, false, buckets)
        })
        .collect();
    (rows, index)
}

/// What the thumbnail rebuilder checks of `photos`: every embedded and
/// Lightroom thumbnail of the source, on screen or not, so one the system
/// emptied from the cache is made again while its photo can be read
/// (#520 keeps whole rows only near the screen, so this is taken from the
/// photos before they become rows).
pub(super) fn thumbnail_checks(photos: &[LibraryPhoto]) -> Vec<ThumbnailRequest> {
    photos.iter().filter_map(ThumbnailRequest::of).collect()
}

impl LibraryController {
    /// Has the thumbnail rebuilder check `requests`, in place of the ones
    /// it still had to check.
    pub(super) fn check_thumbnails(&self, requests: Vec<ThumbnailRequest>) {
        if let Some(rebuilder) = &self.rebuilder {
            rebuilder.check(requests);
        }
    }

    /// A photo of the source, shown or filtered out: its whole row, read
    /// from the catalog when it is far from the screen.
    pub fn photo(&self, id: &PhotoId) -> Option<Cow<'_, LibraryPhoto>> {
        let row = &self.rows[*self.row_of.get(id)?];
        if let Some(details) = row.details() {
            return Some(Cow::Borrowed(details));
        }
        let read = self.catalog.as_ref().ok().and_then(|catalog| {
            catalog
                .photo(id)
                .map_err(|error| eprintln!("library: could not read {}: {error}", id.as_str()))
                .ok()
                .flatten()
        });
        Some(Cow::Owned(row.photo(read)))
    }

    /// The whole rows of `ids` that are in the source, in that order, those
    /// far from the screen read from the catalog together.
    pub(super) fn photos_of(&self, ids: &[PhotoId]) -> Vec<Cow<'_, LibraryPhoto>> {
        let far: Vec<PhotoId> = ids
            .iter()
            .filter(|id| {
                self.row_of
                    .get(*id)
                    .is_some_and(|&row| !self.rows[row].has_details())
            })
            .cloned()
            .collect();
        let mut read: HashMap<PhotoId, LibraryPhoto> = if far.is_empty() {
            HashMap::new()
        } else {
            self.catalog
                .as_ref()
                .ok()
                .and_then(|catalog| {
                    catalog
                        .photos(&far)
                        .map_err(|error| eprintln!("library: could not read photos: {error}"))
                        .ok()
                })
                .unwrap_or_default()
                .into_iter()
                .map(|photo| (photo.id.clone(), photo))
                .collect()
        };
        ids.iter()
            .filter_map(|id| {
                let row = &self.rows[*self.row_of.get(id)?];
                Some(match row.details() {
                    Some(details) => Cow::Borrowed(details),
                    None => Cow::Owned(row.photo(read.remove(id))),
                })
            })
            .collect()
    }

    /// The capture facts of `ids`, from their whole rows when in, the rest
    /// read from the catalog together.
    pub fn capture_facts(&self, ids: &[PhotoId]) -> HashMap<PhotoId, CaptureFacts> {
        let mut far = Vec::new();
        let mut facts = HashMap::with_capacity(ids.len());
        for id in ids {
            match self.row(id).map(Row::details) {
                Some(Some(photo)) => {
                    if let Some(metadata) = &photo.metadata {
                        facts.insert(
                            id.clone(),
                            CaptureFacts {
                                capture_time: metadata.capture_time.clone(),
                                camera: metadata.model.clone(),
                            },
                        );
                    }
                }
                Some(None) => far.push(id.clone()),
                None => {}
            }
        }
        if !far.is_empty()
            && let Ok(catalog) = &self.catalog
        {
            match catalog.capture_facts(&far) {
                Ok(read) => facts.extend(read),
                Err(error) => eprintln!("library: could not read capture times: {error}"),
            }
        }
        facts
    }

    /// The row of a photo of the source, shown or filtered out.
    pub fn row(&self, id: &PhotoId) -> Option<&Row> {
        self.row_of.get(id).map(|&row| &self.rows[row])
    }

    /// The rows the grid shows near the screen, as grid indices: the
    /// visible cells with `screens` screens above and below them.
    fn grid_window(&self, screens: usize) -> Range<usize> {
        if self.viewport.1 <= 0.0 {
            return 0..0;
        }
        let pages = screens * self.layout.rows_per_page(self.viewport.1);
        self.layout.visible_range(
            self.scroll,
            self.viewport.1,
            self.grid.len(),
            OVERSCAN_ROWS + pages,
        )
    }

    /// The photos the window shows apart from the grid's cells.
    fn pinned(&self) -> impl Iterator<Item = &PhotoId> {
        [&self.selected, &self.develop_photo, &self.compare_photo]
            .into_iter()
            .flatten()
    }

    /// Reads the whole rows of the photos near the screen that are not in
    /// yet, and drops those far from it now and then.
    pub(super) fn read_details(&mut self) {
        let mut wanted: Vec<usize> = Vec::new();
        let mut want = |row: usize, rows: &[Row]| {
            if !rows[row].has_details() {
                wanted.push(row);
            }
        };
        for index in self.grid_window(READ_SCREENS) {
            want(self.grid[index], &self.rows);
        }
        if self.develop_photo.is_some() {
            for index in self.strip.visible_range(self.grid.len()) {
                want(self.grid[index], &self.rows);
            }
        }
        for id in self.pinned() {
            if let Some(&row) = self.row_of.get(id) {
                want(row, &self.rows);
            }
        }
        if !wanted.is_empty() {
            wanted.sort_unstable();
            wanted.dedup();
            self.read_rows(&wanted);
        }
        if self.details_read >= DROP_AFTER {
            self.drop_far_details();
        }
    }

    /// Reads the whole rows of `rows` from the catalog.
    fn read_rows(&mut self, rows: &[usize]) {
        let ids: Vec<PhotoId> = rows.iter().map(|&row| self.rows[row].id.clone()).collect();
        let Ok(catalog) = &self.catalog else {
            return;
        };
        let photos = match catalog.photos(&ids) {
            Ok(photos) => photos,
            Err(error) => {
                eprintln!("library: could not read photos: {error}");
                return;
            }
        };
        self.details_read += photos.len();
        for photo in photos {
            if let Some(&row) = self.row_of.get(&photo.id) {
                self.rows[row].set_details(photo);
            }
        }
    }

    /// Drops the whole rows of the photos far from the screen.
    pub(super) fn drop_far_details(&mut self) {
        self.details_read = 0;
        let mut keep: HashSet<usize> = self
            .grid_window(KEEP_SCREENS)
            .map(|index| self.grid[index])
            .collect();
        let strip = self.strip.visible_range(self.grid.len());
        let margin = strip.len() * KEEP_SCREENS;
        let strip = strip.start.saturating_sub(margin)..(strip.end + margin).min(self.grid.len());
        keep.extend(strip.map(|index| self.grid[index]));
        keep.extend(self.pinned().filter_map(|id| self.row_of.get(id).copied()));
        for (row, photo) in self.rows.iter_mut().enumerate() {
            if !keep.contains(&row) {
                photo.drop_details();
            }
        }
    }

    /// How many photos have their whole row in, for `ui.inspect`.
    pub fn details_held(&self) -> usize {
        self.rows.iter().filter(|row| row.has_details()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use catalog_sqlite::{Flag, PhotoFilter, PhotoMetadata};

    fn photo() -> LibraryPhoto {
        LibraryPhoto {
            id: PhotoId::from_catalog("p1"),
            path: PathBuf::from("/a/IMG_1.RAF"),
            volume: VolumeId::from_catalog(1),
            file_name: "IMG_1.RAF".into(),
            format: "raf".into(),
            availability: Availability::Online,
            missing_when_scanned: false,
            index_state: IndexState::Indexed,
            index_message: None,
            identity: None,
            fingerprint: Some("fp".into()),
            metadata: Some(PhotoMetadata {
                model: Some("X-T5".into()),
                ..PhotoMetadata::default()
            }),
            thumbnail: None,
            preview: None,
            culling: Culling {
                flag: Flag::Picked,
                rating: 3,
                ..Culling::default()
            },
            has_develop_state: true,
            descriptive: None,
            keywords: PhotoKeywords::default(),
            version_count: 2,
        }
    }

    #[test]
    fn a_row_without_details_filters_as_its_photo_does() {
        let photo = photo();
        let row = Row::new(photo.clone(), false, Default::default());
        for filter in [
            PhotoFilter::default(),
            PhotoFilter {
                min_rating: 3,
                ..PhotoFilter::default()
            },
            PhotoFilter {
                min_rating: 4,
                ..PhotoFilter::default()
            },
            PhotoFilter {
                flags: vec![Flag::Rejected],
                ..PhotoFilter::default()
            },
            PhotoFilter {
                text: "img_1".into(),
                ..PhotoFilter::default()
            },
            PhotoFilter {
                text: "other".into(),
                ..PhotoFilter::default()
            },
        ] {
            assert_eq!(filter.matches(&row), filter.matches(&photo), "{filter:?}");
        }
    }

    #[test]
    fn details_follow_the_rows_own_fields() {
        let mut row = Row::new(photo(), false, Default::default());
        assert!(row.details().is_none());
        row.culling.rating = 5;
        // The catalog's copy, read before the rating was written.
        row.set_details(photo());
        let details = row.details().expect("details");
        assert_eq!(details.culling.rating, 5);
        assert_eq!(
            details
                .metadata
                .as_ref()
                .and_then(|meta| meta.model.as_deref()),
            Some("X-T5")
        );
        row.culling.flag = Flag::Rejected;
        row.sync();
        assert_eq!(row.details().expect("details").culling.flag, Flag::Rejected);
        assert_eq!(row.photo(None).culling.flag, Flag::Rejected);
    }
}
