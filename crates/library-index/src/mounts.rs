//! What is mounted, and how to recognise it (#227).
//!
//! The mount table is read with `getfsstat(MNT_NOWAIT)`, which returns the
//! kernel's cached entries without asking any file system, so it cannot
//! block on a share whose server has gone. Everything that does touch a
//! volume (a `stat` of its mount point, the content probe, the system's
//! resource values) runs on a short-lived thread with a deadline
//! ([`with_deadline`]), so a dead share costs a timeout, never a hang.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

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
}

impl Mount {
    /// Whether the volume is a network file system.
    pub fn is_network(&self) -> bool {
        matches!(
            self.fs_type.as_str(),
            "smbfs" | "afpfs" | "nfs" | "webdav" | "cifs" | "ftp"
        ) || !self.local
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
            Mount {
                path: PathBuf::from(text(&entry.f_mntonname)),
                source: text(&entry.f_mntfromname),
                fs_type: text(&entry.f_fstypename),
                read_only: flags & libc::MNT_RDONLY != 0,
                local: flags & libc::MNT_LOCAL != 0,
                hidden: flags & libc::MNT_DONTBROWSE != 0,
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

/// Where the monitor reads the mount table and identities from: the system
/// ([`SystemMounts`]), the desktop's richer source (adding the system's
/// volume UUIDs and remount URLs), or a fake in tests.
pub trait MountSource: Send + Sync + 'static {
    /// The mount table; must not wait on any file system.
    fn mounts(&self) -> io::Result<Vec<Mount>>;

    /// Everything known about a mounted volume. May touch the volume, so it
    /// is called with a deadline; [`identity_from_mount`] is used if it
    /// misses it.
    fn identify(&self, mount: &Mount) -> VolumeIdentity {
        identity_from_mount(mount)
    }

    /// Stats and lists a mount point. Called with a deadline.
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
        }
    }

    #[test]
    fn share_urls_are_normalised() {
        let cases = [
            ("smb://tk@NAS.local/Photo", "smb://nas.local/photo"),
            ("smb://tk@nas.local:445/photo/", "smb://nas.local/photo"),
            ("smb://nas:1445/photo", "smb://nas:1445/photo"),
            (
                "SMB://;WORKGROUP;tk@192.168.1.20/My%20Photos",
                "smb://192.168.1.20/my photos",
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
            "//tk@NAS._smb._tcp.local/photo",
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

    #[test]
    fn probes_tell_gone_from_reachable() {
        let directory = std::env::temp_dir();
        assert_eq!(probe_directory(&directory), Reach::Reachable);
        assert_eq!(
            probe_directory(&directory.join("pwl227-surely-not-here")),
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
