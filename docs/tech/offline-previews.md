### Offline previews (#227, step 3)

Photos on network and external volumes keep what is needed to look at
them while their volume is away, as
[the design](../design/folders-and-volumes.md#previews-for-offline-photos)
lays out: the store, the policy and the background pass (#238), then
Offline Previews… and the offline UI (the bullets from *Viewing offline*
on).

- **Schema (library v10).** `volumes.preview_policy` (`none`, `viewed`,
  `selected`, `all`; the column defaults to `selected`, but volumes added
  since #526 are written `viewed`, and library v21 moved the volumes
  still on `selected` to `viewed`, keeping their rules) and `preview_rules_json`
  (`{"picked":true}` by default; `rating`, `months`, `collection`);
  `folders.offline` (`pin`, `exclude` or null); `preview_cache.store`
  (`cache` or `durable`), `last_shown_unix_ms` and `stale`, with an
  eviction index; and `library_settings` for the budget (20 GB) and where
  thumbnails go. `collections.offline` is v8's. #228 step 2 takes v9;
  the migration list skips it.
- **The durable store.** `<archive>.previews/` beside the archive, outside
  `~/Library/Caches`, so macOS never purges it: `thumbnails/…` for every
  photo on a network or external volume (`ThumbnailKeeping::Durable`, a
  trial; `cache` moves them back) and `previews/…`, JPEGs at quality 85,
  embedded or developed, sized for the largest screen (#526,
  `preview_long_edge`: its long edge in pixels, 1024 to 3840; 2048,
  `PREVIEW_LONG_EDGE`, before #526 and when the screen is not known). Photos on
  This Mac keep using the purgeable cache. `ThumbnailStore` writes and
  reads both and records which store an entry is in; thumbnails already
  in the cache move over in batches.
- **What a photo needs.** `catalog_sqlite::need_for`: a collection or set
  marked Available Offline pins (and beats Not Offline on a folder); else
  the nearest marked folder decides; else the policy: *None* never,
  *As viewed* viewed, *All* pinned, *Selected* pinned when a rule matches
  (picked; rated at least N; captured in the last N months; in any
  ordinary collection, smart and Quick Collections aside) and viewed otherwise. A photo with
  settings that show (`shows_develop_edits`) wants a developed preview
  keyed by its render key; others the embedded one. A stored preview
  whose key is not the wanted one but whose file is unchanged is
  **stale**: kept, shown only while the original is offline, re-made when
  online.
- **The pass.** `library_index::OfflinePreviews` owns one thread at
  utility QoS. A *poke* (a policy, rule, mark or budget, culling, a
  collection, a settings paste or sync, a scan or synchronisation
  finishing, a volume coming or going) bumps a generation; the pass waits
  750 ms after the last poke, so a run of culling plans once, then reads
  every offline-capable volume's candidates from the archive in one query,
  moves thumbnails, marks stale previews, evicts and makes missing pinned
  previews: the open folder's first, one at a time, two render workers
  for a developed one. It yields to any foreground scan (`ScanGate`),
  checks the generation between photos (a new choice stops the old one),
  skips a volume after five failures in a row and stops with a message
  below 10 GB free on the store's disk. Grid scrolling never asks for a
  preview.
- **Viewed previews.** `shown(path)` (Develop, the Loupe, Compare,
  Survey) records when a preview was last shown and, under a policy that
  keeps viewed ones, stores the stand-in just decoded for the screen
  (`capture`, the last eight, five minutes at most), so it costs one JPEG
  encode and no extra read; an edited photo's developed preview is
  rendered in the background instead.
- **From Develop's read (#526).** `set_develop_photo` names the photo
  open in Develop or the Loupe; while its RAW is being read, its viewed
  preview waits, and `develop_decoded` (a weak reference to the pool's
  `MosaicSource`) has it rendered from that read: the photo's developed
  look (`WantedPreview::developed_look`, its edits or, unedited, the
  defaults with its framing), Film included, at the screen's size. It
  replaces a camera preview, a stale one or one made smaller than the
  screen before #526 (once per size per run, `made_at`). An unedited
  photo's developed look counts as current (`WantedPreview::shows`), so
  Develop's stand-in is what it renders and the swap shows no jump in
  colour. The key of a developed preview keeps the 2048 size, so the
  same look at another size is the same preview; nothing is made again
  in bulk: *All* still makes the camera's preview for photos not viewed.
- **Edits (#526).** `edited(path)` (each committed change in Develop)
  marks the preview stale at once; once edits stop for `EDIT_QUIET` (2 s)
  it is made again as if shown, from Develop's read when it has one.
  Develop asks for an edited photo's saved preview only
  (`StandinRequest::stored_only`) and shows it, when current, in place
  of the developed thumbnail; a change of edits drops it from the
  stand-ins (`Standins::forget_developed`).
- **Render Previews for This Folder (#526).** `render_folder(folder,
  subfolders)` (`library.previews.render_folder`, Archive menu; the
  source's folder, with its subfolders when Include Subfolders is on, or a
  whole volume) makes the developed look of every photo in the folder
  whose saved preview doesn't show it yet: missing ones, camera previews,
  stale or out of date ones. It ignores the drive's policy (the user asked
  for them); they are kept like viewed ones, within the budget, unless
  the policy pins them. It runs on the pass's thread, one photo at a time
  and ahead of the policy's work, handling shown and edited photos
  between two photos. Each photo is read from the catalog again just
  before it is made, so one made meanwhile is not made twice. A photo
  Develop is reading goes last, and the job waits for that read (which
  makes its preview), so its RAW is read once. Develop says when it reads
  (`set_develop_reading`, from the pool's visible read starting until its
  first frame, a failure or another photo); the Loupe, which holds its
  read, never makes the job wait. The wait ends after 10 s at most
  (`DEVELOP_WAIT_LIMIT`, `OfflineConfig::develop_wait_limit` in tests),
  and then the file is read. `FolderRender` counts the photos it waited
  for (`develop_waits`) and the waits that hit the limit
  (`develop_waits_given_up`). Going back to the grid clears the develop
  photo (`develop_closed`). `stop_folder_render` cancels the render under way
  (`folder_cancel`) and keeps what was made. It also ends when the drive
  is not connected, five photos in a row can't be read, the disk is
  nearly full (`FREE_SPACE_FLOOR`), or unpinned previews fill the budget.
  `folder_render()` (and `OfflineStatus::folder`) has its progress; the
  desktop shows it in a bar along the bottom of the window
  (`PreviewRenderStatus`, Stop, then Dismiss) and in `ui.inspect`'s
  `library.folder_render`. A new pass plans when it ends.
- **Eviction.** Unpinned previews (viewed, or no longer qualifying) share
  the budget, least recently shown first; previews of an offline volume
  are never evicted, pinned or not. `free_space_now` (Free Space Now)
  evicts down to the budget at once, offline volumes included. Discarding
  a scope removes its previews; pinned ones come back while online.
- **This Mac's photos (#441).** System and internal volumes are planned
  too, unless Settings ▸ Previews has them *Off* and none is stored. Their
  need comes from `LocalPreviews` (`library_settings` key
  `previews.local`: `off`, `viewed` by default, `all`) rather than a
  volume policy; marks and offline collections don't pin them. *All*
  gives `PreviewNeed::Wanted`: made after pinned and stale ones while
  unpinned previews stay within 95 % of the budget (the rest is left for
  viewed photos), and evicted like viewed ones. Their thumbnails stay in
  the cache. A photo shown before its stand-in was captured reads its
  embedded preview from the file. `UNLIMITED_PREVIEW_BUDGET` (`u64::MAX`)
  is a budget with no limit; `clear_unpinned` (Clear Previews…) evicts
  every unpinned preview, offline volumes' included, and makes none of
  *All*'s that pass.
- **Index-time previews.** Under *All* or a pinned folder a new photo's
  preview is made while it is indexed, from the embedded preview the
  thumbnail was made from: one more encode, no extra read.
- **Stand-ins from the store.** `preview_service::standin::StandinStore`
  lets the stand-in loaders (Develop's and the Loupe's, Survey's) read a
  photo's stored preview before its file, and hand back what they decoded
  from files. The desktop's `StandinSlot` (one per UI thread) holds the
  Library's pass. A stored preview is used when it shows the current
  settings, when it is the camera's preview of an unchanged file (what the
  file would give), or whatever it shows while the original cannot be
  read.
- **Commands and inspection.** `library.previews.policy` (`volume`,
  `policy`, `picked`, `rating`, `months`, `collection`),
  `library.previews.budget` (`gb` or `unlimited`), `library.previews.local`
  (`store` off, viewed or all), `library.previews.clear`,
  `library.previews.offline` (`folder`,
  `volume` or `collection`; `mark` pin, exclude or inherit),
  `library.previews.discard`, `library.previews.free` and
  `library.previews.thumbnails` (`keep` durable or cache). `ui.inspect`'s
  `library.offline_previews` has the pass's `activity`, `message`,
  `settled`, `budget`, `unlimited`, `unpinned_bytes`, `preview_bytes`,
  `local` (`setting`, `photos`, `previews`, `bytes`, `stale`), `free_bytes`,
  `average_preview_bytes` and counts, and per volume its `policy`,
  `rules`, `online`, `photos`, `offline_previews`, `bytes`, `pinned`,
  `queued`, `stale`, `thumbnail_only`, `no_preview`, durable thumbnails
  and `choices`: for each policy the photos it pins, the previews missing
  (developed ones apart), the disk it takes and adds and what it reads
  from the volume (embedded previews at 1.5 MB, RAWs at their size).
- **Cost.** On an APFS disk image standing in for a share (30 RAFs from
  three Fujifilm bodies, a laptop under a load average of 30 to 48):
  durable thumbnails 53 kB each; offline previews 549 kB each from the
  embedded preview and 594 kB developed (the 800 kB estimate is replaced
  by the measured mean as soon as previews exist); 150 to 580 ms each
  for an embedded preview at utility priority (62 ms to read and decode
  plus 175 ms to resize and encode in the foreground) and 2.75 s for a
  developed one. So *All* for 100,000 photos takes about 55 GB and, on
  this machine, several hours of background time bound by the CPU, not
  the network. Switching back to *Selected* plans in under a second and
  deletes nothing. `cargo run --release -p library-index --example
  offline_previews -- /Volumes/<share>/<folder> [--edited N]` measures a
  real share (its archive and store go to a temporary folder).
- **Viewing offline.** `develop_blocker` no longer refuses an offline
  photo (`export_blocker` still does): the sequence marks it `offline`,
  and `Surroundings.offline` opens it read-only. `EditController::
  open_catalogued` reads its settings by photo id, the develop pool parks
  the photo shown before (`DevelopPool::hide_current`) and nothing is
  decoded, prefetched or rendered; `render_report` counts it settled. It
  shows the stored preview, else the referenced Lightroom catalog's
  preview from `Previews.lrdata` (`library/reference.rs`, drawn over the
  viewport), else the durable thumbnail (`StandinOrigin::Thumbnail`,
  `OfflinePreviews::offline_thumbnail`), else *No preview*. Zoom stays at
  Fit.
- **What shows.** `library/offline_view.rs` reads `Library::preview_flags`
  (every stored preview and whether it is stale) when the pass's
  counters move, and derives `OfflineShows` per photo: `Preview { stale }`,
  `Lightroom`, `Thumbnail`, `Nothing`. It drives the Loupe's and
  Compare's chips and Develop's notice (`OfflineViewState`), Survey's
  note, the grid's badge (◌ only a thumbnail, ↻ a stale preview or
  settings changed while away, both drawn as paths) and the
  availability filter's `available_offline` (a stored preview, or a
  local, present original) and `thumbnail_only` (an offline-capable
  volume, no stored preview). When the open photo's volume comes or goes,
  it is opened again (`reopen`).
- **Previews….** `ui/offline.slint`, a sheet over the window
  (`library.previews.show`, Archive menu; Offline Previews… before #526).
  It shows the total every saved preview takes (`total`, from the pass's
  `preview_bytes`) and the size they are made at. Each row's policy comes from
  the archive at once, its usage and costs from the pass's last summary;
  segments, rule chips and buttons run the `library.previews.*`
  commands, so the sheet has no state of its own beyond the disclosure.
  It fits the 13" window (1440×891).
- **Marks.** FOLDERS' place menu has Available Offline and Not Offline on
  network and external volumes' rows, COLLECTIONS' menu Available Offline
  on collections and sets; the row action toggles (the current mark again
  clears it). Marked rows show a badge at `Metrics.sidebar-glyph-size`.
- **Export.** `export::jobs` returns what it leaves out (`LeftOut`):
  offline photos counted per volume, for the dialog's note or *Nothing to
  export*, and the summary's *N skipped (original offline)*.
- **Inspection and the demo.** `ui.inspect`'s `library.offline_view` has
  the chip, notice, `connectable`, the grid's `badges`, the `marks` and
  marked `collections`, and the sheet as shown; `library.current` has
  `offline_shows` and `stored_preview`; `export.note` the dialog's note.
  `cargo xtask control-demo --only offline` drives the sheet, the folder
  and collection menus, the filter, the Loupe, Develop and Export with
  the disk image detached, and screenshots each.
