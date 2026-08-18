use std::fmt;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use image_domain::{Dimensions, FrameIdentity, FrameRequest, ImageId};
use raw_loader::{CameraMetadata, DevelopError, RawDecodeError, RawDecoder, RawDeveloper};
use viewport_renderer::{RenderError, RenderedFrame, ViewportRenderer};

pub enum PreviewEvent {
    SourceReady {
        image_id: ImageId,
        metadata: CameraMetadata,
        dimensions: Dimensions,
    },
    FrameReady(RenderedFrame),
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
    events: Receiver<PreviewEvent>,
    worker: Option<JoinHandle<()>>,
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
        let (event_sender, events) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("raw-preview-worker".into())
            .spawn(move || {
                worker_loop(path, image_id, device, queue, worker_requests, event_sender)
            })
            .map_err(PreviewError::WorkerSpawn)?;
        Ok(Self {
            requests,
            events,
            worker: Some(worker),
        })
    }

    pub fn request(&self, request: FrameRequest) -> Result<(), PreviewError> {
        self.requests.submit(request)
    }

    pub fn try_next_event(&self) -> Result<Option<PreviewEvent>, PreviewError> {
        match self.events.try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(PreviewError::EventChannelDisconnected),
        }
    }

    pub fn request_shutdown(&self) {
        self.requests.shutdown();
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
    latest: Option<FrameRequest>,
    last_submitted: Option<FrameIdentity>,
    shutdown: bool,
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
        state.latest = Some(request);
        self.ready.notify_one();
        Ok(())
    }

    fn wait_for_request(&self) -> Result<Option<FrameRequest>, PreviewError> {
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

fn worker_loop(
    path: PathBuf,
    image_id: ImageId,
    device: wgpu::Device,
    queue: wgpu::Queue,
    requests: Arc<RequestMailbox>,
    events: Sender<PreviewEvent>,
) {
    if let Err(error) = run_worker(path, image_id, device, queue, &requests, &events) {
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
    events: &Sender<PreviewEvent>,
) -> Result<(), PreviewError> {
    let camera = RawDecoder.decode(&path)?;
    if requests.is_shutdown()? {
        return Ok(());
    }
    let metadata = camera.metadata().clone();
    let working = RawDeveloper.develop_as_shot(&camera)?;
    if requests.is_shutdown()? {
        return Ok(());
    }
    let dimensions = working.dimensions();
    let renderer = ViewportRenderer::new(device, queue)?;
    let source = renderer.upload_source(&working)?;
    if requests.is_shutdown()? {
        return Ok(());
    }
    drop(working);
    events
        .send(PreviewEvent::SourceReady {
            image_id,
            metadata,
            dimensions,
        })
        .map_err(|_| PreviewError::EventChannelDisconnected)?;

    while let Some(request) = requests.wait_for_request()? {
        if !requests.is_current(request.identity())? {
            send_rejection(
                events,
                request.identity(),
                RejectionReason::SupersededBeforeRender,
            )?;
            continue;
        }
        let identity = request.identity();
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
            send_rejection(events, identity, RejectionReason::SupersededAfterRender)?;
            continue;
        }
        events
            .send(PreviewEvent::FrameReady(frame))
            .map_err(|_| PreviewError::EventChannelDisconnected)?;
    }
    Ok(())
}

fn send_rejection(
    events: &Sender<PreviewEvent>,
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
        assert_eq!(latest.identity().revision, EditRevision::new(50));
        assert!(mailbox.is_current(latest.identity()).expect("current"));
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
    fn reviewed_raw_reaches_a_current_gpu_frame_off_thread() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("skipping preview-service integration: no compatible adapter");
            return;
        };
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/raw/pentax-k10d-iso100.pef");
        let service =
            PreviewService::start(fixture, ImageId::new(1), device, queue).expect("service");
        let deadline = Instant::now() + Duration::from_secs(60);
        let source_dimensions = loop {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for RAW source"
            );
            match service.try_next_event().expect("event channel") {
                Some(PreviewEvent::SourceReady {
                    image_id,
                    dimensions,
                    ..
                }) => {
                    assert_eq!(image_id, ImageId::new(1));
                    break dimensions;
                }
                Some(PreviewEvent::Failed { error, .. }) => panic!("{error}"),
                Some(_) | None => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        let output = Dimensions::new(320, 200).expect("output");
        let requested = FrameRequest::new(
            FrameIdentity::new(ImageId::new(1), EditRevision::new(1), Sequence::new(1)),
            output,
            source_dimensions,
            EditParameters::new(ExposureEv::new(0.75).expect("exposure")),
        )
        .expect("request");
        service.request(requested).expect("submit");

        loop {
            assert!(Instant::now() < deadline, "timed out waiting for GPU frame");
            match service.try_next_event().expect("event channel") {
                Some(PreviewEvent::FrameReady(frame)) => {
                    assert_eq!(frame.identity, requested.identity());
                    assert_eq!(frame.dimensions, output);
                    break;
                }
                Some(PreviewEvent::Failed { error, .. }) => panic!("{error}"),
                Some(_) | None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        service.shutdown().expect("shutdown");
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
