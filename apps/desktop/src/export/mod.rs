//! File ▸ Export… (#62): exports the grid selection, or the photo open
//! in Develop, as sRGB JPEGs through `render-core`, the same render as
//! the shared renderer, with each photo's stored develop settings.
//!
//! The batch runs on one background thread at the utility QoS class (below
//! the interactive Develop view) with at most [`max_workers`] strip workers,
//! and posts its progress back through [`ExportState`]'s `wake`, like the
//! Library's indexing. Cancel stops at the next strip; render-core writes
//! through a temporary file, so a cancelled photo leaves nothing behind.
//! The dialog's choices are remembered in a small text file next to the
//! catalog.
//!
//! The file name is a template with tokens and `/` for subfolders (#298;
//! see `render_core::export::naming`), and [`profiles`] are named sets of
//! the dialog's choices, app-wide. File ▸ Export with ▸ *profile* exports
//! with one at once, or opens the dialog when its folder cannot be used
//! as it is.

#[cfg(test)]
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub mod profiles;

use catalog_sqlite::{Availability, ColorLabel, Culling, Flag};
use library_index::ScanGate;
use render_core::export::{
    BatchSummary, DEFAULT_QUALITY, DecodedSource, ExportBatch, ExportCulling, ExportJob,
    ExportOptions, ExportOutcome, ExportProgress, ExportSize, FilenameTemplate, KeywordExport,
    MetadataMode, NamingFacts, ORIGINAL_TOKEN, OutputSharpening, OverwritePolicy, SharpenFor,
    SharpenLevel, SharpenParams, run_batch_with_steps,
};
use render_core::{OutputSpace, RenderStep};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use profiles::{Profile, Profiles};

use crate::library::{LibraryController, culling::label_name, picker};
use crate::{AppWindow, Editor, ExportState, LibraryState};

/// JPEG's own limit on either dimension.
pub(crate) const MAX_LONG_EDGE: u32 = 65_535;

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
    /// The file name without `.jpg`, with tokens and `/` for subfolders.
    pub template: String,
    pub policy: OverwritePolicy,
    pub metadata: MetadataMode,
    /// Keywords with their hierarchy, or only the assigned ones (#228).
    pub keywords: KeywordExport,
    /// Output sharpening (#300): off, or for screen at a level.
    pub sharpening: OutputSharpening,
    /// The files' colour space: sRGB, or Display P3.
    pub colour_space: OutputSpace,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            folder: None,
            size: ExportSize::LongEdge(2048),
            quality: DEFAULT_QUALITY,
            template: ORIGINAL_TOKEN.to_owned(),
            policy: OverwritePolicy::default(),
            metadata: MetadataMode::All,
            keywords: KeywordExport::WithHierarchy,
            sharpening: OutputSharpening::OFF,
            colour_space: OutputSpace::Srgb,
        }
    }
}

impl ExportSettings {
    /// Where the settings of the catalog at `catalog` are kept.
    pub fn path_for(catalog: &Path) -> PathBuf {
        crate::catalogs::bundle::setting(catalog, "export-settings")
    }

    /// Reads `key=value` lines; unknown keys and bad values keep defaults.
    /// A `suffix` saved before #298 reads as `{original}` and the suffix.
    /// An unknown `sharpen_level` reads as Standard; a custom level's
    /// missing or bad values as Standard's.
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        let (mut template, mut suffix) = (None, None);
        let (mut level, mut custom) = (None, [None; 3]);
        let (mut metadata, mut include_metadata, mut strip_gps) = (None, true, false);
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
                "template" if FilenameTemplate::new(value).is_ok() => {
                    template = Some(value.to_owned());
                }
                // A suffix never held a folder.
                "suffix" if !value.contains('/') => {
                    suffix = FilenameTemplate::with_suffix(value)
                        .ok()
                        .map(|template| template.as_str().to_owned());
                }
                "overwrite" => {
                    if let Some(policy) = OverwritePolicy::parse(value) {
                        settings.policy = policy;
                    }
                }
                "metadata" => {
                    if let Some(choice) = MetadataMode::parse(value) {
                        metadata = Some(choice);
                    } else if let Some(on) = parse_flag(value) {
                        include_metadata = on;
                    }
                }
                "strip_gps" => {
                    if let Some(on) = parse_flag(value) {
                        strip_gps = on;
                    }
                }
                "keywords" => {
                    if let Some(choice) = KeywordExport::parse(value) {
                        settings.keywords = choice;
                    }
                }
                "sharpen" => {
                    if let Some(target) = SharpenFor::parse(value) {
                        settings.sharpening.target = target;
                    }
                }
                "colour_space" => {
                    if let Some(space) = OutputSpace::parse(value) {
                        settings.colour_space = space;
                    }
                }
                "sharpen_level" => level = Some(value.trim().to_owned()),
                "sharpen_amount" => custom[0] = value.trim().parse::<f64>().ok(),
                "sharpen_radius" => custom[1] = value.trim().parse::<f64>().ok(),
                "sharpen_threshold" => custom[2] = value.trim().parse::<f64>().ok(),
                _ => {}
            }
        }
        if let Some(template) = template.or(suffix) {
            settings.template = template;
        }
        settings.metadata =
            metadata.unwrap_or_else(|| MetadataMode::from_legacy(include_metadata, strip_gps));
        settings.sharpening.level = match level.as_deref() {
            Some("custom") => SharpenLevel::Custom(custom_params(custom)),
            Some(name) => SharpenLevel::preset(name).unwrap_or_default(),
            None => SharpenLevel::default(),
        };
        settings
    }

    /// The profile summary (#300): size, quality, output sharpening and,
    /// when not sRGB, the colour space, e.g. "2000 px, JPEG 90, Sharpen
    /// for Screen (Standard)" or "Original size, JPEG 90, No output
    /// sharpening, Display P3".
    pub fn summary(&self) -> String {
        let size = match self.size {
            ExportSize::Original => "Original size".to_owned(),
            ExportSize::LongEdge(edge) => format!("{edge} px"),
        };
        let summary = format!("{size}, JPEG {}, {}", self.quality, self.sharpening);
        match self.colour_space {
            OutputSpace::Srgb => summary,
            space => format!("{summary}, {}", space.label()),
        }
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
        let _ = writeln!(text, "template={}", self.template);
        if let Some(suffix) = self.legacy_suffix() {
            let _ = writeln!(text, "suffix={suffix}");
        }
        let _ = writeln!(text, "overwrite={}", self.policy.as_str());
        let _ = writeln!(text, "metadata={}", self.metadata.as_str());
        let _ = writeln!(text, "keywords={}", self.keywords.as_str());
        let _ = writeln!(text, "colour_space={}", self.colour_space.as_str());
        let sharpening = self.sharpening;
        let _ = writeln!(text, "sharpen={}", sharpening.target.as_str());
        let _ = writeln!(text, "sharpen_level={}", sharpening.level.as_str());
        if let SharpenLevel::Custom(params) = sharpening.level {
            let _ = writeln!(text, "sharpen_amount={}", params.amount());
            let _ = writeln!(text, "sharpen_radius={:.1}", params.radius());
            let _ = writeln!(text, "sharpen_threshold={}", params.threshold());
        }
        text
    }

    /// The template as a suffix, for builds from before #298, which read
    /// only `suffix=`: when it is `{original}` and plain text (no token or
    /// folder), so the name survives a round trip through an older build.
    fn legacy_suffix(&self) -> Option<&str> {
        self.template
            .strip_prefix(ORIGINAL_TOKEN)
            .filter(|suffix| !suffix.contains(['{', '}', '/']))
    }

    /// The settings and the profile last exported with.
    fn load(path: Option<&Path>) -> (Self, Option<String>) {
        let Some(text) = path.and_then(|path| std::fs::read_to_string(path).ok()) else {
            return (Self::default(), None);
        };
        let profile = text
            .lines()
            .filter_map(|line| line.split_once('='))
            .find(|(key, _)| key.trim() == "profile")
            .map(|(_, name)| name.to_owned())
            .filter(|name| !name.is_empty());
        (Self::parse(&text), profile)
    }

    fn save(&self, profile: Option<&str>, path: Option<&Path>) {
        let Some(path) = path else { return };
        let mut text = self.to_text();
        if let Some(profile) = profile {
            let _ = writeln!(text, "profile={profile}");
        }
        if let Err(error) = std::fs::write(path, text) {
            eprintln!(
                "export: could not remember the settings in {}: {error}",
                path.display()
            );
        }
    }
}

/// Whether an export can write to a destination folder.
#[derive(Debug, PartialEq)]
pub enum FolderCheck {
    Ready,
    /// It does not exist; an export creates it.
    Missing(String),
    /// It cannot be written to: not a folder, or no permission.
    Unusable(String),
}

pub fn check_folder(folder: &Path) -> FolderCheck {
    let name = folder.file_name().map_or_else(
        || folder.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    match std::fs::metadata(folder) {
        Ok(metadata) if !metadata.is_dir() => {
            FolderCheck::Unusable(format!("“{name}” is not a folder: choose another."))
        }
        Ok(_) if !writable(folder) => FolderCheck::Unusable(format!(
            "The folder “{name}” cannot be written to: choose another."
        )),
        Ok(_) => FolderCheck::Ready,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => FolderCheck::Missing(
            format!("The folder “{name}” is missing: Export creates it, or choose another."),
        ),
        Err(error) => FolderCheck::Unusable(format!(
            "The folder “{name}” cannot be used ({error}): choose another."
        )),
    }
}

#[cfg(unix)]
fn writable(folder: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` is a NUL-terminated string that outlives the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn writable(folder: &Path) -> bool {
    std::fs::metadata(folder).is_ok_and(|metadata| !metadata.permissions().readonly())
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

/// The dialog's Colour Space choice for `space`: 0 sRGB, 1 Display P3.
pub fn colour_space_index(space: OutputSpace) -> i32 {
    match space {
        OutputSpace::Srgb => 0,
        OutputSpace::DisplayP3 => 1,
    }
}

pub fn colour_space_choice(index: i32) -> OutputSpace {
    if index == 1 {
        OutputSpace::DisplayP3
    } else {
        OutputSpace::Srgb
    }
}

pub fn metadata_index(choice: MetadataMode) -> i32 {
    match choice {
        MetadataMode::All => 0,
        MetadataMode::AllExceptLocation => 1,
        MetadataMode::CopyrightAndContactOnly => 2,
        MetadataMode::None => 3,
    }
}

pub fn metadata_choice(index: i32) -> MetadataMode {
    match index {
        0 => MetadataMode::All,
        1 => MetadataMode::AllExceptLocation,
        2 => MetadataMode::CopyrightAndContactOnly,
        _ => MetadataMode::None,
    }
}

/// Shows `params` on the dialog's Custom sliders.
fn show_sharpen_values(state: &ExportState<'_>, params: SharpenParams) {
    state.set_sharpen_amount(f32::from(params.amount()));
    state.set_sharpen_radius(f32::from(params.radius_tenths()) / 10.0);
    state.set_sharpen_threshold(f32::from(params.threshold()));
}

/// The dialog's Sharpening row.
fn dialog_sharpening(state: &ExportState<'_>) -> Result<OutputSharpening, String> {
    let level = match state.get_sharpen_level() {
        0 => SharpenLevel::Low,
        2 => SharpenLevel::High,
        3 => SharpenLevel::Custom(
            SharpenParams::from_values(
                f64::from(state.get_sharpen_amount()),
                f64::from(state.get_sharpen_radius()),
                f64::from(state.get_sharpen_threshold()),
            )
            .ok_or("Sharpening: the amount must be 0 to 150 %, the radius 0.3 to 2.0 px and the threshold 0 to 20.")?,
        ),
        _ => SharpenLevel::Standard,
    };
    let target = if state.get_sharpen_mode() == 1 {
        SharpenFor::Screen
    } else {
        SharpenFor::Off
    };
    Ok(OutputSharpening { target, level })
}

/// Custom Amount, Radius and Threshold as read, each missing or bad one
/// Standard's.
pub(crate) fn custom_params(values: [Option<f64>; 3]) -> SharpenParams {
    let standard = SharpenLevel::Standard.params();
    let [amount, radius, threshold] = values;
    let amount = amount
        .filter(|&amount| SharpenParams::from_values(amount, standard.radius(), 0.0).is_some())
        .unwrap_or(f64::from(standard.amount()));
    let radius = radius
        .filter(|&radius| SharpenParams::from_values(0.0, radius, 0.0).is_some())
        .unwrap_or(standard.radius());
    let threshold = threshold
        .filter(|&threshold| {
            SharpenParams::from_values(0.0, standard.radius(), threshold).is_some()
        })
        .unwrap_or(f64::from(standard.threshold()));
    SharpenParams::from_values(amount, radius, threshold).unwrap_or(standard)
}

/// The dialog's Sharpening level choice: 0 Low, 1 Standard, 2 High,
/// 3 Custom.
pub fn sharpen_level_index(level: SharpenLevel) -> i32 {
    match level {
        SharpenLevel::Low => 0,
        SharpenLevel::Standard => 1,
        SharpenLevel::High => 2,
        SharpenLevel::Custom(_) => 3,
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
    Step(RenderStep),
    Finished { failure: Option<String> },
    Done(BatchSummary),
}

struct Running {
    cancel: Arc<AtomicBool>,
    receiver: mpsc::Receiver<Message>,
    thread: Option<JoinHandle<()>>,
    total: usize,
    finished: usize,
    /// How far through the current photo it is, from its last step.
    within: f32,
    /// The current photo's place in the batch and file name.
    current: Option<(usize, String)>,
    folder: PathBuf,
    first_failure: Option<String>,
    /// Photos left out because their originals are offline.
    offline: usize,
    /// The profile it exports with, or "".
    profile: String,
}

pub struct ExportController {
    app: slint::Weak<AppWindow>,
    settings_path: Option<PathBuf>,
    settings: ExportSettings,
    /// The profile chosen when the dialog last exported.
    remembered_profile: Option<String>,
    /// The profiles file, without a data folder (tests) none.
    profiles_path: Option<PathBuf>,
    profiles: Profiles,
    /// The dialog's profile.
    chosen: Option<usize>,
    /// The last profile action's failure, until the next one.
    profile_error: Option<String>,
    /// The dialog's destination.
    folder: Option<PathBuf>,
    /// The photos the open dialog would export.
    pending: Vec<ExportJob>,
    /// The first of them's capture time and camera, for the example.
    example_facts: Option<NamingFacts>,
    running: Option<Running>,
    /// The open dialog's photos left out because they are offline.
    offline: usize,
    wake_pending: Arc<AtomicBool>,
    workers: NonZeroUsize,
    /// Develop the photos (on the strip workers) below Develop; off only in
    /// tests on a loaded machine.
    background: bool,
    /// The library's scan gate, held while a batch runs so background
    /// indexing does not read originals at the same time.
    scan_gate: Option<Box<dyn Fn() -> Option<ScanGate>>>,
}

impl ExportController {
    pub fn new(app: &AppWindow, catalog: Option<&Path>) -> Self {
        let settings_path = catalog.map(ExportSettings::path_for);
        let (settings, remembered_profile) = ExportSettings::load(settings_path.as_deref());
        Self {
            app: app.as_weak(),
            folder: settings.folder.clone(),
            settings,
            remembered_profile,
            settings_path,
            profiles_path: None,
            profiles: Profiles::default(),
            chosen: None,
            profile_error: None,
            pending: Vec::new(),
            example_facts: None,
            running: None,
            offline: 0,
            wake_pending: Arc::new(AtomicBool::new(false)),
            workers: max_workers(),
            background: true,
            scan_gate: None,
        }
    }

    /// Runs exports at the normal priority: utility threads can starve on a
    /// machine saturated by other work, which a timed test cannot afford.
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

    /// Keeps the profiles in the data folder `root` (none: no profiles).
    pub fn set_profiles_dir(&mut self, root: Option<&Path>) {
        self.profiles_path = root.map(Profiles::path_in);
        self.reload_profiles();
    }

    /// Reads the profiles file again (it may have been edited by hand)
    /// and shows its profiles in the dialog and File ▸ Export with.
    pub fn reload_profiles(&mut self) {
        let chosen = self.chosen_profile().map(|profile| profile.name.clone());
        self.profiles = self
            .profiles_path
            .as_deref()
            .map(Profiles::load)
            .unwrap_or_default();
        for warning in self.profiles.warnings() {
            eprintln!("export profiles: {warning}");
        }
        self.chosen = chosen.and_then(|name| self.profiles.find(&name));
        self.publish_profiles();
    }

    fn chosen_profile(&self) -> Option<&Profile> {
        self.profiles.list().get(self.chosen?)
    }

    fn publish_profiles(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<ExportState>();
        let names: Vec<SharedString> = self
            .profiles
            .names()
            .into_iter()
            .map(SharedString::from)
            .collect();
        let labels: Vec<SharedString> = std::iter::once(SharedString::from("No profile"))
            .chain(names.iter().cloned())
            .collect();
        let unchanged = state.get_profile_names().iter().eq(names.iter().cloned());
        if !unchanged {
            state.set_profile_names(ModelRc::new(VecModel::from(names)));
            state.set_profile_labels(ModelRc::new(VecModel::from(labels)));
        }
        state.set_profiles_available(self.profiles_path.is_some());
        state.set_profiles_read_only(self.profiles.read_only().is_some());
        state.set_profile_index(self.chosen.map_or(0, |index| index as i32 + 1));
        let note =
            self.profile_error
                .clone()
                .or_else(|| self.profiles.read_only().map(|why| format!("{why}.")))
                .or_else(|| {
                    self.profiles.warnings().first().map(|first| {
                        format!("{}: {first}; it is kept as it is.", profiles::FILE_NAME)
                    })
                })
                .unwrap_or_default();
        state.set_profile_note(note.into());
    }

    /// Opens the dialog for `jobs`; `left_out` explains photos that cannot
    /// be exported (offline, unsupported). It starts from the remembered
    /// choices and the profile last exported with.
    pub fn open(&mut self, jobs: Vec<ExportJob>, left_out: LeftOut) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<ExportState>();
        if self.running.is_some() {
            return;
        }
        if jobs.is_empty() {
            self.nothing_to_export(&left_out);
            return;
        }
        let count = jobs.len();
        self.example_facts = jobs.first().map(|job| job.naming_facts(true));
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
        state.set_naming_profile(0);
        state.set_profile_name("".into());
        self.profile_error = None;
        self.chosen = None;
        self.reload_profiles();
        self.chosen = self
            .remembered_profile
            .as_deref()
            .and_then(|name| self.profiles.find(name));
        self.publish_profiles();
        let settings = self.settings.clone();
        self.fill(&settings);
        state.set_dialog_open(true);
        self.edited();
    }

    fn nothing_to_export(&self, left_out: &LeftOut) {
        let reason = left_out
            .reason()
            .unwrap_or_else(|| "no photo is selected".to_owned());
        self.show_status(false, 0.0, format!("Nothing to export: {reason}"));
    }

    /// Shows `settings` in the dialog's fields.
    fn fill(&mut self, settings: &ExportSettings) {
        self.folder = settings.folder.clone();
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<ExportState>();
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
        state.set_template(settings.template.clone().into());
        state.set_policy(match settings.policy {
            OverwritePolicy::Skip => 0,
            OverwritePolicy::Number => 1,
            OverwritePolicy::Overwrite => 2,
        });
        state.set_metadata_index(metadata_index(settings.metadata));
        state.set_keywords_mode(keywords_mode(settings.keywords));
        state.set_colour_space_index(colour_space_index(settings.colour_space));
        let sharpening = settings.sharpening;
        state.set_sharpen_mode(i32::from(sharpening.target == SharpenFor::Screen));
        state.set_sharpen_level(sharpen_level_index(sharpening.level));
        show_sharpen_values(&state, sharpening.level.params());
    }

    /// The dialog's Sharpening level changed to `index`: a fixed level
    /// shows its values, and Custom keeps the values shown, so it starts
    /// from the level chosen before it.
    pub fn choose_sharpen_level(&mut self, index: i32) {
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<ExportState>();
            state.set_sharpen_level(index.clamp(0, 3));
            if let Some(&level) = usize::try_from(index)
                .ok()
                .and_then(|index| SharpenLevel::PRESETS.get(index))
            {
                show_sharpen_values(&state, level.params());
            }
        }
        self.edited();
    }

    /// The dialog's fields, or why they cannot be used; the folder is not
    /// checked.
    fn dialog_settings(&self) -> Result<ExportSettings, String> {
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
        let template = state.get_template().to_string();
        FilenameTemplate::new(&template).map_err(|error| format!("File name: {error}."))?;
        let policy = match state.get_policy() {
            0 => OverwritePolicy::Skip,
            2 => OverwritePolicy::Overwrite,
            _ => OverwritePolicy::Number,
        };
        Ok(ExportSettings {
            folder: self.folder.clone(),
            size,
            quality,
            template,
            policy,
            metadata: metadata_choice(state.get_metadata_index()),
            keywords: keyword_choice(state.get_keywords_mode()),
            sharpening: dialog_sharpening(&state)?,
            colour_space: colour_space_choice(state.get_colour_space_index()),
        })
    }

    /// The dialog's current choices, or why they cannot be used.
    fn read_dialog(&self) -> Result<ExportSettings, String> {
        let settings = self.dialog_settings()?;
        match settings.folder.as_deref().map(check_folder) {
            None => Err("Choose a destination folder.".to_owned()),
            Some(FolderCheck::Unusable(problem)) => Err(problem),
            Some(_) => Ok(settings),
        }
    }

    /// Refreshes the example path, the reason Export is disabled, the
    /// folder's note and whether the fields still match the profile.
    pub fn edited(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<ExportState>();
        let template = FilenameTemplate::new(state.get_template().as_str());
        let profile = self
            .chosen_profile()
            .map(|profile| profile.name.as_str())
            .unwrap_or_default();
        let example = match (template, self.pending.first(), &self.example_facts) {
            (Ok(template), Some(job), Some(facts)) => template
                .relative_path(&job.source, facts, profile)
                .to_string(),
            _ => String::new(),
        };
        state.set_example(example.into());
        let problem = self.read_dialog().err().unwrap_or_default();
        state.set_problem(problem.into());
        let folder_note = match self.folder.as_deref().map(check_folder) {
            Some(FolderCheck::Missing(note)) => note,
            _ => String::new(),
        };
        state.set_folder_note(folder_note.into());
        let modified = self
            .chosen_profile()
            .is_some_and(|profile| self.dialog_settings().ok().as_ref() != Some(&profile.settings));
        state.set_profile_modified(modified);
        let summary = self
            .chosen_profile()
            .map(|profile| profile.settings.summary())
            .unwrap_or_default();
        state.set_profile_summary(summary.into());
    }

    /// The folder the picker should start in.
    pub fn folder(&self) -> Option<PathBuf> {
        self.folder.clone().or_else(|| self.settings.folder.clone())
    }

    pub fn set_folder(&mut self, folder: PathBuf) {
        if let Some(app) = self.app.upgrade() {
            app.global::<ExportState>()
                .set_folder(folder.display().to_string().into());
        }
        self.folder = Some(folder);
        self.edited();
    }

    /// Chooses the dialog's profile, `None` for none, and fills the fields
    /// from it.
    pub fn choose_profile(&mut self, index: Option<usize>) {
        self.profile_error = None;
        self.chosen = index.filter(|&index| index < self.profiles.list().len());
        if let Some(settings) = self
            .chosen_profile()
            .map(|profile| profile.settings.clone())
        {
            self.fill(&settings);
        }
        self.publish_profiles();
        self.edited();
    }

    /// Saves the dialog's choices as a new profile called `name`, and
    /// chooses it.
    pub fn save_profile(&mut self, name: &str) -> Result<(), String> {
        let result = self
            .dialog_settings()
            .and_then(|settings| self.change_profiles(|profiles| profiles.add(name, settings)));
        self.after_profile_change(result.map(Some))
    }

    /// Stores the dialog's choices in the chosen profile.
    pub fn update_profile(&mut self) -> Result<(), String> {
        let index = self.chosen.ok_or("Choose a profile to update.")?;
        let result = self
            .dialog_settings()
            .and_then(|settings| self.change_profiles(|profiles| profiles.update(index, settings)));
        self.after_profile_change(result.map(|()| Some(index)))
    }

    pub fn rename_profile(&mut self, name: &str) -> Result<(), String> {
        let index = self.chosen.ok_or("Choose a profile to rename.")?;
        let result = self.change_profiles(|profiles| profiles.rename(index, name));
        self.after_profile_change(result.map(|()| Some(index)))
    }

    /// Deletes the chosen profile; the fields keep its choices.
    pub fn delete_profile(&mut self) -> Result<(), String> {
        let index = self.chosen.ok_or("Choose a profile to delete.")?;
        let result = self.change_profiles(|profiles| profiles.remove(index).map(drop));
        self.after_profile_change(result.map(|()| None))
    }

    /// Applies `change` to the profiles as they are on disk now, and
    /// writes them.
    fn change_profiles<T>(
        &mut self,
        change: impl FnOnce(&mut Profiles) -> Result<T, String>,
    ) -> Result<T, String> {
        let path = self
            .profiles_path
            .clone()
            .ok_or("Profiles need the app's data folder.")?;
        let chosen = self.chosen_profile().map(|profile| profile.name.clone());
        let mut profiles = Profiles::load(&path);
        // The index refers to the list the dialog shows; a file edited
        // since is refused rather than changing the wrong profile.
        if profiles.names() != self.profiles.names() {
            self.profiles = profiles;
            self.chosen = chosen.and_then(|name| self.profiles.find(&name));
            return Err(format!(
                "{} changed on disk: try again with the profiles shown now.",
                profiles::FILE_NAME
            ));
        }
        let value = change(&mut profiles)?;
        profiles.save(&path)?;
        self.profiles = profiles;
        Ok(value)
    }

    fn after_profile_change(
        &mut self,
        result: Result<Option<usize>, String>,
    ) -> Result<(), String> {
        let outcome = match result {
            Ok(chosen) => {
                self.chosen = chosen;
                self.profile_error = None;
                if let Some(app) = self.app.upgrade() {
                    let state = app.global::<ExportState>();
                    state.set_naming_profile(0);
                    state.set_profile_name("".into());
                }
                Ok(())
            }
            Err(error) => {
                self.profile_error = Some(error.clone());
                Err(error)
            }
        };
        self.publish_profiles();
        self.edited();
        outcome
    }

    pub fn close_dialog(&mut self) {
        self.pending.clear();
        self.example_facts = None;
        if let Some(app) = self.app.upgrade() {
            app.global::<ExportState>().set_dialog_open(false);
            app.invoke_focus_current();
        }
    }

    /// Where a batch finds the scan gate to hold while it runs.
    pub fn set_scan_gate(&mut self, scan_gate: impl Fn() -> Option<ScanGate> + 'static) {
        self.scan_gate = Some(Box::new(scan_gate));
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
        let profile = self
            .chosen_profile()
            .map(|profile| profile.name.clone())
            .unwrap_or_default();
        let remembered = Some(profile.as_str()).filter(|name| !name.is_empty());
        settings.save(remembered, self.settings_path.as_deref());
        self.remembered_profile = remembered.map(str::to_owned);
        self.settings = settings.clone();
        let jobs = std::mem::take(&mut self.pending);
        let offline = std::mem::take(&mut self.offline);
        self.example_facts = None;
        self.run(&settings, profile, jobs, offline);
    }

    /// File ▸ Export with ▸ *profile*: exports `jobs` with the profile
    /// called `name` at once, without the dialog or changing its
    /// remembered choices. A folder that is missing or cannot be written
    /// to opens the dialog with the profile chosen and the problem shown.
    pub fn export_with(&mut self, name: &str, jobs: Vec<ExportJob>, left_out: LeftOut) {
        if self.running.is_some() {
            return;
        }
        // By name after reading the file again: one edited since the menu
        // was built may list the profiles in another order.
        self.reload_profiles();
        let Some((index, profile)) = self
            .profiles
            .find(name)
            .and_then(|index| Some((index, self.profiles.list().get(index)?.clone())))
        else {
            self.show_status(
                false,
                0.0,
                format!("The export profile “{name}” no longer exists"),
            );
            return;
        };
        if jobs.is_empty() {
            self.nothing_to_export(&left_out);
            return;
        }
        let ready = profile
            .settings
            .folder
            .as_deref()
            .is_some_and(|folder| check_folder(folder) == FolderCheck::Ready);
        if !ready {
            self.open(jobs, left_out);
            self.choose_profile(Some(index));
            return;
        }
        self.run(
            &profile.settings,
            profile.name,
            jobs,
            left_out.offline_count(),
        );
    }

    fn run(
        &mut self,
        settings: &ExportSettings,
        profile: String,
        jobs: Vec<ExportJob>,
        offline: usize,
    ) {
        let folder = settings.folder.clone().unwrap_or_default();
        let batch = ExportBatch {
            jobs,
            options: ExportOptions {
                size: settings.size,
                quality: settings.quality,
                metadata: settings.metadata,
                keywords: settings.keywords,
                sharpening: settings.sharpening,
                colour_space: settings.colour_space,
            },
            folder: folder.clone(),
            template: FilenameTemplate::new(&settings.template).unwrap_or_default(),
            profile: profile.clone(),
            policy: settings.policy,
            workers: Some(self.workers),
            worker_start: self.background.then_some(lower_priority as fn()),
        };
        let total = batch.jobs.len();
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let notify = wake_notifier(self.app.clone(), Arc::clone(&self.wake_pending));
        let thread_cancel = Arc::clone(&cancel);
        // Background indexing waits while the batch reads originals, often
        // from the same network share. Dropped as the thread ends, however
        // it ends.
        let scan_hold = self
            .scan_gate
            .as_ref()
            .and_then(|scan_gate| scan_gate())
            .map(|gate| gate.hold());
        // The export thread stays at the default class: it reads the
        // originals, and a utility thread's reads from a network share wait
        // behind every default-class reader, such as a scan's six index
        // workers (a 50 MB RAF's decode took 18 s instead of 1 s). The
        // read-ahead thread also stays at the default class. Most develop
        // work runs on the strip workers below Develop.
        let thread = std::thread::Builder::new()
            .name("export".to_owned())
            .spawn(move || {
                let send = |message| {
                    let _ = sender.send(message);
                    notify();
                };
                let throttle = Mutex::new(StepThrottle::default());
                let on_step = |step| {
                    let mut throttle = throttle.lock().unwrap_or_else(|poison| poison.into_inner());
                    if throttle.pass(step) {
                        send(Message::Step(step));
                    }
                };
                let on_progress = |progress: &ExportProgress| match &progress.outcome {
                    None => {
                        *throttle.lock().unwrap_or_else(|poison| poison.into_inner()) =
                            StepThrottle::default();
                        send(Message::Started {
                            index: progress.index,
                            name: file_name(&progress.source),
                        });
                    }
                    Some(outcome) => {
                        if let Some(exported) = &progress.exported {
                            eprintln!(
                                "export: {}: {}",
                                file_name(&progress.source),
                                exported.stage_times()
                            );
                        }
                        send(Message::Finished {
                            failure: match outcome {
                                ExportOutcome::Failed(message) => {
                                    Some(format!("{}: {message}", file_name(&progress.source)))
                                }
                                _ => None,
                            },
                        })
                    }
                };
                let summary = run_batch_with_steps(&batch, &thread_cancel, on_progress, &on_step);
                drop(scan_hold);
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
            within: 0.0,
            current: None,
            folder,
            first_failure: None,
            offline,
            profile,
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
            ((running.finished as f32 + running.within) / running.total.max(1) as f32).min(1.0)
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
                    running.within = 0.0;
                    if !running.cancel.load(Ordering::Relaxed) {
                        label = Some(format!(
                            "Exporting {} of {}: {name}",
                            index + 1,
                            running.total
                        ));
                    }
                    running.current = Some((index, name));
                }
                Message::Step(step) => {
                    running.within = within_photo(step);
                    if let Some((index, name)) = &running.current
                        && !running.cancel.load(Ordering::Relaxed)
                    {
                        label = Some(format!(
                            "Exporting {} of {}: {name}, {}…",
                            index + 1,
                            running.total,
                            step_name(step)
                        ));
                    }
                }
                Message::Finished { failure } => {
                    running.finished += 1;
                    running.within = 0.0;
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

/// How far through one photo a step puts the bar. Reading a RAW over a
/// network share can take as long as developing it, so it gets a share of
/// its own even though it can't report progress within it.
fn within_photo(step: RenderStep) -> f32 {
    match step {
        RenderStep::Reading => 0.0,
        RenderStep::Developing(done) => 0.25 + 0.5 * done,
        RenderStep::Sharpening(done) => 0.75 + 0.1 * done,
        RenderStep::Encoding => 0.85,
        RenderStep::Writing => 0.95,
    }
}

fn step_name(step: RenderStep) -> &'static str {
    match step {
        RenderStep::Reading => "reading",
        RenderStep::Developing(_) => "developing",
        RenderStep::Sharpening(_) => "sharpening",
        RenderStep::Encoding => "encoding",
        RenderStep::Writing => "writing",
    }
}

/// Lets a step through to the UI thread when it starts, or once it has
/// moved the bar by 2%, so a photo's hundreds of strips don't each wake
/// the UI. Strip workers report out of order; an earlier one is dropped,
/// so the bar never moves back.
#[derive(Default)]
struct StepThrottle {
    last: Option<RenderStep>,
}

impl StepThrottle {
    fn pass(&mut self, step: RenderStep) -> bool {
        let pass = self.last.is_none_or(|last| {
            std::mem::discriminant(&last) != std::mem::discriminant(&step)
                || within_photo(step) - within_photo(last) >= 0.02
        });
        if pass {
            self.last = Some(step);
        }
        pass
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
    let with = if running.profile.is_empty() {
        String::new()
    } else {
        format!(" with “{}”", running.profile)
    };
    let mut label = if summary.cancelled {
        format!(
            "Export cancelled: {} written to {folder}",
            photos(summary.written())
        )
    } else {
        format!("Exported {}{with} to {folder}", photos(summary.written()))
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

fn wake_notifier(app: slint::Weak<AppWindow>, pending: Arc<AtomicBool>) -> impl Fn() + Send + Sync {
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
/// Develop view. New threads do not inherit it, so each of the export's
/// strip workers calls this, as do the Library's thumbnail renderers
/// (#108).
#[cfg(target_os = "macos")]
pub(crate) fn lower_priority() {
    // SAFETY: changes only the calling thread's own QoS class; no memory is
    // passed.
    let status =
        unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0) };
    if status != 0 {
        eprintln!("lysarkiv warning: could not lower a background thread's priority ({status})");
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

/// What File ▸ Export… would export now: the grid selection, or the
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
        let version = edits.version().map(|version| version.name.clone());
        if let Some(source) = editor.photo() {
            match edits.document().committed().to_edit_parameters() {
                Ok(edits) => {
                    let library = library.borrow();
                    let (descriptive, keywords) = library.develop_export_metadata();
                    let photo = library.develop_photo_row();
                    jobs.push(ExportJob {
                        decoded: develop_decoded(editor, &source),
                        source,
                        edits,
                        descriptive,
                        culling: photo
                            .as_ref()
                            .and_then(|photo| export_culling(photo.culling)),
                        keywords,
                        naming: photo.as_deref().and_then(naming_facts),
                        version,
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
    // An open stack's selected cells export their own versions (#320 step 3).
    // Rows have all an export needs but for the capture facts of its file
    // names, which are read for all of them together (#520).
    let looks = library.selected_cell_ids();
    let ids: Vec<_> = looks
        .iter()
        .map(|(id, _)| id)
        .filter(|id| {
            library
                .row(id)
                .is_some_and(|row| LibraryController::export_blocker(row).is_none())
        })
        .cloned()
        .collect();
    let mut facts = library.capture_facts(&ids);
    for (id, shown) in looks {
        let Some(photo) = library.row(&id) else {
            continue;
        };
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
        let look = if editor.catalog_path.is_none() {
            develop_settings::DevelopSettings::default()
                .to_edit_parameters()
                .ok()
                .map(|edits| (None, edits))
        } else {
            match &shown {
                Some(shown) => library
                    .version(shown)
                    .ok()
                    .flatten()
                    .zip(editor.version_edits(shown).ok())
                    .map(|(version, edits)| (Some(version.name), edits)),
                None => editor
                    .stored_look(&photo.id)
                    .map(|(version, edits)| (Some(version.name), edits)),
            }
        };
        match look {
            Some((version, edits)) => jobs.push(ExportJob {
                decoded: develop_decoded(editor, &photo.path),
                source: photo.path.clone(),
                edits,
                descriptive: photo.effective_descriptive().cloned(),
                culling: export_culling(photo.culling),
                keywords: library.export_keywords(photo),
                naming: facts.remove(&photo.id).map(|facts| NamingFacts {
                    capture_time: facts.capture_time,
                    camera: facts.camera,
                    version: None,
                }),
                version,
            }),
            None => left_out.other.push(format!(
                "{}: its develop settings cannot be read",
                photo.file_name()
            )),
        }
    }
    (jobs, left_out)
}

/// The photo Develop has decoded, when it is `source`, so its export
/// need not decode the file again. The export checks that the settings and
/// the file still match.
fn develop_decoded(editor: &Editor, source: &Path) -> Option<DecodedSource> {
    if editor.photo().as_deref() != Some(source) {
        return None;
    }
    editor.develop.mosaic().map(DecodedSource)
}

fn export_culling(culling: Culling) -> Option<ExportCulling> {
    let rating = if culling.flag == Flag::Rejected {
        -1
    } else {
        i32::from(culling.rating)
    };
    let label = (culling.color_label != ColorLabel::None)
        .then(|| label_name(culling.color_label).to_owned());
    (culling.reviewed || rating != 0 || label.is_some()).then_some(ExportCulling { rating, label })
}

/// The capture time and camera model the catalog holds for `photo`, so
/// naming needs no file read; `None` before it has been read, when the
/// export reads the file if the template needs them.
fn naming_facts(photo: &catalog_sqlite::LibraryPhoto) -> Option<NamingFacts> {
    photo.metadata.as_ref().map(|metadata| NamingFacts {
        capture_time: metadata.capture_time.clone(),
        camera: metadata.model.clone(),
        version: None,
    })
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
    controller
        .borrow_mut()
        .set_profiles_dir(editor.presets.borrow().root());
    let scan_library = Rc::downgrade(library);
    controller.borrow_mut().set_scan_gate(move || {
        scan_library
            .upgrade()
            .and_then(|library| library.try_borrow().ok()?.scan_gate())
    });
    let state = app.global::<ExportState>();
    crate::commands::output::register_export(&editor.commands, app);

    let (weak, export, with_library, with_editor) = (
        app.as_weak(),
        Rc::clone(&controller),
        Rc::clone(library),
        Rc::clone(editor),
    );
    state.on_export_with(move |name| {
        let Some(app) = weak.upgrade() else { return };
        let (jobs, left_out) = jobs(&app, &with_library, &with_editor);
        export.borrow_mut().export_with(&name, jobs, left_out);
    });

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
    state.on_choose_profile(move |index| {
        export
            .borrow_mut()
            .choose_profile(usize::try_from(index - 1).ok());
    });
    // Their failures also show in the dialog's profile note.
    let failure = |result: Result<(), String>| SharedString::from(result.err().unwrap_or_default());
    let export = Rc::clone(&controller);
    state.on_save_profile(move |name| failure(export.borrow_mut().save_profile(&name)));
    let export = Rc::clone(&controller);
    state.on_update_profile(move || failure(export.borrow_mut().update_profile()));
    let export = Rc::clone(&controller);
    state.on_rename_profile(move |name| failure(export.borrow_mut().rename_profile(&name)));
    let export = Rc::clone(&controller);
    state.on_delete_profile(move || failure(export.borrow_mut().delete_profile()));

    let export = Rc::clone(&controller);
    state.on_choose_folder(move || {
        let start = export.borrow().folder();
        let export = Rc::clone(&export);
        slint::spawn_local(async move {
            match picker::pick_export_folder(start.as_deref()).await {
                Ok(Some(folder)) => export.borrow_mut().set_folder(folder),
                Ok(None) => {}
                Err(error) => eprintln!("export: {error}"),
            }
        })
        .expect("the UI event loop is running");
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
    state.on_choose_sharpen_level(move |index| export.borrow_mut().choose_sharpen_level(index));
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
        crate::slow_turns::timed("the export's progress", || export.borrow_mut().drain());
    });
    controller
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_move_the_bar_forward_and_only_every_two_percent() {
        let mut throttle = StepThrottle::default();
        assert!(throttle.pass(RenderStep::Reading));
        assert!(throttle.pass(RenderStep::Developing(0.0)));
        assert!(!throttle.pass(RenderStep::Developing(0.02)));
        assert!(throttle.pass(RenderStep::Developing(0.05)));
        // A strip that finished earlier but reported late.
        assert!(!throttle.pass(RenderStep::Developing(0.04)));
        assert!(throttle.pass(RenderStep::Developing(1.0)));
        assert!(throttle.pass(RenderStep::Encoding));
        assert!(throttle.pass(RenderStep::Writing));

        let steps = [
            RenderStep::Reading,
            RenderStep::Developing(0.0),
            RenderStep::Developing(1.0),
            RenderStep::Sharpening(0.0),
            RenderStep::Sharpening(1.0),
            RenderStep::Encoding,
            RenderStep::Writing,
        ];
        for pair in steps.windows(2) {
            assert!(within_photo(pair[0]) <= within_photo(pair[1]), "{pair:?}");
        }
        assert!(within_photo(RenderStep::Writing) < 1.0);
    }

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
    fn legacy_export_metadata_flags_map_to_privacy_modes() {
        for (text, expected) in [
            ("metadata=true\nstrip_gps=false", MetadataMode::All),
            (
                "strip_gps=true\nmetadata=true",
                MetadataMode::AllExceptLocation,
            ),
            ("strip_gps=true", MetadataMode::AllExceptLocation),
            ("metadata=false\nstrip_gps=true", MetadataMode::None),
            (
                "metadata=copyright-and-contact-only\nstrip_gps=true",
                MetadataMode::CopyrightAndContactOnly,
            ),
        ] {
            let settings = ExportSettings::parse(text);
            assert_eq!(settings.metadata, expected, "{text}");
            assert!(!settings.to_text().contains("strip_gps"));
            assert_eq!(ExportSettings::parse(&settings.to_text()), settings);
        }
    }

    #[test]
    fn settings_round_trip_and_ignore_bad_values() {
        let settings = ExportSettings {
            folder: Some(PathBuf::from("/tmp/out folder")),
            size: ExportSize::LongEdge(3000),
            quality: 77,
            template: "{YYYY}/{date}-{original}-web".to_owned(),
            policy: OverwritePolicy::Skip,
            metadata: MetadataMode::CopyrightAndContactOnly,
            keywords: KeywordExport::LeavesOnly,
            sharpening: OutputSharpening::screen(SharpenLevel::Custom(
                SharpenParams::new(80, 8, 3).expect("custom"),
            )),
            colour_space: OutputSpace::DisplayP3,
        };
        let text = settings.to_text();
        for line in [
            "sharpen=screen\n",
            "sharpen_level=custom\n",
            "sharpen_amount=80\n",
            "sharpen_radius=0.8\n",
            "sharpen_threshold=3\n",
            "colour_space=display-p3\n",
        ] {
            assert!(text.contains(line), "{line}: {text}");
        }
        assert_eq!(ExportSettings::parse(&text), settings);
        let high = ExportSettings {
            sharpening: OutputSharpening::screen(SharpenLevel::High),
            ..ExportSettings::default()
        };
        assert!(!high.to_text().contains("sharpen_amount"));
        assert_eq!(ExportSettings::parse(&high.to_text()), high);
        // An unknown level reads as Standard, and a custom value that is
        // missing or out of range as Standard's.
        let unknown = ExportSettings::parse("sharpen=screen\nsharpen_level=ultra\n");
        assert_eq!(
            unknown.sharpening,
            OutputSharpening::screen(SharpenLevel::Standard)
        );
        let standard = SharpenLevel::Standard.params();
        let partial = ExportSettings::parse(
            "sharpen=screen\nsharpen_level=custom\nsharpen_amount=500\nsharpen_radius=1.24\n",
        );
        assert_eq!(
            partial.sharpening.level,
            SharpenLevel::Custom(
                SharpenParams::new(standard.amount(), 12, standard.threshold()).expect("params")
            )
        );
        assert_eq!(
            ExportSettings::parse(&unknown.to_text()),
            unknown,
            "read back as written"
        );
        // A suffix saved before #298 reads as a template; a template wins.
        let suffix = ExportSettings::parse("suffix=-web\n");
        assert_eq!(suffix.template, "{original}-web");
        assert_eq!(ExportSettings::parse("suffix=\n").template, "{original}");
        assert_eq!(
            ExportSettings::parse("template={date}-{original}\nsuffix=-web\n").template,
            "{date}-{original}"
        );
        assert!(suffix.to_text().contains("template={original}-web\n"));
        // Builds from before #298 read only `suffix=`: a template that is a
        // suffix also writes one, and it reads back the same either way.
        assert!(suffix.to_text().contains("suffix=-web\n"));
        let older: String = suffix
            .to_text()
            .lines()
            .filter(|line| !line.starts_with("template="))
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(ExportSettings::parse(&older), suffix);
        assert_eq!(ExportSettings::parse(&suffix.to_text()), suffix);
        let plain = ExportSettings::default();
        assert!(plain.to_text().contains("suffix=\n"));
        for template in ["{date}-{original}", "{original}/{date}", "x{original}-web"] {
            let settings = ExportSettings {
                template: template.to_owned(),
                ..ExportSettings::default()
            };
            assert!(!settings.to_text().contains("suffix"), "{template}");
            assert_eq!(ExportSettings::parse(&settings.to_text()), settings);
        }
        // Settings saved before #191 embed metadata and keep GPS, and
        // before #228 write keywords with their hierarchy.
        let older = ExportSettings::parse("quality=80\n");
        assert_eq!(older.metadata, MetadataMode::All);
        assert_eq!(older.sharpening, OutputSharpening::OFF, "#300");
        assert_eq!(older.keywords, KeywordExport::WithHierarchy);
        let original = ExportSettings {
            size: ExportSize::Original,
            ..ExportSettings::default()
        };
        assert_eq!(ExportSettings::parse(&original.to_text()), original);
        let bad = ExportSettings::parse(
            "size=0\nquality=101\nsuffix=a/b\noverwrite=never\nmetadata=no\nstrip_gps=1\n\
             keywords=flat\ntemplate=../{original}\ntemplate={nope}\nsharpen=print\n\
             sharpen_level=7\nx=y",
        );
        assert_eq!(bad, ExportSettings::default());
        assert_eq!(
            ExportSettings::path_for(Path::new("/data/catalog.sqlite3")),
            Path::new("/data/catalog.sqlite3.export-settings")
        );
    }

    #[test]
    fn the_summary_names_size_quality_and_sharpening() {
        let web = ExportSettings {
            size: ExportSize::LongEdge(2000),
            sharpening: OutputSharpening::screen(SharpenLevel::Standard),
            ..ExportSettings::default()
        };
        assert_eq!(
            web.summary(),
            "2000 px, JPEG 90, Sharpen for Screen (Standard)"
        );
        let print = ExportSettings {
            size: ExportSize::Original,
            quality: 100,
            ..ExportSettings::default()
        };
        assert_eq!(
            print.summary(),
            "Original size, JPEG 100, No output sharpening"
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
        require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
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
