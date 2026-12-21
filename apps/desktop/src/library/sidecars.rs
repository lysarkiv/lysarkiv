//! Catalog-to-sidecar writes run in order, off the UI thread.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;

use catalog_sqlite::{
    Availability, KeywordTree, Library, LibraryPhoto, PhotoFilter, PhotoId, SidecarSettings,
};
use photo_metadata::SidecarStamp;
use raw_loader::{
    SidecarBackup, SidecarExisting, SidecarExpectation, SidecarField, SidecarUpdate, SidecarWrite,
    SidecarWriteError, write_xmp_sidecar_with,
};
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::{LibraryController, thumbnails::Notify};
use crate::{AppWindow, CatalogSidecarState, SettingsWindow};

const FIELDS: &[SidecarField] = &[
    SidecarField::Title,
    SidecarField::Headline,
    SidecarField::Caption,
    SidecarField::Keywords,
    SidecarField::HierarchicalKeywords,
    SidecarField::Creators,
    SidecarField::Copyright,
    SidecarField::Location,
];

#[derive(Clone)]
struct Conflict {
    name: String,
    path: std::path::PathBuf,
    stamps: Vec<SidecarStamp>,
}

enum Request {
    Automatic(Vec<PhotoId>),
    Save(Option<Vec<PhotoId>>),
    Merge(BTreeMap<PhotoId, Conflict>),
}

#[derive(Default)]
struct Batch {
    written: usize,
    unchanged: usize,
    failed: usize,
    first_error: Option<String>,
    settled: Vec<PhotoId>,
    refreshed: Vec<PhotoId>,
    conflicts: BTreeMap<PhotoId, Conflict>,
}

impl Batch {
    fn fail(&mut self, message: String) {
        self.failed += 1;
        if self.first_error.is_none() {
            self.first_error = Some(message);
        }
    }

    fn message(&self) -> String {
        let mut message = format!(
            "Sidecars: {} saved, {} unchanged",
            self.written, self.unchanged
        );
        if let Some(error) = &self.first_error {
            message.push_str(&format!(", {} not saved ({error})", self.failed));
        }
        message
    }
}

struct Worker {
    requests: Sender<Request>,
    results: Receiver<Result<Batch, String>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn start(path: &Path, notify: Notify) -> Result<Self, String> {
        let path = path.to_owned();
        let (requests, receive) = mpsc::channel();
        let (send, results) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("sidecar-writer".into())
            .spawn(move || {
                while let Ok(request) = receive.recv() {
                    if stopped.load(Ordering::Acquire) {
                        break;
                    }
                    let result = run(&path, request, &stopped);
                    if send.send(result).is_err() {
                        break;
                    }
                    notify();
                }
            })
            .map_err(|error| format!("Could not start saving sidecars: {error}"))?;
        Ok(Self {
            requests,
            results,
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct Sidecars {
    worker: Option<Worker>,
    pending: usize,
    conflicts: BTreeMap<PhotoId, Conflict>,
    status: String,
}

impl Sidecars {
    pub(super) fn stop_threads(&mut self) -> crate::quit::Threads {
        self.pending = 0;
        self.worker
            .take()
            .and_then(|mut worker| worker.thread.take())
            .into_iter()
            .collect()
    }
}

impl LibraryController {
    pub(super) fn saved_sidecar_name(&self, photo: &LibraryPhoto) -> Option<String> {
        let catalog = self.catalog.as_ref().ok()?;
        let read = || -> Result<Option<String>, catalog_sqlite::CatalogError> {
            let Some((saved, _)) = catalog.last_sidecar_write(&photo.id, &photo.path)? else {
                return Ok(None);
            };
            Ok(catalog
                .sidecar_stamps(&photo.id)?
                .iter()
                .any(|stamp| {
                    stamp.file_name.eq_ignore_ascii_case(&saved.file_name)
                        && stamp.byte_size == saved.byte_size
                        && stamp.modified_ns == saved.modified_ns
                })
                .then_some(saved.file_name))
        };
        match read() {
            Ok(name) => name,
            Err(error) => {
                eprintln!(
                    "library: could not read last sidecar save for {}: {error}",
                    photo.id
                );
                None
            }
        }
    }

    pub fn sidecar_settings(&self) -> Result<SidecarSettings, String> {
        self.catalog
            .as_ref()
            .map_err(|error| format!("Catalog unavailable: {error}"))?
            .sidecar_settings()
            .map_err(|error| format!("Could not read sidecar settings: {error}"))
    }

    pub fn set_sidecar_settings(&mut self, settings: SidecarSettings) -> Result<(), String> {
        let was_on = self
            .sidecar_settings()
            .is_ok_and(|settings| settings.auto_write);
        self.catalog_mut()?
            .set_sidecar_settings(settings)
            .map_err(|error| format!("Could not save sidecar settings: {error}"))?;
        if settings.auto_write && !was_on {
            self.retry_sidecars();
        }
        self.publish_sidecars();
        Ok(())
    }

    pub(super) fn write_sidecars<'a>(&mut self, ids: impl Iterator<Item = &'a PhotoId>) {
        let ids: Vec<_> = ids.cloned().collect();
        if ids.is_empty() {
            return;
        }
        let result = self.sidecar_settings().and_then(|settings| {
            if settings.auto_write {
                self.catalog_mut()?
                    .mark_sidecars_pending(&ids)
                    .map_err(|error| format!("Could not queue sidecar saves: {error}"))?;
                self.queue_sidecars(Request::Automatic(ids))?;
            }
            Ok(())
        });
        if let Err(error) = result {
            self.sidecars.status = error.clone();
            self.add_problem(
                error,
                "",
                "Your edits are safe in the catalog. Check that the catalog's drive is connected, then turn \"Save sidecars automatically\" off and on to try again.",
            );
            self.publish_sidecars();
        }
    }

    /// Saves the sidecars still waiting from an earlier session, a volume
    /// that was offline, or a failed save, when automatic saving is on.
    pub(super) fn retry_sidecars(&mut self) {
        let result = self.sidecar_settings().and_then(|settings| {
            if !settings.auto_write {
                return Ok(());
            }
            let ids: Vec<_> = self
                .catalog
                .as_ref()
                .map_err(|error| error.to_string())?
                .pending_sidecars()
                .map_err(|error| format!("Could not read waiting sidecars: {error}"))?
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            if ids.is_empty() {
                return Ok(());
            }
            eprintln!("library: saving {} waiting sidecar(s)", ids.len());
            self.queue_sidecars(Request::Automatic(ids))
        });
        if let Err(error) = result {
            self.sidecars.status = error;
            self.publish_sidecars();
        }
    }

    pub fn save_sidecars(&mut self, selection_only: bool) -> Result<(), String> {
        self.commit_pending_edit()?;
        let ids = if selection_only {
            let mut ids = self.edit_targets();
            if ids.is_empty() {
                return Err("Select photos to save to sidecars".into());
            }
            let catalog = self.catalog_mut()?;
            catalog
                .mark_sidecars_pending(&ids)
                .map_err(|error| format!("Could not queue sidecar saves: {error}"))?;
            // Photos still waiting from earlier saves go along too.
            let waiting = catalog
                .pending_sidecars()
                .map_err(|error| format!("Could not read waiting sidecars: {error}"))?;
            for (id, _) in waiting {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            Some(ids)
        } else {
            self.catalog_mut()?
                .mark_all_sidecars_pending()
                .map_err(|error| format!("Could not queue sidecar saves: {error}"))?;
            None
        };
        self.queue_sidecars(Request::Save(ids))?;
        self.report(self.sidecar_status());
        Ok(())
    }

    pub fn merge_sidecar_conflicts(&mut self) -> Result<(), String> {
        if self.sidecars.conflicts.is_empty() {
            return Err("There are no sidecar conflicts to merge".into());
        }
        self.queue_sidecars(Request::Merge(self.sidecars.conflicts.clone()))
    }

    fn queue_sidecars(&mut self, request: Request) -> Result<(), String> {
        if self.sidecars.worker.is_none() {
            let path = self.catalog_path().ok_or("No catalog is open")?;
            self.sidecars.worker = Some(Worker::start(path, Arc::clone(&self.notify))?);
        }
        self.sidecars
            .worker
            .as_ref()
            .expect("sidecar worker started")
            .requests
            .send(request)
            .map_err(|_| "The sidecar writer stopped".to_owned())?;
        self.sidecars.pending += 1;
        self.sidecars.status = "Saving sidecars…".into();
        self.publish_sidecars();
        Ok(())
    }

    pub(super) fn drain_sidecars(&mut self) -> bool {
        let Some(worker) = &self.sidecars.worker else {
            return false;
        };
        let mut changed = false;
        let mut refreshed = Vec::new();
        loop {
            match worker.results.try_recv() {
                Ok(result) => {
                    changed = true;
                    self.sidecars.pending -= 1;
                    self.sidecars.status = match result {
                        Ok(batch) => {
                            let message = batch.message();
                            refreshed.extend(batch.refreshed);
                            for id in batch.settled {
                                self.sidecars.conflicts.remove(&id);
                            }
                            self.sidecars.conflicts.extend(batch.conflicts);
                            message
                        }
                        Err(error) => error,
                    };
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.sidecars.pending = 0;
                    self.sidecars.worker = None;
                    self.sidecars.status = "The sidecar writer stopped".into();
                    changed = true;
                    break;
                }
            }
        }
        if changed {
            if !refreshed.is_empty()
                && let Err(error) = self.refresh_sidecar_rows(&refreshed)
            {
                self.sidecars.status.push_str(&format!(" · {error}"));
            }
            self.notice = Some(self.sidecar_status());
            self.info_details = None;
            self.publish_sidecars();
        }
        changed
    }

    fn refresh_sidecar_rows(&mut self, ids: &[PhotoId]) -> Result<(), String> {
        let catalog = self.catalog.as_ref().map_err(|error| error.to_string())?;
        let visible: Vec<_> = ids
            .iter()
            .filter(|id| self.row_of.contains_key(*id))
            .cloned()
            .collect();
        let photos = catalog
            .photos(&visible)
            .map_err(|error| error.to_string())?;
        self.refresh_sidecar_keywords(ids);
        self.upsert(photos);
        self.refilter();
        self.update_filter_suggestions();
        Ok(())
    }

    pub(super) fn sidecars_busy(&self) -> bool {
        self.sidecars.pending != 0
    }

    fn waiting_sidecars(&self) -> usize {
        self.catalog
            .as_ref()
            .ok()
            .and_then(|catalog| catalog.pending_sidecar_count().ok())
            .unwrap_or_default()
    }

    fn sidecar_status(&self) -> String {
        let mut parts = Vec::new();
        if !self.sidecars.status.is_empty() {
            parts.push(self.sidecars.status.clone());
        }
        let waiting = self.waiting_sidecars();
        let conflicts = self.sidecars.conflicts.len();
        if waiting > conflicts && !self.sidecars_busy() {
            let waiting = waiting - conflicts;
            let auto = self
                .sidecar_settings()
                .is_ok_and(|settings| settings.auto_write);
            parts.push(if auto {
                format!("{waiting} sidecar(s) not saved yet; they are tried again when their photos are available")
            } else {
                format!("{waiting} sidecar(s) not saved yet. Use Library → Metadata → Save to Sidecars")
            });
        }
        if let Some(first) = self.sidecars.conflicts.values().next() {
            parts.push(format!(
                "{conflicts} sidecar conflict(s): {} changed outside the app. See Settings → This catalog.",
                first.name
            ));
        }
        parts.join(" · ")
    }

    pub(super) fn publish_sidecars(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<CatalogSidecarState>();
        state.set_busy(self.sidecars_busy());
        state.set_has_conflicts(!self.sidecars.conflicts.is_empty());
        match self.sidecar_settings() {
            Ok(settings) => {
                state.set_available(true);
                state.set_auto_write(settings.auto_write);
                state.set_merge_changed(settings.merge_changed);
                state.set_merge_existing(settings.merge_existing);
                state.set_status(self.sidecar_status().into());
            }
            Err(error) => {
                state.set_available(false);
                state.set_status(error.into());
            }
        }
        crate::preferences::with_window(|window| show_settings(&app, window));
    }

    pub fn inspect_sidecars(&self) -> Value {
        let settings = self.sidecar_settings();
        json!({
            "auto_write": settings.as_ref().map(|settings| settings.auto_write).ok(),
            "merge_changed": settings.as_ref().map(|settings| settings.merge_changed).ok(),
            "merge_existing": settings.as_ref().map(|settings| settings.merge_existing).ok(),
            "busy": self.sidecars_busy(),
            "waiting": self.waiting_sidecars(),
            "status": self.sidecar_status(),
            "conflicts": self.sidecars.conflicts.values().map(|conflict| &conflict.name).collect::<Vec<_>>(),
        })
    }
}

pub(crate) fn show_settings(app: &AppWindow, window: &SettingsWindow) {
    let source = app.global::<CatalogSidecarState>();
    let target = window.global::<CatalogSidecarState>();
    target.set_available(source.get_available());
    target.set_auto_write(source.get_auto_write());
    target.set_merge_changed(source.get_merge_changed());
    target.set_merge_existing(source.get_merge_existing());
    target.set_busy(source.get_busy());
    target.set_has_conflicts(source.get_has_conflicts());
    target.set_status(source.get_status());
}

fn run(path: &Path, request: Request, stop: &AtomicBool) -> Result<Batch, String> {
    let error = |error| format!("Could not save sidecars: {error}");
    if !path.is_file() {
        return Err("Could not save sidecars: the catalog is no longer available".into());
    }
    let mut catalog = Library::open(path).map_err(error)?;
    let automatic = matches!(request, Request::Automatic(_));
    // Read before the photos: a request after this bumps the generation,
    // so its mark stays for the next save.
    let generations: BTreeMap<PhotoId, i64> = catalog
        .pending_sidecars()
        .map_err(error)?
        .into_iter()
        .collect();
    let photos = match &request {
        Request::Automatic(ids) | Request::Save(Some(ids)) => catalog.photos(ids),
        Request::Save(None) => catalog.all_photos(&PhotoFilter::default()),
        Request::Merge(conflicts) => catalog.photos(&conflicts.keys().cloned().collect::<Vec<_>>()),
    }
    .map_err(error)?;
    let mut batch = Batch::default();
    if let Request::Merge(conflicts) = &request
        && photos.len() < conflicts.len()
    {
        let found: std::collections::BTreeSet<_> = photos.iter().map(|photo| &photo.id).collect();
        for (id, conflict) in conflicts {
            if !found.contains(id) {
                batch.fail(format!(
                    "{}: Photo is no longer in the catalog",
                    conflict.name
                ));
                batch.settled.push(id.clone());
            }
        }
    }
    let tree = catalog.keyword_tree().map_err(error)?;
    for photo in photos {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let settings = catalog.sidecar_settings().map_err(error)?;
        if automatic && !settings.auto_write {
            break;
        }
        let approved = match &request {
            Request::Merge(approved) => approved.get(&photo.id),
            _ => None,
        };
        match write(
            &mut catalog,
            &photo,
            &tree,
            settings,
            approved,
            &mut batch.refreshed,
        ) {
            Ok(written) => {
                batch.written += usize::from(written);
                batch.unchanged += usize::from(!written);
                if let Some(generation) = generations.get(&photo.id)
                    && let Err(problem) = catalog.settle_sidecar_pending(&photo.id, *generation)
                {
                    batch.fail(format!("{}: {problem}", photo.file_name));
                }
                batch.settled.push(photo.id);
            }
            Err(WriteProblem::Conflict(stamps)) => {
                batch.conflicts.insert(
                    photo.id,
                    Conflict {
                        name: photo.file_name,
                        path: photo.path,
                        stamps,
                    },
                );
            }
            Err(WriteProblem::Failed(error)) => {
                batch.fail(format!("{}: {error}", photo.file_name));
            }
        }
    }
    Ok(batch)
}

enum WriteProblem {
    Conflict(Vec<SidecarStamp>),
    Failed(String),
}

fn write(
    catalog: &mut Library,
    photo: &LibraryPhoto,
    tree: &KeywordTree,
    settings: SidecarSettings,
    approved: Option<&Conflict>,
    refreshed: &mut Vec<PhotoId>,
) -> Result<bool, WriteProblem> {
    let failed = WriteProblem::Failed;
    if photo.availability != Availability::Online {
        return Err(failed(format!(
            "Original is {}",
            photo.availability.as_str()
        )));
    }
    let original =
        fs::symlink_metadata(&photo.path).map_err(|error| failed(format!("Original: {error}")))?;
    if !original.is_file()
        || photo
            .identity
            .as_ref()
            .is_some_and(|identity| *identity != library_index::file_identity(&original))
    {
        return Err(failed(
            "Original changed; synchronize its folder before saving".into(),
        ));
    }
    if approved.is_some_and(|conflict| conflict.path != photo.path) {
        return Err(failed(
            "Original moved since the conflict; save it again".into(),
        ));
    }
    let _writing = render_core::writes::WRITES
        .enter()
        .ok_or_else(|| failed("The app is closing".into()))?;

    if let Some(conflict) = approved {
        return merge_conflict(catalog, photo, settings, &conflict.stamps, refreshed);
    }
    let stamps = catalog.sidecar_stamps(&photo.id).map_err(catalog_problem)?;
    match write_checked(catalog, photo, tree, settings, stamps) {
        Err(WriteProblem::Conflict(current)) if settings.merge_changed => {
            merge_conflict(catalog, photo, settings, &current, refreshed)
        }
        result => result,
    }
}

fn catalog_problem(error: catalog_sqlite::CatalogError) -> WriteProblem {
    WriteProblem::Failed(error.to_string())
}

fn merge_conflict(
    catalog: &mut Library,
    photo: &LibraryPhoto,
    settings: SidecarSettings,
    approved: &[SidecarStamp],
    refreshed: &mut Vec<PhotoId>,
) -> Result<bool, WriteProblem> {
    let stamps = || {
        let mut stamps = raw_loader::xmp_sidecar_stamps(&photo.path);
        stamps.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        stamps
    };
    let mut expected = approved.to_vec();
    expected.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    let current = stamps();
    if current != expected {
        return Err(WriteProblem::Conflict(current));
    }
    if !settings.merge_existing && !expected.is_empty() {
        return Err(WriteProblem::Failed(
            "This catalog is set to leave other apps' sidecars alone".into(),
        ));
    }

    let mut details = catalog
        .photo_details(&photo.id)
        .map_err(catalog_problem)?
        .unwrap_or_default();
    details.sidecar = raw_loader::read_xmp_sidecar(&photo.path);
    let current = stamps();
    if current != expected {
        return Err(WriteProblem::Conflict(current));
    }
    if details.sidecar.is_none() && !current.is_empty() {
        return Err(WriteProblem::Failed(
            "The changed sidecar cannot be read".into(),
        ));
    }
    details.sidecar_stamps = current;
    catalog
        .refresh_sidecar(&photo.id, &details)
        .map_err(catalog_problem)?;
    refreshed.push(photo.id.clone());
    let reloaded = catalog
        .photo(&photo.id)
        .map_err(catalog_problem)?
        .filter(|row| {
            row.path == photo.path
                && row.identity == photo.identity
                && row.availability == Availability::Online
        })
        .ok_or_else(|| WriteProblem::Failed("The original changed while merging".into()))?;
    let tree = catalog.keyword_tree().map_err(catalog_problem)?;
    write_checked(catalog, &reloaded, &tree, settings, expected)
}

fn write_checked(
    catalog: &mut Library,
    photo: &LibraryPhoto,
    tree: &KeywordTree,
    settings: SidecarSettings,
    stamps: Vec<SidecarStamp>,
) -> Result<bool, WriteProblem> {
    let failed = WriteProblem::Failed;
    let last = catalog
        .last_sidecar_write(&photo.id, &photo.path)
        .map_err(catalog_problem)?;
    let own = last
        .as_ref()
        .filter(|(stamp, created)| {
            *created
                && stamps.iter().any(|entry| {
                    entry.file_name.eq_ignore_ascii_case(&stamp.file_name)
                        && entry.byte_size == stamp.byte_size
                        && entry.modified_ns == stamp.modified_ns
                })
        })
        .map(|(stamp, _)| stamp);
    let mut descriptive = photo.effective_descriptive().cloned().unwrap_or_default();
    let keywords = tree.export_keywords(&photo.keywords.assigned);
    descriptive.keywords = keywords.with_hierarchy;
    descriptive.hierarchical_keywords = keywords.paths;
    // Recorded before the rename, so a rescan that sees the new file first
    // knows it is ours; undone if the rename fails.
    let mut started = None;
    let result = write_xmp_sidecar_with(
        &photo.path,
        &SidecarWrite {
            update: SidecarUpdate {
                descriptive: &descriptive,
                fields: FIELDS,
                metadata_date: None,
            },
            expected: SidecarExpectation::Unchanged(stamps),
            backup: if own.is_some() {
                SidecarBackup::Skip
            } else {
                SidecarBackup::Once
            },
            existing: if settings.merge_existing {
                SidecarExisting::Merge
            } else {
                SidecarExisting::AppCreated(own)
            },
        },
        &mut |install| {
            let created_here = install.created || (own.is_some() && own == install.previous);
            started = Some(
                catalog
                    .begin_sidecar_write(&photo.id, &photo.path, install.installed, created_here)
                    .map_err(|error| format!("Could not record the save: {error}"))?,
            );
            Ok(())
        },
    );
    let written = match result {
        Ok(written) => written,
        Err(error) => {
            let mut message = error.to_string();
            if let Some(previous) = started.take()
                && let Err(undo) = catalog.cancel_sidecar_write(&photo.id, previous)
            {
                message.push_str(&format!("; its record could not be undone: {undo}"));
            }
            return Err(match error {
                SidecarWriteError::Conflict { current } => WriteProblem::Conflict(current),
                _ => failed(message),
            });
        }
    };
    if let Some(installed) = &written.installed {
        let created_here = written.created || (own.is_some() && own == written.previous.as_ref());
        catalog
            .record_sidecar_write(
                &photo.id,
                &photo.path,
                installed,
                &written.stamps,
                created_here,
            )
            .map_err(|error| {
                failed(format!(
                    "Sidecar was saved, but its stamp could not be recorded: {error}"
                ))
            })?;
    }
    Ok(written.written)
}
