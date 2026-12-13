//! The volume monitor (#227): keeps each catalog volume's state in step with
//! what is mounted, on its own thread.
//!
//! It wakes on a request (a mount, unmount, rename or wake notification
//! from the desktop, the app becoming active, a scan about to start), on a
//! 30-second poll, and on a retry timer for unresponsive volumes. Each time
//! it reads the mount table without waiting ([`crate::mounts`]), matches
//! every mounted disk and share to a catalog volume, and writes only the
//! volumes' rows: their state, mount path and identity. Photos follow by
//! derivation, so unplugging a disk writes no photo row.
//!
//! Matching a mount to a volume:
//!
//! 1. By identity: the share URL or file-system UUID, or a confirmed alias.
//! 2. Otherwise, by resemblance (the same mount path, name or share name),
//!    checked with the **content probe**: up to eight of the volume's known
//!    photos must be at their relative paths with their recorded size, and
//!    two must match their fingerprints. A volume with no identity yet (from
//!    a migrated catalog or a Lightroom import) is bound silently when the
//!    probe passes, or when it has nothing to probe and the mount path is
//!    its own. A volume bound to another identity is never taken silently:
//!    the monitor asks once ([`VolumeEvent::Question`]) and remembers the
//!    answer as an alias or a refusal.
//!
//! Only volumes that matter are ever touched (#308). Every mount is first
//! described from what the system already holds, without reading its
//! device ([`MountSource::describe`]); a mount whose description answers to
//! no catalog volume, resembles none and holds no question is left alone:
//! never identified further, probed or sampled. Descriptions and
//! identities are remembered per mount (path and file-system ID) for the
//! session.
//!
//! Every touch of a volume runs with a deadline through
//! [`crate::mounts::touch_volume`]; one that misses it makes the volume
//! *unresponsive* (*Not responding*), and nothing more is started on it
//! until that call returns or the volume is remounted, so at most one
//! thread per volume is ever stuck. The retry timer then looks again with
//! back-off, which costs no thread while the call is stuck.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use catalog_sqlite::{
    CatalogError, Library, ProbeSample, Volume, VolumeCounts, VolumeId, VolumeIdentity, VolumeKind,
    VolumeState,
};

use crate::discover::fingerprint;
use crate::mounts::{
    Mount, MountKey, MountSource, PROBE_DEADLINE, Reach, ask_system_until, forget_mount,
    identity_from_mount, identity_key, mount_of, touch_volume_until,
};
use crate::service::Notify;

/// How many known photos the content probe looks for.
pub const PROBE_SAMPLES: usize = 8;
/// How many sampled photos must match their content fingerprint (or all
/// that have one, if fewer).
pub const PROBE_FINGERPRINTS: usize = 2;
const POLL: Duration = Duration::from_secs(30);
const FIRST_RETRY: Duration = Duration::from_secs(5);
const MAX_RETRY: Duration = Duration::from_secs(60);

/// Why the monitor looks again. Network volumes are probed (a `stat` of the
/// mount point with a deadline) on a wake, when the app becomes active, on
/// a mount and before a scan; a poll only reads the mount table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefreshReason {
    Start,
    Poll,
    Mounted,
    Unmounted,
    Renamed,
    Wake,
    Active,
    Scan,
    /// A scan finished: the volumes are announced again with their new
    /// photo and missing counts.
    Scanned,
    Retry,
}

impl RefreshReason {
    const fn probes_network(self) -> bool {
        matches!(
            self,
            Self::Start | Self::Mounted | Self::Wake | Self::Active | Self::Scan | Self::Retry
        )
    }
}

/// Tunables; [`MonitorOptions::default`] is what the app uses.
#[derive(Clone, Copy, Debug)]
pub struct MonitorOptions {
    pub poll: Duration,
    pub probe_deadline: Duration,
}

impl Default for MonitorOptions {
    fn default() -> Self {
        Self {
            poll: POLL,
            probe_deadline: PROBE_DEADLINE,
        }
    }
}

/// A volume with its photo counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeStatus {
    pub volume: Volume,
    pub counts: VolumeCounts,
}

/// The content-probe question: is the volume now mounted the same as a
/// known one?
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeQuestion {
    /// The known volume.
    pub volume: VolumeId,
    /// Its name ("photo on nas").
    pub known: String,
    /// The mounted volume's name ("photo on 192.168.1.20").
    pub found: String,
    /// The mounted volume's identity, recorded as an alias or a refusal.
    pub identity: String,
    pub mount_path: PathBuf,
    pub sampled: usize,
    /// Sampled photos there with the same size (and content, where
    /// checked).
    pub matched: usize,
    /// The known volume's photos.
    pub photos: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VolumeEvent {
    /// Every volume, after any change (and once at start).
    Volumes {
        volumes: Vec<VolumeStatus>,
        /// Volumes that just came online: their folders can be scanned.
        came_online: Vec<VolumeId>,
        went_offline: Vec<VolumeId>,
    },
    Question(VolumeQuestion),
    /// The question about this volume was answered or its mount went away.
    QuestionClosed(VolumeId),
    /// A request could not be carried out.
    Failed(String),
}

/// Which catalog volume holds a path, as [`VolumeHandle::volume_for`]
/// found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    /// The path is on this mounted volume (created if the catalog did not
    /// know it).
    Volume { id: VolumeId, mount: PathBuf },
    /// The path is not on a mounted disk or share: the startup disk, or an
    /// unmounted volume.
    NotMounted,
    /// The mount is the subject of an open question; nothing may be filed
    /// under it until it is answered.
    Undecided(String),
}

enum Request {
    Refresh(RefreshReason),
    VolumeFor {
        path: PathBuf,
        reply: Sender<Result<Holder, String>>,
    },
    Identify {
        volume: VolumeId,
        accept: bool,
    },
    Rename {
        volume: VolumeId,
        label: Option<String>,
    },
    Connect {
        volume: VolumeId,
    },
    Stop,
}

/// A cloneable, `Send` handle onto the monitor, for the scan threads and
/// the desktop's notification observer.
#[derive(Clone)]
pub struct VolumeHandle {
    requests: Sender<Request>,
    source: Arc<dyn MountSource>,
}

impl VolumeHandle {
    /// Asks the monitor to look again.
    pub fn refresh(&self, reason: RefreshReason) {
        let _ = self.requests.send(Request::Refresh(reason));
    }

    /// Brings the volumes up to date (probing network volumes) and says
    /// which volume holds `path`, waiting up to `timeout`. `None` if the
    /// monitor did not answer in time or has stopped.
    pub fn volume_for(&self, path: &Path, timeout: Duration) -> Option<Result<Holder, String>> {
        let (reply, answer) = mpsc::channel();
        self.requests
            .send(Request::VolumeFor {
                path: path.to_path_buf(),
                reply,
            })
            .ok()?;
        answer.recv_timeout(timeout).ok()
    }

    /// Where the monitor reads mounts from, so a scan can check its
    /// volume's mount before and after its walk.
    pub fn source(&self) -> &Arc<dyn MountSource> {
        &self.source
    }
}

/// Owns the monitor thread; dropping it stops the thread.
pub struct VolumeMonitor {
    handle: VolumeHandle,
    events: Receiver<VolumeEvent>,
    thread: Option<JoinHandle<()>>,
    /// Set when stopping: the thread stops waiting on any volume at once
    /// and lets the catalog go.
    stopping: Arc<AtomicBool>,
}

impl VolumeMonitor {
    pub fn start(
        catalog_path: PathBuf,
        source: Arc<dyn MountSource>,
        notify: Option<Notify>,
    ) -> Self {
        Self::start_with(catalog_path, source, notify, MonitorOptions::default())
    }

    pub fn start_with(
        catalog_path: PathBuf,
        source: Arc<dyn MountSource>,
        notify: Option<Notify>,
        options: MonitorOptions,
    ) -> Self {
        let (requests, inbox) = mpsc::channel();
        let (sender, events) = mpsc::channel();
        let worker_source = Arc::clone(&source);
        let stopping = Arc::new(AtomicBool::new(false));
        let worker_stopping = Arc::clone(&stopping);
        let thread = thread::Builder::new()
            .name("volume-monitor".to_owned())
            .spawn(move || {
                let emitter = Emitter { sender, notify };
                match Library::open(&catalog_path) {
                    Ok(library) => {
                        Worker::new(library, worker_source, emitter, options, worker_stopping)
                            .run(inbox);
                    }
                    Err(error) => {
                        emitter.emit(VolumeEvent::Failed(format!("volumes: {error}")));
                    }
                }
            })
            .expect("spawn volume monitor");
        Self {
            handle: VolumeHandle { requests, source },
            events,
            thread: Some(thread),
            stopping,
        }
    }

    pub fn handle(&self) -> VolumeHandle {
        self.handle.clone()
    }

    pub fn refresh(&self, reason: RefreshReason) {
        self.handle.refresh(reason);
    }

    /// Answers the content-probe question about `volume`.
    pub fn identify(&self, volume: VolumeId, accept: bool) {
        let _ = self
            .handle
            .requests
            .send(Request::Identify { volume, accept });
    }

    /// The app's own name for a volume; `None` clears it.
    pub fn rename(&self, volume: VolumeId, label: Option<String>) {
        let _ = self.handle.requests.send(Request::Rename { volume, label });
    }

    /// Asks the system to mount a volume's share.
    pub fn connect(&self, volume: VolumeId) {
        let _ = self.handle.requests.send(Request::Connect { volume });
    }

    pub fn try_event(&self) -> Option<VolumeEvent> {
        self.events.try_recv().ok()
    }

    pub fn next_event(&self, timeout: Duration) -> Option<VolumeEvent> {
        self.events.recv_timeout(timeout).ok()
    }
}

impl VolumeMonitor {
    /// Asks the monitor to stop and hands its thread over without waiting.
    /// It writes nothing, and stops waiting on any volume at once, so it
    /// lets the catalog go promptly even with a volume stuck in the kernel
    /// (the stuck call's own thread is left to it).
    pub fn stop_threads(&mut self) -> Vec<JoinHandle<()>> {
        self.stopping.store(true, Ordering::Release);
        let _ = self.handle.requests.send(Request::Stop);
        self.thread.take().into_iter().collect()
    }
}

impl Drop for VolumeMonitor {
    fn drop(&mut self) {
        for thread in self.stop_threads() {
            let _ = thread.join();
        }
    }
}

struct Emitter {
    sender: Sender<VolumeEvent>,
    notify: Option<Notify>,
}

impl Emitter {
    fn emit(&self, event: VolumeEvent) {
        if self.sender.send(event).is_ok()
            && let Some(notify) = &self.notify
        {
            notify();
        }
    }
}

/// What the content probe found.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProbeResult {
    pub sampled: usize,
    /// Sampled photos there with the recorded size.
    pub present: usize,
    /// Of those, how many have a recorded fingerprint.
    pub fingerprinted: usize,
    /// Fingerprints checked that matched (checking stops at
    /// [`PROBE_FINGERPRINTS`]).
    pub matched: usize,
}

impl ProbeResult {
    /// At least three in four sampled photos are there with their size, and
    /// two (or every fingerprinted one, if fewer) match their content.
    pub fn passes(&self) -> bool {
        self.sampled > 0
            && self.present >= self.sampled - self.sampled / 4
            && self.matched >= self.fingerprinted.min(PROBE_FINGERPRINTS)
    }
}

/// Looks for `samples` under `mount` (no deadline: see the caller).
pub fn content_probe(mount: &Path, samples: &[ProbeSample]) -> ProbeResult {
    let mut result = ProbeResult {
        sampled: samples.len(),
        ..ProbeResult::default()
    };
    for sample in samples {
        let path = mount.join(&sample.relative_path);
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if sample.byte_size.is_some_and(|size| size != metadata.len()) {
            continue;
        }
        result.present += 1;
        if let Some(expected) = &sample.fingerprint {
            result.fingerprinted += 1;
            if result.matched < PROBE_FINGERPRINTS
                && fingerprint(&path).is_ok_and(|found| &found == expected)
            {
                result.matched += 1;
            }
        }
    }
    result
}

struct Pending {
    identity: String,
    mount_path: PathBuf,
}

struct Retry {
    due: Instant,
    backoff: Duration,
}

struct Worker {
    library: Library,
    source: Arc<dyn MountSource>,
    emitter: Emitter,
    options: MonitorOptions,
    /// Descriptions and identities by mount, so the system is asked once
    /// per mount.
    described: HashMap<MountKey, VolumeIdentity>,
    identified: HashMap<MountKey, VolumeIdentity>,
    /// The user volumes mounted at the last look: one gone since is
    /// forgotten, so a stuck call on it no longer holds back its next
    /// mount.
    seen: HashSet<MountKey>,
    stopping: Arc<AtomicBool>,
    retries: HashMap<VolumeId, Retry>,
    pending: HashMap<VolumeId, Pending>,
    /// Which volume holds each mount path, as of the last look.
    claims: HashMap<PathBuf, VolumeId>,
    announced: bool,
    /// A scan finished since the last announcement: announce the new
    /// counts even if no volume changed.
    recount: bool,
    next_poll: Instant,
}

impl Worker {
    fn new(
        library: Library,
        source: Arc<dyn MountSource>,
        emitter: Emitter,
        options: MonitorOptions,
        stopping: Arc<AtomicBool>,
    ) -> Self {
        Self {
            library,
            source,
            emitter,
            options,
            described: HashMap::new(),
            identified: HashMap::new(),
            seen: HashSet::new(),
            stopping,
            retries: HashMap::new(),
            pending: HashMap::new(),
            claims: HashMap::new(),
            announced: false,
            recount: false,
            next_poll: Instant::now(),
        }
    }

    fn run(mut self, inbox: Receiver<Request>) {
        self.refresh(RefreshReason::Start);
        loop {
            let now = Instant::now();
            let retry = self.retries.values().map(|retry| retry.due).min();
            let wake = retry.map_or(self.next_poll, |due| due.min(self.next_poll));
            let request = match inbox.recv_timeout(wake.saturating_duration_since(now)) {
                Ok(request) => request,
                Err(RecvTimeoutError::Timeout) => {
                    let reason = if retry.is_some_and(|due| due <= Instant::now()) {
                        RefreshReason::Retry
                    } else {
                        RefreshReason::Poll
                    };
                    self.refresh(reason);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            };
            match request {
                Request::Refresh(reason) => {
                    // A burst of notifications (a share mounting sends
                    // several) needs one look.
                    let mut reason = reason;
                    self.recount |= reason == RefreshReason::Scanned;
                    let mut deferred = Vec::new();
                    loop {
                        match inbox.try_recv() {
                            Ok(Request::Refresh(next)) => {
                                self.recount |= next == RefreshReason::Scanned;
                                if next.probes_network() {
                                    reason = next;
                                }
                            }
                            Ok(other) => {
                                deferred.push(other);
                                break;
                            }
                            Err(TryRecvError::Empty) => break,
                            Err(TryRecvError::Disconnected) => return,
                        }
                    }
                    self.refresh(reason);
                    for request in deferred {
                        if !self.handle(request) {
                            return;
                        }
                    }
                }
                other => {
                    if !self.handle(other) {
                        return;
                    }
                }
            }
        }
    }

    /// Returns false to stop.
    fn handle(&mut self, request: Request) -> bool {
        match request {
            Request::Refresh(reason) => self.refresh(reason),
            Request::VolumeFor { path, reply } => {
                let holder = self.volume_for(&path).map_err(|error| error.to_string());
                let _ = reply.send(holder);
            }
            Request::Identify { volume, accept } => {
                if let Err(error) = self.identify(volume, accept) {
                    self.emitter.emit(VolumeEvent::Failed(error));
                }
            }
            Request::Rename { volume, label } => {
                match self.library.rename_volume(volume, label.as_deref()) {
                    Ok(()) => self.announce(Vec::new(), Vec::new()),
                    Err(error) => self.emitter.emit(VolumeEvent::Failed(error.to_string())),
                }
            }
            Request::Connect { volume } => {
                if let Err(error) = self.connect(volume) {
                    self.emitter.emit(VolumeEvent::Failed(error));
                }
            }
            Request::Stop => return false,
        }
        true
    }

    fn refresh(&mut self, reason: RefreshReason) {
        if let Err(error) = self.reconcile(reason) {
            eprintln!("volumes: {error}");
        }
        self.next_poll = Instant::now() + self.options.poll;
    }

    fn identify(&mut self, volume: VolumeId, accept: bool) -> Result<(), String> {
        let Some(pending) = self.pending.remove(&volume) else {
            return Err(format!(
                "no question is open about volume {}",
                volume.value()
            ));
        };
        let recorded = if accept {
            self.library.add_volume_alias(volume, &pending.identity)
        } else {
            self.library.add_volume_refusal(volume, &pending.identity)
        };
        recorded.map_err(|error| error.to_string())?;
        self.emitter.emit(VolumeEvent::QuestionClosed(volume));
        self.refresh(RefreshReason::Mounted);
        Ok(())
    }

    fn connect(&mut self, volume: VolumeId) -> Result<(), String> {
        let known = self
            .library
            .volume(volume)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("no volume {}", volume.value()))?;
        let Some(url) = known.share_url.as_deref() else {
            return Err(format!(
                "{} is a disk: connect it to this Mac",
                known.display_name()
            ));
        };
        self.source
            .connect(url)
            .map_err(|error| format!("could not connect {url}: {error}"))
    }

    /// The mounted, user-visible volumes. Forgets those gone since the
    /// last look.
    fn mounts(&mut self) -> Option<Vec<Mount>> {
        let mounts: Vec<Mount> = match self.source.mounts() {
            Ok(mounts) => mounts.into_iter().filter(Mount::is_user_volume).collect(),
            Err(error) => {
                eprintln!("volumes: could not read the mount table: {error}");
                return None;
            }
        };
        let now: HashSet<MountKey> = mounts.iter().map(Mount::key).collect();
        for gone in self.seen.difference(&now) {
            forget_mount(gone);
            self.described.remove(gone);
            self.identified.remove(gone);
        }
        self.seen = now;
        Some(mounts)
    }

    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    /// Runs `work` on `mount` with `deadline` ([`touch_volume_until`]).
    fn touch<T, F>(&self, mount: &Mount, deadline: Duration, work: F) -> Option<T>
    where
        T: Send + 'static,
        F: FnOnce(&dyn MountSource) -> T + Send + 'static,
    {
        let source = Arc::clone(&self.source);
        touch_volume_until(&mount.key(), deadline, Some(&self.stopping), move || {
            work(source.as_ref())
        })
    }

    /// What the system already holds about `mount` (no device I/O).
    fn describe(&mut self, mount: &Mount) -> VolumeIdentity {
        let key = mount.key();
        if let Some(identity) = self.described.get(&key) {
            return identity.clone();
        }
        // Not behind the I/O guard: a volume stuck in I/O is still
        // recognised by its UUID, so it reads Not responding, not Offline.
        let (asked, source) = (mount.clone(), Arc::clone(&self.source));
        match ask_system_until(
            &key,
            self.options.probe_deadline,
            Some(&self.stopping),
            move || source.describe(&asked),
        ) {
            Some(identity) => {
                self.described.insert(key, identity.clone());
                identity
            }
            // Asked again next time, unless the call is stuck.
            None => identity_from_mount(mount),
        }
    }

    /// Everything known about `mount`, which matters: may touch it.
    fn identity(&mut self, mount: &Mount) -> VolumeIdentity {
        let key = mount.key();
        if let Some(identity) = self.identified.get(&key) {
            return identity.clone();
        }
        let asked = mount.clone();
        match self.touch(mount, self.options.probe_deadline, move |source| {
            source.identify(&asked)
        }) {
            Some(identity) => {
                self.identified.insert(key, identity.clone());
                identity
            }
            None => self.describe(mount),
        }
    }

    fn probe(&self, mount: &Mount) -> Reach {
        let path = mount.path.clone();
        self.touch(mount, self.options.probe_deadline, move |source| {
            source.probe(&path)
        })
        .unwrap_or(Reach::Unresponsive)
    }

    fn content_probe(&self, mount: &Mount, samples: Vec<ProbeSample>) -> ProbeResult {
        let sampled = samples.len();
        let path = mount.path.clone();
        // One deadline per sample, as each costs a stat and a fingerprint.
        let deadline = self.options.probe_deadline * (sampled.max(1) as u32);
        self.touch(mount, deadline, move |_| content_probe(&path, &samples))
            .unwrap_or(ProbeResult {
                sampled,
                ..ProbeResult::default()
            })
    }

    /// Whether a mount described as `described`, which answers to no
    /// catalog volume, could still be one: it resembles a free volume,
    /// holds an open question, or is a share whose table entry names no
    /// host (AFP) while a share volume is free. Any other mount is left
    /// alone.
    fn matters(
        &self,
        mount: &Mount,
        described: &VolumeIdentity,
        volumes: &[Volume],
        claimed: &HashMap<VolumeId, (Mount, VolumeIdentity)>,
    ) -> bool {
        let free = |volume: &&Volume| {
            volume.kind != VolumeKind::System && !claimed.contains_key(&volume.id)
        };
        self.pending
            .values()
            .any(|pending| pending.mount_path == mount.path)
            || volumes
                .iter()
                .filter(free)
                .any(|volume| resembles(volume, mount, described))
            || mount.is_network()
                && described.share_url.is_none()
                && volumes
                    .iter()
                    .filter(free)
                    .any(|volume| volume.kind == VolumeKind::Network || volume.share_url.is_some())
    }

    fn reconcile(&mut self, reason: RefreshReason) -> Result<(), CatalogError> {
        let Some(mounts) = self.mounts() else {
            return Ok(());
        };
        let volumes = self.library.volumes()?;
        let mut claimed: HashMap<VolumeId, (Mount, VolumeIdentity)> = HashMap::new();
        let mut open_questions = HashSet::new();
        for mount in &mounts {
            if self.stopping() {
                return Ok(());
            }
            let free = |volume: &&Volume, claimed: &HashMap<VolumeId, _>| {
                volume.kind != VolumeKind::System && !claimed.contains_key(&volume.id)
            };
            let described = self.describe(mount);
            if let Some(key) = identity_key(&described)
                && let Some(volume) = volumes
                    .iter()
                    .find(|volume| free(volume, &claimed) && volume.answers_to(&key))
            {
                claimed.insert(volume.id, (mount.clone(), described));
                continue;
            }
            if !self.matters(mount, &described, &volumes, &claimed) {
                continue;
            }
            let identity = self.identity(mount);
            let key = identity_key(&identity);
            if let Some(key) = &key
                && let Some(volume) = volumes
                    .iter()
                    .find(|volume| free(volume, &claimed) && volume.answers_to(key))
            {
                claimed.insert(volume.id, (mount.clone(), identity));
                continue;
            }
            if let Some((&id, _)) = self.pending.iter().find(|(_, pending)| {
                pending.mount_path == mount.path && Some(&pending.identity) == key.as_ref()
            }) {
                open_questions.insert(id);
                continue;
            }
            let mut candidates: Vec<&Volume> = volumes
                .iter()
                .filter(|volume| {
                    free(volume, &claimed)
                        && key.as_ref().is_none_or(|key| !volume.refuses(key))
                        && resembles(volume, mount, &identity)
                })
                .collect();
            candidates.sort_by_key(|volume| {
                (
                    volume.is_bound(),
                    volume.mount_path != mount.path,
                    volume.id,
                )
            });
            for candidate in candidates {
                let samples = self.library.probe_sample(candidate.id, PROBE_SAMPLES)?;
                if !candidate.is_bound() {
                    let silent = if samples.is_empty() {
                        candidate.mount_path == mount.path
                    } else {
                        self.content_probe(mount, samples).passes()
                    };
                    if silent {
                        claimed.insert(candidate.id, (mount.clone(), identity.clone()));
                        break;
                    }
                    continue;
                }
                // Without an identity of its own the answer could not be
                // remembered, and without samples there is nothing to go
                // on: a different volume.
                let Some(key) = &key else { continue };
                if samples.is_empty() {
                    continue;
                }
                let result = self.content_probe(mount, samples);
                if result.passes() {
                    let photos = self
                        .library
                        .volume_counts()?
                        .get(&candidate.id)
                        .map_or(0, |counts| counts.photos);
                    let found = Volume {
                        label: None,
                        kind: identity.kind.unwrap_or(VolumeKind::Unknown),
                        name: identity.name.clone().unwrap_or_default(),
                        share_url: identity.share_url.clone(),
                        ..candidate.clone()
                    };
                    self.pending.insert(
                        candidate.id,
                        Pending {
                            identity: key.clone(),
                            mount_path: mount.path.clone(),
                        },
                    );
                    open_questions.insert(candidate.id);
                    self.emitter.emit(VolumeEvent::Question(VolumeQuestion {
                        volume: candidate.id,
                        known: candidate.display_name(),
                        found: found.display_name(),
                        identity: key.clone(),
                        mount_path: mount.path.clone(),
                        sampled: result.sampled,
                        matched: result.present.min(result.sampled),
                        photos,
                    }));
                    break;
                }
            }
        }
        let closed: Vec<VolumeId> = self
            .pending
            .keys()
            .filter(|id| !open_questions.contains(id))
            .copied()
            .collect();
        for id in closed {
            self.pending.remove(&id);
            self.emitter.emit(VolumeEvent::QuestionClosed(id));
        }

        let mut changed = false;
        let mut came_online = Vec::new();
        let mut went_offline = Vec::new();
        self.claims.clear();
        for volume in &volumes {
            let state = match claimed.get(&volume.id) {
                Some((mount, identity)) => {
                    self.claims.insert(mount.path.clone(), volume.id);
                    changed |= self.library.set_volume_mount(volume.id, &mount.path)?;
                    if let Some(binding) = binding(volume, identity) {
                        self.library.bind_volume(volume.id, &binding)?;
                        changed = true;
                    }
                    let probe = match volume.state {
                        VolumeState::Online => {
                            mount.is_network() && reason.probes_network()
                                || volume.mount_path != mount.path
                        }
                        _ => true,
                    };
                    if probe {
                        if self.stopping() {
                            return Ok(());
                        }
                        match self.probe(mount) {
                            Reach::Reachable => VolumeState::Online,
                            Reach::NoAccess => VolumeState::NoAccess,
                            Reach::Unresponsive => VolumeState::Unresponsive,
                            // Unmounted between the table and the probe.
                            Reach::Gone => VolumeState::Offline,
                        }
                    } else {
                        volume.state
                    }
                }
                None if volume.kind == VolumeKind::System => VolumeState::Online,
                None => VolumeState::Offline,
            };
            if state == VolumeState::Unresponsive {
                let retry = self.retries.entry(volume.id).or_insert(Retry {
                    due: Instant::now(),
                    backoff: FIRST_RETRY / 2,
                });
                if retry.due <= Instant::now() {
                    retry.backoff = (retry.backoff * 2).min(MAX_RETRY);
                    retry.due = Instant::now() + retry.backoff;
                }
            } else {
                self.retries.remove(&volume.id);
            }
            if self.library.set_volume_state(volume.id, state)? {
                changed = true;
                if state == VolumeState::Online {
                    came_online.push(volume.id);
                } else if volume.state == VolumeState::Online {
                    went_offline.push(volume.id);
                }
            }
        }
        if changed || !self.announced || self.recount {
            self.announce(came_online, went_offline);
        }
        Ok(())
    }

    fn volume_for(&mut self, path: &Path) -> Result<Holder, CatalogError> {
        self.refresh(RefreshReason::Scan);
        let Some(mounts) = self.mounts() else {
            return Ok(Holder::NotMounted);
        };
        let Some(mount) = mount_of(&mounts, path) else {
            return Ok(Holder::NotMounted);
        };
        if let Some(&id) = self.claims.get(&mount.path) {
            return Ok(Holder::Volume {
                id,
                mount: mount.path.clone(),
            });
        }
        if let Some((&id, _)) = self
            .pending
            .iter()
            .find(|(_, pending)| pending.mount_path == mount.path)
        {
            let known = self
                .library
                .volume(id)?
                .map_or_else(String::new, |volume| volume.display_name());
            return Ok(Holder::Undecided(format!(
                "first answer whether {} is \"{known}\"",
                mount.path.display()
            )));
        }
        // A disk or share the catalog has not seen: it becomes a volume.
        let mount = mount.clone();
        let identity = self.identity(&mount);
        let state = match self.probe(&mount) {
            Reach::Reachable => VolumeState::Online,
            Reach::NoAccess => VolumeState::NoAccess,
            Reach::Unresponsive => VolumeState::Unresponsive,
            Reach::Gone => VolumeState::Offline,
        };
        let id = self.library.add_volume(&identity, &mount.path, state)?;
        self.claims.insert(mount.path.clone(), id);
        let came_online = if state == VolumeState::Online {
            vec![id]
        } else {
            Vec::new()
        };
        self.announce(came_online, Vec::new());
        Ok(Holder::Volume {
            id,
            mount: mount.path.clone(),
        })
    }

    fn announce(&mut self, came_online: Vec<VolumeId>, went_offline: Vec<VolumeId>) {
        let statuses = self.library.volumes().and_then(|volumes| {
            let counts = self.library.volume_counts()?;
            Ok(volumes
                .into_iter()
                .map(|volume| VolumeStatus {
                    counts: counts.get(&volume.id).copied().unwrap_or_default(),
                    volume,
                })
                .collect())
        });
        match statuses {
            Ok(volumes) => {
                self.announced = true;
                self.recount = false;
                self.emitter.emit(VolumeEvent::Volumes {
                    volumes,
                    came_online,
                    went_offline,
                });
            }
            Err(error) => eprintln!("volumes: {error}"),
        }
    }
}

/// Whether a mount looks like it could be `volume`: the same mount path,
/// the same name, or the same share name on another host.
fn resembles(volume: &Volume, mount: &Mount, identity: &VolumeIdentity) -> bool {
    let same_name = identity
        .name
        .as_deref()
        .is_some_and(|name| name.eq_ignore_ascii_case(&volume.name));
    let share =
        |url: &str| catalog_sqlite::share_host_and_name(url).map(|(_, share)| share.to_lowercase());
    let same_share = match (volume.share_url.as_deref(), identity.share_url.as_deref()) {
        (Some(known), Some(found)) => share(known).is_some() && share(known) == share(found),
        _ => false,
    };
    volume.mount_path == mount.path || same_name || same_share
}

/// What to record about a matched volume, if anything changed: its kind,
/// name and file system always; its share URL and UUID only if it has none
/// (a volume matched by an alias keeps its own).
fn binding(volume: &Volume, identity: &VolumeIdentity) -> Option<VolumeIdentity> {
    let kind = identity
        .kind
        .filter(|kind| *kind != volume.kind && *kind != VolumeKind::System);
    let name = identity.name.clone().filter(|name| *name != volume.name);
    let fs_type = identity
        .fs_type
        .clone()
        .filter(|fs_type| volume.fs_type.as_deref() != Some(fs_type));
    let volume_uuid = identity
        .volume_uuid
        .clone()
        .filter(|_| volume.volume_uuid.is_none() && volume.share_url.is_none());
    let share_url = identity
        .share_url
        .clone()
        .filter(|_| volume.share_url.is_none() && volume.volume_uuid.is_none());
    let binding = VolumeIdentity {
        kind,
        name,
        fs_type,
        volume_uuid,
        share_url,
    };
    (binding != VolumeIdentity::default()).then_some(binding)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_needs_most_samples_and_two_fingerprints() {
        let result = |sampled, present, fingerprinted, matched| ProbeResult {
            sampled,
            present,
            fingerprinted,
            matched,
        };
        assert!(result(8, 8, 8, 2).passes());
        assert!(result(8, 6, 6, 2).passes());
        assert!(!result(8, 5, 5, 2).passes());
        assert!(!result(8, 8, 8, 1).passes());
        assert!(result(3, 3, 1, 1).passes());
        assert!(result(2, 2, 0, 0).passes());
        assert!(!result(0, 0, 0, 0).passes());
    }

    #[test]
    fn bindings_keep_a_volumes_own_identity() {
        let volume = Volume {
            id: VolumeId::from_catalog(2),
            uuid: "x".to_owned(),
            kind: VolumeKind::Network,
            name: "photo".to_owned(),
            label: None,
            fs_type: Some("smbfs".to_owned()),
            volume_uuid: None,
            share_url: Some("smb://nas/photo".to_owned()),
            aliases: vec!["smb://192.168.1.20/photo".to_owned()],
            refused: Vec::new(),
            mount_path: PathBuf::from("/Volumes/photo"),
            state: VolumeState::Offline,
            last_online_unix_ms: None,
            added_unix_ms: 0,
        };
        let same = VolumeIdentity {
            kind: Some(VolumeKind::Network),
            name: Some("photo".to_owned()),
            fs_type: Some("smbfs".to_owned()),
            volume_uuid: None,
            share_url: Some("smb://192.168.1.20/photo".to_owned()),
        };
        assert_eq!(binding(&volume, &same), None);
        let unknown = Volume {
            kind: VolumeKind::Unknown,
            fs_type: None,
            share_url: None,
            aliases: Vec::new(),
            ..volume
        };
        let bound = binding(&unknown, &same).unwrap();
        assert_eq!(bound.kind, Some(VolumeKind::Network));
        assert_eq!(bound.share_url.as_deref(), Some("smb://192.168.1.20/photo"));
    }
}
