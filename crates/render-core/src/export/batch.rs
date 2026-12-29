//! A cancellable export batch: photos one after another, each rendered with a
//! bounded number of strip workers, so a batch holds one photo's mosaic at a
//! time.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use image_domain::EditParameters;
use photo_metadata::{Descriptive, ExportKeywords};
use raw_loader::MosaicSource;

use super::naming::{FilenameTemplate, MAX_PATH_BYTES, NamingFacts, OverwritePolicy, RelativePath};
use super::write::{Placed, Taken};
use super::{ExportError, ExportOptions, Exported, export_reserving};
use crate::render::{RenderControl, RenderStep};

/// One photo to export.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportJob {
    pub source: PathBuf,
    /// The photo's own stored edits.
    pub edits: EditParameters,
    /// The descriptive metadata to embed: the catalog's edited values.
    /// `None` embeds the file's own (an `.xmp` sidecar over the embedded
    /// fields).
    pub descriptive: Option<Descriptive>,
    /// Catalog rating and label, when set or cleared independently of the
    /// file's descriptive metadata.
    pub culling: Option<ExportCulling>,
    /// The keywords to embed for each Keywords choice, from the catalog's
    /// keyword tree (#228). `None` embeds `descriptive`'s (or the file's)
    /// keywords as they are.
    pub keywords: Option<ExportKeywords>,
    /// What the template's capture tokens read (#298): the catalog's
    /// capture time and camera. `None` reads them from the file when the
    /// template uses them.
    pub naming: Option<NamingFacts>,
    /// The look's name, even when its camera and capture time aren't indexed.
    pub version: Option<String>,
    /// The photo already decoded, e.g. open in Develop. The export renders
    /// from it rather than decoding the file again when it was decoded from
    /// `source`, develops as `edits` need, and the file has not changed.
    pub decoded: Option<DecodedSource>,
}

/// A decoded photo an [`ExportJob`] may render from; equal only to itself.
#[derive(Clone)]
pub struct DecodedSource(pub Arc<MosaicSource>);

impl PartialEq for DecodedSource {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for DecodedSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("DecodedSource")
            .field(&self.0.metadata().source)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportCulling {
    /// XMP rating: -1 is rejected, 0 is unrated.
    pub rating: i32,
    pub label: Option<String>,
}

impl ExportJob {
    pub fn naming_facts(&self, read_capture_facts: bool) -> NamingFacts {
        let mut facts = self.naming.clone().unwrap_or_else(|| {
            if read_capture_facts {
                NamingFacts::read(&self.source)
            } else {
                NamingFacts::default()
            }
        });
        if self.version.is_some() {
            facts.version.clone_from(&self.version);
        }
        facts
    }
}

/// Photos and where and how to export them.
#[derive(Clone, Debug)]
pub struct ExportBatch {
    pub jobs: Vec<ExportJob>,
    pub options: ExportOptions,
    pub folder: PathBuf,
    /// Each photo's path under `folder`, subfolders included (#298).
    pub template: FilenameTemplate,
    /// What `{profile}` reads: the export profile's name, or "".
    pub profile: String,
    pub policy: OverwritePolicy,
    /// Strip workers per photo; `None` uses every core.
    pub workers: Option<NonZeroUsize>,
    /// See [`RenderControl::worker_start`].
    pub worker_start: Option<fn()>,
}

impl ExportBatch {
    /// Where `job` lands under [`Self::folder`], before any collision
    /// numbering.
    pub fn relative_path(&self, job: &ExportJob) -> RelativePath {
        let facts = job.naming_facts(self.template.uses_capture_facts());
        self.template
            .relative_path(&job.source, &facts, &self.profile)
    }

    /// `job`'s full destination path, or why it cannot be written: it
    /// would leave the folder (which a template cannot express) or be
    /// longer than [`MAX_PATH_BYTES`].
    pub fn destination(&self, job: &ExportJob) -> Result<PathBuf, String> {
        destination(&self.folder, &self.relative_path(job))
    }
}

/// `relative` under `folder`, or why it cannot be written there.
pub fn destination(folder: &Path, relative: &RelativePath) -> Result<PathBuf, String> {
    if !relative.stays_inside() {
        return Err(format!("{relative} would leave the destination folder"));
    }
    let path = relative.under(folder);
    let length = path.as_os_str().len();
    if length > MAX_PATH_BYTES {
        return Err(format!(
            "the path {} is {length} bytes, longer than {MAX_PATH_BYTES}",
            path.display()
        ));
    }
    Ok(path)
}

/// What happened to one photo.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExportOutcome {
    Written(PathBuf),
    /// [`OverwritePolicy::Skip`] kept an existing file.
    Skipped(PathBuf),
    Failed(String),
}

/// A progress report: `outcome` is `None` when photo `index` starts and set
/// when it ends.
#[derive(Clone, Debug)]
pub struct ExportProgress {
    pub index: usize,
    pub total: usize,
    pub source: PathBuf,
    pub outcome: Option<ExportOutcome>,
    /// Sizes and stage times of a written or skipped-at-placement photo.
    pub exported: Option<Exported>,
}

/// Every photo's outcome, in order; photos not reached before a cancel are
/// absent.
#[derive(Clone, Debug, Default)]
pub struct BatchSummary {
    pub outcomes: Vec<(PathBuf, ExportOutcome)>,
    pub cancelled: bool,
}

impl BatchSummary {
    fn count(&self, matches: impl Fn(&ExportOutcome) -> bool) -> usize {
        self.outcomes
            .iter()
            .filter(|(_, outcome)| matches(outcome))
            .count()
    }

    pub fn written(&self) -> usize {
        self.count(|outcome| matches!(outcome, ExportOutcome::Written(_)))
    }

    pub fn skipped(&self) -> usize {
        self.count(|outcome| matches!(outcome, ExportOutcome::Skipped(_)))
    }

    pub fn failed(&self) -> usize {
        self.count(|outcome| matches!(outcome, ExportOutcome::Failed(_)))
    }
}

/// Runs `batch` on the calling thread until it finishes or `cancel` is set.
/// A cancelled photo leaves no file; photos already written stay.
pub fn run_batch(
    batch: &ExportBatch,
    cancel: &AtomicBool,
    on_progress: impl FnMut(&ExportProgress),
) -> BatchSummary {
    run_batch_with_steps(batch, cancel, on_progress, &|_| {})
}

/// As [`run_batch`], telling `on_step` where the current photo is, also
/// from the strip workers, for a progress bar that moves within a photo.
pub fn run_batch_with_steps(
    batch: &ExportBatch,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(&ExportProgress),
    on_step: &(dyn Fn(RenderStep) + Sync),
) -> BatchSummary {
    let total = batch.jobs.len();
    let mut summary = BatchSummary::default();
    let mut taken = Taken::default();
    let control = RenderControl {
        workers: batch.workers,
        cancel: Some(cancel),
        worker_start: batch.worker_start,
        progress: Some(on_step),
    };
    let folder_error = std::fs::create_dir_all(&batch.folder)
        .err()
        .map(|error| format!("cannot create {}: {error}", batch.folder.display()));

    for (index, job) in batch.jobs.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            summary.cancelled = true;
            break;
        }
        on_progress(&ExportProgress {
            index,
            total,
            source: job.source.clone(),
            outcome: None,
            exported: None,
        });
        let destination = batch.destination(job).and_then(|destination| {
            match destination.parent() {
                Some(parent) if parent != batch.folder && folder_error.is_none() => {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
                }
                _ => {}
            }
            Ok(destination)
        });
        let mut details = None;
        let outcome = match (&folder_error, destination) {
            (Some(error), _) => ExportOutcome::Failed(error.clone()),
            (None, Err(error)) => ExportOutcome::Failed(error),
            (None, Ok(destination))
                if batch.policy == OverwritePolicy::Skip
                    && !taken.contains(&destination)
                    && destination.exists() =>
            {
                ExportOutcome::Skipped(destination)
            }
            (None, Ok(destination)) => match export_reserving(
                &job.source,
                job.decoded.as_ref().map(|decoded| &*decoded.0),
                job.edits,
                job.descriptive.as_ref(),
                job.culling.as_ref(),
                job.keywords.as_ref(),
                &batch.options,
                &destination,
                batch.policy,
                &taken,
                &control,
            ) {
                Ok(exported) => {
                    let outcome = match &exported.placed {
                        Placed::Written(path) => {
                            taken.insert(path);
                            ExportOutcome::Written(path.clone())
                        }
                        Placed::Skipped(path) => ExportOutcome::Skipped(path.clone()),
                    };
                    details = Some(exported);
                    outcome
                }
                Err(ExportError::Cancelled) => {
                    summary.cancelled = true;
                    break;
                }
                Err(error) => ExportOutcome::Failed(error.to_string()),
            },
        };
        on_progress(&ExportProgress {
            index,
            total,
            source: job.source.clone(),
            outcome: Some(outcome.clone()),
            exported: details,
        });
        summary.outcomes.push((job.source.clone(), outcome));
    }
    summary
}
