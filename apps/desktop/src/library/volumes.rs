//! The Library's side of the volume monitor (#227): the system's mounts as
//! the desktop sees them (with the file-system UUIDs and remount URLs only
//! `NSURL` reports), the `NSWorkspace` notifications that make the monitor
//! look again at once, and what `ui.inspect` reports about volumes.
//!
//! Nothing here touches a file system on the UI thread: the observer only
//! sends a refresh request; identities are read on the monitor's thread.

use std::io;
use std::path::Path;

use catalog_sqlite::{VolumeIdentity, VolumeKind};
use library_index::{
    Mount, MountSource, Reach, SystemMounts, VolumeHandle, VolumeStatus, identity_from_mount,
    normalize_share_url, probe_directory,
};
use serde_json::{Value, json};

/// The mount table from the kernel, identities from `NSURL` where it says
/// more than the table.
#[derive(Clone, Copy, Debug, Default)]
pub struct DesktopMounts;

impl MountSource for DesktopMounts {
    fn mounts(&self) -> io::Result<Vec<Mount>> {
        SystemMounts.mounts()
    }

    fn identify(&self, mount: &Mount) -> VolumeIdentity {
        let mut identity = identity_from_mount(mount);
        platform::enrich(mount, &mut identity);
        identity
    }

    fn probe(&self, path: &Path) -> Reach {
        probe_directory(path)
    }

    fn connect(&self, url: &str) -> io::Result<()> {
        SystemMounts.connect(url)
    }
}

/// Whether the volume at `path` is removable media (a memory card in a
/// reader, a camera), as `NSURL`'s IsRemovable says. An ejectable disk
/// (USB or Thunderbolt, a disk image) is not, unless its medium is.
/// Reads the volume: call it off the UI thread, with a deadline.
pub fn removable_media(path: &Path) -> bool {
    platform::removable_media(path)
}

/// Unmounts and ejects the volume mounted at `path` (Eject after import,
/// #305), as the Finder's Eject does. Blocks until the system answers:
/// call it off the UI thread. Never touches the files on it.
pub fn eject(path: &Path) -> Result<(), String> {
    platform::eject(path)
}

/// Fills in what the mount table cannot say: the file-system UUID, the
/// system's name for the volume, internal or external, and a share's
/// remount URL (AFP's table entry names no host).
fn apply_resources(mount: &Mount, identity: &mut VolumeIdentity, resources: Resources) {
    if let Some(uuid) = resources.uuid.filter(|uuid| !uuid.is_empty()) {
        identity.volume_uuid = Some(uuid);
    }
    if identity.share_url.is_none() {
        identity.share_url = resources
            .remount_url
            .as_deref()
            .and_then(normalize_share_url);
    }
    if identity.share_url.is_none()
        && let Some(name) = resources.name.filter(|name| !name.is_empty())
    {
        identity.name = Some(name);
    }
    let network = mount.is_network() || identity.share_url.is_some();
    identity.kind = Some(if mount.path == Path::new("/") {
        VolumeKind::System
    } else if network {
        VolumeKind::Network
    } else if resources.internal == Some(true) && resources.removable != Some(true) {
        VolumeKind::Internal
    } else {
        VolumeKind::External
    });
}

/// The `NSURL` resource values of a volume's root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Resources {
    uuid: Option<String>,
    name: Option<String>,
    internal: Option<bool>,
    removable: Option<bool>,
    remount_url: Option<String>,
}

#[cfg(target_os = "macos")]
mod platform {
    use std::cell::RefCell;

    use catalog_sqlite::VolumeIdentity;
    use library_index::{Mount, RefreshReason, VolumeHandle};
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{AnyThread, DefinedClass, define_class, msg_send, sel};
    use objc2_app_kit::{
        NSApplicationDidBecomeActiveNotification, NSWorkspace, NSWorkspaceDidMountNotification,
        NSWorkspaceDidRenameVolumeNotification, NSWorkspaceDidUnmountNotification,
        NSWorkspaceDidWakeNotification, NSWorkspaceWillUnmountNotification,
    };
    use objc2_foundation::{
        NSArray, NSNotification, NSNotificationCenter, NSNumber, NSString, NSURL,
        NSURLVolumeIsInternalKey, NSURLVolumeIsRemovableKey, NSURLVolumeLocalizedNameKey,
        NSURLVolumeURLForRemountingKey, NSURLVolumeUUIDStringKey,
    };

    use super::{Resources, apply_resources};

    /// Called on the monitor's identify thread, with a deadline around it.
    pub fn enrich(mount: &Mount, identity: &mut VolumeIdentity) {
        let Some(path) = mount.path.to_str() else {
            return;
        };
        let resources = autoreleasepool(|_| read_resources(path));
        if let Some(resources) = resources {
            apply_resources(mount, identity, resources);
        }
    }

    pub fn eject(path: &std::path::Path) -> Result<(), String> {
        let text = path
            .to_str()
            .ok_or_else(|| format!("{} is not a UTF-8 path", path.display()))?;
        autoreleasepool(|_| {
            let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(text), true);
            NSWorkspace::sharedWorkspace()
                .unmountAndEjectDeviceAtURL_error(&url)
                .map_err(|error| error.localizedDescription().to_string())
        })
    }

    pub fn removable_media(path: &std::path::Path) -> bool {
        let Some(path) = path.to_str() else {
            return false;
        };
        autoreleasepool(|_| {
            let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path), true);
            // SAFETY: the keys are AppKit's own constants.
            let keys = unsafe { [NSURLVolumeIsRemovableKey] };
            let Ok(values) = url.resourceValuesForKeys_error(&NSArray::from_slice(&keys)) else {
                return false;
            };
            keys.iter().any(|key| {
                values
                    .objectForKey(key)
                    .and_then(|value| value.downcast::<NSNumber>().ok())
                    .is_some_and(|value| value.boolValue())
            })
        })
    }

    fn read_resources(path: &str) -> Option<Resources> {
        let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path), true);
        // SAFETY: the keys are AppKit's own constants.
        let keys = unsafe {
            [
                NSURLVolumeUUIDStringKey,
                NSURLVolumeLocalizedNameKey,
                NSURLVolumeIsInternalKey,
                NSURLVolumeIsRemovableKey,
                NSURLVolumeURLForRemountingKey,
            ]
        };
        let values = url
            .resourceValuesForKeys_error(&NSArray::from_slice(&keys))
            .ok()?;
        let string = |key| {
            values
                .objectForKey(key)
                .and_then(|value| value.downcast::<NSString>().ok())
                .map(|value| value.to_string())
        };
        let boolean = |key| {
            values
                .objectForKey(key)
                .and_then(|value| value.downcast::<NSNumber>().ok())
                .map(|value| value.boolValue())
        };
        let remount_url = values
            .objectForKey(keys[4])
            .and_then(|value| value.downcast::<NSURL>().ok())
            .and_then(|url| url.absoluteString())
            .map(|url| url.to_string());
        Some(Resources {
            uuid: string(keys[0]),
            name: string(keys[1]),
            internal: boolean(keys[2]),
            removable: boolean(keys[3]),
            remount_url,
        })
    }

    pub struct ObserverIvars {
        handle: VolumeHandle,
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements and the class
        // implements no Drop.
        #[unsafe(super(NSObject))]
        #[name = "PWLVolumeObserver"]
        #[ivars = ObserverIvars]
        struct VolumeObserver;

        impl VolumeObserver {
            #[unsafe(method(mounted:))]
            fn mounted(&self, _notification: &NSNotification) {
                self.ivars().handle.refresh(RefreshReason::Mounted);
            }

            #[unsafe(method(unmounted:))]
            fn unmounted(&self, _notification: &NSNotification) {
                self.ivars().handle.refresh(RefreshReason::Unmounted);
            }

            #[unsafe(method(renamed:))]
            fn renamed(&self, _notification: &NSNotification) {
                self.ivars().handle.refresh(RefreshReason::Renamed);
            }

            #[unsafe(method(woke:))]
            fn woke(&self, _notification: &NSNotification) {
                self.ivars().handle.refresh(RefreshReason::Wake);
            }

            #[unsafe(method(activated:))]
            fn activated(&self, _notification: &NSNotification) {
                self.ivars().handle.refresh(RefreshReason::Active);
            }
        }
    );

    /// The registered observer; removed from both centres when dropped.
    pub struct Observer {
        observer: Retained<VolumeObserver>,
        workspace: Retained<NSNotificationCenter>,
        default: Retained<NSNotificationCenter>,
        // Not Send: the centres are the main thread's.
        _main: RefCell<()>,
    }

    impl Observer {
        pub fn install(handle: VolumeHandle) -> Self {
            let observer = VolumeObserver::alloc().set_ivars(ObserverIvars { handle });
            // SAFETY: NSObject's init on a freshly allocated instance.
            let observer: Retained<VolumeObserver> = unsafe { msg_send![super(observer), init] };
            let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
            let default = NSNotificationCenter::defaultCenter();
            let target: &AnyObject = &observer;
            // SAFETY: each selector is a method above taking one
            // NSNotification; the observer is removed before it is freed.
            unsafe {
                for (selector, name) in [
                    (sel!(mounted:), NSWorkspaceDidMountNotification),
                    (sel!(unmounted:), NSWorkspaceDidUnmountNotification),
                    (sel!(unmounted:), NSWorkspaceWillUnmountNotification),
                    (sel!(renamed:), NSWorkspaceDidRenameVolumeNotification),
                    (sel!(woke:), NSWorkspaceDidWakeNotification),
                ] {
                    workspace.addObserver_selector_name_object(target, selector, Some(name), None);
                }
                default.addObserver_selector_name_object(
                    target,
                    sel!(activated:),
                    Some(NSApplicationDidBecomeActiveNotification),
                    None,
                );
            }
            Self {
                observer,
                workspace,
                default,
                _main: RefCell::new(()),
            }
        }
    }

    impl Drop for Observer {
        fn drop(&mut self) {
            let target: &AnyObject = &self.observer;
            // SAFETY: removes the registrations made in `install`.
            unsafe {
                self.workspace.removeObserver(target);
                self.default.removeObserver(target);
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use catalog_sqlite::VolumeIdentity;
    use library_index::{Mount, VolumeHandle};

    pub fn enrich(_mount: &Mount, _identity: &mut VolumeIdentity) {}

    pub fn removable_media(_path: &std::path::Path) -> bool {
        false
    }

    pub fn eject(_path: &std::path::Path) -> Result<(), String> {
        Err("ejecting is only available on macOS".to_owned())
    }

    /// The poll alone notices mounts here.
    pub struct Observer;

    impl Observer {
        pub fn install(_handle: VolumeHandle) -> Self {
            Self
        }
    }
}

pub use platform::Observer;

/// Makes the monitor look again whenever a volume is mounted, unmounted or
/// renamed, the Mac wakes, or the app becomes active.
pub fn observe(handle: VolumeHandle) -> Observer {
    Observer::install(handle)
}

/// `ui.inspect`'s `library.volumes`.
pub fn report(volumes: &[VolumeStatus]) -> Value {
    volumes
        .iter()
        .map(|status| {
            let volume = &status.volume;
            json!({
                "id": volume.id.value(),
                "name": volume.display_name(),
                "label": volume.label,
                "kind": volume.kind.as_str(),
                "state": volume.state.as_str(),
                "mount_path": volume.mount_path.display().to_string(),
                "share_url": volume.share_url,
                "volume_uuid": volume.volume_uuid,
                "aliases": volume.aliases,
                "photos": status.counts.photos,
                "missing": status.counts.missing,
                "last_online_ms": volume.last_online_unix_ms,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn mount(path: &str, source: &str, fs_type: &str, local: bool) -> Mount {
        Mount {
            path: PathBuf::from(path),
            source: source.to_owned(),
            fs_type: fs_type.to_owned(),
            read_only: false,
            local,
            hidden: false,
        }
    }

    #[test]
    fn a_disk_takes_its_uuid_and_the_systems_name() {
        let disk = mount("/Volumes/Card", "/dev/disk4s1", "msdos", true);
        let mut identity = identity_from_mount(&disk);
        apply_resources(
            &disk,
            &mut identity,
            Resources {
                uuid: Some("0E2F-1A2B".to_owned()),
                name: Some("Card".to_owned()),
                internal: Some(false),
                removable: Some(true),
                remount_url: None,
            },
        );
        assert_eq!(identity.volume_uuid.as_deref(), Some("0E2F-1A2B"));
        assert_eq!(identity.name.as_deref(), Some("Card"));
        assert_eq!(identity.kind, Some(VolumeKind::External));
    }

    #[test]
    fn an_internal_disk_is_internal_and_the_startup_disk_is_the_system() {
        let data = mount("/Volumes/Data", "/dev/disk3s5", "apfs", true);
        let mut identity = identity_from_mount(&data);
        let internal = Resources {
            internal: Some(true),
            removable: Some(false),
            ..Resources::default()
        };
        apply_resources(&data, &mut identity, internal.clone());
        assert_eq!(identity.kind, Some(VolumeKind::Internal));
        let root = mount("/", "/dev/disk3s1s1", "apfs", true);
        let mut identity = identity_from_mount(&root);
        apply_resources(&root, &mut identity, internal);
        assert_eq!(identity.kind, Some(VolumeKind::System));
    }

    #[test]
    fn an_afp_share_takes_its_remount_url() {
        let share = mount("/Volumes/photo", "photo", "afpfs", false);
        let mut identity = identity_from_mount(&share);
        apply_resources(
            &share,
            &mut identity,
            Resources {
                remount_url: Some("afp://thomas@NAS.local/photo".to_owned()),
                ..Resources::default()
            },
        );
        assert_eq!(identity.share_url.as_deref(), Some("afp://nas.local/photo"));
        assert_eq!(identity.kind, Some(VolumeKind::Network));
    }

    #[test]
    fn an_smb_share_keeps_the_url_from_its_mount_entry() {
        let share = mount("/Volumes/photo-1", "//thomas@nas/photo", "smbfs", false);
        let mut identity = identity_from_mount(&share);
        apply_resources(
            &share,
            &mut identity,
            Resources {
                remount_url: Some("smb://thomas@192.168.1.20/photo".to_owned()),
                name: Some("photo-1".to_owned()),
                ..Resources::default()
            },
        );
        assert_eq!(identity.share_url.as_deref(), Some("smb://nas/photo"));
        assert_eq!(identity.name.as_deref(), Some("photo"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_startup_disk_has_a_uuid() {
        let root = mount("/", "/dev/disk1s1", "apfs", true);
        let identity = DesktopMounts.identify(&root);
        assert_eq!(identity.kind, Some(VolumeKind::System));
        assert!(identity.volume_uuid.is_some(), "{identity:?}");
    }
}
