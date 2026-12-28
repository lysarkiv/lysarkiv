//! The compare candidate's pane (#57): the pool's compare companion,
//! composed under its own frame session into the second Develop viewport,
//! with its own stand-in, zoom bar and status. The two panes are the same
//! size; when they are linked the pane that did not get the input follows
//! the other through [`ViewState::follow`] (same zoom, same relative
//! position), at draft quality while the leader moves.
//!
//! The candidate is shown under its stored edits and never edited here:
//! the sliders edit the photo open in Develop (swapping sides opens the
//! other photo for editing).

use std::path::{Path, PathBuf};
use std::time::Instant;

use image_domain::{Dimensions, EditParameters, ImageId};
use preview_service::develop::{
    ComposeOutcome, DevelopPool, DevelopView, FrameImage, OpenedImage, PhotoRequest, Shown,
};
use preview_service::standin::StandinRequest;
use slint::ComponentHandle;

use super::{DevelopController, is_draft, zoom_label};
use crate::state::AppState;
use crate::{AvailabilityStatus, CompareState, output_dimensions};

/// Candidate frame sessions count up from here, far from the open
/// photo's ids.
pub const FIRST_CANDIDATE_IMAGE: u64 = 1 << 40;

/// A photo to show in the compare pane.
pub struct CandidatePhoto {
    pub path: PathBuf,
    pub version: catalog_sqlite::Version,
    /// Its stored edits (under its own process version).
    pub edits: EditParameters,
    /// Stand-ins to prepare for the next candidates.
    pub standins: Vec<StandinRequest>,
    /// The Library's thumbnail, until the embedded preview is ready.
    pub thumbnail: Option<slint::Image>,
    /// Whether the thumbnail shows its develop edits (#108): the embedded
    /// preview then does not replace it.
    pub developed_thumbnail: bool,
    /// Its original is offline (#227, step 3): it shows its offline
    /// preview (or thumbnail) and is never decoded.
    pub offline: bool,
    /// Whether its own settings change its look: its camera preview would
    /// show it unedited, so it is never its stand-in (#526).
    pub edited: bool,
    /// [`super::standins::look_of`] its settings.
    pub look: Option<u64>,
}

/// The compare pane's state while comparing.
pub struct CandidatePane {
    path: PathBuf,
    version: String,
    edits: EditParameters,
    session: AppState,
    /// Whether a developed frame has replaced the stand-in.
    presented: bool,
    /// Whether the stand-in is the Library's developed thumbnail (#108).
    developed_standin: bool,
    /// The pool texture of the frame on screen (see [`super::frame_image`]).
    shown_frame: Option<FrameImage>,
    /// Its original is offline: only its stand-in shows.
    offline: bool,
}

/// Makes `other` follow `leader` (the pane that just got input), at draft
/// quality while the leader is still moving. An animated zoom of the leader
/// (#71) is followed in step: the same start, the same length.
pub fn follow(leader: &DevelopView, other: Option<&mut DevelopView>) {
    let (Some(state), Some(other)) = (leader.view().copied(), other) else {
        return;
    };
    if let Some((target, started, duration)) = leader.zoom_ease() {
        other.follow_over(&target, started, duration);
        return;
    }
    let interactive = leader
        .settle_at()
        .is_some_and(|settle| settle > Instant::now());
    other.follow(&state, interactive);
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn version_label(file: &str, version: &str) -> String {
    if version.is_empty() {
        file.to_owned()
    } else {
        format!("{file} ({version})")
    }
}

impl DevelopController {
    /// Whether two photos are being compared.
    pub fn comparing(&self) -> bool {
        self.compare.borrow().is_some()
    }

    /// The compare candidate's file.
    pub fn candidate_path(&self) -> Option<PathBuf> {
        self.compare.borrow().as_ref().map(|pane| pane.path.clone())
    }

    /// Shows `candidate` beside the open photo, or ends the comparison
    /// with `None`. `neighbours` are what to prefetch afterwards: the next
    /// candidates while comparing, the open photo's neighbours after it.
    pub fn set_candidate(&self, candidate: Option<CandidatePhoto>, neighbours: Vec<PhotoRequest>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<CompareState>();
        let Some(candidate) = candidate else {
            if self.compare.borrow_mut().take().is_some() {
                *self.prefetch.borrow_mut() = neighbours.clone();
                if let Some(pool) = self.pool.borrow_mut().as_mut() {
                    pool.show_companion(None, neighbours, Instant::now());
                }
            }
            state.set_active(false);
            state.set_candidate_texture(slint::Image::default());
            state.set_candidate_standin(slint::Image::default());
            state.set_candidate_standin_visible(false);
            state.set_candidate_ready(false);
            self.set_active_pane(0);
            self.schedule_compose();
            app.window().request_redraw();
            return;
        };
        let version = candidate.version.id.to_string();
        let request =
            PhotoRequest::new(candidate.path.clone(), candidate.edits).with_version(Some(&version));
        let offline = candidate.offline;
        let same = self.compare.borrow().as_ref().is_some_and(|pane| {
            pane.path == candidate.path
                && pane.version == version
                && pane.edits.process == candidate.edits.process
                && pane.offline == offline
        });
        let select = self.path();
        // Each side's camera preview is asked for only when it would show
        // the photo as it is (#526).
        let open = select.clone().map(|path| {
            let request = StandinRequest::new(path, self.edits.get().geometry)
                .with_version(self.version.borrow().as_deref());
            if self.developed_standin.get() && !self.offline.get() {
                request.stored_only()
            } else {
                request
            }
        });
        let developed_standin = !offline
            && ((candidate.developed_thumbnail && candidate.thumbnail.is_some())
                || candidate.edited);
        let candidate_request =
            StandinRequest::new(candidate.path.clone(), candidate.edits.geometry)
                .with_version(Some(&version))
                .with_look(candidate.look);
        let candidate_request = if developed_standin {
            candidate_request.stored_only()
        } else {
            candidate_request
        };
        let window = open
            .into_iter()
            .chain([candidate_request])
            .chain(candidate.standins)
            .collect();
        self.standins.borrow_mut().set_window(window);
        if !same {
            let image = self.candidate_images.get() + 1;
            self.candidate_images.set(image);
            *self.compare.borrow_mut() = Some(CandidatePane {
                path: candidate.path.clone(),
                version: version.clone(),
                edits: candidate.edits,
                session: AppState::with_edits(ImageId::new(image), candidate.edits),
                presented: false,
                developed_standin,
                shown_frame: None,
                offline,
            });
            state.set_active(true);
            state.set_candidate_texture(slint::Image::default());
            state.set_candidate_ready(false);
            state.set_candidate_draft(false);
            state.set_candidate_loading(true);
            state.set_candidate_availability(AvailabilityStatus::Available);
            state.set_candidate_reason("".into());
            state.set_candidate_status("Decoding RAW".into());
            if offline {
                state.set_candidate_loading(false);
                state.set_candidate_status("Read-only".into());
            }
            // Its saved preview first; an edited candidate never shows its
            // camera preview, only its own tile until a frame (#526).
            let standins = self.standins.borrow();
            let saved = standins.developed(&candidate.path, Some(&version));
            let standin = standins.get(&candidate.path, Some(&version));
            drop(standins);
            let standin = saved.or(match candidate.developed_thumbnail && !offline {
                true => candidate.thumbnail.or(standin),
                false if developed_standin => candidate.thumbnail,
                false => standin.or(candidate.thumbnail),
            });
            match standin {
                Some(image) => {
                    state.set_candidate_standin(image);
                    state.set_candidate_standin_visible(true);
                }
                None => {
                    state.set_candidate_standin(slint::Image::default());
                    state.set_candidate_standin_visible(false);
                }
            }
        }
        let same_file = select.as_ref() == Some(&candidate.path);
        let name = |file: &str, version: &str| {
            if same_file || version != catalog_sqlite::ORIGINAL_VERSION_NAME {
                version_label(file, version)
            } else {
                file.to_owned()
            }
        };
        state.set_candidate_name(name(&file_name(&candidate.path), &candidate.version.name).into());
        state.set_select_name(
            name(
                &select.as_deref().map(file_name).unwrap_or_default(),
                &app.get_version_name(),
            )
            .into(),
        );
        state.set_linked(self.linked.get());
        state.set_active_pane(self.active_pane.get() as i32);
        let opened = {
            let mut pool = self.pool.borrow_mut();
            let Some(pool) = pool.as_mut() else {
                return;
            };
            let request = (!offline).then_some(request);
            let shown = pool.show_companion(request, neighbours, Instant::now());
            if !same && let Some(view) = pool.companion_mut() {
                // A new pane session: the view may have been composed
                // under the previous one (a swap brings the old open
                // photo here) and must compose again.
                view.invalidate();
            }
            if same && shown == Shown::Unchanged {
                None
            } else {
                pool.companion().and_then(DevelopView::opened).cloned()
            }
        };
        if let Some(opened) = opened {
            self.candidate_opened(&opened);
        }
        self.compose_candidate_if_needed();
        app.window().request_redraw();
    }

    /// Links or unlinks the two panes' zoom and pan. Linking brings the
    /// other pane to the active one.
    pub fn set_linked(&self, linked: bool) {
        self.linked.set(linked);
        if let Some(app) = self.app.upgrade() {
            app.global::<CompareState>().set_linked(linked);
        }
        if linked {
            self.sync_panes(self.active_pane.get());
        }
    }

    pub fn linked(&self) -> bool {
        self.linked.get()
    }

    /// The pane keys, menus and culling apply to.
    pub fn active_pane(&self) -> usize {
        self.active_pane.get()
    }

    pub fn set_active_pane(&self, pane: usize) {
        let pane = if self.comparing() { pane.min(1) } else { 0 };
        self.active_pane.set(pane);
        if let Some(app) = self.app.upgrade() {
            app.global::<CompareState>().set_active_pane(pane as i32);
        }
    }

    /// Brings the other pane to `leader`'s view when the panes are linked.
    pub(super) fn sync_panes(&self, leader: usize) {
        if !self.comparing() || !self.linked.get() {
            return;
        }
        {
            let mut pool = self.pool.borrow_mut();
            let Some(pool) = pool.as_mut() else {
                return;
            };
            let (current, companion) = pool.visible_mut();
            let (leader, other) = if leader == 1 {
                (companion, current)
            } else {
                (current, companion)
            };
            if let Some(leader) = leader {
                follow(leader, other);
            }
        }
        self.schedule_compose();
    }

    pub(super) fn resize_candidate(&self, output: Dimensions) {
        let resized = self
            .compare
            .borrow_mut()
            .as_mut()
            .map(|pane| pane.session.resize(output));
        if let Some(Err(error)) = resized {
            self.candidate_failed(&error.to_string());
        }
    }

    /// The candidate's planes are ready: start its frame session and
    /// bring it to the open photo's view.
    pub(super) fn candidate_opened(&self, opened: &OpenedImage) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let developed = opened.pyramid.developed_size();
        let ready = {
            let mut compare = self.compare.borrow_mut();
            let Some(pane) = compare.as_mut() else {
                return;
            };
            Dimensions::new(developed.0, developed.1)
                .map_err(|error| error.to_string())
                .and_then(|source| {
                    output_dimensions(&app)
                        .and_then(|output| pane.session.source_ready(source, output))
                        .map_err(|error| error.to_string())
                })
        };
        match ready {
            Ok(_) => {
                // No camera or settings on the chip (#344): the camera is
                // the info overlay's {camera}.
                app.global::<CompareState>()
                    .set_candidate_status(super::DEVELOPING.into());
                self.sync_panes(0);
            }
            Err(error) => self.candidate_failed(&error),
        }
    }

    /// The candidate cannot be shown; the open photo is unaffected.
    pub(super) fn candidate_failed(&self, error: &str) {
        self.candidate_failed_because(error, "");
    }

    /// As [`Self::candidate_failed`], with a few words on why for the
    /// banner.
    pub(super) fn candidate_failed_because(&self, error: &str, reason: &str) {
        eprintln!("lysarkiv warning: compare candidate: {error}");
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<CompareState>();
            state.set_candidate_loading(false);
            state.set_candidate_reason(reason.into());
            state.set_candidate_availability(AvailabilityStatus::Unavailable);
            state.set_candidate_status(error.into());
        }
    }

    /// Shows the candidate's stand-in if it arrives before its first frame.
    pub(super) fn show_candidate_standin(&self) {
        let compare = self.compare.borrow();
        let Some(pane) = compare.as_ref().filter(|pane| !pane.presented) else {
            return;
        };
        // A candidate whose tile shows its edits, or whose camera preview
        // would not, takes only its saved preview (#526).
        let standins = self.standins.borrow();
        let image = if pane.developed_standin {
            standins.developed(&pane.path, Some(&pane.version))
        } else {
            standins.get(&pane.path, Some(&pane.version))
        };
        drop(standins);
        let (Some(app), Some(image)) = (self.app.upgrade(), image) else {
            return;
        };
        let state = app.global::<CompareState>();
        state.set_candidate_standin(image);
        state.set_candidate_standin_visible(true);
    }

    pub(super) fn compose_candidate_if_needed(&self) {
        if !self.comparing() {
            return;
        }
        let needed = self
            .pool
            .borrow()
            .as_ref()
            .and_then(DevelopPool::companion)
            .is_some_and(|view| view.needs_compose(Instant::now()));
        if needed {
            self.compose_candidate();
        }
    }

    fn compose_candidate(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let mut compare = self.compare.borrow_mut();
        let Some(pane) = compare.as_mut() else {
            return;
        };
        let Some(identity) = pane.session.current_identity() else {
            return;
        };
        let mut borrowed = self.pool.borrow_mut();
        let Some(view) = borrowed.as_mut().and_then(DevelopPool::companion_mut) else {
            return;
        };
        let composed = view.compose(identity, |candidate| pane.session.admit(candidate));
        let frame = match composed {
            Ok(Ok(frame)) => frame,
            Ok(Err(ComposeOutcome::NotReady | ComposeOutcome::Rejected(_))) => return,
            Err(error) => {
                drop(borrowed);
                drop(compare);
                self.candidate_failed(&error.to_string());
                return;
            }
        };
        let state = app.global::<CompareState>();
        if let Some(view) = view.view() {
            let (label, preset) = zoom_label(view);
            state.set_candidate_zoom_label(label.into());
            state.set_candidate_active_preset(preset.into());
            state.set_candidate_zoomed(!view.is_fit());
            state.set_candidate_draft(is_draft(&frame.report));
            state.set_candidate_ready(true);
        }
        // As the open photo's (#196): an incomplete first frame waits under
        // the stand-in, then replaces it with a cut.
        if !pane.presented
            && state.get_candidate_standin_visible()
            && super::holds_under_standin(&frame.report, view.view(), false)
        {
            return;
        }
        drop(borrowed);
        match super::frame_image(frame.image) {
            Ok((image, held)) => {
                state.set_candidate_texture(image);
                state.set_candidate_frame_width(super::frame_size(frame.viewport.0));
                state.set_candidate_frame_height(super::frame_size(frame.viewport.1));
                pane.shown_frame = held;
                if !pane.presented {
                    pane.presented = true;
                    state.set_candidate_standin_visible(false);
                    state.set_candidate_standin(slint::Image::default());
                }
                state.set_candidate_loading(false);
                // Shown and available: no chip (#344).
                state.set_candidate_status("".into());
                app.window().request_redraw();
            }
            Err(error) => {
                drop(compare);
                self.candidate_failed(&error.to_string());
            }
        }
    }
}
