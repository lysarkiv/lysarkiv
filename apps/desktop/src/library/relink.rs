//! Missing photos and relinking (#227 step 4): Find Missing Folder…,
//! Locate…, the detected moves' banner and Review…, and Remove from
//! Catalog….
//!
//! A relink is planned on a background thread (it lists the chosen folder
//! and reads fingerprints) with its own catalog connection, and the plan is
//! shown before anything changes. Relink runs on another background thread
//! (one transaction, about a second for 10,000 photos) and becomes one step
//! on the Library's undo stack. Photo ids stay, so culling, settings,
//! metadata, collections and keywords follow the photos. Detected moves are
//! only ever proposed (decision 3): the banner asks, Review… opens the same
//! plan.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use catalog_sqlite::{
    Availability, Library, MoveProposal, PhotoFilter, PhotoId, RelinkRecord, RelinkSource,
    RelinkTarget, RemovalSummary, RemovedPhotos, RootId, VolumeId,
};
use library_index::{PlanProgress, RelinkPlan, plan_relink};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, VecModel};

use super::collections::Source;
use super::folders::Place;
use super::{LibraryController, LibraryStep, group_digits};
use crate::{DropdownItem, RelinkRow, RelinkState};

/// How often the planning thread wakes the UI to show its progress.
const PROGRESS_EVERY: Duration = Duration::from_millis(200);
/// File names listed after a "not found" or "differs" line.
const NAMES_SHOWN: usize = 3;

/// What a relink plan looks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subjects {
    /// The photos not present under a folder (Find Missing Folder…, and
    /// Review… of a detected move).
    Folder { volume: VolumeId, relative: String },
    /// Some photos (Locate…).
    Photos(Vec<PhotoId>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Planning,
    Ready,
    Applying,
    Failed,
}

impl Phase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Planning => "planning",
            Self::Ready => "ready",
            Self::Applying => "applying",
            Self::Failed => "failed",
        }
    }
}

/// The relink sheet while it shows.
struct Sheet {
    generation: u64,
    title: String,
    from: String,
    to: String,
    destination: PathBuf,
    phase: Phase,
    progress: Arc<PlanProgress>,
    /// The photos looked for, once the planning thread read them.
    total: Option<usize>,
    plan: Option<RelinkPlan>,
    /// Conflicts: keep the older photos' work (merging their new rows
    /// away) instead of leaving both.
    keep_older: bool,
    error: Option<String>,
    /// Relink as soon as the plan is ready (`library.relink.* apply`).
    apply: bool,
    started: Instant,
    /// A detected move's Review…: the move and the folders its photos
    /// could have gone to (its own first), with the one being planned.
    choices: Option<Choices>,
}

struct Choices {
    index: usize,
    labels: Vec<String>,
    chosen: usize,
}

enum Message {
    Total {
        generation: u64,
        total: usize,
    },
    Planned {
        generation: u64,
        result: Result<(RelinkSource, RelinkPlan), String>,
    },
    Applied {
        generation: u64,
        result: Result<RelinkRecord, String>,
        elapsed: Duration,
    },
}

/// A detected move as the banner offers it: the proposals of a moved
/// folder and its subfolders, lifted to the folder that moved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveGroup {
    pub from_volume: VolumeId,
    pub from_relative: String,
    pub from: PathBuf,
    pub to: PathBuf,
    pub photos: Vec<PhotoId>,
    /// Other folders holding copies of some of its photos, with how many,
    /// the most first: Review… offers them as the destination too.
    pub alternatives: Vec<(PathBuf, usize)>,
}

/// What the last relink did, for `ui.inspect`.
#[derive(Clone, Debug, PartialEq)]
struct Outcome {
    relinked: usize,
    merged: usize,
    skipped: usize,
    catalogued: Option<PathBuf>,
    elapsed: Duration,
}

/// Missing Photos' count, the detected moves and the relink sheet.
pub(super) struct Relinking {
    sheet: Option<Sheet>,
    generation: u64,
    sender: mpsc::Sender<Message>,
    receiver: mpsc::Receiver<Message>,
    /// Photos the catalog has as missing.
    pub missing: u64,
    pub moves: Vec<MoveGroup>,
    last: Option<Outcome>,
}

impl Default for Relinking {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            sheet: None,
            generation: 0,
            sender,
            receiver,
            missing: 0,
            moves: Vec::new(),
            last: None,
        }
    }
}

/// A relink on the undo stack. Redo relinks again, so its record changes:
/// the history keeps clones of the step, which share it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RelinkStep {
    pub label: String,
    state: Rc<RefCell<Relinked>>,
}

#[derive(Debug, PartialEq)]
struct Relinked {
    targets: Vec<RelinkTarget>,
    destination: PathBuf,
    record: RelinkRecord,
}

/// A Remove from Catalog… on the undo stack, holding the removed rows.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RemoveStep {
    pub label: String,
    state: Rc<RefCell<Removal>>,
}

#[derive(Debug, PartialEq)]
struct Removal {
    photos: Vec<PhotoId>,
    roots: Vec<RootId>,
    removed: RemovedPhotos,
}

/// What Remove from Catalog… applies to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoveScope {
    Place(Place),
    Missing,
    Photos(Vec<PhotoId>),
}

/// Remove from Catalog…'s photos and catalogued folders, with what they
/// would lose.
#[derive(Clone, Debug, PartialEq)]
pub struct RemovalPlan {
    pub photos: Vec<PhotoId>,
    pub roots: Vec<RootId>,
    pub summary: RemovalSummary,
    /// "Rome", "Missing Photos" or "3 Photos".
    pub name: String,
}

impl RemovalPlan {
    /// The confirmation's note: what is lost, and that it can be undone.
    pub fn note(&self) -> String {
        let summary = &self.summary;
        let mut held = Vec::new();
        if summary.culled > 0 {
            held.push(format!("culling on {}", group(summary.culled)));
        }
        if summary.developed > 0 {
            held.push(format!("develop settings on {}", group(summary.developed)));
        }
        if summary.edited > 0 {
            held.push(format!("metadata edits on {}", group(summary.edited)));
        }
        if summary.keyworded > 0 {
            held.push(format!("keywords on {}", group(summary.keyworded)));
        }
        let mut text = count_label(summary.photos, "photo");
        if !held.is_empty() {
            text.push_str(" with ");
            text.push_str(&join_and(&held));
        }
        if summary.collections > 0 {
            text.push_str(if held.is_empty() {
                ", in "
            } else {
                ", and in "
            });
            text.push_str(&count_label(summary.collections, "collection"));
        }
        if !self.roots.is_empty() && self.roots.len() == 1 {
            text.push_str(", and its folder in the archive");
        } else if !self.roots.is_empty() {
            text.push_str(&format!(
                ", and {} folders in the archive",
                group(self.roots.len() as u64)
            ));
        }
        text.push_str(
            ". The files stay on disk. Edit ▸ Undo puts them back while the app is open.",
        );
        text
    }

    pub fn title(&self) -> String {
        format!(
            "Remove {} from Archive",
            match self.summary.photos {
                1 => "1 Photo".to_owned(),
                count => format!("{} Photos", group(count)),
            }
        )
    }
}

impl LibraryController {
    /// Missing Photos' count and the detected moves, read again after a
    /// scan, a relink or a removal.
    pub(super) fn refresh_missing(&mut self) {
        let Ok(catalog) = &self.catalog else {
            return;
        };
        match catalog.missing_count() {
            Ok(count) => self.relinking.missing = count,
            Err(error) => eprintln!("library: could not count the missing photos: {error}"),
        }
        match catalog.move_proposals() {
            Ok(proposals) => self.relinking.moves = self.group_moves(proposals),
            Err(error) => eprintln!("library: could not read the detected moves: {error}"),
        }
    }

    /// Groups proposals by the folder that moved: a proposal's folder pair
    /// is lifted to the parents while those have the same name and
    /// everything under the old parent is missing ("2024/Rome" → "2024"
    /// when all of 2024 went to "NAS/2024"; never "Pictures" → "Archive").
    fn group_moves(&self, proposals: Vec<MoveProposal>) -> Vec<MoveGroup> {
        let mut groups: Vec<MoveGroup> = Vec::new();
        for proposal in proposals {
            let mut from_relative = proposal.from_relative.clone();
            let mut from = proposal.from.clone();
            let mut to = proposal.to.clone();
            while let Some((parent, _)) = from_relative.rsplit_once('/') {
                let named_alike = from
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|name| to.parent().and_then(Path::file_name) == Some(name));
                let whole = self
                    .folders
                    .tree
                    .node(proposal.from_volume, parent)
                    .is_some_and(|node| node.folder_missing || node.missing == node.photos);
                if !named_alike || !whole {
                    break;
                }
                from_relative = parent.to_owned();
                from.pop();
                to.pop();
            }
            match groups.iter_mut().find(|group| {
                group.from_volume == proposal.from_volume
                    && group.from_relative == from_relative
                    && group.to == to
            }) {
                Some(group) => {
                    group.photos.extend(proposal.photos);
                    for alternative in proposal.alternatives {
                        match group
                            .alternatives
                            .iter_mut()
                            .find(|(to, _)| *to == alternative.to)
                        {
                            Some((_, count)) => *count += alternative.photos.len(),
                            None => group
                                .alternatives
                                .push((alternative.to, alternative.photos.len())),
                        }
                    }
                    group
                        .alternatives
                        .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                }
                None => groups.push(MoveGroup {
                    from_volume: proposal.from_volume,
                    from_relative,
                    from,
                    to,
                    photos: proposal.photos,
                    alternatives: proposal
                        .alternatives
                        .into_iter()
                        .map(|alternative| (alternative.to, alternative.photos.len()))
                        .collect(),
                }),
            }
        }
        groups.sort_by(|a, b| a.from.cmp(&b.from).then_with(|| a.to.cmp(&b.to)));
        groups
    }

    /// A path as the sidebar names it ("photo on nas ▸ 2024 ▸ Rome"), or
    /// as it is.
    fn relink_label(&self, path: &Path) -> String {
        self.place_label(path)
            .unwrap_or_else(|| path.display().to_string())
    }

    /// The banner's question for detected move `index`, naming the other
    /// folders with copies, which Review… offers too.
    fn move_text(&self, group: &MoveGroup) -> String {
        let question = format!(
            "{} moved to {}? {} match.",
            super::folder_name(&group.from),
            self.relink_label(&group.to),
            count_label(group.photos.len() as u64, "missing photo")
        );
        match group.alternatives.as_slice() {
            [] => question,
            [(to, _)] => format!("{question} Copies also in {}.", self.relink_label(to)),
            more => format!(
                "{question} Copies also in {} other folders.",
                group_digits(more.len())
            ),
        }
    }

    /// Review…'s destinations for `group`: its own, then the others.
    fn move_choices(&self, group: &MoveGroup) -> Vec<(PathBuf, String)> {
        std::iter::once((group.to.clone(), group.photos.len()))
            .chain(group.alternatives.iter().cloned())
            .map(|(to, count)| {
                let label = format!(
                    "{} ({})",
                    self.relink_label(&to),
                    count_label(count as u64, "photo")
                );
                (to, label)
            })
            .collect()
    }

    /// The missing folder `folder` names (a path, or the current source's
    /// folder without it): its volume, its path on it and where it was.
    pub fn missing_folder(&self, folder: Option<&Path>) -> Result<(Place, PathBuf), String> {
        let path = match folder {
            Some(folder) => folder.to_path_buf(),
            None => match &self.source {
                Some(Source::Folder(folder)) => folder.clone(),
                _ => return Err("choose a folder with missing photos".to_owned()),
            },
        };
        let (volume, relative) = self
            .place_of(&path)
            .ok_or_else(|| format!("{} is not in the archive", path.display()))?;
        Ok((Place::Folder(volume, relative), path))
    }

    /// Locate…'s photos: the selection's (or the Info panel photo's) that
    /// are missing or on a volume that is away.
    pub fn locatable_photos(&self) -> Vec<PhotoId> {
        let mut ids = self.selection_ids();
        if ids.is_empty()
            && let Some(photo) = self.info_photo_id()
        {
            ids.push(photo);
        }
        ids.retain(|id| {
            self.row(id)
                .is_some_and(|photo| photo.availability != Availability::Online)
        });
        ids
    }

    /// Find Missing Folder…: plans relinking the photos not present under
    /// `place` to `to`.
    pub fn relink_folder(&mut self, place: &Place, to: &Path, apply: bool) -> Result<(), String> {
        let Place::Folder(volume, relative) = place else {
            return Err("Find Missing Folder… applies to a folder".to_owned());
        };
        let from = self
            .place_path(place)
            .or_else(|| {
                let catalog = self.catalog.as_ref().ok()?;
                catalog
                    .relink_folder(*volume, relative)
                    .ok()
                    .map(|source| source.path)
            })
            .ok_or_else(|| format!("no folder {relative} on volume {}", volume.value()))?;
        let title = format!("Relink \"{}\"", super::folder_name(&from));
        let label = self.relink_label(&from);
        self.start_plan(
            Subjects::Folder {
                volume: *volume,
                relative: relative.clone(),
            },
            title,
            label,
            to,
            apply,
        )
    }

    /// Locate…: plans relinking `photos` (those of them not present) to
    /// `to`.
    pub fn relink_photos(
        &mut self,
        photos: Vec<PhotoId>,
        to: &Path,
        apply: bool,
    ) -> Result<(), String> {
        if photos.is_empty() {
            return Err("no missing or offline photo is selected".to_owned());
        }
        let (title, from) = match photos.as_slice() {
            [one] => {
                let photo = self
                    .photo(one)
                    .map(std::borrow::Cow::into_owned)
                    .or_else(|| {
                        self.catalog
                            .as_ref()
                            .ok()
                            .and_then(|catalog| catalog.photo(one).ok().flatten())
                    });
                let name = photo
                    .as_ref()
                    .map_or_else(|| one.as_str().to_owned(), |photo| photo.file_name.clone());
                let from = photo
                    .as_ref()
                    .and_then(|photo| photo.path.parent())
                    .map(|folder| self.relink_label(folder))
                    .unwrap_or_default();
                (format!("Locate \"{name}\""), from)
            }
            many => (
                format!("Locate {} Photos", group_digits(many.len())),
                String::new(),
            ),
        };
        self.start_plan(Subjects::Photos(photos), title, from, to, apply)
    }

    /// Review… of detected move `index` (the banner's first by default):
    /// the plan for its folder, to where its photos are now, or to
    /// `destination`, one of the other folders holding copies (1 for the
    /// first of them; 0 is the move's own).
    pub fn review_move(&mut self, index: usize, destination: usize) -> Result<(), String> {
        let group = self
            .relinking
            .moves
            .get(index)
            .cloned()
            .ok_or_else(|| format!("there is no detected move {index}"))?;
        let choices = self.move_choices(&group);
        let (to, _) = choices.get(destination).cloned().ok_or_else(|| {
            format!(
                "detected move {index} has {} destinations; there is no {destination}",
                choices.len()
            )
        })?;
        let title = format!("Relink \"{}\"", super::folder_name(&group.from));
        let from = self.relink_label(&group.from);
        self.start_plan(
            Subjects::Folder {
                volume: group.from_volume,
                relative: group.from_relative,
            },
            title,
            from,
            &to,
            false,
        )?;
        if choices.len() > 1
            && let Some(sheet) = &mut self.relinking.sheet
        {
            sheet.choices = Some(Choices {
                index,
                labels: choices.into_iter().map(|(_, label)| label).collect(),
                chosen: destination,
            });
            self.update_ui();
        }
        Ok(())
    }

    /// Dismisses detected move `index`: it is not proposed again.
    pub fn dismiss_move(&mut self, index: usize) -> Result<String, String> {
        let group = self
            .relinking
            .moves
            .get(index)
            .cloned()
            .ok_or_else(|| format!("there is no detected move {index}"))?;
        let catalog = self
            .catalog
            .as_mut()
            .map_err(|error| format!("The archive can't be opened: {error}"))?;
        catalog
            .dismiss_moves(&group.photos)
            .map_err(|error| format!("could not dismiss the move: {error}"))?;
        self.refresh_missing();
        self.update_ui();
        Ok(format!(
            "Dismissed: {} moved",
            super::folder_name(&group.from)
        ))
    }

    fn start_plan(
        &mut self,
        subjects: Subjects,
        title: String,
        from: String,
        to: &Path,
        apply: bool,
    ) -> Result<(), String> {
        if let Some(sheet) = &self.relinking.sheet
            && sheet.phase == Phase::Applying
        {
            return Err("a relink is being applied".to_owned());
        }
        let catalog_path = self
            .catalog_path
            .clone()
            .filter(|_| self.catalog.is_ok())
            .ok_or_else(|| {
                let reason = self.catalog.as_ref().err().cloned().unwrap_or_default();
                format!("The archive can't be opened: {reason}")
            })?;
        if !to.is_dir() {
            return Err(format!("{} is not a folder", to.display()));
        }
        self.cancel_relink();
        self.relinking.generation += 1;
        let generation = self.relinking.generation;
        let progress = Arc::new(PlanProgress::default());
        let destination = to.to_path_buf();
        self.relinking.sheet = Some(Sheet {
            generation,
            title,
            from,
            to: self.relink_label(&destination),
            destination: destination.clone(),
            phase: Phase::Planning,
            progress: Arc::clone(&progress),
            total: None,
            plan: None,
            keep_older: false,
            error: None,
            apply,
            started: Instant::now(),
            choices: None,
        });
        let sender = self.relinking.sender.clone();
        let notify = Arc::clone(&self.notify);
        thread::Builder::new()
            .name("relink-plan".to_owned())
            .spawn(move || {
                let result = plan_on_thread(
                    &catalog_path,
                    &subjects,
                    &destination,
                    &progress,
                    &notify,
                    |total| {
                        let _ = sender.send(Message::Total { generation, total });
                    },
                );
                let _ = sender.send(Message::Planned { generation, result });
                notify();
            })
            .map_err(|error| format!("could not start planning: {error}"))?;
        self.update_ui();
        Ok(())
    }

    /// Applies what the planning and relinking threads sent. Returns
    /// whether anything changed.
    pub(super) fn drain_relink(&mut self) -> bool {
        let mut changed = self
            .relinking
            .sheet
            .as_ref()
            .is_some_and(|sheet| matches!(sheet.phase, Phase::Planning | Phase::Applying));
        while let Ok(message) = self.relinking.receiver.try_recv() {
            changed = true;
            match message {
                Message::Total { generation, total } => {
                    if let Some(sheet) = self.sheet_of(generation) {
                        sheet.total = Some(total);
                    }
                }
                Message::Planned { generation, result } => self.planned(generation, result),
                Message::Applied {
                    generation,
                    result,
                    elapsed,
                } => self.applied(generation, result, elapsed),
            }
        }
        changed
    }

    fn sheet_of(&mut self, generation: u64) -> Option<&mut Sheet> {
        self.relinking
            .sheet
            .as_mut()
            .filter(|sheet| sheet.generation == generation)
    }

    fn planned(&mut self, generation: u64, result: Result<(RelinkSource, RelinkPlan), String>) {
        let Some(sheet) = self.sheet_of(generation) else {
            return;
        };
        match result {
            Ok((source, plan)) => {
                eprintln!(
                    "library: relink plan for {} photos in {} ms ({} files listed): {} found, {} by name, {} conflicts, {} not found, {} differ",
                    source.subjects.len(),
                    plan.elapsed.as_millis(),
                    plan.listed,
                    plan.in_place(),
                    plan.by_name(),
                    plan.conflicts(),
                    plan.not_found.len(),
                    plan.differs.len()
                );
                sheet.total = Some(source.subjects.len());
                if sheet.from.is_empty() {
                    sheet.from = source.path.display().to_string();
                }
                sheet.plan = Some(plan);
                sheet.phase = Phase::Ready;
                if sheet.apply
                    && let Err(error) = self.confirm_relink()
                    && let Some(sheet) = self.relinking.sheet.as_mut()
                {
                    sheet.error = Some(error);
                }
            }
            Err(error) => {
                sheet.error = Some(error);
                sheet.phase = Phase::Failed;
            }
        }
    }

    fn applied(
        &mut self,
        generation: u64,
        result: Result<RelinkRecord, String>,
        elapsed: Duration,
    ) {
        let Some(sheet) = self
            .relinking
            .sheet
            .take_if(|sheet| sheet.generation == generation)
        else {
            return;
        };
        match result {
            Ok(record) => {
                let Some(plan) = sheet.plan else {
                    return;
                };
                eprintln!(
                    "library: relinked {} photos ({} merged, {} skipped) in {} ms",
                    record.relinked.len(),
                    record.merged.len(),
                    record.skipped,
                    elapsed.as_millis()
                );
                self.relinking.last = Some(Outcome {
                    relinked: record.relinked.len(),
                    merged: record.merged.len(),
                    skipped: record.skipped,
                    catalogued: record.catalogued.clone(),
                    elapsed,
                });
                let label = relink_label(record.relinked.len());
                self.notice = Some(format!(
                    "{label}{}",
                    match record.merged.len() {
                        0 => String::new(),
                        1 => " (1 duplicate merged)".to_owned(),
                        merged => format!(" ({} duplicates merged)", group_digits(merged)),
                    }
                ));
                self.history.record(LibraryStep::Relink(RelinkStep {
                    label,
                    state: Rc::new(RefCell::new(Relinked {
                        targets: plan.targets(sheet.keep_older),
                        destination: plan.catalogue_folder(),
                        record,
                    })),
                }));
                self.catalog_changed();
            }
            Err(error) => {
                let mut sheet = sheet;
                sheet.error = Some(error);
                sheet.phase = Phase::Failed;
                self.relinking.sheet = Some(sheet);
                self.update_ui();
            }
        }
    }

    /// Relink: applies the plan on a background thread.
    pub fn confirm_relink(&mut self) -> Result<(), String> {
        let catalog_path = self
            .catalog_path
            .clone()
            .ok_or("The archive can't be opened")?;
        let sheet = self.relinking.sheet.as_mut().ok_or("no relink is open")?;
        if sheet.phase != Phase::Ready {
            return Err(match sheet.phase {
                Phase::Planning => "the plan is not ready yet".to_owned(),
                Phase::Applying => "the relink is being applied".to_owned(),
                _ => sheet.error.clone().unwrap_or_default(),
            });
        }
        let plan = sheet.plan.as_ref().ok_or("no plan")?;
        let targets = plan.targets(sheet.keep_older);
        if targets.is_empty() {
            return Err("no photo was found to relink".to_owned());
        }
        let destination = plan.catalogue_folder();
        sheet.phase = Phase::Applying;
        let generation = sheet.generation;
        let sender = self.relinking.sender.clone();
        let notify = Arc::clone(&self.notify);
        thread::Builder::new()
            .name("relink-apply".to_owned())
            .spawn(move || {
                let started = Instant::now();
                let result = Library::open(&catalog_path)
                    .and_then(|mut catalog| catalog.relink(&targets, &destination))
                    .map_err(|error| format!("could not relink: {error}"));
                let _ = sender.send(Message::Applied {
                    generation,
                    result,
                    elapsed: started.elapsed(),
                });
                notify();
            })
            .map_err(|error| format!("could not start the relink: {error}"))?;
        self.update_ui();
        Ok(())
    }

    /// Cancel: stops a plan, or closes the sheet. A relink being applied
    /// finishes (it is one transaction) and can be undone.
    pub fn cancel_relink(&mut self) {
        let Some(sheet) = &self.relinking.sheet else {
            return;
        };
        if sheet.phase == Phase::Applying {
            return;
        }
        sheet.progress.cancel.store(true, Ordering::Relaxed);
        self.relinking.sheet = None;
        self.update_ui();
    }

    /// The plan's conflicts: keep the older photos' work, or leave both.
    pub fn set_keep_older(&mut self, keep: bool) -> Result<(), String> {
        let sheet = self.relinking.sheet.as_mut().ok_or("no relink is open")?;
        sheet.keep_older = keep;
        self.update_ui();
        Ok(())
    }

    /// After a relink, its undo or a removal: the folders, counts, missing
    /// photos and detected moves, and the source's rows.
    pub(super) fn catalog_changed(&mut self) {
        self.reload_folders();
        self.recount_photos();
        if let Some(Source::Folder(folder)) = self.source.clone() {
            // A worker reading the folder before the change is dropped.
            self.reload_folder_rows(&folder);
        } else if matches!(self.source, Some(Source::Volume(volume)) if self.folders.tree.volume(volume).is_none())
        {
            // Its last catalogued folder was removed.
            if let Err(error) = self.show_source(Source::All) {
                eprintln!("library: {error}");
            }
        } else {
            self.reload_source();
        }
        self.info_details = None;
        self.update_ui();
    }

    pub(super) fn undo_relink(&mut self, step: &RelinkStep) -> Result<(), String> {
        let catalog = self
            .catalog
            .as_mut()
            .map_err(|error| format!("The archive can't be opened: {error}"))?;
        let state = step.state.borrow();
        catalog
            .undo_relink(&state.record)
            .map_err(|error| format!("could not undo the relink: {error}"))?;
        drop(state);
        self.catalog_changed();
        Ok(())
    }

    pub(super) fn redo_relink(&mut self, step: &RelinkStep) -> Result<(), String> {
        let catalog = self
            .catalog
            .as_mut()
            .map_err(|error| format!("The archive can't be opened: {error}"))?;
        let mut state = step.state.borrow_mut();
        let record = catalog
            .relink(&state.targets, &state.destination)
            .map_err(|error| format!("could not relink again: {error}"))?;
        state.record = record;
        drop(state);
        self.catalog_changed();
        Ok(())
    }

    /// Remove from Catalog…'s photos and catalogued folders for `scope`.
    pub fn removal_plan(&self, scope: &RemoveScope) -> Result<RemovalPlan, String> {
        let catalog = self
            .catalog
            .as_ref()
            .map_err(|error| format!("The archive can't be opened: {error}"))?;
        let filter = PhotoFilter::default();
        let fail =
            |error: catalog_sqlite::CatalogError| format!("could not read the photos: {error}");
        let (photos, roots, name) = match scope {
            RemoveScope::Place(Place::Volume(volume)) => (
                catalog.photos_on_volume(*volume, &filter).map_err(fail)?,
                catalog.roots_within(*volume, None).map_err(fail)?,
                self.volume_name(*volume),
            ),
            RemoveScope::Place(place @ Place::Folder(volume, relative)) => (
                catalog
                    .photos_in_folder(*volume, relative, true, &filter)
                    .map_err(fail)?,
                catalog
                    .roots_within(*volume, Some(relative))
                    .map_err(fail)?,
                self.place_path(place).map_or_else(
                    || relative.rsplit('/').next().unwrap_or(relative).to_owned(),
                    |path| super::folder_name(&path),
                ),
            ),
            RemoveScope::Missing => (
                catalog.missing_photos(&filter).map_err(fail)?,
                Vec::new(),
                "Missing Photos".to_owned(),
            ),
            RemoveScope::Photos(ids) => {
                let summary = catalog.removal_summary(ids).map_err(fail)?;
                return Ok(RemovalPlan {
                    photos: ids.clone(),
                    roots: Vec::new(),
                    name: count_label(summary.photos, "photo"),
                    summary,
                });
            }
        };
        let photos: Vec<PhotoId> = photos.into_iter().map(|photo| photo.id).collect();
        let summary = catalog.removal_summary(&photos).map_err(fail)?;
        Ok(RemovalPlan {
            photos,
            roots,
            summary,
            name,
        })
    }

    /// Removes `plan`'s photos and catalogued folders from the catalog (no
    /// file is touched), as one undoable step.
    pub fn remove_from_catalog(&mut self, plan: RemovalPlan) -> Result<String, String> {
        self.commit_pending()?;
        self.trash_idle()?;
        if plan.photos.is_empty() && plan.roots.is_empty() {
            return Err("nothing to remove".to_owned());
        }
        let catalog = self
            .catalog
            .as_mut()
            .map_err(|error| format!("The archive can't be opened: {error}"))?;
        let started = Instant::now();
        let removed = catalog
            .remove_photos_keeping_files_out(&plan.photos, &plan.roots)
            .map_err(|error| format!("could not remove the photos: {error}"))?;
        eprintln!(
            "library: removed {} photos and {} folders from the archive in {} ms",
            removed.count,
            removed.roots,
            started.elapsed().as_millis()
        );
        let label = match removed.count {
            1 => "Remove from Archive (1 Photo)".to_owned(),
            count => format!("Remove from Archive ({} Photos)", group_digits(count)),
        };
        let gone: HashSet<&PhotoId> = plan.photos.iter().collect();
        self.selection.retain(|id| !gone.contains(id));
        if self.selected.as_ref().is_some_and(|id| gone.contains(id)) {
            // The next photo left becomes current, or else the one before.
            let next = self.selected_index().and_then(|index| {
                let kept = |&index: &usize| {
                    let id = &self.rows[self.grid[index]].id;
                    (!gone.contains(id)).then(|| id.clone())
                };
                (index..self.grid.len())
                    .find_map(|index| kept(&index))
                    .or_else(|| (0..index).rev().find_map(|index| kept(&index)))
            });
            match next {
                Some(id) => self.select_only(id),
                None => self.selected = None,
            }
        }
        self.history.record(LibraryStep::Remove(RemoveStep {
            label: label.clone(),
            state: Rc::new(RefCell::new(Removal {
                photos: plan.photos,
                roots: plan.roots,
                removed,
            })),
        }));
        self.after_removal();
        Ok(label)
    }

    /// A folder or volume source that is no longer catalogued gives way to
    /// All Photos.
    pub(super) fn after_removal(&mut self) {
        self.reload_folders();
        let gone = match &self.source {
            Some(Source::Folder(folder)) => self.folders.tree.node_at(folder).is_none(),
            Some(Source::Volume(volume)) => self.folders.tree.volume(*volume).is_none(),
            _ => false,
        };
        if gone && let Err(error) = self.show_source(Source::All) {
            eprintln!("library: {error}");
        }
        self.catalog_changed();
    }

    /// Puts removed photos back; a note on those that could not come back.
    pub(super) fn undo_remove(&mut self, step: &RemoveStep) -> Result<Option<String>, String> {
        let catalog = self
            .catalog
            .as_mut()
            .map_err(|error| format!("The archive can't be opened: {error}"))?;
        let restored = catalog
            .restore_removed(&step.state.borrow().removed)
            .map_err(|error| format!("could not put the photos back: {error}"))?;
        self.catalog_changed();
        Ok(super::remove::conflict_note(&restored.conflicts))
    }

    pub(super) fn redo_remove(&mut self, step: &RemoveStep) -> Result<(), String> {
        let catalog = self
            .catalog
            .as_mut()
            .map_err(|error| format!("The archive can't be opened: {error}"))?;
        let mut state = step.state.borrow_mut();
        let removed = catalog
            .remove_photos_keeping_files_out(&state.photos, &state.roots)
            .map_err(|error| format!("could not remove the photos: {error}"))?;
        state.removed = removed;
        drop(state);
        self.after_removal();
        Ok(())
    }

    /// The relink sheet, the banner and the Info panel's Locate… line.
    pub(super) fn publish_relink(&self, app: &crate::AppWindow) {
        let state = app.global::<RelinkState>();
        let banner = self.relinking.moves.first();
        state.set_banner(banner.is_some());
        state.set_banner_text(
            banner
                .map(|group| self.move_text(group))
                .unwrap_or_default()
                .into(),
        );
        state.set_banner_more(
            i32::try_from(self.relinking.moves.len().saturating_sub(1)).unwrap_or(0),
        );
        let locate = self
            .info_photo_id()
            .and_then(|id| self.row(&id))
            .filter(|photo| photo.availability == Availability::Missing)
            .map(|_| "Missing: not found when its folder was last scanned.")
            .unwrap_or_default();
        state.set_locate_note(locate.into());
        state.set_folder_relinkable(match &self.source {
            Some(Source::Folder(folder)) => self
                .folders
                .tree
                .node_at(folder)
                .is_some_and(|node| node.folder_missing || node.missing > 0),
            _ => false,
        });
        state.set_locatable(self.selection.iter().any(|id| {
            self.row(id)
                .is_some_and(|photo| photo.availability != Availability::Online)
        }));
        state.set_removable(!self.selection.is_empty());
        state.set_has_moves(!self.relinking.moves.is_empty());
        state.set_missing(i32::try_from(self.relinking.missing).unwrap_or(i32::MAX));
        let Some(sheet) = &self.relinking.sheet else {
            state.set_open(false);
            return;
        };
        state.set_open(true);
        state.set_phase(sheet.phase.as_str().into());
        state.set_title(sheet.title.clone().into());
        state.set_from(sheet.from.clone().into());
        state.set_to(sheet.to.clone().into());
        let (move_index, destinations, chosen) =
            sheet
                .choices
                .as_ref()
                .map_or((0, Vec::new(), String::new()), |choices| {
                    let items: Vec<DropdownItem> = choices
                        .labels
                        .iter()
                        .enumerate()
                        .map(|(index, label)| DropdownItem {
                            label: label.clone().into(),
                            id: index.to_string().into(),
                            removable: false,
                        })
                        .collect();
                    (choices.index, items, choices.labels[choices.chosen].clone())
                });
        state.set_move_index(i32::try_from(move_index).unwrap_or(0));
        state.set_destinations(ModelRc::new(VecModel::from(destinations)));
        state.set_destination(chosen.into());
        state.set_progress(progress_text(sheet).into());
        let rows: Vec<RelinkRow> = sheet.plan.as_ref().map(plan_rows).unwrap_or_default();
        state.set_rows(ModelRc::new(VecModel::from(rows)));
        let conflicts = sheet.plan.as_ref().map_or(0, RelinkPlan::conflicts);
        state.set_conflicts(i32::try_from(conflicts).unwrap_or(i32::MAX));
        state.set_keep_older(sheet.keep_older);
        let count = sheet
            .plan
            .as_ref()
            .map_or(0, |plan| plan.targets(sheet.keep_older).len());
        state.set_note(
            match sheet.phase {
                Phase::Ready if count > 0 => {
                    "Edits, ratings, keywords, collections and cached previews move with the photos. Nothing on disk is changed."
                }
                Phase::Ready => "No photo was found to relink. Nothing has changed.",
                _ => "",
            }
            .into(),
        );
        state.set_error(sheet.error.clone().unwrap_or_default().into());
        state.set_confirm_label(
            if count > 0 {
                format!("Relink {}", group_digits(count))
            } else {
                "Relink".to_owned()
            }
            .into(),
        );
        state.set_can_confirm(sheet.phase == Phase::Ready && count > 0);
    }

    /// `ui.inspect`'s `missing`, `move_candidates` and `relink`.
    pub fn inspect_relink(&self) -> Value {
        let moves: Vec<Value> = self
            .relinking
            .moves
            .iter()
            .map(|group| {
                json!({
                    "from": self.relink_label(&group.from),
                    "to": self.relink_label(&group.to),
                    "from_path": group.from.display().to_string(),
                    "to_path": group.to.display().to_string(),
                    "photos": group.photos.len(),
                    "alternatives": group.alternatives.iter().map(|(to, count)| json!({
                        "to": self.relink_label(to),
                        "to_path": to.display().to_string(),
                        "photos": count,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        let relink = self.relinking.sheet.as_ref().map(|sheet| {
            let plan = sheet.plan.as_ref();
            json!({
                "open": true,
                "phase": sheet.phase.as_str(),
                "title": sheet.title,
                "from": sheet.from,
                "to": sheet.to,
                "destination": sheet.destination.display().to_string(),
                "destinations": sheet.choices.as_ref().map_or_else(Vec::new, |choices| choices.labels.clone()),
                "chosen": sheet.choices.as_ref().map(|choices| choices.chosen),
                "total": sheet.total,
                "listed": sheet.progress.listed.load(Ordering::Relaxed),
                "checked": sheet.progress.checked.load(Ordering::Relaxed),
                "found": plan.map(RelinkPlan::in_place),
                "by_name": plan.map(RelinkPlan::by_name),
                "conflicts": plan.map(RelinkPlan::conflicts),
                "not_found": plan.map(|plan| plan.not_found.len()),
                "differs": plan.map(|plan| plan.differs.iter().map(|(name, why)| json!({ "file": name, "why": why.label() })).collect::<Vec<_>>()),
                "keep_older": sheet.keep_older,
                "merges": plan.map(|plan| plan.merges(sheet.keep_older)),
                "confirm": plan.map(|plan| plan.targets(sheet.keep_older).len()),
                "plan_ms": plan.map(|plan| plan.elapsed.as_millis() as u64),
                "elapsed_ms": sheet.started.elapsed().as_millis() as u64,
                "error": sheet.error,
            })
        });
        let last = self.relinking.last.as_ref().map(|outcome| {
            json!({
                "relinked": outcome.relinked,
                "merged": outcome.merged,
                "skipped": outcome.skipped,
                "catalogued": outcome.catalogued.as_ref().map(|path| path.display().to_string()),
                "ms": outcome.elapsed.as_millis() as u64,
            })
        });
        json!({
            "missing": self.relinking.missing,
            "move_candidates": moves,
            "relink": relink.unwrap_or_else(|| json!({ "open": false })),
            "last_relink": last,
        })
    }
}

/// The planning thread: the subjects, the destination's catalogued rows,
/// then the plan, with its own catalog connection.
fn plan_on_thread(
    catalog_path: &Path,
    subjects: &Subjects,
    destination: &Path,
    progress: &PlanProgress,
    notify: &super::thumbnails::Notify,
    total: impl FnOnce(usize),
) -> Result<(RelinkSource, RelinkPlan), String> {
    let catalog = Library::open(catalog_path).map_err(|error| error.to_string())?;
    let source = match subjects {
        Subjects::Folder { volume, relative } => catalog.relink_folder(*volume, relative),
        Subjects::Photos(ids) => catalog.relink_photos(ids),
    }
    .map_err(|error| format!("could not read the missing photos: {error}"))?;
    if source.subjects.is_empty() {
        return Err("Every photo there is already present.".to_owned());
    }
    total(source.subjects.len());
    let rows = catalog
        .rows_under(destination)
        .map_err(|error| format!("could not read the archive: {error}"))?;
    drop(catalog);
    let done = std::sync::atomic::AtomicBool::new(false);
    let plan = thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                thread::sleep(PROGRESS_EVERY);
                notify();
            }
        });
        let plan = plan_relink(&source.subjects, destination, &rows, progress);
        done.store(true, Ordering::Relaxed);
        plan
    });
    let plan = plan.map_err(|error| match error.kind() {
        std::io::ErrorKind::Interrupted => "Cancelled".to_owned(),
        _ => format!("could not read {}: {error}", destination.display()),
    })?;
    Ok((source, plan))
}

fn progress_text(sheet: &Sheet) -> String {
    match sheet.phase {
        Phase::Applying => "Relinking…".to_owned(),
        Phase::Planning => {
            let checked = sheet.progress.checked.load(Ordering::Relaxed);
            let listed = sheet.progress.listed.load(Ordering::Relaxed);
            match sheet.total {
                Some(total) if checked > 0 => format!(
                    "Checking {} of {}…",
                    group_digits(checked.min(total)),
                    group_digits(total)
                ),
                _ if listed > 0 => format!("Looking for photos… {} files", group_digits(listed)),
                _ => "Looking for photos…".to_owned(),
            }
        }
        _ => String::new(),
    }
}

/// The plan's lines: found in place, found by name, conflicts, not found
/// and differs; lines with nothing are left out, except the first.
fn plan_rows(plan: &RelinkPlan) -> Vec<RelinkRow> {
    let mut rows = Vec::new();
    let mut line = |kind: &str, count: usize, label: &str, names: String| {
        rows.push(RelinkRow {
            kind: kind.into(),
            count: group_digits(count).into(),
            label: label.into(),
            names: names.into(),
        });
    };
    line(
        "found",
        plan.in_place(),
        "found: same name, size, content and capture time",
        String::new(),
    );
    if plan.by_name() > 0 {
        line(
            "by-name",
            plan.by_name(),
            "found by name elsewhere in the folder",
            String::new(),
        );
    }
    if plan.conflicts() > 0 {
        let names = plan
            .items
            .iter()
            .filter(|item| item.is_conflict())
            .map(|item| item.file_name.clone());
        line(
            "conflict",
            plan.conflicts(),
            "already in the archive there, with work of their own",
            names_text(names, plan.conflicts()),
        );
    }
    if !plan.not_found.is_empty() {
        line(
            "not-found",
            plan.not_found.len(),
            "not found",
            names_text(plan.not_found.iter().cloned(), plan.not_found.len()),
        );
    }
    let mut reasons: Vec<&'static str> = Vec::new();
    for (_, why) in &plan.differs {
        if !reasons.contains(&why.label()) {
            reasons.push(why.label());
        }
    }
    for reason in reasons {
        let names: Vec<String> = plan
            .differs
            .iter()
            .filter(|(_, why)| why.label() == reason)
            .map(|(name, _)| name.clone())
            .collect();
        let count = names.len();
        line(
            "differs",
            count,
            &format!("differs ({reason})"),
            names_text(names.into_iter(), count),
        );
    }
    rows
}

fn names_text(names: impl Iterator<Item = String>, count: usize) -> String {
    let shown: Vec<String> = names.take(NAMES_SHOWN).collect();
    let mut text = shown.join(", ");
    if count > shown.len() {
        text.push_str(", …");
    }
    text
}

fn relink_label(count: usize) -> String {
    match count {
        1 => "Relink (1 Photo)".to_owned(),
        count => format!("Relink ({} Photos)", group_digits(count)),
    }
}

fn group(count: u64) -> String {
    group_digits(usize::try_from(count).unwrap_or(usize::MAX))
}

fn count_label(count: u64, noun: &str) -> String {
    match count {
        1 => format!("1 {noun}"),
        count => format!("{} {noun}s", group(count)),
    }
}

fn join_and(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}
