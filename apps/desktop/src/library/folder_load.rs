//! Opening a large folder (#518): the grid shows the folder's first photos
//! at once, read through the photos' path index in a few milliseconds,
//! while a worker reads all of them. Reading 105,000 photos takes over a
//! second, which the window would otherwise wait for.
//!
//! Only the latest read's worker is kept: opening another folder, the same
//! one again, turning Include Subfolders on or off, a change to the
//! catalog (a removal, a relink, its undo) or a finished check starts a
//! new one or drops the older one, so its rows can never replace newer
//! ones. A selection waits for the whole list. A scan's snapshot
//! of the folder, or a check's, is newer than the worker's read and
//! replaces it too. Rows that change while a full list is on its way (a
//! thumbnail from Lightroom's preview, a photo indexed) are newer than the
//! list's copies, and are kept when it comes in.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use catalog_sqlite::{Library, LibraryPhoto, PhotoFilter, PhotoId};
use library_index::ThumbnailRequest;

use super::collections::Source;
use super::metadata_browser::Index;
use super::{LibraryController, Row, rows};
use crate::worker::{self, Job, Message};

/// How many photos the grid shows before the rest are read: more than a
/// large window shows.
pub(super) const FIRST_PHOTOS: usize = 400;

type Read = (Vec<Row>, Index, Vec<ThumbnailRequest>);

/// The worker reading the folder's photos.
pub(super) struct FolderLoad {
    /// The rows without their details, their metadata (#520) and what
    /// the thumbnail rebuilder checks of them.
    job: Job<Result<Read, String>>,
    folder: PathBuf,
    /// Include Subfolders, as the worker read with it.
    subfolders: bool,
    /// The scroll offset to go back to once every photo is in, and the one
    /// the first photos allowed: a reload keeps the place in a long folder
    /// unless the user scrolled meanwhile.
    scroll: Option<(f32, f32)>,
}

impl LibraryController {
    /// The photos of folder source `folder` the catalog already has, with
    /// or without its subfolders': the first [`FIRST_PHOTOS`] now, and the
    /// rest from a worker when there are more ([`Self::drain_folder_load`]).
    pub(super) fn first_folder_rows(&mut self, folder: &Path) -> Option<Vec<LibraryPhoto>> {
        self.folder_load = None;
        self.newer_rows.clear();
        let (volume, relative) = self.place_of(folder)?;
        let catalog = self.catalog.as_ref().ok()?;
        let subfolders = self.folders.subfolders;
        let first = catalog
            .first_photos_in_folder(volume, &relative, subfolders, FIRST_PHOTOS)
            .map_err(|error| eprintln!("library: could not read {}: {error}", folder.display()))
            .ok()?;
        if first.len() < FIRST_PHOTOS {
            return Some(first);
        }
        let Some(path) = self.catalog_path.clone() else {
            return self.catalog_folder_rows(folder);
        };
        let notify = Arc::clone(&self.notify);
        let started = worker::start(
            "library-folder",
            false,
            "Reading photos",
            move || notify(),
            move |progress| {
                let rows = Library::open(&path)
                    .and_then(|library| {
                        library.photos_in_folder(
                            volume,
                            &relative,
                            subfolders,
                            &PhotoFilter::default(),
                        )
                    })
                    .map(|photos| {
                        let checks = rows::thumbnail_checks(&photos);
                        let (rows, index) = rows::rows_of(photos);
                        (rows, index, checks)
                    })
                    .map_err(|error| error.to_string());
                // Read: a check can hold the worker here, before its list
                // comes in.
                progress(1, 1);
                rows
            },
        );
        match started {
            Ok(job) => {
                self.folder_load = Some(FolderLoad {
                    job,
                    folder: folder.to_path_buf(),
                    subfolders,
                    scroll: None,
                });
                Some(first)
            }
            Err(error) => {
                eprintln!("library: could not read the folder in the background: {error}");
                self.catalog_folder_rows(folder)
            }
        }
    }

    /// A newer list of the folder's photos replaces the worker's (a scan's
    /// snapshot).
    pub(super) fn forget_folder_load(&mut self) {
        self.folder_load = None;
        self.stop_noting_newer_rows();
    }

    /// Another source shows: nothing more of the folder comes.
    pub(super) fn forget_folder_lists(&mut self) {
        self.awaiting_snapshot = false;
        self.forget_folder_load();
    }

    fn stop_noting_newer_rows(&mut self) {
        if self.folder_load.is_none() && !self.awaiting_snapshot {
            self.newer_rows = HashSet::new();
        }
    }

    /// Reads folder source `folder` again (Include Subfolders turned on or
    /// off, the catalog changed, or a check finished): the first photos now
    /// and the rest from a worker, back at the same scroll offset and with
    /// the same selection once they are all in.
    /// Returns false, with no read pending, when the folder could not be
    /// read.
    pub(super) fn reload_folder_rows(&mut self, folder: &Path) -> bool {
        // Read again while a read is pending: the place it was to go back
        // to, unless the user scrolled since.
        let wanted = match self.folder_load.as_ref().and_then(|load| load.scroll) {
            Some((wanted, shown)) if self.scroll == shown => wanted,
            _ => self.scroll,
        };
        let Some(rows) = self.first_folder_rows(folder) else {
            return false;
        };
        self.replace_rows(rows);
        self.refilter();
        self.set_scroll(wanted);
        let shown = self.scroll;
        if let Some(load) = &mut self.folder_load {
            load.scroll = Some((wanted, shown));
        }
        true
    }

    /// Notes rows that changed while a full list of the folder's photos is
    /// on its way (the worker's, or the scan's snapshot), so the list's
    /// older copies do not replace them.
    pub(super) fn note_newer_rows<'a>(&mut self, photos: impl IntoIterator<Item = &'a PhotoId>) {
        if self.folder_load.is_some() || self.awaiting_snapshot {
            self.newer_rows.extend(photos.into_iter().cloned());
        }
    }

    /// Puts the rows that changed since `rows` were read in their place: a
    /// thumbnail from Lightroom's preview made meanwhile stays, rather than
    /// its tile going blank.
    pub(super) fn keep_newer_rows(&self, rows: &mut Vec<Row>, index: &mut Index) {
        let mut newer: HashMap<PhotoId, Row> = self
            .newer_rows
            .iter()
            .filter_map(|id| {
                let row = *self.row_of.get(id)?;
                Some((id.clone(), self.rows[row].clone()))
            })
            .collect();
        if newer.is_empty() {
            return;
        }
        // Their metadata browser values as the Library's index has them,
        // in the read's index.
        let mut adopt = |mut photo: Row| {
            photo.buckets = index.adopt(&self.metadata.index, photo.buckets);
            photo
        };
        for row in rows.iter_mut() {
            if let Some(photo) = newer.remove(&row.id) {
                *row = adopt(photo);
            }
        }
        // Added since they were read.
        for photo in newer.into_values() {
            rows.push(adopt(photo));
        }
    }

    /// Applies `photos` as the indexer's update of them does, for checks.
    #[doc(hidden)]
    pub fn inject_updated_photos(&mut self, photos: Vec<LibraryPhoto>) {
        self.upsert(photos);
        self.refilter();
    }

    /// Whether the folder's photos are still being read.
    pub fn reading_folder(&self) -> bool {
        self.folder_load.is_some()
    }

    /// Shows every photo of the folder once the worker has read them.
    /// Returns whether the rows changed.
    pub(super) fn drain_folder_load(&mut self) -> bool {
        let Some(load) = &self.folder_load else {
            return false;
        };
        let result = loop {
            match load.job.take(false) {
                Ok(Message::Progress(_)) => {}
                Ok(Message::Done(result)) => break result,
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => {
                    break Err("the worker stopped".to_owned());
                }
            }
        };
        let Some(load) = self.folder_load.take() else {
            return false;
        };
        if self.source != Some(Source::Folder(load.folder.clone()))
            || self.folders.subfolders != load.subfolders
        {
            self.stop_noting_newer_rows();
            return false;
        }
        match result {
            Ok((mut rows, mut index, checks)) => {
                let described = self.described_since_read(&rows);
                self.keep_newer_rows(&mut rows, &mut index);
                self.stop_noting_newer_rows();
                self.read_described(&mut rows, &described);
                self.replace_rows_indexed(rows, index);
                self.check_thumbnails(checks);
                self.refilter();
                if let Some((wanted, shown)) = load.scroll
                    && self.scroll == shown
                {
                    self.set_scroll(wanted);
                }
                true
            }
            Err(error) => {
                self.stop_noting_newer_rows();
                eprintln!("library: could not read {}: {error}", load.folder.display());
                // The first photos stay, and the selection settles on
                // them; the status no longer says more are coming.
                self.refilter();
                true
            }
        }
    }
}
