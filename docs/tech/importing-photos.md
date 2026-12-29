### Importing photos (#305)

File ▸ Import Photos… (Shift-Cmd-I) replaces File ▸ Open Folder…, Open
Recent and Add Folder to Archive… (Cmd-O and Shift-Cmd-O are free again).
The empty state's **Import…** and FOLDERS' **+** open it too.
`library.open_folder` (the command-line path) and `library.folder.add`
stay as commands without a menu; `library.open_recent` is gone, and so
are the empty state's recent folders (`LibraryState.open-recent` is now
`open-path`).

- **Archive (library v12).** `imports` logs each import (`mode` add or
  copy, `source_path`, `destination_path`, start and finish times) and
  `import_photos` the photos as they are registered. Only
  the last `IMPORTS_KEPT` (5) imports keep their photos.
  `Library::last_import` is ARCHIVE ▸ Previous Import (kind `import`,
  `Source::Import`), which therefore survives a relaunch;
  `recent_import_sources` is FROM's RECENT; `catalogued_paths` is the
  Add duplicate rule (a path already in the archive).
- **Exclusions (library v13).** Add registers the source folder, so a
  later scan or sync (a folder opened by path, Sync Folder…'s review,
  `IndexService::sync`) would otherwise register what the import left
  out.
  `import_excluded` keeps, by volume and relative path, each listed photo
  left unchecked (a file row) and, without Include Subfolders, each of
  the folder's subfolders (a subtree row; one with `excluded` 0 lets a
  folder inside an excluded one in again). A file's own row decides for
  it, else the nearest subtree row above it. The listing thread finds
  the unlisted subfolders (`subfolders_of`) and passes them in the
  `ImportChoice`; `IndexService::import` records it
  (`Library::record_import_choice`) once the folder is filed and known
  reachable (an import that stops there records nothing): checked photos
  lose their rows, unchecked ones gain one; with subfolders every row
  inside the folder is replaced by this choice and the folder gets an
  included subtree row, and without, the folder gets one if a folder
  above excluded it. An unlisted subfolder is not excluded if photos
  inside it are registered or it is at, inside or above another
  registered folder. `Library::register` skips an excluded file the
  archive does not have (a registered one is always kept, so nothing goes
  missing) and the scan counts it (`ScanProgress::left_out`, shown once
  as *N photos left out by an earlier import*); the import's own feed
  uses `register_chosen`, which does not. Checks (#399: showing a folder
  from FOLDERS, Check Photos, a volume's return) use `register_known`,
  which registers no file the archive lacks and counts the ones no import
  left out as `ScanProgress::uncatalogued`; a
  folder named explicitly (`IndexService::scan_explicitly` for
  `library.open_folder` and the command-line folder, `add_folder` for
  `library.folder.add`) lifts them at and under it
  (`Library::include_left_out`). Remove from Archive of a folder or
  volume deletes the rows under its registered folders, undoably. Since
  library v15 (#316) each row has an `origin`: `import` for these, and
  `removal` for the row Remove from Archive leaves on a removed photo's
  file. `include_left_out` and a folder's removal leave the `removal` rows
  alone; with Include Subfolders, an import replaces only `import` rows
  and a checked photo loses its row whatever its origin.
  `import_excluded` is the sheet's *Left out before*: such a photo starts
  unchecked.
- **Listing.** `library_index::list_candidates` walks the source (with or
  without subfolders) on its own thread, in batches, with the same RAW
  test as a scan; videos (`VIDEO_EXTENSIONS`), other files and unreadable
  folders are counted, not listed (XMP sidecars apart, as `sidecars`).
  Each batch is checked against the archive on the listing thread's own
  connection: `catalogued_paths` for Add, `import_twins` (photos with the
  same file name and size, with their capture time and fingerprint) for
  Copy. Three preview workers
  read each candidate's capture time and a 160 px embedded-preview
  thumbnail (`candidate_preview`), visible cells first (a priority queue
  the grid's viewport reorders). At most 1,200 thumbnails are kept: the
  furthest from the view are dropped and read again when they come back.
  A new source, or Include Subfolders, cancels the listing by generation.
- **The grid.** Rust lays the candidates out (sorted by capture time,
  else modification time, unknown dates last; a heading per day) and
  publishes only the cells and headings near the view as
  `ImportState.tiles` and `headings`, so a card of thousands stays cheap.
- **Places.** FROM's volumes come from `DesktopMounts` (user volumes only:
  not the startup disk) on a thread; a volume is a card when
  DiskArbitration says its medium is removable (a card reader's medium,
  a camera) or its device protocol is Secure Digital (a built-in SD
  slot); anything else, an ejectable USB or Thunderbolt disk or a disk
  image, is a disk, and only a card is chosen by itself. Deciding reads
  nothing from the volume (#308): no `DCIM` is looked for, so opening
  Import never touches an unrelated drive. A camera that presents itself
  as a fixed disk is offered as a disk; choosing it still lists its
  `DCIM`. Each is asked with a 2 s deadline (a volume whose description
  does not arrive in time is offered as a disk). The
  window looks at the mount table every 2 s (a `Timer` in app-window,
  `ImportState.poll-volumes`): with the sheet open it asks again when the
  table changes; otherwise a volume mounted since that is a card is
  offered in the import bar (`card_offer`, `library.import.offer`). A
  card becomes the source if none was chosen yet. The mode follows the
  kind of the place holding the source (Copy for a card, Add otherwise,
  then the last one used per kind) until the user picks one.
- **Adding.** `IndexService::import` registers the checked paths, fed in
  batches of 100, in the foreground (its index workers read at utility
  QoS, as a scan's do, so the photo open in Develop reads first): the
  source becomes a registered
  folder (or nests under one) and each photo is logged with the import
  as it is registered, then indexed. The import's scan is recorded as
  cancelled, so it marks nothing missing and claims no coverage. Events:
  `IndexEvent::Import {import, folder, Started | Updated | Finished}`;
  the Library upserts Previous Import's rows as they arrive and shows a
  bar with the progress. Cancel stops the feed: what was fed is still
  registered.
- **Copying.** `library_index::copy_verified` copies one photo on the
  `import-copy` thread (`library/import/copy.rs`), following
  [failure-safe transfers](../library-and-catalog.md#failure-safe-transfers):
  it writes a hidden `.lysarkiv-import-<pid>-<n>.part` beside the target
  (`create_new`, then `F_NOCACHE` on that descriptor before the first
  write), hashing SHA-256 as it reads, sets the source's modification
  time, `sync_all`s (`F_FULLFSYNC` on macOS), reads the file back through
  a new `F_NOCACHE` descriptor and compares the hash, then gives it its
  name with `renamex_np(RENAME_EXCL)`. What the read-back guarantees:
  the bytes the file system returns for the file, after a full flush and
  without the unified buffer cache holding the copy's pages, are the
  source's. `F_NOCACHE` is advisory and a drive's own cache is out of
  reach, so it is not a proof of what is on the medium; it catches what
  goes wrong between the app and the file system (a short or failed
  write, an unplugged drive, a full disk). Volumes without an exclusive
  rename (ExFAT, FAT, some SMB) get a hard link where they have them
  (which never replaces), else `place_by_reservation`: `create_new` on
  the name as a reservation, then the `rename` over it only if the name
  still holds that empty file (same `dev`/`ino`, length 0). A file seen
  there instead at that check is not touched and the copy moves on (after
  three such names the photo fails); the check and the `rename` are not
  atomic, so a rival that swaps the name in between them could still be
  replaced, which is as close as these file systems allow. If the name
  cannot be looked at, the photo fails. A marker
  `.lysarkiv-import-<pid>-<n>.reserve` holding the name, `dev` and `ino` is
  written before the reservation and removed once the copy has the name
  (or no reservation is left); an error that leaves the reservation's
  state unknown keeps the marker. `remove_leftovers` then removes the
  reservation a crash or error left if it is still a regular empty file
  with that `ino` (not `dev`, which changes when a drive is connected
  again), and the marker; a file system that renumbers its files at each
  mount leaves the empty file be. A name taken
  by a different file, or a sidecar's name taken, moves on to `NAME-1`,
  `NAME-2`…; a byte-identical file already there (same size, same hash)
  is kept (`Placement::Existing`) and registered under the name its
  folder lists (on a case-insensitive volume `img_0001.cr3` finds
  `IMG_0001.CR3`: `on_disk_name` matches by `dev`/`ino`), its sidecars
  named after it. Sidecars (`NAME.xmp`, `NAME.EXT.xmp`) are copied the
  same way under the photo's final name, never numbered. Any failure or
  cancel (checked before each chunk written or read back) removes the
  temporary file; `remove_leftovers` removes ones (and reservation
  markers) an interrupted import left, once per folder: ours, or a dead
  process's that is untouched
  (modification and status change) for `LEFTOVER_AGE`, an hour, since on
  a shared destination the pid may be another computer's. Before the run
  reports done (and before Eject), the thread flushes each folder it
  wrote in, and those above it up to the destination's own, with
  `sync_folder`; a failure is reported and keeps the card. Sources are
  opened read-only and never changed.
- **Copy's names.** `ImportNaming` turns Organise (a template of the
  export's tokens, `BY_DATE` = `{YYYY}/{YYYY}-{MM}-{DD}` at first; one
  folder; or `KeepFolders`) and Rename (`{original}` or a template) into
  a relative path through `NamingProfile::relative_path_keeping_extension`
  (the export's template engine; the source's extension, sanitised, is
  kept). Capture time and camera come from the sheet's preview read, or
  are read by the copy thread when the names need them. The choices and
  the mode per kind of source live in `settings/import-settings` inside the archive
  (`key=value` lines); Eject after import is not remembered.
- **Running a copy.** `start_copy` checks the names, that the destination
  is not inside the source, and on a thread with a 5 s deadline makes the
  destination and reads its free space (`free_space_for` against the
  checked photos' bytes), then begins a `copy`
  import of the source with the destination and starts
  `IndexService::import` on the destination, which the copy thread feeds
  each verified copy. The destination therefore becomes the registered
  folder. Cancel sets the copy's flag only (the feed must deliver what is
  verified); the thread sends `Finished` before it drops the feed, and
  the import's `Finished` drains the copy's messages before it builds the
  outcome. The bar shows *Importing 37 of 214 from EOS_DIGITAL…* with
  progress by bytes, then `CopyRun::label` (*Copied 212 photos from
  EOS_DIGITAL to ~/Pictures, 2 failed: …*). If Eject after import was on
  and every photo and sidecar verified and every folder flushed
  (`CopyRun::unverified` is `None`), `volumes::eject` (`NSWorkspace
  unmountAndEjectDeviceAtURL:error:`) runs on a thread.
- **Copy's duplicate rule.** A candidate with twins is read first, with
  its head-and-tail fingerprint (`library_index::fingerprint`);
  `suspected_duplicate` then compares capture times and fingerprints
  where both are known. Until it is read it shows *Checking…* and is
  unchecked; a suspected duplicate shows *Already imported*, starts
  unchecked (Check All leaves it so) and can still be checked. A photo's
  own archive entry is not its twin.
- **Commands and inspection.** `library.import.open` (`path`), `.source`
  (`index` or `path`), `.choose`, `.subfolders` (`on`), `.check`
  (`index` and `checked`, or `all`), `.mode` (`add` or `copy`),
  `.destination` (`path`, or the picker), `.organise` (`preset` date,
  folder or keep, `text`), `.rename` (`preset` original or template,
  `text`), `.eject` (`on`), `.start`, `.cancel`, `.stop`, `.dismiss` and
  `.offer` (`action` import or dismiss).
  `ui.inspect`'s `library.import` has `sheet` (source, resolved path,
  subfolders, mode, listing and `listed_ms`, `sources`, counts (with
  `left_out_before`), `skipped`, `summary`, `days` and every candidate
  with `index`, `name`, `path`, `bytes`, `checked`, `catalogued`,
  `left_out_before`, `twins`, `duplicate`, `note`, `read`, `thumbnail`,
  `time`; and Copy's `copy` block: destination, organise, rename,
  `example`, `problem`; `card`, `eject`, `duplicates`), `running` and
  `last` (with `copy`: processed, copied, existing, failed, sidecars,
  bytes, cancelled, eject), `status`, `previous_import` and
  `card_offer`. The control demo's `import` step
  (`cargo xtask control-demo --only import`) lists a card-like folder,
  imports eight of its nine photos (the folder's three smallest, plus
  renamed copies with their capture time moved on, so one day holds five)
  and lists it again; then it attaches a 192 MB ExFAT disk image named
  EOS_DIGITAL (`DCIM/100CANON`, the same nine photos made content-unique,
  a sidecar and a clip) at a mount point under the demo folder, takes the bar's offer, copies by date into a temporary
  destination with Eject after import, checks each copy byte for byte,
  attaches the image again read-only to check the card is unchanged, and
  removes the destination from the archive.
