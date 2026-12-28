//! Render Previews for This Folder (#526): makes the missing and stale
//! saved previews of every photo in one folder, in the background.
//!
//! - **What.** Each photo's developed look at the screen's size, the same
//!   preview Develop's read makes ([`WantedPreview::developed_look`]). A
//!   photo whose preview shows that look already is left alone. Photos that
//!   are not indexed yet are skipped.
//! - **Which photos.** Every photo the catalog has in the folder (and its
//!   subfolders when asked), whatever the drive's policy: the user asked
//!   for them. They are kept like viewed ones, within the budget, unless
//!   the policy pins them.
//! - **How.** On the pass's own thread, one photo at a time, ahead of the
//!   policy's work. Photos shown or edited meanwhile are handled between
//!   two photos, and each photo is looked at again just before it is made:
//!   one made meanwhile (by Develop's read, say) is not made twice. A
//!   photo Develop says it is reading goes last, and the job waits for
//!   that read (at most [`OfflineConfig::develop_wait_limit`]), so its RAW
//!   is read once.
//! - **Stopping.** [`OfflinePreviews::stop_folder_render`] stops it at
//!   once: a render under way is cancelled, and what was made stays. It
//!   also stops when the drive goes away, the disk is nearly full, or the
//!   space for previews is used up.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use catalog_sqlite::{CatalogError, PreviewCandidate, PreviewNeed, Volume, VolumeState};

#[cfg(doc)]
use crate::OfflineConfig;

use super::{
    FAILURES_BEFORE_SKIPPING, Interrupt, OfflinePreviews, Pass, PassActivity, WantedPreview,
    candidate_camera, candidate_without_preview, now_ms,
};

/// Where Render Previews for This Folder is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FolderRenderState {
    #[default]
    Running,
    /// Every photo was done.
    Finished,
    /// Stopped by the user.
    Stopped,
    /// It could not go on; [`FolderRender::message`] says why.
    Ended,
}

impl FolderRenderState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Stopped => "stopped",
            Self::Ended => "ended",
        }
    }
}

/// Render Previews for This Folder's progress.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderRender {
    pub folder: PathBuf,
    pub subfolders: bool,
    pub state: FolderRenderState,
    /// Photos in the folder.
    pub photos: u64,
    /// Of those, the ones without a current preview when it started: what
    /// it makes.
    pub total: u64,
    /// Of `total`, the ones done so far: made, failed, made meanwhile by
    /// Develop's read, or edited meanwhile (made again once the edits
    /// stop).
    pub done: u64,
    pub made: u64,
    /// Could not be made (the file could not be read, say).
    pub failed: u64,
    /// Why it ended early.
    pub message: Option<String>,
    /// Photos it waited for Develop's read of.
    pub develop_waits: u64,
    /// Of those, the ones it stopped waiting for at the limit, reading the
    /// file itself.
    pub develop_waits_given_up: u64,
}

/// How long the job waits at a time while a foreground scan runs.
const SCAN_WAIT: Duration = Duration::from_millis(250);
/// How long the job waits at a time for Develop's read of a photo.
const DEVELOP_WAIT: Duration = Duration::from_millis(50);

impl OfflinePreviews {
    /// Makes the missing and stale previews of every photo in `folder`
    /// (and its subfolders when `subfolders`), in the background. A render
    /// of another folder under way stops; one of the same folder goes on.
    pub fn render_folder(&self, folder: &Path, subfolders: bool) {
        if self.folder_render().is_some_and(|render| {
            render.state == FolderRenderState::Running
                && render.folder == folder
                && render.subfolders == subfolders
        }) && !self.shared.folder_cancel.load(Ordering::Acquire)
        {
            return;
        }
        self.request(|requests| {
            requests.folder = Some((folder.to_path_buf(), subfolders));
            // Stops the render of another folder under way.
            self.shared.folder_cancel.store(true, Ordering::Release);
        });
    }

    /// Stops Render Previews for This Folder. The previews made so far
    /// stay.
    pub fn stop_folder_render(&self) {
        self.request(|requests| {
            requests.folder = None;
            self.shared.folder_cancel.store(true, Ordering::Release);
            // No job holds a render still shown as running (one that gave
            // way to a folder this stop takes back): it stops here. Under
            // the lock the job takes a folder with, so none can start now.
            if !self.shared.folder_busy.load(Ordering::Acquire)
                && let Ok(mut render) = self.shared.folder.lock()
                && let Some(render) = render.as_mut()
                && render.state == FolderRenderState::Running
            {
                render.state = FolderRenderState::Stopped;
            }
        });
    }

    /// Forgets a finished or stopped render, so its progress no longer
    /// shows.
    pub fn dismiss_folder_render(&self) {
        if let Ok(mut render) = self.shared.folder.lock()
            && render
                .as_ref()
                .is_some_and(|render| render.state != FolderRenderState::Running)
        {
            *render = None;
        }
    }

    /// Render Previews for This Folder, running or last run.
    pub fn folder_render(&self) -> Option<FolderRender> {
        self.shared.folder.lock().ok()?.clone()
    }
}

/// How the job ended.
enum Outcome {
    Finished,
    Stopped,
    /// Another folder was asked for.
    Replaced,
    Ended(String),
}

/// What became of one photo.
enum Done {
    Made,
    Failed,
    /// Edited meanwhile: made again once the edits stop.
    Edited,
}

impl Pass {
    pub(super) fn folder_asked(&self) -> bool {
        self.shared
            .requests
            .lock()
            .is_ok_and(|requests| requests.folder.is_some())
    }

    fn set_folder(&self, change: impl FnOnce(&mut FolderRender)) {
        if let Ok(mut render) = self.shared.folder.lock()
            && let Some(render) = render.as_mut()
        {
            change(render);
        }
        if let Some(notify) = &self.config.notify {
            notify();
        }
    }

    /// Takes the folder asked for and makes its previews.
    pub(super) fn render_folder(&mut self, generation: u64) -> Result<(), Interrupt> {
        let asked = self.shared.requests.lock().ok().and_then(|mut requests| {
            let asked = requests.folder.take()?;
            // Under the lock a stop or another folder sets it with.
            self.shared.folder_cancel.store(false, Ordering::Release);
            self.shared.folder_busy.store(true, Ordering::Release);
            Some(asked)
        });
        let Some((folder, subfolders)) = asked else {
            return Ok(());
        };
        if let Ok(mut render) = self.shared.folder.lock() {
            *render = Some(FolderRender {
                folder: folder.clone(),
                subfolders,
                ..FolderRender::default()
            });
        }
        self.totals.activity = PassActivity::Working;
        self.publish();
        let outcome = self
            .folder_job(&folder, subfolders, generation)
            .unwrap_or_else(|error| {
                Outcome::Ended(format!("The archive could not be read: {error}"))
            });
        match outcome {
            Outcome::Finished => self.set_folder(|render| {
                render.state = FolderRenderState::Finished;
            }),
            Outcome::Stopped => self.set_folder(|render| {
                render.state = FolderRenderState::Stopped;
            }),
            // The next folder's progress takes its place once taken; until
            // then, and if a stop takes that folder back, it shows stopped.
            Outcome::Replaced => self.set_folder(|render| {
                render.state = FolderRenderState::Stopped;
            }),
            Outcome::Ended(message) => self.set_folder(|render| {
                render.state = FolderRenderState::Ended;
                render.message = Some(message);
            }),
        }
        self.shared.folder_busy.store(false, Ordering::Release);
        if self.shared.cancel.load(Ordering::Acquire) {
            return Err(Interrupt::Stop);
        }
        // The policy's pass plans again: it counts what was made and keeps
        // to the budget.
        if let Ok(mut requests) = self.shared.requests.lock() {
            requests.generation += 1;
        }
        Ok(())
    }

    /// The volume holding `folder`: the one mounted nearest it, an online
    /// one if two share the mount.
    fn volume_of(&self, folder: &Path) -> Result<Option<Volume>, CatalogError> {
        let (library, _) = self.catalog.as_ref().expect("opened");
        Ok(library
            .volumes()?
            .into_iter()
            .filter(|volume| folder.starts_with(&volume.mount_path))
            .max_by_key(|volume| {
                (
                    volume.mount_path.components().count(),
                    volume.state == VolumeState::Online,
                )
            }))
    }

    /// The preview `candidate` should have, unless it has it already
    /// (`None`): its developed look, at the screen's size.
    fn folder_wanted(
        &self,
        candidate: &PreviewCandidate,
    ) -> Result<Option<WantedPreview>, CatalogError> {
        let Some(fingerprint) = candidate.fingerprint.as_deref() else {
            return Ok(None);
        };
        if !candidate.indexed {
            return Ok(None);
        }
        let (_, edits) = self.catalog.as_ref().expect("opened");
        let settings = if candidate.has_develop_state {
            edits.committed_version_settings(&candidate.version)?
        } else {
            None
        };
        let wanted = WantedPreview::of(
            &candidate.id,
            fingerprint,
            settings.as_ref(),
            candidate_camera(candidate).as_deref(),
            candidate_without_preview(candidate),
        )
        .developed_look();
        let current = candidate
            .preview
            .as_ref()
            .is_some_and(|preview| !preview.stale && wanted.shows(&preview.entry));
        Ok((!current).then_some(wanted))
    }

    /// The photos of `folder` without a current preview, in path order;
    /// and how many photos it has.
    fn folder_work(
        &self,
        volume: &Volume,
        folder: &Path,
        subfolders: bool,
    ) -> Result<(u64, Vec<PreviewCandidate>), CatalogError> {
        let (library, _) = self.catalog.as_ref().expect("opened");
        let mut photos = 0;
        let mut work = Vec::new();
        for candidate in library.preview_candidates(volume.id, now_ms())? {
            let inside = if subfolders {
                candidate.path.starts_with(folder)
            } else {
                candidate.path.parent() == Some(folder)
            };
            if !inside {
                continue;
            }
            photos += 1;
            if self.folder_wanted(&candidate)?.is_some() {
                work.push(candidate);
            }
        }
        work.sort_by(|a, b| a.path.cmp(&b.path));
        Ok((photos, work))
    }

    /// Whether Develop is reading `path` now: it says so, the photo is
    /// still open there, and its read has not been handed over yet.
    fn develop_reading(&self, path: &Path) -> bool {
        self.shared.develop.lock().is_ok_and(|develop| {
            develop.reading.as_deref() == Some(path)
                && develop.path.as_deref() == Some(path)
                && develop.mosaic.is_none()
        })
    }

    fn folder_job(
        &mut self,
        folder: &Path,
        subfolders: bool,
        generation: u64,
    ) -> Result<Outcome, CatalogError> {
        let Some(volume) = self.volume_of(folder)? else {
            return Ok(Outcome::Ended(
                "This folder is not in the archive.".to_owned(),
            ));
        };
        if volume.state != VolumeState::Online {
            return Ok(Outcome::Ended(format!(
                "{} is not connected.",
                volume.display_name()
            )));
        }
        let budget = self.library().preview_budget()?;
        // What unpinned previews take now, for the budget.
        if let Ok(plans) = self.plan() {
            self.summarize(&plans);
        }
        let (photos, work) = self.folder_work(&volume, folder, subfolders)?;
        self.set_folder(|render| {
            render.photos = photos;
            render.total = work.len() as u64;
        });
        let mut work: VecDeque<_> = work.into();
        let mut failures = 0;
        // The photo the job waits on Develop's read of, and since when.
        let mut waiting: Option<(PathBuf, Instant)> = None;
        while let Some(planned) = work.pop_front() {
            if self.folder_asked() {
                return Ok(Outcome::Replaced);
            }
            if self.shared.folder_cancel.load(Ordering::Acquire) {
                return Ok(Outcome::Stopped);
            }
            if let Err(Interrupt::Stop) = self.checkpoint(generation) {
                return Ok(Outcome::Stopped);
            }
            if self.config.scans.as_ref().is_some_and(|scans| scans.busy()) {
                work.push_front(planned);
                if self.sleep(SCAN_WAIT) {
                    return Ok(Outcome::Stopped);
                }
                continue;
            }
            if self.develop_reading(&planned.path) && !work.is_empty() {
                // Develop is reading it: its read makes the preview, so the
                // RAW is read once. The other photos go first.
                work.push_back(planned);
                continue;
            }
            let waited = match &waiting {
                Some((path, since)) if *path == planned.path => since.elapsed(),
                _ => Duration::ZERO,
            };
            if self.develop_reading(&planned.path) {
                // Then the job waits for that read, handling photos shown
                // meanwhile, at most the limit; after that it reads the
                // file itself.
                if waited < self.config.develop_wait_limit {
                    if waited.is_zero() {
                        waiting = Some((planned.path.clone(), Instant::now()));
                        self.set_folder(|render| render.develop_waits += 1);
                    }
                    work.push_front(planned);
                    if self.sleep(DEVELOP_WAIT) {
                        return Ok(Outcome::Stopped);
                    }
                    continue;
                }
                self.set_folder(|render| render.develop_waits_given_up += 1);
            }
            // As it is now: shown, edited or made meanwhile (by Develop's
            // read, say), it may need nothing or another look.
            let candidate = self
                .library()
                .preview_candidate(&planned.id, now_ms())?
                .map(|(_, candidate)| candidate);
            let wanted = match &candidate {
                Some(candidate) => self.folder_wanted(candidate)?,
                None => None,
            };
            let (Some(candidate), Some(wanted)) = (candidate, wanted) else {
                self.set_folder(|render| render.done += 1);
                continue;
            };
            let decoded = self.shared.decoded(&candidate.path);
            let store_dir = self
                .config
                .store
                .durable_dir()
                .map_or_else(|| self.config.store.preview_root(), Path::to_path_buf);
            let _ = std::fs::create_dir_all(&store_dir);
            let free = (self.config.free_space)(&store_dir);
            self.totals.free_bytes = free;
            if free.is_some_and(|free| free < self.config.free_space_floor) {
                return Ok(Outcome::Ended(format!(
                    "Stopped: less than {} GB free on this Mac.",
                    self.config.free_space_floor / 1_000_000_000
                )));
            }
            let pinned = candidate.need == PreviewNeed::Pinned;
            if !pinned
                && self
                    .totals
                    .unpinned_bytes
                    .saturating_add(self.totals.average_preview_bytes)
                    > budget
            {
                return Ok(Outcome::Ended(
                    "Stopped: the space for previews is full. Archive ▸ Previews… can give \
                     them more."
                        .to_owned(),
                ));
            }
            let fingerprint = candidate.fingerprint.clone().unwrap_or_default();
            self.for_folder = true;
            let rendered = self.render(&candidate.path, &fingerprint, &wanted, decoded.as_deref());
            self.for_folder = false;
            let done = match rendered {
                Ok(entry) => {
                    failures = 0;
                    if self.record(&candidate, &entry, false)? {
                        let old = candidate
                            .preview
                            .as_ref()
                            .map_or(0, |preview| preview.entry.byte_size);
                        let grow =
                            |total: u64| total.saturating_sub(old).saturating_add(entry.byte_size);
                        self.totals.preview_bytes = grow(self.totals.preview_bytes);
                        if !pinned {
                            self.totals.unpinned_bytes = grow(self.totals.unpinned_bytes);
                        }
                        Done::Made
                    } else {
                        Done::Edited
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                    return Ok(Outcome::Stopped);
                }
                Err(_) => {
                    failures += 1;
                    if failures >= FAILURES_BEFORE_SKIPPING {
                        return Ok(Outcome::Ended(
                            "Stopped: the photos could not be read. Is the drive still \
                             connected?"
                                .to_owned(),
                        ));
                    }
                    Done::Failed
                }
            };
            self.set_folder(|render| {
                render.done += 1;
                match done {
                    Done::Made => render.made += 1,
                    Done::Failed => render.failed += 1,
                    Done::Edited => {}
                }
            });
        }
        Ok(Outcome::Finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OfflineConfig, ThumbnailStore};

    /// A render left showing as running with no job holding it (it gave
    /// way to another folder, which a stop then took back) stops with the
    /// stop, so its bar can be dismissed.
    #[test]
    fn a_stop_ends_a_render_no_job_holds() {
        let base =
            std::env::temp_dir().join(format!("lysarkiv526-folder-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let previews = OfflinePreviews::start(OfflineConfig::new(
            base.join("catalog.sqlite3"),
            ThumbnailStore::new(&base.join("cache")),
        ))
        .unwrap();
        *previews.shared.folder.lock().unwrap() = Some(FolderRender {
            folder: base.clone(),
            ..FolderRender::default()
        });
        previews.stop_folder_render();
        let render = previews.folder_render().expect("kept");
        assert_eq!(render.state, FolderRenderState::Stopped);
        previews.dismiss_folder_render();
        assert_eq!(previews.folder_render(), None);
        drop(previews);
        let _ = std::fs::remove_dir_all(&base);
    }
}
