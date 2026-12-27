//! Opening a large folder (#518): the grid shows the folder's first photos
//! at once, read through the photos' path index in a few milliseconds,
//! while a worker reads all of them. Reading 105,000 photos takes over a
//! second, which the window would otherwise wait for.
//!
//! Only the latest opening's worker is kept: opening another folder, or
//! the same one again, drops the older worker, so its rows can never
//! replace newer ones. A scan's snapshot of the folder is newer than the
//! worker's read and replaces it too.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use catalog_sqlite::{Library, LibraryPhoto, PhotoFilter};

use super::LibraryController;
use super::collections::Source;
use crate::worker::{self, Job, Message};

/// How many photos the grid shows before the rest are read: more than a
/// large window shows.
pub(super) const FIRST_PHOTOS: usize = 400;

/// The worker reading the folder's photos.
pub(super) struct FolderLoad {
    job: Job<Result<Vec<LibraryPhoto>, String>>,
    folder: PathBuf,
}

impl LibraryController {
    /// The photos of folder source `folder` the catalog already has, with
    /// or without its subfolders': the first [`FIRST_PHOTOS`] now, and the
    /// rest from a worker when there are more ([`Self::drain_folder_load`]).
    pub(super) fn first_folder_rows(&mut self, folder: &Path) -> Option<Vec<LibraryPhoto>> {
        self.folder_load = None;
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
            move |_| {
                Library::open(&path)
                    .and_then(|library| {
                        library.photos_in_folder(
                            volume,
                            &relative,
                            subfolders,
                            &PhotoFilter::default(),
                        )
                    })
                    .map_err(|error| error.to_string())
            },
        );
        match started {
            Ok(job) => {
                self.folder_load = Some(FolderLoad {
                    job,
                    folder: folder.to_path_buf(),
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
        if self.source != Some(Source::Folder(load.folder.clone())) {
            return false;
        }
        match result {
            Ok(rows) => {
                self.replace_rows(rows);
                self.refilter();
                true
            }
            Err(error) => {
                eprintln!("library: could not read {}: {error}", load.folder.display());
                // The first photos stay; the status no longer says more
                // are coming.
                true
            }
        }
    }
}
