### Folders and the Library sidebar (#227, step 2)

FOLDERS joins #228's sidebar shell between ARCHIVE and COLLECTIONS, as
[the design](../design/folders-and-volumes.md#the-library-sidebar) lays out.
No schema change: library v8's `folders`, `library_roots` and `scans`
(with v7's `scans.folder_id`) hold everything.

- **The tree.** `library::folders::FolderTree` is built from the archive
  only, never the file system: the volumes (the monitor's, with their
  states), the outermost registered folders (`library_roots` inside another
  are folded into it) and `Library::folder_counts`, every `folders` row
  with its own photo and missing counts from two grouped queries over the
  `(folder_id, file_name)` index. Folders between a registered folder and
  a counted one are synthesised; one backward pass sums each subtree, so
  counts include subfolders. Folders with no photos below them are left
  out unless registered or *missing folder*. The tree is read again at
  once after a scan, a volume event and an addition, and at most once a
  second while a scan or synchronisation reports photos.
- **Rows and keys.** FOLDERS adds rows to the same flattened
  `CollectionState.rows` list: the section, `volume.<id>` and
  `folder.<volume>:<relative path>` (with `%`, `,` and line breaks
  escaped). Volumes and registered folders are open unless closed
  (`library.sidebar_closed`), folders below them closed unless opened
  (`library.sidebar_opened`); both are kept with the layout. A row's
  badge says *offline*, *unresponsive*, *no access*, *N missing* or
  *missing folder*; its hint shows a nested registered folder's path.
  ARCHIVE's row for the folder opened last is gone: FOLDERS lists it.
- **Sources.** `Source::Volume` reads every photo on the volume from the
  archive (`photos_on_volume`). A folder shows its archive rows first,
  then what its opening mode does (below); with Library ▸ Include Subfolders off
  (`library.source {"subfolders": false}`, for the session) it shows only
  the folder's own photos (`photos_in_folder`) and the scan's results are
  narrowed to match. The header's label names the place as FOLDERS does
  (*This Mac ▸ Rome ▸ Day 2*); a click on it runs `library.sidebar
  {"reveal": true}`.
- **Opening without adding (#399).** A click in FOLDERS (also
  `library.source` with a folder and a restored session) goes through
  `LibraryController::browse_folder`, which picks a `FolderMode` from the
  archive alone. A folder that was *added* (a registered folder, or one
  inside one) gets `Check`: `IndexService::check` walks it, but
  `Library::register_known` registers only the files the archive has, so
  changed and missing photos are still found while new files are only
  counted (`ScanProgress::uncatalogued`, *N new photos not in the
  archive*). The one exception keeps moved detection working. `Library::gone_twins`
  lists the new files that share name and size with a fingerprinted photo
  that is missing, or whose file is gone from an online volume (and has
  no online twin with its fingerprint registered yet; a twin still
  waiting to be indexed is fingerprinted and compared, so a photo that
  only shares the name and size doesn't block the move). The scan's `moved_files` then reads
  each one's head-and-tail fingerprint, and its capture time where the
  photo has one, and registers only a file that matches both; each gone
  photo claims at most one file, the first in path order. That file is
  indexed and `detect_found` / `detect_missing` propose the move. A
  lookalike (same name and size, other content) or a second copy stays
  not in the archive. If the user dismisses the move, the matched file stays
  registered where it is. The folder is not filed, so it never becomes a registered
  folder. A folder above the added ones (Pictures, This Mac) gets
  `Catalog`: no walk at all (`cancel_and_forget` drops the previous
  scan's late events), the archive's rows, and a background check of the
  outermost registered folders below it. With Settings ▸ Folders ▸ *Add
  new photos automatically when opening added folders* on (preference
  `folders.auto_add`, command `library.folder.auto_add`), an added
  folder gets `Add` instead, the old scan. A rescan after the volume
  comes back keeps the mode. A folder named by path (picker,
  `library.open_folder`, the command line) is still scanned and filed
  (`Add` or `AddExplicitly`).
- **What counts as a deliberate sync (#399).** Only Import, Sync Folder…
  (`library.folder.sync` on a folder: the Import sheet in Add, subfolders
  on, through `sync_folder` and `open_sync_review`; it goes by path, so a
  folder with no FOLDERS row yet works too; nothing comes in before
  Import) and
  `library.folder.add` (scripts) add photos. A volume's *Check Photos*,
  `library.folder.sync` with `check`, a parent folder's click and a
  volume coming online queue `IndexService::check_in_background`, which
  adds nothing. A queued check for a folder becomes a sync if one is
  asked for it. A folder `add_folder` just filed is always walked, since
  a later check would not add its photos.
- **Nesting.** Opening or adding a folder inside a registered one does not
  register it again; a folder around registered ones becomes a new
  registered folder and they show inside it.
- **Scans.** A scan covers a subtree (`begin_scan_at`): photos it did not
  see become missing only inside it. `seen_scan` keeps the newest scan
  that saw a photo, so an older scan finishing last cannot mark it
  missing. Listing uses `getattrlistbulk` (names, types, sizes, times and
  inode change times in one call per batch), falling back to `read_dir`
  where a file system does not support it.
- **Background synchronisation.** `IndexService` keeps one `SyncRunner`
  thread per volume at utility QoS with two workers, queueing folders
  (`sync`, `add_folder`, `check_in_background`) and skipping one a
  newer completed scan already covers. A gate pauses every background walk while a foreground scan (a
  folder being opened) runs; walks resume rather than restart. A volume
  that comes online has its registered folders queued for a check;
  nothing is walked at launch. Events: `Background {volume, folder, Started | Updated |
  Finished}`, `SyncIdle`, `Added`. The volume's row shows three dots
  stepped by a Slint `Timer` every 250 ms while it walks (still under
  Reduce Motion), so nothing animates when idle.
- **Commands and inspection.** `library.folder.add` (`path`, `show`; no
  longer on a menu since #305), `library.folder.sync` (`folder` or `volume`, else the
  source's; `check`), `library.source` (`kind: volume`, `folder` by `id`,
  `subfolders`), `library.sidebar` (`section: folders`, a row key,
  `reveal`) and `library.volume.connect` without a volume. `ui.inspect`'s
  `library` gains `folders` (`volumes` with their trees of `id`, `name`,
  `path`, `photos`, `missing`, `folder_missing`, `catalogued`, `children`;
  `subfolders`; `tree_ms`), `opened` (how the folder source was opened:
  `add`, `add_explicitly`, `check` or `catalog`, #399), `uncatalogued`
  and `scans` (`volume`, `folder`, `state` walking, paused or queued,
  `foreground`); `library.volumes` stays #232's report. Sidebar rows add `badge`, `dimmed` and `busy`.
- **Deferred.** Volume Info…, Add Folder Inside…, the rows' ⋯ button and
  the sidebar's filter field come with later steps; the rows' right-click
  menu has Connect, Show in Finder, Sync Folder… (a volume's Check
  Photos, #399), Include Subfolders and Rename…, and step 4 adds Find
  Missing Folder… and Remove from Archive….
- **Cost.** Measured on an M-series laptop under heavy load from other
  builds (release), with 100,000 synthetic photos in 5,000 folders under
  one registered folder: `folder_counts` 7.7 ms (147 ms with one grouped
  query that also counted missing photos), building the tree 3.4 ms, the
  volumes and registered folders 0.03 ms; a year's 5,000 photos with
  subfolders 13 ms and the volume's 100,000 photos 248 ms as sources.
  Listing 20,000 photos in 211 folders: `getattrlistbulk` 0.033 s against
  0.074 s for `read_dir` with a `metadata` per photo on the internal SSD,
  0.149 s against 0.215 s on a freshly attached APFS disk image. On an
  SMB share each `metadata` is a round trip, so the gap should be far
  wider there; `cargo run --release -p library-index --example list_bench
  -- /Volumes/<share>/<folder>` measures it (run twice, take the second).
