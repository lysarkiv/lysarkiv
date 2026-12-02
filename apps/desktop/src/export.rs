//! File ▸ Export… (#62): exports the Library selection, or the photo open
//! in Develop, as sRGB JPEGs through `render-core`, the same render as
//! `pwl export`, with each photo's stored develop settings.
//!
//! The batch runs on one background thread at the utility QoS class (below
//! the interactive Develop view) with at most [`max_workers`] strip workers,
//! and posts its progress back through [`ExportState`]'s `wake`, like the
//! Library's indexing. Cancel stops at the next strip; render-core writes
//! through a temporary file, so a cancelled photo leaves nothing behind.
//! The dialog's choices are remembered in a small text file next to the
//! catalog.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

use catalog_sqlite::Availability;
use render_core::export::{
    BatchSummary, DEFAULT_QUALITY, ExportBatch, ExportJob, ExportOptions, ExportOutcome,
    ExportSize, FilenameTemplate, KeywordExport, OverwritePolicy, run_batch,
};
use slint::ComponentHandle;

use crate::library::{LibraryController, picker};
use crate::{AppWindow, Editor, ExportState, LibraryState};

/// JPEG's own limit on either dimension.
const MAX_LONG_EDGE: u32 = 65_535;

/// Strip workers for one export: half the cores, at most four, so the
/// Develop view keeps most of the machine.
pub fn max_workers() -> NonZeroUsize {
    let cores = std::thread::available_parallelism().map_or(2, NonZeroUsize::get);
    NonZeroUsize::new((cores / 2).clamp(1, 4)).expect("at least one worker")
}

/// The dialog's choices, remembered between exports.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportSettings {
    pub folder: Option<PathBuf>,
    pub size: ExportSize,
    pub quality: u8,
    pub suffix: String,
    pub policy: OverwritePolicy,
    /// Embed Exif basics and the descriptive IPTC/XMP fields (#191).
    pub metadata: bool,
    /// Leave the GPS position out of embedded metadata.
    pub strip_gps: bool,
    /// Keywords with their hierarchy, or only the assigned ones (#228).
    pub keywords: KeywordExport,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            folder: None,
            size: ExportSize::LongEdge(2048),
            quality: DEFAULT_QUALITY,
            suffix: String::new(),
            policy: OverwritePolicy::default(),
            metadata: true,
            strip_gps: false,
            keywords: KeywordExport::WithHierarchy,
        }
    }
}

impl ExportSettings {
    /// Where the settings of the catalog at `catalog` are kept.
    pub fn path_for(catalog: &Path) -> PathBuf {
        let mut name = catalog.file_name().unwrap_or_default().to_os_string();
        name.push(".export-settings");
        catalog.with_file_name(name)
    }

    /// Reads `key=value` lines; unknown keys and bad values keep defaults.
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            match key.trim() {
                "folder" if !value.is_empty() => settings.folder = Some(PathBuf::from(value)),
                "size" if value == "original" => settings.size = ExportSize::Original,
                "size" => {
                    if let Some(edge) = value.parse().ok().filter(|&edge| edge > 0) {
                        settings.size = ExportSize::LongEdge(edge);
                    }
                }
                "quality" => {
                    if let Some(quality) = value
                        .parse()
                        .ok()
                        .filter(|quality| (1..=100).contains(quality))
                    {
                        settings.quality = quality;
                    }
                }
                "suffix" if FilenameTemplate::with_suffix(value).is_ok() => {
                    settings.suffix = value.to_owned();
                }
                "overwrite" => {
                    if let Some(policy) = OverwritePolicy::parse(value) {
                        settings.policy = policy;
                    }
                }
                "metadata" => {
                    if let Some(on) = parse_flag(value) {
                        settings.metadata = on;
                    }
                }
                "strip_gps" => {
                    if let Some(on) = parse_flag(value) {
                        settings.strip_gps = on;
                    }
                }
                "keywords" => {
                    if let Some(choice) = KeywordExport::parse(value) {
                        settings.keywords = choice;
                    }
                }
                _ => {}
            }
        }
        settings
    }

    pub fn to_text(&self) -> String {
        let mut text = String::new();
        if let Some(folder) = self.folder.as_deref().and_then(Path::to_str) {
            let _ = writeln!(text, "folder={folder}");
        }
        match self.size {
            ExportSize::Original => text.push_str("size=original\n"),
            ExportSize::LongEdge(edge) => {
                let _ = writeln!(text, "size={edge}");
            }
        }
        let _ = writeln!(text, "quality={}", self.quality);
        let _ = writeln!(text, "suffix={}", self.suffix);
        let _ = writeln!(text, "overwrite={}", self.policy.as_str());
        let _ = writeln!(text, "metadata={}", self.metadata);
        let _ = writeln!(text, "strip_gps={}", self.strip_gps);
        let _ = writeln!(text, "keywords={}", self.keywords.as_str());
        text
    }

    fn load(path: Option<&Path>) -> Self {
        path.and_then(|path| std::fs::read_to_string(path).ok())
            .map_or_else(Self::default, |text| Self::parse(&text))
    }

    fn save(&self, path: Option<&Path>) {
        let Some(path) = path else { return };
        if let Err(error) = std::fs::write(path, self.to_text()) {
            eprintln!(
                "export: could not remember the settings in {}: {error}",
                path.display()
            );
        }
    }
}

/// The dialog's Keywords choice for `choice`: 0 with hierarchy, 1 leaves
/// only.
pub fn keywords_mode(choice: KeywordExport) -> i32 {
    match choice {
        KeywordExport::WithHierarchy => 0,
        KeywordExport::LeavesOnly => 1,
    }
}

pub fn keyword_choice(mode: i32) -> KeywordExport {
    if mode == 1 {
        KeywordExport::LeavesOnly
    } else {
        KeywordExport::WithHierarchy
    }
}

fn parse_flag(value: &str) -> Option<bool> {
    match value.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// A message from the export thread.
enum Message {
    Started { index: usize, name: String },
    Finished { failure: Option<String> },
    Done(BatchSummary),
}

struct Running {
    cancel: Arc<AtomicBool>,
    receiver: mpsc::Receiver<Message>,
    thread: Option<JoinHandle<()>>,
    total: usize,
    finished: usize,
    folder: PathBuf,
    first_failure: Option<String>,
    /// Photos left out because their originals are offline.
    offline: usize,
}

pub struct ExportController {
    app: slint::Weak<AppWindow>,
    settings_path: Option<PathBuf>,
    settings: ExportSettings,
    /// The photos the open dialog would export.
    pending: Vec<ExportJob>,
    running: Option<Running>,
    /// The open dialog's photos left out because they are offline.
    offline: usize,
    wake_pending: Arc<AtomicBool>,
    workers: NonZeroUsize,
    /// Run below Develop; off only in tests on a loaded machine.
    background: bool,
}

impl ExportController {
    pub fn new(app: &AppWindow, catalog: Option<&Path>) -> Self {
        let settings_path = catalog.map(ExportSettings::path_for);
        Self {
            app: app.as_weak(),
            settings: ExportSettings::load(settings_path.as_deref()),
            settings_path,
            pending: Vec::new(),
            running: None,
            offline: 0,
            wake_pending: Arc::new(AtomicBool::new(false)),
            workers: max_workers(),
            background: true,
        }
    }

    /// Runs exports at the normal priority: utility threads can starve on a
    /// machine saturated by other work, which a timed test cannot afford.
    #[cfg(test)]
    pub fn run_at_normal_priority(&mut self) {
        self.background = false;
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn settings(&self) -> &ExportSettings {
        &self.settings
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Opens the dialog for `jobs`; `left_out` explains photos that cannot
    /// be exported (offline, unsupported).
    pub fn open(&mut self, jobs: Vec<ExportJob>, left_out: LeftOut) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<ExportState>();
        if self.running.is_some() {
            return;
        }
        if jobs.is_empty() {
            let reason = left_out
                .reason()
                .unwrap_or_else(|| "no photo is selected".to_owned());
            state.set_progress_label(format!("Nothing to export: {reason}").into());
            state.set_status_visible(true);
            return;
        }
        let count = jobs.len();
        self.pending = jobs;
        self.offline = left_out.offline_count();
        state.set_title(
            if count == 1 {
                "Export 1 Photo".to_owned()
            } else {
                format!("Export {count} Photos")
            }
            .into(),
        );
        state.set_note(left_out.note().into());
        let settings = &self.settings;
        state.set_folder(
            settings
                .folder
                .as_deref()
                .map(|folder| folder.display().to_string())
                .unwrap_or_default()
                .into(),
        );
        state.set_size_mode(i32::from(settings.size != ExportSize::Original));
        if let ExportSize::LongEdge(edge) = settings.size {
            state.set_long_edge(edge.to_string().into());
        }
        state.set_quality(i32::from(settings.quality));
        state.set_suffix(settings.suffix.clone().into());
        state.set_policy(match settings.policy {
            OverwritePolicy::Skip => 0,
            OverwritePolicy::Number => 1,
            OverwritePolicy::Overwrite => 2,
        });
        state.set_metadata(settings.metadata);
        state.set_strip_gps(settings.strip_gps);
        state.set_keywords_mode(keywords_mode(settings.keywords));
        state.set_dialog_open(true);
        self.edited();
    }

    /// The dialog's current choices, or why they cannot be used.
    fn read_dialog(&self) -> Result<ExportSettings, String> {
        let app = self.app.upgrade().ok_or("the window is gone")?;
        let state = app.global::<ExportState>();
        let size = if state.get_size_mode() == 0 {
            ExportSize::Original
        } else {
            let text = state.get_long_edge();
            let edge = text
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|edge| (1..=MAX_LONG_EDGE).contains(edge))
                .ok_or_else(|| format!("The long edge must be 1 to {MAX_LONG_EDGE} pixels."))?;
            ExportSize::LongEdge(edge)
        };
        let quality = u8::try_from(state.get_quality().clamp(1, 100)).unwrap_or(DEFAULT_QUALITY);
        let suffix = state.get_suffix().to_string();
        FilenameTemplate::with_suffix(&suffix).map_err(|error| format!("File name: {error}."))?;
        let policy = match state.get_policy() {
            0 => OverwritePolicy::Skip,
            2 => OverwritePolicy::Overwrite,
            _ => OverwritePolicy::Number,
        };
        let folder = self.settings.folder.clone();
        let settings = ExportSettings {
            folder,
            size,
            quality,
            suffix,
            policy,
            metadata: state.get_metadata(),
            strip_gps: state.get_strip_gps(),
            keywords: keyword_choice(state.get_keywords_mode()),
        };
        if settings.folder.is_none() {
            return Err("Choose a destination folder.".to_owned());
        }
        Ok(settings)
    }

    /// Refreshes the example file name and the reason Export is disabled.
    pub fn edited(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<ExportState>();
        let suffix = state.get_suffix().to_string();
        let example = match (FilenameTemplate::with_suffix(&suffix), self.pending.first()) {
            (Ok(template), Some(job)) => template.file_name(&job.source),
            _ => String::new(),
        };
        state.set_example(example.into());
        let problem = self.read_dialog().err().unwrap_or_default();
        state.set_problem(problem.into());
    }

    /// The folder the picker should start in.
    pub fn folder(&self) -> Option<PathBuf> {
        self.settings.folder.clone()
    }

    pub fn set_folder(&mut self, folder: PathBuf) {
        if let Some(app) = self.app.upgrade() {
            app.global::<ExportState>()
                .set_folder(folder.display().to_string().into());
        }
        self.settings.folder = Some(folder);
        self.edited();
    }

    pub fn close_dialog(&mut self) {
        self.pending.clear();
        if let Some(app) = self.app.upgrade() {
            app.global::<ExportState>().set_dialog_open(false);
            app.invoke_focus_current();
        }
    }

    /// Starts the batch for the dialog's photos with its choices, which are
    /// remembered for next time.
    pub fn start(&mut self) {
        if self.running.is_some() || self.pending.is_empty() {
            return;
        }
        let settings = match self.read_dialog() {
            Ok(settings) => settings,
            Err(problem) => {
                if let Some(app) = self.app.upgrade() {
                    app.global::<ExportState>().set_problem(problem.into());
                }
                return;
            }
        };
        settings.save(self.settings_path.as_deref());
        self.settings = settings.clone();
        let folder = settings.folder.clone().unwrap_or_default();
        let batch = ExportBatch {
            jobs: std::mem::take(&mut self.pending),
            options: ExportOptions {
                size: settings.size,
                quality: settings.quality,
                metadata: settings.metadata,
                strip_gps: settings.strip_gps,
                keywords: settings.keywords,
            },
            folder: folder.clone(),
            template: FilenameTemplate::with_suffix(&settings.suffix).unwrap_or_default(),
            policy: settings.policy,
            workers: Some(self.workers),
            worker_start: self.background.then_some(lower_priority as fn()),
        };
        let total = batch.jobs.len();
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let notify = wake_notifier(self.app.clone(), Arc::clone(&self.wake_pending));
        let thread_cancel = Arc::clone(&cancel);
        let background = self.background;
        let thread = std::thread::Builder::new()
            .name("export".to_owned())
            .spawn(move || {
                if background {
                    lower_priority();
                }
                let send = |message| {
                    let _ = sender.send(message);
                    notify();
                };
                let summary =
                    run_batch(&batch, &thread_cancel, |progress| match &progress.outcome {
                        None => send(Message::Started {
                            index: progress.index,
                            name: file_name(&progress.source),
                        }),
                        Some(outcome) => send(Message::Finished {
                            failure: match outcome {
                                ExportOutcome::Failed(message) => {
                                    Some(format!("{}: {message}", file_name(&progress.source)))
                                }
                                _ => None,
                            },
                        }),
                    });
                send(Message::Done(summary));
            });
        let thread = match thread {
            Ok(thread) => thread,
            Err(error) => {
                self.show_status(false, 0.0, format!("Could not start the export: {error}"));
                return;
            }
        };
        self.running = Some(Running {
            cancel,
            receiver,
            thread: Some(thread),
            total,
            finished: 0,
            folder,
            first_failure: None,
            offline: std::mem::take(&mut self.offline),
        });
        if let Some(app) = self.app.upgrade() {
            app.global::<ExportState>().set_dialog_open(false);
            app.invoke_focus_current();
        }
        self.show_status(true, 0.0, format!("Exporting {total} photos…"));
    }

    /// Asks the running batch to stop; it does after the current strip.
    pub fn cancel(&mut self) {
        if let Some(running) = &self.running {
            running.cancel.store(true, Ordering::Relaxed);
            self.show_status(true, self.fraction(), "Cancelling…".to_owned());
        }
    }

    pub fn dismiss_status(&mut self) {
        if self.running.is_none()
            && let Some(app) = self.app.upgrade()
        {
            app.global::<ExportState>().set_status_visible(false);
        }
    }

    fn fraction(&self) -> f32 {
        self.running.as_ref().map_or(0.0, |running| {
            running.finished as f32 / running.total.max(1) as f32
        })
    }

    fn show_status(&self, running: bool, progress: f32, label: String) {
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<ExportState>();
            state.set_running(running);
            state.set_progress(progress);
            state.set_progress_label(label.into());
            state.set_status_visible(true);
        }
    }

    /// Applies the export thread's progress. Returns `true` once the batch
    /// has finished (or there is none).
    pub fn drain(&mut self) -> bool {
        self.wake_pending.store(false, Ordering::Release);
        let Some(running) = self.running.as_mut() else {
            return true;
        };
        let mut label = None;
        let mut done = None;
        while let Ok(message) = running.receiver.try_recv() {
            match message {
                Message::Started { index, name } => {
                    if !running.cancel.load(Ordering::Relaxed) {
                        label = Some(format!(
                            "Exporting {} of {} — {name}",
                            index + 1,
                            running.total
                        ));
                    }
                }
                Message::Finished { failure } => {
                    running.finished += 1;
                    if let Some(failure) = failure {
                        eprintln!("export: {failure}");
                        running.first_failure.get_or_insert(failure);
                    }
                }
                Message::Done(summary) => done = Some(summary),
            }
        }
        if let Some(summary) = done {
            let mut running = self.running.take().expect("running");
            if let Some(thread) = running.thread.take() {
                let _ = thread.join();
            }
            self.show_status(false, 1.0, summary_label(&summary, &running));
            return true;
        }
        if let Some(label) = label {
            self.show_status(true, self.fraction(), label);
        } else if let Some(app) = self.app.upgrade() {
            app.global::<ExportState>().set_progress(self.fraction());
        }
        false
    }

    /// Cancels a running batch and waits for its thread.
    #[cfg(test)]
    pub fn shutdown(&mut self) {
        crate::quit::join(self.stop_threads());
    }

    /// Cancels a running batch and hands its thread over without waiting
    /// (#234). The render stops at its next check; a file is written to a
    /// temporary name and renamed only while
    /// [`render_core::writes::WRITES`] is open, so quitting leaves each
    /// export whole or absent.
    pub fn stop_threads(&mut self) -> crate::quit::Threads {
        let Some(mut running) = self.running.take() else {
            return Vec::new();
        };
        running.cancel.store(true, Ordering::Relaxed);
        running.thread.take().into_iter().collect()
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn summary_label(summary: &BatchSummary, running: &Running) -> String {
    let photos = |count: usize| {
        if count == 1 {
            "1 photo".to_owned()
        } else {
            format!("{count} photos")
        }
    };
    let folder = running.folder.file_name().map_or_else(
        || running.folder.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let mut label = if summary.cancelled {
        format!(
            "Export cancelled: {} written to {folder}",
            photos(summary.written())
        )
    } else {
        format!("Exported {} to {folder}", photos(summary.written()))
    };
    if summary.skipped() > 0 {
        let _ = write!(label, ", {} skipped (already there)", summary.skipped());
    }
    if running.offline > 0 {
        let _ = write!(label, ", {} skipped (original offline)", running.offline);
    }
    if summary.failed() > 0 {
        let _ = write!(label, ", {} failed", summary.failed());
        if let Some(failure) = &running.first_failure {
            let _ = write!(label, " ({failure})");
        }
    }
    label
}

fn wake_notifier(app: slint::Weak<AppWindow>, pending: Arc<AtomicBool>) -> impl Fn() + Send {
    move || {
        if pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let woken = app.upgrade_in_event_loop(|app| app.global::<ExportState>().invoke_wake());
        if woken.is_err() {
            // No event loop (headless tests): the owner drains explicitly.
            pending.store(false, Ordering::Release);
        }
    }
}

/// Runs the calling thread at the utility QoS class, below the interactive
/// Develop view. New threads do not inherit it, so the export thread and
/// each of its strip workers call this, as do the Library's thumbnail
/// renderers (#108).
#[cfg(target_os = "macos")]
pub(crate) fn lower_priority() {
    // SAFETY: changes only the calling thread's own QoS class; no memory is
    // passed.
    let status =
        unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0) };
    if status != 0 {
        eprintln!(
            "photo-workflow warning: could not lower a background thread's priority ({status})"
        );
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn lower_priority() {}

/// The photos File ▸ Export… leaves out, and why.
#[derive(Debug, Default)]
pub struct LeftOut {
    /// Photos whose originals are offline, counted per volume name
    /// (#227 step 3): their previews cannot be exported.
    pub offline: BTreeMap<String, usize>,
    /// The others: missing, unsupported, unreadable settings.
    pub other: Vec<String>,
}

impl LeftOut {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_empty(&self) -> bool {
        self.offline.is_empty() && self.other.is_empty()
    }

    pub fn offline_count(&self) -> usize {
        self.offline.values().sum()
    }

    /// "3 photos skipped: their originals are offline on “NAS”. Connect it
    /// to export them."
    fn offline_line(&self) -> Option<String> {
        let count = self.offline_count();
        if count == 0 {
            return None;
        }
        let names: Vec<String> = self
            .offline
            .iter()
            .map(|(name, photos)| {
                if self.offline.len() == 1 {
                    format!("“{name}”")
                } else {
                    format!("“{name}” ({photos})")
                }
            })
            .collect();
        let on = match names.as_slice() {
            [one] => one.clone(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
            [] => String::new(),
        };
        Some(if count == 1 {
            format!("1 photo skipped: its original is offline on {on}.")
        } else {
            format!("{count} photos skipped: their originals are offline on {on}.")
        })
    }

    /// The dialog's note under the title.
    pub fn note(&self) -> String {
        let other = match self.other.as_slice() {
            [] => None,
            [one] => Some(format!("Left out: {one}.")),
            [first, ..] => Some(format!(
                "{} photos left out, e.g. {first}.",
                self.other.len()
            )),
        };
        [self.offline_line(), other]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Why nothing can be exported.
    fn reason(&self) -> Option<String> {
        self.offline_line()
            .map(|line| line.trim_end_matches('.').to_owned())
            .or_else(|| self.other.first().cloned())
    }
}

/// What File ▸ Export… would export now: the Library selection, or the
/// photo open in Develop, each with its stored develop settings, and the
/// photos it leaves out.
pub fn jobs(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
) -> (Vec<ExportJob>, LeftOut) {
    let (mut jobs, mut left_out) = (Vec::new(), LeftOut::default());
    if !app.global::<LibraryState>().get_active() {
        if let Some(volume) = library.borrow().develop_offline_volume() {
            left_out.offline.insert(volume, 1);
            return (jobs, left_out);
        }
        if let Some(reason) = library.borrow().develop_unsupported() {
            left_out.other.push(reason);
            return (jobs, left_out);
        }
        let edits = editor.edits.borrow();
        if let Some(source) = editor.photo() {
            match edits.document().committed().to_edit_parameters() {
                Ok(edits) => {
                    let (descriptive, keywords) = library.borrow().develop_export_metadata();
                    jobs.push(ExportJob {
                        source,
                        edits,
                        descriptive,
                        keywords,
                    });
                }
                Err(error) => left_out
                    .other
                    .push(format!("{}: {error}", file_name(&source))),
            }
        }
        return (jobs, left_out);
    }
    let library = library.borrow();
    for photo in library.selected_photos() {
        if photo.availability == Availability::Offline {
            *left_out
                .offline
                .entry(library.volume_name(photo.volume))
                .or_default() += 1;
            continue;
        }
        if let Some(blocker) = LibraryController::export_blocker(photo) {
            left_out.other.push(blocker);
            continue;
        }
        let edits = if editor.catalog_path.is_none() {
            develop_settings::DevelopSettings::default()
                .to_edit_parameters()
                .ok()
        } else {
            editor.stored_edits(&photo.id)
        };
        match edits {
            Some(edits) => jobs.push(ExportJob {
                source: photo.path.clone(),
                edits,
                descriptive: photo.effective_descriptive().cloned(),
                keywords: library.export_keywords(photo),
            }),
            None => left_out.other.push(format!(
                "{}: its develop settings cannot be read",
                photo.file_name
            )),
        }
    }
    (jobs, left_out)
}

/// Connects [`ExportState`] to a new [`ExportController`].
pub fn install(
    app: &AppWindow,
    library: &Rc<RefCell<LibraryController>>,
    editor: &Rc<Editor>,
) -> Rc<RefCell<ExportController>> {
    let controller = Rc::new(RefCell::new(ExportController::new(
        app,
        editor.catalog_path.as_deref(),
    )));
    let state = app.global::<ExportState>();
    crate::commands::output::register_export(&editor.commands, app);

    let (weak, export, library, editor) = (
        app.as_weak(),
        Rc::clone(&controller),
        Rc::clone(library),
        Rc::clone(editor),
    );
    state.on_open(move || {
        let Some(app) = weak.upgrade() else { return };
        let (jobs, left_out) = jobs(&app, &library, &editor);
        export.borrow_mut().open(jobs, left_out);
    });

    let export = Rc::clone(&controller);
    state.on_choose_folder(move || {
        // The modal panel runs the event loop: hold no borrow across it.
        let start = export.borrow().folder();
        match picker::pick_export_folder(start.as_deref()) {
            Ok(Some(folder)) => export.borrow_mut().set_folder(folder),
            Ok(None) => {}
            Err(error) => eprintln!("export: {error}"),
        }
    });

    let export = Rc::clone(&controller);
    state.on_use_folder(move |folder| {
        export
            .borrow_mut()
            .set_folder(PathBuf::from(folder.as_str()));
    });

    let export = Rc::clone(&controller);
    state.on_edited(move || export.borrow_mut().edited());
    let export = Rc::clone(&controller);
    state.on_start(move || export.borrow_mut().start());
    let export = Rc::clone(&controller);
    state.on_close_dialog(move || export.borrow_mut().close_dialog());
    let export = Rc::clone(&controller);
    state.on_cancel_export(move || export.borrow_mut().cancel());
    let export = Rc::clone(&controller);
    state.on_dismiss_status(move || export.borrow_mut().dismiss_status());
    let export = Rc::clone(&controller);
    state.on_wake(move || {
        export.borrow_mut().drain();
    });
    controller
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_reports_offline_photos_per_volume() {
        let mut left_out = LeftOut::default();
        assert_eq!(left_out.note(), "");
        left_out.offline.insert("NAS".to_owned(), 1);
        assert_eq!(
            left_out.note(),
            "1 photo skipped: its original is offline on “NAS”."
        );
        left_out.offline.insert("NAS".to_owned(), 9);
        left_out.offline.insert("Card".to_owned(), 3);
        left_out.other.push("a.cr3 is missing".to_owned());
        assert_eq!(
            left_out.note(),
            "12 photos skipped: their originals are offline on “Card” (3) and “NAS” (9). \
             Left out: a.cr3 is missing."
        );
        assert_eq!(
            left_out.reason().as_deref(),
            Some("12 photos skipped: their originals are offline on “Card” (3) and “NAS” (9)")
        );
        assert_eq!(left_out.offline_count(), 12);
    }

    #[test]
    fn settings_round_trip_and_ignore_bad_values() {
        let settings = ExportSettings {
            folder: Some(PathBuf::from("/tmp/out folder")),
            size: ExportSize::LongEdge(3000),
            quality: 77,
            suffix: "-web".to_owned(),
            policy: OverwritePolicy::Skip,
            metadata: false,
            strip_gps: true,
            keywords: KeywordExport::LeavesOnly,
        };
        assert_eq!(ExportSettings::parse(&settings.to_text()), settings);
        // Settings saved before #191 embed metadata and keep GPS, and
        // before #228 write keywords with their hierarchy.
        let older = ExportSettings::parse("quality=80\n");
        assert!(older.metadata && !older.strip_gps);
        assert_eq!(older.keywords, KeywordExport::WithHierarchy);
        let original = ExportSettings {
            size: ExportSize::Original,
            ..ExportSettings::default()
        };
        assert_eq!(ExportSettings::parse(&original.to_text()), original);
        let bad = ExportSettings::parse(
            "size=0\nquality=101\nsuffix=a/b\noverwrite=never\nmetadata=no\nstrip_gps=1\n\
             keywords=flat\nx=y",
        );
        assert_eq!(bad, ExportSettings::default());
        assert_eq!(
            ExportSettings::path_for(Path::new("/data/catalog.sqlite3")),
            Path::new("/data/catalog.sqlite3.export-settings")
        );
    }

    #[test]
    fn workers_leave_most_of_the_machine_to_develop() {
        let workers = max_workers().get();
        assert!((1..=4).contains(&workers));
    }

    /// The QoS class of the calling thread.
    #[cfg(target_os = "macos")]
    fn qos_class() -> u32 {
        let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
        let mut priority = 0;
        // SAFETY: queries the calling thread into two locals.
        let status = unsafe {
            libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut priority)
        };
        assert_eq!(status, 0);
        class as u32
    }

    /// Strip workers do not inherit the export thread's QoS class, so
    /// render-core runs the hook on each of them.
    #[cfg(target_os = "macos")]
    #[test]
    fn strip_workers_run_at_the_lowered_priority() {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
        static CLASSES: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
        fn record() {
            lower_priority();
            CLASSES.lock().expect("classes").push(qos_class());
        }
        let control = render_core::RenderControl {
            workers: NonZeroUsize::new(3),
            worker_start: Some(record),
            ..render_core::RenderControl::default()
        };
        let request = render_core::RenderRequest {
            long_edge: Some(64),
            ..render_core::RenderRequest::default()
        };
        render_core::render_with(&fixture, &request, &control).expect("render");
        let classes = CLASSES.lock().expect("classes").clone();
        assert_eq!(classes.len(), 3);
        let utility = libc::qos_class_t::QOS_CLASS_UTILITY as u32;
        assert!(classes.iter().all(|&class| class == utility), "{classes:?}");
        assert_ne!(qos_class(), utility, "the caller keeps its own class");
    }
}
