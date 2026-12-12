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
//! is reported. Moving runs on the UI thread: a rename per file, a few
//! milliseconds a photo (logged).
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
use std::sync::Arc;
use std::time::Instant;

use catalog_sqlite::{Availability, Flag, PhotoId, RemovalSummary, RemovedPhotos};
use library_index::{NoTrash, PhotoFiles, Trash, Trashed, photo_files, put_back, trash_photos};
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::relink::RemoveScope;
use super::system_trash::SystemTrash;
use super::{LibraryController, LibraryStep, count_label, group_digits};
use crate::RemovePhotosState;

/// File names the dialog lists before "and N more".
const NAMES_SHOWN: usize = 3;

/// The Trash and the open dialog.
pub(super) struct Removing {
    trash: Arc<dyn Trash>,
    dialog: Option<RemoveDialog>,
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
        let started = Instant::now();
        let mut run = self.trash_and_remove(&targets)?;
        eprintln!(
            "library: moved {} of {} photos to the Trash in {} ms",
            run.moved.len(),
            photos.len(),
            started.elapsed().as_millis()
        );
        unmoved.append(&mut run.unmoved);
        let moved = run.moved.len();
        let files: usize = run.moved.iter().map(|photo| photo.files.len()).sum();
        if let Some(removed) = run.removed.take() {
            let gone: HashSet<&PhotoId> = run.moved.iter().map(|photo| &photo.target.id).collect();
            self.selection.retain(|id| !gone.contains(id));
            if self.selected.as_ref().is_some_and(|id| gone.contains(id)) {
                self.selected = None;
            }
            let label = format!("Move to Trash ({})", title_count(moved));
            self.record_step(LibraryStep::Trash(TrashStep {
                label,
                state: Rc::new(RefCell::new(TrashState {
                    moved: run.moved,
                    removed: Some(removed),
                    back: Vec::new(),
                })),
            }));
            self.after_removal();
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

    /// Moves `targets` to the Trash and removes from the catalog those
    /// whose originals moved. If the catalog cannot remove them, their
    /// files are put back.
    fn trash_and_remove(&mut self, targets: &[Target]) -> Result<TrashRun, String> {
        let trash = Arc::clone(&self.removing.trash);
        let photos: Vec<(PathBuf, Option<u64>)> = targets
            .iter()
            .map(|target| (target.path.clone(), target.byte_size))
            .collect();
        let mut run = TrashRun::default();
        for (target, result) in targets.iter().zip(trash_photos(trash.as_ref(), &photos)) {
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
                let (_, problems) = put_all_back(&run.moved);
                Err(if problems.is_empty() {
                    format!("{error}; their files were put back")
                } else {
                    format!("{error}; {}", problem_note(&problems))
                })
            }
        }
    }

    /// Moves a Move to Trash's files back and restores the rows of the
    /// photos whose originals came back. A note on what could not.
    pub(super) fn undo_trash(&mut self, step: &TrashStep) -> Result<Option<String>, String> {
        let mut state = step.state.borrow_mut();
        let (back, problems) = put_all_back(&state.moved);
        let ids: Vec<PhotoId> = back.iter().map(|target| target.id.clone()).collect();
        if let Some(removed) = &state.removed
            && !ids.is_empty()
        {
            let catalog = self
                .catalog
                .as_mut()
                .map_err(|error| format!("the Library is unavailable: {error}"))?;
            catalog
                .restore_removed(&removed.only(&ids))
                .map_err(|error| {
                    format!("the files were put back, but their photos could not be: {error}")
                })?;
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
        Ok((!note.is_empty()).then(|| note.join("; ")))
    }

    /// Moves the photos an undo brought back to the Trash again.
    pub(super) fn redo_trash(&mut self, step: &TrashStep) -> Result<Option<String>, String> {
        let targets = step.state.borrow().back.clone();
        let mut run = self.trash_and_remove(&targets)?;
        let mut state = step.state.borrow_mut();
        state.back.clear();
        state.removed = run.removed.take();
        state.moved = std::mem::take(&mut run.moved);
        drop(state);
        self.after_removal();
        let mut note = Vec::new();
        if !run.unmoved.is_empty() {
            note.push(format!(
                "{} could not be moved ({})",
                count_label(run.unmoved.len(), "photo"),
                reasons(&run.unmoved)
            ));
        }
        if !run.left.is_empty() {
            note.push(left_note(&run.left).trim_start_matches("; ").to_owned());
        }
        Ok((!note.is_empty()).then(|| note.join("; ")))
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

/// Moves every file of `moved` back, each photo's original first. The
/// photos whose originals came back, and the files that could not.
fn put_all_back(moved: &[MovedPhoto]) -> (Vec<Target>, Vec<(PathBuf, io::Error)>) {
    let mut back = Vec::new();
    let mut problems = Vec::new();
    for photo in moved {
        let mut original_back = false;
        for (index, file) in photo.files.iter().enumerate() {
            match put_back(file) {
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
