//! The Library's side of the volume monitor (#227): the system's mounts as
//! the desktop sees them, the `NSWorkspace` notifications that make the
//! monitor look again at once, and what `ui.inspect` reports about volumes.
//!
//! A disk is described from what the system already holds, without reading
//! the device (#308): the kernel's mount table and DiskArbitration's
//! description of the disk (file-system UUID, name, internal, removable),
//! which `diskarbitrationd` keeps from when the disk appeared. Only a share
//! the monitor cares about is asked through `NSURL`, for the remount URL
//! its mount-table entry may not name (AFP).
//!
//! Nothing here touches a file system on the UI thread: the observer only
//! sends a refresh request; identities are read on the monitor's thread.

use std::io;
use std::path::Path;
use std::sync::Arc;

use catalog_sqlite::{VolumeIdentity, VolumeKind};
use library_index::{
    Mount, MountSource, Reach, SystemMounts, VolumeHandle, VolumeStatus, identity_from_mount,
    normalize_share_url, probe_directory,
};
use serde_json::{Value, json};

/// The mount table from the kernel, disks described by DiskArbitration,
/// and shares that matter identified through `NSURL`.
#[derive(Clone, Copy, Debug, Default)]
pub struct DesktopMounts;

impl MountSource for DesktopMounts {
    fn mounts(&self) -> io::Result<Vec<Mount>> {
        SystemMounts.mounts()
    }

    fn describe(&self, mount: &Mount) -> VolumeIdentity {
        let mut identity = identity_from_mount(mount);
        if let Some(resources) = platform::disk_resources(mount) {
            apply_resources(mount, &mut identity, resources);
        }
        identity
    }

    /// A share's remount URL, or a disk DiskArbitration could not describe,
    /// from `NSURL`, which may read the volume.
    fn identify(&self, mount: &Mount) -> VolumeIdentity {
        let mut identity = self.describe(mount);
        if mount.is_network() || identity.volume_uuid.is_none() {
            platform::enrich(mount, &mut identity);
        }
        identity
    }

    /// From DiskArbitration alone: the volume itself is never read.
    fn memory_card(&self, mount: &Mount) -> bool {
        platform::disk_resources(mount).is_some_and(|resources| resources.memory_card())
    }

    fn probe(&self, path: &Path) -> Reach {
        probe_directory(path)
    }

    fn connect(&self, url: &str) -> io::Result<()> {
        SystemMounts.connect(url)
    }
}

/// Whether `path` is a folder, asked of `source` through the volume guard
/// (#308): `None` if its volume did not answer within `deadline`, or is
/// not responding. Safe on the UI thread: it waits at most `deadline`, and
/// never starts a second call on a volume that is stuck.
pub fn is_folder(
    source: &Arc<dyn MountSource>,
    path: &Path,
    deadline: std::time::Duration,
) -> Option<bool> {
    let table = source.mounts().unwrap_or_default();
    let (asked, source) = (path.to_path_buf(), Arc::clone(source));
    library_index::touch_path(&table, path, deadline, move || source.is_folder(&asked))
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

/// What the system says about a volume: DiskArbitration's description of a
/// disk, or the `NSURL` resource values of a volume's root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Resources {
    uuid: Option<String>,
    name: Option<String>,
    internal: Option<bool>,
    removable: Option<bool>,
    /// How the disk is attached (DiskArbitration's DeviceProtocol: `USB`,
    /// `SATA`, `Secure Digital`, ...).
    protocol: Option<String>,
    remount_url: Option<String>,
}

impl Resources {
    /// A memory card: removable media (a card in a reader, a camera), or
    /// any medium in an SD card slot. A USB or Thunderbolt disk is not,
    /// even though it can be ejected.
    fn memory_card(&self) -> bool {
        self.removable == Some(true) || self.protocol.as_deref() == Some("Secure Digital")
    }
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

    pub use disk_arbitration::disk_resources;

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
            protocol: None,
            remount_url,
        })
    }

    /// DiskArbitration's description of a disk, by its BSD name. The
    /// description is what `diskarbitrationd` recorded when the disk
    /// appeared: asking for it is a message to that daemon, never a read
    /// of the device, so a drive stuck in the kernel cannot hold the
    /// caller in an uninterruptible wait.
    mod disk_arbitration {
        use std::ffi::{CString, c_char, c_void};

        use library_index::Mount;

        use super::super::Resources;

        type CFTypeRef = *const c_void;
        type CFIndex = isize;
        type CFTypeID = usize;
        type Boolean = u8;
        const UTF8: u32 = 0x0800_0100;

        #[link(name = "DiskArbitration", kind = "framework")]
        unsafe extern "C" {
            fn DASessionCreate(allocator: CFTypeRef) -> CFTypeRef;
            fn DADiskCreateFromBSDName(
                allocator: CFTypeRef,
                session: CFTypeRef,
                name: *const c_char,
            ) -> CFTypeRef;
            fn DADiskCopyDescription(disk: CFTypeRef) -> CFTypeRef;
            static kDADiskDescriptionVolumeUUIDKey: CFTypeRef;
            static kDADiskDescriptionVolumeNameKey: CFTypeRef;
            static kDADiskDescriptionDeviceInternalKey: CFTypeRef;
            static kDADiskDescriptionMediaRemovableKey: CFTypeRef;
            static kDADiskDescriptionDeviceProtocolKey: CFTypeRef;
        }

        #[link(name = "CoreFoundation", kind = "framework")]
        unsafe extern "C" {
            fn CFRelease(cf: CFTypeRef);
            fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
            fn CFDictionaryGetValue(dictionary: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
            fn CFStringGetTypeID() -> CFTypeID;
            fn CFBooleanGetTypeID() -> CFTypeID;
            fn CFUUIDGetTypeID() -> CFTypeID;
            fn CFBooleanGetValue(boolean: CFTypeRef) -> Boolean;
            fn CFUUIDCreateString(allocator: CFTypeRef, uuid: CFTypeRef) -> CFTypeRef;
            fn CFStringGetLength(string: CFTypeRef) -> CFIndex;
            fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: u32) -> CFIndex;
            fn CFStringGetCString(
                string: CFTypeRef,
                buffer: *mut c_char,
                size: CFIndex,
                encoding: u32,
            ) -> Boolean;
        }

        /// A Core Foundation object this code owns (a Create or Copy
        /// result), released when dropped.
        struct Owned(CFTypeRef);

        impl Owned {
            fn new(object: CFTypeRef) -> Option<Self> {
                (!object.is_null()).then_some(Self(object))
            }
        }

        impl Drop for Owned {
            fn drop(&mut self) {
                // SAFETY: a non-null object from a Create or Copy call,
                // released once.
                unsafe { CFRelease(self.0) }
            }
        }

        /// A borrowed value of `description`, if it has `type_id`.
        fn value(description: &Owned, key: CFTypeRef, type_id: CFTypeID) -> Option<CFTypeRef> {
            // SAFETY: `description` is a live CFDictionary and `key` one of
            // DiskArbitration's constant keys; the value is borrowed from
            // the dictionary, which outlives its use here.
            unsafe {
                let found = CFDictionaryGetValue(description.0, key);
                (!found.is_null() && CFGetTypeID(found) == type_id).then_some(found)
            }
        }

        fn string(string: CFTypeRef) -> Option<String> {
            // SAFETY: `string` is a live CFString; the buffer is as long as
            // CFStringGetCString is told.
            unsafe {
                let size = CFStringGetMaximumSizeForEncoding(CFStringGetLength(string), UTF8) + 1;
                let mut buffer = vec![0 as c_char; usize::try_from(size).ok()?];
                if CFStringGetCString(string, buffer.as_mut_ptr(), size, UTF8) == 0 {
                    return None;
                }
                let text = std::ffi::CStr::from_ptr(buffer.as_ptr());
                Some(text.to_string_lossy().into_owned())
            }
        }

        /// The disk mounted at `mount`, as DiskArbitration describes it;
        /// `None` for a share, or a mount with no BSD device behind it.
        pub fn disk_resources(mount: &Mount) -> Option<Resources> {
            let bsd = mount.source.strip_prefix("/dev/")?;
            let name = CString::new(bsd).ok()?;
            // SAFETY: plain Create and Copy calls with live arguments; each
            // result is owned and released by `Owned`, and the keys are
            // DiskArbitration's own constants.
            unsafe {
                let session = Owned::new(DASessionCreate(std::ptr::null()))?;
                let disk = Owned::new(DADiskCreateFromBSDName(
                    std::ptr::null(),
                    session.0,
                    name.as_ptr(),
                ))?;
                let description = Owned::new(DADiskCopyDescription(disk.0))?;
                let uuid = value(
                    &description,
                    kDADiskDescriptionVolumeUUIDKey,
                    CFUUIDGetTypeID(),
                )
                .and_then(|uuid| Owned::new(CFUUIDCreateString(std::ptr::null(), uuid)))
                .and_then(|text| string(text.0));
                let name = value(
                    &description,
                    kDADiskDescriptionVolumeNameKey,
                    CFStringGetTypeID(),
                )
                .and_then(string);
                let boolean = |key| {
                    value(&description, key, CFBooleanGetTypeID())
                        .map(|value| CFBooleanGetValue(value) != 0)
                };
                Some(Resources {
                    uuid,
                    name,
                    internal: boolean(kDADiskDescriptionDeviceInternalKey),
                    removable: boolean(kDADiskDescriptionMediaRemovableKey),
                    protocol: value(
                        &description,
                        kDADiskDescriptionDeviceProtocolKey,
                        CFStringGetTypeID(),
                    )
                    .and_then(string),
                    remount_url: None,
                })
            }
        }
    }

    pub struct ObserverIvars {
        handle: VolumeHandle,
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements and the class
        // implements no Drop.
        #[unsafe(super(NSObject))]
        #[name = "LysarkivVolumeObserver"]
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

    pub fn disk_resources(_mount: &Mount) -> Option<super::Resources> {
        None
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
            fsid: 0,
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
                protocol: None,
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
                remount_url: Some("afp://user@NAS.example/photo".to_owned()),
                ..Resources::default()
            },
        );
        assert_eq!(
            identity.share_url.as_deref(),
            Some("afp://nas.example/photo")
        );
        assert_eq!(identity.kind, Some(VolumeKind::Network));
    }

    #[test]
    fn an_smb_share_keeps_the_url_from_its_mount_entry() {
        let share = mount("/Volumes/photo-1", "//user@nas/photo", "smbfs", false);
        let mut identity = identity_from_mount(&share);
        apply_resources(
            &share,
            &mut identity,
            Resources {
                remount_url: Some("smb://user@192.0.2.20/photo".to_owned()),
                name: Some("photo-1".to_owned()),
                ..Resources::default()
            },
        );
        assert_eq!(identity.share_url.as_deref(), Some("smb://nas/photo"));
        assert_eq!(identity.name.as_deref(), Some("photo"));
    }

    #[test]
    fn only_removable_media_and_sd_slots_are_cards() {
        let card = |removable, protocol: Option<&str>| Resources {
            removable,
            protocol: protocol.map(str::to_owned),
            ..Resources::default()
        };
        assert!(card(Some(true), Some("USB")).memory_card());
        assert!(card(Some(false), Some("Secure Digital")).memory_card());
        // A USB hard disk or SSD (a WD drive, say) is a disk.
        assert!(!card(Some(false), Some("USB")).memory_card());
        assert!(!card(Some(false), Some("Thunderbolt")).memory_card());
        assert!(!card(None, None).memory_card());
    }

    /// The one test of the real [`DesktopMounts`] (#309); every other test
    /// gives the Library a fake mount table. It reads the mount table and
    /// asks about the startup disk only, never another volume. Opt in with
    /// `cargo test -p lysarkiv -- --ignored real_desktop_mounts`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "asks the real system about the startup disk: run with --ignored"]
    fn real_desktop_mounts_describe_the_startup_disk_only() {
        let table = DesktopMounts.mounts().expect("the mount table");
        let root = table
            .iter()
            .find(|mount| mount.path == Path::new("/"))
            .expect("the startup disk is mounted");
        let described = DesktopMounts.describe(root);
        assert_eq!(described.kind, Some(VolumeKind::System));
        assert!(described.volume_uuid.is_some(), "{described:?}");
        assert!(described.name.is_some(), "{described:?}");
        assert_eq!(
            DesktopMounts.identify(root),
            described,
            "nothing more to ask"
        );
        assert!(!DesktopMounts.memory_card(root));
        assert_eq!(DesktopMounts.probe(&root.path), Reach::Reachable);
    }
}
