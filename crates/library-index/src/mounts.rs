//! What is mounted, and how to recognise it (#227).
//!
//! The mount table is read with `getfsstat(MNT_NOWAIT)`, which returns the
//! kernel's cached entries without asking any file system, so it cannot
//! block on a share whose server has gone. A mount is first *described*
//! from what the system already holds ([`MountSource::describe`]: the table
//! entry and, on macOS, DiskArbitration's description), which never reads
//! the device. Only the volumes that matter (holding catalogued folders,
//! the source or destination of an import, a folder the user picked) are
//! touched at all.
//!
//! Everything that does touch a volume (a `stat` of its mount point, the
//! content probe, the system's resource values) runs on a short-lived
//! thread with a deadline through [`touch_volume`], so a dead share costs a
//! timeout, never a hang. A call that misses its deadline marks the volume
//! *not responding* for the whole process: no further call on it is started
//! until that one returns or the volume is remounted (#308), so threads
//! never pile up on a drive stuck in the kernel. Such a thread cannot be
//! cancelled, and macOS does not let a process finish exiting while one of
//! its threads is in an uninterruptible wait; at most one per volume is
//! ever left behind.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use catalog_sqlite::{VolumeIdentity, VolumeKind};

/// How long a probe of a mounted volume may take before the volume counts
/// as unresponsive.
pub const PROBE_DEADLINE: Duration = Duration::from_secs(3);

/// One entry of the mount table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    /// Where it is mounted (`/Volumes/photo`).
    pub path: PathBuf,
    /// What is mounted there: a device (`/dev/disk4s1`) or, for a share,
    /// `//user@host/share`.
    pub source: String,
    /// The file system type (`apfs`, `smbfs`, `msdos`, ...).
    pub fs_type: String,
    /// Read-only, local, or hidden from the Finder.
    pub read_only: bool,
    pub local: bool,
    pub hidden: bool,
    /// The kernel's file-system ID for this mount (`f_fsid`); a share
    /// mounted again gets a new one.
    pub fsid: u64,
}

/// A mount as the session knows it: where, and which mounting.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MountKey {
    pub path: PathBuf,
    pub fsid: u64,
}

impl Mount {
    pub fn key(&self) -> MountKey {
        MountKey {
            path: self.path.clone(),
            fsid: self.fsid,
        }
    }

    /// Whether the volume is a network file system.
    pub fn is_network(&self) -> bool {
        matches!(
            self.fs_type.as_str(),
            "smbfs" | "afpfs" | "nfs" | "webdav" | "cifs" | "ftp"
        ) || !self.local
    }

    /// Whether the mount flags reliably report a read-only path below this mount.
    pub fn known_read_only(&self) -> bool {
        // macOS presents the writable Data volume under paths such as /Users,
        // even when the longest matching mount-table entry is the sealed root.
        self.read_only && !(cfg!(target_os = "macos") && self.path == Path::new("/"))
    }

    /// Whether this mount can hold catalogued folders of its own: a disk or
    /// share the Finder shows, not the startup disk or one of its system
    /// volumes, and not a pseudo file system.
    pub fn is_user_volume(&self) -> bool {
        let path = self.path.to_string_lossy();
        path != "/"
            && !path.starts_with("/System/Volumes/")
            && !self.hidden
            && !matches!(self.fs_type.as_str(), "devfs" | "autofs" | "nullfs")
    }
}

/// The mount table, without waiting on any file system.
#[cfg(target_os = "macos")]
pub fn mount_table() -> io::Result<Vec<Mount>> {
    use std::ffi::CStr;

    // SAFETY: a null buffer asks only for the number of entries.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if count < 0 {
        return Err(io::Error::last_os_error());
    }
    // Room for a few mounts arriving between the two calls.
    let capacity = count as usize + 8;
    // SAFETY: `statfs` is plain data; zeroes are a valid value.
    let mut buffer: Vec<libc::statfs> = vec![unsafe { std::mem::zeroed() }; capacity];
    let bytes = (capacity * std::mem::size_of::<libc::statfs>()) as libc::c_int;
    // SAFETY: the buffer holds `capacity` entries, `bytes` long.
    let filled = unsafe { libc::getfsstat(buffer.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
    if filled < 0 {
        return Err(io::Error::last_os_error());
    }
    buffer.truncate(filled as usize);
    let text = |field: &[libc::c_char]| {
        // SAFETY: the kernel NUL-terminates these fixed-size fields.
        unsafe { CStr::from_ptr(field.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    };
    Ok(buffer
        .iter()
        .map(|entry| {
            let flags = entry.f_flags as libc::c_int;
            // SAFETY: `fsid_t` is two `i32`s, its field private in libc.
            let val: [i32; 2] = unsafe { std::mem::transmute_copy(&entry.f_fsid) };
            let fsid = (u64::from(val[0] as u32) << 32) | u64::from(val[1] as u32);
            Mount {
                path: PathBuf::from(text(&entry.f_mntonname)),
                source: text(&entry.f_mntfromname),
                fs_type: text(&entry.f_fstypename),
                read_only: flags & libc::MNT_RDONLY != 0,
                local: flags & libc::MNT_LOCAL != 0,
                hidden: flags & libc::MNT_DONTBROWSE != 0,
                fsid,
            }
        })
        .collect())
}

/// Elsewhere only the root is known: every path is on the system volume.
#[cfg(not(target_os = "macos"))]
pub fn mount_table() -> io::Result<Vec<Mount>> {
    Ok(vec![Mount {
        path: PathBuf::from("/"),
        source: String::new(),
        fs_type: String::new(),
        read_only: false,
        local: true,
        hidden: false,
        fsid: 0,
    }])
}

/// The mount whose path is the longest prefix of `path` among `mounts`.
pub fn mount_of<'a>(mounts: &'a [Mount], path: &Path) -> Option<&'a Mount> {
    mounts
        .iter()
        .filter(|mount| path.starts_with(&mount.path))
        .max_by_key(|mount| mount.path.as_os_str().len())
}

/// A share's identity: `scheme://host/share` with the user name, the
/// default port and any trailing slash removed, the host in lower case and
/// the share percent-decoded. SMB share names are case-insensitive, so an
/// SMB share is lower-cased too. `None` for anything that is not a URL with
/// a host and a path.
pub fn normalize_share_url(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let scheme = if scheme == "cifs" {
        "smb".to_owned()
    } else {
        scheme
    };
    let (authority, path) = rest.split_once('/')?;
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    // An SMB authority may carry a domain: `;DOMAIN;user@host`.
    let host_port = host_port.rsplit(';').next().unwrap_or(host_port);
    let (host, port) = match host_port.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) => (host, Some(port)),
        _ => (host_port, None),
    };
    let default_port = match scheme.as_str() {
        "smb" => "445",
        "afp" => "548",
        "nfs" => "2049",
        "http" => "80",
        "https" => "443",
        _ => "",
    };
    let host = percent_decode(host)?.to_ascii_lowercase();
    let mut share = percent_decode(path.trim_matches('/'))?;
    if host.is_empty() || share.is_empty() {
        return None;
    }
    if scheme == "smb" {
        share = share.to_lowercase();
    }
    Some(
        match port.filter(|port| *port != default_port && !port.is_empty()) {
            Some(port) => format!("{scheme}://{host}:{port}/{share}"),
            None => format!("{scheme}://{host}/{share}"),
        },
    )
}

/// A share's identity from its mount-table entry, where the source says
/// enough: SMB (`//user@host/share`), NFS (`host:/path`) and WebDAV (a URL).
/// AFP's entry names no host; the system's remount URL covers it.
pub fn share_url_from_mount(mount: &Mount) -> Option<String> {
    match mount.fs_type.as_str() {
        "smbfs" | "cifs" => normalize_share_url(&format!(
            "smb:{}",
            mount.source.strip_prefix("smb:").unwrap_or(&mount.source)
        )),
        "nfs" => {
            let (host, path) = mount.source.split_once(":/")?;
            normalize_share_url(&format!("nfs://{host}/{path}"))
        }
        "webdav" => normalize_share_url(&mount.source),
        _ => None,
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = text.get(index + 1..index + 3)?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

/// What can be said about a mount from its table entry alone (no I/O).
pub fn identity_from_mount(mount: &Mount) -> VolumeIdentity {
    let share_url = share_url_from_mount(mount);
    let name = share_url
        .as_deref()
        .and_then(catalog_sqlite::share_host_and_name)
        .map(|(_, share)| share.to_owned())
        .or_else(|| {
            mount
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        });
    VolumeIdentity {
        kind: Some(if mount.path == Path::new("/") {
            VolumeKind::System
        } else if mount.is_network() {
            VolumeKind::Network
        } else {
            VolumeKind::External
        }),
        name,
        fs_type: (!mount.fs_type.is_empty()).then(|| mount.fs_type.clone()),
        volume_uuid: None,
        share_url,
    }
}

/// The identity a volume is recognised by: its share URL, else its
/// file-system UUID.
pub fn identity_key(identity: &VolumeIdentity) -> Option<String> {
    identity
        .share_url
        .clone()
        .or_else(|| identity.volume_uuid.clone())
}

/// What a probe of a path found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reach {
    /// It is there and can be listed.
    Reachable,
    /// It is not there.
    Gone,
    /// macOS refused access (Files and Folders privacy, or permissions).
    NoAccess,
    /// It did not answer within the deadline.
    Unresponsive,
}

impl Reach {
    pub fn of_error(error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Self::Gone,
            io::ErrorKind::PermissionDenied => Self::NoAccess,
            io::ErrorKind::TimedOut => Self::Unresponsive,
            // EPERM ("operation not permitted") is what the privacy
            // controls return.
            _ if error.raw_os_error() == Some(1) => Self::NoAccess,
            _ => Self::Gone,
        }
    }
}

/// Stats and opens `path` as a directory (no deadline: call through
/// [`with_deadline`]).
pub fn probe_directory(path: &Path) -> Reach {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Reach::Gone,
        Err(error) => return Reach::of_error(&error),
    }
    match std::fs::read_dir(path) {
        Ok(_) => Reach::Reachable,
        Err(error) => Reach::of_error(&error),
    }
}

/// Runs `work` on its own thread and waits up to `deadline` for it. A
/// thread that misses the deadline is left to finish (or stay stuck in the
/// kernel) on its own; its result is dropped.
pub fn with_deadline<T, F>(deadline: Duration, work: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (sender, receiver) = mpsc::sync_channel(1);
    let spawned = thread::Builder::new()
        .name("volume-probe".to_owned())
        .spawn(move || {
            let _ = sender.send(work());
        });
    if spawned.is_err() {
        return None;
    }
    receiver.recv_timeout(deadline).ok()
}

/// A call on a mount, for the whole process: [`touch_volume`].
struct Touching {
    /// Set by the call's thread when the call returns.
    done: Arc<AtomicBool>,
    /// From then on, if it has not returned, the volume is not responding.
    stuck_at: Instant,
}

/// Which kind of call: one that may do I/O to the volume, or one that only
/// asks the system about it (DiskArbitration). The two never wait for
/// each other, so a volume stuck in I/O can still be described.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Guard {
    Io,
    System,
}

fn touching() -> std::sync::MutexGuard<'static, HashMap<(Guard, MountKey), Touching>> {
    static TOUCHING: OnceLock<Mutex<HashMap<(Guard, MountKey), Touching>>> = OnceLock::new();
    TOUCHING
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How long a call on a volume may run (or its own deadline, if longer)
/// before the volume counts as not responding to everyone else. A caller
/// with a shorter deadline only gives up waiting for itself, so a quick
/// check of a slow but working share does not mark it.
#[cfg(not(test))]
const NOT_RESPONDING_AFTER: Duration = PROBE_DEADLINE;
#[cfg(test)]
const NOT_RESPONDING_AFTER: Duration = Duration::from_millis(200);

/// How often a wait that can be stopped looks at its stop flag.
const STOP_SLICE: Duration = Duration::from_millis(10);

/// Runs `work`, which touches the volume mounted as `mount`, on its own
/// thread and waits up to `deadline` for it (#308). `None` if it missed the
/// deadline. One call runs on a mount at a time: a caller finding another
/// call under way waits for it (within its own deadline), and one finding
/// a call that has run past its time ([`volume_not_responding`]) gets
/// `None` at once with nothing started, so at most one thread per volume
/// is ever stuck. Once the stuck call returns, or [`forget_mount`] says the
/// volume was unmounted, calls start again.
pub fn touch_volume<T, F>(mount: &MountKey, deadline: Duration, work: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    touch_volume_until(mount, deadline, None, work)
}

/// [`touch_volume`], giving up at once (with `None`) when `stop` is set,
/// so a thread waiting on a volume can still be stopped promptly.
pub fn touch_volume_until<T, F>(
    mount: &MountKey,
    deadline: Duration,
    stop: Option<&AtomicBool>,
    work: F,
) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    guarded(Guard::Io, mount, deadline, stop, work)
}

/// Asks the system (not the volume) about `mount`: DiskArbitration's
/// description, which never waits on the device. Guarded like
/// [`touch_volume_until`] (one call per mount at a time, none started
/// while one is stuck), but apart from it: I/O stuck on the volume does
/// not stop the volume being described, and a stuck description never
/// makes the volume [`volume_not_responding`].
pub fn ask_system_until<T, F>(
    mount: &MountKey,
    deadline: Duration,
    stop: Option<&AtomicBool>,
    work: F,
) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    guarded(Guard::System, mount, deadline, stop, work)
}

fn guarded<T, F>(
    guard: Guard,
    mount: &MountKey,
    deadline: Duration,
    stop: Option<&AtomicBool>,
    work: F,
) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let key = (guard, mount.clone());
    let until = Instant::now() + deadline;
    let stopped = || stop.is_some_and(|stop| stop.load(Ordering::Acquire));
    let done = Arc::new(AtomicBool::new(false));
    loop {
        let mut calls = touching();
        match calls.get(&key) {
            Some(call) if !call.done.load(Ordering::Acquire) => {
                let (other, stuck_at) = (Arc::clone(&call.done), call.stuck_at);
                drop(calls);
                while !other.load(Ordering::Acquire) {
                    let now = Instant::now();
                    if stopped() || now >= until || now >= stuck_at {
                        return None;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
            }
            _ => {
                calls.insert(
                    key.clone(),
                    Touching {
                        done: Arc::clone(&done),
                        stuck_at: Instant::now() + deadline.max(NOT_RESPONDING_AFTER),
                    },
                );
                break;
            }
        }
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    let finished = Arc::clone(&done);
    let spawned = thread::Builder::new()
        .name("volume-probe".to_owned())
        .spawn(move || {
            let result = work();
            finished.store(true, Ordering::Release);
            let _ = sender.send(result);
        });
    let forget_ours = || {
        let mut calls = touching();
        if calls
            .get(&key)
            .is_some_and(|call| Arc::ptr_eq(&call.done, &done))
        {
            calls.remove(&key);
        }
    };
    if spawned.is_err() {
        forget_ours();
        return None;
    }
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let wait = if stop.is_some() {
            left.min(STOP_SLICE)
        } else {
            left
        };
        match receiver.recv_timeout(wait) {
            Ok(result) => {
                forget_ours();
                return Some(result);
            }
            Err(mpsc::RecvTimeoutError::Timeout) if !stopped() && Instant::now() < until => {}
            // Left running: it stays on record until it returns.
            Err(_) => return None,
        }
    }
}

/// Whether a call on `mount` has run past its time and not returned: the
/// volume is not responding, and [`touch_volume`] starts nothing on it.
pub fn volume_not_responding(mount: &MountKey) -> bool {
    touching()
        .get(&(Guard::Io, mount.clone()))
        .is_some_and(|call| !call.done.load(Ordering::Acquire) && Instant::now() >= call.stuck_at)
}

/// The volume was unmounted: a stuck call on it no longer stops calls on
/// what is mounted there next.
pub fn forget_mount(mount: &MountKey) {
    let mut calls = touching();
    calls.remove(&(Guard::Io, mount.clone()));
    calls.remove(&(Guard::System, mount.clone()));
}

/// [`touch_volume`] for the mount holding `path` among `mounts`; a path on none of
/// them gets a plain [`with_deadline`].
pub fn touch_path<T, F>(mounts: &[Mount], path: &Path, deadline: Duration, work: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    match mount_of(mounts, path) {
        Some(mount) => touch_volume(&mount.key(), deadline, work),
        None => with_deadline(deadline, work),
    }
}

/// Where the monitor reads the mount table and identities from: the system
/// ([`SystemMounts`]), the desktop's richer source (adding the volume UUIDs
/// and names the system already holds, and remount URLs), or a fake in
/// tests.
pub trait MountSource: Send + Sync + 'static {
    /// The mount table; must not wait on any file system.
    fn mounts(&self) -> io::Result<Vec<Mount>>;

    /// What can be said about a mount without reading its device: the
    /// table entry and what the system already holds about the disk (its
    /// file-system UUID and name). Called once per mount for every user
    /// volume, with a deadline; [`identity_from_mount`] is used if it
    /// misses it.
    fn describe(&self, mount: &Mount) -> VolumeIdentity {
        identity_from_mount(mount)
    }

    /// Everything known about a mounted volume. May touch the volume (a
    /// share's remount URL), so it is only asked about volumes that matter:
    /// ones that may hold catalogued folders, or a path the app was given.
    /// Called with a deadline; [`Self::describe`] is used if it misses it.
    fn identify(&self, mount: &Mount) -> VolumeIdentity {
        self.describe(mount)
    }

    /// Whether the mount is a memory card (removable media, or a card in
    /// an SD slot), from what the system already holds: never by reading
    /// the volume, so opening Import touches no disk (#308). Called with a
    /// deadline.
    fn memory_card(&self, mount: &Mount) -> bool {
        let _ = mount;
        false
    }

    /// Whether `path`, on a mounted volume, is a folder. Reads the volume:
    /// called with a deadline, through the volume guard ([`touch_path`]).
    fn is_folder(&self, path: &Path) -> bool {
        path.is_dir()
    }

    /// Stats and lists a mount point. Called with a deadline, and only for
    /// volumes that matter.
    fn probe(&self, path: &Path) -> Reach {
        probe_directory(path)
    }

    /// Asks the system to mount a share (Connect). Returns at once.
    fn connect(&self, url: &str) -> io::Result<()> {
        let _ = url;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "connecting shares is not supported here",
        ))
    }
}

/// The mount table as the kernel reports it, with identities from the
/// table alone.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemMounts;

impl MountSource for SystemMounts {
    fn mounts(&self) -> io::Result<Vec<Mount>> {
        mount_table()
    }

    fn connect(&self, url: &str) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("/usr/bin/open")
                .arg(url)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map(drop)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = url;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "connecting shares is not supported here",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mount(path: &str, source: &str, fs_type: &str) -> Mount {
        Mount {
            path: PathBuf::from(path),
            source: source.to_owned(),
            fs_type: fs_type.to_owned(),
            read_only: false,
            local: fs_type != "smbfs",
            hidden: false,
            fsid: 0,
        }
    }

    #[test]
    fn share_urls_are_normalised() {
        let cases = [
            ("smb://user@NAS.example/Photo", "smb://nas.example/photo"),
            (
                "smb://user@nas.example:445/photo/",
                "smb://nas.example/photo",
            ),
            ("smb://nas:1445/photo", "smb://nas:1445/photo"),
            (
                "SMB://;WORKGROUP;user@192.0.2.20/My%20Photos",
                "smb://192.0.2.20/my photos",
            ),
            ("afp://nas.local/Photo", "afp://nas.local/Photo"),
            ("cifs://nas/photo", "smb://nas/photo"),
        ];
        for (given, expected) in cases {
            assert_eq!(
                normalize_share_url(given).as_deref(),
                Some(expected),
                "{given}"
            );
        }
        assert_eq!(normalize_share_url("smb://nas/"), None);
        assert_eq!(normalize_share_url("/Volumes/photo"), None);
        assert_eq!(normalize_share_url("smb://nas/bad%zz"), None);
    }

    #[test]
    fn mount_table_entries_give_share_identities() {
        let share = mount(
            "/Volumes/photo-1",
            "//user@NAS._smb._tcp.local/photo",
            "smbfs",
        );
        assert_eq!(
            share_url_from_mount(&share).as_deref(),
            Some("smb://nas._smb._tcp.local/photo")
        );
        let identity = identity_from_mount(&share);
        assert_eq!(identity.kind, Some(VolumeKind::Network));
        assert_eq!(identity.name.as_deref(), Some("photo"));
        assert_eq!(identity_key(&identity), identity.share_url);

        let nfs = mount("/Volumes/data", "Server:/export/Photos", "nfs");
        assert_eq!(
            share_url_from_mount(&nfs).as_deref(),
            Some("nfs://server/export/Photos")
        );

        let disk = mount("/Volumes/Card", "/dev/disk4s1", "msdos");
        let identity = identity_from_mount(&disk);
        assert_eq!(identity.kind, Some(VolumeKind::External));
        assert_eq!(identity.name.as_deref(), Some("Card"));
        assert_eq!(identity_key(&identity), None);
    }

    #[test]
    fn user_volumes_exclude_the_system_and_pseudo_file_systems() {
        assert!(!mount("/", "/dev/disk3s1s1", "apfs").is_user_volume());
        assert!(!mount("/System/Volumes/Data", "/dev/disk3s5", "apfs").is_user_volume());
        assert!(!mount("/dev", "devfs", "devfs").is_user_volume());
        assert!(mount("/Volumes/photo", "//nas/photo", "smbfs").is_user_volume());
        let mut hidden = mount("/Volumes/Recovery", "/dev/disk1s3", "apfs");
        hidden.hidden = true;
        assert!(!hidden.is_user_volume());
    }

    #[test]
    fn the_longest_mount_holds_a_path() {
        let mounts = vec![
            mount("/", "/dev/disk3s1s1", "apfs"),
            mount("/Volumes/photo", "//nas/photo", "smbfs"),
            mount("/Volumes/photo-1", "//nas/other", "smbfs"),
        ];
        let found = mount_of(&mounts, Path::new("/Volumes/photo-1/2024")).unwrap();
        assert_eq!(found.path, Path::new("/Volumes/photo-1"));
        let found = mount_of(&mounts, Path::new("/Users/someone")).unwrap();
        assert_eq!(found.path, Path::new("/"));
    }

    #[test]
    fn deadlines_give_up_on_slow_work() {
        assert_eq!(with_deadline(Duration::from_secs(5), || 7), Some(7));
        let slow = with_deadline(Duration::from_millis(20), || {
            thread::sleep(Duration::from_millis(500));
            7
        });
        assert_eq!(slow, None);
    }

    fn key(name: &str) -> MountKey {
        MountKey {
            path: PathBuf::from(format!(
                "/Volumes/lysarkiv308-{name}-{}",
                std::process::id()
            )),
            fsid: 7,
        }
    }

    /// Waits until `mount` counts as not responding.
    fn until_not_responding(mount: &MountKey) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !volume_not_responding(mount) {
            assert!(Instant::now() < deadline, "never judged stuck");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_stuck_volume_gets_no_second_thread_until_its_call_returns() {
        let stuck = key("stuck");
        let (release, held) = mpsc::channel::<()>();
        let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = Arc::clone(&started);
        let first = touch_volume(&stuck, Duration::from_millis(20), move || {
            count.fetch_add(1, Ordering::SeqCst);
            let _ = held.recv();
            1
        });
        assert_eq!(first, None);
        until_not_responding(&stuck);
        for _ in 0..5 {
            let count = Arc::clone(&started);
            let asked = Instant::now();
            let again = touch_volume(&stuck, Duration::from_secs(5), move || {
                count.fetch_add(1, Ordering::SeqCst);
                2
            });
            assert_eq!(again, None);
            assert!(asked.elapsed() < Duration::from_secs(1), "not waited for");
        }
        assert_eq!(started.load(Ordering::SeqCst), 1, "one thread, ever");
        // Another volume is not affected.
        assert_eq!(
            touch_volume(&key("other"), Duration::from_secs(5), || 3),
            Some(3)
        );

        // The stuck call returns: the volume may be asked again.
        drop(release);
        let deadline = Instant::now() + Duration::from_secs(5);
        while volume_not_responding(&stuck) {
            assert!(Instant::now() < deadline, "the stuck call never returned");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(touch_volume(&stuck, Duration::from_secs(5), || 4), Some(4));
    }

    #[test]
    fn a_quick_check_waits_for_the_call_under_way_and_marks_nothing() {
        let slow = key("slow");
        let (release, held) = mpsc::channel::<()>();
        let owner = {
            let slow = slow.clone();
            thread::spawn(move || {
                touch_volume(&slow, Duration::from_secs(5), move || held.recv().is_ok())
            })
        };
        thread::sleep(Duration::from_millis(20));
        // A short check gives up for itself; the call is not judged stuck
        // before its own deadline.
        assert_eq!(
            touch_volume(&slow, Duration::from_millis(20), || false),
            None
        );
        assert!(!volume_not_responding(&slow));
        release.send(()).unwrap();
        assert_eq!(owner.join().unwrap(), Some(true));
        assert_eq!(touch_volume(&slow, Duration::from_secs(5), || 5), Some(5));
    }

    #[test]
    fn a_volume_stuck_in_io_can_still_be_described() {
        let stuck = key("described");
        let (_release, held) = mpsc::channel::<()>();
        assert_eq!(
            touch_volume(&stuck, Duration::from_millis(20), move || held
                .recv()
                .is_ok()),
            None
        );
        until_not_responding(&stuck);
        assert_eq!(
            ask_system_until(&stuck, Duration::from_secs(5), None, || "uuid"),
            Some("uuid")
        );
        // And a stuck description does not make it not responding.
        let other = key("slow-description");
        let (_release, held) = mpsc::channel::<()>();
        assert_eq!(
            ask_system_until(&other, Duration::from_millis(20), None, move || held
                .recv()
                .is_ok()),
            None
        );
        thread::sleep(NOT_RESPONDING_AFTER + Duration::from_millis(50));
        assert!(!volume_not_responding(&other));
        assert_eq!(touch_volume(&other, Duration::from_secs(5), || 1), Some(1));
        assert_eq!(
            ask_system_until(&other, Duration::from_secs(5), None, || 2),
            None,
            "no second description while one is stuck"
        );
    }

    #[test]
    fn a_remounted_volume_is_asked_again() {
        let stuck = key("remounted");
        let (_release, held) = mpsc::channel::<()>();
        assert_eq!(
            touch_volume(&stuck, Duration::from_millis(20), move || held
                .recv()
                .is_ok()),
            None
        );
        assert_eq!(touch_volume(&stuck, Duration::from_secs(5), || true), None);
        forget_mount(&stuck);
        assert!(!volume_not_responding(&stuck));
        assert_eq!(
            touch_volume(&stuck, Duration::from_secs(5), || true),
            Some(true)
        );
    }

    #[test]
    fn a_stop_ends_the_wait_at_once() {
        let stuck = key("stopped");
        let stop = AtomicBool::new(true);
        let (_release, held) = mpsc::channel::<()>();
        let asked = Instant::now();
        let answer = touch_volume_until(&stuck, Duration::from_secs(30), Some(&stop), move || {
            held.recv().is_ok()
        });
        assert_eq!(answer, None);
        assert!(asked.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn probes_tell_gone_from_reachable() {
        let directory = std::env::temp_dir();
        assert_eq!(probe_directory(&directory), Reach::Reachable);
        assert_eq!(
            probe_directory(&directory.join("lysarkiv227-surely-not-here")),
            Reach::Gone
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_mount_table_has_the_root() {
        let mounts = mount_table().unwrap();
        assert!(mounts.iter().any(|mount| mount.path == Path::new("/")));
    }
}
