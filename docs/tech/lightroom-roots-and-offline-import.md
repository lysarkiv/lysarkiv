### Lightroom roots and offline import (#227, step 5)

[The design's Lightroom import](../design/folders-and-volumes.md#lightroom-import-of-folders-and-volumes)
with volumes. No schema change: library v11 already has what it needs.

- **Roots as registered folders.** Every Lightroom root with importable
  images becomes a `library_roots` row (`catalog_sqlite::place_roots`, in
  the import's transaction) unless one is already there. The volume comes
  from the path: an archive volume whose mount path contains it, else the
  `/Volumes/<name>` it names, created as a volume of kind `unknown`. These
  rows are recorded with `last_opened_unix_ms = 0`, and `recent_roots`
  leaves them out: they were imported, not opened. `ImportOutcome.roots_added`
  counts them, and a re-import adds only what is missing, so a Lightroom catalog
  imported before this step gains its roots.
- **No volume identifier in Lightroom.** A real catalog (a clone, read
  by SQLite introspection) has none. `AgLibraryRootFolder` has
  `id_local`, `id_global`, `absolutePath`, `name` and
  `relativePathFromCatalog`. The `AgLibrary_volumeInfo` entry of
  `Adobe_variablesTable` (a Lua table) records a name, sizes and an
  `offline` flag per mount path, with no UUID or share URL. So nothing
  is seeded. The volume monitor binds an identity-less volume on its
  first mount at its own mount path, without asking, when there is no
  content to probe.
- **Not connected vs missing (`lightroom_import::roots`).** A root whose
  folder is not on disk is *not connected* when its volume is not
  mounted. The mount table decides; an unreadable mount table counts as
  connected, so the photos read as missing. Then `match_root` gives its
  images `Found::Offline`, and the dry run's `RootReport` carries
  `offline_volume` and `offline`. On a mounted volume, a root that is not
  on disk is missing, as before, and its photos are skipped.
  `Report.matched_offline` is the new count; `summary_json` stays at
  schema 2 and adds `matched_offline` and `offline_roots`.
- **Offline rows.** The import creates them as pending rows under the
  root's volume and folder, with no file identity (they read as offline
  because their volume is), the imported culling, metadata, keywords and
  collections, and the Lightroom link.
  The first scan after the volume mounts finds each path and indexes the
  row in place, so it keeps its id and everything imported. (The
  adoption test does it with a fake mount table, and the control demo
  with a disk image mounted at `/Volumes/<name>`.)
- **Choose… → a volume.** `Plan::remap_to_volume(root, volume)` pins a
  root to a volume that is not connected. Its photos go under the same
  path below `/Volumes/<name>`, or else under the root's name at the top
  of the volume. They are matched as offline. Only volumes that are not
  connected are offered (`roots::offline_volumes`). In the dialog,
  Choose… becomes a dropdown (*Folder…* or *This root is on …*) once
  there is one; `lightroom.remap` takes `volume`.
- **Thumbnails from Lightroom's previews
  (`lightroom_import::thumbnails`).** `Library::lightroom_thumbnail_work()`
  lists the offline photos linked to a Lightroom image that have no
  thumbnail. The list can hold 100,000 photos, so it is kept small: the
  photos of one catalog share its path. `Extractor` reads each catalog's
  `PreviewIndex` once (a list sorted by image id, not a map) and
  extracts each preview at 512 px. It writes a JPEG
  under `ThumbnailStore::lightroom_key`, with origin `lightroom` and the
  preview's stem as the fingerprint. The JPEG goes in the durable store
  when the volume keeps thumbnails durably. Photos on screen (from
  `prioritize`) go first, then the offline photos one screen past the
  grid in the direction it last scrolled, nearest first
  (`GridLayout::ahead_range`). They go 48 at a time with every worker
  at utility priority. The rest go 16 at a time on one worker at background
  priority, with a rest twice as long as the batch between batches (#518):
  on the 105,000-photo synthetic archive that is about 10 thumbnails a
  second at under half a core. `set_lightroom_thumbnails` records each
  batch; it writes only `preview_cache`, so smart counts stay put. The
  header shows the progress (`LibraryController::background_work`), and
  the batch only refreshes the tiles. Then, one photo at
  a time, it takes the reference previews (`ensure_reference`, into the
  cache) of the photos the volume's preview policy pins. The background
  task (`LightroomThumbnails`) runs on its own thread with its own
  connection. The Library starts it at launch and wakes it after an
  import or when a volume goes offline. It hands it the visible offline
  tiles first (`prioritize`) and upserts the rows it reports. When the
  volume mounts, the indexer treats a `lightroom` thumbnail as no
  thumbnail: it writes its own from the embedded preview and makes the
  offline preview as for a new photo.
- **UI and control.** The dry run's root status reads *Photos: not
  connected; N photos will be imported as offline*, in the muted colour,
  not red. The counts gain *Imported as offline*, and a note explains the
  thumbnails. After an import, the status line says *N added (M offline),
  K new folders in FOLDERS*. `ui.inspect`'s `lightroom` gains each root's
  `offline`, `root_choices` and `thumbnails` (the task's progress: busy,
  queued, made, without_preview, failed, references, elapsed_ms,
  last_error). `cargo xtask control-demo --only lightroom-offline` runs
  the step in a launch of its own, with its own archive and volume name.
- **Cost.** Measured on a clone of a real 1.3 GB catalog, with
  `/Volumes/Photos` not mounted, release build, on a heavily loaded M
  laptop, with a local measurement example (kept out of the repository
  like the other benches) that runs `Plan`, `import` and
  `thumbnails::run` on the clone.

  | Step | Result |
  | --- | --- |
  | Dry run | read 7.6–7.8 s, match 1.9–4.2 s |
  | Importable (RAF) | 24,995: 91 on disk, 24,904 offline, 0 missing |
  | Roots | 12 with RAFs: `/Users/someone/Pictures/2026/` (91 found) and `/Volumes/Photos/2016/` … `2026/` (4,800, 3,600, 3,700, 2,200, 400, 1,500, 1,400, 1,600, 2,400, 1,500, 1,804 offline) |
  | Import | 4.7–5.1 s; 24,995 photos, 12 roots, volume *Photos* (unknown, offline) |
  | Thumbnails | 24,903 in 136.8 s with 2 workers: 182 per second, 47.5 KB each (1.1 GB durable); 1 without a preview |
  | References pinned (picked) | 6,711; 237–247 ms and 741 KB each, so about 27 min and 5.0 GB on one thread |
  | Import again | 11.2–12.0 s; 0 created, 0 roots added, 0 changed |

### Large offline imports (#518)

An archive with 105,000 offline photos on a share that is not connected
and 91 on disk (`synthetic::create_offline_large`, the ignored bench
`large_offline_bench` in `apps/desktop/tests/ui_check/large_offline_checks.rs`)
kept the app busy after the import and made opening its biggest folder
slow. What changed:

- **Smart counts.** The counter used to recount whenever another
  connection committed (`PRAGMA data_version`), so every thumbnail batch
  started a recount of 105,000 photos. Library schema v20 adds
  `catalog_changes.rule_inputs`, raised by triggers on the 13 tables
  rules read (`catalog_sqlite::RULE_INPUT_TABLES`). The counter polls
  that instead. A rebuild of one of those tables in a later migration
  must call `rule_inputs::create_triggers` again; a test checks every
  table has its triggers. Library v22 leaves the counter alone when an
  update changes only scan bookkeeping (`catalog_sqlite::SCAN_BOOKKEEPING`:
  `photos.seen_scan`, `library_roots.last_opened_unix_ms`), so rescanning
  unchanged files no longer recounts; a test checks the update triggers
  watch every other column, so a column added later must be listed there
  or have its triggers created again.
- **Opening a folder.** `Library::first_photos_in_folder` reads the
  first 400 photos in path order through the `photos_source` index
  (6 ms); the grid shows them at once. A worker (`folder_load.rs`)
  reads the whole folder and replaces the rows if the same folder is
  still shown with the same Include Subfolders, so a newer click always
  wins. Turning Include Subfolders on or off and a catalog change (a
  removal, a relink, its undo) and a finished check read the folder
  again the same way, dropping the older worker. A selection waits for
  the whole list, so it stays the same; removing the current photo makes
  the next one current. The scan's own snapshot takes over when it
  arrives. Rows that change while either list is on its way (a thumbnail from Lightroom's preview, a photo
  indexed) are kept over the list's older copies. Loading rows only as
  the user scrolls is #520.
- **Thumbnails.** See *Thumbnails from Lightroom's previews* above. A
  batch now refreshes only the tiles, not the whole window.
- **Header.** `LibraryState.background-work` shows the long background
  work and how far it is, and is empty when there is none.

| Measured (release, headless bench, 20 s after the import) | Before | After |
| --- | --- | --- |
| App CPU | 214 % of one core | 47 % |
| Smart recounts | 40 | 1 (the import's own) |
| Clicking the 105,000-photo folder | UI blocked 1.6 to 2.4 s | 30 ms; whole list in the background after 1.2 s |
| Lightroom thumbnails | about 360 a second, 4 workers | about 10 a second, 1 worker at background priority (on screen: all workers) |
