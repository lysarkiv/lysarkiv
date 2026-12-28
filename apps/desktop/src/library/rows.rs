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
use std::path::{Path, PathBuf};
use std::sync::Arc;

use catalog_sqlite::{
    Availability, CaptureFacts, Culling, IndexState, LibraryPhoto, PhotoId, PhotoKeywords,
    RowFacts, VolumeId,
};
use photo_metadata::{Descriptive, DescriptiveEdits, DescriptiveRecord};

use library_index::ThumbnailRequest;

use super::LibraryController;
use super::describe::Target;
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
    /// The file name and format when the catalog's differ from what the
    /// path says, which is rare: both come from the path otherwise (#520).
    names: Option<Box<Names>>,
    pub availability: Availability,
    pub missing_when_scanned: bool,
    pub index_state: IndexState,
    pub index_message: Option<String>,
    pub culling: Culling,
    pub has_develop_state: bool,
    /// The descriptive metadata to show, search and export: the record's
    /// effective part only, shared by rows with the same (#520). What the
    /// file says and the edits are in the details, or read when an edit
    /// needs them.
    pub descriptive: Option<Arc<Descriptive>>,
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
                names: Names::of(&photo.path, &photo.file_name, &photo.format),
                availability: photo.availability,
                missing_when_scanned: photo.missing_when_scanned,
                index_state: photo.index_state,
                index_message: photo.index_message.clone(),
                culling: photo.culling,
                has_develop_state: photo.has_develop_state,
                descriptive: effective_of(photo.descriptive.as_deref()),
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
            names: Names::of(&path, &file_name, &format),
            id,
            path,
            volume,
            availability,
            missing_when_scanned,
            index_state,
            index_message,
            culling,
            has_develop_state,
            descriptive: effective_of(descriptive.as_deref()),
            keywords,
            version_count,
            buckets,
            details: None,
        }
    }

    /// The photo's file name, as the catalog has it.
    pub fn file_name(&self) -> &str {
        match &self.names {
            Some(names) => &names.file_name,
            None => path_name(&self.path),
        }
    }

    /// The photo's format (its lower-case extension), as the catalog has
    /// it.
    pub fn format(&self) -> Cow<'_, str> {
        match &self.names {
            Some(names) => Cow::Borrowed(&names.format),
            None => Cow::Owned(path_format(&self.path).to_ascii_lowercase()),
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

    /// Sets the photo's descriptive metadata to `record`'s, in its details
    /// too.
    pub(super) fn set_descriptive(&mut self, record: Option<DescriptiveRecord>) {
        self.descriptive = effective_of(record.as_ref());
        if let Some(details) = &mut self.details {
            details.descriptive = record.map(Box::new);
        }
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
        photo.file_name = self.file_name().to_owned();
        photo.format = self.format().into_owned();
        photo.availability = self.availability;
        photo.missing_when_scanned = self.missing_when_scanned;
        photo.index_state = self.index_state;
        photo.index_message.clone_from(&self.index_message);
        photo.culling = self.culling;
        photo.has_develop_state = self.has_develop_state;
        match (&mut photo.descriptive, self.descriptive.as_deref()) {
            (_, None) => photo.descriptive = None,
            (Some(record), Some(effective)) => {
                if record.effective() != effective {
                    record.set_effective(effective.clone());
                }
            }
            (record @ None, Some(effective)) => {
                let mut new = DescriptiveRecord::default();
                new.set_effective(effective.clone());
                *record = Some(Box::new(new));
            }
        }
        photo.keywords.clone_from(&self.keywords);
        photo.version_count = self.version_count;
        photo
    }

    fn agrees(&self, photo: &LibraryPhoto) -> bool {
        photo.id == self.id
            && photo.path == self.path
            && photo.volume == self.volume
            && photo.file_name == self.file_name()
            && photo.format == self.format()
            && photo.availability == self.availability
            && photo.missing_when_scanned == self.missing_when_scanned
            && photo.index_state == self.index_state
            && photo.index_message == self.index_message
            && photo.culling == self.culling
            && photo.has_develop_state == self.has_develop_state
            && photo
                .descriptive
                .as_deref()
                .map(DescriptiveRecord::effective)
                == self.descriptive.as_deref()
            && photo.keywords == self.keywords
            && photo.version_count == self.version_count
    }
}

impl RowFacts for Row {
    fn photo_id(&self) -> &PhotoId {
        &self.id
    }

    fn file_name(&self) -> &str {
        Row::file_name(self)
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
        self.descriptive.as_deref()
    }
}

/// A photo's file name and format, kept apart only when they are not what
/// its path says.
#[derive(Clone, Debug)]
struct Names {
    file_name: String,
    format: String,
}

impl Names {
    fn of(path: &Path, file_name: &str, format: &str) -> Option<Box<Self>> {
        let extension = path_format(path);
        let derived = file_name == path_name(path)
            && format.eq_ignore_ascii_case(extension)
            && !format.bytes().any(|byte| byte.is_ascii_uppercase());
        (!derived).then(|| {
            Box::new(Self {
                file_name: file_name.to_owned(),
                format: format.to_owned(),
            })
        })
    }
}

/// The file name the catalog writes for `path`.
fn path_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

/// The extension the catalog writes, lower-cased, as `path`'s format.
fn path_format(path: &Path) -> &str {
    path.extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
}

fn effective_of(record: Option<&DescriptiveRecord>) -> Option<Arc<Descriptive>> {
    record.map(|record| Arc::new(record.effective().clone()))
}

/// How many of the last different descriptive values building rows
/// compares a photo's with: photos next to each other in a folder often
/// share theirs (a shoot's creator, copyright and place).
const SHARED_RECENT: usize = 16;

/// Hands out one copy of each descriptive value seen recently.
#[derive(Default)]
pub(super) struct Shared(Vec<Arc<Descriptive>>);

impl Shared {
    pub(super) fn share(&mut self, value: &mut Option<Arc<Descriptive>>) {
        let Some(new) = value else { return };
        if let Some(at) = self.0.iter().position(|seen| **seen == **new) {
            let seen = self.0.remove(at);
            *new = Arc::clone(&seen);
            self.0.push(seen);
            return;
        }
        if self.0.len() == SHARED_RECENT {
            self.0.remove(0);
        }
        self.0.push(Arc::clone(new));
    }
}

/// The rows of `photos`, without their details, and their metadata for
/// the metadata browser.
pub(super) fn rows_of(photos: Vec<LibraryPhoto>) -> (Vec<Row>, Index) {
    let mut index = Index::default();
    let mut shared = Shared::default();
    let rows = photos
        .into_iter()
        .map(|photo| {
            let buckets = index.insert(&photo);
            let mut row = Row::new(photo, false, buckets);
            shared.share(&mut row.descriptive);
            row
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

    /// Puts this session's descriptive edits on `photos`, which may have
    /// been read before some were written.
    pub(super) fn adopt_described_photos(&self, photos: &mut [LibraryPhoto]) {
        if self.described.is_empty() {
            return;
        }
        for photo in photos {
            if let Some(edits) = self.described.get(&photo.id) {
                super::adopt_descriptive(&mut photo.descriptive, edits);
            }
        }
    }

    /// The photos of the folder worker's `rows` whose descriptive metadata
    /// was written while it read them and that have no row to keep instead
    /// (a Lightroom import's, say).
    pub(super) fn described_since_read(&self, rows: &[Row]) -> Vec<PhotoId> {
        if self.newer_rows.is_empty() {
            return Vec::new();
        }
        rows.iter()
            .filter(|row| {
                self.newer_rows.contains(&row.id)
                    && self.described.contains_key(&row.id)
                    && !self.row_of.contains_key(&row.id)
            })
            .map(|row| row.id.clone())
            .collect()
    }

    /// Reads the descriptive metadata of `ids` among `rows` again from the
    /// catalog, which has their edits.
    pub(super) fn read_described(&self, rows: &mut [Row], ids: &[PhotoId]) {
        let mut records = self.catalog_records(ids);
        if records.is_empty() {
            return;
        }
        for row in rows {
            if let Some(record) = records.remove(&row.id) {
                row.set_descriptive(record);
            }
        }
    }

    /// The descriptive records of `ids` as the catalog has them.
    pub(super) fn catalog_records(
        &self,
        ids: &[PhotoId],
    ) -> HashMap<PhotoId, Option<DescriptiveRecord>> {
        if ids.is_empty() {
            return HashMap::new();
        }
        let Ok(catalog) = &self.catalog else {
            return HashMap::new();
        };
        match catalog.photos(ids) {
            Ok(photos) => photos
                .into_iter()
                .map(|photo| (photo.id, photo.descriptive.map(|record| *record)))
                .collect(),
            Err(error) => {
                eprintln!("library: could not read photos: {error}");
                HashMap::new()
            }
        }
    }

    /// What an Info panel edit of `ids` in the source starts from: each
    /// photo's file metadata and edits, from its whole row or read from
    /// the catalog with the others.
    pub(super) fn targets_of(&self, ids: &[PhotoId]) -> Vec<Target> {
        self.photos_of(ids)
            .iter()
            .map(|photo| Target::new(&photo.id, photo.descriptive.as_deref()))
            .collect()
    }

    /// Puts `edits`, written this session, on the rows of their photos in
    /// the source.
    pub(super) fn adopt_described<'a>(
        &mut self,
        edits: impl Iterator<Item = (&'a PhotoId, &'a DescriptiveEdits)>,
    ) {
        let edits: Vec<_> = edits.collect();
        // A folder read meanwhile has them as they were.
        self.note_newer_rows(edits.iter().map(|(id, _)| *id));
        let edits: Vec<_> = edits
            .into_iter()
            .filter(|(id, _)| self.row_of.contains_key(*id))
            .collect();
        let ids: Vec<PhotoId> = edits.iter().map(|(id, _)| (*id).clone()).collect();
        let mut records: HashMap<PhotoId, Option<Box<DescriptiveRecord>>> = self
            .photos_of(&ids)
            .into_iter()
            .map(|photo| {
                let photo = photo.into_owned();
                (photo.id, photo.descriptive)
            })
            .collect();
        for (id, edits) in edits {
            let mut record = records.remove(id).flatten();
            super::adopt_descriptive(&mut record, edits);
            if let Some(&row) = self.row_of.get(id) {
                self.rows[row].set_descriptive(record.map(|record| *record));
                self.rows[row].sync();
            }
        }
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
        self.details_read += rows.len();
        for photo in photos {
            if let Some(&row) = self.row_of.get(&photo.id) {
                self.rows[row].set_details(photo);
            }
        }
        // Those the catalog no longer has keep what their rows know, rather
        // than being asked for again at every update.
        for &row in rows {
            if !self.rows[row].has_details() {
                let photo = self.rows[row].photo(None);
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

    fn described(id: &str, title: &str, edited: Option<&str>) -> LibraryPhoto {
        let file = Descriptive {
            title: Some(title.into()),
            ..Descriptive::default()
        };
        let edits = DescriptiveEdits {
            title: edited.map(Into::into),
            ..DescriptiveEdits::default()
        };
        LibraryPhoto {
            id: PhotoId::from_catalog(id),
            descriptive: Some(Box::new(DescriptiveRecord::new(file, edits))),
            ..photo()
        }
    }

    #[test]
    fn rows_with_the_same_descriptive_metadata_share_one_copy() {
        let (rows, _) = rows_of(vec![
            described("a", "Harbour", None),
            described("b", "Bridge", None),
            described("c", "Harbour", None),
        ]);
        let copy = |row: usize| rows[row].descriptive.as_ref().expect("descriptive");
        assert!(Arc::ptr_eq(copy(0), copy(2)));
        assert!(!Arc::ptr_eq(copy(0), copy(1)));
    }

    #[test]
    fn a_row_keeps_what_shows_and_its_details_the_whole_record() {
        let mut row = Row::new(
            described("a", "Harbour", Some("Bridge")),
            false,
            Default::default(),
        );
        assert_eq!(
            row.effective_descriptive().and_then(|d| d.title.as_deref()),
            Some("Bridge")
        );
        // Keywords placed after the catalog copy was read.
        Arc::make_mut(row.descriptive.as_mut().expect("descriptive")).keywords =
            vec!["Tram".into()];
        row.set_details(described("a", "Harbour", Some("Bridge")));
        let record = row
            .details()
            .and_then(|details| details.descriptive.as_deref())
            .expect("record");
        assert_eq!(record.file().title.as_deref(), Some("Harbour"));
        assert_eq!(record.edits().title.as_deref(), Some("Bridge"));
        assert_eq!(record.effective().title.as_deref(), Some("Bridge"));
        assert_eq!(record.effective().keywords, ["Tram"]);
        assert!(row.agrees(row.details().expect("details")));
    }

    #[test]
    fn a_rows_file_name_and_format_are_the_catalogs() {
        let row = Row::new(photo(), false, Default::default());
        assert!(row.names.is_none());
        assert_eq!(row.file_name(), "IMG_1.RAF");
        assert_eq!(row.format(), "raf");
        // A catalog row whose name is not its path's, kept as it is.
        let odd = LibraryPhoto {
            file_name: "other.raf".into(),
            format: "RAF".into(),
            ..photo()
        };
        let row = Row::new(odd.clone(), false, Default::default());
        assert_eq!(row.file_name(), "other.raf");
        assert_eq!(row.format(), "RAF");
        assert_eq!(row.photo(None).file_name, odd.file_name);
    }
}
