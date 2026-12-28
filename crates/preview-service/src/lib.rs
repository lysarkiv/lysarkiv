#[cfg(test)]
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

pub mod develop;
pub mod standin;

use std::fmt;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
#[cfg(feature = "diagnostics")]
use std::time::{Duration, Instant};

use image_domain::{Dimensions, FrameIdentity, FrameRequest, ImageId};
use raw_loader::{
    CameraMetadata, DevelopError, JpegXlDecoding, RawDecodeError, RawDecoder, RawDeveloper,
};
use viewport_renderer::{RenderError, RenderedFrame, ViewportRenderer};
#[cfg(feature = "diagnostics")]
use viewport_renderer::{SOURCE_FORMAT_LABEL, SourceUploadStage};

pub const PREVIEW_WORKER_THREAD_NAME: &str = "raw-preview-worker";
pub const PREVIEW_EVENT_CAPACITY: usize = 8;

#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WorkerStage {
    #[default]
    Starting,
    DecodingRaw,
    DevelopingRaw,
    PackingRgba32Float,
    UploadingSourceToDevice,
    WaitingForRequest,
    RenderingViewport,
    Stopped,
    Failed,
}

#[cfg(feature = "diagnostics")]
impl fmt::Display for WorkerStage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Starting => "starting",
            Self::DecodingRaw => "decoding RAW",
            Self::DevelopingRaw => "developing RAW",
            Self::PackingRgba32Float => "packing source RGBA32F",
            Self::UploadingSourceToDevice => "uploading source to device",
            Self::WaitingForRequest => "waiting for request",
            Self::RenderingViewport => "rendering viewport",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        })
    }
}

#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceDiagnostics {
    pub raw_decode: Duration,
    pub development: Duration,
    pub rgba32f_packing: Duration,
    pub host_upload_through_device_completion: Duration,
    pub source_format: &'static str,
    pub estimated_source_bytes: u64,
    pub maximum_texture_dimension_2d: u32,
}

#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiagnosticsGeneration {
    mailbox: u64,
    worker: u64,
}

#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiagnosticsSnapshot {
    pub generation: DiagnosticsGeneration,
    pub thread_name: &'static str,
    pub worker_stage: WorkerStage,
    pub source_dimensions: Option<Dimensions>,
    pub source: Option<SourceDiagnostics>,
    pub latest_identity: Option<FrameIdentity>,
    pub latest_output_dimensions: Option<Dimensions>,
    pub latest_exposure_ev: Option<f32>,
    pub submitted: u64,
    pub coalesced: u64,
    pub worker_rejected: u64,
    pub latest_render_host_wall_clock: Option<Duration>,
}

pub enum PreviewEvent {
    SourceReady {
        image_id: ImageId,
        metadata: Box<CameraMetadata>,
        dimensions: Dimensions,
        #[cfg(feature = "diagnostics")]
        diagnostics: SourceDiagnostics,
    },
    FrameReady {
        frame: RenderedFrame,
        #[cfg(feature = "diagnostics")]
        request_submitted_at: Instant,
        #[cfg(feature = "diagnostics")]
        render_host_wall_clock: Duration,
    },
    Rejected {
        identity: FrameIdentity,
        reason: RejectionReason,
    },
    Failed {
        identity: Option<FrameIdentity>,
        error: PreviewError,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RejectionReason {
    SupersededBeforeRender,
    SupersededAfterRender,
}

pub struct PreviewService {
    requests: Arc<RequestMailbox>,
    events: Option<Receiver<PreviewEvent>>,
    worker: Option<JoinHandle<()>>,
    #[cfg(feature = "diagnostics")]
    diagnostics: Arc<WorkerDiagnostics>,
}

impl PreviewService {
    pub fn start(
        path: PathBuf,
        image_id: ImageId,
        device: wgpu::Device,
        queue: wgpu::Queue,
    ) -> Result<Self, PreviewError> {
        let requests = Arc::new(RequestMailbox::default());
        let worker_requests = Arc::clone(&requests);
        let (event_sender, events) = mpsc::sync_channel(PREVIEW_EVENT_CAPACITY);
        #[cfg(feature = "diagnostics")]
        let diagnostics = Arc::new(WorkerDiagnostics::default());
        #[cfg(feature = "diagnostics")]
        let worker_diagnostics = Arc::clone(&diagnostics);
        let worker = thread::Builder::new()
            .name(PREVIEW_WORKER_THREAD_NAME.into())
            .spawn(move || {
                worker_loop(
                    path,
                    image_id,
                    device,
                    queue,
                    worker_requests,
                    event_sender,
                    #[cfg(feature = "diagnostics")]
                    worker_diagnostics,
                )
            })
            .map_err(PreviewError::WorkerSpawn)?;
        Ok(Self {
            requests,
            events: Some(events),
            worker: Some(worker),
            #[cfg(feature = "diagnostics")]
            diagnostics,
        })
    }

    pub fn request(&self, request: FrameRequest) -> Result<(), PreviewError> {
        self.requests.submit(request)
    }

    pub fn try_next_event(&self) -> Result<Option<PreviewEvent>, PreviewError> {
        let events = self
            .events
            .as_ref()
            .ok_or(PreviewError::EventChannelDisconnected)?;
        match events.try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(PreviewError::EventChannelDisconnected),
        }
    }

    pub fn request_shutdown(&mut self) {
        self.requests.shutdown();
        self.events.take();
    }

    pub fn is_finished(&self) -> bool {
        self.worker
            .as_ref()
            .is_none_or(std::thread::JoinHandle::is_finished)
    }

    #[cfg(feature = "diagnostics")]
    pub fn diagnostics(&self) -> Result<DiagnosticsSnapshot, PreviewError> {
        let mailbox = self.requests.diagnostics()?;
        let worker = self.diagnostics.snapshot()?;
        Ok(DiagnosticsSnapshot {
            generation: DiagnosticsGeneration {
                mailbox: mailbox.generation,
                worker: worker.generation,
            },
            thread_name: PREVIEW_WORKER_THREAD_NAME,
            worker_stage: worker.stage,
            source_dimensions: worker.source_dimensions,
            source: worker.source,
            latest_identity: mailbox.latest_request.map(FrameRequest::identity),
            latest_output_dimensions: mailbox.latest_request.map(FrameRequest::output_dimensions),
            latest_exposure_ev: mailbox
                .latest_request
                .map(|request| request.edits().exposure.stops()),
            submitted: mailbox.submitted,
            coalesced: mailbox.coalesced,
            worker_rejected: worker.worker_rejected,
            latest_render_host_wall_clock: worker.latest_render_host_wall_clock,
        })
    }

    pub fn shutdown(mut self) -> Result<(), PreviewError> {
        self.request_shutdown();
        let Some(worker) = self.worker.take() else {
            return Ok(());
        };
        worker.join().map_err(|_| PreviewError::WorkerPanicked)
    }
}

impl Drop for PreviewService {
    fn drop(&mut self) {
        self.request_shutdown();
        self.worker.take();
    }
}

#[derive(Default)]
struct RequestState {
    latest: Option<PendingRequest>,
    last_submitted: Option<FrameIdentity>,
    #[cfg(feature = "diagnostics")]
    last_request: Option<FrameRequest>,
    shutdown: bool,
    #[cfg(feature = "diagnostics")]
    submitted: u64,
    #[cfg(feature = "diagnostics")]
    coalesced: u64,
    #[cfg(feature = "diagnostics")]
    generation: u64,
}

#[derive(Clone, Copy)]
struct PendingRequest {
    request: FrameRequest,
    #[cfg(feature = "diagnostics")]
    submitted_at: Instant,
}

#[derive(Default)]
struct RequestMailbox {
    state: Mutex<RequestState>,
    ready: Condvar,
}

impl RequestMailbox {
    fn submit(&self, request: FrameRequest) -> Result<(), PreviewError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| PreviewError::RequestStatePoisoned)?;
        if state.shutdown {
            return Err(PreviewError::AlreadyShutdown);
        }
        if let Some(current) = state.last_submitted
            && !is_newer(request.identity(), current)
        {
            return Err(PreviewError::NonMonotonicRequest {
                current,
                submitted: request.identity(),
            });
        }
        state.last_submitted = Some(request.identity());
        #[cfg(feature = "diagnostics")]
        {
            state.last_request = Some(request);
            state.submitted = state.submitted.saturating_add(1);
            if state.latest.is_some() {
                state.coalesced = state.coalesced.saturating_add(1);
            }
            state.generation = state.generation.wrapping_add(1);
        }
        state.latest = Some(PendingRequest {
            request,
            #[cfg(feature = "diagnostics")]
            submitted_at: Instant::now(),
        });
        self.ready.notify_one();
        Ok(())
    }

    fn wait_for_request(&self) -> Result<Option<PendingRequest>, PreviewError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| PreviewError::RequestStatePoisoned)?;
        while state.latest.is_none() && !state.shutdown {
            state = self
                .ready
                .wait(state)
                .map_err(|_| PreviewError::RequestStatePoisoned)?;
        }
        if state.shutdown {
            return Ok(None);
        }
        Ok(state.latest.take())
    }

    fn is_current(&self, identity: FrameIdentity) -> Result<bool, PreviewError> {
        let state = self
            .state
            .lock()
            .map_err(|_| PreviewError::RequestStatePoisoned)?;
        Ok(!state.shutdown && state.last_submitted == Some(identity))
    }

    #[cfg(feature = "diagnostics")]
    fn diagnostics(&self) -> Result<MailboxDiagnostics, PreviewError> {
        let state = self
            .state
            .lock()
            .map_err(|_| PreviewError::RequestStatePoisoned)?;
        Ok(MailboxDiagnostics {
            generation: state.generation,
            latest_request: state.last_request,
            submitted: state.submitted,
            coalesced: state.coalesced,
        })
    }

    fn shutdown(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.shutdown = true;
            state.latest = None;
            self.ready.notify_all();
        }
    }

    fn is_shutdown(&self) -> Result<bool, PreviewError> {
        self.state
            .lock()
            .map(|state| state.shutdown)
            .map_err(|_| PreviewError::RequestStatePoisoned)
    }
}

#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
struct MailboxDiagnostics {
    generation: u64,
    latest_request: Option<FrameRequest>,
    submitted: u64,
    coalesced: u64,
}

#[cfg(feature = "diagnostics")]
#[derive(Default)]
struct WorkerDiagnostics {
    state: Mutex<WorkerDiagnosticsState>,
}

#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, Default)]
struct WorkerDiagnosticsState {
    generation: u64,
    stage: WorkerStage,
    source_dimensions: Option<Dimensions>,
    source: Option<SourceDiagnostics>,
    worker_rejected: u64,
    latest_render_host_wall_clock: Option<Duration>,
}

#[cfg(feature = "diagnostics")]
impl WorkerDiagnostics {
    fn update(&self, update: impl FnOnce(&mut WorkerDiagnosticsState)) -> Result<(), PreviewError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| PreviewError::DiagnosticsStatePoisoned)?;
        update(&mut state);
        state.generation = state.generation.wrapping_add(1);
        Ok(())
    }

    fn set_stage(&self, stage: WorkerStage) -> Result<(), PreviewError> {
        self.update(|state| state.stage = stage)
    }

    fn snapshot(&self) -> Result<WorkerDiagnosticsState, PreviewError> {
        self.state
            .lock()
            .map(|state| *state)
            .map_err(|_| PreviewError::DiagnosticsStatePoisoned)
    }
}

fn worker_loop(
    path: PathBuf,
    image_id: ImageId,
    device: wgpu::Device,
    queue: wgpu::Queue,
    requests: Arc<RequestMailbox>,
    events: SyncSender<PreviewEvent>,
    #[cfg(feature = "diagnostics")] diagnostics: Arc<WorkerDiagnostics>,
) {
    if let Err(error) = run_worker(
        path,
        image_id,
        device,
        queue,
        &requests,
        &events,
        #[cfg(feature = "diagnostics")]
        &diagnostics,
    ) {
        #[cfg(feature = "diagnostics")]
        if let Err(diagnostics_error) = diagnostics.set_stage(WorkerStage::Failed) {
            eprintln!(
                "preview diagnostics could not record worker failure stage: {diagnostics_error}"
            );
        }
        let _ = events.send(PreviewEvent::Failed {
            identity: None,
            error,
        });
    }
}

fn run_worker(
    path: PathBuf,
    image_id: ImageId,
    device: wgpu::Device,
    queue: wgpu::Queue,
    requests: &RequestMailbox,
    events: &SyncSender<PreviewEvent>,
    #[cfg(feature = "diagnostics")] diagnostics: &WorkerDiagnostics,
) -> Result<(), PreviewError> {
    #[cfg(feature = "diagnostics")]
    diagnostics.set_stage(WorkerStage::DecodingRaw)?;
    #[cfg(feature = "diagnostics")]
    let decode_started = Instant::now();
    let camera = RawDecoder.decode_as(&path, JpegXlDecoding::LATEST, None)?;
    #[cfg(feature = "diagnostics")]
    let raw_decode = decode_started.elapsed();
    if requests.is_shutdown()? {
        #[cfg(feature = "diagnostics")]
        diagnostics.set_stage(WorkerStage::Stopped)?;
        return Ok(());
    }
    let metadata = camera.metadata().clone();
    #[cfg(feature = "diagnostics")]
    diagnostics.set_stage(WorkerStage::DevelopingRaw)?;
    #[cfg(feature = "diagnostics")]
    let develop_started = Instant::now();
    let working = RawDeveloper.develop_as_shot(&camera)?;
    #[cfg(feature = "diagnostics")]
    let development = develop_started.elapsed();
    if requests.is_shutdown()? {
        #[cfg(feature = "diagnostics")]
        diagnostics.set_stage(WorkerStage::Stopped)?;
        return Ok(());
    }
    let renderer = ViewportRenderer::new(device, queue)?;
    #[cfg(feature = "diagnostics")]
    let (source, upload_diagnostics) = {
        let mut diagnostics_error = None;
        let upload = renderer.upload_source_with_diagnostics(&working, |upload_stage| {
            let stage = match upload_stage {
                SourceUploadStage::PackingRgba32Float => WorkerStage::PackingRgba32Float,
                SourceUploadStage::UploadingToDevice => WorkerStage::UploadingSourceToDevice,
            };
            if let Err(error) = diagnostics.set_stage(stage) {
                diagnostics_error = Some(error);
            }
        });
        let uploaded = upload?;
        if let Some(error) = diagnostics_error {
            return Err(error);
        }
        uploaded
    };
    #[cfg(not(feature = "diagnostics"))]
    let source = renderer.upload_source(&working)?;
    if requests.is_shutdown()? {
        #[cfg(feature = "diagnostics")]
        diagnostics.set_stage(WorkerStage::Stopped)?;
        return Ok(());
    }
    drop(working);
    let dimensions = source.dimensions();
    #[cfg(feature = "diagnostics")]
    let source_diagnostics = SourceDiagnostics {
        raw_decode,
        development,
        rgba32f_packing: upload_diagnostics.rgba32f_packing,
        host_upload_through_device_completion: upload_diagnostics
            .host_upload_through_device_completion,
        source_format: SOURCE_FORMAT_LABEL,
        estimated_source_bytes: upload_diagnostics.estimated_bytes,
        maximum_texture_dimension_2d: renderer.maximum_texture_dimension_2d(),
    };
    #[cfg(feature = "diagnostics")]
    diagnostics.update(|state| {
        state.source_dimensions = Some(dimensions);
        state.source = Some(source_diagnostics);
        state.stage = WorkerStage::WaitingForRequest;
    })?;
    events
        .send(PreviewEvent::SourceReady {
            image_id,
            metadata: Box::new(metadata),
            dimensions,
            #[cfg(feature = "diagnostics")]
            diagnostics: source_diagnostics,
        })
        .map_err(|_| PreviewError::EventChannelDisconnected)?;

    while let Some(pending) = requests.wait_for_request()? {
        let request = pending.request;
        if !requests.is_current(request.identity())? {
            #[cfg(feature = "diagnostics")]
            diagnostics.update(|state| {
                state.worker_rejected = state.worker_rejected.saturating_add(1);
                state.stage = WorkerStage::WaitingForRequest;
            })?;
            send_rejection(
                events,
                request.identity(),
                RejectionReason::SupersededBeforeRender,
            )?;
            continue;
        }
        let identity = request.identity();
        #[cfg(feature = "diagnostics")]
        diagnostics.set_stage(WorkerStage::RenderingViewport)?;
        #[cfg(feature = "diagnostics")]
        let rendered = renderer.render_with_diagnostics(&source, request);
        #[cfg(feature = "diagnostics")]
        let (frame, render_diagnostics) = match rendered {
            Ok(result) => result,
            Err(error) => {
                if let Err(diagnostics_error) = diagnostics.set_stage(WorkerStage::Failed) {
                    eprintln!(
                        "preview diagnostics could not record render failure stage: \
                         {diagnostics_error}"
                    );
                }
                events
                    .send(PreviewEvent::Failed {
                        identity: Some(identity),
                        error: PreviewError::Render(error),
                    })
                    .map_err(|_| PreviewError::EventChannelDisconnected)?;
                return Ok(());
            }
        };
        #[cfg(not(feature = "diagnostics"))]
        let frame = match renderer.render(&source, request) {
            Ok(frame) => frame,
            Err(error) => {
                events
                    .send(PreviewEvent::Failed {
                        identity: Some(identity),
                        error: PreviewError::Render(error),
                    })
                    .map_err(|_| PreviewError::EventChannelDisconnected)?;
                return Ok(());
            }
        };
        if !requests.is_current(identity)? {
            #[cfg(feature = "diagnostics")]
            diagnostics.update(|state| {
                state.worker_rejected = state.worker_rejected.saturating_add(1);
                state.latest_render_host_wall_clock =
                    Some(render_diagnostics.host_wall_clock_through_device_completion);
                state.stage = WorkerStage::WaitingForRequest;
            })?;
            send_rejection(events, identity, RejectionReason::SupersededAfterRender)?;
            continue;
        }
        #[cfg(feature = "diagnostics")]
        diagnostics.update(|state| {
            state.latest_render_host_wall_clock =
                Some(render_diagnostics.host_wall_clock_through_device_completion);
            state.stage = WorkerStage::WaitingForRequest;
        })?;
        events
            .send(PreviewEvent::FrameReady {
                frame,
                #[cfg(feature = "diagnostics")]
                request_submitted_at: pending.submitted_at,
                #[cfg(feature = "diagnostics")]
                render_host_wall_clock: render_diagnostics
                    .host_wall_clock_through_device_completion,
            })
            .map_err(|_| PreviewError::EventChannelDisconnected)?;
    }
    #[cfg(feature = "diagnostics")]
    diagnostics.set_stage(WorkerStage::Stopped)?;
    Ok(())
}

fn send_rejection(
    events: &SyncSender<PreviewEvent>,
    identity: FrameIdentity,
    reason: RejectionReason,
) -> Result<(), PreviewError> {
    events
        .send(PreviewEvent::Rejected { identity, reason })
        .map_err(|_| PreviewError::EventChannelDisconnected)
}

fn is_newer(submitted: FrameIdentity, current: FrameIdentity) -> bool {
    submitted.image_id != current.image_id
        || submitted.revision > current.revision
        || (submitted.revision == current.revision && submitted.sequence > current.sequence)
}

#[derive(Debug)]
pub enum PreviewError {
    RawDecode(RawDecodeError),
    RawDevelop(DevelopError),
    Render(RenderError),
    WorkerSpawn(std::io::Error),
    EventChannelDisconnected,
    RequestStatePoisoned,
    #[cfg(feature = "diagnostics")]
    DiagnosticsStatePoisoned,
    AlreadyShutdown,
    NonMonotonicRequest {
        current: FrameIdentity,
        submitted: FrameIdentity,
    },
    WorkerPanicked,
}

impl fmt::Display for PreviewError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RawDecode(error) => write!(formatter, "{error}"),
            Self::RawDevelop(error) => write!(formatter, "{error}"),
            Self::Render(error) => write!(formatter, "{error}"),
            Self::WorkerSpawn(error) => {
                write!(formatter, "failed to start preview worker: {error}")
            }
            Self::EventChannelDisconnected => {
                write!(formatter, "preview worker event channel disconnected")
            }
            Self::RequestStatePoisoned => write!(formatter, "preview request state is poisoned"),
            #[cfg(feature = "diagnostics")]
            Self::DiagnosticsStatePoisoned => {
                write!(formatter, "preview diagnostics state is poisoned")
            }
            Self::AlreadyShutdown => write!(formatter, "preview service is already shut down"),
            Self::NonMonotonicRequest { current, submitted } => write!(
                formatter,
                "submitted frame {submitted} is not newer than current frame {current}"
            ),
            Self::WorkerPanicked => write!(formatter, "preview worker panicked during shutdown"),
        }
    }
}

impl std::error::Error for PreviewError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::RawDecode(error) => Some(error),
            Self::RawDevelop(error) => Some(error),
            Self::Render(error) => Some(error),
            Self::WorkerSpawn(error) => Some(error),
            _ => None,
        }
    }
}

impl From<RawDecodeError> for PreviewError {
    fn from(error: RawDecodeError) -> Self {
        Self::RawDecode(error)
    }
}

impl From<DevelopError> for PreviewError {
    fn from(error: DevelopError) -> Self {
        Self::RawDevelop(error)
    }
}

impl From<RenderError> for PreviewError {
    fn from(error: RenderError) -> Self {
        Self::Render(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image_domain::{EditParameters, EditRevision, ExposureEv, Sequence};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn request(revision: u64, sequence: u64) -> FrameRequest {
        let dimensions = Dimensions::new(64, 48).expect("dimensions");
        FrameRequest::new(
            FrameIdentity::new(
                ImageId::new(1),
                EditRevision::new(revision),
                Sequence::new(sequence),
            ),
            dimensions,
            dimensions,
            EditParameters::new(ExposureEv::new(0.0).expect("exposure")),
        )
        .expect("request")
    }

    #[test]
    fn mailbox_coalesces_rapid_edits_to_latest_request() {
        let mailbox = RequestMailbox::default();
        for revision in 1..=50 {
            mailbox
                .submit(request(revision, revision))
                .expect("monotonic request");
        }
        let latest = mailbox
            .wait_for_request()
            .expect("mailbox")
            .expect("request");
        assert_eq!(latest.request.identity().revision, EditRevision::new(50));
        assert!(
            mailbox
                .is_current(latest.request.identity())
                .expect("current")
        );
    }

    #[test]
    fn mailbox_rejects_non_monotonic_submission() {
        let mailbox = RequestMailbox::default();
        mailbox.submit(request(2, 2)).expect("first");
        assert!(matches!(
            mailbox.submit(request(1, 3)),
            Err(PreviewError::NonMonotonicRequest { .. })
        ));
        assert!(matches!(
            mailbox.submit(request(2, 2)),
            Err(PreviewError::NonMonotonicRequest { .. })
        ));
    }

    #[test]
    fn shutdown_discards_pending_work() {
        let mailbox = RequestMailbox::default();
        mailbox.submit(request(1, 1)).expect("request");
        mailbox.shutdown();
        assert!(mailbox.wait_for_request().expect("mailbox").is_none());
        assert!(matches!(
            mailbox.submit(request(2, 2)),
            Err(PreviewError::AlreadyShutdown)
        ));
    }

    #[test]
    fn shutdown_closes_a_full_event_channel_and_unblocks_worker() {
        let requests = Arc::new(RequestMailbox::default());
        let (sender, events) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || {
            for _ in 0..2 {
                if sender
                    .send(PreviewEvent::Failed {
                        identity: None,
                        error: PreviewError::AlreadyShutdown,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut service = PreviewService {
            requests,
            events: Some(events),
            worker: Some(worker),
            #[cfg(feature = "diagnostics")]
            diagnostics: Arc::new(WorkerDiagnostics::default()),
        };
        std::thread::sleep(Duration::from_millis(10));
        service.request_shutdown();
        let deadline = Instant::now() + Duration::from_secs(1);
        while !service.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(service.is_finished(), "worker remained blocked on send");
        service.shutdown().expect("shutdown");
    }

    #[cfg(feature = "diagnostics")]
    #[test]
    fn mailbox_counts_submissions_and_only_replaced_pending_work_as_coalesced() {
        let mailbox = RequestMailbox::default();
        mailbox.submit(request(1, 1)).expect("first");
        mailbox.submit(request(2, 2)).expect("second");
        let taken = mailbox
            .wait_for_request()
            .expect("mailbox")
            .expect("pending");
        mailbox.submit(request(3, 3)).expect("third");

        let diagnostics = mailbox.diagnostics().expect("diagnostics");
        assert_eq!(taken.request.identity().revision, EditRevision::new(2));
        assert_eq!(diagnostics.submitted, 3);
        assert_eq!(diagnostics.coalesced, 1);
        assert_eq!(
            diagnostics.latest_request.map(FrameRequest::identity),
            Some(request(3, 3).identity())
        );
    }

    #[cfg(feature = "diagnostics")]
    #[test]
    fn worker_diagnostics_updates_stage_and_rejection_count_deterministically() {
        let diagnostics = WorkerDiagnostics::default();
        diagnostics
            .set_stage(WorkerStage::DevelopingRaw)
            .expect("stage");
        diagnostics
            .update(|state| state.worker_rejected = state.worker_rejected.saturating_add(1))
            .expect("rejection");
        let snapshot = diagnostics.snapshot().expect("snapshot");
        assert_eq!(snapshot.stage, WorkerStage::DevelopingRaw);
        assert_eq!(snapshot.worker_rejected, 1);
        assert_eq!(snapshot.generation, 2);
    }

    #[cfg(not(feature = "diagnostics"))]
    #[test]
    fn diagnostics_collection_is_not_in_the_default_build() {
        const { assert!(!cfg!(feature = "diagnostics")) };
    }

    #[test]
    fn every_reviewed_raw_reaches_a_current_gpu_frame_off_thread() {
        require_raw_fixtures!(@three);
        let Some((device, queue)) = headless_device() else {
            eprintln!("skipping preview-service integration: no compatible adapter");
            return;
        };
        let fixtures = [
            ("pentax-k10d-iso100.pef", ImageId::new(1), "Pentax", "K10D"),
            (
                "fujifilm-x-pro2-iso500-compressed.raf",
                ImageId::new(2),
                "Fujifilm",
                "X-Pro2",
            ),
            (
                "fujifilm-gfx-50r-iso100-compressed.raf",
                ImageId::new(3),
                "Fujifilm",
                "GFX 50R",
            ),
        ];

        for (file_name, image_id, expected_make, expected_model) in fixtures {
            let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/raw")
                .join(file_name);
            let service = PreviewService::start(fixture, image_id, device.clone(), queue.clone())
                .expect("service");
            // A hang guard, not a performance check: an unoptimised decode of
            // the GFX 50R on a machine loaded by parallel builds and test
            // binaries has taken over 120 s.
            let deadline = Instant::now() + Duration::from_secs(600);
            let source_dimensions = loop {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {file_name} source"
                );
                match service.try_next_event().expect("event channel") {
                    Some(PreviewEvent::SourceReady {
                        image_id: ready_image_id,
                        metadata,
                        dimensions,
                        ..
                    }) => {
                        assert_eq!(ready_image_id, image_id);
                        assert_eq!(metadata.make, expected_make);
                        assert_eq!(metadata.model, expected_model);
                        break dimensions;
                    }
                    Some(PreviewEvent::Failed { error, .. }) => panic!("{file_name}: {error}"),
                    Some(_) | None => std::thread::sleep(Duration::from_millis(5)),
                }
            };
            let output = Dimensions::new(320, 200).expect("output");
            let requested = FrameRequest::new(
                FrameIdentity::new(image_id, EditRevision::new(1), Sequence::new(1)),
                output,
                source_dimensions,
                EditParameters::new(ExposureEv::new(0.75).expect("exposure")),
            )
            .expect("request");
            service.request(requested).expect("submit");

            loop {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {file_name} GPU frame"
                );
                match service.try_next_event().expect("event channel") {
                    Some(PreviewEvent::FrameReady { frame, .. }) => {
                        assert_eq!(frame.identity, requested.identity());
                        assert_eq!(frame.dimensions, output);
                        break;
                    }
                    Some(PreviewEvent::Failed { error, .. }) => panic!("{file_name}: {error}"),
                    Some(_) | None => std::thread::sleep(Duration::from_millis(5)),
                }
            }
            service.shutdown().expect("shutdown");
        }
    }

    fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        pollster::block_on(async {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
            descriptor.backends = wgpu::Backends::PRIMARY | wgpu::Backends::GL;
            let instance = wgpu::Instance::new(descriptor);
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    force_fallback_adapter: false,
                    compatible_surface: None,
                    apply_limit_buckets: false,
                })
                .await
                .ok()?;
            adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("preview service integration test"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::default(),
                    experimental_features: wgpu::ExperimentalFeatures::disabled(),
                    memory_hints: wgpu::MemoryHints::MemoryUsage,
                    trace: wgpu::Trace::Off,
                })
                .await
                .ok()
        })
    }
}
