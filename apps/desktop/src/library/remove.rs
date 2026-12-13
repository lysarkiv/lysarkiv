//! Delete Rejected Photos… and Remove Photo… (#316): Remove from Catalog,
//! or Move to Trash, the one place the app moves originals.
//!
//! Remove from Catalog is the folder removal's (#227 step 4) on the chosen
//! photos. Move to Trash moves each photo's files to the Trash
//! ([`library_index::trash_photos`]: the original, its XMP sidecars and the
//! JPEG of a RAW+JPEG pair), then removes from the catalog only the photos
//! whose original moved. Nothing is ever deleted: a file the Trash refuses
//! (a volume without one, read-only media) stays where it is, and the
//! dialog then offers Remove from Catalog for those photos. Offline
//! photos can only be removed from the catalog.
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
//! Develop. An undo (or redo) on the worker thread moves the history's
//! cursor when it starts, so a step recorded meanwhile (a flag, say) comes
//! after it; if its catalog half fails, the step is put back to be tried
//! again.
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
use std::collections::BTreeMap;
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Instant;

use catalog_sqlite::{Availability, Flag, PhotoId, RemovalSummary, RemovedPhotos};
use library_index::{
    NoTrash, PhotoFiles, Trash, Trashed, TrashedPhoto, photo_files, put_back, trash_photos,
};
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::relink::RemoveScope;
use super::system_trash::SystemTrash;
use super::thumbnails::Notify;
use super::{LibraryController, LibraryStep, count_label, group_digits};
use crate::RemovePhotosState;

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
}

/// Photos to move to the Trash, and those that cannot go.
struct TrashWork {
    targets: Vec<Target>,
    unmoved: Vec<(PhotoId, Unmoved)>,
    /// How many photos were asked for.
    asked: usize,
    /// The step a redo moves again.
    redo: Option<TrashStep>,
}

/// What the worker thread did.
enum Moved {
    Trashed(Vec<io::Result<TrashedPhoto>>),
    PutBack(PutBack),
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
        let moved = self.trash.trash(path);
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
        let trash: Arc<dyn Trash> = if cfg!(test) {
            Arc::new(NoTrash)
        } else {
            Arc::new(SystemTrash)
        };
        Self {
            trash,
            dialog: None,
            background_from: BACKGROUND_FROM,
            job: None,
        }
    }
}

/// What the dialog asks about.
#[derive(Clone, Debug, PartialEq)]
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
            Self::Changed => "changed since catalogued".to_owned(),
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
    #[cfg(test)]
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
    pub(super) fn trash_idle(&self) -> Result<(), String> {
        match &self.removing.job {
            None => Ok(()),
            Some(_) => {
                Err("files are still moving to or from the Trash; try again when done".to_owned())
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
        let (ids, hidden) = match which {
            PhotosToRemove::Rejected => self.rejected(),
            PhotosToRemove::Photos(ids) => (ids.clone(), 0),
        };
        if ids.is_empty() {
            return Err(match which {
                PhotosToRemove::Rejected => "no photo here is rejected".to_owned(),
                PhotosToRemove::Photos(_) => "no photo is selected".to_owned(),
            });
        }
        if let Some(stranger) = ids.iter().find(|id| self.photo(id).is_none()) {
            return Err(format!(
                "photo {} is not in the grid's source",
                stranger.as_str()
            ));
        }
        Ok((ids, hidden))
    }

    /// Opens the dialog for `which`.
    pub fn open_photo_removal(&mut self, which: &PhotosToRemove) -> Result<(), String> {
        self.commit_pending()?;
        self.trash_idle()?;
        let (photos, hidden) = self.photos_to_remove(which)?;
        let summary = self.removal_summary(&photos)?;
        let rejected = matches!(which, PhotosToRemove::Rejected);
        let count = photos.len();
        let title = match (rejected, count) {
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
        let online: Vec<&PhotoId> = photos
            .iter()
            .filter(|id| {
                self.photo(id)
                    .is_some_and(|photo| photo.availability == Availability::Online)
            })
            .collect();
        let offline = count - online.len();
        let companions = photo_files(
            &online
                .iter()
                .filter_map(|id| self.photo(id).map(|photo| photo.path.clone()))
                .collect::<Vec<_>>(),
        );
        let mut trash_note = String::new();
        if !online.is_empty() {
            trash_note.push_str("Move to Trash moves ");
            trash_note.push_str(if online.len() == 1 && offline == 0 {
                "the file"
            } else if offline == 0 {
                "the files"
            } else {
                "the files of those online"
            });
            if let Some(going) = companion_label(&companions) {
                trash_note.push_str(", with ");
                trash_note.push_str(&going);
                trash_note.push(',');
            }
            trash_note.push_str(" to the Trash. Nothing is deleted.");
        }
        match (offline, online.is_empty()) {
            (0, _) => {}
            (_, true) => trash_note.push_str(&format!(
                "{} offline or missing, so only Remove from Catalog is possible.",
                if count == 1 { "It is" } else { "They are" }
            )),
            (1, false) => trash_note
                .push_str(" 1 is offline or missing and can only be removed from the catalog."),
            (offline, false) => trash_note.push_str(&format!(
                " {} are offline or missing and can only be removed from the catalog.",
                group_digits(offline)
            )),
        }
        let trash_label = if offline > 0 && !online.is_empty() {
            format!("Move {} to Trash", group_digits(online.len()))
        } else {
            "Move to Trash".to_owned()
        };
        let can_trash = !online.is_empty();
        self.removing.dialog = Some(RemoveDialog {
            photos,
            title,
            names,
            note: catalog_note(&summary),
            trash_note: trash_note.trim().to_owned(),
            can_trash,
            trash_label,
            cancel_label: "Cancel".to_owned(),
        });
        self.update_ui();
        Ok(())
    }

    /// After a Move to Trash that could not move `unmoved`: asks whether
    /// to remove them from the catalog instead.
    fn offer_catalog_removal(&mut self, unmoved: &[(PhotoId, Unmoved)]) {
        let photos: Vec<PhotoId> = unmoved
            .iter()
            .filter(|(id, _)| self.photo(id).is_some())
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
                "{}. Remove them from the catalog instead? Their files stay where they are. {}",
                capitalised(&reasons(unmoved)),
                catalog_note(&summary)
            ),
            trash_note: String::new(),
            can_trash: false,
            trash_label: String::new(),
            cancel_label: "Keep".to_owned(),
        });
    }

    fn removal_summary(&self, photos: &[PhotoId]) -> Result<RemovalSummary, String> {
        self.catalog
            .as_ref()
            .map_err(|error| format!("the Library is unavailable: {error}"))?
            .removal_summary(photos)
            .map_err(|error| format!("could not read the photos: {error}"))
    }

    /// "A.RAF, B.RAF, C.RAF and 4 more".
    fn names(&self, photos: &[PhotoId]) -> String {
        let names: Vec<&str> = photos
            .iter()
            .take(NAMES_SHOWN)
            .filter_map(|id| self.photo(id).map(|photo| photo.file_name.as_str()))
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
        let dialog = self
            .removing
            .dialog
            .as_ref()
            .ok_or("no Remove dialog is open")?;
        let mode = match answer {
            "cancel" => None,
            "catalog" => Some(RemoveMode::Catalog),
            "trash" if dialog.can_trash => Some(RemoveMode::Trash),
            "trash" => return Err("these photos can only be removed from the catalog".to_owned()),
            other => {
                return Err(format!(
                    "`answer` is `catalog`, `trash` or `cancel`, not `{other}`"
                ));
            }
        };
        let dialog = self.removing.dialog.take().expect("open");
        let outcome = match mode {
            None => Ok(String::new()),
            Some(mode) => self.remove_photos(&dialog.photos, mode),
        };
        self.update_ui();
        outcome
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
                    "Removed {} from the catalog",
                    count_label(count, "photo")
                ))
            }
            RemoveMode::Trash => self.move_to_trash(photos),
        }
    }

    /// Which photos the source resolves `which` to, for the command.
    pub fn photos_for_removal(&self, which: &PhotosToRemove) -> Result<Vec<PhotoId>, String> {
        self.photos_to_remove(which).map(|(ids, _)| ids)
    }

    fn move_to_trash(&mut self, photos: &[PhotoId]) -> Result<String, String> {
        self.commit_pending()?;
        self.trash_idle()?;
        let mut targets = Vec::new();
        let mut unmoved = Vec::new();
        for id in photos {
            let photo = self.photo(id).ok_or("a photo is not in the source")?;
            match photo.availability {
                Availability::Online => targets.push(Target {
                    id: id.clone(),
                    path: photo.path.clone(),
                    byte_size: photo.identity.as_ref().map(|identity| identity.byte_size),
                }),
                Availability::Offline => unmoved.push((id.clone(), Unmoved::Offline)),
                Availability::Missing => unmoved.push((id.clone(), Unmoved::NotFound)),
            }
        }
        self.start_trash(TrashWork {
            targets,
            unmoved,
            asked: photos.len(),
            redo: None,
        })
    }

    /// Moves `work`'s photos to the Trash: at once when they are few,
    /// otherwise on the worker thread. The status line's text, or why the
    /// catalog could not follow (a redo that moved nothing fails too).
    fn start_trash(&mut self, work: TrashWork) -> Result<String, String> {
        let paths: Vec<PathBuf> = work
            .targets
            .iter()
            .map(|target| target.path.clone())
            .collect();
        let files: usize = photo_files(&paths)
            .iter()
            .map(|files| 1 + files.companions.len())
            .sum();
        let photos: Vec<(PathBuf, Option<u64>)> = work
            .targets
            .iter()
            .map(|target| (target.path.clone(), target.byte_size))
            .collect();
        let trash = Arc::clone(&self.removing.trash);
        if files < self.removing.background_from {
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
        self.spawn_job(Work::Trash(work), moving, files, status, move |done| {
            let counted = Counted {
                trash: trash.as_ref(),
                done,
                notify: Some(&notify),
            };
            let results = trash_photos(&counted, &photos);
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
        let Some(job) = self.removing.job.as_mut() else {
            return false;
        };
        let moved = match job.receiver.try_recv() {
            Ok(moved) => moved,
            Err(mpsc::TryRecvError::Empty) => {
                let done = job.done.load(Ordering::Relaxed);
                if done == job.shown {
                    return false;
                }
                job.shown = done;
                self.notice = Some(match &job.work {
                    Work::Trash(work) => moving_status(work.targets.len(), done, job.files),
                    Work::PutBack(step) => putting_back_status(step, done, job.files),
                });
                return true;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                let job = self.removing.job.take().expect("a job");
                match job.work {
                    Work::Trash(TrashWork {
                        redo: Some(step), ..
                    }) => self.redo_failed(&step),
                    Work::PutBack(step) => self.undo_failed(step),
                    Work::Trash(_) => {}
                }
                self.invalidate_sequence();
                self.notice = Some("moving the files stopped unexpectedly".to_owned());
                self.update_ui();
                return true;
            }
        };
        let job = self.removing.job.take().expect("a job");
        self.invalidate_sequence();
        let status = match (job.work, moved) {
            (Work::Trash(work), Moved::Trashed(results)) => {
                let redo = work.redo.clone();
                let outcome = self.trashed(work, results, job.started);
                match (redo, outcome) {
                    (None, outcome) => outcome.unwrap_or_else(|error| error),
                    (Some(step), Ok(note)) => {
                        self.previews_changed();
                        format!(
                            "Redid {}",
                            noted(step.label, (!note.is_empty()).then_some(note))
                        )
                    }
                    (Some(step), Err(error)) => {
                        self.redo_failed(&step);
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
                        self.undo_failed(step);
                        format!("{error}; Undo can try again")
                    }
                }
            }
            _ => unreachable!("each job sends its own result"),
        };
        self.notice = Some(status);
        self.update_ui();
        true
    }

    /// A redo on the worker thread moved the cursor when it started; it
    /// did not happen, so the step goes back to being redone, if nothing
    /// was recorded after it. Otherwise it stays done, with its photos
    /// back: undoing it does nothing, and redo then tries again.
    fn redo_failed(&mut self, step: &TrashStep) {
        let current = matches!(
            self.history.undo_step(),
            Some(LibraryStep::Trash(top)) if Rc::ptr_eq(&top.state, &step.state)
        );
        if current {
            self.history.undone();
        }
    }

    /// An undo on the worker thread moved the cursor when it started; its
    /// photos did not come back, so the step is to be undone again: at the
    /// cursor, or recorded anew when a step recorded meanwhile dropped it.
    fn undo_failed(&mut self, step: TrashStep) {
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
    /// why the catalog could not follow; a redo that moved nothing fails,
    /// its step left to be redone.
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
        } = work;
        eprintln!(
            "library: moved {} of {} photos to the Trash in {} ms",
            results.iter().filter(|result| result.is_ok()).count(),
            asked,
            started.elapsed().as_millis()
        );
        let mut run = self.remove_trashed(&targets, results)?;
        unmoved.append(&mut run.unmoved);
        let moved = run.moved.len();
        let files: usize = run.moved.iter().map(|photo| photo.files.len()).sum();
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
            if moved == 0 {
                return Err(if note.is_empty() {
                    "no photo was moved".to_owned()
                } else {
                    note.join("; ")
                });
            }
            return Ok(note.join("; "));
        }
        let mut status = match moved {
            0 => "Moved no photo to the Trash".to_owned(),
            moved => format!("Moved {} to the Trash", count_label(moved, "photo")),
        };
        if files > moved {
            status.push_str(&format!(
                " (with {} that went with them)",
                count_label(files - moved, "file")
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
        if run.moved.is_empty() {
            return Ok(run);
        }
        let ids: Vec<PhotoId> = run
            .moved
            .iter()
            .map(|photo| photo.target.id.clone())
            .collect();
        let removed = self
            .catalog
            .as_mut()
            .map_err(|error| format!("the Library is unavailable: {error}"))
            .and_then(|catalog| {
                catalog
                    .remove_photos(&ids, &[])
                    .map_err(|error| format!("could not remove the photos: {error}"))
            });
        match removed {
            Ok(removed) => {
                run.removed = Some(removed);
                Ok(run)
            }
            Err(error) => {
                let (_, problems) = put_all_back(&run.moved, &|| {});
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
        let files: usize = moved.iter().map(|photo| photo.files.len()).sum();
        if files < self.removing.background_from {
            let put_back = put_all_back(&moved, &|| {});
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
                Moved::PutBack(put_all_back(&moved, &progress))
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
            // A redo that failed after a later step was recorded: its
            // photos are already here.
            return Ok(None);
        }
        let ids: Vec<PhotoId> = back.iter().map(|target| target.id.clone()).collect();
        let mut conflicts = Vec::new();
        if let Some(removed) = &state.removed
            && !ids.is_empty()
        {
            let catalog = self
                .catalog
                .as_mut()
                .map_err(|error| format!("the Library is unavailable: {error}"))?;
            conflicts = catalog
                .restore_removed(&removed.only(&ids))
                .map_err(|error| {
                    format!("the files were put back, but their photos could not be: {error}")
                })?
                .conflicts;
        }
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
        let asked = targets.len();
        let status = self.start_trash(TrashWork {
            targets,
            unmoved: Vec::new(),
            asked,
            redo: Some(step.clone()),
        })?;
        Ok(if self.removing.job.is_some() {
            TrashUndo::Started
        } else {
            TrashUndo::Done((!status.is_empty()).then_some(status))
        })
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
        let Some(dialog) = &self.removing.dialog else {
            state.set_open(false);
            return;
        };
        state.set_title(dialog.title.as_str().into());
        state.set_names(dialog.names.as_str().into());
        state.set_note(dialog.note.as_str().into());
        state.set_trash_note(dialog.trash_note.as_str().into());
        state.set_can_trash(dialog.can_trash);
        state.set_trash_label(dialog.trash_label.as_str().into());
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
            })
        });
        json!({
            "open": dialog.is_some(),
            "dialog": dialog,
            "rejected": self.rejected_count(),
        })
    }
}

/// Moves every file of `moved` back, each photo's original first, calling
/// `progress` after each. The photos whose originals came back, and the
/// files that could not.
fn put_all_back(moved: &[MovedPhoto], progress: &dyn Fn()) -> PutBack {
    let mut back = Vec::new();
    let mut problems = Vec::new();
    for photo in moved {
        let mut original_back = false;
        for (index, file) in photo.files.iter().enumerate() {
            let result = put_back(file);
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

/// "2 photos could not come back: another photo is catalogued at A.RAF,
/// B.RAF", for an undo whose photos' places a scan or an import took.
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
        "{} could not come back: another photo is catalogued at {}{}",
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
    let mut note = "Remove from Catalog leaves the files on disk.".to_owned();
    if !lost.is_empty() {
        note.push_str(" The catalog forgets their ");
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
