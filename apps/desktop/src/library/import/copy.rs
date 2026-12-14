//! Import's Copy mode (#305): the destination, organise and rename
//! choices (remembered in a small text file next to the catalog, with the
//! mode last used per kind of source), and the copy run.
//!
//! The run copies the checked photos one at a time on its own thread with
//! `library_index::copy_verified` (a hidden temporary file, a SHA-256
//! read-back, never over a file) and feeds each verified copy to the index
//! service's import as it goes, so Previous Import fills while it runs.
//! Cancel stops at the next chunk; what is verified stays. Eject after
//! import unmounts the card once everything verified.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;

use library_index::{
    BY_DATE, CopyError, CopyRequest, ImportNaming, Organise, Placement, copy_verified,
    remove_leftovers, sidecars, sync_folder,
};
use render_core::export::NamingFacts;

use super::super::{count_label, folder_name, group_digits, volumes};
use super::{ImportMode, LibraryController, Message, PlaceKind};
use crate::help::tilde;

/// "Into one folder"'s name until the user gives one.
pub(super) const DEFAULT_FOLDER_NAME: &str = "Imported";
/// The rename template offered first.
pub(super) const DEFAULT_RENAME: &str = "{date}-{original}";
/// Failures named in the status line; the rest are counted.
const FAILURES_NAMED: usize = 2;

/// Organise's presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OrganiseKind {
    /// By date: a template of the export's tokens, [`BY_DATE`] at first.
    Date,
    /// Into one folder.
    Folder,
    /// Keep the source's folders.
    Keep,
}

impl OrganiseKind {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::Folder => "folder",
            Self::Keep => "keep",
        }
    }

    pub(super) fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "date" => Self::Date,
            "folder" => Self::Folder,
            "keep" => Self::Keep,
            _ => return None,
        })
    }

    pub(super) const fn index(self) -> i32 {
        match self {
            Self::Date => 0,
            Self::Folder => 1,
            Self::Keep => 2,
        }
    }
}

/// Copy's choices and the mode last used per kind of source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ImportSettings {
    pub adopt_file_culling: bool,
    pub destination: PathBuf,
    pub organise: OrganiseKind,
    pub date_template: String,
    pub folder_name: String,
    /// Rename with `rename_template` (or keep the original names).
    pub rename: bool,
    pub rename_template: String,
    /// "card", "disk", "share" or "folder".
    pub modes: BTreeMap<String, ImportMode>,
}

impl Default for ImportSettings {
    fn default() -> Self {
        Self {
            adopt_file_culling: true,
            destination: std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/"))
                .join("Pictures"),
            organise: OrganiseKind::Date,
            date_template: BY_DATE.to_owned(),
            folder_name: DEFAULT_FOLDER_NAME.to_owned(),
            rename: false,
            rename_template: DEFAULT_RENAME.to_owned(),
            modes: BTreeMap::new(),
        }
    }
}

impl ImportSettings {
    /// `<catalog>.import-settings`, beside the export's.
    pub(super) fn path_for(catalog: &Path) -> PathBuf {
        let mut name = catalog.file_name().unwrap_or_default().to_os_string();
        name.push(".import-settings");
        catalog.with_file_name(name)
    }

    /// The remembered choices; defaults where there are none.
    pub(super) fn load(path: Option<&Path>) -> Self {
        path.and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    pub(super) fn save(&self, path: Option<&Path>) {
        let Some(path) = path else { return };
        if let Err(error) = std::fs::write(path, self.to_text()) {
            eprintln!(
                "library: could not remember the import settings in {}: {error}",
                path.display()
            );
        }
    }

    /// Reads `key=value` lines; unknown keys and bad values keep the
    /// defaults.
    fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            match key.trim() {
                "adopt_file_culling" => settings.adopt_file_culling = value.trim() != "false",
                "destination" if value.starts_with('/') => {
                    settings.destination = PathBuf::from(value);
                }
                "organise" => {
                    if let Some(kind) = OrganiseKind::parse(value.trim()) {
                        settings.organise = kind;
                    }
                }
                "date_template" if !value.trim().is_empty() => {
                    settings.date_template = value.to_owned();
                }
                "folder_name" if !value.trim().is_empty() => {
                    settings.folder_name = value.to_owned();
                }
                "rename" => settings.rename = value.trim() == "template",
                "rename_template" if !value.trim().is_empty() => {
                    settings.rename_template = value.to_owned();
                }
                key => {
                    if let Some(kind) = key.strip_prefix("mode.") {
                        let mode = match value.trim() {
                            "add" => ImportMode::Add,
                            "copy" => ImportMode::Copy,
                            _ => continue,
                        };
                        settings.modes.insert(kind.to_owned(), mode);
                    }
                }
            }
        }
        settings
    }

    fn to_text(&self) -> String {
        let mut text = String::new();
        let _ = writeln!(text, "adopt_file_culling={}", self.adopt_file_culling);
        let _ = writeln!(text, "destination={}", self.destination.display());
        let _ = writeln!(text, "organise={}", self.organise.as_str());
        let _ = writeln!(text, "date_template={}", self.date_template);
        let _ = writeln!(text, "folder_name={}", self.folder_name);
        let _ = writeln!(
            text,
            "rename={}",
            if self.rename { "template" } else { "original" }
        );
        let _ = writeln!(text, "rename_template={}", self.rename_template);
        for (kind, mode) in &self.modes {
            let _ = writeln!(text, "mode.{kind}={}", mode.as_str());
        }
        text
    }

    /// The mode for a kind of source: the last used, or Copy for a card
    /// and Add otherwise.
    pub(super) fn mode_for(&self, kind: PlaceKind) -> ImportMode {
        self.modes
            .get(mode_key(kind))
            .copied()
            .unwrap_or(if kind == PlaceKind::Card {
                ImportMode::Copy
            } else {
                ImportMode::Add
            })
    }

    pub(super) fn remember_mode(&mut self, kind: PlaceKind, mode: ImportMode) {
        self.modes.insert(mode_key(kind).to_owned(), mode);
    }

    /// The text Organise's field shows: the date template, the folder's
    /// name, or nothing when the source's folders are kept.
    pub(super) fn organise_text(&self) -> &str {
        match self.organise {
            OrganiseKind::Date => &self.date_template,
            OrganiseKind::Folder => &self.folder_name,
            OrganiseKind::Keep => "",
        }
    }

    /// Where under the destination each copy goes, or what is wrong.
    pub(super) fn naming(&self) -> Result<ImportNaming, String> {
        let organise = match self.organise {
            OrganiseKind::Date => Organise::Template(self.date_template.clone()),
            OrganiseKind::Folder => {
                let name = self.folder_name.trim();
                if name.is_empty() {
                    return Err("Name the folder to copy into.".to_owned());
                }
                if name.contains(['/', '{', '}']) {
                    return Err("The folder's name cannot hold /, { or }.".to_owned());
                }
                Organise::Template(name.to_owned())
            }
            OrganiseKind::Keep => Organise::KeepFolders,
        };
        let rename = self.rename.then_some(self.rename_template.as_str());
        ImportNaming::new(&organise, rename)
    }
}

/// The settings' key for a kind of source (a recent one is a folder).
fn mode_key(kind: PlaceKind) -> &'static str {
    match kind {
        PlaceKind::Card => "card",
        PlaceKind::Disk => "disk",
        PlaceKind::Share => "share",
        PlaceKind::Folder | PlaceKind::Recent => "folder",
    }
}

/// One photo to copy.
pub(super) struct CopyJob {
    pub source: PathBuf,
    /// Its capture time and camera when the sheet read them; the run reads
    /// them itself otherwise (only if the names need them).
    pub facts: Option<NamingFacts>,
}

/// What the copy thread says.
pub(super) enum CopyMessage {
    /// One photo done: its copy (or the identical file kept), or why not.
    Done(Result<library_index::Copied, (PathBuf, String)>),
    /// The thread is done (before the index service's feed closes), the
    /// folders it wrote in flushed to disk but for `unsynced`.
    Finished {
        cancelled: bool,
        unsynced: Vec<String>,
    },
}

/// Eject after import's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Eject {
    /// Asked for; waits for the run to end.
    Wanted {
        mount: PathBuf,
        name: String,
    },
    Ejecting {
        name: String,
    },
    Ejected {
        name: String,
    },
    /// Not ejected: not everything verified, or the system said no.
    Kept {
        name: String,
        reason: String,
    },
}

/// The copy part of a run, and of its outcome.
#[derive(Clone, Debug)]
pub(super) struct CopyRun {
    pub destination: PathBuf,
    pub cancel: Arc<AtomicBool>,
    /// Bytes written so far, by the copy thread.
    pub bytes: Arc<AtomicU64>,
    pub total_bytes: u64,
    pub processed: usize,
    pub copied: usize,
    /// Byte-identical files already there, kept and catalogued.
    pub existing: usize,
    pub failed: Vec<(PathBuf, String)>,
    pub sidecars: usize,
    pub sidecar_errors: Vec<String>,
    /// Folders whose new names could not be flushed to disk.
    pub unsynced: Vec<String>,
    pub finished: bool,
    pub cancelled: bool,
    pub eject: Option<Eject>,
}

impl CopyRun {
    pub(super) fn apply(&mut self, message: CopyMessage) {
        match message {
            CopyMessage::Done(result) => {
                self.processed += 1;
                match result {
                    Ok(done) => {
                        match done.placement {
                            Placement::Copied => self.copied += 1,
                            Placement::Existing => self.existing += 1,
                        }
                        self.sidecars += done.sidecars.len();
                        self.sidecar_errors.extend(done.sidecar_errors);
                    }
                    Err((source, error)) => {
                        eprintln!(
                            "library: import could not copy {}: {error}",
                            source.display()
                        );
                        self.failed.push((source, error));
                    }
                }
            }
            CopyMessage::Finished {
                cancelled,
                unsynced,
            } => {
                for error in &unsynced {
                    eprintln!("library: import could not flush {error}");
                }
                self.finished = true;
                self.cancelled = cancelled;
                self.unsynced = unsynced;
            }
        }
    }

    /// `None` when every photo and sidecar was copied and verified (or
    /// found there) and is on disk: only then is the card ejected. Else
    /// why it is kept.
    pub(super) fn unverified(&self, total: usize) -> Option<&'static str> {
        if !self.finished || self.cancelled || !self.failed.is_empty() || self.processed != total {
            Some("not every photo was copied")
        } else if !self.sidecar_errors.is_empty() {
            Some("not every sidecar was copied")
        } else if !self.unsynced.is_empty() {
            Some("not every copy could be flushed to disk")
        } else {
            None
        }
    }

    /// "Copied 212 photos from EOS_DIGITAL to 2026, 2 failed: …".
    pub(super) fn label(&self, source: &Path, total: usize) -> String {
        let mut label = if self.cancelled {
            format!(
                "Import cancelled: copied {} of {}",
                group_digits(self.copied + self.existing),
                count_label(total, "photo")
            )
        } else {
            format!(
                "Copied {} from {} to {}",
                count_label(self.copied, "photo"),
                folder_name(source),
                tilde(&self.destination)
            )
        };
        if self.existing > 0 && !self.cancelled {
            let _ = write!(label, ", {} already there", group_digits(self.existing));
        }
        if !self.failed.is_empty() {
            let named: Vec<String> = self
                .failed
                .iter()
                .take(FAILURES_NAMED)
                .map(|(path, error)| format!("{} ({error})", folder_name(path)))
                .collect();
            let _ = write!(
                label,
                ", {} failed: {}",
                group_digits(self.failed.len()),
                named.join("; ")
            );
            if self.failed.len() > FAILURES_NAMED {
                let _ = write!(
                    label,
                    " and {} more",
                    group_digits(self.failed.len() - FAILURES_NAMED)
                );
            }
        }
        if !self.sidecar_errors.is_empty() {
            let _ = write!(
                label,
                ", {} not copied",
                count_label(self.sidecar_errors.len(), "sidecar")
            );
        }
        if !self.unsynced.is_empty() {
            let _ = write!(
                label,
                ", {} not flushed to disk",
                count_label(self.unsynced.len(), "folder")
            );
        }
        match &self.eject {
            Some(Eject::Ejecting { name }) => {
                let _ = write!(label, ". Ejecting {name}…");
            }
            Some(Eject::Ejected { name }) => {
                let _ = write!(label, ". {name} was ejected.");
            }
            Some(Eject::Kept { name, reason }) => {
                let _ = write!(label, ". {name} was not ejected: {reason}");
            }
            Some(Eject::Wanted { .. }) | None => {}
        }
        label
    }

    pub(super) fn inspect(&self) -> serde_json::Value {
        serde_json::json!({
            "destination": self.destination.display().to_string(),
            "processed": self.processed,
            "copied": self.copied,
            "existing": self.existing,
            "failed": self.failed.iter().map(|(path, error)| serde_json::json!({
                "path": path.display().to_string(),
                "error": error,
            })).collect::<Vec<_>>(),
            "sidecars": self.sidecars,
            "sidecar_errors": self.sidecar_errors,
            "unsynced": self.unsynced,
            "bytes": self.bytes.load(Ordering::Relaxed),
            "total_bytes": self.total_bytes,
            "finished": self.finished,
            "cancelled": self.cancelled,
            "eject": self.eject.as_ref().map(|eject| match eject {
                Eject::Wanted { .. } => "wanted".to_owned(),
                Eject::Ejecting { .. } => "ejecting".to_owned(),
                Eject::Ejected { .. } => "ejected".to_owned(),
                Eject::Kept { reason, .. } => format!("kept: {reason}"),
            }),
        })
    }
}

/// What a copy run copies, where to, and how it is named.
pub(super) struct CopyPlan {
    pub jobs: Vec<CopyJob>,
    /// The source: Keep the source's folders keeps the folders under it.
    pub root: PathBuf,
    pub destination: PathBuf,
    pub naming: ImportNaming,
    pub cancel: Arc<AtomicBool>,
    /// Bytes written so far, for the progress bar.
    pub bytes: Arc<AtomicU64>,
}

/// Copies the plan's jobs on a thread named `import-copy`, sending each
/// verified copy to `feed` (the index service's import) and what
/// happened to `send`.
pub(super) fn spawn_copy(
    plan: CopyPlan,
    feed: mpsc::Sender<Vec<PathBuf>>,
    send: impl Fn(CopyMessage) + Send + 'static,
) -> std::io::Result<()> {
    let CopyPlan {
        jobs,
        root,
        destination,
        naming,
        cancel,
        bytes,
    } = plan;
    thread::Builder::new()
        .name("import-copy".to_owned())
        .spawn(move || {
            let mut tidied: HashSet<PathBuf> = HashSet::new();
            let mut siblings: HashMap<PathBuf, Vec<OsString>> = HashMap::new();
            let mut cancelled = false;
            let mut written: HashSet<PathBuf> = HashSet::new();
            for job in jobs {
                if cancel.load(Ordering::Acquire) {
                    cancelled = true;
                    break;
                }
                let facts = if naming.uses_capture_facts() {
                    job.facts
                        .unwrap_or_else(|| NamingFacts::read(&job.source))
                } else {
                    NamingFacts::default()
                };
                let target = destination.join(naming.relative(&root, &job.source, &facts));
                let Some(folder) = target.parent() else {
                    continue;
                };
                if let Err(error) = std::fs::create_dir_all(folder) {
                    send(CopyMessage::Done(Err((
                        job.source,
                        format!("Could not make {}: {error}", folder.display()),
                    ))));
                    continue;
                }
                if tidied.insert(folder.to_path_buf()) {
                    let removed = remove_leftovers(folder);
                    if removed > 0 {
                        eprintln!(
                            "library: removed {removed} unfinished copies an earlier import left in {}",
                            folder.display()
                        );
                    }
                }
                let parent = job.source.parent().unwrap_or(Path::new("/")).to_path_buf();
                let names = siblings.entry(parent.clone()).or_insert_with(|| {
                    std::fs::read_dir(&parent)
                        .map(|entries| entries.flatten().map(|entry| entry.file_name()).collect())
                        .unwrap_or_default()
                });
                let found = sidecars(&job.source, names);
                let result = copy_verified(
                    &CopyRequest {
                        source: &job.source,
                        target: &target,
                        sidecars: &found,
                    },
                    &cancel,
                    &mut |written| {
                        bytes.fetch_add(written, Ordering::Relaxed);
                    },
                );
                match result {
                    Ok(done) => {
                        if done.placement == Placement::Copied || !done.sidecars.is_empty() {
                            written.insert(folder.to_path_buf());
                        }
                        let _ = feed.send(vec![done.path.clone()]);
                        send(CopyMessage::Done(Ok(done)));
                    }
                    Err(CopyError::Cancelled) => {
                        cancelled = true;
                        break;
                    }
                    Err(CopyError::Failed(error)) => {
                        send(CopyMessage::Done(Err((job.source, error))));
                    }
                }
            }
            let unsynced = sync_folders(&destination, &written);
            // Before the feed closes, so the import's end finds it.
            send(CopyMessage::Finished {
                cancelled,
                unsynced,
            });
            drop(feed);
        })
        .map(|_| ())
}

impl LibraryController {
    /// Copy's destination.
    pub fn set_import_destination(&mut self, folder: &Path) -> Result<(), String> {
        if !folder.is_absolute() {
            return Err(format!("{} is not an absolute path", folder.display()));
        }
        self.importing.settings.destination = folder.to_path_buf();
        self.save_import_settings();
        if let Some(sheet) = self.importing.sheet.as_mut() {
            sheet.problem = None;
        }
        self.update_ui();
        Ok(())
    }

    /// The destination, for the folder picker to start in.
    pub fn import_destination(&self) -> PathBuf {
        self.importing.settings.destination.clone()
    }

    /// Organise: `preset` "date", "folder" or "keep"; `text` the date
    /// template or the folder's name, when given.
    pub fn set_import_organise(
        &mut self,
        preset: Option<&str>,
        text: Option<&str>,
    ) -> Result<(), String> {
        let settings = &mut self.importing.settings;
        if let Some(preset) = preset {
            settings.organise = OrganiseKind::parse(preset)
                .ok_or_else(|| format!("no organise preset `{preset}`"))?;
        }
        if let Some(text) = text {
            match settings.organise {
                OrganiseKind::Date => settings.date_template = text.to_owned(),
                OrganiseKind::Folder => settings.folder_name = text.to_owned(),
                OrganiseKind::Keep => {}
            }
        }
        self.save_import_settings();
        self.update_ui();
        Ok(())
    }

    /// Rename: with `template` (or the original names).
    pub fn set_import_rename(
        &mut self,
        rename: bool,
        template: Option<&str>,
    ) -> Result<(), String> {
        let settings = &mut self.importing.settings;
        settings.rename = rename;
        if let Some(template) = template {
            settings.rename_template = template.to_owned();
        }
        self.save_import_settings();
        self.update_ui();
        Ok(())
    }

    /// Whether Copy renames.
    pub fn import_renames(&self) -> bool {
        self.importing.settings.rename
    }

    pub fn set_import_file_culling(&mut self, on: bool) -> Result<(), String> {
        if self.importing.sheet.is_none() {
            return Err("the import sheet is not open".to_owned());
        }
        self.importing.settings.adopt_file_culling = on;
        self.save_import_settings();
        self.update_ui();
        Ok(())
    }

    /// Eject after import (offered for a card; off when the sheet opens).
    pub fn set_import_eject(&mut self, on: bool) -> Result<(), String> {
        let sheet = self
            .importing
            .sheet
            .as_mut()
            .ok_or("the import sheet is not open")?;
        sheet.eject = on;
        self.update_ui();
        Ok(())
    }

    pub(super) fn save_import_settings(&self) {
        self.importing
            .settings
            .save(self.importing.settings_path.as_deref());
    }

    /// Ejects the card of a run that verified everything, on a thread.
    pub(super) fn eject_after_import(&mut self) {
        let Some(copy) = self
            .importing
            .last_outcome
            .as_mut()
            .and_then(|outcome| outcome.copy.as_mut())
        else {
            return;
        };
        let Some(Eject::Wanted { mount, name }) = copy.eject.clone() else {
            return;
        };
        copy.eject = Some(Eject::Ejecting { name: name.clone() });
        let card = name.clone();
        let sender = self.importing.sender.clone();
        let notify = Arc::clone(&self.notify);
        let spawned = thread::Builder::new()
            .name("import-eject".to_owned())
            .spawn(move || {
                let result = volumes::eject(&mount);
                let _ = sender.send(Message::Ejected { name, result });
                notify();
            });
        if let Err(error) = spawned
            && let Some(copy) = self
                .importing
                .last_outcome
                .as_mut()
                .and_then(|outcome| outcome.copy.as_mut())
        {
            copy.eject = Some(Eject::Kept {
                name: card,
                reason: error.to_string(),
            });
        }
    }
}

/// Flushes to disk each folder copies went into, and the folders above
/// them up to the destination's own (which may have made them), before
/// the run says it is done or the card is ejected. Returns the failures.
fn sync_folders(destination: &Path, written: &HashSet<PathBuf>) -> Vec<String> {
    let mut folders: Vec<&Path> = Vec::new();
    for folder in written {
        let mut folder = folder.as_path();
        while folder.starts_with(destination) {
            folders.push(folder);
            match folder.parent() {
                Some(parent) => folder = parent,
                None => break,
            }
        }
    }
    if !written.is_empty()
        && let Some(parent) = destination.parent()
    {
        folders.push(parent);
    }
    // The deepest first, so each folder's own name is flushed after it.
    folders.sort_by_key(|folder| (std::cmp::Reverse(folder.components().count()), *folder));
    folders.dedup();
    folders
        .into_iter()
        .filter_map(|folder| {
            sync_folder(folder)
                .err()
                .map(|error| format!("{}: {error}", folder.display()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> CopyRun {
        CopyRun {
            destination: PathBuf::from("/tmp/pwl-import-test"),
            cancel: Arc::new(AtomicBool::new(false)),
            bytes: Arc::new(AtomicU64::new(0)),
            total_bytes: 0,
            processed: 0,
            copied: 0,
            existing: 0,
            failed: Vec::new(),
            sidecars: 0,
            sidecar_errors: Vec::new(),
            unsynced: Vec::new(),
            finished: false,
            cancelled: false,
            eject: None,
        }
    }

    fn copied(name: &str, sidecar_errors: Vec<String>) -> CopyMessage {
        CopyMessage::Done(Ok(library_index::Copied {
            path: PathBuf::from("/tmp/pwl-import-test").join(name),
            placement: Placement::Copied,
            bytes: 1,
            sidecars: Vec::new(),
            sidecar_errors,
        }))
    }

    #[test]
    fn the_card_stays_mounted_unless_everything_is_verified_and_on_disk() {
        let finished = CopyMessage::Finished {
            cancelled: false,
            unsynced: Vec::new(),
        };
        let mut all = run();
        all.apply(copied("A.CR3", Vec::new()));
        assert!(all.unverified(1).is_some(), "not finished yet");
        all.apply(finished);
        assert_eq!(all.unverified(1), None);
        assert!(all.unverified(2).is_some(), "a photo is missing");

        let mut sidecar = run();
        sidecar.apply(copied("A.CR3", vec!["Could not write A.xmp".to_owned()]));
        sidecar.apply(CopyMessage::Finished {
            cancelled: false,
            unsynced: Vec::new(),
        });
        assert_eq!(sidecar.unverified(1), Some("not every sidecar was copied"));
        assert!(
            sidecar
                .label(Path::new("/Volumes/EOS_DIGITAL"), 1)
                .contains("1 sidecar not copied")
        );

        let mut unsynced = run();
        unsynced.apply(copied("A.CR3", Vec::new()));
        unsynced.apply(CopyMessage::Finished {
            cancelled: false,
            unsynced: vec!["/tmp/pwl-import-test: I/O error".to_owned()],
        });
        assert_eq!(
            unsynced.unverified(1),
            Some("not every copy could be flushed to disk")
        );

        let mut cancelled = run();
        cancelled.apply(copied("A.CR3", Vec::new()));
        cancelled.apply(CopyMessage::Finished {
            cancelled: true,
            unsynced: Vec::new(),
        });
        assert_eq!(cancelled.unverified(1), Some("not every photo was copied"));
    }

    #[test]
    fn the_folders_written_in_are_flushed_up_to_the_destinations_own() {
        let root = std::env::temp_dir().join(format!("pwl-import-sync-{}", std::process::id()));
        let destination = root.join("Pictures");
        let day = destination.join("2026/2026-12-12");
        std::fs::create_dir_all(&day).expect("folders");
        let written: HashSet<PathBuf> = [day.clone()].into_iter().collect();
        assert!(sync_folders(&destination, &written).is_empty());
        let gone: HashSet<PathBuf> = [destination.join("gone")].into_iter().collect();
        let errors = sync_folders(&destination, &gone);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("gone"), "{errors:?}");
        assert!(sync_folders(&destination, &HashSet::new()).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn settings_round_trip_and_default_to_copy_for_cards() {
        let defaults = ImportSettings::default();
        assert!(defaults.adopt_file_culling);
        assert!(defaults.destination.ends_with("Pictures"));
        assert_eq!(defaults.mode_for(PlaceKind::Card), ImportMode::Copy);
        assert_eq!(defaults.mode_for(PlaceKind::Share), ImportMode::Add);
        assert_eq!(defaults.organise_text(), BY_DATE);
        let mut settings = ImportSettings {
            adopt_file_culling: false,
            destination: PathBuf::from("/tmp/pwl import"),
            organise: OrganiseKind::Folder,
            folder_name: "Trip = 2026".to_owned(),
            rename: true,
            rename_template: "{date}_{original}".to_owned(),
            ..ImportSettings::default()
        };
        settings.remember_mode(PlaceKind::Card, ImportMode::Add);
        settings.remember_mode(PlaceKind::Recent, ImportMode::Copy);
        let read = ImportSettings::parse(&settings.to_text());
        assert_eq!(read, settings);
        assert_eq!(read.mode_for(PlaceKind::Card), ImportMode::Add);
        assert_eq!(read.mode_for(PlaceKind::Folder), ImportMode::Copy);
        assert_eq!(
            read.naming()
                .expect("valid")
                .relative(
                    Path::new("/card"),
                    Path::new("/card/DCIM/IMG_1.CR3"),
                    &NamingFacts {
                        capture_time: Some("2026-12-12T09:30:00".to_owned()),
                        camera: None,
                        version: None,
                    }
                )
                .display()
                .to_string(),
            "Trip = 2026/20261212_IMG_1.CR3"
        );
        // Bad lines keep the defaults.
        let bad =
            ImportSettings::parse("destination=relative\norganise=sideways\nmode.card=move\n");
        assert_eq!(bad, ImportSettings::default());
        let folder = ImportSettings {
            organise: OrganiseKind::Folder,
            folder_name: "a/b".to_owned(),
            ..ImportSettings::default()
        };
        assert!(folder.naming().is_err());
    }
}
