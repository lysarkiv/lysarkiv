### Volumes (#227, step 1)

The catalog files every folder under a volume (see [Volumes in the durable
catalog](../library-and-catalog.md#the-durable-catalog) and
[the design](../design/folders-and-volumes.md)). Keeping volume state current
must never block the UI: a dead SMB share can hold a `stat` for minutes.

- **The monitor.** `library_index::VolumeMonitor` owns one thread and its
  own catalog connection. It reads the mount table with
  `getfsstat(MNT_NOWAIT)` (its own buffer, so it is thread-safe, unlike
  `getmntinfo`), which reports what the kernel already knows without
  asking any file system, every 30 s and whenever asked. Events come back
  over a channel with the Library's wake-up notifier, like the indexer's.
- **Touching only what matters (#308).** Each mount is first *described*
  without device I/O: the table entry plus what DiskArbitration already
  holds about the disk (`MountSource::describe`). That is enough to match
  every catalogued disk by its file-system UUID and every share by its
  URL. A mount the catalog has no folders on, that resembles no
  catalogued volume and that the app was not asked about is never
  identified further or probed. Only volumes that matter (catalogued
  folders, an open question, Import's source or destination, a path the
  user chose) are *identified* (`identify`, which may read `NSURL` for a
  share's remount URL) and *probed* (a `stat` and listing of the mount
  point). Descriptions and identities are cached per mount
  (`MountKey`: mount path and `f_fsid`) for the session and forgotten
  when the mount leaves the table.
- **One stuck thread per volume, at most.** Anything that may touch a
  volume runs through `library_index::touch_volume` (or `touch_path`),
  a process-wide guard keyed by `MountKey`: the work runs on its own
  thread with a deadline (3 s for the monitor's probes). Only one call
  runs on a mount at a time; once a call has run past its time the
  volume is *not responding* (`volume_not_responding`) and every further
  call returns at once, starting nothing, until the stuck call returns
  or the mount is unmounted or mounted again (`forget_mount`). The
  monitor's retries (5 s doubling to 60 s) therefore cost nothing while
  a call is stuck, and resume once it answers. Import's free-space
  check, `library.open_folder`'s folder check and reopening the last
  folder at launch (250 ms on the UI thread; a folder on a stuck disk
  falls back to All Photos, "…which is not responding") use the same
  guard. Questions that only ask the system about a disk
  (DiskArbitration's description, whether it is a memory card) go
  through `ask_system_until`: the same one-at-a-time rule and deadline,
  but a separate guard, so a disk stuck in I/O is still described and
  matched by its UUID (it shows *Not responding*, not Offline, and is
  never catalogued twice).
- **The desktop's part.** `library::volumes::DesktopMounts` describes
  disks from DiskArbitration (`DADiskCopyDescription`: file-system UUID,
  volume name, internal, removable media, device protocol), through a few raw bindings to the
  system framework; it is mach IPC to `diskarbitrationd`'s cached
  description, not I/O to the disk. `NSURL` resource values (inside an
  autorelease pool) are read only when a volume matters and is a share
  (its remount URL) or has no UUID. `volumes::Observer` registers for
  `NSWorkspace`'s mount, unmount, will-unmount, rename and wake
  notifications and `NSApplicationDidBecomeActive`; each only sends the
  monitor a refresh request. Removed on drop.
- **The mount source is injected (#309).** `LibraryController::new`
  takes its `MountSource`: the app passes `DesktopMounts`, the window
  checks a fake table (`ui_check::fake_mounts`: the startup disk from
  `getfsstat`, plus the disks and cards a check sets up), so no check
  asks the drives plugged into the machine running it. One opt-in test,
  `real_desktop_mounts_describe_the_startup_disk_only` (ignored by
  default), exercises the real source against the startup disk only.
- **Quit and the kernel.** Quit stops the monitor without waiting for
  its volume threads (a stop flag ends any wait on a volume within
  10 ms) and closes the windows and the catalog at once. A thread stuck
  in an uninterruptible kernel wait on a dead disk or share cannot be
  cancelled by anyone; there is at most one per volume, it holds no
  catalog connection, and the process exits around it. If macOS itself
  cannot finish tearing down that I/O the process may linger as a zombie
  until the device times out; nothing in user space can avoid that.
- **Scans.** `IndexService` asks the monitor which volume holds a folder
  (`VolumeHandle::volume_for`, with a timeout) and canonicalises the path
  on the scan thread under the same deadline, so opening a folder does no file
  system work on the UI thread; the scan's snapshot carries the canonical
  path back, and the Library re-keys its folder and filter to it.
  `library.open_folder` still rejects a path that is not a folder, waiting
  at most 250 ms and leaving a slower answer to the scan. After each scan
  the monitor announces the volumes again with fresh photo and missing
  counts.
- **The Library.** A `VolumeEvent::Volumes` re-derives each row's
  availability in place (volume online: online or missing as last scanned;
  otherwise offline), rewrites row and folder paths when the open folder's
  volume moved, and rescans the open folder when its volume came back. A
  `Question` opens the content-probe dialog (`ui/volumes.slint`), whose
  buttons run `library.volume.identify`.
- **Commands and inspection.** `library.volume.connect`, `.rename`,
  `.identify` and `.refresh`. `ui.inspect` reports `library.volumes` (id,
  name, label, kind, state, mount path, share URL, file-system UUID,
  aliases, photos, missing, last online), `folder_volume`,
  `volume_question`, `availability` (the folder's online, offline and
  missing counts) and `current` (the current photo's availability and
  volume).
