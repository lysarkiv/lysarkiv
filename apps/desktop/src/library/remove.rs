//! Delete Rejected Photos… and Remove Photo… (#316, #372): review photos
//! before removing catalog entries, moving files, or deleting permanently.
//!
//! Remove from Catalog is the folder removal's (#227 step 4) on the chosen
//! photos. Move to Trash moves each photo's files to the Trash
//! ([`library_index::trash_photos`]: the original, its XMP sidecars and the
//! JPEG of a RAW+JPEG pair), then removes from the catalog only the photos
//! whose original moved. Network shares without a Trash use a same-share
//! holding folder. Unmovable files stay where they are.
//!
//! Either is one undo step. Undoing Move to Trash moves the files back from
//! where the Trash put them, if they are still there and nothing has taken
//! their names, then restores those photos' rows (culling, settings,
//! metadata, collections, keywords and snapshots); what cannot come back
//! is reported. A few files move at once; from [`BACKGROUND_FROM`] files
//! on, the moves (and an undo's moves back) run on a worker thread with
//! their progress in the status line, and the catalog change and the undo
//! step follow on the UI thread when they are done. Undo, redo and another
//! removal wait for them, and the photos moving cannot be opened in
//! Develop. A step recorded while they move (a flag, say) stays undoable
//! in order: a Move to Trash or its redo is done when its catalog change
//! is, so it lands after that step and undo takes it back first; an undo
//! moves the history's cursor when it starts, so that step drops it as any
//! new step drops the redo branch (and if its catalog half fails, the step
//! is done again, to be undone again).
//!
//! Remove from Catalog keeps each photo's file out of later scans (an
//! exclusion of its own, until its folder is added again or the removal is
//! undone), so the next sync does not catalogue it again. A photo Move to
//! Trash removed needs none: its file is gone.
//!
//! Delete Rejected Photos… acts on every rejected photo of the source,
//! including those the filter hides (Lightroom's Delete Rejected Photos
//! does the same); the dialog says how many are hidden.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Instant;

use catalog_sqlite::{Availability, Flag, PhotoId, RemovalSummary, RemovedPhotos};
use library_index::{
    Mount, MountKey, NoTrash, PhotoFiles, ShareTrash, Trash, Trashed, TrashedPhoto, is_held,
    mount_of, photo_files, put_back, trash_photos,
};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, VecModel};

use super::relink::RemoveScope;
use super::system_trash::SystemTrash;
use super::thumbnails::Notify;
use super::{LibraryController, LibraryStep, count_label, group_digits};
use crate::{RemovalTile, RemovePhotosState};

mod holding;
mod review;
use holding::{HeldFiles, Holding, HoldingBatch};
use review::{DeletePhoto, Deletion, ReviewPhoto};

/// File names the dialog lists before "and N more".
const NAMES_SHOWN: usize = 3;

/// From this many files, moving to the Trash (or back) runs on a worker
/// thread. A move takes a few milliseconds, more on a network share.
pub const BACKGROUND_FROM: usize = 24;

/// The Trash, the open dialog and the files moving.
pub(super) struct Removing {
    trash: Arc<dyn Trash>,
    dialog: Option<RemoveDialog>,
    background_from: usize,
    job: Option<TrashJob>,
    holding: Holding,
}

/// Files moving on the worker thread.
struct TrashJob {
    work: Work,
    /// The photos moving to the Trash.
    moving: HashSet<PhotoId>,
    /// The files to move, and how many have.
    files: usize,
    done: Arc<AtomicUsize>,
    shown: usize,
    receiver: mpsc::Receiver<Moved>,
    started: Instant,
}

enum Work {
    /// Move to Trash, or its redo.
    Trash(TrashWork),
    /// An undo moving the files back.
    PutBack(TrashStep),
    Delete,
    Holding,
}

/// Photos to move to the Trash, and those that cannot go.
struct TrashWork {
    targets: Vec<Target>,
    unmoved: Vec<(PhotoId, Unmoved)>,
    /// How many photos were asked for.
    asked: usize,
    /// The step a redo moves again.
    redo: Option<TrashStep>,
    mounts: Vec<Mount>,
}

/// What the worker thread did.
enum Moved {
    Trashed(Result<Vec<io::Result<TrashedPhoto>>, String>),
    PutBack(PutBack),
    Deleted(Result<Deletion, String>),
    Holding(Result<holding::HoldingRun, String>),
}

/// The photos whose originals came back, and the files that could not.
type PutBack = (Vec<Target>, Vec<(PathBuf, io::Error)>);

/// What an undo (or redo) of Move to Trash did.
pub(super) enum TrashUndo {
    /// Done, with a note on what could not come back (or move).
    Done(Option<String>),
    /// Moving on the worker thread; the status line says so. The step
    /// is undone (or redone) when the files have moved.
    Started,
}

/// A Trash that counts the files it is given and wakes the UI thread.
struct Counted<'a> {
    trash: &'a dyn Trash,
    done: &'a AtomicUsize,
    notify: Option<&'a Notify>,
}

impl Trash for Counted<'_> {
    fn trash(&self, path: &Path) -> io::Result<PathBuf> {
        self.trash_companion(path, path)
    }

    fn trash_companion(&self, original: &Path, path: &Path) -> io::Result<PathBuf> {
        let moved = self.trash.trash_companion(original, path);
        self.done.fetch_add(1, Ordering::Relaxed);
        if let Some(notify) = self.notify {
            notify();
        }
        moved
    }
}

impl Default for Removing {
    fn default() -> Self {
        // Unit tests and ui_check never reach the user's Trash: they set a
        // folder Trash, or nothing moves.
        let trash: Arc<dyn Trash> = if crate::test_support::enabled() {
            Arc::new(NoTrash)
        } else {
            Arc::new(SystemTrash)
        };
        Self {
            trash,
            dialog: None,
            background_from: BACKGROUND_FROM,
            job: None,
            holding: Holding::default(),
        }
    }
}

/// What the dialog asks about.
struct RemoveDialog {
    photos: Vec<PhotoId>,
    title: String,
    names: String,
    note: String,
    trash_note: String,
    /// Whether any of them can go to the Trash (none after a partial
    /// failure: then only Remove from Catalog is offered).
    can_trash: bool,
    trash_label: String,
    cancel_label: String,
    review: Vec<ReviewPhoto>,
    rejected: bool,
    selected: usize,
    preview: bool,
    pending: Option<mpsc::Receiver<Vec<ReviewPhoto>>>,
    permanent: Option<Vec<DeletePhoto>>,
    result: Vec<String>,
    images: HashMap<PhotoId, slint::Image>,
}

impl Default for RemoveDialog {
    fn default() -> Self {
        Self {
            photos: Vec::new(),
            title: String::new(),
            names: String::new(),
            note: String::new(),
            trash_note: String::new(),
            can_trash: false,
            trash_label: "Move to Trash".to_owned(),
            cancel_label: "Cancel".to_owned(),
            review: Vec::new(),
            rejected: false,
            selected: 0,
            preview: false,
            pending: None,
            permanent: None,
            result: Vec::new(),
            images: HashMap::new(),
        }
    }
}

/// Which photos Remove… applies to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhotosToRemove {
    /// Every rejected photo of the source, the filter notwithstanding.
    Rejected,
    Photos(Vec<PhotoId>),
}

/// What happens to them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoveMode {
    Catalog,
    Trash,
}

impl RemoveMode {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "catalog" => Ok(Self::Catalog),
            "trash" => Ok(Self::Trash),
            other => Err(format!("`mode` is `catalog` or `trash`, not `{other}`")),
        }
    }
}

/// A Move to Trash on the undo stack.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TrashStep {
    pub label: String,
    state: Rc<RefCell<TrashState>>,
}

#[derive(Debug, PartialEq)]
struct TrashState {
    /// The photos in the Trash, with where each file went.
    moved: Vec<MovedPhoto>,
    /// Their rows, for undo.
    removed: Option<RemovedPhotos>,
    /// After an undo: the photos that came back, for redo.
    back: Vec<Target>,
}

/// A photo to move: its original and the size the catalog knows.
#[derive(Clone, Debug, PartialEq)]
struct Target {
    id: PhotoId,
    path: PathBuf,
    byte_size: Option<u64>,
    mount: Option<MountKey>,
}

#[derive(Clone, Debug, PartialEq)]
struct MovedPhoto {
    target: Target,
    /// The original first, then its companions.
    files: Vec<Trashed>,
}

/// Why a photo was not moved.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Unmoved {
    Offline,
    NoTrash,
    NotFound,
    Changed,
    Failed(String),
}

impl Unmoved {
    fn of(error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::Unsupported => Self::NoTrash,
            io::ErrorKind::NotFound => Self::NotFound,
            io::ErrorKind::InvalidData => Self::Changed,
            _ => Self::Failed(error.to_string()),
        }
    }

    fn reason(&self, count: usize) -> String {
        let their = if count == 1 { "its" } else { "their" };
        match self {
            Self::Offline => "offline".to_owned(),
            Self::NoTrash => format!("no Trash on {their} volume"),
            Self::NotFound => "file not found".to_owned(),
            Self::Changed => "changed since it was added to the archive".to_owned(),
            Self::Failed(error) => error.clone(),
        }
    }
}

/// One Move to Trash: what moved, what did not, and companions left
/// behind.
#[derive(Default)]
struct TrashRun {
    moved: Vec<MovedPhoto>,
    unmoved: Vec<(PhotoId, Unmoved)>,
    left: Vec<(PathBuf, String)>,
    removed: Option<RemovedPhotos>,
}

impl LibraryController {
    /// Uses `trash` instead of the system Trash: a folder Trash for
    /// ui_check and the control demo.
    pub fn set_trash(&mut self, trash: Arc<dyn Trash>) {
        self.removing.trash = trash;
    }

    /// Moves `files` or more on the worker thread ([`BACKGROUND_FROM`]):
    /// ui_check's way to the worker with a few.
    pub fn set_trash_background_from(&mut self, files: usize) {
        self.removing.background_from = files.max(1);
    }

    /// Whether files are moving to or from the Trash.
    pub fn trash_busy(&self) -> bool {
        self.removing.job.is_some()
    }

    /// Whether `id`'s files are moving to the Trash.
    pub fn moving_to_trash(&self, id: &PhotoId) -> bool {
        self.removing
            .job
            .as_ref()
            .is_some_and(|job| job.moving.contains(id))
    }

    /// Why `id` cannot be opened in Develop now: its files are moving.
    pub fn trash_blocker(&self, id: &PhotoId) -> Option<String> {
        self.moving_to_trash(id)
            .then(|| "that photo is moving to the Trash".to_owned())
    }

    /// An error while files are moving: undo, redo and removals wait.
    pub(crate) fn trash_idle(&self) -> Result<(), String> {
        match &self.removing.job {
            None => Ok(()),
            Some(_) => {
                Err("a file operation is still running; try again when it finishes".to_owned())
            }
        }
    }

    /// The source's rejected photos, shown or filtered out, and how many
    /// the filter hides.
    fn rejected(&self) -> (Vec<PhotoId>, usize) {
        let shown: HashSet<usize> = self.grid.iter().copied().collect();
        let mut hidden = 0;
        let ids = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, photo)| photo.culling.flag == Flag::Rejected)
            .map(|(row, photo)| {
                if !shown.contains(&row) {
                    hidden += 1;
                }
                photo.id.clone()
            })
            .collect();
        (ids, hidden)
    }

    fn rejected_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|photo| photo.culling.flag == Flag::Rejected)
            .count()
    }

    /// The photos of `which`: every one must be in the source.
    fn photos_to_remove(&self, which: &PhotosToRemove) -> Result<(Vec<PhotoId>, usize), String> {
        let (mut ids, hidden) = match which {
            PhotosToRemove::Rejected => self.rejected(),
            PhotosToRemove::Photos(ids) => (ids.clone(), 0),
        };
        if ids.is_empty() {
            return Err(match which {
                PhotosToRemove::Rejected => "no photo here is rejected".to_owned(),
                PhotosToRemove::Photos(_) => "no photo is selected".to_owned(),
            });
        }
        if let Some(stranger) = ids.iter().find(|id| self.row(id).is_none()) {
            return Err(format!(
                "photo {} is not in the grid's source",
                stranger.as_str()
            ));
        }
        let mut seen = HashSet::new();
        ids.retain(|id| seen.insert(id.clone()));
        Ok((ids, hidden))
    }

    fn deletion_mounts(&self) -> Result<Vec<Mount>, String> {
        self.mounts
            .mounts()
            .map_err(|error| format!("could not read volumes: {error}"))
    }

    fn deletion_volumes(
        &self,
    ) -> Result<BTreeMap<catalog_sqlite::VolumeId, catalog_sqlite::Volume>, String> {
        self.catalog
            .as_ref()
            .map_err(|error| format!("The archive can't be opened: {error}"))?
            .volumes()
            .map(|volumes| {
                volumes
                    .into_iter()
                    .map(|volume| (volume.id, volume))
                    .collect()
            })
            .map_err(|error| format!("could not identify the volumes in the archive: {error}"))
    }

    /// Opens the dialog for `which`.
    pub fn open_photo_removal(&mut self, which: &PhotosToRemove) -> Result<(), String> {
        self.commit_pending()?;
        self.trash_idle()?;
        let (photos, _) = self.photos_to_remove(which)?;
        let mounts = self.deletion_mounts();
        let volumes = self.deletion_volumes()?;
        let rejected = matches!(which, PhotosToRemove::Rejected);
        let mut dialog = RemoveDialog {
            photos,
            rejected,
            ..Default::default()
        };
        dialog.review = self
            .photos_of(&dialog.photos)
            .iter()
            .map(|photo| {
                ReviewPhoto::new(
                    photo,
                    rejected && !self.positions.contains_key(&photo.id),
                    match &mounts {
                        Ok(mounts) => {
                            review::photo_mount(photo, volumes.get(&photo.volume), mounts)
                        }
                        Err(error) => Err(error.clone()),
                    },
                )
            })
            .collect();
        if dialog.review.len() >= BACKGROUND_FROM
            || dialog
                .review
                .iter()
                .any(|row| row.share && row.blocker.is_none())
        {
            let rows = dialog
                .review
                .iter()
                .map(ReviewPhoto::clone_for_probe)
                .collect();
            let (send, receive) = mpsc::channel();
            let notify = Arc::clone(&self.notify);
            let trash = Arc::clone(&self.removing.trash);
            std::thread::Builder::new()
                .name("library-removal-review".to_owned())
                .spawn(move || {
                    let _ = send.send(review::probe(rows, &trash));
                    notify();
                })
                .map_err(|error| format!("could not check the photo files: {error}"))?;
            dialog.pending = Some(receive);
        } else {
            dialog.review = review::probe(dialog.review, &self.removing.trash);
        }
        self.describe_removal(&mut dialog)?;
        self.removing.holding.dialog = None;
        self.removing.dialog = Some(dialog);
        self.update_ui();
        Ok(())
    }

    fn describe_removal(&self, dialog: &mut RemoveDialog) -> Result<(), String> {
        let photos: Vec<_> = dialog
            .review
            .iter()
            .filter(|row| row.include)
            .map(|row| row.id.clone())
            .collect();
        let count = photos.len();
        let summary = self.removal_summary(&photos)?;
        let hidden = dialog
            .review
            .iter()
            .filter(|row| row.include && row.hidden)
            .count();
        dialog.title = match (dialog.rejected, count) {
            (true, 1) => "Delete 1 Rejected Photo".to_owned(),
            (true, count) => format!("Delete {} Rejected Photos", group_digits(count)),
            (false, 1) => "Remove 1 Photo".to_owned(),
            (false, count) => format!("Remove {} Photos", group_digits(count)),
        };
        let mut names = self.names(&photos);
        match hidden {
            0 => {}
            1 => names.push_str(" (1 hidden by the filter)"),
            hidden => names.push_str(&format!(" ({} hidden by the filter)", group_digits(hidden))),
        }
        dialog.names = names;
        dialog.note = catalog_note(&summary);
        dialog.photos = photos;
        if dialog.pending.is_some() {
            dialog.trash_note = "Checking the original files and their companions…".to_owned();
            return Ok(());
        }
        let trashable: HashSet<_> = dialog
            .review
            .iter()
            .filter(|row| row.trashable())
            .map(|row| &row.id)
            .collect();
        let eligible = trashable.len();
        let blocked = dialog
            .review
            .iter()
            .filter(|row| row.include && !row.eligible())
            .count();
        let without_trash = count - eligible - blocked;
        let mut trash_note = String::new();
        if eligible > 0 {
            let companions: Vec<_> = review::scope(&dialog.review)
                .iter()
                .filter(|photo| trashable.contains(&photo.id))
                .map(DeletePhoto::paths)
                .collect();
            trash_note.push_str("Move to Trash moves ");
            trash_note.push_str(if eligible == 1 && eligible == count {
                "the file"
            } else if eligible == count {
                "the files"
            } else {
                "the available files"
            });
            if let Some(going) = companion_label(&companions) {
                trash_note.push_str(", with ");
                trash_note.push_str(&going);
                trash_note.push(',');
            }
            trash_note.push_str(" to the Trash. Nothing is deleted.");
            if dialog.review.iter().any(|row| row.share && row.trashable()) {
                trash_note.push_str(" If a share has no Mac Trash, its files move to Lysarkiv’s holding folder on that share, not the Mac’s Trash.");
            }
        }
        match (blocked, blocked == count) {
            (0, _) => {}
            (_, true) => trash_note.push_str(&format!(
                "Only Remove from Archive is available. See {} above.",
                if count == 1 {
                    "the reason"
                } else {
                    "the reasons"
                }
            )),
            (1, false) => trash_note.push_str(" 1 photo can only be removed from the archive."),
            (blocked, false) => trash_note.push_str(&format!(
                " {} photos can only be removed from the archive.",
                group_digits(blocked)
            )),
        }
        if without_trash > 0 {
            trash_note.push_str(&format!(
                " No Trash is available for {}.",
                count_label(without_trash, "photo")
            ));
        }
        dialog.trash_label = if eligible != dialog.review.len() && eligible > 0 {
            format!("Move {} to Trash", group_digits(eligible))
        } else {
            "Move to Trash".to_owned()
        };
        dialog.can_trash = eligible > 0;
        dialog.trash_note = trash_note.trim().to_owned();
        Ok(())
    }

    fn drain_removal_review(&mut self) -> bool {
        let Some(dialog) = self.removing.dialog.as_mut() else {
            return false;
        };
        let Some(pending) = &dialog.pending else {
            return false;
        };
        match pending.try_recv() {
            Ok(mut review) => {
                for (new, prior) in review.iter_mut().zip(&dialog.review) {
                    new.include = prior.include;
                }
                dialog.review = review;
            }
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                for row in &mut dialog.review {
                    row.blocker = Some("Could not check this file".to_owned());
                }
            }
        }
        let mut dialog = self.removing.dialog.take().expect("review is open");
        dialog.pending = None;
        if let Err(error) = self.describe_removal(&mut dialog) {
            dialog.trash_note = error;
        }
        self.removing.dialog = Some(dialog);
        true
    }

    /// After a Move to Trash that could not move `unmoved`: asks whether
    /// to remove them from the catalog instead.
    fn offer_catalog_removal(&mut self, unmoved: &[(PhotoId, Unmoved)]) {
        let photos: Vec<PhotoId> = unmoved
            .iter()
            .filter(|(id, _)| self.row(id).is_some())
            .map(|(id, _)| id.clone())
            .collect();
        if photos.is_empty() {
            return;
        }
        let summary = match self.removal_summary(&photos) {
            Ok(summary) => summary,
            Err(error) => {
                eprintln!("library: {error}");
                return;
            }
        };
        let title = match photos.len() {
            1 => "1 Photo Was Not Moved to the Trash".to_owned(),
            count => format!("{} Photos Were Not Moved to the Trash", group_digits(count)),
        };
        self.removing.dialog = Some(RemoveDialog {
            names: self.names(&photos),
            photos,
            title,
            note: format!(
                "{}. Remove them from the archive instead? Their files stay where they are. {}",
                capitalised(&reasons(unmoved)),
                catalog_note(&summary)
            ),
            trash_note: String::new(),
            can_trash: false,
            trash_label: String::new(),
            cancel_label: "Keep".to_owned(),
            ..Default::default()
        });
    }

    fn removal_summary(&self, photos: &[PhotoId]) -> Result<RemovalSummary, String> {
        self.catalog
            .as_ref()
            .map_err(|error| format!("The archive can't be opened: {error}"))?
            .removal_summary(photos)
            .map_err(|error| format!("could not read the photos: {error}"))
    }

    /// "A.RAF, B.RAF, C.RAF and 4 more".
    fn names(&self, photos: &[PhotoId]) -> String {
        let names: Vec<&str> = photos
            .iter()
            .take(NAMES_SHOWN)
            .filter_map(|id| self.row(id).map(|photo| photo.file_name.as_str()))
            .collect();
        let more = photos.len().saturating_sub(names.len());
        match more {
            0 => names.join(", "),
            more => format!("{} and {} more", names.join(", "), group_digits(more)),
        }
    }

    /// The dialog's answer: `catalog`, `trash` or `cancel`. What it did,
    /// for the status line.
    pub fn answer_photo_removal(&mut self, answer: &str) -> Result<String, String> {
        if answer == "cancel" && self.removing.dialog.take().is_some() {
            self.update_ui();
            return Ok(String::new());
        }
        if matches!(
            answer,
            "permanent" | "confirm-permanent" | "back" | "preview"
        ) {
            return self.answer_review(answer);
        }
        let dialog = self
            .removing
            .dialog
            .as_ref()
            .ok_or("no Remove dialog is open")?;
        if dialog.permanent.is_some() || !dialog.result.is_empty() {
            return Err("finish or close the current review first".to_owned());
        }
        let mode = match answer {
            "catalog" if !dialog.photos.is_empty() => RemoveMode::Catalog,
            "catalog" => return Err("no photos are included".to_owned()),
            "trash" if dialog.can_trash => RemoveMode::Trash,
            "trash" => return Err("these photos can only be removed from the archive".to_owned()),
            other => {
                return Err(format!(
                    "`answer` is `catalog`, `trash` or `cancel`, not `{other}`"
                ));
            }
        };
        let dialog = self.removing.dialog.take().expect("open");
        let outcome = match mode {
            RemoveMode::Catalog => self.remove_photos(&dialog.photos, mode),
            RemoveMode::Trash => self.move_to_trash(&dialog.photos, &dialog.review),
        };
        self.update_ui();
        outcome
    }

    pub fn review_removal_photo(&mut self, index: usize, toggle: bool) -> Result<String, String> {
        let mut dialog = self
            .removing
            .dialog
            .take()
            .ok_or("no Remove dialog is open")?;
        let outcome = if let Some(row) = dialog.review.get_mut(index)
            && dialog.permanent.is_none()
        {
            dialog.selected = index;
            if toggle {
                row.include = !row.include;
                self.describe_removal(&mut dialog)
            } else {
                Ok(())
            }
        } else {
            Err("that photo is not in this review".to_owned())
        };
        self.removing.dialog = Some(dialog);
        self.update_ui();
        outcome.map(|()| String::new())
    }

    fn answer_review(&mut self, answer: &str) -> Result<String, String> {
        let dialog = self
            .removing
            .dialog
            .as_mut()
            .ok_or("no Remove dialog is open")?;
        match answer {
            "preview" if dialog.permanent.is_none() && !dialog.review.is_empty() => {
                dialog.preview = !dialog.preview;
            }
            "permanent"
                if dialog.permanent.is_none()
                    && dialog.review.iter().any(ReviewPhoto::eligible) =>
            {
                dialog.permanent = Some(review::scope(&dialog.review));
                dialog.preview = false;
            }
            "back" if dialog.permanent.is_some() => dialog.permanent = None,
            "confirm-permanent" if dialog.permanent.is_some() => {
                let photos = dialog.permanent.take().expect("reviewed scope");
                self.removing.dialog = None;
                let result = self.start_permanent_delete(photos);
                self.update_ui();
                return result;
            }
            _ => return Err("that choice is not available in this review".to_owned()),
        }
        self.update_ui();
        Ok(String::new())
    }

    fn start_permanent_delete(&mut self, photos: Vec<DeletePhoto>) -> Result<String, String> {
        self.trash_idle()?;
        let mounts = self.deletion_mounts()?;
        let files = photos.iter().map(|photo| 1 + photo.companions.len()).sum();
        if files < self.removing.background_from && !photos.iter().any(|photo| photo.share) {
            let catalog = self
                .catalog
                .as_ref()
                .map_err(|error| format!("The archive can't be opened: {error}"))?;
            let run = review::delete(photos, catalog, &mounts);
            return self.finish_permanent_delete(run);
        }
        let path = self
            .catalog_path()
            .ok_or("no archive location")?
            .to_path_buf();
        let moving = photos.iter().map(|photo| photo.id.clone()).collect();
        self.spawn_job(
            Work::Delete,
            moving,
            files,
            "Deleting the reviewed files…".to_owned(),
            move |_| {
                Moved::Deleted(
                    catalog_sqlite::Library::open(&path)
                        .map(|catalog| review::delete(photos, &catalog, &mounts))
                        .map_err(|error| {
                            format!("could not open the archive to check the photos: {error}")
                        }),
                )
            },
        )
    }

    fn finish_permanent_delete(&mut self, run: Deletion) -> Result<String, String> {
        let status = format!(
            "Permanently deleted {}",
            count_label(run.deleted.len(), "file")
        );
        if !run.photos.is_empty() {
            self.catalog
                .as_mut()
                .map_err(|error| format!("The archive can't be opened: {error}"))?
                .remove_photos_permanently(&run.photos)
                .map_err(|error| {
                    format!("{status}, but the archive could not be updated: {error}")
                })?;
            self.selection.retain(|id| !run.photos.contains(id));
            if self
                .selected
                .as_ref()
                .is_some_and(|id| run.photos.contains(id))
            {
                self.selected = None;
            }
            self.after_removal();
            self.previews_changed();
        }
        if !run.skipped.is_empty() {
            self.removing.dialog = Some(RemoveDialog {
                title: "Permanent Deletion Results".to_owned(),
                note: format!(
                    "{status}. {} not deleted:",
                    count_label(run.skipped.len(), "file")
                ),
                result: run
                    .skipped
                    .into_iter()
                    .map(|(path, reason)| format!("Kept {}: {reason}", path.display()))
                    .chain(
                        run.deleted
                            .into_iter()
                            .map(|path| format!("Deleted {}", path.display())),
                    )
                    .collect(),
                cancel_label: "Close".to_owned(),
                ..Default::default()
            });
        }
        Ok(status)
    }

    /// Removes `photos` (of the source) without asking: from the catalog,
    /// or to the Trash. One undo step.
    pub fn remove_photos(
        &mut self,
        photos: &[PhotoId],
        mode: RemoveMode,
    ) -> Result<String, String> {
        self.photos_to_remove(&PhotosToRemove::Photos(photos.to_vec()))?;
        match mode {
            RemoveMode::Catalog => {
                let plan = self.removal_plan(&RemoveScope::Photos(photos.to_vec()))?;
                let count = plan.photos.len();
                self.remove_from_catalog(plan)?;
                Ok(format!(
                    "Removed {} from the archive",
                    count_label(count, "photo")
                ))
            }
            RemoveMode::Trash => self.move_to_trash(photos, &[]),
        }
    }

    /// Which photos the source resolves `which` to, for the command.
    pub fn photos_for_removal(&self, which: &PhotosToRemove) -> Result<Vec<PhotoId>, String> {
        self.photos_to_remove(which).map(|(ids, _)| ids)
    }

    fn move_to_trash(
        &mut self,
        photos: &[PhotoId],
        review: &[ReviewPhoto],
    ) -> Result<String, String> {
        self.commit_pending()?;
        self.trash_idle()?;
        let mounts = self.deletion_mounts()?;
        let volumes = self.deletion_volumes()?;
        let reviewed: HashMap<_, _> = review.iter().map(|row| (&row.id, row)).collect();
        let mut targets = Vec::new();
        let mut unmoved = Vec::new();
        for id in photos {
            let photo = self.photo(id).ok_or("a photo is not in the source")?;
            let photo = &*photo;
            if let Some(row) = reviewed.get(id)
                && !row.trashable()
            {
                let reason = match photo.availability {
                    Availability::Offline => Unmoved::Offline,
                    Availability::Missing => Unmoved::NotFound,
                    Availability::Online => row
                        .blocker
                        .as_ref()
                        .map_or(Unmoved::NoTrash, |reason| Unmoved::Failed(reason.clone())),
                };
                unmoved.push((id.clone(), reason));
                continue;
            }
            match photo.availability {
                Availability::Online if photo.version_count > 1 => {
                    unmoved.push((
                        id.clone(),
                        Unmoved::Failed("other versions share this original".to_owned()),
                    ));
                }
                Availability::Online if is_held(&photo.path) => {
                    unmoved.push((
                        id.clone(),
                        Unmoved::Failed("it is already in a holding folder".to_owned()),
                    ));
                }
                Availability::Online => {
                    match review::photo_mount(photo, volumes.get(&photo.volume), &mounts) {
                        Err(error) => unmoved.push((id.clone(), Unmoved::Failed(error))),
                        Ok(Some(mount)) if mount.known_read_only() => unmoved.push((
                            id.clone(),
                            Unmoved::Failed("the volume is read-only".to_owned()),
                        )),
                        Ok(mount) => targets.push(Target {
                            id: id.clone(),
                            path: photo.path.clone(),
                            byte_size: photo.identity.as_ref().map(|identity| identity.byte_size),
                            mount: mount.map(Mount::key),
                        }),
                    }
                }
                Availability::Offline => unmoved.push((id.clone(), Unmoved::Offline)),
                Availability::Missing => unmoved.push((id.clone(), Unmoved::NotFound)),
            }
        }
        self.start_trash(TrashWork {
            targets,
            unmoved,
            asked: photos.len(),
            redo: None,
            mounts,
        })
    }

    /// Moves `work`'s photos to the Trash: at once when they are few,
    /// otherwise on the worker thread. The status line's text, or why the
    /// catalog could not follow.
    fn start_trash(&mut self, work: TrashWork) -> Result<String, String> {
        let paths: Vec<PathBuf> = work
            .targets
            .iter()
            .map(|target| target.path.clone())
            .collect();
        let network = paths
            .iter()
            .any(|path| mount_of(&work.mounts, path).is_some_and(Mount::is_network));
        let files: usize = if network {
            paths.len()
        } else {
            photo_files(&paths)
                .iter()
                .map(|files| 1 + files.companions.len())
                .sum()
        };
        let photos: Vec<(PathBuf, Option<u64>)> = work
            .targets
            .iter()
            .map(|target| (target.path.clone(), target.byte_size))
            .collect();
        let trash = Arc::clone(&self.removing.trash);
        let mounts = work.mounts.clone();
        if files < self.removing.background_from && !network {
            let started = Instant::now();
            let results = trash_photos(trash.as_ref(), &photos);
            return self.trashed(work, results, started);
        }
        let status = moving_status(work.targets.len(), 0, files);
        let notify = Arc::clone(&self.notify);
        let moving = work
            .targets
            .iter()
            .map(|target| target.id.clone())
            .collect();
        let catalog = self
            .catalog_path()
            .ok_or("no archive location")?
            .to_path_buf();
        let targets = work.targets.clone();
        self.spawn_job(Work::Trash(work), moving, files, status, move |done| {
            let run = |dest: &dyn Trash| {
                trash_photos(
                    &Counted {
                        trash: dest,
                        done,
                        notify: Some(&notify),
                    },
                    &photos,
                )
            };
            let results = if network {
                HoldingBatch::open(&catalog, &targets)
                    .map(|journal| run(&ShareTrash::new(trash.as_ref(), &mounts, &journal)))
            } else {
                Ok(run(trash.as_ref()))
            };
            notify();
            Moved::Trashed(results)
        })
    }

    /// Runs `moves` on the worker thread; its result comes back through
    /// [`Self::drain_trash`].
    fn spawn_job(
        &mut self,
        work: Work,
        moving: HashSet<PhotoId>,
        files: usize,
        status: String,
        moves: impl FnOnce(&AtomicUsize) -> Moved + Send + 'static,
    ) -> Result<String, String> {
        let (sender, receiver) = mpsc::channel();
        let done = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&done);
        let notify = Arc::clone(&self.notify);
        let spawned = std::thread::Builder::new()
            .name("library-trash".to_owned())
            .spawn(move || {
                let _ = sender.send(moves(&counter));
                notify();
            });
        if let Err(error) = spawned {
            return Err(format!("could not start moving the files: {error}"));
        }
        self.removing.job = Some(TrashJob {
            work,
            moving,
            files,
            done,
            shown: 0,
            receiver,
            started: Instant::now(),
        });
        // The photos moving are not developable while they move.
        self.invalidate_sequence();
        self.notice = Some(status.clone());
        self.update_ui();
        Ok(status)
    }

    /// Applies what the worker thread did: progress in the status line
    /// while it moves, then the catalog change and the undo step.
    pub(super) fn drain_trash(&mut self) -> bool {
        let reviewed = self.drain_removal_review();
        let Some(job) = self.removing.job.as_mut() else {
            return reviewed;
        };
        let moved = match job.receiver.try_recv() {
            Ok(moved) => moved,
            Err(mpsc::TryRecvError::Empty) => {
                let done = job.done.load(Ordering::Relaxed);
                if done == job.shown {
                    return reviewed;
                }
                job.shown = done;
                self.notice = Some(match &job.work {
                    Work::Trash(work) => moving_status(work.targets.len(), done, job.files),
                    Work::PutBack(step) => putting_back_status(step, done, job.files),
                    Work::Delete => "Deleting the reviewed files…".to_owned(),
                    Work::Holding => self
                        .notice
                        .clone()
                        .unwrap_or_else(|| "Working on Deleted Photos…".to_owned()),
                });
                return true;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                let job = self.removing.job.take().expect("a job");
                if let Work::PutBack(step) = job.work {
                    self.now_done(step);
                }
                self.invalidate_sequence();
                self.notice = Some("the file operation stopped unexpectedly".to_owned());
                self.update_ui();
                return true;
            }
        };
        let job = self.removing.job.take().expect("a job");
        self.invalidate_sequence();
        let status = match (job.work, moved) {
            (Work::Trash(work), Moved::Trashed(results)) => {
                let redo = work.redo.clone();
                let outcome = results.and_then(|results| self.trashed(work, results, job.started));
                match (redo, outcome) {
                    (None, outcome) => outcome.unwrap_or_else(|error| error),
                    (Some(step), Ok(note)) => {
                        let label = step.label.clone();
                        self.now_done(step);
                        format!("Redid {}", noted(label, (!note.is_empty()).then_some(note)))
                    }
                    (Some(step), Err(error)) => {
                        format!("Could not redo {}: {error}", step.label)
                    }
                }
            }
            (Work::PutBack(step), Moved::PutBack(put_back)) => {
                eprintln!(
                    "library: put back {} photos from the Trash in {} ms",
                    put_back.0.len(),
                    job.started.elapsed().as_millis()
                );
                match self.put_back_done(&step, put_back) {
                    Ok(note) => {
                        self.previews_changed();
                        format!("Undid {}", noted(step.label.clone(), note))
                    }
                    Err(error) => {
                        self.now_done(step);
                        format!("{error}; Undo can try again")
                    }
                }
            }
            (Work::Delete, Moved::Deleted(result)) => result
                .and_then(|run| self.finish_permanent_delete(run))
                .unwrap_or_else(|error| error),
            (Work::Holding, Moved::Holding(result)) => self.finish_holding(result),
            _ => unreachable!("each job sends its own result"),
        };
        self.notice = Some(status);
        self.update_ui();
        true
    }

    /// Makes `step` (the redo step at the cursor) done: a redo on the
    /// worker thread that finished, or one whose undo there failed (it is
    /// to be undone again). When a step recorded while the files moved
    /// dropped it, it is recorded anew, after that step: its catalog
    /// change came after it, so undo takes it back first.
    fn now_done(&mut self, step: TrashStep) {
        let current = matches!(
            self.history.redo_step(),
            Some(LibraryStep::Trash(top)) if Rc::ptr_eq(&top.state, &step.state)
        );
        if current {
            self.history.redone();
        } else {
            self.record_step(LibraryStep::Trash(step));
        }
    }

    /// The catalog half of a Move to Trash (or its redo) once `results`
    /// are in: removes the photos whose originals moved and records (or
    /// re-arms) the undo step. The status line's text (a redo's note), or
    /// why the catalog could not follow. A redo that moved nothing keeps
    /// its photos to move: undoing it does nothing, and redo tries again.
    fn trashed(
        &mut self,
        work: TrashWork,
        results: Vec<io::Result<TrashedPhoto>>,
        started: Instant,
    ) -> Result<String, String> {
        let TrashWork {
            targets,
            mut unmoved,
            asked,
            redo,
            mounts,
        } = work;
        eprintln!(
            "library: moved {} of {} photos to the Trash in {} ms",
            results.iter().filter(|result| result.is_ok()).count(),
            asked,
            started.elapsed().as_millis()
        );
        let mut run = self.remove_trashed(&targets, results, &mounts)?;
        unmoved.append(&mut run.unmoved);
        let moved = run.moved.len();
        let files: usize = run.moved.iter().map(|photo| photo.files.len()).sum();
        let held = run
            .moved
            .iter()
            .flat_map(|photo| &photo.files)
            .filter(|file| is_held(&file.trashed))
            .count();
        if let Some(removed) = run.removed.take() {
            let gone: HashSet<&PhotoId> = run.moved.iter().map(|photo| &photo.target.id).collect();
            self.selection.retain(|id| !gone.contains(id));
            if self.selected.as_ref().is_some_and(|id| gone.contains(id)) {
                self.selected = None;
            }
            match &redo {
                Some(step) => {
                    let mut state = step.state.borrow_mut();
                    state.back.clear();
                    state.removed = Some(removed);
                    state.moved = std::mem::take(&mut run.moved);
                }
                None => {
                    let label = format!("Move to Trash ({})", title_count(moved));
                    self.record_step(LibraryStep::Trash(TrashStep {
                        label,
                        state: Rc::new(RefCell::new(TrashState {
                            moved: std::mem::take(&mut run.moved),
                            removed: Some(removed),
                            back: Vec::new(),
                        })),
                    }));
                }
            }
            self.after_removal();
        }
        if redo.is_some() {
            let mut note = Vec::new();
            if !unmoved.is_empty() {
                note.push(format!(
                    "{} could not be moved ({})",
                    count_label(unmoved.len(), "photo"),
                    reasons(&unmoved)
                ));
            }
            if !run.left.is_empty() {
                note.push(left_note(&run.left).trim_start_matches("; ").to_owned());
            }
            self.update_ui();
            return Ok(note.join("; "));
        }
        let all_held = held > 0 && held == files;
        let mut status = match (moved, all_held) {
            (0, _) => "Moved no photo to the Trash".to_owned(),
            (moved, false) => format!("Moved {} to the Trash", count_label(moved, "photo")),
            (moved, true) => format!(
                "Moved {} to Lysarkiv’s holding folder on the share, not the Mac’s Trash",
                count_label(moved, "photo")
            ),
        };
        if files > moved {
            status.push_str(&format!(
                " (with {} that went with them)",
                count_label(files - moved, "file")
            ));
        }
        if held > 0 && !all_held {
            status.push_str(&format!(
                "; {} moved to Lysarkiv’s holding folder on the share, not the Mac’s Trash",
                count_label(held, "file")
            ));
        }
        if !unmoved.is_empty() {
            status.push_str(&format!(
                "; {} could not be moved ({})",
                group_digits(unmoved.len()),
                reasons(&unmoved)
            ));
        }
        if !run.left.is_empty() {
            status.push_str(&left_note(&run.left));
        }
        if !unmoved.is_empty() {
            self.offer_catalog_removal(&unmoved);
        }
        self.update_ui();
        Ok(status)
    }

    /// Removes from the catalog the photos of `targets` whose originals
    /// moved (`results`). If the catalog cannot remove them, their files
    /// are put back.
    fn remove_trashed(
        &mut self,
        targets: &[Target],
        results: Vec<io::Result<TrashedPhoto>>,
        mounts: &[Mount],
    ) -> Result<TrashRun, String> {
        let mut run = TrashRun::default();
        for (target, result) in targets.iter().zip(results) {
            match result {
                Ok(photo) => {
                    run.left.extend(photo.left);
                    run.moved.push(MovedPhoto {
                        target: target.clone(),
                        files: photo.moved,
                    });
                }
                Err(error) => {
                    eprintln!(
                        "library: did not move {} to the Trash: {error}",
                        target.path.display()
                    );
                    run.unmoved.push((target.id.clone(), Unmoved::of(&error)));
                }
            }
        }
        let attempted: Vec<PhotoId> = targets
            .iter()
            .filter(|target| mount_of(mounts, &target.path).is_some_and(Mount::is_network))
            .map(|target| target.id.clone())
            .collect();
        let ids: Vec<PhotoId> = run
            .moved
            .iter()
            .map(|photo| photo.target.id.clone())
            .collect();
        let held = run
            .moved
            .iter()
            .filter_map(|photo| {
                let files = match HeldFiles::recorded(photo, mounts) {
                    Ok(Some(files)) => files,
                    Ok(None) => return None,
                    Err(error) => return Some(Err(error)),
                };
                let mut files = files;
                let encoded = if let Some(previous) = self
                    .removing
                    .holding
                    .entries
                    .iter()
                    .find(|entry| entry.id == photo.target.id)
                {
                    files
                        .include_remaining(&previous.held)
                        .and_then(|()| files.encode())
                } else {
                    files.encode()
                };
                Some(encoded.map(|files| (photo.target.id.clone(), files)))
            })
            .collect::<Result<Vec<_>, String>>();
        let removed = held.and_then(|held| {
            self.catalog
                .as_mut()
                .map_err(|error| format!("The archive can't be opened: {error}"))
                .and_then(|catalog| {
                    catalog
                        .remove_photos_into_holding(&ids, &held, &attempted)
                        .map_err(|error| format!("could not remove the photos: {error}"))
                })
        });
        match removed {
            Ok(removed) => {
                if !run.moved.is_empty() {
                    run.removed = Some(removed);
                }
                self.refresh_held_photos();
                Ok(run)
            }
            Err(error) => {
                let (_, problems) = put_all_back(&run.moved, mounts, &|| {});
                Err(if problems.is_empty() {
                    format!("{error}; their files were put back")
                } else {
                    format!("{error}; {}", problem_note(&problems))
                })
            }
        }
    }

    /// Moves a Move to Trash's files back (on the worker thread when there
    /// are many) and restores the rows of the photos whose originals came
    /// back.
    pub(super) fn undo_trash(&mut self, step: &TrashStep) -> Result<TrashUndo, String> {
        self.trash_idle()?;
        let moved = step.state.borrow().moved.clone();
        let mounts = self.deletion_mounts()?;
        let files: usize = moved.iter().map(|photo| photo.files.len()).sum();
        if files < self.removing.background_from
            && !moved
                .iter()
                .flat_map(|photo| &photo.files)
                .any(|file| is_held(&file.trashed))
        {
            let put_back = put_all_back(&moved, &mounts, &|| {});
            return self.put_back_done(step, put_back).map(TrashUndo::Done);
        }
        let status = putting_back_status(step, 0, files);
        let notify = Arc::clone(&self.notify);
        self.spawn_job(
            Work::PutBack(step.clone()),
            HashSet::new(),
            files,
            status,
            move |done| {
                let progress = || {
                    done.fetch_add(1, Ordering::Relaxed);
                    notify();
                };
                Moved::PutBack(put_all_back(&moved, &mounts, &progress))
            },
        )?;
        Ok(TrashUndo::Started)
    }

    /// Restores the rows of the photos whose originals came back. If that
    /// fails the step stays to be undone again: the files already back
    /// count as put back then. A note on what could not come back.
    fn put_back_done(
        &mut self,
        step: &TrashStep,
        (back, problems): PutBack,
    ) -> Result<Option<String>, String> {
        let mut state = step.state.borrow_mut();
        if state.moved.is_empty() {
            // A redo that moved nothing: its photos are already here (and
            // stay its to move).
            return Ok(None);
        }
        let ids: Vec<PhotoId> = back.iter().map(|target| target.id.clone()).collect();
        let restored = if let Some(removed) = &state.removed
            && !ids.is_empty()
        {
            self.catalog
                .as_mut()
                .map_err(|error| format!("The archive can't be opened: {error}"))
                .and_then(|catalog| {
                    catalog
                        .restore_trashed(&removed.only(&ids))
                        .map(|restored| restored.conflicts)
                        .map_err(|error| {
                            format!(
                                "the files were put back, but their photos could not be: {error}"
                            )
                        })
                })
        } else {
            Ok(Vec::new())
        };
        self.finish_holding_undo(&state.moved, &problems)?;
        let conflicts = restored?;
        let lost = state.moved.len() - back.len();
        state.back = back;
        state.moved.clear();
        state.removed = None;
        drop(state);
        self.catalog_changed();
        let mut note = Vec::new();
        if lost > 0 {
            note.push(format!(
                "{} could not come back",
                count_label(lost, "photo")
            ));
        }
        if !problems.is_empty() {
            note.push(problem_note(&problems));
        }
        note.extend(conflict_note(&conflicts));
        Ok((!note.is_empty()).then(|| note.join("; ")))
    }

    /// Moves the photos an undo brought back to the Trash again: at once
    /// (with a note on what could not move), or on the worker thread.
    pub(super) fn redo_trash(&mut self, step: &TrashStep) -> Result<TrashUndo, String> {
        self.trash_idle()?;
        let targets = step.state.borrow().back.clone();
        if targets.is_empty() {
            // Its undo brought nothing back.
            return Ok(TrashUndo::Done(Some(
                "nothing was left to move to the Trash".to_owned(),
            )));
        }
        let asked = targets.len();
        let mounts = self.deletion_mounts()?;
        let mut unmoved = Vec::new();
        let catalog = self
            .catalog
            .as_ref()
            .map_err(|error| format!("The archive can't be opened: {error}"))?;
        let mut valid = Vec::new();
        for target in targets {
            let mount = mount_of(&mounts, &target.path);
            let photo = catalog
                .photo(&target.id)
                .map_err(|error| format!("could not check the photo: {error}"))?;
            let problem = match photo {
                Some(photo) if photo.version_count > 1 => Some(Unmoved::Failed(
                    "other versions share this original".to_owned(),
                )),
                Some(photo)
                    if photo.availability == Availability::Missing
                        && mount.map(Mount::key) == target.mount =>
                {
                    Some(Unmoved::NotFound)
                }
                Some(photo)
                    if photo.availability != Availability::Online
                        || mount.map(Mount::key) != target.mount =>
                {
                    Some(Unmoved::Offline)
                }
                Some(photo) if photo.path != target.path => Some(Unmoved::Changed),
                Some(_) if mount.is_some_and(Mount::known_read_only) => {
                    Some(Unmoved::Failed("the volume is read-only".to_owned()))
                }
                Some(_) => None,
                None => Some(Unmoved::NotFound),
            };
            if let Some(problem) = problem {
                unmoved.push((target.id, problem));
            } else {
                valid.push(target);
            }
        }
        let status = self.start_trash(TrashWork {
            targets: valid,
            unmoved,
            asked,
            redo: Some(step.clone()),
            mounts,
        })?;
        Ok(if self.removing.job.is_some() {
            TrashUndo::Started
        } else {
            TrashUndo::Done((!status.is_empty()).then_some(status))
        })
    }

    pub(super) fn cache_removal_thumbnails(&mut self, wanted: &mut HashSet<String>) {
        let Some(dialog) = &mut self.removing.dialog else {
            return;
        };
        for row in &dialog.review {
            if dialog.images.contains_key(&row.id) {
                continue;
            }
            if let Some(&index) = self.row_of.get(&row.id)
                && let Some(photo) = self.rows[index].details()
                && let Some(image) =
                    self.looks
                        .review_thumbnail(photo, self.loader.as_ref(), wanted)
            {
                dialog.images.insert(row.id.clone(), image);
            }
        }
    }

    /// The dialog, and the menu's counts.
    pub(super) fn publish_removal(&self, app: &crate::AppWindow) {
        let state = app.global::<RemovePhotosState>();
        let on_stage = !app.global::<crate::LibraryState>().get_active();
        let selected = if on_stage {
            usize::from(self.develop_photo.is_some())
        } else {
            self.selection.len()
        };
        state.set_selected(i32::try_from(selected).unwrap_or(i32::MAX));
        state.set_rejected(i32::try_from(self.rejected_count()).unwrap_or(i32::MAX));
        let holding = &self.removing.holding;
        state.set_holding_summary(holding.summary().into());
        if let Some(sheet) = &holding.dialog {
            let mounts = self.deletion_mounts().unwrap_or_else(|error| {
                eprintln!("library: {error}");
                Vec::new()
            });
            let (mode, title, note) = match sheet {
                holding::Sheet::Review => (
                    "holding",
                    "Deleted Photos on Shares",
                    if holding.entries.is_empty() {
                        "No deleted files are recorded for this archive."
                    } else {
                        "These files are held on the share, not in the Mac’s Trash. You can put them back while they are still there."
                    },
                ),
                holding::Sheet::Confirm(_) => (
                    "empty",
                    "Empty Deleted Photos?",
                    "This permanently deletes the reviewed holding-folder files from connected, writable shares. Undo cannot restore them.",
                ),
                holding::Sheet::Report(_) => ("holding-result", "Deleted Photos Results", ""),
            };
            state.set_mode(mode.into());
            state.set_title(title.into());
            state.set_names("".into());
            state.set_note(note.into());
            state.set_trash_note("".into());
            state.set_tiles(ModelRc::default());
            state.set_lines(string_model(holding.details(&mounts)));
            state.set_can_trash(false);
            state.set_can_catalog(false);
            state.set_can_manage_holding(holding.can_manage(&mounts));
            state.set_preview(false);
            state.set_preview_image(slint::Image::default());
            state.set_cancel_label(
                if mode == "holding-result" {
                    "Close"
                } else {
                    "Cancel"
                }
                .into(),
            );
            state.set_open(true);
            return;
        }
        let Some(dialog) = &self.removing.dialog else {
            state.set_open(false);
            state.set_tiles(ModelRc::default());
            state.set_lines(ModelRc::default());
            return;
        };
        if let Some(plan) = &dialog.permanent {
            let hidden = plan.iter().filter(|photo| photo.hidden).count();
            let files = plan.iter().map(|photo| 1 + photo.companions.len()).sum();
            let companions =
                companion_label(&plan.iter().map(DeletePhoto::paths).collect::<Vec<_>>());
            let mut note = format!(
                "Permanently delete {} in {}{}? Undo cannot restore these files.",
                count_label(files, "file"),
                count_label(plan.len(), "photo"),
                if hidden > 0 {
                    format!(", including {} hidden by the filter", group_digits(hidden))
                } else {
                    String::new()
                },
            );
            if let Some(companions) = companions {
                note.push_str(&format!(" This includes {companions}."));
            }
            if plan.iter().any(|photo| photo.share) {
                note.push_str(" Some shares have their own recycle bin, but Lysarkiv cannot detect it or count on it.");
            }
            state.set_mode("confirm".into());
            state.set_title("Delete Permanently?".into());
            state.set_names("".into());
            state.set_note(note.into());
            state.set_trash_note("".into());
            state.set_lines(string_model(plan.iter().flat_map(|photo| {
                std::iter::once(format!(
                    "{}{}",
                    photo.original.path.display(),
                    if photo.hidden {
                        " (hidden by filter)"
                    } else {
                        ""
                    }
                ))
                .chain(
                    photo
                        .companions
                        .iter()
                        .map(|file| format!("    {}", file.path.display())),
                )
            })));
        } else {
            state.set_mode(
                if dialog.result.is_empty() {
                    "review"
                } else {
                    "result"
                }
                .into(),
            );
            state.set_title(dialog.title.as_str().into());
            state.set_names(if dialog.review.is_empty() {
                dialog.names.as_str().into()
            } else {
                "".into()
            });
            state.set_note(dialog.note.as_str().into());
            state.set_trash_note(dialog.trash_note.as_str().into());
            state.set_lines(string_model(dialog.result.clone()));
        }
        let scope = review::scope(&dialog.review);
        let scope: BTreeMap<_, _> = scope
            .into_iter()
            .map(|photo| (photo.id.clone(), photo))
            .collect();
        state.set_tiles(ModelRc::new(VecModel::from(
            dialog
                .review
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let mut details = Vec::new();
                    if row.hidden {
                        details.push("Hidden by filter".to_owned());
                    }
                    if let Some(blocker) = &row.blocker {
                        details.push(blocker.clone());
                    } else if dialog.pending.is_none() {
                        details.push(
                            match (row.has_trash, row.share) {
                                (Some(true), _) => "Mac Trash available",
                                (Some(false), true) => {
                                    "No Mac Trash, Lysarkiv holding folder on this share"
                                }
                                (Some(false), false) => "No Trash on this volume",
                                (None, true) => {
                                    "Mac Trash unconfirmed, Lysarkiv holding folder if unavailable"
                                }
                                (None, false) => "Mac Trash availability unconfirmed",
                            }
                            .to_owned(),
                        );
                    }
                    if let Some(photo) = scope.get(&row.id) {
                        details.extend(photo.companions.iter().map(|file| file_name(&file.path)));
                    } else {
                        details.extend(row.files.iter().skip(1).map(|file| file_name(&file.path)));
                    }
                    details.extend(
                        row.unapproved
                            .iter()
                            .map(|(path, reason)| format!("{} stays: {reason}", file_name(path))),
                    );
                    RemovalTile {
                        name: file_name(&row.path).into(),
                        details: details.join("\n").into(),
                        image: dialog.images.get(&row.id).cloned().unwrap_or_default(),
                        included: row.include,
                        selected: index == dialog.selected,
                    }
                })
                .collect::<Vec<_>>(),
        )));
        state.set_preview(dialog.preview);
        let preview = dialog.review.get(dialog.selected);
        state.set_preview_image(
            preview
                .and_then(|row| dialog.images.get(&row.id))
                .cloned()
                .unwrap_or_default(),
        );
        state.set_preview_label(
            preview
                .map(|row| file_name(&row.path))
                .unwrap_or_default()
                .into(),
        );
        state.set_can_trash(dialog.can_trash);
        state.set_can_catalog(!dialog.photos.is_empty());
        state.set_trash_label(dialog.trash_label.as_str().into());
        state.set_catalog_label(
            if !dialog.review.is_empty() && dialog.photos.len() != dialog.review.len() {
                format!("Remove {} from Archive", group_digits(dialog.photos.len())).into()
            } else {
                "Remove from Archive".into()
            },
        );
        state.set_permanent_label(if scope.is_empty() {
            "".into()
        } else if scope.len() != dialog.review.len() {
            format!("Delete {} Permanently…", group_digits(scope.len())).into()
        } else {
            "Delete Permanently…".into()
        });
        state.set_cancel_label(dialog.cancel_label.as_str().into());
        state.set_open(true);
    }

    /// `ui.inspect`'s `remove_photos`.
    pub fn inspect_removal(&self) -> Value {
        let dialog = self.removing.dialog.as_ref().map(|dialog| {
            json!({
                "title": dialog.title,
                "names": dialog.names,
                "note": dialog.note,
                "trash_note": dialog.trash_note,
                "can_trash": dialog.can_trash,
                "trash_label": dialog.trash_label,
                "cancel_label": dialog.cancel_label,
                "photos": dialog.photos.iter().map(PhotoId::as_str).collect::<Vec<_>>(),
                "tiles": dialog.review.iter().map(|row| json!({
                    "id": row.id.as_str(), "path": row.path, "hidden": row.hidden, "included": row.include,
                    "blocker": row.blocker, "share": row.share, "has_trash": row.has_trash,
                    "files": row.files.iter().map(|file| &file.path).collect::<Vec<_>>(),
                    "has_thumbnail": dialog.images.contains_key(&row.id),
                })).collect::<Vec<_>>(),
                "preview": dialog.preview,
                "checking": dialog.pending.is_some(),
                "permanent": dialog.permanent.as_ref().map(|photos| photos.iter().map(|photo| {
                    json!({"original": photo.original.path, "hidden": photo.hidden,
                        "companions": photo.companions.iter().map(|file| &file.path).collect::<Vec<_>>()})
                }).collect::<Vec<_>>()),
                "result": dialog.result,
            })
        });
        let holding = &self.removing.holding;
        let held_open = holding.dialog.is_some();
        json!({
            "open": dialog.is_some() || held_open,
            "dialog": dialog,
            "rejected": self.rejected_count(),
            "holding": {
                "open": held_open,
                "summary": holding.summary(),
                "details": if held_open { holding.details(&self.deletion_mounts().unwrap_or_default()) } else { Vec::new() },
            },
        })
    }
}

fn string_model(strings: impl IntoIterator<Item = String>) -> ModelRc<slint::SharedString> {
    ModelRc::new(VecModel::from(
        strings
            .into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ))
}

/// Moves every file of `moved` back, each photo's original first, calling
/// `progress` after each. The photos whose originals came back, and the
/// files that could not.
fn put_all_back(moved: &[MovedPhoto], mounts: &[Mount], progress: &dyn Fn()) -> PutBack {
    let mut back = Vec::new();
    let mut problems = Vec::new();
    for photo in moved {
        let mut original_back = false;
        for (index, file) in photo.files.iter().enumerate() {
            let result = if is_held(&file.trashed) {
                mount_of(mounts, &file.trashed)
                    .filter(|mount| {
                        mount.is_network()
                            && !mount.read_only
                            && Some(mount.key()) == photo.target.mount
                    })
                    .ok_or_else(|| io::Error::other("the holding share is offline or read-only"))
                    .and_then(|mount| {
                        let relative = file
                            .trashed
                            .strip_prefix(&mount.path)
                            .map_err(io::Error::other)?;
                        let original = file
                            .original
                            .strip_prefix(&mount.path)
                            .map_err(io::Error::other)?;
                        library_index::held_path(&mount.path, relative)?;
                        library_index::original_path(&mount.path, original)?;
                        put_back(file)
                    })
            } else {
                put_back(file)
            };
            progress();
            match result {
                Ok(()) => original_back |= index == 0,
                Err(error) => {
                    eprintln!(
                        "library: could not put {} back from {}: {error}",
                        file.original.display(),
                        file.trashed.display()
                    );
                    problems.push((file.original.clone(), error));
                }
            }
        }
        if original_back {
            back.push(photo.target.clone());
        }
    }
    (back, problems)
}

/// "2 files could not be put back: A.RAF (no longer in the Trash), …".
fn problem_note(problems: &[(PathBuf, io::Error)]) -> String {
    let listed: Vec<String> = problems
        .iter()
        .take(NAMES_SHOWN)
        .map(|(path, error)| format!("{} ({error})", file_name(path)))
        .collect();
    let more = problems.len() - listed.len();
    format!(
        "{} could not be put back: {}{}",
        count_label(problems.len(), "file"),
        listed.join(", "),
        if more > 0 {
            format!(" and {} more", group_digits(more))
        } else {
            String::new()
        }
    )
}

/// "Moving 120 photos to the Trash… 40 of 360 files".
fn moving_status(photos: usize, done: usize, files: usize) -> String {
    if done > files {
        return format!(
            "Moving {} to the Trash… {} files checked",
            count_label(photos, "photo"),
            group_digits(done)
        );
    }
    format!(
        "Moving {} to the Trash… {} of {} files",
        count_label(photos, "photo"),
        group_digits(done),
        group_digits(files)
    )
}

/// "Putting 120 photos back from the Trash… 40 of 360 files".
fn putting_back_status(step: &TrashStep, done: usize, files: usize) -> String {
    format!(
        "Putting {} back from the Trash… {} of {} files",
        count_label(step.state.borrow().moved.len(), "photo"),
        group_digits(done),
        group_digits(files)
    )
}

/// Names the photos that could not come back from a catalog snapshot.
pub(super) fn conflict_note(conflicts: &[String]) -> Option<String> {
    if conflicts.is_empty() {
        return None;
    }
    let listed: Vec<&str> = conflicts
        .iter()
        .take(NAMES_SHOWN)
        .map(String::as_str)
        .collect();
    let more = conflicts.len() - listed.len();
    Some(format!(
        "{} could not come back: {}{}",
        count_label(conflicts.len(), "photo"),
        listed.join(", "),
        if more > 0 {
            format!(" and {} more", group_digits(more))
        } else {
            String::new()
        }
    ))
}

/// "; 1 file that goes with them stayed: A.xmp (…)".
fn left_note(left: &[(PathBuf, String)]) -> String {
    let listed: Vec<String> = left
        .iter()
        .take(NAMES_SHOWN)
        .map(|(path, error)| format!("{} ({error})", file_name(path)))
        .collect();
    format!(
        "; {} that went with them stayed where {}: {}",
        count_label(left.len(), "file"),
        if left.len() == 1 {
            "it was"
        } else {
            "they were"
        },
        listed.join(", ")
    )
}

/// "no Trash on their volume", or "1 offline, 2 no Trash on their volume".
fn reasons(unmoved: &[(PhotoId, Unmoved)]) -> String {
    let mut counts: BTreeMap<&Unmoved, usize> = BTreeMap::new();
    for (_, why) in unmoved {
        *counts.entry(why).or_default() += 1;
    }
    if counts.len() == 1 {
        let (why, count) = counts.into_iter().next().expect("one reason");
        return why.reason(count);
    }
    counts
        .into_iter()
        .map(|(why, count)| format!("{} {}", group_digits(count), why.reason(count)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// "3 XMP sidecars and 2 paired JPEGs".
fn companion_label(files: &[PhotoFiles]) -> Option<String> {
    let (mut sidecars, mut jpegs) = (0, 0);
    for companion in files.iter().flat_map(|files| &files.companions) {
        let extension = companion
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default();
        if library_index::SIDECAR_EXTENSIONS
            .iter()
            .any(|sidecar| extension.eq_ignore_ascii_case(sidecar))
        {
            sidecars += 1;
        } else {
            jpegs += 1;
        }
    }
    let parts: Vec<String> = [(sidecars, "XMP sidecar"), (jpegs, "paired JPEG")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, noun)| count_label(count, noun))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" and "))
}

/// What Remove from Catalog loses, and that the files stay.
fn catalog_note(summary: &RemovalSummary) -> String {
    let photos = |count: u64| count_label(usize::try_from(count).unwrap_or(usize::MAX), "photo");
    let mut lost = Vec::new();
    if summary.culled > 0 {
        lost.push(format!("culling on {}", photos(summary.culled)));
    }
    if summary.developed > 0 {
        lost.push(format!("develop settings on {}", photos(summary.developed)));
    }
    if summary.edited > 0 {
        lost.push(format!("metadata edits on {}", photos(summary.edited)));
    }
    if summary.keyworded > 0 {
        lost.push(format!("keywords on {}", photos(summary.keyworded)));
    }
    if summary.collections > 0 {
        lost.push(format!(
            "places in {}",
            count_label(
                usize::try_from(summary.collections).unwrap_or(usize::MAX),
                "collection"
            )
        ));
    }
    let mut note = "Remove from Archive leaves the files on disk.".to_owned();
    if !lost.is_empty() {
        note.push_str(" The archive forgets their ");
        note.push_str(&join_and(&lost));
        note.push('.');
    }
    note.push_str(" Edit ▸ Undo puts them back while the app is open.");
    note
}

fn join_and(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// "1 Photo" or "12 Photos", for undo labels.
fn title_count(count: usize) -> String {
    match count {
        1 => "1 Photo".to_owned(),
        count => format!("{} Photos", group_digits(count)),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// An undo or redo label with what it could not do.
pub(super) fn noted(label: String, note: Option<String>) -> String {
    match note {
        Some(note) => format!("{label}; {note}"),
        None => label,
    }
}
